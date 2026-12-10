//! WooCommerce 11.3.1 AJAX actions (`wp-admin/admin-ajax.php?action=woocommerce_*`)
//! and public storefront AJAX (`/?wc-ajax=<event>`).
//!
//! Matches `includes/class-wc-ajax.php` response shapes (JSON / HTML fragments) so
//! real WooCommerce 11.3.1 admin JS (`meta-boxes-order.min.js`, `meta-boxes-product.min.js`,
//! `meta-boxes-product-variation.min.js`, `wc-orders.min.js`, `wc-enhanced-select.min.js`)
//! and frontend JS (`add-to-cart.min.js`, `cart-fragments.min.js`, `checkout.min.js`,
//! `add-to-cart-variation.min.js`) operate seamlessly against native Rust storage.

use crate::cart::{
    Address, CartSession, CartTotals, add_to_cart, apply_coupon_to_cart,
    compute_cart_totals_with_context, load_session, remove_cart_item, remove_coupon_from_cart,
    resolve_session_key, save_session, session_cookie_header,
};
use crate::catalog::{
    Product, ProductAttribute, ProductFilter, ProductType, ProductVariation, create_variation,
    delete_variation, generate_variations_from_attributes, get_product, get_variation,
    list_categories, list_products, list_variations, slugify, update_product,
};
use crate::coupons::{DiscountableLine, calculate_discount_cents, get_coupon_by_code};
use crate::customers::{get_customer, list_customer_profiles};
use crate::downloads::{grant_downloads_for_order, list_downloads_for_order};
use crate::locale::format_address;
use crate::money::{cents_to_decimal_str, parse_decimal_to_cents};
use crate::orders::{
    CheckoutInput, Order, OrderNote, OrderRefund, RefundLineItem, add_order_line_item,
    add_order_note, create_itemized_refund, get_order, list_customers, list_order_notes,
    list_order_refunds, order_to_wc_json, place_order_from_cart, remove_order_line_item,
    update_order_status,
};
use crate::payments::enabled_gateways_with_custom;
use crate::schema::{ensure_schema, insert_returning_id, now_utc_str, row_i64, sql_str};
use crate::settings::{CommerceSettings, load_settings_arc};
use crate::tags_attrs::list_attributes;
use crate::tax_shipping::{calculate_taxes, list_tax_rates};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;
use wprs_php::{Key, PhpArray, Value as PhpValue, functions::parse_str_arrays};
use wprs_sdk::{
    PluginAjaxRequest, PluginFrontendRequest, PluginFrontendResponse, PluginHost,
    PluginRestResponse, register_ajax_action,
};

/// Register all WooCommerce 11.3.1 `wp_ajax_woocommerce_*` and `wp_ajax_nopriv_woocommerce_*`
/// actions on `admin-ajax.php`.
pub fn register_commerce_ajax_actions<C: PluginHost + 'static>(cx: &mut C) {
    // --- Order Edit AJAX (admin only) ---
    register_ajax_action(
        cx,
        "woocommerce_add_order_item",
        false,
        Arc::new(ajax_add_order_item),
    );
    register_ajax_action(
        cx,
        "woocommerce_add_order_fee",
        false,
        Arc::new(ajax_add_order_fee),
    );
    register_ajax_action(
        cx,
        "woocommerce_add_order_shipping",
        false,
        Arc::new(ajax_add_order_shipping),
    );
    register_ajax_action(
        cx,
        "woocommerce_add_order_tax",
        false,
        Arc::new(ajax_add_order_tax),
    );
    register_ajax_action(
        cx,
        "woocommerce_add_coupon_discount",
        false,
        Arc::new(ajax_add_coupon_discount),
    );
    register_ajax_action(
        cx,
        "woocommerce_remove_order_coupon",
        false,
        Arc::new(ajax_remove_order_coupon),
    );
    register_ajax_action(
        cx,
        "woocommerce_remove_order_item",
        false,
        Arc::new(ajax_remove_order_item),
    );
    register_ajax_action(
        cx,
        "woocommerce_remove_order_tax",
        false,
        Arc::new(ajax_remove_order_tax),
    );
    register_ajax_action(
        cx,
        "woocommerce_calc_line_taxes",
        false,
        Arc::new(ajax_calc_line_taxes),
    );
    register_ajax_action(
        cx,
        "woocommerce_save_order_items",
        false,
        Arc::new(ajax_save_order_items),
    );
    register_ajax_action(
        cx,
        "woocommerce_load_order_items",
        false,
        Arc::new(ajax_load_order_items),
    );
    register_ajax_action(
        cx,
        "woocommerce_refund_line_items",
        false,
        Arc::new(ajax_refund_line_items),
    );
    register_ajax_action(
        cx,
        "woocommerce_delete_refund",
        false,
        Arc::new(ajax_delete_refund),
    );
    register_ajax_action(
        cx,
        "woocommerce_add_order_note",
        false,
        Arc::new(ajax_add_order_note),
    );
    register_ajax_action(
        cx,
        "woocommerce_delete_order_note",
        false,
        Arc::new(ajax_delete_order_note),
    );
    register_ajax_action(
        cx,
        "woocommerce_grant_access_to_download",
        false,
        Arc::new(ajax_grant_access_to_download),
    );
    register_ajax_action(
        cx,
        "woocommerce_revoke_access_to_download",
        false,
        Arc::new(ajax_revoke_access_to_download),
    );
    register_ajax_action(
        cx,
        "woocommerce_get_customer_details",
        false,
        Arc::new(ajax_get_customer_details),
    );
    register_ajax_action(
        cx,
        "woocommerce_get_order_details",
        false,
        Arc::new(ajax_get_order_details),
    );
    register_ajax_action(
        cx,
        "woocommerce_mark_order_status",
        false,
        Arc::new(ajax_mark_order_status),
    );
    register_ajax_action(
        cx,
        "woocommerce_json_search_products_and_variations",
        false,
        Arc::new(ajax_json_search_products_and_variations),
    );
    register_ajax_action(
        cx,
        "woocommerce_json_search_customers",
        false,
        Arc::new(ajax_json_search_customers),
    );
    register_ajax_action(
        cx,
        "woocommerce_json_search_order_metakeys",
        false,
        Arc::new(ajax_json_search_order_metakeys),
    );

    // --- Product Edit AJAX (admin only) ---
    register_ajax_action(
        cx,
        "woocommerce_feature_product",
        false,
        Arc::new(ajax_feature_product),
    );
    register_ajax_action(
        cx,
        "woocommerce_add_attribute",
        false,
        Arc::new(ajax_add_attribute),
    );
    register_ajax_action(
        cx,
        "woocommerce_save_attributes",
        false,
        Arc::new(ajax_save_attributes),
    );
    register_ajax_action(
        cx,
        "woocommerce_load_variations",
        false,
        Arc::new(ajax_load_variations),
    );
    register_ajax_action(
        cx,
        "woocommerce_add_variation",
        false,
        Arc::new(ajax_add_variation),
    );
    register_ajax_action(
        cx,
        "woocommerce_save_variations",
        false,
        Arc::new(ajax_save_variations),
    );
    register_ajax_action(
        cx,
        "woocommerce_remove_variations",
        false,
        Arc::new(ajax_remove_variations),
    );
    register_ajax_action(
        cx,
        "woocommerce_link_all_variations",
        false,
        Arc::new(ajax_link_all_variations),
    );
    register_ajax_action(
        cx,
        "woocommerce_json_search_products",
        false,
        Arc::new(ajax_json_search_products),
    );
    register_ajax_action(
        cx,
        "woocommerce_json_search_categories",
        false,
        Arc::new(ajax_json_search_categories),
    );

    // --- Frontend Storefront AJAX (logged-in + nopriv) ---
    register_ajax_action(
        cx,
        "woocommerce_add_to_cart",
        true,
        Arc::new(ajax_fe_add_to_cart),
    );
    register_ajax_action(
        cx,
        "woocommerce_remove_from_cart",
        true,
        Arc::new(ajax_fe_remove_from_cart),
    );
    register_ajax_action(
        cx,
        "woocommerce_get_refreshed_fragments",
        true,
        Arc::new(ajax_fe_get_refreshed_fragments),
    );
    register_ajax_action(
        cx,
        "woocommerce_apply_coupon",
        true,
        Arc::new(ajax_fe_apply_coupon),
    );
    register_ajax_action(
        cx,
        "woocommerce_remove_coupon",
        true,
        Arc::new(ajax_fe_remove_coupon),
    );
    register_ajax_action(
        cx,
        "woocommerce_update_shipping_method",
        true,
        Arc::new(ajax_fe_update_shipping_method),
    );
    register_ajax_action(
        cx,
        "woocommerce_update_order_review",
        true,
        Arc::new(ajax_fe_update_order_review),
    );
    register_ajax_action(cx, "woocommerce_checkout", true, Arc::new(ajax_fe_checkout));
    register_ajax_action(
        cx,
        "woocommerce_get_variation",
        true,
        Arc::new(ajax_fe_get_variation),
    );
}

/// Dispatch `/?wc-ajax=<event>` frontend requests directly from storefront routing.
pub fn handle_wc_ajax_frontend<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    action: &str,
) -> PluginFrontendResponse {
    let cookies: Vec<(Vec<u8>, Vec<u8>)> = req
        .cookies
        .iter()
        .map(|(k, v)| (k.as_bytes().to_vec(), v.as_bytes().to_vec()))
        .collect();
    let ajax_req = PluginAjaxRequest {
        action: action.to_owned(),
        method: req.method.clone(),
        query: req.query.clone(),
        post: req.post.clone(),
        raw_query: req.raw_query.clone(),
        cookies,
        user_id: cx.host_current_user_id(),
    };
    let clean = action
        .trim()
        .strip_prefix("woocommerce_")
        .unwrap_or(action.trim());
    let rest_resp = match clean {
        "add_to_cart" => ajax_fe_add_to_cart(cx, &ajax_req),
        "remove_from_cart" => ajax_fe_remove_from_cart(cx, &ajax_req),
        "get_refreshed_fragments" => ajax_fe_get_refreshed_fragments(cx, &ajax_req),
        "apply_coupon" => ajax_fe_apply_coupon(cx, &ajax_req),
        "remove_coupon" => ajax_fe_remove_coupon(cx, &ajax_req),
        "update_shipping_method" => ajax_fe_update_shipping_method(cx, &ajax_req),
        "update_order_review" => ajax_fe_update_order_review(cx, &ajax_req),
        "checkout" => ajax_fe_checkout(cx, &ajax_req),
        "get_variation" => ajax_fe_get_variation(cx, &ajax_req),
        _ => PluginRestResponse {
            status: 400,
            headers: vec![("Content-Type".into(), "text/html; charset=UTF-8".into())],
            body: b"0".to_vec(),
        },
    };
    PluginFrontendResponse {
        status: rest_resp.status,
        headers: rest_resp.headers,
        body: rest_resp.body,
    }
}

// --- Response, Escaping, Auth & PhpArray Helpers ---

fn json_resp(status: u16, value: JsonValue) -> PluginRestResponse {
    PluginRestResponse::json(
        status,
        serde_json::to_string(&value).unwrap_or_else(|_| "{}".into()),
    )
}

fn json_success(data: JsonValue) -> PluginRestResponse {
    json_resp(200, json!({ "success": true, "data": data }))
}

fn json_error(message: &str) -> PluginRestResponse {
    json_resp(
        200,
        json!({ "success": false, "data": { "error": message } }),
    )
}

fn html_resp(status: u16, html: String) -> PluginRestResponse {
    PluginRestResponse {
        status,
        headers: vec![("Content-Type".into(), "text/html; charset=UTF-8".into())],
        body: html.into_bytes(),
    }
}

fn die_forbidden() -> PluginRestResponse {
    html_resp(403, "-1".into())
}

fn esc_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            c => out.push(c),
        }
    }
    out
}

fn can_edit_orders<C: PluginHost>(cx: &mut C) -> bool {
    cx.host_current_user_can("edit_shop_orders")
        || cx.host_current_user_can("manage_woocommerce")
        || cx.host_current_user_can("manage_options")
}

fn can_edit_products<C: PluginHost>(cx: &mut C) -> bool {
    cx.host_current_user_can("edit_products")
        || cx.host_current_user_can("manage_woocommerce")
        || cx.host_current_user_can("manage_options")
}

fn php_key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn php_val_str(val: &PhpValue) -> Option<String> {
    match val {
        PhpValue::String(b) => Some(String::from_utf8_lossy(b).into_owned()),
        PhpValue::Int(i) => Some(i.to_string()),
        PhpValue::Float(f) => Some(f.to_string()),
        PhpValue::Bool(b) => Some(if *b { "1" } else { "0" }.into()),
        _ => None,
    }
}

fn php_key_str(k: &Key) -> String {
    match k {
        Key::Int(i) => i.to_string(),
        Key::String(b) => String::from_utf8_lossy(b).into_owned(),
    }
}

fn arr_get_str(arr: &PhpArray, name: &str) -> Option<String> {
    arr.get(&php_key(name)).and_then(php_val_str)
}

fn arr_get_i64_list(arr: &PhpArray, name: &str) -> Vec<i64> {
    match arr.get(&php_key(name)) {
        Some(PhpValue::Array(inner)) => inner
            .iter()
            .filter_map(|(_, v)| php_val_str(v).and_then(|s| s.trim().parse::<i64>().ok()))
            .collect(),
        Some(other) => php_val_str(other)
            .map(|s| {
                s.split(',')
                    .filter_map(|p| p.trim().parse::<i64>().ok())
                    .collect()
            })
            .unwrap_or_default(),
        None => Vec::new(),
    }
}

