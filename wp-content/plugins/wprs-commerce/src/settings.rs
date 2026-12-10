//! Store settings stored in `wp_options` (`wprs_commerce_settings`).

use crate::money::CurrencyPosition;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, RwLock};
use wprs_sdk::PluginHost;

pub const OPTION_SETTINGS: &str = "wprs_commerce_settings";

/// Process-wide parsed settings cache keyed by table prefix (multisite-safe).
/// Stored in `PluginHost::host_shared_state` as `Arc<CommerceSettings>` so hot
/// read paths clone an `Arc` handle instead of deep-cloning ~60 `String` fields.
#[derive(Default)]
struct SettingsCache {
    by_prefix: RwLock<Vec<(String, Arc<CommerceSettings>)>>,
}

/// Invalidate the cached [`CommerceSettings`] for the current site's table prefix.
pub fn invalidate_settings_cache<C: PluginHost>(cx: &C) {
    let cache = cx.host_shared_state().get_or_init(SettingsCache::default);
    let prefix = cx.host_table_prefix();
    let mut guard = cache.by_prefix.write().unwrap_or_else(|e| e.into_inner());
    guard.retain(|(p, _)| p != &prefix);
}

fn apply_host_defaults<C: PluginHost>(cx: &mut C, settings: &mut CommerceSettings) {
    if settings.store_name == "WPRS Store" {
        let blog = cx.host_blogname();
        if !blog.is_empty() {
            settings.store_name = blog;
        }
    }
    if settings.email_from_address.is_empty() {
        settings.email_from_address = cx.host_admin_email();
    }
}

/// Full WPRS Commerce store configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommerceSettings {
    pub store_name: String,
    pub store_address: String,
    pub store_city: String,
    pub store_state: String,
    pub store_postcode: String,
    pub store_country: String,
    pub currency: String,
    pub currency_position: CurrencyPosition,
    pub thousand_sep: String,
    pub decimal_sep: String,
    pub taxes_enabled: bool,
    pub prices_include_tax: bool,
    /// `"shipping"`, `"billing"`, or `"base"`.
    pub tax_based_on: String,
    /// `""` (based on cart items), `"standard"`, `"reduced-rate"`, `"zero-rate"`.
    pub shipping_tax_class: String,
    /// `"excl"` or `"incl"`.
    pub tax_display_shop: String,
    /// `"excl"` or `"incl"`.
    pub tax_display_cart: String,
    pub additional_tax_classes: Vec<String>,
    pub shipping_enabled: bool,
    pub guest_checkout: bool,
    pub enable_signup_and_login_from_checkout: bool,
    pub enable_coupons: bool,
    pub enable_reviews: bool,
    pub manage_stock_default: bool,
    pub low_stock_threshold: i32,
    pub hold_stock_minutes: i32,
    pub order_number_prefix: String,
    pub weight_unit: String,
    pub dimension_unit: String,
    /// Default number of days before digital download tokens expire (`0` = never).
    pub download_expiry_days: i32,
    /// Default download count limit per purchased file (`-1` = unlimited).
    pub download_limit_default: i32,

    // Payment Gateways
    pub bacs_enabled: bool,
    pub bacs_title: String,
    pub bacs_description: String,
    pub bacs_instructions: String,

    pub cheque_enabled: bool,
    pub cheque_title: String,
    pub cheque_description: String,
    pub cheque_instructions: String,

    pub cod_enabled: bool,
    pub cod_title: String,
    pub cod_description: String,
    pub cod_instructions: String,

    pub stripe_enabled: bool,
    pub stripe_title: String,
    pub stripe_description: String,
    pub stripe_test_mode: bool,
    pub stripe_embedded_checkout: bool,
    pub stripe_publishable_key: String,
    pub stripe_secret_key: String,
    pub stripe_webhook_secret: String,

    pub paypal_enabled: bool,
    pub paypal_title: String,
    pub paypal_description: String,
    pub paypal_sandbox: bool,
    pub paypal_client_id: String,
    pub paypal_client_secret: String,

    pub square_enabled: bool,
    pub square_title: String,
    pub square_description: String,
    pub square_sandbox: bool,
    pub square_access_token: String,
    pub square_location_id: String,
    pub square_webhook_signature_key: String,

    pub afterpay_enabled: bool,
    pub afterpay_title: String,
    pub afterpay_description: String,
    pub afterpay_sandbox: bool,
    pub afterpay_merchant_id: String,
    pub afterpay_secret_key: String,

    pub klarna_enabled: bool,
    pub klarna_title: String,
    pub klarna_description: String,
    pub klarna_sandbox: bool,
    pub klarna_username: String,
    pub klarna_password: String,
    pub klarna_region: String,

    pub mollie_enabled: bool,
    pub mollie_title: String,
    pub mollie_description: String,
    pub mollie_api_key: String,

    pub btcpay_enabled: bool,
    pub btcpay_title: String,
    pub btcpay_description: String,
    pub btcpay_server_url: String,
    pub btcpay_store_id: String,
    pub btcpay_api_key: String,
    pub btcpay_webhook_secret: String,

    // Multi-currency & Active Theme integration
    pub multi_currency_enabled: bool,
    pub theme_wrapper_enabled: bool,

    // Transactional Emails (all 11 WooCommerce emails + appearance)
    pub email_from_name: String,
    pub email_from_address: String,
    pub email_base_color: String,
    pub email_header_image: String,
    pub email_footer_text: String,
    pub email_new_order_enabled: bool,
    pub email_new_order_recipient: String,
    pub email_cancelled_order_enabled: bool,
    pub email_failed_order_enabled: bool,
    pub email_customer_on_hold_enabled: bool,
    pub email_customer_processing_enabled: bool,
    pub email_customer_completed_enabled: bool,
    pub email_customer_refunded_enabled: bool,
    pub email_customer_invoice_enabled: bool,
    pub email_customer_note_enabled: bool,
    pub email_customer_reset_password_enabled: bool,
    pub email_customer_new_account_enabled: bool,
}

