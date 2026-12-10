//! Modern WooCommerce 9.x extensibility layer:
//! - Standard `woocommerce_*` action & filter hooks via `wprs_sdk::hooks`
//! - In-process Rust extension trait registries (`PaymentGatewayProvider`,
//!   `ShippingProvider`, `TaxProvider`) stored in `SharedStateMap`
//! - Theme template override resolver (`wp-content/themes/<theme>/woocommerce/<path>`)

use crate::orders::Order;
use crate::settings::CommerceSettings;
use crate::tax_shipping::{ShippingRateOption, TaxLineBreakdown};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};
use wprs_php::Value;
use wprs_sdk::PluginHost;
use wprs_sdk::hooks::{
    ActionHook, FilterHook, HookValue, apply_filters, apply_filters_dynamic, do_action,
    do_action_dynamic,
};

// ---------------------------------------------------------------------------
// Standard Modern WooCommerce 9.x Action & Filter Constants
// ---------------------------------------------------------------------------

/// Fired when a new order is persisted (`woocommerce_new_order`).
pub const HOOK_NEW_ORDER: &str = "woocommerce_new_order";
/// Fired after checkout processes an order (`woocommerce_checkout_order_processed`).
pub const HOOK_CHECKOUT_ORDER_PROCESSED: &str = "woocommerce_checkout_order_processed";
/// Fired whenever an order transitions between statuses (`woocommerce_order_status_changed`).
pub const HOOK_ORDER_STATUS_CHANGED: &str = "woocommerce_order_status_changed";
/// Fired when payment is completed for an order (`woocommerce_payment_complete`).
pub const HOOK_PAYMENT_COMPLETE: &str = "woocommerce_payment_complete";
/// Fired after a refund is recorded on an order (`woocommerce_order_refunded`).
pub const HOOK_ORDER_REFUNDED: &str = "woocommerce_order_refunded";
/// Fired after an order note is added (`woocommerce_order_note_added`).
pub const HOOK_ORDER_NOTE_ADDED: &str = "woocommerce_order_note_added";
/// Fired when an existing product is saved (`woocommerce_update_product`).
pub const HOOK_PRODUCT_SAVED: &str = "woocommerce_update_product";
/// Fired when a newly created product is saved (`woocommerce_new_product`).
pub const HOOK_NEW_PRODUCT: &str = "woocommerce_new_product";
/// Fired when the shopping cart contents or coupons change (`woocommerce_cart_updated`).
pub const HOOK_CART_UPDATED: &str = "woocommerce_cart_updated";

/// Filters a product's computed price in minor currency units (`woocommerce_product_get_price`).
pub const FILTER_PRODUCT_PRICE: &str = "woocommerce_product_get_price";
/// Filters the calculated cart total in minor currency units (`woocommerce_calculated_total`).
pub const FILTER_CART_TOTAL: &str = "woocommerce_calculated_total";
/// Filters the list of available payment gateway IDs (`woocommerce_payment_gateways`).
pub const FILTER_PAYMENT_GATEWAYS: &str = "woocommerce_payment_gateways";
/// Filters transactional email subjects (`woocommerce_email_subject`).
pub const FILTER_EMAIL_SUBJECT: &str = "woocommerce_email_subject";
/// Filters transactional email headings (`woocommerce_email_heading`).
pub const FILTER_EMAIL_HEADING: &str = "woocommerce_email_heading";
/// Filters rendered template HTML after theme override resolution (`woocommerce_locate_template_html`).
pub const FILTER_TEMPLATE_HTML: &str = "woocommerce_locate_template_html";

// Typed SDK hook handles matching the constants above.
pub const ACTION_NEW_ORDER: ActionHook = ActionHook::new(HOOK_NEW_ORDER);
pub const ACTION_CHECKOUT_ORDER_PROCESSED: ActionHook =
    ActionHook::new(HOOK_CHECKOUT_ORDER_PROCESSED);