fn require_ajax_nonce<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
    actions: &[&str],
    require_post: bool,
) -> Result<(), PluginRestResponse> {
    if require_post && !req.method.eq_ignore_ascii_case("POST") {
        return Err(die_forbidden());
    }
    let token = req
        .param_str("security")
        .or_else(|| req.param_str("_wpnonce"))
        .or_else(|| req.param_str("nonce"))
        .unwrap_or_default();
    let token = token.trim();
    if token.is_empty() || !actions.iter().any(|a| cx.host_verify_nonce(token, a)) {
        return Err(die_forbidden());
    }
    Ok(())
}

fn ajax_cookies(req: &PluginAjaxRequest) -> Vec<(String, String)> {
    req.cookies
        .iter()
        .map(|(k, v)| {
            (
                String::from_utf8_lossy(k).into_owned(),
                String::from_utf8_lossy(v).into_owned(),
            )
        })
        .collect()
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
        "checkout-draft" => "Draft",
        _ => "Pending payment",
    }
}

fn recalculate_order_totals_sql<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    discount_cents: i64,
    shipping_cents: i64,
    tax_cents: i64,
    coupons_json: Option<&str>,
) -> Result<(), String> {
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT COALESCE(SUM(subtotal_cents), 0) AS sub, \
                COALESCE(SUM(total_cents), 0) AS tot, \
                COALESCE(SUM(tax_cents), 0) AS tax \
         FROM {p}wc_order_items WHERE order_id = {order_id}"
    ))?;
    let sub_cents = rows.first().and_then(|r| row_i64(r, "sub")).unwrap_or(0);
    let items_total = rows.first().and_then(|r| row_i64(r, "tot")).unwrap_or(0);
    let items_tax = rows.first().and_then(|r| row_i64(r, "tax")).unwrap_or(0);
    let effective_tax = if tax_cents > 0 { tax_cents } else { items_tax };
    let net_items = if items_total > 0 {
        items_total
    } else {
        (sub_cents - discount_cents).max(0)
    };
    let total_cents =
        (net_items - discount_cents).max(0) + shipping_cents.max(0) + effective_tax.max(0);
    let now = now_utc_str(cx);
    let coupons_clause = match coupons_json {
        Some(cj) => format!(", coupons_json = {}", sql_str(cx, cj)),
        None => String::new(),
    };
    cx.host_db_execute(&format!(
        "UPDATE {p}wc_orders SET \
            subtotal_cents = {sub_cents}, \
            discount_total_cents = {disc}, \
            shipping_total_cents = {ship}, \
            tax_total_cents = {tax}, \
            total_cents = {total_cents}, \
            updated_at = {upd}{coupons_clause} \
         WHERE id = {order_id}",
        disc = discount_cents.max(0),
        ship = shipping_cents.max(0),
        tax = effective_tax.max(0),
        upd = sql_str(cx, &now),
    ))?;
    Ok(())
}

fn apply_serialized_order_items<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    raw_items: &str,
    settings: &CommerceSettings,
) -> Result<(), String> {
    if raw_items.trim().is_empty() {
        return Ok(());
    }
    let parsed = parse_str_arrays(raw_items.as_bytes());
    let p = cx.host_table_prefix();
    let cur = &settings.currency;

    if let Some(PhpValue::Array(qtys)) = parsed.get(&php_key("order_item_qty")) {
        for (k, v) in qtys.iter() {
            let Ok(item_id) = php_key_str(k).parse::<i64>() else {
                continue;
            };
            let qty = php_val_str(v)
                .and_then(|s| s.trim().parse::<i32>().ok())
                .unwrap_or(1)
                .max(0);
            cx.host_db_execute(&format!(
                "UPDATE {p}wc_order_items SET quantity = {qty} WHERE id = {item_id} AND order_id = {order_id}"
            ))?;
        }
    }

    if let Some(PhpValue::Array(totals)) = parsed.get(&php_key("line_total")) {
        for (k, v) in totals.iter() {
            let Ok(item_id) = php_key_str(k).parse::<i64>() else {
                continue;
            };
            if let Some(cents) = php_val_str(v).and_then(|s| parse_decimal_to_cents(&s, cur)) {
                cx.host_db_execute(&format!(
                    "UPDATE {p}wc_order_items SET total_cents = {cents} WHERE id = {item_id} AND order_id = {order_id}"
                ))?;
            }
        }
    }

    if let Some(PhpValue::Array(subtotals)) = parsed.get(&php_key("line_subtotal")) {
        for (k, v) in subtotals.iter() {
            let Ok(item_id) = php_key_str(k).parse::<i64>() else {
                continue;
            };
            if let Some(cents) = php_val_str(v).and_then(|s| parse_decimal_to_cents(&s, cur)) {
                cx.host_db_execute(&format!(
                    "UPDATE {p}wc_order_items SET subtotal_cents = {cents} WHERE id = {item_id} AND order_id = {order_id}"
                ))?;
            }
        }
    }

    if let Some(PhpValue::Array(ship_costs)) = parsed.get(&php_key("shipping_cost")) {
        let mut total_ship = 0i64;
        for (_, v) in ship_costs.iter() {
            if let Some(cents) = php_val_str(v).and_then(|s| parse_decimal_to_cents(&s, cur)) {
                total_ship += cents.max(0);
            }
        }
        if let Some(order) = get_order(cx, order_id)? {
            recalculate_order_totals_sql(
                cx,
                order_id,
                order.discount_total_cents,
                total_ship,
                order.tax_total_cents,
                None,
            )?;
            return Ok(());
        }
    }

    if let Some(order) = get_order(cx, order_id)? {
        recalculate_order_totals_sql(
            cx,
            order_id,
            order.discount_total_cents,
            order.shipping_total_cents,
            order.tax_total_cents,
            None,
        )?;
    }
    Ok(())
}

// --- Reusable WooCommerce 11.3.1 Order HTML Fragment Renderers ---

/// Render WooCommerce 11.3.1 `#woocommerce-order-items` inner HTML (`html-order-items.php`).
pub fn render_order_items_html(
    order: &Order,
    refunds: &[OrderRefund],
    settings: &CommerceSettings,
) -> String {
    let cur = if order.currency.is_empty() {
        settings.currency.as_str()
    } else {
        order.currency.as_str()
    };
    let mut rows = String::new();
    for item in &order.items {
        let unit_fmt = settings.format_price(item.unit_price_cents);
        let total_fmt = settings.format_price(item.total_cents);
        let tax_fmt = settings.format_price(item.tax_cents);
        let sub_dec = cents_to_decimal_str(item.subtotal_cents, cur);
        let tot_dec = cents_to_decimal_str(item.total_cents, cur);
        let sku_html = if item.sku.is_empty() {
            String::new()
        } else {
            format!(
                "<div class=\"wc-order-item-sku\"><strong>SKU:</strong> {}</div>",
                esc_html(&item.sku)
            )
        };
        rows.push_str(&format!(
            "<tr class=\"item\" data-order_item_id=\"{id}\">\
                <td class=\"thumb\"><div class=\"wc-order-item-thumbnail\"></div></td>\
                <td class=\"name\">\
                    <a href=\"admin.php?page=wc-products&amp;action=edit&amp;id={pid}\" class=\"wc-order-item-name\">{name}</a>\
                    {sku_html}\
                    <input type=\"hidden\" class=\"order_item_id\" name=\"order_item_id[]\" value=\"{id}\" />\
                </td>\
                <td class=\"item_cost\" width=\"1%\"><div class=\"view\">{unit_fmt}</div></td>\
                <td class=\"quantity\" width=\"1%\">\
                    <div class=\"view\"><small class=\"times\">&times;</small> {qty}</div>\
                    <div class=\"edit\" style=\"display:none;\">\
                        <input type=\"number\" step=\"1\" min=\"0\" autocomplete=\"off\" name=\"order_item_qty[{id}]\" value=\"{qty}\" size=\"4\" class=\"quantity\" />\
                    </div>\
                    <div class=\"refund\" style=\"display:none;\">\
                        <input type=\"number\" step=\"1\" min=\"0\" max=\"{qty}\" autocomplete=\"off\" name=\"refund_order_item_qty[{id}]\" placeholder=\"0\" size=\"4\" class=\"refund_order_item_qty\" />\
                    </div>\
                </td>\
                <td class=\"line_cost\" width=\"1%\">\
                    <div class=\"view\">{total_fmt}</div>\
                    <div class=\"edit\" style=\"display:none;\">\
                        <input type=\"text\" name=\"line_subtotal[{id}]\" value=\"{sub_dec}\" class=\"line_subtotal wc_input_price\" />\
                        <input type=\"text\" name=\"line_total[{id}]\" value=\"{tot_dec}\" class=\"line_total wc_input_price\" />\
                    </div>\
                    <div class=\"refund\" style=\"display:none;\">\
                        <input type=\"text\" name=\"refund_line_total[{id}]\" placeholder=\"0\" class=\"refund_line_total wc_input_price\" />\
                    </div>\
                </td>\
                <td class=\"line_tax\" width=\"1%\"><div class=\"view\">{tax_fmt}</div></td>\
                <td class=\"wc-order-edit-line-item\" width=\"1%\">\
                    <div class=\"wc-order-edit-line-item-actions\">\
                        <a class=\"edit-order-item tips\" href=\"#\" data-tip=\"Edit item\"></a>\
                        <a class=\"delete-order-item tips\" href=\"#\" data-tip=\"Delete item\"></a>\
                    </div>\
                </td>\
            </tr>",
            id = item.id,
            pid = item.product_id,
            name = esc_html(&item.name),
            qty = item.quantity,
        ));
    }

    let mut shipping_rows = String::new();
    if order.shipping_total_cents > 0 || !order.shipping_method_title.is_empty() {
        let title = if order.shipping_method_title.is_empty() {
            "Shipping"
        } else {
            &order.shipping_method_title
        };
        let ship_fmt = settings.format_price(order.shipping_total_cents);
        let ship_dec = cents_to_decimal_str(order.shipping_total_cents, cur);
        shipping_rows.push_str(&format!(
            "<tr class=\"shipping\" data-order_item_id=\"shipping_0\">\
                <td class=\"thumb\"><div></div></td>\
                <td class=\"name\">\
                    <div class=\"view\">{title}</div>\
                    <div class=\"edit\" style=\"display:none;\">\
                        <input type=\"text\" name=\"shipping_method_title[0]\" value=\"{title}\" />\
                    </div>\
                </td>\
                <td class=\"item_cost\" width=\"1%\">&nbsp;</td>\
                <td class=\"quantity\" width=\"1%\">&nbsp;</td>\
                <td class=\"line_cost\" width=\"1%\">\
                    <div class=\"view\">{ship_fmt}</div>\
                    <div class=\"edit\" style=\"display:none;\">\
                        <input type=\"text\" name=\"shipping_cost[0]\" value=\"{ship_dec}\" class=\"line_total wc_input_price\" />\
                    </div>\
                </td>\
                <td class=\"line_tax\" width=\"1%\">&nbsp;</td>\
                <td class=\"wc-order-edit-line-item\" width=\"1%\"></td>\
            </tr>",
            title = esc_html(title),
        ));
    }

    let mut refund_rows = String::new();
    for rf in refunds {
        let amt_fmt = settings.format_price(rf.amount_cents);
        let reason_html = if rf.reason.is_empty() {
            String::new()
        } else {
            format!("<p class=\"description\">{}</p>", esc_html(&rf.reason))
        };
        refund_rows.push_str(&format!(
            "<tr class=\"refund\" data-order_refund_id=\"{id}\">\
                <td class=\"thumb\"><div></div></td>\
                <td class=\"name\">Refund #{id} - {date}{reason_html}</td>\
                <td class=\"item_cost\" width=\"1%\">&nbsp;</td>\
                <td class=\"quantity\" width=\"1%\">&nbsp;</td>\
                <td class=\"line_cost\" width=\"1%\"><div class=\"view\">-{amt_fmt}</div></td>\
                <td class=\"line_tax\" width=\"1%\">&nbsp;</td>\
                <td class=\"wc-order-edit-line-item\" width=\"1%\">\
                    <div class=\"wc-order-edit-line-item-actions\">\
                        <a class=\"delete_refund\" href=\"#\"></a>\
                    </div>\
                </td>\
            </tr>",
            id = rf.id,
            date = esc_html(&rf.created_at),
        ));
    }

    let coupons_html = if order.coupons.is_empty() {
        String::new()
    } else {
        let chips: String = order
            .coupons
            .iter()
            .map(|code| {
                format!(
                    "<li class=\"code editable\">\
                        <a class=\"tips\" href=\"#\"><span>{c}</span></a>\
                        <a class=\"remove-coupon\" href=\"javascript:void(0)\" data-code=\"{c}\"></a>\
                    </li>",
                    c = esc_html(code)
                )
            })
            .collect();
        format!(
            "<div class=\"wc-used-coupons\">\
                <ul class=\"wc_coupon_list\"><li><strong>Coupon(s)</strong></li>{chips}</ul>\
            </div>"
        )
    };

    let subtotal_fmt = settings.format_price(order.subtotal_cents);
    let discount_fmt = settings.format_price(order.discount_total_cents);
    let shipping_fmt = settings.format_price(order.shipping_total_cents);
    let tax_fmt = settings.format_price(order.tax_total_cents);
    let total_fmt = settings.format_price(order.total_cents);
    let already_refunded_fmt = settings.format_price(order.refunded_total_cents);
    let avail_refund_fmt = settings.format_price(order.refundable_cents());
    let refunded_row = if order.refunded_total_cents > 0 {
        let rf_fmt = settings.format_price(order.refunded_total_cents);
        let net_fmt = settings.format_price(order.refundable_cents());
        format!(
            "<tr><td class=\"label refunded-total\">Refunded:</td><td width=\"1%\"></td><td class=\"total refunded-total\">-{rf_fmt}</td></tr>\
             <tr><td class=\"label\">Net Payment:</td><td width=\"1%\"></td><td class=\"total\">{net_fmt}</td></tr>"
        )
    } else {
        String::new()
    };

    format!(
        "<div class=\"woocommerce_order_items_wrapper wc-order-items-editable\">\
            <table cellpadding=\"0\" cellspacing=\"0\" class=\"woocommerce_order_items\">\
                <thead>\
                    <tr>\
                        <th class=\"item sortable\" colspan=\"2\" data-sort=\"string-ins\">Item</th>\
                        <th class=\"item_cost sortable\" data-sort=\"float\">Cost</th>\
                        <th class=\"quantity sortable\" data-sort=\"int\">Qty</th>\
                        <th class=\"line_cost sortable\" data-sort=\"float\">Total</th>\
                        <th class=\"line_tax\">Tax</th>\
                        <th class=\"wc-order-edit-line-item\" width=\"1%\">&nbsp;</th>\
                    </tr>\
                </thead>\
                <tbody id=\"order_line_items\">{rows}</tbody>\
                <tbody id=\"order_shipping_line_items\">{shipping_rows}</tbody>\
                <tbody id=\"order_fee_line_items\"></tbody>\
                <tbody id=\"order_refunds\">{refund_rows}</tbody>\
            </table>\
        </div>\
        <div class=\"wc-order-data-row wc-order-totals-items wc-order-items-editable\">\
            {coupons_html}\
            <table class=\"wc-order-totals\">\
                <tr><td class=\"label\">Items Subtotal:</td><td width=\"1%\"></td><td class=\"total\">{subtotal_fmt}</td></tr>\
                <tr><td class=\"label\">Coupon(s):</td><td width=\"1%\"></td><td class=\"total\">-{discount_fmt}</td></tr>\
                <tr><td class=\"label\">Shipping:</td><td width=\"1%\"></td><td class=\"total\">{shipping_fmt}</td></tr>\
                <tr><td class=\"label\">Tax:</td><td width=\"1%\"></td><td class=\"total\">{tax_fmt}</td></tr>\
                <tr><td class=\"label\">Order Total:</td><td width=\"1%\"></td><td class=\"total\">{total_fmt}</td></tr>\
                {refunded_row}\
            </table>\
            <div class=\"clear\"></div>\
        </div>\
        <div class=\"wc-order-data-row wc-order-bulk-actions wc-order-data-row-toggle\">\
            <p class=\"add-items\">\
                <button type=\"button\" class=\"button add-line-item\">Add item(s)</button>\
                <button type=\"button\" class=\"button add-coupon\">Apply coupon</button>\
                <button type=\"button\" class=\"button refund-items\">Refund</button>\
                <button type=\"button\" class=\"button button-primary calculate-action\">Recalculate</button>\
            </p>\
        </div>\
        <div class=\"wc-order-data-row wc-order-add-item wc-order-data-row-toggle\" style=\"display:none;\">\
            <button type=\"button\" class=\"button add-order-item\">Add product(s)</button>\
            <button type=\"button\" class=\"button add-order-fee\">Add fee</button>\
            <button type=\"button\" class=\"button add-order-shipping\">Add shipping</button>\
            <button type=\"button\" class=\"button add-order-tax\">Add tax</button>\
            <button type=\"button\" class=\"button cancel-action\">Cancel</button>\
            <button type=\"button\" class=\"button button-primary save-action\">Save</button>\
        </div>\
        <div class=\"wc-order-data-row wc-order-refund-items wc-order-data-row-toggle\" style=\"display:none;\">\
            <table class=\"wc-order-totals\">\
                <tr><td class=\"label\"><label for=\"restock_refunded_items\">Restock refunded items:</label></td><td class=\"total\"><input type=\"checkbox\" id=\"restock_refunded_items\" name=\"restock_refunded_items\" checked=\"checked\" /></td></tr>\
                <tr><td class=\"label\">Amount already refunded:</td><td class=\"total\">-{already_refunded_fmt}</td></tr>\
                <tr><td class=\"label\">Total available to refund:</td><td class=\"total\">{avail_refund_fmt}</td></tr>\
                <tr><td class=\"label\"><label for=\"refund_amount\">Refund amount:</label></td><td class=\"total\"><input type=\"text\" id=\"refund_amount\" name=\"refund_amount\" class=\"wc_input_price\" placeholder=\"0.00\" /></td></tr>\
                <tr><td class=\"label\"><label for=\"refund_reason\">Reason for refund (optional):</label></td><td class=\"total\"><input type=\"text\" id=\"refund_reason\" name=\"refund_reason\" /></td></tr>\
            </table>\
            <div class=\"clear\"></div>\
            <div class=\"refund-actions\">\
                <button type=\"button\" class=\"button button-primary do-manual-refund\">Refund manually</button>\
                <button type=\"button\" class=\"button cancel-action\">Cancel</button>\
                <div class=\"clear\"></div>\
            </div>\
        </div>"
    )
}

