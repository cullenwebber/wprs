//! Orders, checkout orchestration, status transitions, notes, refunds, customer stats,
//! sales analytics, and transactional emails.

use crate::cart::{Address, CartSession, clear_cart, compute_cart_totals_with_context};
use crate::catalog::{
    adjust_stock, deduct_stock_atomic, dedup_positive_ids, get_product_raw, increment_total_sales,
    join_i64_ids, validate_stock_for_loaded,
};
use crate::coupons::{
    claim_coupon_usage_atomic, count_coupon_usage_by_email, get_coupon_by_code,
    release_coupon_usage,
};
use crate::crypto::generate_order_key;
use crate::money::cents_to_decimal_str;
use crate::payments::{find_gateway, process_payment};
use crate::schema::{
    ensure_schema, insert_returning_id, now_utc_str, row_bool, row_i32, row_i64, row_str, sql_str,
};
use crate::settings::{CommerceSettings, load_settings_arc};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use std::collections::HashMap;
use wprs_sdk::PluginHost;

pub const VALID_ORDER_STATUSES: &[&str] = &[
    "pending",
    "processing",
    "on-hold",
    "completed",
    "cancelled",
    "refunded",
    "failed",
];

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OrderItem {
    pub id: i64,
    pub order_id: i64,
    pub product_id: i64,
    pub variation_id: i64,
    pub name: String,
    pub sku: String,
    pub quantity: i32,
    pub unit_price_cents: i64,
    pub subtotal_cents: i64,
    pub total_cents: i64,
    pub tax_cents: i64,
    pub meta_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OrderNote {
    pub id: i64,
    pub order_id: i64,
    pub author: String,
    pub note: String,
    pub is_customer_note: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RefundLineItem {
    pub order_item_id: i64,
    pub product_id: i64,
    pub variation_id: i64,
    pub quantity: i32,
    pub refund_total_cents: i64,
    pub refund_tax_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OrderRefund {
    pub id: i64,
    pub order_id: i64,
    pub amount_cents: i64,
    pub reason: String,
    pub refunded_by: u64,
    pub restock_items: bool,
    pub transaction_id: String,
    #[serde(default)]
    pub line_items: Vec<RefundLineItem>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Order {
    pub id: i64,
    pub order_number: String,
    pub order_key: String,
    pub status: String,
    pub currency: String,
    pub customer_id: u64,
    pub customer_email: String,
    pub billing: Address,
    pub shipping: Address,
    pub payment_method: String,
    pub payment_method_title: String,
    pub transaction_id: String,
    pub shipping_method: String,
    pub shipping_method_title: String,
    pub subtotal_cents: i64,
    pub discount_total_cents: i64,
    pub shipping_total_cents: i64,
    pub tax_total_cents: i64,
    pub total_cents: i64,
    pub refunded_total_cents: i64,
    pub coupons: Vec<String>,
    pub customer_note: String,
    pub created_via: String,
    pub date_paid: String,
    pub date_completed: String,
    pub created_at: String,
    pub updated_at: String,
    pub items: Vec<OrderItem>,
}

impl Order {
    pub fn refundable_cents(&self) -> i64 {
        (self.total_cents - self.refunded_total_cents).max(0)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CheckoutInput {
    pub billing: Address,
    pub shipping: Option<Address>,
    pub payment_method: String,
    pub shipping_method: Option<String>,
    pub customer_note: String,
    pub created_via: String,
    #[serde(default)]
    pub stripe_payment_intent_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CheckoutResult {
    pub order: Order,
    pub redirect_url: String,
}

#[derive(Debug, Clone, Default)]
pub struct OrderFilter {
    pub status: Option<String>,
    pub customer_id: Option<u64>,
    pub customer_email: Option<String>,
    pub search: Option<String>,
    pub page: usize,
    pub per_page: usize,
}

#[derive(Debug, Clone)]
pub struct OrderPage {
    pub orders: Vec<Order>,
    pub total: i64,
    pub page: usize,
    pub per_page: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SalesReport {
    pub currency: String,
    pub total_sales_cents: i64,
    pub net_sales_cents: i64,
    pub total_refunds_cents: i64,
    pub total_tax_cents: i64,
    pub total_shipping_cents: i64,
    pub total_discount_cents: i64,
    pub total_orders: i64,
    pub total_items: i64,
    pub status_counts: HashMap<String, i64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CustomerSummary {
    pub email: String,
    pub name: String,
    pub customer_id: u64,
    pub orders_count: i64,
    pub total_spent_cents: i64,
    pub last_order_at: String,
    pub city: String,
    pub country: String,
}

fn parse_order_row(r: &HashMap<String, Option<String>>) -> Order {
    Order {
        id: row_i64(r, "id").unwrap_or(0),
        order_number: row_str(r, "order_number"),
        order_key: row_str(r, "order_key"),
        status: row_str(r, "status"),
        currency: row_str(r, "currency"),
        customer_id: row_i64(r, "customer_id").unwrap_or(0) as u64,
        customer_email: row_str(r, "customer_email"),
        billing: serde_json::from_str(&row_str(r, "billing_json")).unwrap_or_default(),
        shipping: serde_json::from_str(&row_str(r, "shipping_json")).unwrap_or_default(),
        payment_method: row_str(r, "payment_method"),
        payment_method_title: row_str(r, "payment_method_title"),
        transaction_id: row_str(r, "transaction_id"),
        shipping_method: row_str(r, "shipping_method"),
        shipping_method_title: row_str(r, "shipping_method_title"),
        subtotal_cents: row_i64(r, "subtotal_cents").unwrap_or(0),
        discount_total_cents: row_i64(r, "discount_total_cents").unwrap_or(0),
        shipping_total_cents: row_i64(r, "shipping_total_cents").unwrap_or(0),
        tax_total_cents: row_i64(r, "tax_total_cents").unwrap_or(0),
        total_cents: row_i64(r, "total_cents").unwrap_or(0),
        refunded_total_cents: row_i64(r, "refunded_total_cents").unwrap_or(0),
        coupons: serde_json::from_str(&row_str(r, "coupons_json")).unwrap_or_default(),
        customer_note: row_str(r, "customer_note"),
        created_via: row_str(r, "created_via"),
        date_paid: row_str(r, "date_paid"),
        date_completed: row_str(r, "date_completed"),
        created_at: row_str(r, "created_at"),
        updated_at: row_str(r, "updated_at"),
        items: Vec::new(),
    }
}

fn parse_order_item_row(r: &HashMap<String, Option<String>>) -> OrderItem {
    OrderItem {
        id: row_i64(r, "id").unwrap_or(0),
        order_id: row_i64(r, "order_id").unwrap_or(0),
        product_id: row_i64(r, "product_id").unwrap_or(0),
        variation_id: row_i64(r, "variation_id").unwrap_or(0),
        name: row_str(r, "name"),
        sku: row_str(r, "sku"),
        quantity: row_i32(r, "quantity"),
        unit_price_cents: row_i64(r, "unit_price_cents").unwrap_or(0),
        subtotal_cents: row_i64(r, "subtotal_cents").unwrap_or(0),
        total_cents: row_i64(r, "total_cents").unwrap_or(0),
        tax_cents: row_i64(r, "tax_cents").unwrap_or(0),
        meta_json: row_str(r, "meta_json"),
    }
}

fn load_order_items<C: PluginHost>(cx: &mut C, order_id: i64) -> Result<Vec<OrderItem>, String> {
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_order_items WHERE order_id = {order_id} ORDER BY id ASC"
    ))?;
    Ok(rows.iter().map(parse_order_item_row).collect())
}

fn load_order_items_batch<C: PluginHost>(
    cx: &mut C,
    order_ids: &[i64],
) -> Result<HashMap<i64, Vec<OrderItem>>, String> {
    let unique = dedup_positive_ids(order_ids);
    if unique.is_empty() {
        return Ok(HashMap::new());
    }
    let p = cx.host_table_prefix();
    let in_clause = join_i64_ids(&unique);
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_order_items WHERE order_id IN ({in_clause}) ORDER BY id ASC"
    ))?;
    let mut map: HashMap<i64, Vec<OrderItem>> = HashMap::with_capacity(unique.len());
    for r in &rows {
        let item = parse_order_item_row(r);
        map.entry(item.order_id).or_default().push(item);
    }
    Ok(map)
}

/// Complete checkout from an active `CartSession`:
/// validates guest/customer info + stock, creates order & line items, deducts stock,
/// increments coupon usage, runs payment gateway, clears cart, sends emails & webhook.
pub fn place_order_from_cart<C: PluginHost>(
    cx: &mut C,
    session: &mut CartSession,
    input: CheckoutInput,
) -> Result<CheckoutResult, String> {
    ensure_schema(cx)?;
    let settings = load_settings_arc(cx);
    if session.items.is_empty() {
        return Err("Your cart is empty".into());
    }
    if !settings.guest_checkout && cx.host_current_user_id() == 0 {
        return Err("Please log in to complete checkout".into());
    }
    if input.billing.first_name.trim().is_empty() || input.billing.email.trim().is_empty() {
        return Err("Billing first name and email address are required".into());
    }
    if !input.billing.email.contains('@') {
        return Err("Please enter a valid billing email address".into());
    }

    // Persist customer destination & chosen shipping before computing final totals.
    session.customer.billing = input.billing.clone();
    session.customer.shipping = input
        .shipping
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| input.billing.clone());
    if let Some(ref sm) = input.shipping_method
        && !sm.is_empty()
    {
        session.chosen_shipping_method = sm.clone();
    }

    let bundle = compute_cart_totals_with_context(cx, session, &settings)?;
    let totals = &bundle.totals;
    if totals.lines.is_empty() {
        return Err("No purchasable items in your cart".into());
    }

    // Re-verify live stock against the just-loaded products & variations in memory.
    for line in &totals.lines {
        let product = bundle
            .products
            .get(&line.product_id)
            .ok_or_else(|| format!("Product #{} not found", line.product_id))?;
        let variation = (line.variation_id > 0)
            .then(|| bundle.variations.get(&line.variation_id))
            .flatten();
        validate_stock_for_loaded(
            product,
            variation,
            line.product_id,
            line.variation_id,
            line.quantity,
        )?;
    }

    // Resolve payment gateway (built-in first, then registered custom providers).
    let payment_id = if input.payment_method.trim().is_empty() {
        crate::payments::enabled_gateways(&settings)
            .first()
            .map(|g| g.id.clone())
            .unwrap_or_else(|| "bacs".into())
    } else {
        input.payment_method.trim().to_ascii_lowercase()
    };
    let (gateway_id, gateway_title, custom_gateway, external_gateway) = if let Some(builtin) =
        find_gateway(&settings, &payment_id).filter(|g| g.enabled || totals.total_cents == 0)
    {
        (builtin.id, builtin.title, None, None)
    } else if let Some(custom) = crate::hooks::find_custom_payment_gateway(cx, &payment_id)
        .filter(|g| g.is_enabled(&settings) || totals.total_cents == 0)
    {
        (
            custom.id().to_owned(),
            custom.title(&settings),
            Some(custom),
            None,
        )
    } else if let Some(ext) = cx
        .host_shared_state()
        .get_or_init(wprs_sdk::ExternalGatewayRegistry::default)
        .gateways
        .read()
        .ok()
        .and_then(|list| {
            list.iter()
                .find(|g| {
                    g.id.eq_ignore_ascii_case(&payment_id) && (g.enabled || totals.total_cents == 0)
                })
                .cloned()
        })
    {
        (ext.id.clone(), ext.title.clone(), None, Some(ext))
    } else {
        return Err(format!("Payment method '{payment_id}' is not enabled"));
    };

    // Reject Cash on Delivery for paid carts that contain only virtual/downloadable items.
    if gateway_id == "cod" && totals.total_cents > 0 {
        let all_digital = totals.lines.iter().all(|l| {
            bundle
                .products
                .get(&l.product_id)
                .is_some_and(|p| p.virtual_product || p.downloadable)
        });
        if !totals.needs_shipping || all_digital {
            return Err(
                "Cash on delivery is not available for virtual or downloadable orders.".into(),
            );
        }
    }

    let order_key = generate_order_key();
    let now = now_utc_str(cx);
    let customer_id = cx.host_current_user_id();
    let ship_method_id = totals
        .chosen_shipping
        .as_ref()
        .map(|s| s.id.clone())
        .unwrap_or_default();
    let ship_method_title = totals
        .chosen_shipping
        .as_ref()
        .map(|s| s.label.clone())
        .unwrap_or_default();
    let coupon_codes: Vec<String> = totals.coupons.iter().map(|c| c.code.clone()).collect();

    let p = cx.host_table_prefix();
    let table = format!("{p}wc_orders");
    let billing_json =
        serde_json::to_string(&session.customer.billing).unwrap_or_else(|_| "{}".into());
    let shipping_json =
        serde_json::to_string(&session.customer.shipping).unwrap_or_else(|_| "{}".into());
    let coupons_json = serde_json::to_string(&coupon_codes).unwrap_or_else(|_| "[]".into());
    let created_via = if input.created_via.is_empty() {
        "checkout"
    } else {
        input.created_via.as_str()
    };
    let initial_tx_id = if gateway_id == "stripe" {
        input
            .stripe_payment_intent_id
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
    } else {
        ""
    };

    let sql = format!(
        "INSERT INTO {table} (
            order_number, order_key, status, currency, customer_id, customer_email,
            billing_json, shipping_json, payment_method, payment_method_title, transaction_id,
            shipping_method, shipping_method_title,
            subtotal_cents, discount_total_cents, shipping_total_cents, tax_total_cents, total_cents, refunded_total_cents,
            coupons_json, customer_note, created_via, date_paid, date_completed, created_at, updated_at
        ) VALUES (
            '', {okey}, 'pending', {cur}, {cid}, {cemail},
            {bjson}, {sjson}, {pm}, {pmt}, {txid},
            {sm}, {smt},
            {sub}, {disc}, {ship}, {tax}, {tot}, 0,
            {cjson}, {note}, {via}, '', '', {now}, {now}
        )",
        okey = sql_str(cx, &order_key),
        cur = sql_str(cx, &settings.currency),
        cid = customer_id,
        cemail = sql_str(cx, &session.customer.billing.email),
        bjson = sql_str(cx, &billing_json),
        sjson = sql_str(cx, &shipping_json),
        pm = sql_str(cx, &gateway_id),
        pmt = sql_str(cx, &gateway_title),
        txid = sql_str(cx, ""),
        sm = sql_str(cx, &ship_method_id),
        smt = sql_str(cx, &ship_method_title),
        sub = totals.subtotal_cents,
        disc = totals.discount_total_cents,
        ship = totals.shipping_total_cents,
        tax = totals.tax_total_cents,
        tot = totals.total_cents,
        cjson = sql_str(cx, &coupons_json),
        note = sql_str(cx, &input.customer_note),
        via = sql_str(cx, created_via),
        now = sql_str(cx, &now),
    );
    let order_id = insert_returning_id(cx, &sql, &table)?;
    let order_number = format!("{}{order_id}", settings.order_number_prefix);
    cx.host_db_execute(&format!(
        "UPDATE {table} SET order_number = {} WHERE id = {order_id}",
        sql_str(cx, &order_number)
    ))?;

    // Insert line items, atomically deduct stock, and bump total_sales.
    // Track all claimed resources so any failure (including payment failure) rolls them back cleanly.
    let items_table = format!("{p}wc_order_items");
    let mut order_items = Vec::with_capacity(totals.lines.len());
    let mut deducted_stock: Vec<(i64, i64, i32)> = Vec::new();
    let mut bumped_sales: Vec<(i64, i32)> = Vec::new();
    let mut claimed_coupons: Vec<String> = Vec::new();
    let mut low_stock_candidates: Vec<i64> = Vec::new();

    let rollback = |cx: &mut C,
                    order_id: i64,
                    deducted_stock: &[(i64, i64, i32)],
                    bumped_sales: &[(i64, i32)],
                    claimed_coupons: &[String]| {
        for &(pid, vid, qty) in deducted_stock {
            let _ = adjust_stock(cx, pid, vid, qty);
        }
        for &(pid, qty) in bumped_sales {
            let _ = increment_total_sales(cx, pid, -qty);
        }
        for code in claimed_coupons {
            let _ = release_coupon_usage(cx, code, order_id);
        }
        let _ = delete_order(cx, order_id);
    };

    for line in &totals.lines {
        let meta = if line.variation_label.is_empty() {
            "{}".to_string()
        } else {
            json!({"variation": line.variation_label}).to_string()
        };
        let display_name = if line.variation_label.is_empty() {
            line.name.clone()
        } else {
            format!("{} - {}", line.name, line.variation_label)
        };
        let item_sql = format!(
            "INSERT INTO {items_table} (
                order_id, product_id, variation_id, name, sku, quantity,
                unit_price_cents, subtotal_cents, total_cents, tax_cents, meta_json
            ) VALUES (
                {order_id}, {pid}, {vid}, {name}, {sku}, {qty},
                {unit}, {sub}, {sub}, 0, {meta}
            )",
            pid = line.product_id,
            vid = line.variation_id,
            name = sql_str(cx, &display_name),
            sku = sql_str(cx, &line.sku),
            qty = line.quantity,
            unit = line.unit_price_cents,
            sub = line.line_subtotal_cents,
            meta = sql_str(cx, &meta),
        );
        let item_id = match insert_returning_id(cx, &item_sql, &items_table) {
            Ok(id) => id,
            Err(e) => {
                rollback(
                    cx,
                    order_id,
                    &deducted_stock,
                    &bumped_sales,
                    &claimed_coupons,
                );
                return Err(e);
            }
        };
        match deduct_stock_atomic(cx, line.product_id, line.variation_id, line.quantity) {
            Ok(true) => {
                deducted_stock.push((line.product_id, line.variation_id, line.quantity));
                if bundle
                    .products
                    .get(&line.product_id)
                    .is_some_and(|p| p.manage_stock)
                {
                    low_stock_candidates.push(line.product_id);
                }
            }
            Ok(false) => {}
            Err(e) => {
                rollback(
                    cx,
                    order_id,
                    &deducted_stock,
                    &bumped_sales,
                    &claimed_coupons,
                );
                return Err(e);
            }
        }
        if let Err(e) = increment_total_sales(cx, line.product_id, line.quantity) {
            rollback(
                cx,
                order_id,
                &deducted_stock,
                &bumped_sales,
                &claimed_coupons,
            );
            return Err(e);
        }
        bumped_sales.push((line.product_id, line.quantity));
        order_items.push(OrderItem {
            id: item_id,
            order_id,
            product_id: line.product_id,
            variation_id: line.variation_id,
            name: display_name,
            sku: line.sku.clone(),
            quantity: line.quantity,
            unit_price_cents: line.unit_price_cents,
            subtotal_cents: line.line_subtotal_cents,
            total_cents: line.line_subtotal_cents,
            tax_cents: 0,
            meta_json: meta,
        });
    }

    let customer_email_lower = session.customer.billing.email.trim().to_ascii_lowercase();
    for code in &coupon_codes {
        if !customer_email_lower.is_empty()
            && let Ok(Some(c)) = get_coupon_by_code(cx, code)
            && c.usage_limit_per_user > 0
            && count_coupon_usage_by_email(cx, code, &customer_email_lower).unwrap_or(0)
                >= i64::from(c.usage_limit_per_user)
        {
            rollback(
                cx,
                order_id,
                &deducted_stock,
                &bumped_sales,
                &claimed_coupons,
            );
            return Err(format!(
                "Coupon '{}' per-user usage limit has been reached",
                c.code
            ));
        }
        if let Err(e) = claim_coupon_usage_atomic(cx, code) {
            rollback(
                cx,
                order_id,
                &deducted_stock,
                &bumped_sales,
                &claimed_coupons,
            );
            return Err(e);
        }
        claimed_coupons.push(code.clone());
        if !customer_email_lower.is_empty() {
            let _ = cx.host_db_execute(&format!(
                "INSERT INTO {p}wc_coupon_usage (coupon_code, customer_email, order_id, used_at) \
                 VALUES ({code_sql}, {email_sql}, {order_id}, {now_sql})",
                code_sql = sql_str(cx, &code.trim().to_ascii_uppercase()),
                email_sql = sql_str(cx, &customer_email_lower),
                now_sql = sql_str(cx, &now),
            ));
        }
    }

    let mut order = Order {
        id: order_id,
        order_number,
        order_key,
        status: "pending".into(),
        currency: settings.currency.clone(),
        customer_id,
        customer_email: session.customer.billing.email.clone(),
        billing: session.customer.billing.clone(),
        shipping: session.customer.shipping.clone(),
        payment_method: gateway_id,
        payment_method_title: gateway_title,
        transaction_id: initial_tx_id.to_owned(),
        shipping_method: ship_method_id,
        shipping_method_title: ship_method_title,
        subtotal_cents: totals.subtotal_cents,
        discount_total_cents: totals.discount_total_cents,
        shipping_total_cents: totals.shipping_total_cents,
        tax_total_cents: totals.tax_total_cents,
        total_cents: totals.total_cents,
        refunded_total_cents: 0,
        coupons: coupon_codes,
        customer_note: input.customer_note,
        created_via: created_via.to_owned(),
        date_paid: String::new(),
        date_completed: String::new(),
        created_at: now.clone(),
        updated_at: now,
        items: order_items,
    };

    // Run payment gateway; roll back all deducted stock, sales, coupons, and uncommitted order on error.
    let payment_result: Result<crate::payments::PaymentOutcome, String> =
        if let Some(ref custom) = custom_gateway {
            custom.process_payment(&order, &settings).map(|res| {
                let next_status = if res.next_status.trim().is_empty() {
                    if res.paid { "processing" } else { "pending" }.to_owned()
                } else {
                    res.next_status
                };
                let note = if res.note.trim().is_empty() {
                    format!("Payment processed via {}.", custom.title(&settings))
                } else {
                    res.note
                };
                crate::payments::PaymentOutcome {
                    next_status,
                    transaction_id: res.transaction_id,
                    redirect_url: res.redirect_url,
                    note,
                    paid: res.paid,
                }
            })
        } else if let Some(ref ext) = external_gateway {
            let hook_name = format!("wprs_commerce_process_gateway_{}", ext.id);
            let payload = serde_json::json!({
                "order_id": order.id,
                "order_number": order.order_number,
                "order_key": order.order_key,
                "total_cents": order.total_cents,
                "currency": order.currency,
                "customer_email": order.customer_email,
                "gateway_id": ext.id,
            });
            let raw = wprs_sdk::hooks::apply_filters_dynamic(
                cx,
                &hook_name,
                wprs_php::Value::String(payload.to_string().into_bytes()),
                &[wprs_php::Value::String(payload.to_string().into_bytes())],
            );
            let parsed: serde_json::Value = match raw {
                wprs_php::Value::String(b) => {
                    serde_json::from_slice(&b).unwrap_or(serde_json::Value::Null)
                }
                _ => serde_json::Value::Null,
            };
            if parsed["ok"].as_bool() == Some(false) {
                Err(parsed["error"]
                    .as_str()
                    .unwrap_or("External payment gateway failed")
                    .to_owned())
            } else {
                let res = &parsed["result"];
                let paid = res["paid"].as_bool().unwrap_or(false);
                let next_status = res["next_status"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| if paid { "processing" } else { "pending" }.to_owned());
                let transaction_id = res["transaction_id"].as_str().unwrap_or("").to_owned();
                let redirect_url = res["redirect_url"].as_str().map(str::to_owned);
                let note = res["note"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("Payment processed via {}.", ext.title));
                Ok(crate::payments::PaymentOutcome {
                    next_status,
                    transaction_id,
                    redirect_url,
                    note,
                    paid,
                })
            }
        } else {
            process_payment(cx, &order, &settings)
        };
    let outcome = match payment_result {
        Ok(o) => o,
        Err(e) => {
            rollback(
                cx,
                order_id,
                &deducted_stock,
                &bumped_sales,
                &claimed_coupons,
            );
            return Err(e);
        }
    };

    for pid in low_stock_candidates {
        if let Ok(Some(prod)) = get_product_raw(cx, pid)
            && prod.manage_stock
            && prod.stock_quantity <= settings.low_stock_threshold
        {
            crate::emails::send_low_stock_email(
                cx,
                &prod.name,
                &prod.sku,
                prod.stock_quantity,
                &settings,
            );
        }
    }
    let date_paid = if outcome.paid {
        now_utc_str(cx)
    } else {
        String::new()
    };
    let updated_at = now_utc_str(cx);
    cx.host_db_execute(&format!(
        "UPDATE {table} SET status = {st}, transaction_id = {tx}, date_paid = {dp}, updated_at = {upd} WHERE id = {order_id}",
        st = sql_str(cx, &outcome.next_status),
        tx = sql_str(cx, &outcome.transaction_id),
        dp = sql_str(cx, &date_paid),
        upd = sql_str(cx, &updated_at),
    ))?;
    add_order_note(cx, order_id, "System", &outcome.note, false)?;

    // Clear the shopping cart now that order is committed.
    clear_cart(cx, session)?;

    order.status = outcome.next_status;
    order.transaction_id = outcome.transaction_id;
    order.date_paid = date_paid;
    order.updated_at = updated_at;
    let final_order = order;
    let _ = crate::downloads::grant_downloads_for_order(cx, &final_order);
    send_order_emails(cx, &final_order, &settings, true);
    crate::webhooks::dispatch_event(
        cx,
        "order.created",
        &order_to_wc_json(&final_order, &settings),
    );
    if created_via != "rest-api" {
        crate::hooks::fire_new_order(cx, final_order.id);
        crate::hooks::fire_checkout_order_processed(
            cx,
            final_order.id,
            &final_order.payment_method,
            final_order.total_cents,
        );
        if matches!(final_order.status.as_str(), "processing" | "completed") {
            crate::hooks::fire_payment_complete(cx, final_order.id, &final_order.transaction_id);
        }
    }

    let base = cx.host_site_url().trim_end_matches('/').to_owned();
    let redirect_url = outcome.redirect_url.unwrap_or_else(|| {
        format!(
            "{base}/checkout/order-received/{}/?key={}",
            final_order.id, final_order.order_key
        )
    });

    Ok(CheckoutResult {
        order: final_order,
        redirect_url,
    })
}

/// Create an order directly via `/wc/v3/orders` REST API.
pub fn create_order_direct<C: PluginHost>(
    cx: &mut C,
    billing: Address,
    shipping: Address,
    payment_method: &str,
    status: &str,
    items: Vec<(i64, i64, i32)>,
    customer_note: &str,
) -> Result<Order, String> {
    if items.is_empty() {
        ensure_schema(cx)?;
        let settings = load_settings_arc(cx);
        let p = cx.host_table_prefix();
        let table = format!("{p}wc_orders");
        let now = now_utc_str(cx);
        let order_key = format!("wc_order_{}", crate::crypto::random_hex(16));
        let eff_shipping = if shipping.is_empty() {
            billing.clone()
        } else {
            shipping
        };
        let billing_json = serde_json::to_string(&billing).unwrap_or_else(|_| "{}".into());
        let shipping_json = serde_json::to_string(&eff_shipping).unwrap_or_else(|_| "{}".into());
        let eff_status = if !status.is_empty() && VALID_ORDER_STATUSES.contains(&status) {
            status
        } else {
            "pending"
        };
        let gateway_id = if payment_method.is_empty() {
            "bacs".to_owned()
        } else {
            payment_method.to_owned()
        };
        let gateway_title = find_gateway(&settings, &gateway_id)
            .map(|g| g.title)
            .unwrap_or_else(|| gateway_id.clone());
        let sql = format!(
            "INSERT INTO {table} (
                order_number, order_key, status, currency, customer_id, customer_email,
                billing_json, shipping_json, payment_method, payment_method_title, transaction_id,
                shipping_method, shipping_method_title,
                subtotal_cents, discount_total_cents, shipping_total_cents, tax_total_cents, total_cents, refunded_total_cents,
                coupons_json, customer_note, created_via, date_paid, date_completed, created_at, updated_at
            ) VALUES (
                '', {okey}, {st}, {cur}, {cid}, {cemail},
                {bjson}, {sjson}, {pm}, {pmt}, '',
                '', '',
                0, 0, 0, 0, 0, 0,
                '[]', {note}, 'admin', '', '', {now}, {now}
            )",
            okey = sql_str(cx, &order_key),
            st = sql_str(cx, eff_status),
            cur = sql_str(cx, &settings.currency),
            cid = cx.host_current_user_id(),
            cemail = sql_str(cx, &billing.email),
            bjson = sql_str(cx, &billing_json),
            sjson = sql_str(cx, &shipping_json),
            pm = sql_str(cx, &gateway_id),
            pmt = sql_str(cx, &gateway_title),
            note = sql_str(cx, customer_note),
            now = sql_str(cx, &now),
        );
        let order_id = insert_returning_id(cx, &sql, &table)?;
        let order_number = format!("{}{order_id}", settings.order_number_prefix);
        cx.host_db_execute(&format!(
            "UPDATE {table} SET order_number = {} WHERE id = {order_id}",
            sql_str(cx, &order_number)
        ))?;
        crate::hooks::fire_new_order(cx, order_id);
        return get_order(cx, order_id)?
            .ok_or_else(|| "Created order could not be reloaded.".to_owned());
    }
    let mut temp_session = CartSession {
        session_key: format!("api_{}", crate::crypto::random_hex(10)),
        user_id: cx.host_current_user_id(),
        customer: crate::cart::CustomerAddresses {
            billing: billing.clone(),
            shipping: if shipping.is_empty() {
                billing.clone()
            } else {
                shipping.clone()
            },
        },
        ..Default::default()
    };
    for (pid, vid, qty) in items {
        temp_session.items.push(crate::cart::CartItem {
            key: crate::cart::CartItem::make_key(pid, vid),
            product_id: pid,
            variation_id: vid,
            quantity: qty.max(1),
        });
    }
    let result = place_order_from_cart(
        cx,
        &mut temp_session,
        CheckoutInput {
            billing,
            shipping: if shipping.is_empty() {
                None
            } else {
                Some(shipping)
            },
            payment_method: payment_method.to_owned(),
            shipping_method: None,
            customer_note: customer_note.to_owned(),
            created_via: "rest-api".into(),
            stripe_payment_intent_id: None,
        },
    )?;
    crate::hooks::fire_new_order(cx, result.order.id);
    if matches!(result.order.status.as_str(), "processing" | "completed") {
        crate::hooks::fire_payment_complete(cx, result.order.id, &result.order.transaction_id);
    }
    if !status.is_empty() && VALID_ORDER_STATUSES.contains(&status) && result.order.status != status
    {
        return update_order_status(cx, result.order.id, status, None, "REST API");
    }
    Ok(result.order)
}

pub fn get_order<C: PluginHost>(cx: &mut C, order_id: i64) -> Result<Option<Order>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_orders WHERE id = {order_id} LIMIT 1"
    ))?;
    let Some(r) = rows.first() else {
        return Ok(None);
    };
    let mut order = parse_order_row(r);
    order.items = load_order_items(cx, order.id)?;
    Ok(Some(order))
}

