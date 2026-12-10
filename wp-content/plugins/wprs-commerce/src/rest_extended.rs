//! Extended WooCommerce REST API v3 (`/wc/v3/*`) endpoints.
//!
//! Covers Batch CRUD (`/products/batch`, `/orders/batch`, `/coupons/batch`,
//! `/customers/batch`, `/products/categories/batch`, `/products/tags/batch`),
//! Product Helpers (`/variations/generate`, `/duplicate`), Customer Profiles & Downloads,
//! Product Tags, Global Attributes & Terms, Shipping Classes, Tax Classes,
//! Shipping Zone Locations & Methods CRUD (with formulas & class costs),
//! Payment Gateways CRUD & Square/BTCPay Webhook Receivers,
//! ISO Country, Continent & Currency Data, Top Sellers & Date-Filtered Sales Reports,
//! Granular Settings (`/settings/<group>/<id>`), System Status Tools, and Action Scheduler.

use crate::cart::Address;
use crate::catalog::{
    Product, ProductAttribute, ProductCategory, ProductType, category_to_wc_json, create_category,
    create_product, delete_category, delete_product, duplicate_product,
    generate_variations_from_attributes, get_product, list_categories, product_to_wc_json,
    recalculate_product_rating, seed_sample_catalog, slugify, update_product, variation_to_wc_json,
};
use crate::coupons::{
    Coupon, DiscountType, coupon_to_wc_json, create_coupon, delete_coupon, get_coupon,
    update_coupon,
};
use crate::customers::{
    CustomerProfile, create_customer, customer_to_wc_json, delete_customer, get_customer,
    list_customer_profiles, update_customer,
};
use crate::money::{
    CurrencyPosition, SUPPORTED_CURRENCIES, cents_to_decimal_str, currency_info,
    parse_decimal_to_cents, parse_percent_to_bps,
};
use crate::orders::{
    CustomerSummary, create_order_direct, delete_order, get_order, list_customers,
    order_to_wc_json, update_order_status,
};
use crate::payments::{
    PaymentGatewayInfo, find_gateway_with_custom, gateway_to_wc_json, list_gateways_with_custom,
    verify_btcpay_webhook_signature, verify_square_webhook_signature,
};
use crate::schema::{ensure_schema, row_bool, row_i64, row_str, sql_str};
use crate::settings::{CommerceSettings, load_settings, save_settings};
use crate::tags_attrs::{
    AttributeTerm, GlobalAttribute, ProductTag, ShippingClass, attribute_term_to_wc_json,
    attribute_to_wc_json, create_attribute, create_attribute_term, create_shipping_class,
    create_tag, delete_attribute, delete_attribute_term, delete_shipping_class, delete_tag,
    list_attribute_terms, list_attributes, list_shipping_classes, list_tags, set_product_relations,
    set_product_tags, shipping_class_to_wc_json, tag_to_wc_json,
};
use crate::tax_shipping::{
    ShippingMethod, create_shipping_method, delete_shipping_method, get_shipping_zone,
    list_shipping_methods, list_tax_classes, shipping_zone_to_wc_json, update_shipping_method,
};
use serde_json::{Value as JsonValue, json};
use std::collections::{HashMap, HashSet};
use wprs_sdk::{PluginHost, PluginRestRequest, PluginRestResponse};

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
            .or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))
    })
}

fn json_bool(v: &JsonValue, key: &str) -> Option<bool> {
    v.get(key).and_then(val_to_bool)
}

fn val_to_bool(x: &JsonValue) -> Option<bool> {
    x.as_bool().or_else(|| match x.as_str() {
        Some(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" => Some(false),
            _ => None,
        },
        None => x.as_i64().map(|n| n != 0),
    })
}

fn val_to_string(x: &JsonValue) -> Option<String> {
    match x {
        JsonValue::String(s) => Some(s.clone()),
        JsonValue::Number(n) => Some(n.to_string()),
        JsonValue::Bool(b) => Some(if *b { "yes".into() } else { "no".into() }),
        _ => None,
    }
}

fn extract_delete_id(item: &JsonValue) -> Option<i64> {
    item.as_i64()
        .or_else(|| item.as_str().and_then(|s| s.trim().parse().ok()))
        .or_else(|| json_i64(item, "id"))
}

/// Dispatch extended `/wc/v3/*` routes.
///
/// Returns `Some(resp)` for every matched route, or `None` so `rest_api.rs` falls through cleanly.
pub fn handle_extended_wc_v3<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    segs: &[&str],
    settings: &CommerceSettings,
    site_url: &str,
) -> Option<PluginRestResponse> {
    match segs {
        // =====================================================================
        // Analytics, Currencies & PHP WooCommerce Migrator
        // =====================================================================
        ["reports", "analytics"] if req.method == "GET" => {
            let dmin = req.query_str("date_min");
            let dmax = req.query_str("date_max");
            match crate::analytics::compute_analytics(cx, dmin.as_deref(), dmax.as_deref()) {
                Ok(dash) => Some(json_ok(
                    200,
                    serde_json::to_value(dash).unwrap_or(json!({})),
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["currencies"] if req.method == "GET" => match crate::currencies::list_currencies(cx) {
            Ok(list) => Some(json_ok(
                200,
                JsonValue::Array(
                    list.iter()
                        .map(crate::currencies::currency_to_wc_json)
                        .collect(),
                ),
            )),
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["currencies"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let rate = body
                .get("rate")
                .and_then(JsonValue::as_f64)
                .map(|r| (r * 10_000.0).round() as i64)
                .or_else(|| json_i64(&body, "rate_x10000"))
                .unwrap_or(10_000);
            let cur = crate::currencies::CurrencyRate {
                id: 0,
                code: json_str(&body, "code").unwrap_or_default(),
                name: json_str(&body, "name").unwrap_or_default(),
                symbol: json_str(&body, "symbol").unwrap_or_default(),
                rate_x10000: rate,
                enabled: json_bool(&body, "enabled").unwrap_or(true),
            };
            match crate::currencies::upsert_currency(cx, cur) {
                Ok(saved) => Some(json_ok(201, crate::currencies::currency_to_wc_json(&saved))),
                Err(e) => Some(json_err(400, "wprs_commerce_error", &e)),
            }
        }
        // =====================================================================
        // Batch APIs: products, orders, coupons, customers, categories, tags
        // =====================================================================
        ["products", "batch"] if req.method == "POST" => {
            Some(handle_products_batch(cx, req, settings, site_url))
        }
        ["products", "categories", "batch"] if req.method == "POST" => {
            Some(handle_categories_batch(cx, req))
        }
        ["products", "tags", "batch"] if req.method == "POST" => Some(handle_tags_batch(cx, req)),
        ["orders", "batch"] if req.method == "POST" => Some(handle_orders_batch(cx, req, settings)),
        ["coupons", "batch"] if req.method == "POST" => {
            Some(handle_coupons_batch(cx, req, settings))
        }
        ["customers", "batch"] if req.method == "POST" => Some(handle_customers_batch(cx, req)),

        // =====================================================================
        // Product Helpers: variation matrix generation & product duplication
        // =====================================================================
        ["products", id_str, "variations", "generate"] if req.method == "POST" => {
            Some(handle_generate_variations(cx, req, id_str, settings))
        }
        ["products", id_str, "duplicate"] if req.method == "POST" => {
            Some(handle_duplicate_product(cx, id_str, settings, site_url))
        }

        // =====================================================================
        // Customers CRUD & Customer Downloads
        // =====================================================================
        ["customers"] if req.method == "GET" => Some(handle_list_customers(cx, req, settings)),
        ["customers"] if req.method == "POST" => Some(handle_create_customer(cx, req)),
        ["customers", id_str, "downloads"] if req.method == "GET" => {
            Some(handle_customer_downloads(cx, req, id_str, site_url))
        }
        ["customers", id_str] if req.method == "GET" => Some(handle_get_customer(cx, id_str)),
        ["customers", id_str] if matches!(req.method.as_str(), "PUT" | "PATCH" | "POST") => {
            Some(handle_update_customer(cx, req, id_str))
        }
        ["customers", id_str] if req.method == "DELETE" => Some(handle_delete_customer(cx, id_str)),

        // =====================================================================
        // Product Tags
        // =====================================================================
        ["products", "tags"] if req.method == "GET" => match list_tags(cx) {
            Ok(tags) => {
                let arr: Vec<JsonValue> = tags.iter().map(tag_to_wc_json).collect();
                Some(json_ok(200, JsonValue::Array(arr)))
            }
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["products", "tags"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let tag = ProductTag {
                id: 0,
                name: json_str(&body, "name").unwrap_or_default(),
                slug: json_str(&body, "slug").unwrap_or_default(),
                description: json_str(&body, "description").unwrap_or_default(),
                count: 0,
            };
            match create_tag(cx, tag) {
                Ok(created) => Some(json_ok(201, tag_to_wc_json(&created))),
                Err(e) => Some(json_err(400, "woocommerce_rest_term_invalid", &e)),
            }
        }
        ["products", "tags", id_str] if req.method == "DELETE" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid tag ID"));
            };
            match delete_tag(cx, id) {
                Ok(true) => Some(json_ok(200, json!({"deleted": true, "id": id}))),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_term_invalid",
                    "Tag not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }

        // =====================================================================
        // Global Product Attributes & Terms
        // =====================================================================
        ["products", "attributes"] if req.method == "GET" => match list_attributes(cx) {
            Ok(attrs) => {
                let arr: Vec<JsonValue> = attrs.iter().map(attribute_to_wc_json).collect();
                Some(json_ok(200, JsonValue::Array(arr)))
            }
            Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
        },
        ["products", "attributes"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let attr = GlobalAttribute {
                id: 0,
                name: json_str(&body, "name").unwrap_or_default(),
                slug: json_str(&body, "slug").unwrap_or_default(),
                attr_type: json_str(&body, "type")
                    .or_else(|| json_str(&body, "attr_type"))
                    .unwrap_or_else(|| "select".into()),
                order_by: json_str(&body, "order_by").unwrap_or_else(|| "menu_order".into()),
            };
            match create_attribute(cx, attr) {
                Ok(created) => Some(json_ok(201, attribute_to_wc_json(&created))),
                Err(e) => Some(json_err(400, "woocommerce_rest_attribute_invalid", &e)),
            }
        }
        ["products", "attributes", id_str] if req.method == "DELETE" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid attribute ID"));
            };
            match delete_attribute(cx, id) {
                Ok(true) => Some(json_ok(200, json!({"deleted": true, "id": id}))),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_attribute_invalid_id",
                    "Attribute not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", "attributes", id_str, "terms"] if req.method == "GET" => {
            let Ok(attr_id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid attribute ID"));
            };
            match list_attribute_terms(cx, attr_id) {
                Ok(terms) => {
                    let arr: Vec<JsonValue> = terms.iter().map(attribute_term_to_wc_json).collect();
                    Some(json_ok(200, JsonValue::Array(arr)))
                }
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", "attributes", id_str, "terms"] if req.method == "POST" => {
            let Ok(attr_id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid attribute ID"));
            };
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let term = AttributeTerm {
                id: 0,
                attribute_id: attr_id,
                name: json_str(&body, "name").unwrap_or_default(),
                slug: json_str(&body, "slug").unwrap_or_default(),
                description: json_str(&body, "description").unwrap_or_default(),
                sort_order: json_i64(&body, "menu_order")
                    .or_else(|| json_i64(&body, "sort_order"))
                    .unwrap_or(0) as i32,
            };
            match create_attribute_term(cx, term) {
                Ok(created) => Some(json_ok(201, attribute_term_to_wc_json(&created))),
                Err(e) => Some(json_err(400, "woocommerce_rest_term_invalid", &e)),
            }
        }
        ["products", "attributes", _id_str, "terms", tid_str] if req.method == "DELETE" => {
            let Ok(tid) = tid_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid term ID"));
            };
            match delete_attribute_term(cx, tid) {
                Ok(true) => Some(json_ok(200, json!({"deleted": true, "id": tid}))),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_term_invalid",
                    "Attribute term not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }

        // =====================================================================
        // Shipping Classes
        // =====================================================================
        ["products", "shipping_classes"] if req.method == "GET" => {
            match list_shipping_classes(cx) {
                Ok(classes) => {
                    let arr: Vec<JsonValue> =
                        classes.iter().map(shipping_class_to_wc_json).collect();
                    Some(json_ok(200, JsonValue::Array(arr)))
                }
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["products", "shipping_classes"] if req.method == "POST" => {
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let extra_cost_cents = json_i64(&body, "extra_cost_cents")
                .or_else(|| {
                    json_str(&body, "extra_cost")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                })
                .unwrap_or(0);
            let sc = ShippingClass {
                id: 0,
                name: json_str(&body, "name").unwrap_or_default(),
                slug: json_str(&body, "slug").unwrap_or_default(),
                description: json_str(&body, "description").unwrap_or_default(),
                extra_cost_cents,
            };
            match create_shipping_class(cx, sc) {
                Ok(created) => Some(json_ok(201, shipping_class_to_wc_json(&created))),
                Err(e) => Some(json_err(400, "woocommerce_rest_shipping_class_invalid", &e)),
            }
        }
        ["products", "shipping_classes", id_str] if req.method == "DELETE" => {
            let Ok(id) = id_str.parse::<i64>() else {
                return Some(json_err(
                    400,
                    "rest_invalid_param",
                    "Invalid shipping class ID",
                ));
            };
            match delete_shipping_class(cx, id) {
                Ok(true) => Some(json_ok(200, json!({"deleted": true, "id": id}))),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_term_invalid",
                    "Shipping class not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }

        // =====================================================================
        // Tax Classes (`/wc/v3/taxes/classes`)
        // =====================================================================
        ["taxes", "classes"] if req.method == "GET" => Some(handle_list_tax_classes(settings)),
        ["taxes", "classes"] if req.method == "POST" => {
            Some(handle_create_tax_class(cx, req, settings))
        }
        ["taxes", "classes", slug] if req.method == "DELETE" => {
            Some(handle_delete_tax_class(cx, slug, settings))
        }

        // =====================================================================
        // Shipping Zone Detail, Locations & Methods CRUD
        // =====================================================================
        ["shipping", "zones", id_str] if req.method == "GET" => {
            let Ok(zone_id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid zone ID"));
            };
            match (
                get_shipping_zone(cx, zone_id),
                list_shipping_methods(cx, Some(zone_id)),
            ) {
                (Ok(Some(z)), Ok(methods)) => Some(json_ok(
                    200,
                    shipping_zone_to_wc_json(&z, &methods, settings),
                )),
                (Ok(None), _) => Some(json_err(
                    404,
                    "woocommerce_rest_zone_invalid_id",
                    "Shipping zone not found",
                )),
                (Err(e), _) | (_, Err(e)) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["shipping", "zones", id_str, "locations"] if req.method == "GET" => {
            Some(handle_get_zone_locations(cx, id_str))
        }
        ["shipping", "zones", id_str, "locations"]
            if matches!(req.method.as_str(), "PUT" | "POST" | "PATCH") =>
        {
            Some(handle_update_zone_locations(cx, req, id_str))
        }
        ["shipping", "zones", id_str, "methods"] if req.method == "GET" => {
            let Ok(zone_id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid zone ID"));
            };
            match list_shipping_methods(cx, Some(zone_id)) {
                Ok(methods) => {
                    let arr: Vec<JsonValue> = methods
                        .iter()
                        .map(|m| shipping_method_to_wc_json(m, settings))
                        .collect();
                    Some(json_ok(200, JsonValue::Array(arr)))
                }
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }
        ["shipping", "zones", id_str, "methods"] if req.method == "POST" => {
            let Ok(zone_id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid zone ID"));
            };
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let method = shipping_method_from_json(
                &body,
                ShippingMethod {
                    zone_id,
                    method_type: "flat_rate".into(),
                    taxable: true,
                    enabled: true,
                    ..Default::default()
                },
                &settings.currency,
            );
            match create_shipping_method(cx, method) {
                Ok(created) => Some(json_ok(201, shipping_method_to_wc_json(&created, settings))),
                Err(e) => Some(json_err(400, "wprs_commerce_error", &e)),
            }
        }
        ["shipping", "zones", id_str, "methods", mid_str]
            if matches!(req.method.as_str(), "PUT" | "PATCH" | "POST") =>
        {
            let Ok(zone_id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid zone ID"));
            };
            let Ok(mid) = mid_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid method ID"));
            };
            let body = match parse_body_json(req) {
                Ok(b) => b,
                Err(r) => return Some(r),
            };
            let existing = match list_shipping_methods(cx, Some(zone_id)) {
                Ok(list) => list.into_iter().find(|m| m.id == mid),
                Err(e) => return Some(json_err(500, "wprs_commerce_error", &e)),
            };
            let Some(existing) = existing else {
                return Some(json_err(
                    404,
                    "woocommerce_rest_shipping_method_invalid",
                    "Shipping method not found in this zone",
                ));
            };
            let next = shipping_method_from_json(&body, existing, &settings.currency);
            match update_shipping_method(cx, next) {
                Ok(updated) => Some(json_ok(200, shipping_method_to_wc_json(&updated, settings))),
                Err(e) => Some(json_err(400, "wprs_commerce_error", &e)),
            }
        }
        ["shipping", "zones", id_str, "methods", mid_str] if req.method == "DELETE" => {
            let Ok(zone_id) = id_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid zone ID"));
            };
            let Ok(mid) = mid_str.parse::<i64>() else {
                return Some(json_err(400, "rest_invalid_param", "Invalid method ID"));
            };
            match delete_shipping_method(cx, mid) {
                Ok(true) => Some(json_ok(
                    200,
                    json!({"deleted": true, "id": mid, "zone_id": zone_id}),
                )),
                Ok(false) => Some(json_err(
                    404,
                    "woocommerce_rest_shipping_method_invalid",
                    "Shipping method not found",
                )),
                Err(e) => Some(json_err(500, "wprs_commerce_error", &e)),
            }
        }

        // =====================================================================
        // Payment Gateways (all 10 built-in + custom registry)
        // =====================================================================
        ["payment_gateways"] if req.method == "GET" => {
            Some(handle_list_payment_gateways(cx, settings))
        }
        ["payment_gateways", id] if req.method == "GET" => {
            Some(handle_get_payment_gateway(cx, id, settings))
        }
        ["payment_gateways", id] if matches!(req.method.as_str(), "PUT" | "PATCH" | "POST") => {
            Some(handle_update_payment_gateway(cx, req, id, settings))
        }

        // =====================================================================
        // Data Endpoints: index, countries (249 ISO), continents, currencies
        // =====================================================================
        ["data"] if req.method == "GET" => Some(json_ok(
            200,
            json!([
                {
                    "slug": "countries",
                    "description": "List of countries and states."
                },
                {
                    "slug": "continents",
                    "description": "List of continents with countries."
                },
                {
                    "slug": "currencies",
                    "description": "List of supported currencies."
                }
            ]),
        )),
        ["data", "countries"] if req.method == "GET" => {
            let arr: Vec<JsonValue> = crate::locale::list_countries()
                .iter()
                .map(crate::locale::country_to_wc_json)
                .collect();
            Some(json_ok(200, JsonValue::Array(arr)))
        }
        ["data", "countries", code] if req.method == "GET" => {
            match crate::locale::find_country(code) {
                Some(country) => Some(json_ok(200, crate::locale::country_to_wc_json(country))),
                None => Some(json_err(
                    404,
                    "woocommerce_rest_data_invalid_location",
                    "Country not found",
                )),
            }
        }
        ["data", "continents"] if req.method == "GET" => {
            Some(json_ok(200, crate::locale::list_continents_wc_json()))
        }
        ["data", "currencies"] if req.method == "GET" => {
            let arr: Vec<JsonValue> = SUPPORTED_CURRENCIES
                .iter()
                .map(|c| {
                    json!({
                        "code": c.code,
                        "name": c.name,
                        "symbol": c.symbol,
                        "minor_units": c.minor_units,
                    })
                })
                .collect();
            Some(json_ok(200, JsonValue::Array(arr)))
        }
        ["data", "currencies", "current"] if req.method == "GET" => {
            let c = currency_info(&settings.currency);
            Some(json_ok(
                200,
                json!({
                    "code": c.code,
                    "name": c.name,
                    "symbol": c.symbol,
                    "minor_units": c.minor_units,
                }),
            ))
        }

        // =====================================================================
        // Top-Level Refunds (`/wc/v3/refunds`)
        // =====================================================================
        ["refunds"] if req.method == "GET" => Some(handle_list_all_refunds(cx, req, settings)),

        // =====================================================================
        // Shipping Method Types Catalog (`/wc/v3/shipping_methods[/{id}]`)
        // =====================================================================
        ["shipping_methods"] if req.method == "GET" => {
            Some(json_ok(200, shipping_method_types_catalog()))
        }
        ["shipping_methods", id] if req.method == "GET" => {
            Some(handle_get_shipping_method_type(id))
        }

        // =====================================================================
        // Reports: index, totals (orders/products/customers/coupons/reviews),
        // top_sellers & date-filtered sales
        // =====================================================================
        ["reports"] if req.method == "GET" => Some(handle_reports_index(site_url)),
        ["reports", "orders", "totals"] if req.method == "GET" => {
            Some(handle_reports_orders_totals(cx))
        }
        ["reports", "products", "totals"] if req.method == "GET" => {
            Some(handle_reports_products_totals(cx))
        }
        ["reports", "customers", "totals"] if req.method == "GET" => {
            Some(handle_reports_customers_totals(cx))
        }
        ["reports", "coupons", "totals"] if req.method == "GET" => {
            Some(handle_reports_coupons_totals(cx))
        }
        ["reports", "reviews", "totals"] if req.method == "GET" => {
            Some(handle_reports_reviews_totals(cx))
        }
        ["reports", "top_sellers"] if req.method == "GET" => {
            Some(handle_reports_top_sellers(cx, req, settings))
        }
        ["reports", "sales"] if req.method == "GET" => {
            let date_min = req.query_str("date_min").filter(|s| !s.trim().is_empty());
            let date_max = req.query_str("date_max").filter(|s| !s.trim().is_empty());
            if date_min.is_none() && date_max.is_none() {
                return None;
            }
            Some(handle_reports_sales_filtered(
                cx,
                settings,
                date_min.as_deref(),
                date_max.as_deref(),
            ))
        }

        // =====================================================================
        // Granular Settings: /settings/groups, /settings/<group> & /settings/<group>/<id>
        // =====================================================================
        ["settings", "groups"] if req.method == "GET" => {
            Some(json_ok(200, settings_groups_catalog()))
        }
        ["settings", group] if req.method == "GET" => {
            Some(handle_settings_group_list(group, settings))
        }
        ["settings", group, id] if req.method == "GET" => {
            Some(handle_settings_item_get(group, id, settings))
        }
        ["settings", group, id] if matches!(req.method.as_str(), "PUT" | "PATCH" | "POST") => {
            Some(handle_settings_item_update(cx, req, group, id, settings))
        }

        // =====================================================================
        // System Status Tools (`/wc/v3/system_status/tools[/{id}]`)
        // =====================================================================
        ["system_status", "tools"] if req.method == "GET" => {
            Some(json_ok(200, system_status_tools_catalog()))
        }
        ["system_status", "tools", tool_id] if matches!(req.method.as_str(), "PUT" | "POST") => {
            Some(handle_run_system_status_tool(cx, req, tool_id))
        }

        // =====================================================================
        // Action Scheduler (`/wc/v3/scheduled-actions`)
        // =====================================================================
        ["scheduled-actions"] if req.method == "GET" => {
            Some(handle_list_scheduled_actions(cx, req))
        }
        ["scheduled-actions"] if req.method == "POST" => {
            Some(handle_create_scheduled_action(cx, req))
        }
        ["scheduled-actions", id_str] if req.method == "GET" => {
            Some(handle_get_scheduled_action(cx, id_str))
        }
        ["scheduled-actions", id_str] if req.method == "DELETE" => {
            Some(handle_delete_scheduled_action(cx, id_str))
        }
        ["scheduled-actions", id_str, "run"] if req.method == "POST" => {
            Some(handle_run_scheduled_action(cx, id_str))
        }

        _ => None,
    }
}

// =============================================================================
// Batch APIs
// =============================================================================

fn handle_products_batch<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let cats = match list_categories(cx) {
        Ok(c) => c,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };

    let mut created_out = Vec::new();
    if let Some(arr) = body.get("create").and_then(JsonValue::as_array) {
        for item in arr {
            let prod = product_from_json(item, Product::default(), &settings.currency);
            match create_product(cx, prod) {
                Ok(created) => {
                    if let Some(tag_ids) = extract_id_list(item, "tags") {
                        let _ = set_product_tags(cx, created.id, &tag_ids);
                    }
                    if item.get("grouped_products").is_some() {
                        let _ =
                            set_product_relations(cx, created.id, "grouped", &created.grouped_ids);
                    }
                    let j = product_to_wc_json(&created, site_url, settings, &cats);
                    crate::webhooks::dispatch_event(cx, "product.created", &j);
                    created_out.push(j);
                }
                Err(e) => created_out.push(json!({
                    "id": 0,
                    "error": { "code": "woocommerce_rest_product_invalid", "message": e }
                })),
            }
        }
    }

    let mut updated_out = Vec::new();
    if let Some(arr) = body.get("update").and_then(JsonValue::as_array) {
        for item in arr {
            let id = json_i64(item, "id").unwrap_or(0);
            match get_product(cx, id) {
                Ok(Some(existing)) => {
                    let next = product_from_json(item, existing, &settings.currency);
                    match update_product(cx, next) {
                        Ok(updated) => {
                            if let Some(tag_ids) = extract_id_list(item, "tags") {
                                let _ = set_product_tags(cx, updated.id, &tag_ids);
                            }
                            if item.get("grouped_products").is_some() {
                                let _ = set_product_relations(
                                    cx,
                                    updated.id,
                                    "grouped",
                                    &updated.grouped_ids,
                                );
                            }
                            let j = product_to_wc_json(&updated, site_url, settings, &cats);
                            crate::webhooks::dispatch_event(cx, "product.updated", &j);
                            updated_out.push(j);
                        }
                        Err(e) => updated_out.push(json!({
                            "id": id,
                            "error": { "code": "woocommerce_rest_product_invalid", "message": e }
                        })),
                    }
                }
                Ok(None) => updated_out.push(json!({
                    "id": id,
                    "error": { "code": "woocommerce_rest_product_invalid_id", "message": "Product not found" }
                })),
                Err(e) => updated_out.push(json!({
                    "id": id,
                    "error": { "code": "wprs_commerce_error", "message": e }
                })),
            }
        }
    }

    let force = req
        .query_str("force")
        .map(|s| s == "true" || s == "1")
        .or_else(|| json_bool(&body, "force"))
        .unwrap_or(true);
    let mut deleted_out = Vec::new();
    if let Some(arr) = body.get("delete").and_then(JsonValue::as_array) {
        for item in arr {
            let Some(id) = extract_delete_id(item) else {
                deleted_out.push(json!({
                    "id": 0,
                    "error": { "code": "rest_invalid_param", "message": "Invalid product ID" }
                }));
                continue;
            };
            match delete_product(cx, id, force) {
                Ok(true) => deleted_out.push(json!({"id": id, "deleted": true, "force": force})),
                Ok(false) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "woocommerce_rest_product_invalid_id", "message": "Product not found" }
                })),
                Err(e) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "wprs_commerce_error", "message": e }
                })),
            }
        }
    }

    json_ok(
        200,
        json!({
            "create": created_out,
            "update": updated_out,
            "delete": deleted_out,
        }),
    )
}

fn handle_orders_batch<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };

    let mut created_out = Vec::new();
    if let Some(arr) = body.get("create").and_then(JsonValue::as_array) {
        for item in arr {
            let billing: Address = item
                .get("billing")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let shipping: Address = item
                .get("shipping")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let pm = json_str(item, "payment_method").unwrap_or_else(|| "cod".into());
            let status = json_str(item, "status").unwrap_or_default();
            let note = json_str(item, "customer_note").unwrap_or_default();
            let mut line_items = Vec::new();
            if let Some(lis) = item.get("line_items").and_then(JsonValue::as_array) {
                for li in lis {
                    let pid = json_i64(li, "product_id").unwrap_or(0);
                    let vid = json_i64(li, "variation_id").unwrap_or(0);
                    let qty = json_i64(li, "quantity").unwrap_or(1) as i32;
                    if pid > 0 {
                        line_items.push((pid, vid, qty));
                    }
                }
            }
            match create_order_direct(cx, billing, shipping, &pm, &status, line_items, &note) {
                Ok(order) => created_out.push(order_to_wc_json(&order, settings)),
                Err(e) => created_out.push(json!({
                    "id": 0,
                    "error": { "code": "woocommerce_rest_order_invalid", "message": e }
                })),
            }
        }
    }

    let mut updated_out = Vec::new();
    if let Some(arr) = body.get("update").and_then(JsonValue::as_array) {
        for item in arr {
            let id = json_i64(item, "id").unwrap_or(0);
            let status = json_str(item, "status").unwrap_or_default();
            if status.is_empty() {
                match get_order(cx, id) {
                    Ok(Some(o)) => updated_out.push(order_to_wc_json(&o, settings)),
                    Ok(None) => updated_out.push(json!({
                        "id": id,
                        "error": { "code": "woocommerce_rest_shop_order_invalid_id", "message": "Order not found" }
                    })),
                    Err(e) => updated_out.push(json!({
                        "id": id,
                        "error": { "code": "wprs_commerce_error", "message": e }
                    })),
                }
            } else {
                match update_order_status(cx, id, &status, None, "REST API Batch") {
                    Ok(o) => updated_out.push(order_to_wc_json(&o, settings)),
                    Err(e) => updated_out.push(json!({
                        "id": id,
                        "error": { "code": "woocommerce_rest_order_invalid", "message": e }
                    })),
                }
            }
        }
    }

    let mut deleted_out = Vec::new();
    if let Some(arr) = body.get("delete").and_then(JsonValue::as_array) {
        for item in arr {
            let Some(id) = extract_delete_id(item) else {
                deleted_out.push(json!({
                    "id": 0,
                    "error": { "code": "rest_invalid_param", "message": "Invalid order ID" }
                }));
                continue;
            };
            match delete_order(cx, id) {
                Ok(true) => deleted_out.push(json!({"id": id, "deleted": true})),
                Ok(false) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "woocommerce_rest_shop_order_invalid_id", "message": "Order not found" }
                })),
                Err(e) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "wprs_commerce_error", "message": e }
                })),
            }
        }
    }

    json_ok(
        200,
        json!({
            "create": created_out,
            "update": updated_out,
            "delete": deleted_out,
        }),
    )
}

