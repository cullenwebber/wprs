//! WooCommerce 11.3.1 `window.wcSettings` bootstrapper, script/style dependency
//! loader, classic admin screen params/assets, and 32px top chrome strip.
//!
//! All script and stylesheet paths reference either WordPress core bundles
//! (`/wp-includes/...`) or vendored WooCommerce 11.3.1 assets under
//! `/wp-content/plugins/wprs-commerce/assets/`.

use crate::locale::{list_countries, states_for_country};
use crate::money::{CurrencyPosition, SUPPORTED_CURRENCIES, currency_info};
use crate::payments::{enabled_gateways, list_gateways};
use crate::settings::CommerceSettings;
use crate::tax_shipping::{list_shipping_methods, list_shipping_zones};
use serde_json::{Map, Value as JsonValue, json};
use std::fmt::Write as _;
use wprs_sdk::PluginHost;

/// Target WooCommerce asset & API parity version.
pub const WC_VERSION: &str = "11.3.1";
/// Target WordPress core asset parity version.
pub const WP_VERSION: &str = "7.1.4";
/// Public URL prefix for vendored WooCommerce 11.3.1 static assets.
pub const PLUGIN_ASSETS_PATH: &str = "/wp-content/plugins/wprs-commerce/assets/";

/// Classic wp-admin screen classification for enqueuing exact WooCommerce 11.3.1
/// styles, inline parameter globals, and interactive scripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassicScreenKind {
    OrdersList,
    OrderEdit,
    ProductsList,
    ProductEdit,
    Coupons,
    Settings,
    Status,
    Taxonomy,
}

/// Ordered stylesheets required to boot the WooCommerce 11.3.1 React Admin SPA.
pub const ADMIN_SPA_STYLESHEETS: &[(&str, &str)] = &[
    (
        "brands-admin-styles-css",
        "/wp-content/plugins/wprs-commerce/assets/css/brands-admin.css",
    ),
    (
        "woocommerce_admin_menu_styles-css",
        "/wp-content/plugins/wprs-commerce/assets/css/menu.css",
    ),
    (
        "wc-components-css",
        "/wp-content/plugins/wprs-commerce/assets/client/admin/components/style.css",
    ),
    (
        "wc-customer-effort-score-css",
        "/wp-content/plugins/wprs-commerce/assets/client/admin/customer-effort-score/style.css",
    ),
    (
        "wc-experimental-css",
        "/wp-content/plugins/wprs-commerce/assets/client/admin/experimental/style.css",
    ),
    (
        "wc-admin-app-css",
        "/wp-content/plugins/wprs-commerce/assets/client/admin/app/style.css",
    ),
    (
        "wc-onboarding-css",
        "/wp-content/plugins/wprs-commerce/assets/client/admin/onboarding/style.css",
    ),
];

/// Ordered stylesheets loaded on classic WooCommerce 11.3.1 wp-admin screens.
pub const CLASSIC_ADMIN_STYLESHEETS: &[(&str, &str)] = &[
    (
        "brands-admin-styles-css",
        "/wp-content/plugins/wprs-commerce/assets/css/brands-admin.css",
    ),
    (
        "woocommerce_admin_menu_styles-css",
        "/wp-content/plugins/wprs-commerce/assets/css/menu.css",
    ),
    (
        "woocommerce_admin_styles-css",
        "/wp-content/plugins/wprs-commerce/assets/css/admin.css",
    ),
    (
        "select2-css",
        "/wp-content/plugins/wprs-commerce/assets/css/select2.css",
    ),
    (
        "jquery-ui-style-css",
        "/wp-content/plugins/wprs-commerce/assets/css/jquery-ui/jquery-ui.min.css",
    ),
    (
        "wc-admin-embed-css",
        "/wp-content/plugins/wprs-commerce/assets/client/admin/embed/style.css",
    ),
];

/// Minimal WooCommerce 11.3.1 / WP 7.x `#3858e9` modern button, focus-ring,
/// postbox, and 32px chrome polish stylesheet.
///
/// Intentionally preserves WordPress's native `<select>` SVG dropdown chevron
/// and full-width `#poststuff` / `#post-body.columns-2` (`280px` right sidebar).
const WC_11_CLASSIC_POLISH_CSS: &str = r#"
:root {
    --wp-admin-theme-color: #3858e9;
    --wp-admin-theme-color-darker-10: #2145e6;
    --wp-admin-theme-color-darker-20: #183ad6;
}
.woocommerce-page .button-primary,
.woocommerce-embed-page .button-primary,
.woocommerce-page .page-title-action:focus,
.woocommerce-embed-page .page-title-action:focus {
    background: var(--wp-admin-theme-color);
    border-color: var(--wp-admin-theme-color);
    color: #fff;
}
.woocommerce-page .button-primary:hover,
.woocommerce-page .button-primary:focus,
.woocommerce-embed-page .button-primary:hover,
.woocommerce-embed-page .button-primary:focus {
    background: var(--wp-admin-theme-color-darker-10);
    border-color: var(--wp-admin-theme-color-darker-10);
    color: #fff;
}
.woocommerce-page .button-secondary,
.woocommerce-embed-page .button-secondary,
.woocommerce-page .page-title-action,
.woocommerce-embed-page .page-title-action {
    border-color: var(--wp-admin-theme-color);
    color: var(--wp-admin-theme-color);
}
.woocommerce-page .postbox,
.woocommerce-embed-page .postbox {
    border: 1px solid #dcdcde;
    border-radius: 4px;
    box-shadow: 0 1px 1px rgba(0, 0, 0, 0.04);
}
.woocommerce-page #poststuff,
.woocommerce-embed-page #poststuff {
    max-width: none;
    width: 100%;
}
/* The embedded header renders inside #wpbody (PHP mounts it before #wpbody), so cancel
   `.woocommerce-embed-page #wpbody .woocommerce-layout{padding-top:10px}` for it. */
#wpbody #woocommerce-embedded-root > .woocommerce-layout {
    padding-top: 0;
}
"#;

/// Build the full dynamic `window.wcSettings` JSON payload for the WooCommerce
/// 11.3.1 React Admin SPA (`assets/client/admin/app/index.js`) and embedded
/// admin screens.
pub fn build_admin_wc_settings_json<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
) -> JsonValue {
    let site_url = normalized_site_url(cx);
    let admin_url = format!("{site_url}/wp-admin/");
    let home_url = format!("{site_url}/");
    let wc_asset_url = format!("{site_url}{PLUGIN_ASSETS_PATH}");
    let wc_admin_asset_url = format!("{site_url}{PLUGIN_ASSETS_PATH}images");
    let placeholder_img = format!("{site_url}{PLUGIN_ASSETS_PATH}images/placeholder.webp");
    let rest_base = format!("{site_url}/wp-json");

    let currency = build_currency_json(settings);
    let locale = build_locale_json();
    let order_statuses = build_order_statuses_json();
    let countries = build_countries_map();
    let country_states = build_country_states_map();
    let store_pages = build_store_pages_json(&site_url);
    let current_user_id = cx.host_current_user_id();
    let is_admin = cx.host_current_user_can("manage_options");
    let site_title = resolve_site_title(cx, settings);
    let date_format = resolve_date_format(cx);
    let current_user_data = build_current_user_data_json(cx, &site_url, current_user_id, is_admin);

    let default_country_state = if settings.store_state.trim().is_empty() {
        settings.store_country.clone()
    } else {
        format!(
            "{}:{}",
            settings.store_country.trim(),
            settings.store_state.trim()
        )
    };

    let mut payment_gateways_map = Map::new();
    for gw in list_gateways(settings) {
        payment_gateways_map.insert(gw.id, JsonValue::String(gw.title));
    }

    let connect_nonce = cx.host_create_nonce("wc-helper-connect");
    let dismiss_notice_nonce = cx.host_create_nonce("dismiss_notice");
    let wcpay_nonce = cx.host_create_nonce("wcpay-connect");
    let email_preview_nonce = cx.host_create_nonce("wc-email-preview");
    let email_listing_nonce = cx.host_create_nonce("wc-email-listing");
    let helper_refresh_nonce = cx.host_create_nonce("refresh");
    let feature_nonce = cx.host_create_nonce("change_feature_enable");
    let install_ts = cx.host_unix_time().to_string();

    let user_email = cx
        .host_user_info(current_user_id)
        .map(|u| u.email)
        .unwrap_or_else(|| cx.host_admin_email());

    let cur_info = currency_info(&settings.currency);

    let mut currency_symbols = Map::new();
    for cur in SUPPORTED_CURRENCIES {
        currency_symbols.insert(
            cur.code.to_owned(),
            JsonValue::String(cur.symbol.to_owned()),
        );
    }

    let preload_settings = json!({
        "general": {
            "woocommerce_store_address": &settings.store_address,
            "woocommerce_store_address_2": "",
            "woocommerce_store_city": &settings.store_city,
            "woocommerce_default_country": &default_country_state,
            "woocommerce_store_postcode": &settings.store_postcode,
            "woocommerce_allowed_countries": "all",
            "woocommerce_all_except_countries": "",
            "woocommerce_specific_allowed_countries": "",
            "woocommerce_ship_to_countries": "",
            "woocommerce_specific_ship_to_countries": "",
            "woocommerce_default_customer_address": "base",
            "woocommerce_address_autocomplete_enabled": "no",
            "woocommerce_calc_taxes": if settings.taxes_enabled { "yes" } else { "no" },
            "woocommerce_enable_coupons": if settings.enable_coupons { "yes" } else { "no" },
            "woocommerce_calc_discounts_sequentially": "no",
            "woocommerce_currency": &settings.currency,
            "woocommerce_currency_pos": settings.currency_position.as_str(),
            "woocommerce_price_thousand_sep": &settings.thousand_sep,
            "woocommerce_price_decimal_sep": &settings.decimal_sep,
            "woocommerce_price_num_decimals": cur_info.minor_units.to_string(),
        }
    });

    let wc_admin_settings = json!({
        "woocommerce_excluded_report_order_statuses": ["pending", "cancelled", "failed"],
        "woocommerce_actionable_order_statuses": ["processing", "on-hold"],
        "woocommerce_default_date_range": "period=month&compare=previous_year",
        "woocommerce_date_type": "date_paid",
        "woocommerce_analytics_scheduled_import": "yes",
        "woocommerce_analytics_import_interval": "12 hours",
    });

    let data_endpoints = build_data_endpoints_json(&rest_base);
    let features = build_admin_features_definition_json();
    let onboarding = json!({
        "profile": {
            "skipped": true,
            "completed": true,
            "wccom_connected": false,
        },
        "currencySymbols": currency_symbols,
        "euCountries": [
            "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR",
            "DE", "GR", "HU", "IE", "IT", "LV", "LT", "LU", "MT", "NL",
            "PL", "PT", "RO", "SK", "SI", "ES", "SE"
        ],
        "localeInfo": {
            "US": {
                "currency_code": "USD",
                "currency_pos": "left",
                "thousand_sep": ",",
                "decimal_sep": ".",
                "num_decimals": 2,
                "weight_unit": "lbs",
                "dimension_unit": "in",
                "direction": "ltr",
                "default_locale": "en_US",
                "name": "United States (US) dollar",
                "singular": "US dollar",
                "plural": "US dollars",
                "short_symbol": "$",
                "locales": {
                    "en_US": {
                        "thousand_sep": ",",
                        "decimal_sep": ".",
                        "direction": "ltr",
                        "currency_pos": "left"
                    },
                    "default": {
                        "thousand_sep": ",",
                        "decimal_sep": ".",
                        "direction": "ltr",
                        "currency_pos": "left"
                    }
                }
            }
        },
        "industries": {
            "fashion-apparel-accessories": { "label": "Fashion, apparel, and accessories", "use_description": false, "description_label": "" },
            "health-beauty": { "label": "Health and beauty", "use_description": false, "description_label": "" },
            "electronics-computers": { "label": "Electronics and computers", "use_description": false, "description_label": "" },
            "food-drink": { "label": "Food and drink", "use_description": false, "description_label": "" },
            "home-furniture-garden": { "label": "Home, furniture, and garden", "use_description": false, "description_label": "" },
            "education-and-learning": { "label": "Education and learning", "use_description": false, "description_label": "" },
            "sports-and-recreation": { "label": "Sports and recreation", "use_description": false, "description_label": "" },
            "arts-and-crafts": { "label": "Arts and crafts", "use_description": false, "description_label": "" },
            "other": { "label": "Other", "use_description": true, "description_label": "Description" }
        }
    });

    json!({
        "shippingCostRequiresAddress": false,
        "adminUrl": &admin_url,
        "countries": countries,
        "currency": &currency,
        "currentSiteId": 1,
        "currentUserId": current_user_id,
        "currentUserIsAdmin": is_admin,
        "currentThemeIsFSETheme": true,
        "dateFormat": &date_format,
        "homeUrl": &home_url,
        "isMultisite": false,
        "locale": &locale,
        "isRemoteLoggingEnabled": false,
        "dashboardUrl": format!("{site_url}/my-account/"),
        "orderStatuses": &order_statuses,
        "placeholderImgSrc": &placeholder_img,
        "productsSettings": {
            "cartRedirectAfterAdd": false,
        },
        "siteTitle": &site_title,
        "storePages": store_pages,
        "wcAssetUrl": &wc_asset_url,
        "wcVersion": WC_VERSION,
        "wpLoginUrl": format!("{site_url}/wp-login.php"),
        "wpVersion": WP_VERSION,
        "experimentalWcRestApiV4": false,
        "experimentalCartSaveForLater": false,
        "preloadedApiRequestPaths": [],
        "countryStates": country_states,
        "admin": {
            "wccomHelper": {
                "isConnected": false,
                "connectURL": format!("{admin_url}admin.php?page=wc-settings"),
                "reConnectURL": format!("{admin_url}admin.php?page=wc-settings"),
                "userEmail": &user_email,
                "userAvatar": "",
                "storeCountry": &settings.store_country,
                "storeName": &site_title,
                "inAppPurchaseURLParams": {},
                "installedProducts": [],
                "wooUpdateManagerInstalled": false,
                "wooUpdateManagerActive": false,
                "wooUpdateManagerInstallUrl": "",
                "wooUpdateManagerPluginSlug": "woo-update-manager",
                "dismissNoticeNonce": &dismiss_notice_nonce,
            },
            "woocommerce_payments_nox_profile": {
                "business_country_code": &settings.store_country,
            },
            "orderStatuses": &order_statuses,
            "stockStatuses": {
                "instock": "In stock",
                "outofstock": "Out of stock",
                "onbackorder": "On backorder",
            },
            "currency": &currency,
            "locale": &locale,
            "preloadOptions": {
                "woocommerce_default_homepage_layout": false,
                "woocommerce_admin_install_timestamp": &install_ts,
                "woocommerce_admin_transient_notices_queue": false,
            },
            "preloadSettings": preload_settings,
            "currentUserData": current_user_data,
            "reviewsEnabled": if settings.enable_reviews { "yes" } else { "no" },
            "manageStock": if settings.manage_stock_default { "yes" } else { "no" },
            "commentModeration": "0",
            "notifyLowStockAmount": settings.low_stock_threshold.to_string(),
            "wcAdminAssetUrl": &wc_admin_asset_url,
            "wcVersion": WC_VERSION,
            "siteUrl": &site_url,
            "shopUrl": format!("{site_url}/shop/"),
            "homeUrl": &site_url,
            "dateFormat": &date_format,
            "timeZone": "+00:00",
            "plugins": {
                "installedPlugins": ["woocommerce", "wprs-commerce"],
                "activePlugins": ["woocommerce", "wprs-commerce"],
            },
            "__experimentalFlags": [],
            "woocommerceTranslation": "Commerce",
            "unregisteredOrderStatuses": [],
            "usesNewFullRefundData": true,
            "couponTypes": {
                "percent": "Percentage discount",
                "fixed_cart": "Fixed cart discount",
                "fixed_product": "Fixed product discount",
            },
            "paymentGateways": payment_gateways_map,
            "variationTitleAttributesSeparator": " - ",
            "dataEndpoints": data_endpoints,
            "wcAdminSettings": &wc_admin_settings,
            "wcAdminSettingsDefaults": &wc_admin_settings,
            "allowMarketplaceSuggestions": false,
            "connectNonce": &connect_nonce,
            "wcpay_welcome_page_connect_nonce": &wcpay_nonce,
            "email_preview_nonce": &email_preview_nonce,
            "email_listing_nonce": &email_listing_nonce,
            "wc_helper_nonces": {
                "refresh": &helper_refresh_nonce,
            },
            "features": features,
            "gutenberg_version": 0,
            "taxRecommendationsHidden": true,
            "_feature_nonce": &feature_nonce,
            "onboarding": onboarding,
            "alertCount": "0",
            "visibleTaskListIds": ["setup", "extended"],
            "completedTaskListIds": [],
            "marketing": {
                "installedExtensions": [],
                "canInstallPlugins": false,
            },
        },
    })
}