pub const ACTION_ORDER_STATUS_CHANGED: ActionHook = ActionHook::new(HOOK_ORDER_STATUS_CHANGED);
pub const ACTION_PAYMENT_COMPLETE: ActionHook = ActionHook::new(HOOK_PAYMENT_COMPLETE);
pub const ACTION_ORDER_REFUNDED: ActionHook = ActionHook::new(HOOK_ORDER_REFUNDED);
pub const ACTION_ORDER_NOTE_ADDED: ActionHook = ActionHook::new(HOOK_ORDER_NOTE_ADDED);
pub const ACTION_PRODUCT_SAVED: ActionHook = ActionHook::new(HOOK_PRODUCT_SAVED);
pub const ACTION_NEW_PRODUCT: ActionHook = ActionHook::new(HOOK_NEW_PRODUCT);
pub const ACTION_CART_UPDATED: ActionHook = ActionHook::new(HOOK_CART_UPDATED);

pub const FILTER_HOOK_PRODUCT_PRICE: FilterHook<i64> = FilterHook::new(FILTER_PRODUCT_PRICE);
pub const FILTER_HOOK_CART_TOTAL: FilterHook<i64> = FilterHook::new(FILTER_CART_TOTAL);
pub const FILTER_HOOK_PAYMENT_GATEWAYS: FilterHook<Vec<String>> =
    FilterHook::new(FILTER_PAYMENT_GATEWAYS);
pub const FILTER_HOOK_EMAIL_SUBJECT: FilterHook<String> = FilterHook::new(FILTER_EMAIL_SUBJECT);
pub const FILTER_HOOK_EMAIL_HEADING: FilterHook<String> = FilterHook::new(FILTER_EMAIL_HEADING);
pub const FILTER_HOOK_TEMPLATE_HTML: FilterHook<String> = FilterHook::new(FILTER_TEMPLATE_HTML);

// ---------------------------------------------------------------------------
// Typed Hook Dispatchers
// ---------------------------------------------------------------------------

fn value_str(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn sanitize_hook_segment(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

/// Dispatch `woocommerce_new_order` with `[order_id]`.
pub fn fire_new_order<C: PluginHost>(cx: &mut C, order_id: i64) {
    do_action(cx, ACTION_NEW_ORDER, &[Value::Int(order_id)]);
}

/// Dispatch `woocommerce_checkout_order_processed` with `[order_id, payment_method, total_cents]`.
pub fn fire_checkout_order_processed<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    payment_method: &str,
    total_cents: i64,
) {
    do_action(
        cx,
        ACTION_CHECKOUT_ORDER_PROCESSED,
        &[
            Value::Int(order_id),
            value_str(payment_method),
            Value::Int(total_cents),
        ],
    );
}

/// Dispatch `woocommerce_order_status_changed` plus dynamic
/// `woocommerce_order_status_{new_status}` and `woocommerce_order_status_{old}_to_{new}`.
pub fn fire_order_status_changed<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    old_status: &str,
    new_status: &str,
) {
    do_action(
        cx,
        ACTION_ORDER_STATUS_CHANGED,
        &[
            Value::Int(order_id),
            value_str(old_status),
            value_str(new_status),
        ],
    );
    let clean_new = sanitize_hook_segment(new_status);
    if !clean_new.is_empty() {
        let status_hook = format!("woocommerce_order_status_{clean_new}");
        do_action_dynamic(cx, &status_hook, &[Value::Int(order_id)]);
        let clean_old = sanitize_hook_segment(old_status);
        if !clean_old.is_empty() && clean_old != clean_new {
            let transition_hook = format!("woocommerce_order_status_{clean_old}_to_{clean_new}");
            do_action_dynamic(cx, &transition_hook, &[Value::Int(order_id)]);
        }
    }
}