pub fn get_order_by_key<C: PluginHost>(
    cx: &mut C,
    order_key: &str,
) -> Result<Option<Order>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_orders WHERE order_key = {} LIMIT 1",
        sql_str(cx, order_key)
    ))?;
    let Some(r) = rows.first() else {
        return Ok(None);
    };
    let mut order = parse_order_row(r);
    order.items = load_order_items(cx, order.id)?;
    Ok(Some(order))
}

pub fn list_orders<C: PluginHost>(cx: &mut C, filter: &OrderFilter) -> Result<OrderPage, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let mut wheres = Vec::new();
    if let Some(ref st) = filter.status
        && !st.is_empty()
        && st != "any"
    {
        wheres.push(format!("status = {}", sql_str(cx, st)));
    }
    if let Some(cid) = filter.customer_id
        && cid > 0
    {
        wheres.push(format!("customer_id = {cid}"));
    }
    if let Some(ref email) = filter.customer_email
        && !email.is_empty()
    {
        wheres.push(format!("customer_email = {}", sql_str(cx, email)));
    }
    if let Some(ref q) = filter.search {
        let trimmed = q.trim();
        if !trimmed.is_empty() {
            let like = sql_str(cx, &format!("%{}%", crate::schema::esc_like(trimmed)));
            let esc = sql_str(cx, "\\");
            wheres.push(format!(
                "(order_number LIKE {like} ESCAPE {esc} OR customer_email LIKE {like} ESCAPE {esc} OR billing_json LIKE {like} ESCAPE {esc})"
            ));
        }
    }
    let wc = if wheres.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", wheres.join(" AND "))
    };
    let page = filter.page.max(1);
    let per_page = if filter.per_page == 0 {
        20
    } else {
        filter.per_page.min(100)
    };
    let offset = (page - 1) * per_page;

    let count_rows = cx.host_db_query(&format!("SELECT COUNT(*) AS cnt FROM {p}wc_orders{wc}"))?;
    let total = count_rows
        .first()
        .and_then(|r| row_i64(r, "cnt"))
        .unwrap_or(0);

    if total == 0 || (offset as i64) >= total {
        return Ok(OrderPage {
            orders: Vec::new(),
            total,
            page,
            per_page,
        });
    }

    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_orders{wc} ORDER BY id DESC LIMIT {per_page} OFFSET {offset}"
    ))?;
    let mut orders: Vec<Order> = rows.iter().map(parse_order_row).collect();
    let order_ids: Vec<i64> = orders.iter().map(|o| o.id).collect();
    let mut items_by_order = load_order_items_batch(cx, &order_ids)?;
    for o in &mut orders {
        if let Some(items) = items_by_order.remove(&o.id) {
            o.items = items;
        }
    }
    Ok(OrderPage {
        orders,
        total,
        page,
        per_page,
    })
}