/// Build the exact frontend `window.wcSettings` JSON payload required by
/// WooCommerce Blocks (`cart-frontend.js`, `checkout-frontend.js`,
/// `mini-cart-frontend.js`).
pub fn build_storefront_wc_settings_json<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
) -> JsonValue {
    let site_url = normalized_site_url(cx);
    let admin_url = format!("{site_url}/wp-admin/");
    let home_url = format!("{site_url}/");
    let wc_asset_url = format!("{site_url}{PLUGIN_ASSETS_PATH}");
    let placeholder_img = format!("{site_url}{PLUGIN_ASSETS_PATH}images/placeholder.webp");

    let currency = build_currency_json(settings);
    let locale = build_locale_json();
    let order_statuses = build_order_statuses_json();
    let countries = build_countries_map();
    let country_data = build_storefront_country_data_map();
    let store_pages = build_store_pages_json(&site_url);
    let current_user_id = cx.host_current_user_id();
    let is_admin = cx.host_current_user_can("manage_options");
    let site_title = resolve_site_title(cx, settings);
    let date_format = resolve_date_format(cx);

    let active_gateways = enabled_gateways(settings);
    let mut payment_method_sort_order = Vec::with_capacity(active_gateways.len());
    let mut payment_method_data = Map::new();
    for gw in &active_gateways {
        payment_method_sort_order.push(JsonValue::String(gw.id.clone()));
        payment_method_data.insert(
            gw.id.clone(),
            json!({
                "title": gw.title,
                "description": gw.description,
                "enableForVirtual": true,
                "enableForShippingMethods": [],
                "supports": gw.supports,
            }),
        );
    }

    let (shipping_methods_exist, local_pickup_enabled) = detect_shipping_state(cx);

    let default_country = if settings.store_country.trim().is_empty() {
        "US".to_owned()
    } else {
        settings.store_country.trim().to_ascii_uppercase()
    };
    let default_state = settings.store_state.trim().to_owned();
    let user_email = cx
        .host_user_info(current_user_id)
        .map(|u| u.email)
        .unwrap_or_default();

    let cur_info = currency_info(&settings.currency);
    let (currency_prefix, currency_suffix) = currency_prefix_suffix(settings, cur_info.symbol);

    let billing_address = json!({
        "first_name": "",
        "last_name": "",
        "company": "",
        "address_1": "",
        "address_2": "",
        "city": "",
        "state": &default_state,
        "postcode": "",
        "country": &default_country,
        "email": &user_email,
        "phone": "",
    });
    let shipping_address = json!({
        "first_name": "",
        "last_name": "",
        "company": "",
        "address_1": "",
        "address_2": "",
        "city": "",
        "state": &default_state,
        "postcode": "",
        "country": &default_country,
        "phone": "",
    });

    let empty_cart = json!({
        "items": [],
        "coupons": [],
        "fees": [],
        "totals": {
            "total_items": "0",
            "total_items_tax": "0",
            "total_fees": "0",
            "total_fees_tax": "0",
            "total_discount": "0",
            "total_discount_tax": "0",
            "total_shipping": null,
            "total_shipping_tax": null,
            "total_price": "0",
            "total_tax": "0",
            "tax_lines": [],
            "currency_code": &settings.currency,
            "currency_symbol": cur_info.symbol,
            "currency_minor_unit": cur_info.minor_units,
            "currency_decimal_separator": &settings.decimal_sep,
            "currency_thousand_separator": &settings.thousand_sep,
            "currency_prefix": &currency_prefix,
            "currency_suffix": &currency_suffix,
        },
        "shipping_address": &shipping_address,
        "billing_address": &billing_address,
        "needs_payment": false,
        "needs_shipping": false,
        "payment_requirements": ["products"],
        "has_calculated_shipping": false,
        "shipping_rates": [],
        "items_count": 0,
        "items_weight": 0,
        "cross_sells": [],
        "errors": [],
        "payment_methods": &payment_method_sort_order,
        "extensions": {},
    });

    let checkout_data = json!({
        "order_id": 0,
        "status": "checkout-draft",
        "order_key": "",
        "order_number": "0",
        "customer_note": "",
        "customer_id": current_user_id,
        "billing_address": &billing_address,
        "shipping_address": &shipping_address,
        "payment_method": active_gateways.first().map(|g| g.id.as_str()).unwrap_or(""),
        "payment_result": JsonValue::Null,
        "additional_fields": {},
        "__experimentalCart": empty_cart,
        "extensions": {},
    });

    let wc_blocks_config = json!({
        "pluginUrl": format!("{site_url}/wp-content/plugins/wprs-commerce/"),
        "restApiRoutes": {
            "/wc/store/v1": [
                "/wc/store/v1/batch",
                "/wc/store/v1/cart",
                "/wc/store/v1/cart/add-item",
                "/wc/store/v1/cart/apply-coupon",
                "/wc/store/v1/cart/coupons",
                "/wc/store/v1/cart/coupons/(?P<code>[\\w-]+)",
                "/wc/store/v1/cart/extensions",
                "/wc/store/v1/cart/items",
                "/wc/store/v1/cart/items/(?P<key>[\\w-]{32})",
                "/wc/store/v1/cart/remove-coupon",
                "/wc/store/v1/cart/remove-item",
                "/wc/store/v1/cart/select-shipping-rate",
                "/wc/store/v1/cart/update-item",
                "/wc/store/v1/cart/update-customer",
                "/wc/store/v1/checkout",
                "/wc/store/v1/checkout/(?P<id>[\\d]+)",
                "/wc/store/v1/order/(?P<id>[\\d]+)",
                "/wc/store/v1/products/attributes",
                "/wc/store/v1/products/attributes/(?P<id>[\\d]+)",
                "/wc/store/v1/products/attributes/(?P<attribute_id>[\\d]+)/terms",
                "/wc/store/v1/products/categories",
                "/wc/store/v1/products/categories/(?P<id>[\\d]+)",
                "/wc/store/v1/products/brands",
                "/wc/store/v1/products/brands/(?P<identifier>[\\w-]+)",
                "/wc/store/v1/products/collection-data",
                "/wc/store/v1/products/reviews",
                "/wc/store/v1/products/tags",
                "/wc/store/v1/products",
                "/wc/store/v1/products/(?P<id>[\\d]+)",
                "/wc/store/v1/products/(?P<slug>[\\S]+)",
            ]
        },
        "defaultAvatar": "https://secure.gravatar.com/avatar/?s=96&d=mm&f=y&r=g",
        "wordCountType": "words",
    });

    json!({
        "shippingCostRequiresAddress": false,
        "wcBlocksConfig": wc_blocks_config,
        "addressAutocompleteProviders": [],
        "countryData": country_data,
        "defaultAddressFormat": "{name}\n{company}\n{address_1}\n{address_2}\n{city}\n{state}\n{postcode}\n{country}",
        "checkoutAllowsGuest": settings.guest_checkout,
        "checkoutAllowsSignup": true,
        "checkoutShowLoginReminder": true,
        "displayCartPricesIncludingTax": settings.tax_display_cart == "incl",
        "displayItemizedTaxes": true,
        "forcedBillingAddress": false,
        "generatePassword": true,
        "taxesEnabled": settings.taxes_enabled,
        "couponsEnabled": settings.enable_coupons,
        "shippingEnabled": settings.shipping_enabled,
        "hasDarkEditorStyleSupport": false,
        "isBlockTheme": true,
        "isCheckoutBlock": true,
        "localPickupEnabled": local_pickup_enabled,
        "localPickupText": "Pickup",
        "localPickupCost": "",
        "collectableMethodIds": ["local_pickup", "pickup_location"],
        "shippingMethodsExist": shipping_methods_exist,
        "incompatibleExtensions": [],
        "customerPaymentMethods": [],
        "paymentMethods": &payment_method_sort_order,
        "paymentMethodSortOrder": &payment_method_sort_order,
        "paymentMethodData": payment_method_data,
        "defaultFields": build_default_address_fields_json(),
        "addressFieldsLocations": {
            "address": [
                "country",
                "first_name",
                "last_name",
                "company",
                "address_1",
                "address_2",
                "city",
                "state",
                "postcode",
                "phone"
            ],
            "contact": ["email"],
            "order": [],
        },
        "adminUrl": admin_url,
        "countries": countries,
        "currency": currency,
        "currentSiteId": 1,
        "currentUserId": current_user_id,
        "currentUserIsAdmin": is_admin,
        "currentThemeIsFSETheme": true,
        "dateFormat": date_format,
        "homeUrl": home_url,
        "isMultisite": false,
        "locale": locale,
        "isRemoteLoggingEnabled": false,
        "dashboardUrl": format!("{site_url}/my-account/"),
        "orderStatuses": order_statuses,
        "placeholderImgSrc": placeholder_img,
        "productsSettings": {
            "cartRedirectAfterAdd": false,
        },
        "siteTitle": site_title,
        "storePages": store_pages,
        "wcAssetUrl": wc_asset_url,
        "wcVersion": WC_VERSION,
        "wpLoginUrl": format!("{site_url}/wp-login.php"),
        "wpVersion": WP_VERSION,
        "experimentalWcRestApiV4": false,
        "experimentalCartSaveForLater": false,
        "preloadedApiRequestPaths": ["/wc/store/v1/cart"],
        "checkoutData": checkout_data,
    })
}