/// Render one WooCommerce 11.3.1 order note `<li>` item.
pub fn render_order_note_li(note: &OrderNote) -> String {
    let classes = if note.is_customer_note {
        "note customer-note"
    } else if note.author.eq_ignore_ascii_case("system") {
        "note system-note"
    } else {
        "note"
    };
    let header = if note.is_customer_note {
        "<div class=\"note_header\">Sent to customer</div>"
    } else {
        ""
    };
    let by_text = if note.author.is_empty() || note.author.eq_ignore_ascii_case("system") {
        String::new()
    } else {
        format!(" by {}", esc_html(&note.author))
    };
    format!(
        "<li rel=\"{id}\" class=\"{classes}\">\
            <div class=\"note_content\">\
                {header}\
                <div class=\"note_body\"><p>{body}</p></div>\
            </div>\
            <p class=\"meta\">\
                <abbr class=\"exact-date\" title=\"{date}\">{date}</abbr>{by_text}\
                <a href=\"#\" class=\"delete_note\" role=\"button\">Delete note</a>\
            </p>\
        </li>",
        id = note.id,
        body = esc_html(&note.note),
        date = esc_html(&note.created_at),
    )
}

/// Render WooCommerce 11.3.1 `<ul class="order_notes">...</ul>` HTML fragment.
pub fn render_order_notes_html(notes: &[OrderNote]) -> String {
    if notes.is_empty() {
        return "<ul class=\"order_notes\"><li class=\"no-items\">There are no notes yet.</li></ul>"
            .into();
    }
    let items: String = notes.iter().map(render_order_note_li).collect();
    format!("<ul class=\"order_notes\">{items}</ul>")
}

fn order_items_success_response<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    settings: &CommerceSettings,
) -> PluginRestResponse {
    let order = match get_order(cx, order_id) {
        Ok(Some(o)) => o,
        Ok(None) => return json_error("Order not found."),
        Err(e) => return json_error(&e),
    };
    let refunds = list_order_refunds(cx, order_id).unwrap_or_default();
    let notes = list_order_notes(cx, order_id).unwrap_or_default();
    json_success(json!({
        "html": render_order_items_html(&order, &refunds, settings),
        "notes_html": render_order_notes_html(&notes),
    }))
}

// ============================================================================
// ORDER EDIT AJAX HANDLERS
// ============================================================================

fn ajax_add_order_item<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["order-item"], true) {
        return resp;
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    if order_id <= 0 {
        return json_error("Invalid order ID.");
    }
    let settings = load_settings_arc(cx);
    if let Some(raw_items) = req.param_str("items")
        && let Err(e) = apply_serialized_order_items(cx, order_id, &raw_items, &settings)
    {
        return json_error(&e);
    }

    let mut added = 0usize;
    if let Some(PhpValue::Array(data)) = req.post.get(&php_key("data")) {
        for (_, row) in data.iter() {
            if let PhpValue::Array(entry) = row {
                let raw_id = arr_get_str(entry, "id")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                let qty = arr_get_str(entry, "qty")
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or(1)
                    .max(1);
                if raw_id > 0 {
                    // Check if raw_id is a variation first, otherwise product
                    if let Ok(Some(v)) = get_variation(cx, raw_id) {
                        if let Err(e) =
                            add_order_line_item(cx, order_id, v.product_id, v.id, qty, None)
                        {
                            return json_error(&e);
                        }
                        added += 1;
                    } else if let Err(e) = add_order_line_item(cx, order_id, raw_id, 0, qty, None) {
                        return json_error(&e);
                    } else {
                        added += 1;
                    }
                }
            }
        }
    }

    // Fallback: direct item_to_add / product_id parameter
    if added == 0
        && let Some(pid) = req
            .param_str("item_to_add")
            .or_else(|| req.param_str("product_id"))
            .and_then(|s| s.parse::<i64>().ok())
        && pid > 0
    {
        let qty = req
            .param_str("qty")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(1)
            .max(1);
        if let Err(e) = add_order_line_item(cx, order_id, pid, 0, qty, None) {
            return json_error(&e);
        }
    }

    order_items_success_response(cx, order_id, &settings)
}

fn ajax_add_order_fee<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["order-item"], true) {
        return resp;
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let settings = load_settings_arc(cx);
    let order = match get_order(cx, order_id) {
        Ok(Some(o)) => o,
        _ => return json_error("Invalid order ID."),
    };
    let amount_str = req.param_str("amount").unwrap_or_default();
    let fee_cents = if let Some(pct_str) = amount_str.trim().strip_suffix('%') {
        let pct = pct_str.trim().parse::<f64>().unwrap_or(0.0);
        ((order.subtotal_cents as f64) * pct / 100.0).round() as i64
    } else {
        parse_decimal_to_cents(&amount_str, &settings.currency).unwrap_or(0)
    };
    let fee_name = req
        .param_str("name")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Fee".into());
    let p = cx.host_table_prefix();
    let tbl = format!("{p}wc_order_items");
    let sql = format!(
        "INSERT INTO {tbl} (order_id, product_id, variation_id, name, sku, quantity, unit_price_cents, subtotal_cents, total_cents, tax_cents, meta_json) \
         VALUES ({order_id}, 0, 0, {name}, '', 1, {fee_cents}, {fee_cents}, {fee_cents}, 0, {meta})",
        name = sql_str(cx, &fee_name),
        meta = sql_str(cx, r#"{"item_type":"fee"}"#),
    );
    if let Err(e) = insert_returning_id(cx, &sql, &tbl) {
        return json_error(&e);
    }
    let _ = recalculate_order_totals_sql(
        cx,
        order_id,
        order.discount_total_cents,
        order.shipping_total_cents,
        order.tax_total_cents,
        None,
    );
    let _ = add_order_note(
        cx,
        order_id,
        "Admin",
        &format!(
            "Added fee: {} ({}).",
            fee_name,
            settings.format_price(fee_cents)
        ),
        false,
    );
    order_items_success_response(cx, order_id, &settings)
}

fn ajax_add_order_shipping<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["order-item"], true) {
        return resp;
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let settings = load_settings_arc(cx);
    let order = match get_order(cx, order_id) {
        Ok(Some(o)) => o,
        _ => return json_error("Invalid order ID."),
    };
    let cost_cents = req
        .param_str("cost")
        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
        .unwrap_or(0);
    let new_ship = order.shipping_total_cents + cost_cents.max(0);
    let p = cx.host_table_prefix();
    let title = req
        .param_str("method_title")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if order.shipping_method_title.is_empty() {
                "Shipping".into()
            } else {
                order.shipping_method_title.clone()
            }
        });
    let _ = cx.host_db_execute(&format!(
        "UPDATE {p}wc_orders SET shipping_method_title = {} WHERE id = {order_id}",
        sql_str(cx, &title)
    ));
    let _ = recalculate_order_totals_sql(
        cx,
        order_id,
        order.discount_total_cents,
        new_ship,
        order.tax_total_cents,
        None,
    );
    order_items_success_response(cx, order_id, &settings)
}