pub fn update_order_status<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    new_status: &str,
    custom_note: Option<&str>,
    actor: &str,
) -> Result<Order, String> {
    ensure_schema(cx)?;
    if !VALID_ORDER_STATUSES.contains(&new_status) {
        return Err(format!("Invalid order status '{new_status}'"));
    }
    let mut existing =
        get_order(cx, order_id)?.ok_or_else(|| format!("Order #{order_id} not found"))?;
    let prev = existing.status.clone();
    let now = now_utc_str(cx);
    let date_paid =
        if existing.date_paid.is_empty() && matches!(new_status, "processing" | "completed") {
            now.clone()
        } else {
            existing.date_paid.clone()
        };
    let date_completed = if existing.date_completed.is_empty() && new_status == "completed" {
        now.clone()
    } else {
        existing.date_completed.clone()
    };

    // Restock items if transitioning into cancelled from a non-cancelled/non-refunded state.
    if new_status == "cancelled" && !matches!(prev.as_str(), "cancelled" | "refunded" | "failed") {
        for item in &existing.items {
            adjust_stock(cx, item.product_id, item.variation_id, item.quantity)?;
        }
    }

    let p = cx.host_table_prefix();
    cx.host_db_execute(&format!(
        "UPDATE {p}wc_orders SET status = {st}, date_paid = {dp}, date_completed = {dc}, updated_at = {upd} WHERE id = {order_id}",
        st = sql_str(cx, new_status),
        dp = sql_str(cx, &date_paid),
        dc = sql_str(cx, &date_completed),
        upd = sql_str(cx, &now),
    ))?;

    let note_text = custom_note
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Order status changed from {prev} to {new_status}."));
    add_order_note(cx, order_id, actor, &note_text, false)?;

    existing.status = new_status.to_owned();
    existing.date_paid = date_paid;
    existing.date_completed = date_completed;
    existing.updated_at = now;
    let updated = existing;
    if matches!(new_status, "processing" | "completed") {
        let _ = crate::downloads::grant_downloads_for_order(cx, &updated);
    }
    let settings = load_settings_arc(cx);
    if prev != new_status && matches!(new_status, "processing" | "completed") {
        send_order_emails(cx, &updated, &settings, false);
    }
    crate::webhooks::dispatch_event(cx, "order.updated", &order_to_wc_json(&updated, &settings));
    if prev != new_status {
        crate::hooks::fire_order_status_changed(cx, order_id, &prev, new_status);
        if matches!(prev.as_str(), "pending" | "on-hold" | "failed")
            && matches!(new_status, "processing" | "completed")
        {
            crate::hooks::fire_payment_complete(cx, order_id, &updated.transaction_id);
        }
    }
    Ok(updated)
}