/// Generate `(head_html, footer_html)` to boot WooCommerce 11.3.1's real React
/// Admin SPA (`assets/client/admin/app/index.js`) inside the WPRS wp-admin shell.
///
/// The WPRS admin shell already loads WordPress core's `wp-core-commands`
/// dependency closure (`jquery`, `react`, `react-dom`, `react-jsx-runtime`,
/// `moment`, `wp-hooks`, `wp-i18n`, `wp-a11y`, `wp-dom-ready`, `wp-element`,
/// `wp-compose`, `wp-data`, `wp-date`, `wp-components`, `wp-api-fetch`,
/// `wp-core-data`, `wp-notices`, `wp-url`, `wp-primitives`, `wp-keycodes`,
/// `wp-dom`, `wp-deprecated`, `wp-html-entities`, `wp-warning`, `wp-commands`,
/// `wp-core-commands`) before printing `footer_html`. This loader emits the
/// remaining WP packages (`lodash`, `wp-polyfill`, `wp-data-controls`,
/// `wp-media-utils`, `wp-viewport`, `wp-plugins`) and every WooCommerce 11.3.1
/// package in strict topological dependency order matching `app/index.asset.php`.
pub fn admin_spa_head_and_footer<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
) -> (String, String) {
    let site_url = normalized_site_url(cx);
    let rest_nonce = cx.host_create_nonce("wp_rest");
    let wc_settings = build_admin_wc_settings_json(cx, settings);
    let wc_settings_encoded = percent_encode_uri_component(&wc_settings.to_string());

    let mut head = String::with_capacity(2048);
    for (id, href) in ADMIN_SPA_STYLESHEETS {
        push_stylesheet_link(&mut head, id, href, WC_VERSION);
    }

    let mut footer = String::with_capacity(64 * 1024);

    // 1. Remaining WP vendor packages not pulled by wp-core-commands.
    push_script_tag(
        &mut footer,
        "lodash-js",
        "/wp-includes/js/dist/vendor/lodash.min.js",
        "4.18.1",
    );
    push_inline_script(
        &mut footer,
        "lodash-js-after",
        "if (typeof _ !== 'undefined' && typeof _.noConflict === 'function') { window.lodash = _.noConflict(); }",
    );
    push_script_tag(
        &mut footer,
        "wp-polyfill-js",
        "/wp-includes/js/dist/vendor/wp-polyfill.min.js",
        "3.15.0",
    );

    // 2. Idempotent wp.apiFetch rootURL + nonce + preloading middleware setup.
    let rest_root_js = json_for_script(&JsonValue::String(format!("{site_url}/wp-json/")));
    let rest_nonce_js = json_for_script(&JsonValue::String(rest_nonce));
    let nonce_endpoint_js = json_for_script(&JsonValue::String(format!(
        "{site_url}/wp-admin/admin-ajax.php?action=rest-nonce"
    )));
    let preloaded_responses = json_for_script(&build_admin_preload_responses_json());
    let api_fetch_bootstrap = format!(
        "(function(){{\n\
        if (window.wp && window.wp.hooks && window.wp.hooks.addFilter) {{\n\
            var rw = function(t){{ return typeof t === 'string' ? t.replace(/\\bWooCommerce\\b/g, 'Commerce') : t; }};\n\
            window.wp.hooks.addFilter('i18n.gettext', 'wprs/commerce-brand', rw);\n\
            window.wp.hooks.addFilter('i18n.gettext_with_context', 'wprs/commerce-brand', rw);\n\
            window.wp.hooks.addFilter('i18n.ngettext', 'wprs/commerce-brand', rw);\n\
        }}\n\
        if (!window.wp || !window.wp.apiFetch) {{ return; }}\n\
        if (!window.wp.apiFetch.__wprsBrandGuard) {{\n\
            window.wp.apiFetch.__wprsBrandGuard = true;\n\
            window.wp.apiFetch.use(function(options, next){{\n\
                var p = (options && (options.path || options.url)) || '';\n\
                if (typeof p === 'string' && p.indexOf('/jetpack/') !== -1) {{\n\
                    return Promise.resolve({{ isActive: false, isRegistered: false, isUserConnected: false, hasConnectedOwner: false, isPublic: true, offlineMode: {{ isActive: false }} }});\n\
                }}\n\
                return next(options);\n\
            }});\n\
        }}\n\
        if (!window.wp.apiFetch.nonceMiddleware) {{\n\
            window.wp.apiFetch.use(window.wp.apiFetch.createRootURLMiddleware({rest_root_js}));\n\
            window.wp.apiFetch.nonceMiddleware = window.wp.apiFetch.createNonceMiddleware({rest_nonce_js});\n\
            window.wp.apiFetch.use(window.wp.apiFetch.nonceMiddleware);\n\
            if (window.wp.apiFetch.mediaUploadMiddleware) {{\n\
                window.wp.apiFetch.use(window.wp.apiFetch.mediaUploadMiddleware);\n\
            }}\n\
            window.wp.apiFetch.nonceEndpoint = {nonce_endpoint_js};\n\
        }}\n\
        if (typeof window.wp.apiFetch.createPreloadingMiddleware === 'function') {{\n\
            window.wp.apiFetch.use(window.wp.apiFetch.createPreloadingMiddleware({preloaded_responses}));\n\
        }}\n\
        }})();"
    );
    push_inline_script(
        &mut footer,
        "wprs-wc-api-fetch-bootstrap",
        &api_fetch_bootstrap,
    );

    // 3. window.wcSettings bootstrap before wc-settings.js executes.
    let wc_settings_script = format!(
        "var wcSettings = JSON.parse( decodeURIComponent( '{wc_settings_encoded}' ) );\nwindow.wcSettings = wcSettings;"
    );
    push_inline_script(&mut footer, "wc-settings-js-before", &wc_settings_script);

    // 4. WooCommerce packages + remaining WP packages in strict topological order
    //    matching assets/client/admin/app/index.asset.php.
    let ordered_scripts: &[(&str, &str, &str)] = &[
        (
            "wc-types-js",
            "/wp-content/plugins/wprs-commerce/assets/client/blocks/wc-types.js",
            WC_VERSION,
        ),
        (
            "wc-settings-js",
            "/wp-content/plugins/wprs-commerce/assets/client/blocks/wc-settings.js",
            WC_VERSION,
        ),
        (
            "wc-number-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/number/index.js",
            WC_VERSION,
        ),
        (
            "wc-currency-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/currency/index.js",
            WC_VERSION,
        ),
        (
            "wc-date-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/date/index.js",
            WC_VERSION,
        ),
        (
            "wc-navigation-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/navigation/index.js",
            WC_VERSION,
        ),
        (
            "wc-sanitize-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/sanitize/index.js",
            WC_VERSION,
        ),
        (
            "wc-tracks-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/tracks/index.js",
            WC_VERSION,
        ),
        (
            "wp-data-controls-js",
            "/wp-includes/js/dist/data-controls.min.js",
            WP_VERSION,
        ),
        (
            "wc-store-data-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/data/index.js",
            WC_VERSION,
        ),
        (
            "wp-media-utils-js",
            "/wp-includes/js/dist/media-utils.min.js",
            WP_VERSION,
        ),
        (
            "wp-viewport-js",
            "/wp-includes/js/dist/viewport.min.js",
            WP_VERSION,
        ),
        (
            "wc-components-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/components/index.js",
            WC_VERSION,
        ),
        (
            "wc-admin-layout-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/admin-layout/index.js",
            WC_VERSION,
        ),
        (
            "wc-csv-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/csv-export/index.js",
            WC_VERSION,
        ),
        (
            "wc-experimental-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/experimental/index.js",
            WC_VERSION,
        ),
        (
            "wc-customer-effort-score-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/customer-effort-score/index.js",
            WC_VERSION,
        ),
        (
            "wc-explat-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/explat/index.js",
            WC_VERSION,
        ),
        (
            "wc-notices-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/notices/index.js",
            WC_VERSION,
        ),
        (
            "wc-remote-logging-js",
            "/wp-content/plugins/wprs-commerce/assets/client/admin/remote-logging/index.js",
            WC_VERSION,
        ),
        (
            "wp-plugins-js",
            "/wp-includes/js/dist/plugins.min.js",
            WP_VERSION,
        ),
    ];

    for (id, src, ver) in ordered_scripts {
        push_script_tag(&mut footer, id, src, ver);
    }

    // 5. Globals expected by assets/client/admin/app/index.js.
    let wc_admin_assets = json_for_script(&json!({
        "path": format!("{site_url}{PLUGIN_ASSETS_PATH}client/admin/"),
        "version": WC_VERSION,
    }));
    push_inline_script(
        &mut footer,
        "wc-admin-app-js-extra",
        &format!("var wcAdminAssets = {wc_admin_assets};"),
    );

    let wc_admin_features = json_for_script(&build_wc_admin_features_flags_json());
    push_inline_script(
        &mut footer,
        "wc-admin-app-js-before",
        &format!(
            "window.wcMarketplace = {{\"promotions\":[]}};\nwindow.wcAdminFeatures = {wc_admin_features};"
        ),
    );

    // 6. Boot WooCommerce 11.3.1 Admin React SPA + command palette integrations.
    push_script_tag(
        &mut footer,
        "wc-admin-app-js",
        "/wp-content/plugins/wprs-commerce/assets/client/admin/app/index.js",
        WC_VERSION,
    );
    push_script_tag(
        &mut footer,
        "wc-wcsettings-deprecation-js",
        "/wp-content/plugins/wprs-commerce/assets/client/admin/wp-admin-scripts/wcsettings-deprecation.js",
        WC_VERSION,
    );

    let analytics_commands = json_for_script(&json!({
        "reports": [
            { "title": "Analytics", "path": "/analytics/overview" },
            { "title": "Overview", "path": "/analytics/overview" },
            { "title": "Products", "path": "/analytics/products" },
            { "title": "Revenue", "path": "/analytics/revenue" },
            { "title": "Orders", "path": "/analytics/orders" },
            { "title": "Variations", "path": "/analytics/variations" },
            { "title": "Categories", "path": "/analytics/categories" },
            { "title": "Coupons", "path": "/analytics/coupons" },
            { "title": "Taxes", "path": "/analytics/taxes" },
            { "title": "Downloads", "path": "/analytics/downloads" },
            { "title": "Stock", "path": "/analytics/stock" },
            { "title": "Customers", "path": "/customers" },
            { "title": "Settings", "path": "/analytics/settings" },
        ]
    }));
    push_inline_script(
        &mut footer,
        "wc-admin-command-palette-analytics-js-extra",
        &format!("var wcCommandPaletteAnalytics = {analytics_commands};"),
    );
    push_script_tag(
        &mut footer,
        "wc-admin-command-palette-js",
        "/wp-content/plugins/wprs-commerce/assets/client/admin/wp-admin-scripts/command-palette.js",
        WC_VERSION,
    );
    push_script_tag(
        &mut footer,
        "wc-admin-command-palette-analytics-js",
        "/wp-content/plugins/wprs-commerce/assets/client/admin/wp-admin-scripts/command-palette-analytics.js",
        WC_VERSION,
    );
    push_script_tag(
        &mut footer,
        "wc-entities-js",
        "/wp-content/plugins/wprs-commerce/assets/client/blocks/wc-entities.js",
        WC_VERSION,
    );

    (head, footer)
}