fn ajax_add_order_tax<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["order-item"], true) {
        return resp;
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let rate_id = req
        .param_str("rate_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let settings = load_settings_arc(cx);
    let order = match get_order(cx, order_id) {
        Ok(Some(o)) => o,
        _ => return json_error("Invalid order ID."),
    };
    let rates = list_tax_rates(cx).unwrap_or_default();
    if let Some(rate) = rates.iter().find(|r| r.id == rate_id) {
        let taxable = (order.subtotal_cents - order.discount_total_cents).max(0);
        let added_tax = crate::money::apply_bps(taxable, rate.rate_bps);
        let _ = recalculate_order_totals_sql(
            cx,
            order_id,
            order.discount_total_cents,
            order.shipping_total_cents,
            order.tax_total_cents + added_tax,
            None,
        );
    }
    order_items_success_response(cx, order_id, &settings)
}

fn ajax_add_coupon_discount<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["order-item"], true) {
        return resp;
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let code = req
        .param_str("coupon")
        .unwrap_or_default()
        .trim()
        .to_owned();
    if order_id <= 0 || code.is_empty() {
        return json_error("Missing order ID or coupon code.");
    }
    let settings = load_settings_arc(cx);
    let order = match get_order(cx, order_id) {
        Ok(Some(o)) => o,
        _ => return json_error("Order not found."),
    };
    let coupon = match get_coupon_by_code(cx, &code) {
        Ok(Some(c)) => c,
        _ => return json_error(&format!("Coupon \"{code}\" does not exist.")),
    };
    let lines: Vec<DiscountableLine> = order
        .items
        .iter()
        .map(|i| DiscountableLine {
            product_id: i.product_id,
            quantity: i.quantity,
            line_subtotal_cents: i.subtotal_cents,
        })
        .collect();
    let discount_cents = calculate_discount_cents(&coupon, &lines);
    let mut coupons = order.coupons.clone();
    if !coupons.iter().any(|c| c.eq_ignore_ascii_case(&coupon.code)) {
        coupons.push(coupon.code.clone());
    }
    let coupons_json = serde_json::to_string(&coupons).unwrap_or_else(|_| "[]".into());
    let _ = recalculate_order_totals_sql(
        cx,
        order_id,
        order.discount_total_cents + discount_cents,
        if coupon.free_shipping {
            0
        } else {
            order.shipping_total_cents
        },
        order.tax_total_cents,
        Some(&coupons_json),
    );
    let _ = add_order_note(
        cx,
        order_id,
        "Admin",
        &format!(
            "Applied coupon {} (-{}).",
            coupon.code,
            settings.format_price(discount_cents)
        ),
        false,
    );
    order_items_success_response(cx, order_id, &settings)
}

fn ajax_remove_order_coupon<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["order-item"], true) {
        return resp;
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let code = req
        .param_str("coupon")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let settings = load_settings_arc(cx);
    let order = match get_order(cx, order_id) {
        Ok(Some(o)) => o,
        _ => return json_error("Order not found."),
    };
    let mut coupons = order.coupons.clone();
    coupons.retain(|c| !c.eq_ignore_ascii_case(&code));
    // Recompute remaining coupon discount
    let lines: Vec<DiscountableLine> = order
        .items
        .iter()
        .map(|i| DiscountableLine {
            product_id: i.product_id,
            quantity: i.quantity,
            line_subtotal_cents: i.subtotal_cents,
        })
        .collect();
    let mut remaining_discount = 0i64;
    for rem_code in &coupons {
        if let Ok(Some(c)) = get_coupon_by_code(cx, rem_code) {
            remaining_discount += calculate_discount_cents(&c, &lines);
        }
    }
    let coupons_json = serde_json::to_string(&coupons).unwrap_or_else(|_| "[]".into());
    let _ = recalculate_order_totals_sql(
        cx,
        order_id,
        remaining_discount,
        order.shipping_total_cents,
        order.tax_total_cents,
        Some(&coupons_json),
    );
    let _ = add_order_note(
        cx,
        order_id,
        "Admin",
        &format!("Removed coupon {code}."),
        false,
    );
    order_items_success_response(cx, order_id, &settings)
}

fn ajax_remove_order_item<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["order-item"], true) {
        return resp;
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let settings = load_settings_arc(cx);
    if let Some(raw_items) = req.param_str("items") {
        let _ = apply_serialized_order_items(cx, order_id, &raw_items, &settings);
    }
    let ids = arr_get_i64_list(&req.post, "order_item_ids");
    for item_id in ids {
        if let Err(e) = remove_order_line_item(cx, order_id, item_id) {
            return json_error(&e);
        }
    }
    order_items_success_response(cx, order_id, &settings)
}

fn ajax_remove_order_tax<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["order-item"], true) {
        return resp;
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let settings = load_settings_arc(cx);
    let order = match get_order(cx, order_id) {
        Ok(Some(o)) => o,
        _ => return json_error("Order not found."),
    };
    let p = cx.host_table_prefix();
    let _ = cx.host_db_execute(&format!(
        "UPDATE {p}wc_order_items SET tax_cents = 0 WHERE order_id = {order_id}"
    ));
    let _ = recalculate_order_totals_sql(
        cx,
        order_id,
        order.discount_total_cents,
        order.shipping_total_cents,
        0,
        None,
    );
    order_items_success_response(cx, order_id, &settings)
}

fn ajax_calc_line_taxes<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["calc-totals", "order-item"], true) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, String::new());
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let settings = load_settings_arc(cx);
    if let Some(raw_items) = req.param_str("items") {
        let _ = apply_serialized_order_items(cx, order_id, &raw_items, &settings);
    }
    let Some(order) = get_order(cx, order_id).ok().flatten() else {
        return html_resp(404, String::new());
    };
    let country = req
        .param_str("country")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| order.billing.country.clone());
    let state = req
        .param_str("state")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| order.billing.state.clone());
    let postcode = req
        .param_str("postcode")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| order.billing.postcode.clone());
    let city = req
        .param_str("city")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| order.billing.city.clone());

    let all_rates = list_tax_rates(cx).unwrap_or_default();
    let rates: Vec<crate::tax_shipping::TaxRate> = all_rates
        .into_iter()
        .filter(|r| {
            (r.country.is_empty() || r.country.eq_ignore_ascii_case(&country))
                && (r.state.is_empty() || r.state.eq_ignore_ascii_case(&state))
                && (r.postcode.is_empty() || r.postcode.eq_ignore_ascii_case(&postcode))
                && (r.city.is_empty() || r.city.eq_ignore_ascii_case(&city))
        })
        .collect();
    let taxable = (order.subtotal_cents - order.discount_total_cents).max(0);
    let (tax_total, _) = if settings.taxes_enabled {
        calculate_taxes(
            &rates,
            taxable,
            order.shipping_total_cents,
            settings.prices_include_tax,
        )
    } else {
        (0, Vec::new())
    };
    let _ = recalculate_order_totals_sql(
        cx,
        order_id,
        order.discount_total_cents,
        order.shipping_total_cents,
        tax_total,
        None,
    );
    let updated = get_order(cx, order_id).ok().flatten().unwrap_or(order);
    let refunds = list_order_refunds(cx, order_id).unwrap_or_default();
    html_resp(200, render_order_items_html(&updated, &refunds, &settings))
}

fn ajax_save_order_items<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["order-item"], true) {
        return resp;
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let settings = load_settings_arc(cx);
    if let Some(raw_items) = req.param_str("items")
        && let Err(e) = apply_serialized_order_items(cx, order_id, &raw_items, &settings)
    {
        return json_error(&e);
    }
    order_items_success_response(cx, order_id, &settings)
}

fn ajax_load_order_items<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, String::new());
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let settings = load_settings_arc(cx);
    let Some(order) = get_order(cx, order_id).ok().flatten() else {
        return html_resp(404, String::new());
    };
    let refunds = list_order_refunds(cx, order_id).unwrap_or_default();
    html_resp(200, render_order_items_html(&order, &refunds, &settings))
}

fn ajax_refund_line_items<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["order-item"], true) {
        return resp;
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let settings = load_settings_arc(cx);
    let refund_amount_str = req.param_str("refund_amount").unwrap_or_default();
    let refund_amount_cents = parse_decimal_to_cents(&refund_amount_str, &settings.currency);
    let reason = req.param_str("refund_reason").unwrap_or_default();
    let restock = req
        .param_str("restock_refunded_items")
        .is_some_and(|v| matches!(v.as_str(), "true" | "1" | "yes"));

    let qtys_json: JsonValue = req
        .param_str("line_item_qtys")
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(JsonValue::Null);
    let totals_json: JsonValue = req
        .param_str("line_item_totals")
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(JsonValue::Null);

    let mut line_items = Vec::new();
    if let Some(map) = totals_json.as_object() {
        for (item_id_str, tot_val) in map {
            let Ok(order_item_id) = item_id_str.parse::<i64>() else {
                continue;
            };
            let qty = qtys_json
                .get(item_id_str)
                .and_then(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                })
                .unwrap_or(0) as i32;
            let tot_str = match tot_val {
                JsonValue::String(s) => s.clone(),
                JsonValue::Number(n) => n.to_string(),
                _ => String::new(),
            };
            let refund_total_cents =
                parse_decimal_to_cents(&tot_str, &settings.currency).unwrap_or(0);
            if qty > 0 || refund_total_cents > 0 {
                line_items.push(RefundLineItem {
                    order_item_id,
                    product_id: 0,
                    variation_id: 0,
                    quantity: qty,
                    refund_total_cents,
                    refund_tax_cents: 0,
                });
            }
        }
    }

    match create_itemized_refund(
        cx,
        order_id,
        line_items,
        refund_amount_cents,
        &reason,
        restock,
    ) {
        Ok(_) => {
            let status = get_order(cx, order_id)
                .ok()
                .flatten()
                .map(|o| {
                    if o.status == "refunded" {
                        "fully_refunded"
                    } else {
                        "partially_refunded"
                    }
                })
                .unwrap_or("partially_refunded");
            json_success(json!({ "status": status }))
        }
        Err(e) => json_error(&e),
    }
}

fn ajax_delete_refund<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["order-item"], true) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, String::new());
    }
    let refund_ids = arr_get_i64_list(&req.post, "refund_id");
    let p = cx.host_table_prefix();
    for rid in refund_ids {
        if let Ok(rows) = cx.host_db_query(&format!(
            "SELECT order_id, amount_cents FROM {p}wc_order_refunds WHERE id = {rid}"
        )) && let Some(row) = rows.first()
        {
            let order_id = row_i64(row, "order_id").unwrap_or(0);
            let amt = row_i64(row, "amount_cents").unwrap_or(0);
            let _ =
                cx.host_db_execute(&format!("DELETE FROM {p}wc_order_refunds WHERE id = {rid}"));
            if order_id > 0
                && let Ok(Some(order)) = get_order(cx, order_id)
            {
                let next_refunded = (order.refunded_total_cents - amt).max(0);
                let _ = cx.host_db_execute(&format!(
                    "UPDATE {p}wc_orders SET refunded_total_cents = {next_refunded} WHERE id = {order_id}"
                ));
            }
        }
    }
    html_resp(200, String::new())
}

fn ajax_add_order_note<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["add-order-note"], true) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, String::new());
    }
    let post_id = req
        .param_str("post_id")
        .or_else(|| req.param_str("order_id"))
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let note_text = req.param_str("note").unwrap_or_default();
    let note_type = req.param_str("note_type").unwrap_or_default();
    let is_customer = note_type.trim().eq_ignore_ascii_case("customer");
    if post_id <= 0 || note_text.trim().is_empty() {
        return html_resp(200, String::new());
    }
    let author = cx
        .host_user_info(req.user_id)
        .map(|u| u.display_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Admin".into());
    match add_order_note(cx, post_id, &author, note_text.trim(), is_customer) {
        Ok(note) => html_resp(200, render_order_note_li(&note)),
        Err(_) => html_resp(200, String::new()),
    }
}

fn ajax_delete_order_note<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["delete-order-note"], true) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, String::new());
    }
    if let Some(note_id) = req.param_str("note_id").and_then(|s| s.parse::<i64>().ok())
        && note_id > 0
    {
        let p = cx.host_table_prefix();
        let _ = cx.host_db_execute(&format!(
            "DELETE FROM {p}wc_order_notes WHERE id = {note_id}"
        ));
    }
    html_resp(200, String::new())
}

fn ajax_grant_access_to_download<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["grant-access"], true) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, String::new());
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let Some(order) = get_order(cx, order_id).ok().flatten() else {
        return html_resp(200, String::new());
    };
    let _ = grant_downloads_for_order(cx, &order);
    let perms = list_downloads_for_order(cx, order_id).unwrap_or_default();
    let mut html = String::new();
    for (idx, perm) in perms.iter().enumerate() {
        html.push_str(&format!(
            "<div class=\"wc-metabox closed\" data-permission_id=\"{id}\">\
                <h3>\
                    <button type=\"button\" rel=\"{pid},{did}\" class=\"revoke_access button\">Revoke access</button>\
                    <div class=\"handlediv\" title=\"Click to toggle\"></div>\
                    <strong>#{pid} &mdash; {fname}</strong>\
                    <input type=\"hidden\" name=\"permission_id[{idx}]\" value=\"{id}\" />\
                </h3>\
            </div>",
            id = perm.id,
            pid = perm.product_id,
            did = esc_html(&perm.download_id),
            fname = esc_html(&perm.file_name),
        ));
    }
    html_resp(200, html)
}

fn ajax_revoke_access_to_download<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["revoke-access"], true) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, String::new());
    }
    let p = cx.host_table_prefix();
    if let Some(perm_id) = req
        .param_str("permission_id")
        .and_then(|s| s.parse::<i64>().ok())
        && perm_id > 0
    {
        let _ = cx.host_db_execute(&format!(
            "DELETE FROM {p}wc_download_permissions WHERE id = {perm_id}"
        ));
    } else if let (Some(order_id), Some(product_id)) = (
        req.param_str("order_id")
            .and_then(|s| s.parse::<i64>().ok()),
        req.param_str("product_id")
            .and_then(|s| s.parse::<i64>().ok()),
    ) {
        let _ = cx.host_db_execute(&format!(
            "DELETE FROM {p}wc_download_permissions WHERE order_id = {order_id} AND product_id = {product_id}"
        ));
    }
    html_resp(200, String::new())
}