impl Default for CommerceSettings {
    fn default() -> Self {
        Self {
            store_name: "WPRS Store".into(),
            store_address: String::new(),
            store_city: String::new(),
            store_state: String::new(),
            store_postcode: String::new(),
            store_country: "US".into(),
            currency: "USD".into(),
            currency_position: CurrencyPosition::Left,
            thousand_sep: ",".into(),
            decimal_sep: ".".into(),
            taxes_enabled: true,
            prices_include_tax: false,
            tax_based_on: "shipping".into(),
            shipping_tax_class: String::new(),
            tax_display_shop: "excl".into(),
            tax_display_cart: "excl".into(),
            additional_tax_classes: vec!["Reduced rate".into(), "Zero rate".into()],
            shipping_enabled: true,
            guest_checkout: true,
            enable_signup_and_login_from_checkout: false,
            enable_coupons: true,
            enable_reviews: true,
            manage_stock_default: true,
            low_stock_threshold: 2,
            hold_stock_minutes: 60,
            order_number_prefix: "WPRS-".into(),
            weight_unit: "g".into(),
            dimension_unit: "mm".into(),
            download_expiry_days: 30,
            download_limit_default: 5,

            bacs_enabled: true,
            bacs_title: "Direct bank transfer".into(),
            bacs_description: "Make your payment directly into our bank account. Please use your Order ID as the payment reference.".into(),
            bacs_instructions: "Transfer the order total to the store bank account using your order number as reference.".into(),

            cheque_enabled: false,
            cheque_title: "Check payments".into(),
            cheque_description: "Please send a check to the store address.".into(),
            cheque_instructions: "Make checks payable to the store name and include your order number.".into(),

            cod_enabled: false,
            cod_title: "Cash on delivery".into(),
            cod_description: "Pay with cash upon delivery.".into(),
            cod_instructions: "Pay with cash upon delivery.".into(),

            stripe_enabled: false,
            stripe_title: "Credit / Debit Card (Stripe)".into(),
            stripe_description: "Pay securely with your credit or debit card via Stripe.".into(),
            stripe_test_mode: true,
            stripe_embedded_checkout: false,
            stripe_publishable_key: String::new(),
            stripe_secret_key: String::new(),
            stripe_webhook_secret: String::new(),

            paypal_enabled: false,
            paypal_title: "PayPal".into(),
            paypal_description: "Pay securely with your PayPal account or debit/credit card.".into(),
            paypal_sandbox: true,
            paypal_client_id: String::new(),
            paypal_client_secret: String::new(),

            square_enabled: false,
            square_title: "Credit / Debit Card (Square)".into(),
            square_description: "Pay securely with Square (Cards, Apple Pay, Google Pay).".into(),
            square_sandbox: true,
            square_access_token: String::new(),
            square_location_id: String::new(),
            square_webhook_signature_key: String::new(),

            afterpay_enabled: false,
            afterpay_title: "Afterpay / Clearpay".into(),
            afterpay_description: "Pay in 4 interest-free installments with Afterpay.".into(),
            afterpay_sandbox: true,
            afterpay_merchant_id: String::new(),
            afterpay_secret_key: String::new(),

            klarna_enabled: false,
            klarna_title: "Klarna".into(),
            klarna_description: "Pay now, pay later, or slice it over time with Klarna.".into(),
            klarna_sandbox: true,
            klarna_username: String::new(),
            klarna_password: String::new(),
            klarna_region: "US".into(),

            mollie_enabled: false,
            mollie_title: "Mollie (iDEAL, SEPA, Cards)".into(),
            mollie_description: "Pay via iDEAL, Bancontact, SEPA, Klarna, or credit card via Mollie.".into(),
            mollie_api_key: String::new(),

            btcpay_enabled: false,
            btcpay_title: "Bitcoin / Lightning (BTCPay)".into(),
            btcpay_description: "Pay privately with Bitcoin on-chain or Lightning Network via BTCPay Server.".into(),
            btcpay_server_url: String::new(),
            btcpay_store_id: String::new(),
            btcpay_api_key: String::new(),
            btcpay_webhook_secret: String::new(),

            multi_currency_enabled: false,
            theme_wrapper_enabled: true,

            email_from_name: "WPRS Store".into(),
            email_from_address: String::new(),
            email_base_color: "#7f54b3".into(),
            email_header_image: String::new(),
            email_footer_text: "{site_title} — Powered by WPRS Commerce".into(),
            email_new_order_enabled: true,
            email_new_order_recipient: String::new(),
            email_cancelled_order_enabled: true,
            email_failed_order_enabled: true,
            email_customer_on_hold_enabled: true,
            email_customer_processing_enabled: true,
            email_customer_completed_enabled: true,
            email_customer_refunded_enabled: true,
            email_customer_invoice_enabled: true,
            email_customer_note_enabled: true,
            email_customer_reset_password_enabled: true,
            email_customer_new_account_enabled: true,
        }
    }
}