/// Generate `(head_html, footer_html)` for classic WooCommerce 11.3.1 wp-admin
/// screens (Orders, Order Edit, Products, Product Edit, Coupons, Settings,
/// Status, Taxonomies).
pub fn classic_admin_head_and_footer<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    screen_kind: ClassicScreenKind,
) -> (String, String) {
    let site_url = normalized_site_url(cx);
    let plugin_url = format!("{site_url}/wp-content/plugins/wprs-commerce");
    let ajax_url = "/wp-admin/admin-ajax.php";

    let mut head = String::with_capacity(4096);
    for (id, href) in CLASSIC_ADMIN_STYLESHEETS {
        push_stylesheet_link(&mut head, id, href, WC_VERSION);
    }
    let _ = writeln!(
        head,
        "<style id=\"wprs-wc-11-classic-polish\">{WC_11_CLASSIC_POLISH_CSS}</style>"
    );

    let mut footer = String::with_capacity(16 * 1024);

    // Core libraries required by WooCommerce classic admin scripts.
    push_script_tag(
        &mut footer,
        "underscore-js",
        "/wp-includes/js/underscore.min.js",
        "1.13.8",
    );
    push_script_tag(
        &mut footer,
        "backbone-js",
        "/wp-includes/js/backbone.min.js",
        "1.6.1",
    );
    push_inline_script(
        &mut footer,
        "wp-util-js-extra",
        &format!(
            "var _wpUtilSettings = {};",
            json_for_script(&json!({ "ajax": { "url": ajax_url } }))
        ),
    );
    push_script_tag(
        &mut footer,
        "wp-util-js",
        "/wp-includes/js/wp-util.min.js",
        WP_VERSION,
    );
    push_script_tag(
        &mut footer,
        "jquery-ui-core-js",
        "/wp-includes/js/jquery/ui/core.min.js",
        "1.13.3",
    );
    push_script_tag(
        &mut footer,
        "jquery-ui-mouse-js",
        "/wp-includes/js/jquery/ui/mouse.min.js",
        "1.13.3",
    );
    push_script_tag(
        &mut footer,
        "jquery-ui-sortable-js",
        "/wp-includes/js/jquery/ui/sortable.min.js",
        "1.13.3",
    );
    push_script_tag(
        &mut footer,
        "jquery-ui-datepicker-js",
        "/wp-includes/js/jquery/ui/datepicker.min.js",
        "1.13.3",
    );

    // Shared WooCommerce classic admin dependencies.
    push_script_tag(
        &mut footer,
        "jquery-blockui-js",
        "/wp-content/plugins/wprs-commerce/assets/js/jquery-blockui/jquery.blockUI.min.js",
        "2.70",
    );
    push_script_tag(
        &mut footer,
        "wc-dompurify-js",
        "/wp-content/plugins/wprs-commerce/assets/js/dompurify/purify.min.js",
        WC_VERSION,
    );
    push_script_tag(
        &mut footer,
        "jquery-tiptip-js",
        "/wp-content/plugins/wprs-commerce/assets/js/jquery-tiptip/jquery.tipTip.min.js",
        WC_VERSION,
    );

    push_inline_script(
        &mut footer,
        "wprs-wp-lists-shim",
        "if (window.jQuery && !window.jQuery.fn.wpList) { window.jQuery.fn.wpList = function() { return this; }; }",
    );

    let woocommerce_admin_params =
        build_woocommerce_admin_params(cx, settings, &site_url, ajax_url);
    push_inline_script(
        &mut footer,
        "woocommerce_admin-js-extra",
        &format!(
            "var woocommerce_admin = {};",
            json_for_script(&woocommerce_admin_params)
        ),
    );
    push_script_tag(
        &mut footer,
        "woocommerce_admin-js",
        "/wp-content/plugins/wprs-commerce/assets/js/admin/woocommerce_admin.min.js",
        WC_VERSION,
    );

    push_script_tag(
        &mut footer,
        "selectWoo-js",
        "/wp-content/plugins/wprs-commerce/assets/js/selectWoo/selectWoo.full.min.js",
        "1.0.6",
    );
    let enhanced_select_params = build_wc_enhanced_select_params(cx, &site_url, ajax_url);
    push_inline_script(
        &mut footer,
        "wc-enhanced-select-js-extra",
        &format!(
            "var wc_enhanced_select_params = {};",
            json_for_script(&enhanced_select_params)
        ),
    );
    push_script_tag(
        &mut footer,
        "wc-enhanced-select-js",
        "/wp-content/plugins/wprs-commerce/assets/js/admin/wc-enhanced-select.min.js",
        WC_VERSION,
    );

    // Screen-specific WooCommerce classic admin scripts and inline params.
    match screen_kind {
        ClassicScreenKind::OrdersList => {
            push_script_tag(
                &mut footer,
                "wc-backbone-modal-js",
                "/wp-content/plugins/wprs-commerce/assets/js/admin/backbone-modal.min.js",
                WC_VERSION,
            );
            let orders_params = json!({
                "ajax_url": ajax_url,
                "preview_nonce": cx.host_create_nonce("woocommerce-preview-order"),
            });
            push_inline_script(
                &mut footer,
                "wc-orders-js-extra",
                &format!(
                    "var wc_orders_params = {};",
                    json_for_script(&orders_params)
                ),
            );
            push_script_tag(
                &mut footer,
                "wc-orders-js",
                "/wp-content/plugins/wprs-commerce/assets/js/admin/wc-orders.min.js",
                WC_VERSION,
            );
        }
        ClassicScreenKind::OrderEdit => {
            push_meta_box_base_scripts(&mut footer, cx, settings, &plugin_url, ajax_url);
            push_script_tag(
                &mut footer,
                "wc-backbone-modal-js",
                "/wp-content/plugins/wprs-commerce/assets/js/admin/backbone-modal.min.js",
                WC_VERSION,
            );
            push_script_tag(
                &mut footer,
                "wc-clipboard-js",
                "/wp-content/plugins/wprs-commerce/assets/js/admin/wc-clipboard.min.js",
                WC_VERSION,
            );
            let order_meta_box_params = build_order_meta_box_params(settings);
            push_inline_script(
                &mut footer,
                "wc-admin-order-meta-boxes-js-extra",
                &format!(
                    "var woocommerce_admin_meta_boxes_order = {};",
                    json_for_script(&order_meta_box_params)
                ),
            );
            push_script_tag(
                &mut footer,
                "wc-admin-order-meta-boxes-js",
                "/wp-content/plugins/wprs-commerce/assets/js/admin/meta-boxes-order.min.js",
                WC_VERSION,
            );
        }
        ClassicScreenKind::ProductsList => {
            push_script_tag(
                &mut footer,
                "woocommerce_quick-edit-js",
                "/wp-content/plugins/wprs-commerce/assets/js/admin/quick-edit.min.js",
                WC_VERSION,
            );
        }
        ClassicScreenKind::ProductEdit => {
            push_inline_script(
                &mut footer,
                "wprs-wp-media-compat",
                "window.wp = window.wp || {};\n\
                 if (!window.wp.media) {\n\
                   window.wp.media = function () {\n\
                     return {\n\
                       on: function () {},\n\
                       open: function () {},\n\
                       state: function () {\n\
                         return {\n\
                           get: function () {\n\
                             return {\n\
                               map: function () { return []; },\n\
                               first: function () { return { toJSON: function () { return {}; } }; }\n\
                             };\n\
                           }\n\
                         };\n\
                       }\n\
                     };\n\
                   };\n\
                 }\n\
                 window.wp.media.model = window.wp.media.model || { settings: { post: { id: 0 } } };",
            );
            push_inline_script(
                &mut footer,
                "wc-admin-product-editor-js-extra",
                "var woocommerce_admin_product_editor = {\"i18n_description\":\"Product description\"};",
            );
            push_script_tag(
                &mut footer,
                "wc-admin-product-editor-js",
                "/wp-content/plugins/wprs-commerce/assets/js/admin/product-editor.min.js",
                WC_VERSION,
            );
            push_meta_box_base_scripts(&mut footer, cx, settings, &plugin_url, ajax_url);
            push_script_tag(
                &mut footer,
                "wc-admin-product-meta-boxes-js",
                "/wp-content/plugins/wprs-commerce/assets/js/admin/meta-boxes-product.min.js",
                WC_VERSION,
            );
            let variation_params =
                build_product_variation_meta_box_params(cx, &site_url, &plugin_url, ajax_url);
            push_inline_script(
                &mut footer,
                "wc-admin-variation-meta-boxes-js-extra",
                &format!(
                    "var woocommerce_admin_meta_boxes_variations = {};",
                    json_for_script(&variation_params)
                ),
            );
            push_script_tag(
                &mut footer,
                "wc-admin-variation-meta-boxes-js",
                "/wp-content/plugins/wprs-commerce/assets/js/admin/meta-boxes-product-variation.min.js",
                WC_VERSION,
            );
        }
        ClassicScreenKind::Coupons => {
            push_meta_box_base_scripts(&mut footer, cx, settings, &plugin_url, ajax_url);
            push_inline_script(
                &mut footer,
                "wc-admin-coupon-meta-boxes-js-extra",
                "var woocommerce_admin_meta_boxes_coupon = {\"generate_button_text\":\"Generate coupon code\",\"characters\":\"ABCDEFGHJKMNPQRSTUVWXYZ23456789\",\"char_length\":\"8\",\"prefix\":\"\",\"suffix\":\"\"};",
            );
            push_script_tag(
                &mut footer,
                "wc-admin-coupon-meta-boxes-js",
                "/wp-content/plugins/wprs-commerce/assets/js/admin/meta-boxes-coupon.min.js",
                WC_VERSION,
            );
        }
        ClassicScreenKind::Settings => {
            push_stylesheet_link(
                &mut head,
                "wp-color-picker-css",
                "/wp-admin/css/color-picker.min.css",
                WP_VERSION,
            );
            push_script_tag(
                &mut footer,
                "iris-js",
                "/wp-admin/js/iris.min.js",
                WP_VERSION,
            );
            push_script_tag(
                &mut footer,
                "wp-color-picker-js",
                "/wp-admin/js/color-picker.min.js",
                WP_VERSION,
            );
            let settings_params = json!({
                "i18n_nav_warning": "The changes you made will be lost if you navigate away from this page.",
                "i18n_moved_up": "Item moved up",
                "i18n_moved_down": "Item moved down",
                "i18n_no_specific_countries_selected": "Selecting no country / region to sell to prevents from completing the checkout. Continue anyway?",
            });
            push_inline_script(
                &mut footer,
                "woocommerce_settings-js-extra",
                &format!(
                    "var woocommerce_settings_params = {};",
                    json_for_script(&settings_params)
                ),
            );
            push_script_tag(
                &mut footer,
                "woocommerce_settings-js",
                "/wp-content/plugins/wprs-commerce/assets/js/admin/settings.min.js",
                WC_VERSION,
            );
        }
        ClassicScreenKind::Status | ClassicScreenKind::Taxonomy => {}
    }

    // `WC_Admin::admin_footer_text()` / `update_footer()` on WooCommerce screens.
    push_inline_script(&mut footer, "wprs-wc-admin-footer", WC_ADMIN_FOOTER_JS);

    (head, footer)
}

/// Replaces the core admin footer with WooCommerce 11.3.1's rating prompt and version.
const WC_ADMIN_FOOTER_JS: &str = "(function(){function apply(){var l=document.getElementById('footer-left');if(l){l.innerHTML='<span id=\"footer-thankyou\">Powered by <strong>Commerce</strong>.</span>';}var r=document.getElementById('footer-upgrade');if(r){r.textContent='Version 11.3.1';}}if(document.readyState==='loading'){document.addEventListener('DOMContentLoaded',apply);}else{apply();}})();";

/// Standard WordPress / WooCommerce 11.3.1 `<body>` classes for classic admin screens.
pub fn classic_admin_body_classes(screen_kind: ClassicScreenKind) -> Vec<String> {
    let mut classes = vec![
        "woocommerce-page".to_owned(),
        "woocommerce-admin-page".to_owned(),
        "woocommerce-embed-page".to_owned(),
        "wc-wp-version-gte-53".to_owned(),
        "wc-wp-version-gte-55".to_owned(),
        "wc-wp-version-gte-70".to_owned(),
    ];
    match screen_kind {
        ClassicScreenKind::OrdersList | ClassicScreenKind::OrderEdit => {
            classes.push("woocommerce_page_wc-orders".to_owned());
            classes.push("post-type-shop_order".to_owned());
        }
        ClassicScreenKind::ProductsList | ClassicScreenKind::ProductEdit => {
            classes.push("post-type-product".to_owned());
        }
        ClassicScreenKind::Coupons => {
            classes.push("post-type-shop_coupon".to_owned());
        }
        ClassicScreenKind::Settings => {
            classes.push("woocommerce_page_wc-settings".to_owned());
        }
        ClassicScreenKind::Status => {
            classes.push("woocommerce_page_wc-status".to_owned());
        }
        ClassicScreenKind::Taxonomy => {
            classes.push("post-type-product".to_owned());
            classes.push("taxonomy-product_cat".to_owned());
        }
    }
    classes
}

/// Render WooCommerce 11.3.1's embedded `#woocommerce-embedded-root` header for classic admin
/// screens: the 32px chrome-only bar (Finish setup / Screen options / Help) on list and edit
/// screens, or the 60px heading header on Settings, Status, Attributes, Reviews and Import.
pub fn wc_11_chrome_bar(page_title: &str) -> String {
    const FINISH_SETUP_SVG: &str = r#"<svg viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" width="18" height="18" aria-hidden="true" focusable="false"><path d="M3 6h11v1.5H3V6Zm3.5 5.5h11V13h-11v-1.5ZM21 17H10v1.5h11V17Z"></path></svg>"#;
    const FEEDBACK_SVG: &str = r#"<svg viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" width="18" height="18" aria-hidden="true" focusable="false"><path d="M18 4H6c-1.1 0-2 .9-2 2v12.9c0 .6.5 1.1 1.1 1.1.3 0 .5-.1.8-.3L8.5 17H18c1.1 0 2-.9 2-2V6c0-1.1-.9-2-2-2zm.5 11c0 .3-.2.5-.5.5H7.9l-2.4 2.4V6c0-.3.2-.5.5-.5h12c.3 0 .5.2.5.5v9z"></path></svg>"#;
    const SCREEN_OPTIONS_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" focusable="false"><path fill-rule="evenodd" d="M10.289 4.836A1 1 0 0111.275 4h1.306a1 1 0 01.987.836l.244 1.466c.787.26 1.503.679 2.108 1.218l1.393-.522a1 1 0 011.216.437l.653 1.13a1 1 0 01-.23 1.273l-1.148.944a6.025 6.025 0 010 2.435l1.149.946a1 1 0 01.23 1.272l-.653 1.13a1 1 0 01-1.216.437l-1.394-.522c-.605.54-1.32.958-2.108 1.218l-.244 1.466a1 1 0 01-.987.836h-1.306a1 1 0 01-.986-.836l-.244-1.466a5.995 5.995 0 01-2.108-1.218l-1.394.522a1 1 0 01-1.217-.436l-.653-1.131a1 1 0 01.23-1.272l1.149-.946a6.026 6.026 0 010-2.435l-1.148-.944a1 1 0 01-.23-1.272l.653-1.131a1 1 0 011.217-.437l1.393.522a5.994 5.994 0 012.108-1.218l.244-1.466zM14.929 12a3 3 0 11-6 0 3 3 0 016 0z" clip-rule="evenodd"></path></svg>"#;
    const HELP_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18" height="18" aria-hidden="true" focusable="false"><path d="M12 4a8 8 0 1 1 .001 16.001A8 8 0 0 1 12 4Zm0 1.5a6.5 6.5 0 1 0-.001 13.001A6.5 6.5 0 0 0 12 5.5Zm.75 11h-1.5V15h1.5v1.5Zm-.445-9.234a3 3 0 0 1 .445 5.89V14h-1.5v-1.25c0-.57.452-.958.917-1.01A1.5 1.5 0 0 0 12 8.75a1.5 1.5 0 0 0-1.5 1.5H9a3 3 0 0 1 3.305-2.984Z"></path></svg>"#;

    // Which WooCommerce 11.3.1 header variant the PHP screen renders (`PageController`):
    // full-height heading headers for Settings / Status / Attributes / Reviews / Import,
    // and the 32px chrome-only bar (no heading) for list and edit screens.
    let (heading, finish_setup, screen_options, help, feedback) = match page_title {
        "Settings" => (Some("Settings"), false, false, false, false),
        "Status" => (Some("Status"), true, false, true, false),
        "Attributes" => (Some("Attributes"), true, false, true, false),
        "Reviews" => (Some("Product Reviews"), true, true, true, false),
        "Import Products" => (Some("Import Products"), true, false, true, false),
        "Add new product" | "Edit product" => (None, true, true, true, true),
        _ => (None, true, true, true, false),
    };

    let mut tabs = String::new();
    if feedback {
        tabs.push_str(&format!(
            "<button type=\"button\" aria-selected=\"false\" role=\"tab\" aria-controls=\"activity-panel-feedback\" id=\"activity-panel-tab-feedback\" class=\"components-button woocommerce-layout__activity-panel-tab\" aria-label=\"Feedback\">{FEEDBACK_SVG}</button>"
        ));
    }
    if finish_setup {
        tabs.push_str(&format!(
            "<button type=\"button\" aria-selected=\"false\" role=\"tab\" aria-controls=\"activity-panel-setup\" id=\"activity-panel-tab-setup\" class=\"components-button woocommerce-layout__activity-panel-tab\" aria-label=\"Finish setup\" onclick=\"window.location.href='/wp-admin/admin.php?page=wc-admin'\">{FINISH_SETUP_SVG}</button>"
        ));
    }
    let activity_panel = if tabs.is_empty() {
        String::new()
    } else {
        format!(
            "<div><h2 id=\"activity-panel-header_9\" class=\"screen-reader-text\">Store Activity</h2><aside id=\"woocommerce-activity-panel\" class=\"woocommerce-layout__activity-panel\" aria-labelledby=\"activity-panel-header_9\"><div role=\"tablist\" aria-orientation=\"horizontal\" class=\"woocommerce-layout__activity-panel-tabs\">{tabs}</div><div class=\"woocommerce-layout__activity-panel-wrapper\"></div></aside></div>"
        )
    };
    let mut meta = String::new();
    if screen_options {
        meta.push_str(&format!(
            "<button type=\"button\" aria-expanded=\"false\" class=\"components-button woocommerce-layout__header-meta-icon\" aria-label=\"Screen options\" onclick=\"var l=document.getElementById('show-settings-link');if(l){{l.click();}}\">{SCREEN_OPTIONS_SVG}</button>"
        ));
    }
    if help {
        meta.push_str(&format!(
            "<button type=\"button\" aria-expanded=\"false\" class=\"components-button woocommerce-layout__header-meta-icon\" aria-label=\"Help\" onclick=\"var l=document.getElementById('contextual-help-link');if(l){{l.click();}}else{{window.location.href='/wp-admin/admin.php?page=wc-status';}}\">{HELP_SVG}</button>"
        ));
    }
    let (header_cls, lead) = match heading {
        Some(h) => (
            "woocommerce-layout__header",
            format!(
                "<h1 class=\"components-truncate components-text woocommerce-layout__header-heading woocommerce-layout__header-left-align\">{}</h1>",
                escape_html(h)
            ),
        ),
        None => (
            "woocommerce-layout__header is-chrome-only",
            "<div class=\"woocommerce-layout__header-spacer\" aria-hidden=\"true\"></div>"
                .to_owned(),
        ),
    };
    format!(
        "<div id=\"woocommerce-embedded-root\"><div class=\"woocommerce-layout\"><div class=\"{header_cls}\"><div class=\"woocommerce-layout__header-wrapper\">{lead}{activity_panel}{meta}</div></div></div></div>\
         <div class=\"woocommerce-layout__jitm\" id=\"jp-admin-notices\"></div>\
         <div class=\"woocommerce-layout__notice-list-hide\" id=\"wp__notice-list\"></div>\
         <div class=\"woocommerce-layout\"><div class=\"woocommerce-layout__primary\" id=\"woocommerce-layout__primary\"><div id=\"woocommerce-layout__notice-list\" class=\"woocommerce-layout__notice-list\"></div></div></div>"
    )
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn normalized_site_url<C: PluginHost>(cx: &mut C) -> String {
    cx.host_site_url().trim_end_matches('/').to_owned()
}

fn resolve_site_title<C: PluginHost>(cx: &mut C, settings: &CommerceSettings) -> String {
    if !settings.store_name.trim().is_empty() {
        settings.store_name.clone()
    } else {
        cx.host_blogname()
    }
}

fn resolve_date_format<C: PluginHost>(cx: &mut C) -> String {
    wprs_sdk::options::get_option_as::<_, String>(cx, "date_format")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "F j, Y".to_owned())
}