fn ajax_get_customer_details<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if ensure_schema(cx).is_err() {
        return json_resp(500, json!({}));
    }
    let user_id = req
        .param_str("user_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    if let Ok(Some(c)) = get_customer(cx, user_id) {
        return json_resp(
            200,
            json!({
                "billing": c.billing,
                "shipping": c.shipping
            }),
        );
    }
    if user_id > 0
        && let Some(u) = cx.host_user_info(user_id as u64)
    {
        let (first_name, last_name) = u
            .display_name
            .split_once(' ')
            .map_or((u.display_name.clone(), String::new()), |(f, l)| {
                (f.to_owned(), l.to_owned())
            });
        let billing = Address {
            first_name,
            last_name,
            email: u.email,
            ..Default::default()
        };
        return json_resp(
            200,
            json!({
                "billing": billing,
                "shipping": Address::default()
            }),
        );
    }
    json_resp(
        200,
        json!({
            "billing": Address::default(),
            "shipping": Address::default()
        }),
    )
}

fn ajax_get_order_details<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let Some(order) = get_order(cx, order_id).ok().flatten() else {
        return json_error("Order not found.");
    };
    let settings = load_settings_arc(cx);
    let format_escaped_address = |addr: &Address| -> String {
        format_address(addr)
            .split('\n')
            .map(esc_html)
            .collect::<Vec<_>>()
            .join("<br/>")
    };
    let billing_fmt = format_escaped_address(&order.billing);
    let shipping_fmt = format_escaped_address(&order.shipping);

    let mut item_rows = String::new();
    for item in &order.items {
        item_rows.push_str(&format!(
            "<tr class=\"wc-order-preview-table__item\">\
                <td class=\"wc-order-preview-table__column--product\">{name}</td>\
                <td class=\"wc-order-preview-table__column--quantity\">{qty}</td>\
                <td class=\"wc-order-preview-table__column--tax\">{tax}</td>\
                <td class=\"wc-order-preview-table__column--total\">{tot}</td>\
            </tr>",
            name = esc_html(&item.name),
            qty = item.quantity,
            tax = esc_html(&settings.format_price(item.tax_cents)),
            tot = esc_html(&settings.format_price(item.total_cents)),
        ));
    }
    let item_html = format!(
        "<div class=\"wc-order-preview-table-wrapper\">\
            <table cellspacing=\"0\" class=\"wc-order-preview-table\">\
                <thead><tr>\
                    <th class=\"wc-order-preview-table__column--product\">Product</th>\
                    <th class=\"wc-order-preview-table__column--quantity\">Quantity</th>\
                    <th class=\"wc-order-preview-table__column--tax\">Tax</th>\
                    <th class=\"wc-order-preview-table__column--total\">Total</th>\
                </tr></thead>\
                <tbody>{item_rows}</tbody>\
            </table>\
        </div>"
    );

    let nonce = esc_html(&cx.host_create_nonce("woocommerce-mark-order-status"));
    let ajax_base = esc_html(&cx.host_admin_url("admin-ajax.php"));
    let mut actions_html = String::new();
    if order.status != "processing" {
        actions_html.push_str(&format!(
            "<a class=\"button wc-action-button wc-action-button-processing processing\" href=\"{ajax_base}?action=woocommerce_mark_order_status&amp;status=processing&amp;order_id={id}&amp;_wpnonce={nonce}\">Processing</a> ",
            id = order.id
        ));
    }
    if order.status != "completed" {
        actions_html.push_str(&format!(
            "<a class=\"button wc-action-button wc-action-button-complete complete\" href=\"{ajax_base}?action=woocommerce_mark_order_status&amp;status=completed&amp;order_id={id}&amp;_wpnonce={nonce}\">Complete</a>",
            id = order.id
        ));
    }

    let payment_via = if order.transaction_id.is_empty() {
        order.payment_method_title.clone()
    } else {
        format!("{} ({})", order.payment_method_title, order.transaction_id)
    };

    json_success(json!({
        "data": order_to_wc_json(&order, &settings),
        "is_editable": true,
        "order_number": order.order_number,
        "item_html": item_html,
        "actions_html": actions_html,
        "ship_to_billing": false,
        "needs_shipping": !order.shipping.is_empty() || order.shipping_total_cents > 0,
        "formatted_billing_address": if billing_fmt.is_empty() { "N/A".to_owned() } else { billing_fmt },
        "formatted_shipping_address": if shipping_fmt.is_empty() { "N/A".to_owned() } else { shipping_fmt },
        "shipping_address_map_url": "",
        "payment_via": payment_via,
        "shipping_via": order.shipping_method_title,
        "status": order.status,
        "status_name": order_status_label(&order.status),
    }))
}

fn ajax_mark_order_status<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["woocommerce-mark-order-status"], false) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return die_forbidden();
    }
    let order_id = req
        .param_str("order_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let raw_status = req.param_str("status").unwrap_or_default();
    let trimmed = raw_status.trim();
    let status = trimmed.strip_prefix("wc-").unwrap_or(trimmed).to_owned();
    if order_id > 0 && !status.is_empty() {
        let _ = update_order_status(
            cx,
            order_id,
            &status,
            Some("Order status changed via quick action."),
            "Admin",
        );
    }
    let redirect = cx.host_admin_url("admin.php?page=wc-orders");
    PluginRestResponse {
        status: 302,
        headers: vec![("Location".into(), redirect)],
        body: Vec::new(),
    }
}

fn search_products_map<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
    include_variations: bool,
) -> PluginRestResponse {
    if !can_edit_orders(cx) && !can_edit_products(cx) {
        return die_forbidden();
    }
    if ensure_schema(cx).is_err() {
        return json_resp(200, json!({}));
    }
    let term = req.param_str("term").unwrap_or_default().trim().to_owned();
    let limit = req
        .param_str("limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(30)
        .clamp(1, 100);
    let res = list_products(
        cx,
        &ProductFilter {
            search: (!term.is_empty()).then_some(term),
            page: 1,
            per_page: limit,
            ..Default::default()
        },
    );
    let mut map = JsonMap::new();
    if let Ok(page) = res {
        for p in page.products {
            let label = if p.sku.is_empty() {
                format!("{} (#{})", p.name, p.id)
            } else {
                format!("{} (#{} - {})", p.name, p.id, p.sku)
            };
            map.insert(p.id.to_string(), JsonValue::String(label));
            if include_variations
                && p.product_type == ProductType::Variable
                && let Ok(vars) = list_variations(cx, p.id)
            {
                for v in vars {
                    let vlabel = v.label();
                    let text = if vlabel.is_empty() {
                        format!("{} (#{})", p.name, v.id)
                    } else {
                        format!("{} - {} (#{})", p.name, vlabel, v.id)
                    };
                    map.insert(v.id.to_string(), JsonValue::String(text));
                }
            }
        }
    }
    json_resp(200, JsonValue::Object(map))
}

fn ajax_json_search_products_and_variations<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    search_products_map(cx, req, true)
}

fn ajax_json_search_products<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    search_products_map(cx, req, false)
}

fn ajax_json_search_customers<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    if ensure_schema(cx).is_err() {
        return json_resp(200, json!({}));
    }
    let term = req
        .param_str("term")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let mut map = JsonMap::new();
    for prof in list_customer_profiles(cx, None, 1, 100)
        .map(|(v, _)| v)
        .unwrap_or_default()
    {
        let name = format!("{} {}", prof.first_name, prof.last_name)
            .trim()
            .to_owned();
        let hay = format!("{name} {} {}", prof.email, prof.username).to_ascii_lowercase();
        if term.is_empty() || hay.contains(&term) {
            let label = format!("{} (#{} &ndash; {})", name, prof.id, prof.email);
            map.insert(prof.id.to_string(), JsonValue::String(label));
        }
    }
    for u in cx.host_list_users(100) {
        let key = u.id.to_string();
        if map.contains_key(&key) {
            continue;
        }
        let hay = format!("{} {} {}", u.display_name, u.login, u.email).to_ascii_lowercase();
        if term.is_empty() || hay.contains(&term) {
            let label = format!("{} (#{} &ndash; {})", u.display_name, u.id, u.email);
            map.insert(key, JsonValue::String(label));
        }
    }
    if map.is_empty() {
        for (idx, c) in list_customers(cx)
            .unwrap_or_default()
            .into_iter()
            .enumerate()
        {
            let hay = format!("{} {}", c.name, c.email).to_ascii_lowercase();
            if term.is_empty() || hay.contains(&term) {
                let id = if c.customer_id > 0 {
                    c.customer_id as usize
                } else {
                    idx + 1
                };
                map.insert(
                    id.to_string(),
                    JsonValue::String(format!("{} (&ndash; {})", c.name, c.email)),
                );
            }
        }
    }
    json_resp(200, JsonValue::Object(map))
}

fn ajax_json_search_order_metakeys<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_orders(cx) {
        return die_forbidden();
    }
    let term = req
        .param_str("term")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let defaults = [
        "delivery_instructions",
        "gift_message",
        "purchase_order_number",
        "tracking_number",
        "warehouse_location",
    ];
    let mut map = JsonMap::new();
    for k in defaults {
        if term.is_empty() || k.contains(&term) {
            map.insert(k.to_owned(), JsonValue::String(k.to_owned()));
        }
    }
    json_resp(200, JsonValue::Object(map))
}

fn ajax_json_search_categories<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_products(cx) {
        return die_forbidden();
    }
    if ensure_schema(cx).is_err() {
        return json_resp(200, json!({}));
    }
    let term = req
        .param_str("term")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let mut map = JsonMap::new();
    for c in list_categories(cx).unwrap_or_default() {
        let hay = format!("{} {}", c.name, c.slug).to_ascii_lowercase();
        if term.is_empty() || hay.contains(&term) {
            map.insert(c.slug, JsonValue::String(c.name));
        }
    }
    json_resp(200, JsonValue::Object(map))
}

// ============================================================================
// PRODUCT EDIT AJAX HANDLERS
// ============================================================================

fn ajax_feature_product<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_products(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["woocommerce-feature-product"], false) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return die_forbidden();
    }
    let product_id = req
        .param_str("product_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    if let Ok(Some(mut prod)) = get_product(cx, product_id) {
        prod.featured = !prod.featured;
        let _ = update_product(cx, prod);
    }
    let redirect = cx.host_admin_url("edit.php?post_type=product");
    PluginRestResponse {
        status: 302,
        headers: vec![("Location".into(), redirect)],
        body: Vec::new(),
    }
}

/// Render WooCommerce 11.3.1 `html-product-attribute.php` metabox HTML.
pub fn render_product_attribute_html(index: usize, attr: &ProductAttribute) -> String {
    let display_name = if attr.name.is_empty() {
        "New attribute"
    } else {
        attr.name.as_str()
    };
    let placeholder_cls = if attr.name.is_empty() {
        " placeholder"
    } else {
        ""
    };
    let values = attr.options.join(" | ");
    let vis_checked = if attr.visible {
        " checked=\"checked\""
    } else {
        ""
    };
    let var_checked = if attr.variation {
        " checked=\"checked\""
    } else {
        ""
    };
    let slug = slugify(&attr.name);
    format!(
        "<div data-taxonomy=\"{slug}\" class=\"woocommerce_attribute wc-metabox postbox open\" rel=\"{index}\">\
            <h3>\
                <div class=\"handlediv\" title=\"Click to toggle\"></div>\
                <div class=\"tips sort\" data-tip=\"Drag and drop to set admin attribute order\"></div>\
                <a href=\"#\" class=\"remove_row delete\">Remove</a>\
                <strong class=\"attribute_name{placeholder_cls}\">{display_name}</strong>\
            </h3>\
            <div class=\"woocommerce_attribute_data wc-metabox-content\">\
                <table cellpadding=\"0\" cellspacing=\"0\">\
                    <tbody>\
                        <tr>\
                            <td class=\"attribute_name\">\
                                <label>Name:</label>\
                                <input type=\"text\" class=\"attribute_name\" name=\"attribute_names[{index}]\" value=\"{raw_name}\" placeholder=\"e.g. length or weight\" />\
                                <input type=\"hidden\" name=\"attribute_position[{index}]\" class=\"attribute_position\" value=\"{index}\" />\
                            </td>\
                            <td rowspan=\"3\">\
                                <label>Value(s):</label>\
                                <textarea name=\"attribute_values[{index}]\" cols=\"5\" rows=\"5\" placeholder=\"Enter options for customers to choose from, f.e. &quot;Blue&quot; or &quot;Large&quot;. Use &quot;|&quot; to separate different options.\">{values}</textarea>\
                            </td>\
                        </tr>\
                        <tr>\
                            <td>\
                                <label><input type=\"checkbox\" class=\"checkbox\" name=\"attribute_visibility[{index}]\" value=\"1\"{vis_checked} /> Visible on the product page</label>\
                            </td>\
                        </tr>\
                        <tr>\
                            <td>\
                                <div class=\"enable_variation show_if_variable\">\
                                    <label><input type=\"checkbox\" class=\"checkbox\" name=\"attribute_variation[{index}]\" value=\"1\"{var_checked} /> Used for variations</label>\
                                </div>\
                            </td>\
                        </tr>\
                    </tbody>\
                </table>\
            </div>\
        </div>",
        slug = esc_html(&slug),
        display_name = esc_html(display_name),
        raw_name = esc_html(&attr.name),
        values = esc_html(&values),
    )
}

fn ajax_add_attribute<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_products(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["add-attribute"], true) {
        return resp;
    }
    let idx = req
        .param_str("i")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let taxonomy = req.param_str("taxonomy").unwrap_or_default();
    let product_type = req
        .param_str("product_type")
        .unwrap_or_else(|| "simple".into());
    let name = if taxonomy.is_empty() {
        String::new()
    } else {
        list_attributes(cx)
            .ok()
            .and_then(|attrs| {
                attrs
                    .into_iter()
                    .find(|a| a.slug == taxonomy || format!("pa_{}", a.slug) == taxonomy)
                    .map(|a| a.name)
            })
            .unwrap_or_else(|| taxonomy.trim_start_matches("pa_").to_owned())
    };
    let attr = ProductAttribute {
        name,
        options: Vec::new(),
        visible: true,
        variation: product_type == "variable",
    };
    html_resp(200, render_product_attribute_html(idx, &attr))
}