fn handle_coupons_batch<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };

    let mut created_out = Vec::new();
    if let Some(arr) = body.get("create").and_then(JsonValue::as_array) {
        for item in arr {
            let c = coupon_from_json(item, Coupon::default(), &settings.currency);
            match create_coupon(cx, c) {
                Ok(created) => created_out.push(coupon_to_wc_json(&created, settings)),
                Err(e) => created_out.push(json!({
                    "id": 0,
                    "error": { "code": "woocommerce_rest_coupon_invalid", "message": e }
                })),
            }
        }
    }

    let mut updated_out = Vec::new();
    if let Some(arr) = body.get("update").and_then(JsonValue::as_array) {
        for item in arr {
            let id = json_i64(item, "id").unwrap_or(0);
            match get_coupon(cx, id) {
                Ok(Some(existing)) => {
                    let next = coupon_from_json(item, existing, &settings.currency);
                    match update_coupon(cx, next) {
                        Ok(updated) => updated_out.push(coupon_to_wc_json(&updated, settings)),
                        Err(e) => updated_out.push(json!({
                            "id": id,
                            "error": { "code": "woocommerce_rest_coupon_invalid", "message": e }
                        })),
                    }
                }
                Ok(None) => updated_out.push(json!({
                    "id": id,
                    "error": { "code": "woocommerce_rest_coupon_invalid_id", "message": "Coupon not found" }
                })),
                Err(e) => updated_out.push(json!({
                    "id": id,
                    "error": { "code": "wprs_commerce_error", "message": e }
                })),
            }
        }
    }

    let mut deleted_out = Vec::new();
    if let Some(arr) = body.get("delete").and_then(JsonValue::as_array) {
        for item in arr {
            let Some(id) = extract_delete_id(item) else {
                deleted_out.push(json!({
                    "id": 0,
                    "error": { "code": "rest_invalid_param", "message": "Invalid coupon ID" }
                }));
                continue;
            };
            match delete_coupon(cx, id) {
                Ok(true) => deleted_out.push(json!({"id": id, "deleted": true})),
                Ok(false) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "woocommerce_rest_coupon_invalid_id", "message": "Coupon not found" }
                })),
                Err(e) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "wprs_commerce_error", "message": e }
                })),
            }
        }
    }

    json_ok(
        200,
        json!({
            "create": created_out,
            "update": updated_out,
            "delete": deleted_out,
        }),
    )
}

fn handle_customers_batch<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> PluginRestResponse {
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };

    let mut created_out = Vec::new();
    if let Some(arr) = body.get("create").and_then(JsonValue::as_array) {
        for item in arr {
            let profile = customer_from_json(item, CustomerProfile::default());
            let password = json_str(item, "password");
            match create_customer(cx, profile, password.as_deref()) {
                Ok(created) => {
                    let j = customer_to_wc_json(&created);
                    crate::webhooks::dispatch_event(cx, "customer.created", &j);
                    created_out.push(j);
                }
                Err(e) => created_out.push(json!({
                    "id": 0,
                    "error": { "code": "woocommerce_rest_customer_invalid", "message": e }
                })),
            }
        }
    }

    let mut updated_out = Vec::new();
    if let Some(arr) = body.get("update").and_then(JsonValue::as_array) {
        for item in arr {
            let id = json_i64(item, "id").unwrap_or(0);
            match get_customer(cx, id) {
                Ok(Some(existing)) => {
                    let next = customer_from_json(item, existing);
                    match update_customer(cx, next) {
                        Ok(updated) => {
                            let j = customer_to_wc_json(&updated);
                            crate::webhooks::dispatch_event(cx, "customer.updated", &j);
                            updated_out.push(j);
                        }
                        Err(e) => updated_out.push(json!({
                            "id": id,
                            "error": { "code": "woocommerce_rest_customer_invalid", "message": e }
                        })),
                    }
                }
                Ok(None) => updated_out.push(json!({
                    "id": id,
                    "error": { "code": "woocommerce_rest_invalid_id", "message": "Customer not found" }
                })),
                Err(e) => updated_out.push(json!({
                    "id": id,
                    "error": { "code": "wprs_commerce_error", "message": e }
                })),
            }
        }
    }

    let mut deleted_out = Vec::new();
    if let Some(arr) = body.get("delete").and_then(JsonValue::as_array) {
        for item in arr {
            let Some(id) = extract_delete_id(item) else {
                deleted_out.push(json!({
                    "id": 0,
                    "error": { "code": "rest_invalid_param", "message": "Invalid customer ID" }
                }));
                continue;
            };
            match delete_customer(cx, id) {
                Ok(true) => deleted_out.push(json!({"id": id, "deleted": true})),
                Ok(false) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "woocommerce_rest_invalid_id", "message": "Customer not found" }
                })),
                Err(e) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "wprs_commerce_error", "message": e }
                })),
            }
        }
    }

    json_ok(
        200,
        json!({
            "create": created_out,
            "update": updated_out,
            "delete": deleted_out,
        }),
    )
}