fn build_currency_json(settings: &CommerceSettings) -> JsonValue {
    let info = currency_info(&settings.currency);
    let price_format = match settings.currency_position {
        CurrencyPosition::Left => "%1$s%2$s",
        CurrencyPosition::Right => "%2$s%1$s",
        CurrencyPosition::LeftSpace => "%1$s&nbsp;%2$s",
        CurrencyPosition::RightSpace => "%2$s&nbsp;%1$s",
    };
    json!({
        "code": &settings.currency,
        "precision": info.minor_units,
        "symbol": info.symbol,
        "symbolPosition": settings.currency_position.as_str(),
        "decimalSeparator": &settings.decimal_sep,
        "thousandSeparator": &settings.thousand_sep,
        "priceFormat": price_format,
    })
}

fn currency_prefix_suffix(settings: &CommerceSettings, symbol: &str) -> (String, String) {
    match settings.currency_position {
        CurrencyPosition::Left => (symbol.to_owned(), String::new()),
        CurrencyPosition::LeftSpace => (format!("{symbol} "), String::new()),
        CurrencyPosition::Right => (String::new(), symbol.to_owned()),
        CurrencyPosition::RightSpace => (String::new(), format!(" {symbol}")),
    }
}

fn accounting_currency_format(pos: CurrencyPosition) -> &'static str {
    match pos {
        CurrencyPosition::Left => "%s%v",
        CurrencyPosition::Right => "%v%s",
        CurrencyPosition::LeftSpace => "%s %v",
        CurrencyPosition::RightSpace => "%v %s",
    }
}

fn build_locale_json() -> JsonValue {
    json!({
        "siteLocale": "en_US",
        "userLocale": "en_US",
        "weekdaysShort": ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
    })
}

fn build_order_statuses_json() -> JsonValue {
    json!({
        "pending": "Pending payment",
        "processing": "Processing",
        "on-hold": "On hold",
        "completed": "Completed",
        "cancelled": "Cancelled",
        "refunded": "Refunded",
        "failed": "Failed",
        "checkout-draft": "Draft",
    })
}

fn build_countries_map() -> Map<String, JsonValue> {
    let mut map = Map::new();
    for country in list_countries() {
        map.insert(
            country.code.to_owned(),
            JsonValue::String(country.name.to_owned()),
        );
    }
    map
}

fn build_country_states_map() -> Map<String, JsonValue> {
    let mut map = Map::new();
    for country in list_countries() {
        let states = states_for_country(country.code);
        if states.is_empty() {
            continue;
        }
        let mut state_map = Map::new();
        for st in states {
            state_map.insert(st.code.to_owned(), JsonValue::String(st.name.to_owned()));
        }
        map.insert(country.code.to_owned(), JsonValue::Object(state_map));
    }
    map
}

fn build_storefront_country_data_map() -> Map<String, JsonValue> {
    let mut map = Map::new();
    for country in list_countries() {
        let states = states_for_country(country.code);
        let states_json = if states.is_empty() {
            JsonValue::Array(Vec::new())
        } else {
            let mut sm = Map::new();
            for st in states {
                sm.insert(st.code.to_owned(), JsonValue::String(st.name.to_owned()));
            }
            JsonValue::Object(sm)
        };
        let state_required = !states.is_empty();
        map.insert(
            country.code.to_owned(),
            json!({
                "allowBilling": true,
                "allowShipping": true,
                "states": states_json,
                "locale": {
                    "postcode": {
                        "label": country.postcode_label,
                    },
                    "state": {
                        "required": state_required,
                    },
                },
            }),
        );
    }
    map
}

fn build_store_pages_json(site_url: &str) -> JsonValue {
    json!({
        "myaccount": {
            "id": 8,
            "title": "My account",
            "permalink": format!("{site_url}/my-account/"),
        },
        "shop": {
            "id": 5,
            "title": "Shop",
            "permalink": format!("{site_url}/shop/"),
        },
        "cart": {
            "id": 6,
            "title": "Cart",
            "permalink": format!("{site_url}/cart/"),
        },
        "checkout": {
            "id": 7,
            "title": "Checkout",
            "permalink": format!("{site_url}/checkout/"),
        },
        "privacy": {
            "id": 0,
            "title": "",
            "permalink": false,
        },
        "terms": {
            "id": 0,
            "title": "",
            "permalink": false,
        },
    })
}

fn build_current_user_data_json<C: PluginHost>(
    cx: &mut C,
    site_url: &str,
    user_id: u64,
    is_admin: bool,
) -> JsonValue {
    let info = cx.host_user_info(user_id);
    let username = info
        .as_ref()
        .map(|u| u.login.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "admin".to_owned());
    let display_name = info
        .as_ref()
        .map(|u| u.display_name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| username.clone());
    let email = info
        .as_ref()
        .map(|u| u.email.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| cx.host_admin_email());

    let capabilities = if is_admin {
        json!({
            "manage_options": true,
            "manage_woocommerce": true,
            "view_woocommerce_reports": true,
            "edit_products": true,
            "edit_others_products": true,
            "publish_products": true,
            "delete_products": true,
            "edit_shop_orders": true,
            "edit_others_shop_orders": true,
            "publish_shop_orders": true,
            "delete_shop_orders": true,
            "edit_shop_coupons": true,
            "edit_others_shop_coupons": true,
            "publish_shop_coupons": true,
            "delete_shop_coupons": true,
            "edit_posts": true,
            "edit_pages": true,
            "upload_files": true,
            "list_users": true,
            "edit_users": true,
            "read": true,
            "administrator": true,
        })
    } else {
        json!({ "read": true })
    };

    let roles = if is_admin {
        json!(["administrator"])
    } else {
        json!(["customer"])
    };

    json!({
        "id": user_id,
        "username": &username,
        "name": &display_name,
        "first_name": "",
        "last_name": "",
        "email": &email,
        "url": site_url,
        "description": "",
        "link": format!("{site_url}/author/{username}/"),
        "locale": "en_US",
        "nickname": &display_name,
        "slug": &username,
        "roles": roles,
        "registered_date": "2026-01-01T00:00:00+00:00",
        "capabilities": capabilities,
        "meta": {
            "persisted_preferences": [],
            "woocommerce_launch_your_store_tour_hidden": "yes",
            "woocommerce_coming_soon_banner_dismissed": "yes",
        },
        "is_super_admin": is_admin,
        "woocommerce_meta": {
            "variable_product_tour_shown": "\"yes\"",
            "activity_panel_inbox_last_read": "",
            "activity_panel_reviews_last_read": "",
            "categories_report_columns": "",
            "coupons_report_columns": "",
            "customers_report_columns": "",
            "orders_report_columns": "",
            "products_report_columns": "",
            "revenue_report_columns": "",
            "taxes_report_columns": "",
            "variations_report_columns": "",
            "dashboard_sections": "",
            "dashboard_chart_type": "",
            "dashboard_chart_interval": "",
            "dashboard_leaderboard_rows": "",
            "order_attribution_install_banner_dismissed": "\"yes\"",
            "homepage_layout": "\"two_columns\"",
            "homepage_stats": "{\"installJetpackDismissed\":true}",
            "task_list_tracked_started_tasks": "",
            "android_app_banner_dismissed": "\"yes\"",
            "launch_your_store_tour_hidden": "\"yes\"",
            "coming_soon_banner_dismissed": "\"yes\"",
        },
    })
}

fn build_data_endpoints_json(rest_base: &str) -> JsonValue {
    json!({
        "performanceIndicators": [
            {
                "stat": "revenue/total_sales",
                "chart": "total_sales",
                "label": "Total sales",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/revenue/stats") }],
                    "report": [{ "href": "/analytics/revenue" }],
                },
            },
            {
                "stat": "revenue/net_revenue",
                "chart": "net_revenue",
                "label": "Net sales",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/revenue/stats") }],
                    "report": [{ "href": "/analytics/revenue" }],
                },
            },
            {
                "stat": "orders/orders_count",
                "chart": "orders_count",
                "label": "Orders",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/orders/stats") }],
                    "report": [{ "href": "/analytics/orders" }],
                },
            },
            {
                "stat": "orders/avg_order_value",
                "chart": "avg_order_value",
                "label": "Average order value",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/orders/stats") }],
                    "report": [{ "href": "/analytics/orders" }],
                },
            },
            {
                "stat": "products/items_sold",
                "chart": "items_sold",
                "label": "Products sold",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/products/stats") }],
                    "report": [{ "href": "/analytics/products" }],
                },
            },
            {
                "stat": "revenue/refunds",
                "chart": "refunds",
                "label": "Returns",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/revenue/stats") }],
                    "report": [{ "href": "/analytics/revenue" }],
                },
            },
            {
                "stat": "coupons/orders_count",
                "chart": "orders_count",
                "label": "Discounted orders",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/coupons/stats") }],
                    "report": [{ "href": "/analytics/coupons" }],
                },
            },
            {
                "stat": "coupons/amount",
                "chart": "amount",
                "label": "Net discount amount",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/coupons/stats") }],
                    "report": [{ "href": "/analytics/coupons" }],
                },
            },
            {
                "stat": "taxes/total_tax",
                "chart": "total_tax",
                "label": "Total tax",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/taxes/stats") }],
                    "report": [{ "href": "/analytics/taxes" }],
                },
            },
            {
                "stat": "taxes/order_tax",
                "chart": "order_tax",
                "label": "Order tax",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/taxes/stats") }],
                    "report": [{ "href": "/analytics/taxes" }],
                },
            },
            {
                "stat": "taxes/shipping_tax",
                "chart": "shipping_tax",
                "label": "Shipping tax",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/taxes/stats") }],
                    "report": [{ "href": "/analytics/taxes" }],
                },
            },
            {
                "stat": "revenue/shipping",
                "chart": "shipping",
                "label": "Shipping",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/revenue/stats") }],
                    "report": [{ "href": "/analytics/revenue" }],
                },
            },
            {
                "stat": "downloads/download_count",
                "chart": "download_count",
                "label": "Downloads",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/downloads/stats") }],
                    "report": [{ "href": "/analytics/downloads" }],
                },
            },
            {
                "stat": "revenue/gross_sales",
                "chart": "gross_sales",
                "label": "Gross sales",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/revenue/stats") }],
                    "report": [{ "href": "/analytics/revenue" }],
                },
            },
            {
                "stat": "variations/items_sold",
                "chart": "items_sold",
                "label": "Variations Sold",
                "_links": {
                    "api": [{ "href": format!("{rest_base}/wc-analytics/reports/variations/stats") }],
                    "report": [{ "href": "/analytics/variations" }],
                },
            },
        ],
        "leaderboards": [
            {
                "id": "customers",
                "label": "Top Customers - Total Spend",
                "headers": [
                    { "label": "Customer Name" },
                    { "label": "Orders" },
                    { "label": "Total Spend" },
                ],
            },
            {
                "id": "coupons",
                "label": "Top Coupons - Number of Orders",
                "headers": [
                    { "label": "Coupon code" },
                    { "label": "Orders" },
                    { "label": "Amount discounted" },
                ],
            },
            {
                "id": "categories",
                "label": "Top categories - Items sold",
                "headers": [
                    { "label": "Category" },
                    { "label": "Items sold" },
                    { "label": "Net sales" },
                ],
            },
            {
                "id": "products",
                "label": "Top products - Items sold",
                "headers": [
                    { "label": "Product" },
                    { "label": "Items sold" },
                    { "label": "Net sales" },
                ],
            },
        ],
    })
}