fn ajax_save_attributes<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_products(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["save-attributes"], true) {
        return resp;
    }
    if let Err(e) = ensure_schema(cx) {
        return json_error(&e);
    }
    let post_id = req
        .param_str("post_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let Some(mut prod) = get_product(cx, post_id).ok().flatten() else {
        return json_error("Product not found.");
    };
    let raw_data = req.param_str("data").unwrap_or_default();
    let parsed = parse_str_arrays(raw_data.as_bytes());

    let mut new_attrs = Vec::new();
    if let Some(PhpValue::Array(names)) = parsed.get(&php_key("attribute_names")) {
        let values_arr = match parsed.get(&php_key("attribute_values")) {
            Some(PhpValue::Array(a)) => Some(a),
            _ => None,
        };
        let vis_arr = match parsed.get(&php_key("attribute_visibility")) {
            Some(PhpValue::Array(a)) => Some(a),
            _ => None,
        };
        let var_arr = match parsed.get(&php_key("attribute_variation")) {
            Some(PhpValue::Array(a)) => Some(a),
            _ => None,
        };

        for (k, name_val) in names.iter() {
            let name = php_val_str(name_val).unwrap_or_default().trim().to_owned();
            if name.is_empty() {
                continue;
            }
            let opts_raw = values_arr
                .and_then(|a| a.get(k))
                .and_then(php_val_str)
                .unwrap_or_default();
            let options: Vec<String> = opts_raw
                .split('|')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            let visible = vis_arr
                .and_then(|a| a.get(k))
                .and_then(php_val_str)
                .is_some_and(|v| v == "1" || v == "true" || v == "on");
            let variation = var_arr
                .and_then(|a| a.get(k))
                .and_then(php_val_str)
                .is_some_and(|v| v == "1" || v == "true" || v == "on");
            new_attrs.push(ProductAttribute {
                name,
                options,
                visible,
                variation,
            });
        }
    }

    prod.attributes = new_attrs;
    let saved = match update_product(cx, prod) {
        Ok(p) => p,
        Err(e) => return json_error(&e),
    };
    let html: String = saved
        .attributes
        .iter()
        .enumerate()
        .map(|(i, a)| render_product_attribute_html(i, a))
        .collect();
    json_success(json!({ "html": html }))
}

/// Render WooCommerce 11.3.1 `html-variation-admin.php` metabox HTML.
pub fn render_variation_admin_html(
    loop_idx: usize,
    product: &Product,
    variation: &ProductVariation,
    settings: &CommerceSettings,
) -> String {
    let cur = &settings.currency;
    let reg_price = cents_to_decimal_str(variation.regular_price_cents, cur);
    let sale_price = variation
        .sale_price_cents
        .map(|c| cents_to_decimal_str(c, cur))
        .unwrap_or_default();
    let manage_checked = if variation.manage_stock {
        " checked=\"checked\""
    } else {
        ""
    };
    let enabled_checked = if variation.status == "publish" {
        " checked=\"checked\""
    } else {
        ""
    };

    let mut selects = String::new();
    for attr in &product.attributes {
        if !attr.variation {
            continue;
        }
        let slug = slugify(&attr.name);
        let selected = variation
            .attributes
            .get(&attr.name)
            .or_else(|| variation.attributes.get(&slug))
            .map(String::as_str)
            .unwrap_or("");
        selects.push_str(&format!(
            "<select name=\"attribute_{slug}[{loop_idx}]\">\
                <option value=\"\">Any {label}&hellip;</option>",
            slug = esc_html(&slug),
            label = esc_html(&attr.name),
        ));
        for opt in &attr.options {
            let sel = if opt.eq_ignore_ascii_case(selected) {
                " selected=\"selected\""
            } else {
                ""
            };
            selects.push_str(&format!(
                "<option value=\"{v}\"{sel}>{v}</option>",
                v = esc_html(opt)
            ));
        }
        selects.push_str("</select>");
    }

    format!(
        "<div class=\"woocommerce_variation wc-metabox closed\">\
            <h3>\
                <a href=\"javascript:void(0)\" class=\"edit_variation edit\">Edit</a>\
                <a href=\"#\" class=\"remove_variation delete\" rel=\"{vid}\">Remove</a>\
                <div class=\"tips sort\" data-tip=\"Drag and drop to set admin variation order\"></div>\
                <strong>#{vid} </strong>\
                {selects}\
                <input type=\"hidden\" name=\"variable_post_id[{loop_idx}]\" value=\"{vid}\" />\
                <input type=\"hidden\" class=\"variation_menu_order\" name=\"variation_menu_order[{loop_idx}]\" value=\"{loop_idx}\" />\
            </h3>\
            <div class=\"woocommerce_variable_attributes wc-metabox-content\" style=\"display:none;\">\
                <div class=\"data\">\
                    <p class=\"form-row form-row-first\">\
                        <label>SKU</label>\
                        <input type=\"text\" class=\"short\" name=\"variable_sku[{loop_idx}]\" value=\"{sku}\" />\
                    </p>\
                    <p class=\"form-row form-row-last options\">\
                        <label><input type=\"checkbox\" class=\"checkbox\" name=\"variable_enabled[{loop_idx}]\" value=\"on\"{enabled_checked} /> Enabled</label>\
                        <label><input type=\"checkbox\" class=\"checkbox variable_manage_stock\" name=\"variable_manage_stock[{loop_idx}]\" value=\"on\"{manage_checked} /> Manage stock?</label>\
                    </p>\
                    <p class=\"form-row form-row-first\">\
                        <label>Regular price ({sym})</label>\
                        <input type=\"text\" class=\"short wc_input_price\" name=\"variable_regular_price[{loop_idx}]\" value=\"{reg_price}\" />\
                    </p>\
                    <p class=\"form-row form-row-last\">\
                        <label>Sale price ({sym})</label>\
                        <input type=\"text\" class=\"short wc_input_price\" name=\"variable_sale_price[{loop_idx}]\" value=\"{sale_price}\" />\
                    </p>\
                    <p class=\"form-row form-row-first\">\
                        <label>Stock quantity</label>\
                        <input type=\"number\" class=\"short\" name=\"variable_stock[{loop_idx}]\" value=\"{stock}\" />\
                    </p>\
                    <p class=\"form-row form-row-last\">\
                        <label>Stock status</label>\
                        <select name=\"variable_stock_status[{loop_idx}]\">\
                            <option value=\"instock\"{s_in}>In stock</option>\
                            <option value=\"outofstock\"{s_out}>Out of stock</option>\
                            <option value=\"onbackorder\"{s_bo}>On backorder</option>\
                        </select>\
                    </p>\
                </div>\
            </div>\
        </div>",
        vid = variation.id,
        sku = esc_html(&variation.sku),
        sym = esc_html(crate::money::currency_info(cur).symbol),
        stock = variation.stock_quantity,
        s_in = if variation.stock_status == "instock" {
            " selected"
        } else {
            ""
        },
        s_out = if variation.stock_status == "outofstock" {
            " selected"
        } else {
            ""
        },
        s_bo = if variation.stock_status == "onbackorder" {
            " selected"
        } else {
            ""
        },
    )
}

fn ajax_load_variations<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_products(cx) {
        return die_forbidden();
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, String::new());
    }
    let product_id = req
        .param_str("product_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let page = req
        .param_str("page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = req
        .param_str("per_page")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(15)
        .clamp(1, 100);
    let Some(product) = get_product(cx, product_id).ok().flatten() else {
        return html_resp(200, String::new());
    };
    let settings = load_settings_arc(cx);
    let vars = list_variations(cx, product_id).unwrap_or_default();
    let start = (page - 1).saturating_mul(per_page);
    let mut html = String::new();
    for (idx, v) in vars.iter().skip(start).take(per_page).enumerate() {
        html.push_str(&render_variation_admin_html(idx, &product, v, &settings));
    }
    html_resp(200, html)
}

fn ajax_add_variation<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_products(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["add-variation"], true) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, String::new());
    }
    let post_id = req
        .param_str("post_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let loop_idx = req
        .param_str("loop")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let Some(product) = get_product(cx, post_id).ok().flatten() else {
        return html_resp(200, String::new());
    };
    let settings = load_settings_arc(cx);
    let created = match create_variation(
        cx,
        ProductVariation {
            product_id: post_id,
            regular_price_cents: product.regular_price_cents,
            status: "publish".into(),
            stock_status: "instock".into(),
            ..Default::default()
        },
    ) {
        Ok(v) => v,
        Err(_) => return html_resp(500, String::new()),
    };
    html_resp(
        200,
        render_variation_admin_html(loop_idx, &product, &created, &settings),
    )
}

fn ajax_save_variations<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if !can_edit_products(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["save-variations"], true) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, String::new());
    }
    let product_id = req
        .param_str("product_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let Some(product) = get_product(cx, product_id).ok().flatten() else {
        return html_resp(200, String::new());
    };
    let settings = load_settings_arc(cx);
    let cur = &settings.currency;
    let p = cx.host_table_prefix();

    if let Some(PhpValue::Array(var_ids)) = req.post.get(&php_key("variable_post_id")) {
        let skus = match req.post.get(&php_key("variable_sku")) {
            Some(PhpValue::Array(a)) => Some(a),
            _ => None,
        };
        let reg_prices = match req.post.get(&php_key("variable_regular_price")) {
            Some(PhpValue::Array(a)) => Some(a),
            _ => None,
        };
        let sale_prices = match req.post.get(&php_key("variable_sale_price")) {
            Some(PhpValue::Array(a)) => Some(a),
            _ => None,
        };
        let stocks = match req.post.get(&php_key("variable_stock")) {
            Some(PhpValue::Array(a)) => Some(a),
            _ => None,
        };
        let stock_statuses = match req.post.get(&php_key("variable_stock_status")) {
            Some(PhpValue::Array(a)) => Some(a),
            _ => None,
        };
        let manage_stocks = match req.post.get(&php_key("variable_manage_stock")) {
            Some(PhpValue::Array(a)) => Some(a),
            _ => None,
        };
        let enabled_arr = match req.post.get(&php_key("variable_enabled")) {
            Some(PhpValue::Array(a)) => Some(a),
            _ => None,
        };

        for (idx_key, vid_val) in var_ids.iter() {
            let Ok(vid) = php_val_str(vid_val)
                .unwrap_or_default()
                .trim()
                .parse::<i64>()
            else {
                continue;
            };
            let Some(existing) = get_variation(cx, vid).ok().flatten() else {
                continue;
            };
            let sku = skus
                .and_then(|a| a.get(idx_key))
                .and_then(php_val_str)
                .unwrap_or(existing.sku);
            let reg_cents = reg_prices
                .and_then(|a| a.get(idx_key))
                .and_then(php_val_str)
                .and_then(|s| parse_decimal_to_cents(&s, cur))
                .unwrap_or(existing.regular_price_cents);
            let sale_sql = match sale_prices
                .and_then(|a| a.get(idx_key))
                .and_then(php_val_str)
            {
                Some(s) if !s.trim().is_empty() => parse_decimal_to_cents(&s, cur)
                    .map_or_else(|| "NULL".to_owned(), |c| c.to_string()),
                Some(_) => "NULL".to_owned(),
                None => existing
                    .sale_price_cents
                    .map_or_else(|| "NULL".to_owned(), |c| c.to_string()),
            };
            let stock_qty = stocks
                .and_then(|a| a.get(idx_key))
                .and_then(php_val_str)
                .and_then(|s| s.trim().parse::<i32>().ok())
                .unwrap_or(existing.stock_quantity);
            let stock_status = stock_statuses
                .and_then(|a| a.get(idx_key))
                .and_then(php_val_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(existing.stock_status);
            let manage = manage_stocks
                .and_then(|a| a.get(idx_key))
                .and_then(php_val_str)
                .is_some_and(|v| v == "on" || v == "1" || v == "yes");
            let status = if enabled_arr.and_then(|a| a.get(idx_key)).is_some() {
                "publish"
            } else {
                "private"
            };

            let mut attrs: BTreeMap<String, String> = existing.attributes.clone();
            for attr in &product.attributes {
                if !attr.variation {
                    continue;
                }
                let field = format!("attribute_{}", slugify(&attr.name));
                if let Some(PhpValue::Array(vals)) = req.post.get(&php_key(&field))
                    && let Some(val) = vals.get(idx_key).and_then(php_val_str)
                {
                    attrs.insert(attr.name.clone(), val);
                }
            }
            let attrs_json = serde_json::to_string(&attrs).unwrap_or_else(|_| "{}".into());
            let _ = cx.host_db_execute(&format!(
                "UPDATE {p}wc_product_variations SET \
                    sku = {sku}, attributes_json = {ajson}, regular_price_cents = {reg_cents}, \
                    sale_price_cents = {sale_sql}, manage_stock = {mng}, stock_quantity = {stock_qty}, \
                    stock_status = {ss}, status = {st} \
                 WHERE id = {vid} AND product_id = {product_id}",
                sku = sql_str(cx, &sku),
                ajson = sql_str(cx, &attrs_json),
                mng = i32::from(manage),
                ss = sql_str(cx, &stock_status),
                st = sql_str(cx, status),
            ));
        }
        crate::catalog::invalidate_catalog_cache(cx);
    }

    html_resp(200, String::new())
}