pub fn delete_order<C: PluginHost>(cx: &mut C, order_id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_order_items WHERE order_id = {order_id}"
    ))?;
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_order_notes WHERE order_id = {order_id}"
    ))?;
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_order_refunds WHERE order_id = {order_id}"
    ))?;
    let n = cx.host_db_execute(&format!("DELETE FROM {p}wc_orders WHERE id = {order_id}"))?;
    Ok(n > 0)
}

// --- Admin Manual Order Editing ---

fn recalculate_order_totals<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    discount_total_cents: i64,
    shipping_total_cents: i64,
    tax_total_cents: i64,
) -> Result<(), String> {
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT COALESCE(SUM(total_cents), 0) AS sub FROM {p}wc_order_items WHERE order_id = {order_id}"
    ))?;
    let subtotal_cents = rows
        .first()
        .and_then(|r| row_i64(r, "sub"))
        .unwrap_or(0)
        .max(0);
    let total_cents =
        (subtotal_cents - discount_total_cents).max(0) + shipping_total_cents + tax_total_cents;
    let now = now_utc_str(cx);
    cx.host_db_execute(&format!(
        "UPDATE {p}wc_orders SET subtotal_cents = {subtotal_cents}, total_cents = {total_cents}, updated_at = {upd} WHERE id = {order_id}",
        upd = sql_str(cx, &now),
    ))?;
    Ok(())
}