fn build_admin_features_definition_json() -> JsonValue {
    json!({
        "analytics": { "is_enabled": true, "is_experimental": false },
        "cart_checkout_blocks": { "is_enabled": true, "is_experimental": false },
        "custom_order_tables": { "is_enabled": true, "is_experimental": false },
        "order_attribution": { "is_enabled": true, "is_experimental": false },
        "site_visibility_badge": { "is_enabled": true, "is_experimental": false },
        "email_improvements": { "is_enabled": true, "is_experimental": false },
        "variation_gallery": { "is_enabled": true, "is_experimental": false },
        "marketplace": { "is_enabled": false, "is_experimental": false },
        "remote_logging": { "is_enabled": false, "is_experimental": false },
        "rate_limit_checkout": { "is_enabled": false, "is_experimental": false },
        "cost_of_goods_sold": { "is_enabled": false, "is_experimental": false },
    })
}

fn build_wc_admin_features_flags_json() -> JsonValue {
    json!({
        "store-alerts": true,
        "activity-panels": true,
        "analytics": true,
        "analytics-scheduled-import": false,
        "experimental-iapi-mini-cart": false,
        "coupons": true,
        "core-profiler": false,
        "customize-store": false,
        "customer-effort-score-tracks": false,
        "import-products-task": true,
        "shipping-smart-defaults": true,
        "shipping-setting-tour": false,
        "homescreen": true,
        "marketing": true,
        "mobile-app-banner": false,
        "onboarding": true,
        "onboarding-tasks": true,
        "payment-gateway-suggestions": false,
        "product-custom-fields": true,
        "remote-inbox-notifications": false,
        "remote-free-extensions": false,
        "shipping-label-banner": false,
        "transient-notices": true,
        "wc-pay-promotion": false,
        "wc-pay-welcome-page": false,
        "woo-mobile-welcome": false,
        "launch-your-store": false,
    })
}

fn build_admin_preload_responses_json() -> JsonValue {
    json!({
        "/wc-admin/features": {
            "body": build_wc_admin_features_flags_json(),
            "headers": {
                "Content-Type": "application/json; charset=UTF-8",
            },
        }
    })
}

fn build_default_address_fields_json() -> JsonValue {
    json!({
        "email": {
            "label": "Email address",
            "optionalLabel": "Email address (optional)",
            "required": true,
            "hidden": false,
            "autocomplete": "email",
            "autocapitalize": "none",
            "type": "email",
            "index": 0,
        },
        "country": {
            "label": "Country/Region",
            "optionalLabel": "Country/Region (optional)",
            "required": true,
            "hidden": false,
            "autocomplete": "country",
            "index": 1,
        },
        "first_name": {
            "label": "First name",
            "optionalLabel": "First name (optional)",
            "required": true,
            "hidden": false,
            "autocomplete": "given-name",
            "autocapitalize": "sentences",
            "index": 10,
        },
        "last_name": {
            "label": "Last name",
            "optionalLabel": "Last name (optional)",
            "required": true,
            "hidden": false,
            "autocomplete": "family-name",
            "autocapitalize": "sentences",
            "index": 20,
        },
        "company": {
            "label": "Company",
            "optionalLabel": "Company (optional)",
            "required": false,
            "hidden": true,
            "autocomplete": "organization",
            "autocapitalize": "sentences",
            "index": 30,
        },
        "address_1": {
            "label": "Address",
            "optionalLabel": "Address (optional)",
            "required": true,
            "hidden": false,
            "autocomplete": "address-line1",
            "autocapitalize": "sentences",
            "index": 40,
        },
        "address_2": {
            "label": "Apartment, suite, etc.",
            "optionalLabel": "Apartment, suite, etc. (optional)",
            "required": false,
            "hidden": false,
            "autocomplete": "address-line2",
            "autocapitalize": "sentences",
            "index": 50,
        },
        "city": {
            "label": "City",
            "optionalLabel": "City (optional)",
            "required": true,
            "hidden": false,
            "autocomplete": "address-level2",
            "autocapitalize": "sentences",
            "index": 70,
        },
        "state": {
            "label": "State/County",
            "optionalLabel": "State/County (optional)",
            "required": true,
            "hidden": false,
            "autocomplete": "address-level1",
            "autocapitalize": "sentences",
            "index": 80,
        },
        "postcode": {
            "label": "Postal code",
            "optionalLabel": "Postal code (optional)",
            "required": true,
            "hidden": false,
            "autocomplete": "postal-code",
            "autocapitalize": "characters",
            "index": 90,
        },
        "phone": {
            "label": "Phone",
            "optionalLabel": "Phone (optional)",
            "required": false,
            "hidden": false,
            "type": "tel",
            "autocomplete": "tel",
            "autocapitalize": "characters",
            "index": 100,
        },
    })
}

fn detect_shipping_state<C: PluginHost>(cx: &mut C) -> (bool, bool) {
    let Ok(zones) = list_shipping_zones(cx) else {
        return (false, false);
    };
    let mut any_method = false;
    let mut has_local_pickup = false;
    for zone in zones {
        if let Ok(methods) = list_shipping_methods(cx, Some(zone.id)) {
            for method in methods {
                if method.enabled {
                    any_method = true;
                    if method.method_type == "local_pickup" {
                        has_local_pickup = true;
                    }
                }
            }
        }
    }
    (any_method, has_local_pickup)
}

fn build_woocommerce_admin_params<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    site_url: &str,
    ajax_url: &str,
) -> JsonValue {
    let dec = &settings.decimal_sep;
    json!({
        "i18n_decimal_error": format!("Please enter a value with one decimal point ({dec}) without thousand separators."),
        "i18n_mon_decimal_error": format!("Please enter a value with one monetary decimal point ({dec}) without thousand separators and currency symbols."),
        "i18n_country_iso_error": "Please enter in country code with two capital letters.",
        "i18n_sale_less_than_regular_error": "Please enter in a value less than the regular price.",
        "i18n_delete_product_notice": "This product has produced sales and may be linked to existing orders. Are you sure you want to delete it?",
        "i18n_remove_personal_data_notice": "This action cannot be reversed. Are you sure you wish to erase personal data from the selected orders?",
        "i18n_confirm_delete": "Are you sure you wish to delete this item?",
        "i18n_global_unique_id_error": "Enter only numbers and hyphens (-). The letter X is allowed only as the final ISBN-10 check digit.",
        "i18n_commodity_code_error": "Enter a commodity code of 6\u{2013}14 digits. Spaces and punctuation are removed.",
        "i18n_customs_description_error": "Enter up to 35 characters, without emoji or special symbols such as \u{2122}.",
        "decimal_point": &settings.decimal_sep,
        "mon_decimal_point": &settings.decimal_sep,
        "ajax_url": ajax_url,
        "strings": {
            "import_products": "Import",
            "export_products": "Export",
            "export_selected_products": "Export %d selected",
        },
        "nonces": {
            "gateway_toggle": cx.host_create_nonce("woocommerce-toggle-payment-gateway-enabled"),
            "export_selected_products_nonce": cx.host_create_nonce("export-selected-products"),
        },
        "urls": {
            "add_product": format!("{site_url}/wp-admin/post-new.php?post_type=product"),
            "import_products": format!("{site_url}/wp-admin/admin.php?page=wc-products&action=import"),
            "export_products": format!("{site_url}/wp-admin/admin.php?page=wc-products&action=export"),
        },
        "show_lost_connection_notice": "1",
    })
}

fn build_wc_enhanced_select_params<C: PluginHost>(
    cx: &mut C,
    site_url: &str,
    ajax_url: &str,
) -> JsonValue {
    json!({
        "i18n_no_matches": "No matches found",
        "i18n_ajax_error": "Loading failed",
        "i18n_input_too_short_1": "Please enter 1 or more characters",
        "i18n_input_too_short_n": "Please enter %qty% or more characters",
        "i18n_input_too_long_1": "Please delete 1 character",
        "i18n_input_too_long_n": "Please delete %qty% characters",
        "i18n_selection_too_long_1": "You can only select 1 item",
        "i18n_selection_too_long_n": "You can only select %qty% items",
        "i18n_load_more": "Loading more results\u{2026}",
        "i18n_searching": "Searching\u{2026}",
        "i18n_loading_tax_rates": "Loading tax rates\u{2026}",
        "i18n_tax_rate_search_results": "Showing results for \u{201c}%s\u{201d}",
        "i18n_clear_tax_rate_search": "Clear search",
        "i18n_no_tax_rates": "No tax rates have been set up yet.",
        "i18n_no_tax_rates_help": "Set up tax rates or enable automated tax calculation before adding tax to this order.",
        "i18n_tax_settings": "Go to tax settings",
        "i18n_tax_rate_details": "Tax class: %1$s. Rate code: %2$s. Rate: %3$s.",
        "tax_rates_settings_url": format!("{site_url}/wp-admin/admin.php?page=wc-settings&tab=tax"),
        "ajax_url": ajax_url,
        "search_products_nonce": cx.host_create_nonce("search-products"),
        "search_tax_rates_nonce": cx.host_create_nonce("search-tax-rates"),
        "search_customers_nonce": cx.host_create_nonce("search-customers"),
        "search_categories_nonce": cx.host_create_nonce("search-categories"),
        "search_taxonomy_terms_nonce": cx.host_create_nonce("search-taxonomy-terms"),
        "search_product_attributes_nonce": cx.host_create_nonce("search-product-attributes"),
        "search_pages_nonce": cx.host_create_nonce("search-pages"),
        "search_order_metakeys_nonce": cx.host_create_nonce("search-order-metakeys"),
    })
}

fn push_meta_box_base_scripts<C: PluginHost>(
    footer: &mut String,
    cx: &mut C,
    settings: &CommerceSettings,
    plugin_url: &str,
    ajax_url: &str,
) {
    push_script_tag(
        footer,
        "accounting-js",
        "/wp-content/plugins/wprs-commerce/assets/js/accounting/accounting.min.js",
        "0.4.2",
    );
    push_script_tag(
        footer,
        "round-js",
        "/wp-content/plugins/wprs-commerce/assets/js/round/round.min.js",
        WC_VERSION,
    );
    push_script_tag(
        footer,
        "wc-stupidtable-js",
        "/wp-content/plugins/wprs-commerce/assets/js/stupidtable/stupidtable.min.js",
        WC_VERSION,
    );

    let meta_box_params = build_admin_meta_boxes_params(cx, settings, plugin_url, ajax_url);
    push_inline_script(
        footer,
        "wc-admin-meta-boxes-js-extra",
        &format!(
            "var woocommerce_admin_meta_boxes = {};",
            json_for_script(&meta_box_params)
        ),
    );
    push_script_tag(
        footer,
        "wc-admin-meta-boxes-js",
        "/wp-content/plugins/wprs-commerce/assets/js/admin/meta-boxes.min.js",
        WC_VERSION,
    );
}

fn build_admin_meta_boxes_params<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    plugin_url: &str,
    ajax_url: &str,
) -> JsonValue {
    let cur = currency_info(&settings.currency);
    let post_id = cx.host_current_post_id().unwrap_or(0).to_string();
    json!({
        "remove_item_notice": "Are you sure you want to remove the selected items? You may need to manually restore the item's stock.",
        "remove_fee_notice": "Are you sure you want to remove the selected fees?",
        "remove_shipping_notice": "Are you sure you want to remove the selected shipping?",
        "i18n_select_items": "Please select some items.",
        "i18n_do_refund": "Are you sure you wish to process this refund? This action cannot be undone.",
        "i18n_delete_refund": "Are you sure you wish to delete this refund? This action cannot be undone.",
        "i18n_delete_tax": "Are you sure you wish to delete this tax column? This action cannot be undone.",
        "i18n_no_title": "(no title)",
        "remove_item_meta": "Remove this item meta?",
        "name_label": "Name",
        "remove_label": "Remove",
        "click_to_toggle": "Click to toggle",
        "values_label": "Value(s)",
        "text_attribute_tip": "Enter some text, or some attributes by pipe (|) separating values.",
        "visible_label": "Visible on the product page",
        "used_for_variations_label": "Used for variations",
        "new_attribute_prompt": "Enter a name for the new attribute term:",
        "calc_totals": "Recalculate totals? This will calculate taxes based on the customers country (or the store base country) and update totals.",
        "copy_billing": "Copy billing information to shipping information? This will remove any currently entered shipping information.",
        "load_billing": "Load the customer's billing information? This will remove any currently entered billing information.",
        "load_shipping": "Load the customer's shipping information? This will remove any currently entered shipping information.",
        "featured_label": "Featured",
        "prices_include_tax": if settings.prices_include_tax { "yes" } else { "no" },
        "tax_based_on": &settings.tax_based_on,
        "round_at_subtotal": "no",
        "no_customer_selected": "No customer selected",
        "plugin_url": plugin_url,
        "ajax_url": ajax_url,
        "order_item_nonce": cx.host_create_nonce("order-item"),
        "add_attribute_nonce": cx.host_create_nonce("add-attribute"),
        "save_attributes_nonce": cx.host_create_nonce("save-attributes"),
        "add_attributes_and_variations": cx.host_create_nonce("add-attributes-and-variations"),
        "calc_totals_nonce": cx.host_create_nonce("calc-totals"),
        "get_customer_details_nonce": cx.host_create_nonce("get-customer-details"),
        "search_products_nonce": cx.host_create_nonce("search-products"),
        "grant_access_nonce": cx.host_create_nonce("grant-access"),
        "revoke_access_nonce": cx.host_create_nonce("revoke-access"),
        "add_order_note_nonce": cx.host_create_nonce("add-order-note"),
        "delete_order_note_nonce": cx.host_create_nonce("delete-order-note"),
        "calendar_image": format!("{plugin_url}/assets/images/calendar.png"),
        "post_id": post_id,
        "base_country": &settings.store_country,
        "currency_format_num_decimals": cur.minor_units.to_string(),
        "currency_format_symbol": cur.symbol,
        "currency_format_decimal_sep": &settings.decimal_sep,
        "currency_format_thousand_sep": &settings.thousand_sep,
        "currency_format": accounting_currency_format(settings.currency_position),
        "rounding_precision": "6",
        "tax_rounding_mode": "1",
        "product_types": ["simple", "grouped", "variable", "external"],
        "i18n_download_permission_fail": "Could not grant access - the user may already have permission for this file or billing email is not set. Ensure the billing email is set, and the order has been saved.",
        "i18n_permission_revoke": "Are you sure you want to revoke access to this download?",
        "i18n_tax_rate_already_exists": "You cannot add the same tax rate twice!",
        "i18n_delete_note": "Are you sure you wish to delete this note? This action cannot be undone.",
        "i18n_delete_customer_note": "Are you sure you wish to delete this note? This action cannot be undone. Caution: This only removes the note from your records \u{2014} it does not recall the email already sent to the customer.",
        "i18n_no_notes_yet": "There are no notes yet.",
        "i18n_order_note_added": "Order note added.",
        "i18n_customer_order_note_added": "Order note added and emailed to the customer.",
        "i18n_apply_coupon": "Enter a coupon code to apply. Discounts are applied to line totals, before taxes.",
        "i18n_add_fee": "Enter a fixed amount or percentage to apply as a fee.",
        "i18n_attribute_name_placeholder": "New attribute",
        "i18n_product_simple_tip": "<b>Simple \u{2013}</b> covers the vast majority of any products you may sell. Simple products are shipped and have no options. For example, a book.",
        "i18n_product_grouped_tip": "<b>Grouped \u{2013}</b> a collection of related products that can be purchased individually and only consist of simple products. For example, a set of six drinking glasses.",
        "i18n_product_external_tip": "<b>External or Affiliate \u{2013}</b> one that you list and describe on your website but is sold elsewhere.",
        "i18n_product_variable_tip": "<b>Variable \u{2013}</b> a product with variations, each of which may have a different SKU, price, stock option, etc. For example, a t-shirt available in different colors and/or sizes.",
        "i18n_product_other_tip": "Product types define available product details and attributes, such as downloadable files and variations. They\u{2019}re also used for analytics and inventory management.",
        "i18n_product_description_tip": "Describe this product. What makes it unique? What are its most important features?",
        "i18n_product_short_description_tip": "Summarize this product in 1-2 short sentences. We\u{2019}ll show it at the top of the page.",
        "i18n_save_attribute_variation_tip": "Make sure you enter the name and values for each attribute.",
        "i18n_product_image_tip": "For best results, upload JPEG or PNG files that are 1000 by 1000 pixels or larger. Maximum upload file size: 2 MB.",
        "i18n_remove_used_attribute_confirmation_message": "If you remove this attribute, customers will no longer be able to purchase some variations of this product.",
        "i18n_add_attribute_error_notice": "Adding new attribute failed.",
        "i18n_attributes_default_placeholder": "Enter some descriptive text. Use \u{201c}|\u{201d} to separate different values.",
        "i18n_attributes_used_for_variations_placeholder": "Enter options for customers to choose from, f.e. \u{201c}Blue\u{201d} or \u{201c}Large\u{201d}. Use \u{201c}|\u{201d} to separate different options.",
    })
}