fn ajax_remove_variations<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_products(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["delete-variations"], true) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, String::new());
    }
    for vid in arr_get_i64_list(&req.post, "variation_ids") {
        let _ = delete_variation(cx, vid);
    }
    html_resp(200, "-1".into())
}

fn ajax_link_all_variations<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if !can_edit_products(cx) {
        return die_forbidden();
    }
    if let Err(resp) = require_ajax_nonce(cx, req, &["link-variations"], true) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(500, "0".into());
    }
    let post_id = req
        .param_str("post_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    if post_id <= 0 {
        return html_resp(200, "0".into());
    }
    match generate_variations_from_attributes(cx, post_id, 50) {
        Ok(created) => html_resp(200, created.len().to_string()),
        Err(_) => html_resp(200, "0".into()),
    }
}

// ============================================================================
// FRONTEND AJAX HANDLERS (`nopriv: true` & `/?wc-ajax=<event>`)
// ============================================================================

fn compute_cart_hash(totals: &CartTotals) -> String {
    let mut hasher = Sha256::new();
    for line in &totals.lines {
        hasher.update(line.key.as_bytes());
        hasher.update(b":");
        hasher.update(line.quantity.to_string().as_bytes());
        hasher.update(b";");
    }
    hasher.update(totals.total_cents.to_string().as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn render_mini_cart_fragment(
    totals: &CartTotals,
    settings: &CommerceSettings,
    site_url: &str,
) -> String {
    let base = site_url.trim_end_matches('/');
    if totals.lines.is_empty() {
        return "<div class=\"widget_shopping_cart_content\">\
            <p class=\"woocommerce-mini-cart__empty-message\">No products in the cart.</p>\
        </div>"
            .into();
    }
    let mut items_html = String::new();
    for line in &totals.lines {
        let price_fmt = settings.format_price(line.unit_price_cents);
        items_html.push_str(&format!(
            "<li class=\"woocommerce-mini-cart-item mini_cart_item\">\
                <a href=\"{base}/cart/?remove_item={key}\" class=\"remove remove_from_cart_button\" data-product_id=\"{pid}\" data-cart_item_key=\"{key}\">&times;</a>\
                <a href=\"{base}/product/{slug}/\">{name}</a>\
                <span class=\"quantity\">{qty} &times; <span class=\"woocommerce-Price-amount amount\">{price_fmt}</span></span>\
            </li>",
            key = esc_html(&line.key),
            pid = line.product_id,
            slug = esc_html(&line.slug),
            name = esc_html(&line.name),
            qty = line.quantity,
        ));
    }
    let subtotal_fmt = settings.format_price(totals.subtotal_cents);
    format!(
        "<div class=\"widget_shopping_cart_content\">\
            <ul class=\"woocommerce-mini-cart cart_list product_list_widget\">{items_html}</ul>\
            <p class=\"woocommerce-mini-cart__total total\"><strong>Subtotal:</strong> <span class=\"woocommerce-Price-amount amount\">{subtotal_fmt}</span></p>\
            <p class=\"woocommerce-mini-cart__buttons buttons\">\
                <a href=\"{base}/cart/\" class=\"button wc-forward\">View cart</a>\
                <a href=\"{base}/checkout/\" class=\"button checkout wc-forward\">Checkout</a>\
            </p>\
        </div>"
    )
}

fn refreshed_fragments_response<C: PluginHost>(
    cx: &mut C,
    session: &CartSession,
    session_key: &str,
    set_cookie: bool,
) -> PluginRestResponse {
    let settings = load_settings_arc(cx);
    let site_url = cx.host_site_url();
    let is_https = site_url.starts_with("https://");
    let totals = compute_cart_totals_with_context(cx, session, &settings)
        .map(|b| b.totals)
        .unwrap_or(CartTotals {
            currency: settings.currency.clone(),
            item_count: 0,
            lines: Vec::new(),
            subtotal_cents: 0,
            coupons: Vec::new(),
            discount_total_cents: 0,
            needs_shipping: false,
            shipping_rates: Vec::new(),
            chosen_shipping: None,
            shipping_total_cents: 0,
            prices_include_tax: settings.prices_include_tax,
            tax_lines: Vec::new(),
            tax_total_cents: 0,
            total_cents: 0,
            cross_sell_ids: Vec::new(),
        });
    let mini_cart = render_mini_cart_fragment(&totals, &settings, &site_url);
    let cart_hash = compute_cart_hash(&totals);
    let badge_hidden = if totals.item_count <= 0 {
        " hidden"
    } else {
        ""
    };
    let mut resp = json_resp(
        200,
        json!({
            "fragments": {
                "div.widget_shopping_cart_content": mini_cart,
                "span.wc-block-mini-cart__badge": format!("<span class=\"wc-block-mini-cart__badge\" data-wprs-mini-cart-count{badge_hidden}>{}</span>", totals.item_count),
            },
            "cart_hash": cart_hash,
        }),
    );
    if set_cookie {
        resp.headers.push((
            "Set-Cookie".into(),
            session_cookie_header(session_key, is_https),
        ));
    }
    resp
}

fn require_frontend_ajax_post_and_nonce<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
    allowed_actions: &[&str],
) -> Result<(), PluginRestResponse> {
    if !req.method.eq_ignore_ascii_case("POST") {
        return Err(json_resp(
            405,
            json!({
                "result": "failure",
                "error": true,
                "messages": "<ul class=\"woocommerce-error\" role=\"alert\"><li>POST method required.</li></ul>",
                "refresh": false,
                "reload": false
            }),
        ));
    }
    let provided = req
        .post_str("woocommerce-process-checkout-nonce")
        .or_else(|| req.post_str("wpc_checkout_nonce"))
        .or_else(|| req.post_str("security"))
        .or_else(|| req.post_str("wprs_commerce_nonce"))
        .or_else(|| req.post_str("_wpnonce"))
        .or_else(|| req.post_str("nonce"))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let valid = provided.as_deref().is_some_and(|tok| {
        allowed_actions
            .iter()
            .any(|act| cx.host_verify_nonce(tok, act))
    });
    if !valid {
        return Err(json_resp(
            403,
            json!({
                "result": "failure",
                "error": true,
                "messages": "<ul class=\"woocommerce-error\" role=\"alert\"><li>Security check failed (invalid or missing nonce). Please reload and try again.</li></ul>",
                "refresh": false,
                "reload": false
            }),
        ));
    }
    Ok(())
}

fn ajax_fe_add_to_cart<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if let Err(resp) = require_frontend_ajax_post_and_nonce(
        cx,
        req,
        &[
            "wprs_commerce_nonce",
            "wprs_commerce_cart",
            "woocommerce-cart",
            "wc_store_api",
            "wp_rest",
        ],
    ) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return json_resp(500, json!({ "error": true }));
    }
    let product_id = req
        .post_str("product_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let variation_id = req
        .post_str("variation_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let qty = req
        .post_str("quantity")
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(1)
        .max(1);

    let cookies = ajax_cookies(req);
    let (session_key, _) = resolve_session_key(cx, &cookies, None);
    let mut session = match load_session(cx, &session_key) {
        Ok(s) => s,
        Err(_) => return json_resp(500, json!({ "error": true })),
    };

    if add_to_cart(cx, &mut session, product_id, variation_id, qty).is_err() {
        let base = cx.host_site_url();
        let product_url = get_product(cx, product_id)
            .ok()
            .flatten()
            .map(|p| format!("{}/product/{}/", base.trim_end_matches('/'), p.slug))
            .unwrap_or_else(|| format!("{}/shop/", base.trim_end_matches('/')));
        return json_resp(200, json!({ "error": true, "product_url": product_url }));
    }
    refreshed_fragments_response(cx, &session, &session.session_key, true)
}

fn ajax_fe_remove_from_cart<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if let Err(resp) = require_frontend_ajax_post_and_nonce(
        cx,
        req,
        &[
            "wprs_commerce_nonce",
            "wprs_commerce_cart",
            "woocommerce-cart",
            "wc_store_api",
            "wp_rest",
        ],
    ) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return json_resp(500, json!({ "success": false }));
    }
    let key = req.post_str("cart_item_key").unwrap_or_default();
    let cookies = ajax_cookies(req);
    let (session_key, minted) = resolve_session_key(cx, &cookies, None);
    let mut session = match load_session(cx, &session_key) {
        Ok(s) => s,
        Err(_) => return json_resp(200, json!({ "success": false })),
    };
    if key.is_empty() || remove_cart_item(cx, &mut session, &key).is_err() {
        return json_resp(200, json!({ "success": false }));
    }
    let rotated = session.session_key != session_key;
    refreshed_fragments_response(cx, &session, &session.session_key, minted || rotated)
}

fn ajax_fe_get_refreshed_fragments<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if ensure_schema(cx).is_err() {
        return json_resp(200, json!({ "fragments": {}, "cart_hash": "" }));
    }
    let cookies = ajax_cookies(req);
    let (session_key, minted) = resolve_session_key(cx, &cookies, None);
    let session = match load_session(cx, &session_key) {
        Ok(s) => s,
        Err(_) => return json_resp(200, json!({ "fragments": {}, "cart_hash": "" })),
    };
    let rotated = session.session_key != session_key;
    refreshed_fragments_response(cx, &session, &session.session_key, minted || rotated)
}

fn ajax_fe_apply_coupon<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if let Err(resp) = require_frontend_ajax_post_and_nonce(
        cx,
        req,
        &[
            "apply-coupon",
            "wprs_commerce_checkout",
            "wprs_commerce_nonce",
            "wc_store_api",
            "wp_rest",
        ],
    ) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(
            200,
            "<div class=\"woocommerce-error\">Unable to apply coupon.</div>".into(),
        );
    }
    let code = req
        .post_str("coupon_code")
        .or_else(|| req.post_str("coupon"))
        .unwrap_or_default();
    let cookies = ajax_cookies(req);
    let (session_key, minted) = resolve_session_key(cx, &cookies, None);
    let mut session = match load_session(cx, &session_key) {
        Ok(s) => s,
        Err(e) => {
            return html_resp(
                200,
                format!(
                    "<ul class=\"woocommerce-error\"><li>{}</li></ul>",
                    esc_html(&e)
                ),
            );
        }
    };
    let mut resp = match apply_coupon_to_cart(cx, &mut session, &code) {
        Ok(()) => html_resp(
            200,
            "<div class=\"woocommerce-message\" role=\"alert\">Coupon code applied successfully.</div>".into(),
        ),
        Err(e) => html_resp(
            200,
            format!("<ul class=\"woocommerce-error\" role=\"alert\"><li>{}</li></ul>", esc_html(&e)),
        ),
    };
    if minted || session.session_key != session_key {
        let is_https = cx.host_site_url().starts_with("https://");
        resp.headers.push((
            "Set-Cookie".into(),
            session_cookie_header(&session.session_key, is_https),
        ));
    }
    resp
}

fn ajax_fe_remove_coupon<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if let Err(resp) = require_frontend_ajax_post_and_nonce(
        cx,
        req,
        &[
            "remove-coupon",
            "wprs_commerce_checkout",
            "wprs_commerce_nonce",
            "wc_store_api",
            "wp_rest",
        ],
    ) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(200, String::new());
    }
    let code = req
        .post_str("coupon")
        .or_else(|| req.post_str("coupon_code"))
        .unwrap_or_default();
    let cookies = ajax_cookies(req);
    let (session_key, minted) = resolve_session_key(cx, &cookies, None);
    let mut rotated_key = None;
    if let Ok(mut session) = load_session(cx, &session_key) {
        let _ = remove_coupon_from_cart(cx, &mut session, &code);
        if minted || session.session_key != session_key {
            rotated_key = Some(session.session_key);
        }
    }
    let mut resp = html_resp(
        200,
        "<div class=\"woocommerce-message\" role=\"alert\">Coupon has been removed.</div>".into(),
    );
    if let Some(sk) = rotated_key {
        let is_https = cx.host_site_url().starts_with("https://");
        resp.headers
            .push(("Set-Cookie".into(), session_cookie_header(&sk, is_https)));
    }
    resp
}

fn ajax_fe_update_shipping_method<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if let Err(resp) = require_frontend_ajax_post_and_nonce(
        cx,
        req,
        &[
            "update-shipping-method",
            "wprs_commerce_checkout",
            "wprs_commerce_nonce",
            "wc_store_api",
            "wp_rest",
        ],
    ) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return html_resp(200, String::new());
    }
    let method = match req.post.get(&php_key("shipping_method")) {
        Some(PhpValue::Array(arr)) => arr.iter().next().and_then(|(_, v)| php_val_str(v)),
        Some(other) => php_val_str(other),
        None => None,
    }
    .unwrap_or_default();
    let cookies = ajax_cookies(req);
    let (session_key, minted) = resolve_session_key(cx, &cookies, None);
    let mut rotated_key = None;
    if let Ok(mut session) = load_session(cx, &session_key) {
        session.chosen_shipping_method = method;
        let _ = save_session(cx, &mut session);
        if minted || session.session_key != session_key {
            rotated_key = Some(session.session_key);
        }
    }
    let mut resp = html_resp(200, String::new());
    if let Some(sk) = rotated_key {
        let is_https = cx.host_site_url().starts_with("https://");
        resp.headers
            .push(("Set-Cookie".into(), session_cookie_header(&sk, is_https)));
    }
    resp
}