/// Dispatch `woocommerce_payment_complete` with `[order_id, transaction_id]`.
pub fn fire_payment_complete<C: PluginHost>(cx: &mut C, order_id: i64, transaction_id: &str) {
    do_action(
        cx,
        ACTION_PAYMENT_COMPLETE,
        &[Value::Int(order_id), value_str(transaction_id)],
    );
}

/// Dispatch `woocommerce_order_refunded` with `[order_id, refund_id, amount_cents]`.
pub fn fire_order_refunded<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    refund_id: i64,
    amount_cents: i64,
) {
    do_action(
        cx,
        ACTION_ORDER_REFUNDED,
        &[
            Value::Int(order_id),
            Value::Int(refund_id),
            Value::Int(amount_cents),
        ],
    );
}

/// Dispatch `woocommerce_order_note_added` with `[order_id, note_id, is_customer_note]`.
pub fn fire_order_note_added<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
    note_id: i64,
    is_customer_note: bool,
) {
    do_action(
        cx,
        ACTION_ORDER_NOTE_ADDED,
        &[
            Value::Int(order_id),
            Value::Int(note_id),
            Value::Bool(is_customer_note),
        ],
    );
}

/// Dispatch `woocommerce_new_product` (when `is_new`) or `woocommerce_update_product`.
pub fn fire_product_saved<C: PluginHost>(cx: &mut C, product_id: i64, is_new: bool) {
    let hook = if is_new {
        ACTION_NEW_PRODUCT
    } else {
        ACTION_PRODUCT_SAVED
    };
    do_action(cx, hook, &[Value::Int(product_id)]);
}

/// Dispatch `woocommerce_cart_updated` with `[session_key, item_count]`.
pub fn fire_cart_updated<C: PluginHost>(cx: &mut C, session_key: &str, item_count: i32) {
    do_action(
        cx,
        ACTION_CART_UPDATED,
        &[value_str(session_key), Value::Int(i64::from(item_count))],
    );
}

/// Apply `woocommerce_product_get_price` filter to a product price in minor units.
pub fn filter_product_price_cents<C: PluginHost>(
    cx: &mut C,
    price_cents: i64,
    product_id: i64,
) -> i64 {
    apply_filters(
        cx,
        FILTER_HOOK_PRODUCT_PRICE,
        price_cents,
        &[Value::Int(product_id)],
    )
    .max(0)
}

/// Apply `woocommerce_calculated_total` filter to a cart total in minor units.
pub fn filter_cart_total_cents<C: PluginHost>(
    cx: &mut C,
    total_cents: i64,
    session_key: &str,
) -> i64 {
    apply_filters(
        cx,
        FILTER_HOOK_CART_TOTAL,
        total_cents,
        &[value_str(session_key)],
    )
    .max(0)
}

/// Apply `woocommerce_payment_gateways` filter to the list of payment gateway IDs.
pub fn filter_payment_gateways<C: PluginHost>(cx: &mut C, gateway_ids: Vec<String>) -> Vec<String> {
    apply_filters(cx, FILTER_HOOK_PAYMENT_GATEWAYS, gateway_ids, &[])
}

/// Apply `woocommerce_email_subject` (and `woocommerce_email_subject_{email_type}` if non-empty).
pub fn filter_email_subject<C: PluginHost>(
    cx: &mut C,
    email_type: &str,
    subject: String,
    order_id: i64,
) -> String {
    let extra = [value_str(email_type), Value::Int(order_id)];
    let filtered = apply_filters(cx, FILTER_HOOK_EMAIL_SUBJECT, subject, &extra);
    let clean_type = sanitize_hook_segment(email_type);
    if clean_type.is_empty() {
        filtered
    } else {
        let hook_name = format!("woocommerce_email_subject_{clean_type}");
        let out = apply_filters_dynamic(cx, &hook_name, value_str(&filtered), &extra);
        <String as HookValue>::from_value(out)
    }
}