fn build_order_meta_box_params(settings: &CommerceSettings) -> JsonValue {
    let mut states_by_country = Map::new();
    for country in list_countries() {
        let states = states_for_country(country.code);
        if states.is_empty() {
            states_by_country.insert(country.code.to_owned(), JsonValue::Array(Vec::new()));
        } else {
            let mut sm = Map::new();
            for st in states {
                sm.insert(st.code.to_owned(), JsonValue::String(st.name.to_owned()));
            }
            states_by_country.insert(country.code.to_owned(), JsonValue::Object(sm));
        }
    }
    let countries_json_str = JsonValue::Object(states_by_country).to_string();
    json!({
        "countries": countries_json_str,
        "i18n_select_state_text": "Select an option\u{2026}",
        "default_country": &settings.store_country,
        "default_state": &settings.store_state,
        "placeholder_name": "Name (required)",
        "placeholder_value": "Value (required)",
    })
}

fn build_product_variation_meta_box_params<C: PluginHost>(
    cx: &mut C,
    site_url: &str,
    plugin_url: &str,
    ajax_url: &str,
) -> JsonValue {
    let post_id = cx.host_current_post_id().unwrap_or(0).to_string();
    json!({
        "post_id": post_id,
        "plugin_url": plugin_url,
        "ajax_url": ajax_url,
        "woocommerce_placeholder_img_src": format!("{site_url}{PLUGIN_ASSETS_PATH}images/placeholder.webp"),
        "add_variation_nonce": cx.host_create_nonce("add-variation"),
        "link_variation_nonce": cx.host_create_nonce("link-variations"),
        "delete_variations_nonce": cx.host_create_nonce("delete-variations"),
        "load_variations_nonce": cx.host_create_nonce("load-variations"),
        "save_variations_nonce": cx.host_create_nonce("save-variations"),
        "bulk_edit_variations_nonce": cx.host_create_nonce("bulk-edit-variations"),
        "i18n_link_all_variations": "Do you want to generate all variations? This will create a new variation for each and every possible combination of variation attributes (max 50 per run).",
        "i18n_enter_a_value": "Enter a value",
        "i18n_enter_menu_order": "Variation menu order (determines position in the list of variations)",
        "i18n_enter_a_value_fixed_or_percent": "Enter a value (fixed or %)",
        "i18n_sale_price_warning": "Warning: Sale prices will be removed if they are not lower than regular prices.",
        "i18n_delete_all_variations": "Are you sure you want to delete all variations? This cannot be undone.",
        "i18n_last_warning": "Last warning, are you sure?",
        "i18n_choose_image": "Choose an image",
        "i18n_set_image": "Set variation image",
        "i18n_variation_added": "1 variation added",
        "i18n_variations_added": "%qty% variations added",
        "i18n_remove_variation": "Are you sure you want to remove this variation?",
        "i18n_scheduled_sale_start": "Sale start date (YYYY-MM-DD format or leave blank)",
        "i18n_scheduled_sale_end": "Sale end date (YYYY-MM-DD format or leave blank)",
        "i18n_scheduled_sale_end_before_start": "The sale end date cannot be earlier than the sale start date.",
        "i18n_edited_variations": "Save changes before changing page?",
        "i18n_generate_variations": "Generate variations",
        "i18n_variation_count_single": "1 variation",
        "i18n_variation_count_plural": "%qty% variations",
        "i18n_variation_cost_remove_warning": "The custom cost of goods sold values will revert back to their defaults for all the variations. Would you like to continue?",
        "variations_per_page": "15",
    })
}

fn push_stylesheet_link(out: &mut String, id: &str, href: &str, ver: &str) {
    let _ = writeln!(
        out,
        "<link rel=\"stylesheet\" id=\"{id}\" href=\"{href}?ver={ver}\" media=\"all\" />"
    );
}

fn push_script_tag(out: &mut String, id: &str, src: &str, ver: &str) {
    let _ = writeln!(out, "<script src=\"{src}?ver={ver}\" id=\"{id}\"></script>");
}

fn push_inline_script(out: &mut String, id: &str, body: &str) {
    let _ = writeln!(out, "<script id=\"{id}\">\n{body}\n</script>");
}