/// Update an existing order's addresses, payment method, fee/discount/tax totals, and customer note.
#[allow(clippy::too_many_arguments)]
pub fn update_order_details<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    billing: Address,
    shipping: Address,
    payment_method: &str,
    shipping_total_cents: i64,
    discount_total_cents: i64,
    tax_total_cents: i64,
    customer_note: &str,
) -> Result<Order, String> {
    ensure_schema(cx)?;
    let existing =
        get_order(cx, order_id)?.ok_or_else(|| format!("Order #{order_id} not found"))?;
    let settings = load_settings_arc(cx);
    let (pm_id, pm_title) = if payment_method.trim().is_empty() {
        (
            existing.payment_method.clone(),
            existing.payment_method_title.clone(),
        )
    } else {
        let id = payment_method.trim().to_ascii_lowercase();
        let title = find_gateway(&settings, &id)
            .map(|g| g.title)
            .or_else(|| {
                crate::hooks::find_custom_payment_gateway(cx, &id).map(|g| g.title(&settings))
            })
            .unwrap_or_else(|| id.clone());
        (id, title)
    };
    let ship_cents = shipping_total_cents.max(0);
    let disc_cents = discount_total_cents.max(0);
    let tax_cents = tax_total_cents.max(0);
    let total_cents = (existing.subtotal_cents - disc_cents).max(0) + ship_cents + tax_cents;
    let customer_email = if !billing.email.trim().is_empty() {
        billing.email.trim().to_owned()
    } else {
        existing.customer_email.clone()
    };
    let billing_json = serde_json::to_string(&billing).unwrap_or_else(|_| "{}".into());
    let shipping_json = serde_json::to_string(&shipping).unwrap_or_else(|_| "{}".into());
    let now = now_utc_str(cx);
    let p = cx.host_table_prefix();
    cx.host_db_execute(&format!(
        "UPDATE {p}wc_orders SET
            customer_email = {cemail},
            billing_json = {bjson},
            shipping_json = {sjson},
            payment_method = {pm},
            payment_method_title = {pmt},
            shipping_total_cents = {ship_cents},
            discount_total_cents = {disc_cents},
            tax_total_cents = {tax_cents},
            total_cents = {total_cents},
            customer_note = {note},
            updated_at = {upd}
         WHERE id = {order_id}",
        cemail = sql_str(cx, &customer_email),
        bjson = sql_str(cx, &billing_json),
        sjson = sql_str(cx, &shipping_json),
        pm = sql_str(cx, &pm_id),
        pmt = sql_str(cx, &pm_title),
        note = sql_str(cx, customer_note),
        upd = sql_str(cx, &now),
    ))?;
    add_order_note(
        cx,
        order_id,
        "Admin",
        "Order details updated manually.",
        false,
    )?;
    get_order(cx, order_id)?.ok_or_else(|| format!("Order #{order_id} not found"))
}