/// Apply `woocommerce_email_heading` (and `woocommerce_email_heading_{email_type}` if non-empty).
pub fn filter_email_heading<C: PluginHost>(
    cx: &mut C,
    email_type: &str,
    heading: String,
    order_id: i64,
) -> String {
    let extra = [value_str(email_type), Value::Int(order_id)];
    let filtered = apply_filters(cx, FILTER_HOOK_EMAIL_HEADING, heading, &extra);
    let clean_type = sanitize_hook_segment(email_type);
    if clean_type.is_empty() {
        filtered
    } else {
        let hook_name = format!("woocommerce_email_heading_{clean_type}");
        let out = apply_filters_dynamic(cx, &hook_name, value_str(&filtered), &extra);
        <String as HookValue>::from_value(out)
    }
}

// ---------------------------------------------------------------------------
// In-Process Rust Extension Trait Registries
// ---------------------------------------------------------------------------

/// Metadata snapshot describing a registered custom payment gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomGatewaySpec {
    pub id: String,
    pub title: String,
    pub description: String,
    pub enabled: bool,
    pub supports: Vec<String>,
}

/// Result returned by [`PaymentGatewayProvider::process_payment`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CustomPaymentResult {
    pub next_status: String,
    pub transaction_id: String,
    pub redirect_url: Option<String>,
    pub note: String,
    pub paid: bool,
}

/// Extension trait for registering custom in-process Rust payment gateways.
pub trait PaymentGatewayProvider: Send + Sync + 'static {
    fn id(&self) -> &str;
    fn title(&self, settings: &CommerceSettings) -> String;
    fn description(&self, settings: &CommerceSettings) -> String;
    fn is_enabled(&self, settings: &CommerceSettings) -> bool;

    fn supports(&self) -> Vec<String> {
        vec!["products".into()]
    }

    fn process_payment(
        &self,
        order: &Order,
        settings: &CommerceSettings,
    ) -> Result<CustomPaymentResult, String>;

    fn process_refund(
        &self,
        _order: &Order,
        _amount_cents: i64,
        _reason: &str,
        _settings: &CommerceSettings,
    ) -> Result<String, String> {
        Err(format!(
            "Payment gateway '{}' does not support automatic refunds",
            self.id()
        ))
    }

    fn spec(&self, settings: &CommerceSettings) -> CustomGatewaySpec {
        CustomGatewaySpec {
            id: self.id().to_owned(),
            title: self.title(settings),
            description: self.description(settings),
            enabled: self.is_enabled(settings),
            supports: self.supports(),
        }
    }
}

/// Input context passed to [`ShippingProvider::calculate_rates`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShippingCalcContext {
    pub country: String,
    pub state: String,
    pub postcode: String,
    pub city: String,
    pub subtotal_cents: i64,
    pub currency: String,
    pub item_count: i32,
    pub total_weight_grams: i32,
    pub shipping_classes: Vec<String>,
}

/// Extension trait for registering custom live-rate or carrier shipping providers.
pub trait ShippingProvider: Send + Sync + 'static {
    fn id(&self) -> &str;
    fn title(&self) -> &str;
    fn calculate_rates(&self, req: &ShippingCalcContext) -> Vec<ShippingRateOption>;
}

/// Input context passed to [`TaxProvider::calculate_tax`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxCalcContext {
    pub country: String,
    pub state: String,
    pub postcode: String,
    pub city: String,
    pub subtotal_cents: i64,
    pub shipping_cents: i64,
    pub currency: String,
    pub prices_include_tax: bool,
    pub tax_class: String,
    pub class_subtotals: Vec<(String, i64)>,
}

/// Extension trait for registering external/custom tax calculation providers.
pub trait TaxProvider: Send + Sync + 'static {
    fn id(&self) -> &str;
    fn calculate_tax(&self, req: &TaxCalcContext) -> Option<Vec<TaxLineBreakdown>>;
}