fn handle_categories_batch<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> PluginRestResponse {
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };

    let mut created_out = Vec::new();
    if let Some(arr) = body.get("create").and_then(JsonValue::as_array) {
        for item in arr {
            let cat = ProductCategory {
                name: json_str(item, "name").unwrap_or_default(),
                slug: json_str(item, "slug").unwrap_or_default(),
                parent_id: json_i64(item, "parent").unwrap_or(0),
                description: json_str(item, "description").unwrap_or_default(),
                image_url: item
                    .pointer("/image/src")
                    .and_then(JsonValue::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                display_order: json_i64(item, "menu_order").unwrap_or(0) as i32,
                ..Default::default()
            };
            match create_category(cx, cat) {
                Ok(created) => created_out.push(category_to_wc_json(&created)),
                Err(e) => created_out.push(json!({
                    "id": 0,
                    "error": { "code": "woocommerce_rest_category_invalid", "message": e }
                })),
            }
        }
    }

    let mut deleted_out = Vec::new();
    if let Some(arr) = body.get("delete").and_then(JsonValue::as_array) {
        for item in arr {
            let Some(id) = extract_delete_id(item) else {
                deleted_out.push(json!({
                    "id": 0,
                    "error": { "code": "rest_invalid_param", "message": "Invalid category ID" }
                }));
                continue;
            };
            match delete_category(cx, id) {
                Ok(true) => deleted_out.push(json!({"id": id, "deleted": true})),
                Ok(false) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "woocommerce_rest_term_invalid", "message": "Category not found" }
                })),
                Err(e) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "wprs_commerce_error", "message": e }
                })),
            }
        }
    }

    json_ok(
        200,
        json!({
            "create": created_out,
            "update": [],
            "delete": deleted_out,
        }),
    )
}

fn handle_tags_batch<C: PluginHost>(cx: &mut C, req: &PluginRestRequest) -> PluginRestResponse {
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };

    let mut created_out = Vec::new();
    if let Some(arr) = body.get("create").and_then(JsonValue::as_array) {
        for item in arr {
            let tag = ProductTag {
                id: 0,
                name: json_str(item, "name").unwrap_or_default(),
                slug: json_str(item, "slug").unwrap_or_default(),
                description: json_str(item, "description").unwrap_or_default(),
                count: 0,
            };
            match create_tag(cx, tag) {
                Ok(created) => created_out.push(tag_to_wc_json(&created)),
                Err(e) => created_out.push(json!({
                    "id": 0,
                    "error": { "code": "woocommerce_rest_term_invalid", "message": e }
                })),
            }
        }
    }

    let mut deleted_out = Vec::new();
    if let Some(arr) = body.get("delete").and_then(JsonValue::as_array) {
        for item in arr {
            let Some(id) = extract_delete_id(item) else {
                deleted_out.push(json!({
                    "id": 0,
                    "error": { "code": "rest_invalid_param", "message": "Invalid tag ID" }
                }));
                continue;
            };
            match delete_tag(cx, id) {
                Ok(true) => deleted_out.push(json!({"id": id, "deleted": true})),
                Ok(false) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "woocommerce_rest_term_invalid", "message": "Tag not found" }
                })),
                Err(e) => deleted_out.push(json!({
                    "id": id,
                    "error": { "code": "wprs_commerce_error", "message": e }
                })),
            }
        }
    }

    json_ok(
        200,
        json!({
            "create": created_out,
            "update": [],
            "delete": deleted_out,
        }),
    )
}

// =============================================================================
// Product Helpers: Variation Generation & Product Duplication
// =============================================================================

fn handle_generate_variations<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    id_str: &str,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let Ok(id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid product ID");
    };
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let product = match get_product(cx, id) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return json_err(
                404,
                "woocommerce_rest_product_invalid_id",
                "Product not found",
            );
        }
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let default_price_cents = json_i64(&body, "default_regular_price_cents")
        .or_else(|| {
            json_str(&body, "default_price")
                .or_else(|| json_str(&body, "regular_price"))
                .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
        })
        .unwrap_or(product.regular_price_cents);

    match generate_variations_from_attributes(cx, id, default_price_cents) {
        Ok(vars) => {
            let arr: Vec<JsonValue> = vars
                .iter()
                .map(|v| variation_to_wc_json(v, settings))
                .collect();
            json_ok(
                200,
                json!({
                    "product_id": id,
                    "created": arr.len(),
                    "variations": arr,
                }),
            )
        }
        Err(e) => json_err(400, "woocommerce_rest_variation_error", &e),
    }
}

fn handle_duplicate_product<C: PluginHost>(
    cx: &mut C,
    id_str: &str,
    settings: &CommerceSettings,
    site_url: &str,
) -> PluginRestResponse {
    let Ok(id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid product ID");
    };
    match (duplicate_product(cx, id), list_categories(cx)) {
        (Ok(dup), Ok(cats)) => {
            let j = product_to_wc_json(&dup, site_url, settings, &cats);
            crate::webhooks::dispatch_event(cx, "product.created", &j);
            json_ok(201, j)
        }
        (Err(e), _) if e.to_ascii_lowercase().contains("not found") => {
            json_err(404, "woocommerce_rest_product_invalid_id", &e)
        }
        (Err(e), _) | (_, Err(e)) => json_err(400, "wprs_commerce_error", &e),
    }
}

// =============================================================================
// Customers CRUD
// =============================================================================

fn handle_list_customers<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let search = req
        .query_str("search")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let email_filter = req
        .query_str("email")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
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

    // Load all saved customer profiles (paged in batches of 100 so none are dropped).
    let mut profiles = Vec::new();
    let mut fetch_page = 1usize;
    loop {
        match list_customer_profiles(cx, None, fetch_page, 100) {
            Ok((batch, total)) => {
                let count = batch.len();
                profiles.extend(batch);
                if count < 100 || (profiles.len() as i64) >= total {
                    break;
                }
                fetch_page += 1;
            }
            Err(e) => return json_err(500, "wprs_commerce_error", &e),
        }
    }

    // Load order-derived summaries and index by lowercase email.
    let order_summaries = match list_customers(cx) {
        Ok(list) => list,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let mut by_email: HashMap<String, CustomerSummary> = order_summaries
        .into_iter()
        .map(|s| (s.email.to_ascii_lowercase(), s))
        .collect();

    let mut merged: Vec<JsonValue> = Vec::with_capacity(profiles.len() + by_email.len());

    // 1. Registered / profile customers enriched with order metrics.
    for prof in profiles {
        let key = prof.email.to_ascii_lowercase();
        let summary = by_email.remove(&key);
        let mut obj = customer_to_wc_json(&prof);
        if let Some(map) = obj.as_object_mut() {
            let (orders_count, total_spent_cents, last_order_at) = match summary {
                Some(s) => (s.orders_count, s.total_spent_cents, s.last_order_at),
                None => (0, 0, String::new()),
            };
            map.insert("is_paying_customer".into(), json!(orders_count > 0));
            map.insert("orders_count".into(), json!(orders_count));
            map.insert(
                "total_spent".into(),
                json!(cents_to_decimal_str(total_spent_cents, &settings.currency)),
            );
            map.insert("total_spent_cents".into(), json!(total_spent_cents));
            if !last_order_at.is_empty() {
                map.insert("last_order_at".into(), json!(last_order_at));
            }
        }
        merged.push(obj);
    }

    // 2. Remaining order-derived guest customers sorted by total_spent_cents DESC.
    let mut remaining: Vec<CustomerSummary> = by_email.into_values().collect();
    remaining.sort_by_key(|a| std::cmp::Reverse(a.total_spent_cents));
    for s in remaining {
        let mut parts = s.name.splitn(2, char::is_whitespace);
        let first_name = parts.next().unwrap_or("").trim().to_owned();
        let last_name = parts.next().unwrap_or("").trim().to_owned();
        merged.push(json!({
            "id": 0,
            "user_id": s.customer_id,
            "email": s.email,
            "first_name": first_name,
            "last_name": last_name,
            "name": s.name,
            "role": "customer",
            "username": "",
            "billing": {
                "first_name": first_name,
                "last_name": last_name,
                "city": s.city,
                "country": s.country,
                "email": s.email,
            },
            "shipping": {},
            "is_paying_customer": s.orders_count > 0,
            "orders_count": s.orders_count,
            "total_spent": cents_to_decimal_str(s.total_spent_cents, &settings.currency),
            "total_spent_cents": s.total_spent_cents,
            "last_order_at": s.last_order_at,
        }));
    }

    // Apply optional email & search filters.
    if email_filter.is_some() || search.is_some() {
        merged.retain(|item| {
            let email = item
                .get("email")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if let Some(ref ef) = email_filter
                && email != *ef
            {
                return false;
            }
            if let Some(ref q) = search {
                let first = item
                    .get("first_name")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let last = item
                    .get("last_name")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let uname = item
                    .get("username")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let city = item
                    .pointer("/billing/city")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !email.contains(q)
                    && !first.contains(q)
                    && !last.contains(q)
                    && !uname.contains(q)
                    && !city.contains(q)
                {
                    return false;
                }
            }
            true
        });
    }

    let total = merged.len() as i64;
    let start = (page - 1).saturating_mul(per_page);
    let page_items: Vec<JsonValue> = if start >= merged.len() {
        Vec::new()
    } else {
        merged.into_iter().skip(start).take(per_page).collect()
    };
    json_list_paged(JsonValue::Array(page_items), total, per_page)
}

fn handle_create_customer<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> PluginRestResponse {
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let profile = customer_from_json(&body, CustomerProfile::default());
    let password = json_str(&body, "password");
    match create_customer(cx, profile, password.as_deref()) {
        Ok(created) => {
            let j = customer_to_wc_json(&created);
            crate::webhooks::dispatch_event(cx, "customer.created", &j);
            json_ok(201, j)
        }
        Err(e) => json_err(400, "woocommerce_rest_customer_invalid", &e),
    }
}