impl CommerceSettings {
    pub fn format_price(&self, cents: i64) -> String {
        crate::money::format_money(
            cents,
            &self.currency,
            self.currency_position,
            &self.thousand_sep,
            &self.decimal_sep,
        )
    }

    pub fn decimal_str(&self, cents: i64) -> String {
        crate::money::cents_to_decimal_str(cents, &self.currency)
    }
}

/// Load store settings from `wp_options` (falling back to defaults) as a shared `Arc`,
/// cached in `cx.host_shared_state()` per server/site instance.
pub fn load_settings_arc<C: PluginHost>(cx: &mut C) -> Arc<CommerceSettings> {
    let cache = cx.host_shared_state().get_or_init(SettingsCache::default);
    let prefix = cx.host_table_prefix();
    if let Ok(guard) = cache.by_prefix.read()
        && let Some((_, cached)) = guard.iter().find(|(p, _)| p == &prefix)
    {
        return Arc::clone(cached);
    }

    let raw: Option<String> = wprs_sdk::options::get_option_as(cx, OPTION_SETTINGS);
    let mut settings = raw
        .as_deref()
        .and_then(|s| serde_json::from_str::<CommerceSettings>(s).ok())
        .unwrap_or_default();
    apply_host_defaults(cx, &mut settings);
    let arc = Arc::new(settings);

    let mut guard = cache.by_prefix.write().unwrap_or_else(|e| e.into_inner());
    if let Some((_, slot)) = guard.iter_mut().find(|(p, _)| p == &prefix) {
        *slot = Arc::clone(&arc);
    } else {
        guard.push((prefix, Arc::clone(&arc)));
    }
    arc
}

/// Load an owned copy of store settings from `wp_options` (falling back to defaults).
/// Read-only hot paths should prefer [`load_settings_arc`] to avoid cloning ~60 `String`s.
pub fn load_settings<C: PluginHost>(cx: &mut C) -> CommerceSettings {
    (*load_settings_arc(cx)).clone()
}

/// Persist store settings to `wp_options` (plus WooCommerce-compatible mirror options)
/// and immediately refresh the in-memory settings cache.
pub fn save_settings<C: PluginHost>(cx: &mut C, settings: &CommerceSettings) -> Result<(), String> {
    let json = serde_json::to_string(settings).map_err(|e| e.to_string())?;
    wprs_sdk::options::update_option(cx, OPTION_SETTINGS, json).map_err(|e| e.to_string())?;
    let _ = wprs_sdk::options::update_option(cx, "woocommerce_currency", settings.currency.clone());
    let _ = wprs_sdk::options::update_option(
        cx,
        "woocommerce_calc_taxes",
        if settings.taxes_enabled { "yes" } else { "no" }.to_owned(),
    );

    let mut resolved = settings.clone();
    apply_host_defaults(cx, &mut resolved);
    let arc = Arc::new(resolved);
    let cache = cx.host_shared_state().get_or_init(SettingsCache::default);
    let prefix = cx.host_table_prefix();
    let mut guard = cache.by_prefix.write().unwrap_or_else(|e| e.into_inner());
    if let Some((_, slot)) = guard.iter_mut().find(|(p, _)| p == &prefix) {
        *slot = arc;
    } else {
        guard.push((prefix, arc));
    }
    Ok(())
}