#[derive(Default)]
struct CommerceExtensionRegistry {
    payment_gateways: RwLock<Vec<Arc<dyn PaymentGatewayProvider>>>,
    shipping_providers: RwLock<Vec<Arc<dyn ShippingProvider>>>,
    tax_providers: RwLock<Vec<Arc<dyn TaxProvider>>>,
}

fn extension_registry<C: PluginHost>(cx: &C) -> Arc<CommerceExtensionRegistry> {
    cx.host_shared_state()
        .get_or_init(CommerceExtensionRegistry::default)
}

/// Register (or replace by ID) a custom payment gateway provider in host shared state.
pub fn register_payment_gateway<C: PluginHost>(cx: &C, provider: Arc<dyn PaymentGatewayProvider>) {
    let reg = extension_registry(cx);
    let mut guard = reg
        .payment_gateways
        .write()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = guard
        .iter_mut()
        .find(|existing| existing.id().eq_ignore_ascii_case(provider.id()))
    {
        *slot = provider;
    } else {
        guard.push(provider);
    }
}

/// List all registered custom payment gateway providers.
pub fn list_custom_payment_gateways<C: PluginHost>(cx: &C) -> Vec<Arc<dyn PaymentGatewayProvider>> {
    let reg = extension_registry(cx);
    let guard = reg
        .payment_gateways
        .read()
        .unwrap_or_else(|e| e.into_inner());
    guard.clone()
}

/// Find a registered custom payment gateway provider by ID (case-insensitive).
pub fn find_custom_payment_gateway<C: PluginHost>(
    cx: &C,
    id: &str,
) -> Option<Arc<dyn PaymentGatewayProvider>> {
    let reg = extension_registry(cx);
    let guard = reg
        .payment_gateways
        .read()
        .unwrap_or_else(|e| e.into_inner());
    guard
        .iter()
        .find(|provider| provider.id().eq_ignore_ascii_case(id))
        .cloned()
}

/// List metadata specs for all registered custom payment gateways.
pub fn list_custom_gateway_specs<C: PluginHost>(
    cx: &C,
    settings: &CommerceSettings,
) -> Vec<CustomGatewaySpec> {
    list_custom_payment_gateways(cx)
        .into_iter()
        .map(|provider| provider.spec(settings))
        .collect()
}

/// Register (or replace by ID) a custom shipping provider in host shared state.
pub fn register_shipping_provider<C: PluginHost>(cx: &C, provider: Arc<dyn ShippingProvider>) {
    let reg = extension_registry(cx);
    let mut guard = reg
        .shipping_providers
        .write()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = guard
        .iter_mut()
        .find(|existing| existing.id().eq_ignore_ascii_case(provider.id()))
    {
        *slot = provider;
    } else {
        guard.push(provider);
    }
}

/// List all registered custom shipping providers.
pub fn list_shipping_providers<C: PluginHost>(cx: &C) -> Vec<Arc<dyn ShippingProvider>> {
    let reg = extension_registry(cx);
    let guard = reg
        .shipping_providers
        .read()
        .unwrap_or_else(|e| e.into_inner());
    guard.clone()
}

/// Register (or replace by ID) a custom tax provider in host shared state.
pub fn register_tax_provider<C: PluginHost>(cx: &C, provider: Arc<dyn TaxProvider>) {
    let reg = extension_registry(cx);
    let mut guard = reg.tax_providers.write().unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = guard
        .iter_mut()
        .find(|existing| existing.id().eq_ignore_ascii_case(provider.id()))
    {
        *slot = provider;
    } else {
        guard.push(provider);
    }
}

/// List all registered custom tax providers.
pub fn list_tax_providers<C: PluginHost>(cx: &C) -> Vec<Arc<dyn TaxProvider>> {
    let reg = extension_registry(cx);
    let guard = reg.tax_providers.read().unwrap_or_else(|e| e.into_inner());
    guard.clone()
}

// ---------------------------------------------------------------------------
// Theme Template Override Resolver
// ---------------------------------------------------------------------------