/// Add a product/variation line item to an existing order, recalculating totals and deducting stock if active.
pub fn add_order_line_item<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    product_id: i64,
    variation_id: i64,
    quantity: i32,
    custom_unit_price_cents: Option<i64>,
) -> Result<Order, String> {
    ensure_schema(cx)?;
    if quantity <= 0 {
        return Err("Line item quantity must be at least 1".into());
    }
    let existing =
        get_order(cx, order_id)?.ok_or_else(|| format!("Order #{order_id} not found"))?;
    let product = crate::catalog::get_product(cx, product_id)?
        .ok_or_else(|| format!("Product #{product_id} not found"))?;

    let (display_name, sku, default_unit_price, meta) = if variation_id > 0 {
        let variation = crate::catalog::get_variation(cx, variation_id)?
            .ok_or_else(|| format!("Variation #{variation_id} not found"))?;
        let label = variation.label();
        let name = if label.is_empty() {
            product.name.clone()
        } else {
            format!("{} - {}", product.name, label)
        };
        let sku = if !variation.sku.is_empty() {
            variation.sku.clone()
        } else {
            product.sku.clone()
        };
        let price = if variation.active_price_cents() > 0 {
            variation.active_price_cents()
        } else {
            product.active_price_cents()
        };
        let meta = if label.is_empty() {
            "{}".to_owned()
        } else {
            json!({"variation": label}).to_string()
        };
        (name, sku, price, meta)
    } else {
        (
            product.name.clone(),
            product.sku.clone(),
            product.active_price_cents(),
            "{}".to_owned(),
        )
    };

    let unit_price_cents = custom_unit_price_cents.unwrap_or(default_unit_price).max(0);
    let line_subtotal_cents = unit_price_cents.saturating_mul(i64::from(quantity));
    let p = cx.host_table_prefix();
    let items_table = format!("{p}wc_order_items");
    let item_sql = format!(
        "INSERT INTO {items_table} (
            order_id, product_id, variation_id, name, sku, quantity,
            unit_price_cents, subtotal_cents, total_cents, tax_cents, meta_json
        ) VALUES (
            {order_id}, {product_id}, {variation_id}, {name}, {sku}, {quantity},
            {unit_price_cents}, {line_subtotal_cents}, {line_subtotal_cents}, 0, {meta}
        )",
        name = sql_str(cx, &display_name),
        sku = sql_str(cx, &sku),
        meta = sql_str(cx, &meta),
    );
    insert_returning_id(cx, &item_sql, &items_table)?;

    let is_active = !matches!(
        existing.status.as_str(),
        "cancelled" | "refunded" | "failed"
    );
    if is_active {
        adjust_stock(cx, product_id, variation_id, -quantity)?;
    }

    recalculate_order_totals(
        cx,
        order_id,
        existing.discount_total_cents,
        existing.shipping_total_cents,
        existing.tax_total_cents,
    )?;
    add_order_note(
        cx,
        order_id,
        "Admin",
        &format!("Added line item: {display_name} x {quantity}."),
        false,
    )?;
    get_order(cx, order_id)?.ok_or_else(|| format!("Order #{order_id} not found"))
}

/// Remove a line item from an existing order, restocking if active and recalculating order totals.
pub fn remove_order_line_item<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    item_id: i64,
) -> Result<Order, String> {
    ensure_schema(cx)?;
    let existing =
        get_order(cx, order_id)?.ok_or_else(|| format!("Order #{order_id} not found"))?;
    let item = existing
        .items
        .iter()
        .find(|i| i.id == item_id)
        .cloned()
        .ok_or_else(|| format!("Order item #{item_id} not found on order #{order_id}"))?;

    let p = cx.host_table_prefix();
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_order_items WHERE id = {item_id} AND order_id = {order_id}"
    ))?;

    let is_active = !matches!(
        existing.status.as_str(),
        "cancelled" | "refunded" | "failed"
    );
    if is_active && item.product_id > 0 && item.quantity > 0 {
        adjust_stock(cx, item.product_id, item.variation_id, item.quantity)?;
    }

    recalculate_order_totals(
        cx,
        order_id,
        existing.discount_total_cents,
        existing.shipping_total_cents,
        existing.tax_total_cents,
    )?;
    add_order_note(
        cx,
        order_id,
        "Admin",
        &format!("Removed line item: {} x {}.", item.name, item.quantity),
        false,
    )?;
    get_order(cx, order_id)?.ok_or_else(|| format!("Order #{order_id} not found"))
}

// --- Notes & Refunds ---

pub fn add_order_note<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    author: &str,
    note: &str,
    is_customer_note: bool,
) -> Result<OrderNote, String> {
    ensure_schema(cx)?;
    if note.trim().is_empty() {
        return Err("Order note cannot be empty".into());
    }
    let now = now_utc_str(cx);
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_order_notes");
    let sql = format!(
        "INSERT INTO {table} (order_id, author, note, is_customer_note, created_at) \
         VALUES ({order_id}, {auth}, {note}, {cust}, {now})",
        auth = sql_str(cx, author),
        note = sql_str(cx, note),
        cust = i32::from(is_customer_note),
        now = sql_str(cx, &now),
    );
    let id = insert_returning_id(cx, &sql, &table)?;
    let order_note = OrderNote {
        id,
        order_id,
        author: author.to_owned(),
        note: note.to_owned(),
        is_customer_note,
        created_at: now,
    };
    crate::hooks::fire_order_note_added(cx, order_id, order_note.id, is_customer_note);
    Ok(order_note)
}

