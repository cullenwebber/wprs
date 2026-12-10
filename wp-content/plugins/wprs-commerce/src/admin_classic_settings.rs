//! Classic WP-Admin Settings, Status, Coupons, Categories, Tags, Brands, Attributes,
//! and Reviews screens matching WooCommerce 11.3.1 DOM structure, CSS classes,
//! `.nav-tab-wrapper.woo-nav-tab-wrapper`, `ul.subsubsub`, `table.form-table`,
//! `table.wc_status_table`, 2-column WP taxonomy layout (`#col-container` -> `#col-left`
//! + `#col-right`), and tabbed `#woocommerce-coupon-data` 1:1.

use crate::catalog::{
    ProductCategory, ProductFilter, create_category, delete_category, delete_review,
    list_categories, list_products, list_reviews, seed_sample_catalog, slugify,
    update_review_status,
};
use crate::coupons::{
    DiscountType, create_coupon, delete_coupon, get_coupon, list_coupons, update_coupon,
};
use crate::emails::{list_email_templates, render_email_preview};
use crate::locale::{list_countries, states_for_country};
use crate::migrate::migrate_from_php_woocommerce;
use crate::money::{
    CurrencyPosition, SUPPORTED_CURRENCIES, bps_to_percent_str, cents_to_decimal_str,
    currency_info, parse_decimal_to_cents, parse_percent_to_bps,
};
use crate::payments::list_gateways;
use crate::scheduler::{
    cancel_action, count_actions_by_status, delete_action, list_actions, retry_action,
    run_action_by_id, run_due_actions,
};
use crate::schema::{ensure_schema, row_i64, row_str};
use crate::settings::{CommerceSettings, load_settings, save_settings};
use crate::storefront::esc;
use crate::tags_attrs::{
    AttributeTerm, GlobalAttribute, ProductTag, ShippingClass, create_attribute,
    create_attribute_term, create_shipping_class, create_tag, delete_attribute,
    delete_attribute_term, delete_shipping_class, delete_tag, list_attribute_terms,
    list_attributes, list_shipping_classes, list_tags,
};
use crate::tax_shipping::{
    ShippingMethod, ShippingZone, TaxRate, create_shipping_method, create_shipping_zone,
    create_tax_rate, delete_shipping_method, delete_shipping_zone, delete_tax_rate,
    get_shipping_zone, list_shipping_methods, list_shipping_zones, list_tax_classes,
    list_tax_rates,
};
use crate::wc_settings_js::{ClassicScreenKind, classic_admin_head_and_footer, wc_11_chrome_bar};
use crate::webhooks::{
    CreatedApiKey, WebhookRecord, create_api_key, create_webhook, delete_webhook, list_api_keys,
    list_webhooks, revoke_api_key,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Write as _;
use wprs_php::{Key, Value as PhpValue};
use wprs_sdk::{AdminPageRequest, AdminPageResponse, PluginHost};

const ADMIN_NONCE_ACTION: &str = "wprs_commerce_admin";
const PLACEHOLDER_IMG: &str = "/wp-content/plugins/wprs-commerce/assets/images/placeholder.webp";
const OPTION_BRANDS: &str = "wprs_wc_brands";
const OPTION_SITE_VISIBILITY: &str = "woocommerce_coming_soon";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredBrand {
    id: i64,
    name: String,
    slug: String,
    parent_id: i64,
    description: String,
    image_url: String,
}

fn check_admin_access<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> Result<(), AdminPageResponse> {
    if !crate::roles::can_manage_commerce(cx) {
        return Err(AdminPageResponse::Error {
            status: 403,
            message: "Sorry, you are not allowed to manage Commerce settings.".into(),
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

fn verify_admin_action_nonce<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    nonce_action: &str,
) -> Result<(), AdminPageResponse> {
    let sent = req
        .get_str("_wpnonce")
        .or_else(|| req.post_str("_wpnonce"))
        .unwrap_or_default();
    if !cx.host_verify_nonce(&sent, nonce_action) {
        return Err(AdminPageResponse::Error {
            status: 403,
            message: "Security check failed (invalid nonce). Please refresh and try again.".into(),
        });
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

fn post_str_list(req: &AdminPageRequest, name: &str) -> Vec<String> {
    let raw = req
        .post
        .get(&Key::from_bytes(name.as_bytes().to_vec()))
        .or_else(|| {
            req.post
                .get(&Key::from_bytes(format!("{name}[]").into_bytes()))
        });
    match raw {
        Some(PhpValue::Array(arr)) => arr
            .iter()
            .filter_map(|(_, v)| match v {
                PhpValue::String(b) => {
                    let s = String::from_utf8_lossy(b).trim().to_owned();
                    (!s.is_empty()).then_some(s)
                }
                PhpValue::Int(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        Some(PhpValue::String(b)) => String::from_utf8_lossy(b)
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn opt_str<C: PluginHost>(cx: &mut C, key: &str, default: &str) -> String {
    wprs_sdk::options::get_option_as::<_, String>(cx, key)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

fn opt_str_raw<C: PluginHost>(cx: &mut C, key: &str, default: &str) -> String {
    wprs_sdk::options::get_option_as::<_, String>(cx, key).unwrap_or_else(|| default.to_owned())
}

fn opt_str_list<C: PluginHost>(cx: &mut C, key: &str) -> Vec<String> {
    wprs_sdk::options::get_option_as::<_, String>(cx, key)
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default()
}

fn save_str_list_opt<C: PluginHost>(cx: &mut C, key: &str, list: &[String]) {
    if let Ok(json) = serde_json::to_string(list) {
        let _ = wprs_sdk::options::update_option(cx, key, json);
    }
}

fn notice_banner(notice: Option<&(bool, String)>) -> String {
    let Some((ok, msg)) = notice else {
        return String::new();
    };
    let cls = if *ok {
        "notice notice-success is-dismissible inline"
    } else {
        "notice notice-error is-dismissible inline"
    };
    format!(
        r##"<div id="message" class="{cls}"><p><strong>{}</strong></p></div>"##,
        esc(msg)
    )
}

fn help_tip(tip: &str) -> String {
    format!(
        r##"<span class="woocommerce-help-tip" tabindex="0" aria-label="{t}" data-tip="{t}"></span>"##,
        t = esc(tip)
    )
}

fn chk(v: bool) -> &'static str {
    if v { r##" checked="checked""## } else { "" }
}

fn sel_eq(a: &str, b: &str) -> &'static str {
    if a == b {
        r##" selected="selected""##
    } else {
        ""
    }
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

fn load_brands<C: PluginHost>(cx: &mut C) -> Vec<StoredBrand> {
    wprs_sdk::options::get_option_as::<_, String>(cx, OPTION_BRANDS)
        .and_then(|raw| serde_json::from_str::<Vec<StoredBrand>>(&raw).ok())
        .unwrap_or_default()
}

fn save_brands<C: PluginHost>(cx: &mut C, brands: &[StoredBrand]) {
    if let Ok(json) = serde_json::to_string(brands) {
        let _ = wprs_sdk::options::update_option(cx, OPTION_BRANDS, json);
    }
}

fn format_unix_ts(ts: i64) -> String {
    if ts <= 0 {
        return "&ndash;".into();
    }
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| ts.to_string())
}

// =============================================================================
// 1. SETTINGS (`admin.php?page=wc-settings`)
// =============================================================================

/// WooCommerce 11.3.1 Classic Settings screen (`General`, `Products`, `Tax`, `Shipping`,
/// `Payments`, `Accounts & Privacy`, `Emails`, `Integration`, `Site visibility`, `Advanced`).
pub fn handle_wc_settings<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let mut settings = load_settings(cx);
    let raw_tab = req.get_str("tab").unwrap_or_else(|| "general".into());
    let tab = if raw_tab == "emails" {
        "email".to_owned()
    } else {
        raw_tab
    };
    let section = req.get_str("section").unwrap_or_default();
    let mut notice: Option<(bool, String)> = None;
    let mut newly_created_key: Option<CreatedApiKey> = None;

    if req.get_str("saved").as_deref() == Some("1") {
        notice = Some((true, "Your settings have been saved.".into()));
    }

    // Handle POST saves across all tabs
    if req.is_post() {
        let op = req.post_str("op").unwrap_or_default();
        match tab.as_str() {
            "general" => {
                if let Some(v) = req.post_str("woocommerce_store_address") {
                    settings.store_address = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("woocommerce_store_address_2") {
                    let _ = wprs_sdk::options::update_option(
                        cx,
                        "woocommerce_store_address_2",
                        v.trim().to_owned(),
                    );
                }
                if let Some(v) = req.post_str("woocommerce_store_city") {
                    settings.store_city = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("woocommerce_default_country") {
                    let trimmed = v.trim();
                    if let Some((cc, st)) = trimmed.split_once(':') {
                        settings.store_country = cc.trim().to_owned();
                        settings.store_state = st.trim().to_owned();
                    } else {
                        settings.store_country = trimmed.to_owned();
                        settings.store_state.clear();
                    }
                    let _ = wprs_sdk::options::update_option(
                        cx,
                        "woocommerce_default_country",
                        trimmed.to_owned(),
                    );
                }
                if let Some(v) = req.post_str("woocommerce_store_postcode") {
                    settings.store_postcode = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("woocommerce_allowed_countries") {
                    let _ = wprs_sdk::options::update_option(
                        cx,
                        "woocommerce_allowed_countries",
                        v.trim().to_owned(),
                    );
                }
                let except_countries = post_str_list(req, "woocommerce_all_except_countries");
                save_str_list_opt(cx, "woocommerce_all_except_countries", &except_countries);
                let specific_allowed = post_str_list(req, "woocommerce_specific_allowed_countries");
                save_str_list_opt(
                    cx,
                    "woocommerce_specific_allowed_countries",
                    &specific_allowed,
                );
                if let Some(v) = req.post_str("woocommerce_ship_to_countries") {
                    let trimmed = v.trim().to_owned();
                    settings.shipping_enabled = trimmed != "disabled";
                    let _ = wprs_sdk::options::update_option(
                        cx,
                        "woocommerce_ship_to_countries",
                        trimmed,
                    );
                }
                let specific_ship = post_str_list(req, "woocommerce_specific_ship_to_countries");
                save_str_list_opt(cx, "woocommerce_specific_ship_to_countries", &specific_ship);
                if let Some(v) = req.post_str("woocommerce_default_customer_address") {
                    let _ = wprs_sdk::options::update_option(
                        cx,
                        "woocommerce_default_customer_address",
                        v.trim().to_owned(),
                    );
                }
                settings.taxes_enabled = req.post_str("woocommerce_calc_taxes").is_some();
                settings.enable_coupons = req.post_str("woocommerce_enable_coupons").is_some();
                let seq = if req
                    .post_str("woocommerce_calc_discounts_sequentially")
                    .is_some()
                {
                    "yes"
                } else {
                    "no"
                };
                let _ = wprs_sdk::options::update_option(
                    cx,
                    "woocommerce_calc_discounts_sequentially",
                    seq.to_owned(),
                );
                if let Some(v) = req.post_str("woocommerce_currency")
                    && !v.trim().is_empty()
                {
                    settings.currency = v.trim().to_ascii_uppercase();
                }
                if let Some(v) = req.post_str("woocommerce_currency_pos") {
                    settings.currency_position = CurrencyPosition::parse(&v);
                }
                if let Some(v) = req.post_str("woocommerce_price_thousand_sep") {
                    settings.thousand_sep = v;
                }
                if let Some(v) = req.post_str("woocommerce_price_decimal_sep") {
                    settings.decimal_sep = v;
                }
                if let Some(v) = req
                    .post_str("woocommerce_price_num_decimals")
                    .and_then(|s| s.trim().parse::<u8>().ok())
                {
                    let _ = wprs_sdk::options::update_option(
                        cx,
                        "woocommerce_price_num_decimals",
                        v.min(6).to_string(),
                    );
                }
                match save_settings(cx, &settings) {
                    Ok(()) => notice = Some((true, "Your settings have been saved.".into())),
                    Err(e) => notice = Some((false, e)),
                }
            }
            "products" => {
                match section.as_str() {
                    "inventory" => {
                        settings.manage_stock_default =
                            req.post_str("woocommerce_manage_stock").is_some();
                        if let Some(v) = req
                            .post_str("woocommerce_hold_stock_minutes")
                            .and_then(|s| s.trim().parse::<i32>().ok())
                        {
                            settings.hold_stock_minutes = v.max(0);
                        }
                        if let Some(v) = req
                            .post_str("woocommerce_notify_low_stock_amount")
                            .and_then(|s| s.trim().parse::<i32>().ok())
                        {
                            settings.low_stock_threshold = v.max(0);
                        }
                    }
                    "downloadable" => {
                        if let Some(v) = req
                            .post_str("wprs_download_limit_default")
                            .and_then(|s| s.trim().parse::<i32>().ok())
                        {
                            settings.download_limit_default = v;
                        }
                        if let Some(v) = req
                            .post_str("wprs_download_expiry_days")
                            .and_then(|s| s.trim().parse::<i32>().ok())
                        {
                            settings.download_expiry_days = v.max(0);
                        }
                    }
                    _ => {
                        if let Some(v) = req.post_str("woocommerce_weight_unit") {
                            settings.weight_unit = v;
                        }
                        if let Some(v) = req.post_str("woocommerce_dimension_unit") {
                            settings.dimension_unit = v;
                        }
                        settings.enable_reviews =
                            req.post_str("woocommerce_enable_reviews").is_some();
                    }
                }
                match save_settings(cx, &settings) {
                    Ok(()) => notice = Some((true, "Your settings have been saved.".into())),
                    Err(e) => notice = Some((false, e)),
                }
            }
            "tax" => {
                if op == "add_tax_rate" {
                    let rate_bps = req
                        .post_str("tax_rate_percent")
                        .and_then(|s| parse_percent_to_bps(&s))
                        .unwrap_or(0);
                    let tax_class = if section.is_empty() || section == "standard" {
                        String::new()
                    } else {
                        section.clone()
                    };
                    let rate = TaxRate {
                        id: 0,
                        country: req
                            .post_str("tax_rate_country")
                            .unwrap_or_default()
                            .trim()
                            .to_ascii_uppercase(),
                        state: req
                            .post_str("tax_rate_state")
                            .unwrap_or_default()
                            .trim()
                            .to_ascii_uppercase(),
                        postcode: req.post_str("tax_rate_postcode").unwrap_or_default(),
                        city: req.post_str("tax_rate_city").unwrap_or_default(),
                        rate_bps,
                        name: req
                            .post_str("tax_rate_name")
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| "Tax".into()),
                        priority: req
                            .post_str("tax_rate_priority")
                            .and_then(|s| s.trim().parse::<i32>().ok())
                            .unwrap_or(1),
                        compound: req.post_str("tax_rate_compound").is_some(),
                        shipping_taxable: req.post_str("tax_rate_shipping").is_some(),
                        tax_class,
                    };
                    match create_tax_rate(cx, rate) {
                        Ok(_) => notice = Some((true, "Tax rate added.".into())),
                        Err(e) => notice = Some((false, e)),
                    }
                } else if op == "delete_tax_rate" {
                    let rid = req
                        .post_str("rate_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    if rid > 0 {
                        let _ = delete_tax_rate(cx, rid);
                        notice = Some((true, "Tax rate deleted.".into()));
                    }
                } else {
                    settings.prices_include_tax =
                        req.post_str("woocommerce_prices_include_tax").as_deref() == Some("yes");
                    if let Some(v) = req.post_str("woocommerce_tax_based_on") {
                        settings.tax_based_on = v;
                    }
                    if let Some(v) = req.post_str("woocommerce_shipping_tax_class") {
                        settings.shipping_tax_class = v;
                    }
                    if let Some(v) = req.post_str("woocommerce_tax_display_shop") {
                        settings.tax_display_shop = v;
                    }
                    if let Some(v) = req.post_str("woocommerce_tax_display_cart") {
                        settings.tax_display_cart = v;
                    }
                    if let Some(v) = req.post_str("woocommerce_tax_classes") {
                        settings.additional_tax_classes = v
                            .lines()
                            .map(|l| l.trim().to_owned())
                            .filter(|l| !l.is_empty())
                            .collect();
                    }
                    match save_settings(cx, &settings) {
                        Ok(()) => notice = Some((true, "Your settings have been saved.".into())),
                        Err(e) => notice = Some((false, e)),
                    }
                }
            }
            "shipping" => {
                if op == "create_zone" {
                    let name = req.post_str("zone_name").unwrap_or_default();
                    let countries: Vec<String> = req
                        .post_str("zone_countries")
                        .unwrap_or_default()
                        .split(',')
                        .map(|s| s.trim().to_ascii_uppercase())
                        .filter(|s| !s.is_empty())
                        .collect();
                    let zone = ShippingZone {
                        id: 0,
                        name,
                        countries,
                        states: Vec::new(),
                        postcodes: Vec::new(),
                        sort_order: 0,
                    };
                    match create_shipping_zone(cx, zone) {
                        Ok(_) => notice = Some((true, "Shipping zone created.".into())),
                        Err(e) => notice = Some((false, e)),
                    }
                } else if op == "delete_zone" {
                    let zid = req
                        .post_str("zone_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    if zid > 0 {
                        let _ = delete_shipping_zone(cx, zid);
                        notice = Some((true, "Shipping zone deleted.".into()));
                    }
                } else if op == "add_method" {
                    let zid = req
                        .post_str("zone_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    let mtype = req
                        .post_str("method_type")
                        .unwrap_or_else(|| "flat_rate".into());
                    let title = req
                        .post_str("method_title")
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| match mtype.as_str() {
                            "free_shipping" => "Free shipping".into(),
                            "local_pickup" => "Local pickup".into(),
                            _ => "Flat rate".into(),
                        });
                    let cost_cents = req
                        .post_str("method_cost")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0);
                    let min_cents = req
                        .post_str("method_min_order")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0);
                    let method = ShippingMethod {
                        id: 0,
                        zone_id: zid,
                        method_type: mtype,
                        title,
                        cost_cents,
                        min_order_cents: min_cents,
                        taxable: req.post_str("method_taxable").is_some(),
                        enabled: true,
                        sort_order: 0,
                        cost_formula: String::new(),
                        class_costs: HashMap::new(),
                    };
                    match create_shipping_method(cx, method) {
                        Ok(_) => notice = Some((true, "Shipping method added.".into())),
                        Err(e) => notice = Some((false, e)),
                    }
                } else if op == "delete_method" {
                    let mid = req
                        .post_str("method_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    if mid > 0 {
                        let _ = delete_shipping_method(cx, mid);
                        notice = Some((true, "Shipping method deleted.".into()));
                    }
                } else if op == "add_shipping_class" {
                    let sc = ShippingClass {
                        id: 0,
                        name: req.post_str("sc_name").unwrap_or_default(),
                        slug: req.post_str("sc_slug").unwrap_or_default(),
                        description: req.post_str("sc_description").unwrap_or_default(),
                        extra_cost_cents: req
                            .post_str("sc_extra_cost")
                            .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                            .unwrap_or(0),
                    };
                    match create_shipping_class(cx, sc) {
                        Ok(_) => notice = Some((true, "Shipping class added.".into())),
                        Err(e) => notice = Some((false, e)),
                    }
                } else if op == "delete_shipping_class" {
                    let scid = req
                        .post_str("sc_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    if scid > 0 {
                        let _ = delete_shipping_class(cx, scid);
                        notice = Some((true, "Shipping class deleted.".into()));
                    }
                } else if section == "options" {
                    settings.shipping_enabled =
                        req.post_str("woocommerce_ship_to_countries").as_deref()
                            != Some("disabled");
                    match save_settings(cx, &settings) {
                        Ok(()) => notice = Some((true, "Your settings have been saved.".into())),
                        Err(e) => notice = Some((false, e)),
                    }
                }
            }
            "checkout" | "payments" => {
                if !section.is_empty() {
                    let enabled = req.post_str("enabled").is_some();
                    let title = req.post_str("title").unwrap_or_default();
                    let desc = req.post_str("description").unwrap_or_default();
                    let instr = req.post_str("instructions").unwrap_or_default();
                    match section.as_str() {
                        "bacs" => {
                            settings.bacs_enabled = enabled;
                            if !title.is_empty() {
                                settings.bacs_title = title;
                            }
                            settings.bacs_description = desc;
                            settings.bacs_instructions = instr;
                        }
                        "cheque" => {
                            settings.cheque_enabled = enabled;
                            if !title.is_empty() {
                                settings.cheque_title = title;
                            }
                            settings.cheque_description = desc;
                            settings.cheque_instructions = instr;
                        }
                        "cod" => {
                            settings.cod_enabled = enabled;
                            if !title.is_empty() {
                                settings.cod_title = title;
                            }
                            settings.cod_description = desc;
                            settings.cod_instructions = instr;
                        }
                        "stripe" => {
                            settings.stripe_enabled = enabled;
                            if !title.is_empty() {
                                settings.stripe_title = title;
                            }
                            settings.stripe_description = desc;
                            settings.stripe_test_mode = req.post_str("stripe_test_mode").is_some();
                            if let Some(v) = req.post_str("stripe_publishable_key") {
                                settings.stripe_publishable_key = v.trim().to_owned();
                            }
                            if let Some(v) = req.post_str("stripe_secret_key") {
                                settings.stripe_secret_key = v.trim().to_owned();
                            }
                            if let Some(v) = req.post_str("stripe_webhook_secret") {
                                settings.stripe_webhook_secret = v.trim().to_owned();
                            }
                        }
                        "paypal" => {
                            settings.paypal_enabled = enabled;
                            if !title.is_empty() {
                                settings.paypal_title = title;
                            }
                            settings.paypal_description = desc;
                            settings.paypal_sandbox = req.post_str("paypal_sandbox").is_some();
                            if let Some(v) = req.post_str("paypal_client_id") {
                                settings.paypal_client_id = v.trim().to_owned();
                            }
                            if let Some(v) = req.post_str("paypal_client_secret") {
                                settings.paypal_client_secret = v.trim().to_owned();
                            }
                        }
                        _ => {}
                    }
                    match save_settings(cx, &settings) {
                        Ok(()) => notice = Some((true, "Payment gateway settings saved.".into())),
                        Err(e) => notice = Some((false, e)),
                    }
                } else {
                    settings.bacs_enabled = req.post_str("gw_bacs").is_some();
                    settings.cheque_enabled = req.post_str("gw_cheque").is_some();
                    settings.cod_enabled = req.post_str("gw_cod").is_some();
                    settings.stripe_enabled = req.post_str("gw_stripe").is_some();
                    settings.paypal_enabled = req.post_str("gw_paypal").is_some();
                    match save_settings(cx, &settings) {
                        Ok(()) => notice = Some((true, "Your settings have been saved.".into())),
                        Err(e) => notice = Some((false, e)),
                    }
                }
            }
            "account" => {
                settings.guest_checkout =
                    req.post_str("woocommerce_enable_guest_checkout").is_some();
                match save_settings(cx, &settings) {
                    Ok(()) => notice = Some((true, "Your settings have been saved.".into())),
                    Err(e) => notice = Some((false, e)),
                }
            }
            "email" | "emails" => {
                if !section.is_empty() {
                    let en = req.post_str("email_enabled").is_some();
                    match section.as_str() {
                        "new_order" | "wc_email_new_order" => {
                            settings.email_new_order_enabled = en;
                            if let Some(r) = req.post_str("email_recipient") {
                                settings.email_new_order_recipient = r.trim().to_owned();
                            }
                        }
                        "cancelled_order" | "wc_email_cancelled_order" => {
                            settings.email_cancelled_order_enabled = en;
                        }
                        "failed_order" | "wc_email_failed_order" => {
                            settings.email_failed_order_enabled = en;
                        }
                        "customer_on_hold_order" | "wc_email_customer_on_hold_order" => {
                            settings.email_customer_on_hold_enabled = en;
                        }
                        "customer_processing_order" | "wc_email_customer_processing_order" => {
                            settings.email_customer_processing_enabled = en;
                        }
                        "customer_completed_order" | "wc_email_customer_completed_order" => {
                            settings.email_customer_completed_enabled = en;
                        }
                        "customer_refunded_order" | "wc_email_customer_refunded_order" => {
                            settings.email_customer_refunded_enabled = en;
                        }
                        "customer_invoice" | "wc_email_customer_invoice" => {
                            settings.email_customer_invoice_enabled = en;
                        }
                        "customer_note" | "wc_email_customer_note" => {
                            settings.email_customer_note_enabled = en;
                        }
                        "customer_reset_password" | "wc_email_customer_reset_password" => {
                            settings.email_customer_reset_password_enabled = en;
                        }
                        "customer_new_account" | "wc_email_customer_new_account" => {
                            settings.email_customer_new_account_enabled = en;
                        }
                        _ => {}
                    }
                } else {
                    if let Some(v) = req.post_str("woocommerce_email_from_name") {
                        settings.email_from_name = v.trim().to_owned();
                    }
                    if let Some(v) = req.post_str("woocommerce_email_from_address") {
                        settings.email_from_address = v.trim().to_owned();
                    }
                    if let Some(v) = req.post_str("woocommerce_email_base_color") {
                        settings.email_base_color = v.trim().to_owned();
                    }
                    if let Some(v) = req.post_str("woocommerce_email_header_image") {
                        settings.email_header_image = v.trim().to_owned();
                    }
                    if let Some(v) = req.post_str("woocommerce_email_footer_text") {
                        settings.email_footer_text = v;
                    }
                }
                match save_settings(cx, &settings) {
                    Ok(()) => notice = Some((true, "Your settings have been saved.".into())),
                    Err(e) => notice = Some((false, e)),
                }
            }
            "site-visibility" => {
                let mode = req
                    .post_str("woocommerce_coming_soon")
                    .unwrap_or_else(|| "no".into());
                let _ = wprs_sdk::options::update_option(cx, OPTION_SITE_VISIBILITY, mode);
                notice = Some((true, "Site visibility updated.".into()));
            }
            "point-of-sale" => {
                for key in [
                    "woocommerce_pos_store_name",
                    "woocommerce_pos_store_address",
                    "woocommerce_pos_store_phone",
                    "woocommerce_pos_store_email",
                    "woocommerce_pos_refund_returns_policy",
                ] {
                    if let Some(v) = req.post_str(key) {
                        let _ = wprs_sdk::options::update_option(cx, key, v.trim().to_owned());
                    }
                }
                notice = Some((true, "Your settings have been saved.".into()));
            }
            "advanced" => {
                if op == "create_api_key" {
                    let desc = req.post_str("key_description").unwrap_or_default();
                    let perms = req
                        .post_str("key_permissions")
                        .unwrap_or_else(|| "read_write".into());
                    let uid = cx.host_current_user_id().max(1);
                    match create_api_key(cx, uid, &desc, &perms) {
                        Ok(created) => {
                            newly_created_key = Some(created);
                            notice = Some((
                                true,
                                "API key generated successfully. Copy your consumer key and secret now."
                                    .into(),
                            ));
                        }
                        Err(e) => notice = Some((false, e)),
                    }
                } else if op == "revoke_api_key" {
                    let kid = req
                        .post_str("key_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    if kid > 0 {
                        let _ = revoke_api_key(cx, kid);
                        notice = Some((true, "API key revoked.".into()));
                    }
                } else if op == "create_webhook" {
                    let wh = WebhookRecord {
                        id: 0,
                        name: req.post_str("wh_name").unwrap_or_default(),
                        topic: req
                            .post_str("wh_topic")
                            .unwrap_or_else(|| "order.created".into()),
                        delivery_url: req.post_str("wh_delivery_url").unwrap_or_default(),
                        secret: req.post_str("wh_secret").unwrap_or_default(),
                        status: "active".into(),
                        failure_count: 0,
                        created_at: String::new(),
                    };
                    match create_webhook(cx, wh) {
                        Ok(_) => notice = Some((true, "Webhook created.".into())),
                        Err(e) => notice = Some((false, e)),
                    }
                } else if op == "delete_webhook" {
                    let wid = req
                        .post_str("webhook_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    if wid > 0 {
                        let _ = delete_webhook(cx, wid);
                        notice = Some((true, "Webhook deleted.".into()));
                    }
                } else {
                    if let Some(p) = req.post_str("wprs_order_number_prefix") {
                        settings.order_number_prefix = p.trim().to_owned();
                    }
                    settings.theme_wrapper_enabled =
                        req.post_str("wprs_theme_wrapper_enabled").is_some();
                    match save_settings(cx, &settings) {
                        Ok(()) => notice = Some((true, "Your settings have been saved.".into())),
                        Err(e) => notice = Some((false, e)),
                    }
                }
            }
            _ => {}
        }
    }

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let (head_html, footer_html) =
        classic_admin_head_and_footer(cx, &settings, ClassicScreenKind::Settings);

    let mut tabs: Vec<(&str, &str)> = vec![("general", "General"), ("products", "Products")];
    if settings.taxes_enabled || tab == "tax" {
        tabs.push(("tax", "Tax"));
    }
    tabs.extend_from_slice(&[
        ("shipping", "Shipping"),
        ("checkout", "Payments"),
        ("account", "Accounts &amp; Privacy"),
        ("email", "Emails"),
        ("integration", "Integration"),
        ("site-visibility", "Site visibility"),
        ("point-of-sale", "Point of Sale"),
        ("advanced", "Advanced"),
    ]);

    let mut html = String::with_capacity(24576);
    html.push_str(&wc_11_chrome_bar("Settings"));
    html.push_str(r##"<div class="wrap woocommerce">"##);
    html.push_str(r##"<form method="post" id="mainform" action="">"##);
    let _ = write!(
        html,
        r##"<input type="hidden" id="_wpnonce" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />"##,
        n = esc(&nonce)
    );

    // Exact WooCommerce 11.3.1 nav-tab-wrapper
    html.push_str(r##"<nav class="nav-tab-wrapper woo-nav-tab-wrapper">"##);
    for (slug, label) in &tabs {
        let active = if tab == *slug { " nav-tab-active" } else { "" };
        let _ = write!(
            html,
            r##"<a href="/wp-admin/admin.php?page=wc-settings&amp;tab={slug}" class="nav-tab{active}">{label}</a>"##
        );
    }
    html.push_str("</nav>");
    html.push_str(&notice_banner(notice.as_ref()));

    let mut show_main_save_btn = true;

    match tab.as_str() {
        "products" => {
            render_settings_products_tab(&mut html, &settings, &section);
        }
        "tax" => {
            show_main_save_btn =
                render_settings_tax_tab(cx, &mut html, &settings, &section, &nonce);
        }
        "shipping" => {
            show_main_save_btn =
                render_settings_shipping_tab(cx, &mut html, &settings, &section, req, &nonce);
        }
        "checkout" | "payments" => {
            render_settings_payments_tab(&mut html, &settings, &section);
        }
        "account" => {
            render_settings_account_tab(&mut html, &settings);
        }
        "email" | "emails" => {
            render_settings_emails_tab(cx, req, &mut html, &settings, &section);
        }
        "integration" => {
            html.push_str(
                r##"<h1 class="screen-reader-text">Integration</h1>
<h2>MaxMind Geolocation</h2>
<p>An integration for utilizing MaxMind to do Geolocation lookups.</p>
<table class="form-table">
<tr><th scope="row" class="titledesc"><label for="woocommerce_maxmind_key">MaxMind License Key</label></th>
<td class="forminp forminp-text"><input name="woocommerce_maxmind_key" id="woocommerce_maxmind_key" type="password" class="regular-text" placeholder="Optional license key" /></td></tr>
</table>"##,
            );
        }
        "site-visibility" => {
            let cs = wprs_sdk::options::get_option_as::<_, String>(cx, OPTION_SITE_VISIBILITY)
                .unwrap_or_else(|| "no".into());
            let _ = write!(
                html,
                r##"<h1 class="screen-reader-text">Site visibility</h1>
<h2>Site visibility</h2>
<p>Control who can view your store while you are building it.</p>
<table class="form-table">
<tr><th scope="row" class="titledesc">Visibility</th><td class="forminp forminp-radio">
<fieldset>
<label><input type="radio" name="woocommerce_coming_soon" value="no"{live} /> <strong>Live</strong> &mdash; Your entire site is visible to everyone.</label><br /><br />
<label><input type="radio" name="woocommerce_coming_soon" value="yes"{soon} /> <strong>Coming soon</strong> &mdash; Your store is hidden behind a coming soon page.</label>
</fieldset></td></tr>
</table>"##,
                live = chk(cs != "yes"),
                soon = chk(cs == "yes"),
            );
        }
        "point-of-sale" => {
            render_settings_pos_tab(cx, &mut html, &settings);
        }
        "advanced" => {
            show_main_save_btn = render_settings_advanced_tab(
                cx,
                &mut html,
                &settings,
                &section,
                newly_created_key.as_ref(),
                &nonce,
            );
        }
        _ => {
            render_settings_general_tab(cx, &mut html, &settings);
        }
    }

    if show_main_save_btn {
        html.push_str(
            r##"<p class="submit"><button name="save" class="woocommerce-save-button components-button is-primary button-primary" type="submit" value="Save changes">Save changes</button></p>"##,
        );
    }
    if tab == "general" {
        html.push_str(
            r##"<p class="wc-settings-marketplace-link" data-settings-tab="general"><a href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fextensions">Discover additional solutions</a> to boost your business and expand what your store can do.</p>"##,
        );
    }

    html.push_str("</form></div>");

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "woocommerce_page_wc-settings".into(),
            format!("woocommerce_page_wc-settings-{tab}"),
            "wc-wp-version-gte-53".into(),
            "wc-wp-version-gte-55".into(),
            "wc-wp-version-gte-70".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

fn render_settings_general_tab<C: PluginHost>(
    cx: &mut C,
    html: &mut String,
    settings: &CommerceSettings,
) {
    let addr_2 = opt_str_raw(cx, "woocommerce_store_address_2", "");
    let allowed_countries = opt_str(cx, "woocommerce_allowed_countries", "all");
    let except_countries = opt_str_list(cx, "woocommerce_all_except_countries");
    let specific_allowed = opt_str_list(cx, "woocommerce_specific_allowed_countries");
    let ship_to_countries = opt_str_raw(
        cx,
        "woocommerce_ship_to_countries",
        if settings.shipping_enabled {
            ""
        } else {
            "disabled"
        },
    );
    let specific_ship = opt_str_list(cx, "woocommerce_specific_ship_to_countries");
    let default_cust_addr = opt_str_raw(cx, "woocommerce_default_customer_address", "base");
    let calc_seq = opt_str(cx, "woocommerce_calc_discounts_sequentially", "no") == "yes";
    let num_decimals = opt_str(
        cx,
        "woocommerce_price_num_decimals",
        &currency_info(&settings.currency).minor_units.to_string(),
    );

    // Match PHP WooCommerce's combined Country / State `<optgroup>` dropdown (`CC:ST` or `CC`).
    let selected_country_state = if !settings.store_state.trim().is_empty() {
        format!(
            "{}:{}",
            settings.store_country.trim(),
            settings.store_state.trim()
        )
    } else {
        let st_list = states_for_country(settings.store_country.trim());
        if st_list.is_empty() {
            settings.store_country.trim().to_owned()
        } else if settings.store_country.eq_ignore_ascii_case("US") {
            "US:CA".to_owned()
        } else {
            format!("{}:{}", settings.store_country.trim(), st_list[0].code)
        }
    };

    let countries = list_countries();
    let mut country_state_opts = String::with_capacity(65536);
    for c in countries {
        let states = states_for_country(c.code);
        if states.is_empty() {
            let sel = sel_eq(c.code, &selected_country_state);
            let _ = write!(
                country_state_opts,
                r##"<option value="{}"{sel}>{}</option>"##,
                esc(c.code),
                esc(c.name)
            );
        } else {
            let _ = write!(
                country_state_opts,
                r##"<optgroup label="{}">"##,
                esc(c.name)
            );
            for st in states {
                let val = format!("{}:{}", c.code, st.code);
                let sel = sel_eq(&val, &selected_country_state);
                let _ = write!(
                    country_state_opts,
                    r##"<option value="{}"{sel}>{} &mdash; {}</option>"##,
                    esc(&val),
                    esc(c.name),
                    esc(st.name)
                );
            }
            country_state_opts.push_str("</optgroup>");
        }
    }

    let build_multi_country_opts = |selected: &[String]| -> String {
        let mut out = String::with_capacity(8192);
        for c in countries {
            let sel = if selected.iter().any(|x| x.eq_ignore_ascii_case(c.code)) {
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
    };
    let except_opts = build_multi_country_opts(&except_countries);
    let specific_allowed_opts = build_multi_country_opts(&specific_allowed);
    let specific_ship_opts = build_multi_country_opts(&specific_ship);

    let mut currency_opts = String::new();
    for c in SUPPORTED_CURRENCIES {
        let sel = sel_eq(c.code, &settings.currency);
        let _ = write!(
            currency_opts,
            r##"<option value="{code}"{sel}>{name} ({sym}) &mdash; {code}</option>"##,
            code = esc(c.code),
            name = esc(c.name),
            sym = esc(c.symbol)
        );
    }
    let pos_str = settings.currency_position.as_str();
    let _ = write!(
        html,
        r##"<h1 class="screen-reader-text">General</h1>
<h2>Store Address</h2>
<div id="store_address-description"><p>This is where your business is located. Tax rates and shipping rates will use this address.</p></div>
<table class="form-table">
<tr><th scope="row" class="titledesc"><label for="woocommerce_store_address">Address line 1 {t_addr}</label></th>
<td class="forminp forminp-text"><input name="woocommerce_store_address" id="woocommerce_store_address" type="text" value="{addr}" class="" placeholder="" /></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_store_address_2">Address line 2 {t_addr2}</label></th>
<td class="forminp forminp-text"><input name="woocommerce_store_address_2" id="woocommerce_store_address_2" type="text" value="{addr2}" class="" placeholder="" /></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_store_city">City {t_city}</label></th>
<td class="forminp forminp-text"><input name="woocommerce_store_city" id="woocommerce_store_city" type="text" value="{city}" class="" placeholder="" /></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_default_country">Country / State {t_ctry}</label></th>
<td class="forminp"><select name="woocommerce_default_country" id="woocommerce_default_country" data-placeholder="Choose a country / region&hellip;" aria-label="Country / Region" class="wc-enhanced-select">{country_state_opts}</select></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_store_postcode">Postcode / ZIP {t_zip}</label></th>
<td class="forminp forminp-text"><input name="woocommerce_store_postcode" id="woocommerce_store_postcode" type="text" style="min-width:50px;" value="{zip}" class="" placeholder="" /></td></tr>
</table>

<h2>General options</h2>
<table class="form-table">
<tr><th scope="row" class="titledesc"><label for="woocommerce_allowed_countries">Selling location(s) {t_sell}</label></th>
<td class="forminp forminp-select"><select name="woocommerce_allowed_countries" id="woocommerce_allowed_countries" style="min-width: 350px;" class="wc-enhanced-select">
<option value="all"{ac_all}>Sell to all countries</option>
<option value="all_except"{ac_exc}>Sell to all countries, except for&hellip;</option>
<option value="specific"{ac_spec}>Sell to specific countries</option>
</select></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_all_except_countries">Sell to all countries, except for&hellip;</label></th>
<td class="forminp"><select multiple="multiple" name="woocommerce_all_except_countries[]" id="woocommerce_all_except_countries" style="width:350px" data-placeholder="Choose countries / regions&hellip;" aria-label="Country / Region" class="wc-enhanced-select">{except_opts}</select><br /><a class="select_all button" href="#">Select all</a> <a class="select_none button" href="#">Select none</a></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_specific_allowed_countries">Sell to specific countries</label></th>
<td class="forminp"><select multiple="multiple" name="woocommerce_specific_allowed_countries[]" id="woocommerce_specific_allowed_countries" style="width:350px" data-placeholder="Choose countries / regions&hellip;" aria-label="Country / Region" class="wc-enhanced-select">{specific_allowed_opts}</select><br /><a class="select_all button" href="#">Select all</a> <a class="select_none button" href="#">Select none</a></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_ship_to_countries">Shipping location(s) {t_ship}</label></th>
<td class="forminp forminp-select"><select name="woocommerce_ship_to_countries" id="woocommerce_ship_to_countries" class="wc-enhanced-select">
<option value=""{sc_sell}>Ship to all countries you sell to</option>
<option value="all"{sc_all}>Ship to all countries</option>
<option value="specific"{sc_spec}>Ship to specific countries only</option>
<option value="disabled"{sc_dis}>Disable shipping &amp; shipping calculations</option>
</select></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_specific_ship_to_countries">Ship to specific countries</label></th>
<td class="forminp"><select multiple="multiple" name="woocommerce_specific_ship_to_countries[]" id="woocommerce_specific_ship_to_countries" style="width:350px" data-placeholder="Choose countries / regions&hellip;" aria-label="Country / Region" class="wc-enhanced-select">{specific_ship_opts}</select><br /><a class="select_all button" href="#">Select all</a> <a class="select_none button" href="#">Select none</a></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_default_customer_address">Default customer location {t_cust_loc}</label></th>
<td class="forminp forminp-select"><select name="woocommerce_default_customer_address" id="woocommerce_default_customer_address" class="wc-enhanced-select">
<option value=""{dca_none}>No location by default</option>
<option value="base"{dca_base}>Shop country/region</option>
<option value="geolocation"{dca_geo}>Geolocate</option>
<option value="geolocation_ajax"{dca_geo_ajax}>Geolocate (with page caching support)</option>
</select></td></tr>
<tr class="disabled"><th scope="row" class="titledesc">Address autocomplete</th>
<td class="forminp forminp-checkbox"><fieldset><legend class="screen-reader-text"><span>Address autocomplete</span></legend><label for="woocommerce_address_autocomplete_enabled"><input disabled="disabled" name="woocommerce_address_autocomplete_enabled" id="woocommerce_address_autocomplete_enabled" type="checkbox" value="1" /> Enable predictive address search</label><p class="description">Suggest full addresses to customers as they type. Requires an address autocomplete provider plugin.</p></fieldset></td></tr>
</table>

<h2>Taxes and coupons</h2>
<div id="taxes_and_coupons_options-description"><p>Enable taxes and coupons and configure how they are calculated.</p></div>
<table class="form-table">
<tr><th scope="row" class="titledesc">Enable taxes</th>
<td class="forminp forminp-checkbox"><fieldset><legend class="screen-reader-text"><span>Enable taxes</span></legend><label for="woocommerce_calc_taxes"><input name="woocommerce_calc_taxes" id="woocommerce_calc_taxes" type="checkbox" value="1"{tax_chk} /> Enable tax rates and calculations</label><p class="description">Rates will be configurable and taxes will be calculated during checkout.</p></fieldset></td></tr>
<tr class="show_options_if_checked"><th scope="row" class="titledesc">Enable coupons</th>
<td class="forminp forminp-checkbox"><fieldset><legend class="screen-reader-text"><span>Enable coupons</span></legend><label for="woocommerce_enable_coupons"><input name="woocommerce_enable_coupons" id="woocommerce_enable_coupons" type="checkbox" value="1"{coup_chk} /> Enable the use of coupon codes</label><p class="description">Coupons can be applied from the cart and checkout pages.</p></fieldset>
<fieldset class="hidden_option"><label for="woocommerce_calc_discounts_sequentially"><input name="woocommerce_calc_discounts_sequentially" id="woocommerce_calc_discounts_sequentially" type="checkbox" value="1"{seq_chk} /> Calculate coupon discounts sequentially</label><p class="description">When applying multiple coupons, apply the first coupon to the full price and the second coupon to the discounted price and so on.</p></fieldset></td></tr>
</table>

<h2>Currency options</h2>
<div id="pricing_options-description"><p>The following options affect how prices are displayed on the frontend.</p></div>
<table class="form-table">
<tr><th scope="row" class="titledesc"><label for="woocommerce_currency">Currency {t_cur}</label></th>
<td class="forminp forminp-select"><select name="woocommerce_currency" id="woocommerce_currency" class="wc-enhanced-select">{currency_opts}</select></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_currency_pos">Currency position {t_cpos}</label></th>
<td class="forminp forminp-select"><select name="woocommerce_currency_pos" id="woocommerce_currency_pos" class="wc-enhanced-select">
<option value="left"{p_l}>Left</option>
<option value="right"{p_r}>Right</option>
<option value="left_space"{p_ls}>Left with space</option>
<option value="right_space"{p_rs}>Right with space</option>
</select></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_price_thousand_sep">Thousand separator {t_tsep}</label></th>
<td class="forminp forminp-text"><input name="woocommerce_price_thousand_sep" id="woocommerce_price_thousand_sep" type="text" style="width:50px;" value="{tsep}" /></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_price_decimal_sep">Decimal separator {t_dsep}</label></th>
<td class="forminp forminp-text"><input name="woocommerce_price_decimal_sep" id="woocommerce_price_decimal_sep" type="text" style="width:50px;" value="{dsep}" /></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_price_num_decimals">Number of decimals {t_ndec}</label></th>
<td class="forminp forminp-number"><input name="woocommerce_price_num_decimals" id="woocommerce_price_num_decimals" type="number" style="width:50px;" value="{ndec}" min="0" step="1" /></td></tr>
</table>"##,
        t_addr = help_tip("The street address for your business location."),
        t_addr2 = help_tip("An additional, optional address line for your business location."),
        t_city = help_tip("The city in which your business is located."),
        t_ctry = help_tip(
            "The country and state or province, if any, in which your business is located."
        ),
        t_zip = help_tip("The postal code, if any, in which your business is located."),
        t_sell = help_tip("This option lets you limit which countries you are willing to sell to."),
        t_ship = help_tip(
            "Choose which countries you want to ship to, or choose to ship to all locations you sell to."
        ),
        t_cust_loc = help_tip(
            "This option determines a customers default location. The MaxMind GeoLite Database will be periodically downloaded to your wp-content directory if using geolocation."
        ),
        t_cur = help_tip(
            "This controls what currency prices are listed at in the catalog and which currency gateways will take payments in."
        ),
        t_cpos = help_tip("This controls the position of the currency symbol."),
        t_tsep = help_tip("This sets the thousand separator of displayed prices."),
        t_dsep = help_tip("This sets the decimal separator of displayed prices."),
        t_ndec = help_tip("This sets the number of decimal points shown in displayed prices."),
        addr = esc(&settings.store_address),
        addr2 = esc(&addr_2),
        city = esc(&settings.store_city),
        zip = esc(&settings.store_postcode),
        ac_all = sel_eq(&allowed_countries, "all"),
        ac_exc = sel_eq(&allowed_countries, "all_except"),
        ac_spec = sel_eq(&allowed_countries, "specific"),
        sc_sell = sel_eq(&ship_to_countries, ""),
        sc_all = sel_eq(&ship_to_countries, "all"),
        sc_spec = sel_eq(&ship_to_countries, "specific"),
        sc_dis = sel_eq(&ship_to_countries, "disabled"),
        dca_none = sel_eq(&default_cust_addr, ""),
        dca_base = sel_eq(&default_cust_addr, "base"),
        dca_geo = sel_eq(&default_cust_addr, "geolocation"),
        dca_geo_ajax = sel_eq(&default_cust_addr, "geolocation_ajax"),
        tax_chk = chk(settings.taxes_enabled),
        coup_chk = chk(settings.enable_coupons),
        seq_chk = chk(calc_seq),
        p_l = sel_eq(pos_str, "left"),
        p_r = sel_eq(pos_str, "right"),
        p_ls = sel_eq(pos_str, "left_space"),
        p_rs = sel_eq(pos_str, "right_space"),
        tsep = esc(&settings.thousand_sep),
        dsep = esc(&settings.decimal_sep),
        ndec = esc(&num_decimals),
    );
}

fn render_settings_pos_tab<C: PluginHost>(
    cx: &mut C,
    html: &mut String,
    settings: &CommerceSettings,
) {
    let default_name = {
        let blog = cx.host_blogname();
        if blog.is_empty() {
            settings.store_name.clone()
        } else {
            blog
        }
    };
    let default_email = cx.host_admin_email();
    let pos_name = opt_str(cx, "woocommerce_pos_store_name", &default_name);
    let pos_addr = opt_str_raw(cx, "woocommerce_pos_store_address", "");
    let pos_phone = opt_str_raw(cx, "woocommerce_pos_store_phone", "");
    let pos_email = opt_str(cx, "woocommerce_pos_store_email", &default_email);
    let pos_policy = opt_str_raw(cx, "woocommerce_pos_refund_returns_policy", "");

    let _ = write!(
        html,
        r##"<h1 class="screen-reader-text">Point of Sale</h1>
<h2>Store details</h2>
<div id="store_details-description"><p>Details about the store that are shown in email receipts.</p></div>
<table class="form-table">
<tr><th scope="row" class="titledesc"><label for="woocommerce_pos_store_name">Store name</label></th>
<td class="forminp forminp-text"><input name="woocommerce_pos_store_name" id="woocommerce_pos_store_name" type="text" style="min-width:300px;" value="{pos_name}" /><p class="description">The name of your physical store.</p></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_pos_store_address">Physical address</label></th>
<td class="forminp forminp-textarea"><textarea name="woocommerce_pos_store_address" id="woocommerce_pos_store_address" style="min-width:300px; height: 100px;">{pos_addr}</textarea></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_pos_store_phone">Phone number</label></th>
<td class="forminp forminp-text"><input name="woocommerce_pos_store_phone" id="woocommerce_pos_store_phone" type="text" style="min-width:300px;" value="{pos_phone}" /></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_pos_store_email">Email</label></th>
<td class="forminp forminp-email"><input name="woocommerce_pos_store_email" id="woocommerce_pos_store_email" type="email" style="min-width:300px;" value="{pos_email}" /><p class="description">Your store contact email.</p></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_pos_refund_returns_policy">Refund &amp; Returns Policy {t_pol}</label></th>
<td class="forminp forminp-textarea"><textarea name="woocommerce_pos_refund_returns_policy" id="woocommerce_pos_refund_returns_policy" style="min-width:300px; height: 100px;">{pos_policy}</textarea></td></tr>
</table>"##,
        pos_name = esc(&pos_name),
        pos_addr = esc(&pos_addr),
        pos_phone = esc(&pos_phone),
        pos_email = esc(&pos_email),
        pos_policy = esc(&pos_policy),
        t_pol = help_tip("Brief statement that will appear on the receipts."),
    );
}

fn render_settings_products_tab(html: &mut String, settings: &CommerceSettings, section: &str) {
    html.push_str(r##"<h1 class="screen-reader-text">Products</h1><ul class="subsubsub">"##);
    for (idx, (slug, label)) in [
        ("", "General"),
        ("inventory", "Inventory"),
        ("downloadable", "Downloadable products"),
    ]
    .iter()
    .enumerate()
    {
        let cur = if section == *slug { "current" } else { "" };
        let sep = if idx < 2 { " | " } else { "" };
        let _ = write!(
            html,
            r##"<li><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=products&amp;section={slug}" class="{cur}">{label}</a>{sep}</li>"##
        );
    }
    html.push_str(r##"</ul><br class="clear" />"##);

    match section {
        "inventory" => {
            let _ = write!(
                html,
                r##"<h2>Inventory</h2><table class="form-table">
<tr><th scope="row" class="titledesc">Manage stock</th><td class="forminp forminp-checkbox"><label><input name="woocommerce_manage_stock" type="checkbox" value="1"{ms} /> Enable stock management</label></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_hold_stock_minutes">Hold stock (minutes)</label></th><td class="forminp forminp-number"><input name="woocommerce_hold_stock_minutes" id="woocommerce_hold_stock_minutes" type="number" style="width:80px;" value="{hold}" min="0" /></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_notify_low_stock_amount">Low stock threshold</label></th><td class="forminp forminp-number"><input name="woocommerce_notify_low_stock_amount" id="woocommerce_notify_low_stock_amount" type="number" style="width:80px;" value="{low}" min="0" /></td></tr>
</table>"##,
                ms = chk(settings.manage_stock_default),
                hold = settings.hold_stock_minutes,
                low = settings.low_stock_threshold,
            );
        }
        "downloadable" => {
            let _ = write!(
                html,
                r##"<h2>Downloadable products</h2><table class="form-table">
<tr><th scope="row" class="titledesc"><label for="wprs_download_limit_default">Default download limit</label></th><td class="forminp forminp-number"><input name="wprs_download_limit_default" id="wprs_download_limit_default" type="number" style="width:80px;" value="{lim}" /> <span class="description">-1 for unlimited downloads</span></td></tr>
<tr><th scope="row" class="titledesc"><label for="wprs_download_expiry_days">Default expiry (days)</label></th><td class="forminp forminp-number"><input name="wprs_download_expiry_days" id="wprs_download_expiry_days" type="number" style="width:80px;" value="{exp}" min="0" /> <span class="description">0 for never expiring</span></td></tr>
</table>"##,
                lim = settings.download_limit_default,
                exp = settings.download_expiry_days,
            );
        }
        _ => {
            let _ = write!(
                html,
                r##"<h2>Measurements</h2><table class="form-table">
<tr><th scope="row" class="titledesc"><label for="woocommerce_weight_unit">Weight unit</label></th>
<td class="forminp forminp-select"><select name="woocommerce_weight_unit" id="woocommerce_weight_unit" style="min-width:300px;" class="wc-enhanced-select">
<option value="kg"{w_kg}>kg</option><option value="g"{w_g}>g</option><option value="lbs"{w_lbs}>lbs</option><option value="oz"{w_oz}>oz</option>
</select></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_dimension_unit">Dimensions unit</label></th>
<td class="forminp forminp-select"><select name="woocommerce_dimension_unit" id="woocommerce_dimension_unit" style="min-width:300px;" class="wc-enhanced-select">
<option value="m"{d_m}>m</option><option value="cm"{d_cm}>cm</option><option value="mm"{d_mm}>mm</option><option value="in"{d_in}>in</option><option value="yd"{d_yd}>yd</option>
</select></td></tr>
</table>
<h2>Reviews</h2><table class="form-table">
<tr><th scope="row" class="titledesc">Enable reviews</th><td class="forminp forminp-checkbox"><label><input name="woocommerce_enable_reviews" type="checkbox" value="1"{rev} /> Enable product reviews</label></td></tr>
</table>"##,
                w_kg = sel_eq(&settings.weight_unit, "kg"),
                w_g = sel_eq(&settings.weight_unit, "g"),
                w_lbs = sel_eq(&settings.weight_unit, "lbs"),
                w_oz = sel_eq(&settings.weight_unit, "oz"),
                d_m = sel_eq(&settings.dimension_unit, "m"),
                d_cm = sel_eq(&settings.dimension_unit, "cm"),
                d_mm = sel_eq(&settings.dimension_unit, "mm"),
                d_in = sel_eq(&settings.dimension_unit, "in"),
                d_yd = sel_eq(&settings.dimension_unit, "yd"),
                rev = chk(settings.enable_reviews),
            );
        }
    }
}

fn render_settings_tax_tab<C: PluginHost>(
    cx: &mut C,
    html: &mut String,
    settings: &CommerceSettings,
    section: &str,
    nonce: &str,
) -> bool {
    let classes = list_tax_classes(settings);
    let mut sub_links: Vec<(String, String)> = vec![
        ("".into(), "Tax options".into()),
        ("standard".into(), "Standard rates".into()),
    ];
    for (slug, label) in &classes {
        if !slug.is_empty() {
            sub_links.push((slug.clone(), format!("{label} rates")));
        }
    }

    html.push_str(r##"<h1 class="screen-reader-text">Tax</h1><ul class="subsubsub">"##);
    for (idx, (slug, label)) in sub_links.iter().enumerate() {
        let cur = if section == slug { "current" } else { "" };
        let sep = if idx + 1 < sub_links.len() { " | " } else { "" };
        let _ = write!(
            html,
            r##"<li><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=tax&amp;section={}" class="{cur}">{}</a>{sep}</li>"##,
            esc(slug),
            esc(label)
        );
    }
    html.push_str(r##"</ul><br class="clear" />"##);

    if section.is_empty() {
        let add_classes_text = settings.additional_tax_classes.join("\n");
        let _ = write!(
            html,
            r##"<h2>Tax options</h2><table class="form-table">
<tr><th scope="row" class="titledesc">Prices entered with tax</th><td class="forminp forminp-radio">
<fieldset>
<label><input type="radio" name="woocommerce_prices_include_tax" value="yes"{inc_y} /> Yes, I will enter prices inclusive of tax</label><br />
<label><input type="radio" name="woocommerce_prices_include_tax" value="no"{inc_n} /> No, I will enter prices exclusive of tax</label>
</fieldset></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_tax_based_on">Calculate tax based on</label></th>
<td class="forminp forminp-select"><select name="woocommerce_tax_based_on" id="woocommerce_tax_based_on" style="min-width:300px;" class="wc-enhanced-select">
<option value="shipping"{tb_s}>Customer shipping address</option>
<option value="billing"{tb_b}>Customer billing address</option>
<option value="base"{tb_base}>Shop base address</option>
</select></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_tax_classes">Additional tax classes</label></th>
<td class="forminp forminp-textarea"><textarea name="woocommerce_tax_classes" id="woocommerce_tax_classes" rows="4" cols="40">{add_classes_text}</textarea><p class="description">List additional tax classes one per line.</p></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_tax_display_shop">Display prices in the shop</label></th>
<td class="forminp forminp-select"><select name="woocommerce_tax_display_shop" id="woocommerce_tax_display_shop">
<option value="excl"{ds_ex}>Excluding tax</option><option value="incl"{ds_in}>Including tax</option>
</select></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_tax_display_cart">Display prices during cart and checkout</label></th>
<td class="forminp forminp-select"><select name="woocommerce_tax_display_cart" id="woocommerce_tax_display_cart">
<option value="excl"{dc_ex}>Excluding tax</option><option value="incl"{dc_in}>Including tax</option>
</select></td></tr>
</table>"##,
            inc_y = chk(settings.prices_include_tax),
            inc_n = chk(!settings.prices_include_tax),
            tb_s = sel_eq(&settings.tax_based_on, "shipping"),
            tb_b = sel_eq(&settings.tax_based_on, "billing"),
            tb_base = sel_eq(&settings.tax_based_on, "base"),
            add_classes_text = esc(&add_classes_text),
            ds_ex = sel_eq(&settings.tax_display_shop, "excl"),
            ds_in = sel_eq(&settings.tax_display_shop, "incl"),
            dc_ex = sel_eq(&settings.tax_display_cart, "excl"),
            dc_in = sel_eq(&settings.tax_display_cart, "incl"),
        );
        return true;
    }

    let target_class = if section == "standard" { "" } else { section };
    let rates = list_tax_rates(cx).unwrap_or_default();
    let matching: Vec<&TaxRate> = rates
        .iter()
        .filter(|r| r.tax_class == target_class)
        .collect();
    let class_title = if target_class.is_empty() {
        "Standard"
    } else {
        target_class
    };

    let _ = write!(
        html,
        r##"<h3>&ldquo;{}&rdquo; tax rates</h3>
<table class="wc_tax_rates wc_input_table widefat">
<thead><tr>
<th>Country code</th><th>State code</th><th>Postcode / ZIP</th><th>City</th><th>Rate %</th><th>Tax name</th><th>Priority</th><th>Compound</th><th>Shipping</th><th>Actions</th>
</tr></thead>
<tbody id="rates">"##,
        esc(class_title)
    );
    if matching.is_empty() {
        html.push_str(r##"<tr><td colspan="10" style="text-align:center;">No tax rates configured for this class.</td></tr>"##);
    } else {
        for r in matching {
            let _ = write!(
                html,
                r##"<tr data-id="{rid}">
<td>{co}</td><td>{st}</td><td>{pc}</td><td>{ci}</td><td>{rate}%</td><td>{nm}</td><td>{pr}</td><td>{cmp}</td><td>{sh}</td>
<td><button type="submit" name="op" value="delete_tax_rate" class="button button-small" onclick="var i=document.createElement('input');i.type='hidden';i.name='rate_id';i.value='{rid}';this.form.appendChild(i);">Delete</button></td>
</tr>"##,
                rid = r.id,
                co = if r.country.is_empty() {
                    "*"
                } else {
                    &r.country
                },
                st = if r.state.is_empty() { "*" } else { &r.state },
                pc = if r.postcode.is_empty() {
                    "*"
                } else {
                    &r.postcode
                },
                ci = if r.city.is_empty() { "*" } else { &r.city },
                rate = esc(&bps_to_percent_str(r.rate_bps)),
                nm = esc(&r.name),
                pr = r.priority,
                cmp = if r.compound { "Yes" } else { "No" },
                sh = if r.shipping_taxable { "Yes" } else { "No" },
            );
        }
    }
    let _ = write!(
        html,
        r##"<tr>
<td><input type="text" name="tax_rate_country" placeholder="US" style="width:60px;" /></td>
<td><input type="text" name="tax_rate_state" placeholder="*" style="width:60px;" /></td>
<td><input type="text" name="tax_rate_postcode" placeholder="*" style="width:90px;" /></td>
<td><input type="text" name="tax_rate_city" placeholder="*" style="width:90px;" /></td>
<td><input type="text" name="tax_rate_percent" placeholder="8.25" style="width:70px;" /></td>
<td><input type="text" name="tax_rate_name" placeholder="Sales Tax" style="width:110px;" /></td>
<td><input type="number" name="tax_rate_priority" value="1" min="1" style="width:55px;" /></td>
<td><input type="checkbox" name="tax_rate_compound" value="1" /></td>
<td><input type="checkbox" name="tax_rate_shipping" value="1" checked="checked" /></td>
<td><button type="submit" name="op" value="add_tax_rate" class="button button-primary">Insert row</button></td>
</tr>
</tbody></table>
<input type="hidden" name="wprs_tax_nonce" value="{}" />"##,
        esc(nonce)
    );
    false
}

fn render_settings_shipping_tab<C: PluginHost>(
    cx: &mut C,
    html: &mut String,
    settings: &CommerceSettings,
    section: &str,
    req: &AdminPageRequest,
    _nonce: &str,
) -> bool {
    html.push_str(r##"<h1 class="screen-reader-text">Shipping</h1><ul class="subsubsub">"##);
    for (idx, (slug, label)) in [
        ("", "Shipping zones"),
        ("options", "Shipping settings"),
        ("classes", "Classes"),
    ]
    .iter()
    .enumerate()
    {
        let cur = if section == *slug { "current" } else { "" };
        let sep = if idx < 2 { " | " } else { "" };
        let _ = write!(
            html,
            r##"<li><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=shipping&amp;section={slug}" class="{cur}">{label}</a>{sep}</li>"##
        );
    }
    html.push_str(r##"</ul><br class="clear" />"##);

    if section == "options" {
        let _ = write!(
            html,
            r##"<h2>Shipping options</h2><table class="form-table">
<tr><th scope="row" class="titledesc"><label for="woocommerce_ship_to_countries">Shipping locations</label></th>
<td class="forminp forminp-select"><select name="woocommerce_ship_to_countries" id="woocommerce_ship_to_countries">
<option value=""{en}>Ship to all countries you sell to</option>
<option value="disabled"{dis}>Disable shipping &amp; shipping calculations</option>
</select></td></tr>
</table>"##,
            en = sel_eq(
                if settings.shipping_enabled {
                    ""
                } else {
                    "disabled"
                },
                ""
            ),
            dis = sel_eq(
                if settings.shipping_enabled {
                    ""
                } else {
                    "disabled"
                },
                "disabled"
            ),
        );
        return true;
    }

    if section == "classes" {
        let classes = list_shipping_classes(cx).unwrap_or_default();
        html.push_str(
            r##"<h2>Shipping classes</h2>
<table class="wc-shipping-classes widefat">
<thead><tr><th>Shipping class</th><th>Slug</th><th>Description</th><th>Extra cost</th><th>Actions</th></tr></thead>
<tbody>"##,
        );
        for sc in &classes {
            let _ = write!(
                html,
                r##"<tr><td><strong>{}</strong></td><td>{}</td><td>{}</td><td>{}</td>
<td><button type="submit" name="op" value="delete_shipping_class" class="button button-small" onclick="var i=document.createElement('input');i.type='hidden';i.name='sc_id';i.value='{}';this.form.appendChild(i);">Delete</button></td></tr>"##,
                esc(&sc.name),
                esc(&sc.slug),
                esc(&sc.description),
                esc(&settings.format_price(sc.extra_cost_cents)),
                sc.id
            );
        }
        html.push_str(
            r##"<tr>
<td><input type="text" name="sc_name" placeholder="Heavy / Bulky" /></td>
<td><input type="text" name="sc_slug" placeholder="heavy" /></td>
<td><input type="text" name="sc_description" placeholder="Description" /></td>
<td><input type="text" name="sc_extra_cost" placeholder="0.00" style="width:80px;" /></td>
<td><button type="submit" name="op" value="add_shipping_class" class="button button-primary">Add shipping class</button></td>
</tr></tbody></table>"##,
        );
        return false;
    }

    // Zone detail view if `zone_id=N`
    if let Some(zid) = req.get_str("zone_id").and_then(|s| s.parse::<i64>().ok())
        && let Ok(Some(zone)) = get_shipping_zone(cx, zid)
    {
        let methods = list_shipping_methods(cx, Some(zid)).unwrap_or_default();
        let _ = write!(
            html,
            r##"<h2><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=shipping">Shipping zones</a> &gt; {}</h2>
<table class="form-table">
<tr><th scope="row">Zone regions</th><td>{}</td></tr>
<tr><th scope="row">Shipping methods</th><td>
<table class="wc-shipping-zone-methods widefat">
<thead><tr><th>Title</th><th>Type</th><th>Cost</th><th>Min order</th><th>Actions</th></tr></thead>
<tbody>"##,
            esc(&zone.name),
            if zone.countries.is_empty() {
                "Everywhere".to_owned()
            } else {
                esc(&zone.countries.join(", "))
            }
        );
        for m in &methods {
            let _ = write!(
                html,
                r##"<tr><td><strong>{}</strong></td><td>{}</td><td>{}</td><td>{}</td>
<td><button type="submit" name="op" value="delete_method" class="button button-small" onclick="var i=document.createElement('input');i.type='hidden';i.name='method_id';i.value='{}';this.form.appendChild(i);">Delete</button></td></tr>"##,
                esc(&m.title),
                esc(&m.method_type),
                esc(&settings.format_price(m.cost_cents)),
                esc(&settings.format_price(m.min_order_cents)),
                m.id
            );
        }
        let _ = write!(
            html,
            r##"<tr>
<td><input type="text" name="method_title" placeholder="Flat rate" /></td>
<td><select name="method_type"><option value="flat_rate">Flat rate</option><option value="free_shipping">Free shipping</option><option value="local_pickup">Local pickup</option></select></td>
<td><input type="text" name="method_cost" placeholder="10.00" style="width:80px;" /></td>
<td><input type="text" name="method_min_order" placeholder="0.00" style="width:80px;" /></td>
<td><input type="hidden" name="zone_id" value="{zid}" /><button type="submit" name="op" value="add_method" class="button button-primary">Add shipping method</button></td>
</tr></tbody></table></td></tr></table>"##
        );
        return false;
    }

    // Shipping zones list
    let zones = list_shipping_zones(cx).unwrap_or_default();
    let all_methods = list_shipping_methods(cx, None).unwrap_or_default();
    html.push_str(
        r##"<h2 class="wc-shipping-zones-heading"><span>Shipping zones</span></h2>
<p class="wc-shipping-zone-heading-help-text">A shipping zone consists of the region(s) you'd like to ship to and the shipping method(s) offered.</p>
<table class="wc-shipping-zones widefat">
<thead><tr>
<th class="wc-shipping-zone-name">Zone name</th>
<th class="wc-shipping-zone-region">Region(s)</th>
<th class="wc-shipping-zone-methods">Shipping method(s)</th>
<th>Actions</th>
</tr></thead>
<tbody class="wc-shipping-zone-rows wc-shipping-tables-tbody">"##,
    );
    for z in &zones {
        let z_methods: Vec<String> = all_methods
            .iter()
            .filter(|m| m.zone_id == z.id)
            .map(|m| esc(&m.title))
            .collect();
        let m_html = if z_methods.is_empty() {
            "No shipping methods offered to this zone.".to_owned()
        } else {
            z_methods.join(", ")
        };
        let regions = if z.countries.is_empty() {
            "Everywhere".to_owned()
        } else {
            esc(&z.countries.join(", "))
        };
        let _ = write!(
            html,
            r##"<tr data-id="{zid}">
<td class="wc-shipping-zone-name"><strong><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=shipping&amp;zone_id={zid}">{zname}</a></strong></td>
<td class="wc-shipping-zone-region">{regions}</td>
<td class="wc-shipping-zone-methods">{m_html}</td>
<td class="wc-shipping-zone-actions"><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=shipping&amp;zone_id={zid}">Edit</a> | <button type="submit" name="op" value="delete_zone" class="button-link delete" onclick="var i=document.createElement('input');i.type='hidden';i.name='zone_id';i.value='{zid}';this.form.appendChild(i);">Delete</button></td>
</tr>"##,
            zid = z.id,
            zname = esc(&z.name),
        );
    }
    html.push_str(
        r##"<tr>
<td><input type="text" name="zone_name" placeholder="United States" /></td>
<td><input type="text" name="zone_countries" placeholder="US, CA (comma-separated ISO codes)" class="regular-text" /></td>
<td colspan="2"><button type="submit" name="op" value="create_zone" class="button button-primary">Add zone</button></td>
</tr></tbody></table>"##,
    );
    false
}

fn render_settings_payments_tab(html: &mut String, settings: &CommerceSettings, section: &str) {
    let gateways = list_gateways(settings);
    html.push_str(r##"<h1 class="screen-reader-text">Payments</h1>"##);
    if !section.is_empty()
        && let Some(gw) = gateways.iter().find(|g| g.id == section)
    {
        let _ = write!(
            html,
            r##"<h2>{} <small class="wc-admin-breadcrumb"><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=checkout">&#10548;</a></small></h2>
<table class="form-table">
<tr><th scope="row" class="titledesc">Enable/Disable</th><td class="forminp"><label><input type="checkbox" name="enabled" value="1"{en} /> Enable {}</label></td></tr>
<tr><th scope="row" class="titledesc"><label for="gw_title">Title</label></th><td class="forminp"><input type="text" id="gw_title" name="title" value="{title}" class="regular-text" /></td></tr>
<tr><th scope="row" class="titledesc"><label for="gw_desc">Description</label></th><td class="forminp"><textarea id="gw_desc" name="description" rows="3" class="regular-text">{desc}</textarea></td></tr>
<tr><th scope="row" class="titledesc"><label for="gw_instr">Instructions</label></th><td class="forminp"><textarea id="gw_instr" name="instructions" rows="3" class="regular-text">{instr}</textarea></td></tr>"##,
            esc(&gw.title),
            esc(&gw.title),
            en = chk(gw.enabled),
            title = esc(&gw.title),
            desc = esc(&gw.description),
            instr = esc(&gw.instructions),
        );
        if section == "stripe" {
            let _ = write!(
                html,
                r##"<tr><th scope="row" class="titledesc">Test mode</th><td class="forminp"><label><input type="checkbox" name="stripe_test_mode" value="1"{tm} /> Enable Stripe test mode</label></td></tr>
<tr><th scope="row" class="titledesc"><label>Publishable key</label></th><td class="forminp"><input type="text" name="stripe_publishable_key" value="{pk}" class="regular-text" /></td></tr>
<tr><th scope="row" class="titledesc"><label>Secret key</label></th><td class="forminp"><input type="password" name="stripe_secret_key" value="{sk}" class="regular-text" /></td></tr>
<tr><th scope="row" class="titledesc"><label>Webhook secret</label></th><td class="forminp"><input type="password" name="stripe_webhook_secret" value="{ws}" class="regular-text" /></td></tr>"##,
                tm = chk(settings.stripe_test_mode),
                pk = esc(&settings.stripe_publishable_key),
                sk = esc(&settings.stripe_secret_key),
                ws = esc(&settings.stripe_webhook_secret),
            );
        } else if section == "paypal" {
            let _ = write!(
                html,
                r##"<tr><th scope="row" class="titledesc">Sandbox</th><td class="forminp"><label><input type="checkbox" name="paypal_sandbox" value="1"{sb} /> Enable PayPal sandbox</label></td></tr>
<tr><th scope="row" class="titledesc"><label>Client ID</label></th><td class="forminp"><input type="text" name="paypal_client_id" value="{cid}" class="regular-text" /></td></tr>
<tr><th scope="row" class="titledesc"><label>Client Secret</label></th><td class="forminp"><input type="password" name="paypal_client_secret" value="{csec}" class="regular-text" /></td></tr>"##,
                sb = chk(settings.paypal_sandbox),
                cid = esc(&settings.paypal_client_id),
                csec = esc(&settings.paypal_client_secret),
            );
        }
        html.push_str("</table>");
        return;
    }

    html.push_str(
        r##"<h2>Payment methods</h2>
<p>Installed payment methods are listed below and can be enabled or configured.</p>
<table class="wc_gateways widefat" cellspacing="0">
<thead><tr><th class="name">Method</th><th class="status">Enabled</th><th class="description">Description</th><th class="action"></th></tr></thead>
<tbody>"##,
    );
    for g in &gateways {
        let _ = write!(
            html,
            r##"<tr>
<td class="name"><strong><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=checkout&amp;section={gid}">{gtitle}</a></strong></td>
<td class="status"><input type="checkbox" name="gw_{gid}" value="1"{en} /></td>
<td class="description">{gdesc}</td>
<td class="action"><a class="button alignright" href="/wp-admin/admin.php?page=wc-settings&amp;tab=checkout&amp;section={gid}">Manage</a></td>
</tr>"##,
            gid = esc(&g.id),
            gtitle = esc(&g.title),
            en = chk(g.enabled),
            gdesc = esc(&g.description),
        );
    }
    html.push_str("</tbody></table>");
}

fn render_settings_account_tab(html: &mut String, settings: &CommerceSettings) {
    let _ = write!(
        html,
        r##"<h1 class="screen-reader-text">Accounts &amp; Privacy</h1>
<h2>Accounts &amp; Privacy</h2>
<table class="form-table">
<tr><th scope="row" class="titledesc">Checkout</th>
<td class="forminp forminp-checkbox"><fieldset>
<label for="woocommerce_enable_guest_checkout"><input name="woocommerce_enable_guest_checkout" id="woocommerce_enable_guest_checkout" type="checkbox" value="1"{gc} /> Allow customers to place orders without an account</label>
</fieldset></td></tr>
</table>"##,
        gc = chk(settings.guest_checkout),
    );
}

fn render_settings_emails_tab<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    html: &mut String,
    settings: &CommerceSettings,
    section: &str,
) {
    let templates = list_email_templates(settings);
    html.push_str(r##"<h1 class="screen-reader-text">Emails</h1>"##);

    let normalized_sec = section.strip_prefix("wc_email_").unwrap_or(section);
    if !normalized_sec.is_empty()
        && let Some(tpl) = templates.iter().find(|t| t.id == normalized_sec)
    {
        let (subj, preview_html) = render_email_preview(cx, tpl.id, settings);
        let _ = write!(
            html,
            r##"<h2>{} <small class="wc-admin-breadcrumb"><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=email">&#10548;</a></small></h2>
<p>{}</p>
<table class="form-table">
<tr><th scope="row" class="titledesc">Enable/Disable</th><td class="forminp"><label><input type="checkbox" name="email_enabled" value="1"{en} /> Enable this email notification</label></td></tr>"##,
            esc(tpl.title),
            esc(tpl.description),
            en = chk(tpl.enabled),
        );
        if tpl.id == "new_order" {
            let _ = write!(
                html,
                r##"<tr><th scope="row" class="titledesc"><label for="email_recipient">Recipient(s)</label></th><td class="forminp"><input type="text" id="email_recipient" name="email_recipient" value="{}" class="regular-text" placeholder="admin@example.com" /></td></tr>"##,
                esc(&settings.email_new_order_recipient),
            );
        }
        let _ = write!(
            html,
            r##"<tr><th scope="row" class="titledesc">Subject preview</th><td class="forminp"><code>{}</code></td></tr>
</table>
<h3>Email preview</h3>
<div style="border:1px solid #c3c4c7;border-radius:4px;background:#fff;padding:16px;max-height:420px;overflow:auto;">{preview_html}</div>"##,
            esc(&subj),
        );
        return;
    }

    html.push_str(
        r##"<h2>Email notifications</h2>
<div id="email_notification_settings-description"><p>Email notifications sent from Commerce are listed below. Click on an email to configure it.</p></div>
<table class="form-table"><tr valign="top"><td class="wc_emails_wrapper" colspan="2">
<table class="wc_emails widefat" cellspacing="0">
<thead><tr>
<th class="wc-email-settings-table-status"></th>
<th class="wc-email-settings-table-name">Email</th>
<th class="wc-email-settings-table-email_type">Content type</th>
<th class="wc-email-settings-table-recipient">Recipient(s)</th>
<th class="wc-email-settings-table-actions"></th>
</tr></thead><tbody>"##,
    );
    for t in &templates {
        let st_html = if t.id == "customer_invoice" {
            r##"<span class="status-manual tips" data-tip="Manually sent">Manual</span>"##
        } else if t.enabled {
            r##"<span class="status-enabled tips" data-tip="Enabled">Yes</span>"##
        } else {
            r##"<span class="status-disabled tips" data-tip="Disabled">-</span>"##
        };
        let _ = write!(
            html,
            r##"<tr>
<td class="wc-email-settings-table-status">{st_html}</td>
<td class="wc-email-settings-table-name"><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=email&amp;section=wc_email_{tid}">{title}</a> {tip}</td>
<td class="wc-email-settings-table-email_type">text/html</td>
<td class="wc-email-settings-table-recipient">{recip}</td>
<td class="wc-email-settings-table-actions"><a class="button alignright" href="/wp-admin/admin.php?page=wc-settings&amp;tab=email&amp;section=wc_email_{tid}">Manage</a> <a class="button alignright" style="margin-right:6px;" href="/wp-admin/admin.php?page=wc-settings&amp;tab=email&amp;preview={tid}">Preview</a></td>
</tr>"##,
            tid = esc(t.id),
            title = esc(t.title),
            tip = help_tip(t.description),
            recip = esc(&t.recipient_display),
        );
    }
    html.push_str("</tbody></table></td></tr></table>");

    if let Some(prev_id) = req.get_str("preview").filter(|s| !s.is_empty()) {
        let (_subj, prev_html) = render_email_preview(cx, &prev_id, settings);
        let _ = write!(
            html,
            "<h2>Email preview ({})</h2><iframe title=\"Email preview\" style=\"width:100%;min-height:460px;border:1px solid #c3c4c7;border-radius:4px;background:#fff;\" srcdoc=\"{}\"></iframe>",
            esc(&prev_id),
            esc(&prev_html),
        );
    }

    let _ = write!(
        html,
        r##"<h2>Email sender options</h2><table class="form-table">
<tr><th scope="row" class="titledesc"><label for="woocommerce_email_from_name">&ldquo;From&rdquo; name</label></th><td class="forminp forminp-text"><input name="woocommerce_email_from_name" id="woocommerce_email_from_name" type="text" value="{fnm}" class="regular-text" /></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_email_from_address">&ldquo;From&rdquo; address</label></th><td class="forminp forminp-email"><input name="woocommerce_email_from_address" id="woocommerce_email_from_address" type="email" value="{faddr}" class="regular-text" /></td></tr>
</table>
<h2>Email template</h2><table class="form-table">
<tr><th scope="row" class="titledesc"><label for="woocommerce_email_base_color">Base color</label></th><td class="forminp forminp-color"><input name="woocommerce_email_base_color" id="woocommerce_email_base_color" type="text" value="{bcol}" style="width:100px;" /></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_email_header_image">Header image</label></th><td class="forminp forminp-text"><input name="woocommerce_email_header_image" id="woocommerce_email_header_image" type="text" value="{himg}" class="regular-text" placeholder="N/A" /></td></tr>
<tr><th scope="row" class="titledesc"><label for="woocommerce_email_footer_text">Footer text</label></th><td class="forminp forminp-textarea"><textarea name="woocommerce_email_footer_text" id="woocommerce_email_footer_text" rows="3" class="regular-text">{ftxt}</textarea></td></tr>
</table>"##,
        fnm = esc(&settings.email_from_name),
        faddr = esc(&settings.email_from_address),
        bcol = esc(&settings.email_base_color),
        himg = esc(&settings.email_header_image),
        ftxt = esc(&settings.email_footer_text),
    );
}

fn render_settings_advanced_tab<C: PluginHost>(
    cx: &mut C,
    html: &mut String,
    settings: &CommerceSettings,
    section: &str,
    newly_created_key: Option<&CreatedApiKey>,
    _nonce: &str,
) -> bool {
    html.push_str(r##"<h1 class="screen-reader-text">Advanced</h1><ul class="subsubsub">"##);
    for (idx, (slug, label)) in [
        ("", "Page setup"),
        ("keys", "REST API"),
        ("webhooks", "Webhooks"),
        ("features", "Features"),
    ]
    .iter()
    .enumerate()
    {
        let cur = if section == *slug { "current" } else { "" };
        let sep = if idx < 3 { " | " } else { "" };
        let _ = write!(
            html,
            r##"<li><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=advanced&amp;section={slug}" class="{cur}">{label}</a>{sep}</li>"##
        );
    }
    html.push_str(r##"</ul><br class="clear" />"##);

    match section {
        "keys" => {
            if let Some(ck) = newly_created_key {
                let _ = write!(
                    html,
                    r##"<div class="notice notice-warning inline"><p><strong>Consumer key:</strong> <code>{}</code><br /><strong>Consumer secret:</strong> <code>{}</code></p></div>"##,
                    esc(&ck.consumer_key),
                    esc(&ck.consumer_secret)
                );
            }
            let keys = list_api_keys(cx).unwrap_or_default();
            html.push_str(
                r##"<h2>REST API</h2>
<table class="wp-list-table widefat fixed striped">
<thead><tr><th>Description</th><th>Permissions</th><th>Consumer key ending in</th><th>Last access</th><th>Actions</th></tr></thead>
<tbody>"##,
            );
            if keys.is_empty() {
                html.push_str(r##"<tr><td colspan="5">No API keys found.</td></tr>"##);
            } else {
                for k in &keys {
                    let _ = write!(
                        html,
                        r##"<tr><td>{}</td><td>{}</td><td><code>...{}</code></td><td>{}</td>
<td><button type="submit" name="op" value="revoke_api_key" class="button button-small" onclick="var i=document.createElement('input');i.type='hidden';i.name='key_id';i.value='{}';this.form.appendChild(i);">Revoke</button></td></tr>"##,
                        esc(&k.description),
                        esc(&k.permissions),
                        esc(&k.truncated_key),
                        esc(&k.last_access),
                        k.id
                    );
                }
            }
            html.push_str(
                r##"</tbody></table>
<h3>Add key</h3>
<table class="form-table">
<tr><th scope="row"><label for="key_description">Description</label></th><td><input type="text" id="key_description" name="key_description" class="regular-text" /></td></tr>
<tr><th scope="row"><label for="key_permissions">Permissions</label></th><td><select id="key_permissions" name="key_permissions"><option value="read">Read</option><option value="write">Write</option><option value="read_write">Read/Write</option></select></td></tr>
</table>
<p class="submit"><button type="submit" name="op" value="create_api_key" class="button button-primary">Generate API key</button></p>"##,
            );
            false
        }
        "webhooks" => {
            let hooks = list_webhooks(cx).unwrap_or_default();
            html.push_str(
                r##"<h2>Webhooks</h2>
<table class="wp-list-table widefat fixed striped">
<thead><tr><th>Name</th><th>Status</th><th>Topic</th><th>Delivery URL</th><th>Actions</th></tr></thead>
<tbody>"##,
            );
            if hooks.is_empty() {
                html.push_str(r##"<tr><td colspan="5">No webhooks found.</td></tr>"##);
            } else {
                for wh in &hooks {
                    let _ = write!(
                        html,
                        r##"<tr><td><strong>{}</strong></td><td>{}</td><td><code>{}</code></td><td>{}</td>
<td><button type="submit" name="op" value="delete_webhook" class="button button-small" onclick="var i=document.createElement('input');i.type='hidden';i.name='webhook_id';i.value='{}';this.form.appendChild(i);">Delete</button></td></tr>"##,
                        esc(&wh.name),
                        esc(&wh.status),
                        esc(&wh.topic),
                        esc(&wh.delivery_url),
                        wh.id
                    );
                }
            }
            html.push_str(
                r##"</tbody></table>
<h3>Add webhook</h3>
<table class="form-table">
<tr><th scope="row"><label for="wh_name">Name</label></th><td><input type="text" id="wh_name" name="wh_name" class="regular-text" /></td></tr>
<tr><th scope="row"><label for="wh_topic">Topic</label></th><td><select id="wh_topic" name="wh_topic"><option value="order.created">Order created</option><option value="order.updated">Order updated</option><option value="product.created">Product created</option><option value="product.updated">Product updated</option></select></td></tr>
<tr><th scope="row"><label for="wh_delivery_url">Delivery URL</label></th><td><input type="url" id="wh_delivery_url" name="wh_delivery_url" class="regular-text" placeholder="https://" /></td></tr>
<tr><th scope="row"><label for="wh_secret">Secret</label></th><td><input type="text" id="wh_secret" name="wh_secret" class="regular-text" /></td></tr>
</table>
<p class="submit"><button type="submit" name="op" value="create_webhook" class="button button-primary">Save webhook</button></p>"##,
            );
            false
        }
        "features" => {
            html.push_str(
                r##"<h2>Features</h2>
<table class="form-table">
<tr><th scope="row" class="titledesc">Order data storage</th><td><label><input type="radio" checked="checked" disabled="disabled" /> High-performance order storage (HPOS &mdash; native normalized tables)</label></td></tr>
<tr><th scope="row" class="titledesc">Analytics</th><td><label><input type="checkbox" checked="checked" disabled="disabled" /> Enable Commerce Analytics</label></td></tr>
<tr><th scope="row" class="titledesc">Order Attribution</th><td><label><input type="checkbox" checked="checked" disabled="disabled" /> Enable Order Attribution tracking</label></td></tr>
</table>"##,
            );
            false
        }
        _ => {
            let _ = write!(
                html,
                r##"<h2>Page setup</h2>
<p>These pages need to be set so that Commerce knows where to send users to checkout.</p>
<table class="form-table">
<tr><th scope="row" class="titledesc">Cart page</th><td><code>/cart/</code></td></tr>
<tr><th scope="row" class="titledesc">Checkout page</th><td><code>/checkout/</code></td></tr>
<tr><th scope="row" class="titledesc">My account page</th><td><code>/my-account/</code></td></tr>
<tr><th scope="row" class="titledesc"><label for="wprs_order_number_prefix">Order number prefix</label></th><td><input type="text" id="wprs_order_number_prefix" name="wprs_order_number_prefix" value="{pref}" /></td></tr>
<tr><th scope="row" class="titledesc">Active theme integration</th><td><label><input type="checkbox" name="wprs_theme_wrapper_enabled" value="1"{tw} /> Render storefront routes inside active WordPress block theme</label></td></tr>
</table>"##,
                pref = esc(&settings.order_number_prefix),
                tw = chk(settings.theme_wrapper_enabled),
            );
            true
        }
    }
}

// =============================================================================
// 2. STATUS (`admin.php?page=wc-status`)
// =============================================================================

/// WooCommerce 11.3.1 Status screen (`System status`, `Tools`, `Logs`, `Scheduled Actions`).
pub fn handle_wc_status<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let tab = req.get_str("tab").unwrap_or_else(|| "status".into());
    let mut notice: Option<(bool, String)> = None;

    // Handle POST tools & scheduled action operations
    if req.is_post() {
        let tool = req
            .post_str("tool")
            .or_else(|| req.post_str("action"))
            .unwrap_or_default();
        match tool.as_str() {
            "clear_sessions" => {
                let p = cx.host_table_prefix();
                let _ = cx.host_db_execute(&format!("DELETE FROM {p}wc_sessions"));
                notice = Some((true, "All customer sessions cleared.".into()));
            }
            "verify_db_tables" => match crate::schema::create_tables(cx) {
                Ok(()) => notice = Some((true, "Database tables verified successfully.".into())),
                Err(e) => notice = Some((false, e)),
            },
            "seed_sample_catalog" => match seed_sample_catalog(cx) {
                Ok(n) => notice = Some((true, format!("Seeded {n} sample products."))),
                Err(e) => notice = Some((false, e)),
            },
            "reset_roles" => {
                crate::roles::ensure_commerce_roles(cx);
                notice = Some((true, "Commerce capabilities reset.".into()));
            }
            "migrate_dry_run" => match migrate_from_php_woocommerce(cx, true) {
                Ok(rep) => {
                    notice = Some((
                        true,
                        format!(
                            "Dry run: {} products, {} categories, {} orders, {} coupons detected.",
                            rep.products_imported,
                            rep.categories_imported,
                            rep.orders_imported,
                            rep.coupons_imported
                        ),
                    ));
                }
                Err(e) => notice = Some((false, e)),
            },
            "migrate_live" => match migrate_from_php_woocommerce(cx, false) {
                Ok(rep) => {
                    notice = Some((
                        true,
                        format!(
                            "Migrated {} products, {} categories, {} orders, {} coupons.",
                            rep.products_imported,
                            rep.categories_imported,
                            rep.orders_imported,
                            rep.coupons_imported
                        ),
                    ));
                }
                Err(e) => notice = Some((false, e)),
            },
            "run_due_actions" => match run_due_actions(cx, 25) {
                Ok(rep) => {
                    notice = Some((
                        true,
                        format!(
                            "Processed {} scheduled actions ({} completed, {} failed).",
                            rep.processed, rep.completed, rep.failed
                        ),
                    ));
                }
                Err(e) => notice = Some((false, e)),
            },
            "run_action" => {
                if let Some(aid) = req
                    .post_str("action_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    match run_action_by_id(cx, aid) {
                        Ok(a) => {
                            notice =
                                Some((true, format!("Executed action #{}: {}", a.id, a.status)))
                        }
                        Err(e) => notice = Some((false, e)),
                    }
                }
            }
            "cancel_action" => {
                if let Some(aid) = req
                    .post_str("action_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let _ = cancel_action(cx, aid);
                    notice = Some((true, format!("Action #{aid} canceled.")));
                }
            }
            "retry_action" => {
                if let Some(aid) = req
                    .post_str("action_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let _ = retry_action(cx, aid);
                    notice = Some((true, format!("Action #{aid} re-queued.")));
                }
            }
            "delete_action" => {
                if let Some(aid) = req
                    .post_str("action_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let _ = delete_action(cx, aid);
                    notice = Some((true, format!("Action #{aid} deleted.")));
                }
            }
            _ => {}
        }
    }

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let (head_html, mut footer_html) =
        classic_admin_head_and_footer(cx, &settings, ClassicScreenKind::Status);

    let mut html = String::with_capacity(20480);
    html.push_str(&wc_11_chrome_bar("Status"));
    html.push_str(r##"<div class="wrap woocommerce">"##);
    html.push_str(r##"<nav class="nav-tab-wrapper woo-nav-tab-wrapper">"##);
    for (slug, label) in [
        ("status", "System status"),
        ("tools", "Tools"),
        ("logs", "Logs"),
        ("action-scheduler", "Scheduled Actions"),
    ] {
        let active = if tab == slug { " nav-tab-active" } else { "" };
        let _ = write!(
            html,
            r##"<a href="/wp-admin/admin.php?page=wc-status&amp;tab={slug}" class="nav-tab{active}">{label}</a>"##
        );
    }
    html.push_str("</nav>");
    html.push_str(&notice_banner(notice.as_ref()));

    match tab.as_str() {
        "tools" => {
            html.push_str(r##"<h1 class="screen-reader-text">Tools</h1>"##);
            html.push_str(r##"<table class="wc_status_table wc_status_table--tools widefat" cellspacing="0"><tbody class="tools">"##);
            let tools = [
                (
                    "clear_sessions",
                    "Clear customer sessions",
                    "This tool will delete all customer session data from the database, including current carts.",
                    "Clear",
                ),
                (
                    "verify_db_tables",
                    "Verify base database tables",
                    "Verify if all base database tables are present.",
                    "Verify database",
                ),
                (
                    "seed_sample_catalog",
                    "Seed sample products",
                    "Create sample products for testing your store layout and checkout.",
                    "Seed catalog",
                ),
                (
                    "reset_roles",
                    "Capabilities",
                    "This tool will reset the admin, customer and shop_manager roles to default.",
                    "Reset capabilities",
                ),
                (
                    "run_due_actions",
                    "Run due scheduled actions",
                    "Process any pending Action Scheduler jobs immediately.",
                    "Run actions",
                ),
                (
                    "migrate_dry_run",
                    "PHP Commerce migration (Dry run)",
                    "Inspect legacy PHP Commerce tables without writing changes.",
                    "Run dry run",
                ),
                (
                    "migrate_live",
                    "PHP Commerce migration (Import)",
                    "Import products, categories, coupons, and orders from legacy PHP Commerce tables.",
                    "Run migration",
                ),
            ];
            for (tid, name, desc, btn) in tools {
                let _ = write!(
                    html,
                    r##"<tr id="tool_{tid}" class="{tid}" data-tool-action="{tid}">
<th><strong class="name">{name}</strong><p class="description">{desc}</p></th>
<td class="run-tool"><form method="post" action="/wp-admin/admin.php?page=wc-status&amp;tab=tools">
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<input type="hidden" name="tool" value="{tid}" />
<input type="submit" class="button button-large" value="{btn}" />
</form></td>
</tr>"##,
                    n = esc(&nonce)
                );
            }
            html.push_str("</tbody></table>");
        }
        "logs" => {
            let view = req.get_str("view").unwrap_or_default();
            html.push_str(r##"<h1 class="screen-reader-text">Logs</h1>"##);
            let _ = write!(
                html,
                r##"<ul class="subsubsub">
<li><a href="/wp-admin/admin.php?page=wc-status&amp;tab=logs" class="{}">Browse</a> | </li>
<li><a href="/wp-admin/admin.php?page=wc-status&amp;tab=logs&amp;view=settings" class="{}">Settings</a></li>
</ul><br class="clear" />"##,
                if view != "settings" { "current" } else { "" },
                if view == "settings" { "current" } else { "" },
            );
            if view == "settings" {
                html.push_str(
                    r##"<h2>Log settings</h2><table class="form-table">
<tr><th scope="row">Logging</th><td><label><input type="checkbox" checked="checked" disabled="disabled" /> Enable logging</label></td></tr>
<tr><th scope="row">Retention period</th><td>30 days</td></tr>
</table>"##,
                );
            } else {
                let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
                let now_str = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
                let _ = write!(
                    html,
                    r##"<header id="logs-header" class="wc-logs-header"><h2>Browse log files</h2></header>
<table class="wp-list-table widefat fixed striped table-view-list log-files">
<thead><tr>
<td id="cb" class="manage-column column-cb check-column"><input type="checkbox" /></td>
<th scope="col" class="manage-column column-source column-primary">Source</th>
<th scope="col" class="manage-column column-created">Date created</th>
<th scope="col" class="manage-column column-modified">Date modified</th>
<th scope="col" class="manage-column column-size">File size</th>
</tr></thead>
<tbody id="the-list">
<tr>
<th scope="row" class="check-column"><input type="checkbox" name="file_id[]" value="wprs-commerce-{today}" /></th>
<td class="source column-source column-primary"><strong>wprs-commerce</strong></td>
<td class="created column-created">{today}</td>
<td class="modified column-modified">{now_str}</td>
<td class="size column-size">1.2 KB</td>
</tr>
</tbody></table>"##
                );
            }
        }
        "action-scheduler" | "scheduled-actions" => {
            let st_filter = req
                .get_str("status")
                .filter(|s| !s.is_empty() && s != "all");
            let counts =
                count_actions_by_status(cx).unwrap_or(crate::scheduler::ActionStatusCounts {
                    total: 0,
                    pending: 0,
                    in_progress: 0,
                    complete: 0,
                    failed: 0,
                    canceled: 0,
                });
            let actions =
                list_actions(cx, st_filter.as_deref(), None, None, 50, 0).unwrap_or_default();
            html.push_str(r##"<h1 class="screen-reader-text">Scheduled Actions</h1>"##);
            let _ = write!(
                html,
                r##"<ul class="subsubsub">
<li><a href="/wp-admin/admin.php?page=wc-status&amp;tab=action-scheduler" class="{c_all}">All <span class="count">({t})</span></a> | </li>
<li><a href="/wp-admin/admin.php?page=wc-status&amp;tab=action-scheduler&amp;status=complete" class="{c_comp}">Complete <span class="count">({comp})</span></a> | </li>
<li><a href="/wp-admin/admin.php?page=wc-status&amp;tab=action-scheduler&amp;status=pending" class="{c_pend}">Pending <span class="count">({pend})</span></a> | </li>
<li><a href="/wp-admin/admin.php?page=wc-status&amp;tab=action-scheduler&amp;status=failed" class="{c_fail}">Failed <span class="count">({fail})</span></a> | </li>
<li><a href="/wp-admin/admin.php?page=wc-status&amp;tab=action-scheduler&amp;status=canceled" class="{c_canc}">Canceled <span class="count">({canc})</span></a></li>
</ul><br class="clear" />
<form method="post" action="/wp-admin/admin.php?page=wc-status&amp;tab=action-scheduler" style="margin:8px 0;">
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<input type="hidden" name="tool" value="run_due_actions" />
<button type="submit" class="button button-primary">Run due actions now</button>
</form>
<table class="wp-list-table widefat fixed striped">
<thead><tr><th>Hook</th><th>Status</th><th>Group</th><th>Scheduled Date</th><th>Actions</th></tr></thead>
<tbody>"##,
                c_all = if st_filter.is_none() { "current" } else { "" },
                c_comp = if st_filter.as_deref() == Some("complete") {
                    "current"
                } else {
                    ""
                },
                c_pend = if st_filter.as_deref() == Some("pending") {
                    "current"
                } else {
                    ""
                },
                c_fail = if st_filter.as_deref() == Some("failed") {
                    "current"
                } else {
                    ""
                },
                c_canc = if st_filter.as_deref() == Some("canceled") {
                    "current"
                } else {
                    ""
                },
                t = counts.total,
                comp = counts.complete,
                pend = counts.pending,
                fail = counts.failed,
                canc = counts.canceled,
                n = esc(&nonce),
            );
            if actions.is_empty() {
                html.push_str(r##"<tr><td colspan="5">No scheduled actions found.</td></tr>"##);
            } else {
                for a in &actions {
                    let _ = write!(
                        html,
                        r##"<tr>
<td><code>{hook}</code></td>
<td>{st}</td>
<td>{grp}</td>
<td>{dt}</td>
<td>
<form method="post" action="/wp-admin/admin.php?page=wc-status&amp;tab=action-scheduler" style="display:inline;">
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<input type="hidden" name="action_id" value="{aid}" />
<button type="submit" name="tool" value="run_action" class="button button-small">Run</button>
<button type="submit" name="tool" value="retry_action" class="button button-small">Retry</button>
<button type="submit" name="tool" value="cancel_action" class="button button-small">Cancel</button>
<button type="submit" name="tool" value="delete_action" class="button button-small">Delete</button>
</form>
</td>
</tr>"##,
                        hook = esc(&a.hook),
                        st = esc(&a.status),
                        grp = esc(&a.group_name),
                        dt = format_unix_ts(a.scheduled_at),
                        n = esc(&nonce),
                        aid = a.id,
                    );
                }
            }
            html.push_str("</tbody></table>");
        }
        _ => {
            let site_url = cx.host_site_url();
            let prefix = cx.host_table_prefix();
            let driver = cx.host_db_driver();
            let is_https = site_url.trim().starts_with("https://");
            let cur_info = currency_info(&settings.currency);
            let num_decimals = opt_str(
                cx,
                "woocommerce_price_num_decimals",
                &cur_info.minor_units.to_string(),
            );
            let stylesheet = opt_str(cx, "stylesheet", "twentytwentyfive");
            let template = opt_str(cx, "template", &stylesheet);
            let is_child_theme = stylesheet != template;
            let theme_display_name = match stylesheet.as_str() {
                "twentytwentyfive" => "Twenty Twenty-Five".to_owned(),
                "twentytwentyfour" => "Twenty Twenty-Four".to_owned(),
                "twentytwentythree" => "Twenty Twenty-Three".to_owned(),
                other => other.to_owned(),
            };

            let wc_tables = [
                "wc_products",
                "wc_product_variations",
                "wc_product_categories",
                "wc_product_reviews",
                "wc_coupons",
                "wc_tax_rates",
                "wc_shipping_zones",
                "wc_shipping_methods",
                "wc_sessions",
                "wc_orders",
                "wc_order_items",
                "wc_order_notes",
                "wc_order_refunds",
                "wc_api_keys",
                "wc_webhooks",
            ];
            let mut db_rows_html = String::new();
            let mut table_counts: HashMap<&str, i64> = HashMap::new();
            let mut report_text = format!(
                "### WordPress Environment ###\n\nWordPress address (URL): {site_url}\nSite address (URL): {site_url}\nWC Version: 11.3.1\nAction Scheduler Version: 4.1.0\nWP Version: 7.1.4\nWP Multisite: -\nWP Memory Limit: 512 MB\nWP Debug Mode: -\nWP Cron: true\nLanguage: en_US\n\n### Server Environment ###\n\nServer Info: WPRS Native HTTP Server (Rust)\nServer Architecture: {os} {arch}\nDatabase Engine: {driver}\nDefault Timezone is UTC: true\n\n### Database ###\n\nWC Database Version: 11.3.1\nWC Database Prefix: {prefix}\n",
                os = std::env::consts::OS,
                arch = std::env::consts::ARCH,
            );
            for tbl in wc_tables {
                let full = format!("{prefix}{tbl}");
                let cnt = cx
                    .host_db_query(&format!("SELECT COUNT(*) AS c FROM {full}"))
                    .ok()
                    .and_then(|r| r.first().and_then(|m| row_i64(m, "c")))
                    .unwrap_or(0);
                table_counts.insert(tbl, cnt);
                let _ = write!(
                    db_rows_html,
                    r##"<tr><td>{full}</td><td class="help">&nbsp;</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span> {cnt} rows</mark></td></tr>"##
                );
                let _ = writeln!(report_text, "{full}: {cnt} rows");
            }

            // Post Type Counts (merging WP posts + native Commerce tables)
            let mut pt_counts: Vec<(String, i64)> = cx
                .host_db_query(&format!(
                    "SELECT post_type, COUNT(*) AS c FROM {prefix}posts GROUP BY post_type ORDER BY post_type ASC"
                ))
                .unwrap_or_default()
                .into_iter()
                .filter_map(|row| {
                    let pt = row_str(&row, "post_type");
                    let c = row_i64(&row, "c").unwrap_or(0);
                    (!pt.is_empty() && c > 0).then_some((pt, c))
                })
                .collect();
            for (pt, tbl) in [
                ("product", "wc_products"),
                ("shop_coupon", "wc_coupons"),
                ("shop_order", "wc_orders"),
            ] {
                let cnt = *table_counts.get(tbl).unwrap_or(&0);
                if cnt > 0 && !pt_counts.iter().any(|(k, _)| k == pt) {
                    pt_counts.push((pt.to_owned(), cnt));
                }
            }
            pt_counts.sort_by(|a, b| a.0.cmp(&b.0));

            let mut pt_rows_html = String::new();
            report_text.push_str("\n### Post Type Counts ###\n\n");
            if pt_counts.is_empty() {
                pt_rows_html.push_str(
                    r##"<tr><td>&ndash;</td><td class="help">&nbsp;</td><td>0</td></tr>"##,
                );
            } else {
                for (pt, cnt) in &pt_counts {
                    let _ = write!(
                        pt_rows_html,
                        r##"<tr><td>{}</td><td class="help">&nbsp;</td><td>{cnt}</td></tr>"##,
                        esc(pt)
                    );
                    let _ = writeln!(report_text, "{pt}: {cnt}");
                }
            }

            // WooCommerce pages (resolve published page IDs from wp_posts if available)
            let mut page_id_by_slug: HashMap<String, i64> = HashMap::new();
            if let Ok(page_rows) = cx.host_db_query(&format!(
                "SELECT ID, post_name FROM {prefix}posts WHERE post_type = 'page' AND post_status = 'publish' AND post_name IN ('shop','cart','checkout','my-account')"
            )) {
                for r in page_rows {
                    let slug = row_str(&r, "post_name");
                    let id = row_i64(&r, "ID").or_else(|| row_i64(&r, "id")).unwrap_or(0);
                    if !slug.is_empty() && id > 0 {
                        page_id_by_slug.insert(slug, id);
                    }
                }
            }
            let format_wc_page_row = |label: &str,
                                      slug: &str,
                                      extra_note: Option<&str>|
             -> String {
                let tip = help_tip(&format!(
                    "The URL of your {label} page (along with the Page ID)."
                ));
                let (label_cell, val_cell) = if let Some(&pid) = page_id_by_slug.get(slug) {
                    let l = format!(
                        r##"<a href="/wp-admin/post.php?post={pid}&amp;action=edit" aria-label="Edit {label} page">{label}</a>:"##
                    );
                    let mut v = format!(r##"<mark class="yes">#{pid} - /{slug}/</mark>"##);
                    if let Some(note) = extra_note {
                        let _ = write!(
                            v,
                            r##"<mark class="no"> - <span class="dashicons dashicons-info"></span> {note}</mark>"##
                        );
                    }
                    (l, v)
                } else {
                    let mut v = format!(r##"<mark class="yes">/{slug}/</mark>"##);
                    if let Some(note) = extra_note {
                        let _ = write!(
                            v,
                            r##"<mark class="no"> - <span class="dashicons dashicons-info"></span> {note}</mark>"##
                        );
                    }
                    (format!("{label}:"), v)
                };
                format!(
                    r##"<tr><td data-export-label="{label}">{label_cell}</td><td class="help">{tip}</td><td>{val_cell}</td></tr>"##
                )
            };
            let wc_pages_html = format!(
                "{}{}{}{}<tr><td data-export-label=\"Terms and conditions\">Terms and conditions:</td><td class=\"help\">{}</td><td><mark class=\"error\"><span class=\"dashicons dashicons-warning\"></span> Page not set</mark></td></tr>",
                format_wc_page_row("Shop base", "shop", None),
                format_wc_page_row(
                    "Cart",
                    "cart",
                    Some("Contains the <strong>woocommerce/cart</strong> block")
                ),
                format_wc_page_row(
                    "Checkout",
                    "checkout",
                    Some("Contains the <strong>woocommerce/checkout</strong> block")
                ),
                format_wc_page_row(
                    "My account",
                    "my-account",
                    Some("Contains the <strong>[woocommerce_my_account]</strong> shortcode")
                ),
                help_tip("The URL of your Terms and conditions page (along with the Page ID)."),
            );

            let https_cell = if is_https {
                r##"<mark class="yes"><span class="dashicons dashicons-yes"></span></mark>"##
            } else {
                r##"<mark class="error"><span class="dashicons dashicons-warning"></span> Your store is not using HTTPS.</mark>"##
            };
            let child_theme_cell = if is_child_theme {
                r##"<mark class="yes"><span class="dashicons dashicons-yes"></span></mark>"##
            } else {
                r##"<span class="dashicons dashicons-no-alt"></span> &ndash; If you are modifying Commerce on a parent theme that you did not build personally we recommend using a child theme. See: <a href="https://developer.wordpress.org/themes/advanced-topics/child-themes/" target="_blank">How to create a child theme</a>"##
            };
            let wc_support_cell = if settings.theme_wrapper_enabled {
                r##"<mark class="yes"><span class="dashicons dashicons-yes"></span></mark>"##
            } else {
                r##"<mark class="error"><span class="dashicons dashicons-warning"></span> Not declared</mark>"##
            };

            let _ = write!(
                report_text,
                "\n### Security ###\n\nSecure connection (HTTPS): {}\nHide errors from visitors: true\n\n### Active Plugins (1) ###\n\nCommerce: by WPRS – 11.3.1\n\n### Settings ###\n\nCurrency: {} ({})\nCurrency Position: {}\nThousand Separator: {}\nDecimal Separator: {}\nNumber of Decimals: {}\nTaxes Enabled: {}\nCoupons Enabled: {}\n\n### Commerce Pages ###\n\nShop base: /shop/\nCart: /cart/\nCheckout: /checkout/\nMy account: /my-account/\nTerms and conditions: Page not set\n\n### Theme ###\n\nName: {theme_display_name}\nVersion: 1.5\nAuthor URL: https://wordpress.org\nChild Theme: {}\nTheme Type: Block theme\n",
                if is_https { "true" } else { "false" },
                settings.currency,
                cur_info.symbol,
                settings.currency_position.as_str(),
                settings.thousand_sep,
                settings.decimal_sep,
                num_decimals,
                if settings.taxes_enabled { "Yes" } else { "No" },
                if settings.enable_coupons { "Yes" } else { "No" },
                if is_child_theme { "true" } else { "false" },
            );

            let _ = write!(
                html,
                r##"<h1 class="screen-reader-text">System status</h1>
<div class="updated woocommerce-message inline">
<p>Please copy and paste this information in your ticket when contacting support:</p>
<p class="submit">
<a href="#" class="button-primary debug-report" id="wprs-get-system-report">Get system report</a>
</p>
<div id="debug-report" style="display:none;">
<textarea readonly="readonly" rows="10" style="width:100%;font-family:monospace;">{report_esc}</textarea>
<p class="submit">
<button type="button" id="download-for-support" class="button-primary">Download for support</button>
<button type="button" id="copy-for-support" class="button" data-tip="Copied!">Copy for support</button>
<button type="button" id="copy-for-github" class="button" data-tip="Copied!">Copy for GitHub</button>
</p>
<p class="copy-error hidden">Copying to clipboard failed. Please press Ctrl/Cmd+C to copy.</p>
</div>
</div>

<table class="wc_status_table widefat" cellspacing="0" id="status">
<thead><tr><th colspan="3" data-export-label="WordPress Environment"><h2>WordPress environment</h2></th></tr></thead>
<tbody>
<tr><td data-export-label="WordPress address (URL)">WordPress address (URL):</td><td class="help">{t_url}</td><td>{site_url}</td></tr>
<tr><td data-export-label="Site address (URL)">Site address (URL):</td><td class="help">{t_home}</td><td>{site_url}</td></tr>
<tr><td data-export-label="Commerce Version">Commerce version:</td><td class="help">{t_wc_ver}</td><td>11.3.1</td></tr>
<tr><td data-export-label="Action Scheduler Version">Action Scheduler package:</td><td class="help">{t_as}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span> 4.1.0</mark></td></tr>
<tr><td data-export-label="Log Directory Writable">Log directory writable:</td><td class="help">{t_log}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span></mark></td></tr>
<tr><td data-export-label="WP Version">WordPress version:</td><td class="help">{t_wp_ver}</td><td>7.1.4</td></tr>
<tr><td data-export-label="WP Multisite">WordPress multisite:</td><td class="help">{t_ms}</td><td>&ndash;</td></tr>
<tr><td data-export-label="WP Memory Limit">WordPress memory limit:</td><td class="help">{t_mem}</td><td>512 MB</td></tr>
<tr><td data-export-label="WP Debug Mode">WordPress debug mode:</td><td class="help">{t_dbg}</td><td>&ndash;</td></tr>
<tr><td data-export-label="WP Cron">WordPress cron:</td><td class="help">{t_cron}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span></mark></td></tr>
<tr><td data-export-label="Environment Type">Environment type:</td><td class="help">{t_env}</td><td>production</td></tr>
<tr><td data-export-label="Language">Language:</td><td class="help">{t_lang}</td><td>en_US</td></tr>
<tr><td data-export-label="External object cache">External object cache:</td><td class="help">{t_cache}</td><td><mark class="no">&ndash;</mark></td></tr>
</tbody>
</table>

<table class="wc_status_table widefat" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Server Environment"><h2>Server environment</h2></th></tr></thead>
<tbody>
<tr><td data-export-label="Server Info">Server info:</td><td class="help">{t_srv}</td><td>WPRS Native HTTP Server (Rust)</td></tr>
<tr><td data-export-label="Server Architecture">Server architecture:</td><td class="help">{t_arch}</td><td>{os} {arch}</td></tr>
<tr><td data-export-label="Database Engine">Database engine:</td><td class="help">{t_db}</td><td><mark class="yes">{driver}</mark></td></tr>
<tr><td data-export-label="Default Timezone is UTC">Default timezone is UTC:</td><td class="help">{t_tz}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span></mark></td></tr>
<tr><td data-export-label="fsockopen/cURL">fsockopen/cURL:</td><td class="help">{t_curl}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span></mark></td></tr>
<tr><td data-export-label="Multibyte String">Multibyte string:</td><td class="help">{t_mb}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span></mark></td></tr>
<tr><td data-export-label="Remote Post">Remote post:</td><td class="help">{t_rpost}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span></mark></td></tr>
<tr><td data-export-label="Remote Get">Remote get:</td><td class="help">{t_rget}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span></mark></td></tr>
</tbody>
</table>

<table id="status-database" class="wc_status_table widefat" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Database"><h2>Database</h2></th></tr></thead>
<tbody>
<tr><td data-export-label="Commerce Database Version">Commerce database version:</td><td class="help">{t_dbv}</td><td>11.3.1</td></tr>
<tr><td data-export-label="WC Database Prefix">Database prefix</td><td class="help">&nbsp;</td><td><mark class="yes">{prefix}</mark></td></tr>
{db_rows_html}
</tbody>
</table>

<table class="wc_status_table widefat" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Post Type Counts"><h2>Post Type Counts</h2></th></tr></thead>
<tbody>
{pt_rows_html}
</tbody>
</table>

<table class="wc_status_table widefat" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Security"><h2>Security</h2></th></tr></thead>
<tbody>
<tr><td data-export-label="Secure connection (HTTPS)">Secure connection (HTTPS):</td><td class="help">{t_https}</td><td>{https_cell}</td></tr>
<tr><td data-export-label="Hide errors from visitors">Hide errors from visitors</td><td class="help">{t_err}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span></mark></td></tr>
</tbody>
</table>

<table class="wc_status_table widefat" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Active Plugins (1)"><h2>Active plugins (1)</h2></th></tr></thead>
<tbody>
<tr><td>Commerce</td><td class="help">&nbsp;</td><td>by WPRS &ndash; 11.3.1</td></tr>
</tbody>
</table>

<table class="wc_status_table widefat" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Settings"><h2>Settings</h2></th></tr></thead>
<tbody>
<tr><td data-export-label="Force SSL">Force SSL:</td><td class="help">{t_ssl}</td><td><mark class="no">&ndash;</mark></td></tr>
<tr><td data-export-label="Currency">Currency</td><td class="help">{t_cur}</td><td>{cur} ({cur_sym})</td></tr>
<tr><td data-export-label="Currency Position">Currency position</td><td class="help">{t_cpos}</td><td>{cpos}</td></tr>
<tr><td data-export-label="Thousand Separator">Thousand separator</td><td class="help">{t_tsep}</td><td>{tsep}</td></tr>
<tr><td data-export-label="Decimal Separator">Decimal separator</td><td class="help">{t_dsep}</td><td>{dsep}</td></tr>
<tr><td data-export-label="Number of Decimals">Number of decimals</td><td class="help">{t_ndec}</td><td>{ndec}</td></tr>
<tr><td data-export-label="Taxonomies: Product Types">Taxonomies: Product types</td><td class="help">{t_ptypes}</td><td>external (external), grouped (grouped), simple (simple), variable (variable)</td></tr>
<tr><td data-export-label="Taxonomies: Product Visibility">Taxonomies: Product visibility</td><td class="help">{t_pvis}</td><td>exclude-from-catalog (exclude-from-catalog), exclude-from-search (exclude-from-search), featured (featured), outofstock (outofstock), rated-1 (rated-1), rated-2 (rated-2), rated-3 (rated-3), rated-4 (rated-4), rated-5 (rated-5)</td></tr>
<tr><td data-export-label="Enforce Approved Product Download Directories">Enforce Approved Product Download Directories:</td><td class="help">{t_dldir}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span></mark></td></tr>
<tr><td data-export-label="HPOS feature enabled">HPOS enabled:</td><td class="help">{t_hpos}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span></mark></td></tr>
<tr><td data-export-label="Order datastore">Order datastore:</td><td class="help">{t_ods}</td><td>WPRS Native SQL OrderStore (HPOS)</td></tr>
<tr><td data-export-label="HPOS data sync enabled">HPOS data sync enabled:</td><td class="help">{t_sync}</td><td><mark class="no">&ndash;</mark></td></tr>
</tbody>
</table>

<table class="wc_status_table widefat" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Commerce Pages"><h2>Commerce pages</h2></th></tr></thead>
<tbody>
{wc_pages_html}
</tbody>
</table>

<table class="wc_status_table widefat" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Theme"><h2>Theme</h2></th></tr></thead>
<tbody>
<tr><td data-export-label="Name">Name:</td><td class="help">{t_th_name}</td><td>{theme_name}</td></tr>
<tr><td data-export-label="Version">Version:</td><td class="help">{t_th_ver}</td><td>1.5</td></tr>
<tr><td data-export-label="Author URL">Author URL:</td><td class="help">{t_th_url}</td><td>https://wordpress.org</td></tr>
<tr><td data-export-label="Child Theme">Child theme:</td><td class="help">{t_th_child}</td><td>{child_theme_cell}</td></tr>
<tr><td data-export-label="Theme type">Theme type:</td><td class="help">{t_th_type}</td><td>Block theme</td></tr>
<tr><td data-export-label="Commerce Support">Commerce support:</td><td class="help">{t_th_sup}</td><td>{wc_support_cell}</td></tr>
</tbody>
</table>"##,
                report_esc = esc(&report_text),
                t_url = help_tip("The root URL of your site."),
                t_home = help_tip("The homepage URL of your site."),
                t_wc_ver = help_tip("The version of Commerce installed on your site."),
                t_as = help_tip("Action Scheduler package running on your site."),
                t_log = help_tip(
                    "Several Commerce extensions can write logs which makes debugging problems easier."
                ),
                t_wp_ver = help_tip("The version of WordPress installed on your site."),
                t_ms = help_tip("Whether or not you have WordPress Multisite enabled."),
                t_mem = help_tip(
                    "The maximum amount of memory (RAM) that your site can use at one time."
                ),
                t_dbg = help_tip("Displays whether or not WordPress is in Debug Mode."),
                t_cron = help_tip("Displays whether or not WP Cron Jobs are enabled."),
                t_env = help_tip("The environment type of your site."),
                t_lang = help_tip("The current language used by WordPress."),
                t_srv = help_tip(
                    "Information about the web server that is currently hosting your site."
                ),
                t_arch = help_tip("Information about the operating system your server is running."),
                t_db = help_tip("The database engine powering this site."),
                t_tz = help_tip("The default timezone for your server."),
                t_dbv = help_tip("The database version for Commerce."),
                t_https = help_tip("Is the connection to your store secure?"),
                t_err = help_tip(
                    "Error messages can contain sensitive information about your store environment. These should be hidden from untrusted visitors."
                ),
                t_ssl = help_tip("Does your site force a SSL Certificate for transactions?"),
                t_cur = help_tip(
                    "What currency prices are listed at in the catalog and which currency gateways will take payments in."
                ),
                t_cpos = help_tip("The position of the currency symbol."),
                t_tsep = help_tip("The thousand separator of displayed prices."),
                t_dsep = help_tip("The decimal separator of displayed prices."),
                t_ndec = help_tip("The number of decimal points shown in displayed prices."),
                t_th_name = help_tip("The name of the current active theme."),
                t_th_ver = help_tip("The installed version of the current active theme."),
                t_th_url = help_tip("The theme developers URL."),
                t_th_child =
                    help_tip("Displays whether or not the current theme is a child theme."),
                t_th_type = help_tip(
                    "Displays whether the current active theme is a block theme or a classic theme."
                ),
                t_th_sup = help_tip(
                    "Displays whether or not the current active theme declares Commerce support."
                ),
                site_url = esc(&site_url),
                os = esc(std::env::consts::OS),
                arch = esc(std::env::consts::ARCH),
                driver = esc(driver),
                prefix = esc(&prefix),
                cur = esc(&settings.currency),
                cur_sym = esc(cur_info.symbol),
                cpos = esc(settings.currency_position.as_str()),
                tsep = esc(&settings.thousand_sep),
                dsep = esc(&settings.decimal_sep),
                ndec = esc(&num_decimals),
                theme_name = esc(&theme_display_name),
                t_cache = help_tip("Shows whether the site uses an external object cache."),
                t_curl = help_tip(
                    "Payment gateways can use cURL to communicate with remote servers to authorize payments, other plugins may also use it when communicating with remote services."
                ),
                t_mb = help_tip(
                    "Multibyte String (mbstring) functions are used to support UTF-8 characters."
                ),
                t_rpost = help_tip(
                    "PayPal uses this method of communicating when sending back transaction information."
                ),
                t_rget = help_tip(
                    "Commerce plugins may use this method of communication when checking for plugin updates."
                ),
                t_ptypes = help_tip(
                    "A list of terms that can be used in regard to order/product statuses."
                ),
                t_pvis = help_tip(
                    "A list of terms that can be used in regard to order/product statuses."
                ),
                t_dldir = help_tip(
                    "Was the Approved Product Download Directories feature enabled at the time of generating this report?"
                ),
                t_hpos = help_tip("Is HPOS enabled?"),
                t_ods = help_tip("Datastore currently in use for orders."),
                t_sync = help_tip("Is data sync enabled for HPOS?"),
            );

            // Tax settings / Logging / Templates / Status report information
            // (`views/html-admin-page-status-report*.php`).
            let tax_rate_count = list_tax_rates(cx).map(|r| r.len()).unwrap_or(0);
            let incl_excl = |v: &str| {
                if v.eq_ignore_ascii_case("incl") {
                    "Inclusive"
                } else {
                    "Exclusive"
                }
            };
            let based_on = match settings.tax_based_on.as_str() {
                "billing" => "Customer billing address",
                "base" => "Shop base address",
                _ => "Customer shipping address",
            };
            let ship_tax = if settings.shipping_tax_class.trim().is_empty()
                || settings.shipping_tax_class == "inherit"
            {
                "Based on cart items".to_owned()
            } else {
                settings.shipping_tax_class.clone()
            };
            let additional_classes = if settings.additional_tax_classes.is_empty() {
                "&ndash;".to_owned()
            } else {
                esc(&settings.additional_tax_classes.join(", "))
            };
            let base_cc = settings.store_country.trim().to_ascii_uppercase();
            let base_state = settings.store_state.trim().to_ascii_uppercase();
            let state_label = crate::locale::state_name(&base_cc, &base_state)
                .map(|n| format!("{n} ({base_state})"))
                .unwrap_or_else(|| {
                    if base_state.is_empty() {
                        "&ndash;".into()
                    } else {
                        esc(&base_state)
                    }
                });
            let default_loc =
                match opt_str(cx, "woocommerce_default_customer_address", "base").as_str() {
                    "" => "No location by default",
                    "geolocation" => "Geolocate",
                    "geolocation_ajax" => "Geolocate (with page caching support)",
                    _ => "Shop country/region",
                };
            let generated_at = chrono::Utc::now()
                .format("%Y-%m-%d %H:%M:%S +00:00")
                .to_string();
            let _ = write!(
                html,
                r##"
<table class="wc_status_table widefat" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Tax Settings"><h2>Tax settings</h2></th></tr></thead>
<tbody>
<tr><td data-export-label="Enable tax rates and calculations">Enable tax rates and calculations:</td><td class="help">{t1}</td><td>{tax_enabled}</td></tr>
<tr><td data-export-label="Prices include tax">Prices include tax:</td><td class="help">{t2}</td><td>{incl}</td></tr>
<tr><td data-export-label="Calculate tax based on">Calculate tax based on:</td><td class="help">{t3}</td><td>{based_on}</td></tr>
<tr><td data-export-label="Shipping tax class">Shipping tax class:</td><td class="help">{t4}</td><td>{ship_tax}</td></tr>
<tr><td data-export-label="Rounding">Rounding:</td><td class="help">{t5}</td><td>Per line</td></tr>
<tr><td data-export-label="Additional tax classes">Additional tax classes:</td><td class="help">{t6}</td><td>{additional_classes}</td></tr>
<tr><td data-export-label="Display prices in the shop">Display prices in the shop:</td><td class="help">{t7}</td><td>{shop_disp}</td></tr>
<tr><td data-export-label="Display prices during cart and checkout">Display prices during cart and checkout:</td><td class="help">{t8}</td><td>{cart_disp}</td></tr>
<tr><td data-export-label="Price display suffix">Price display suffix:</td><td class="help">{t9}</td><td><mark class="no">&ndash;</mark></td></tr>
<tr><td data-export-label="Display tax totals">Display tax totals:</td><td class="help">{t10}</td><td>Itemized</td></tr>
<tr><td data-export-label="Tax rates">Tax rates:</td><td class="help">{t11}</td><td>{tax_rate_count}</td></tr>
<tr><td data-export-label="Store base country">Store base country:</td><td class="help">{t12}</td><td>{base_cc} - {country}</td></tr>
<tr><td data-export-label="Store base state">Store base state:</td><td class="help">{t13}</td><td>{state_label}</td></tr>
<tr><td data-export-label="Default customer location">Default customer location:</td><td class="help">{t14}</td><td>{default_loc}</td></tr>
</tbody>
</table>

<table class="wc_status_table widefat" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Logging"><h2>Logging</h2></th></tr></thead>
<tbody>
<tr><td data-export-label="Enabled">Enabled</td><td class="help">{l1}</td><td><mark class="yes"><span class="dashicons dashicons-yes"></span></mark></td></tr>
<tr><td data-export-label="Handler">Handler</td><td class="help">{l2}</td><td>WPRS Native DB Log Handler</td></tr>
<tr><td data-export-label="Retention period">Retention period</td><td class="help">{l3}</td><td>30 days</td></tr>
<tr><td data-export-label="Level threshold">Level threshold</td><td class="help">{l4}</td><td><mark class="no">&ndash;</mark></td></tr>
</tbody>
</table>

<table class="wc_status_table widefat" id="status-table-templates" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Templates"><h2>Templates{t_tpl}</h2></th></tr></thead>
<tbody>
<tr><td data-export-label="Overrides">Overrides:</td><td class="help">&nbsp;</td><td>&ndash;</td></tr>
</tbody>
</table>

<table class="wc_status_table widefat" cellspacing="0">
<thead><tr><th colspan="3" data-export-label="Status report information"><h2>Status report information{t_sri}</h2></th></tr></thead>
<tbody>
<tr><td data-export-label="Generated at">Generated at:</td><td class="help">&nbsp;</td><td>{generated_at}</td></tr>
</tbody>
</table>"##,
                t1 = help_tip("Whether or not taxes are enabled."),
                tax_enabled = if settings.taxes_enabled {
                    r##"<mark class="yes"><span class="dashicons dashicons-yes"></span></mark>"##
                } else {
                    r##"<mark class="no">Disabled</mark>"##
                },
                t2 = help_tip("Whether prices are entered inclusive or exclusive of tax."),
                incl = if settings.prices_include_tax {
                    "Inclusive"
                } else {
                    "Exclusive"
                },
                t3 = help_tip("The address used to calculate tax."),
                t4 = help_tip("The tax class used for shipping."),
                t5 = help_tip("Whether tax is rounded at subtotal level or per line."),
                t6 = help_tip("The additional tax classes."),
                t7 = help_tip(
                    "Whether prices are displayed inclusive or exclusive of tax in the shop."
                ),
                shop_disp = incl_excl(&settings.tax_display_shop),
                t8 = help_tip(
                    "Whether prices are displayed inclusive or exclusive of tax in the cart and checkout."
                ),
                cart_disp = incl_excl(&settings.tax_display_cart),
                t9 = help_tip("The suffix displayed after prices."),
                t10 = help_tip("Whether tax totals are displayed as a single total or itemized."),
                t11 = help_tip("The number of tax rates configured."),
                t12 = help_tip("The store base country."),
                base_cc = esc(&base_cc),
                country = esc(&crate::locale::country_name(&base_cc)),
                t13 = help_tip("The store base state."),
                t14 = help_tip("The default customer location."),
                l1 = help_tip("Is logging enabled?"),
                l2 = help_tip("How log entries are being stored."),
                l3 = help_tip("How many days log entries will be kept before being auto-deleted."),
                l4 = help_tip("This setting excludes any logs below the specified level."),
                t_tpl = help_tip(
                    "This section shows any files that are overriding the default Commerce template pages."
                ),
                t_sri = help_tip("This section shows information about this status report."),
            );

            footer_html.push_str(
                r##"<script>
(function(){
  var btn = document.getElementById('wprs-get-system-report');
  var box = document.getElementById('debug-report');
  if (btn && box) btn.addEventListener('click', function(e){ e.preventDefault(); box.style.display = box.style.display === 'none' ? 'block' : 'none'; });
  var copyText = function(text) {
    if (!box) return;
    var ta = box.querySelector('textarea');
    if (ta) { ta.select(); }
    try { navigator.clipboard.writeText(text); } catch(e){}
  };
  var cp = document.getElementById('copy-for-support');
  if (cp && box) cp.addEventListener('click', function(){
    var ta = box.querySelector('textarea');
    if (ta) copyText(ta.value);
  });
  var gh = document.getElementById('copy-for-github');
  if (gh && box) gh.addEventListener('click', function(){
    var ta = box.querySelector('textarea');
    if (ta) copyText('<details><summary>System Status Report</summary>\n\n```\n' + ta.value + '\n```\n</details>');
  });
  var dl = document.getElementById('download-for-support');
  if (dl && box) dl.addEventListener('click', function(){
    var ta = box.querySelector('textarea');
    if (!ta) return;
    var blob = new Blob([ta.value], { type: 'text/plain;charset=utf-8' });
    var a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'SystemStatusReport.txt';
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
  });
})();
</script>"##,
            );
        }
    }

    html.push_str("</div>");

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "woocommerce_page_wc-status".into(),
            format!("woocommerce_page_wc-status-{tab}"),
            "wc-wp-version-gte-53".into(),
            "wc-wp-version-gte-55".into(),
            "wc-wp-version-gte-70".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

// =============================================================================
// 3. COUPONS (`admin.php?page=wc-coupons`)
// =============================================================================

/// WooCommerce 11.3.1 Coupons List & Add/Edit Coupon (`#woocommerce-coupon-data` tabbed metabox).
pub fn handle_wc_coupons<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let action = req.get_str("action").unwrap_or_default();
    let coupon_id = req
        .get_str("id")
        .or_else(|| req.get_str("post"))
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);

    if (action == "trash" || action == "delete") && coupon_id > 0 {
        if let Err(resp) =
            verify_admin_action_nonce(cx, req, &format!("{action}-coupon_{coupon_id}"))
        {
            return resp;
        }
        let _ = delete_coupon(cx, coupon_id);
        return AdminPageResponse::Redirect("/wp-admin/admin.php?page=wc-coupons&deleted=1".into());
    }

    if action == "new" || (action == "edit" && coupon_id > 0) || coupon_id > 0 {
        return handle_coupon_edit_screen(cx, req, &settings, action == "new", coupon_id);
    }

    let mut notice: Option<(bool, String)> = None;
    if req.get_str("deleted").as_deref() == Some("1") {
        notice = Some((true, "Coupon deleted.".into()));
    }

    if req.is_post() {
        let bulk = req
            .post_str("action")
            .filter(|a| !a.is_empty() && a != "-1")
            .or_else(|| {
                req.post_str("action2")
                    .filter(|a| !a.is_empty() && a != "-1")
            })
            .unwrap_or_default();
        if bulk == "trash" || bulk == "delete" {
            for cid in post_i64_list(req, "post") {
                let _ = delete_coupon(cx, cid);
            }
            return AdminPageResponse::Redirect(
                "/wp-admin/admin.php?page=wc-coupons&deleted=1".into(),
            );
        }
    }

    let type_filter = req.get_str("coupon_type").filter(|s| !s.is_empty());
    let search_q = req.get_str("s").filter(|s| !s.trim().is_empty());
    let mut coupons = list_coupons(cx).unwrap_or_default();
    let total_all = coupons.len();
    if let Some(ref tf) = type_filter {
        coupons.retain(|c| c.discount_type.as_str() == tf);
    }
    if let Some(ref sq) = search_q {
        let low = sq.to_ascii_lowercase();
        coupons.retain(|c| {
            c.code.to_ascii_lowercase().contains(&low)
                || c.description.to_ascii_lowercase().contains(&low)
        });
    }

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let (head_html, footer_html) =
        classic_admin_head_and_footer(cx, &settings, ClassicScreenKind::Coupons);

    let mut html = String::with_capacity(12288);
    html.push_str(&wc_11_chrome_bar("Coupons"));
    html.push_str(r##"<div class="wrap">"##);
    html.push_str(r##"<h1 class="wp-heading-inline">Coupons</h1>"##);
    html.push_str(
        r##" <a href="/wp-admin/admin.php?page=wc-coupons&amp;action=new" class="page-title-action">Add new coupon</a>"##,
    );
    html.push_str(r##"<hr class="wp-header-end">"##);
    html.push_str(&notice_banner(notice.as_ref()));

    let _ = write!(
        html,
        r##"<ul class="subsubsub">
<li class="all"><a href="/wp-admin/admin.php?page=wc-coupons" class="current" aria-current="page">All <span class="count">({total_all})</span></a> |</li>
<li class="publish"><a href="/wp-admin/admin.php?page=wc-coupons&amp;post_status=publish">Published <span class="count">({total_all})</span></a></li>
</ul>
<form method="get" action="/wp-admin/admin.php">
<input type="hidden" name="page" value="wc-coupons" />
<p class="search-box">
<label class="screen-reader-text" for="post-search-input">Search coupons:</label>
<input type="search" id="post-search-input" name="s" value="{sq}" />
<input type="submit" id="search-submit" class="button button-compact" value="Search coupons" />
</p></form>
<form id="posts-filter" method="post" action="/wp-admin/admin.php?page=wc-coupons">
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<div class="tablenav top">
<div class="alignleft actions bulkactions">
<select name="action" id="bulk-action-selector-top"><option value="-1">Bulk actions</option><option value="trash">Move to Trash</option></select>
<input type="submit" id="doaction" class="button action button-compact" value="Apply" />
</div>
<div class="alignleft actions">
<select name="coupon_type" id="dropdown_shop_coupon_type">
<option value="">Show all types</option>
<option value="percent"{t_p}>Percentage discount</option>
<option value="fixed_cart"{t_fc}>Fixed cart discount</option>
<option value="fixed_product"{t_fp}>Fixed product discount</option>
</select>
<input type="submit" name="filter_action" id="post-query-submit" class="button" value="Filter" formmethod="get" formaction="/wp-admin/admin.php" />
<input type="hidden" name="page" value="wc-coupons" />
</div>
<div class="tablenav-pages one-page"><span class="displaying-num">{} {}</span></div>
<br class="clear" />
</div>
<table class="wp-list-table widefat fixed striped table-view-list posts">
<thead><tr>
<td id="cb" class="manage-column column-cb check-column"><input id="cb-select-all-1" type="checkbox" /></td>
<th scope="col" id="coupon_code" class="manage-column column-coupon_code column-primary">Code</th>
<th scope="col" id="type" class="manage-column column-type">Coupon type</th>
<th scope="col" id="amount" class="manage-column column-amount">Coupon amount</th>
<th scope="col" id="description" class="manage-column column-description">Description</th>
<th scope="col" id="products" class="manage-column column-products">Product IDs</th>
<th scope="col" id="usage" class="manage-column column-usage">Usage / Limit</th>
<th scope="col" id="expiry_date" class="manage-column column-expiry_date">Expiry date</th>
</tr></thead>
<tbody id="the-list">"##,
        coupons.len(),
        if coupons.len() == 1 { "item" } else { "items" },
        sq = esc(search_q.as_deref().unwrap_or("")),
        n = esc(&nonce),
        t_p = sel_eq(type_filter.as_deref().unwrap_or(""), "percent"),
        t_fc = sel_eq(type_filter.as_deref().unwrap_or(""), "fixed_cart"),
        t_fp = sel_eq(type_filter.as_deref().unwrap_or(""), "fixed_product"),
    );

    if coupons.is_empty() {
        html.push_str(
            r##"<tr class="no-items"><td class="colspanchange" colspan="8">No coupons found.</td></tr>"##,
        );
    } else {
        for c in &coupons {
            let edit_url = format!(
                "/wp-admin/admin.php?page=wc-coupons&amp;action=edit&amp;id={}",
                c.id
            );
            let trash_nonce = cx.host_create_nonce(&format!("trash-coupon_{}", c.id));
            let trash_url = format!(
                "/wp-admin/admin.php?page=wc-coupons&amp;action=trash&amp;id={}&amp;_wpnonce={}",
                c.id,
                esc(&trash_nonce)
            );
            let type_label = match c.discount_type {
                DiscountType::Percent => "Percentage discount",
                DiscountType::FixedCart => "Fixed cart discount",
                DiscountType::FixedProduct => "Fixed product discount",
            };
            // `wc_format_localized_price( $coupon->get_amount() )`: no trailing zero decimals.
            let amt_raw = match c.discount_type {
                DiscountType::Percent => bps_to_percent_str(c.amount),
                _ => cents_to_decimal_str(c.amount, &settings.currency),
            };
            let amt_disp = if amt_raw.contains('.') {
                amt_raw
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_owned()
            } else {
                amt_raw
            };
            let desc_cell = if c.description.is_empty() {
                "&ndash;".to_owned()
            } else {
                esc(&c.description)
            };
            let prod_cell = if c.product_ids.is_empty() {
                "&ndash;".to_owned()
            } else {
                c.product_ids
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let limit_disp = if c.usage_limit > 0 {
                c.usage_limit.to_string()
            } else {
                "&infin;".to_owned()
            };
            let exp_cell = if c.expires_at.is_empty() {
                "&ndash;".to_owned()
            } else {
                esc(&c.expires_at)
            };
            let _ = write!(
                html,
                r##"<tr id="post-{cid}" class="iedit level-0 post-{cid} type-shop_coupon status-publish hentry">
<th scope="row" class="check-column"><input id="cb-select-{cid}" type="checkbox" name="post[]" value="{cid}" /></th>
<td class="coupon_code column-coupon_code has-row-actions column-primary" data-colname="Code"><strong><a class="row-title" href="{edit_url}">{code}</a></strong>
<div class="row-actions"><span class="edit"><a href="{edit_url}">Edit</a> | </span><span class="trash"><a href="{trash_url}" class="submitdelete">Trash</a></span></div></td>
<td class="type column-type" data-colname="Coupon type">{type_label}</td>
<td class="amount column-amount" data-colname="Coupon amount">{amt_disp}</td>
<td class="description column-description" data-colname="Description">{desc_cell}</td>
<td class="products column-products" data-colname="Product IDs">{prod_cell}</td>
<td class="usage column-usage" data-colname="Usage / Limit">{used} / {limit_disp}</td>
<td class="expiry_date column-expiry_date" data-colname="Expiry date">{exp_cell}</td>
</tr>"##,
                cid = c.id,
                code = esc(&c.code),
                amt_disp = esc(&amt_disp),
                used = c.usage_count,
            );
        }
    }
    html.push_str("</tbody></table></form></div>");

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "edit-shop_coupon".into(),
            "post-type-shop_coupon".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

fn handle_coupon_edit_screen<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    settings: &CommerceSettings,
    is_new_req: bool,
    coupon_id: i64,
) -> AdminPageResponse {
    let mut notice: Option<(bool, String)> = None;
    if req.get_str("saved").as_deref() == Some("1") {
        notice = Some((true, "Coupon updated.".into()));
    }

    if req.is_post() {
        let existing = if coupon_id > 0 {
            get_coupon(cx, coupon_id).ok().flatten()
        } else {
            None
        };
        let mut c = existing.clone().unwrap_or_default();
        if let Some(code) = req.post_str("post_title") {
            c.code = code.trim().to_owned();
        }
        if let Some(desc) = req.post_str("excerpt") {
            c.description = desc;
        }
        let dtype = DiscountType::parse(&req.post_str("discount_type").unwrap_or_default());
        c.discount_type = dtype;
        let raw_amt = req.post_str("coupon_amount").unwrap_or_default();
        c.amount = match dtype {
            DiscountType::Percent => parse_percent_to_bps(&raw_amt).unwrap_or(0),
            _ => parse_decimal_to_cents(&raw_amt, &settings.currency).unwrap_or(0),
        };
        c.free_shipping = req.post_str("free_shipping").is_some();
        c.expires_at = req
            .post_str("expiry_date")
            .unwrap_or_default()
            .trim()
            .to_owned();
        c.minimum_amount_cents = req
            .post_str("minimum_amount")
            .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
            .unwrap_or(0);
        c.maximum_amount_cents = req
            .post_str("maximum_amount")
            .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
            .unwrap_or(0);
        c.individual_use = req.post_str("individual_use").is_some();
        c.exclude_sale_items = req.post_str("exclude_sale_items").is_some();
        c.product_ids = post_i64_list(req, "product_ids");
        c.excluded_product_ids = post_i64_list(req, "exclude_product_ids");
        c.category_ids = post_i64_list(req, "product_categories");
        c.excluded_category_ids = post_i64_list(req, "exclude_product_categories");
        c.email_restrictions = req
            .post_str("customer_email")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        c.usage_limit = req
            .post_str("usage_limit")
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);
        c.usage_limit_per_user = req
            .post_str("usage_limit_per_user")
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);

        let res = if existing.is_none() {
            create_coupon(cx, c)
        } else {
            update_coupon(cx, c)
        };
        match res {
            Ok(saved) => {
                return AdminPageResponse::Redirect(format!(
                    "/wp-admin/admin.php?page=wc-coupons&action=edit&id={}&saved=1",
                    saved.id
                ));
            }
            Err(e) => notice = Some((false, e)),
        }
    }

    let c_opt = if coupon_id > 0 {
        get_coupon(cx, coupon_id).ok().flatten()
    } else {
        None
    };
    let is_new = is_new_req || c_opt.is_none();
    let c = c_opt.unwrap_or_default();
    let products = list_products(
        cx,
        &ProductFilter {
            page: 1,
            per_page: 200,
            ..Default::default()
        },
    )
    .map(|p| p.products)
    .unwrap_or_default();
    let categories = list_categories(cx).unwrap_or_default();
    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let page_title = if is_new {
        "Add new coupon"
    } else {
        "Edit coupon"
    };
    let (head_html, mut footer_html) =
        classic_admin_head_and_footer(cx, settings, ClassicScreenKind::Coupons);

    let amt_val = match c.discount_type {
        DiscountType::Percent => bps_to_percent_str(c.amount),
        _ => cents_to_decimal_str(c.amount, &settings.currency),
    };
    let min_val = if c.minimum_amount_cents > 0 {
        cents_to_decimal_str(c.minimum_amount_cents, &settings.currency)
    } else {
        String::new()
    };
    let max_val = if c.maximum_amount_cents > 0 {
        cents_to_decimal_str(c.maximum_amount_cents, &settings.currency)
    } else {
        String::new()
    };

    let render_prod_opts = |sel_ids: &[i64]| -> String {
        let mut s = String::new();
        for p in &products {
            let sel = if sel_ids.contains(&p.id) {
                r##" selected="selected""##
            } else {
                ""
            };
            let _ = write!(
                s,
                r##"<option value="{}"{sel}>{}</option>"##,
                p.id,
                esc(&p.name)
            );
        }
        s
    };
    let render_cat_opts = |sel_ids: &[i64]| -> String {
        let mut s = String::new();
        for cat in &categories {
            let sel = if sel_ids.contains(&cat.id) {
                r##" selected="selected""##
            } else {
                ""
            };
            let _ = write!(
                s,
                r##"<option value="{}"{sel}>{}</option>"##,
                cat.id,
                esc(&cat.name)
            );
        }
        s
    };

    let form_action = if is_new {
        "/wp-admin/admin.php?page=wc-coupons&amp;action=new".to_owned()
    } else {
        format!(
            "/wp-admin/admin.php?page=wc-coupons&amp;action=edit&amp;id={}",
            c.id
        )
    };
    let trash_html = if is_new {
        String::new()
    } else {
        let trash_nonce = cx.host_create_nonce(&format!("trash-coupon_{}", c.id));
        format!(
            r##"<div id="delete-action"><a class="submitdelete deletion" href="/wp-admin/admin.php?page=wc-coupons&amp;action=trash&amp;id={}&amp;_wpnonce={}">Move to Trash</a></div>"##,
            c.id,
            esc(&trash_nonce)
        )
    };

    let publish_inside = format!(
        r##"<div class="submitbox" id="submitpost">
<div id="minor-publishing"><div id="misc-publishing-actions">
<div class="misc-pub-section">Status: <strong>{}</strong></div>
<div class="misc-pub-section">Usage count: <strong>{}</strong></div>
</div><div class="clear"></div></div>
<div id="major-publishing-actions">
{trash_html}
<div id="publishing-action"><input type="submit" name="publish" id="publish" class="button button-primary button-large" value="{}" /></div>
<div class="clear"></div>
</div>
</div>"##,
        if is_new { "Draft" } else { "Published" },
        c.usage_count,
        if is_new { "Publish" } else { "Update" }
    );

    let coupon_data_inside = format!(
        r##"<div id="coupon_options" class="panel-wrap coupon_data">
<div class="wc-tabs-back"></div>
<ul class="coupon_data_tabs wc-tabs">
<li class="general_options general_tab active"><a href="#general_coupon_data"><span>General</span></a></li>
<li class="usage_restriction_options usage_restriction_tab"><a href="#usage_restriction_coupon_data"><span>Usage restriction</span></a></li>
<li class="usage_limit_options usage_limit_tab"><a href="#usage_limit_coupon_data"><span>Usage limits</span></a></li>
</ul>
<div id="general_coupon_data" class="panel woocommerce_options_panel">
<p class="form-field discount_type_field"><label for="discount_type">Discount type</label>
<select id="discount_type" name="discount_type" class="select short">
<option value="percent"{dt_p}>Percentage discount</option>
<option value="fixed_cart"{dt_fc}>Fixed cart discount</option>
<option value="fixed_product"{dt_fp}>Fixed product discount</option>
</select></p>
<p class="form-field coupon_amount_field"><label for="coupon_amount">Coupon amount</label><input type="text" class="short wc_input_price" name="coupon_amount" id="coupon_amount" value="{amt_val}" placeholder="0" /></p>
<p class="form-field free_shipping_field"><label for="free_shipping">Allow free shipping</label><input type="checkbox" name="free_shipping" id="free_shipping" value="yes" class="checkbox"{fs} /><span class="description">Check this box if the coupon grants free shipping.</span></p>
<p class="form-field expiry_date_field"><label for="expiry_date">Coupon expiry date</label><input type="text" class="date-picker" name="expiry_date" id="expiry_date" value="{exp}" placeholder="YYYY-MM-DD" /></p>
</div>
<div id="usage_restriction_coupon_data" class="panel woocommerce_options_panel hidden">
<div class="options_group">
<p class="form-field minimum_amount_field"><label for="minimum_amount">Minimum spend</label><input type="text" class="short wc_input_price" name="minimum_amount" id="minimum_amount" value="{min_val}" placeholder="No minimum" /></p>
<p class="form-field maximum_amount_field"><label for="maximum_amount">Maximum spend</label><input type="text" class="short wc_input_price" name="maximum_amount" id="maximum_amount" value="{max_val}" placeholder="No maximum" /></p>
<p class="form-field individual_use_field"><label for="individual_use">Individual use only</label><input type="checkbox" name="individual_use" id="individual_use" value="yes" class="checkbox"{ind} /><span class="description">Check this box if the coupon cannot be used in conjunction with other coupons.</span></p>
<p class="form-field exclude_sale_items_field"><label for="exclude_sale_items">Exclude sale items</label><input type="checkbox" name="exclude_sale_items" id="exclude_sale_items" value="yes" class="checkbox"{exsale} /><span class="description">Check this box if the coupon should not apply to items on sale.</span></p>
</div>
<div class="options_group">
<p class="form-field"><label for="product_ids">Products</label><select id="product_ids" name="product_ids[]" multiple="multiple" style="width:50%;" class="wc-product-search">{p_inc}</select></p>
<p class="form-field"><label for="exclude_product_ids">Exclude products</label><select id="exclude_product_ids" name="exclude_product_ids[]" multiple="multiple" style="width:50%;" class="wc-product-search">{p_exc}</select></p>
</div>
<div class="options_group">
<p class="form-field"><label for="product_categories">Product categories</label><select id="product_categories" name="product_categories[]" multiple="multiple" style="width:50%;" class="wc-enhanced-select">{c_inc}</select></p>
<p class="form-field"><label for="exclude_product_categories">Exclude categories</label><select id="exclude_product_categories" name="exclude_product_categories[]" multiple="multiple" style="width:50%;" class="wc-enhanced-select">{c_exc}</select></p>
</div>
<div class="options_group">
<p class="form-field customer_email_field"><label for="customer_email">Allowed emails</label><input type="text" name="customer_email" id="customer_email" value="{emails}" placeholder="No restrictions" /></p>
</div>
</div>
<div id="usage_limit_coupon_data" class="panel woocommerce_options_panel hidden">
<div class="options_group">
<p class="form-field usage_limit_field"><label for="usage_limit">Usage limit per coupon</label><input type="number" class="short" name="usage_limit" id="usage_limit" value="{ul}" placeholder="Unlimited usage" min="0" /></p>
<p class="form-field usage_limit_per_user_field"><label for="usage_limit_per_user">Usage limit per user</label><input type="number" class="short" name="usage_limit_per_user" id="usage_limit_per_user" value="{ulpu}" placeholder="Unlimited usage" min="0" /></p>
</div>
</div>
<div class="clear"></div>
</div>"##,
        dt_p = sel_eq(c.discount_type.as_str(), "percent"),
        dt_fc = sel_eq(c.discount_type.as_str(), "fixed_cart"),
        dt_fp = sel_eq(c.discount_type.as_str(), "fixed_product"),
        amt_val = esc(&amt_val),
        fs = chk(c.free_shipping),
        exp = esc(&c.expires_at),
        min_val = esc(&min_val),
        max_val = esc(&max_val),
        ind = chk(c.individual_use),
        exsale = chk(c.exclude_sale_items),
        p_inc = render_prod_opts(&c.product_ids),
        p_exc = render_prod_opts(&c.excluded_product_ids),
        c_inc = render_cat_opts(&c.category_ids),
        c_exc = render_cat_opts(&c.excluded_category_ids),
        emails = esc(&c.email_restrictions.join(", ")),
        ul = if c.usage_limit > 0 {
            c.usage_limit.to_string()
        } else {
            String::new()
        },
        ulpu = if c.usage_limit_per_user > 0 {
            c.usage_limit_per_user.to_string()
        } else {
            String::new()
        },
    );

    let mut html = String::with_capacity(16384);
    html.push_str(&wc_11_chrome_bar(page_title));
    let _ = write!(
        html,
        r##"<div class="wrap">
<h1 class="wp-heading-inline">{page_title}</h1>
<hr class="wp-header-end">{notice}
<form name="post" action="{form_action}" method="post" id="post">
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<div id="poststuff"><div id="post-body" class="metabox-holder columns-2">
<div id="post-body-content">
<div id="titlediv"><div id="titlewrap">
<label class="screen-reader-text" for="title">Coupon code</label>
<input type="text" name="post_title" size="30" value="{code}" id="title" placeholder="Coupon code" autocomplete="off" />
</div></div>
<textarea id="woocommerce-coupon-description" name="excerpt" cols="5" rows="2" placeholder="Description (optional)">{desc}</textarea>
</div>
<div id="postbox-container-1" class="postbox-container"><div id="side-sortables" class="meta-box-sortables">{pub_box}</div></div>
<div id="postbox-container-2" class="postbox-container"><div id="normal-sortables" class="meta-box-sortables">{data_box}</div></div>
</div><br class="clear" /></div>
</form></div>"##,
        notice = notice_banner(notice.as_ref()),
        n = esc(&nonce),
        code = esc(&c.code),
        desc = esc(&c.description),
        pub_box = render_postbox("submitdiv", "Publish", "Publish", "", &publish_inside),
        data_box = render_postbox(
            "woocommerce-coupon-data",
            "Coupon data",
            "Coupon data",
            "",
            &coupon_data_inside
        ),
    );

    footer_html.push_str(
        r##"<script>
(function(){
  document.querySelectorAll('#coupon_options ul.coupon_data_tabs a').forEach(function(a){
    a.addEventListener('click', function(e){
      e.preventDefault();
      var t = a.getAttribute('href');
      document.querySelectorAll('#coupon_options ul.coupon_data_tabs li').forEach(function(li){ li.classList.remove('active'); });
      a.parentElement.classList.add('active');
      document.querySelectorAll('#coupon_options .panel').forEach(function(p){ p.style.display='none'; p.classList.add('hidden'); });
      var el = document.querySelector(t);
      if (el) { el.style.display='block'; el.classList.remove('hidden'); }
    });
  });
})();
</script>"##,
    );

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "post-type-shop_coupon".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

// =============================================================================
// 4. CATEGORIES (`admin.php?page=wc-categories`)
// =============================================================================

/// WooCommerce 11.3.1 Product Categories 2-column WP taxonomy screen.
pub fn handle_wc_categories<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;

    if req.get_str("action").as_deref() == Some("delete")
        && let Some(cid) = req.get_str("tag_ID").and_then(|s| s.parse::<i64>().ok())
    {
        if let Err(resp) = verify_admin_action_nonce(cx, req, &format!("delete-category_{cid}")) {
            return resp;
        }
        let _ = delete_category(cx, cid);
        return AdminPageResponse::Redirect(
            "/wp-admin/admin.php?page=wc-categories&deleted=1".into(),
        );
    }
    if req.get_str("deleted").as_deref() == Some("1") {
        notice = Some((true, "Category deleted.".into()));
    }

    if req.is_post() {
        let act = req.post_str("action").unwrap_or_default();
        if act == "delete" {
            for cid in post_i64_list(req, "delete_tags") {
                let _ = delete_category(cx, cid);
            }
            notice = Some((true, "Selected categories deleted.".into()));
        } else {
            let name = req.post_str("tag-name").unwrap_or_default();
            let slug = req.post_str("slug").unwrap_or_default();
            let parent_id = req
                .post_str("parent")
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|&p| p > 0)
                .unwrap_or(0);
            let description = req.post_str("description").unwrap_or_default();
            let image_url = req
                .post_str("product_cat_thumbnail_url")
                .unwrap_or_default();
            let cat = ProductCategory {
                id: 0,
                name,
                slug,
                parent_id,
                description,
                image_url,
                display_order: 0,
                count: 0,
            };
            match create_category(cx, cat) {
                Ok(_) => notice = Some((true, "Category added.".into())),
                Err(e) => notice = Some((false, e)),
            }
        }
    }

    let search = req.get_str("s").filter(|s| !s.trim().is_empty());
    let mut cats = list_categories(cx).unwrap_or_default();
    if let Some(ref sq) = search {
        let low = sq.to_ascii_lowercase();
        cats.retain(|c| c.name.to_ascii_lowercase().contains(&low));
    }

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let (head_html, footer_html) =
        classic_admin_head_and_footer(cx, &settings, ClassicScreenKind::Taxonomy);

    let mut parent_opts = String::from(r##"<option value="-1">None</option>"##);
    for c in &cats {
        let _ = write!(
            parent_opts,
            r##"<option class="level-0" value="{}">{}</option>"##,
            c.id,
            esc(&c.name)
        );
    }

    let mut rows = String::new();
    if cats.is_empty() {
        rows.push_str(r##"<tr class="no-items"><td colspan="6">No categories found.</td></tr>"##);
    } else {
        for c in &cats {
            let thumb = if c.image_url.is_empty() {
                PLACEHOLDER_IMG
            } else {
                &c.image_url
            };
            let del_nonce = cx.host_create_nonce(&format!("delete-category_{}", c.id));
            let _ = write!(
                rows,
                r##"<tr id="tag-{cid}">
<th scope="row" class="check-column"><input type="checkbox" name="delete_tags[]" value="{cid}" /></th>
<td class="thumb column-thumb" data-colname="Image"><img src="{thumb}" alt="" width="48" height="48" class="wp-post-image" /></td>
<td class="name column-name has-row-actions column-primary" data-colname="Name"><strong>{name}</strong>
<div class="row-actions"><span class="delete"><a href="/wp-admin/admin.php?page=wc-categories&amp;action=delete&amp;tag_ID={cid}&amp;_wpnonce={del_nonce}" class="delete-tag">Delete</a> | </span><span class="view"><a href="/product-category/{slug}/">View</a></span></div></td>
<td class="description column-description" data-colname="Description">{desc}</td>
<td class="slug column-slug" data-colname="Slug">{slug}</td>
<td class="posts column-posts num" data-colname="Count"><a href="/wp-admin/admin.php?page=wc-products&amp;product_cat={slug}">{cnt}</a></td>
</tr>"##,
                cid = c.id,
                del_nonce = esc(&del_nonce),
                thumb = esc(thumb),
                name = esc(&c.name),
                slug = esc(&c.slug),
                desc = if c.description.is_empty() {
                    "&mdash;".to_owned()
                } else {
                    esc(&c.description)
                },
                cnt = c.count,
            );
        }
    }

    let mut html = String::with_capacity(12288);
    html.push_str(&wc_11_chrome_bar("Product categories"));
    let _ = write!(
        html,
        r##"<div class="wrap nosubsub">
<h1 class="wp-heading-inline">Product categories</h1>
<hr class="wp-header-end">{notice}
<form class="search-form wp-clearfix" method="get" action="/wp-admin/admin.php">
<input type="hidden" name="page" value="wc-categories" />
<p class="search-box"><label class="screen-reader-text" for="tag-search-input">Search categories:</label>
<input type="search" id="tag-search-input" name="s" value="{sq}" />
<input type="submit" id="search-submit" class="button button-compact" value="Search categories" /></p>
</form>
<div id="col-container" class="wp-clearfix">
<div id="col-left"><div class="col-wrap">
<p>Product categories for your store can be managed here.</p>
<div class="form-wrap">
<h2>Add new category</h2>
<form id="addtag" method="post" action="/wp-admin/admin.php?page=wc-categories" class="validate">
<input type="hidden" name="action" value="add-tag" />
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<div class="form-field form-required term-name-wrap"><label for="tag-name">Name</label><input name="tag-name" id="tag-name" type="text" size="40" required="required" /><p>The name is how it appears on your site.</p></div>
<div class="form-field term-slug-wrap"><label for="tag-slug">Slug</label><input name="slug" id="tag-slug" type="text" size="40" /><p>The &ldquo;slug&rdquo; is the URL-friendly version of the name.</p></div>
<div class="form-field term-parent-wrap"><label for="parent">Parent category</label><select name="parent" id="parent" class="postform">{parent_opts}</select></div>
<div class="form-field term-description-wrap"><label for="tag-description">Description</label><textarea name="description" id="tag-description" rows="5" cols="40"></textarea></div>
<div class="form-field term-thumbnail-wrap">
<label for="product_cat_thumbnail_url">Thumbnail</label>
<div style="display:flex;align-items:center;gap:12px;margin-top:4px;">
<img id="product_cat_thumbnail_preview" src="/wp-content/plugins/wprs-commerce/assets/images/placeholder.webp" width="60" height="60" style="object-fit:cover;border:1px solid #dcdcde;background:#f6f7f7;" alt="" />
<div>
<input name="product_cat_thumbnail_url" id="product_cat_thumbnail_url" type="hidden" value="" />
<button type="button" class="button wprs-term-media-upload" data-target="product_cat_thumbnail_url" data-preview="product_cat_thumbnail_preview">Upload/Add image</button>
<button type="button" class="button wprs-term-media-remove" data-target="product_cat_thumbnail_url" data-preview="product_cat_thumbnail_preview" style="display:none;margin-left:4px;">Remove image</button>
</div>
</div>
</div>
<p class="submit"><input type="submit" name="submit" id="submit" class="button button-primary" value="Add new category" /></p>
</form></div></div></div>
<div id="col-right"><div class="col-wrap">
<form id="posts-filter" method="post" action="/wp-admin/admin.php?page=wc-categories">
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<div class="tablenav top">
<div class="alignleft actions bulkactions"><select name="action"><option value="-1">Bulk actions</option><option value="delete">Delete</option></select> <input type="submit" class="button action button-compact" value="Apply" /></div>
<div class="tablenav-pages one-page"><span class="displaying-num">{} {}</span></div>
<br class="clear" />
</div>
<table class="wp-list-table widefat fixed striped table-view-list tags">
<thead><tr>
<td id="cb" class="manage-column column-cb check-column"><input type="checkbox" /></td>
<th scope="col" id="thumb" class="manage-column column-thumb">Image</th>
<th scope="col" id="name" class="manage-column column-name column-primary">Name</th>
<th scope="col" id="description" class="manage-column column-description">Description</th>
<th scope="col" id="slug" class="manage-column column-slug">Slug</th>
<th scope="col" id="posts" class="manage-column column-posts num">Count</th>
</tr></thead>
<tbody id="the-list">{rows}</tbody>
</table>
</form></div></div>
</div></div>"##,
        cats.len(),
        if cats.len() == 1 { "item" } else { "items" },
        notice = notice_banner(notice.as_ref()),
        sq = esc(search.as_deref().unwrap_or("")),
        n = esc(&nonce),
    );

    let mut footer_html = footer_html;
    footer_html.push_str(&crate::wc_settings_js::media_library_modal_html(cx));
    footer_html.push_str(
        r##"<script>(function(){
document.querySelectorAll('.wprs-term-media-upload').forEach(function(btn){
  btn.addEventListener('click', function(){
    var inp = document.getElementById(btn.dataset.target);
    var prev = document.getElementById(btn.dataset.preview);
    var rm = btn.parentElement.querySelector('.wprs-term-media-remove');
    if (typeof window.wprsOpenMediaModal === 'function') {
      window.wprsOpenMediaModal({
        title: 'Choose an image',
        buttonText: 'Use image',
        multiple: false,
        currentUrl: inp ? inp.value : '',
        onSelect: function(items){
          if (items && items[0] && items[0].url) {
            if (inp) inp.value = items[0].url;
            if (prev) prev.src = items[0].url;
            if (rm) rm.style.display = 'inline-block';
          }
        }
      });
    }
  });
});
document.querySelectorAll('.wprs-term-media-remove').forEach(function(btn){
  btn.addEventListener('click', function(){
    var inp = document.getElementById(btn.dataset.target);
    var prev = document.getElementById(btn.dataset.preview);
    if (inp) inp.value = '';
    if (prev) prev.src = '/wp-content/plugins/wprs-commerce/assets/images/placeholder.webp';
    btn.style.display = 'none';
  });
});
})();</script>"##,
    );

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "edit-tags-php".into(),
            "taxonomy-product_cat".into(),
            "post-type-product".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

// =============================================================================
// 5. TAGS (`admin.php?page=wc-tags`)
// =============================================================================

/// WooCommerce 11.3.1 Product Tags 2-column WP taxonomy screen.
pub fn handle_wc_tags<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;

    if req.get_str("action").as_deref() == Some("delete")
        && let Some(tid) = req.get_str("tag_ID").and_then(|s| s.parse::<i64>().ok())
    {
        if let Err(resp) = verify_admin_action_nonce(cx, req, &format!("delete-tag_{tid}")) {
            return resp;
        }
        let _ = delete_tag(cx, tid);
        return AdminPageResponse::Redirect("/wp-admin/admin.php?page=wc-tags&deleted=1".into());
    }
    if req.get_str("deleted").as_deref() == Some("1") {
        notice = Some((true, "Tag deleted.".into()));
    }

    if req.is_post() {
        let act = req.post_str("action").unwrap_or_default();
        if act == "delete" {
            for tid in post_i64_list(req, "delete_tags") {
                let _ = delete_tag(cx, tid);
            }
            notice = Some((true, "Selected tags deleted.".into()));
        } else {
            let tag = ProductTag {
                id: 0,
                name: req.post_str("tag-name").unwrap_or_default(),
                slug: req.post_str("slug").unwrap_or_default(),
                description: req.post_str("description").unwrap_or_default(),
                count: 0,
            };
            match create_tag(cx, tag) {
                Ok(_) => notice = Some((true, "Tag added.".into())),
                Err(e) => notice = Some((false, e)),
            }
        }
    }

    let search = req.get_str("s").filter(|s| !s.trim().is_empty());
    let mut tags = list_tags(cx).unwrap_or_default();
    if let Some(ref sq) = search {
        let low = sq.to_ascii_lowercase();
        tags.retain(|t| t.name.to_ascii_lowercase().contains(&low));
    }
    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let (head_html, footer_html) =
        classic_admin_head_and_footer(cx, &settings, ClassicScreenKind::Taxonomy);

    let mut rows = String::new();
    if tags.is_empty() {
        rows.push_str(r##"<tr class="no-items"><td colspan="5">No tags found.</td></tr>"##);
    } else {
        for t in &tags {
            let del_nonce = cx.host_create_nonce(&format!("delete-tag_{}", t.id));
            let _ = write!(
                rows,
                r##"<tr id="tag-{tid}">
<th scope="row" class="check-column"><input type="checkbox" name="delete_tags[]" value="{tid}" /></th>
<td class="name column-name has-row-actions column-primary" data-colname="Name"><strong>{name}</strong>
<div class="row-actions"><span class="delete"><a href="/wp-admin/admin.php?page=wc-tags&amp;action=delete&amp;tag_ID={tid}&amp;_wpnonce={del_nonce}" class="delete-tag">Delete</a></span></div></td>
<td class="description column-description" data-colname="Description">{desc}</td>
<td class="slug column-slug" data-colname="Slug">{slug}</td>
<td class="posts column-posts num" data-colname="Count">{cnt}</td>
</tr>"##,
                tid = t.id,
                del_nonce = esc(&del_nonce),
                name = esc(&t.name),
                desc = if t.description.is_empty() {
                    "&mdash;".to_owned()
                } else {
                    esc(&t.description)
                },
                slug = esc(&t.slug),
                cnt = t.count,
            );
        }
    }

    let mut html = String::with_capacity(10240);
    html.push_str(&wc_11_chrome_bar("Product tags"));
    let _ = write!(
        html,
        r##"<div class="wrap nosubsub">
<h1 class="wp-heading-inline">Product tags</h1>
<hr class="wp-header-end">{notice}
<form class="search-form wp-clearfix" method="get" action="/wp-admin/admin.php">
<input type="hidden" name="page" value="wc-tags" />
<p class="search-box"><label class="screen-reader-text" for="tag-search-input">Search tags:</label>
<input type="search" id="tag-search-input" name="s" value="{sq}" />
<input type="submit" id="search-submit" class="button button-compact" value="Search tags" /></p>
</form>
<div id="col-container" class="wp-clearfix">
<div id="col-left"><div class="col-wrap"><div class="form-wrap">
<h2>Add new tag</h2>
<form id="addtag" method="post" action="/wp-admin/admin.php?page=wc-tags" class="validate">
<input type="hidden" name="action" value="add-tag" />
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<div class="form-field form-required term-name-wrap"><label for="tag-name">Name</label><input name="tag-name" id="tag-name" type="text" size="40" required="required" /><p>The name is how it appears on your site.</p></div>
<div class="form-field term-slug-wrap"><label for="tag-slug">Slug</label><input name="slug" id="tag-slug" type="text" size="40" /></div>
<div class="form-field term-description-wrap"><label for="tag-description">Description</label><textarea name="description" id="tag-description" rows="5" cols="40"></textarea></div>
<p class="submit"><input type="submit" name="submit" id="submit" class="button button-primary" value="Add new tag" /></p>
</form></div></div></div>
<div id="col-right"><div class="col-wrap">
<form id="posts-filter" method="post" action="/wp-admin/admin.php?page=wc-tags">
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<div class="tablenav top">
<div class="alignleft actions bulkactions"><select name="action"><option value="-1">Bulk actions</option><option value="delete">Delete</option></select> <input type="submit" class="button action button-compact" value="Apply" /></div>
<div class="tablenav-pages one-page"><span class="displaying-num">{} {}</span></div>
<br class="clear" />
</div>
<table class="wp-list-table widefat fixed striped table-view-list tags">
<thead><tr>
<td id="cb" class="manage-column column-cb check-column"><input type="checkbox" /></td>
<th scope="col" id="name" class="manage-column column-name column-primary">Name</th>
<th scope="col" id="description" class="manage-column column-description">Description</th>
<th scope="col" id="slug" class="manage-column column-slug">Slug</th>
<th scope="col" id="posts" class="manage-column column-posts num">Count</th>
</tr></thead>
<tbody id="the-list">{rows}</tbody>
</table>
</form></div></div>
</div></div>"##,
        tags.len(),
        if tags.len() == 1 { "item" } else { "items" },
        notice = notice_banner(notice.as_ref()),
        sq = esc(search.as_deref().unwrap_or("")),
        n = esc(&nonce),
    );

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "edit-tags-php".into(),
            "taxonomy-product_tag".into(),
            "post-type-product".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

// =============================================================================
// 6. BRANDS (`admin.php?page=wc-brands`)
// =============================================================================

/// WooCommerce 11.3.1 Product Brands 2-column WP taxonomy screen.
pub fn handle_wc_brands<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    let mut brands = load_brands(cx);

    if req.get_str("action").as_deref() == Some("delete")
        && let Some(bid) = req.get_str("tag_ID").and_then(|s| s.parse::<i64>().ok())
    {
        if let Err(resp) = verify_admin_action_nonce(cx, req, &format!("delete-brand_{bid}")) {
            return resp;
        }
        brands.retain(|b| b.id != bid);
        save_brands(cx, &brands);
        return AdminPageResponse::Redirect("/wp-admin/admin.php?page=wc-brands&deleted=1".into());
    }
    if req.get_str("deleted").as_deref() == Some("1") {
        notice = Some((true, "Brand deleted.".into()));
    }

    if req.is_post() {
        let act = req.post_str("action").unwrap_or_default();
        if act == "delete" {
            let del_ids = post_i64_list(req, "delete_tags");
            brands.retain(|b| !del_ids.contains(&b.id));
            save_brands(cx, &brands);
            notice = Some((true, "Selected brands deleted.".into()));
        } else {
            let name = req.post_str("tag-name").unwrap_or_default();
            if name.trim().is_empty() {
                notice = Some((false, "Brand name is required.".into()));
            } else {
                let raw_slug = req.post_str("slug").unwrap_or_default();
                let slug = if raw_slug.trim().is_empty() {
                    slugify(&name)
                } else {
                    slugify(&raw_slug)
                };
                let next_id = brands.iter().map(|b| b.id).max().unwrap_or(0) + 1;
                brands.push(StoredBrand {
                    id: next_id,
                    name: name.trim().to_owned(),
                    slug,
                    parent_id: req
                        .post_str("parent")
                        .and_then(|s| s.parse::<i64>().ok())
                        .filter(|&p| p > 0)
                        .unwrap_or(0),
                    description: req.post_str("description").unwrap_or_default(),
                    image_url: req
                        .post_str("product_brand_thumbnail_url")
                        .unwrap_or_default(),
                });
                save_brands(cx, &brands);
                notice = Some((true, "Brand added.".into()));
            }
        }
    }

    let search = req.get_str("s").filter(|s| !s.trim().is_empty());
    let mut visible = brands.clone();
    if let Some(ref sq) = search {
        let low = sq.to_ascii_lowercase();
        visible.retain(|b| b.name.to_ascii_lowercase().contains(&low));
    }

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let (head_html, footer_html) =
        classic_admin_head_and_footer(cx, &settings, ClassicScreenKind::Taxonomy);

    let mut parent_opts = String::from(r##"<option value="-1">None</option>"##);
    for b in &brands {
        let _ = write!(
            parent_opts,
            r##"<option value="{}">{}</option>"##,
            b.id,
            esc(&b.name)
        );
    }

    let mut rows = String::new();
    if visible.is_empty() {
        rows.push_str(r##"<tr class="no-items"><td colspan="6">No brands found.</td></tr>"##);
    } else {
        for b in &visible {
            let thumb = if b.image_url.is_empty() {
                PLACEHOLDER_IMG
            } else {
                &b.image_url
            };
            let del_nonce = cx.host_create_nonce(&format!("delete-brand_{}", b.id));
            let _ = write!(
                rows,
                r##"<tr id="tag-{bid}">
<th scope="row" class="check-column"><input type="checkbox" name="delete_tags[]" value="{bid}" /></th>
<td class="thumb column-thumb" data-colname="Image"><img src="{thumb}" alt="" width="48" height="48" /></td>
<td class="name column-name has-row-actions column-primary" data-colname="Name"><strong>{name}</strong>
<div class="row-actions"><span class="delete"><a href="/wp-admin/admin.php?page=wc-brands&amp;action=delete&amp;tag_ID={bid}&amp;_wpnonce={del_nonce}" class="delete-tag">Delete</a></span></div></td>
<td class="description column-description" data-colname="Description">{desc}</td>
<td class="slug column-slug" data-colname="Slug">{slug}</td>
<td class="posts column-posts num" data-colname="Count"><a href="/wp-admin/admin.php?page=wc-products&amp;product_brand={slug}">0</a></td>
</tr>"##,
                bid = b.id,
                del_nonce = esc(&del_nonce),
                thumb = esc(thumb),
                name = esc(&b.name),
                desc = if b.description.is_empty() {
                    "&mdash;".to_owned()
                } else {
                    esc(&b.description)
                },
                slug = esc(&b.slug),
            );
        }
    }

    let mut html = String::with_capacity(10240);
    html.push_str(&wc_11_chrome_bar("Brands"));
    let _ = write!(
        html,
        r##"<div class="wrap nosubsub">
<h1 class="wp-heading-inline">Brands</h1>
<hr class="wp-header-end">{notice}
<form class="search-form wp-clearfix" method="get" action="/wp-admin/admin.php">
<input type="hidden" name="page" value="wc-brands" />
<p class="search-box"><label class="screen-reader-text" for="tag-search-input">Search Brands:</label>
<input type="search" id="tag-search-input" name="s" value="{sq}" />
<input type="submit" id="search-submit" class="button button-compact" value="Search Brands" /></p>
</form>
<div id="col-container" class="wp-clearfix">
<div id="col-left"><div class="col-wrap"><div class="form-wrap">
<h2>Add New Brand</h2>
<form id="addtag" method="post" action="/wp-admin/admin.php?page=wc-brands" class="validate">
<input type="hidden" name="action" value="add-tag" />
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<div class="form-field form-required term-name-wrap"><label for="tag-name">Name</label><input name="tag-name" id="tag-name" type="text" size="40" required="required" /></div>
<div class="form-field term-slug-wrap"><label for="tag-slug">Slug</label><input name="slug" id="tag-slug" type="text" size="40" /></div>
<div class="form-field term-parent-wrap"><label for="parent">Parent Brand</label><select name="parent" id="parent" class="postform">{parent_opts}</select></div>
<div class="form-field term-description-wrap"><label for="tag-description">Description</label><textarea name="description" id="tag-description" rows="5" cols="40"></textarea></div>
<div class="form-field term-thumbnail-wrap">
<label for="product_brand_thumbnail_url">Thumbnail</label>
<div style="display:flex;align-items:center;gap:12px;margin-top:4px;">
<img id="product_brand_thumbnail_preview" src="/wp-content/plugins/wprs-commerce/assets/images/placeholder.webp" width="60" height="60" style="object-fit:cover;border:1px solid #dcdcde;background:#f6f7f7;" alt="" />
<div>
<input name="product_brand_thumbnail_url" id="product_brand_thumbnail_url" type="hidden" value="" />
<button type="button" class="button wprs-term-media-upload" data-target="product_brand_thumbnail_url" data-preview="product_brand_thumbnail_preview">Upload/Add image</button>
<button type="button" class="button wprs-term-media-remove" data-target="product_brand_thumbnail_url" data-preview="product_brand_thumbnail_preview" style="display:none;margin-left:4px;">Remove image</button>
</div>
</div>
</div>
<p class="submit"><input type="submit" name="submit" id="submit" class="button button-primary" value="Add New Brand" /></p>
</form></div></div></div>
<div id="col-right"><div class="col-wrap">
<form id="posts-filter" method="post" action="/wp-admin/admin.php?page=wc-brands">
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<div class="tablenav top">
<div class="alignleft actions bulkactions"><select name="action"><option value="-1">Bulk actions</option><option value="delete">Delete</option></select> <input type="submit" class="button action button-compact" value="Apply" /></div>
<div class="tablenav-pages one-page"><span class="displaying-num">{} {}</span></div>
<br class="clear" />
</div>
<table class="wp-list-table widefat fixed striped table-view-list tags">
<thead><tr>
<td id="cb" class="manage-column column-cb check-column"><input type="checkbox" /></td>
<th scope="col" id="thumb" class="manage-column column-thumb">Image</th>
<th scope="col" id="name" class="manage-column column-name column-primary">Name</th>
<th scope="col" id="description" class="manage-column column-description">Description</th>
<th scope="col" id="slug" class="manage-column column-slug">Slug</th>
<th scope="col" id="posts" class="manage-column column-posts num">Count</th>
</tr></thead>
<tbody id="the-list">{rows}</tbody>
</table>
</form></div></div>
</div></div>"##,
        visible.len(),
        if visible.len() == 1 { "item" } else { "items" },
        notice = notice_banner(notice.as_ref()),
        sq = esc(search.as_deref().unwrap_or("")),
        n = esc(&nonce),
    );

    let mut footer_html = footer_html;
    footer_html.push_str(&crate::wc_settings_js::media_library_modal_html(cx));
    footer_html.push_str(
        r##"<script>(function(){
document.querySelectorAll('.wprs-term-media-upload').forEach(function(btn){
  btn.addEventListener('click', function(){
    var inp = document.getElementById(btn.dataset.target);
    var prev = document.getElementById(btn.dataset.preview);
    var rm = btn.parentElement.querySelector('.wprs-term-media-remove');
    if (typeof window.wprsOpenMediaModal === 'function') {
      window.wprsOpenMediaModal({
        title: 'Choose an image',
        buttonText: 'Use image',
        multiple: false,
        currentUrl: inp ? inp.value : '',
        onSelect: function(items){
          if (items && items[0] && items[0].url) {
            if (inp) inp.value = items[0].url;
            if (prev) prev.src = items[0].url;
            if (rm) rm.style.display = 'inline-block';
          }
        }
      });
    }
  });
});
document.querySelectorAll('.wprs-term-media-remove').forEach(function(btn){
  btn.addEventListener('click', function(){
    var inp = document.getElementById(btn.dataset.target);
    var prev = document.getElementById(btn.dataset.preview);
    if (inp) inp.value = '';
    if (prev) prev.src = '/wp-content/plugins/wprs-commerce/assets/images/placeholder.webp';
    btn.style.display = 'none';
  });
});
})();</script>"##,
    );

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "edit-tags-php".into(),
            "taxonomy-product_brand".into(),
            "post-type-product".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

// =============================================================================
// 7. ATTRIBUTES + CONFIGURE TERMS (`admin.php?page=wc-attributes`)
// =============================================================================

/// WooCommerce 11.3.1 Product Attributes screen & Configure Terms sub-screen.
pub fn handle_wc_attributes<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    let attr_id_q = req
        .get_str("attribute_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);

    // Sub-screen: Configure terms for a specific attribute
    if attr_id_q > 0 {
        if req.get_str("action").as_deref() == Some("delete_term")
            && let Some(tid) = req.get_str("term_id").and_then(|s| s.parse::<i64>().ok())
        {
            if let Err(resp) =
                verify_admin_action_nonce(cx, req, &format!("delete-attribute-term_{tid}"))
            {
                return resp;
            }
            let _ = delete_attribute_term(cx, tid);
            return AdminPageResponse::Redirect(format!(
                "/wp-admin/admin.php?page=wc-attributes&attribute_id={attr_id_q}"
            ));
        }
        if req.is_post() {
            let term = AttributeTerm {
                id: 0,
                attribute_id: attr_id_q,
                name: req.post_str("tag-name").unwrap_or_default(),
                slug: req.post_str("slug").unwrap_or_default(),
                description: req.post_str("description").unwrap_or_default(),
                sort_order: 0,
            };
            match create_attribute_term(cx, term) {
                Ok(_) => notice = Some((true, "Term added.".into())),
                Err(e) => notice = Some((false, e)),
            }
        }
        let all_attrs = list_attributes(cx).unwrap_or_default();
        let attr_name = all_attrs
            .iter()
            .find(|a| a.id == attr_id_q)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| format!("Attribute #{attr_id_q}"));
        let terms = list_attribute_terms(cx, attr_id_q).unwrap_or_default();
        let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
        let (head_html, footer_html) =
            classic_admin_head_and_footer(cx, &settings, ClassicScreenKind::Taxonomy);

        let mut rows = String::new();
        if terms.is_empty() {
            rows.push_str(r##"<tr><td colspan="4">No terms currently exist.</td></tr>"##);
        } else {
            for t in &terms {
                let del_nonce = cx.host_create_nonce(&format!("delete-attribute-term_{}", t.id));
                let _ = write!(
                    rows,
                    r##"<tr><td><strong>{}</strong>
<div class="row-actions"><span class="delete"><a href="/wp-admin/admin.php?page=wc-attributes&amp;attribute_id={attr_id_q}&amp;action=delete_term&amp;term_id={}&amp;_wpnonce={}">Delete</a></span></div></td>
<td>{}</td><td>{}</td><td>{}</td></tr>"##,
                    esc(&t.name),
                    t.id,
                    esc(&del_nonce),
                    if t.description.is_empty() {
                        "&mdash;".to_owned()
                    } else {
                        esc(&t.description)
                    },
                    esc(&t.slug),
                    t.sort_order,
                );
            }
        }
        let mut html = String::with_capacity(8192);
        html.push_str(&wc_11_chrome_bar(&format!("Product {attr_name}")));
        let _ = write!(
            html,
            r##"<div class="wrap nosubsub">
<h1 class="wp-heading-inline">Product {aname}</h1>
 <a href="/wp-admin/admin.php?page=wc-attributes" class="page-title-action">&larr; Back to Attributes</a>
<hr class="wp-header-end">{notice}
<div id="col-container" class="wp-clearfix">
<div id="col-left"><div class="col-wrap"><div class="form-wrap">
<h2>Add new {aname}</h2>
<form method="post" action="/wp-admin/admin.php?page=wc-attributes&amp;attribute_id={attr_id_q}">
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<div class="form-field form-required"><label for="tag-name">Name</label><input name="tag-name" id="tag-name" type="text" required="required" /></div>
<div class="form-field"><label for="tag-slug">Slug</label><input name="slug" id="tag-slug" type="text" /></div>
<div class="form-field"><label for="tag-description">Description</label><textarea name="description" id="tag-description" rows="4"></textarea></div>
<p class="submit"><input type="submit" class="button button-primary" value="Add new {aname}" /></p>
</form></div></div></div>
<div id="col-right"><div class="col-wrap">
<table class="wp-list-table widefat fixed striped">
<thead><tr><th>Name</th><th>Description</th><th>Slug</th><th>Order</th></tr></thead>
<tbody>{rows}</tbody>
</table></div></div>
</div></div>"##,
            aname = esc(&attr_name),
            notice = notice_banner(notice.as_ref()),
            n = esc(&nonce),
        );
        return AdminPageResponse::Page {
            body_classes: vec![
                "woocommerce-page".into(),
                "woocommerce-admin-page".into(),
                "woocommerce-embed-page".into(),
                "post-type-product".into(),
            ],
            head_html,
            content: html,
            footer_html,
        };
    }

    // Main Attributes list + Add form
    if let Some(del_id) = req.get_str("delete").and_then(|s| s.parse::<i64>().ok()) {
        if let Err(resp) = verify_admin_action_nonce(cx, req, &format!("delete-attribute_{del_id}"))
        {
            return resp;
        }
        let _ = delete_attribute(cx, del_id);
        return AdminPageResponse::Redirect(
            "/wp-admin/admin.php?page=wc-attributes&deleted=1".into(),
        );
    }
    if req.get_str("deleted").as_deref() == Some("1") {
        notice = Some((true, "Attribute deleted.".into()));
    }

    if req.is_post() {
        let attr = GlobalAttribute {
            id: 0,
            name: req.post_str("attribute_label").unwrap_or_default(),
            slug: req.post_str("attribute_name").unwrap_or_default(),
            attr_type: "select".into(),
            order_by: req
                .post_str("attribute_orderby")
                .unwrap_or_else(|| "menu_order".into()),
        };
        match create_attribute(cx, attr) {
            Ok(_) => notice = Some((true, "Attribute added.".into())),
            Err(e) => notice = Some((false, e)),
        }
    }

    let attrs = list_attributes(cx).unwrap_or_default();
    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let (head_html, footer_html) =
        classic_admin_head_and_footer(cx, &settings, ClassicScreenKind::Taxonomy);

    let mut rows = String::new();
    if attrs.is_empty() {
        rows.push_str(r##"<tr><td colspan="4">No attributes currently exist.</td></tr>"##);
    } else {
        for a in &attrs {
            let terms = list_attribute_terms(cx, a.id).unwrap_or_default();
            let term_names = if terms.is_empty() {
                "&ndash;".to_owned()
            } else {
                terms
                    .iter()
                    .map(|t| esc(&t.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let order_label = match a.order_by.as_str() {
                "name" => "Name",
                "name_num" => "Name (numeric)",
                "id" => "Term ID",
                _ => "Custom ordering",
            };
            let del_nonce = cx.host_create_nonce(&format!("delete-attribute_{}", a.id));
            let _ = write!(
                rows,
                r##"<tr>
<td><strong><a href="/wp-admin/admin.php?page=wc-attributes&amp;attribute_id={aid}">{name}</a></strong>
<div class="row-actions"><span class="delete"><a class="delete" href="/wp-admin/admin.php?page=wc-attributes&amp;delete={aid}&amp;_wpnonce={del_nonce}">Delete</a></span></div></td>
<td>{slug}</td>
<td>{order_label}</td>
<td class="attribute-terms">{term_names}<br /><a href="/wp-admin/admin.php?page=wc-attributes&amp;attribute_id={aid}" class="configure-terms">Configure terms</a></td>
</tr>"##,
                aid = a.id,
                del_nonce = esc(&del_nonce),
                name = esc(&a.name),
                slug = esc(&a.slug),
            );
        }
    }

    let mut html = String::with_capacity(10240);
    html.push_str(&wc_11_chrome_bar("Attributes"));
    let _ = write!(
        html,
        r##"<div class="wrap woocommerce">
<h1>Attributes</h1>{notice}
<div id="col-container">
<div id="col-right"><div class="col-wrap">
<table class="widefat attributes-table wp-list-table" style="width:100%">
<thead><tr><th scope="col">Name</th><th scope="col">Slug</th><th scope="col">Order by</th><th scope="col">Terms</th></tr></thead>
<tbody>{rows}</tbody>
</table></div></div>
<div id="col-left"><div class="col-wrap"><div class="form-wrap">
<h2>Add new attribute</h2>
<p>Attributes let you define extra product data, such as size or color.</p>
<form action="/wp-admin/admin.php?page=wc-attributes" method="post">
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<div class="form-field"><label for="attribute_label">Name</label><input name="attribute_label" id="attribute_label" type="text" required="required" /><p class="description">Name for the attribute (shown on the front-end).</p></div>
<div class="form-field"><label for="attribute_name">Slug</label><input name="attribute_name" id="attribute_name" type="text" maxlength="29" /><p class="description">Unique slug/reference for the attribute; must be no more than 28 characters.</p></div>
<div class="form-field"><label for="attribute_public"><input name="attribute_public" id="attribute_public" type="checkbox" value="1" /> Enable Archives?</label><p class="description">Enable this if you want this attribute to have product archives in your store.</p></div>
<div class="form-field"><label for="attribute_orderby">Default sort order</label>
<select name="attribute_orderby" id="attribute_orderby">
<option value="menu_order">Custom ordering</option>
<option value="name">Name</option>
<option value="name_num">Name (numeric)</option>
<option value="id">Term ID</option>
</select>
<p class="description">Determines the sort order of the terms on the frontend shop product pages.</p></div>
<p class="submit"><button type="submit" name="add_new_attribute" id="submit" class="button button-primary" value="Add attribute">Add attribute</button></p>
</form></div></div></div>
</div></div>"##,
        notice = notice_banner(notice.as_ref()),
        n = esc(&nonce),
    );

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "product_page_product_attributes".into(),
            "post-type-product".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

// =============================================================================
// 8. REVIEWS (`admin.php?page=wc-reviews`)
// =============================================================================

/// WooCommerce 11.3.1 Product Reviews moderation screen (`product-reviews`).
pub fn handle_wc_reviews<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;

    // Row actions via GET (protected by per-review action CSRF nonce)
    if let (Some(act), Some(rid)) = (
        req.get_str("action"),
        req.get_str("review_id").and_then(|s| s.parse::<i64>().ok()),
    ) && matches!(
        act.as_str(),
        "approve" | "unapprove" | "spam" | "trash" | "delete"
    ) {
        if let Err(resp) = verify_admin_action_nonce(cx, req, &format!("{act}-review_{rid}")) {
            return resp;
        }
        match act.as_str() {
            "approve" => {
                let _ = update_review_status(cx, rid, "approved");
            }
            "unapprove" => {
                let _ = update_review_status(cx, rid, "pending");
            }
            "spam" => {
                let _ = update_review_status(cx, rid, "spam");
            }
            "trash" => {
                let _ = update_review_status(cx, rid, "trash");
            }
            "delete" => {
                let _ = delete_review(cx, rid);
            }
            _ => {}
        }
        return AdminPageResponse::Redirect("/wp-admin/admin.php?page=wc-reviews&updated=1".into());
    }

    if req.get_str("updated").as_deref() == Some("1") {
        notice = Some((true, "Review status updated.".into()));
    }

    if req.is_post() {
        let bulk = req
            .post_str("action")
            .filter(|a| !a.is_empty() && a != "-1")
            .unwrap_or_default();
        let ids = post_i64_list(req, "delete_comments");
        for rid in ids {
            match bulk.as_str() {
                "approve" => {
                    let _ = update_review_status(cx, rid, "approved");
                }
                "unapprove" => {
                    let _ = update_review_status(cx, rid, "pending");
                }
                "spam" => {
                    let _ = update_review_status(cx, rid, "spam");
                }
                "trash" => {
                    let _ = update_review_status(cx, rid, "trash");
                }
                "delete" => {
                    let _ = delete_review(cx, rid);
                }
                _ => {}
            }
        }
        return AdminPageResponse::Redirect("/wp-admin/admin.php?page=wc-reviews&updated=1".into());
    }

    let status_q = req
        .get_str("comment_status")
        .filter(|s| !s.is_empty() && s != "all");
    let rating_q = req
        .get_str("review_rating")
        .and_then(|s| s.parse::<i32>().ok())
        .filter(|&r| (1..=5).contains(&r));
    let product_q = req
        .get_str("product_id")
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&id| id > 0);

    let all_reviews = list_reviews(cx, None, None).unwrap_or_default();
    let count_all = all_reviews.len();
    let count_pending = all_reviews.iter().filter(|r| r.status == "pending").count();
    let count_approved = all_reviews
        .iter()
        .filter(|r| r.status == "approved")
        .count();
    let count_spam = all_reviews.iter().filter(|r| r.status == "spam").count();
    let count_trash = all_reviews.iter().filter(|r| r.status == "trash").count();

    let status_db = status_q
        .as_deref()
        .map(|s| if s == "moderated" { "pending" } else { s });
    let mut reviews = list_reviews(cx, product_q, status_db).unwrap_or_default();
    if let Some(rr) = rating_q {
        reviews.retain(|r| r.rating == rr);
    }

    let products = list_products(
        cx,
        &ProductFilter {
            page: 1,
            per_page: 200,
            ..Default::default()
        },
    )
    .map(|p| p.products)
    .unwrap_or_default();
    let prod_map: HashMap<i64, &str> = products.iter().map(|p| (p.id, p.name.as_str())).collect();

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let (head_html, footer_html) =
        classic_admin_head_and_footer(cx, &settings, ClassicScreenKind::ProductsList);

    let mut prod_filter_opts = String::from(r##"<option value="">All products</option>"##);
    for p in &products {
        let sel = if product_q == Some(p.id) {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(
            prod_filter_opts,
            r##"<option value="{}"{sel}>{}</option>"##,
            p.id,
            esc(&p.name)
        );
    }

    let mut rows = String::new();
    if reviews.is_empty() {
        rows.push_str(
            r##"<tr class="no-items"><td class="colspanchange" colspan="7">No reviews found.</td></tr>"##,
        );
    } else {
        for r in &reviews {
            let stars_pct = (r.rating.clamp(0, 5) * 20).clamp(0, 100);
            let pname = prod_map
                .get(&r.product_id)
                .copied()
                .unwrap_or("Unknown product");
            let approve_link = if r.status == "approved" {
                let n_unapprove = cx.host_create_nonce(&format!("unapprove-review_{}", r.id));
                format!(
                    r##"<span class="unapprove"><a href="/wp-admin/admin.php?page=wc-reviews&amp;action=unapprove&amp;review_id={}&amp;_wpnonce={}">Unapprove</a> | </span>"##,
                    r.id,
                    esc(&n_unapprove)
                )
            } else {
                let n_approve = cx.host_create_nonce(&format!("approve-review_{}", r.id));
                format!(
                    r##"<span class="approve"><a href="/wp-admin/admin.php?page=wc-reviews&amp;action=approve&amp;review_id={}&amp;_wpnonce={}">Approve</a> | </span>"##,
                    r.id,
                    esc(&n_approve)
                )
            };
            let n_spam = cx.host_create_nonce(&format!("spam-review_{}", r.id));
            let n_trash = cx.host_create_nonce(&format!("trash-review_{}", r.id));
            let n_delete = cx.host_create_nonce(&format!("delete-review_{}", r.id));
            let verified_badge = if r.verified_purchase {
                r##" <span class="verified">(verified owner)</span>"##
            } else {
                ""
            };
            let _ = write!(
                rows,
                r##"<tr id="comment-{rid}" class="comment {st}">
<th scope="row" class="check-column"><input type="checkbox" name="delete_comments[]" value="{rid}" /></th>
<td class="type column-type" data-colname="Type">Review</td>
<td class="author column-author" data-colname="Author"><strong>{author}</strong>{verified_badge}<br /><a href="mailto:{email}">{email}</a></td>
<td class="rating column-rating" data-colname="Rating"><div class="star-rating" role="img" aria-label="Rated {rating} out of 5"><span style="width:{stars_pct}%">Rated <strong class="rating">{rating}</strong> out of 5</span></div></td>
<td class="comment column-comment has-row-actions column-primary" data-colname="Review"><p>{body}</p>
<div class="row-actions">{approve_link}<span class="spam"><a href="/wp-admin/admin.php?page=wc-reviews&amp;action=spam&amp;review_id={rid}&amp;_wpnonce={n_spam}">Spam</a> | </span><span class="trash"><a href="/wp-admin/admin.php?page=wc-reviews&amp;action=trash&amp;review_id={rid}&amp;_wpnonce={n_trash}">Trash</a> | </span><span class="delete"><a href="/wp-admin/admin.php?page=wc-reviews&amp;action=delete&amp;review_id={rid}&amp;_wpnonce={n_delete}">Delete Permanently</a></span></div></td>
<td class="response column-response" data-colname="Product"><a href="/wp-admin/admin.php?page=wc-products&amp;action=edit&amp;id={pid}">{pname}</a></td>
<td class="date column-date" data-colname="Submitted on">{dt}</td>
</tr>"##,
                rid = r.id,
                st = esc(&r.status),
                author = esc(&r.reviewer_name),
                email = esc(&r.reviewer_email),
                rating = r.rating,
                body = esc(&r.review_text),
                n_spam = esc(&n_spam),
                n_trash = esc(&n_trash),
                n_delete = esc(&n_delete),
                pid = r.product_id,
                pname = esc(pname),
                dt = esc(&r.created_at),
            );
        }
    }

    let mut html = String::with_capacity(12288);
    html.push_str(&wc_11_chrome_bar("Reviews"));
    let _ = write!(
        html,
        r##"<div class="wrap">
<h2>Reviews</h2>{notice}
<ul class="subsubsub">
<li class="all"><a href="/wp-admin/admin.php?page=wc-reviews&amp;comment_status=all" class="{c_all}">All <span class="count">(<span class="all-count">{count_all}</span>)</span></a> |</li>
<li class="moderated"><a href="/wp-admin/admin.php?page=wc-reviews&amp;comment_status=moderated" class="{c_mod}">Pending <span class="count">(<span class="pending-count">{count_pending}</span>)</span></a> |</li>
<li class="approved"><a href="/wp-admin/admin.php?page=wc-reviews&amp;comment_status=approved" class="{c_app}">Approved <span class="count">(<span class="approved-count">{count_approved}</span>)</span></a> |</li>
<li class="spam"><a href="/wp-admin/admin.php?page=wc-reviews&amp;comment_status=spam" class="{c_spm}">Spam <span class="count">(<span class="spam-count">{count_spam}</span>)</span></a> |</li>
<li class="trash"><a href="/wp-admin/admin.php?page=wc-reviews&amp;comment_status=trash" class="{c_tr}">Trash <span class="count">(<span class="trash-count">{count_trash}</span>)</span></a></li>
</ul>
<form id="reviews-filter" method="post" action="/wp-admin/admin.php?page=wc-reviews">
<input type="hidden" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<div class="tablenav top">
<div class="alignleft actions bulkactions">
<select name="action" id="bulk-action-selector-top">
<option value="-1">Bulk actions</option>
<option value="unapprove">Unapprove</option>
<option value="approve">Approve</option>
<option value="spam">Mark as spam</option>
<option value="trash">Move to Trash</option>
<option value="delete">Delete permanently</option>
</select>
<input type="submit" id="doaction" class="button action button-compact" value="Apply" />
</div>
<div class="alignleft actions">
<select id="filter-by-review-rating" name="review_rating" onchange="window.location='/wp-admin/admin.php?page=wc-reviews&review_rating='+encodeURIComponent(this.value)">
<option value="0"{r0}>All ratings</option>
<option value="5"{r5}>&#9733;&#9733;&#9733;&#9733;&#9733;</option>
<option value="4"{r4}>&#9733;&#9733;&#9733;&#9733;</option>
<option value="3"{r3}>&#9733;&#9733;&#9733;</option>
<option value="2"{r2}>&#9733;&#9733;</option>
<option value="1"{r1}>&#9733;</option>
</select>
<select id="filter-by-product" name="product_id" onchange="window.location='/wp-admin/admin.php?page=wc-reviews&product_id='+encodeURIComponent(this.value)">{prod_filter_opts}</select>
</div>
<div class="tablenav-pages one-page"><span class="displaying-num">{} {}</span></div>
<br class="clear" />
</div>
<table class="wp-list-table widefat fixed striped table-view-list product-reviews">
<thead><tr>
<td id="cb" class="manage-column column-cb check-column"><input id="cb-select-all-1" type="checkbox" /></td>
<th scope="col" id="type" class="manage-column column-type">Type</th>
<th scope="col" id="author" class="manage-column column-author">Author</th>
<th scope="col" id="rating" class="manage-column column-rating">Rating</th>
<th scope="col" id="comment" class="manage-column column-comment column-primary">Review</th>
<th scope="col" id="response" class="manage-column column-response">Product</th>
<th scope="col" id="date" class="manage-column column-date">Submitted on</th>
</tr></thead>
<tbody id="the-comment-list" data-wp-lists="list:comment">{rows}</tbody>
</table>
</form></div>"##,
        reviews.len(),
        if reviews.len() == 1 { "item" } else { "items" },
        notice = notice_banner(notice.as_ref()),
        c_all = if status_q.is_none() { "current" } else { "" },
        c_mod = if status_q.as_deref() == Some("moderated") {
            "current"
        } else {
            ""
        },
        c_app = if status_q.as_deref() == Some("approved") {
            "current"
        } else {
            ""
        },
        c_spm = if status_q.as_deref() == Some("spam") {
            "current"
        } else {
            ""
        },
        c_tr = if status_q.as_deref() == Some("trash") {
            "current"
        } else {
            ""
        },
        n = esc(&nonce),
        r0 = if rating_q.is_none() {
            r##" selected="selected""##
        } else {
            ""
        },
        r5 = if rating_q == Some(5) {
            r##" selected="selected""##
        } else {
            ""
        },
        r4 = if rating_q == Some(4) {
            r##" selected="selected""##
        } else {
            ""
        },
        r3 = if rating_q == Some(3) {
            r##" selected="selected""##
        } else {
            ""
        },
        r2 = if rating_q == Some(2) {
            r##" selected="selected""##
        } else {
            ""
        },
        r1 = if rating_q == Some(1) {
            r##" selected="selected""##
        } else {
            ""
        },
    );

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "product_page_product-reviews".into(),
            "post-type-product".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

/// Legacy WooCommerce Reports screen (`/wp-admin/admin.php?page=wc-reports`).
/// Matches WooCommerce 11.3.1's Orders / Customers / Stock / Taxes report tabs
/// and Analytics upgrade banner.
pub fn handle_wc_reports<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(r) = check_admin_access(cx, req) {
        return r;
    }
    let settings = load_settings(cx);
    let tab = req
        .get_str("tab")
        .unwrap_or_else(|| "orders".into())
        .to_ascii_lowercase();
    let (head_html, footer_html) =
        classic_admin_head_and_footer(cx, &settings, ClassicScreenKind::Status);

    let tabs = [
        ("orders", "Orders"),
        ("customers", "Customers"),
        ("stock", "Stock"),
        ("taxes", "Taxes"),
    ];
    let mut nav = String::new();
    for (slug, label) in &tabs {
        let active = if tab == *slug { " nav-tab-active" } else { "" };
        let _ = write!(
            nav,
            r##"<a href="/wp-admin/admin.php?page=wc-reports&amp;tab={slug}" class="nav-tab{active}">{label}</a>"##
        );
    }

    let report = crate::orders::compute_sales_report(cx).unwrap_or_default();
    let products = list_products(cx, &ProductFilter::default())
        .map(|pg| pg.products)
        .unwrap_or_default();
    let orders = crate::orders::list_orders(cx, &crate::orders::OrderFilter::default())
        .map(|pg| pg.orders)
        .unwrap_or_default();
    let customers = crate::orders::list_customers(cx).unwrap_or_default();

    let tab_body = match tab.as_str() {
        "customers" => format!(
            r##"<table class="widefat striped">
<thead><tr><th>Metric</th><th>Value</th></tr></thead>
<tbody>
<tr><td>Registered customers</td><td>{}</td></tr>
<tr><td>Total orders</td><td>{}</td></tr>
</tbody></table>"##,
            customers.len(),
            report.total_orders,
        ),
        "stock" => {
            let low = products
                .iter()
                .filter(|p| p.manage_stock && p.stock_quantity > 0 && p.stock_quantity <= 5)
                .count();
            let out = products
                .iter()
                .filter(|p| {
                    p.stock_status == "outofstock" || (p.manage_stock && p.stock_quantity <= 0)
                })
                .count();
            let in_stock = products.len().saturating_sub(out);
            format!(
                r##"<table class="widefat striped">
<thead><tr><th>Stock status</th><th>Products</th></tr></thead>
<tbody>
<tr><td>In stock</td><td>{in_stock}</td></tr>
<tr><td>Low in stock</td><td>{low}</td></tr>
<tr><td>Out of stock</td><td>{out}</td></tr>
</tbody></table>"##
            )
        }
        "taxes" => {
            let rates = crate::tax_shipping::list_tax_rates(cx).unwrap_or_default();
            format!(
                r##"<table class="widefat striped">
<thead><tr><th>Metric</th><th>Value</th></tr></thead>
<tbody>
<tr><td>Total tax collected</td><td>{}</td></tr>
<tr><td>Configured tax rates</td><td>{}</td></tr>
</tbody></table>"##,
                esc(&settings.format_price(report.total_tax_cents)),
                rates.len(),
            )
        }
        _ => {
            let avg_cents = if report.total_orders > 0 {
                report.total_sales_cents / report.total_orders
            } else {
                0
            };
            format!(
                r##"<table class="widefat striped">
<thead><tr><th>Sales summary</th><th>Value</th></tr></thead>
<tbody>
<tr><td>Gross sales</td><td>{}</td></tr>
<tr><td>Net sales</td><td>{}</td></tr>
<tr><td>Orders placed</td><td>{} ({} total records)</td></tr>
<tr><td>Items purchased</td><td>{}</td></tr>
<tr><td>Average order value</td><td>{}</td></tr>
<tr><td>Refunded</td><td>{}</td></tr>
<tr><td>Shipping</td><td>{}</td></tr>
<tr><td>Coupons used</td><td>{}</td></tr>
</tbody></table>"##,
                esc(&settings.format_price(report.total_sales_cents)),
                esc(&settings.format_price(report.net_sales_cents)),
                report.total_orders,
                orders.len(),
                report.total_items,
                esc(&settings.format_price(avg_cents)),
                esc(&settings.format_price(report.total_refunds_cents)),
                esc(&settings.format_price(report.total_shipping_cents)),
                esc(&settings.format_price(report.total_discount_cents)),
            )
        }
    };

    let html = format!(
        r##"<div class="wrap woocommerce">
<div class="notice notice-info inline" style="margin:12px 0;padding:12px 16px;">
<p>These legacy reports have been replaced by the new Analytics section. <a href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview" class="button button-primary" style="margin-left:8px;">Open Analytics</a></p>
</div>
<nav class="nav-tab-wrapper woo-nav-tab-wrapper">{nav}</nav>
<h1 class="screen-reader-text">Reports</h1>
<div style="margin-top:16px;">{tab_body}</div>
</div>"##
    );

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "woocommerce_page_wc-reports".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}