/// Validate a relative template path, rejecting traversal (`..`), absolute paths,
/// backslashes, null bytes, or empty paths.
fn sanitize_template_rel_path(rel: &str) -> Option<PathBuf> {
    if rel.is_empty()
        || rel.trim().is_empty()
        || rel.contains('\0')
        || rel.contains('\\')
        || rel.contains("..")
        || rel.starts_with('/')
    {
        return None;
    }
    let path = Path::new(rel);
    if path.is_absolute() {
        return None;
    }
    let mut clean = PathBuf::new();
    let mut count = 0usize;
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => {
                clean.push(seg);
                count += 1;
            }
            Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_)
            | Component::CurDir => {
                return None;
            }
        }
    }
    (count > 0).then_some(clean)
}

fn read_safe_theme_option<C: PluginHost>(cx: &mut C, option_name: &str) -> Option<String> {
    let value = wprs_sdk::options::get_option(cx, option_name, None).ok()?;
    let raw = match value {
        Value::String(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        _ => return None,
    };
    let slug = raw.trim();
    if slug.is_empty()
        || slug.contains("..")
        || slug.contains('/')
        || slug.contains('\\')
        || slug.contains('\0')
    {
        return None;
    }
    Some(slug.to_owned())
}

/// Locate a theme override template file under:
/// `<install_root>/wp-content/themes/<stylesheet>/woocommerce/<template_rel_path>`
/// and, if different, the parent theme `<template>/woocommerce/<template_rel_path>`.
///
/// Rejects path traversal (`..`), absolute paths, backslashes, and symlink escapes.
pub fn resolve_theme_template<C: PluginHost>(
    cx: &mut C,
    template_rel_path: &str,
) -> Option<PathBuf> {
    let safe_rel = sanitize_template_rel_path(template_rel_path)?;
    let root = cx.host_install_root()?;

    let mut theme_slugs: Vec<String> = Vec::with_capacity(2);
    if let Some(stylesheet) = read_safe_theme_option(cx, "stylesheet") {
        theme_slugs.push(stylesheet);
    }
    if let Some(template) = read_safe_theme_option(cx, "template")
        && !theme_slugs.contains(&template)
    {
        theme_slugs.push(template);
    }

    for slug in theme_slugs {
        let theme_bases = [
            root.join("wp-content").join("themes").join(&slug),
            root.join("assets")
                .join("wp-content")
                .join("themes")
                .join(&slug),
        ];
        for theme_dir in theme_bases {
            let wc_dir = theme_dir.join("woocommerce");
            let candidate = wc_dir.join(&safe_rel);
            if candidate.is_file()
                && let Ok(canon_wc) = wc_dir.canonicalize()
                && let Ok(canon_file) = candidate.canonicalize()
                && canon_file.starts_with(&canon_wc)
            {
                return Some(canon_file);
            }
        }
    }

    None
}

/// Render a template with optional active-theme override and `FILTER_TEMPLATE_HTML`.
///
/// If a theme override file exists for `template_rel_path`, replaces `{{key}}`
/// placeholders with the provided `tokens`; otherwise uses `default_html`.
/// Always runs the `woocommerce_locate_template_html` filter before returning.
pub fn render_template_with_override<C: PluginHost>(
    cx: &mut C,
    template_rel_path: &str,
    tokens: &[(&str, &str)],
    default_html: &str,
) -> String {
    let html = if let Some(path) = resolve_theme_template(cx, template_rel_path)
        && let Ok(template_src) = std::fs::read_to_string(&path)
    {
        let mut rendered = template_src;
        for &(key, val) in tokens {
            let placeholder = format!("{{{{{key}}}}}");
            rendered = rendered.replace(&placeholder, val);
        }
        rendered
    } else {
        default_html.to_owned()
    };

    apply_filters(
        cx,
        FILTER_HOOK_TEMPLATE_HTML,
        html,
        &[value_str(template_rel_path)],
    )
}