fn handle_get_customer<C: PluginHost>(cx: &mut C, id_str: &str) -> PluginRestResponse {
    let Ok(id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid customer ID");
    };
    match get_customer(cx, id) {
        Ok(Some(c)) => json_ok(200, customer_to_wc_json(&c)),
        Ok(None) => json_err(404, "woocommerce_rest_invalid_id", "Customer not found"),
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

fn handle_update_customer<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    id_str: &str,
) -> PluginRestResponse {
    let Ok(id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid customer ID");
    };
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let existing = match get_customer(cx, id) {
        Ok(Some(c)) => c,
        Ok(None) => {
            return json_err(404, "woocommerce_rest_invalid_id", "Customer not found");
        }
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let next = customer_from_json(&body, existing);
    match update_customer(cx, next) {
        Ok(updated) => {
            let j = customer_to_wc_json(&updated);
            crate::webhooks::dispatch_event(cx, "customer.updated", &j);
            json_ok(200, j)
        }
        Err(e) => json_err(400, "woocommerce_rest_customer_invalid", &e),
    }
}

fn handle_delete_customer<C: PluginHost>(cx: &mut C, id_str: &str) -> PluginRestResponse {
    let Ok(id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid customer ID");
    };
    match delete_customer(cx, id) {
        Ok(true) => json_ok(200, json!({"deleted": true, "id": id})),
        Ok(false) => json_err(404, "woocommerce_rest_invalid_id", "Customer not found"),
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

fn handle_customer_downloads<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    id_str: &str,
    site_url: &str,
) -> PluginRestResponse {
    let Ok(id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid customer ID");
    };
    if id < 0 {
        return json_err(400, "rest_invalid_param", "Invalid customer ID");
    }
    let query_email = req.query_str("email").filter(|s| !s.trim().is_empty());
    let (user_id, email) = match get_customer(cx, id) {
        Ok(Some(profile)) => (profile.user_id, Some(profile.email)),
        Ok(None) => {
            let p = cx.host_table_prefix();
            let by_uid = cx
                .host_db_query(&format!(
                    "SELECT email FROM {p}wc_customer_profiles WHERE user_id = {id} LIMIT 1"
                ))
                .ok()
                .and_then(|rows| rows.first().map(|r| row_str(r, "email")))
                .filter(|s| !s.is_empty());
            (id as u64, by_uid.or(query_email))
        }
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let now = cx.host_unix_time();
    match crate::downloads::list_downloads_for_customer(cx, user_id, email.as_deref()) {
        Ok(perms) => {
            let arr: Vec<JsonValue> = perms
                .iter()
                .filter(|d| !d.is_expired(now) && d.has_downloads_left())
                .map(|d| crate::downloads::permission_to_wc_json(d, site_url))
                .collect();
            json_ok(200, JsonValue::Array(arr))
        }
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

fn customer_from_json(body: &JsonValue, mut c: CustomerProfile) -> CustomerProfile {
    if let Some(v) = json_str(body, "email") {
        c.email = v;
    }
    if let Some(v) = json_str(body, "first_name") {
        c.first_name = v;
    }
    if let Some(v) = json_str(body, "last_name") {
        c.last_name = v;
    }
    if let Some(v) = json_str(body, "username") {
        c.username = v;
    }
    if let Some(v) = json_i64(body, "user_id")
        && v >= 0
    {
        c.user_id = v as u64;
    }
    if let Some(v) = json_str(body, "stripe_customer_id") {
        c.stripe_customer_id = v;
    }
    if let Some(v) = json_str(body, "stripe_payment_method_id") {
        c.stripe_payment_method_id = v;
    }
    if let Some(b) = body.get("billing")
        && let Ok(addr) = serde_json::from_value::<Address>(b.clone())
    {
        c.billing = addr;
    }
    if let Some(s) = body.get("shipping")
        && let Ok(addr) = serde_json::from_value::<Address>(s.clone())
    {
        c.shipping = addr;
    }
    c
}

// =============================================================================
// Tax Classes (`/wc/v3/taxes/classes`)
// =============================================================================

fn handle_list_tax_classes(settings: &CommerceSettings) -> PluginRestResponse {
    let arr: Vec<JsonValue> = list_tax_classes(settings)
        .into_iter()
        .map(|(slug, name)| {
            if slug.is_empty() {
                json!({
                    "slug": "standard",
                    "name": "Standard rate",
                })
            } else {
                json!({
                    "slug": slug,
                    "name": name,
                })
            }
        })
        .collect();
    json_ok(200, JsonValue::Array(arr))
}

fn handle_create_tax_class<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let raw_name = json_str(&body, "name").unwrap_or_default();
    let name = raw_name.trim();
    if name.is_empty() {
        return json_err(
            400,
            "woocommerce_rest_tax_class_invalid",
            "Tax class name is required",
        );
    }
    let slug = slugify(name);
    if slug == "standard"
        || list_tax_classes(settings)
            .iter()
            .any(|(existing_slug, _)| existing_slug == &slug)
    {
        return json_err(
            400,
            "woocommerce_rest_tax_class_exists",
            "Tax class already exists",
        );
    }
    let mut next = settings.clone();
    next.additional_tax_classes.push(name.to_owned());
    match save_settings(cx, &next) {
        Ok(()) => json_ok(201, json!({ "slug": slug, "name": name })),
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

fn handle_delete_tax_class<C: PluginHost>(
    cx: &mut C,
    slug: &str,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let target = slug.trim().to_ascii_lowercase();
    if target.is_empty() || target == "standard" {
        return json_err(
            400,
            "woocommerce_rest_cannot_delete",
            "Cannot delete the standard tax class",
        );
    }
    let mut next = settings.clone();
    let Some(pos) = next
        .additional_tax_classes
        .iter()
        .position(|raw| slugify(raw) == target || raw.trim().eq_ignore_ascii_case(&target))
    else {
        return json_err(
            404,
            "woocommerce_rest_tax_class_invalid",
            "Tax class not found",
        );
    };
    let removed_name = next.additional_tax_classes.remove(pos);
    match save_settings(cx, &next) {
        Ok(()) => json_ok(
            200,
            json!({
                "slug": target,
                "name": removed_name,
                "deleted": true,
            }),
        ),
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

// =============================================================================
// Shipping Zone Locations & Methods Helpers
// =============================================================================

fn zone_locations_json(
    countries: &[String],
    states: &[String],
    postcodes: &[String],
) -> Vec<JsonValue> {
    let mut out = Vec::with_capacity(countries.len() + states.len() + postcodes.len());
    for c in countries {
        out.push(json!({ "code": c, "type": "country" }));
    }
    for s in states {
        out.push(json!({ "code": s, "type": "state" }));
    }
    for pc in postcodes {
        out.push(json!({ "code": pc, "type": "postcode" }));
    }
    out
}

fn handle_get_zone_locations<C: PluginHost>(cx: &mut C, id_str: &str) -> PluginRestResponse {
    let Ok(zone_id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid zone ID");
    };
    match get_shipping_zone(cx, zone_id) {
        Ok(Some(zone)) => json_ok(
            200,
            JsonValue::Array(zone_locations_json(
                &zone.countries,
                &zone.states,
                &zone.postcodes,
            )),
        ),
        Ok(None) => json_err(
            404,
            "woocommerce_rest_zone_invalid_id",
            "Shipping zone not found",
        ),
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

fn handle_update_zone_locations<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    id_str: &str,
) -> PluginRestResponse {
    let Ok(zone_id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid zone ID");
    };
    match get_shipping_zone(cx, zone_id) {
        Ok(Some(_)) => {}
        Ok(None) => {
            return json_err(
                404,
                "woocommerce_rest_zone_invalid_id",
                "Shipping zone not found",
            );
        }
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    }
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let Some(items) = body
        .as_array()
        .or_else(|| body.get("locations").and_then(JsonValue::as_array))
    else {
        return json_err(
            400,
            "rest_invalid_param",
            "Expected a JSON array of location objects ({ code, type })",
        );
    };

    let mut countries: Vec<String> = Vec::new();
    let mut states: Vec<String> = Vec::new();
    let mut postcodes: Vec<String> = Vec::new();
    for loc in items {
        let code = json_str(loc, "code")
            .unwrap_or_default()
            .trim()
            .to_ascii_uppercase();
        if code.is_empty() {
            continue;
        }
        let loc_type = json_str(loc, "type")
            .unwrap_or_else(|| "country".into())
            .trim()
            .to_ascii_lowercase();
        match loc_type.as_str() {
            "country" | "continent" if !countries.contains(&code) => {
                countries.push(code);
            }
            "state" if !states.contains(&code) => {
                states.push(code);
            }
            "postcode" if !postcodes.contains(&code) => {
                postcodes.push(code);
            }
            _ => {}
        }
    }

    let countries_json = serde_json::to_string(&countries).unwrap_or_else(|_| "[]".into());
    let states_json = serde_json::to_string(&states).unwrap_or_else(|_| "[]".into());
    let postcodes_json = serde_json::to_string(&postcodes).unwrap_or_else(|_| "[]".into());
    let p = cx.host_table_prefix();
    let sql = format!(
        "UPDATE {p}wc_shipping_zones SET countries_json = {c}, states_json = {s}, postcodes_json = {pc} WHERE id = {zone_id}",
        c = sql_str(cx, &countries_json),
        s = sql_str(cx, &states_json),
        pc = sql_str(cx, &postcodes_json),
    );
    if let Err(e) = cx.host_db_execute(&sql) {
        return json_err(500, "wprs_commerce_error", &e);
    }
    json_ok(
        200,
        JsonValue::Array(zone_locations_json(&countries, &states, &postcodes)),
    )
}

fn shipping_method_to_wc_json(m: &ShippingMethod, settings: &CommerceSettings) -> JsonValue {
    let cost = cents_to_decimal_str(m.cost_cents, &settings.currency);
    let min_amount = cents_to_decimal_str(m.min_order_cents, &settings.currency);
    let method_title = match m.method_type.as_str() {
        "free_shipping" => "Free shipping",
        "local_pickup" => "Local pickup",
        _ => "Flat rate",
    };
    let effective_cost_setting = if m.cost_formula.trim().is_empty() {
        cost.clone()
    } else {
        m.cost_formula.clone()
    };
    json!({
        "id": m.id,
        "instance_id": m.id,
        "zone_id": m.zone_id,
        "method_id": m.method_type,
        "method_title": method_title,
        "title": m.title,
        "order": m.sort_order,
        "enabled": m.enabled,
        "cost": cost,
        "cost_formula": m.cost_formula,
        "class_costs": m.class_costs,
        "min_amount": min_amount,
        "taxable": m.taxable,
        "settings": {
            "title": { "id": "title", "value": m.title },
            "cost": { "id": "cost", "value": effective_cost_setting },
            "cost_formula": { "id": "cost_formula", "value": m.cost_formula },
            "class_costs": { "id": "class_costs", "value": m.class_costs },
            "min_amount": { "id": "min_amount", "value": min_amount },
            "tax_status": { "id": "tax_status", "value": if m.taxable { "taxable" } else { "none" } },
        }
    })
}

fn extract_setting_str(body: &JsonValue, key: &str) -> Option<String> {
    json_str(body, key).or_else(|| {
        body.get("settings")
            .and_then(|s| s.get(key))
            .and_then(|x| val_to_string(x).or_else(|| x.get("value").and_then(val_to_string)))
    })
}

fn extract_setting_bool(body: &JsonValue, key: &str) -> Option<bool> {
    json_bool(body, key).or_else(|| {
        body.get("settings")
            .and_then(|s| s.get(key))
            .and_then(|x| val_to_bool(x).or_else(|| x.get("value").and_then(val_to_bool)))
    })
}

fn looks_like_formula(raw: &str) -> bool {
    raw.contains('[')
        || raw.contains('+')
        || raw.contains('*')
        || raw.contains('/')
        || raw.contains('(')
}

fn shipping_method_from_json(
    body: &JsonValue,
    mut m: ShippingMethod,
    currency: &str,
) -> ShippingMethod {
    if let Some(v) = json_str(body, "method_id").or_else(|| json_str(body, "method_type")) {
        m.method_type = v;
    }
    if let Some(v) = extract_setting_str(body, "title") {
        m.title = v;
    }
    if let Some(formula) = extract_setting_str(body, "cost_formula") {
        m.cost_formula = formula.trim().to_owned();
    }
    if let Some(cents) = json_i64(body, "cost_cents") {
        m.cost_cents = cents;
    } else if let Some(s) = extract_setting_str(body, "cost") {
        let trimmed = s.trim();
        if looks_like_formula(trimmed) {
            if extract_setting_str(body, "cost_formula").is_none() {
                m.cost_formula = trimmed.to_owned();
            }
        } else if let Some(cents) = parse_decimal_to_cents(trimmed, currency) {
            m.cost_cents = cents;
        }
    }
    if let Some(cc_obj) = body
        .get("class_costs")
        .or_else(|| body.pointer("/settings/class_costs/value"))
        .or_else(|| body.pointer("/settings/class_costs"))
        .and_then(JsonValue::as_object)
    {
        let mut parsed = HashMap::new();
        for (k, v) in cc_obj {
            if let Some(val) = val_to_string(v)
                && !val.trim().is_empty()
            {
                parsed.insert(k.trim().to_ascii_lowercase(), val.trim().to_owned());
            }
        }
        m.class_costs = parsed;
    }
    if let Some(settings_obj) = body.get("settings").and_then(JsonValue::as_object) {
        for (k, v) in settings_obj {
            if let Some(slug) = k.strip_prefix("class_cost_")
                && let Some(val) =
                    val_to_string(v).or_else(|| v.get("value").and_then(val_to_string))
            {
                let trimmed = val.trim();
                if trimmed.is_empty() {
                    m.class_costs.remove(slug);
                } else {
                    m.class_costs
                        .insert(slug.to_ascii_lowercase(), trimmed.to_owned());
                }
            } else if k == "no_class_cost"
                && let Some(val) =
                    val_to_string(v).or_else(|| v.get("value").and_then(val_to_string))
            {
                let trimmed = val.trim();
                if trimmed.is_empty() {
                    m.class_costs.remove("no_class");
                } else {
                    m.class_costs.insert("no_class".into(), trimmed.to_owned());
                }
            }
        }
    }
    if let Some(cents) = json_i64(body, "min_order_cents") {
        m.min_order_cents = cents;
    } else if let Some(s) =
        extract_setting_str(body, "min_amount").or_else(|| json_str(body, "min_order"))
        && let Some(cents) = parse_decimal_to_cents(&s, currency)
    {
        m.min_order_cents = cents;
    }
    if let Some(v) = json_bool(body, "taxable") {
        m.taxable = v;
    } else if let Some(ts) = extract_setting_str(body, "tax_status") {
        m.taxable = !ts.eq_ignore_ascii_case("none");
    }
    if let Some(v) = json_bool(body, "enabled") {
        m.enabled = v;
    }
    if let Some(v) = json_i64(body, "order").or_else(|| json_i64(body, "sort_order")) {
        m.sort_order = v as i32;
    }
    m
}

// =============================================================================
// Payment Gateways CRUD & Inbound Provider Webhooks (Square, BTCPay)
// =============================================================================

fn mask_secret(raw: &str) -> &'static str {
    if raw.is_empty() {
        ""
    } else {
        "••••••••"
    }
}

fn gateway_detail_wc_json(g: &PaymentGatewayInfo, s: &CommerceSettings) -> JsonValue {
    let mut base = gateway_to_wc_json(g);
    let extra_settings = match g.id.as_str() {
        "bacs" => json!({
            "title": { "id": "title", "value": s.bacs_title },
            "description": { "id": "description", "value": s.bacs_description },
            "instructions": { "id": "instructions", "value": s.bacs_instructions },
        }),
        "cheque" => json!({
            "title": { "id": "title", "value": s.cheque_title },
            "description": { "id": "description", "value": s.cheque_description },
            "instructions": { "id": "instructions", "value": s.cheque_instructions },
        }),
        "cod" => json!({
            "title": { "id": "title", "value": s.cod_title },
            "description": { "id": "description", "value": s.cod_description },
            "instructions": { "id": "instructions", "value": s.cod_instructions },
        }),
        "stripe" => json!({
            "title": { "id": "title", "value": s.stripe_title },
            "description": { "id": "description", "value": s.stripe_description },
            "testmode": { "id": "testmode", "value": yn(s.stripe_test_mode) },
            "embedded_checkout": { "id": "embedded_checkout", "value": yn(s.stripe_embedded_checkout) },
            "publishable_key": { "id": "publishable_key", "value": s.stripe_publishable_key },
            "secret_key": { "id": "secret_key", "value": mask_secret(&s.stripe_secret_key) },
            "webhook_secret": { "id": "webhook_secret", "value": mask_secret(&s.stripe_webhook_secret) },
        }),
        "paypal" => json!({
            "title": { "id": "title", "value": s.paypal_title },
            "description": { "id": "description", "value": s.paypal_description },
            "sandbox": { "id": "sandbox", "value": yn(s.paypal_sandbox) },
            "client_id": { "id": "client_id", "value": s.paypal_client_id },
            "client_secret": { "id": "client_secret", "value": mask_secret(&s.paypal_client_secret) },
        }),
        "square" => json!({
            "title": { "id": "title", "value": s.square_title },
            "description": { "id": "description", "value": s.square_description },
            "sandbox": { "id": "sandbox", "value": yn(s.square_sandbox) },
            "location_id": { "id": "location_id", "value": s.square_location_id },
            "access_token": { "id": "access_token", "value": mask_secret(&s.square_access_token) },
            "webhook_signature_key": { "id": "webhook_signature_key", "value": mask_secret(&s.square_webhook_signature_key) },
        }),
        "afterpay" => json!({
            "title": { "id": "title", "value": s.afterpay_title },
            "description": { "id": "description", "value": s.afterpay_description },
            "sandbox": { "id": "sandbox", "value": yn(s.afterpay_sandbox) },
            "merchant_id": { "id": "merchant_id", "value": s.afterpay_merchant_id },
            "secret_key": { "id": "secret_key", "value": mask_secret(&s.afterpay_secret_key) },
        }),
        "klarna" => json!({
            "title": { "id": "title", "value": s.klarna_title },
            "description": { "id": "description", "value": s.klarna_description },
            "sandbox": { "id": "sandbox", "value": yn(s.klarna_sandbox) },
            "username": { "id": "username", "value": s.klarna_username },
            "password": { "id": "password", "value": mask_secret(&s.klarna_password) },
            "region": { "id": "region", "value": s.klarna_region },
        }),
        "mollie" => json!({
            "title": { "id": "title", "value": s.mollie_title },
            "description": { "id": "description", "value": s.mollie_description },
            "api_key": { "id": "api_key", "value": mask_secret(&s.mollie_api_key) },
        }),
        "btcpay" => json!({
            "title": { "id": "title", "value": s.btcpay_title },
            "description": { "id": "description", "value": s.btcpay_description },
            "server_url": { "id": "server_url", "value": s.btcpay_server_url },
            "store_id": { "id": "store_id", "value": s.btcpay_store_id },
            "api_key": { "id": "api_key", "value": mask_secret(&s.btcpay_api_key) },
            "webhook_secret": { "id": "webhook_secret", "value": mask_secret(&s.btcpay_webhook_secret) },
        }),
        _ => json!({
            "title": { "id": "title", "value": g.title },
            "description": { "id": "description", "value": g.description },
        }),
    };
    if let Some(obj) = base.as_object_mut() {
        obj.insert("settings".into(), extra_settings);
    }
    base
}

fn handle_list_payment_gateways<C: PluginHost>(
    cx: &C,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let arr: Vec<JsonValue> = list_gateways_with_custom(cx, settings)
        .iter()
        .map(|g| gateway_detail_wc_json(g, settings))
        .collect();
    json_ok(200, JsonValue::Array(arr))
}

fn handle_get_payment_gateway<C: PluginHost>(
    cx: &C,
    id: &str,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    match find_gateway_with_custom(cx, settings, id) {
        Some(g) => json_ok(200, gateway_detail_wc_json(&g, settings)),
        None => json_err(
            404,
            "woocommerce_rest_payment_gateway_invalid",
            "Payment gateway not found",
        ),
    }
}

fn handle_update_payment_gateway<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    id: &str,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let mut next = settings.clone();
    let gw_id = id.trim().to_ascii_lowercase();
    let enabled_opt = extract_setting_bool(&body, "enabled");
    let title_opt = extract_setting_str(&body, "title");
    let desc_opt = extract_setting_str(&body, "description");
    let instr_opt = extract_setting_str(&body, "instructions");

    match gw_id.as_str() {
        "bacs" => {
            if let Some(v) = enabled_opt {
                next.bacs_enabled = v;
            }
            if let Some(v) = title_opt {
                next.bacs_title = v;
            }
            if let Some(v) = desc_opt {
                next.bacs_description = v;
            }
            if let Some(v) = instr_opt {
                next.bacs_instructions = v;
            }
        }
        "cheque" => {
            if let Some(v) = enabled_opt {
                next.cheque_enabled = v;
            }
            if let Some(v) = title_opt {
                next.cheque_title = v;
            }
            if let Some(v) = desc_opt {
                next.cheque_description = v;
            }
            if let Some(v) = instr_opt {
                next.cheque_instructions = v;
            }
        }
        "cod" => {
            if let Some(v) = enabled_opt {
                next.cod_enabled = v;
            }
            if let Some(v) = title_opt {
                next.cod_title = v;
            }
            if let Some(v) = desc_opt {
                next.cod_description = v;
            }
            if let Some(v) = instr_opt {
                next.cod_instructions = v;
            }
        }
        "stripe" => {
            if let Some(v) = enabled_opt {
                next.stripe_enabled = v;
            }
            if let Some(v) = title_opt {
                next.stripe_title = v;
            }
            if let Some(v) = desc_opt {
                next.stripe_description = v;
            }
            if let Some(v) = extract_setting_bool(&body, "test_mode")
                .or_else(|| extract_setting_bool(&body, "testmode"))
                .or_else(|| extract_setting_bool(&body, "sandbox"))
            {
                next.stripe_test_mode = v;
            }
            if let Some(v) = extract_setting_bool(&body, "embedded_checkout") {
                next.stripe_embedded_checkout = v;
            }
            if let Some(v) = extract_setting_str(&body, "publishable_key") {
                next.stripe_publishable_key = v;
            }
            if let Some(v) = extract_setting_str(&body, "secret_key") {
                next.stripe_secret_key = v;
            }
            if let Some(v) = extract_setting_str(&body, "webhook_secret") {
                next.stripe_webhook_secret = v;
            }
        }
        "paypal" => {
            if let Some(v) = enabled_opt {
                next.paypal_enabled = v;
            }
            if let Some(v) = title_opt {
                next.paypal_title = v;
            }
            if let Some(v) = desc_opt {
                next.paypal_description = v;
            }
            if let Some(v) = extract_setting_bool(&body, "sandbox")
                .or_else(|| extract_setting_bool(&body, "testmode"))
            {
                next.paypal_sandbox = v;
            }
            if let Some(v) = extract_setting_str(&body, "client_id") {
                next.paypal_client_id = v;
            }
            if let Some(v) = extract_setting_str(&body, "client_secret") {
                next.paypal_client_secret = v;
            }
        }
        "square" => {
            if let Some(v) = enabled_opt {
                next.square_enabled = v;
            }
            if let Some(v) = title_opt {
                next.square_title = v;
            }
            if let Some(v) = desc_opt {
                next.square_description = v;
            }
            if let Some(v) = extract_setting_bool(&body, "sandbox")
                .or_else(|| extract_setting_bool(&body, "testmode"))
            {
                next.square_sandbox = v;
            }
            if let Some(v) = extract_setting_str(&body, "access_token") {
                next.square_access_token = v;
            }
            if let Some(v) = extract_setting_str(&body, "location_id") {
                next.square_location_id = v;
            }
            if let Some(v) = extract_setting_str(&body, "webhook_signature_key") {
                next.square_webhook_signature_key = v;
            }
        }
        "afterpay" => {
            if let Some(v) = enabled_opt {
                next.afterpay_enabled = v;
            }
            if let Some(v) = title_opt {
                next.afterpay_title = v;
            }
            if let Some(v) = desc_opt {
                next.afterpay_description = v;
            }
            if let Some(v) = extract_setting_bool(&body, "sandbox")
                .or_else(|| extract_setting_bool(&body, "testmode"))
            {
                next.afterpay_sandbox = v;
            }
            if let Some(v) = extract_setting_str(&body, "merchant_id") {
                next.afterpay_merchant_id = v;
            }
            if let Some(v) = extract_setting_str(&body, "secret_key") {
                next.afterpay_secret_key = v;
            }
        }
        "klarna" => {
            if let Some(v) = enabled_opt {
                next.klarna_enabled = v;
            }
            if let Some(v) = title_opt {
                next.klarna_title = v;
            }
            if let Some(v) = desc_opt {
                next.klarna_description = v;
            }
            if let Some(v) = extract_setting_bool(&body, "sandbox")
                .or_else(|| extract_setting_bool(&body, "testmode"))
            {
                next.klarna_sandbox = v;
            }
            if let Some(v) = extract_setting_str(&body, "username") {
                next.klarna_username = v;
            }
            if let Some(v) = extract_setting_str(&body, "password") {
                next.klarna_password = v;
            }
            if let Some(v) = extract_setting_str(&body, "region") {
                next.klarna_region = v.trim().to_ascii_uppercase();
            }
        }
        "mollie" => {
            if let Some(v) = enabled_opt {
                next.mollie_enabled = v;
            }
            if let Some(v) = title_opt {
                next.mollie_title = v;
            }
            if let Some(v) = desc_opt {
                next.mollie_description = v;
            }
            if let Some(v) = extract_setting_str(&body, "api_key") {
                next.mollie_api_key = v;
            }
        }
        "btcpay" => {
            if let Some(v) = enabled_opt {
                next.btcpay_enabled = v;
            }
            if let Some(v) = title_opt {
                next.btcpay_title = v;
            }
            if let Some(v) = desc_opt {
                next.btcpay_description = v;
            }
            if let Some(v) = extract_setting_str(&body, "server_url") {
                next.btcpay_server_url = v;
            }
            if let Some(v) = extract_setting_str(&body, "store_id") {
                next.btcpay_store_id = v;
            }
            if let Some(v) = extract_setting_str(&body, "api_key") {
                next.btcpay_api_key = v;
            }
            if let Some(v) = extract_setting_str(&body, "webhook_secret") {
                next.btcpay_webhook_secret = v;
            }
        }
        _ => {
            return json_err(
                404,
                "woocommerce_rest_payment_gateway_invalid",
                "Payment gateway not found",
            );
        }
    }

    if let Err(e) = save_settings(cx, &next) {
        return json_err(500, "wprs_commerce_error", &e);
    }
    match find_gateway_with_custom(cx, &next, &gw_id) {
        Some(updated) => json_ok(200, gateway_detail_wc_json(&updated, &next)),
        None => json_err(
            404,
            "woocommerce_rest_payment_gateway_invalid",
            "Payment gateway not found",
        ),
    }
}

fn find_order_id_by_ref_or_tx<C: PluginHost>(
    cx: &mut C,
    numeric_id: Option<i64>,
    reference: Option<&str>,
    tx_id: Option<&str>,
) -> Result<Option<i64>, String> {
    if let Some(oid) = numeric_id
        && oid > 0
        && get_order(cx, oid)?.is_some()
    {
        return Ok(Some(oid));
    }
    let p = cx.host_table_prefix();
    if let Some(raw_ref) = reference.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(oid) = raw_ref.parse::<i64>()
            && oid > 0
            && get_order(cx, oid)?.is_some()
        {
            return Ok(Some(oid));
        }
        let lit = sql_str(cx, raw_ref);
        let rows = cx.host_db_query(&format!(
            "SELECT id FROM {p}wc_orders WHERE order_number = {lit} OR order_key = {lit} LIMIT 1"
        ))?;
        if let Some(oid) = rows.first().and_then(|r| row_i64(r, "id"))
            && oid > 0
        {
            return Ok(Some(oid));
        }
    }
    if let Some(tx) = tx_id.map(str::trim).filter(|s| !s.is_empty()) {
        let lit = sql_str(cx, tx);
        let rows = cx.host_db_query(&format!(
            "SELECT id FROM {p}wc_orders WHERE transaction_id = {lit} LIMIT 1"
        ))?;
        if let Some(oid) = rows.first().and_then(|r| row_i64(r, "id"))
            && oid > 0
        {
            return Ok(Some(oid));
        }
    }
    Ok(None)
}

/// Inbound Square webhook ingress (`POST /wc/v3/webhooks/square`).
///
/// Verifies `x-square-hmacsha256-signature` via [`verify_square_webhook_signature`] against
/// canonical server-configured URLs only (never caller-supplied headers), enforces timestamp,
/// amount/currency, non-terminal order status, and event-ID replay guards, and transitions
/// the matching order to `processing` on `payment.completed` (or `payment.updated` with
/// status `COMPLETED`).
pub(crate) fn handle_square_webhook<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> PluginRestResponse {
    let settings = load_settings(cx);
    let sig = req
        .header("x-square-hmacsha256-signature")
        .unwrap_or_default();
    let base = cx.host_site_url().trim_end_matches('/').to_owned();
    let candidate_urls = [
        format!("{base}/wp-json/wc/v3/webhooks/square"),
        format!("{base}/wc/v3/webhooks/square"),
        format!("{base}/wprs-commerce/webhook/square"),
    ];

    let verified = candidate_urls.iter().any(|url| {
        verify_square_webhook_signature(url, &req.body, sig, &settings.square_webhook_signature_key)
    });
    if !verified {
        return json_err(
            401,
            "woocommerce_rest_webhook_invalid_signature",
            "Invalid Square webhook signature.",
        );
    }

    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };

    // Enforce timestamp replay tolerance window when timestamp metadata is present.
    let webhook_ts = body
        .get("created_at")
        .and_then(JsonValue::as_str)
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.timestamp())
        .or_else(|| body.get("timestamp").and_then(JsonValue::as_i64));
    if let Some(ts) = webhook_ts
        && (cx.host_unix_time() - ts).abs() > 300
    {
        return json_err(
            401,
            "woocommerce_rest_webhook_stale_timestamp",
            "Square webhook timestamp outside 5-minute tolerance window.",
        );
    }

    let event_type = body
        .get("type")
        .and_then(JsonValue::as_str)
        .unwrap_or_default();
    let payment = body
        .pointer("/data/object/payment")
        .or_else(|| body.pointer("/data/object"))
        .unwrap_or(&body);
    let payment_status = payment
        .get("status")
        .and_then(JsonValue::as_str)
        .unwrap_or_default();
    let is_completed = event_type == "payment.completed"
        || (event_type == "payment.updated" && payment_status.eq_ignore_ascii_case("COMPLETED"));
    if !is_completed {
        return json_ok(
            200,
            json!({"received": true, "ignored": true, "event": event_type}),
        );
    }

    let payment_id = payment
        .get("id")
        .and_then(JsonValue::as_str)
        .or_else(|| body.pointer("/data/id").and_then(JsonValue::as_str))
        .unwrap_or_default();
    let reference_id = payment
        .get("reference_id")
        .and_then(JsonValue::as_str)
        .or_else(|| payment.get("order_id").and_then(JsonValue::as_str));
    let numeric_id = json_i64(payment, "order_id").or_else(|| json_i64(&body, "order_id"));

    let order_id = match find_order_id_by_ref_or_tx(
        cx,
        numeric_id,
        reference_id,
        (!payment_id.is_empty()).then_some(payment_id),
    ) {
        Ok(Some(oid)) => oid,
        Ok(None) => {
            return json_ok(
                200,
                json!({"received": true, "ignored": true, "event": event_type}),
            );
        }
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };

    let order = match get_order(cx, order_id) {
        Ok(Some(o)) => o,
        Ok(None) => {
            return json_ok(
                200,
                json!({"received": true, "ignored": true, "event": event_type}),
            );
        }
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };

    // Verify paid amount and currency match the order.
    let money_obj = payment
        .get("amount_money")
        .or_else(|| payment.get("total_money"));
    let paid_amount = money_obj.and_then(|m| json_i64(m, "amount"));
    let paid_currency = money_obj
        .and_then(|m| m.get("currency"))
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    if paid_amount != Some(order.total_cents)
        || !paid_currency.eq_ignore_ascii_case(&order.currency)
    {
        return json_err(
            400,
            "woocommerce_rest_webhook_amount_mismatch",
            "Square webhook amount or currency does not match order.",
        );
    }

    // Refuse to regress already-paid or terminal orders.
    if !matches!(order.status.as_str(), "pending" | "on-hold" | "failed") {
        return json_ok(
            200,
            json!({
                "received": true,
                "ignored": true,
                "reason": "order_already_finalized",
                "event": event_type,
                "order_id": order.id,
                "status": order.status,
            }),
        );
    }

    // Event-ID idempotency / replay guard.
    let event_id = body
        .get("event_id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| crate::crypto::sha256_hex(&req.body));
    match crate::payments::claim_webhook_event(cx, "square", &event_id, order_id) {
        Ok(true) => {}
        Ok(false) => {
            return json_ok(
                200,
                json!({
                    "received": true,
                    "duplicate": true,
                    "event": event_type,
                    "order_id": order.id,
                    "status": order.status,
                }),
            );
        }
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    }

    if !payment_id.is_empty() {
        let p = cx.host_table_prefix();
        let tx_sql = sql_str(cx, payment_id);
        let _ = cx.host_db_execute(&format!(
            "UPDATE {p}wc_orders SET transaction_id = {tx_sql} WHERE id = {order_id}"
        ));
    }
    let note = format!("Square webhook '{event_type}' confirmed payment ({payment_id}).");
    match update_order_status(cx, order_id, "processing", Some(&note), "Square") {
        Ok(order) => json_ok(
            200,
            json!({
                "received": true,
                "event": event_type,
                "order_id": order.id,
                "status": order.status,
            }),
        ),
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

fn parse_btcpay_amount_cents(val: &JsonValue, currency: &str) -> Option<i64> {
    if let Some(s) = val.as_str() {
        return crate::money::parse_decimal_to_cents(s, currency);
    }
    let dec = crate::money::currency_info(currency).minor_units;
    if let Some(n) = val.as_i64() {
        let factor = 10i64.pow(u32::from(dec));
        return n.checked_mul(factor);
    }
    if let Some(f) = val.as_f64() {
        let factor = 10f64.powi(i32::from(dec));
        return Some((f * factor).round() as i64);
    }
    None
}

/// Inbound BTCPay Server Greenfield webhook ingress (`POST /wc/v3/webhooks/btcpay`).
///
/// Verifies `btcpay-sig` via [`verify_btcpay_webhook_signature`], enforces timestamp,
/// amount/currency, non-terminal order status, and event-ID replay guards, and transitions
/// the matching order to `processing` on `InvoiceSettled`.
pub(crate) fn handle_btcpay_webhook<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> PluginRestResponse {
    let settings = load_settings(cx);
    let sig = req.header("btcpay-sig").unwrap_or_default();
    if !verify_btcpay_webhook_signature(&req.body, sig, &settings.btcpay_webhook_secret) {
        return json_err(
            401,
            "woocommerce_rest_webhook_invalid_signature",
            "Invalid BTCPay webhook signature.",
        );
    }

    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };

    if let Some(ts) = body.get("timestamp").and_then(JsonValue::as_i64)
        && (cx.host_unix_time() - ts).abs() > 300
    {
        return json_err(
            401,
            "woocommerce_rest_webhook_stale_timestamp",
            "BTCPay webhook timestamp outside 5-minute tolerance window.",
        );
    }

    let event_type = body
        .get("type")
        .and_then(JsonValue::as_str)
        .unwrap_or_default();
    if event_type != "InvoiceSettled" {
        return json_ok(
            200,
            json!({"received": true, "ignored": true, "event": event_type}),
        );
    }

    let invoice_id = body
        .get("invoiceId")
        .or_else(|| body.get("invoice_id"))
        .or_else(|| body.get("id"))
        .and_then(JsonValue::as_str)
        .unwrap_or_default();
    let numeric_id = body
        .pointer("/metadata/wprsOrderId")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
        .or_else(|| json_i64(&body, "order_id"));
    let reference = body
        .pointer("/metadata/orderId")
        .or_else(|| body.get("orderId"))
        .and_then(JsonValue::as_str);

    let order_id = match find_order_id_by_ref_or_tx(
        cx,
        numeric_id,
        reference,
        (!invoice_id.is_empty()).then_some(invoice_id),
    ) {
        Ok(Some(oid)) => oid,
        Ok(None) => {
            return json_ok(
                200,
                json!({"received": true, "ignored": true, "event": event_type}),
            );
        }
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };

    let order = match get_order(cx, order_id) {
        Ok(Some(o)) => o,
        Ok(None) => {
            return json_ok(
                200,
                json!({"received": true, "ignored": true, "event": event_type}),
            );
        }
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };

    // Verify settled amount and currency against the order.
    let mut paid_currency = body
        .get("currency")
        .or_else(|| body.pointer("/invoice/currency"))
        .or_else(|| body.pointer("/metadata/currency"))
        .and_then(JsonValue::as_str)
        .map(str::to_owned);
    let mut paid_cents = json_i64(&body, "amount_cents").or_else(|| {
        body.get("amount")
            .or_else(|| body.get("paidAmount"))
            .or_else(|| body.pointer("/invoice/amount"))
            .or_else(|| body.pointer("/metadata/amount"))
            .and_then(|v| {
                parse_btcpay_amount_cents(v, paid_currency.as_deref().unwrap_or(&order.currency))
            })
    });

    // If the webhook omitted amount/currency and BTCPay API credentials are configured,
    // verify the settled invoice directly against the BTCPay Greenfield API.
    if (paid_cents.is_none() || paid_currency.is_none())
        && !invoice_id.is_empty()
        && !settings.btcpay_server_url.trim().is_empty()
        && !settings.btcpay_store_id.trim().is_empty()
        && !settings.btcpay_api_key.trim().is_empty()
        && invoice_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        let server = settings.btcpay_server_url.trim().trim_end_matches('/');
        let store = settings.btcpay_store_id.trim();
        let url = format!("{server}/api/v1/stores/{store}/invoices/{invoice_id}");
        let hdrs = vec![
            (
                "Authorization".into(),
                format!("token {}", settings.btcpay_api_key.trim()),
            ),
            ("Accept".into(), "application/json".into()),
        ];
        if let Ok((st, resp_bytes)) = cx.host_http_get(&url, &hdrs)
            && (200..300).contains(&st)
            && let Ok(inv) = serde_json::from_slice::<JsonValue>(&resp_bytes)
            && inv
                .get("status")
                .and_then(JsonValue::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("Settled"))
        {
            paid_currency = inv
                .get("currency")
                .and_then(JsonValue::as_str)
                .map(str::to_owned);
            paid_cents = inv.get("amount").and_then(|v| {
                parse_btcpay_amount_cents(v, paid_currency.as_deref().unwrap_or(&order.currency))
            });
        }
    }

    if paid_cents != Some(order.total_cents)
        || !paid_currency
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(&order.currency))
    {
        return json_err(
            400,
            "woocommerce_rest_webhook_amount_mismatch",
            "BTCPay webhook amount or currency does not match order.",
        );
    }

    // Refuse to regress already-paid or terminal orders.
    if !matches!(order.status.as_str(), "pending" | "on-hold" | "failed") {
        return json_ok(
            200,
            json!({
                "received": true,
                "ignored": true,
                "reason": "order_already_finalized",
                "event": event_type,
                "order_id": order.id,
                "status": order.status,
            }),
        );
    }

    // Event-ID idempotency / replay guard.
    let event_id = body
        .get("deliveryId")
        .or_else(|| body.get("eventId"))
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if !invoice_id.is_empty() {
                format!("btcpay:{invoice_id}:{event_type}")
            } else {
                crate::crypto::sha256_hex(&req.body)
            }
        });
    match crate::payments::claim_webhook_event(cx, "btcpay", &event_id, order_id) {
        Ok(true) => {}
        Ok(false) => {
            return json_ok(
                200,
                json!({
                    "received": true,
                    "duplicate": true,
                    "event": event_type,
                    "order_id": order.id,
                    "status": order.status,
                }),
            );
        }
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    }

    if !invoice_id.is_empty() {
        let p = cx.host_table_prefix();
        let tx_sql = sql_str(cx, invoice_id);
        let _ = cx.host_db_execute(&format!(
            "UPDATE {p}wc_orders SET transaction_id = {tx_sql} WHERE id = {order_id}"
        ));
    }
    let note = format!("BTCPay webhook '{event_type}' settled invoice ({invoice_id}).");
    match update_order_status(cx, order_id, "processing", Some(&note), "BTCPay") {
        Ok(order) => json_ok(
            200,
            json!({
                "received": true,
                "event": event_type,
                "order_id": order.id,
                "status": order.status,
            }),
        ),
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

// =============================================================================
// System Status Tools & Action Scheduler (`/wc/v3/scheduled-actions`)
// =============================================================================

fn system_status_tools_catalog() -> JsonValue {
    json!([
        {
            "id": "clear_sessions",
            "name": "Clear customer sessions",
            "action": "Clear",
            "description": "Deletes all active and expired shopping cart sessions from the database."
        },
        {
            "id": "run_scheduled_actions",
            "name": "Run due scheduled actions",
            "action": "Run now",
            "description": "Claims and executes all due pending actions in the Action Scheduler queue."
        },
        {
            "id": "recount_terms",
            "name": "Term counts & product ratings",
            "action": "Recount terms",
            "description": "Prunes orphaned product category/tag links and recalculates approved review ratings."
        },
        {
            "id": "reseed_catalog",
            "name": "Seed sample catalog",
            "action": "Seed catalog",
            "description": "Populates the store with demo products, variations, categories, and a welcome coupon when empty."
        },
        {
            "id": "run_cron",
            "name": "Run scheduled commerce automation tasks",
            "action": "Run now",
            "description": "Cancels expired pending orders, prunes expired cart sessions, and runs due scheduled actions."
        },
        {
            "id": "migrate_from_wp",
            "name": "Migrate legacy PHP Commerce data",
            "action": "Run migration",
            "description": "Imports legacy WordPress post/postmeta Commerce products into native WPRS Commerce tables."
        }
    ])
}

fn handle_run_system_status_tool<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    tool_id: &str,
) -> PluginRestResponse {
    match tool_id {
        "clear_sessions" => {
            let p = cx.host_table_prefix();
            match cx.host_db_execute(&format!("DELETE FROM {p}wc_sessions")) {
                Ok(cleared) => json_ok(
                    200,
                    json!({
                        "id": "clear_sessions",
                        "name": "Clear customer sessions",
                        "action": "Clear",
                        "success": true,
                        "cleared": cleared,
                        "message": format!("Cleared {cleared} customer session(s)."),
                    }),
                ),
                Err(e) => json_err(500, "wprs_commerce_error", &e),
            }
        }
        "run_scheduled_actions" => match crate::scheduler::run_due_actions(cx, 100) {
            Ok(report) => json_ok(
                200,
                json!({
                    "id": "run_scheduled_actions",
                    "name": "Run due scheduled actions",
                    "action": "Run now",
                    "success": true,
                    "processed": report.processed,
                    "completed": report.completed,
                    "failed": report.failed,
                    "rescheduled": report.rescheduled,
                    "errors": report.errors,
                    "message": format!(
                        "Processed {} action(s): {} completed, {} failed, {} rescheduled.",
                        report.processed, report.completed, report.failed, report.rescheduled
                    ),
                }),
            ),
            Err(e) => json_err(500, "wprs_commerce_scheduler_error", &e),
        },
        "recount_terms" => {
            let p = cx.host_table_prefix();
            let orphan_cats = cx
                .host_db_execute(&format!(
                    "DELETE FROM {p}wc_product_category_links \
                     WHERE product_id NOT IN (SELECT id FROM {p}wc_products) \
                        OR category_id NOT IN (SELECT id FROM {p}wc_product_categories)"
                ))
                .unwrap_or(0);
            let orphan_tags = cx
                .host_db_execute(&format!(
                    "DELETE FROM {p}wc_product_tag_links \
                     WHERE product_id NOT IN (SELECT id FROM {p}wc_products) \
                        OR tag_id NOT IN (SELECT id FROM {p}wc_product_tags)"
                ))
                .unwrap_or(0);
            if orphan_cats > 0 || orphan_tags > 0 {
                crate::catalog::invalidate_catalog_cache(cx);
            }
            if orphan_tags > 0 {
                crate::tags_attrs::invalidate_tags_attrs_cache(cx);
            }
            let mut ratings_recalculated = 0usize;
            if let Ok(rows) = cx.host_db_query(&format!("SELECT id FROM {p}wc_products")) {
                for row in rows {
                    if let Some(pid) = row_i64(&row, "id")
                        && pid > 0
                        && recalculate_product_rating(cx, pid).is_ok()
                    {
                        ratings_recalculated += 1;
                    }
                }
            }
            let categories_count = list_categories(cx).map_or(0, |c| c.len());
            let tags_count = list_tags(cx).map_or(0, |t| t.len());
            let orphans_removed = orphan_cats + orphan_tags;
            json_ok(
                200,
                json!({
                    "id": "recount_terms",
                    "name": "Term counts & product ratings",
                    "action": "Recount terms",
                    "success": true,
                    "categories": categories_count,
                    "tags": tags_count,
                    "orphans_removed": orphans_removed,
                    "ratings_recalculated": ratings_recalculated,
                    "message": format!(
                        "Recounted {categories_count} categories and {tags_count} tags ({orphans_removed} orphaned links removed)."
                    ),
                }),
            )
        }
        "reseed_catalog" => match seed_sample_catalog(cx) {
            Ok(seeded) => json_ok(
                200,
                json!({
                    "id": "reseed_catalog",
                    "name": "Seed sample catalog",
                    "action": "Seed catalog",
                    "success": true,
                    "seeded": seeded,
                    "message": if seeded > 0 {
                        format!("Seeded {seeded} sample product(s).")
                    } else {
                        "Catalog already contains products; no sample products added.".into()
                    },
                }),
            ),
            Err(e) => json_err(500, "wprs_commerce_error", &e),
        },
        "run_cron" => match crate::automation::run_scheduled_tasks(cx) {
            Ok(report) => {
                let mut val = serde_json::to_value(report).unwrap_or_else(|_| json!({}));
                if let Some(obj) = val.as_object_mut() {
                    obj.entry("id").or_insert_with(|| json!("run_cron"));
                    obj.entry("success").or_insert_with(|| json!(true));
                }
                json_ok(200, val)
            }
            Err(e) => json_err(500, "wprs_commerce_cron_error", &e),
        },
        "migrate_from_wp" => {
            let body = parse_body_json(req).unwrap_or_else(|_| json!({}));
            let dry_run = json_bool(&body, "dry_run")
                .or_else(|| req.query_str("dry_run").map(|v| v == "1" || v == "true"))
                .unwrap_or(false);
            match crate::migrate::migrate_from_php_woocommerce(cx, dry_run) {
                Ok(rep) => json_ok(200, serde_json::to_value(rep).unwrap_or_else(|_| json!({}))),
                Err(e) => json_err(500, "wprs_commerce_migration_error", &e),
            }
        }
        _ => json_err(
            404,
            "woocommerce_rest_system_status_tool_invalid_id",
            &format!("System status tool '{tool_id}' not found"),
        ),
    }
}

fn handle_list_scheduled_actions<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> PluginRestResponse {
    let status = req.query_str("status");
    let group = req.query_str("group");
    let search = req.query_str("search");
    let page = req
        .query_str("page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = req
        .query_str("per_page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(50)
        .clamp(1, 200);
    let offset = (page - 1).saturating_mul(per_page);

    match (
        crate::scheduler::list_actions(
            cx,
            status.as_deref(),
            group.as_deref(),
            search.as_deref(),
            per_page,
            offset,
        ),
        crate::scheduler::count_actions_by_status(cx),
    ) {
        (Ok(actions), Ok(counts)) => {
            let arr: Vec<JsonValue> = actions
                .iter()
                .map(crate::scheduler::action_to_json)
                .collect();
            let total = match status.as_deref().map(str::trim) {
                Some("pending") => counts.pending,
                Some("in-progress") => counts.in_progress,
                Some("complete") => counts.complete,
                Some("failed") => counts.failed,
                Some("canceled" | "cancelled") => counts.canceled,
                _ if group.is_none() && search.is_none() => counts.total,
                _ => arr.len() as i64,
            };
            json_list_paged(JsonValue::Array(arr), total, per_page)
        }
        (Err(e), _) | (_, Err(e)) => json_err(500, "wprs_commerce_scheduler_error", &e),
    }
}

fn handle_get_scheduled_action<C: PluginHost>(cx: &mut C, id_str: &str) -> PluginRestResponse {
    let Ok(id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid scheduled action ID");
    };
    match crate::scheduler::get_action(cx, id) {
        Ok(Some(action)) => json_ok(200, crate::scheduler::action_to_json(&action)),
        Ok(None) => json_err(
            404,
            "woocommerce_rest_scheduled_action_invalid_id",
            "Scheduled action not found",
        ),
        Err(e) => json_err(500, "wprs_commerce_scheduler_error", &e),
    }
}

fn handle_create_scheduled_action<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
) -> PluginRestResponse {
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let hook = json_str(&body, "hook").unwrap_or_default();
    let args = body.get("args").cloned().unwrap_or_else(|| json!({}));
    let group = json_str(&body, "group")
        .or_else(|| json_str(&body, "group_name"))
        .unwrap_or_else(|| crate::scheduler::DEFAULT_GROUP.into());
    let scheduled_at = json_i64(&body, "scheduled_at").unwrap_or_else(|| {
        let delay = json_i64(&body, "delay_seconds").unwrap_or(0);
        cx.host_unix_time().saturating_add(delay)
    });
    let max_attempts = json_i64(&body, "max_attempts").unwrap_or(3) as i32;
    let recurrence_seconds = json_i64(&body, "recurrence_seconds")
        .or_else(|| json_i64(&body, "interval_seconds"))
        .unwrap_or(0);

    match crate::scheduler::enqueue_action(
        cx,
        &hook,
        &args,
        &group,
        scheduled_at,
        max_attempts,
        recurrence_seconds,
    ) {
        Ok(id) => match crate::scheduler::get_action(cx, id) {
            Ok(Some(action)) => json_ok(201, crate::scheduler::action_to_json(&action)),
            Ok(None) => json_ok(201, json!({ "id": id, "hook": hook, "status": "pending" })),
            Err(e) => json_err(500, "wprs_commerce_scheduler_error", &e),
        },
        Err(e) => json_err(400, "woocommerce_rest_scheduled_action_invalid", &e),
    }
}

fn handle_run_scheduled_action<C: PluginHost>(cx: &mut C, id_str: &str) -> PluginRestResponse {
    let Ok(id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid scheduled action ID");
    };
    match crate::scheduler::run_action_by_id(cx, id) {
        Ok(action) => json_ok(200, crate::scheduler::action_to_json(&action)),
        Err(e) if e.to_ascii_lowercase().contains("not found") => {
            json_err(404, "woocommerce_rest_scheduled_action_invalid_id", &e)
        }
        Err(e) => json_err(400, "wprs_commerce_scheduler_error", &e),
    }
}

fn handle_delete_scheduled_action<C: PluginHost>(cx: &mut C, id_str: &str) -> PluginRestResponse {
    let Ok(id) = id_str.parse::<i64>() else {
        return json_err(400, "rest_invalid_param", "Invalid scheduled action ID");
    };
    match crate::scheduler::delete_action(cx, id) {
        Ok(true) => json_ok(200, json!({ "deleted": true, "id": id })),
        Ok(false) => json_err(
            404,
            "woocommerce_rest_scheduled_action_invalid_id",
            "Scheduled action not found",
        ),
        Err(e) => json_err(500, "wprs_commerce_scheduler_error", &e),
    }
}

// =============================================================================
// Top-Level Refunds & Shipping Method Types Catalog
// =============================================================================

fn handle_list_all_refunds<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    if let Err(e) = ensure_schema(cx) {
        return json_err(500, "wprs_commerce_db_error", &e);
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
    let offset = (page - 1).saturating_mul(per_page);

    let mut sort_dir = "DESC";
    let mut order_id_filter: Option<i64> = None;
    if let Some(raw_order) = req.query_str("order") {
        let trimmed = raw_order.trim();
        if trimmed.eq_ignore_ascii_case("asc") {
            sort_dir = "ASC";
        } else if trimmed.eq_ignore_ascii_case("desc") {
            sort_dir = "DESC";
        } else if let Ok(oid) = trimmed.parse::<i64>()
            && oid > 0
        {
            order_id_filter = Some(oid);
        }
    }
    if order_id_filter.is_none() {
        order_id_filter = req
            .query_str("parent")
            .or_else(|| req.query_str("order_id"))
            .and_then(|s| s.trim().parse::<i64>().ok())
            .filter(|&oid| oid > 0);
    }

    let p = cx.host_table_prefix();
    let where_sql = match order_id_filter {
        Some(oid) => format!(" WHERE r.order_id = {oid}"),
        None => String::new(),
    };

    let total = match cx.host_db_query(&format!(
        "SELECT COUNT(*) AS cnt FROM {p}wc_order_refunds r{where_sql}"
    )) {
        Ok(rows) => rows.first().and_then(|r| row_i64(r, "cnt")).unwrap_or(0),
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };

    let sql = format!(
        "SELECT r.*, COALESCE(o.currency, '') AS order_currency \
         FROM {p}wc_order_refunds r \
         LEFT JOIN {p}wc_orders o ON o.id = r.order_id\
         {where_sql} \
         ORDER BY r.id {sort_dir} \
         LIMIT {per_page} OFFSET {offset}"
    );
    match cx.host_db_query(&sql) {
        Ok(rows) => {
            let arr: Vec<JsonValue> = rows
                .iter()
                .map(|r| {
                    let order_id = row_i64(r, "order_id").unwrap_or(0);
                    let amount_cents = row_i64(r, "amount_cents").unwrap_or(0);
                    let order_cur = row_str(r, "order_currency");
                    let cur = if order_cur.is_empty() {
                        settings.currency.as_str()
                    } else {
                        order_cur.as_str()
                    };
                    let tx_id = row_str(r, "transaction_id");
                    let line_items: JsonValue =
                        serde_json::from_str(&row_str(r, "line_items_json"))
                            .unwrap_or_else(|_| json!([]));
                    json!({
                        "id": row_i64(r, "id").unwrap_or(0),
                        "parent_id": order_id,
                        "order_id": order_id,
                        "date_created": row_str(r, "created_at"),
                        "amount": cents_to_decimal_str(amount_cents, cur),
                        "reason": row_str(r, "reason"),
                        "refunded_by": row_i64(r, "refunded_by").unwrap_or(0),
                        "refunded_payment": !tx_id.is_empty(),
                        "restock_items": row_bool(r, "restock_items"),
                        "transaction_id": tx_id,
                        "line_items": line_items,
                    })
                })
                .collect();
            json_list_paged(JsonValue::Array(arr), total, per_page)
        }
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

fn shipping_method_types_catalog() -> JsonValue {
    json!([
        {
            "id": "flat_rate",
            "title": "Flat rate",
            "description": "Lets you charge a fixed rate for shipping."
        },
        {
            "id": "free_shipping",
            "title": "Free shipping",
            "description": "Free shipping is a special method which can be triggered with coupons and minimum spends."
        },
        {
            "id": "local_pickup",
            "title": "Local pickup",
            "description": "Allow customers to pick up orders themselves. By default, when using local pickup store base taxes will apply regardless of customer address."
        }
    ])
}

fn handle_get_shipping_method_type(id: &str) -> PluginRestResponse {
    let target = id.trim().to_ascii_lowercase();
    let catalog = shipping_method_types_catalog();
    if let Some(item) = catalog
        .as_array()
        .and_then(|arr| {
            arr.iter()
                .find(|entry| entry.get("id").and_then(JsonValue::as_str) == Some(target.as_str()))
        })
        .cloned()
    {
        json_ok(200, item)
    } else {
        json_err(
            404,
            "woocommerce_rest_shipping_method_invalid",
            &format!("Shipping method '{id}' not found"),
        )
    }
}

// =============================================================================
// Reports: Index, Totals, Top Sellers & Date-Filtered Sales
// =============================================================================

fn handle_reports_index(site_url: &str) -> PluginRestResponse {
    let base = site_url.trim_end_matches('/');
    let entries = [
        ("sales", "List of sales reports."),
        ("top_sellers", "List of top sellers report."),
        ("coupons/totals", "List of coupons totals."),
        ("customers/totals", "List of customers totals."),
        ("orders/totals", "List of orders totals."),
        ("products/totals", "List of products totals."),
        ("reviews/totals", "List of reviews totals."),
    ];
    let arr: Vec<JsonValue> = entries
        .iter()
        .map(|(slug, desc)| {
            json!({
                "slug": slug,
                "description": desc,
                "_links": {
                    "self": [{ "href": format!("{base}/wp-json/wc/v3/reports/{slug}") }]
                }
            })
        })
        .collect();
    json_ok(200, JsonValue::Array(arr))
}

fn handle_reports_orders_totals<C: PluginHost>(cx: &mut C) -> PluginRestResponse {
    if let Err(e) = ensure_schema(cx) {
        return json_err(500, "wprs_commerce_db_error", &e);
    }
    let p = cx.host_table_prefix();
    let rows = match cx.host_db_query(&format!(
        "SELECT status, COUNT(*) AS cnt FROM {p}wc_orders GROUP BY status"
    )) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let mut counts: HashMap<String, i64> = HashMap::new();
    for r in rows {
        let st = row_str(&r, "status").trim().to_ascii_lowercase();
        let cnt = row_i64(&r, "cnt").unwrap_or(0);
        *counts.entry(st).or_insert(0) += cnt;
    }
    let statuses = [
        ("pending", "Pending payment"),
        ("processing", "Processing"),
        ("on-hold", "On hold"),
        ("completed", "Completed"),
        ("cancelled", "Cancelled"),
        ("refunded", "Refunded"),
        ("failed", "Failed"),
    ];
    let arr: Vec<JsonValue> = statuses
        .iter()
        .map(|(slug, name)| {
            json!({
                "slug": slug,
                "name": name,
                "total": counts.get(*slug).copied().unwrap_or(0),
            })
        })
        .collect();
    json_ok(200, JsonValue::Array(arr))
}

fn handle_reports_products_totals<C: PluginHost>(cx: &mut C) -> PluginRestResponse {
    if let Err(e) = ensure_schema(cx) {
        return json_err(500, "wprs_commerce_db_error", &e);
    }
    let p = cx.host_table_prefix();
    let rows = match cx.host_db_query(&format!(
        "SELECT product_type, COUNT(*) AS cnt FROM {p}wc_products WHERE status != 'trash' GROUP BY product_type"
    )) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let mut counts: HashMap<String, i64> = HashMap::new();
    for r in rows {
        let pt = row_str(&r, "product_type").trim().to_ascii_lowercase();
        let cnt = row_i64(&r, "cnt").unwrap_or(0);
        *counts.entry(pt).or_insert(0) += cnt;
    }
    let types = [
        ("simple", "Simple product"),
        ("variable", "Variable product"),
        ("grouped", "Grouped product"),
        ("external", "External/Affiliate product"),
        ("digital", "Digital product"),
    ];
    let arr: Vec<JsonValue> = types
        .iter()
        .map(|(slug, name)| {
            json!({
                "slug": slug,
                "name": name,
                "total": counts.get(*slug).copied().unwrap_or(0),
            })
        })
        .collect();
    json_ok(200, JsonValue::Array(arr))
}

fn handle_reports_customers_totals<C: PluginHost>(cx: &mut C) -> PluginRestResponse {
    if let Err(e) = ensure_schema(cx) {
        return json_err(500, "wprs_commerce_db_error", &e);
    }
    let p = cx.host_table_prefix();
    let paying_rows = match cx.host_db_query(&format!(
        "SELECT DISTINCT LOWER(customer_email) AS email \
         FROM {p}wc_orders \
         WHERE customer_email != '' AND status NOT IN ('cancelled', 'failed')"
    )) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let mut paying_emails: HashSet<String> = HashSet::new();
    for r in paying_rows {
        let email = row_str(&r, "email").trim().to_ascii_lowercase();
        if !email.is_empty() {
            paying_emails.insert(email);
        }
    }

    let profile_rows = match cx.host_db_query(&format!(
        "SELECT DISTINCT LOWER(email) AS email FROM {p}wc_customer_profiles WHERE email != ''"
    )) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let mut non_paying_emails: HashSet<String> = HashSet::new();
    for r in profile_rows {
        let email = row_str(&r, "email").trim().to_ascii_lowercase();
        if !email.is_empty() && !paying_emails.contains(&email) {
            non_paying_emails.insert(email);
        }
    }

    json_ok(
        200,
        json!([
            {
                "slug": "paying",
                "name": "Paying customer",
                "total": paying_emails.len() as i64,
            },
            {
                "slug": "non_paying",
                "name": "Non-paying customer",
                "total": non_paying_emails.len() as i64,
            }
        ]),
    )
}

fn handle_reports_coupons_totals<C: PluginHost>(cx: &mut C) -> PluginRestResponse {
    if let Err(e) = ensure_schema(cx) {
        return json_err(500, "wprs_commerce_db_error", &e);
    }
    let p = cx.host_table_prefix();
    let rows = match cx.host_db_query(&format!(
        "SELECT discount_type, COUNT(*) AS cnt FROM {p}wc_coupons WHERE status != 'trash' GROUP BY discount_type"
    )) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let mut counts: HashMap<String, i64> = HashMap::new();
    for r in rows {
        let dt = row_str(&r, "discount_type").trim().to_ascii_lowercase();
        let cnt = row_i64(&r, "cnt").unwrap_or(0);
        *counts.entry(dt).or_insert(0) += cnt;
    }
    let types = [
        ("percent", "Percentage discount"),
        ("fixed_cart", "Fixed cart discount"),
        ("fixed_product", "Fixed product discount"),
    ];
    let arr: Vec<JsonValue> = types
        .iter()
        .map(|(slug, name)| {
            json!({
                "slug": slug,
                "name": name,
                "total": counts.get(*slug).copied().unwrap_or(0),
            })
        })
        .collect();
    json_ok(200, JsonValue::Array(arr))
}

fn handle_reports_reviews_totals<C: PluginHost>(cx: &mut C) -> PluginRestResponse {
    if let Err(e) = ensure_schema(cx) {
        return json_err(500, "wprs_commerce_db_error", &e);
    }
    let p = cx.host_table_prefix();
    let rows = match cx.host_db_query(&format!(
        "SELECT rating, COUNT(*) AS cnt FROM {p}wc_product_reviews WHERE status = 'approved' GROUP BY rating"
    )) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let mut counts = [0i64; 5];
    for r in rows {
        let rating = row_i64(&r, "rating").unwrap_or(0);
        if (1..=5).contains(&rating) {
            counts[(rating - 1) as usize] += row_i64(&r, "cnt").unwrap_or(0);
        }
    }
    let arr: Vec<JsonValue> = (1..=5usize)
        .map(|star| {
            json!({
                "slug": format!("rated_{star}_out_of_5"),
                "name": format!("Rated {star} out of 5"),
                "total": counts[star - 1],
            })
        })
        .collect();
    json_ok(200, JsonValue::Array(arr))
}

fn normalize_date_bound(raw: &str, is_end: bool) -> String {
    let trimmed = raw.trim().replace('T', " ");
    if trimmed.len() == 10 {
        if is_end {
            format!("{trimmed} 23:59:59")
        } else {
            format!("{trimmed} 00:00:00")
        }
    } else {
        trimmed
    }
}

fn handle_reports_top_sellers<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    if let Err(e) = ensure_schema(cx) {
        return json_err(500, "wprs_commerce_db_error", &e);
    }
    let p = cx.host_table_prefix();
    let mut wheres = vec!["o.status NOT IN ('cancelled', 'failed')".to_owned()];
    if let Some(dmin) = req.query_str("date_min").filter(|s| !s.trim().is_empty()) {
        let bound = normalize_date_bound(&dmin, false);
        wheres.push(format!("o.created_at >= {}", sql_str(cx, &bound)));
    }
    if let Some(dmax) = req.query_str("date_max").filter(|s| !s.trim().is_empty()) {
        let bound = normalize_date_bound(&dmax, true);
        wheres.push(format!("o.created_at <= {}", sql_str(cx, &bound)));
    }
    let limit = req
        .query_str("per_page")
        .or_else(|| req.query_str("limit"))
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(20)
        .clamp(1, 100);
    let where_sql = wheres.join(" AND ");
    let sql = format!(
        "SELECT
            oi.product_id,
            MAX(oi.name) AS title,
            COALESCE(SUM(oi.quantity), 0) AS quantity,
            COALESCE(SUM(oi.total_cents), 0) AS total_cents
         FROM {p}wc_order_items oi
         INNER JOIN {p}wc_orders o ON o.id = oi.order_id
         WHERE {where_sql}
         GROUP BY oi.product_id
         ORDER BY quantity DESC, total_cents DESC
         LIMIT {limit}"
    );
    match cx.host_db_query(&sql) {
        Ok(rows) => {
            let arr: Vec<JsonValue> = rows
                .iter()
                .map(|r| {
                    let total_cents = row_i64(r, "total_cents").unwrap_or(0);
                    json!({
                        "title": row_str(r, "title"),
                        "product_id": row_i64(r, "product_id").unwrap_or(0),
                        "quantity": row_i64(r, "quantity").unwrap_or(0),
                        "total_sales": cents_to_decimal_str(total_cents, &settings.currency),
                    })
                })
                .collect();
            json_ok(200, JsonValue::Array(arr))
        }
        Err(e) => json_err(500, "wprs_commerce_error", &e),
    }
}

fn handle_reports_sales_filtered<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    date_min: Option<&str>,
    date_max: Option<&str>,
) -> PluginRestResponse {
    if let Err(e) = ensure_schema(cx) {
        return json_err(500, "wprs_commerce_db_error", &e);
    }
    let p = cx.host_table_prefix();
    let mut date_conds = Vec::new();
    let mut o_date_conds = Vec::new();
    if let Some(dmin) = date_min {
        let bound = normalize_date_bound(dmin, false);
        let lit = sql_str(cx, &bound);
        date_conds.push(format!("created_at >= {lit}"));
        o_date_conds.push(format!("o.created_at >= {lit}"));
    }
    if let Some(dmax) = date_max {
        let bound = normalize_date_bound(dmax, true);
        let lit = sql_str(cx, &bound);
        date_conds.push(format!("created_at <= {lit}"));
        o_date_conds.push(format!("o.created_at <= {lit}"));
    }
    let date_wc = date_conds.join(" AND ");
    let o_date_wc = o_date_conds.join(" AND ");

    let mut status_counts: HashMap<String, i64> = HashMap::new();
    let mut total_orders = 0i64;
    let status_rows = match cx.host_db_query(&format!(
        "SELECT status, COUNT(*) AS cnt FROM {p}wc_orders WHERE {date_wc} GROUP BY status"
    )) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    for r in status_rows {
        let st = row_str(&r, "status");
        let cnt = row_i64(&r, "cnt").unwrap_or(0);
        status_counts.insert(st, cnt);
        total_orders += cnt;
    }

    let totals_rows = match cx.host_db_query(&format!(
        "SELECT
            COALESCE(SUM(total_cents), 0) AS gross,
            COALESCE(SUM(refunded_total_cents), 0) AS refunds,
            COALESCE(SUM(tax_total_cents), 0) AS tax,
            COALESCE(SUM(shipping_total_cents), 0) AS ship,
            COALESCE(SUM(discount_total_cents), 0) AS disc
         FROM {p}wc_orders
         WHERE status NOT IN ('cancelled', 'failed') AND {date_wc}"
    )) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let (gross, refunds, tax, ship, disc) = totals_rows
        .first()
        .map(|r| {
            (
                row_i64(r, "gross").unwrap_or(0),
                row_i64(r, "refunds").unwrap_or(0),
                row_i64(r, "tax").unwrap_or(0),
                row_i64(r, "ship").unwrap_or(0),
                row_i64(r, "disc").unwrap_or(0),
            )
        })
        .unwrap_or((0, 0, 0, 0, 0));
    let net = (gross - refunds - tax - ship).max(0);

    let item_rows = match cx.host_db_query(&format!(
        "SELECT COALESCE(SUM(oi.quantity), 0) AS qty
         FROM {p}wc_order_items oi
         INNER JOIN {p}wc_orders o ON o.id = oi.order_id
         WHERE o.status NOT IN ('cancelled', 'failed') AND {o_date_wc}"
    )) {
        Ok(r) => r,
        Err(e) => return json_err(500, "wprs_commerce_error", &e),
    };
    let total_items = item_rows
        .first()
        .and_then(|r| row_i64(r, "qty"))
        .unwrap_or(0);
    let total_customers = crate::orders::list_customers(cx)
        .map(|v| v.len() as i64)
        .unwrap_or(0);
    let avg_cents = if total_orders > 0 {
        gross / total_orders
    } else {
        0
    };

    json_ok(
        200,
        json!([{
            "total_sales": cents_to_decimal_str(gross, &settings.currency),
            "net_sales": cents_to_decimal_str(net, &settings.currency),
            "average_sales": cents_to_decimal_str(avg_cents, &settings.currency),
            "total_orders": total_orders,
            "total_items": total_items,
            "total_tax": cents_to_decimal_str(tax, &settings.currency),
            "total_shipping": cents_to_decimal_str(ship, &settings.currency),
            "total_refunds": cents_to_decimal_str(refunds, &settings.currency),
            "total_discount": cents_to_decimal_str(disc, &settings.currency),
            "totals_grouped_by": "day",
            "totals": {},
            "total_customers": total_customers,
            "currency": settings.currency,
            "status_counts": status_counts,
            "date_min": date_min,
            "date_max": date_max,
        }]),
    )
}

// =============================================================================
// Granular Settings (`/wc/v3/settings/<group>` and `/wc/v3/settings/<group>/<id>`)
// =============================================================================

fn settings_groups_catalog() -> JsonValue {
    json!([
        {
            "id": "general",
            "label": "General",
            "description": "General store settings.",
            "parent_id": "",
            "sub_groups": []
        },
        {
            "id": "products",
            "label": "Products",
            "description": "Product, inventory, and downloadable product settings.",
            "parent_id": "",
            "sub_groups": []
        },
        {
            "id": "tax",
            "label": "Tax",
            "description": "Tax calculation and display settings.",
            "parent_id": "",
            "sub_groups": []
        },
        {
            "id": "shipping",
            "label": "Shipping",
            "description": "Shipping zones, locations, and units settings.",
            "parent_id": "",
            "sub_groups": []
        },
        {
            "id": "checkout",
            "label": "Payments",
            "description": "Checkout, coupons, and payment settings.",
            "parent_id": "",
            "sub_groups": []
        },
        {
            "id": "account",
            "label": "Accounts & Privacy",
            "description": "Customer account and guest checkout settings.",
            "parent_id": "",
            "sub_groups": []
        },
        {
            "id": "email",
            "label": "Emails",
            "description": "Email sender options, branding, and transactional notifications.",
            "parent_id": "",
            "sub_groups": []
        },
        {
            "id": "advanced",
            "label": "Advanced",
            "description": "Advanced store, multi-currency, and API settings.",
            "parent_id": "",
            "sub_groups": []
        }
    ])
}

fn yn(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

fn setting_entry(
    group: &str,
    id: &str,
    label: &str,
    description: &str,
    field_type: &str,
    default_val: &str,
    value: impl Into<JsonValue>,
) -> JsonValue {
    json!({
        "id": id,
        "group_id": group,
        "label": label,
        "description": description,
        "tip": description,
        "type": field_type,
        "default": default_val,
        "value": value.into(),
    })
}

fn settings_for_group(group: &str, s: &CommerceSettings) -> Option<Vec<JsonValue>> {
    match group {
        "general" => Some(vec![
            setting_entry(
                "general",
                "woocommerce_store_name",
                "Store name",
                "Display name of your store.",
                "text",
                "WPRS Store",
                s.store_name.clone(),
            ),
            setting_entry(
                "general",
                "woocommerce_store_address",
                "Address line 1",
                "The street address for your business location.",
                "text",
                "",
                s.store_address.clone(),
            ),
            setting_entry(
                "general",
                "woocommerce_store_city",
                "City",
                "The city in which your business is located.",
                "text",
                "",
                s.store_city.clone(),
            ),
            setting_entry(
                "general",
                "woocommerce_store_postcode",
                "Postcode / ZIP",
                "The postal code for your business location.",
                "text",
                "",
                s.store_postcode.clone(),
            ),
            setting_entry(
                "general",
                "woocommerce_default_country",
                "Country / State",
                "The country and state or province where your business is located.",
                "single_select_country",
                "US",
                if s.store_state.is_empty() {
                    s.store_country.clone()
                } else {
                    format!("{}:{}", s.store_country, s.store_state)
                },
            ),
            setting_entry(
                "general",
                "woocommerce_currency",
                "Currency",
                "Store currency (ISO 4217 code).",
                "select",
                "USD",
                s.currency.clone(),
            ),
            setting_entry(
                "general",
                "woocommerce_currency_pos",
                "Currency position",
                "Controls the position of the currency symbol.",
                "select",
                "left",
                s.currency_position.as_str(),
            ),
            setting_entry(
                "general",
                "woocommerce_price_thousand_sep",
                "Thousand separator",
                "Thousand separator for displayed prices.",
                "text",
                ",",
                s.thousand_sep.clone(),
            ),
            setting_entry(
                "general",
                "woocommerce_price_decimal_sep",
                "Decimal separator",
                "Decimal separator for displayed prices.",
                "text",
                ".",
                s.decimal_sep.clone(),
            ),
            setting_entry(
                "general",
                "woocommerce_calc_taxes",
                "Enable taxes",
                "Enable tax rates and calculations.",
                "checkbox",
                "yes",
                yn(s.taxes_enabled),
            ),
            setting_entry(
                "general",
                "woocommerce_enable_coupons",
                "Enable coupons",
                "Enable the use of coupon codes.",
                "checkbox",
                "yes",
                yn(s.enable_coupons),
            ),
            setting_entry(
                "general",
                "woocommerce_hold_stock_minutes",
                "Hold stock (minutes)",
                "Hold stock for unpaid orders for this many minutes before auto-cancelling.",
                "number",
                "60",
                s.hold_stock_minutes.to_string(),
            ),
            setting_entry(
                "general",
                "woocommerce_notify_low_stock_amount",
                "Low stock threshold",
                "Product stock threshold that triggers low-stock alerts.",
                "number",
                "2",
                s.low_stock_threshold.to_string(),
            ),
        ]),
        "tax" => Some(vec![
            setting_entry(
                "tax",
                "woocommerce_calc_taxes",
                "Enable taxes",
                "Enable tax rates and calculations.",
                "checkbox",
                "yes",
                yn(s.taxes_enabled),
            ),
            setting_entry(
                "tax",
                "woocommerce_prices_include_tax",
                "Prices entered with tax",
                "Whether catalog prices include tax.",
                "radio",
                "no",
                yn(s.prices_include_tax),
            ),
            setting_entry(
                "tax",
                "woocommerce_tax_based_on",
                "Calculate tax based on",
                "Which address determines the customer's tax jurisdiction (shipping, billing, or base).",
                "select",
                "shipping",
                s.tax_based_on.clone(),
            ),
            setting_entry(
                "tax",
                "woocommerce_shipping_tax_class",
                "Shipping tax class",
                "Optionally control which tax class shipping gets, or leave blank to inherit from cart items.",
                "select",
                "",
                s.shipping_tax_class.clone(),
            ),
            setting_entry(
                "tax",
                "woocommerce_tax_display_shop",
                "Display prices in the shop",
                "Whether shop catalog prices are displayed excluding ('excl') or including ('incl') tax.",
                "select",
                "excl",
                s.tax_display_shop.clone(),
            ),
            setting_entry(
                "tax",
                "woocommerce_tax_display_cart",
                "Display prices during cart and checkout",
                "Whether cart and checkout prices are displayed excluding ('excl') or including ('incl') tax.",
                "select",
                "excl",
                s.tax_display_cart.clone(),
            ),
        ]),
        "shipping" => Some(vec![
            setting_entry(
                "shipping",
                "woocommerce_enable_shipping",
                "Enable shipping",
                "Enable shipping calculation at cart and checkout.",
                "checkbox",
                "yes",
                yn(s.shipping_enabled),
            ),
            setting_entry(
                "shipping",
                "woocommerce_ship_to_countries",
                "Shipping location(s)",
                "Choose which countries you ship to, or 'disabled'.",
                "select",
                "",
                if s.shipping_enabled { "" } else { "disabled" },
            ),
            setting_entry(
                "shipping",
                "woocommerce_weight_unit",
                "Weight unit",
                "Weight unit used for products.",
                "select",
                "g",
                s.weight_unit.clone(),
            ),
            setting_entry(
                "shipping",
                "woocommerce_dimension_unit",
                "Dimension unit",
                "Dimension unit used for products.",
                "select",
                "mm",
                s.dimension_unit.clone(),
            ),
        ]),
        "checkout" => Some(vec![
            setting_entry(
                "checkout",
                "woocommerce_enable_guest_checkout",
                "Guest checkout",
                "Allow customers to place orders without an account.",
                "checkbox",
                "yes",
                yn(s.guest_checkout),
            ),
            setting_entry(
                "checkout",
                "woocommerce_enable_coupons",
                "Enable coupons",
                "Enable the use of coupon codes during checkout.",
                "checkbox",
                "yes",
                yn(s.enable_coupons),
            ),
            setting_entry(
                "checkout",
                "woocommerce_hold_stock_minutes",
                "Hold stock (minutes)",
                "Hold stock for unpaid orders for this many minutes.",
                "number",
                "60",
                s.hold_stock_minutes.to_string(),
            ),
            setting_entry(
                "checkout",
                "woocommerce_order_number_prefix",
                "Order number prefix",
                "Prefix prepended to generated order numbers.",
                "text",
                "WPRS-",
                s.order_number_prefix.clone(),
            ),
        ]),
        "account" => Some(vec![
            setting_entry(
                "account",
                "woocommerce_enable_guest_checkout",
                "Guest checkout",
                "Allow customers to place orders without an account.",
                "checkbox",
                "yes",
                yn(s.guest_checkout),
            ),
            setting_entry(
                "account",
                "woocommerce_email_customer_new_account_enabled",
                "New account email",
                "Send welcome email notifications when a customer creates an account.",
                "checkbox",
                "yes",
                yn(s.email_customer_new_account_enabled),
            ),
            setting_entry(
                "account",
                "woocommerce_email_customer_reset_password_enabled",
                "Reset password email",
                "Send email notifications when a customer requests a password reset.",
                "checkbox",
                "yes",
                yn(s.email_customer_reset_password_enabled),
            ),
        ]),
        "email" => Some(vec![
            setting_entry(
                "email",
                "woocommerce_email_from_name",
                "\"From\" name",
                "How the sender name appears in outgoing store emails.",
                "text",
                "WPRS Store",
                s.email_from_name.clone(),
            ),
            setting_entry(
                "email",
                "woocommerce_email_from_address",
                "\"From\" address",
                "How the sender email appears in outgoing store emails.",
                "email",
                "",
                s.email_from_address.clone(),
            ),
            setting_entry(
                "email",
                "woocommerce_email_base_color",
                "Base color",
                "The base accent color for transactional email templates (hex).",
                "color",
                "#7f54b3",
                s.email_base_color.clone(),
            ),
            setting_entry(
                "email",
                "woocommerce_email_header_image",
                "Header image",
                "URL of the logo or banner image displayed at the top of outgoing emails.",
                "text",
                "",
                s.email_header_image.clone(),
            ),
            setting_entry(
                "email",
                "woocommerce_email_footer_text",
                "Footer text",
                "Text displayed in the footer of outgoing transactional emails.",
                "textarea",
                "{site_title} — Powered by WPRS Commerce",
                s.email_footer_text.clone(),
            ),
            setting_entry(
                "email",
                "woocommerce_email_new_order_recipient",
                "New order recipient(s)",
                "Admin recipient email address(es) for new order notifications.",
                "text",
                "",
                s.email_new_order_recipient.clone(),
            ),
            setting_entry(
                "email",
                "woocommerce_email_new_order_enabled",
                "New order email",
                "Send email notifications to admin on new orders.",
                "checkbox",
                "yes",
                yn(s.email_new_order_enabled),
            ),
            setting_entry(
                "email",
                "woocommerce_email_cancelled_order_enabled",
                "Cancelled order email",
                "Send email notifications to admin when orders are cancelled.",
                "checkbox",
                "yes",
                yn(s.email_cancelled_order_enabled),
            ),
            setting_entry(
                "email",
                "woocommerce_email_failed_order_enabled",
                "Failed order email",
                "Send email notifications to admin when orders fail.",
                "checkbox",
                "yes",
                yn(s.email_failed_order_enabled),
            ),
            setting_entry(
                "email",
                "woocommerce_email_customer_on_hold_enabled",
                "Order on-hold email",
                "Send email notifications to customers when orders are placed on hold.",
                "checkbox",
                "yes",
                yn(s.email_customer_on_hold_enabled),
            ),
            setting_entry(
                "email",
                "woocommerce_email_customer_processing_enabled",
                "Processing order email",
                "Send email notifications to customers when orders enter processing.",
                "checkbox",
                "yes",
                yn(s.email_customer_processing_enabled),
            ),
            setting_entry(
                "email",
                "woocommerce_email_customer_completed_enabled",
                "Completed order email",
                "Send email notifications to customers when orders are completed.",
                "checkbox",
                "yes",
                yn(s.email_customer_completed_enabled),
            ),
            setting_entry(
                "email",
                "woocommerce_email_customer_refunded_enabled",
                "Refunded order email",
                "Send email notifications to customers when orders are refunded.",
                "checkbox",
                "yes",
                yn(s.email_customer_refunded_enabled),
            ),
            setting_entry(
                "email",
                "woocommerce_email_customer_invoice_enabled",
                "Customer invoice email",
                "Allow sending order invoice emails to customers.",
                "checkbox",
                "yes",
                yn(s.email_customer_invoice_enabled),
            ),
            setting_entry(
                "email",
                "woocommerce_email_customer_note_enabled",
                "Customer note email",
                "Send email notifications when a customer-visible order note is added.",
                "checkbox",
                "yes",
                yn(s.email_customer_note_enabled),
            ),
            setting_entry(
                "email",
                "woocommerce_email_customer_reset_password_enabled",
                "Reset password email",
                "Send email notifications when a customer requests a password reset.",
                "checkbox",
                "yes",
                yn(s.email_customer_reset_password_enabled),
            ),
            setting_entry(
                "email",
                "woocommerce_email_customer_new_account_enabled",
                "New account email",
                "Send welcome email notifications when a customer creates an account.",
                "checkbox",
                "yes",
                yn(s.email_customer_new_account_enabled),
            ),
        ]),
        "advanced" => Some(vec![
            setting_entry(
                "advanced",
                "woocommerce_order_number_prefix",
                "Order number prefix",
                "Prefix prepended to generated order numbers.",
                "text",
                "WPRS-",
                s.order_number_prefix.clone(),
            ),
            setting_entry(
                "advanced",
                "woocommerce_multi_currency_enabled",
                "Enable multi-currency",
                "Enable multi-currency storefront switching and exchange rates.",
                "checkbox",
                "no",
                yn(s.multi_currency_enabled),
            ),
            setting_entry(
                "advanced",
                "woocommerce_theme_wrapper_enabled",
                "Active theme wrapper",
                "Wrap commerce storefront pages in the active WordPress theme chrome.",
                "checkbox",
                "yes",
                yn(s.theme_wrapper_enabled),
            ),
            setting_entry(
                "advanced",
                "woocommerce_hold_stock_minutes",
                "Hold stock (minutes)",
                "Hold stock for unpaid orders for this many minutes before auto-cancelling.",
                "number",
                "60",
                s.hold_stock_minutes.to_string(),
            ),
        ]),
        "products" => Some(vec![
            setting_entry(
                "products",
                "woocommerce_weight_unit",
                "Weight unit",
                "Weight unit used for products.",
                "select",
                "g",
                s.weight_unit.clone(),
            ),
            setting_entry(
                "products",
                "woocommerce_dimension_unit",
                "Dimension unit",
                "Dimension unit used for products.",
                "select",
                "mm",
                s.dimension_unit.clone(),
            ),
            setting_entry(
                "products",
                "woocommerce_enable_reviews",
                "Enable product reviews",
                "Allow customers to submit product reviews.",
                "checkbox",
                "yes",
                yn(s.enable_reviews),
            ),
            setting_entry(
                "products",
                "woocommerce_manage_stock",
                "Manage stock",
                "Enable stock management by default.",
                "checkbox",
                "yes",
                yn(s.manage_stock_default),
            ),
            setting_entry(
                "products",
                "woocommerce_hold_stock_minutes",
                "Hold stock (minutes)",
                "Hold stock for unpaid orders for this many minutes.",
                "number",
                "60",
                s.hold_stock_minutes.to_string(),
            ),
            setting_entry(
                "products",
                "woocommerce_notify_low_stock_amount",
                "Low stock threshold",
                "Product stock threshold that triggers low-stock alerts.",
                "number",
                "2",
                s.low_stock_threshold.to_string(),
            ),
            setting_entry(
                "products",
                "woocommerce_download_expiry_days",
                "Download expiry (days)",
                "Default number of days before digital download links expire.",
                "number",
                "30",
                s.download_expiry_days.to_string(),
            ),
            setting_entry(
                "products",
                "woocommerce_download_limit_default",
                "Download limit",
                "Default download count limit (-1 = unlimited).",
                "number",
                "5",
                s.download_limit_default.to_string(),
            ),
        ]),
        _ => None,
    }
}

fn handle_settings_group_list(group: &str, settings: &CommerceSettings) -> PluginRestResponse {
    match settings_for_group(group, settings) {
        Some(items) => json_ok(200, JsonValue::Array(items)),
        None => json_err(
            404,
            "rest_setting_group_invalid",
            &format!("Unknown settings group '{group}'"),
        ),
    }
}

fn handle_settings_item_get(
    group: &str,
    id: &str,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let Some(items) = settings_for_group(group, settings) else {
        return json_err(
            404,
            "rest_setting_group_invalid",
            &format!("Unknown settings group '{group}'"),
        );
    };
    match items
        .into_iter()
        .find(|item| item.get("id").and_then(JsonValue::as_str) == Some(id))
    {
        Some(item) => json_ok(200, item),
        None => json_err(
            404,
            "rest_setting_setting_invalid",
            &format!("Setting '{id}' not found in group '{group}'"),
        ),
    }
}

fn apply_setting_value(
    next: &mut CommerceSettings,
    id: &str,
    val: &JsonValue,
) -> Result<(), String> {
    match id {
        "woocommerce_store_name" => {
            next.store_name = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_store_address" => {
            next.store_address = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_store_city" => {
            next.store_city = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_store_postcode" => {
            next.store_postcode = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_default_country" => {
            let raw = val_to_string(val).ok_or("Expected country code string")?;
            if let Some((c, st)) = raw.split_once(':') {
                next.store_country = c.trim().to_ascii_uppercase();
                next.store_state = st.trim().to_ascii_uppercase();
            } else {
                next.store_country = raw.trim().to_ascii_uppercase();
            }
        }
        "woocommerce_currency" => {
            let cur = val_to_string(val)
                .ok_or("Expected currency code string")?
                .trim()
                .to_ascii_uppercase();
            if cur.is_empty() {
                return Err("Currency code cannot be empty".into());
            }
            next.currency = cur;
        }
        "woocommerce_currency_pos" => {
            let pos = val_to_string(val).ok_or("Expected currency position string")?;
            next.currency_position = CurrencyPosition::parse(&pos);
        }
        "woocommerce_price_thousand_sep" => {
            next.thousand_sep = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_price_decimal_sep" => {
            next.decimal_sep = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_calc_taxes" => {
            next.taxes_enabled = val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_prices_include_tax" => {
            next.prices_include_tax = val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_tax_based_on" => {
            let v = val_to_string(val)
                .ok_or("Expected string value")?
                .trim()
                .to_ascii_lowercase();
            if !matches!(v.as_str(), "shipping" | "billing" | "base") {
                return Err("Expected 'shipping', 'billing', or 'base'".into());
            }
            next.tax_based_on = v;
        }
        "woocommerce_shipping_tax_class" => {
            next.shipping_tax_class = val_to_string(val)
                .ok_or("Expected string value")?
                .trim()
                .to_owned();
        }
        "woocommerce_tax_display_shop" => {
            let v = val_to_string(val)
                .ok_or("Expected string value")?
                .trim()
                .to_ascii_lowercase();
            if !matches!(v.as_str(), "excl" | "incl") {
                return Err("Expected 'excl' or 'incl'".into());
            }
            next.tax_display_shop = v;
        }
        "woocommerce_tax_display_cart" => {
            let v = val_to_string(val)
                .ok_or("Expected string value")?
                .trim()
                .to_ascii_lowercase();
            if !matches!(v.as_str(), "excl" | "incl") {
                return Err("Expected 'excl' or 'incl'".into());
            }
            next.tax_display_cart = v;
        }
        "woocommerce_enable_shipping" => {
            next.shipping_enabled = val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_ship_to_countries" => {
            let raw = val_to_string(val).ok_or("Expected string value")?;
            next.shipping_enabled = !raw.trim().eq_ignore_ascii_case("disabled");
        }
        "woocommerce_weight_unit" => {
            next.weight_unit = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_dimension_unit" => {
            next.dimension_unit = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_enable_guest_checkout" => {
            next.guest_checkout = val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_enable_coupons" => {
            next.enable_coupons = val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_enable_reviews" => {
            next.enable_reviews = val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_manage_stock" => {
            next.manage_stock_default = val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_hold_stock_minutes" => {
            let n = val
                .as_i64()
                .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                .ok_or("Expected integer minutes")?;
            next.hold_stock_minutes = n.max(0) as i32;
        }
        "woocommerce_notify_low_stock_amount" => {
            let n = val
                .as_i64()
                .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                .ok_or("Expected integer threshold")?;
            next.low_stock_threshold = n.max(0) as i32;
        }
        "woocommerce_order_number_prefix" => {
            next.order_number_prefix = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_download_expiry_days" => {
            let n = val
                .as_i64()
                .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                .ok_or("Expected integer days")?;
            next.download_expiry_days = n.max(0) as i32;
        }
        "woocommerce_download_limit_default" => {
            let n = val
                .as_i64()
                .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                .ok_or("Expected integer limit")?;
            next.download_limit_default = n as i32;
        }
        "woocommerce_email_from_name" => {
            next.email_from_name = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_email_from_address" => {
            next.email_from_address = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_email_base_color" => {
            next.email_base_color = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_email_header_image" => {
            next.email_header_image = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_email_footer_text" => {
            next.email_footer_text = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_email_new_order_recipient" => {
            next.email_new_order_recipient = val_to_string(val).ok_or("Expected string value")?;
        }
        "woocommerce_email_new_order_enabled" => {
            next.email_new_order_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_email_cancelled_order_enabled" => {
            next.email_cancelled_order_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_email_failed_order_enabled" => {
            next.email_failed_order_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_email_customer_on_hold_enabled" => {
            next.email_customer_on_hold_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_email_customer_processing_enabled" => {
            next.email_customer_processing_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_email_customer_completed_enabled" => {
            next.email_customer_completed_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_email_customer_refunded_enabled" => {
            next.email_customer_refunded_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_email_customer_invoice_enabled" => {
            next.email_customer_invoice_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_email_customer_note_enabled" => {
            next.email_customer_note_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_email_customer_reset_password_enabled" => {
            next.email_customer_reset_password_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_email_customer_new_account_enabled" => {
            next.email_customer_new_account_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_multi_currency_enabled" => {
            next.multi_currency_enabled =
                val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        "woocommerce_theme_wrapper_enabled" => {
            next.theme_wrapper_enabled = val_to_bool(val).ok_or("Expected boolean/yes/no value")?;
        }
        _ => return Err(format!("Unsupported setting key '{id}'")),
    }
    Ok(())
}

fn handle_settings_item_update<C: PluginHost>(
    cx: &mut C,
    req: &PluginRestRequest,
    group: &str,
    id: &str,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let Some(existing_items) = settings_for_group(group, settings) else {
        return json_err(
            404,
            "rest_setting_group_invalid",
            &format!("Unknown settings group '{group}'"),
        );
    };
    if !existing_items
        .iter()
        .any(|item| item.get("id").and_then(JsonValue::as_str) == Some(id))
    {
        return json_err(
            404,
            "rest_setting_setting_invalid",
            &format!("Setting '{id}' not found in group '{group}'"),
        );
    }
    let body = match parse_body_json(req) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let Some(val) = body.get("value") else {
        return json_err(
            400,
            "rest_missing_callback_param",
            "Missing required 'value' field",
        );
    };
    let mut next = settings.clone();
    if let Err(e) = apply_setting_value(&mut next, id, val) {
        return json_err(400, "rest_invalid_param", &e);
    }
    if let Err(e) = save_settings(cx, &next) {
        return json_err(500, "wprs_commerce_error", &e);
    }
    handle_settings_item_get(group, id, &next)
}

// =============================================================================
// JSON Parsers for Batch Product / Coupon Payloads
// =============================================================================

fn extract_id_list(body: &JsonValue, key: &str) -> Option<Vec<i64>> {
    let arr = body.get(key)?.as_array()?;
    let mut ids = Vec::new();
    for item in arr {
        if let Some(id) = json_i64(item, "id").or_else(|| item.as_i64()) {
            ids.push(id);
        }
    }
    Some(ids)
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
    if let Some(v) = json_str(body, "date_on_sale_from").or_else(|| json_str(body, "sale_start")) {
        p.sale_start = v.clone();
        p.date_on_sale_from = v;
    }
    if let Some(v) = json_str(body, "date_on_sale_to").or_else(|| json_str(body, "sale_end")) {
        p.sale_end = v.clone();
        p.date_on_sale_to = v;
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
    if let Some(v) = json_i64(body, "weight") {
        p.weight_grams = v as i32;
    }
    if let Some(dims) = body.get("dimensions") {
        if let Some(v) = json_i64(dims, "length") {
            p.length_mm = v as i32;
        }
        if let Some(v) = json_i64(dims, "width") {
            p.width_mm = v as i32;
        }
        if let Some(v) = json_i64(dims, "height") {
            p.height_mm = v as i32;
        }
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
    if let Some(v) = json_str(body, "catalog_visibility") {
        p.catalog_visibility = v;
    }
    if let Some(v) = json_i64(body, "menu_order") {
        p.menu_order = v as i32;
    }
    if let Some(v) = json_str(body, "tax_status") {
        p.tax_status = v;
    }
    if let Some(v) = json_str(body, "tax_class") {
        p.tax_class = v;
    }
    if let Some(v) = json_str(body, "shipping_class") {
        p.shipping_class = v;
    }
    if let Some(v) = json_str(body, "external_url") {
        p.external_url = v;
    }
    if let Some(v) = json_str(body, "button_text") {
        p.button_text = v;
    }
    if let Some(ids) = extract_id_list(body, "categories") {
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
                    .map(|opts| opts.iter().filter_map(val_to_string).collect())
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
    if let Some(v) = json_str(body, "date_expires") {
        c.expires_at = v;
    }
    if let Some(ids) = extract_id_list(body, "product_ids") {
        c.product_ids = ids;
    }
    if let Some(ids) = extract_id_list(body, "excluded_product_ids") {
        c.excluded_product_ids = ids;
    }
    if let Some(v) = json_str(body, "status") {
        c.status = v;
    }
    c
}