/// Serialize a JSON value safely for embedding inside an inline `<script>` tag.
pub(crate) fn json_for_script(value: &JsonValue) -> String {
    value
        .to_string()
        .replace("</", "<\\/")
        .replace("<!--", "<\\!--")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Percent-encode a UTF-8 string identically to JS `encodeURIComponent`,
/// additionally encoding `'` so the payload is safe inside single-quoted JS strings.
pub(crate) fn percent_encode_uri_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len() + input.len() / 4);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Native WordPress-styled Media Library modal picker & uploader.
/// Queries WPRS's real `admin-ajax.php?action=query-attachments` Media Library,
/// supports real file uploads via `admin-ajax.php` (`action=upload-attachment`,
/// nonce `media-form`), falls back to store product/category images, and also
/// provides an "Insert from URL" tab. Exposes `window.wprsOpenMediaModal(opts)`.
pub(crate) fn media_library_modal_html<C: PluginHost>(cx: &mut C) -> String {
    let media_nonce = cx.host_create_nonce("media-form");
    // Collect existing catalog image URLs so the library is immediately useful
    // even before the user uploads their first file into `wp_posts`.
    let mut seed_urls: Vec<JsonValue> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Ok(page) = crate::catalog::list_products(
        cx,
        &crate::catalog::ProductFilter {
            page: 1,
            per_page: 200,
            ..Default::default()
        },
    ) {
        for p in page.products {
            if !p.image_url.trim().is_empty() && seen.insert(p.image_url.clone()) {
                seed_urls.push(json!({
                    "id": 0,
                    "title": p.name,
                    "filename": p.image_url.rsplit('/').next().unwrap_or(&p.name),
                    "url": p.image_url,
                }));
            }
            for g in p.gallery_urls {
                if !g.trim().is_empty() && seen.insert(g.clone()) {
                    seed_urls.push(json!({
                        "id": 0,
                        "title": p.name,
                        "filename": g.rsplit('/').next().unwrap_or(&p.name),
                        "url": g,
                    }));
                }
            }
        }
    }
    if let Ok(cats) = crate::catalog::list_categories(cx) {
        for c in cats {
            if !c.image_url.trim().is_empty() && seen.insert(c.image_url.clone()) {
                seed_urls.push(json!({
                    "id": 0,
                    "title": c.name,
                    "filename": c.image_url.rsplit('/').next().unwrap_or(&c.name),
                    "url": c.image_url,
                }));
            }
        }
    }
    let placeholder = "/wp-content/plugins/wprs-commerce/assets/images/placeholder.webp";
    if seen.insert(placeholder.to_owned()) {
        seed_urls.push(json!({
            "id": 0,
            "title": "Commerce Placeholder",
            "filename": "placeholder.webp",
            "url": placeholder,
        }));
    }
    let seeds_json = json_for_script(&JsonValue::Array(seed_urls));
    let nonce_json = json_for_script(&json!(media_nonce));

    format!(
        r##"<style id="wprs-media-modal-css">
#wprs-media-backdrop{{position:fixed;inset:0;background:rgba(0,0,0,.7);z-index:159900;display:none;align-items:center;justify-content:center;padding:30px;box-sizing:border-box;}}
#wprs-media-backdrop.open{{display:flex;}}
#wprs-media-modal{{position:relative;width:100%;max-width:1080px;height:82vh;max-height:740px;background:#fff;box-shadow:0 5px 15px rgba(0,0,0,.7);display:flex;flex-direction:column;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Oxygen-Sans,Ubuntu,Cantarell,"Helvetica Neue",sans-serif;color:#1d2327;}}
.wprs-mm-header{{display:flex;align-items:center;justify-content:space-between;padding:0 16px;height:50px;border-bottom:1px solid #dcdcde;flex-shrink:0;}}
.wprs-mm-header h1{{margin:0;font-size:20px;font-weight:600;line-height:50px;}}
.wprs-mm-close{{background:none;border:0;border-left:1px solid #dcdcde;width:50px;height:50px;margin-right:-16px;cursor:pointer;color:#646970;font-size:22px;line-height:1;display:flex;align-items:center;justify-content:center;}}
.wprs-mm-close:hover{{color:#2271b1;background:#f6f7f7;}}
.wprs-mm-tabs{{display:flex;gap:4px;padding:8px 16px 0;border-bottom:1px solid #dcdcde;background:#f6f7f7;flex-shrink:0;}}
.wprs-mm-tab{{background:transparent;border:1px solid transparent;border-bottom:0;padding:8px 14px;cursor:pointer;font-size:13px;font-weight:500;color:#2c3338;margin-bottom:-1px;}}
.wprs-mm-tab.active{{background:#fff;border-color:#dcdcde;color:#1d2327;font-weight:600;}}
.wprs-mm-body{{display:flex;flex:1;min-height:0;overflow:hidden;}}
.wprs-mm-main{{flex:1;display:flex;flex-direction:column;min-width:0;overflow:hidden;}}
.wprs-mm-toolbar{{display:flex;align-items:center;justify-content:space-between;padding:10px 16px;border-bottom:1px solid #f0f0f1;gap:12px;flex-shrink:0;}}
.wprs-mm-search{{width:260px;max-width:100%;padding:4px 8px;}}
.wprs-mm-grid{{flex:1;overflow-y:auto;padding:14px 16px;display:grid;grid-template-columns:repeat(auto-fill,minmax(122px,1fr));gap:12px;align-content:start;}}
.wprs-mm-tile{{position:relative;aspect-ratio:1/1;border:1px solid #dcdcde;background:#f0f0f1;cursor:pointer;overflow:hidden;box-shadow:inset 0 0 15px rgba(0,0,0,.08);}}
.wprs-mm-tile img{{width:100%;height:100%;object-fit:cover;display:block;}}
.wprs-mm-tile.selected{{box-shadow:inset 0 0 0 3px #fff,inset 0 0 0 7px #2271b1;border-color:#2271b1;}}
.wprs-mm-tile .wprs-mm-check{{display:none;position:absolute;top:0;right:0;width:24px;height:24px;background:#2271b1;color:#fff;font-size:14px;font-weight:700;align-items:center;justify-content:center;}}
.wprs-mm-tile.selected .wprs-mm-check{{display:flex;}}
.wprs-mm-sidebar{{width:265px;background:#f6f7f7;border-left:1px solid #dcdcde;padding:14px 16px;overflow-y:auto;flex-shrink:0;font-size:12px;}}
.wprs-mm-sidebar h2{{margin:0 0 10px;font-size:12px;text-transform:uppercase;color:#646970;letter-spacing:.03em;}}
.wprs-mm-preview{{width:100%;max-height:150px;object-fit:contain;background:#fff;border:1px solid #dcdcde;margin-bottom:10px;display:block;}}
.wprs-mm-upload{{flex:1;display:flex;flex-direction:column;align-items:center;justify-content:center;padding:32px;text-align:center;}}
.wprs-mm-dropzone{{width:100%;max-width:520px;border:3px dashed #c3c4c7;border-radius:4px;padding:44px 24px;background:#f6f7f7;transition:border-color .15s,background .15s;}}
.wprs-mm-dropzone.dragover{{border-color:#2271b1;background:#f0f6fc;}}
.wprs-mm-urlpane{{flex:1;padding:24px;max-width:560px;}}
.wprs-mm-footer{{display:flex;align-items:center;justify-content:space-between;padding:12px 16px;border-top:1px solid #dcdcde;background:#fff;flex-shrink:0;}}
.wprs-mm-status{{font-size:12px;color:#646970;}}
</style>
<div id="wprs-media-backdrop" role="dialog" aria-modal="true" aria-labelledby="wprs-mm-title">
<div id="wprs-media-modal">
  <div class="wprs-mm-header">
    <h1 id="wprs-mm-title">Product image</h1>
    <button type="button" class="wprs-mm-close" id="wprs-mm-close" aria-label="Close media dialog">&times;</button>
  </div>
  <div class="wprs-mm-tabs" role="tablist">
    <button type="button" class="wprs-mm-tab" data-tab="upload" role="tab">Upload files</button>
    <button type="button" class="wprs-mm-tab active" data-tab="library" role="tab">Media Library</button>
    <button type="button" class="wprs-mm-tab" data-tab="url" role="tab">Insert from URL</button>
  </div>
  <div class="wprs-mm-body" id="wprs-mm-pane-library">
    <div class="wprs-mm-main">
      <div class="wprs-mm-toolbar">
        <span class="wprs-mm-status" id="wprs-mm-count">Loading media...</span>
        <input type="search" id="wprs-mm-search" class="wprs-mm-search" placeholder="Search media items..." />
      </div>
      <div class="wprs-mm-grid" id="wprs-mm-grid"></div>
    </div>
    <div class="wprs-mm-sidebar" id="wprs-mm-sidebar">
      <h2>Attachment details</h2>
      <p style="color:#646970;">Select an image to view its details.</p>
    </div>
  </div>
  <div class="wprs-mm-body" id="wprs-mm-pane-upload" style="display:none;">
    <div class="wprs-mm-upload">
      <div class="wprs-mm-dropzone" id="wprs-mm-dropzone">
        <p style="font-size:18px;margin:0 0 8px;">Drop files to upload</p>
        <p style="color:#646970;margin:0 0 14px;">or</p>
        <input type="file" id="wprs-mm-file" accept="image/*" style="display:none;" />
        <button type="button" class="button button-large" id="wprs-mm-browse">Select Files</button>
        <p class="wprs-mm-status" id="wprs-mm-upload-msg" style="margin-top:14px;">Uploads are saved directly to your Media Library.</p>
      </div>
    </div>
  </div>
  <div class="wprs-mm-body" id="wprs-mm-pane-url" style="display:none;">
    <div class="wprs-mm-urlpane">
      <p><label for="wprs-mm-url-input"><strong>Image URL</strong></label></p>
      <p><input type="url" id="wprs-mm-url-input" class="large-text" placeholder="https://example.com/image.jpg" /></p>
      <div id="wprs-mm-url-preview-wrap" style="margin-top:12px;"></div>
    </div>
  </div>
  <div class="wprs-mm-footer">
    <span class="wprs-mm-status" id="wprs-mm-selection-summary">0 selected</span>
    <div>
      <button type="button" class="button" id="wprs-mm-cancel" style="margin-right:6px;">Cancel</button>
      <button type="button" class="button button-primary button-large" id="wprs-mm-insert" disabled="disabled">Set product image</button>
    </div>
  </div>
</div>
</div>
<script id="wprs-media-modal-js">
(function(){{
  var MEDIA_NONCE = {nonce_json};
  var SEED_ITEMS = {seeds_json};
  var backdrop = document.getElementById('wprs-media-backdrop');
  if (!backdrop) return;
  var titleEl = document.getElementById('wprs-mm-title');
  var gridEl = document.getElementById('wprs-mm-grid');
  var sidebarEl = document.getElementById('wprs-mm-sidebar');
  var countEl = document.getElementById('wprs-mm-count');
  var searchEl = document.getElementById('wprs-mm-search');
  var summaryEl = document.getElementById('wprs-mm-selection-summary');
  var insertBtn = document.getElementById('wprs-mm-insert');
  var fileInput = document.getElementById('wprs-mm-file');
  var dropzone = document.getElementById('wprs-mm-dropzone');
  var uploadMsg = document.getElementById('wprs-mm-upload-msg');
  var urlInput = document.getElementById('wprs-mm-url-input');
  var urlPreviewWrap = document.getElementById('wprs-mm-url-preview-wrap');

  var state = {{
    items: [],
    selected: [],
    multiple: false,
    activeTab: 'library',
    onSelect: null,
    loaded: false
  }};

  function esc(v){{
    return String(v == null ? '' : v)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }}
  function safeUrl(v){{
    var u = String(v == null ? '' : v).trim();
    return /^(https?:\/\/|\/(?!\/))/i.test(u) ? u : '';
  }}

  function switchTab(tab){{
    state.activeTab = tab;
    backdrop.querySelectorAll('.wprs-mm-tab').forEach(function(b){{
      b.classList.toggle('active', b.getAttribute('data-tab') === tab);
    }});
    document.getElementById('wprs-mm-pane-library').style.display = tab === 'library' ? 'flex' : 'none';
    document.getElementById('wprs-mm-pane-upload').style.display = tab === 'upload' ? 'flex' : 'none';
    document.getElementById('wprs-mm-pane-url').style.display = tab === 'url' ? 'flex' : 'none';
    updateFooter();
  }}

  function mergeItems(list){{
    var seen = {{}};
    var out = [];
    list.forEach(function(it){{
      var cleanUrl = it ? safeUrl(it.url) : '';
      if (!it || !cleanUrl || seen[cleanUrl]) return;
      seen[cleanUrl] = true;
      out.push({{
        id: it.id || 0,
        title: it.title || it.filename || cleanUrl.split('/').pop() || 'Image',
        filename: it.filename || cleanUrl.split('/').pop() || '',
        url: cleanUrl,
        mime: it.mime || 'image/*'
      }});
    }});
    state.items = out;
  }}

  function renderSidebar(){{
    var last = state.selected.length ? state.selected[state.selected.length - 1] : null;
    if (!last) {{
      sidebarEl.innerHTML = '<h2>Attachment details</h2><p style="color:#646970;">Select an image to view its details.</p>';
      return;
    }}
    var cleanUrl = safeUrl(last.url);
    sidebarEl.innerHTML =
      '<h2>Attachment details</h2>' +
      (cleanUrl ? '<img class="wprs-mm-preview" src="' + esc(cleanUrl) + '" alt="" />' : '') +
      '<p style="margin:0 0 4px;"><strong>' + esc(last.title) + '</strong></p>' +
      (last.filename ? '<p style="margin:0 0 8px;color:#646970;word-break:break-all;">' + esc(last.filename) + '</p>' : '') +
      '<label style="display:block;margin-top:8px;color:#646970;">File URL<input type="text" readonly class="widefat" value="' + esc(cleanUrl) + '" style="margin-top:4px;" /></label>';
  }}

  function updateFooter(){{
    if (state.activeTab === 'url') {{
      var u = safeUrl(urlInput.value);
      summaryEl.textContent = u ? 'External / custom URL ready' : 'Enter a valid http(s):// or / image URL';
      insertBtn.disabled = !u;
    }} else {{
      summaryEl.textContent = state.selected.length + ' selected';
      insertBtn.disabled = state.selected.length === 0;
    }}
  }}

  function renderGrid(){{
    var q = (searchEl.value || '').trim().toLowerCase();
    var filtered = state.items.filter(function(it){{
      return !q || (it.title || '').toLowerCase().indexOf(q) !== -1 || (it.filename || '').toLowerCase().indexOf(q) !== -1 || (it.url || '').toLowerCase().indexOf(q) !== -1;
    }});
    countEl.textContent = filtered.length + ' ' + (filtered.length === 1 ? 'item' : 'items');
    gridEl.innerHTML = '';
    if (!filtered.length) {{
      gridEl.innerHTML = '<p style="grid-column:1/-1;color:#646970;">No matching media items. Switch to <strong>Upload files</strong> to upload one.</p>';
      return;
    }}
    filtered.forEach(function(it){{
      var cleanUrl = safeUrl(it.url);
      if (!cleanUrl) return;
      var isSel = state.selected.some(function(s){{ return s.url === cleanUrl; }});
      var tile = document.createElement('div');
      tile.className = 'wprs-mm-tile' + (isSel ? ' selected' : '');
      tile.setAttribute('data-url', cleanUrl);
      tile.setAttribute('title', it.title);
      tile.innerHTML = '<img src="' + esc(cleanUrl) + '" alt="' + esc(it.title) + '" loading="lazy" /><span class="wprs-mm-check">&#10003;</span>';
      tile.addEventListener('click', function(){{
        if (state.multiple) {{
          var idx = state.selected.findIndex(function(s){{ return s.url === it.url; }});
          if (idx >= 0) state.selected.splice(idx, 1);
          else state.selected.push(it);
        }} else {{
          state.selected = [it];
        }}
        renderGrid();
        renderSidebar();
        updateFooter();
      }});
      gridEl.appendChild(tile);
    }});
  }}

  function loadLibrary(preselectUrl){{
    var body = new URLSearchParams({{ action: 'query-attachments', 'query[post_mime_type]': 'image', 'query[posts_per_page]': '80' }});
    fetch('/wp-admin/admin-ajax.php', {{ method: 'POST', credentials: 'same-origin', body: body }})
      .then(function(r){{ return r.json(); }})
      .then(function(res){{
        var serverItems = (res && res.success && Array.isArray(res.data)) ? res.data : [];
        mergeItems(serverItems.concat(SEED_ITEMS));
        state.loaded = true;
        if (preselectUrl) {{
          var hit = state.items.find(function(it){{ return it.url === preselectUrl; }});
          if (hit) state.selected = [hit];
        }}
        renderGrid();
        renderSidebar();
        updateFooter();
      }})
      .catch(function(){{
        mergeItems(SEED_ITEMS);
        renderGrid();
        renderSidebar();
        updateFooter();
      }});
  }}

  function uploadFile(file){{
    if (!file) return;
    uploadMsg.textContent = 'Uploading ' + file.name + '...';
    var fd = new FormData();
    fd.append('action', 'upload-attachment');
    fd.append('_wpnonce', MEDIA_NONCE);
    fd.append('name', file.name);
    fd.append('async-upload', file, file.name);
    fetch('/wp-admin/admin-ajax.php', {{ method: 'POST', credentials: 'same-origin', body: fd }})
      .then(function(r){{ return r.json(); }})
      .then(function(res){{
        if (res && res.success && res.data && res.data.url) {{
          var added = {{
            id: res.data.id || 0,
            title: res.data.title || file.name,
            filename: res.data.filename || file.name,
            url: res.data.url
          }};
          mergeItems([added].concat(state.items));
          if (state.multiple) state.selected.push(added);
          else state.selected = [added];
          uploadMsg.textContent = 'Uploaded ' + added.filename + '.';
          switchTab('library');
          renderGrid();
          renderSidebar();
          updateFooter();
        }} else {{
          uploadMsg.textContent = 'Upload failed: ' + ((res && res.data && res.data.message) ? res.data.message : 'invalid response');
        }}
      }})
      .catch(function(err){{
        uploadMsg.textContent = 'Upload error: ' + err.message;
      }});
  }}

  function closeModal(){{
    backdrop.classList.remove('open');
  }}

  backdrop.querySelectorAll('.wprs-mm-tab').forEach(function(b){{
    b.addEventListener('click', function(){{ switchTab(b.getAttribute('data-tab')); }});
  }});
  document.getElementById('wprs-mm-close').addEventListener('click', closeModal);
  document.getElementById('wprs-mm-cancel').addEventListener('click', closeModal);
  backdrop.addEventListener('click', function(e){{ if (e.target === backdrop) closeModal(); }});
  document.addEventListener('keydown', function(e){{ if (e.key === 'Escape' && backdrop.classList.contains('open')) closeModal(); }});
  searchEl.addEventListener('input', renderGrid);
  document.getElementById('wprs-mm-browse').addEventListener('click', function(){{ fileInput.click(); }});
  fileInput.addEventListener('change', function(){{
    if (fileInput.files && fileInput.files[0]) uploadFile(fileInput.files[0]);
    fileInput.value = '';
  }});
  dropzone.addEventListener('dragover', function(e){{ e.preventDefault(); dropzone.classList.add('dragover'); }});
  dropzone.addEventListener('dragleave', function(){{ dropzone.classList.remove('dragover'); }});
  dropzone.addEventListener('drop', function(e){{
    e.preventDefault();
    dropzone.classList.remove('dragover');
    if (e.dataTransfer && e.dataTransfer.files && e.dataTransfer.files[0]) uploadFile(e.dataTransfer.files[0]);
  }});
  urlInput.addEventListener('input', function(){{
    var u = safeUrl(urlInput.value);
    urlPreviewWrap.innerHTML = u ? '<img src="' + esc(u) + '" style="max-width:220px;max-height:160px;border:1px solid #dcdcde;padding:4px;background:#fff;" alt="" />' : '';
    updateFooter();
  }});
  insertBtn.addEventListener('click', function(){{
    var chosen = [];
    if (state.activeTab === 'url') {{
      var u = safeUrl(urlInput.value);
      if (u) chosen = [{{ id: 0, url: u, title: u.split('/').pop() || 'Image' }}];
    }} else {{
      chosen = state.selected.slice();
    }}
    closeModal();
    if (chosen.length && typeof state.onSelect === 'function') state.onSelect(chosen);
  }});

  window.wprsOpenMediaModal = function(opts){{
    opts = opts || {{}};
    state.multiple = !!opts.multiple;
    state.selected = [];
    state.onSelect = opts.onSelect || null;
    titleEl.textContent = opts.title || 'Media Library';
    insertBtn.textContent = opts.buttonText || 'Use image';
    urlInput.value = opts.currentUrl || '';
    urlPreviewWrap.innerHTML = '';
    searchEl.value = '';
    uploadMsg.textContent = 'Uploads are saved directly to your Media Library.';
    switchTab('library');
    backdrop.classList.add('open');
    loadLibrary(opts.currentUrl || '');
  }};
}})();
</script>"##
    )
}
