//! Persistent database-backed shopping cart & session engine.

use crate::catalog::{
    Product, ProductVariation, attach_category_ids, check_stock_available_returning,
    get_products_by_ids_with_categories, get_variations_by_ids,
};
use crate::coupons::{DiscountableLine, get_coupon_by_code, normalize_code, validate_coupon};
use crate::crypto::{constant_time_eq, hmac_sha256_hex, random_hex, sha256_hex};
use crate::schema::{ensure_schema, now_utc_str, row_i64, row_str, sql_str};
use crate::settings::{CommerceSettings, load_settings_arc};
use crate::tags_attrs::get_relations_for_products;
use crate::tax_shipping::{
    ShippingRateOption, TaxLineBreakdown, calculate_multi_class_taxes_with_shipping_class,
    list_tax_rates, resolve_shipping_options_with_classes, resolve_shipping_tax_class,
    resolve_tax_address,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{OnceLock, RwLock};
use wprs_sdk::PluginHost;

pub const SESSION_COOKIE_NAME: &str = "wprs_commerce_session";
const SESSION_TTL_SECS: i64 = 60 * 60 * 24 * 14; // 14 days
const SESSION_GC_INTERVAL_SECS: i64 = 300; // Run expired session GC at most once every 5 minutes
const MAX_CACHED_SESSIONS: usize = 1024;

#[derive(Clone)]
struct CachedSessionEntry {
    prefix: String,
    session: CartSession,
    touched_at: i64,
}

#[derive(Default)]
struct CartSessionCache {
    entries: RwLock<HashMap<String, CachedSessionEntry>>,
    last_gc_unix: AtomicI64,
}

impl CartSessionCache {
    fn put(&self, prefix: &str, session: CartSession, now: i64) {
        if let Ok(mut guard) = self.entries.write() {
            if guard.len() >= MAX_CACHED_SESSIONS && !guard.contains_key(&session.session_key) {
                guard.retain(|_, e| e.session.expires_at == 0 || e.session.expires_at >= now);
                if guard.len() >= MAX_CACHED_SESSIONS {
                    let mut by_age: Vec<(String, i64)> = guard
                        .iter()
                        .map(|(k, v)| (k.clone(), v.touched_at))
                        .collect();
                    by_age.sort_unstable_by_key(|(_, ts)| *ts);
                    let evict_count = (guard.len() / 2).max(1);
                    for (k, _) in by_age.into_iter().take(evict_count) {
                        guard.remove(&k);
                    }
                }
            }
            let key = session.session_key.clone();
            guard.insert(
                key,
                CachedSessionEntry {
                    prefix: prefix.to_owned(),
                    session,
                    touched_at: now,
                },
            );
        }
    }
}

/// Clear all in-process cached cart sessions for this host instance.
pub fn invalidate_session_cache<C: PluginHost>(cx: &C) {
    let cache = cx
        .host_shared_state()
        .get_or_init(CartSessionCache::default);
    if let Ok(mut guard) = cache.entries.write() {
        guard.clear();
    }
}

/// Computed cart totals paired with the already-fetched products, variations, and coupon types
/// so downstream Store API serializers never re-query the database per item or coupon.
#[derive(Debug, Clone)]
pub struct ComputedCartBundle {
    pub totals: CartTotals,
    pub products: HashMap<i64, Product>,
    pub variations: HashMap<i64, ProductVariation>,
    pub coupon_types: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Address {
    pub first_name: String,
    pub last_name: String,
    pub company: String,
    pub address_1: String,
    pub address_2: String,
    pub city: String,
    pub state: String,
    pub postcode: String,
    pub country: String,
    pub email: String,
    pub phone: String,
}

impl Address {
    pub fn full_name(&self) -> String {
        format!("{} {}", self.first_name.trim(), self.last_name.trim())
            .trim()
            .to_owned()
    }

    pub fn is_empty(&self) -> bool {
        self.first_name.is_empty()
            && self.last_name.is_empty()
            && self.address_1.is_empty()
            && self.city.is_empty()
            && self.email.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CustomerAddresses {
    pub billing: Address,
    pub shipping: Address,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CartItem {
    /// Stable cart item key (`"{product_id}:{variation_id}"`).
    pub key: String,
    pub product_id: i64,
    pub variation_id: i64,
    pub quantity: i32,
}

impl CartItem {
    pub fn make_key(product_id: i64, variation_id: i64) -> String {
        format!("{product_id}:{variation_id}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CartSession {
    pub session_key: String,
    pub user_id: u64,
    pub items: Vec<CartItem>,
    pub customer: CustomerAddresses,
    pub applied_coupons: Vec<String>,
    pub chosen_shipping_method: String,
    pub expires_at: i64,
    pub updated_at: String,
}

impl CartSession {
    /// Construct an empty in-memory cart session for `session_key` without reading or
    /// writing `wp_wc_sessions`.
    pub fn new(session_key: impl Into<String>) -> Self {
        Self {
            session_key: session_key.into(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputedCartLine {
    pub key: String,
    pub product_id: i64,
    pub variation_id: i64,
    pub name: String,
    pub variation_label: String,
    pub slug: String,
    pub sku: String,
    pub image_url: String,
    pub quantity: i32,
    pub unit_price_cents: i64,
    pub line_subtotal_cents: i64,
    pub virtual_product: bool,
    pub tax_status: String,
    pub tax_class: String,
    pub shipping_class: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppliedCouponLine {
    pub code: String,
    pub discount_cents: i64,
    pub free_shipping: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CartTotals {
    pub currency: String,
    pub item_count: i32,
    pub lines: Vec<ComputedCartLine>,
    pub subtotal_cents: i64,
    pub coupons: Vec<AppliedCouponLine>,
    pub discount_total_cents: i64,
    pub needs_shipping: bool,
    pub shipping_rates: Vec<ShippingRateOption>,
    pub chosen_shipping: Option<ShippingRateOption>,
    pub shipping_total_cents: i64,
    pub prices_include_tax: bool,
    pub tax_lines: Vec<TaxLineBreakdown>,
    pub tax_total_cents: i64,
    pub total_cents: i64,
    pub cross_sell_ids: Vec<i64>,
}

/// Build the `Set-Cookie` header for a cart session key.
pub fn session_cookie_header(session_key: &str, secure: bool) -> String {
    let sec = if secure { "; Secure" } else { "" };
    format!(
        "{SESSION_COOKIE_NAME}={session_key}; Path=/; Max-Age={SESSION_TTL_SECS}; HttpOnly; SameSite=Lax{sec}"
    )
}

#[derive(Default)]
struct SessionSigningKeyState {
    secret: OnceLock<String>,
}

fn session_signing_secret<C: PluginHost>(cx: &mut C) -> String {
    let state = cx
        .host_shared_state()
        .get_or_init(SessionSigningKeyState::default);
    if let Some(existing) = state.secret.get() {
        return existing.clone();
    }
    let auth = cx
        .host_constant("AUTH_KEY")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| cx.host_salt("auth"));
    let nonce = cx
        .host_constant("NONCE_KEY")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| cx.host_salt("nonce"));
    let derived = if !auth.trim().is_empty() || !nonce.trim().is_empty() {
        let site = cx.host_site_url();
        sha256_hex(format!("wprs-commerce-session-v1:{auth}:{nonce}:{site}").as_bytes())
    } else {
        random_hex(32)
    };
    state.secret.get_or_init(|| derived).clone()
}

/// Generate a cryptographically signed cart session key (`wcs_<32 hex>_<32 hex mac>`).
pub fn generate_signed_session_key<C: PluginHost>(cx: &mut C) -> String {
    let raw = random_hex(16);
    let secret = session_signing_secret(cx);
    let mac = hmac_sha256_hex(&secret, raw.as_bytes());
    format!("wcs_{raw}_{}", &mac[..32])
}

/// Verify that a caller-supplied cart session key carries a valid server HMAC-SHA256 tag.
pub fn verify_signed_session_key<C: PluginHost>(cx: &mut C, token: &str) -> bool {
    let Some(rest) = token.strip_prefix("wcs_") else {
        return false;
    };
    let Some((raw, sig)) = rest.split_once('_') else {
        return false;
    };
    if raw.len() != 32
        || sig.len() != 32
        || !raw.bytes().all(|b| b.is_ascii_hexdigit())
        || !sig.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return false;
    }
    let secret = session_signing_secret(cx);
    let expected = hmac_sha256_hex(&secret, raw.as_bytes());
    constant_time_eq(sig.as_bytes(), &expected.as_bytes()[..32])
}

/// Determine or mint a server-signed session key from request cookies/headers.
/// Rejects arbitrary/unsigned caller-supplied keys to prevent session fixation.
/// Returns `(session_key, is_newly_created)`.
pub fn resolve_session_key<C: PluginHost>(
    cx: &mut C,
    cookies: &[(String, String)],
    cart_token_header: Option<&str>,
) -> (String, bool) {
    if let Some(tok) = cart_token_header
        && verify_signed_session_key(cx, tok)
    {
        return (tok.to_owned(), false);
    }
    if let Some((_, val)) = cookies.iter().find(|(k, _)| k == SESSION_COOKIE_NAME)
        && verify_signed_session_key(cx, val)
    {
        return (val.clone(), false);
    }
    (generate_signed_session_key(cx), true)
}

/// Load a session from cache/DB, or construct an empty session directly without touching the DB
/// when `minted` is true (a freshly generated 128-bit session key cannot exist in DB).
pub(crate) fn load_session_or_new<C: PluginHost>(
    cx: &mut C,
    session_key: &str,
    minted: bool,
) -> Result<CartSession, String> {
    if minted {
        let now = cx.host_unix_time();
        return Ok(CartSession {
            session_key: session_key.to_owned(),
            user_id: cx.host_current_user_id(),
            expires_at: now + SESSION_TTL_SECS,
            updated_at: now_utc_str(cx),
            ..Default::default()
        });
    }
    load_session(cx, session_key)
}

pub fn load_session<C: PluginHost>(cx: &mut C, session_key: &str) -> Result<CartSession, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let now = cx.host_unix_time();
    let current_uid = cx.host_current_user_id();

    let cache = cx
        .host_shared_state()
        .get_or_init(CartSessionCache::default);
    if let Ok(guard) = cache.entries.read()
        && let Some(entry) = guard.get(session_key)
        && entry.prefix == p
        && (entry.session.expires_at == 0 || entry.session.expires_at >= now)
    {
        if entry.session.user_id > 0 && entry.session.user_id != current_uid {
            drop(guard);
            return Ok(CartSession {
                session_key: generate_signed_session_key(cx),
                user_id: current_uid,
                expires_at: now + SESSION_TTL_SECS,
                updated_at: now_utc_str(cx),
                ..Default::default()
            });
        }
        return Ok(entry.session.clone());
    }

    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_sessions WHERE session_key = {} LIMIT 1",
        sql_str(cx, session_key)
    ))?;
    if let Some(r) = rows.first() {
        let expires = row_i64(r, "expires_at").unwrap_or(0);
        if expires == 0 || expires >= now {
            let session_uid = row_i64(r, "user_id").unwrap_or(0) as u64;
            let session = CartSession {
                session_key: row_str(r, "session_key"),
                user_id: session_uid,
                items: serde_json::from_str(&row_str(r, "cart_json")).unwrap_or_default(),
                customer: serde_json::from_str(&row_str(r, "customer_json")).unwrap_or_default(),
                applied_coupons: serde_json::from_str(&row_str(r, "applied_coupons_json"))
                    .unwrap_or_default(),
                chosen_shipping_method: row_str(r, "chosen_shipping_method"),
                expires_at: expires,
                updated_at: row_str(r, "updated_at"),
            };
            cache.put(&p, session.clone(), now);
            if session_uid > 0 && session_uid != current_uid {
                return Ok(CartSession {
                    session_key: generate_signed_session_key(cx),
                    user_id: current_uid,
                    expires_at: now + SESSION_TTL_SECS,
                    updated_at: now_utc_str(cx),
                    ..Default::default()
                });
            }
            return Ok(session);
        }
    }
    if let Ok(mut guard) = cache.entries.write() {
        guard.remove(session_key);
    }
    Ok(CartSession {
        session_key: session_key.to_owned(),
        user_id: current_uid,
        expires_at: now + SESSION_TTL_SECS,
        updated_at: now_utc_str(cx),
        ..Default::default()
    })
}

pub fn save_session<C: PluginHost>(cx: &mut C, session: &mut CartSession) -> Result<(), String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let now = cx.host_unix_time();
    let current_uid = cx.host_current_user_id();
    if session.user_id > 0 && session.user_id != current_uid {
        return Err("Session belongs to another user".into());
    }
    if session.user_id == 0 && current_uid > 0 {
        // Rotate/re-key anonymous session when associating it with a logged-in user.
        let old_key = session.session_key.clone();
        let _ = cx.host_db_execute(&format!(
            "DELETE FROM {p}wc_sessions WHERE session_key = {}",
            sql_str(cx, &old_key)
        ));
        let cache = cx
            .host_shared_state()
            .get_or_init(CartSessionCache::default);
        if let Ok(mut guard) = cache.entries.write() {
            guard.remove(&old_key);
        }
        session.session_key = generate_signed_session_key(cx);
        session.user_id = current_uid;
    }
    session.expires_at = now + SESSION_TTL_SECS;
    session.updated_at = now_utc_str(cx);
    let cart_json = serde_json::to_string(&session.items).unwrap_or_else(|_| "[]".into());
    let cust_json = serde_json::to_string(&session.customer).unwrap_or_else(|_| "{}".into());
    let coup_json = serde_json::to_string(&session.applied_coupons).unwrap_or_else(|_| "[]".into());

    let key_sql = sql_str(cx, &session.session_key);
    let cj = sql_str(cx, &cart_json);
    let cu = sql_str(cx, &cust_json);
    let co = sql_str(cx, &coup_json);
    let sm = sql_str(cx, &session.chosen_shipping_method);
    let upd = sql_str(cx, &session.updated_at);
    let uid = session.user_id;
    let exp = session.expires_at;

    let upsert_sql = if cx.host_db_driver() == "mysql" {
        format!(
            "INSERT INTO {p}wc_sessions (
                session_key, user_id, cart_json, customer_json, applied_coupons_json,
                chosen_shipping_method, expires_at, updated_at
             ) VALUES ({key_sql}, {uid}, {cj}, {cu}, {co}, {sm}, {exp}, {upd})
             ON DUPLICATE KEY UPDATE
                user_id = VALUES(user_id), cart_json = VALUES(cart_json),
                customer_json = VALUES(customer_json), applied_coupons_json = VALUES(applied_coupons_json),
                chosen_shipping_method = VALUES(chosen_shipping_method),
                expires_at = VALUES(expires_at), updated_at = VALUES(updated_at)"
        )
    } else {
        format!(
            "INSERT INTO {p}wc_sessions (
                session_key, user_id, cart_json, customer_json, applied_coupons_json,
                chosen_shipping_method, expires_at, updated_at
             ) VALUES ({key_sql}, {uid}, {cj}, {cu}, {co}, {sm}, {exp}, {upd})
             ON CONFLICT(session_key) DO UPDATE SET
                user_id = excluded.user_id, cart_json = excluded.cart_json,
                customer_json = excluded.customer_json, applied_coupons_json = excluded.applied_coupons_json,
                chosen_shipping_method = excluded.chosen_shipping_method,
                expires_at = excluded.expires_at, updated_at = excluded.updated_at"
        )
    };
    cx.host_db_execute(&upsert_sql)?;

    let cache = cx
        .host_shared_state()
        .get_or_init(CartSessionCache::default);
    cache.put(&p, session.clone(), now);

    // Throttled expired session cleanup: run at most once every 5 minutes.
    let last_gc = cache.last_gc_unix.load(Ordering::Relaxed);
    if last_gc == 0 {
        let _ = cache
            .last_gc_unix
            .compare_exchange(0, now, Ordering::AcqRel, Ordering::Relaxed);
    } else if now.saturating_sub(last_gc) >= SESSION_GC_INTERVAL_SECS
        && cache
            .last_gc_unix
            .compare_exchange(last_gc, now, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
    {
        let _ = cx.host_db_execute(&format!(
            "DELETE FROM {p}wc_sessions WHERE expires_at > 0 AND expires_at < {now}"
        ));
        if let Ok(mut guard) = cache.entries.write() {
            guard.retain(|_, e| e.session.expires_at == 0 || e.session.expires_at >= now);
        }
    }

    Ok(())
}

pub fn clear_cart<C: PluginHost>(cx: &mut C, session: &mut CartSession) -> Result<(), String> {
    session.items.clear();
    session.applied_coupons.clear();
    session.chosen_shipping_method.clear();
    save_session(cx, session)
}

pub(crate) fn add_to_cart_returning<C: PluginHost>(
    cx: &mut C,
    session: &mut CartSession,
    product_id: i64,
    variation_id: i64,
    quantity: i32,
) -> Result<(Product, Option<ProductVariation>), String> {
    if quantity <= 0 {
        return Err("Quantity must be at least 1".into());
    }
    let key = CartItem::make_key(product_id, variation_id);
    let existing_qty = session
        .items
        .iter()
        .find(|i| i.key == key)
        .map_or(0, |i| i.quantity);
    let next_qty = existing_qty.saturating_add(quantity);
    let loaded = check_stock_available_returning(cx, product_id, variation_id, next_qty)?;

    if let Some(item) = session.items.iter_mut().find(|i| i.key == key) {
        item.quantity = next_qty;
    } else {
        session.items.push(CartItem {
            key,
            product_id,
            variation_id,
            quantity: next_qty,
        });
    }
    save_session(cx, session)?;
    Ok(loaded)
}

pub fn add_to_cart<C: PluginHost>(
    cx: &mut C,
    session: &mut CartSession,
    product_id: i64,
    variation_id: i64,
    quantity: i32,
) -> Result<(), String> {
    add_to_cart_returning(cx, session, product_id, variation_id, quantity).map(|_| ())
}

pub(crate) fn update_cart_item_returning<C: PluginHost>(
    cx: &mut C,
    session: &mut CartSession,
    key: &str,
    quantity: i32,
) -> Result<Option<(Product, Option<ProductVariation>)>, String> {
    if quantity <= 0 {
        session.items.retain(|i| i.key != key);
        save_session(cx, session)?;
        return Ok(None);
    }
    let Some(item) = session.items.iter().find(|i| i.key == key).cloned() else {
        return Err("Cart item not found".into());
    };
    let loaded = check_stock_available_returning(cx, item.product_id, item.variation_id, quantity)?;
    if let Some(slot) = session.items.iter_mut().find(|i| i.key == key) {
        slot.quantity = quantity;
    }
    save_session(cx, session)?;
    Ok(Some(loaded))
}

pub fn update_cart_item<C: PluginHost>(
    cx: &mut C,
    session: &mut CartSession,
    key: &str,
    quantity: i32,
) -> Result<(), String> {
    update_cart_item_returning(cx, session, key, quantity).map(|_| ())
}

pub fn remove_cart_item<C: PluginHost>(
    cx: &mut C,
    session: &mut CartSession,
    key: &str,
) -> Result<(), String> {
    session.items.retain(|i| i.key != key);
    save_session(cx, session)
}

pub(crate) fn apply_coupon_to_cart_with_settings<C: PluginHost>(
    cx: &mut C,
    session: &mut CartSession,
    raw_code: &str,
    settings: &CommerceSettings,
) -> Result<(), String> {
    if !settings.enable_coupons {
        return Err("Coupons are disabled on this store".into());
    }
    let code = normalize_code(raw_code);
    let coupon = get_coupon_by_code(cx, &code)?
        .ok_or_else(|| format!("Coupon '{}' does not exist", code))?;
    let bundle = compute_cart_totals_with_context_opts(
        cx,
        session,
        settings,
        true,
        false,
        HashMap::new(),
        HashMap::new(),
    )?;
    let totals = &bundle.totals;
    let mut coupon_lines = Vec::with_capacity(totals.lines.len());
    let now = now_utc_str(cx);
    for l in &totals.lines {
        let prod = bundle.products.get(&l.product_id);
        coupon_lines.push(crate::coupons::CouponLineItem {
            product_id: l.product_id,
            category_ids: prod.map(|p| p.category_ids.clone()).unwrap_or_default(),
            on_sale: prod.is_some_and(|p| p.is_on_sale_at(&now)),
            line_subtotal_cents: l.line_subtotal_cents,
            quantity: l.quantity,
        });
    }
    let discountable: Vec<DiscountableLine> = totals
        .lines
        .iter()
        .map(|l| DiscountableLine {
            product_id: l.product_id,
            quantity: l.quantity,
            line_subtotal_cents: l.line_subtotal_cents,
        })
        .collect();
    let mut existing_applied_coupons = Vec::new();
    for applied_code in &session.applied_coupons {
        if let Some(existing_c) = get_coupon_by_code(cx, applied_code)? {
            existing_applied_coupons.push(existing_c);
        }
    }
    crate::coupons::check_individual_use_conflict(&coupon, &existing_applied_coupons)?;
    validate_coupon(
        &coupon,
        totals.subtotal_cents,
        &discountable,
        &session.applied_coupons,
        &now,
    )?;
    let _ = crate::coupons::validate_coupon_detailed(
        cx,
        &coupon,
        &session.customer.billing.email,
        &coupon_lines,
        totals.subtotal_cents,
        &now,
    )?;
    if !session
        .applied_coupons
        .iter()
        .any(|c| c.eq_ignore_ascii_case(&code))
    {
        session.applied_coupons.push(code);
    }
    save_session(cx, session)
}

pub fn apply_coupon_to_cart<C: PluginHost>(
    cx: &mut C,
    session: &mut CartSession,
    raw_code: &str,
) -> Result<(), String> {
    let settings = load_settings_arc(cx);
    apply_coupon_to_cart_with_settings(cx, session, raw_code, &settings)
}

pub fn remove_coupon_from_cart<C: PluginHost>(
    cx: &mut C,
    session: &mut CartSession,
    raw_code: &str,
) -> Result<(), String> {
    let code = normalize_code(raw_code);
    session
        .applied_coupons
        .retain(|c| !c.eq_ignore_ascii_case(&code));
    save_session(cx, session)
}

/// Compute complete line items, coupons, shipping, taxes, cross-sells, and grand total.
pub fn compute_cart_totals<C: PluginHost>(
    cx: &mut C,
    session: &CartSession,
    settings: &CommerceSettings,
) -> Result<CartTotals, String> {
    compute_cart_totals_with_context_opts(
        cx,
        session,
        settings,
        false,
        true,
        HashMap::new(),
        HashMap::new(),
    )
    .map(|b| b.totals)
}

/// Compute cart totals while returning the batch-fetched products, variations, and coupon types
/// so callers (such as Store API serializers) can avoid re-querying per item.
/// Skips fetching `cross_sell` relations because Store API & order placement do not consume them.
pub fn compute_cart_totals_with_context<C: PluginHost>(
    cx: &mut C,
    session: &CartSession,
    settings: &CommerceSettings,
) -> Result<ComputedCartBundle, String> {
    compute_cart_totals_with_context_opts(
        cx,
        session,
        settings,
        false,
        false,
        HashMap::new(),
        HashMap::new(),
    )
}

/// Compute cart totals reusing any already-loaded products/variations from a preceding mutation.
pub(crate) fn compute_cart_totals_with_prefetched<C: PluginHost>(
    cx: &mut C,
    session: &CartSession,
    settings: &CommerceSettings,
    prefetched_products: HashMap<i64, Product>,
    prefetched_variations: HashMap<i64, ProductVariation>,
) -> Result<ComputedCartBundle, String> {
    compute_cart_totals_with_context_opts(
        cx,
        session,
        settings,
        false,
        false,
        prefetched_products,
        prefetched_variations,
    )
}

#[allow(clippy::too_many_arguments)]
fn compute_cart_totals_with_context_opts<C: PluginHost>(
    cx: &mut C,
    session: &CartSession,
    settings: &CommerceSettings,
    force_categories: bool,
    include_cross_sells: bool,
    mut products: HashMap<i64, Product>,
    mut variations: HashMap<i64, ProductVariation>,
) -> Result<ComputedCartBundle, String> {
    if session.items.is_empty() && session.applied_coupons.is_empty() {
        return Ok(ComputedCartBundle {
            totals: CartTotals {
                currency: settings.currency.clone(),
                prices_include_tax: settings.prices_include_tax,
                ..Default::default()
            },
            products,
            variations,
            coupon_types: HashMap::new(),
        });
    }

    let now = now_utc_str(cx);
    let need_categories =
        force_categories || (settings.enable_coupons && !session.applied_coupons.is_empty());

    // Batch-fetch all referenced products and variations in at most 2 queries instead of 2*N+M.
    let mut missing_pids: Vec<i64> = Vec::with_capacity(session.items.len());
    let mut missing_vids: Vec<i64> = Vec::new();
    for ci in &session.items {
        if ci.product_id > 0
            && !products.contains_key(&ci.product_id)
            && !missing_pids.contains(&ci.product_id)
        {
            missing_pids.push(ci.product_id);
        }
        if ci.variation_id > 0
            && !variations.contains_key(&ci.variation_id)
            && !missing_vids.contains(&ci.variation_id)
        {
            missing_vids.push(ci.variation_id);
        }
    }

    if need_categories && !products.is_empty() {
        let mut prefetched_list: Vec<Product> = products.into_values().collect();
        attach_category_ids(cx, &mut prefetched_list)?;
        products = prefetched_list.into_iter().map(|p| (p.id, p)).collect();
    }
    if !missing_pids.is_empty() {
        let fetched = get_products_by_ids_with_categories(cx, &missing_pids, need_categories)?;
        products.extend(fetched);
    }
    if !missing_vids.is_empty() {
        let fetched = get_variations_by_ids(cx, &missing_vids)?;
        variations.extend(fetched);
    }

    let mut lines = Vec::with_capacity(session.items.len());
    let mut coupon_lines = Vec::with_capacity(session.items.len());
    let mut item_count = 0i32;
    let mut subtotal_cents = 0i64;
    let mut needs_shipping = false;

    for ci in &session.items {
        let Some(prod) = products.get(&ci.product_id) else {
            continue;
        };
        if prod.status != "publish" {
            continue;
        }
        let mut on_sale = prod.is_on_sale_at(&now);
        let (unit_price, sku, var_label, image_url) = if ci.variation_id > 0 {
            if let Some(var) = variations.get(&ci.variation_id) {
                let sku = if var.sku.is_empty() {
                    prod.sku.clone()
                } else {
                    var.sku.clone()
                };
                let img = if var.image_url.is_empty() {
                    prod.image_url.clone()
                } else {
                    var.image_url.clone()
                };
                on_sale = var
                    .sale_price_cents
                    .is_some_and(|s| s >= 0 && s < var.regular_price_cents);
                (var.active_price_cents(), sku, var.label(), img)
            } else {
                continue;
            }
        } else {
            (
                prod.active_price_cents_at(&now),
                prod.sku.clone(),
                String::new(),
                prod.image_url.clone(),
            )
        };

        let unit_price = crate::hooks::filter_product_price_cents(cx, unit_price, prod.id);
        let line_subtotal = unit_price.saturating_mul(i64::from(ci.quantity));
        subtotal_cents += line_subtotal;
        item_count += ci.quantity;
        if !prod.virtual_product {
            needs_shipping = true;
        }
        if need_categories {
            coupon_lines.push(crate::coupons::CouponLineItem {
                product_id: prod.id,
                category_ids: prod.category_ids.clone(),
                on_sale,
                line_subtotal_cents: line_subtotal,
                quantity: ci.quantity,
            });
        }
        lines.push(ComputedCartLine {
            key: ci.key.clone(),
            product_id: prod.id,
            variation_id: ci.variation_id,
            name: prod.name.clone(),
            variation_label: var_label,
            slug: prod.slug.clone(),
            sku,
            image_url,
            quantity: ci.quantity,
            unit_price_cents: unit_price,
            line_subtotal_cents: line_subtotal,
            virtual_product: prod.virtual_product,
            tax_status: prod.tax_status.clone(),
            tax_class: prod.tax_class.clone(),
            shipping_class: prod.shipping_class.clone(),
        });
    }

    // Coupons (with advanced restrictions: email wildcards, per-user limits, sale exclusions, product/category allow/deny)
    let mut applied_coupons = Vec::new();
    let mut coupon_types = HashMap::new();
    let mut discount_total_cents = 0i64;
    let mut coupon_free_shipping = false;
    if settings.enable_coupons && !session.applied_coupons.is_empty() {
        let mut individual_use_applied = false;
        for code in &session.applied_coupons {
            if individual_use_applied {
                break;
            }
            if let Some(c) = get_coupon_by_code(cx, code)?
                && (!c.individual_use || applied_coupons.is_empty())
                && let Ok(d) = crate::coupons::validate_coupon_detailed(
                    cx,
                    &c,
                    &session.customer.billing.email,
                    &coupon_lines,
                    subtotal_cents,
                    &now,
                )
            {
                let capped = d.min(subtotal_cents.saturating_sub(discount_total_cents));
                discount_total_cents += capped;
                if c.free_shipping {
                    coupon_free_shipping = true;
                }
                if c.individual_use {
                    individual_use_applied = true;
                }
                coupon_types.insert(
                    c.code.to_ascii_uppercase(),
                    c.discount_type.as_str().to_owned(),
                );
                applied_coupons.push(AppliedCouponLine {
                    code: c.code,
                    discount_cents: capped,
                    free_shipping: c.free_shipping,
                });
            }
        }
    }

    let discounted_subtotal = (subtotal_cents - discount_total_cents).max(0);

    // Shipping destination address (shipping if provided, else billing, else store)
    let dest = if !session.customer.shipping.country.trim().is_empty() {
        &session.customer.shipping
    } else {
        &session.customer.billing
    };
    let dest_country = if dest.country.trim().is_empty() {
        settings.store_country.as_str()
    } else {
        dest.country.as_str()
    };
    let dest_state = if dest.state.trim().is_empty() && dest.country.trim().is_empty() {
        settings.store_state.as_str()
    } else {
        dest.state.as_str()
    };
    let dest_postcode = dest.postcode.as_str();

    // Shipping (evaluating WooCommerce flat_rate formulas and per-shipping-class costs)
    let mut shipping_rates = if settings.shipping_enabled && needs_shipping && !lines.is_empty() {
        let mut class_buckets: HashMap<String, (i32, i64)> = HashMap::new();
        let mut shippable_qty = 0i32;
        for line in &lines {
            if !line.virtual_product {
                shippable_qty = shippable_qty.saturating_add(line.quantity);
                let sc = line.shipping_class.trim().to_ascii_lowercase();
                let key = if sc.is_empty() {
                    "no_class".to_owned()
                } else {
                    sc
                };
                let entry = class_buckets.entry(key).or_insert((0, 0));
                entry.0 = entry.0.saturating_add(line.quantity);
                entry.1 = entry.1.saturating_add(line.line_subtotal_cents);
            }
        }
        resolve_shipping_options_with_classes(
            cx,
            dest_country,
            dest_state,
            dest_postcode,
            discounted_subtotal,
            shippable_qty,
            &class_buckets,
            settings,
        )?
    } else {
        Vec::new()
    };
    if settings.shipping_enabled
        && needs_shipping
        && !lines.is_empty()
        && cx.hooks().observes_filter("wprs_commerce_shipping_rates")
    {
        let ship_ctx = serde_json::json!({
            "destination": {
                "country": dest_country,
                "state": dest_state,
                "postcode": dest_postcode,
            },
            "subtotal_cents": discounted_subtotal,
            "item_count": item_count,
        })
        .to_string();
        let ext_rates = wprs_sdk::hooks::apply_filters_dynamic(
            cx,
            "wprs_commerce_shipping_rates",
            wprs_php::Value::String(b"[]".to_vec()),
            &[wprs_php::Value::String(ship_ctx.into_bytes())],
        );
        if let wprs_php::Value::String(bytes) = ext_rates
            && let Ok(arr) = serde_json::from_slice::<Vec<serde_json::Value>>(&bytes)
        {
            for item in arr {
                let id = item
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .trim();
                let label = item
                    .get("label")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .trim();
                if id.is_empty() || label.is_empty() {
                    continue;
                }
                let cost_cents = item
                    .get("cost_cents")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
                    .max(0);
                let taxable = item
                    .get("taxable")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                if !shipping_rates.iter().any(|r| r.id == id) {
                    shipping_rates.push(ShippingRateOption {
                        id: id.to_owned(),
                        method_id: 0,
                        method_type: "external".into(),
                        label: label.to_owned(),
                        cost_cents,
                        taxable,
                    });
                }
            }
        }
    }
    if coupon_free_shipping
        && settings.shipping_enabled
        && needs_shipping
        && !lines.is_empty()
        && !shipping_rates
            .iter()
            .any(|r| r.method_type == "free_shipping")
    {
        shipping_rates.insert(
            0,
            ShippingRateOption {
                id: "free_shipping:coupon".into(),
                method_id: 0,
                method_type: "free_shipping".into(),
                label: "Free Shipping (Coupon)".into(),
                cost_cents: 0,
                taxable: false,
            },
        );
    }
    let chosen_shipping = if !session.chosen_shipping_method.is_empty() {
        shipping_rates
            .iter()
            .find(|r| r.id == session.chosen_shipping_method)
            .cloned()
            .or_else(|| shipping_rates.first().cloned())
    } else {
        shipping_rates.first().cloned()
    };
    let shipping_total_cents = chosen_shipping.as_ref().map_or(0, |r| r.cost_cents);

    // Taxes (honoring tax_based_on, per-line tax classes, shipping_tax_class, and prices_include_tax)
    let (tax_total_cents, tax_lines) = if settings.taxes_enabled && !lines.is_empty() {
        let mut class_gross: Vec<(String, i64)> = Vec::new();
        let mut item_tax_classes: Vec<String> = Vec::new();
        for line in &lines {
            if line.tax_status != "taxable" {
                continue;
            }
            let tc = line.tax_class.trim().to_ascii_lowercase();
            item_tax_classes.push(tc.clone());
            if let Some((_, existing)) = class_gross.iter_mut().find(|(c, _)| *c == tc) {
                *existing = existing.saturating_add(line.line_subtotal_cents);
            } else {
                class_gross.push((tc, line.line_subtotal_cents));
            }
        }
        let taxable_shipping = if chosen_shipping.as_ref().is_some_and(|r| r.taxable) {
            shipping_total_cents
        } else {
            0
        };
        if class_gross.is_empty() && taxable_shipping == 0 {
            (0, Vec::new())
        } else {
            let (tax_country, tax_state, tax_postcode, tax_city) = resolve_tax_address(
                &session.customer.shipping,
                &session.customer.billing,
                settings,
            );
            let all_rates = list_tax_rates(cx)?;
            let class_subtotals: Vec<(String, i64)> = class_gross
                .into_iter()
                .map(|(tc, gross)| {
                    let after_discount = if subtotal_cents > 0 {
                        let ratio_disc = (i128::from(discount_total_cents) * i128::from(gross))
                            / i128::from(subtotal_cents);
                        (gross - ratio_disc as i64).max(0)
                    } else {
                        0
                    };
                    (tc, after_discount)
                })
                .collect();
            let shipping_tax_class = resolve_shipping_tax_class(settings, &item_tax_classes);
            calculate_multi_class_taxes_with_shipping_class(
                &all_rates,
                &tax_country,
                &tax_state,
                &tax_postcode,
                &tax_city,
                &class_subtotals,
                taxable_shipping,
                &shipping_tax_class,
                settings.prices_include_tax,
            )
        }
    } else {
        (0, Vec::new())
    };

    // Deduped cross-sell product IDs for items currently in cart (lazy — skipped by Store API
    // and checkout paths that do not render cross-sells).
    let mut cross_sell_ids: Vec<i64> = Vec::new();
    if include_cross_sells && !lines.is_empty() {
        let mut in_cart_ids: Vec<i64> = Vec::with_capacity(lines.len());
        for line in &lines {
            if !in_cart_ids.contains(&line.product_id) {
                in_cart_ids.push(line.product_id);
            }
        }
        let rel_map = get_relations_for_products(cx, &in_cart_ids, "cross_sell")?;
        for &pid in &in_cart_ids {
            if let Some(rel_ids) = rel_map.get(&pid) {
                for &rel_id in rel_ids {
                    if !in_cart_ids.contains(&rel_id) && !cross_sell_ids.contains(&rel_id) {
                        cross_sell_ids.push(rel_id);
                    }
                }
            }
        }
    }

    // Dynamic cart fees / voucher adjustments (`woocommerce_cart_calculate_fees`)
    let fees_total_cents: i64 = if cx
        .hooks()
        .observes_filter("woocommerce_cart_calculate_fees")
    {
        let ext_fees_reg = cx
            .host_shared_state()
            .get_or_init(wprs_sdk::ExternalCartFeesRegistry::default);
        ext_fees_reg.clear_current();
        wprs_sdk::hooks::do_action_dynamic(
            cx,
            "woocommerce_cart_calculate_fees",
            &[
                wprs_php::Value::String(session.session_key.as_bytes().to_vec()),
                wprs_php::Value::Int(discounted_subtotal),
                wprs_php::Value::Int(i64::from(item_count)),
            ],
        );
        ext_fees_reg
            .drain_current()
            .into_iter()
            .fold(0i64, |acc, f| acc.saturating_add(f.amount_cents))
    } else {
        0
    };

    // Optional external tax providers (`wprs_commerce_tax_lines`)
    let mut tax_total_cents = tax_total_cents;
    let mut tax_lines = tax_lines;
    if settings.taxes_enabled
        && !lines.is_empty()
        && cx.hooks().observes_filter("wprs_commerce_tax_lines")
    {
        let tax_ctx = serde_json::json!({
            "subtotal_cents": discounted_subtotal,
            "shipping_cents": shipping_total_cents,
            "fees_cents": fees_total_cents,
            "country": dest_country,
            "state": dest_state,
            "postcode": dest_postcode,
        })
        .to_string();
        let ext_tax = wprs_sdk::hooks::apply_filters_dynamic(
            cx,
            "wprs_commerce_tax_lines",
            wprs_php::Value::String(b"[]".to_vec()),
            &[wprs_php::Value::String(tax_ctx.into_bytes())],
        );
        if let wprs_php::Value::String(bytes) = ext_tax
            && let Ok(arr) = serde_json::from_slice::<Vec<serde_json::Value>>(&bytes)
        {
            for item in arr {
                let label = item
                    .get("label")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .trim();
                let amount_cents = item
                    .get("amount_cents")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0);
                if label.is_empty() || amount_cents == 0 {
                    continue;
                }
                let rate_bps = item
                    .get("rate_bps")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or_else(|| {
                        item.get("rate_percent")
                            .and_then(serde_json::Value::as_f64)
                            .map(|p| (p * 100.0).round() as i64)
                            .unwrap_or(0)
                    });
                tax_total_cents = tax_total_cents.saturating_add(amount_cents);
                tax_lines.push(TaxLineBreakdown {
                    rate_id: 0,
                    name: label.to_owned(),
                    rate_bps,
                    amount_cents,
                });
            }
        }
    }

    let raw_total_cents = if settings.prices_include_tax {
        discounted_subtotal + shipping_total_cents + fees_total_cents
    } else {
        discounted_subtotal + shipping_total_cents + fees_total_cents + tax_total_cents
    }
    .max(0);
    let total_cents =
        crate::hooks::filter_cart_total_cents(cx, raw_total_cents, &session.session_key);

    Ok(ComputedCartBundle {
        totals: CartTotals {
            currency: settings.currency.clone(),
            item_count,
            lines,
            subtotal_cents,
            coupons: applied_coupons,
            discount_total_cents,
            needs_shipping,
            shipping_rates,
            chosen_shipping,
            shipping_total_cents,
            prices_include_tax: settings.prices_include_tax,
            tax_lines,
            tax_total_cents,
            total_cents,
            cross_sell_ids,
        },
        products,
        variations,
        coupon_types,
    })
}