pub fn list_order_notes<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
) -> Result<Vec<OrderNote>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_order_notes WHERE order_id = {order_id} ORDER BY id DESC"
    ))?;
    Ok(rows
        .iter()
        .map(|r| OrderNote {
            id: row_i64(r, "id").unwrap_or(0),
            order_id: row_i64(r, "order_id").unwrap_or(0),
            author: row_str(r, "author"),
            note: row_str(r, "note"),
            is_customer_note: row_bool(r, "is_customer_note"),
            created_at: row_str(r, "created_at"),
        })
        .collect())
}

pub fn create_itemized_refund<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    line_items: Vec<RefundLineItem>,
    custom_amount_cents: Option<i64>,
    reason: &str,
    restock_items: bool,
) -> Result<OrderRefund, String> {
    ensure_schema(cx)?;
    let order = get_order(cx, order_id)?.ok_or_else(|| format!("Order #{order_id} not found"))?;
    let amount_cents = match custom_amount_cents {
        Some(custom) => custom,
        None => line_items
            .iter()
            .map(|li| li.refund_total_cents + li.refund_tax_cents)
            .sum(),
    };
    if amount_cents <= 0 {
        return Err("Refund amount must be greater than zero".into());
    }
    if amount_cents > order.refundable_cents() {
        return Err("Refund amount exceeds remaining refundable balance".into());
    }
    let settings = load_settings_arc(cx);
    let (gateway_label, gateway_refund_id) = if let Some(id) =
        crate::payments::refund_stripe_payment(cx, &order, amount_cents, reason, &settings)?
    {
        ("Stripe".to_owned(), id)
    } else if let Some(id) =
        crate::payments::refund_paypal_payment(cx, &order, amount_cents, reason, &settings)?
    {
        ("PayPal".to_owned(), id)
    } else if let Some(custom_gw) =
        crate::hooks::find_custom_payment_gateway(cx, &order.payment_method)
    {
        let id = custom_gw.process_refund(&order, amount_cents, reason, &settings)?;
        (custom_gw.title(&settings), id)
    } else {
        (String::new(), String::new())
    };
    let now = now_utc_str(cx);
    let refunded_by = cx.host_current_user_id();
    let line_items_json = serde_json::to_string(&line_items).unwrap_or_else(|_| "[]".into());
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_order_refunds");
    let sql = format!(
        "INSERT INTO {table} (order_id, amount_cents, reason, refunded_by, restock_items, transaction_id, line_items_json, created_at) \
         VALUES ({order_id}, {amount_cents}, {reason}, {refunded_by}, {restock}, {txid}, {li_json}, {now})",
        reason = sql_str(cx, reason),
        restock = i32::from(restock_items),
        txid = sql_str(cx, &gateway_refund_id),
        li_json = sql_str(cx, &line_items_json),
        now = sql_str(cx, &now),
    );
    let id = insert_returning_id(cx, &sql, &table)?;
    let new_refunded_total = order.refunded_total_cents + amount_cents;
    let fully_refunded = new_refunded_total >= order.total_cents;
    let next_status = if fully_refunded {
        "refunded"
    } else {
        order.status.as_str()
    };
    cx.host_db_execute(&format!(
        "UPDATE {p}wc_orders SET refunded_total_cents = {new_refunded_total}, status = {st}, updated_at = {upd} WHERE id = {order_id}",
        st = sql_str(cx, next_status),
        upd = sql_str(cx, &now),
    ))?;
    if restock_items {
        if !line_items.is_empty() {
            for li in &line_items {
                let (pid, vid) = if li.product_id > 0 {
                    (li.product_id, li.variation_id)
                } else if let Some(oi) = order.items.iter().find(|i| i.id == li.order_item_id) {
                    (oi.product_id, oi.variation_id)
                } else {
                    (0, 0)
                };
                if pid > 0 && li.quantity > 0 {
                    adjust_stock(cx, pid, vid, li.quantity)?;
                }
            }
        } else if fully_refunded {
            for item in &order.items {
                adjust_stock(cx, item.product_id, item.variation_id, item.quantity)?;
            }
        }
    }
    add_order_note(
        cx,
        order_id,
        "Admin",
        &format!(
            "Refunded {}{}{}",
            settings.format_price(amount_cents),
            if gateway_refund_id.is_empty() {
                String::new()
            } else {
                format!(" ({gateway_label} {gateway_refund_id})")
            },
            if reason.is_empty() {
                String::new()
            } else {
                format!(" — {reason}")
            }
        ),
        true,
    )?;
    crate::emails::send_refund_email(cx, &order, amount_cents, reason, &settings);
    let refund = OrderRefund {
        id,
        order_id,
        amount_cents,
        reason: reason.to_owned(),
        refunded_by,
        restock_items,
        transaction_id: gateway_refund_id,
        line_items,
        created_at: now,
    };
    crate::hooks::fire_order_refunded(cx, order_id, refund.id, amount_cents);
    if fully_refunded && order.status != "refunded" {
        crate::hooks::fire_order_status_changed(cx, order_id, &order.status, "refunded");
    }
    Ok(refund)
}

pub fn create_refund<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    amount_cents: i64,
    reason: &str,
    restock_items: bool,
) -> Result<OrderRefund, String> {
    create_itemized_refund(
        cx,
        order_id,
        Vec::new(),
        Some(amount_cents),
        reason,
        restock_items,
    )
}

pub fn list_order_refunds<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
) -> Result<Vec<OrderRefund>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_order_refunds WHERE order_id = {order_id} ORDER BY id DESC"
    ))?;
    Ok(rows
        .iter()
        .map(|r| OrderRefund {
            id: row_i64(r, "id").unwrap_or(0),
            order_id: row_i64(r, "order_id").unwrap_or(0),
            amount_cents: row_i64(r, "amount_cents").unwrap_or(0),
            reason: row_str(r, "reason"),
            refunded_by: row_i64(r, "refunded_by").unwrap_or(0) as u64,
            restock_items: row_bool(r, "restock_items"),
            transaction_id: row_str(r, "transaction_id"),
            line_items: serde_json::from_str(&row_str(r, "line_items_json")).unwrap_or_default(),
            created_at: row_str(r, "created_at"),
        })
        .collect())
}

// --- Analytics & Customer Directory ---

pub fn compute_sales_report<C: PluginHost>(cx: &mut C) -> Result<SalesReport, String> {
    ensure_schema(cx)?;
    let settings = load_settings_arc(cx);
    let p = cx.host_table_prefix();
    let mut report = SalesReport {
        currency: settings.currency.clone(),
        ..Default::default()
    };

    let status_rows = cx.host_db_query(&format!(
        "SELECT status, COUNT(*) AS cnt FROM {p}wc_orders GROUP BY status"
    ))?;
    for r in status_rows {
        let st = row_str(&r, "status");
        let cnt = row_i64(&r, "cnt").unwrap_or(0);
        report.status_counts.insert(st, cnt);
        report.total_orders += cnt;
    }

    let totals_rows = cx.host_db_query(&format!(
        "SELECT
            COALESCE(SUM(total_cents), 0) AS gross,
            COALESCE(SUM(refunded_total_cents), 0) AS refunds,
            COALESCE(SUM(tax_total_cents), 0) AS tax,
            COALESCE(SUM(shipping_total_cents), 0) AS ship,
            COALESCE(SUM(discount_total_cents), 0) AS disc
         FROM {p}wc_orders
         WHERE status NOT IN ('cancelled', 'failed')"
    ))?;
    if let Some(r) = totals_rows.first() {
        report.total_sales_cents = row_i64(r, "gross").unwrap_or(0);
        report.total_refunds_cents = row_i64(r, "refunds").unwrap_or(0);
        report.total_tax_cents = row_i64(r, "tax").unwrap_or(0);
        report.total_shipping_cents = row_i64(r, "ship").unwrap_or(0);
        report.total_discount_cents = row_i64(r, "disc").unwrap_or(0);
        report.net_sales_cents = (report.total_sales_cents
            - report.total_refunds_cents
            - report.total_tax_cents
            - report.total_shipping_cents)
            .max(0);
    }

    let item_rows = cx.host_db_query(&format!(
        "SELECT COALESCE(SUM(oi.quantity), 0) AS qty
         FROM {p}wc_order_items oi
         INNER JOIN {p}wc_orders o ON o.id = oi.order_id
         WHERE o.status NOT IN ('cancelled', 'failed')"
    ))?;
    if let Some(r) = item_rows.first() {
        report.total_items = row_i64(r, "qty").unwrap_or(0);
    }
    Ok(report)
}