fn render_checkout_order_review_table(totals: &CartTotals, settings: &CommerceSettings) -> String {
    let mut rows = String::new();
    for l in &totals.lines {
        rows.push_str(&format!(
            "<tr class=\"cart_item\">\
                <td class=\"product-name\">{name}&nbsp;<strong class=\"product-quantity\">&times;&nbsp;{qty}</strong></td>\
                <td class=\"product-total\"><span class=\"woocommerce-Price-amount amount\">{tot}</span></td>\
            </tr>",
            name = esc_html(&l.name),
            qty = l.quantity,
            tot = settings.format_price(l.line_subtotal_cents),
        ));
    }
    let mut coupon_rows = String::new();
    for c in &totals.coupons {
        coupon_rows.push_str(&format!(
            "<tr class=\"cart-discount coupon-{code}\">\
                <th>Coupon: {code}</th>\
                <td>-{disc}</td>\
            </tr>",
            code = esc_html(&c.code),
            disc = settings.format_price(c.discount_cents),
        ));
    }
    format!(
        "<table class=\"shop_table woocommerce-checkout-review-order-table\">\
            <thead><tr><th class=\"product-name\">Product</th><th class=\"product-total\">Subtotal</th></tr></thead>\
            <tbody>{rows}</tbody>\
            <tfoot>\
                <tr class=\"cart-subtotal\"><th>Subtotal</th><td>{sub}</td></tr>\
                {coupon_rows}\
                <tr class=\"woocommerce-shipping-totals shipping\"><th>Shipping</th><td>{ship}</td></tr>\
                <tr class=\"tax-total\"><th>Tax</th><td>{tax}</td></tr>\
                <tr class=\"order-total\"><th>Total</th><td><strong>{tot}</strong></td></tr>\
            </tfoot>\
        </table>",
        sub = settings.format_price(totals.subtotal_cents),
        ship = settings.format_price(totals.shipping_total_cents),
        tax = settings.format_price(totals.tax_total_cents),
        tot = settings.format_price(totals.total_cents),
    )
}

fn ajax_fe_update_order_review<C: PluginHost>(
    cx: &mut C,
    req: &PluginAjaxRequest,
) -> PluginRestResponse {
    if let Err(resp) = require_frontend_ajax_post_and_nonce(
        cx,
        req,
        &[
            "update-order-review",
            "wprs_commerce_checkout",
            "wprs_commerce_nonce",
            "wc_store_api",
            "wp_rest",
        ],
    ) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return json_resp(
            500,
            json!({ "result": "failure", "messages": "", "fragments": {} }),
        );
    }
    let cookies = ajax_cookies(req);
    let (session_key, minted) = resolve_session_key(cx, &cookies, None);
    let mut session = match load_session(cx, &session_key) {
        Ok(s) => s,
        Err(_) => {
            return json_resp(200, json!({ "reload": true }));
        }
    };

    if let Some(v) = req.post_str("country") {
        session.customer.billing.country = v;
    }
    if let Some(v) = req.post_str("state") {
        session.customer.billing.state = v;
    }
    if let Some(v) = req.post_str("postcode") {
        session.customer.billing.postcode = v;
    }
    if let Some(v) = req.post_str("city") {
        session.customer.billing.city = v;
    }
    if let Some(v) = req.post_str("address") {
        session.customer.billing.address_1 = v;
    }
    if let Some(v) = req.post_str("address_2") {
        session.customer.billing.address_2 = v;
    }
    if let Some(v) = req.post_str("s_country") {
        session.customer.shipping.country = v;
    }
    if let Some(v) = req.post_str("s_state") {
        session.customer.shipping.state = v;
    }
    if let Some(v) = req.post_str("s_postcode") {
        session.customer.shipping.postcode = v;
    }
    if let Some(v) = req.post_str("s_city") {
        session.customer.shipping.city = v;
    }
    if let Some(v) = req.post_str("s_address") {
        session.customer.shipping.address_1 = v;
    }
    if let Some(v) = req.post_str("s_address_2") {
        session.customer.shipping.address_2 = v;
    }
    if let Some(PhpValue::Array(arr)) = req.post.get(&php_key("shipping_method"))
        && let Some((_, v)) = arr.iter().next()
        && let Some(method) = php_val_str(v)
    {
        session.chosen_shipping_method = method;
    }
    let _ = save_session(cx, &mut session);

    let settings = load_settings_arc(cx);
    let totals = match compute_cart_totals_with_context(cx, &session, &settings) {
        Ok(b) => b.totals,
        Err(e) => {
            return json_resp(
                200,
                json!({
                    "result": "failure",
                    "has_errors": true,
                    "messages": format!("<ul class=\"woocommerce-error\"><li>{}</li></ul>", esc_html(&e)),
                    "reload": false,
                    "fragments": {}
                }),
            );
        }
    };
    let table_html = render_checkout_order_review_table(&totals, &settings);
    let gateways = enabled_gateways_with_custom(cx, &settings);
    let mut payment_items = String::new();
    for (idx, gw) in gateways.iter().enumerate() {
        let checked = if idx == 0 { " checked=\"checked\"" } else { "" };
        payment_items.push_str(&format!(
            "<li class=\"wc_payment_method payment_method_{id}\">\
                <input id=\"payment_method_{id}\" type=\"radio\" class=\"input-radio\" name=\"payment_method\" value=\"{id}\"{checked} />\
                <label for=\"payment_method_{id}\">{title}</label>\
                <div class=\"payment_box payment_method_{id}\"><p>{desc}</p></div>\
            </li>",
            id = esc_html(&gw.id),
            title = esc_html(&gw.title),
            desc = esc_html(&gw.description),
        ));
    }
    let co_nonce = cx.host_create_nonce("woocommerce-process_checkout");
    let payment_html = format!(
        "<div id=\"payment\" class=\"woocommerce-checkout-payment\">\
            <ul class=\"wc_payment_methods payment_methods methods\">{payment_items}</ul>\
            <div class=\"form-row place-order\">\
                <input type=\"hidden\" id=\"woocommerce-process-checkout-nonce\" name=\"woocommerce-process-checkout-nonce\" value=\"{co_nonce}\" />\
                <button type=\"submit\" class=\"button alt\" name=\"woocommerce_checkout_place_order\" id=\"place_order\" value=\"Place order\">Place order</button>\
            </div>\
        </div>",
        co_nonce = esc_html(&co_nonce),
    );

    let mut resp = json_resp(
        200,
        json!({
            "result": "success",
            "has_errors": false,
            "messages": "",
            "reload": false,
            "fragments": {
                ".woocommerce-checkout-review-order-table": table_html,
                ".woocommerce-checkout-payment": payment_html
            }
        }),
    );
    if minted || session.session_key != session_key {
        let is_https = cx.host_site_url().starts_with("https://");
        resp.headers.push((
            "Set-Cookie".into(),
            session_cookie_header(&session.session_key, is_https),
        ));
    }
    resp
}

fn ajax_fe_checkout<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if let Err(resp) = require_frontend_ajax_post_and_nonce(
        cx,
        req,
        &[
            "woocommerce-process_checkout",
            "wprs_commerce_checkout",
            "wprs_commerce_nonce",
            "wc_store_api",
            "wp_rest",
        ],
    ) {
        return resp;
    }
    if ensure_schema(cx).is_err() {
        return json_resp(
            200,
            json!({
                "result": "failure",
                "messages": "<ul class=\"woocommerce-error\"><li>Checkout failed.</li></ul>",
                "refresh": false,
                "reload": false
            }),
        );
    }
    let cookies = ajax_cookies(req);
    let (session_key, _) = resolve_session_key(cx, &cookies, None);
    let mut session = match load_session(cx, &session_key) {
        Ok(s) => s,
        Err(e) => {
            return json_resp(
                200,
                json!({
                    "result": "failure",
                    "messages": format!("<ul class=\"woocommerce-error\"><li>{}</li></ul>", esc_html(&e)),
                    "refresh": false,
                    "reload": false
                }),
            );
        }
    };

    let billing = Address {
        first_name: req.post_str("billing_first_name").unwrap_or_default(),
        last_name: req.post_str("billing_last_name").unwrap_or_default(),
        company: req.post_str("billing_company").unwrap_or_default(),
        address_1: req.post_str("billing_address_1").unwrap_or_default(),
        address_2: req.post_str("billing_address_2").unwrap_or_default(),
        city: req.post_str("billing_city").unwrap_or_default(),
        state: req.post_str("billing_state").unwrap_or_default(),
        postcode: req.post_str("billing_postcode").unwrap_or_default(),
        country: req.post_str("billing_country").unwrap_or_default(),
        email: req.post_str("billing_email").unwrap_or_default(),
        phone: req.post_str("billing_phone").unwrap_or_default(),
    };
    let ship_diff = req
        .post_str("ship_to_different_address")
        .is_some_and(|v| v == "1" || v == "true" || v == "on");
    let shipping = if ship_diff {
        Some(Address {
            first_name: req.post_str("shipping_first_name").unwrap_or_default(),
            last_name: req.post_str("shipping_last_name").unwrap_or_default(),
            company: req.post_str("shipping_company").unwrap_or_default(),
            address_1: req.post_str("shipping_address_1").unwrap_or_default(),
            address_2: req.post_str("shipping_address_2").unwrap_or_default(),
            city: req.post_str("shipping_city").unwrap_or_default(),
            state: req.post_str("shipping_state").unwrap_or_default(),
            postcode: req.post_str("shipping_postcode").unwrap_or_default(),
            country: req.post_str("shipping_country").unwrap_or_default(),
            email: String::new(),
            phone: req.post_str("shipping_phone").unwrap_or_default(),
        })
    } else {
        None
    };

    let payment_method = req.post_str("payment_method").unwrap_or_default();
    let shipping_method = match req.post.get(&php_key("shipping_method")) {
        Some(PhpValue::Array(arr)) => arr.iter().next().and_then(|(_, v)| php_val_str(v)),
        Some(other) => php_val_str(other),
        None => None,
    };
    let customer_note = req.post_str("order_comments").unwrap_or_default();

    match place_order_from_cart(
        cx,
        &mut session,
        CheckoutInput {
            billing,
            shipping,
            payment_method,
            shipping_method,
            customer_note,
            created_via: "checkout".into(),
            stripe_payment_intent_id: req.post_str("stripe_payment_intent_id"),
        },
    ) {
        Ok(res) => json_resp(
            200,
            json!({
                "result": "success",
                "redirect": res.redirect_url
            }),
        ),
        Err(e) => json_resp(
            200,
            json!({
                "result": "failure",
                "messages": format!("<ul class=\"woocommerce-error\" role=\"alert\"><li>{}</li></ul>", esc_html(&e)),
                "refresh": false,
                "reload": false
            }),
        ),
    }
}

fn ajax_fe_get_variation<C: PluginHost>(cx: &mut C, req: &PluginAjaxRequest) -> PluginRestResponse {
    if ensure_schema(cx).is_err() {
        return json_resp(200, JsonValue::Bool(false));
    }
    let product_id = req
        .param_str("product_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    if product_id <= 0 {
        return json_resp(200, JsonValue::Bool(false));
    }
    let settings = load_settings_arc(cx);
    let vars = list_variations(cx, product_id).unwrap_or_default();

    // Collect submitted `attribute_*` selections
    let mut wanted: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in req.post.iter() {
        let ks = php_key_str(k);
        if let Some(attr_slug) = ks.strip_prefix("attribute_")
            && let Some(val) = php_val_str(v)
            && !val.trim().is_empty()
        {
            wanted.insert(
                attr_slug.to_ascii_lowercase(),
                val.trim().to_ascii_lowercase(),
            );
        }
    }

    let matched = vars.into_iter().find(|v| {
        if v.status != "publish" {
            return false;
        }
        v.attributes.iter().all(|(ak, av)| {
            if av.trim().is_empty() {
                return true;
            }
            let slug = slugify(ak);
            wanted
                .get(&slug)
                .or_else(|| wanted.get(&ak.to_ascii_lowercase()))
                .is_some_and(|w| w.eq_ignore_ascii_case(av.trim()))
        })
    });

    let Some(v) = matched else {
        return json_resp(200, JsonValue::Bool(false));
    };
    let active_price = v.active_price_cents();
    let price_html = format!(
        "<span class=\"price\"><span class=\"woocommerce-Price-amount amount\">{}</span></span>",
        settings.format_price(active_price)
    );
    let mut attr_map = JsonMap::new();
    for (k, val) in &v.attributes {
        attr_map.insert(
            format!("attribute_{}", slugify(k)),
            JsonValue::String(val.clone()),
        );
    }
    let in_stock = v.stock_status != "outofstock" && (!v.manage_stock || v.stock_quantity > 0);
    json_resp(
        200,
        json!({
            "attributes": attr_map,
            "availability_html": if in_stock {
                "<p class=\"stock in-stock\">In stock</p>"
            } else {
                "<p class=\"stock out-of-stock\">Out of stock</p>"
            },
            "display_price": active_price as f64 / 100.0,
            "display_regular_price": v.regular_price_cents as f64 / 100.0,
            "image": {
                "src": v.image_url,
                "url": v.image_url,
                "alt": "",
                "title": ""
            },
            "is_in_stock": in_stock,
            "is_purchasable": true,
            "is_sold_individually": "no",
            "max_qty": if v.manage_stock { JsonValue::Number(v.stock_quantity.into()) } else { JsonValue::String(String::new()) },
            "min_qty": 1,
            "price_html": price_html,
            "sku": v.sku,
            "variation_id": v.id,
            "variation_is_active": true,
            "variation_is_visible": true,
            "weight_html": if v.weight_grams > 0 { format!("{} g", v.weight_grams) } else { "N/A".into() }
        }),
    )
}