pub fn list_customers<C: PluginHost>(cx: &mut C) -> Result<Vec<CustomerSummary>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT customer_id, customer_email, billing_json, total_cents, status, created_at \
         FROM {p}wc_orders ORDER BY id DESC LIMIT 500"
    ))?;
    let mut by_email: HashMap<String, CustomerSummary> = HashMap::new();
    for r in rows {
        let email = row_str(&r, "customer_email").to_ascii_lowercase();
        if email.is_empty() {
            continue;
        }
        let billing: Address =
            serde_json::from_str(&row_str(&r, "billing_json")).unwrap_or_default();
        let status = row_str(&r, "status");
        let spent = if matches!(status.as_str(), "cancelled" | "failed") {
            0
        } else {
            row_i64(&r, "total_cents").unwrap_or(0)
        };
        let entry = by_email
            .entry(email.clone())
            .or_insert_with(|| CustomerSummary {
                email: email.clone(),
                name: billing.full_name(),
                customer_id: row_i64(&r, "customer_id").unwrap_or(0) as u64,
                orders_count: 0,
                total_spent_cents: 0,
                last_order_at: row_str(&r, "created_at"),
                city: billing.city.clone(),
                country: billing.country.clone(),
            });
        entry.orders_count += 1;
        entry.total_spent_cents += spent;
    }
    let mut list: Vec<CustomerSummary> = by_email.into_values().collect();
    list.sort_by_key(|a| std::cmp::Reverse(a.total_spent_cents));
    Ok(list)
}

// --- Transactional Emails ---

fn send_order_emails<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    is_new_order: bool,
) {
    if is_new_order {
        crate::emails::send_new_order_admin_email(cx, order, settings);
    }
    let send_customer = !order.billing.email.is_empty()
        && ((order.status == "processing" && settings.email_customer_processing_enabled)
            || (order.status == "completed" && settings.email_customer_completed_enabled)
            || (is_new_order && order.status == "on-hold"));
    if send_customer {
        let (heading, intro) = match order.status.as_str() {
            "completed" => (
                format!("Your order {} is complete", order.order_number),
                format!(
                    "Hi {}, we have finished processing your order at {}.",
                    order.billing.first_name, settings.store_name
                ),
            ),
            "on-hold" => (
                format!("Order {} is on hold", order.order_number),
                format!(
                    "Hi {}, thanks for your order at {}. It is currently on hold until payment is confirmed.",
                    order.billing.first_name, settings.store_name
                ),
            ),
            _ => (
                format!("Thank you for your order {}", order.order_number),
                format!(
                    "Hi {}, we have received your order at {} and it is now being processed.",
                    order.billing.first_name, settings.store_name
                ),
            ),
        };
        crate::emails::send_customer_order_email(cx, order, settings, &heading, &intro);
    }
}

/// Serialize an `Order` to WooCommerce REST API v3 JSON shape.
pub fn order_to_wc_json(o: &Order, settings: &CommerceSettings) -> JsonValue {
    let cur = if o.currency.is_empty() {
        &settings.currency
    } else {
        &o.currency
    };
    let line_items: Vec<JsonValue> = o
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
                "price": cents_to_decimal_str(i.unit_price_cents, cur),
                "subtotal": cents_to_decimal_str(i.subtotal_cents, cur),
                "total": cents_to_decimal_str(i.total_cents, cur),
                "total_tax": cents_to_decimal_str(i.tax_cents, cur),
            })
        })
        .collect();
    let coupon_lines: Vec<JsonValue> = o.coupons.iter().map(|code| json!({"code": code})).collect();
    let shipping_lines: Vec<JsonValue> = if !o.shipping_method.is_empty()
        || o.shipping_total_cents > 0
    {
        vec![json!({
            "id": 0,
            "method_title": if o.shipping_method_title.is_empty() { o.shipping_method.clone() } else { o.shipping_method_title.clone() },
            "method_id": o.shipping_method,
            "instance_id": "",
            "total": cents_to_decimal_str(o.shipping_total_cents, cur),
            "total_tax": "0.00",
            "taxes": [],
            "meta_data": [],
        })]
    } else {
        Vec::new()
    };
    let is_editable = matches!(
        o.status.as_str(),
        "pending" | "on-hold" | "auto-draft" | "draft" | "checkout-draft"
    );
    let needs_payment = matches!(o.status.as_str(), "pending" | "failed") && o.total_cents > 0;
    let needs_processing = o.status == "processing";
    json!({
        "id": o.id,
        "parent_id": 0,
        "number": o.order_number,
        "order_key": o.order_key,
        "created_via": o.created_via,
        "version": "11.3.1",
        "status": o.status,
        "currency": cur,
        "currency_symbol": crate::money::currency_info(cur).symbol,
        "date_created": o.created_at,
        "date_created_gmt": o.created_at,
        "date_modified": o.updated_at,
        "date_modified_gmt": o.updated_at,
        "date_paid": if o.date_paid.is_empty() { JsonValue::Null } else { json!(o.date_paid) },
        "date_paid_gmt": if o.date_paid.is_empty() { JsonValue::Null } else { json!(o.date_paid) },
        "date_completed": if o.date_completed.is_empty() { JsonValue::Null } else { json!(o.date_completed) },
        "date_completed_gmt": if o.date_completed.is_empty() { JsonValue::Null } else { json!(o.date_completed) },
        "discount_total": cents_to_decimal_str(o.discount_total_cents, cur),
        "discount_tax": "0.00",
        "shipping_total": cents_to_decimal_str(o.shipping_total_cents, cur),
        "shipping_tax": "0.00",
        "cart_tax": cents_to_decimal_str(o.tax_total_cents, cur),
        "total": cents_to_decimal_str(o.total_cents, cur),
        "total_tax": cents_to_decimal_str(o.tax_total_cents, cur),
        "prices_include_tax": settings.prices_include_tax,
        "refunded_total": cents_to_decimal_str(o.refunded_total_cents, cur),
        "customer_id": o.customer_id,
        "customer_ip_address": "",
        "customer_user_agent": "",
        "customer_note": o.customer_note,
        "billing": o.billing,
        "shipping": o.shipping,
        "payment_method": o.payment_method,
        "payment_method_title": o.payment_method_title,
        "transaction_id": o.transaction_id,
        "cart_hash": "",
        "meta_data": [],
        "shipping_method": o.shipping_method,
        "shipping_method_title": o.shipping_method_title,
        "line_items": line_items,
        "tax_lines": [],
        "shipping_lines": shipping_lines,
        "fee_lines": [],
        "coupon_lines": coupon_lines,
        "refunds": [],
        "payment_url": format!("/checkout/order-pay/{}/?pay_for_order=true&key={}", o.id, o.order_key),
        "is_editable": is_editable,
        "needs_payment": needs_payment,
        "needs_processing": needs_processing,
    })
}
