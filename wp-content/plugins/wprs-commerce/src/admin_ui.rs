#![allow(dead_code)]
//! Full `wp-admin` Commerce Suite with 1:1 WooCommerce 11.3.1 parity.
//! (4 top-level menus: Commerce, Products, Analytics, Marketing; sticky WooCommerce Admin
//! header bar with Activity Panel; Home setup checklist & unified KPI bar; HPOS Orders table +
//! classic 2-column Order Edit with inline Billing/Shipping edit & speech-bubble Order Notes;
//! Products table + Classic Editor toolbar + iconic tabbed Product Data metabox; Categories,
//! Tags, Attributes + Terms, Reviews; Marketing Overview & Coupons; Customers;
//! 8-tab Settings; System Status / Tools / Logs; and full 8-report Analytics suite).

use crate::catalog::{
    DownloadFile, Product, ProductAttribute, ProductCategory, ProductFilter, ProductType,
    ProductVariation, create_category, create_product, create_variation, delete_category,
    delete_product, delete_review, delete_variation, get_product, list_categories, list_products,
    list_reviews, list_variations, recalculate_product_rating, seed_sample_catalog, update_product,
    update_review_status,
};
use crate::coupons::{Coupon, DiscountType, create_coupon, delete_coupon, list_coupons};
use crate::money::{
    CurrencyPosition, SUPPORTED_CURRENCIES, bps_to_percent_str, cents_to_decimal_str,
    parse_decimal_to_cents, parse_percent_to_bps,
};
use crate::orders::{
    OrderFilter, VALID_ORDER_STATUSES, add_order_note, compute_sales_report, create_refund,
    delete_order, get_order, list_customers, list_order_notes, list_order_refunds, list_orders,
    update_order_status,
};
use crate::schema::{ensure_schema, row_i64, row_str};
use crate::settings::{CommerceSettings, load_settings, save_settings};
use crate::storefront::esc;
use crate::tax_shipping::{
    ShippingMethod, ShippingZone, TaxRate, create_shipping_method, create_shipping_zone,
    create_tax_rate, delete_shipping_method, delete_shipping_zone, delete_tax_rate,
    list_shipping_methods, list_shipping_zones, list_tax_rates,
};
use crate::webhooks::{
    CreatedApiKey, WebhookRecord, create_api_key, create_webhook, delete_webhook, list_api_keys,
    list_webhooks, revoke_api_key,
};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::sync::Arc;
use wprs_php::{Key, Value as PhpValue};
use wprs_sdk::{
    AdminPageMeta, AdminPageRegistration, AdminPageRequest, AdminPageResponse, PluginHost,
    register_admin_page,
};

pub const SLUG_OVERVIEW: &str = "wprs-commerce";
pub const SLUG_ORDERS: &str = "wprs-commerce-orders";
pub const SLUG_CUSTOMERS: &str = "wprs-commerce-customers";
pub const SLUG_SETTINGS: &str = "wprs-commerce-settings";
pub const SLUG_STATUS: &str = "wprs-commerce-status";

pub const SLUG_PRODUCTS: &str = "wprs-commerce-products";
pub const SLUG_PRODUCT_NEW: &str = "wprs-commerce-product-new";
pub const SLUG_CATEGORIES: &str = "wprs-commerce-categories";
pub const SLUG_TAGS: &str = "wprs-commerce-tags";
pub const SLUG_ATTRIBUTES: &str = "wprs-commerce-attributes";
pub const SLUG_REVIEWS: &str = "wprs-commerce-reviews";

pub const SLUG_ANALYTICS: &str = "wprs-commerce-analytics";
pub const SLUG_ANALYTICS_PRODUCTS: &str = "wprs-commerce-analytics-products";
pub const SLUG_ANALYTICS_REVENUE: &str = "wprs-commerce-analytics-revenue";
pub const SLUG_ANALYTICS_ORDERS: &str = "wprs-commerce-analytics-orders";
pub const SLUG_ANALYTICS_CATEGORIES: &str = "wprs-commerce-analytics-categories";
pub const SLUG_ANALYTICS_COUPONS: &str = "wprs-commerce-analytics-coupons";
pub const SLUG_ANALYTICS_TAXES: &str = "wprs-commerce-analytics-taxes";
pub const SLUG_ANALYTICS_STOCK: &str = "wprs-commerce-analytics-stock";

pub const SLUG_MARKETING: &str = "wprs-commerce-marketing";
pub const SLUG_COUPONS: &str = "wprs-commerce-coupons";

const ADMIN_NONCE_ACTION: &str = "wprs_commerce_admin";

/// Register the 4 WooCommerce 9.x top-level sidebar menus (WooCommerce, Products, Analytics,
/// Marketing) and all submenus in exact WordPress/WooCommerce order, guarded by `manage_woocommerce`.
pub fn register_commerce_admin_pages<C: PluginHost + 'static>(cx: &mut C) {
    type SubmenuSpec<C> = (
        &'static str,
        &'static str,
        &'static str,
        i64,
        fn(&mut C, &AdminPageRequest) -> AdminPageResponse,
    );

    let register_top =
        |cx: &mut C,
         slug: &str,
         page_title: &str,
         menu_title: &str,
         icon: &str,
         position: i64,
         handler: fn(&mut C, &AdminPageRequest) -> AdminPageResponse| {
            register_admin_page(
                cx,
                AdminPageRegistration {
                    meta: AdminPageMeta {
                        slug: slug.into(),
                        parent_slug: None,
                        page_title: page_title.into(),
                        menu_title: menu_title.into(),
                        capability: crate::roles::CAP_MANAGE_WOOCOMMERCE.into(),
                        icon: icon.into(),
                        position,
                        ..Default::default()
                    },
                    handler: Arc::new(handler),
                },
            );
        };

    let register_subs = |cx: &mut C, specs: &[SubmenuSpec<C>]| {
        for &(slug, parent, title, pos, handler) in specs {
            register_admin_page(
                cx,
                AdminPageRegistration {
                    meta: AdminPageMeta {
                        slug: slug.into(),
                        parent_slug: Some(parent.into()),
                        // WooCommerce 11.3.1 `<title>` text for each submenu screen.
                        page_title: match title {
                            "Settings" => "Commerce settings",
                            "Status" => "Commerce status",
                            "Categories" => "Product categories",
                            "Tags" => "Product tags",
                            other => other,
                        }
                        .to_owned(),
                        menu_title: title.into(),
                        capability: crate::roles::CAP_MANAGE_WOOCOMMERCE.into(),
                        icon: String::new(),
                        position: pos,
                        ..Default::default()
                    },
                    handler: Arc::new(handler),
                },
            );
        }
    };

    // 1. WooCommerce (pos 54) — exact WooCommerce 11.3.1 sidebar order (all 5 above Appearance at 59)
    register_top(
        cx,
        "wc-admin",
        "Home ‹ Commerce",
        "Commerce",
        "dashicons-cart",
        54,
        crate::admin_spa::handle_wc_admin_spa,
    );
    register_subs(
        cx,
        &[
            (
                "wc-admin",
                "wc-admin",
                "Home",
                1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-orders",
                "wc-admin",
                "Orders",
                2,
                crate::admin_classic_orders::handle_wc_orders,
            ),
            (
                "wc-admin&path=%2Fcustomers",
                "wc-admin",
                "Customers",
                3,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-coupons",
                "wc-admin",
                "Coupons",
                4,
                crate::admin_classic_settings::handle_wc_coupons,
            ),
            (
                "wc-settings",
                "wc-admin",
                "Settings",
                5,
                crate::admin_classic_settings::handle_wc_settings,
            ),
            (
                "wc-status",
                "wc-admin",
                "Status",
                6,
                crate::admin_classic_settings::handle_wc_status,
            ),
        ],
    );

    // 2. Products (pos 55)
    register_top(
        cx,
        "wc-products",
        "Products",
        "Products",
        "dashicons-archive",
        55,
        crate::admin_classic_products::handle_wc_products,
    );
    register_subs(
        cx,
        &[
            (
                "wc-products",
                "wc-products",
                "All Products",
                1,
                crate::admin_classic_products::handle_wc_products,
            ),
            (
                "wc-product-new",
                "wc-products",
                "Add new product",
                2,
                crate::admin_classic_products::handle_wc_product_new,
            ),
            (
                "wc-brands",
                "wc-products",
                "Brands",
                3,
                crate::admin_classic_settings::handle_wc_brands,
            ),
            (
                "wc-categories",
                "wc-products",
                "Categories",
                4,
                crate::admin_classic_settings::handle_wc_categories,
            ),
            (
                "wc-tags",
                "wc-products",
                "Tags",
                5,
                crate::admin_classic_settings::handle_wc_tags,
            ),
            (
                "wc-attributes",
                "wc-products",
                "Attributes",
                6,
                crate::admin_classic_settings::handle_wc_attributes,
            ),
            (
                "wc-reviews",
                "wc-products",
                "Reviews",
                7,
                crate::admin_classic_settings::handle_wc_reviews,
            ),
        ],
    );

    // 3. Payments (pos 56)
    register_top(
        cx,
        "wc-settings&tab=checkout",
        "Payments",
        "Payments",
        "dashicons-money-alt",
        56,
        crate::admin_classic_settings::handle_wc_settings,
    );

    // 4. Analytics (pos 57) — real wc-admin React SPA
    register_top(
        cx,
        "wc-admin&path=%2Fanalytics%2Foverview",
        "Overview ‹ Analytics",
        "Analytics",
        "dashicons-chart-bar",
        57,
        crate::admin_spa::handle_wc_admin_spa,
    );
    register_subs(
        cx,
        &[
            (
                "wc-admin&path=%2Fanalytics%2Foverview",
                "wc-admin&path=%2Fanalytics%2Foverview",
                "Overview",
                1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-admin&path=%2Fanalytics%2Fproducts",
                "wc-admin&path=%2Fanalytics%2Foverview",
                "Products",
                2,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-admin&path=%2Fanalytics%2Frevenue",
                "wc-admin&path=%2Fanalytics%2Foverview",
                "Revenue",
                3,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-admin&path=%2Fanalytics%2Forders",
                "wc-admin&path=%2Fanalytics%2Foverview",
                "Orders",
                4,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-admin&path=%2Fanalytics%2Fvariations",
                "wc-admin&path=%2Fanalytics%2Foverview",
                "Variations",
                5,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-admin&path=%2Fanalytics%2Fcategories",
                "wc-admin&path=%2Fanalytics%2Foverview",
                "Categories",
                6,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-admin&path=%2Fanalytics%2Fcoupons",
                "wc-admin&path=%2Fanalytics%2Foverview",
                "Coupons",
                7,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-admin&path=%2Fanalytics%2Ftaxes",
                "wc-admin&path=%2Fanalytics%2Foverview",
                "Taxes",
                8,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-admin&path=%2Fanalytics%2Fdownloads",
                "wc-admin&path=%2Fanalytics%2Foverview",
                "Downloads",
                9,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-admin&path=%2Fanalytics%2Fstock",
                "wc-admin&path=%2Fanalytics%2Foverview",
                "Stock",
                10,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-admin&path=%2Fanalytics%2Fsettings",
                "wc-admin&path=%2Fanalytics%2Foverview",
                "Settings",
                11,
                crate::admin_spa::handle_wc_admin_spa,
            ),
        ],
    );

    // 5. Marketing (pos 58) — real wc-admin React SPA
    register_top(
        cx,
        "wc-admin&path=%2Fmarketing",
        "Overview ‹ Marketing",
        "Marketing",
        "dashicons-megaphone",
        58,
        crate::admin_spa::handle_wc_admin_spa,
    );
    register_subs(
        cx,
        &[
            (
                "wc-admin&path=%2Fmarketing",
                "wc-admin&path=%2Fmarketing",
                "Overview",
                1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                "wc-coupons",
                "wc-admin&path=%2Fmarketing",
                "Coupons",
                2,
                crate::admin_classic_settings::handle_wc_coupons,
            ),
        ],
    );

    // Hidden backwards-compatible aliases (`position: -1`) for legacy `wprs-commerce-*` slugs
    // so existing links and tests keep routing cleanly without duplicating sidebar entries.
    register_subs(
        cx,
        &[
            (
                SLUG_OVERVIEW,
                "wc-admin",
                "Home",
                -1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                SLUG_ORDERS,
                "wc-admin",
                "Orders",
                -1,
                crate::admin_classic_orders::handle_wc_orders,
            ),
            (
                SLUG_CUSTOMERS,
                "wc-admin",
                "Customers",
                -1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                SLUG_SETTINGS,
                "wc-admin",
                "Settings",
                -1,
                crate::admin_classic_settings::handle_wc_settings,
            ),
            (
                SLUG_STATUS,
                "wc-admin",
                "Status",
                -1,
                crate::admin_classic_settings::handle_wc_status,
            ),
            (
                SLUG_PRODUCTS,
                "wc-products",
                "Products",
                -1,
                crate::admin_classic_products::handle_wc_products,
            ),
            (
                SLUG_PRODUCT_NEW,
                "wc-products",
                "Add Product",
                -1,
                crate::admin_classic_products::handle_wc_product_new,
            ),
            (
                SLUG_CATEGORIES,
                "wc-products",
                "Categories",
                -1,
                crate::admin_classic_settings::handle_wc_categories,
            ),
            (
                SLUG_TAGS,
                "wc-products",
                "Tags",
                -1,
                crate::admin_classic_settings::handle_wc_tags,
            ),
            (
                SLUG_ATTRIBUTES,
                "wc-products",
                "Attributes",
                -1,
                crate::admin_classic_settings::handle_wc_attributes,
            ),
            (
                SLUG_REVIEWS,
                "wc-products",
                "Reviews",
                -1,
                crate::admin_classic_settings::handle_wc_reviews,
            ),
            (
                SLUG_ANALYTICS,
                "wc-admin",
                "Analytics",
                -1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                SLUG_ANALYTICS_PRODUCTS,
                "wc-admin",
                "Analytics",
                -1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                SLUG_ANALYTICS_REVENUE,
                "wc-admin",
                "Analytics",
                -1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                SLUG_ANALYTICS_ORDERS,
                "wc-admin",
                "Analytics",
                -1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                SLUG_ANALYTICS_CATEGORIES,
                "wc-admin",
                "Analytics",
                -1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                SLUG_ANALYTICS_COUPONS,
                "wc-admin",
                "Analytics",
                -1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                SLUG_ANALYTICS_TAXES,
                "wc-admin",
                "Analytics",
                -1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                SLUG_ANALYTICS_STOCK,
                "wc-admin",
                "Analytics",
                -1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                SLUG_MARKETING,
                "wc-admin",
                "Marketing",
                -1,
                crate::admin_spa::handle_wc_admin_spa,
            ),
            (
                SLUG_COUPONS,
                "wc-admin",
                "Coupons",
                -1,
                crate::admin_classic_settings::handle_wc_coupons,
            ),
            (
                "wc-reports",
                "wc-admin",
                "Reports",
                -1,
                crate::admin_classic_settings::handle_wc_reports,
            ),
        ],
    );
}

fn check_admin_access<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> Result<(), AdminPageResponse> {
    if !crate::roles::can_manage_commerce(cx) {
        return Err(AdminPageResponse::Error {
            status: 403,
            message: "Sorry, you are not allowed to manage WPRS Commerce.".into(),
        });
    }
    if let Err(e) = ensure_schema(cx) {
        return Err(AdminPageResponse::Error {
            status: 500,
            message: format!("Commerce database error: {e}"),
        });
    }
    if req.is_post() {
        let sent = req.post_str("wprs_commerce_nonce").unwrap_or_default();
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

// --- Shared Modern WooCommerce 9.x Admin Styles, Sticky Header & Helpers ---

const WC_ADMIN_CSS: &str = r#"<style>
:root{
  --wc-purple:#7f54b3;
  --wc-purple-dark:#674399;
  --wc-purple-soft:#f6f0fa;
  --wc-purple-border:#d6c4ea;
  --wp-blue:#2271b1;
  --wp-blue-hover:#135e96;
  --wc-border:#e0e0e0;
  --wc-card-border:#c3c4c7;
  --wc-text:#1e1e1e;
  --wc-muted:#646970;
}
#wpcontent,#wpbody,#wpbody-content{overflow-x:clip}
.woocommerce-layout__header{
  position:sticky;top:32px;z-index:90;
  margin:-10px -20px 20px -20px;
  width:auto;max-width:none;box-sizing:border-box;
  background:#fff;
  border-bottom:1px solid var(--wc-border);
  padding:0 24px;
  height:60px;
  display:flex;align-items:center;justify-content:space-between;gap:16px;
}
.wc-header-left{display:flex;align-items:center;gap:8px;min-width:0}
.wc-header-title{
  margin:0;padding:0;font-size:14px;font-weight:600;color:#1e1e1e;
  display:flex;align-items:center;gap:6px;line-height:1.3;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;
}
.wc-header-title a{color:#757575;text-decoration:none;font-weight:400}
.wc-header-title a:hover{color:var(--wc-purple)}
.wc-crumb-sep{color:#949494;font-weight:400;margin:0 2px}
.wc-header-activity{display:flex;align-items:center;gap:2px;flex-shrink:0}
.wc-act-btn{
  position:relative;
  display:inline-flex;flex-direction:column;align-items:center;justify-content:center;gap:2px;
  min-width:58px;height:60px;padding:0 10px;
  font-size:11px;font-weight:500;color:#50575e;
  text-decoration:none;background:transparent;border:0;border-bottom:2px solid transparent;
  box-sizing:border-box;
  transition:background .12s ease,color .12s ease,border-color .12s ease;
}
.wc-act-btn svg{width:18px;height:18px;flex-shrink:0}
.wc-act-btn:hover{background:#f6f7f7;color:#1e1e1e}
.wc-act-btn.is-active{color:var(--wc-purple);border-bottom-color:var(--wc-purple);background:#fbf9fd}
.wc-act-dot{
  position:absolute;top:9px;right:12px;
  width:7px;height:7px;border-radius:50%;
  background:#cc1818;border:1.5px solid #fff;
}
.wc-act-dot.is-purple{background:var(--wc-purple)}
.wc-act-dot.is-warn{background:#dba617}
.wc-wrap{max-width:1420px;box-sizing:border-box}
.wc-wrap .button-primary{
  background:var(--wp-blue)!important;border-color:var(--wp-blue)!important;color:#fff!important;
  box-shadow:none!important;text-shadow:none!important;
}
.wc-wrap .button-primary:hover,.wc-wrap .button-primary:focus{
  background:var(--wp-blue-hover)!important;border-color:var(--wp-blue-hover)!important;color:#fff!important;
}
.wc-wrap input[type="text"],.wc-wrap input[type="email"],.wc-wrap input[type="url"],
.wc-wrap input[type="number"],.wc-wrap input[type="password"],.wc-wrap input[type="search"],
.wc-wrap input[type="date"],.wc-wrap select{
  min-height:30px;line-height:1.4;font-size:13px;
  border:1px solid #8c8f94;border-radius:4px;padding:3px 8px;
  box-sizing:border-box;background:#fff;color:#2c3338;
}
.wc-wrap input[type="color"]{
  height:30px;width:48px;padding:2px;border:1px solid #8c8f94;border-radius:4px;
  background:#fff;cursor:pointer;vertical-align:middle;box-sizing:border-box;
}
.wc-wrap textarea{
  font-size:13px;border:1px solid #8c8f94;border-radius:4px;padding:6px 8px;
  box-sizing:border-box;background:#fff;color:#2c3338;
}
.wc-wrap table.wp-list-table{max-width:100%;box-sizing:border-box}
.wc-page-head{display:flex;align-items:center;gap:10px;flex-wrap:wrap;margin:4px 0 12px}
.wc-page-head h1.wp-heading-inline{margin:0;padding:0;font-size:23px;font-weight:400;line-height:1.3;color:#1d2327}
.wc-page-head .page-title-action{top:0;margin:0}

/* WooCommerce 9.x Centered Home Container */
.wc-home-container{max-width:1032px;margin:0 auto}
.wc-home-lower-grid{display:grid;grid-template-columns:minmax(0,1.45fr) minmax(280px,1fr);gap:24px;align-items:start}

/* Unified WooCommerce Stats / Performance KPI Bar */
.wc-stats-card{
  background:#fff;border:1px solid var(--wc-border);border-radius:3px;
  margin-bottom:24px;overflow:hidden;
}
.wc-stats-card-head{
  padding:14px 20px;border-bottom:1px solid #f0f0f0;
  display:flex;align-items:center;justify-content:space-between;gap:12px;
}
.wc-stats-card-head h2{margin:0;font-size:15px;font-weight:600;color:#1e1e1e}
.wc-stats-bar{display:grid;grid-template-columns:repeat(4,minmax(0,1fr))}
.wc-stats-bar.cols-3{grid-template-columns:repeat(3,minmax(0,1fr))}
.wc-stats-bar.cols-5{grid-template-columns:repeat(5,minmax(0,1fr))}
.wc-stat-cell{
  display:block;text-decoration:none;padding:18px 20px;
  border-right:1px solid #f0f0f0;position:relative;
  background:#fff;transition:background .12s ease;
}
.wc-stat-cell:last-child{border-right:none}
.wc-stat-cell::after{
  content:"";position:absolute;left:0;right:0;bottom:0;height:3px;
  background:transparent;transition:background .15s ease;
}
.wc-stat-cell:hover{background:#f9f9fb}
.wc-stat-cell.is-active::after,.wc-stat-cell:hover::after{background:var(--wc-purple)}
.wc-stat-label{font-size:13px;color:#50575e;font-weight:500;margin-bottom:10px}
.wc-stat-row{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap}
.wc-stat-val{font-size:22px;font-weight:700;color:#1e1e1e;line-height:1.2;letter-spacing:-.01em}
.wc-stat-delta{
  display:inline-flex;align-items:center;padding:2px 7px;border-radius:3px;
  font-size:11.5px;font-weight:600;background:#f0f0f1;color:#50575e;
}
.wc-stat-delta.is-pos{background:#e7f5ec;color:#1d6f42}
.wc-stat-delta.is-neg{background:#fceaea;color:#a02222}
.wc-stat-sub{margin-top:6px;font-size:12px;color:#757575}

/* Home Checklist & Inbox & Store Management */
.wc-task-list{list-style:none;margin:0;padding:0}
.wc-task-item{
  display:flex;align-items:center;justify-content:space-between;gap:14px;
  padding:14px 20px;border-bottom:1px solid #f0f0f0;
  text-decoration:none;color:inherit;transition:background .12s ease;
}
.wc-task-item:hover{background:#fafafa}
.wc-task-item:last-child{border-bottom:none}
.wc-task-left{display:flex;align-items:center;gap:14px;min-width:0}
.wc-task-icon{
  width:28px;height:28px;border-radius:50%;flex-shrink:0;
  display:inline-flex;align-items:center;justify-content:center;font-size:12px;font-weight:700;
}
.wc-task-icon.is-done{background:var(--wc-purple);color:#fff}
.wc-task-icon.is-todo{background:#fff;color:#50575e;border:1.5px solid #c3c4c7}
.wc-task-title{font-size:13.5px;font-weight:600;color:#1e1e1e;margin:0 0 2px}
.wc-task-title.is-done{color:#757575;text-decoration:line-through;font-weight:500}
.wc-task-desc{font-size:12.5px;color:#757575;margin:0}
.wc-task-chev{color:#757575;font-size:18px;line-height:1;flex-shrink:0}
.wc-progress-bar{height:4px;background:#f0f0f1;border-radius:2px;overflow:hidden;margin-top:8px}
.wc-progress-fill{height:100%;background:var(--wc-purple);transition:width .2s ease}
.wc-progress-pill{font-size:12px;font-weight:600;color:#50575e}

.wc-inbox-item{padding:16px 20px;border-bottom:1px solid #f0f0f0}
.wc-inbox-item:last-child{border-bottom:none}
.wc-inbox-kicker{font-size:11px;text-transform:uppercase;letter-spacing:.04em;color:#757575;margin-bottom:4px}
.wc-inbox-title{font-size:14px;font-weight:600;color:#1e1e1e;margin:0 0 4px}
.wc-inbox-body{font-size:13px;color:#50575e;margin:0 0 12px;line-height:1.5}

.wc-mgmt-grid{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:1px;background:#f0f0f0}
.wc-mgmt-link{
  display:flex;align-items:center;gap:10px;padding:14px 16px;
  background:#fff;text-decoration:none;color:#1e1e1e;font-size:13px;font-weight:500;
  transition:background .12s ease,color .12s ease;
}
.wc-mgmt-link:hover{background:#f9f9fb;color:var(--wc-purple)}
.wc-mgmt-link .dashicons{color:#757575;font-size:18px;width:18px;height:18px}
.wc-mgmt-link:hover .dashicons{color:var(--wc-purple)}

/* Secondary compact metrics strip */
.wc-mini-stats{
  display:grid;grid-template-columns:repeat(auto-fit,minmax(140px,1fr));gap:12px;
  background:#fff;border:1px solid var(--wc-border);border-radius:3px;padding:12px 16px;margin-bottom:20px;
}
.wc-mini-stat .k{font-size:11px;text-transform:uppercase;letter-spacing:.04em;color:var(--wc-muted)}
.wc-mini-stat .v{font-size:16px;font-weight:600;color:var(--wc-text);margin-top:2px}

/* Exact WooCommerce Order Status Pills */
.order-status{
  display:inline-flex;align-items:center;
  line-height:2.1em;border-radius:4px;
  border-bottom:1px solid rgba(0,0,0,.06);
  padding:0 10px;font-size:12px;font-weight:600;white-space:nowrap;
  background:#e5e5e5;color:#777;
}
.order-status.status-processing,.order-status.status-active,.order-status.status-complete{background:#c6e1c6;color:#5b841b}
.order-status.status-completed,.order-status.status-in-progress{background:#c8d7e1;color:#2e4453}
.order-status.status-on-hold{background:#f8dda7;color:#94660c}
.order-status.status-pending,.order-status.status-cancelled,.order-status.status-canceled,.order-status.status-refunded,.order-status.status-expired{background:#e5e5e5;color:#777}
.order-status.status-failed{background:#eba3a3;color:#761919}

/* Stock status labels */
.wc-stock-in{color:#2c7a2c;font-weight:700}
.wc-stock-out{color:#a44;font-weight:700}
.wc-stock-backorder{color:#94660c;font-weight:700}

/* Cards, Grids, Poststuff 2-Column Layout */
.wc-home-grid{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:20px;align-items:start}
.wc-edit-grid{display:grid;grid-template-columns:minmax(0,72%) minmax(260px,28%);gap:20px;align-items:start;margin-top:12px}
.wc-tax-grid{display:grid;grid-template-columns:minmax(290px,35%) minmax(0,65%);gap:20px;align-items:start;margin-top:12px}
.wc-card,.wc-postbox{
  background:#fff;border:1px solid var(--wc-border);border-radius:3px;
  box-shadow:0 1px 1px rgba(0,0,0,.03);margin-bottom:20px;
}
.wc-card-header,.wc-postbox-header{
  padding:12px 16px;border-bottom:1px solid #ececec;
  display:flex;align-items:center;justify-content:space-between;gap:10px;
}
.wc-card-header h2,.wc-card-header h3,.wc-postbox-header h2,.wc-postbox-header h3{
  margin:0;font-size:14px;font-weight:600;color:#1e1e1e;line-height:1.4;
}
.wc-card-body,.wc-postbox-body{padding:16px}

/* Order Edit Screen */
.wc-order-subtitle{color:var(--wc-muted);font-size:13px;margin:4px 0 18px}
.wc-order-data-cols{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:22px}
.wc-order-col-head{
  display:flex;align-items:center;justify-content:space-between;gap:6px;
  margin:0 0 10px;padding-bottom:6px;border-bottom:1px solid #f0f0f1;
}
.wc-order-col-head h3{font-size:13.5px;font-weight:600;color:#1e1e1e;margin:0}
.wc-pencil-btn{
  border:0;background:transparent;color:#757575;cursor:pointer;
  padding:2px 5px;border-radius:3px;font-size:14px;line-height:1;
}
.wc-pencil-btn:hover{background:#f0f0f1;color:var(--wp-blue)}
.wc-order-col p{margin:0 0 9px;font-size:13px;line-height:1.5;color:#3c434a}
.wc-order-col .wc-field-lbl{display:block;font-size:12px;font-weight:600;color:#50575e;margin-bottom:3px}
.wc-order-inline-edit{display:none;margin-top:8px}
.wc-order-inline-edit.is-open{display:block}
.wc-order-totals{
  margin-left:auto;width:300px;max-width:100%;border-collapse:collapse;margin-top:10px;
}
.wc-order-totals td{padding:5px 8px;font-size:13px;text-align:right}
.wc-order-totals td:first-child{color:var(--wc-muted)}
.wc-order-totals tr.wc-total-row td{
  border-top:1px solid #dcdcde;padding-top:9px;font-size:14.5px;font-weight:700;color:#1e1e1e;
}
.wc-order-totals tr.wc-refund-row td{color:#b32d2e;font-weight:600}
.wc-order-items-footer{
  background:#f8f9fa;border-top:1px solid #e0e0e0;
  padding:12px 16px;display:flex;gap:8px;flex-wrap:wrap;align-items:center;justify-content:space-between;
}
.wc-inline-drawer{
  display:none;border-top:1px solid #e0e0e0;background:#fcfcfd;padding:14px 16px;
}
.wc-inline-drawer.is-open{display:block}

/* Authentic WooCommerce Order Notes Speech Bubbles (#efefef system, #d7cad2 private, #a7cedc customer) */
.wc-notes-list{list-style:none;margin:0;padding:0;max-height:420px;overflow-y:auto}
.wc-note-item{margin-bottom:16px}
.wc-note-bubble{
  background:#d7cad2;color:#2c2228;border-radius:2px;padding:10px 12px;
  font-size:12.5px;line-height:1.5;position:relative;word-wrap:break-word;
}
.wc-note-bubble::after{
  content:"";position:absolute;bottom:-9px;left:18px;
  border-width:9px 9px 0 0;border-style:solid;border-color:#d7cad2 transparent transparent transparent;
}
.wc-note-item.is-system .wc-note-bubble{background:#efefef;color:#2c3338}
.wc-note-item.is-system .wc-note-bubble::after{border-color:#efefef transparent transparent transparent}
.wc-note-item.is-customer .wc-note-bubble{background:#a7cedc;color:#113340}
.wc-note-item.is-customer .wc-note-bubble::after{border-color:#a7cedc transparent transparent transparent}
.wc-note-meta{margin-top:11px;font-size:11px;color:var(--wc-muted);padding-left:2px}

/* WordPress Classic Editor Toolbar + Product Data Metabox */
.wc-title-input{
  width:100%;font-size:22px;line-height:1.4;padding:8px 12px;
  border:1px solid #8c8f94;border-radius:3px;background:#fff;box-sizing:border-box;
  margin-bottom:6px;min-height:42px!important;
}
.wc-permalink-bar{font-size:12.5px;color:var(--wc-muted);margin-bottom:14px;display:flex;align-items:center;gap:6px;flex-wrap:wrap}
.wc-editor-head{
  display:flex;align-items:flex-end;justify-content:space-between;gap:8px;
  margin-bottom:0;
}
.wc-editor-tabs{display:flex;gap:4px}
.wc-editor-tab{
  padding:5px 10px;font-size:12px;font-weight:500;cursor:pointer;
  background:#ebebeb;color:#50575e;border:1px solid #dcdcde;border-bottom:0;
  border-radius:3px 3px 0 0;
}
.wc-editor-tab.is-active{background:#f6f7f7;color:#1d2327;font-weight:600;position:relative;top:1px}
.wc-editor-wrap{border:1px solid #c3c4c7;border-radius:0 0 3px 3px;background:#fff;margin-bottom:20px}
.wc-editor-toolbar{
  background:#f6f7f7;border-bottom:1px solid #dcdcde;padding:6px 8px;
  display:flex;align-items:center;gap:4px;flex-wrap:wrap;
}
.wc-qt-btn{
  padding:2px 8px;min-height:26px;font-size:12px;line-height:1.4;
  background:#fff;border:1px solid #c3c4c7;border-radius:3px;color:#2c3338;cursor:pointer;
}
.wc-qt-btn:hover{background:#f0f0f1;border-color:#8c8f94}
.wc-editor-wrap textarea{border:0!important;border-radius:0!important;width:100%;display:block;padding:12px;resize:vertical}

.wc-product-data-header{
  padding:10px 14px;border-bottom:1px solid #ececec;
  display:flex;align-items:center;gap:10px;flex-wrap:wrap;background:#fff;
}
.wc-product-data-header strong{font-size:14px;color:#1e1e1e}
.wc-product-data-header .wc-type-sep{color:#c3c4c7}
.wc-product-data-wrap{display:flex;min-height:290px}
.wc-product-tabs{
  width:20%;min-width:162px;margin:0;padding:0 0 12px;list-style:none;
  background:#fafafa;border-right:1px solid #eee;flex-shrink:0;
}
.wc-product-tabs li{margin:0;border-bottom:1px solid #eee;position:relative}
.wc-product-tabs button{
  width:100%;text-align:left;background:transparent;border:0;border-left:3px solid transparent;
  padding:10px 12px;font-size:13px;color:var(--wp-blue);cursor:pointer;
  display:flex;align-items:center;gap:8px;box-sizing:border-box;
}
.wc-product-tabs button:hover{background:#f0f0f1;color:var(--wp-blue-hover)}
.wc-product-tabs button.is-active{
  background:#fff;color:#555;font-weight:600;border-left-color:var(--wc-purple);
  margin-right:-1px;width:calc(100% + 1px);position:relative;z-index:2;
}
.wc-product-panels{flex:1;min-width:0;padding:14px 20px;background:#fff}
.wc-product-panel{display:none}
.wc-product-panel.is-active{display:block}
.wc-opt-group{border-bottom:1px solid #f0f0f1;padding-bottom:10px;margin-bottom:10px}
.wc-opt-group:last-child{border-bottom:none;margin-bottom:0;padding-bottom:0}
.wc-opt-row{display:flex;align-items:flex-start;gap:12px;margin:9px 0}
.wc-opt-row>label{width:170px;flex-shrink:0;font-size:13px;color:#3c434a;padding-top:5px;font-weight:500;display:flex;align-items:center;gap:5px}
.wc-opt-field{flex:1;min-width:0}
.wc-opt-field input[type="text"],.wc-opt-field input[type="number"],.wc-opt-field input[type="url"],.wc-opt-field select{
  height:30px;max-width:100%;
}
.wc-opt-desc{display:block;margin-top:4px;font-size:12px;color:var(--wc-muted)}
.wc-help-tip{
  display:inline-flex;align-items:center;justify-content:center;
  width:15px;height:15px;border-radius:50%;background:#646970;color:#fff;
  font-size:10px;font-weight:700;cursor:help;flex-shrink:0;line-height:1;
}

/* Publish & Category Sidebar Metaboxes */
.wc-pub-top{display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:12px}
.wc-pub-row{display:flex;align-items:center;gap:6px;font-size:12.5px;color:#3c434a;padding:5px 0}
.wc-pub-row .dashicons{color:#8c8f94;font-size:16px;width:16px;height:16px}
.wc-major-actions{
  background:#f6f7f7;border-top:1px solid #dcdcde;
  padding:10px 14px;display:flex;align-items:center;justify-content:space-between;gap:8px;
}
.wc-cat-tabs{display:flex;gap:4px;margin-bottom:0;padding-left:2px}
.wc-cat-tab{
  padding:4px 9px;font-size:12px;background:transparent;border:1px solid transparent;
  border-bottom:0;color:var(--wp-blue);cursor:pointer;border-radius:2px 2px 0 0;
}
.wc-cat-tab.is-active{background:#fff;border-color:#dcdcde;color:#1e1e1e;font-weight:600;position:relative;top:1px}
.wc-cat-checklist{
  max-height:200px;overflow-y:auto;border:1px solid #dcdcde;background:#fff;
  padding:8px 10px;border-radius:2px;margin-bottom:10px;
}
.wc-cat-checklist label{display:block;padding:3px 0;font-size:13px;cursor:pointer}
.wc-thumb-box{
  width:40px;height:40px;border-radius:3px;border:1px solid #e0e0e0;
  background:#f6f7f7;overflow:hidden;display:inline-flex;align-items:center;justify-content:center;
  color:#a7aaad;flex-shrink:0;
}
.wc-thumb-box.is-sm{width:38px;height:38px}
.wc-thumb-box img{width:100%;height:100%;object-fit:cover;display:block}
.wc-img-preview{
  width:100%;max-height:180px;object-fit:contain;border:1px solid #e0e0e0;
  border-radius:3px;background:#f6f7f7;margin-bottom:10px;display:block;
}

/* Native WP List Table, Tablenav & Hover Row Actions */
.wc-table-toolbar{display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap;margin:4px 0 8px}
.wc-tablenav{
  display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;
  margin:6px 0 10px;
}
.wc-tablenav-left{display:flex;align-items:center;gap:6px;flex-wrap:wrap}
.wc-displaying-num{font-size:12.5px;color:#646970;font-style:italic}
.wp-list-table .check-column{width:28px;padding:8px 0 0 8px;vertical-align:top}
.wp-list-table td.check-column{padding-top:10px}
.wp-list-table .row-actions{font-size:12px;color:#a7aaad;margin-top:3px;visibility:hidden}
.wp-list-table tr:hover .row-actions,.wp-list-table tr:focus-within .row-actions{visibility:visible}
.wp-list-table .row-actions a,.wp-list-table .row-actions button.button-link{
  text-decoration:none;font-size:12px;padding:0;border:0;background:none;cursor:pointer;color:var(--wp-blue);
}
.wp-list-table .row-actions .trash a,.wp-list-table .row-actions .trash button{color:#b32d2e}
.wc-eye-btn{
  display:inline-flex;align-items:center;justify-content:center;
  color:#757575;text-decoration:none;margin-left:6px;vertical-align:middle;
  padding:2px 4px;border-radius:3px;
}
.wc-eye-btn:hover{background:#f0f0f1;color:var(--wp-blue)}
.wc-sku-cell{white-space:nowrap;color:#50575e;font-size:12.5px}

/* Coupon Monospace Purple Badge */
.wc-coupon-code{
  display:inline-block;font-family:ui-monospace,SFMono-Regular,Menlo,Monaco,Consolas,monospace;
  font-size:12px;font-weight:700;letter-spacing:.03em;text-transform:uppercase;
  background:var(--wc-purple-soft);color:#5b3788;border:1px dashed var(--wc-purple);
  padding:2px 8px;border-radius:3px;
}

/* Settings Nav Tabs & Sub-links */
.woo-nav-tab-wrapper{margin:6px 0 14px;border-bottom:1px solid #c3c4c7}
.woo-nav-tab-wrapper .nav-tab-active,.woo-nav-tab-wrapper .nav-tab-active:hover{
  background:#f0f0f1;border-bottom:1px solid #f0f0f1;color:#1e1e1e;
}
.wc-subtabs{
  list-style:none;margin:0 0 18px;padding:0;display:flex;gap:6px;flex-wrap:wrap;font-size:13px;
}
.wc-subtabs li{display:inline-flex;align-items:center;gap:6px}
.wc-subtabs a{text-decoration:none;color:var(--wp-blue)}
.wc-subtabs a.current{color:#1e1e1e;font-weight:600}

/* WooCommerce Purple Toggle Switch & Payments Table */
.wc-switch{position:relative;display:inline-block;width:38px;height:20px;vertical-align:middle}
.wc-switch input{opacity:0;width:0;height:0;position:absolute}
.wc-slider{
  position:absolute;cursor:pointer;inset:0;background:#c3c4c7;border-radius:20px;
  transition:background .18s ease;
}
.wc-slider::before{
  content:"";position:absolute;height:14px;width:14px;left:3px;bottom:3px;
  background:#fff;border-radius:50%;transition:transform .18s ease;box-shadow:0 1px 2px rgba(0,0,0,.2);
}
.wc-switch input:checked + .wc-slider{background:var(--wc-purple)}
.wc-switch input:checked + .wc-slider::before{transform:translateX(18px)}
.wc-drag-grip{color:#a7aaad;font-size:15px;cursor:grab;user-select:none}
.wc-pay-config-row{display:none;background:#f9f9fb}
.wc-pay-config-row.is-open{display:table-row}
.wc-pay-config-box{padding:14px 18px;border-top:1px solid #ececec}
.wc-pay-config-grid{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:10px 18px}

/* WordPress-native Products Inline Quick Edit */
.wp-list-table.wc-products-table>tbody>tr.wc-prod-row:nth-of-type(4n+1){background:#f6f7f7}
.wp-list-table.wc-products-table>tbody>tr.wc-prod-row:nth-of-type(4n+3){background:#fff}
.wc-quick-edit-row{display:none;background:#f6f7f7!important}
.wc-quick-edit-row.is-open{display:table-row}
.wc-quick-edit-box{padding:14px 18px;border-top:1px solid #dcdcde;border-bottom:1px solid #dcdcde;background:#f6f7f7}
.wc-quick-edit-title{margin:0 0 10px;font-size:12px;font-weight:700;text-transform:uppercase;letter-spacing:.03em;color:#50575e}
.wc-quick-edit-grid{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:10px 16px}
.wc-quick-edit-field label{display:block;font-size:12px;font-weight:600;color:#3c434a;margin-bottom:3px}
.wc-quick-edit-field input[type="text"],.wc-quick-edit-field input[type="number"],.wc-quick-edit-field select{width:100%}
.wc-quick-edit-actions{display:flex;align-items:center;justify-content:space-between;gap:10px;margin-top:12px;padding-top:10px;border-top:1px solid #e2e4e7}

/* Email Preview Card */
.wc-email-preview-tabs{display:inline-flex;border:1px solid #dcdcde;border-radius:3px;overflow:hidden}
.wc-email-preview-tabs button{padding:4px 12px;font-size:12px;font-weight:500;background:#fff;color:#3c434a;border:0;border-right:1px solid #dcdcde;cursor:pointer}
.wc-email-preview-tabs button:last-child{border-right:0}
.wc-email-preview-tabs button.is-active{background:var(--wc-purple);color:#fff;font-weight:600}
.wc-email-preview-frame{width:100%;height:520px;border:1px solid #dcdcde;border-radius:3px;background:#f6f7f7;display:block}
.wc-email-plain-box{margin:0;padding:14px;background:#f6f7f7;border:1px solid #dcdcde;border-radius:3px;font-family:ui-monospace,SFMono-Regular,Menlo,Monaco,Consolas,monospace;font-size:12.5px;line-height:1.55;white-space:pre-wrap;word-break:break-word;max-height:520px;overflow-y:auto}

/* Analytics Filter Bar & Presets */
.wc-filter-bar{
  background:#fff;border:1px solid var(--wc-border);border-radius:3px;
  padding:12px 16px;margin-bottom:18px;
  display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap;
}
.wc-range-pills{display:inline-flex;border:1px solid #dcdcde;border-radius:3px;overflow:hidden}
.wc-range-pills a{
  padding:5px 11px;font-size:12.5px;text-decoration:none;color:#3c434a;background:#fff;
  border-right:1px solid #dcdcde;font-weight:500;
}
.wc-range-pills a:last-child{border-right:none}
.wc-range-pills a:hover{background:#f6f7f7;color:var(--wc-purple)}
.wc-range-pills a.is-active{background:var(--wc-purple);color:#fff;font-weight:600}
.wc-stars{color:#f0b849;letter-spacing:1px;font-size:13px}
.wc-status-ok{color:#1d6f42;font-weight:600}
.wc-status-warn{color:#94660c;font-weight:600}
.wc-term-chip{
  display:inline-block;padding:2px 7px;margin:2px 4px 2px 0;border-radius:3px;
  background:#f0f0f1;color:#2c3338;font-size:12px;
}

@media(max-width:1100px){
  .wc-stats-bar,.wc-stats-bar.cols-5{grid-template-columns:repeat(2,minmax(0,1fr))}
  .wc-home-grid,.wc-home-lower-grid,.wc-edit-grid,.wc-tax-grid{grid-template-columns:1fr}
  .wc-order-data-cols,.wc-quick-edit-grid,.wc-pay-config-grid{grid-template-columns:1fr}
}
@media(max-width:782px){
  .woocommerce-layout__header{top:46px;height:auto;padding:8px 14px;flex-wrap:wrap}
  .wc-act-btn{height:44px;min-width:48px}
  .wc-product-data-wrap{flex-direction:column}
  .wc-product-tabs{width:100%;border-right:none;border-bottom:1px solid #eee;display:flex;overflow-x:auto;padding:0}
  .wc-product-tabs li{border-bottom:none;border-right:1px solid #eee;flex-shrink:0}
  .wc-product-tabs button{border-left:0;border-bottom:3px solid transparent}
  .wc-product-tabs button.is-active{border-bottom-color:var(--wc-purple);margin-right:0;width:100%}
  .wc-opt-row{flex-direction:column;gap:4px}
  .wc-opt-row>label{width:auto;padding-top:0}
  .wc-wrap,.woocommerce-layout__main{max-width:100%;overflow-x:hidden;box-sizing:border-box}
  .wc-card{overflow-x:auto;max-width:100%}
}
@media(max-width:480px){
  .wc-stats-bar,.wc-stats-bar.cols-5{grid-template-columns:1fr}
}
</style>"#;

struct HeaderActivity {
    actionable_orders: i64,
    low_stock_count: usize,
    pending_reviews: usize,
}

fn load_header_activity<C: PluginHost>(cx: &mut C, settings: &CommerceSettings) -> HeaderActivity {
    let report = compute_sales_report(cx).unwrap_or_default();
    let actionable_orders = report.status_counts.get("processing").copied().unwrap_or(0)
        + report.status_counts.get("on-hold").copied().unwrap_or(0)
        + report.status_counts.get("pending").copied().unwrap_or(0);
    let low_stock_count = list_products(
        cx,
        &ProductFilter {
            per_page: 200,
            ..Default::default()
        },
    )
    .map(|p| {
        p.products
            .iter()
            .filter(|pr| {
                pr.stock_status == "outofstock"
                    || (pr.manage_stock && pr.stock_quantity <= settings.low_stock_threshold)
            })
            .count()
    })
    .unwrap_or(0);
    let pending_reviews = list_reviews(cx, None, None)
        .map(|revs| revs.iter().filter(|r| r.status != "approved").count())
        .unwrap_or(0);
    HeaderActivity {
        actionable_orders,
        low_stock_count,
        pending_reviews,
    }
}

/// Modern WooCommerce 9.x sticky top header bar (`woocommerce-layout__header`) with
/// crisp breadcrumb title and authentic right-hand Activity Panel icon buttons.
fn wc_admin_header<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    active_slug: &str,
    breadcrumbs: &[(&str, Option<&str>)],
) -> String {
    let act = load_header_activity(cx, settings);
    let mut out = String::with_capacity(WC_ADMIN_CSS.len() + 1800);
    out.push_str(WC_ADMIN_CSS);
    out.push_str("<div class=\"woocommerce-layout__header\"><div class=\"wc-header-left\"><h1 class=\"wc-header-title\">");
    for (idx, (label, href)) in breadcrumbs.iter().enumerate() {
        if idx > 0 {
            out.push_str("<span class=\"wc-crumb-sep\" aria-hidden=\"true\">/</span>");
        }
        if let Some(url) = href {
            let _ = write!(out, "<a href=\"{url}\">{}</a>", esc(label));
        } else {
            let _ = write!(out, "<span>{}</span>", esc(label));
        }
    }
    out.push_str("</h1></div><div class=\"wc-header-activity\">");

    let orders_cls = if active_slug == SLUG_ORDERS {
        "wc-act-btn is-active"
    } else {
        "wc-act-btn"
    };
    let stock_cls = if active_slug == SLUG_ANALYTICS_STOCK {
        "wc-act-btn is-active"
    } else {
        "wc-act-btn"
    };
    let reviews_cls = if active_slug == SLUG_REVIEWS {
        "wc-act-btn is-active"
    } else {
        "wc-act-btn"
    };

    let orders_dot = if act.actionable_orders > 0 {
        format!(
            "<span class=\"wc-act-dot is-purple\" title=\"{} order(s) needing attention\"></span>",
            act.actionable_orders
        )
    } else {
        String::new()
    };
    let stock_dot = if act.low_stock_count > 0 {
        format!(
            "<span class=\"wc-act-dot is-warn\" title=\"{} low/out of stock product(s)\"></span>",
            act.low_stock_count
        )
    } else {
        String::new()
    };
    let reviews_dot = if act.pending_reviews > 0 {
        format!(
            "<span class=\"wc-act-dot\" title=\"{} review(s) pending moderation\"></span>",
            act.pending_reviews
        )
    } else {
        String::new()
    };

    let _ = write!(
        out,
        "<a class=\"{orders_cls}\" href=\"admin.php?page={SLUG_ORDERS}\" title=\"Orders\">\
           <svg viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\">\
             <path d=\"M6 2L3 6v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V6l-3-4z\"/><line x1=\"3\" y1=\"6\" x2=\"21\" y2=\"6\"/><path d=\"M16 10a4 4 0 0 1-8 0\"/>\
           </svg>\
           <span>Orders</span>{orders_dot}\
         </a>\
         <a class=\"{stock_cls}\" href=\"admin.php?page={SLUG_ANALYTICS_STOCK}\" title=\"Stock\">\
           <svg viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\">\
             <path d=\"M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z\"/>\
             <polyline points=\"3.27 6.96 12 12.01 20.73 6.96\"/><line x1=\"12\" y1=\"22.08\" x2=\"12\" y2=\"12\"/>\
           </svg>\
           <span>Stock</span>{stock_dot}\
         </a>\
         <a class=\"{reviews_cls}\" href=\"admin.php?page={SLUG_REVIEWS}\" title=\"Reviews\">\
           <svg viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\">\
             <polygon points=\"12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2\"/>\
           </svg>\
           <span>Reviews</span>{reviews_dot}\
         </a>\
         <a class=\"wc-act-btn\" href=\"/shop/\" target=\"_blank\" rel=\"noopener\" title=\"View store\">\
           <svg viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\">\
             <path d=\"M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6\"/><polyline points=\"15 3 21 3 21 9\"/><line x1=\"10\" y1=\"14\" x2=\"21\" y2=\"3\"/>\
           </svg>\
           <span>View store</span>\
         </a>\
         </div></div>"
    );
    out
}

fn notice_html(notice: Option<(bool, String)>) -> String {
    match notice {
        Some((true, msg)) => format!(
            "<div class=\"notice notice-error is-dismissible\"><p>{}</p></div>",
            esc(&msg)
        ),
        Some((false, msg)) => format!(
            "<div class=\"notice notice-success is-dismissible\"><p>{}</p></div>",
            esc(&msg)
        ),
        None => String::new(),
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
        "active" => "Active",
        "expired" => "Expired",
        _ => "Unknown",
    }
}

fn render_status_pill(status: &str) -> String {
    let label = order_status_label(status);
    let shown = if label == "Unknown" { status } else { label };
    format!(
        "<mark class=\"order-status status-{}\"><span>{}</span></mark>",
        esc(status),
        esc(shown)
    )
}

fn render_action_status_pill(status: &str) -> String {
    let norm = status.trim().to_ascii_lowercase();
    let (cls, label) = match norm.as_str() {
        "pending" => ("pending", "Pending"),
        "in-progress" => ("in-progress", "In-Progress"),
        "complete" => ("complete", "Complete"),
        "failed" => ("failed", "Failed"),
        "canceled" | "cancelled" => ("canceled", "Canceled"),
        _ => (norm.as_str(), status),
    };
    format!(
        "<mark class=\"order-status status-{}\"><span>{}</span></mark>",
        esc(cls),
        esc(label)
    )
}

fn format_unix_ts(ts: i64) -> String {
    if ts <= 0 {
        return "—".into();
    }
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| ts.to_string())
}

fn format_recurrence(seconds: i64) -> String {
    if seconds <= 0 {
        return "Non-repeating".into();
    }
    if seconds % 86_400 == 0 {
        let days = seconds / 86_400;
        if days == 1 {
            "Every 24 hours".into()
        } else {
            format!("Every {days} days")
        }
    } else if seconds % 3_600 == 0 {
        let hrs = seconds / 3_600;
        if hrs == 1 {
            "Every 1 hour".into()
        } else {
            format!("Every {hrs} hours")
        }
    } else if seconds % 60 == 0 {
        let mins = seconds / 60;
        if mins == 1 {
            "Every 1 minute".into()
        } else {
            format!("Every {mins} minutes")
        }
    } else {
        format!("Every {seconds}s")
    }
}

fn normalize_tax_class_slug(raw: &str) -> String {
    let norm = raw.trim().to_ascii_lowercase();
    if norm == "standard" {
        String::new()
    } else {
        norm
    }
}

fn format_wc_date(raw: &str) -> (String, String) {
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
                _ => "",
            };
            if !month.is_empty() {
                let day = parts[2].trim_start_matches('0');
                let day = if day.is_empty() { "1" } else { day };
                let date_str = format!("{month} {day}, {}", parts[0]);
                let time_str = trimmed.get(11..16).map(str::to_owned).unwrap_or_default();
                return (date_str, time_str);
            }
        }
    }
    (trimmed.to_owned(), String::new())
}

fn format_order_origin(created_via: &str) -> &'static str {
    match created_via.trim().to_ascii_lowercase().as_str() {
        "store_api" | "store-api" | "blocks" => "Store API",
        "checkout" | "storefront" | "web" => "Web checkout",
        "rest" | "rest-api" | "rest_api" => "REST API",
        _ => "Direct",
    }
}

fn wc_help_tip(tip: &str) -> String {
    format!(
        "<span class=\"wc-help-tip\" title=\"{}\">?</span>",
        esc(tip)
    )
}

fn render_items_count(n: usize) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{n} items")
    }
}

const SVG_IMG_PLACEHOLDER: &str = "<svg width=\"18\" height=\"18\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><rect x=\"3\" y=\"3\" width=\"18\" height=\"18\" rx=\"2\" ry=\"2\"/><circle cx=\"8.5\" cy=\"8.5\" r=\"1.5\"/><polyline points=\"21 15 16 10 5 21\"/></svg>";

fn post_i64_list(req: &AdminPageRequest, name: &str) -> Option<Vec<i64>> {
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
            Some(ids)
        }
        Some(PhpValue::Int(n)) if *n > 0 => Some(vec![*n]),
        Some(PhpValue::String(b)) => {
            let s = String::from_utf8_lossy(b);
            let ids: Vec<i64> = s
                .split(',')
                .filter_map(|p| p.trim().parse::<i64>().ok())
                .filter(|&id| id > 0)
                .collect();
            Some(ids)
        }
        _ => None,
    }
}

fn format_address_block(addr: &crate::cart::Address) -> String {
    if addr.is_empty() {
        return "<span style=\"color:#8c8f94\">No address set.</span>".into();
    }
    let mut lines = Vec::new();
    let full = addr.full_name();
    if !full.is_empty() {
        lines.push(format!("<strong>{}</strong>", esc(&full)));
    }
    if !addr.company.trim().is_empty() {
        lines.push(esc(&addr.company));
    }
    if !addr.address_1.trim().is_empty() {
        lines.push(esc(&addr.address_1));
    }
    if !addr.address_2.trim().is_empty() {
        lines.push(esc(&addr.address_2));
    }
    let city_line = [addr.city.trim(), addr.state.trim(), addr.postcode.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if !city_line.is_empty() {
        lines.push(esc(&city_line));
    }
    if !addr.country.trim().is_empty() {
        lines.push(esc(&addr.country));
    }
    lines.join("<br>")
}

fn render_star_rating(rating: i32) -> String {
    let clamped = rating.clamp(0, 5) as usize;
    let filled = "★".repeat(clamped);
    let empty = "☆".repeat(5 - clamped);
    format!(
        "<span class=\"wc-stars\" title=\"{clamped} out of 5\">{filled}<span style=\"color:#c3c4c7\">{empty}</span></span>"
    )
}

fn chk(v: bool) -> &'static str {
    if v { " checked" } else { "" }
}

fn sel_eq(a: &str, b: &str) -> &'static str {
    if a == b { " selected" } else { "" }
}

// --- 1. Commerce Home / Overview Dashboard ---

fn handle_overview<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let mut notice: Option<(bool, String)> = None;
    if req.is_post() && req.post_str("action").as_deref() == Some("seed_sample") {
        match seed_sample_catalog(cx) {
            Ok(0) => {
                notice = Some((
                    false,
                    "Sample products already exist in the catalog.".into(),
                ))
            }
            Ok(n) => {
                notice = Some((
                    false,
                    format!("Seeded {n} sample products, 3 categories, and coupon WELCOME10."),
                ))
            }
            Err(e) => notice = Some((true, e)),
        }
    }

    let settings = load_settings(cx);
    let report = compute_sales_report(cx).unwrap_or_default();
    let products_page = list_products(
        cx,
        &ProductFilter {
            per_page: 200,
            ..Default::default()
        },
    )
    .unwrap_or(crate::catalog::ProductPage {
        products: Vec::new(),
        total: 0,
        page: 1,
        per_page: 200,
    });
    let low_stock_count = products_page
        .products
        .iter()
        .filter(|p| {
            p.stock_status == "outofstock"
                || (p.manage_stock && p.stock_quantity <= settings.low_stock_threshold)
        })
        .count();
    let digital_count = products_page
        .products
        .iter()
        .filter(|p| p.downloadable || p.product_type == ProductType::Digital)
        .count();
    let shipping_zones = list_shipping_zones(cx).unwrap_or_default();
    let tax_rates = list_tax_rates(cx).unwrap_or_default();
    let coupons_count = list_coupons(cx).map(|v| v.len()).unwrap_or(0);
    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);

    let active_gateways = crate::payments::enabled_gateways_with_custom(cx, &settings).len();
    let step_products_done = products_page.total > 0;
    let step_payments_done = active_gateways > 0;
    let step_shipping_done = !shipping_zones.is_empty() || !settings.shipping_enabled;
    let step_tax_done = !tax_rates.is_empty() || !settings.taxes_enabled;
    let step_customize_done = !settings.store_name.trim().is_empty();
    let step_marketing_done = coupons_count > 0;
    let done_count = [
        step_products_done,
        step_payments_done,
        step_shipping_done,
        step_tax_done,
        step_customize_done,
        step_marketing_done,
    ]
    .into_iter()
    .filter(|&b| b)
    .count();
    let pct_done = (done_count * 100) / 6;

    let header = wc_admin_header(cx, &settings, SLUG_OVERVIEW, &[("Home", None)]);

    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\"><div class=\"wc-home-container\">{}",
        notice_html(notice)
    );

    // 1. Things to do next / Store setup checklist
    let _ = write!(
        out,
        "<div class=\"wc-card\">\
           <div class=\"wc-card-header\" style=\"display:block\">\
             <div style=\"display:flex;align-items:center;justify-content:space-between;gap:12px\">\
               <h2>Things to do next</h2>\
               <span class=\"wc-progress-pill\">{done_count} of 6 completed</span>\
             </div>\
             <div class=\"wc-progress-bar\"><div class=\"wc-progress-fill\" style=\"width:{pct_done}%\"></div></div>\
           </div>\
           <div class=\"wc-task-list\">"
    );

    let render_task =
        |out: &mut String, idx: usize, done: bool, title: &str, desc: &str, href: &str| {
            let icon_html = if done {
                "<span class=\"wc-task-icon is-done\" aria-label=\"Completed\">&#10003;</span>"
                    .to_owned()
            } else {
                format!("<span class=\"wc-task-icon is-todo\">{idx}</span>")
            };
            let title_cls = if done {
                "wc-task-title is-done"
            } else {
                "wc-task-title"
            };
            let _ = write!(
                out,
                "<a class=\"wc-task-item\" href=\"{href}\">\
               <div class=\"wc-task-left\">{icon_html}\
                 <div><p class=\"{title_cls}\">{}</p><p class=\"wc-task-desc\">{}</p></div>\
               </div>\
               <span class=\"wc-task-chev\" aria-hidden=\"true\">&rsaquo;</span>\
             </a>",
                esc(title),
                esc(desc),
            );
        };

    render_task(
        &mut out,
        1,
        step_products_done,
        "Add your products",
        if step_products_done {
            "Your catalog is live. Add more physical, digital, or variable products."
        } else {
            "Start by adding physical, digital, or variable products."
        },
        &format!("admin.php?page={SLUG_PRODUCT_NEW}"),
    );
    render_task(
        &mut out,
        2,
        step_payments_done,
        "Set up payments",
        "Choose payment providers including Stripe, PayPal Orders v2, Bank Transfer, or Cash on Delivery.",
        &format!("admin.php?page={SLUG_SETTINGS}&amp;tab=payments"),
    );
    render_task(
        &mut out,
        3,
        step_shipping_done,
        "Set up shipping",
        "Configure shipping zones, flat rates, free shipping thresholds, and shipping classes.",
        &format!("admin.php?page={SLUG_SETTINGS}&amp;tab=shipping"),
    );
    render_task(
        &mut out,
        4,
        step_tax_done,
        "Set up tax",
        "Configure destination sales tax, VAT, or multi-class compound tax rates.",
        &format!("admin.php?page={SLUG_SETTINGS}&amp;tab=tax"),
    );
    render_task(
        &mut out,
        5,
        step_customize_done,
        "Customize store & currency",
        "Set your store address, currency formatting, multi-currency switcher, and theme wrapper.",
        &format!("admin.php?page={SLUG_SETTINGS}&amp;tab=general"),
    );
    render_task(
        &mut out,
        6,
        step_marketing_done,
        "Promote with coupons & marketing",
        "Create discount codes, review your product XML sitemap, or migrate legacy catalog data.",
        &format!("admin.php?page={SLUG_MARKETING}"),
    );
    out.push_str("</div>");

    if products_page.total == 0 {
        let _ = write!(
            out,
            "<div style=\"padding:14px 20px;background:#f6f0fa;border-top:1px solid #d6c4ea;display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap\">\
               <div style=\"font-size:13px;color:#3b2754\"><strong>Want sample data?</strong> Populate 5 demo products, 3 categories, and coupon <code>WELCOME10</code> in one click.</div>\
               <form method=\"post\" style=\"margin:0\">\
                 <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"action\" value=\"seed_sample\">\
                 <button type=\"submit\" class=\"button button-primary\">Seed Sample Store</button>\
               </form>\
             </div>",
            esc(&nonce)
        );
    }
    out.push_str("</div>");

    // 2. Unified Stats overview Card (4-col horizontal KPI bar with crisp vertical dividers)
    let sales_badge_cls = if report.total_sales_cents > 0 {
        "wc-stat-delta is-pos"
    } else {
        "wc-stat-delta"
    };
    let sales_badge_txt = if report.total_sales_cents > 0 {
        "Live"
    } else {
        "0%"
    };
    let net_badge_cls = if report.net_sales_cents > 0 {
        "wc-stat-delta is-pos"
    } else {
        "wc-stat-delta"
    };
    let net_badge_txt = if report.total_sales_cents > 0 {
        format!(
            "{}%",
            ((report.net_sales_cents * 100) / report.total_sales_cents.max(1)).clamp(0, 100)
        )
    } else {
        "0%".into()
    };
    let orders_badge_cls = if report.total_orders > 0 {
        "wc-stat-delta is-pos"
    } else {
        "wc-stat-delta"
    };
    let orders_badge_txt = if report.total_orders > 0 {
        "Active"
    } else {
        "0%"
    };
    let items_badge_cls = if report.total_items > 0 {
        "wc-stat-delta is-pos"
    } else {
        "wc-stat-delta"
    };
    let items_badge_txt = if report.total_items > 0 {
        format!("{} SKUs", products_page.total)
    } else {
        "0%".into()
    };

    let _ = write!(
        out,
        "<div class=\"wc-stats-card\">\
           <div class=\"wc-stats-card-head\">\
             <h2>Stats overview</h2>\
             <a href=\"admin.php?page={SLUG_ANALYTICS}\" style=\"text-decoration:none;font-size:13px;font-weight:500;color:#2271b1\">View detailed stats &rarr;</a>\
           </div>\
           <div class=\"wc-stats-bar\">\
             <a class=\"wc-stat-cell is-active\" href=\"admin.php?page={SLUG_ANALYTICS_REVENUE}\">\
               <div class=\"wc-stat-label\">Total sales</div>\
               <div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span><span class=\"{sales_badge_cls}\">{sales_badge_txt}</span></div>\
             </a>\
             <a class=\"wc-stat-cell\" href=\"admin.php?page={SLUG_ANALYTICS_REVENUE}\">\
               <div class=\"wc-stat-label\">Net sales</div>\
               <div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span><span class=\"{net_badge_cls}\">{net_badge_txt}</span></div>\
             </a>\
             <a class=\"wc-stat-cell\" href=\"admin.php?page={SLUG_ANALYTICS_ORDERS}\">\
               <div class=\"wc-stat-label\">Orders</div>\
               <div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span><span class=\"{orders_badge_cls}\">{orders_badge_txt}</span></div>\
             </a>\
             <a class=\"wc-stat-cell\" href=\"admin.php?page={SLUG_ANALYTICS_PRODUCTS}\">\
               <div class=\"wc-stat-label\">Products sold</div>\
               <div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span><span class=\"{items_badge_cls}\">{items_badge_txt}</span></div>\
             </a>\
           </div>\
         </div>",
        esc(&settings.format_price(report.total_sales_cents)),
        esc(&settings.format_price(report.net_sales_cents)),
        report.total_orders,
        report.total_items,
    );

    // 3. Lower 2-Column Layout: Left = Inbox feed, Right = Store management 2-col quick-links
    let proc_cnt = report.status_counts.get("processing").copied().unwrap_or(0);
    let hold_cnt = report.status_counts.get("on-hold").copied().unwrap_or(0);
    let pend_cnt = report.status_counts.get("pending").copied().unwrap_or(0);
    let actionable_total = proc_cnt + hold_cnt + pend_cnt;

    out.push_str("<div class=\"wc-home-lower-grid\">");

    // Left: Inbox Card
    out.push_str("<div class=\"wc-card\"><div class=\"wc-card-header\"><h2>Inbox</h2></div>");
    if actionable_total > 0 {
        let _ = write!(
            out,
            "<div class=\"wc-inbox-item\">\
               <div class=\"wc-inbox-kicker\">Orders</div>\
               <p class=\"wc-inbox-title\">{actionable_total} order{} ready for fulfillment</p>\
               <p class=\"wc-inbox-body\">You have {proc_cnt} processing, {hold_cnt} on hold, and {pend_cnt} pending payment order(s) waiting for action.</p>\
               <a class=\"button\" href=\"admin.php?page={SLUG_ORDERS}&amp;status=processing\">Review orders</a>\
             </div>",
            if actionable_total == 1 { "" } else { "s" }
        );
    } else {
        let _ = write!(
            out,
            "<div class=\"wc-inbox-item\">\
               <div class=\"wc-inbox-kicker\">Orders</div>\
               <p class=\"wc-inbox-title\">You&apos;re all caught up on orders</p>\
               <p class=\"wc-inbox-body\">New storefront and API orders will appear here when they are ready to fulfill.</p>\
               <a class=\"button\" href=\"admin.php?page={SLUG_ORDERS}\">View orders</a>\
             </div>"
        );
    }

    let _ = write!(
        out,
        "<div class=\"wc-inbox-item\">\
           <div class=\"wc-inbox-kicker\">Payments</div>\
           <p class=\"wc-inbox-title\">{active_gateways} payment method{} enabled</p>\
           <p class=\"wc-inbox-body\">Configure Stripe cards &amp; embedded checkout, PayPal Orders v2, Bank Transfer, or Cash on Delivery.</p>\
           <a class=\"button\" href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=payments\">Manage payments</a>\
         </div>",
        if active_gateways == 1 { "" } else { "s" },
    );

    if low_stock_count > 0 {
        let _ = write!(
            out,
            "<div class=\"wc-inbox-item\">\
               <div class=\"wc-inbox-kicker\">Inventory</div>\
               <p class=\"wc-inbox-title\">{low_stock_count} product{} low or out of stock</p>\
               <p class=\"wc-inbox-body\">Review your Stock report to restock items below your low stock threshold ({}).</p>\
               <a class=\"button\" href=\"admin.php?page={SLUG_ANALYTICS_STOCK}&amp;stock_filter=lowstock\">Check stock</a>\
             </div>",
            if low_stock_count == 1 { "" } else { "s" },
            settings.low_stock_threshold,
        );
    } else {
        let _ = write!(
            out,
            "<div class=\"wc-inbox-item\">\
               <div class=\"wc-inbox-kicker\">Catalog &amp; Downloads</div>\
               <p class=\"wc-inbox-title\">Inventory healthy &middot; {digital_count} digital product{} ready</p>\
               <p class=\"wc-inbox-body\">All tracked inventory is above threshold and tokenized digital delivery is active.</p>\
               <a class=\"button\" href=\"admin.php?page={SLUG_PRODUCTS}\">Manage products</a>\
             </div>",
            if digital_count == 1 { "" } else { "s" },
        );
    }

    let _ = write!(
        out,
        "<div class=\"wc-inbox-item\">\
           <div class=\"wc-inbox-kicker\">Discovery &amp; SEO</div>\
           <p class=\"wc-inbox-title\">Structured JSON-LD &amp; XML product sitemap active</p>\
           <p class=\"wc-inbox-body\">Your storefront automatically publishes Schema.org product metadata and an XML product sitemap for search engines.</p>\
           <a class=\"button\" href=\"/wp-sitemap-products-1.xml\" target=\"_blank\" rel=\"noopener\">View sitemap</a>\
         </div>\
         </div>"
    );

    // Right: Store Management 2-column quick-links grid
    let _ = write!(
        out,
        "<div class=\"wc-card\">\
           <div class=\"wc-card-header\"><h2>Store management</h2></div>\
           <div class=\"wc-mgmt-grid\">\
             <a class=\"wc-mgmt-link\" href=\"admin.php?page={SLUG_PRODUCTS}\"><span class=\"dashicons dashicons-archive\"></span><span>Products</span></a>\
             <a class=\"wc-mgmt-link\" href=\"admin.php?page={SLUG_MARKETING}\"><span class=\"dashicons dashicons-megaphone\"></span><span>Marketing</span></a>\
             <a class=\"wc-mgmt-link\" href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=payments\"><span class=\"dashicons dashicons-money-alt\"></span><span>Payments</span></a>\
             <a class=\"wc-mgmt-link\" href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=tax\"><span class=\"dashicons dashicons-calculator\"></span><span>Tax</span></a>\
             <a class=\"wc-mgmt-link\" href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=shipping\"><span class=\"dashicons dashicons-car\"></span><span>Shipping</span></a>\
             <a class=\"wc-mgmt-link\" href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=general\"><span class=\"dashicons dashicons-admin-settings\"></span><span>Store settings</span></a>\
             <a class=\"wc-mgmt-link\" href=\"admin.php?page={SLUG_STATUS}\"><span class=\"dashicons dashicons-heart\"></span><span>Status</span></a>\
             <a class=\"wc-mgmt-link\" href=\"/shop/\" target=\"_blank\" rel=\"noopener\"><span class=\"dashicons dashicons-store\"></span><span>View store</span></a>\
           </div>\
         </div>\
         </div></div></div>"
    );

    AdminPageResponse::Html(out)
}

// --- 2. HPOS Orders Management + Classic 2-Column Order Edit Screen ---

fn handle_orders<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    let mut detail_id = req
        .param_str("order_id")
        .or_else(|| req.param_str("id"))
        .and_then(|s| s.parse::<i64>().ok());

    if req.is_post() {
        let action = req.post_str("action").unwrap_or_default();
        if action == "bulk_orders" {
            let bulk = req.post_str("bulk_action").unwrap_or_default();
            let ids = post_i64_list(req, "order_ids").unwrap_or_default();
            if ids.is_empty() || bulk.is_empty() {
                notice = Some((
                    true,
                    "Select at least one order and a bulk action to apply.".into(),
                ));
            } else {
                let mut affected = 0usize;
                for oid in ids {
                    let ok = match bulk.as_str() {
                        "mark_processing" => {
                            update_order_status(cx, oid, "processing", None, "Admin").is_ok()
                        }
                        "mark_on-hold" => {
                            update_order_status(cx, oid, "on-hold", None, "Admin").is_ok()
                        }
                        "mark_completed" => {
                            update_order_status(cx, oid, "completed", None, "Admin").is_ok()
                        }
                        "mark_cancelled" => {
                            update_order_status(cx, oid, "cancelled", None, "Admin").is_ok()
                        }
                        "trash" => delete_order(cx, oid).unwrap_or(false),
                        _ => false,
                    };
                    if ok {
                        affected += 1;
                    }
                }
                detail_id = None;
                let msg = if bulk == "trash" {
                    format!("Deleted {affected} order(s).")
                } else {
                    let st = bulk.strip_prefix("mark_").unwrap_or(&bulk);
                    format!("Updated {affected} order(s) to {}.", order_status_label(st))
                };
                notice = Some((false, msg));
            }
        } else if let Some(oid) = detail_id {
            match action.as_str() {
                "delete_order" => match delete_order(cx, oid) {
                    Ok(true) => {
                        detail_id = None;
                        notice = Some((false, "Order moved to Trash and deleted.".into()));
                    }
                    Ok(false) => notice = Some((true, "Order not found.".into())),
                    Err(e) => notice = Some((true, e)),
                },
                "update_status" => {
                    let st = req.post_str("status").unwrap_or_default();
                    match update_order_status(cx, oid, &st, None, "Admin") {
                        Ok(_) => notice = Some((false, format!("Order status updated to '{st}'."))),
                        Err(e) => notice = Some((true, e)),
                    }
                }
                "run_order_action" => {
                    let sub_act = req.post_str("order_action").unwrap_or_default();
                    if let Ok(Some(ord)) = get_order(cx, oid) {
                        match sub_act.as_str() {
                            "email_invoice" => {
                                let sent =
                                    crate::emails::send_customer_invoice_email(cx, &ord, &settings);
                                let _ = add_order_note(
                                    cx,
                                    oid,
                                    "Admin",
                                    "Order invoice / details emailed to customer.",
                                    false,
                                );
                                notice = Some((
                                    false,
                                    if sent {
                                        "Order invoice / details emailed to customer.".into()
                                    } else {
                                        "Order invoice action ran (check customer email and Emails settings if not delivered).".into()
                                    },
                                ));
                            }
                            "resend_new_order" => {
                                crate::emails::send_new_order_admin_email(cx, &ord, &settings);
                                let _ = add_order_note(
                                    cx,
                                    oid,
                                    "Admin",
                                    "New order admin notification re-sent.",
                                    false,
                                );
                                notice = Some((
                                    false,
                                    "New order notification re-sent to store admin.".into(),
                                ));
                            }
                            "regenerate_downloads" => {
                                match crate::downloads::grant_downloads_for_order(cx, &ord) {
                                    Ok(granted) => {
                                        let _ = add_order_note(
                                            cx,
                                            oid,
                                            "Admin",
                                            &format!(
                                                "Download permissions regenerated ({} granted).",
                                                granted.len()
                                            ),
                                            false,
                                        );
                                        notice = Some((
                                            false,
                                            format!(
                                                "Download permissions regenerated ({} newly granted).",
                                                granted.len()
                                            ),
                                        ));
                                    }
                                    Err(e) => notice = Some((true, e)),
                                }
                            }
                            _ => {
                                notice = Some((true, "Please choose an order action first.".into()))
                            }
                        }
                    }
                }
                "add_note" => {
                    let note = req.post_str("note").unwrap_or_default();
                    let cust = matches!(
                        req.post_str("is_customer_note").as_deref(),
                        Some("1") | Some("true") | Some("customer")
                    );
                    match add_order_note(cx, oid, "Admin", &note, cust) {
                        Ok(_) => {
                            let emailed = if cust {
                                get_order(cx, oid).ok().flatten().is_some_and(|ord| {
                                    crate::emails::send_customer_note_email(
                                        cx, &ord, &note, &settings,
                                    )
                                })
                            } else {
                                false
                            };
                            notice = Some((
                                false,
                                if emailed {
                                    "Order note added and emailed to customer.".into()
                                } else {
                                    "Order note added.".into()
                                },
                            ));
                        }
                        Err(e) => notice = Some((true, e)),
                    }
                }
                "refund" => {
                    let amt = req
                        .post_str("refund_amount")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0);
                    let reason = req.post_str("refund_reason").unwrap_or_default();
                    let restock = req.post_str("restock_items").is_some();
                    let mut line_items = Vec::new();
                    if let Ok(Some(ord)) = get_order(cx, oid) {
                        for it in &ord.items {
                            let qty_key = format!("refund_qty_{}", it.id);
                            let rqty = req
                                .post_str(&qty_key)
                                .and_then(|s| s.parse::<i32>().ok())
                                .unwrap_or(0);
                            if rqty > 0 {
                                let clamped = rqty.min(it.quantity);
                                line_items.push(crate::orders::RefundLineItem {
                                    order_item_id: it.id,
                                    product_id: it.product_id,
                                    variation_id: it.variation_id,
                                    quantity: clamped,
                                    refund_total_cents: it
                                        .unit_price_cents
                                        .saturating_mul(i64::from(clamped)),
                                    refund_tax_cents: 0,
                                });
                            }
                        }
                    }
                    let res = if !line_items.is_empty() {
                        crate::orders::create_itemized_refund(
                            cx,
                            oid,
                            line_items,
                            if amt > 0 { Some(amt) } else { None },
                            &reason,
                            restock,
                        )
                    } else {
                        create_refund(cx, oid, amt, &reason, restock)
                    };
                    match res {
                        Ok(_) => notice = Some((false, "Refund recorded.".into())),
                        Err(e) => notice = Some((true, e)),
                    }
                }
                "add_order_item" => {
                    let pid = req
                        .post_str("add_product_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    let qty = req
                        .post_str("add_qty")
                        .and_then(|s| s.parse::<i32>().ok())
                        .unwrap_or(1)
                        .max(1);
                    let custom_price = req
                        .post_str("add_unit_price")
                        .filter(|s| !s.trim().is_empty())
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency));
                    match crate::orders::add_order_line_item(cx, oid, pid, 0, qty, custom_price) {
                        Ok(_) => notice = Some((false, "Line item added to order.".into())),
                        Err(e) => notice = Some((true, e)),
                    }
                }
                "remove_order_item" => {
                    let item_id = req
                        .post_str("item_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    match crate::orders::remove_order_line_item(cx, oid, item_id) {
                        Ok(_) => notice = Some((false, "Line item removed from order.".into())),
                        Err(e) => notice = Some((true, e)),
                    }
                }
                "edit_order_details" => {
                    if let Ok(Some(existing)) = get_order(cx, oid) {
                        let mut billing = existing.billing.clone();
                        if let Some(v) = req.post_str("billing_first_name") {
                            billing.first_name = v;
                        }
                        if let Some(v) = req.post_str("billing_last_name") {
                            billing.last_name = v;
                        }
                        if let Some(v) = req.post_str("billing_email") {
                            billing.email = v;
                        }
                        if let Some(v) = req.post_str("billing_phone") {
                            billing.phone = v;
                        }
                        if let Some(v) = req.post_str("billing_address_1") {
                            billing.address_1 = v;
                        }
                        if let Some(v) = req.post_str("billing_city") {
                            billing.city = v;
                        }
                        if let Some(v) = req.post_str("billing_state") {
                            billing.state = v;
                        }
                        if let Some(v) = req.post_str("billing_postcode") {
                            billing.postcode = v;
                        }
                        if let Some(v) = req.post_str("billing_country") {
                            billing.country = v.to_ascii_uppercase();
                        }
                        let mut shipping = existing.shipping.clone();
                        if let Some(v) = req.post_str("shipping_first_name") {
                            shipping.first_name = v;
                        }
                        if let Some(v) = req.post_str("shipping_last_name") {
                            shipping.last_name = v;
                        }
                        if let Some(v) = req.post_str("shipping_address_1") {
                            shipping.address_1 = v;
                        }
                        if let Some(v) = req.post_str("shipping_city") {
                            shipping.city = v;
                        }
                        if let Some(v) = req.post_str("shipping_state") {
                            shipping.state = v;
                        }
                        if let Some(v) = req.post_str("shipping_postcode") {
                            shipping.postcode = v;
                        }
                        if let Some(v) = req.post_str("shipping_country") {
                            shipping.country = v.to_ascii_uppercase();
                        }
                        let ship_c = req
                            .post_str("shipping_total")
                            .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                            .unwrap_or(existing.shipping_total_cents);
                        let disc_c = req
                            .post_str("discount_total")
                            .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                            .unwrap_or(existing.discount_total_cents);
                        let tax_c = req
                            .post_str("tax_total")
                            .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                            .unwrap_or(existing.tax_total_cents);
                        let pm = req
                            .post_str("payment_method")
                            .filter(|s| !s.is_empty())
                            .unwrap_or(existing.payment_method.clone());
                        let note = req
                            .post_str("customer_note")
                            .unwrap_or(existing.customer_note.clone());
                        match crate::orders::update_order_details(
                            cx, oid, billing, shipping, &pm, ship_c, disc_c, tax_c, &note,
                        ) {
                            Ok(_) => notice = Some((false, "Order details updated.".into())),
                            Err(e) => notice = Some((true, e)),
                        }
                    }
                }
                _ => {}
            }
        } else if action == "create_manual_order" {
            let billing = crate::cart::Address {
                first_name: req.post_str("billing_first_name").unwrap_or_default(),
                last_name: req.post_str("billing_last_name").unwrap_or_default(),
                email: req.post_str("billing_email").unwrap_or_default(),
                phone: req.post_str("billing_phone").unwrap_or_default(),
                address_1: req.post_str("billing_address_1").unwrap_or_default(),
                city: req.post_str("billing_city").unwrap_or_default(),
                state: req.post_str("billing_state").unwrap_or_default(),
                postcode: req.post_str("billing_postcode").unwrap_or_default(),
                country: req
                    .post_str("billing_country")
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| settings.store_country.clone()),
                ..Default::default()
            };
            let pid = req
                .post_str("product_id")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            let qty = req
                .post_str("quantity")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(1)
                .max(1);
            let status = req
                .post_str("status")
                .unwrap_or_else(|| "processing".into());
            let pm = req
                .post_str("payment_method")
                .unwrap_or_else(|| "cod".into());
            let items = if pid > 0 {
                vec![(pid, 0, qty)]
            } else {
                Vec::new()
            };
            match crate::orders::create_order_direct(
                cx,
                billing.clone(),
                billing,
                &pm,
                &status,
                items,
                &req.post_str("customer_note").unwrap_or_default(),
            ) {
                Ok(created) => {
                    detail_id = Some(created.id);
                    notice = Some((
                        false,
                        format!("Manual order {} created.", created.order_number),
                    ));
                }
                Err(e) => notice = Some((true, e)),
            }
        }
    }

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);

    // --- Manual Order Creation View ---
    if req.get_str("action").as_deref() == Some("new") && detail_id.is_none() {
        let header = wc_admin_header(
            cx,
            &settings,
            SLUG_ORDERS,
            &[
                ("Orders", Some("admin.php?page=wprs-commerce-orders")),
                ("Add new order", None),
            ],
        );
        let prods = list_products(
            cx,
            &ProductFilter {
                per_page: 100,
                ..Default::default()
            },
        )
        .map(|p| p.products)
        .unwrap_or_default();
        let mut prod_opts =
            String::from("<option value=\"0\">&mdash; Select a product &mdash;</option>");
        for pr in &prods {
            let _ = write!(
                prod_opts,
                "<option value=\"{}\">{} ({})</option>",
                pr.id,
                esc(&pr.name),
                esc(&settings.format_price(pr.active_price_cents()))
            );
        }
        let mut pm_opts = String::new();
        for gw in crate::payments::list_gateways_with_custom(cx, &settings) {
            let sel = sel_eq(&gw.id, "cod");
            let _ = write!(
                pm_opts,
                "<option value=\"{}\"{sel}>{}</option>",
                esc(&gw.id),
                esc(&gw.title)
            );
        }
        let out = format!(
            "{header}<div class=\"wrap wc-wrap\">\
             <div class=\"wc-page-head\">\
               <h1 class=\"wp-heading-inline\">Add new order</h1>\
               <a class=\"page-title-action\" href=\"admin.php?page={SLUG_ORDERS}\">&larr; All orders</a>\
             </div>{}\
             <form method=\"post\">\
               <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
               <input type=\"hidden\" name=\"action\" value=\"create_manual_order\">\
               <div id=\"poststuff\" class=\"wc-edit-grid\">\
                 <div>\
                   <div class=\"wc-postbox\">\
                     <div class=\"wc-postbox-header\"><h2>Order details</h2></div>\
                     <div class=\"wc-postbox-body\">\
                       <table class=\"form-table\" style=\"margin-top:0\">\
                         <tr><th>Customer</th><td>\
                           <input type=\"text\" name=\"billing_first_name\" placeholder=\"First name\" required> \
                           <input type=\"text\" name=\"billing_last_name\" placeholder=\"Last name\" required> \
                           <input type=\"email\" name=\"billing_email\" placeholder=\"Email address\" required> \
                           <input type=\"text\" name=\"billing_phone\" placeholder=\"Phone (optional)\" style=\"width:140px\">\
                         </td></tr>\
                         <tr><th>Billing address</th><td>\
                           <p style=\"margin-top:0\"><input type=\"text\" name=\"billing_address_1\" class=\"regular-text\" placeholder=\"Street address\"></p>\
                           <p><input type=\"text\" name=\"billing_city\" placeholder=\"City\"> \
                           <input type=\"text\" name=\"billing_state\" placeholder=\"State\" style=\"width:90px\"> \
                           <input type=\"text\" name=\"billing_postcode\" placeholder=\"Postcode\" style=\"width:100px\"> \
                           <input type=\"text\" name=\"billing_country\" value=\"{}\" style=\"width:64px\" maxlength=\"2\"></p>\
                         </td></tr>\
                         <tr><th>Initial line item</th><td>\
                           <select name=\"product_id\">{}</select> \
                           <label style=\"margin-left:8px\">Qty: <input type=\"number\" name=\"quantity\" value=\"1\" min=\"1\" style=\"width:70px\"></label>\
                           <p class=\"description\">You can add additional line items after the order is created.</p>\
                         </td></tr>\
                         <tr><th>Customer note</th><td><textarea name=\"customer_note\" rows=\"2\" class=\"large-text\" placeholder=\"Optional note from customer\"></textarea></td></tr>\
                       </table>\
                     </div>\
                   </div>\
                 </div>\
                 <div>\
                   <div class=\"wc-postbox\">\
                     <div class=\"wc-postbox-header\"><h2>Order actions</h2></div>\
                     <div class=\"wc-postbox-body\">\
                       <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Status</label>\
                         <select name=\"status\" style=\"width:100%\">\
                           <option value=\"processing\">Processing</option>\
                           <option value=\"pending\">Pending payment</option>\
                           <option value=\"on-hold\">On hold</option>\
                           <option value=\"completed\">Completed</option>\
                         </select></p>\
                       <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Payment method</label>\
                         <select name=\"payment_method\" style=\"width:100%\">{pm_opts}</select></p>\
                     </div>\
                     <div class=\"wc-major-actions\">\
                       <a href=\"admin.php?page={SLUG_ORDERS}\">Cancel</a>\
                       <button type=\"submit\" class=\"button button-primary\">Create</button>\
                     </div>\
                   </div>\
                 </div>\
               </div>\
             </form></div>",
            notice_html(notice),
            esc(&nonce),
            esc(&settings.store_country),
            prod_opts,
        );
        return AdminPageResponse::Html(out);
    }

    // --- Classic/HPOS 2-Column Single Order Edit View ---
    if let Some(oid) = detail_id
        && let Ok(Some(order)) = get_order(cx, oid)
    {
        let notes = list_order_notes(cx, oid).unwrap_or_default();
        let refunds = list_order_refunds(cx, oid).unwrap_or_default();
        let crumb_title = format!("Order {}", order.order_number);
        let header = wc_admin_header(
            cx,
            &settings,
            SLUG_ORDERS,
            &[
                ("Orders", Some("admin.php?page=wprs-commerce-orders")),
                (&crumb_title, None),
            ],
        );
        let mut out = format!(
            "{header}<div class=\"wrap wc-wrap\">\
             <div class=\"wc-page-head\">\
               <h1 class=\"wp-heading-inline\">Edit order</h1>\
               <a class=\"page-title-action\" href=\"admin.php?page={SLUG_ORDERS}&amp;action=new\">Add order</a>\
             </div>{}\
             <form id=\"wc-order-status-form\" method=\"post\" style=\"display:none\">\
               <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
               <input type=\"hidden\" name=\"action\" value=\"update_status\">\
               <input type=\"hidden\" name=\"order_id\" value=\"{}\">\
             </form>\
             <form id=\"wc-order-trash-form\" method=\"post\" style=\"display:none\">\
               <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
               <input type=\"hidden\" name=\"action\" value=\"delete_order\">\
               <input type=\"hidden\" name=\"order_id\" value=\"{}\">\
             </form>\
             <div id=\"poststuff\" class=\"wc-edit-grid\"><div>",
            notice_html(notice),
            esc(&nonce),
            order.id,
            esc(&nonce),
            order.id,
        );

        // Metabox 1: Order #N details (3-column General | Billing | Shipping with inline edit!)
        let pm_label = if order.payment_method_title.trim().is_empty() {
            if order.payment_method.trim().is_empty() {
                "Manual"
            } else {
                order.payment_method.as_str()
            }
        } else {
            order.payment_method_title.as_str()
        };
        let paid_meta = if !order.date_paid.trim().is_empty() {
            format!(" Paid on {}.", esc(&order.date_paid))
        } else {
            String::new()
        };
        let tx_meta = if !order.transaction_id.trim().is_empty() {
            format!(" (<code>{}</code>)", esc(&order.transaction_id))
        } else {
            String::new()
        };
        let shipping_addr_html = if order.shipping.is_empty() {
            format_address_block(&order.billing)
        } else {
            format_address_block(&order.shipping)
        };
        let shipping_method_label = if !order.shipping_method_title.trim().is_empty() {
            order.shipping_method_title.as_str()
        } else if !order.shipping_method.trim().is_empty() {
            order.shipping_method.as_str()
        } else {
            "Standard shipping"
        };

        let mut status_options = String::new();
        for st in VALID_ORDER_STATUSES {
            let sel = sel_eq(&order.status, st);
            let _ = write!(
                status_options,
                "<option value=\"{st}\"{sel}>{}</option>",
                esc(order_status_label(st))
            );
        }

        let cust_name = order.billing.full_name();
        let cust_display = if order.customer_id > 0 {
            format!(
                "{} (#{} – {})",
                if cust_name.is_empty() {
                    "Customer"
                } else {
                    cust_name.as_str()
                },
                order.customer_id,
                order.billing.email
            )
        } else if !cust_name.is_empty() {
            format!("{cust_name} (Guest)")
        } else {
            "Guest".into()
        };

        let _ = write!(
            out,
            "<div class=\"wc-postbox\">\
               <div class=\"wc-postbox-body\">\
                 <h2 style=\"margin:0;font-size:20px;font-weight:400;color:#1d2327\">Order #{} details</h2>\
                 <p class=\"wc-order-subtitle\">Payment via <strong>{}</strong>{}.{paid_meta} Order key: <code>{}</code>.</p>\
                 <div class=\"wc-order-data-cols\">\
                   <div class=\"wc-order-col\">\
                     <div class=\"wc-order-col-head\"><h3>General</h3></div>\
                     <p>\
                       <label class=\"wc-field-lbl\">Date created:</label>\
                       <input type=\"text\" value=\"{}\" readonly style=\"width:100%;background:#f6f7f7;color:#50575e\">\
                     </p>\
                     <p>\
                       <label class=\"wc-field-lbl\" for=\"wc-order-status\">Status:</label>\
                       <select id=\"wc-order-status\" name=\"status\" form=\"wc-order-status-form\" style=\"width:100%\">{status_options}</select>\
                     </p>\
                     <p>\
                       <label class=\"wc-field-lbl\">Customer:</label>\
                       <input type=\"text\" value=\"{}\" readonly style=\"width:100%;background:#f6f7f7;color:#50575e\">\
                     </p>\
                     {}\
                   </div>\
                   <div class=\"wc-order-col\">\
                     <div class=\"wc-order-col-head\">\
                       <h3>Billing</h3>\
                       <button type=\"button\" class=\"wc-pencil-btn\" title=\"Edit billing details\" onclick=\"var d=document.getElementById('wc-bill-edit'),v=document.getElementById('wc-bill-view');d.classList.toggle('is-open');v.style.display=d.classList.contains('is-open')?'none':'block';\">&#9998;</button>\
                     </div>\
                     <div id=\"wc-bill-view\">\
                       <p>{}</p>\
                       <p><strong>Email address:</strong><br><a href=\"mailto:{}\">{}</a></p>\
                       {}\
                     </div>\
                     <div id=\"wc-bill-edit\" class=\"wc-order-inline-edit\">\
                       <form method=\"post\">\
                         <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                         <input type=\"hidden\" name=\"action\" value=\"edit_order_details\">\
                         <input type=\"hidden\" name=\"order_id\" value=\"{}\">\
                         <p style=\"display:grid;grid-template-columns:1fr 1fr;gap:6px\">\
                           <input type=\"text\" name=\"billing_first_name\" value=\"{}\" placeholder=\"First name\">\
                           <input type=\"text\" name=\"billing_last_name\" value=\"{}\" placeholder=\"Last name\">\
                         </p>\
                         <p><input type=\"text\" name=\"billing_address_1\" value=\"{}\" placeholder=\"Address line 1\" style=\"width:100%\"></p>\
                         <p style=\"display:grid;grid-template-columns:1.2fr .7fr .9fr;gap:6px\">\
                           <input type=\"text\" name=\"billing_city\" value=\"{}\" placeholder=\"City\">\
                           <input type=\"text\" name=\"billing_state\" value=\"{}\" placeholder=\"State\">\
                           <input type=\"text\" name=\"billing_postcode\" value=\"{}\" placeholder=\"ZIP\">\
                         </p>\
                         <p><input type=\"text\" name=\"billing_country\" value=\"{}\" placeholder=\"Country (US)\" maxlength=\"2\" style=\"width:80px\"></p>\
                         <p><input type=\"email\" name=\"billing_email\" value=\"{}\" placeholder=\"Email\" style=\"width:100%\"></p>\
                         <p><input type=\"text\" name=\"billing_phone\" value=\"{}\" placeholder=\"Phone\" style=\"width:100%\"></p>\
                         <p><label class=\"wc-field-lbl\">Payment method:</label><input type=\"text\" name=\"payment_method\" value=\"{}\" style=\"width:100%\"></p>\
                         <p style=\"margin-bottom:0\"><button type=\"submit\" class=\"button button-primary button-small\">Save billing</button></p>\
                       </form>\
                     </div>\
                   </div>\
                   <div class=\"wc-order-col\">\
                     <div class=\"wc-order-col-head\">\
                       <h3>Shipping</h3>\
                       <button type=\"button\" class=\"wc-pencil-btn\" title=\"Edit shipping details\" onclick=\"var d=document.getElementById('wc-ship-edit'),v=document.getElementById('wc-ship-view');d.classList.toggle('is-open');v.style.display=d.classList.contains('is-open')?'none':'block';\">&#9998;</button>\
                     </div>\
                     <div id=\"wc-ship-view\">\
                       <p>{shipping_addr_html}</p>\
                       <p><strong>Shipping method:</strong><br>{}</p>\
                     </div>\
                     <div id=\"wc-ship-edit\" class=\"wc-order-inline-edit\">\
                       <form method=\"post\">\
                         <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                         <input type=\"hidden\" name=\"action\" value=\"edit_order_details\">\
                         <input type=\"hidden\" name=\"order_id\" value=\"{}\">\
                         <p style=\"display:grid;grid-template-columns:1fr 1fr;gap:6px\">\
                           <input type=\"text\" name=\"shipping_first_name\" value=\"{}\" placeholder=\"First name\">\
                           <input type=\"text\" name=\"shipping_last_name\" value=\"{}\" placeholder=\"Last name\">\
                         </p>\
                         <p><input type=\"text\" name=\"shipping_address_1\" value=\"{}\" placeholder=\"Address line 1\" style=\"width:100%\"></p>\
                         <p style=\"display:grid;grid-template-columns:1.2fr .7fr .9fr;gap:6px\">\
                           <input type=\"text\" name=\"shipping_city\" value=\"{}\" placeholder=\"City\">\
                           <input type=\"text\" name=\"shipping_state\" value=\"{}\" placeholder=\"State\">\
                           <input type=\"text\" name=\"shipping_postcode\" value=\"{}\" placeholder=\"ZIP\">\
                         </p>\
                         <p><input type=\"text\" name=\"shipping_country\" value=\"{}\" placeholder=\"Country (US)\" maxlength=\"2\" style=\"width:80px\"></p>\
                         <p style=\"display:grid;grid-template-columns:1fr 1fr 1fr;gap:6px\">\
                           <label><span class=\"wc-field-lbl\">Ship ({})</span><input type=\"text\" name=\"shipping_total\" value=\"{}\" style=\"width:100%\"></label>\
                           <label><span class=\"wc-field-lbl\">Disc ({})</span><input type=\"text\" name=\"discount_total\" value=\"{}\" style=\"width:100%\"></label>\
                           <label><span class=\"wc-field-lbl\">Tax ({})</span><input type=\"text\" name=\"tax_total\" value=\"{}\" style=\"width:100%\"></label>\
                         </p>\
                         <p><label class=\"wc-field-lbl\">Customer note:</label><input type=\"text\" name=\"customer_note\" value=\"{}\" style=\"width:100%\"></p>\
                         <p style=\"margin-bottom:0\"><button type=\"submit\" class=\"button button-primary button-small\">Save shipping</button></p>\
                       </form>\
                     </div>\
                   </div>\
                 </div>\
               </div>\
             </div>",
            esc(order.order_number.trim_start_matches('#')),
            esc(pm_label),
            tx_meta,
            esc(&order.order_key),
            esc(&order.created_at),
            esc(&cust_display),
            if order.customer_note.trim().is_empty() {
                String::new()
            } else {
                format!(
                    "<p><strong>Customer provided note:</strong><br><em>{}</em></p>",
                    esc(&order.customer_note)
                )
            },
            format_address_block(&order.billing),
            esc(&order.billing.email),
            esc(&order.billing.email),
            if order.billing.phone.trim().is_empty() {
                String::new()
            } else {
                format!(
                    "<p><strong>Phone:</strong><br>{}</p>",
                    esc(&order.billing.phone)
                )
            },
            esc(&nonce),
            order.id,
            esc(&order.billing.first_name),
            esc(&order.billing.last_name),
            esc(&order.billing.address_1),
            esc(&order.billing.city),
            esc(&order.billing.state),
            esc(&order.billing.postcode),
            esc(&order.billing.country),
            esc(&order.billing.email),
            esc(&order.billing.phone),
            esc(&order.payment_method),
            esc(shipping_method_label),
            esc(&nonce),
            order.id,
            esc(&order.shipping.first_name),
            esc(&order.shipping.last_name),
            esc(&order.shipping.address_1),
            esc(&order.shipping.city),
            esc(&order.shipping.state),
            esc(&order.shipping.postcode),
            esc(&order.shipping.country),
            esc(&settings.currency),
            esc(&cents_to_decimal_str(
                order.shipping_total_cents,
                &settings.currency
            )),
            esc(&settings.currency),
            esc(&cents_to_decimal_str(
                order.discount_total_cents,
                &settings.currency
            )),
            esc(&settings.currency),
            esc(&cents_to_decimal_str(
                order.tax_total_cents,
                &settings.currency
            )),
            esc(&order.customer_note),
        );

        // Metabox 2: Order Items + Product Thumbnails + Totals Summary + Clean Action Bar
        out.push_str(
            "<div class=\"wc-postbox\">\
               <div class=\"wc-postbox-header\"><h2>Order items</h2></div>\
               <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                 <thead><tr>\
                   <th style=\"width:48%\">Item</th>\
                   <th style=\"width:14%;text-align:right\">Cost</th>\
                   <th style=\"width:9%;text-align:center\">Qty</th>\
                   <th style=\"width:13%;text-align:right\">Total</th>\
                   <th style=\"width:10%;text-align:right\">Tax</th>\
                   <th style=\"width:6%\"></th>\
                 </tr></thead><tbody>",
        );
        for item in &order.items {
            let prod_thumb = if item.product_id > 0 {
                get_product(cx, item.product_id)
                    .ok()
                    .flatten()
                    .filter(|pr| !pr.image_url.trim().is_empty())
                    .map(|pr| {
                        format!(
                            "<span class=\"wc-thumb-box is-sm\"><img src=\"{}\" alt=\"\"></span>",
                            esc(&pr.image_url)
                        )
                    })
                    .unwrap_or_else(|| {
                        format!("<span class=\"wc-thumb-box is-sm\">{SVG_IMG_PLACEHOLDER}</span>")
                    })
            } else {
                format!("<span class=\"wc-thumb-box is-sm\">{SVG_IMG_PLACEHOLDER}</span>")
            };
            let sku_line = if item.sku.trim().is_empty() {
                String::new()
            } else {
                format!(
                    "<div style=\"font-size:11.5px;color:#646970;margin-top:2px\"><strong>SKU:</strong> {}</div>",
                    esc(&item.sku)
                )
            };
            let item_title_html = if item.product_id > 0 {
                format!(
                    "<a href=\"admin.php?page={SLUG_PRODUCTS}&amp;action=edit&amp;id={}\" style=\"font-weight:600;text-decoration:none\">{}</a>",
                    item.product_id,
                    esc(&item.name)
                )
            } else {
                format!("<strong>{}</strong>", esc(&item.name))
            };
            let _ = write!(
                out,
                "<tr>\
                   <td><div style=\"display:flex;align-items:center;gap:10px\">{prod_thumb}<div>{item_title_html}{sku_line}</div></div></td>\
                   <td style=\"text-align:right\">{}</td>\
                   <td style=\"text-align:center\">&times;&nbsp;{}</td>\
                   <td style=\"text-align:right\"><strong>{}</strong></td>\
                   <td style=\"text-align:right;color:#646970\">{}</td>\
                   <td style=\"text-align:right\">\
                     <form method=\"post\" style=\"display:inline\">\
                       <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                       <input type=\"hidden\" name=\"action\" value=\"remove_order_item\">\
                       <input type=\"hidden\" name=\"order_id\" value=\"{}\">\
                       <input type=\"hidden\" name=\"item_id\" value=\"{}\">\
                       <button type=\"submit\" class=\"button-link\" title=\"Remove item\" style=\"color:#a00;font-size:16px;text-decoration:none;cursor:pointer\">&times;</button>\
                     </form>\
                   </td>\
                 </tr>",
                esc(&settings.format_price(item.unit_price_cents)),
                item.quantity,
                esc(&settings.format_price(item.total_cents)),
                esc(&settings.format_price(item.tax_cents)),
                esc(&nonce),
                order.id,
                item.id,
            );
        }
        if order.items.is_empty() {
            out.push_str("<tr><td colspan=\"6\" style=\"color:#646970\">No line items on this order yet.</td></tr>");
        }
        for r in &refunds {
            let _ = write!(
                out,
                "<tr style=\"background:#fef2f2\">\
                   <td colspan=\"3\" style=\"color:#991b1b\"><strong>Refund #{}</strong> &mdash; {} <span style=\"color:#646970\">({})</span></td>\
                   <td style=\"text-align:right;color:#b32d2e\"><strong>-{}</strong></td>\
                   <td colspan=\"2\"></td>\
                 </tr>",
                r.id,
                if r.reason.trim().is_empty() {
                    "Refunded".into()
                } else {
                    esc(&r.reason)
                },
                esc(&r.created_at),
                esc(&settings.format_price(r.amount_cents)),
            );
        }
        out.push_str("</tbody></table>");

        // Coupons + Totals summary
        out.push_str("<div class=\"wc-postbox-body\" style=\"display:flex;justify-content:space-between;align-items:flex-end;gap:16px;flex-wrap:wrap\">");
        if !order.coupons.is_empty() {
            out.push_str("<div><div style=\"font-size:12px;color:#646970;margin-bottom:6px\">Coupon(s):</div><div style=\"display:flex;gap:6px;flex-wrap:wrap\">");
            for code in &order.coupons {
                let _ = write!(out, "<span class=\"wc-coupon-code\">{}</span>", esc(code));
            }
            out.push_str("</div></div>");
        } else {
            out.push_str("<div></div>");
        }
        let _ = write!(
            out,
            "<table class=\"wc-order-totals\">\
               <tr><td>Items Subtotal:</td><td>{}</td></tr>\
               <tr><td>Coupon(s):</td><td>-{}</td></tr>\
               <tr><td>Shipping:</td><td>{}</td></tr>\
               <tr><td>Tax:</td><td>{}</td></tr>\
               <tr class=\"wc-total-row\"><td>Order Total:</td><td>{}</td></tr>",
            esc(&settings.format_price(order.subtotal_cents)),
            esc(&settings.format_price(order.discount_total_cents)),
            esc(&settings.format_price(order.shipping_total_cents)),
            esc(&settings.format_price(order.tax_total_cents)),
            esc(&settings.format_price(order.total_cents)),
        );
        if order.refunded_total_cents > 0 {
            let _ = write!(
                out,
                "<tr class=\"wc-refund-row\"><td>Refunded:</td><td>-{}</td></tr>\
                 <tr class=\"wc-total-row\"><td>Net Payment:</td><td>{}</td></tr>",
                esc(&settings.format_price(order.refunded_total_cents)),
                esc(&settings.format_price(order.refundable_cents())),
            );
        }
        out.push_str("</table></div>");

        // Clean bottom action bar (Add item(s), Refund) + toggleable inline drawers
        let all_prods = list_products(
            cx,
            &ProductFilter {
                per_page: 100,
                ..Default::default()
            },
        )
        .map(|p| p.products)
        .unwrap_or_default();
        let mut add_item_opts = String::new();
        for pr in &all_prods {
            let _ = write!(
                add_item_opts,
                "<option value=\"{}\">{} ({})</option>",
                pr.id,
                esc(&pr.name),
                esc(&settings.format_price(pr.active_price_cents()))
            );
        }
        out.push_str("<div class=\"wc-order-items-footer\"><div style=\"display:flex;gap:8px;flex-wrap:wrap\">\
            <button type=\"button\" class=\"button\" onclick=\"document.getElementById('wc-add-item-drawer').classList.toggle('is-open')\">Add item(s)</button>");
        if order.refundable_cents() > 0 {
            out.push_str("<button type=\"button\" class=\"button\" onclick=\"document.getElementById('wc-refund-drawer').classList.toggle('is-open')\">Refund</button>");
        }
        out.push_str("</div><span style=\"font-size:12px;color:#646970\">This order is editable.</span></div>");

        let _ = write!(
            out,
            "<div id=\"wc-add-item-drawer\" class=\"wc-inline-drawer\">\
               <form method=\"post\" style=\"display:flex;gap:8px;flex-wrap:wrap;align-items:center\">\
                 <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"action\" value=\"add_order_item\">\
                 <input type=\"hidden\" name=\"order_id\" value=\"{}\">\
                 <select name=\"add_product_id\">{add_item_opts}</select>\
                 <label>Qty: <input type=\"number\" name=\"add_qty\" value=\"1\" min=\"1\" style=\"width:66px\"></label>\
                 <input type=\"text\" name=\"add_unit_price\" placeholder=\"Custom price (optional)\" style=\"width:155px\">\
                 <button type=\"submit\" class=\"button button-primary\">Add</button>\
               </form>\
             </div>",
            esc(&nonce),
            order.id,
        );

        if order.refundable_cents() > 0 {
            let mut item_refund_rows = String::new();
            for item in &order.items {
                let _ = write!(
                    item_refund_rows,
                    "<tr>\
                       <td><strong>{}</strong></td>\
                       <td style=\"text-align:right\">{}</td>\
                       <td style=\"text-align:center\">{}</td>\
                       <td style=\"text-align:center\"><input type=\"number\" name=\"refund_qty_{}\" value=\"0\" min=\"0\" max=\"{}\" style=\"width:68px\"></td>\
                     </tr>",
                    esc(&item.name),
                    esc(&settings.format_price(item.unit_price_cents)),
                    item.quantity,
                    item.id,
                    item.quantity,
                );
            }
            let _ = write!(
                out,
                "<div id=\"wc-refund-drawer\" class=\"wc-inline-drawer\">\
                   <form method=\"post\">\
                     <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                     <input type=\"hidden\" name=\"action\" value=\"refund\">\
                     <input type=\"hidden\" name=\"order_id\" value=\"{}\">\
                     <table class=\"wp-list-table widefat fixed striped\" style=\"margin-bottom:12px\">\
                       <thead><tr><th>Item</th><th style=\"text-align:right\">Unit Cost</th><th style=\"text-align:center\">Purchased</th><th style=\"text-align:center\">Refund Qty</th></tr></thead>\
                       <tbody>{item_refund_rows}</tbody>\
                     </table>\
                     <table class=\"form-table\" style=\"margin:0\">\
                       <tr><th style=\"padding:6px 0\">Refund amount ({})</th><td style=\"padding:6px 0\">\
                         <input type=\"text\" name=\"refund_amount\" placeholder=\"{}\" style=\"width:140px\">\
                         <span class=\"description\" style=\"margin-left:8px\">Available: {} (leave blank to auto-compute from qty)</span>\
                       </td></tr>\
                       <tr><th style=\"padding:6px 0\">Reason for refund</th><td style=\"padding:6px 0\">\
                         <input type=\"text\" name=\"refund_reason\" class=\"regular-text\" placeholder=\"Optional reason shown in refund history\">\
                       </td></tr>\
                       <tr><th style=\"padding:6px 0\">Restock</th><td style=\"padding:6px 0\">\
                         <label><input type=\"checkbox\" name=\"restock_items\" value=\"1\" checked> Restock refunded items</label>\
                       </td></tr>\
                     </table>\
                     <p style=\"margin:12px 0 0\"><button type=\"submit\" class=\"button button-primary\">Issue Refund</button></p>\
                   </form>\
                 </div>",
                esc(&nonce),
                order.id,
                esc(&settings.currency),
                esc(&cents_to_decimal_str(
                    order.refundable_cents(),
                    &settings.currency
                )),
                esc(&settings.format_price(order.refundable_cents())),
            );
        }
        out.push_str("</div></div>");

        // --- Right Sidebar: Order Actions + Order Attribution + Order Notes Speech Bubbles ---
        out.push_str("<div>");

        let _ = write!(
            out,
            "<div class=\"wc-postbox\">\
               <div class=\"wc-postbox-header\"><h2>Order actions</h2></div>\
               <div class=\"wc-postbox-body\">\
                 <form method=\"post\" style=\"display:flex;gap:6px;align-items:center\">\
                   <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                   <input type=\"hidden\" name=\"action\" value=\"run_order_action\">\
                   <input type=\"hidden\" name=\"order_id\" value=\"{}\">\
                   <select name=\"order_action\" style=\"flex:1;min-width:0\">\
                     <option value=\"\">Choose an action…</option>\
                     <option value=\"email_invoice\">Email invoice / order details to customer</option>\
                     <option value=\"resend_new_order\">Resend new order notification</option>\
                     <option value=\"regenerate_downloads\">Regenerate download permissions</option>\
                   </select>\
                   <button type=\"submit\" class=\"button\" title=\"Apply action\" style=\"padding:0 10px\">&rsaquo;</button>\
                 </form>\
               </div>\
               <div class=\"wc-major-actions\">\
                 <button type=\"submit\" form=\"wc-order-trash-form\" class=\"button-link\" style=\"color:#b32d2e;text-decoration:none;font-size:12.5px;cursor:pointer\" onclick=\"return confirm('Delete this order permanently?')\">Move to Trash</button>\
                 <button type=\"submit\" form=\"wc-order-status-form\" class=\"button button-primary\">Update</button>\
               </div>\
             </div>",
            esc(&nonce),
            order.id,
        );

        // Order Attribution Metabox (WooCommerce 9.x HPOS)
        let origin_label = format_order_origin(&order.created_via);
        let _ = write!(
            out,
            "<div class=\"wc-postbox\">\
               <div class=\"wc-postbox-header\"><h2>Order attribution</h2></div>\
               <div class=\"wc-postbox-body\" style=\"font-size:13px\">\
                 <p style=\"margin:0 0 8px\"><span style=\"color:#646970;display:block;font-size:12px\">Origin</span><strong>{origin_label}</strong></p>\
                 <p style=\"margin:0\"><span style=\"color:#646970;display:block;font-size:12px\">Created via</span><code>{}</code></p>\
               </div>\
             </div>",
            esc(if order.created_via.trim().is_empty() {
                "direct"
            } else {
                order.created_via.as_str()
            })
        );

        // Order Notes Speech-Bubble Metabox (#efefef system, #d7cad2 private, #a7cedc customer)
        out.push_str(
            "<div class=\"wc-postbox\">\
               <div class=\"wc-postbox-header\"><h2>Order notes</h2></div>\
               <div class=\"wc-postbox-body\">",
        );
        if notes.is_empty() {
            out.push_str("<p style=\"color:#646970;margin-top:0\">There are no notes yet.</p>");
        } else {
            out.push_str("<ul class=\"wc-notes-list\">");
            for n in &notes {
                let note_cls = if n.is_customer_note {
                    "wc-note-item is-customer"
                } else if n.author.eq_ignore_ascii_case("system")
                    || n.author.eq_ignore_ascii_case("wprs commerce")
                    || n.author.eq_ignore_ascii_case("woocommerce")
                {
                    "wc-note-item is-system"
                } else {
                    "wc-note-item"
                };
                let visibility = if n.is_customer_note {
                    " &middot; Note to customer"
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "<li class=\"{note_cls}\">\
                       <div class=\"wc-note-bubble\">{}</div>\
                       <div class=\"wc-note-meta\">added on {} by <strong>{}</strong>{visibility}</div>\
                     </li>",
                    esc(&n.note),
                    esc(&n.created_at),
                    esc(&n.author),
                );
            }
            out.push_str("</ul>");
        }
        let _ = write!(
            out,
            "<hr style=\"border:0;border-top:1px solid #dcdcde;margin:14px -16px\">\
             <form method=\"post\">\
               <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
               <input type=\"hidden\" name=\"action\" value=\"add_note\">\
               <input type=\"hidden\" name=\"order_id\" value=\"{}\">\
               <p style=\"margin:0 0 8px\"><label for=\"wc-add-note\" style=\"font-weight:600;font-size:12.5px\">Add note</label></p>\
               <textarea id=\"wc-add-note\" name=\"note\" rows=\"3\" style=\"width:100%;margin-bottom:8px\" placeholder=\"Add a private or customer-facing note…\" required></textarea>\
               <div style=\"display:flex;gap:8px;align-items:center\">\
                 <select name=\"is_customer_note\" style=\"flex:1\">\
                   <option value=\"\">Private note</option>\
                   <option value=\"1\">Note to customer</option>\
                 </select>\
                 <button type=\"submit\" class=\"button\">Add</button>\
               </div>\
             </form>\
             </div></div></div></div></div>",
            esc(&nonce),
            order.id,
        );
        return AdminPageResponse::Html(out);
    }

    // --- HPOS Orders List View ---
    let status_filter = req.get_str("status").filter(|s| !s.trim().is_empty());
    let search = req.get_str("s").unwrap_or_default();
    let report = compute_sales_report(cx).unwrap_or_default();
    let total_all: i64 = report.status_counts.values().sum();
    let res = list_orders(
        cx,
        &OrderFilter {
            status: status_filter.clone(),
            search: (!search.is_empty()).then(|| search.clone()),
            per_page: 50,
            ..Default::default()
        },
    )
    .unwrap_or(crate::orders::OrderPage {
        orders: Vec::new(),
        total: 0,
        page: 1,
        per_page: 50,
    });

    let header = wc_admin_header(cx, &settings, SLUG_ORDERS, &[("Orders", None)]);
    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\">\
         <div class=\"wc-page-head\">\
           <h1 class=\"wp-heading-inline\">Orders</h1>\
           <a class=\"page-title-action\" href=\"admin.php?page={SLUG_ORDERS}&amp;action=new\">Add order</a>\
         </div>{}",
        notice_html(notice)
    );

    // .subsubsub Status Filter Bar + Search orders box
    out.push_str("<div class=\"wc-table-toolbar\"><ul class=\"subsubsub\" style=\"margin:0\">");
    let all_cls = if status_filter.is_none() {
        " class=\"current\""
    } else {
        ""
    };
    let _ = write!(
        out,
        "<li><a href=\"admin.php?page={SLUG_ORDERS}\"{all_cls}>All <span class=\"count\">({total_all})</span></a></li>"
    );
    let ordered_filters = [
        "processing",
        "on-hold",
        "completed",
        "pending",
        "cancelled",
        "refunded",
        "failed",
    ];
    for st in ordered_filters {
        let cnt = report.status_counts.get(st).copied().unwrap_or(0);
        let cls = if status_filter.as_deref() == Some(st) {
            " class=\"current\""
        } else {
            ""
        };
        let _ = write!(
            out,
            " | <li><a href=\"admin.php?page={SLUG_ORDERS}&amp;status={st}\"{cls}>{} <span class=\"count\">({cnt})</span></a></li>",
            esc(order_status_label(st))
        );
    }
    let items_label = render_items_count(res.orders.len());
    let _ = write!(
        out,
        "</ul>\
         <form method=\"get\" class=\"search-box\" style=\"margin:0;display:flex;gap:6px;align-items:center\">\
           <input type=\"hidden\" name=\"page\" value=\"{SLUG_ORDERS}\">\
           <input type=\"search\" name=\"s\" value=\"{}\" placeholder=\"Search orders…\">\
           <button type=\"submit\" class=\"button\">Search orders</button>\
         </form></div>\
         <form id=\"wc-orders-bulk-form\" method=\"post\">\
           <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
           <input type=\"hidden\" name=\"action\" value=\"bulk_orders\">\
           <div class=\"tablenav top wc-tablenav\">\
             <div class=\"wc-tablenav-left\">\
               <select name=\"bulk_action\">\
                 <option value=\"\">Bulk actions</option>\
                 <option value=\"mark_processing\">Change status to processing</option>\
                 <option value=\"mark_on-hold\">Change status to on-hold</option>\
                 <option value=\"mark_completed\">Change status to completed</option>\
                 <option value=\"mark_cancelled\">Change status to cancelled</option>\
                 <option value=\"trash\">Move to Trash</option>\
               </select>\
               <button type=\"submit\" class=\"button action\">Apply</button>\
             </div>\
             <div class=\"tablenav-pages one-page\"><span class=\"wc-displaying-num\">{items_label}</span></div>\
           </div>\
           <table class=\"wp-list-table widefat fixed striped table-view-list orders\">\
             <thead><tr>\
               <th class=\"manage-column column-cb check-column\"><input type=\"checkbox\" aria-label=\"Select all orders\" onclick=\"document.querySelectorAll('.wc-order-cb').forEach(function(cb){{cb.checked=this.checked;}},this)\"></th>\
               <th style=\"width:25%\">Order</th>\
               <th style=\"width:15%\">Date</th>\
               <th style=\"width:14%\">Status</th>\
               <th style=\"width:24%\">Billing</th>\
               <th style=\"width:12%;text-align:right\">Total</th>\
               <th style=\"width:10%\">Origin</th>\
             </tr></thead><tbody>",
        esc(&search),
        esc(&nonce),
    );
    for o in &res.orders {
        let full_name = o.billing.full_name();
        let display_name = if full_name.is_empty() {
            o.customer_email.as_str()
        } else {
            full_name.as_str()
        };
        let billing_loc = [
            o.billing.address_1.trim(),
            o.billing.city.trim(),
            o.billing.state.trim(),
            o.billing.country.trim(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
        let billing_primary = if billing_loc.is_empty() {
            esc(&o.billing.email)
        } else {
            esc(&billing_loc)
        };
        let via_line = if !o.payment_method_title.trim().is_empty() {
            format!(
                "<div style=\"font-size:12px;color:#757575;margin-top:2px\">via {}</div>",
                esc(&o.payment_method_title)
            )
        } else if !o.billing.email.trim().is_empty() && !billing_loc.is_empty() {
            format!(
                "<div style=\"font-size:12px;color:#757575;margin-top:2px\">{}</div>",
                esc(&o.billing.email)
            )
        } else {
            String::new()
        };
        let (date_str, time_str) = format_wc_date(&o.created_at);
        let time_html = if time_str.is_empty() {
            String::new()
        } else {
            format!(
                "<div style=\"font-size:11.5px;color:#757575\">{}</div>",
                esc(&time_str)
            )
        };
        let origin = format_order_origin(&o.created_via);
        let order_num_clean = o.order_number.trim_start_matches('#');
        let _ = write!(
            out,
            "<tr>\
               <th scope=\"row\" class=\"check-column\"><input type=\"checkbox\" class=\"wc-order-cb\" name=\"order_ids[]\" value=\"{}\"></th>\
               <td class=\"column-primary\">\
                 <a href=\"admin.php?page={SLUG_ORDERS}&amp;action=edit&amp;id={}\"><strong>#{} {}</strong></a>\
                 <a class=\"wc-eye-btn\" href=\"admin.php?page={SLUG_ORDERS}&amp;action=edit&amp;id={}\" title=\"Preview order\">\
                   <svg width=\"15\" height=\"15\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z\"/><circle cx=\"12\" cy=\"12\" r=\"3\"/></svg>\
                 </a>\
                 <div class=\"row-actions\">\
                   <a href=\"admin.php?page={SLUG_ORDERS}&amp;action=edit&amp;id={}\">Edit</a> | \
                   <span class=\"trash\"><button type=\"submit\" form=\"wc-del-ord-{}\" class=\"button-link\" onclick=\"return confirm('Move order to Trash?')\">Trash</button></span>\
                 </div>\
               </td>\
               <td title=\"{}\">{}{time_html}</td>\
               <td>{}</td>\
               <td style=\"color:#3c434a\">{billing_primary}{via_line}</td>\
               <td style=\"text-align:right\"><strong>{}</strong></td>\
               <td style=\"color:#50575e\">{origin}</td>\
             </tr>",
            o.id,
            o.id,
            esc(order_num_clean),
            esc(display_name),
            o.id,
            o.id,
            o.id,
            esc(&o.created_at),
            esc(&date_str),
            render_status_pill(&o.status),
            esc(&settings.format_price(o.total_cents)),
        );
    }
    if res.orders.is_empty() {
        out.push_str("<tr><td colspan=\"7\">No orders found.</td></tr>");
    }
    out.push_str("</tbody></table></form>");
    for o in &res.orders {
        let _ = write!(
            out,
            "<form id=\"wc-del-ord-{}\" method=\"post\" style=\"display:none\">\
               <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
               <input type=\"hidden\" name=\"action\" value=\"delete_order\">\
               <input type=\"hidden\" name=\"order_id\" value=\"{}\">\
             </form>",
            o.id,
            esc(&nonce),
            o.id,
        );
    }
    out.push_str("</div>");
    AdminPageResponse::Html(out)
}

// --- 3. Products Table + Classic Editor + Iconic Tabbed Product Data Metabox ---

fn handle_products<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    handle_products_inner(cx, req, false)
}

fn handle_product_new<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    handle_products_inner(cx, req, true)
}

fn handle_products_inner<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    force_new: bool,
) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    if req.get_str("export_csv").as_deref() == Some("1") {
        return match crate::csv_io::export_products_csv(cx) {
            Ok(body) => AdminPageResponse::Download {
                content_type: "text/csv; charset=utf-8".into(),
                filename: "wprs-commerce-products.csv".into(),
                body,
            },
            Err(e) => AdminPageResponse::Error {
                status: 500,
                message: e,
            },
        };
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    let mut edit_id = req
        .param_str("edit")
        .or_else(|| req.param_str("id"))
        .and_then(|s| s.parse::<i64>().ok());

    if req.is_post() {
        let action = req.post_str("action").unwrap_or_default();
        match action.as_str() {
            "bulk_products" => {
                let bulk = req.post_str("bulk_action").unwrap_or_default();
                let ids = post_i64_list(req, "product_ids").unwrap_or_default();
                if ids.is_empty() || bulk.is_empty() {
                    notice = Some((
                        true,
                        "Select at least one product and a bulk action to apply.".into(),
                    ));
                } else {
                    let mut affected = 0usize;
                    for pid in ids {
                        let ok = match bulk.as_str() {
                            "publish" | "draft" => {
                                if let Ok(Some(mut pr)) = get_product(cx, pid) {
                                    pr.status = bulk.clone();
                                    update_product(cx, pr).is_ok()
                                } else {
                                    false
                                }
                            }
                            "delete" => delete_product(cx, pid, true).is_ok(),
                            _ => false,
                        };
                        if ok {
                            affected += 1;
                        }
                    }
                    let msg = match bulk.as_str() {
                        "publish" => format!("Published {affected} product(s)."),
                        "draft" => format!("Moved {affected} product(s) to Draft."),
                        "delete" => format!("Deleted {affected} product(s)."),
                        _ => format!("Updated {affected} product(s)."),
                    };
                    notice = Some((false, msg));
                }
            }
            "toggle_featured" => {
                if let Some(pid) = req
                    .post_str("product_id")
                    .and_then(|s| s.parse::<i64>().ok())
                    && let Ok(Some(mut pr)) = get_product(cx, pid)
                {
                    pr.featured = !pr.featured;
                    if update_product(cx, pr).is_ok() {
                        notice = Some((false, "Product featured status updated.".into()));
                    }
                }
            }
            "quick_edit" => {
                if let Some(pid) = req
                    .post_str("product_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let sale_patch = req.post_str("qe_sale_price").map(|s| {
                        let t = s.trim();
                        if t.is_empty() {
                            None
                        } else {
                            parse_decimal_to_cents(t, &settings.currency)
                        }
                    });
                    let patch = crate::catalog::ProductQuickPatch {
                        name: req.post_str("qe_name"),
                        slug: req.post_str("qe_slug"),
                        sku: req.post_str("qe_sku"),
                        status: req.post_str("qe_status"),
                        regular_price_cents: req
                            .post_str("qe_regular_price")
                            .and_then(|s| parse_decimal_to_cents(&s, &settings.currency)),
                        sale_price_cents: sale_patch,
                        manage_stock: Some(req.post_str("qe_manage_stock").is_some()),
                        stock_quantity: req
                            .post_str("qe_stock_quantity")
                            .and_then(|s| s.trim().parse::<i32>().ok()),
                        stock_status: req.post_str("qe_stock_status"),
                        featured: Some(req.post_str("qe_featured").is_some()),
                        ..Default::default()
                    };
                    match crate::catalog::quick_update_product(cx, pid, &patch) {
                        Ok(updated) => {
                            notice = Some((
                                false,
                                format!("Product '{}' updated via Quick Edit.", updated.name),
                            ));
                        }
                        Err(e) => notice = Some((true, e)),
                    }
                }
            }
            "duplicate" => {
                if let Some(pid) = req
                    .post_str("product_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    match crate::catalog::duplicate_product(cx, pid) {
                        Ok(dup) => {
                            return AdminPageResponse::Redirect(cx.host_admin_url(&format!(
                                "admin.php?page={SLUG_PRODUCTS}&action=edit&id={}",
                                dup.id
                            )));
                        }
                        Err(e) => notice = Some((true, e)),
                    }
                }
            }
            "import_csv" => {
                let csv_text = req.post_str("csv_data").unwrap_or_default();
                let update_existing = req.post_str("update_existing").is_some();
                match crate::csv_io::import_products_csv(cx, &csv_text, update_existing) {
                    Ok(rep) => {
                        notice = Some((
                            false,
                            format!(
                                "CSV import complete: {} created, {} updated, {} skipped.",
                                rep.created, rep.updated, rep.skipped
                            ),
                        ));
                    }
                    Err(e) => notice = Some((true, e)),
                }
            }
            "save_product" => {
                let id = req
                    .post_str("product_id")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                let mut prod = if id > 0 {
                    get_product(cx, id).ok().flatten().unwrap_or_default()
                } else {
                    Product::default()
                };
                prod.name = req.post_str("name").unwrap_or_default();
                prod.slug = req.post_str("slug").unwrap_or_default();
                prod.product_type =
                    ProductType::parse(&req.post_str("product_type").unwrap_or_default());
                prod.status = req.post_str("status").unwrap_or_else(|| "publish".into());
                prod.sku = req.post_str("sku").unwrap_or_default();
                prod.regular_price_cents = req
                    .post_str("regular_price")
                    .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                    .unwrap_or(0);
                prod.sale_price_cents = req
                    .post_str("sale_price")
                    .and_then(|s| parse_decimal_to_cents(&s, &settings.currency));
                if let Some(df) = req.post_str("date_on_sale_from") {
                    prod.date_on_sale_from = df.trim().to_owned();
                }
                if let Some(dt) = req.post_str("date_on_sale_to") {
                    prod.date_on_sale_to = dt.trim().to_owned();
                }
                if let Some(gal_raw) = req.post_str("gallery_urls") {
                    prod.gallery_urls = gal_raw
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    prod.gallery = prod.gallery_urls.clone();
                }
                prod.short_description = req.post_str("short_description").unwrap_or_default();
                prod.description = req.post_str("description").unwrap_or_default();
                prod.image_url = req.post_str("image_url").unwrap_or_default();
                prod.manage_stock = req.post_str("manage_stock").is_some();
                prod.stock_quantity = req
                    .post_str("stock_quantity")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                prod.stock_status = req
                    .post_str("stock_status")
                    .unwrap_or_else(|| "instock".into());
                if let Some(bo) = req.post_str("backorders") {
                    prod.backorders = bo;
                }
                prod.virtual_product = req.post_str("virtual_product").is_some()
                    || prod.product_type == ProductType::Digital;
                prod.downloadable = req.post_str("downloadable").is_some()
                    || prod.product_type == ProductType::Digital;
                if let Some(dl_url) = req.post_str("download_url") {
                    let dl_url = dl_url.trim();
                    let dl_name = req
                        .post_str("download_name")
                        .unwrap_or_default()
                        .trim()
                        .to_owned();
                    if !dl_url.is_empty() {
                        let existing_id = prod
                            .downloads
                            .first()
                            .map(|d| d.id.clone())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "dl-1".into());
                        prod.downloads = vec![DownloadFile {
                            id: existing_id,
                            name: if dl_name.is_empty() {
                                "Download File".into()
                            } else {
                                dl_name
                            },
                            file: dl_url.to_owned(),
                        }];
                    } else if req.post_str("download_fields_present").is_some() {
                        prod.downloads.clear();
                    }
                }
                prod.featured = req.post_str("featured").is_some();
                prod.weight_grams = req
                    .post_str("weight_grams")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                if let Some(v) = req.post_str("length_mm").and_then(|s| s.parse().ok()) {
                    prod.length_mm = v;
                }
                if let Some(v) = req.post_str("width_mm").and_then(|s| s.parse().ok()) {
                    prod.width_mm = v;
                }
                if let Some(v) = req.post_str("height_mm").and_then(|s| s.parse().ok()) {
                    prod.height_mm = v;
                }
                if let Some(ts) = req.post_str("tax_status") {
                    prod.tax_status = ts.trim().to_owned();
                }
                if let Some(tc) = req.post_str("tax_class") {
                    prod.tax_class = tc.trim().to_owned();
                }
                if let Some(sc) = req.post_str("shipping_class") {
                    prod.shipping_class = sc.trim().to_owned();
                }
                if let Some(ext) = req.post_str("external_url") {
                    prod.external_url = ext.trim().to_owned();
                }
                if let Some(bt) = req.post_str("button_text") {
                    prod.button_text = bt.trim().to_owned();
                }
                if let Some(mo) = req.post_str("menu_order").and_then(|s| s.parse().ok()) {
                    prod.menu_order = mo;
                }
                if let Some(vis) = req.post_str("catalog_visibility") {
                    prod.catalog_visibility = vis;
                }
                if let Some(grouped_csv) = req.post_str("grouped_ids") {
                    prod.grouped_ids = grouped_csv
                        .split(',')
                        .filter_map(|s| s.trim().parse::<i64>().ok())
                        .filter(|&x| x > 0 && x != id)
                        .collect();
                }
                if let Some(attr_lines) = req.post_str("product_attributes") {
                    let mut parsed_attrs = Vec::new();
                    for line in attr_lines.lines() {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if let Some((k, v)) = trimmed.split_once(':') {
                            let options: Vec<String> = v
                                .split('|')
                                .map(|s| s.trim().to_owned())
                                .filter(|s| !s.is_empty())
                                .collect();
                            if !k.trim().is_empty() && !options.is_empty() {
                                parsed_attrs.push(ProductAttribute {
                                    name: k.trim().to_owned(),
                                    options,
                                    visible: true,
                                    variation: prod.product_type == ProductType::Variable,
                                });
                            }
                        }
                    }
                    prod.attributes = parsed_attrs;
                }
                // Multi-category checklist (`category_ids[]`) with legacy single `category_id` fallback
                if let Some(ids) = post_i64_list(req, "category_ids") {
                    prod.category_ids = ids;
                } else if req.post_str("category_checklist_present").is_some() {
                    prod.category_ids.clear();
                } else if let Some(cat_csv) = req.post_str("category_id")
                    && let Ok(cid) = cat_csv.parse::<i64>()
                {
                    prod.category_ids = if cid > 0 { vec![cid] } else { Vec::new() };
                }

                let res = if id > 0 {
                    update_product(cx, prod)
                } else {
                    create_product(cx, prod)
                };
                match res {
                    Ok(saved) => {
                        if let Some(tags_csv) = req.post_str("product_tags") {
                            let existing_tags =
                                crate::tags_attrs::list_tags(cx).unwrap_or_default();
                            let mut tag_ids = Vec::new();
                            for raw in tags_csv.split(',').map(str::trim).filter(|s| !s.is_empty())
                            {
                                if let Some(found) = existing_tags
                                    .iter()
                                    .find(|t| t.name.eq_ignore_ascii_case(raw) || t.slug == raw)
                                {
                                    tag_ids.push(found.id);
                                } else if let Ok(created) = crate::tags_attrs::create_tag(
                                    cx,
                                    crate::tags_attrs::ProductTag {
                                        name: raw.to_owned(),
                                        ..Default::default()
                                    },
                                ) {
                                    tag_ids.push(created.id);
                                }
                            }
                            let _ = crate::tags_attrs::set_product_tags(cx, saved.id, &tag_ids);
                        }
                        for (field, rel_type) in [
                            ("upsell_ids", "upsell"),
                            ("cross_sell_ids", "cross_sell"),
                            ("grouped_ids", "grouped"),
                        ] {
                            if let Some(csv) = req.post_str(field) {
                                let ids: Vec<i64> = csv
                                    .split(',')
                                    .filter_map(|s| s.trim().parse::<i64>().ok())
                                    .filter(|&x| x > 0 && x != saved.id)
                                    .collect();
                                let _ = crate::tags_attrs::set_product_relations(
                                    cx, saved.id, rel_type, &ids,
                                );
                            }
                        }
                        edit_id = Some(saved.id);
                        notice = Some((false, format!("Product '{}' saved.", saved.name)));
                    }
                    Err(e) => notice = Some((true, e)),
                }
            }
            "delete_product" => {
                if let Some(id) = req
                    .post_str("product_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let _ = delete_product(cx, id, true);
                    edit_id = None;
                    notice = Some((false, "Product deleted.".into()));
                }
            }
            "add_variation" => {
                let pid = req
                    .post_str("product_id")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                let mut attrs = BTreeMap::new();
                let attr_name = req.post_str("attr_name").unwrap_or_else(|| "Option".into());
                let attr_val = req.post_str("attr_value").unwrap_or_default();
                if !attr_val.is_empty() {
                    attrs.insert(attr_name, attr_val);
                }
                let var = ProductVariation {
                    product_id: pid,
                    sku: req.post_str("var_sku").unwrap_or_default(),
                    attributes: attrs,
                    regular_price_cents: req
                        .post_str("var_price")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0),
                    manage_stock: true,
                    stock_quantity: req
                        .post_str("var_stock")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(10),
                    stock_status: "instock".into(),
                    status: "publish".into(),
                    ..Default::default()
                };
                match create_variation(cx, var) {
                    Ok(_) => {
                        edit_id = Some(pid);
                        notice = Some((false, "Variation added.".into()));
                    }
                    Err(e) => notice = Some((true, e)),
                }
            }
            "generate_variations" => {
                let pid = req
                    .post_str("product_id")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                let default_price = get_product(cx, pid)
                    .ok()
                    .flatten()
                    .map(|pr| pr.regular_price_cents)
                    .unwrap_or(0);
                match crate::catalog::generate_variations_from_attributes(cx, pid, default_price) {
                    Ok(created) => {
                        edit_id = Some(pid);
                        let msg = if created.is_empty() {
                            "No new variations created (save attributes on the Attributes tab first, or all combinations already exist).".to_owned()
                        } else {
                            format!(
                                "Created {} variation(s) from product attributes.",
                                created.len()
                            )
                        };
                        notice = Some((false, msg));
                    }
                    Err(e) => {
                        edit_id = Some(pid);
                        notice = Some((true, e));
                    }
                }
            }
            "delete_variation" => {
                if let Some(vid) = req
                    .post_str("variation_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let _ = delete_variation(cx, vid);
                    notice = Some((false, "Variation removed.".into()));
                }
            }
            _ => {}
        }
    }

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let categories = list_categories(cx).unwrap_or_default();
    let is_new = force_new || req.get_str("action").as_deref() == Some("new");

    // --- Product Edit / New View (2-Column WooCommerce Layout + Classic Editor + Tabbed Product Data Metabox) ---
    if is_new || edit_id.is_some() {
        let p = edit_id
            .and_then(|id| get_product(cx, id).ok().flatten())
            .unwrap_or_default();
        let page_label = if p.id > 0 {
            "Edit product"
        } else {
            "Add new product"
        };
        let active_slug = if force_new && p.id == 0 {
            SLUG_PRODUCT_NEW
        } else {
            SLUG_PRODUCTS
        };
        let header = wc_admin_header(
            cx,
            &settings,
            active_slug,
            &[
                ("Products", Some("admin.php?page=wprs-commerce-products")),
                (page_label, None),
            ],
        );
        let media_items = cx.host_list_media(50);
        let ship_classes = crate::tags_attrs::list_shipping_classes(cx).unwrap_or_default();
        let global_attrs = crate::tags_attrs::list_attributes(cx).unwrap_or_default();
        let vars = if p.id > 0 {
            list_variations(cx, p.id).unwrap_or_default()
        } else {
            Vec::new()
        };
        let current_tags = if p.id > 0 {
            crate::tags_attrs::get_product_tags(cx, p.id)
                .unwrap_or_default()
                .into_iter()
                .map(|t| t.name)
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            String::new()
        };
        let fmt_rel_ids = |rel: &str, cx: &mut C| -> String {
            if p.id <= 0 {
                return String::new();
            }
            crate::tags_attrs::get_product_relations(cx, p.id, rel)
                .unwrap_or_default()
                .into_iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let upsell_csv = fmt_rel_ids("upsell", cx);
        let cross_sell_csv = fmt_rel_ids("cross_sell", cx);
        let grouped_csv = if !p.grouped_ids.is_empty() {
            p.grouped_ids
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            fmt_rel_ids("grouped", cx)
        };
        let linked_picker_prods = list_products(
            cx,
            &ProductFilter {
                per_page: 100,
                ..Default::default()
            },
        )
        .map(|pg| pg.products)
        .unwrap_or_default();
        let mut grouped_picker_opts =
            String::from("<option value=\"\">Add a product ID to Grouped products…</option>");
        for cand in &linked_picker_prods {
            if cand.id == p.id {
                continue;
            }
            let _ = write!(
                grouped_picker_opts,
                "<option value=\"{}\">#{} &mdash; {} ({})</option>",
                cand.id,
                cand.id,
                esc(&cand.name),
                esc(&settings.format_price(cand.active_price_cents())),
            );
        }
        let tax_classes = crate::tax_shipping::list_tax_classes(&settings);
        let prod_tax_norm = normalize_tax_class_slug(&p.tax_class);
        let mut tax_class_opts = String::new();
        for (slug, label) in &tax_classes {
            let opt_val = if slug.is_empty() {
                "standard"
            } else {
                slug.as_str()
            };
            let sel = if prod_tax_norm == *slug {
                " selected"
            } else {
                ""
            };
            let _ = write!(
                tax_class_opts,
                "<option value=\"{}\"{sel}>{}</option>",
                esc(opt_val),
                esc(label)
            );
        }
        let attr_textarea = p
            .attributes
            .iter()
            .map(|a| format!("{}: {}", a.name, a.options.join(" | ")))
            .collect::<Vec<_>>()
            .join("\n");
        let first_dl = p.downloads.first();

        let mut ship_class_opts = String::from("<option value=\"\">No shipping class</option>");
        for sc in &ship_classes {
            let sel = sel_eq(&sc.slug, &p.shipping_class);
            let _ = write!(
                ship_class_opts,
                "<option value=\"{}\"{sel}>{} (+{})</option>",
                esc(&sc.slug),
                esc(&sc.name),
                esc(&settings.format_price(sc.extra_cost_cents))
            );
        }

        let mut media_picker = String::new();
        if !media_items.is_empty() {
            media_picker.push_str(
                "<select style=\"width:100%;margin-top:6px\" onchange=\"if(this.value)document.getElementById('wpc-img-url').value=this.value\"><option value=\"\">Choose from Media Library…</option>",
            );
            for m in &media_items {
                let label = if m.title.is_empty() {
                    format!("Media #{}", m.id)
                } else {
                    m.title.clone()
                };
                let _ = write!(
                    media_picker,
                    "<option value=\"{}\">{} (#{})</option>",
                    esc(&m.url),
                    esc(&label),
                    m.id
                );
            }
            media_picker.push_str("</select>");
        }

        let mut cat_checklist = String::new();
        let mut most_used_cats = categories.clone();
        most_used_cats.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
        let top_cat_ids: Vec<i64> = most_used_cats.iter().take(5).map(|c| c.id).collect();
        if categories.is_empty() {
            cat_checklist.push_str(
                "<p style=\"margin:0;color:#646970;font-size:12.5px\">No categories yet.</p>",
            );
        } else {
            for c in &categories {
                let checked = chk(p.category_ids.contains(&c.id));
                let pop_attr = if top_cat_ids.contains(&c.id) {
                    " data-popular=\"1\""
                } else {
                    ""
                };
                let _ = write!(
                    cat_checklist,
                    "<label{pop_attr}><input type=\"checkbox\" name=\"category_ids[]\" value=\"{}\"{checked}> {}</label>",
                    c.id,
                    esc(&c.name)
                );
            }
        }

        let mut out = format!(
            "{header}<div class=\"wrap wc-wrap\">\
             <div class=\"wc-page-head\">\
               <h1 class=\"wp-heading-inline\">{page_label}</h1>\
               <a class=\"page-title-action\" href=\"admin.php?page={SLUG_PRODUCT_NEW}\">Add New</a>\
             </div>{}\
             <form method=\"post\" id=\"wpc-product-form\">\
               <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
               <input type=\"hidden\" name=\"action\" value=\"save_product\">\
               <input type=\"hidden\" name=\"product_id\" value=\"{}\">\
               <input type=\"hidden\" name=\"category_checklist_present\" value=\"1\">\
               <input type=\"hidden\" name=\"download_fields_present\" value=\"1\">\
               <div id=\"poststuff\" class=\"wc-edit-grid\">\
                 <div>\
                   <input type=\"text\" id=\"title\" name=\"name\" class=\"wc-title-input\" value=\"{}\" placeholder=\"Product name\" required>\
                   <div class=\"wc-permalink-bar\">\
                     <strong>Permalink:</strong> <code>/product/</code>\
                     <input type=\"text\" name=\"slug\" value=\"{}\" placeholder=\"auto-generated-slug\" style=\"width:220px;min-height:26px;height:26px;font-size:12.5px\">\
                     <code>/</code>{}\
                   </div>\
                   <div class=\"wc-editor-head\">\
                     <button type=\"button\" class=\"button button-small\" style=\"margin-bottom:6px;display:inline-flex;align-items:center;gap:4px\" onclick=\"wcInsertMedia()\"><span class=\"dashicons dashicons-admin-media\" style=\"font-size:15px;width:15px;height:15px;line-height:15px\"></span> Add Media</button>\
                     <div class=\"wc-editor-tabs\">\
                       <button type=\"button\" class=\"wc-editor-tab is-active\" onclick=\"wcSwitchEditorMode(this,'visual')\">Visual</button>\
                       <button type=\"button\" class=\"wc-editor-tab\" onclick=\"wcSwitchEditorMode(this,'code')\">Code</button>\
                     </div>\
                   </div>\
                   <div class=\"wc-editor-wrap\">\
                     <div class=\"wc-editor-toolbar\" role=\"toolbar\" aria-label=\"Product description formatting\">\
                       <button type=\"button\" class=\"wc-qt-btn\" title=\"Bold\" onclick=\"wcFmt('<strong>','</strong>')\"><strong>B</strong></button>\
                       <button type=\"button\" class=\"wc-qt-btn\" title=\"Italic\" onclick=\"wcFmt('<em>','</em>')\"><em>I</em></button>\
                       <button type=\"button\" class=\"wc-qt-btn\" title=\"Insert link\" onclick=\"wcFmtLink()\">link</button>\
                       <button type=\"button\" class=\"wc-qt-btn\" title=\"Blockquote\" onclick=\"wcFmt('<blockquote>','</blockquote>')\">b-quote</button>\
                       <button type=\"button\" class=\"wc-qt-btn\" title=\"Bulleted list\" onclick=\"wcFmt('<ul>\\n  <li>','</li>\\n</ul>')\">ul</button>\
                       <button type=\"button\" class=\"wc-qt-btn\" title=\"Numbered list\" onclick=\"wcFmt('<ol>\\n  <li>','</li>\\n</ol>')\">ol</button>\
                       <button type=\"button\" class=\"wc-qt-btn\" title=\"Code\" onclick=\"wcFmt('<code>','</code>')\">code</button>\
                     </div>\
                     <textarea id=\"wpc-desc-editor\" name=\"description\" rows=\"8\" placeholder=\"Describe your product features, materials, and details…\">{}</textarea>\
                   </div>",
            notice_html(notice),
            esc(&nonce),
            p.id,
            esc(&p.name),
            esc(&p.slug),
            if p.id > 0 {
                format!(
                    " <a class=\"button button-small\" href=\"/product/{}/\" target=\"_blank\">View Product &#8599;</a>",
                    esc(&p.slug)
                )
            } else {
                String::new()
            },
            esc(&p.description),
        );

        // Iconic WooCommerce Tabbed Product Data Metabox
        let _ = write!(
            out,
            "<div class=\"wc-postbox\" id=\"woocommerce-product-data\">\
               <div class=\"wc-product-data-header\">\
                 <strong>Product data</strong>\
                 <span class=\"wc-type-sep\">&mdash;</span>\
                 <select name=\"product_type\" id=\"wc-product-type\">\
                   <option value=\"simple\"{}>Simple product</option>\
                   <option value=\"variable\"{}>Variable product</option>\
                   <option value=\"grouped\"{}>Grouped product</option>\
                   <option value=\"digital\"{}>Digital product</option>\
                   <option value=\"external\"{}>External/Affiliate product</option>\
                 </select>\
                 <span class=\"wc-type-sep\">|</span>\
                 <label style=\"font-size:13px;cursor:pointer\"><input type=\"checkbox\" name=\"virtual_product\" value=\"1\"{}> Virtual {}</label>\
                 <label style=\"font-size:13px;cursor:pointer\"><input type=\"checkbox\" name=\"downloadable\" value=\"1\"{}> Downloadable {}</label>\
               </div>\
               <div class=\"wc-product-data-wrap\">\
                 <ul class=\"wc-product-tabs\" role=\"tablist\">\
                   <li><button type=\"button\" class=\"is-active\" data-wc-tab=\"general\"><span class=\"dashicons dashicons-admin-tools\"></span> General</button></li>\
                   <li><button type=\"button\" data-wc-tab=\"inventory\"><span class=\"dashicons dashicons-clipboard\"></span> Inventory</button></li>\
                   <li><button type=\"button\" data-wc-tab=\"shipping\"><span class=\"dashicons dashicons-car\"></span> Shipping</button></li>\
                   <li><button type=\"button\" data-wc-tab=\"linked\"><span class=\"dashicons dashicons-admin-links\"></span> Linked Products</button></li>\
                   <li><button type=\"button\" data-wc-tab=\"attributes\"><span class=\"dashicons dashicons-tag\"></span> Attributes</button></li>\
                   <li><button type=\"button\" data-wc-tab=\"variations\"><span class=\"dashicons dashicons-networking\"></span> Variations{}</button></li>\
                   <li><button type=\"button\" data-wc-tab=\"advanced\"><span class=\"dashicons dashicons-admin-generic\"></span> Advanced</button></li>\
                 </ul>\
                 <div class=\"wc-product-panels\">",
            sel_eq(p.product_type.as_str(), "simple"),
            sel_eq(p.product_type.as_str(), "variable"),
            sel_eq(p.product_type.as_str(), "grouped"),
            sel_eq(p.product_type.as_str(), "digital"),
            sel_eq(p.product_type.as_str(), "external"),
            chk(p.virtual_product),
            wc_help_tip("Virtual products are intangible and are not shipped."),
            chk(p.downloadable),
            wc_help_tip("Downloadable products give access to a file upon purchase."),
            if vars.is_empty() {
                String::new()
            } else {
                format!(" ({})", vars.len())
            },
        );

        // Panel 1: General (Sale price date inputs >= 190px so placeholder never clips!)
        let _ = write!(
            out,
            "<div class=\"wc-product-panel is-active\" data-wc-panel=\"general\">\
               <div class=\"wc-opt-group\">\
                 <div class=\"wc-opt-row\"><label>Regular price ({}) {}</label><div class=\"wc-opt-field\">\
                   <input type=\"text\" name=\"regular_price\" value=\"{}\" style=\"width:190px\" placeholder=\"0.00\">\
                 </div></div>\
                 <div class=\"wc-opt-row\"><label>Sale price ({}) {}</label><div class=\"wc-opt-field\">\
                   <input type=\"text\" name=\"sale_price\" value=\"{}\" style=\"width:190px\" placeholder=\"Optional\">\
                 </div></div>\
                 <div class=\"wc-opt-row\"><label>Sale price dates</label><div class=\"wc-opt-field\">\
                   <div style=\"display:flex;gap:8px;flex-wrap:wrap\">\
                     <input type=\"text\" name=\"date_on_sale_from\" value=\"{}\" placeholder=\"From… YYYY-MM-DD\" style=\"min-width:175px;width:190px\">\
                     <input type=\"text\" name=\"date_on_sale_to\" value=\"{}\" placeholder=\"To… YYYY-MM-DD\" style=\"min-width:175px;width:190px\">\
                   </div>\
                   <span class=\"wc-opt-desc\">The sale will start at 00:00:00 of the From date and end at 23:59:59 of the To date.</span>\
                 </div></div>\
               </div>\
               <div class=\"wc-opt-group\">\
                 <div class=\"wc-opt-row\"><label>Tax status {}</label><div class=\"wc-opt-field\">\
                   <select name=\"tax_status\" style=\"min-width:190px\">\
                     <option value=\"taxable\"{}>Taxable</option>\
                     <option value=\"shipping\"{}>Shipping only</option>\
                     <option value=\"none\"{}>None</option>\
                   </select>\
                 </div></div>\
                 <div class=\"wc-opt-row\"><label>Tax class</label><div class=\"wc-opt-field\">\
                   <select name=\"tax_class\" style=\"min-width:190px\">{tax_class_opts}</select>\
                 </div></div>\
               </div>\
               <div class=\"wc-opt-group\">\
                 <div class=\"wc-opt-row\"><label>Downloadable file</label><div class=\"wc-opt-field\">\
                   <div style=\"display:flex;gap:8px;flex-wrap:wrap\">\
                     <input type=\"text\" name=\"download_name\" value=\"{}\" placeholder=\"File name (e.g. eBook PDF)\" style=\"flex:1;min-width:160px\">\
                     <input type=\"url\" name=\"download_url\" value=\"{}\" placeholder=\"https://…/file.pdf\" style=\"flex:1.4;min-width:190px\">\
                   </div>\
                   <span class=\"wc-opt-desc\">For Downloadable / Digital products. Buyers receive a secure tokenized download link.</span>\
                 </div></div>\
                 <div class=\"wc-opt-row\"><label>External URL {}</label><div class=\"wc-opt-field\">\
                   <input type=\"url\" name=\"external_url\" value=\"{}\" class=\"regular-text\" placeholder=\"https://… (for External/Affiliate products)\">\
                   <span class=\"wc-opt-desc\">Enter the external URL to the product for External/Affiliate products.</span>\
                 </div></div>\
                 <div class=\"wc-opt-row\"><label>Button text {}</label><div class=\"wc-opt-field\">\
                   <input type=\"text\" name=\"button_text\" value=\"{}\" style=\"width:220px\" placeholder=\"Buy product\">\
                   <span class=\"wc-opt-desc\">This text will be shown on the button linking to the external product.</span>\
                 </div></div>\
               </div>\
             </div>",
            esc(&settings.currency),
            wc_help_tip("Standard retail price for this product."),
            esc(&cents_to_decimal_str(
                p.regular_price_cents,
                &settings.currency
            )),
            esc(&settings.currency),
            wc_help_tip("Optional discounted price shown with strikethrough regular price."),
            esc(&p
                .sale_price_cents
                .map(|c| cents_to_decimal_str(c, &settings.currency))
                .unwrap_or_default()),
            esc(&p.date_on_sale_from),
            esc(&p.date_on_sale_to),
            wc_help_tip(
                "Define whether or not the entire product is taxable, or just the cost of shipping it."
            ),
            sel_eq(
                if p.tax_status.is_empty() {
                    "taxable"
                } else {
                    p.tax_status.as_str()
                },
                "taxable"
            ),
            sel_eq(&p.tax_status, "shipping"),
            sel_eq(&p.tax_status, "none"),
            esc(first_dl.map(|d| d.name.as_str()).unwrap_or("")),
            esc(first_dl.map(|d| d.file.as_str()).unwrap_or("")),
            wc_help_tip("External destination URL used for External/Affiliate products."),
            esc(&p.external_url),
            wc_help_tip("Custom CTA label for External/Affiliate product buttons."),
            esc(&p.button_text),
        );

        // Panel 2: Inventory
        let _ = write!(
            out,
            "<div class=\"wc-product-panel\" data-wc-panel=\"inventory\">\
               <div class=\"wc-opt-row\"><label>SKU {}</label><div class=\"wc-opt-field\">\
                 <input type=\"text\" name=\"sku\" value=\"{}\" style=\"width:220px\" placeholder=\"Unique stock keeping unit\">\
               </div></div>\
               <div class=\"wc-opt-row\"><label>Stock management {}</label><div class=\"wc-opt-field\">\
                 <label><input type=\"checkbox\" name=\"manage_stock\" value=\"1\"{}> Track stock quantity for this product</label>\
               </div></div>\
               <div class=\"wc-opt-row\"><label>Stock quantity</label><div class=\"wc-opt-field\">\
                 <input type=\"number\" name=\"stock_quantity\" value=\"{}\" style=\"width:110px\">\
               </div></div>\
               <div class=\"wc-opt-row\"><label>Allow backorders?</label><div class=\"wc-opt-field\">\
                 <select name=\"backorders\" style=\"min-width:210px\">\
                   <option value=\"no\"{}>Do not allow</option>\
                   <option value=\"notify\"{}>Allow, but notify customer</option>\
                   <option value=\"yes\"{}>Allow</option>\
                 </select>\
               </div></div>\
               <div class=\"wc-opt-row\"><label>Stock status</label><div class=\"wc-opt-field\">\
                 <select name=\"stock_status\" style=\"min-width:210px\">\
                   <option value=\"instock\"{}>In stock</option>\
                   <option value=\"outofstock\"{}>Out of stock</option>\
                   <option value=\"onbackorder\"{}>On backorder</option>\
                 </select>\
               </div></div>\
             </div>",
            wc_help_tip(
                "SKU refers to a Stock-keeping unit, a unique identifier for each distinct product and service."
            ),
            esc(&p.sku),
            wc_help_tip("Enable automatic inventory decrement when orders are placed."),
            chk(p.manage_stock),
            p.stock_quantity,
            sel_eq(
                if p.backorders.is_empty() {
                    "no"
                } else {
                    p.backorders.as_str()
                },
                "no"
            ),
            sel_eq(&p.backorders, "notify"),
            sel_eq(&p.backorders, "yes"),
            sel_eq(&p.stock_status, "instock"),
            sel_eq(&p.stock_status, "outofstock"),
            sel_eq(&p.stock_status, "onbackorder"),
        );

        // Panel 3: Shipping
        let _ = write!(
            out,
            "<div class=\"wc-product-panel\" data-wc-panel=\"shipping\">\
               <div class=\"wc-opt-row\"><label>Weight ({}) {}</label><div class=\"wc-opt-field\">\
                 <input type=\"number\" name=\"weight_grams\" value=\"{}\" style=\"width:130px\">\
                 <span class=\"wc-opt-desc\">Weight in grams used for carrier calculations.</span>\
               </div></div>\
               <div class=\"wc-opt-row\"><label>Dimensions ({}) {}</label><div class=\"wc-opt-field\">\
                 <input type=\"number\" name=\"length_mm\" value=\"{}\" placeholder=\"Length\" style=\"width:92px\"> &times; \
                 <input type=\"number\" name=\"width_mm\" value=\"{}\" placeholder=\"Width\" style=\"width:92px\"> &times; \
                 <input type=\"number\" name=\"height_mm\" value=\"{}\" placeholder=\"Height\" style=\"width:92px\">\
                 <span class=\"wc-opt-desc\">Length &times; Width &times; Height in millimeters.</span>\
               </div></div>\
               <div class=\"wc-opt-row\"><label>Shipping class</label><div class=\"wc-opt-field\">\
                 <select name=\"shipping_class\" style=\"min-width:210px\">{ship_class_opts}</select>\
                 <span class=\"wc-opt-desc\">Shipping classes group similar products for surcharge rates.</span>\
               </div></div>\
             </div>",
            esc(&settings.weight_unit),
            wc_help_tip("Weight in decimal or integer units."),
            p.weight_grams,
            esc(&settings.dimension_unit),
            wc_help_tip("Product dimensions (L x W x H)."),
            p.length_mm,
            p.width_mm,
            p.height_mm,
        );

        // Panel 4: Linked Products
        let _ = write!(
            out,
            "<div class=\"wc-product-panel\" data-wc-panel=\"linked\">\
               <div class=\"wc-opt-row\"><label>Upsells {}</label><div class=\"wc-opt-field\">\
                 <input type=\"text\" name=\"upsell_ids\" value=\"{}\" class=\"regular-text\" placeholder=\"Product IDs, e.g. 2, 3\">\
                 <span class=\"wc-opt-desc\">Upsells are products recommended instead of the currently viewed product.</span>\
               </div></div>\
               <div class=\"wc-opt-row\"><label>Cross-sells {}</label><div class=\"wc-opt-field\">\
                 <input type=\"text\" name=\"cross_sell_ids\" value=\"{}\" class=\"regular-text\" placeholder=\"Product IDs, e.g. 4, 5\">\
                 <span class=\"wc-opt-desc\">Cross-sells are products promoted in the shopping cart based on the current product.</span>\
               </div></div>\
               <div class=\"wc-opt-row\"><label>Grouped products {}</label><div class=\"wc-opt-field\">\
                 <input type=\"text\" id=\"wc-grouped-ids\" name=\"grouped_ids\" value=\"{}\" class=\"regular-text\" placeholder=\"Child product IDs, e.g. 6, 7\">\
                 <div style=\"margin-top:6px\">\
                   <select style=\"max-width:350px;width:100%\" onchange=\"if(this.value){{var el=document.getElementById('wc-grouped-ids');var cur=el.value.split(',').map(function(s){{return s.trim();}}).filter(Boolean);if(cur.indexOf(this.value)===-1){{cur.push(this.value);el.value=cur.join(', ');}}this.value='';}}\">{grouped_picker_opts}</select>\
                 </div>\
                 <span class=\"wc-opt-desc\">Select child products when Product data is set to <strong>Grouped product</strong>.</span>\
               </div></div>\
             </div>",
            wc_help_tip("Products recommended on the product page as higher-tier alternatives."),
            esc(&upsell_csv),
            wc_help_tip("Products promoted in the cart alongside this product."),
            esc(&cross_sell_csv),
            wc_help_tip("Child products displayed together on a Grouped product page."),
            esc(&grouped_csv),
        );

        // Panel 5: Attributes
        let global_hint = if global_attrs.is_empty() {
            "Define one attribute per line using <code>Name: Option 1 | Option 2</code>.".to_owned()
        } else {
            let names = global_attrs
                .iter()
                .map(|a| esc(&a.name))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "One attribute per line (<code>Name: Option 1 | Option 2</code>). Global attributes: {names}."
            )
        };
        let _ = write!(
            out,
            "<div class=\"wc-product-panel\" data-wc-panel=\"attributes\">\
               <div class=\"wc-opt-row\"><label>Product attributes</label><div class=\"wc-opt-field\">\
                 <textarea name=\"product_attributes\" rows=\"6\" class=\"large-text code\" placeholder=\"Size: S | M | L | XL&#10;Color: Black | White\">{}</textarea>\
                 <span class=\"wc-opt-desc\">{global_hint}</span>\
               </div></div>\
             </div>",
            esc(&attr_textarea),
        );

        // Panel 6: Variations
        out.push_str("<div class=\"wc-product-panel\" data-wc-panel=\"variations\">");
        if p.id > 0 && p.product_type == ProductType::Variable {
            out.push_str(
                "<div style=\"display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;margin-bottom:12px;padding-bottom:10px;border-bottom:1px solid #f0f0f1\">\
                   <span style=\"font-size:12.5px;color:#50575e\">Generate every missing combination from saved attributes, or add individual variations below.</span>\
                   <button type=\"submit\" form=\"wpc-gen-vars-form\" class=\"button\">Create variations from all attributes</button>\
                 </div>",
            );
            if !vars.is_empty() {
                out.push_str(
                    "<table class=\"wp-list-table widefat fixed striped\" style=\"margin-bottom:14px\">\
                     <thead><tr><th>Variation</th><th style=\"width:22%\">SKU</th><th style=\"width:16%\">Price</th><th style=\"width:12%\">Stock</th><th style=\"width:90px\"></th></tr></thead><tbody>",
                );
                for v in &vars {
                    let _ = write!(
                        out,
                        "<tr>\
                           <td><strong>{}</strong></td>\
                           <td class=\"wc-sku-cell\">{}</td>\
                           <td>{}</td>\
                           <td>{}</td>\
                           <td style=\"text-align:right\"><button type=\"submit\" form=\"wpc-del-var-{}\" class=\"button button-small\" style=\"color:#b32d2e\">Remove</button></td>\
                         </tr>",
                        esc(&v.label()),
                        esc(&v.sku),
                        esc(&settings.format_price(v.active_price_cents())),
                        v.stock_quantity,
                        v.id,
                    );
                }
                out.push_str("</tbody></table>");
            } else {
                out.push_str("<p style=\"color:#646970;margin-top:0\">No variations added yet. Create your first variation below.</p>");
            }
            let _ = write!(
                out,
                "<div style=\"background:#f9f9fb;border:1px solid #e2e4e7;border-radius:3px;padding:12px\">\
                   <div style=\"font-weight:600;margin-bottom:8px;font-size:12.5px\">Add variation</div>\
                   <div style=\"display:flex;gap:8px;flex-wrap:wrap;align-items:center\">\
                     <input type=\"text\" form=\"wpc-add-var-form\" name=\"attr_name\" placeholder=\"Attribute (e.g. Size)\" value=\"Size\" style=\"width:130px\" required>\
                     <input type=\"text\" form=\"wpc-add-var-form\" name=\"attr_value\" placeholder=\"Value (e.g. XL)\" style=\"width:130px\" required>\
                     <input type=\"text\" form=\"wpc-add-var-form\" name=\"var_sku\" placeholder=\"SKU\" style=\"width:110px\">\
                     <input type=\"text\" form=\"wpc-add-var-form\" name=\"var_price\" placeholder=\"Price\" value=\"{}\" style=\"width:90px\" required>\
                     <input type=\"number\" form=\"wpc-add-var-form\" name=\"var_stock\" value=\"10\" style=\"width:72px\">\
                     <button type=\"submit\" form=\"wpc-add-var-form\" class=\"button button-primary\">Add Variation</button>\
                   </div>\
                 </div>",
                esc(&cents_to_decimal_str(
                    p.regular_price_cents,
                    &settings.currency
                )),
            );
        } else {
            out.push_str(
                "<p style=\"color:#646970;margin:0\">Select <strong>Variable product</strong> in the Product data dropdown above and save this product to add and manage variations.</p>",
            );
        }
        out.push_str("</div>");

        // Panel 7: Advanced
        let _ = write!(
            out,
            "<div class=\"wc-product-panel\" data-wc-panel=\"advanced\">\
               <div class=\"wc-opt-row\"><label>Menu order {}</label><div class=\"wc-opt-field\">\
                 <input type=\"number\" name=\"menu_order\" value=\"{}\" style=\"width:100px\">\
                 <span class=\"wc-opt-desc\">Custom ordering position in catalog loops.</span>\
               </div></div>\
               <div class=\"wc-opt-row\"><label>Catalog visibility</label><div class=\"wc-opt-field\">\
                 <select name=\"catalog_visibility\" style=\"min-width:210px\">\
                   <option value=\"visible\"{}>Shop and search results</option>\
                   <option value=\"catalog\"{}>Shop only</option>\
                   <option value=\"search\"{}>Search results only</option>\
                   <option value=\"hidden\"{}>Hidden</option>\
                 </select>\
               </div></div>\
             </div>",
            wc_help_tip("Custom ordering position for catalog display."),
            p.menu_order,
            sel_eq(
                if p.catalog_visibility.is_empty() {
                    "visible"
                } else {
                    p.catalog_visibility.as_str()
                },
                "visible"
            ),
            sel_eq(&p.catalog_visibility, "catalog"),
            sel_eq(&p.catalog_visibility, "search"),
            sel_eq(&p.catalog_visibility, "hidden"),
        );

        out.push_str("</div></div></div>"); // end Product Data metabox

        // Product Short Description Metabox
        let _ = write!(
            out,
            "<div class=\"wc-postbox\">\
               <div class=\"wc-postbox-header\"><h2>Product short description</h2></div>\
               <div class=\"wc-postbox-body\" style=\"padding:12px\">\
                 <textarea name=\"short_description\" rows=\"3\" class=\"large-text\" placeholder=\"Short summary shown beside the product image and Add to Cart button…\">{}</textarea>\
               </div>\
             </div>\
             </div>", // close left column
            esc(&p.short_description),
        );

        // --- Right Sidebar Metaboxes: Publish, Product categories, Product tags, Product image, Product gallery ---
        let img_preview = if !p.image_url.trim().is_empty() {
            format!(
                "<img class=\"wc-img-preview\" src=\"{}\" alt=\"{}\">",
                esc(&p.image_url),
                esc(&p.name)
            )
        } else {
            String::new()
        };
        let mut gallery_thumbs = String::from(
            "<div id=\"wpc-gallery-preview\" style=\"display:flex;gap:6px;flex-wrap:wrap;margin-bottom:8px\">",
        );
        for url in &p.gallery_urls {
            let _ = write!(
                gallery_thumbs,
                "<span class=\"wc-thumb-box\"><img src=\"{}\" alt=\"Gallery\"></span>",
                esc(url)
            );
        }
        gallery_thumbs.push_str("</div>");
        let mut gallery_media_picker = String::new();
        if !media_items.is_empty() {
            gallery_media_picker.push_str(
                "<select style=\"width:100%;margin-top:6px\" onchange=\"if(this.value){var ta=document.getElementById('wpc-gallery-urls');if(ta){ta.value=(ta.value.trim()?ta.value.trim()+'\\n':'')+this.value;wcUpdateGalleryPreview();}this.value='';}\"><option value=\"\">Add gallery image from Media Library…</option>",
            );
            for m in &media_items {
                let label = if m.title.is_empty() {
                    format!("Media #{}", m.id)
                } else {
                    m.title.clone()
                };
                let _ = write!(
                    gallery_media_picker,
                    "<option value=\"{}\">{} (#{})</option>",
                    esc(&m.url),
                    esc(&label),
                    m.id
                );
            }
            gallery_media_picker.push_str("</select>");
        }
        let published_on = if p.created_at.trim().is_empty() {
            "Immediately".to_owned()
        } else {
            format_wc_date(&p.created_at).0
        };
        let cat_vis_label = match p.catalog_visibility.as_str() {
            "catalog" => "Shop only",
            "search" => "Search results only",
            "hidden" => "Hidden",
            _ => "Shop and search results",
        };
        let preview_btn = if p.id > 0 && !p.slug.is_empty() {
            format!(
                "<a class=\"button button-small\" href=\"/product/{}/\" target=\"_blank\" rel=\"noopener\">Preview</a>",
                esc(&p.slug)
            )
        } else {
            "<a class=\"button button-small\" href=\"/shop/\" target=\"_blank\" rel=\"noopener\">Preview</a>".to_owned()
        };

        let _ = write!(
            out,
            "<div>\
               <div class=\"wc-postbox\">\
                 <div class=\"wc-postbox-header\"><h2>Publish</h2></div>\
                 <div class=\"wc-postbox-body\">\
                   <div class=\"wc-pub-top\">\
                     <button type=\"button\" class=\"button button-small\" onclick=\"document.getElementById('wpc-status-select').value='draft';document.getElementById('wpc-product-form').submit();\">Save Draft</button>\
                     {preview_btn}\
                   </div>\
                   <div class=\"wc-pub-row\">\
                     <span class=\"dashicons dashicons-post-status\"></span>\
                     <span>Status:</span>\
                     <select id=\"wpc-status-select\" name=\"status\" style=\"min-height:26px;height:26px;font-size:12px;margin-left:auto\">\
                       <option value=\"publish\"{}>Published</option>\
                       <option value=\"draft\"{}>Draft</option>\
                       <option value=\"private\"{}>Private</option>\
                     </select>\
                   </div>\
                   <div class=\"wc-pub-row\"><span class=\"dashicons dashicons-visibility\"></span><span>Visibility: <strong>Public</strong></span></div>\
                   <div class=\"wc-pub-row\"><span class=\"dashicons dashicons-calendar-alt\"></span><span>Published on: <strong>{}</strong></span></div>\
                   <div class=\"wc-pub-row\"><span class=\"dashicons dashicons-store\"></span><span>Catalog visibility: <strong>{cat_vis_label}</strong></span></div>\
                   <p style=\"margin:10px 0 0;padding-top:8px;border-top:1px solid #f0f0f1\"><label style=\"cursor:pointer;font-size:12.5px\"><input type=\"checkbox\" name=\"featured\" value=\"1\"{}> Featured product</label></p>\
                 </div>\
                 <div class=\"wc-major-actions\">\
                   {}\
                   <button type=\"submit\" class=\"button button-primary\">{}</button>\
                 </div>\
               </div>\
               <div class=\"wc-postbox\">\
                 <div class=\"wc-postbox-header\"><h2>Product categories</h2></div>\
                 <div class=\"wc-postbox-body\">\
                   <div class=\"wc-cat-tabs\">\
                     <button type=\"button\" class=\"wc-cat-tab is-active\" onclick=\"wcCatTab(this,'all')\">All categories</button>\
                     <button type=\"button\" class=\"wc-cat-tab\" onclick=\"wcCatTab(this,'popular')\">Most used</button>\
                   </div>\
                   <div id=\"wc-cat-checklist\" class=\"wc-cat-checklist\">{cat_checklist}</div>\
                   <a href=\"admin.php?page={SLUG_CATEGORIES}\" style=\"font-size:12.5px\">+ Add new category</a>\
                 </div>\
               </div>\
               <div class=\"wc-postbox\">\
                 <div class=\"wc-postbox-header\"><h2>Product tags</h2></div>\
                 <div class=\"wc-postbox-body\">\
                   <input type=\"text\" name=\"product_tags\" value=\"{}\" style=\"width:100%\" placeholder=\"summer, featured, organic\">\
                   <span class=\"wc-opt-desc\">Separate tags with commas.</span>\
                 </div>\
               </div>\
               <div class=\"wc-postbox\">\
                 <div class=\"wc-postbox-header\"><h2>Product image</h2></div>\
                 <div class=\"wc-postbox-body\">\
                   {img_preview}\
                   <input type=\"url\" id=\"wpc-img-url\" name=\"image_url\" value=\"{}\" style=\"width:100%\" placeholder=\"https://…/product.jpg\">\
                   {media_picker}\
                 </div>\
               </div>\
               <div class=\"wc-postbox\">\
                 <div class=\"wc-postbox-header\"><h2>Product gallery</h2></div>\
                 <div class=\"wc-postbox-body\">\
                   {gallery_thumbs}\
                   <textarea id=\"wpc-gallery-urls\" name=\"gallery_urls\" rows=\"3\" style=\"width:100%\" oninput=\"wcUpdateGalleryPreview()\" placeholder=\"One gallery image URL per line\">{}</textarea>\
                   {gallery_media_picker}\
                   <span class=\"wc-opt-desc\">Add one image URL per line for the storefront gallery strip.</span>\
                 </div>\
               </div>\
             </div>\
             </div></form>",
            sel_eq(&p.status, "publish"),
            sel_eq(&p.status, "draft"),
            sel_eq(&p.status, "private"),
            esc(&published_on),
            chk(p.featured),
            if p.id > 0 {
                "<button type=\"submit\" form=\"wpc-del-prod-form\" class=\"button-link\" style=\"color:#b32d2e;text-decoration:none;font-size:12.5px;cursor:pointer\">Move to Trash</button>".to_owned()
            } else {
                format!(
                    "<a href=\"admin.php?page={SLUG_PRODUCTS}\" style=\"font-size:12.5px\">Cancel</a>"
                )
            },
            if p.id > 0 { "Update" } else { "Publish" },
            esc(&current_tags),
            esc(&p.image_url),
            esc(&p.gallery_urls.join("\n")),
        );

        // External non-nested POST forms for Delete Product & Variations
        if p.id > 0 {
            let _ = write!(
                out,
                "<form id=\"wpc-del-prod-form\" method=\"post\" style=\"display:none\">\
                   <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                   <input type=\"hidden\" name=\"action\" value=\"delete_product\">\
                   <input type=\"hidden\" name=\"product_id\" value=\"{}\">\
                 </form>",
                esc(&nonce),
                p.id,
            );
            if p.product_type == ProductType::Variable {
                let _ = write!(
                    out,
                    "<form id=\"wpc-gen-vars-form\" method=\"post\" style=\"display:none\">\
                       <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                       <input type=\"hidden\" name=\"action\" value=\"generate_variations\">\
                       <input type=\"hidden\" name=\"product_id\" value=\"{}\">\
                     </form>\
                     <form id=\"wpc-add-var-form\" method=\"post\" style=\"display:none\">\
                       <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                       <input type=\"hidden\" name=\"action\" value=\"add_variation\">\
                       <input type=\"hidden\" name=\"product_id\" value=\"{}\">\
                     </form>",
                    esc(&nonce),
                    p.id,
                    esc(&nonce),
                    p.id,
                );
                for v in &vars {
                    let _ = write!(
                        out,
                        "<form id=\"wpc-del-var-{}\" method=\"post\" style=\"display:none\">\
                           <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                           <input type=\"hidden\" name=\"action\" value=\"delete_variation\">\
                           <input type=\"hidden\" name=\"edit\" value=\"{}\">\
                           <input type=\"hidden\" name=\"variation_id\" value=\"{}\">\
                         </form>",
                        v.id,
                        esc(&nonce),
                        p.id,
                        v.id,
                    );
                }
            }
        }

        // Vanilla JS helpers: Product Data tabs, Classic Editor quicktags, Category All/Most used tabs
        out.push_str(
            "<script>(function(){\
               var box=document.getElementById('woocommerce-product-data');\
               if(box){\
                 var btns=box.querySelectorAll('[data-wc-tab]');\
                 var panels=box.querySelectorAll('[data-wc-panel]');\
                 btns.forEach(function(btn){\
                   btn.addEventListener('click',function(){\
                     var target=btn.getAttribute('data-wc-tab');\
                     btns.forEach(function(b){b.classList.toggle('is-active',b===btn);});\
                     panels.forEach(function(p){p.classList.toggle('is-active',p.getAttribute('data-wc-panel')===target);});\
                   });\
                 });\
               }\
               window.wcFmt=function(open,close){\
                 var ta=document.getElementById('wpc-desc-editor');if(!ta)return;\
                 var s=ta.selectionStart,e=ta.selectionEnd,v=ta.value;\
                 var sel=v.substring(s,e);\
                 ta.value=v.substring(0,s)+open+sel+close+v.substring(e);\
                 ta.focus();ta.selectionStart=s+open.length;ta.selectionEnd=s+open.length+sel.length;\
               };\
               window.wcFmtLink=function(){\
                 var url=prompt('Enter URL:','https://');if(!url)return;\
                 window.wcFmt('<a href=\"'+url+'\">','</a>');\
               };\
               window.wcInsertMedia=function(){\
                 var img=document.getElementById('wpc-img-url');\
                 var url=(img&&img.value)?img.value:prompt('Image URL to insert:','https://');\
                 if(!url)return;\
                 window.wcFmt('<img src=\"'+url+'\" alt=\"\" />','');\
               };\
               window.wcSwitchEditorMode=function(btn,mode){\
                 var tabs=btn.parentElement.querySelectorAll('.wc-editor-tab');\
                 tabs.forEach(function(t){t.classList.toggle('is-active',t===btn);});\
                 var ta=document.getElementById('wpc-desc-editor');\
                 if(ta)ta.style.fontFamily=(mode==='code')?'ui-monospace,SFMono-Regular,Menlo,monospace':'inherit';\
               };\
               window.wcCatTab=function(btn,mode){\
                 var tabs=btn.parentElement.querySelectorAll('.wc-cat-tab');\
                 tabs.forEach(function(t){t.classList.toggle('is-active',t===btn);});\
                 var list=document.getElementById('wc-cat-checklist');if(!list)return;\
                 list.querySelectorAll('label').forEach(function(lbl){\
                   lbl.style.display=(mode==='all'||lbl.getAttribute('data-popular')==='1')?'block':'none';\
                 });\
               };\
               window.wcUpdateGalleryPreview=function(){\
                 var ta=document.getElementById('wpc-gallery-urls');\
                 var box=document.getElementById('wpc-gallery-preview');\
                 if(!ta||!box)return;\
                 while(box.firstChild)box.removeChild(box.firstChild);\
                 ta.value.split(/\\r?\\n/).forEach(function(raw){\
                   var u=raw.trim();if(!u)return;\
                   var span=document.createElement('span');span.className='wc-thumb-box';\
                   var img=document.createElement('img');img.src=u;img.alt='Gallery';\
                   span.appendChild(img);box.appendChild(span);\
                 });\
               };\
             })();</script></div>",
        );
        return AdminPageResponse::Html(out);
    }

    // --- Native WordPress / WooCommerce Products List Table ---
    let search = req.get_str("s").unwrap_or_default();
    let status_filter = req.get_str("status").filter(|s| !s.trim().is_empty());
    let type_filter = req.get_str("product_type").filter(|s| !s.trim().is_empty());
    let cat_filter = req
        .get_str("category_id")
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&id| id > 0);
    let stock_filter = req.get_str("stock_status").filter(|s| !s.trim().is_empty());
    let show_import = req.get_str("import").as_deref() == Some("1");

    let all_prods = list_products(
        cx,
        &ProductFilter {
            per_page: 250,
            ..Default::default()
        },
    )
    .map(|p| p.products)
    .unwrap_or_default();
    let cnt_all = all_prods.len();
    let cnt_pub = all_prods.iter().filter(|p| p.status == "publish").count();
    let cnt_draft = all_prods.iter().filter(|p| p.status == "draft").count();

    let mut products = list_products(
        cx,
        &ProductFilter {
            search: (!search.is_empty()).then(|| search.clone()),
            status: status_filter.clone(),
            product_type: type_filter.clone(),
            category_id: cat_filter,
            per_page: 100,
            ..Default::default()
        },
    )
    .map(|p| p.products)
    .unwrap_or_default();
    if let Some(ref sf) = stock_filter {
        products.retain(|p| p.stock_status == *sf);
    }

    let cat_map: HashMap<i64, String> = categories.iter().map(|c| (c.id, c.name.clone())).collect();
    // Preload product -> tag names map for clean Tags column
    let mut prod_tags_map: HashMap<i64, Vec<String>> = HashMap::new();
    let prefix = cx.host_table_prefix();
    if let Ok(rows) = cx.host_db_query(&format!(
        "SELECT l.product_id, t.name FROM {prefix}wc_product_tag_links l \
         INNER JOIN {prefix}wc_product_tags t ON t.id = l.tag_id ORDER BY t.name ASC"
    )) {
        for r in &rows {
            if let Some(pid) = row_i64(r, "product_id") {
                let name = row_str(r, "name");
                if !name.is_empty() {
                    prod_tags_map.entry(pid).or_default().push(name);
                }
            }
        }
    }

    let header = wc_admin_header(cx, &settings, SLUG_PRODUCTS, &[("Products", None)]);
    let import_style = if show_import {
        "display:block"
    } else {
        "display:none"
    };
    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\">\
         <div class=\"wc-page-head\">\
           <h1 class=\"wp-heading-inline\">Products</h1>\
           <a class=\"page-title-action\" href=\"admin.php?page={SLUG_PRODUCT_NEW}\">Add New</a>\
           <a class=\"page-title-action\" href=\"admin.php?page={SLUG_PRODUCTS}&amp;import=1\" onclick=\"var el=document.getElementById('wc-csv-import-panel');if(el){{el.style.display=(el.style.display==='none')?'block':'none';}}return false;\">Import</a>\
           <a class=\"page-title-action\" href=\"admin.php?page={SLUG_PRODUCTS}&amp;export_csv=1\">Export</a>\
         </div>{}\
         <div id=\"wc-csv-import-panel\" class=\"wc-card\" style=\"{import_style};margin-bottom:14px\">\
           <div class=\"wc-card-header\">\
             <h2>Import Products from Commerce CSV</h2>\
             <button type=\"button\" class=\"button button-small\" onclick=\"document.getElementById('wc-csv-import-panel').style.display='none'\">Close</button>\
           </div>\
           <div class=\"wc-card-body\">\
             <form method=\"post\">\
               <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
               <input type=\"hidden\" name=\"action\" value=\"import_csv\">\
               <textarea name=\"csv_data\" rows=\"5\" class=\"large-text code\" placeholder=\"Name,SKU,Regular price,Categories,Stock&#10;Coffee Mug,MUG-1,19.99,Kitchen,20\" required></textarea>\
               <p><label><input type=\"checkbox\" name=\"update_existing\" value=\"1\" checked> Update existing products matching SKU</label></p>\
               <button type=\"submit\" class=\"button button-primary\">Run CSV Importer</button>\
             </form>\
           </div>\
         </div>",
        notice_html(notice),
        esc(&nonce),
    );

    let all_cls = if status_filter.is_none() {
        " class=\"current\""
    } else {
        ""
    };
    let pub_cls = if status_filter.as_deref() == Some("publish") {
        " class=\"current\""
    } else {
        ""
    };
    let draft_cls = if status_filter.as_deref() == Some("draft") {
        " class=\"current\""
    } else {
        ""
    };

    let mut cat_filter_opts = String::from("<option value=\"\">Select a category</option>");
    for c in &categories {
        let sel = if cat_filter == Some(c.id) {
            " selected"
        } else {
            ""
        };
        let _ = write!(
            cat_filter_opts,
            "<option value=\"{}\"{sel}>{} ({})</option>",
            c.id,
            esc(&c.name),
            c.count
        );
    }

    let items_label = render_items_count(products.len());
    let _ = write!(
        out,
        "<div class=\"wc-table-toolbar\">\
           <ul class=\"subsubsub\" style=\"margin:0\">\
             <li><a href=\"admin.php?page={SLUG_PRODUCTS}\"{all_cls}>All <span class=\"count\">({cnt_all})</span></a></li> | \
             <li><a href=\"admin.php?page={SLUG_PRODUCTS}&amp;status=publish\"{pub_cls}>Published <span class=\"count\">({cnt_pub})</span></a></li> | \
             <li><a href=\"admin.php?page={SLUG_PRODUCTS}&amp;status=draft\"{draft_cls}>Draft <span class=\"count\">({cnt_draft})</span></a></li>\
           </ul>\
           <form method=\"get\" class=\"search-box\" style=\"margin:0;display:flex;gap:6px;align-items:center\">\
             <input type=\"hidden\" name=\"page\" value=\"{SLUG_PRODUCTS}\">\
             <input type=\"search\" name=\"s\" value=\"{}\" placeholder=\"Search products or SKU…\">\
             <button type=\"submit\" class=\"button\">Search products</button>\
           </form>\
         </div>\
         <div class=\"tablenav top wc-tablenav\">\
           <div class=\"wc-tablenav-left\">\
             <select name=\"bulk_action\" form=\"wc-products-bulk-form\">\
               <option value=\"\">Bulk actions</option>\
               <option value=\"publish\">Publish</option>\
               <option value=\"draft\">Set to Draft</option>\
               <option value=\"delete\">Delete</option>\
             </select>\
             <button type=\"submit\" form=\"wc-products-bulk-form\" class=\"button action\">Apply</button>\
             <form method=\"get\" style=\"display:inline-flex;gap:6px;align-items:center;flex-wrap:wrap;margin:0 0 0 6px\">\
               <input type=\"hidden\" name=\"page\" value=\"{SLUG_PRODUCTS}\">\
               <select name=\"category_id\">{cat_filter_opts}</select>\
               <select name=\"product_type\">\
                 <option value=\"\">Filter by product type</option>\
                 <option value=\"simple\"{}>Simple product</option>\
                 <option value=\"variable\"{}>Variable product</option>\
                 <option value=\"grouped\"{}>Grouped product</option>\
                 <option value=\"digital\"{}>Digital product</option>\
                 <option value=\"external\"{}>External/Affiliate</option>\
               </select>\
               <select name=\"stock_status\">\
                 <option value=\"\">Filter by stock status</option>\
                 <option value=\"instock\"{}>In stock</option>\
                 <option value=\"outofstock\"{}>Out of stock</option>\
                 <option value=\"onbackorder\"{}>On backorder</option>\
               </select>\
               <button type=\"submit\" class=\"button\">Filter</button>\
             </form>\
           </div>\
           <div class=\"tablenav-pages one-page\"><span class=\"wc-displaying-num\">{items_label}</span></div>\
         </div>\
         <form id=\"wc-products-bulk-form\" method=\"post\">\
           <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
           <input type=\"hidden\" name=\"action\" value=\"bulk_products\">\
           <table class=\"wp-list-table widefat fixed striped posts wc-products-table\">\
             <thead><tr>\
               <th class=\"manage-column column-cb check-column\"><input type=\"checkbox\" aria-label=\"Select all products\" onclick=\"document.querySelectorAll('.wc-prod-cb').forEach(function(cb){{cb.checked=this.checked;}},this)\"></th>\
               <th style=\"width:52px;text-align:center\"><span class=\"dashicons dashicons-format-image\" title=\"Image\"></span></th>\
               <th style=\"width:22%\">Name</th>\
               <th style=\"width:11%\">SKU</th>\
               <th style=\"width:12%\">Stock</th>\
               <th style=\"width:12%\">Price</th>\
               <th style=\"width:13%\">Categories</th>\
               <th style=\"width:10%\">Tags</th>\
               <th style=\"width:38px;text-align:center\" title=\"Featured\">&#9733;</th>\
               <th style=\"width:11%\">Date</th>\
             </tr></thead><tbody>",
        esc(&search),
        sel_eq(type_filter.as_deref().unwrap_or(""), "simple"),
        sel_eq(type_filter.as_deref().unwrap_or(""), "variable"),
        sel_eq(type_filter.as_deref().unwrap_or(""), "grouped"),
        sel_eq(type_filter.as_deref().unwrap_or(""), "digital"),
        sel_eq(type_filter.as_deref().unwrap_or(""), "external"),
        sel_eq(stock_filter.as_deref().unwrap_or(""), "instock"),
        sel_eq(stock_filter.as_deref().unwrap_or(""), "outofstock"),
        sel_eq(stock_filter.as_deref().unwrap_or(""), "onbackorder"),
        esc(&nonce),
    );

    for p in &products {
        let thumb = if !p.image_url.trim().is_empty() {
            format!(
                "<span class=\"wc-thumb-box\"><img src=\"{}\" alt=\"\"></span>",
                esc(&p.image_url)
            )
        } else {
            format!("<span class=\"wc-thumb-box\">{SVG_IMG_PLACEHOLDER}</span>")
        };
        let stock_html = match p.stock_status.as_str() {
            "outofstock" => "<span class=\"wc-stock-out\">Out of stock</span>".to_owned(),
            "onbackorder" => "<span class=\"wc-stock-backorder\">On backorder</span>".to_owned(),
            _ => {
                if p.manage_stock {
                    format!(
                        "<span class=\"wc-stock-in\">In stock</span> ({})",
                        p.stock_quantity
                    )
                } else {
                    "<span class=\"wc-stock-in\">In stock</span>".to_owned()
                }
            }
        };
        let price_html = if let Some(sale) = p.sale_price_cents
            && sale < p.regular_price_cents
        {
            format!(
                "<del style=\"color:#8c8f94\">{}</del> <ins style=\"text-decoration:none;font-weight:600\">{}</ins>",
                esc(&settings.format_price(p.regular_price_cents)),
                esc(&settings.format_price(sale))
            )
        } else {
            esc(&settings.format_price(p.regular_price_cents))
        };
        let cats_html = if p.category_ids.is_empty() {
            "&ndash;".to_owned()
        } else {
            p.category_ids
                .iter()
                .filter_map(|cid| {
                    cat_map.get(cid).map(|n| {
                        format!(
                            "<a href=\"admin.php?page={SLUG_PRODUCTS}&amp;category_id={cid}\">{}</a>",
                            esc(n)
                        )
                    })
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let tags_html = prod_tags_map
            .get(&p.id)
            .filter(|v| !v.is_empty())
            .map(|v| v.iter().map(|t| esc(t)).collect::<Vec<_>>().join(", "))
            .unwrap_or_else(|| "&ndash;".into());
        let featured_btn = if p.featured {
            format!(
                "<button type=\"submit\" form=\"wc-feat-prod-{}\" class=\"button-link\" title=\"Featured (click to unfeature)\" style=\"color:#2271b1;font-size:15px;text-decoration:none;cursor:pointer\">&#9733;</button>",
                p.id
            )
        } else {
            format!(
                "<button type=\"submit\" form=\"wc-feat-prod-{}\" class=\"button-link\" title=\"Not featured (click to feature)\" style=\"color:#c3c4c7;font-size:15px;text-decoration:none;cursor:pointer\">&#9734;</button>",
                p.id
            )
        };
        let draft_tag = if p.status != "publish" {
            let label = if p.status == "draft" {
                "Draft"
            } else {
                p.status.as_str()
            };
            format!(
                " &mdash; <span style=\"color:#50575e;font-weight:600\">{}</span>",
                esc(label)
            )
        } else {
            String::new()
        };
        let (date_str, _) = format_wc_date(&p.created_at);
        let sku_text = if p.sku.trim().is_empty() {
            "&ndash;".to_owned()
        } else {
            esc(&p.sku)
        };
        let qe_reg_price = cents_to_decimal_str(p.regular_price_cents, &settings.currency);
        let qe_sale_price = p
            .sale_price_cents
            .map(|c| cents_to_decimal_str(c, &settings.currency))
            .unwrap_or_default();
        let _ = write!(
            out,
            "<tr class=\"wc-prod-row\">\
               <th scope=\"row\" class=\"check-column\"><input type=\"checkbox\" class=\"wc-prod-cb\" name=\"product_ids[]\" value=\"{}\"></th>\
               <td style=\"text-align:center\">{thumb}</td>\
               <td class=\"column-primary\">\
                 <strong><a href=\"admin.php?page={SLUG_PRODUCTS}&amp;action=edit&amp;id={}\">{}</a></strong>{draft_tag}\
                 <div class=\"row-actions\">\
                   <span style=\"color:#646970\">ID: {}</span> | \
                   <a href=\"admin.php?page={SLUG_PRODUCTS}&amp;action=edit&amp;id={}\">Edit</a> | \
                   <button type=\"button\" class=\"button-link\" onclick=\"wcToggleQuickEdit({})\">Quick Edit</button> | \
                   <button type=\"submit\" form=\"wc-dup-prod-{}\" class=\"button-link\">Duplicate</button> | \
                   <a href=\"/product/{}/\" target=\"_blank\">View</a> | \
                   <span class=\"trash\"><button type=\"submit\" form=\"wc-del-prod-{}\" class=\"button-link\">Trash</button></span>\
                 </div>\
               </td>\
               <td class=\"wc-sku-cell\">{sku_text}</td>\
               <td>{stock_html}</td>\
               <td>{price_html}</td>\
               <td>{cats_html}</td>\
               <td style=\"color:#50575e;font-size:12.5px\">{tags_html}</td>\
               <td style=\"text-align:center\">{featured_btn}</td>\
               <td style=\"font-size:12px;color:#50575e\">{}<br>{}</td>\
             </tr>\
             <tr id=\"wc-qe-row-{}\" class=\"inline-edit-row wc-quick-edit-row\">\
               <td colspan=\"10\" style=\"padding:0\">\
                 <div class=\"wc-quick-edit-box\">\
                   <div class=\"wc-quick-edit-title\">Quick Edit &mdash; Product #{}</div>\
                   <div class=\"wc-quick-edit-grid\">\
                     <div class=\"wc-quick-edit-field\"><label>Title</label><input type=\"text\" form=\"wc-qe-form-{}\" name=\"qe_name\" value=\"{}\" required></div>\
                     <div class=\"wc-quick-edit-field\"><label>Slug</label><input type=\"text\" form=\"wc-qe-form-{}\" name=\"qe_slug\" value=\"{}\"></div>\
                     <div class=\"wc-quick-edit-field\"><label>SKU</label><input type=\"text\" form=\"wc-qe-form-{}\" name=\"qe_sku\" value=\"{}\"></div>\
                     <div class=\"wc-quick-edit-field\"><label>Regular price ({})</label><input type=\"text\" form=\"wc-qe-form-{}\" name=\"qe_regular_price\" value=\"{}\"></div>\
                     <div class=\"wc-quick-edit-field\"><label>Sale price ({})</label><input type=\"text\" form=\"wc-qe-form-{}\" name=\"qe_sale_price\" value=\"{}\" placeholder=\"Optional\"></div>\
                     <div class=\"wc-quick-edit-field\"><label>Stock qty</label><input type=\"number\" form=\"wc-qe-form-{}\" name=\"qe_stock_quantity\" value=\"{}\"></div>\
                     <div class=\"wc-quick-edit-field\"><label>Stock status</label>\
                       <select form=\"wc-qe-form-{}\" name=\"qe_stock_status\">\
                         <option value=\"instock\"{}>In stock</option>\
                         <option value=\"outofstock\"{}>Out of stock</option>\
                         <option value=\"onbackorder\"{}>On backorder</option>\
                       </select>\
                     </div>\
                     <div class=\"wc-quick-edit-field\"><label>Status</label>\
                       <select form=\"wc-qe-form-{}\" name=\"qe_status\">\
                         <option value=\"publish\"{}>Published</option>\
                         <option value=\"draft\"{}>Draft</option>\
                         <option value=\"private\"{}>Private</option>\
                       </select>\
                     </div>\
                     <div class=\"wc-quick-edit-field\" style=\"display:flex;flex-direction:column;justify-content:flex-end;gap:6px;padding-bottom:3px\">\
                       <label style=\"display:inline-flex;align-items:center;gap:6px;font-weight:500;margin:0;cursor:pointer\"><input type=\"checkbox\" form=\"wc-qe-form-{}\" name=\"qe_manage_stock\" value=\"1\"{}> Manage stock</label>\
                       <label style=\"display:inline-flex;align-items:center;gap:6px;font-weight:500;margin:0;cursor:pointer\"><input type=\"checkbox\" form=\"wc-qe-form-{}\" name=\"qe_featured\" value=\"1\"{}> Featured</label>\
                     </div>\
                   </div>\
                   <div class=\"wc-quick-edit-actions\">\
                     <button type=\"button\" class=\"button\" onclick=\"wcToggleQuickEdit({})\">Cancel</button>\
                     <button type=\"submit\" form=\"wc-qe-form-{}\" class=\"button button-primary\">Update</button>\
                   </div>\
                 </div>\
               </td>\
             </tr>",
            p.id,
            p.id,
            esc(&p.name),
            p.id,
            p.id,
            p.id,
            p.id,
            esc(&p.slug),
            p.id,
            if p.status == "publish" {
                "Published"
            } else {
                "Draft"
            },
            esc(&date_str),
            p.id,
            p.id,
            p.id,
            esc(&p.name),
            p.id,
            esc(&p.slug),
            p.id,
            esc(&p.sku),
            esc(&settings.currency),
            p.id,
            esc(&qe_reg_price),
            esc(&settings.currency),
            p.id,
            esc(&qe_sale_price),
            p.id,
            p.stock_quantity,
            p.id,
            sel_eq(&p.stock_status, "instock"),
            sel_eq(&p.stock_status, "outofstock"),
            sel_eq(&p.stock_status, "onbackorder"),
            p.id,
            sel_eq(&p.status, "publish"),
            sel_eq(&p.status, "draft"),
            sel_eq(&p.status, "private"),
            p.id,
            chk(p.manage_stock),
            p.id,
            chk(p.featured),
            p.id,
            p.id,
        );
    }
    if products.is_empty() {
        out.push_str("<tr><td colspan=\"10\">No products found. Click <strong>Add New</strong> or seed sample products from <a href=\"admin.php?page=wprs-commerce\">Home</a>.</td></tr>");
    }
    out.push_str("</tbody></table></form>");
    for p in &products {
        let _ = write!(
            out,
            "<form id=\"wc-del-prod-{}\" method=\"post\" style=\"display:none\">\
               <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
               <input type=\"hidden\" name=\"action\" value=\"delete_product\">\
               <input type=\"hidden\" name=\"product_id\" value=\"{}\">\
             </form>\
             <form id=\"wc-feat-prod-{}\" method=\"post\" style=\"display:none\">\
               <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
               <input type=\"hidden\" name=\"action\" value=\"toggle_featured\">\
               <input type=\"hidden\" name=\"product_id\" value=\"{}\">\
             </form>\
             <form id=\"wc-dup-prod-{}\" method=\"post\" style=\"display:none\">\
               <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
               <input type=\"hidden\" name=\"action\" value=\"duplicate\">\
               <input type=\"hidden\" name=\"product_id\" value=\"{}\">\
             </form>\
             <form id=\"wc-qe-form-{}\" method=\"post\" style=\"display:none\">\
               <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
               <input type=\"hidden\" name=\"action\" value=\"quick_edit\">\
               <input type=\"hidden\" name=\"product_id\" value=\"{}\">\
             </form>",
            p.id,
            esc(&nonce),
            p.id,
            p.id,
            esc(&nonce),
            p.id,
            p.id,
            esc(&nonce),
            p.id,
            p.id,
            esc(&nonce),
            p.id,
        );
    }
    out.push_str(
        "<script>function wcToggleQuickEdit(id){\
           var target=document.getElementById('wc-qe-row-'+id);\
           if(!target)return;\
           var opening=!target.classList.contains('is-open');\
           document.querySelectorAll('.wc-quick-edit-row.is-open').forEach(function(r){r.classList.remove('is-open');});\
           if(opening)target.classList.add('is-open');\
         }</script></div>",
    );
    AdminPageResponse::Html(out)
}

// --- 4. Categories, Tags, Attributes & Reviews ---

fn handle_categories<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    if req.is_post() {
        match req.post_str("action").as_deref() {
            Some("create_category") => {
                let cat = ProductCategory {
                    name: req.post_str("name").unwrap_or_default(),
                    slug: req.post_str("slug").unwrap_or_default(),
                    description: req.post_str("description").unwrap_or_default(),
                    ..Default::default()
                };
                match create_category(cx, cat) {
                    Ok(c) => notice = Some((false, format!("Category '{}' created.", c.name))),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_category") => {
                if let Some(id) = req
                    .post_str("category_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let _ = delete_category(cx, id);
                    notice = Some((false, "Category deleted.".into()));
                }
            }
            Some("create_tag") => {
                let tag = crate::tags_attrs::ProductTag {
                    name: req.post_str("name").unwrap_or_default(),
                    slug: req.post_str("slug").unwrap_or_default(),
                    description: req.post_str("description").unwrap_or_default(),
                    ..Default::default()
                };
                match crate::tags_attrs::create_tag(cx, tag) {
                    Ok(t) => notice = Some((false, format!("Tag '{}' created.", t.name))),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_tag") => {
                if let Some(id) = req.post_str("tag_id").and_then(|s| s.parse::<i64>().ok()) {
                    let _ = crate::tags_attrs::delete_tag(cx, id);
                    notice = Some((false, "Tag deleted.".into()));
                }
            }
            Some("create_attribute") => {
                let attr = crate::tags_attrs::GlobalAttribute {
                    name: req.post_str("name").unwrap_or_default(),
                    slug: req.post_str("slug").unwrap_or_default(),
                    ..Default::default()
                };
                match crate::tags_attrs::create_attribute(cx, attr) {
                    Ok(a) => notice = Some((false, format!("Attribute '{}' created.", a.name))),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_attribute") => {
                if let Some(id) = req.post_str("attr_id").and_then(|s| s.parse::<i64>().ok()) {
                    let _ = crate::tags_attrs::delete_attribute(cx, id);
                    notice = Some((false, "Attribute deleted.".into()));
                }
            }
            _ => {}
        }
    }
    let search = req.get_str("s").unwrap_or_default();
    let mut cats = list_categories(cx).unwrap_or_default();
    if !search.trim().is_empty() {
        let q = search.trim().to_ascii_lowercase();
        cats.retain(|c| {
            c.name.to_ascii_lowercase().contains(&q) || c.slug.to_ascii_lowercase().contains(&q)
        });
    }
    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let header = wc_admin_header(
        cx,
        &settings,
        SLUG_CATEGORIES,
        &[
            ("Products", Some("admin.php?page=wprs-commerce-products")),
            ("Categories", None),
        ],
    );
    let items_label = render_items_count(cats.len());

    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\">\
         <div class=\"wc-page-head\">\
           <h1 class=\"wp-heading-inline\">Product categories</h1>\
           <a class=\"page-title-action\" href=\"admin.php?page={SLUG_TAGS}\">Tags</a>\
           <a class=\"page-title-action\" href=\"admin.php?page={SLUG_ATTRIBUTES}\">Attributes</a>\
         </div>{}\
         <div class=\"wc-tax-grid\">\
           <div class=\"wc-postbox\">\
             <div class=\"wc-postbox-header\"><h2>Add new category</h2></div>\
             <div class=\"wc-postbox-body\">\
               <form method=\"post\">\
                 <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"action\" value=\"create_category\">\
                 <p style=\"margin-top:0\"><label style=\"display:block;font-weight:600;margin-bottom:4px\">Name</label>\
                   <input type=\"text\" name=\"name\" style=\"width:100%\" required>\
                   <span class=\"wc-opt-desc\">The name is how it appears on your storefront.</span></p>\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Slug</label>\
                   <input type=\"text\" name=\"slug\" style=\"width:100%\" placeholder=\"auto-generated\">\
                   <span class=\"wc-opt-desc\">The &ldquo;slug&rdquo; is the URL-friendly version of the name.</span></p>\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Description</label>\
                   <textarea name=\"description\" rows=\"4\" style=\"width:100%\"></textarea></p>\
                 <button type=\"submit\" class=\"button button-primary\">Add new category</button>\
               </form>\
             </div>\
           </div>\
           <div>\
             <div class=\"wc-tablenav\" style=\"margin-top:0\">\
               <form method=\"get\" class=\"search-box\" style=\"margin:0;display:flex;gap:6px;align-items:center\">\
                 <input type=\"hidden\" name=\"page\" value=\"{SLUG_CATEGORIES}\">\
                 <input type=\"search\" name=\"s\" value=\"{}\" placeholder=\"Search categories…\">\
                 <button type=\"submit\" class=\"button\">Search categories</button>\
               </form>\
               <span class=\"wc-displaying-num\">{items_label}</span>\
             </div>\
             <table class=\"wp-list-table widefat fixed striped\">\
               <thead><tr><th style=\"width:28%\">Name</th><th style=\"width:34%\">Description</th><th style=\"width:20%\">Slug</th><th style=\"width:10%;text-align:center\">Count</th><th style=\"width:8%\"></th></tr></thead><tbody>",
        notice_html(notice),
        esc(&nonce),
        esc(&search),
    );
    for c in &cats {
        let _ = write!(
            out,
            "<tr>\
               <td class=\"column-primary\">\
                 <strong><a href=\"admin.php?page={SLUG_PRODUCTS}&amp;category_id={}\">{}</a></strong>\
                 <div class=\"row-actions\">\
                   <a href=\"admin.php?page={SLUG_PRODUCTS}&amp;category_id={}\">View products</a>\
                 </div>\
               </td>\
               <td style=\"color:#50575e\">{}</td>\
               <td class=\"wc-sku-cell\">{}</td>\
               <td style=\"text-align:center\"><a href=\"admin.php?page={SLUG_PRODUCTS}&amp;category_id={}\">{}</a></td>\
               <td style=\"text-align:right\">\
                 <form method=\"post\" style=\"display:inline\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"action\" value=\"delete_category\"><input type=\"hidden\" name=\"category_id\" value=\"{}\">\
                 <button type=\"submit\" class=\"button-link\" style=\"color:#b32d2e;cursor:pointer\">Delete</button></form>\
               </td>\
             </tr>",
            c.id,
            esc(&c.name),
            c.id,
            if c.description.trim().is_empty() {
                "&mdash;".into()
            } else {
                esc(&c.description)
            },
            esc(&c.slug),
            c.id,
            c.count,
            esc(&nonce),
            c.id,
        );
    }
    if cats.is_empty() {
        out.push_str("<tr><td colspan=\"5\">No categories found.</td></tr>");
    }
    out.push_str("</tbody></table></div></div></div>");
    AdminPageResponse::Html(out)
}

fn handle_tags<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    if req.is_post() {
        match req.post_str("action").as_deref() {
            Some("create_tag") => {
                let tag = crate::tags_attrs::ProductTag {
                    name: req.post_str("name").unwrap_or_default(),
                    slug: req.post_str("slug").unwrap_or_default(),
                    description: req.post_str("description").unwrap_or_default(),
                    ..Default::default()
                };
                match crate::tags_attrs::create_tag(cx, tag) {
                    Ok(t) => notice = Some((false, format!("Tag '{}' created.", t.name))),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_tag") => {
                if let Some(id) = req.post_str("tag_id").and_then(|s| s.parse::<i64>().ok()) {
                    let _ = crate::tags_attrs::delete_tag(cx, id);
                    notice = Some((false, "Tag deleted.".into()));
                }
            }
            _ => {}
        }
    }
    let search = req.get_str("s").unwrap_or_default();
    let mut tags = crate::tags_attrs::list_tags(cx).unwrap_or_default();
    if !search.trim().is_empty() {
        let q = search.trim().to_ascii_lowercase();
        tags.retain(|t| {
            t.name.to_ascii_lowercase().contains(&q) || t.slug.to_ascii_lowercase().contains(&q)
        });
    }
    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let header = wc_admin_header(
        cx,
        &settings,
        SLUG_TAGS,
        &[
            ("Products", Some("admin.php?page=wprs-commerce-products")),
            ("Tags", None),
        ],
    );
    let items_label = render_items_count(tags.len());

    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\">\
         <div class=\"wc-page-head\"><h1 class=\"wp-heading-inline\">Product tags</h1></div>{}\
         <div class=\"wc-tax-grid\">\
           <div class=\"wc-postbox\">\
             <div class=\"wc-postbox-header\"><h2>Add new tag</h2></div>\
             <div class=\"wc-postbox-body\">\
               <form method=\"post\">\
                 <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"action\" value=\"create_tag\">\
                 <p style=\"margin-top:0\"><label style=\"display:block;font-weight:600;margin-bottom:4px\">Name</label>\
                   <input type=\"text\" name=\"name\" style=\"width:100%\" required>\
                   <span class=\"wc-opt-desc\">The name is how it appears on your storefront.</span></p>\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Slug</label>\
                   <input type=\"text\" name=\"slug\" style=\"width:100%\" placeholder=\"auto-generated\">\
                   <span class=\"wc-opt-desc\">The &ldquo;slug&rdquo; is the URL-friendly version of the name.</span></p>\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Description</label>\
                   <textarea name=\"description\" rows=\"4\" style=\"width:100%\"></textarea></p>\
                 <button type=\"submit\" class=\"button button-primary\">Add new tag</button>\
               </form>\
             </div>\
           </div>\
           <div>\
             <div class=\"wc-tablenav\" style=\"margin-top:0\">\
               <form method=\"get\" class=\"search-box\" style=\"margin:0;display:flex;gap:6px;align-items:center\">\
                 <input type=\"hidden\" name=\"page\" value=\"{SLUG_TAGS}\">\
                 <input type=\"search\" name=\"s\" value=\"{}\" placeholder=\"Search tags…\">\
                 <button type=\"submit\" class=\"button\">Search tags</button>\
               </form>\
               <span class=\"wc-displaying-num\">{items_label}</span>\
             </div>\
             <table class=\"wp-list-table widefat fixed striped\">\
               <thead><tr><th style=\"width:28%\">Name</th><th style=\"width:34%\">Description</th><th style=\"width:20%\">Slug</th><th style=\"width:10%;text-align:center\">Count</th><th style=\"width:8%\"></th></tr></thead><tbody>",
        notice_html(notice),
        esc(&nonce),
        esc(&search),
    );
    for t in &tags {
        let _ = write!(
            out,
            "<tr>\
               <td><strong>{}</strong></td>\
               <td style=\"color:#50575e\">{}</td>\
               <td class=\"wc-sku-cell\">{}</td>\
               <td style=\"text-align:center\">{}</td>\
               <td style=\"text-align:right\">\
                 <form method=\"post\" style=\"display:inline\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"action\" value=\"delete_tag\"><input type=\"hidden\" name=\"tag_id\" value=\"{}\">\
                 <button type=\"submit\" class=\"button-link\" style=\"color:#b32d2e;cursor:pointer\">Delete</button></form>\
               </td>\
             </tr>",
            esc(&t.name),
            if t.description.trim().is_empty() {
                "&mdash;".into()
            } else {
                esc(&t.description)
            },
            esc(&t.slug),
            t.count,
            esc(&nonce),
            t.id,
        );
    }
    if tags.is_empty() {
        out.push_str("<tr><td colspan=\"5\">No product tags found.</td></tr>");
    }
    out.push_str("</tbody></table></div></div></div>");
    AdminPageResponse::Html(out)
}

fn handle_attributes<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    let configure_id = req
        .param_str("configure_terms")
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&id| id > 0);

    if req.is_post() {
        match req.post_str("action").as_deref() {
            Some("create_attribute") => {
                let attr = crate::tags_attrs::GlobalAttribute {
                    name: req.post_str("name").unwrap_or_default(),
                    slug: req.post_str("slug").unwrap_or_default(),
                    attr_type: "select".into(),
                    order_by: req
                        .post_str("order_by")
                        .unwrap_or_else(|| "menu_order".into()),
                    ..Default::default()
                };
                match crate::tags_attrs::create_attribute(cx, attr) {
                    Ok(a) => notice = Some((false, format!("Attribute '{}' added.", a.name))),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_attribute") => {
                if let Some(id) = req.post_str("attr_id").and_then(|s| s.parse::<i64>().ok()) {
                    let _ = crate::tags_attrs::delete_attribute(cx, id);
                    notice = Some((false, "Attribute deleted.".into()));
                }
            }
            Some("create_term") => {
                let aid = req
                    .post_str("attribute_id")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                let term = crate::tags_attrs::AttributeTerm {
                    attribute_id: aid,
                    name: req.post_str("term_name").unwrap_or_default(),
                    slug: req.post_str("term_slug").unwrap_or_default(),
                    description: req.post_str("term_description").unwrap_or_default(),
                    sort_order: req
                        .post_str("sort_order")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0),
                    ..Default::default()
                };
                match crate::tags_attrs::create_attribute_term(cx, term) {
                    Ok(t) => notice = Some((false, format!("Term '{}' added.", t.name))),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_term") => {
                if let Some(tid) = req.post_str("term_id").and_then(|s| s.parse::<i64>().ok()) {
                    let _ = crate::tags_attrs::delete_attribute_term(cx, tid);
                    notice = Some((false, "Attribute term deleted.".into()));
                }
            }
            _ => {}
        }
    }

    let attrs = crate::tags_attrs::list_attributes(cx).unwrap_or_default();
    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);

    // Dedicated Configure Terms view for a specific attribute
    if let Some(aid) = configure_id
        && let Some(attr) = attrs.iter().find(|a| a.id == aid)
    {
        let terms = crate::tags_attrs::list_attribute_terms(cx, aid).unwrap_or_default();
        let crumb = format!("Product {}", attr.name);
        let header = wc_admin_header(
            cx,
            &settings,
            SLUG_ATTRIBUTES,
            &[
                ("Products", Some("admin.php?page=wprs-commerce-products")),
                (
                    "Attributes",
                    Some("admin.php?page=wprs-commerce-attributes"),
                ),
                (&crumb, None),
            ],
        );
        let items_label = render_items_count(terms.len());
        let mut out = format!(
            "{header}<div class=\"wrap wc-wrap\">\
             <div class=\"wc-page-head\">\
               <h1 class=\"wp-heading-inline\">Product {}</h1>\
               <a class=\"page-title-action\" href=\"admin.php?page={SLUG_ATTRIBUTES}\">&larr; Back to attributes</a>\
             </div>{}\
             <div class=\"wc-tax-grid\">\
               <div class=\"wc-postbox\">\
                 <div class=\"wc-postbox-header\"><h2>Add new {}</h2></div>\
                 <div class=\"wc-postbox-body\">\
                   <form method=\"post\">\
                     <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                     <input type=\"hidden\" name=\"action\" value=\"create_term\">\
                     <input type=\"hidden\" name=\"attribute_id\" value=\"{}\">\
                     <input type=\"hidden\" name=\"configure_terms\" value=\"{}\">\
                     <p style=\"margin-top:0\"><label style=\"display:block;font-weight:600;margin-bottom:4px\">Name</label>\
                       <input type=\"text\" name=\"term_name\" style=\"width:100%\" required></p>\
                     <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Slug</label>\
                       <input type=\"text\" name=\"term_slug\" style=\"width:100%\" placeholder=\"auto-generated\"></p>\
                     <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Description</label>\
                       <textarea name=\"term_description\" rows=\"3\" style=\"width:100%\"></textarea></p>\
                     <button type=\"submit\" class=\"button button-primary\">Add new {}</button>\
                   </form>\
                 </div>\
               </div>\
               <div>\
                 <div class=\"wc-tablenav\" style=\"margin-top:0\">\
                   <div></div>\
                   <span class=\"wc-displaying-num\">{items_label}</span>\
                 </div>\
                 <table class=\"wp-list-table widefat fixed striped\">\
                   <thead><tr><th style=\"width:30%\">Name</th><th style=\"width:36%\">Description</th><th style=\"width:22%\">Slug</th><th style=\"width:12%\"></th></tr></thead><tbody>",
            esc(&attr.name),
            notice_html(notice),
            esc(&attr.name),
            esc(&nonce),
            attr.id,
            attr.id,
            esc(&attr.name),
        );
        for t in &terms {
            let _ = write!(
                out,
                "<tr>\
                   <td><strong>{}</strong></td>\
                   <td style=\"color:#50575e\">{}</td>\
                   <td class=\"wc-sku-cell\">{}</td>\
                   <td style=\"text-align:right\">\
                     <form method=\"post\" style=\"display:inline\">\
                       <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                       <input type=\"hidden\" name=\"action\" value=\"delete_term\">\
                       <input type=\"hidden\" name=\"configure_terms\" value=\"{}\">\
                       <input type=\"hidden\" name=\"term_id\" value=\"{}\">\
                       <button type=\"submit\" class=\"button-link\" style=\"color:#b32d2e;cursor:pointer\">Delete</button>\
                     </form>\
                   </td>\
                 </tr>",
                esc(&t.name),
                if t.description.trim().is_empty() {
                    "&mdash;".into()
                } else {
                    esc(&t.description)
                },
                esc(&t.slug),
                esc(&nonce),
                attr.id,
                t.id,
            );
        }
        if terms.is_empty() {
            out.push_str(
                "<tr><td colspan=\"4\">No terms configured for this attribute yet.</td></tr>",
            );
        }
        out.push_str("</tbody></table></div></div></div>");
        return AdminPageResponse::Html(out);
    }

    // Main 2-column Global Attributes view
    let header = wc_admin_header(
        cx,
        &settings,
        SLUG_ATTRIBUTES,
        &[
            ("Products", Some("admin.php?page=wprs-commerce-products")),
            ("Attributes", None),
        ],
    );
    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\">\
         <div class=\"wc-page-head\"><h1 class=\"wp-heading-inline\">Attributes</h1></div>{}\
         <div class=\"wc-tax-grid\">\
           <div class=\"wc-postbox\">\
             <div class=\"wc-postbox-header\"><h2>Add new attribute</h2></div>\
             <div class=\"wc-postbox-body\">\
               <p class=\"description\" style=\"margin-top:0\">Attributes let you define extra product data, such as size or color.</p>\
               <form method=\"post\">\
                 <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"action\" value=\"create_attribute\">\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Name</label>\
                   <input type=\"text\" name=\"name\" style=\"width:100%\" placeholder=\"e.g. Color\" required>\
                   <span class=\"wc-opt-desc\">Name for the attribute (shown on the front-end).</span></p>\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Slug</label>\
                   <input type=\"text\" name=\"slug\" style=\"width:100%\" placeholder=\"auto-generated\">\
                   <span class=\"wc-opt-desc\">Unique slug/reference for the attribute.</span></p>\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Default sort order</label>\
                   <select name=\"order_by\" style=\"width:100%\">\
                     <option value=\"menu_order\">Custom ordering</option>\
                     <option value=\"name\">Name</option>\
                     <option value=\"name_num\">Name (numeric)</option>\
                     <option value=\"id\">Term ID</option>\
                   </select></p>\
                 <button type=\"submit\" class=\"button button-primary\">Add attribute</button>\
               </form>\
             </div>\
           </div>\
           <div>\
             <div class=\"wc-tablenav\" style=\"margin-top:0\">\
               <div></div>\
               <span class=\"wc-displaying-num\">{}</span>\
             </div>\
             <table class=\"wp-list-table widefat fixed striped\">\
               <thead><tr><th style=\"width:22%\">Name</th><th style=\"width:16%\">Slug</th><th style=\"width:18%\">Order by</th><th style=\"width:44%\">Terms</th></tr></thead><tbody>",
        notice_html(notice),
        esc(&nonce),
        render_items_count(attrs.len()),
    );
    for a in &attrs {
        let terms = crate::tags_attrs::list_attribute_terms(cx, a.id).unwrap_or_default();
        let terms_html = if terms.is_empty() {
            "<span style=\"color:#8c8f94\">&ndash;</span>".to_owned()
        } else {
            terms
                .iter()
                .map(|t| format!("<span class=\"wc-term-chip\">{}</span>", esc(&t.name)))
                .collect::<Vec<_>>()
                .join("")
        };
        let order_label = match a.order_by.as_str() {
            "name" => "Name",
            "name_num" => "Name (numeric)",
            "id" => "Term ID",
            _ => "Custom ordering",
        };
        let _ = write!(
            out,
            "<tr>\
               <td class=\"column-primary\">\
                 <strong><a href=\"admin.php?page={SLUG_ATTRIBUTES}&amp;configure_terms={}\">{}</a></strong>\
                 <div class=\"row-actions\">\
                   <a href=\"admin.php?page={SLUG_ATTRIBUTES}&amp;configure_terms={}\">Configure terms</a> | \
                   <span class=\"trash\">\
                     <form method=\"post\" style=\"display:inline\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                     <input type=\"hidden\" name=\"action\" value=\"delete_attribute\"><input type=\"hidden\" name=\"attr_id\" value=\"{}\">\
                     <button type=\"submit\" class=\"button-link\">Delete</button></form>\
                   </span>\
                 </div>\
               </td>\
               <td class=\"wc-sku-cell\">{}</td>\
               <td>{order_label}</td>\
               <td>\
                 <div style=\"margin-bottom:6px\">{terms_html}</div>\
                 <a href=\"admin.php?page={SLUG_ATTRIBUTES}&amp;configure_terms={}\" style=\"font-size:12px;font-weight:500\">Configure terms ({})</a>\
               </td>\
             </tr>",
            a.id,
            esc(&a.name),
            a.id,
            esc(&nonce),
            a.id,
            esc(&a.slug),
            a.id,
            terms.len(),
        );
    }
    if attrs.is_empty() {
        out.push_str("<tr><td colspan=\"4\">No attributes currently exist.</td></tr>");
    }
    out.push_str("</tbody></table></div></div></div>");
    AdminPageResponse::Html(out)
}

fn handle_reviews<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    if req.is_post() {
        let rid = req
            .post_str("review_id")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        match req.post_str("action").as_deref() {
            Some("approve_review") if rid > 0 => {
                let _ = update_review_status(cx, rid, "approved");
                notice = Some((false, "Review approved.".into()));
            }
            Some("hold_review") if rid > 0 => {
                let _ = update_review_status(cx, rid, "hold");
                notice = Some((false, "Review unapproved (placed on hold).".into()));
            }
            Some("delete_review") if rid > 0 => {
                let _ = delete_review(cx, rid);
                notice = Some((false, "Review deleted.".into()));
            }
            _ => {}
        }
    }

    let status_filter = req.get_str("status").filter(|s| !s.trim().is_empty());
    let all_reviews = list_reviews(cx, None, None).unwrap_or_default();
    let cnt_all = all_reviews.len();
    let cnt_approved = all_reviews
        .iter()
        .filter(|r| r.status == "approved")
        .count();
    let cnt_pending = all_reviews
        .iter()
        .filter(|r| r.status != "approved")
        .count();

    let reviews: Vec<_> = all_reviews
        .into_iter()
        .filter(|r| match status_filter.as_deref() {
            Some("approved") => r.status == "approved",
            Some("hold") => r.status != "approved",
            _ => true,
        })
        .collect();

    let prod_map: HashMap<i64, String> = list_products(
        cx,
        &ProductFilter {
            per_page: 250,
            ..Default::default()
        },
    )
    .map(|p| p.products.into_iter().map(|pr| (pr.id, pr.name)).collect())
    .unwrap_or_default();

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let header = wc_admin_header(
        cx,
        &settings,
        SLUG_REVIEWS,
        &[
            ("Products", Some("admin.php?page=wprs-commerce-products")),
            ("Reviews", None),
        ],
    );
    let all_cls = if status_filter.is_none() {
        " class=\"current\""
    } else {
        ""
    };
    let app_cls = if status_filter.as_deref() == Some("approved") {
        " class=\"current\""
    } else {
        ""
    };
    let hold_cls = if status_filter.as_deref() == Some("hold") {
        " class=\"current\""
    } else {
        ""
    };
    let items_label = render_items_count(reviews.len());

    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\">\
         <div class=\"wc-page-head\"><h1 class=\"wp-heading-inline\">Reviews</h1></div>{}\
         <div class=\"wc-table-toolbar\">\
           <ul class=\"subsubsub\" style=\"margin:0\">\
             <li><a href=\"admin.php?page={SLUG_REVIEWS}\"{all_cls}>All <span class=\"count\">({cnt_all})</span></a></li> | \
             <li><a href=\"admin.php?page={SLUG_REVIEWS}&amp;status=approved\"{app_cls}>Approved <span class=\"count\">({cnt_approved})</span></a></li> | \
             <li><a href=\"admin.php?page={SLUG_REVIEWS}&amp;status=hold\"{hold_cls}>Pending <span class=\"count\">({cnt_pending})</span></a></li>\
           </ul>\
           <span class=\"wc-displaying-num\">{items_label}</span>\
         </div>\
         <table class=\"wp-list-table widefat fixed striped\">\
           <thead><tr>\
             <th style=\"width:18%\">Author</th>\
             <th style=\"width:12%\">Rating</th>\
             <th style=\"width:36%\">Review</th>\
             <th style=\"width:18%\">Product</th>\
             <th style=\"width:16%\">Submitted on</th>\
           </tr></thead><tbody>",
        notice_html(notice),
    );
    for r in &reviews {
        let prod_name = prod_map
            .get(&r.product_id)
            .cloned()
            .unwrap_or_else(|| format!("Product #{}", r.product_id));
        let (date_str, time_str) = format_wc_date(&r.created_at);
        let status_badge = if r.status == "approved" {
            "<span style=\"font-size:11px;color:#1d6f42;font-weight:600\">Approved</span>"
        } else {
            "<span style=\"font-size:11px;color:#94660c;font-weight:600\">Pending</span>"
        };
        let verified_badge = if r.verified_purchase {
            " <span style=\"font-size:11px;color:#50575e\">(Verified)</span>"
        } else {
            ""
        };
        let toggle_action = if r.status == "approved" {
            ("hold_review", "Unapprove")
        } else {
            ("approve_review", "Approve")
        };
        let _ = write!(
            out,
            "<tr>\
               <td><strong>{}</strong>{verified_badge}<div style=\"font-size:12px;color:#646970\">{}</div></td>\
               <td>{}<div style=\"margin-top:3px\">{status_badge}</div></td>\
               <td class=\"column-primary\">\
                 <div>{}</div>\
                 <div class=\"row-actions\">\
                   <form method=\"post\" style=\"display:inline\">\
                     <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                     <input type=\"hidden\" name=\"review_id\" value=\"{}\">\
                     <button type=\"submit\" name=\"action\" value=\"{}\" class=\"button-link\">{}</button> | \
                     <span class=\"trash\"><button type=\"submit\" name=\"action\" value=\"delete_review\" class=\"button-link\">Delete</button></span>\
                   </form>\
                 </div>\
               </td>\
               <td><a href=\"admin.php?page={SLUG_PRODUCTS}&amp;action=edit&amp;id={}\"><strong>{}</strong></a></td>\
               <td style=\"color:#50575e;font-size:12.5px\">{}<div style=\"font-size:11.5px;color:#757575\">{}</div></td>\
             </tr>",
            esc(&r.reviewer_name),
            esc(&r.reviewer_email),
            render_star_rating(r.rating),
            esc(&r.review_text),
            esc(&nonce),
            r.id,
            toggle_action.0,
            toggle_action.1,
            r.product_id,
            esc(&prod_name),
            esc(&date_str),
            esc(&time_str),
        );
    }
    if reviews.is_empty() {
        out.push_str("<tr><td colspan=\"5\">No product reviews found.</td></tr>");
    }
    out.push_str("</tbody></table></div>");
    AdminPageResponse::Html(out)
}

// --- 5. Marketing Overview & Coupons ---

fn handle_marketing<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let coupons = list_coupons(cx).unwrap_or_default();
    let dash = crate::analytics::compute_analytics(cx, None, None).unwrap_or_default();
    let products_total = list_products(
        cx,
        &ProductFilter {
            status: Some("publish".into()),
            per_page: 1,
            ..Default::default()
        },
    )
    .map(|p| p.total)
    .unwrap_or(0);
    let sitemap_url = format!(
        "{}/wp-sitemap-products-1.xml",
        cx.host_site_url().trim_end_matches('/')
    );
    let header = wc_admin_header(
        cx,
        &settings,
        SLUG_MARKETING,
        &[("Marketing", None), ("Overview", None)],
    );
    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\"><div class=\"wc-home-container\">\
         <div class=\"wc-stats-card\">\
           <div class=\"wc-stats-card-head\">\
             <h2>Marketing performance</h2>\
             <a href=\"admin.php?page={SLUG_ANALYTICS_COUPONS}\" style=\"text-decoration:none;font-size:13px;color:#2271b1\">View coupon analytics &rarr;</a>\
           </div>\
           <div class=\"wc-stats-bar cols-3\">\
             <a class=\"wc-stat-cell is-active\" href=\"admin.php?page={SLUG_COUPONS}\">\
               <div class=\"wc-stat-label\">Active coupons</div>\
               <div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span><span class=\"wc-stat-delta {}\">{}</span></div>\
             </a>\
             <a class=\"wc-stat-cell\" href=\"admin.php?page={SLUG_ANALYTICS_COUPONS}\">\
               <div class=\"wc-stat-label\">Total discounts granted</div>\
               <div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span><span class=\"wc-stat-delta\">{} redeemed</span></div>\
             </a>\
             <a class=\"wc-stat-cell\" href=\"/wp-sitemap-products-1.xml\" target=\"_blank\" rel=\"noopener\">\
               <div class=\"wc-stat-label\">Indexed storefront products</div>\
               <div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{products_total}</span><span class=\"wc-stat-delta is-pos\">SEO Active</span></div>\
             </a>\
           </div>\
         </div>\
         <div class=\"wc-home-grid\">\
           <div class=\"wc-card\">\
             <div class=\"wc-card-header\"><h2>Coupons &amp; promotions</h2><a class=\"button button-small\" href=\"admin.php?page={SLUG_COUPONS}\">Manage coupons</a></div>\
             <div class=\"wc-card-body\">\
               <p style=\"margin-top:0;color:#50575e\">Run percentage, fixed-cart, or fixed-product promotions with email wildcard rules, per-user limits, and sale-item exclusions.</p>\
               <p style=\"margin-bottom:0\"><a class=\"button button-primary\" href=\"admin.php?page={SLUG_COUPONS}\">Create a coupon</a></p>\
             </div>\
           </div>\
           <div class=\"wc-card\">\
             <div class=\"wc-card-header\"><h2>SEO, Schema &amp; XML Sitemaps</h2><span class=\"wc-status-ok\">&#10003; Active</span></div>\
             <div class=\"wc-card-body\">\
               <p style=\"margin-top:0;color:#50575e\">Every product page automatically renders Schema.org <code>Product</code> &amp; <code>BreadcrumbList</code> JSON-LD alongside a live XML sitemap.</p>\
               <p style=\"margin-bottom:0\"><a class=\"button\" href=\"{}\" target=\"_blank\" rel=\"noopener\">Open Product Sitemap &#8599;</a></p>\
             </div>\
           </div>\
         </div>\
         <div class=\"wc-card\">\
           <div class=\"wc-card-header\"><h2>Recent coupons</h2><a href=\"admin.php?page={SLUG_COUPONS}\" style=\"text-decoration:none;font-size:13px\">All coupons &rarr;</a></div>\
           <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
             <thead><tr><th>Code</th><th>Type</th><th>Amount</th><th>Usage / Limit</th><th>Expiry</th></tr></thead><tbody>",
        coupons.len(),
        if settings.enable_coupons {
            "is-pos"
        } else {
            ""
        },
        if settings.enable_coupons {
            "Enabled"
        } else {
            "Disabled"
        },
        esc(&settings.format_price(dash.total_discount_cents)),
        dash.coupons.iter().map(|c| c.orders_count).sum::<i64>(),
        esc(&sitemap_url),
    );
    for c in coupons.iter().take(6) {
        let amt = match c.discount_type {
            DiscountType::Percent => format!("{}%", bps_to_percent_str(c.amount)),
            _ => settings.format_price(c.amount),
        };
        let tlabel = match c.discount_type {
            DiscountType::Percent => "Percentage discount",
            DiscountType::FixedCart => "Fixed cart discount",
            DiscountType::FixedProduct => "Fixed product discount",
        };
        let _ = write!(
            out,
            "<tr><td><span class=\"wc-coupon-code\">{}</span></td><td>{tlabel}</td><td><strong>{}</strong></td><td>{} / {}</td><td>{}</td></tr>",
            esc(&c.code),
            esc(&amt),
            c.usage_count,
            if c.usage_limit > 0 {
                c.usage_limit.to_string()
            } else {
                "∞".into()
            },
            if c.expires_at.is_empty() {
                "&ndash;".into()
            } else {
                esc(&c.expires_at)
            }
        );
    }
    if coupons.is_empty() {
        out.push_str("<tr><td colspan=\"5\">No coupons created yet.</td></tr>");
    }
    out.push_str("</tbody></table></div></div></div>");
    AdminPageResponse::Html(out)
}

fn handle_coupons<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    if req.is_post() {
        match req.post_str("action").as_deref() {
            Some("create_coupon") => {
                let dtype = DiscountType::parse(&req.post_str("discount_type").unwrap_or_default());
                let raw_amt = req.post_str("amount").unwrap_or_default();
                let amount = match dtype {
                    DiscountType::Percent => parse_percent_to_bps(&raw_amt).unwrap_or(0),
                    _ => parse_decimal_to_cents(&raw_amt, &settings.currency).unwrap_or(0),
                };
                let c = Coupon {
                    code: req.post_str("code").unwrap_or_default(),
                    discount_type: dtype,
                    amount,
                    description: req.post_str("description").unwrap_or_default(),
                    minimum_amount_cents: req
                        .post_str("minimum_amount")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0),
                    usage_limit: req
                        .post_str("usage_limit")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0),
                    usage_limit_per_user: req
                        .post_str("usage_limit_per_user")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0),
                    email_restrictions: req
                        .post_str("email_restrictions")
                        .unwrap_or_default()
                        .split(',')
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect(),
                    exclude_sale_items: req.post_str("exclude_sale_items").is_some(),
                    product_ids: req
                        .post_str("product_ids")
                        .unwrap_or_default()
                        .split(',')
                        .filter_map(|s| s.trim().parse::<i64>().ok())
                        .collect(),
                    excluded_product_ids: req
                        .post_str("excluded_product_ids")
                        .unwrap_or_default()
                        .split(',')
                        .filter_map(|s| s.trim().parse::<i64>().ok())
                        .collect(),
                    expires_at: req.post_str("expires_at").unwrap_or_default(),
                    free_shipping: req.post_str("free_shipping").is_some(),
                    individual_use: req.post_str("individual_use").is_some(),
                    ..Default::default()
                };
                match create_coupon(cx, c) {
                    Ok(created) => {
                        notice = Some((false, format!("Coupon '{}' created.", created.code)))
                    }
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_coupon") => {
                if let Some(id) = req
                    .post_str("coupon_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let _ = delete_coupon(cx, id);
                    notice = Some((false, "Coupon deleted.".into()));
                }
            }
            _ => {}
        }
    }
    let coupons = list_coupons(cx).unwrap_or_default();
    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let header = wc_admin_header(
        cx,
        &settings,
        SLUG_COUPONS,
        &[
            ("Marketing", Some("admin.php?page=wprs-commerce-marketing")),
            ("Coupons", None),
        ],
    );

    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\">\
         <div class=\"wc-page-head\"><h1 class=\"wp-heading-inline\">Coupons</h1></div>{}\
         <div class=\"wc-edit-grid\">\
           <div>\
             <table class=\"wp-list-table widefat fixed striped\">\
               <thead><tr>\
                 <th style=\"width:22%\">Code</th>\
                 <th style=\"width:18%\">Coupon type</th>\
                 <th style=\"width:14%\">Coupon amount</th>\
                 <th style=\"width:18%\">Usage / Limit</th>\
                 <th style=\"width:16%\">Expiry date</th>\
                 <th style=\"width:12%\"></th>\
               </tr></thead><tbody>",
        notice_html(notice),
    );
    for c in &coupons {
        let amt = match c.discount_type {
            DiscountType::Percent => format!("{}%", bps_to_percent_str(c.amount)),
            _ => settings.format_price(c.amount),
        };
        let type_label = match c.discount_type {
            DiscountType::Percent => "Percentage discount",
            DiscountType::FixedCart => "Fixed cart discount",
            DiscountType::FixedProduct => "Fixed product discount",
        };
        let _ = write!(
            out,
            "<tr>\
               <td><span class=\"wc-coupon-code\">{}</span>{}</td>\
               <td>{}</td>\
               <td><strong>{}</strong></td>\
               <td>{} / {}</td>\
               <td>{}</td>\
               <td style=\"text-align:right\">\
                 <form method=\"post\" style=\"display:inline\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"action\" value=\"delete_coupon\"><input type=\"hidden\" name=\"coupon_id\" value=\"{}\">\
                 <button type=\"submit\" class=\"button-link\" style=\"color:#b32d2e;cursor:pointer\">Delete</button></form>\
               </td>\
             </tr>",
            esc(&c.code),
            if c.description.trim().is_empty() {
                String::new()
            } else {
                format!(
                    "<div style=\"font-size:11.5px;color:#646970;margin-top:3px\">{}</div>",
                    esc(&c.description)
                )
            },
            type_label,
            esc(&amt),
            c.usage_count,
            if c.usage_limit > 0 {
                c.usage_limit.to_string()
            } else {
                "∞".into()
            },
            if c.expires_at.is_empty() {
                "&ndash;".into()
            } else {
                esc(&c.expires_at)
            },
            esc(&nonce),
            c.id,
        );
    }
    if coupons.is_empty() {
        out.push_str("<tr><td colspan=\"6\">No coupons created yet.</td></tr>");
    }
    let _ = write!(
        out,
        "</tbody></table>\
         </div>\
         <div>\
           <div class=\"wc-postbox\">\
             <div class=\"wc-postbox-header\"><h2>Add new coupon</h2></div>\
             <div class=\"wc-postbox-body\">\
               <form method=\"post\">\
                 <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"action\" value=\"create_coupon\">\
                 <p style=\"margin-top:0\"><label style=\"display:block;font-weight:600;margin-bottom:4px\">Coupon code</label>\
                   <input type=\"text\" name=\"code\" placeholder=\"SAVE20\" style=\"width:100%;text-transform:uppercase;font-family:monospace\" required></p>\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Description (optional)</label>\
                   <input type=\"text\" name=\"description\" placeholder=\"Spring promotion\" style=\"width:100%\"></p>\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Discount type</label>\
                   <select name=\"discount_type\" style=\"width:100%\">\
                     <option value=\"percent\">Percentage discount (%)</option>\
                     <option value=\"fixed_cart\">Fixed cart discount</option>\
                     <option value=\"fixed_product\">Fixed product discount</option>\
                   </select></p>\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Coupon amount</label>\
                   <input type=\"text\" name=\"amount\" placeholder=\"15\" style=\"width:100%\" required></p>\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Expiry date (YYYY-MM-DD)</label>\
                   <input type=\"text\" name=\"expires_at\" placeholder=\"2027-12-31\" style=\"width:100%\"></p>\
                 <hr style=\"border:0;border-top:1px solid #eee;margin:14px 0\">\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Minimum spend ({})</label>\
                   <input type=\"text\" name=\"minimum_amount\" placeholder=\"0.00\" style=\"width:100%\"></p>\
                 <p style=\"display:grid;grid-template-columns:1fr 1fr;gap:8px\">\
                   <label>Usage limit<br><input type=\"number\" name=\"usage_limit\" value=\"0\" style=\"width:100%\"></label>\
                   <label>Limit per user<br><input type=\"number\" name=\"usage_limit_per_user\" value=\"0\" style=\"width:100%\"></label>\
                 </p>\
                 <p><label style=\"display:block;font-weight:600;margin-bottom:4px\">Allowed emails (CSV, supports *@domain.com)</label>\
                   <input type=\"text\" name=\"email_restrictions\" placeholder=\"*@acme.com\" style=\"width:100%\"></p>\
                 <p style=\"display:grid;grid-template-columns:1fr 1fr;gap:8px\">\
                   <label>Include product IDs<br><input type=\"text\" name=\"product_ids\" placeholder=\"1, 2\" style=\"width:100%\"></label>\
                   <label>Exclude product IDs<br><input type=\"text\" name=\"excluded_product_ids\" placeholder=\"3\" style=\"width:100%\"></label>\
                 </p>\
                 <p><label><input type=\"checkbox\" name=\"exclude_sale_items\" value=\"1\"> Exclude sale items</label><br>\
                    <label><input type=\"checkbox\" name=\"free_shipping\" value=\"1\"> Allow free shipping</label><br>\
                    <label><input type=\"checkbox\" name=\"individual_use\" value=\"1\"> Individual use only</label></p>\
                 <button type=\"submit\" class=\"button button-primary\" style=\"width:100%\">Publish coupon</button>\
               </form>\
             </div>\
           </div>\
         </div></div></div>",
        esc(&nonce),
        esc(&settings.currency),
    );
    AdminPageResponse::Html(out)
}

// --- 6. Customers ---

fn handle_customers<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    if req.is_post() {
        let rid = req
            .post_str("review_id")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        match req.post_str("action").as_deref() {
            Some("approve_review") if rid > 0 => {
                let _ = update_review_status(cx, rid, "approved");
                notice = Some((false, "Review approved.".into()));
            }
            Some("hold_review") if rid > 0 => {
                let _ = update_review_status(cx, rid, "hold");
                notice = Some((false, "Review placed on hold.".into()));
            }
            Some("delete_review") if rid > 0 => {
                let _ = delete_review(cx, rid);
                notice = Some((false, "Review deleted.".into()));
            }
            _ => {}
        }
    }
    let search = req.get_str("s").unwrap_or_default();
    let mut customers = list_customers(cx).unwrap_or_default();
    if !search.trim().is_empty() {
        let q = search.trim().to_ascii_lowercase();
        customers.retain(|c| {
            c.name.to_ascii_lowercase().contains(&q) || c.email.to_ascii_lowercase().contains(&q)
        });
    }
    let total_ltv: i64 = customers.iter().map(|c| c.total_spent_cents).sum();
    let total_cust_orders: i64 = customers.iter().map(|c| c.orders_count).sum();
    let avg_ltv = if !customers.is_empty() {
        total_ltv / customers.len() as i64
    } else {
        0
    };
    let header = wc_admin_header(cx, &settings, SLUG_CUSTOMERS, &[("Customers", None)]);
    let items_label = render_items_count(customers.len());

    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\">\
         <div class=\"wc-page-head\">\
           <h1 class=\"wp-heading-inline\">Customers</h1>\
         </div>{}\
         <div class=\"wc-stats-card\">\
           <div class=\"wc-stats-bar\">\
             <div class=\"wc-stat-cell is-active\"><div class=\"wc-stat-label\">Customers</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
             <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Orders</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{total_cust_orders}</span></div></div>\
             <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Total spend</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
             <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Average lifetime spend</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
           </div>\
         </div>\
         <div class=\"wc-tablenav\">\
           <form method=\"get\" class=\"search-box\" style=\"margin:0;display:flex;gap:6px;align-items:center\">\
             <input type=\"hidden\" name=\"page\" value=\"{SLUG_CUSTOMERS}\">\
             <input type=\"search\" name=\"s\" value=\"{}\" placeholder=\"Search customers…\">\
             <button type=\"submit\" class=\"button\">Search customers</button>\
           </form>\
           <span class=\"wc-displaying-num\">{items_label}</span>\
         </div>\
         <table class=\"wp-list-table widefat fixed striped\">\
           <thead><tr><th>Name</th><th>Email</th><th style=\"width:90px;text-align:center\">Orders</th><th style=\"width:130px;text-align:right\">Total Spend</th><th style=\"width:130px;text-align:right\">AOV</th><th>Location</th><th>Last Active</th></tr></thead><tbody>",
        notice_html(notice),
        customers.len(),
        esc(&settings.format_price(total_ltv)),
        esc(&settings.format_price(avg_ltv)),
        esc(&search),
    );
    for c in &customers {
        let aov = if c.orders_count > 0 {
            c.total_spent_cents / c.orders_count
        } else {
            0
        };
        let loc = [c.city.trim(), c.country.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let (last_date, _) = format_wc_date(&c.last_order_at);
        let _ = write!(
            out,
            "<tr>\
               <td><strong>{}</strong></td>\
               <td><a href=\"mailto:{}\">{}</a></td>\
               <td style=\"text-align:center\">{}</td>\
               <td style=\"text-align:right\"><strong>{}</strong></td>\
               <td style=\"text-align:right\">{}</td>\
               <td>{}</td>\
               <td style=\"color:#50575e\">{}</td>\
             </tr>",
            esc(&c.name),
            esc(&c.email),
            esc(&c.email),
            c.orders_count,
            esc(&settings.format_price(c.total_spent_cents)),
            esc(&settings.format_price(aov)),
            if loc.is_empty() {
                "&ndash;".into()
            } else {
                esc(&loc)
            },
            esc(&last_date),
        );
    }
    if customers.is_empty() {
        out.push_str("<tr><td colspan=\"7\">No customers yet.</td></tr>");
    }
    out.push_str("</tbody></table></div>");
    AdminPageResponse::Html(out)
}

// --- 7. Settings (Authentic WooCommerce .nav-tab-wrapper + .form-table) ---

fn handle_settings<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let raw_tab = req.param_str("tab").unwrap_or_else(|| "general".into());
    let mut section = req.param_str("section").unwrap_or_default();
    let (tab, legacy_mode) = match raw_tab.as_str() {
        "api" => {
            if section.is_empty() {
                section = "rest_api".into();
            }
            ("advanced", Some("api"))
        }
        "tools" => {
            if section.is_empty() {
                section = "tools".into();
            }
            ("advanced", Some("tools"))
        }
        "products" => ("products", None),
        "tax" => ("tax", None),
        "shipping" => ("shipping", None),
        "payments" => ("payments", None),
        "accounts" => ("accounts", None),
        "emails" => ("emails", None),
        "advanced" => {
            if section.is_empty() {
                section = "rest_api".into();
            }
            ("advanced", None)
        }
        _ => ("general", None),
    };

    let mut settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    let mut newly_created_key: Option<CreatedApiKey> = None;

    if req.is_post() {
        match req.post_str("action").as_deref() {
            Some("save_general") => {
                let scoped_general =
                    req.post_str("settings_scope").as_deref() == Some("general_tab");
                settings.store_name = req.post_str("store_name").unwrap_or(settings.store_name);
                if let Some(v) = req.post_str("store_address") {
                    settings.store_address = v;
                }
                if let Some(v) = req.post_str("store_city") {
                    settings.store_city = v;
                }
                if let Some(v) = req.post_str("store_postcode") {
                    settings.store_postcode = v;
                }
                settings.store_country = req
                    .post_str("store_country")
                    .unwrap_or(settings.store_country)
                    .to_ascii_uppercase();
                settings.store_state = req.post_str("store_state").unwrap_or_default();
                settings.currency = req
                    .post_str("currency")
                    .unwrap_or(settings.currency)
                    .to_ascii_uppercase();
                settings.currency_position =
                    CurrencyPosition::parse(&req.post_str("currency_position").unwrap_or_default());
                if let Some(v) = req.post_str("thousand_sep") {
                    settings.thousand_sep = v;
                }
                if let Some(v) = req.post_str("decimal_sep") {
                    settings.decimal_sep = v;
                }
                settings.taxes_enabled = req.post_str("taxes_enabled").is_some();
                settings.shipping_enabled = req.post_str("shipping_enabled").is_some();
                settings.enable_coupons = req.post_str("enable_coupons").is_some();
                settings.multi_currency_enabled = req.post_str("multi_currency_enabled").is_some();
                settings.theme_wrapper_enabled = req.post_str("theme_wrapper_enabled").is_some();
                settings.order_number_prefix = req
                    .post_str("order_number_prefix")
                    .unwrap_or_else(|| "WPRS-".into());
                if !scoped_general {
                    settings.prices_include_tax = req.post_str("prices_include_tax").is_some();
                    settings.guest_checkout = req.post_str("guest_checkout").is_some();
                    settings.enable_reviews = req.post_str("enable_reviews").is_some();
                }
                match save_settings(cx, &settings) {
                    Ok(()) => notice = Some((false, "Your settings have been saved.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("save_products_settings") => {
                if let Some(v) = req.post_str("weight_unit").filter(|s| !s.is_empty()) {
                    settings.weight_unit = v;
                }
                if let Some(v) = req.post_str("dimension_unit").filter(|s| !s.is_empty()) {
                    settings.dimension_unit = v;
                }
                settings.enable_reviews = req.post_str("enable_reviews").is_some();
                settings.manage_stock_default = req.post_str("manage_stock_default").is_some();
                if let Some(v) = req
                    .post_str("low_stock_threshold")
                    .and_then(|s| s.parse().ok())
                {
                    settings.low_stock_threshold = v;
                }
                if let Some(v) = req
                    .post_str("hold_stock_minutes")
                    .and_then(|s| s.parse().ok())
                {
                    settings.hold_stock_minutes = v;
                }
                if let Some(v) = req
                    .post_str("download_expiry_days")
                    .and_then(|s| s.parse().ok())
                {
                    settings.download_expiry_days = v;
                }
                if let Some(v) = req
                    .post_str("download_limit_default")
                    .and_then(|s| s.parse().ok())
                {
                    settings.download_limit_default = v;
                }
                match save_settings(cx, &settings) {
                    Ok(()) => notice = Some((false, "Product settings saved.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("save_tax_options") => {
                settings.prices_include_tax = !matches!(
                    req.post_str("prices_include_tax").as_deref(),
                    Some("no" | "0" | "false") | None
                );
                if let Some(v) = req.post_str("tax_based_on") {
                    let norm = v.trim().to_ascii_lowercase();
                    if matches!(norm.as_str(), "shipping" | "billing" | "base") {
                        settings.tax_based_on = norm;
                    }
                }
                if let Some(v) = req.post_str("shipping_tax_class") {
                    settings.shipping_tax_class = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("tax_display_shop") {
                    let norm = v.trim().to_ascii_lowercase();
                    if matches!(norm.as_str(), "incl" | "excl") {
                        settings.tax_display_shop = norm;
                    }
                }
                if let Some(v) = req.post_str("tax_display_cart") {
                    let norm = v.trim().to_ascii_lowercase();
                    if matches!(norm.as_str(), "incl" | "excl") {
                        settings.tax_display_cart = norm;
                    }
                }
                if let Some(raw_classes) = req.post_str("additional_tax_classes") {
                    settings.additional_tax_classes = raw_classes
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                }
                match save_settings(cx, &settings) {
                    Ok(()) => notice = Some((false, "Tax options saved.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("save_accounts_settings") => {
                settings.guest_checkout = req.post_str("guest_checkout").is_some();
                match save_settings(cx, &settings) {
                    Ok(()) => notice = Some((false, "Accounts & Privacy settings saved.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("save_emails_settings") => {
                if let Some(v) = req.post_str("email_from_name") {
                    settings.email_from_name = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("email_from_address") {
                    settings.email_from_address = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("email_new_order_recipient") {
                    settings.email_new_order_recipient = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("email_header_image") {
                    settings.email_header_image = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("email_footer_text") {
                    settings.email_footer_text = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("email_base_color") {
                    let c = v.trim();
                    settings.email_base_color = if c.is_empty() {
                        "#7f54b3".to_owned()
                    } else {
                        c.to_owned()
                    };
                }
                settings.email_new_order_enabled =
                    req.post_str("email_new_order_enabled").is_some();
                settings.email_cancelled_order_enabled =
                    req.post_str("email_cancelled_order_enabled").is_some();
                settings.email_failed_order_enabled =
                    req.post_str("email_failed_order_enabled").is_some();
                settings.email_customer_on_hold_enabled =
                    req.post_str("email_customer_on_hold_enabled").is_some();
                settings.email_customer_processing_enabled =
                    req.post_str("email_customer_processing_enabled").is_some();
                settings.email_customer_completed_enabled =
                    req.post_str("email_customer_completed_enabled").is_some();
                settings.email_customer_refunded_enabled =
                    req.post_str("email_customer_refunded_enabled").is_some();
                settings.email_customer_invoice_enabled =
                    req.post_str("email_customer_invoice_enabled").is_some();
                settings.email_customer_note_enabled =
                    req.post_str("email_customer_note_enabled").is_some();
                settings.email_customer_reset_password_enabled = req
                    .post_str("email_customer_reset_password_enabled")
                    .is_some();
                settings.email_customer_new_account_enabled =
                    req.post_str("email_customer_new_account_enabled").is_some();
                match save_settings(cx, &settings) {
                    Ok(()) => notice = Some((false, "Email settings saved.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("upsert_currency") => {
                let rate_f = req
                    .post_str("rate")
                    .and_then(|s| s.parse::<f64>().ok())
                    .unwrap_or(1.0);
                let cur = crate::currencies::CurrencyRate {
                    id: 0,
                    code: req.post_str("code").unwrap_or_default(),
                    name: req.post_str("name").unwrap_or_default(),
                    symbol: req.post_str("symbol").unwrap_or_default(),
                    rate_x10000: (rate_f * 10_000.0).round() as i64,
                    enabled: true,
                };
                match crate::currencies::upsert_currency(cx, cur) {
                    Ok(c) => notice = Some((false, format!("Currency '{}' saved.", c.code))),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("save_payments") => {
                // Offline gateways
                settings.bacs_enabled = req.post_str("bacs_enabled").is_some();
                if let Some(v) = req.post_str("bacs_title").filter(|s| !s.trim().is_empty()) {
                    settings.bacs_title = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("bacs_instructions") {
                    settings.bacs_instructions = v;
                }
                settings.cheque_enabled = req.post_str("cheque_enabled").is_some();
                if let Some(v) = req
                    .post_str("cheque_title")
                    .filter(|s| !s.trim().is_empty())
                {
                    settings.cheque_title = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("cheque_instructions") {
                    settings.cheque_instructions = v;
                }
                settings.cod_enabled = req.post_str("cod_enabled").is_some();
                if let Some(v) = req.post_str("cod_title").filter(|s| !s.trim().is_empty()) {
                    settings.cod_title = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("cod_instructions") {
                    settings.cod_instructions = v;
                }
                // Stripe
                settings.stripe_enabled = req.post_str("stripe_enabled").is_some();
                if let Some(v) = req
                    .post_str("stripe_title")
                    .filter(|s| !s.trim().is_empty())
                {
                    settings.stripe_title = v.trim().to_owned();
                }
                settings.stripe_test_mode = req.post_str("stripe_test_mode").is_some();
                settings.stripe_embedded_checkout =
                    req.post_str("stripe_embedded_checkout").is_some();
                if let Some(v) = req.post_str("stripe_publishable_key") {
                    settings.stripe_publishable_key = v.trim().to_owned();
                }
                if let Some(sk) = req.post_str("stripe_secret_key")
                    && !sk.trim().is_empty()
                {
                    settings.stripe_secret_key = sk.trim().to_owned();
                }
                if let Some(wh) = req.post_str("stripe_webhook_secret")
                    && !wh.trim().is_empty()
                {
                    settings.stripe_webhook_secret = wh.trim().to_owned();
                }
                // PayPal
                settings.paypal_enabled = req.post_str("paypal_enabled").is_some();
                if let Some(v) = req
                    .post_str("paypal_title")
                    .filter(|s| !s.trim().is_empty())
                {
                    settings.paypal_title = v.trim().to_owned();
                }
                settings.paypal_sandbox = req.post_str("paypal_sandbox").is_some();
                if let Some(v) = req.post_str("paypal_client_id") {
                    settings.paypal_client_id = v.trim().to_owned();
                }
                if let Some(ps) = req.post_str("paypal_client_secret")
                    && !ps.trim().is_empty()
                {
                    settings.paypal_client_secret = ps.trim().to_owned();
                }
                // Square
                settings.square_enabled = req.post_str("square_enabled").is_some();
                if let Some(v) = req
                    .post_str("square_title")
                    .filter(|s| !s.trim().is_empty())
                {
                    settings.square_title = v.trim().to_owned();
                }
                settings.square_sandbox = req.post_str("square_sandbox").is_some();
                if let Some(v) = req.post_str("square_access_token")
                    && !v.trim().is_empty()
                {
                    settings.square_access_token = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("square_location_id") {
                    settings.square_location_id = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("square_webhook_signature_key")
                    && !v.trim().is_empty()
                {
                    settings.square_webhook_signature_key = v.trim().to_owned();
                }
                // Afterpay / Clearpay
                settings.afterpay_enabled = req.post_str("afterpay_enabled").is_some();
                if let Some(v) = req
                    .post_str("afterpay_title")
                    .filter(|s| !s.trim().is_empty())
                {
                    settings.afterpay_title = v.trim().to_owned();
                }
                settings.afterpay_sandbox = req.post_str("afterpay_sandbox").is_some();
                if let Some(v) = req.post_str("afterpay_merchant_id") {
                    settings.afterpay_merchant_id = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("afterpay_secret_key")
                    && !v.trim().is_empty()
                {
                    settings.afterpay_secret_key = v.trim().to_owned();
                }
                // Klarna
                settings.klarna_enabled = req.post_str("klarna_enabled").is_some();
                if let Some(v) = req
                    .post_str("klarna_title")
                    .filter(|s| !s.trim().is_empty())
                {
                    settings.klarna_title = v.trim().to_owned();
                }
                settings.klarna_sandbox = req.post_str("klarna_sandbox").is_some();
                if let Some(v) = req.post_str("klarna_region") {
                    let reg = v.trim().to_ascii_uppercase();
                    if matches!(reg.as_str(), "US" | "EU" | "OC") {
                        settings.klarna_region = reg;
                    }
                }
                if let Some(v) = req.post_str("klarna_username") {
                    settings.klarna_username = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("klarna_password")
                    && !v.trim().is_empty()
                {
                    settings.klarna_password = v.trim().to_owned();
                }
                // Mollie
                settings.mollie_enabled = req.post_str("mollie_enabled").is_some();
                if let Some(v) = req
                    .post_str("mollie_title")
                    .filter(|s| !s.trim().is_empty())
                {
                    settings.mollie_title = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("mollie_api_key")
                    && !v.trim().is_empty()
                {
                    settings.mollie_api_key = v.trim().to_owned();
                }
                // BTCPay Server
                settings.btcpay_enabled = req.post_str("btcpay_enabled").is_some();
                if let Some(v) = req
                    .post_str("btcpay_title")
                    .filter(|s| !s.trim().is_empty())
                {
                    settings.btcpay_title = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("btcpay_server_url") {
                    settings.btcpay_server_url = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("btcpay_store_id") {
                    settings.btcpay_store_id = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("btcpay_api_key")
                    && !v.trim().is_empty()
                {
                    settings.btcpay_api_key = v.trim().to_owned();
                }
                if let Some(v) = req.post_str("btcpay_webhook_secret")
                    && !v.trim().is_empty()
                {
                    settings.btcpay_webhook_secret = v.trim().to_owned();
                }
                match save_settings(cx, &settings) {
                    Ok(()) => notice = Some((false, "Payment gateway settings saved.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("add_tax_rate") => {
                let raw_tc = req.post_str("tax_class").unwrap_or_default();
                let tax_class = normalize_tax_class_slug(&raw_tc);
                let rate = TaxRate {
                    country: req.post_str("country").unwrap_or_default(),
                    state: req.post_str("state").unwrap_or_default(),
                    postcode: req.post_str("postcode").unwrap_or_default(),
                    city: req.post_str("city").unwrap_or_default(),
                    rate_bps: req
                        .post_str("rate")
                        .and_then(|s| parse_percent_to_bps(&s))
                        .unwrap_or(0),
                    name: req.post_str("name").unwrap_or_else(|| "Sales Tax".into()),
                    priority: req
                        .post_str("priority")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(1),
                    compound: req.post_str("compound").is_some(),
                    shipping_taxable: req.post_str("shipping_taxable").is_some(),
                    tax_class,
                    ..Default::default()
                };
                match create_tax_rate(cx, rate) {
                    Ok(_) => notice = Some((false, "Tax rate added.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_tax_rate") => {
                if let Some(id) = req.post_str("tax_id").and_then(|s| s.parse::<i64>().ok()) {
                    let _ = delete_tax_rate(cx, id);
                    notice = Some((false, "Tax rate deleted.".into()));
                }
            }
            Some("add_shipping_zone") => {
                let countries: Vec<String> = req
                    .post_str("countries")
                    .unwrap_or_default()
                    .split(',')
                    .map(|s| s.trim().to_ascii_uppercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                match create_shipping_zone(
                    cx,
                    ShippingZone {
                        name: req.post_str("name").unwrap_or_default(),
                        countries,
                        ..Default::default()
                    },
                ) {
                    Ok(_) => notice = Some((false, "Shipping zone added.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_shipping_zone") => {
                if let Some(id) = req.post_str("zone_id").and_then(|s| s.parse::<i64>().ok()) {
                    let _ = delete_shipping_zone(cx, id);
                    notice = Some((false, "Shipping zone deleted.".into()));
                }
            }
            Some("add_shipping_method") => {
                let raw_cost = req
                    .post_str("cost_formula")
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| req.post_str("cost"))
                    .unwrap_or_default();
                let cost_trimmed = raw_cost.trim().to_owned();
                let is_formula = cost_trimmed.contains('[')
                    || cost_trimmed.contains('+')
                    || cost_trimmed.contains('*')
                    || cost_trimmed.contains('/')
                    || cost_trimmed.contains('(');
                let cost_cents = if cost_trimmed.is_empty() {
                    0
                } else if !is_formula {
                    parse_decimal_to_cents(&cost_trimmed, &settings.currency).unwrap_or(0)
                } else {
                    crate::tax_shipping::evaluate_shipping_formula(
                        &cost_trimmed,
                        1,
                        0,
                        &settings.currency,
                    )
                    .unwrap_or(0)
                };
                let mut class_costs = HashMap::new();
                for sc in crate::tags_attrs::list_shipping_classes(cx).unwrap_or_default() {
                    if let Some(val) = req.post_str(&format!("class_cost_{}", sc.slug)) {
                        let t = val.trim();
                        if !t.is_empty() {
                            class_costs.insert(sc.slug, t.to_owned());
                        }
                    }
                }
                if let Some(val) = req.post_str("class_cost_no_class") {
                    let t = val.trim();
                    if !t.is_empty() {
                        class_costs.insert("no_class".into(), t.to_owned());
                    }
                }
                let m = ShippingMethod {
                    zone_id: req
                        .post_str("zone_id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0),
                    method_type: req
                        .post_str("method_type")
                        .unwrap_or_else(|| "flat_rate".into()),
                    title: req.post_str("title").unwrap_or_default(),
                    cost_cents,
                    min_order_cents: req
                        .post_str("min_order")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0),
                    taxable: true,
                    enabled: true,
                    sort_order: 10,
                    cost_formula: cost_trimmed,
                    class_costs,
                    ..Default::default()
                };
                match create_shipping_method(cx, m) {
                    Ok(_) => notice = Some((false, "Shipping method added.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("update_shipping_method") => {
                let mid = req
                    .post_str("method_id")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                let raw_cost = req
                    .post_str("cost_formula")
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| req.post_str("cost"))
                    .unwrap_or_default();
                let cost_trimmed = raw_cost.trim().to_owned();
                let is_formula = cost_trimmed.contains('[')
                    || cost_trimmed.contains('+')
                    || cost_trimmed.contains('*')
                    || cost_trimmed.contains('/')
                    || cost_trimmed.contains('(');
                let cost_cents = if cost_trimmed.is_empty() {
                    0
                } else if !is_formula {
                    parse_decimal_to_cents(&cost_trimmed, &settings.currency).unwrap_or(0)
                } else {
                    crate::tax_shipping::evaluate_shipping_formula(
                        &cost_trimmed,
                        1,
                        0,
                        &settings.currency,
                    )
                    .unwrap_or(0)
                };
                let mut class_costs = HashMap::new();
                for sc in crate::tags_attrs::list_shipping_classes(cx).unwrap_or_default() {
                    if let Some(val) = req.post_str(&format!("class_cost_{}", sc.slug)) {
                        let t = val.trim();
                        if !t.is_empty() {
                            class_costs.insert(sc.slug, t.to_owned());
                        }
                    }
                }
                if let Some(val) = req.post_str("class_cost_no_class") {
                    let t = val.trim();
                    if !t.is_empty() {
                        class_costs.insert("no_class".into(), t.to_owned());
                    }
                }
                let m = ShippingMethod {
                    id: mid,
                    zone_id: req
                        .post_str("zone_id")
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0),
                    method_type: req
                        .post_str("method_type")
                        .unwrap_or_else(|| "flat_rate".into()),
                    title: req.post_str("title").unwrap_or_default(),
                    cost_cents,
                    min_order_cents: req
                        .post_str("min_order")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0),
                    taxable: req.post_str("taxable").is_some(),
                    enabled: true,
                    sort_order: 10,
                    cost_formula: cost_trimmed,
                    class_costs,
                };
                match crate::tax_shipping::update_shipping_method(cx, m) {
                    Ok(_) => notice = Some((false, "Shipping method updated.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_shipping_method") => {
                if let Some(id) = req
                    .post_str("method_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let _ = delete_shipping_method(cx, id);
                    notice = Some((false, "Shipping method deleted.".into()));
                }
            }
            Some("create_api_key") => {
                let desc = req
                    .post_str("description")
                    .unwrap_or_else(|| "API Key".into());
                let perms = req
                    .post_str("permissions")
                    .unwrap_or_else(|| "read_write".into());
                match create_api_key(cx, cx.host_current_user_id(), &desc, &perms) {
                    Ok(created) => {
                        newly_created_key = Some(created);
                        notice = Some((
                            false,
                            "REST API key generated. Copy the consumer key & secret now.".into(),
                        ));
                    }
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("revoke_api_key") => {
                if let Some(id) = req.post_str("key_id").and_then(|s| s.parse::<i64>().ok()) {
                    let _ = revoke_api_key(cx, id);
                    notice = Some((false, "API key revoked.".into()));
                }
            }
            Some("create_webhook") => {
                let wh = WebhookRecord {
                    name: req.post_str("name").unwrap_or_default(),
                    topic: req
                        .post_str("topic")
                        .unwrap_or_else(|| "order.created".into()),
                    delivery_url: req.post_str("delivery_url").unwrap_or_default(),
                    secret: req.post_str("secret").unwrap_or_default(),
                    status: "active".into(),
                    ..Default::default()
                };
                match create_webhook(cx, wh) {
                    Ok(_) => notice = Some((false, "Webhook created.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_webhook") => {
                if let Some(id) = req
                    .post_str("webhook_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let _ = delete_webhook(cx, id);
                    notice = Some((false, "Webhook deleted.".into()));
                }
            }
            Some("add_shipping_class") => {
                let sc = crate::tags_attrs::ShippingClass {
                    name: req.post_str("name").unwrap_or_default(),
                    slug: req.post_str("slug").unwrap_or_default(),
                    description: req.post_str("description").unwrap_or_default(),
                    extra_cost_cents: req
                        .post_str("extra_cost")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0),
                    ..Default::default()
                };
                match crate::tags_attrs::create_shipping_class(cx, sc) {
                    Ok(c) => {
                        notice = Some((false, format!("Shipping class '{}' created.", c.name)))
                    }
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("delete_shipping_class") => {
                if let Some(id) = req.post_str("class_id").and_then(|s| s.parse::<i64>().ok()) {
                    let _ = crate::tags_attrs::delete_shipping_class(cx, id);
                    notice = Some((false, "Shipping class deleted.".into()));
                }
            }
            Some("run_cron_now") => match crate::automation::run_scheduled_tasks(cx) {
                Ok(rep) => {
                    notice = Some((
                        false,
                        format!(
                            "Maintenance cron complete: {} unpaid order(s) cancelled, {} session(s) pruned, {} low-stock alert(s).",
                            rep.cancelled_unpaid_orders, rep.pruned_sessions, rep.low_stock_alerts
                        ),
                    ));
                }
                Err(e) => notice = Some((true, e)),
            },
            Some("migrate_wp_dry") | Some("migrate_wp_run") => {
                let dry_run = req.post_str("action").as_deref() == Some("migrate_wp_dry");
                match crate::migrate::migrate_from_php_woocommerce(cx, dry_run) {
                    Ok(rep) => {
                        notice = Some((
                            false,
                            format!(
                                "{} complete: {} categories, {} tags, {} products, {} variations, {} coupons, {} orders ({} skipped).",
                                if dry_run {
                                    "PHP Commerce Migration Dry-Run"
                                } else {
                                    "PHP Commerce Migration"
                                },
                                rep.categories_imported,
                                rep.tags_imported,
                                rep.products_imported,
                                rep.variations_imported,
                                rep.coupons_imported,
                                rep.orders_imported,
                                rep.skipped
                            ),
                        ));
                    }
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("send_test_email") => {
                let to = cx.host_admin_email();
                let sample = crate::orders::Order {
                    order_number: "WPC-TEST".into(),
                    status: "processing".into(),
                    currency: settings.currency.clone(),
                    subtotal_cents: 4900,
                    total_cents: 4900,
                    payment_method_title: "Test Payment".into(),
                    ..Default::default()
                };
                let html = crate::emails::render_order_email_html(
                    &sample,
                    &settings,
                    "Test Order Email",
                    "This is a sample responsive HTML order email from WPRS Commerce.",
                );
                let headers = vec!["Content-Type: text/html; charset=UTF-8".to_string()];
                match cx.host_send_mail(
                    &to,
                    &format!("[{}] Test HTML Order Email", settings.store_name),
                    &html,
                    &headers,
                ) {
                    Ok(_) => notice = Some((false, format!("Test HTML email sent to {to}."))),
                    Err(e) => notice = Some((true, e)),
                }
            }
            _ => {}
        }
    }

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let header = wc_admin_header(cx, &settings, SLUG_SETTINGS, &[("Settings", None)]);
    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\">{}",
        notice_html(notice)
    );

    // Authentic WordPress/WooCommerce .nav-tab-wrapper.woo-nav-tab-wrapper
    out.push_str("<nav class=\"nav-tab-wrapper woo-nav-tab-wrapper\">");
    for (t, label) in [
        ("general", "General"),
        ("products", "Products"),
        ("tax", "Tax"),
        ("shipping", "Shipping"),
        ("payments", "Payments"),
        ("accounts", "Accounts &amp; Privacy"),
        ("emails", "Emails"),
        ("advanced", "Advanced"),
    ] {
        let cls = if tab == t {
            "nav-tab nav-tab-active"
        } else {
            "nav-tab"
        };
        let _ = write!(
            out,
            "<a class=\"{cls}\" href=\"admin.php?page={SLUG_SETTINGS}&amp;tab={t}\">{label}</a>"
        );
    }
    out.push_str("</nav>");

    match tab {
        "products" => {
            let _ = write!(
                out,
                "<ul class=\"subsubsub wc-subtabs\">\
                   <li><a href=\"#wc-prod-general\" class=\"current\">General</a> |</li>\
                   <li><a href=\"#wc-prod-inventory\">Inventory</a> |</li>\
                   <li><a href=\"#wc-prod-downloadable\">Downloadable products</a></li>\
                 </ul><br class=\"clear\">\
                 <form method=\"post\">\
                   <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                   <input type=\"hidden\" name=\"tab\" value=\"products\">\
                   <input type=\"hidden\" name=\"action\" value=\"save_products_settings\">\
                   <h2 id=\"wc-prod-general\">Measurements &amp; Reviews</h2>\
                   <table class=\"form-table\">\
                     <tr><th scope=\"row\">Weight unit</th><td>\
                       <select name=\"weight_unit\">\
                         <option value=\"g\"{}>g</option>\
                         <option value=\"kg\"{}>kg</option>\
                         <option value=\"lbs\"{}>lbs</option>\
                         <option value=\"oz\"{}>oz</option>\
                       </select>\
                     </td></tr>\
                     <tr><th scope=\"row\">Dimensions unit</th><td>\
                       <select name=\"dimension_unit\">\
                         <option value=\"mm\"{}>mm</option>\
                         <option value=\"cm\"{}>cm</option>\
                         <option value=\"in\"{}>in</option>\
                         <option value=\"m\"{}>m</option>\
                       </select>\
                     </td></tr>\
                     <tr><th scope=\"row\">Reviews</th><td>\
                       <label><input type=\"checkbox\" name=\"enable_reviews\" value=\"1\"{}> Enable product reviews</label>\
                     </td></tr>\
                   </table>\
                   <h2 id=\"wc-prod-inventory\">Inventory</h2>\
                   <table class=\"form-table\">\
                     <tr><th scope=\"row\">Manage stock</th><td>\
                       <label><input type=\"checkbox\" name=\"manage_stock_default\" value=\"1\"{}> Enable stock management by default</label>\
                     </td></tr>\
                     <tr><th scope=\"row\">Hold stock (minutes)</th><td>\
                       <input type=\"number\" name=\"hold_stock_minutes\" value=\"{}\" style=\"width:90px\">\
                       <p class=\"description\">Hold stock for unpaid orders for x minutes before cancelling.</p>\
                     </td></tr>\
                     <tr><th scope=\"row\">Low stock threshold</th><td>\
                       <input type=\"number\" name=\"low_stock_threshold\" value=\"{}\" style=\"width:90px\">\
                       <p class=\"description\">Products at or below this count trigger low-stock alerts.</p>\
                     </td></tr>\
                   </table>\
                   <h2 id=\"wc-prod-downloadable\">Downloadable products</h2>\
                   <table class=\"form-table\">\
                     <tr><th scope=\"row\">Download limit</th><td>\
                       <input type=\"number\" name=\"download_limit_default\" value=\"{}\" style=\"width:90px\">\
                       <p class=\"description\">Default downloads per file (<code>-1</code> for unlimited).</p>\
                     </td></tr>\
                     <tr><th scope=\"row\">Download expiry (days)</th><td>\
                       <input type=\"number\" name=\"download_expiry_days\" value=\"{}\" style=\"width:90px\">\
                       <p class=\"description\">Number of days before download links expire (<code>0</code> = never).</p>\
                     </td></tr>\
                   </table>\
                   <p class=\"submit\"><button type=\"submit\" class=\"button button-primary\">Save changes</button></p>\
                 </form>",
                esc(&nonce),
                sel_eq(&settings.weight_unit, "g"),
                sel_eq(&settings.weight_unit, "kg"),
                sel_eq(&settings.weight_unit, "lbs"),
                sel_eq(&settings.weight_unit, "oz"),
                sel_eq(&settings.dimension_unit, "mm"),
                sel_eq(&settings.dimension_unit, "cm"),
                sel_eq(&settings.dimension_unit, "in"),
                sel_eq(&settings.dimension_unit, "m"),
                chk(settings.enable_reviews),
                chk(settings.manage_stock_default),
                settings.hold_stock_minutes,
                settings.low_stock_threshold,
                settings.download_limit_default,
                settings.download_expiry_days,
            );
        }
        "tax" => {
            let tax_classes = crate::tax_shipping::list_tax_classes(&settings);
            let active_tax_sec = if section.is_empty() {
                "options"
            } else {
                section.as_str()
            };

            // Sub-navigation: Tax options | Standard rates | Reduced rate rates | Zero rate rates | Custom...
            out.push_str("<ul class=\"subsubsub wc-subtabs\">");
            let opt_cls = if active_tax_sec == "options" {
                " class=\"current\""
            } else {
                ""
            };
            let _ = write!(
                out,
                "<li><a href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=tax&amp;section=options\"{opt_cls}>Tax options</a></li>"
            );
            for (slug, label) in &tax_classes {
                let sec_key = if slug.is_empty() {
                    "standard"
                } else {
                    slug.as_str()
                };
                let cls = if active_tax_sec.eq_ignore_ascii_case(sec_key) {
                    " class=\"current\""
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "<li style=\"color:#c3c4c7\">|</li><li><a href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=tax&amp;section={}\"{cls}>{} rates</a></li>",
                    esc(sec_key),
                    esc(label),
                );
            }
            out.push_str("</ul><br class=\"clear\">");

            if active_tax_sec == "options" {
                let mut ship_tax_opts = format!(
                    "<option value=\"\"{}>Shipping tax class based on cart items</option>",
                    sel_eq(settings.shipping_tax_class.trim(), "")
                );
                let ship_cur = settings.shipping_tax_class.trim().to_ascii_lowercase();
                for (slug, label) in &tax_classes {
                    let val = if slug.is_empty() {
                        "standard"
                    } else {
                        slug.as_str()
                    };
                    let sel = sel_eq(&ship_cur, val);
                    let _ = write!(
                        ship_tax_opts,
                        "<option value=\"{}\"{sel}>{}</option>",
                        esc(val),
                        esc(label)
                    );
                }
                let tax_based = if settings.tax_based_on.trim().is_empty() {
                    "shipping"
                } else {
                    settings.tax_based_on.trim()
                };
                let disp_shop = if settings.tax_display_shop.trim().is_empty() {
                    "excl"
                } else {
                    settings.tax_display_shop.trim()
                };
                let disp_cart = if settings.tax_display_cart.trim().is_empty() {
                    "excl"
                } else {
                    settings.tax_display_cart.trim()
                };
                let _ = write!(
                    out,
                    "<form id=\"wc-tax-options\" method=\"post\">\
                       <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                       <input type=\"hidden\" name=\"tab\" value=\"tax\">\
                       <input type=\"hidden\" name=\"section\" value=\"options\">\
                       <input type=\"hidden\" name=\"action\" value=\"save_tax_options\">\
                       <h2>Tax options</h2>\
                       <table class=\"form-table\">\
                         <tr><th scope=\"row\">Prices entered with tax</th><td>\
                           <fieldset>\
                             <label style=\"display:block;margin-bottom:6px\"><input type=\"radio\" name=\"prices_include_tax\" value=\"yes\"{}> Yes, I will enter prices inclusive of tax</label>\
                             <label style=\"display:block\"><input type=\"radio\" name=\"prices_include_tax\" value=\"no\"{}> No, I will enter prices exclusive of tax</label>\
                           </fieldset>\
                           <p class=\"description\">This option determines whether catalog product prices include tax.</p>\
                         </td></tr>\
                         <tr><th scope=\"row\">Calculate tax based on</th><td>\
                           <select name=\"tax_based_on\" style=\"min-width:260px\">\
                             <option value=\"shipping\"{}>Customer shipping address</option>\
                             <option value=\"billing\"{}>Customer billing address</option>\
                             <option value=\"base\"{}>Shop base address</option>\
                           </select>\
                           <p class=\"description\">Determines which address is used to calculate taxes.</p>\
                         </td></tr>\
                         <tr><th scope=\"row\">Shipping tax class</th><td>\
                           <select name=\"shipping_tax_class\" style=\"min-width:260px\">{ship_tax_opts}</select>\
                           <p class=\"description\">Optionally control which tax class shipping gets, or leave it so shipping tax is based on the cart items themselves.</p>\
                         </td></tr>\
                         <tr><th scope=\"row\">Display prices in the shop</th><td>\
                           <select name=\"tax_display_shop\" style=\"min-width:220px\">\
                             <option value=\"excl\"{}>Excluding tax</option>\
                             <option value=\"incl\"{}>Including tax</option>\
                           </select>\
                         </td></tr>\
                         <tr><th scope=\"row\">Display prices during cart and checkout</th><td>\
                           <select name=\"tax_display_cart\" style=\"min-width:220px\">\
                             <option value=\"excl\"{}>Excluding tax</option>\
                             <option value=\"incl\"{}>Including tax</option>\
                           </select>\
                         </td></tr>\
                         <tr><th scope=\"row\">Additional tax classes</th><td>\
                           <textarea name=\"additional_tax_classes\" rows=\"4\" class=\"regular-text\" placeholder=\"Reduced rate&#10;Zero rate\">{}</textarea>\
                           <p class=\"description\">List additional tax classes you need below (1 per line). This is in addition to the default &ldquo;Standard rate&rdquo;. Each class gets its own rate table tab above.</p>\
                         </td></tr>\
                       </table>\
                       <p class=\"submit\"><button type=\"submit\" class=\"button button-primary\">Save changes</button></p>\
                     </form>",
                    esc(&nonce),
                    chk(settings.prices_include_tax),
                    chk(!settings.prices_include_tax),
                    sel_eq(tax_based, "shipping"),
                    sel_eq(tax_based, "billing"),
                    sel_eq(tax_based, "base"),
                    sel_eq(disp_shop, "excl"),
                    sel_eq(disp_shop, "incl"),
                    sel_eq(disp_cart, "excl"),
                    sel_eq(disp_cart, "incl"),
                    esc(&settings.additional_tax_classes.join("\n")),
                );
            } else {
                let target_slug = normalize_tax_class_slug(active_tax_sec);
                let active_label = tax_classes
                    .iter()
                    .find(|(slug, _)| *slug == target_slug)
                    .map(|(_, lbl)| lbl.as_str())
                    .unwrap_or("Standard");
                let active_sec_key = if target_slug.is_empty() {
                    "standard"
                } else {
                    target_slug.as_str()
                };
                let all_rates = list_tax_rates(cx).unwrap_or_default();
                let rates: Vec<&TaxRate> = all_rates
                    .iter()
                    .filter(|r| normalize_tax_class_slug(&r.tax_class) == target_slug)
                    .collect();

                let mut class_select_opts = String::new();
                for (slug, label) in &tax_classes {
                    let val = if slug.is_empty() {
                        "standard"
                    } else {
                        slug.as_str()
                    };
                    let sel = if *slug == target_slug {
                        " selected"
                    } else {
                        ""
                    };
                    let _ = write!(
                        class_select_opts,
                        "<option value=\"{}\"{sel}>{}</option>",
                        esc(val),
                        esc(label)
                    );
                }

                let _ = write!(
                    out,
                    "<div id=\"wc-tax-rates\" class=\"wc-card\">\
                       <div class=\"wc-card-header\"><h2>{} tax rates</h2><span class=\"wc-displaying-num\">{}</span></div>\
                       <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                         <thead><tr><th style=\"width:10%\">Country</th><th style=\"width:10%\">State</th><th style=\"width:13%\">Postcode</th><th style=\"width:12%\">City</th><th style=\"width:10%\">Rate %</th><th>Tax name</th><th style=\"width:9%;text-align:center\">Priority</th><th style=\"width:9%;text-align:center\">Compound</th><th style=\"width:9%;text-align:center\">Shipping</th><th style=\"width:72px\"></th></tr></thead><tbody>",
                    esc(active_label),
                    render_items_count(rates.len()),
                );
                for r in &rates {
                    let _ = write!(
                        out,
                        "<tr>\
                           <td><code>{}</code></td><td><code>{}</code></td><td><code>{}</code></td><td>{}</td>\
                           <td><strong>{}%</strong></td><td>{}</td>\
                           <td style=\"text-align:center\">{}</td>\
                           <td style=\"text-align:center\">{}</td><td style=\"text-align:center\">{}</td>\
                           <td style=\"text-align:right\">\
                             <form method=\"post\" style=\"display:inline\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"tax\"><input type=\"hidden\" name=\"section\" value=\"{}\">\
                             <input type=\"hidden\" name=\"action\" value=\"delete_tax_rate\"><input type=\"hidden\" name=\"tax_id\" value=\"{}\">\
                             <button type=\"submit\" class=\"button-link\" style=\"color:#b32d2e;cursor:pointer\">Delete</button></form>\
                           </td>\
                         </tr>",
                        if r.country.is_empty() {
                            "*".into()
                        } else {
                            esc(&r.country)
                        },
                        if r.state.is_empty() {
                            "*".into()
                        } else {
                            esc(&r.state)
                        },
                        if r.postcode.is_empty() {
                            "*".into()
                        } else {
                            esc(&r.postcode)
                        },
                        if r.city.is_empty() {
                            "*".into()
                        } else {
                            esc(&r.city)
                        },
                        bps_to_percent_str(r.rate_bps),
                        esc(&r.name),
                        r.priority,
                        if r.compound { "Yes" } else { "No" },
                        if r.shipping_taxable { "Yes" } else { "No" },
                        esc(&nonce),
                        esc(active_sec_key),
                        r.id,
                    );
                }
                if rates.is_empty() {
                    let _ = write!(
                        out,
                        "<tr><td colspan=\"10\">No tax rates configured for <strong>{}</strong>.</td></tr>",
                        esc(active_label)
                    );
                }
                let _ = write!(
                    out,
                    "</tbody></table>\
                     <div class=\"wc-card-body\" style=\"background:#f9f9fb;border-top:1px solid #dcdcde\">\
                       <h3 style=\"margin:0 0 10px;font-size:13px\">Insert tax rate row</h3>\
                       <form method=\"post\" style=\"display:flex;gap:8px;flex-wrap:wrap;align-items:center\">\
                         <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                         <input type=\"hidden\" name=\"tab\" value=\"tax\">\
                         <input type=\"hidden\" name=\"section\" value=\"{}\">\
                         <input type=\"hidden\" name=\"action\" value=\"add_tax_rate\">\
                         <select name=\"tax_class\" aria-label=\"Tax class\">{class_select_opts}</select>\
                         <input type=\"text\" name=\"country\" placeholder=\"Country (US)\" style=\"width:100px\">\
                         <input type=\"text\" name=\"state\" placeholder=\"State (CA)\" style=\"width:90px\">\
                         <input type=\"text\" name=\"postcode\" placeholder=\"Postcode\" style=\"width:95px\">\
                         <input type=\"text\" name=\"city\" placeholder=\"City\" style=\"width:95px\">\
                         <input type=\"text\" name=\"rate\" placeholder=\"8.25\" style=\"width:75px\" required>\
                         <input type=\"text\" name=\"name\" placeholder=\"Sales Tax\" value=\"Sales Tax\" style=\"width:130px\">\
                         <input type=\"number\" name=\"priority\" value=\"1\" min=\"1\" style=\"width:62px\" title=\"Priority\">\
                         <label><input type=\"checkbox\" name=\"shipping_taxable\" value=\"1\" checked> Tax shipping</label>\
                         <label><input type=\"checkbox\" name=\"compound\" value=\"1\"> Compound</label>\
                         <button type=\"submit\" class=\"button button-primary\">Insert row</button>\
                       </form>\
                     </div></div>",
                    esc(&nonce),
                    esc(active_sec_key),
                );
            }
        }
        "shipping" => {
            let zones = list_shipping_zones(cx).unwrap_or_default();
            let methods = list_shipping_methods(cx, None).unwrap_or_default();
            let ship_classes = crate::tags_attrs::list_shipping_classes(cx).unwrap_or_default();
            let active_ship_sec = if section.eq_ignore_ascii_case("classes") {
                "classes"
            } else {
                "zones"
            };

            let zones_cls = if active_ship_sec == "zones" {
                " class=\"current\""
            } else {
                ""
            };
            let classes_cls = if active_ship_sec == "classes" {
                " class=\"current\""
            } else {
                ""
            };
            let _ = write!(
                out,
                "<ul class=\"subsubsub wc-subtabs\">\
                   <li><a href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=shipping&amp;section=zones\"{zones_cls}>Shipping zones</a></li>\
                   <li style=\"color:#c3c4c7\">|</li>\
                   <li><a href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=shipping&amp;section=classes\"{classes_cls}>Shipping classes ({})</a></li>\
                 </ul><br class=\"clear\">",
                ship_classes.len(),
            );

            if active_ship_sec == "classes" {
                let _ = write!(
                    out,
                    "<div id=\"wc-ship-classes\" class=\"wc-card\">\
                       <div class=\"wc-card-header\"><h2>Shipping classes</h2><span class=\"wc-displaying-num\">{}</span></div>\
                       <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                         <thead><tr><th style=\"width:24%\">Shipping class</th><th style=\"width:18%\">Slug</th><th>Description</th><th style=\"width:16%;text-align:right\">Default surcharge</th><th style=\"width:84px\"></th></tr></thead><tbody>",
                    render_items_count(ship_classes.len()),
                );
                for sc in &ship_classes {
                    let _ = write!(
                        out,
                        "<tr><td><strong>{}</strong></td><td><code>{}</code></td><td style=\"color:#50575e\">{}</td><td style=\"text-align:right\">{}</td><td style=\"text-align:right\">\
                         <form method=\"post\" style=\"display:inline\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"shipping\"><input type=\"hidden\" name=\"section\" value=\"classes\">\
                         <input type=\"hidden\" name=\"action\" value=\"delete_shipping_class\"><input type=\"hidden\" name=\"class_id\" value=\"{}\">\
                         <button type=\"submit\" class=\"button-link\" style=\"color:#b32d2e;cursor:pointer\">Delete</button></form></td></tr>",
                        esc(&sc.name),
                        esc(&sc.slug),
                        if sc.description.trim().is_empty() {
                            "&mdash;".into()
                        } else {
                            esc(&sc.description)
                        },
                        esc(&settings.format_price(sc.extra_cost_cents)),
                        esc(&nonce),
                        sc.id,
                    );
                }
                if ship_classes.is_empty() {
                    out.push_str(
                        "<tr><td colspan=\"5\">No shipping classes defined yet. Add one below to set per-class flat-rate overrides.</td></tr>",
                    );
                }
                let _ = write!(
                    out,
                    "</tbody></table>\
                     <div class=\"wc-card-body\" style=\"background:#f9f9fb;border-top:1px solid #eee\">\
                       <h3 style=\"margin:0 0 10px;font-size:13px\">Add shipping class</h3>\
                       <form method=\"post\" style=\"display:flex;gap:8px;flex-wrap:wrap;align-items:center\">\
                         <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"shipping\"><input type=\"hidden\" name=\"section\" value=\"classes\">\
                         <input type=\"hidden\" name=\"action\" value=\"add_shipping_class\">\
                         <input type=\"text\" name=\"name\" placeholder=\"Heavy items\" required>\
                         <input type=\"text\" name=\"slug\" placeholder=\"heavy (optional)\" style=\"width:140px\">\
                         <input type=\"text\" name=\"description\" placeholder=\"Description (optional)\" style=\"width:200px\">\
                         <input type=\"text\" name=\"extra_cost\" placeholder=\"Surcharge (15.00)\" style=\"width:135px\">\
                         <button type=\"submit\" class=\"button button-primary\">Add shipping class</button>\
                       </form>\
                     </div></div>",
                    esc(&nonce),
                );
            } else {
                out.push_str(
                    "<h2 id=\"wc-ship-zones\">Shipping zones</h2>\
                     <p class=\"description\" style=\"margin-bottom:14px\">A shipping zone is a geographic region where a certain set of shipping methods are offered. Flat rate methods support dynamic cost formulas like <code>10 + [qty] * 2</code> or <code>[fee percent=\"10\" min_fee=\"5\"]</code>.</p>",
                );
                for z in &zones {
                    let region = if z.countries.is_empty() {
                        "Everywhere (Rest of the world)".to_owned()
                    } else {
                        z.countries.join(", ")
                    };
                    let _ = write!(
                        out,
                        "<div class=\"wc-card\">\
                           <div class=\"wc-card-header\">\
                             <div><h3 style=\"display:inline\">{}</h3> <span style=\"color:#646970;font-size:12.5px;margin-left:8px\">{}</span></div>\
                             <form method=\"post\" style=\"margin:0\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"shipping\"><input type=\"hidden\" name=\"section\" value=\"zones\">\
                             <input type=\"hidden\" name=\"action\" value=\"delete_shipping_zone\"><input type=\"hidden\" name=\"zone_id\" value=\"{}\">\
                             <button type=\"submit\" class=\"button-link\" style=\"color:#b32d2e;cursor:pointer\">Delete zone</button></form>\
                           </div>",
                        esc(&z.name),
                        esc(&region),
                        esc(&nonce),
                        z.id,
                    );
                    let zm: Vec<&ShippingMethod> =
                        methods.iter().filter(|m| m.zone_id == z.id).collect();
                    if !zm.is_empty() {
                        out.push_str(
                            "<table class=\"wp-list-table widefat fixed\" style=\"border:0;box-shadow:none\">\
                             <thead><tr><th style=\"width:24%\">Shipping method</th><th style=\"width:14%\">Type</th><th>Cost / Formula</th><th style=\"width:14%\">Min order</th><th style=\"width:130px\"></th></tr></thead><tbody>",
                        );
                        for m in zm {
                            let cost_display = if !m.cost_formula.trim().is_empty() {
                                format!("<code>{}</code>", esc(&m.cost_formula))
                            } else {
                                esc(&settings.format_price(m.cost_cents))
                            };
                            let mut class_badges = String::new();
                            if !m.class_costs.is_empty() {
                                let mut sorted_cc: Vec<(&String, &String)> =
                                    m.class_costs.iter().collect();
                                sorted_cc.sort_by(|a, b| a.0.cmp(b.0));
                                class_badges.push_str("<div style=\"margin-top:4px\">");
                                for (k, v) in sorted_cc {
                                    let _ = write!(
                                        class_badges,
                                        "<span class=\"wc-term-chip\">{}: {}</span>",
                                        esc(k),
                                        esc(v)
                                    );
                                }
                                class_badges.push_str("</div>");
                            }
                            let edit_cost_val = if !m.cost_formula.trim().is_empty() {
                                m.cost_formula.clone()
                            } else {
                                cents_to_decimal_str(m.cost_cents, &settings.currency)
                            };
                            let mut edit_class_inputs = String::new();
                            if !ship_classes.is_empty() {
                                edit_class_inputs.push_str(
                                    "<div style=\"margin-top:10px;padding-top:10px;border-top:1px solid #ececec\">\
                                       <div style=\"font-size:12px;font-weight:600;color:#3c434a;margin-bottom:6px\">Shipping class cost overrides (formula or fixed cost)</div>\
                                       <div class=\"wc-pay-config-grid\">",
                                );
                                for sc in &ship_classes {
                                    let cur_val =
                                        m.class_costs.get(&sc.slug).map_or("", String::as_str);
                                    let _ = write!(
                                        edit_class_inputs,
                                        "<div><label style=\"display:block;font-size:12px;font-weight:600;margin-bottom:3px\">&ldquo;{}&rdquo; class cost</label>\
                                         <input type=\"text\" name=\"class_cost_{}\" value=\"{}\" placeholder=\"e.g. 15 * [qty]\" style=\"width:100%\"></div>",
                                        esc(&sc.name),
                                        esc(&sc.slug),
                                        esc(cur_val),
                                    );
                                }
                                let no_cls_val =
                                    m.class_costs.get("no_class").map_or("", String::as_str);
                                let _ = write!(
                                    edit_class_inputs,
                                    "<div><label style=\"display:block;font-size:12px;font-weight:600;margin-bottom:3px\">No shipping class cost</label>\
                                     <input type=\"text\" name=\"class_cost_no_class\" value=\"{}\" placeholder=\"Optional\" style=\"width:100%\"></div>\
                                     </div></div>",
                                    esc(no_cls_val),
                                );
                            }
                            let _ = write!(
                                out,
                                "<tr>\
                                   <td><strong>{}</strong></td>\
                                   <td><code>{}</code></td>\
                                   <td>{cost_display}{class_badges}</td>\
                                   <td>{}</td>\
                                   <td style=\"text-align:right;white-space:nowrap\">\
                                     <button type=\"button\" class=\"button button-small\" onclick=\"document.getElementById('wc-ship-m-{}').classList.toggle('is-open')\">Edit</button> \
                                     <form method=\"post\" style=\"display:inline\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"shipping\"><input type=\"hidden\" name=\"section\" value=\"zones\">\
                                     <input type=\"hidden\" name=\"action\" value=\"delete_shipping_method\"><input type=\"hidden\" name=\"method_id\" value=\"{}\">\
                                     <button type=\"submit\" class=\"button-link\" style=\"color:#b32d2e;cursor:pointer;margin-left:4px\">Remove</button></form>\
                                   </td>\
                                 </tr>\
                                 <tr id=\"wc-ship-m-{}\" class=\"wc-pay-config-row\">\
                                   <td colspan=\"5\" style=\"padding:0\">\
                                     <div class=\"wc-pay-config-box\">\
                                       <form method=\"post\">\
                                         <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                                         <input type=\"hidden\" name=\"tab\" value=\"shipping\">\
                                         <input type=\"hidden\" name=\"section\" value=\"zones\">\
                                         <input type=\"hidden\" name=\"action\" value=\"update_shipping_method\">\
                                         <input type=\"hidden\" name=\"method_id\" value=\"{}\">\
                                         <input type=\"hidden\" name=\"zone_id\" value=\"{}\">\
                                         <div class=\"wc-pay-config-grid\">\
                                           <div><label style=\"display:block;font-size:12px;font-weight:600;margin-bottom:3px\">Method title</label><input type=\"text\" name=\"title\" value=\"{}\" style=\"width:100%\" required></div>\
                                           <div><label style=\"display:block;font-size:12px;font-weight:600;margin-bottom:3px\">Method type</label>\
                                             <select name=\"method_type\" style=\"width:100%\">\
                                               <option value=\"flat_rate\"{}>Flat rate</option>\
                                               <option value=\"free_shipping\"{}>Free shipping</option>\
                                               <option value=\"local_pickup\"{}>Local pickup</option>\
                                             </select>\
                                           </div>\
                                           <div><label style=\"display:block;font-size:12px;font-weight:600;margin-bottom:3px\">Cost / Formula</label><input type=\"text\" name=\"cost_formula\" value=\"{}\" placeholder=\"10 + [qty] * 2 or [fee percent=&quot;10&quot; min_fee=&quot;5&quot;]\" style=\"width:100%\"></div>\
                                           <div><label style=\"display:block;font-size:12px;font-weight:600;margin-bottom:3px\">Minimum order amount ({})</label><input type=\"text\" name=\"min_order\" value=\"{}\" style=\"width:100%\"></div>\
                                         </div>\
                                         <p style=\"margin:8px 0 0\"><label><input type=\"checkbox\" name=\"taxable\" value=\"1\"{}> Taxable shipping method</label></p>\
                                         {edit_class_inputs}\
                                         <p style=\"margin:10px 0 0\"><button type=\"submit\" class=\"button button-primary\">Save method</button></p>\
                                       </form>\
                                     </div>\
                                   </td>\
                                 </tr>",
                                esc(&m.title),
                                esc(&m.method_type),
                                esc(&settings.format_price(m.min_order_cents)),
                                m.id,
                                esc(&nonce),
                                m.id,
                                m.id,
                                esc(&nonce),
                                m.id,
                                m.zone_id,
                                esc(&m.title),
                                sel_eq(&m.method_type, "flat_rate"),
                                sel_eq(&m.method_type, "free_shipping"),
                                sel_eq(&m.method_type, "local_pickup"),
                                esc(&edit_cost_val),
                                esc(&settings.currency),
                                esc(&cents_to_decimal_str(m.min_order_cents, &settings.currency)),
                                chk(m.taxable),
                            );
                        }
                        out.push_str("</tbody></table>");
                    }
                    let mut add_class_inputs = String::new();
                    if !ship_classes.is_empty() {
                        add_class_inputs.push_str(
                            "<div style=\"width:100%;display:flex;gap:8px;flex-wrap:wrap;align-items:center;margin-top:6px;padding-top:8px;border-top:1px dashed #dcdcde\">\
                               <span style=\"font-size:12px;font-weight:600;color:#50575e\">Class costs:</span>",
                        );
                        for sc in &ship_classes {
                            let _ = write!(
                                add_class_inputs,
                                "<input type=\"text\" name=\"class_cost_{}\" placeholder=\"{} cost/formula\" style=\"width:155px\" title=\"Cost override for {} shipping class\">",
                                esc(&sc.slug),
                                esc(&sc.name),
                                esc(&sc.name),
                            );
                        }
                        add_class_inputs.push_str("</div>");
                    }
                    let _ = write!(
                        out,
                        "<div class=\"wc-card-body\" style=\"background:#f9f9fb;border-top:1px solid #eee\">\
                           <form method=\"post\" style=\"display:flex;gap:8px;flex-wrap:wrap;align-items:center\">\
                             <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"shipping\"><input type=\"hidden\" name=\"section\" value=\"zones\">\
                             <input type=\"hidden\" name=\"action\" value=\"add_shipping_method\"><input type=\"hidden\" name=\"zone_id\" value=\"{}\">\
                             <select name=\"method_type\"><option value=\"flat_rate\">Flat rate</option><option value=\"free_shipping\">Free shipping</option><option value=\"local_pickup\">Local pickup</option></select>\
                             <input type=\"text\" name=\"title\" placeholder=\"Method title\" style=\"width:150px\" required>\
                             <input type=\"text\" name=\"cost\" placeholder=\"Cost / Formula (e.g. 10 + [qty] * 2)\" style=\"width:240px\">\
                             <input type=\"text\" name=\"min_order\" placeholder=\"Min order (free)\" style=\"width:125px\">\
                             <button type=\"submit\" class=\"button\">Add shipping method</button>\
                             {add_class_inputs}\
                           </form>\
                         </div></div>",
                        esc(&nonce),
                        z.id,
                    );
                }
                let _ = write!(
                    out,
                    "<div class=\"wc-card\">\
                       <div class=\"wc-card-header\"><h3>Add shipping zone</h3></div>\
                       <div class=\"wc-card-body\">\
                         <form method=\"post\" style=\"display:flex;gap:8px;flex-wrap:wrap;align-items:center\">\
                           <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"shipping\"><input type=\"hidden\" name=\"section\" value=\"zones\">\
                           <input type=\"hidden\" name=\"action\" value=\"add_shipping_zone\">\
                           <input type=\"text\" name=\"name\" placeholder=\"Zone name (e.g. United States)\" class=\"regular-text\" required>\
                           <input type=\"text\" name=\"countries\" placeholder=\"Country codes CSV (US,CA)\">\
                           <button type=\"submit\" class=\"button button-primary\">Add shipping zone</button>\
                         </form>\
                       </div>\
                     </div>",
                    esc(&nonce),
                );
            }
        }
        "payments" => {
            let site_base = cx.host_site_url().trim_end_matches('/').to_owned();
            let mut gateways = crate::payments::list_gateways_with_custom(cx, &settings);
            let builtin_order = [
                "stripe", "paypal", "square", "afterpay", "klarna", "mollie", "btcpay", "bacs",
                "cheque", "cod",
            ];
            gateways.sort_by_key(|g| {
                builtin_order
                    .iter()
                    .position(|&id| id.eq_ignore_ascii_case(&g.id))
                    .unwrap_or(builtin_order.len())
            });

            let _ = write!(
                out,
                "<h2>Payment methods</h2>\
                 <p class=\"description\" style=\"margin-bottom:14px\">Installed payment methods are listed below. Toggle a gateway to enable or disable it at checkout, click Manage to configure credentials, then click Save changes.</p>\
                 <form method=\"post\">\
                   <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                   <input type=\"hidden\" name=\"tab\" value=\"payments\">\
                   <input type=\"hidden\" name=\"action\" value=\"save_payments\">\
                   <table class=\"wp-list-table widefat fixed\">\
                     <thead><tr>\
                       <th style=\"width:36px\"></th>\
                       <th style=\"width:24%\">Method</th>\
                       <th style=\"width:10%;text-align:center\">Enabled</th>\
                       <th>Description</th>\
                       <th style=\"width:110px\"></th>\
                     </tr></thead>\
                     <tbody>",
                esc(&nonce),
            );

            for gw in &gateways {
                let gw_id = gw.id.trim().to_ascii_lowercase();
                let safe_dom: String = gw_id
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let cfg_id = format!("wc-gw-cfg-{safe_dom}");
                let is_builtin = builtin_order.contains(&gw_id.as_str());
                let display_name = match gw_id.as_str() {
                    "stripe" => "Stripe",
                    "paypal" => "PayPal",
                    "square" => "Square",
                    "afterpay" => "Afterpay / Clearpay",
                    "klarna" => "Klarna",
                    "mollie" => "Mollie",
                    "btcpay" => "BTCPay Server",
                    "bacs" => "Direct bank transfer",
                    "cheque" => "Check payments",
                    "cod" => "Cash on delivery",
                    _ => gw.title.as_str(),
                };
                let short_desc = match gw_id.as_str() {
                    "stripe" => {
                        "Accept credit cards, Apple Pay, Google Pay, and Embedded Payment Elements."
                    }
                    "paypal" => "Accept PayPal Orders v2, Pay Later, and debit/credit cards.",
                    "square" => "Accept cards, Apple Pay, and Google Pay via Square Payments API.",
                    "afterpay" => {
                        "Offer Pay in 4 interest-free installments with Afterpay / Clearpay."
                    }
                    "klarna" => "Offer Pay now, Pay later, and Slice it financing via Klarna.",
                    "mollie" => "Accept iDEAL, Bancontact, SEPA, Klarna, and cards through Mollie.",
                    "btcpay" => {
                        "Accept self-hosted Bitcoin on-chain and Lightning payments via BTCPay Server."
                    }
                    "bacs" => "Take payments in person via BACS / direct bank wire transfer.",
                    "cheque" => {
                        "Take payments in person via checks. Orders wait On hold until cleared."
                    }
                    "cod" => "Have customers pay with cash or card upon delivery.",
                    _ => gw.description.as_str(),
                };
                let custom_badge = if is_builtin {
                    ""
                } else {
                    " <span class=\"wc-term-chip\" style=\"font-weight:500\">Extension</span>"
                };
                let toggle_html = if is_builtin {
                    format!(
                        "<label class=\"wc-switch\"><input type=\"checkbox\" name=\"{}_enabled\" value=\"1\"{}><span class=\"wc-slider\"></span></label>",
                        esc(&gw_id),
                        chk(gw.enabled)
                    )
                } else {
                    format!(
                        "<label class=\"wc-switch\" title=\"Enabled state managed by custom payment extension\"><input type=\"checkbox\" disabled{}><span class=\"wc-slider\" style=\"opacity:.75;cursor:default\"></span></label>",
                        chk(gw.enabled)
                    )
                };

                let _ = write!(
                    out,
                    "<tr>\
                       <td style=\"text-align:center\"><span class=\"wc-drag-grip\" aria-hidden=\"true\">&#9776;</span></td>\
                       <td><strong>{}</strong>{custom_badge}</td>\
                       <td style=\"text-align:center\">{toggle_html}</td>\
                       <td style=\"color:#50575e\">{}</td>\
                       <td style=\"text-align:right\"><button type=\"button\" class=\"button\" onclick=\"document.getElementById('{cfg_id}').classList.toggle('is-open')\">Manage</button></td>\
                     </tr>\
                     <tr id=\"{cfg_id}\" class=\"wc-pay-config-row\">\
                       <td colspan=\"5\" style=\"padding:0\">\
                         <div class=\"wc-pay-config-box\">",
                    esc(display_name),
                    esc(short_desc),
                );

                match gw_id.as_str() {
                    "stripe" => {
                        let _ = write!(
                            out,
                            "<p style=\"margin-top:0\">\
                               <label style=\"margin-right:16px\"><input type=\"checkbox\" name=\"stripe_test_mode\" value=\"1\"{}> Test mode</label>\
                               <label><input type=\"checkbox\" name=\"stripe_embedded_checkout\" value=\"1\"{}> Embedded Payment Element</label>\
                             </p>\
                             <div class=\"wc-pay-config-grid\">\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Checkout title</label><input type=\"text\" name=\"stripe_title\" style=\"width:100%\" value=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Publishable Key</label><input type=\"text\" name=\"stripe_publishable_key\" style=\"width:100%\" value=\"{}\" placeholder=\"pk_test_…\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Secret Key (leave blank to keep existing)</label><input type=\"password\" name=\"stripe_secret_key\" style=\"width:100%\" placeholder=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Webhook Signing Secret (<code>whsec_…</code>)</label><input type=\"password\" name=\"stripe_webhook_secret\" style=\"width:100%\" placeholder=\"{}\"></div>\
                             </div>\
                             <p class=\"description\" style=\"margin:8px 0 0\">Webhook endpoint: <code>{}/wprs-commerce/webhook/stripe</code></p>",
                            chk(settings.stripe_test_mode),
                            chk(settings.stripe_embedded_checkout),
                            esc(&settings.stripe_title),
                            esc(&settings.stripe_publishable_key),
                            if settings.stripe_secret_key.is_empty() {
                                "sk_test_…"
                            } else {
                                "•••••••• (configured)"
                            },
                            if settings.stripe_webhook_secret.is_empty() {
                                "whsec_…"
                            } else {
                                "•••••••• (configured)"
                            },
                            esc(&site_base),
                        );
                    }
                    "paypal" => {
                        let _ = write!(
                            out,
                            "<p style=\"margin-top:0\"><label><input type=\"checkbox\" name=\"paypal_sandbox\" value=\"1\"{}> Sandbox mode</label></p>\
                             <div class=\"wc-pay-config-grid\">\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Checkout title</label><input type=\"text\" name=\"paypal_title\" style=\"width:100%\" value=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Client ID</label><input type=\"text\" name=\"paypal_client_id\" style=\"width:100%\" value=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Client Secret (leave blank to keep existing)</label><input type=\"password\" name=\"paypal_client_secret\" style=\"width:100%\" placeholder=\"{}\"></div>\
                             </div>",
                            chk(settings.paypal_sandbox),
                            esc(&settings.paypal_title),
                            esc(&settings.paypal_client_id),
                            if settings.paypal_client_secret.is_empty() {
                                "PayPal Client Secret"
                            } else {
                                "•••••••• (configured)"
                            },
                        );
                    }
                    "square" => {
                        let _ = write!(
                            out,
                            "<p style=\"margin-top:0\"><label><input type=\"checkbox\" name=\"square_sandbox\" value=\"1\"{}> Sandbox mode</label></p>\
                             <div class=\"wc-pay-config-grid\">\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Checkout title</label><input type=\"text\" name=\"square_title\" style=\"width:100%\" value=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Location ID</label><input type=\"text\" name=\"square_location_id\" style=\"width:100%\" value=\"{}\" placeholder=\"L…\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Access Token (leave blank to keep existing)</label><input type=\"password\" name=\"square_access_token\" style=\"width:100%\" placeholder=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Webhook Signature Key</label><input type=\"password\" name=\"square_webhook_signature_key\" style=\"width:100%\" placeholder=\"{}\"></div>\
                             </div>\
                             <p class=\"description\" style=\"margin:8px 0 0\">Webhook endpoint: <code>{}/wprs-commerce/webhook/square</code></p>",
                            chk(settings.square_sandbox),
                            esc(&settings.square_title),
                            esc(&settings.square_location_id),
                            if settings.square_access_token.is_empty() {
                                "EAAAl…"
                            } else {
                                "•••••••• (configured)"
                            },
                            if settings.square_webhook_signature_key.is_empty() {
                                "Webhook signature key"
                            } else {
                                "•••••••• (configured)"
                            },
                            esc(&site_base),
                        );
                    }
                    "afterpay" => {
                        let _ = write!(
                            out,
                            "<p style=\"margin-top:0\"><label><input type=\"checkbox\" name=\"afterpay_sandbox\" value=\"1\"{}> Sandbox mode</label></p>\
                             <div class=\"wc-pay-config-grid\">\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Checkout title</label><input type=\"text\" name=\"afterpay_title\" style=\"width:100%\" value=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Merchant ID</label><input type=\"text\" name=\"afterpay_merchant_id\" style=\"width:100%\" value=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Secret Key (leave blank to keep existing)</label><input type=\"password\" name=\"afterpay_secret_key\" style=\"width:100%\" placeholder=\"{}\"></div>\
                             </div>",
                            chk(settings.afterpay_sandbox),
                            esc(&settings.afterpay_title),
                            esc(&settings.afterpay_merchant_id),
                            if settings.afterpay_secret_key.is_empty() {
                                "Afterpay Secret Key"
                            } else {
                                "•••••••• (configured)"
                            },
                        );
                    }
                    "klarna" => {
                        let kreg = if settings.klarna_region.trim().is_empty() {
                            "US"
                        } else {
                            settings.klarna_region.trim()
                        };
                        let _ = write!(
                            out,
                            "<p style=\"margin-top:0\"><label><input type=\"checkbox\" name=\"klarna_sandbox\" value=\"1\"{}> Playground (sandbox) mode</label></p>\
                             <div class=\"wc-pay-config-grid\">\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Checkout title</label><input type=\"text\" name=\"klarna_title\" style=\"width:100%\" value=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Region</label>\
                                 <select name=\"klarna_region\" style=\"width:100%\">\
                                   <option value=\"US\"{}>North America (US)</option>\
                                   <option value=\"EU\"{}>Europe (EU)</option>\
                                   <option value=\"OC\"{}>Oceania (OC)</option>\
                                 </select>\
                               </div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">API Username (UID)</label><input type=\"text\" name=\"klarna_username\" style=\"width:100%\" value=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">API Password (leave blank to keep existing)</label><input type=\"password\" name=\"klarna_password\" style=\"width:100%\" placeholder=\"{}\"></div>\
                             </div>",
                            chk(settings.klarna_sandbox),
                            esc(&settings.klarna_title),
                            sel_eq(kreg, "US"),
                            sel_eq(kreg, "EU"),
                            sel_eq(kreg, "OC"),
                            esc(&settings.klarna_username),
                            if settings.klarna_password.is_empty() {
                                "Klarna API Password"
                            } else {
                                "•••••••• (configured)"
                            },
                        );
                    }
                    "mollie" => {
                        let _ = write!(
                            out,
                            "<div class=\"wc-pay-config-grid\">\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Checkout title</label><input type=\"text\" name=\"mollie_title\" style=\"width:100%\" value=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">API Key (leave blank to keep existing)</label><input type=\"password\" name=\"mollie_api_key\" style=\"width:100%\" placeholder=\"{}\"></div>\
                             </div>\
                             <p class=\"description\" style=\"margin:8px 0 0\">Webhook endpoint: <code>{}/wprs-commerce/webhook/mollie</code></p>",
                            esc(&settings.mollie_title),
                            if settings.mollie_api_key.is_empty() {
                                "live_… or test_…"
                            } else {
                                "•••••••• (configured)"
                            },
                            esc(&site_base),
                        );
                    }
                    "btcpay" => {
                        let _ = write!(
                            out,
                            "<div class=\"wc-pay-config-grid\">\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Checkout title</label><input type=\"text\" name=\"btcpay_title\" style=\"width:100%\" value=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">BTCPay Server URL</label><input type=\"url\" name=\"btcpay_server_url\" style=\"width:100%\" value=\"{}\" placeholder=\"https://btcpay.example.com\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Store ID</label><input type=\"text\" name=\"btcpay_store_id\" style=\"width:100%\" value=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Greenfield API Key (leave blank to keep existing)</label><input type=\"password\" name=\"btcpay_api_key\" style=\"width:100%\" placeholder=\"{}\"></div>\
                               <div><label style=\"display:block;font-weight:600;margin-bottom:4px\">Webhook Secret</label><input type=\"password\" name=\"btcpay_webhook_secret\" style=\"width:100%\" placeholder=\"{}\"></div>\
                             </div>\
                             <p class=\"description\" style=\"margin:8px 0 0\">Webhook endpoint: <code>{}/wprs-commerce/webhook/btcpay</code></p>",
                            esc(&settings.btcpay_title),
                            esc(&settings.btcpay_server_url),
                            esc(&settings.btcpay_store_id),
                            if settings.btcpay_api_key.is_empty() {
                                "BTCPay API Key"
                            } else {
                                "•••••••• (configured)"
                            },
                            if settings.btcpay_webhook_secret.is_empty() {
                                "BTCPay Webhook Secret"
                            } else {
                                "•••••••• (configured)"
                            },
                            esc(&site_base),
                        );
                    }
                    "bacs" => {
                        let _ = write!(
                            out,
                            "<p style=\"margin-top:0\"><label style=\"display:block;font-weight:600;margin-bottom:4px\">Checkout title</label><input type=\"text\" name=\"bacs_title\" class=\"regular-text\" value=\"{}\"></p>\
                             <p style=\"margin-bottom:0\"><label style=\"display:block;font-weight:600;margin-bottom:4px\">Bank transfer instructions shown on checkout &amp; thank-you page</label>\
                             <textarea name=\"bacs_instructions\" rows=\"3\" class=\"large-text\">{}</textarea></p>",
                            esc(&settings.bacs_title),
                            esc(&settings.bacs_instructions),
                        );
                    }
                    "cheque" => {
                        let _ = write!(
                            out,
                            "<p style=\"margin-top:0\"><label style=\"display:block;font-weight:600;margin-bottom:4px\">Checkout title</label><input type=\"text\" name=\"cheque_title\" class=\"regular-text\" value=\"{}\"></p>\
                             <p style=\"margin-bottom:0\"><label style=\"display:block;font-weight:600;margin-bottom:4px\">Check payment instructions</label>\
                             <textarea name=\"cheque_instructions\" rows=\"3\" class=\"large-text\">{}</textarea></p>",
                            esc(&settings.cheque_title),
                            esc(&settings.cheque_instructions),
                        );
                    }
                    "cod" => {
                        let _ = write!(
                            out,
                            "<p style=\"margin-top:0\"><label style=\"display:block;font-weight:600;margin-bottom:4px\">Checkout title</label><input type=\"text\" name=\"cod_title\" class=\"regular-text\" value=\"{}\"></p>\
                             <p style=\"margin-bottom:0\"><label style=\"display:block;font-weight:600;margin-bottom:4px\">Cash on delivery instructions</label>\
                             <textarea name=\"cod_instructions\" rows=\"3\" class=\"large-text\">{}</textarea></p>",
                            esc(&settings.cod_title),
                            esc(&settings.cod_instructions),
                        );
                    }
                    _ => {
                        let supports_str = if gw.supports.is_empty() {
                            "products".to_owned()
                        } else {
                            gw.supports.join(", ")
                        };
                        let _ = write!(
                            out,
                            "<p style=\"margin:0;color:#50575e\">Registered custom <code>PaymentGatewayProvider</code> (ID: <code>{}</code> &middot; Supports: <code>{}</code>). Configuration is managed by the provider plugin.</p>",
                            esc(&gw.id),
                            esc(&supports_str),
                        );
                    }
                }
                out.push_str("</div></td></tr>");
            }

            out.push_str(
                "</tbody></table>\
                 <p class=\"submit\"><button type=\"submit\" class=\"button button-primary\">Save changes</button></p>\
                 </form>",
            );
        }
        "accounts" => {
            let _ = write!(
                out,
                "<form method=\"post\">\
                   <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                   <input type=\"hidden\" name=\"tab\" value=\"accounts\">\
                   <input type=\"hidden\" name=\"action\" value=\"save_accounts_settings\">\
                   <h2>Guest checkout &amp; Customer accounts</h2>\
                   <table class=\"form-table\">\
                     <tr><th scope=\"row\">Guest checkout</th><td>\
                       <label><input type=\"checkbox\" name=\"guest_checkout\" value=\"1\"{}> Allow customers to place orders without an account</label>\
                     </td></tr>\
                     <tr><th scope=\"row\">Customer self-service portal</th><td>\
                       <a href=\"/my-account/\" target=\"_blank\"><code>/my-account/</code></a>\
                       <p class=\"description\">Customers can view order history, download digital files, and update addresses.</p>\
                     </td></tr>\
                   </table>\
                   <p class=\"submit\"><button type=\"submit\" class=\"button button-primary\">Save changes</button></p>\
                 </form>",
                esc(&nonce),
                chk(settings.guest_checkout),
            );
        }
        "emails" => {
            let templates = crate::emails::list_email_templates(&settings);
            let preview_id = req.get_str("preview").filter(|s| !s.trim().is_empty());

            if let Some(ref pid) = preview_id {
                let tpl_title = templates
                    .iter()
                    .find(|t| t.id == pid.as_str())
                    .map(|t| t.title)
                    .unwrap_or("Email template");
                let (subj, html_body) = crate::emails::render_email_preview(cx, pid, &settings);
                let plain_body = crate::emails::html_to_plain_text(&html_body);
                let _ = write!(
                    out,
                    "<div class=\"wc-card\">\
                       <div class=\"wc-card-header\">\
                         <h2>Email preview &mdash; {}</h2>\
                         <div style=\"display:flex;align-items:center;gap:10px\">\
                           <div class=\"wc-email-preview-tabs\" role=\"tablist\">\
                             <button type=\"button\" id=\"wc-ep-btn-html\" class=\"is-active\" onclick=\"wcEmailPreviewTab('html')\">HTML</button>\
                             <button type=\"button\" id=\"wc-ep-btn-plain\" onclick=\"wcEmailPreviewTab('plain')\">Plain text</button>\
                           </div>\
                           <a class=\"button button-small\" href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=emails\">Close preview</a>\
                         </div>\
                       </div>\
                       <div class=\"wc-card-body\">\
                         <p style=\"margin:0 0 12px;font-size:13px\"><strong>Subject:</strong> <code>{}</code></p>\
                         <iframe id=\"wc-ep-pane-html\" class=\"wc-email-preview-frame\" sandbox=\"\" srcdoc=\"{}\" title=\"Rendered HTML email preview\"></iframe>\
                         <pre id=\"wc-ep-pane-plain\" class=\"wc-email-plain-box\" style=\"display:none\">{}</pre>\
                       </div>\
                     </div>\
                     <script>function wcEmailPreviewTab(m){{\
                       var h=document.getElementById('wc-ep-pane-html'),p=document.getElementById('wc-ep-pane-plain');\
                       var bh=document.getElementById('wc-ep-btn-html'),bp=document.getElementById('wc-ep-btn-plain');\
                       if(h)h.style.display=(m==='html')?'block':'none';\
                       if(p)p.style.display=(m==='plain')?'block':'none';\
                       if(bh)bh.classList.toggle('is-active',m==='html');\
                       if(bp)bp.classList.toggle('is-active',m==='plain');\
                     }}</script>",
                    esc(tpl_title),
                    esc(&subj),
                    esc(&html_body),
                    esc(&plain_body),
                );
            }

            let base_color = {
                let c = settings.email_base_color.trim();
                if c.len() == 7
                    && c.starts_with('#')
                    && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
                {
                    c
                } else {
                    "#7f54b3"
                }
            };

            let _ = write!(
                out,
                "<form method=\"post\">\
                   <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                   <input type=\"hidden\" name=\"tab\" value=\"emails\">\
                   <input type=\"hidden\" name=\"action\" value=\"save_emails_settings\">\
                   <h2>Email notifications</h2>\
                   <p class=\"description\" style=\"margin-bottom:14px\">Email notifications sent from WPRS Commerce are listed below. Toggle any notification on or off, or click Preview to inspect the rendered HTML and plain-text output.</p>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"margin-bottom:22px\">\
                     <thead><tr>\
                       <th style=\"width:76px;text-align:center\">Enabled</th>\
                       <th style=\"width:44%\">Email</th>\
                       <th style=\"width:13%\">Content type</th>\
                       <th style=\"width:22%\">Recipient(s)</th>\
                       <th style=\"width:100px;text-align:right\">Actions</th>\
                     </tr></thead><tbody>",
                esc(&nonce),
            );
            for tpl in &templates {
                let field_name = match tpl.id {
                    "new_order" => "email_new_order_enabled",
                    "cancelled_order" => "email_cancelled_order_enabled",
                    "failed_order" => "email_failed_order_enabled",
                    "customer_on_hold_order" => "email_customer_on_hold_enabled",
                    "customer_processing_order" => "email_customer_processing_enabled",
                    "customer_completed_order" => "email_customer_completed_enabled",
                    "customer_refunded_order" => "email_customer_refunded_enabled",
                    "customer_invoice" => "email_customer_invoice_enabled",
                    "customer_note" => "email_customer_note_enabled",
                    "customer_reset_password" => "email_customer_reset_password_enabled",
                    "customer_new_account" => "email_customer_new_account_enabled",
                    _ => "",
                };
                let _ = write!(
                    out,
                    "<tr>\
                       <td style=\"text-align:center\"><label class=\"wc-switch\"><input type=\"checkbox\" name=\"{field_name}\" value=\"1\"{}><span class=\"wc-slider\"></span></label></td>\
                       <td><strong>{}</strong><div style=\"font-size:12px;color:#646970;margin-top:2px\">{}</div></td>\
                       <td><code>text/html</code></td>\
                       <td style=\"color:#3c434a\">{}</td>\
                       <td style=\"text-align:right\"><a class=\"button button-small\" href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=emails&amp;preview={}\">Preview</a></td>\
                     </tr>",
                    chk(tpl.enabled),
                    esc(tpl.title),
                    esc(tpl.description),
                    esc(&tpl.recipient_display),
                    esc(tpl.id),
                );
            }
            let _ = write!(
                out,
                "</tbody></table>\
                 <h2>Email sender options</h2>\
                 <table class=\"form-table\">\
                   <tr><th scope=\"row\">\"From\" name</th><td><input type=\"text\" name=\"email_from_name\" class=\"regular-text\" value=\"{}\"></td></tr>\
                   <tr><th scope=\"row\">\"From\" address</th><td><input type=\"email\" name=\"email_from_address\" class=\"regular-text\" value=\"{}\" placeholder=\"{}\"></td></tr>\
                   <tr><th scope=\"row\">New order admin recipient(s)</th><td>\
                     <input type=\"text\" name=\"email_new_order_recipient\" class=\"regular-text\" value=\"{}\" placeholder=\"{}\">\
                     <p class=\"description\">Enter recipients (comma separated) for admin order notifications. Defaults to the site admin email.</p>\
                   </td></tr>\
                 </table>\
                 <h2>Email template</h2>\
                 <table class=\"form-table\">\
                   <tr><th scope=\"row\">Header image URL</th><td>\
                     <input type=\"url\" name=\"email_header_image\" class=\"regular-text\" value=\"{}\" placeholder=\"https://…/logo.png\">\
                     <p class=\"description\">URL to a logo image displayed in the header of transactional emails.</p>\
                   </td></tr>\
                   <tr><th scope=\"row\">Footer text</th><td>\
                     <input type=\"text\" name=\"email_footer_text\" class=\"large-text\" value=\"{}\">\
                     <p class=\"description\">Text to appear in the footer of all emails. Placeholder: <code>{{site_title}}</code>.</p>\
                   </td></tr>\
                   <tr><th scope=\"row\">Base color</th><td>\
                     <input type=\"color\" name=\"email_base_color\" value=\"{}\" oninput=\"document.getElementById('wc-email-color-hex').textContent=this.value\">\
                     <code id=\"wc-email-color-hex\" style=\"margin-left:8px\">{}</code>\
                     <p class=\"description\">The base color for WPRS Commerce email header accents. Default <code>#7f54b3</code>.</p>\
                   </td></tr>\
                 </table>\
                 <p class=\"submit\"><button type=\"submit\" class=\"button button-primary\">Save changes</button></p>\
               </form>\
               <form method=\"post\" style=\"margin-top:8px\">\
                 <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"tab\" value=\"emails\">\
                 <input type=\"hidden\" name=\"action\" value=\"send_test_email\">\
                 <button type=\"submit\" class=\"button\">Send test HTML order email</button>\
               </form>",
                esc(&settings.email_from_name),
                esc(&settings.email_from_address),
                esc(&cx.host_admin_email()),
                esc(&settings.email_new_order_recipient),
                esc(&cx.host_admin_email()),
                esc(&settings.email_header_image),
                esc(&settings.email_footer_text),
                esc(base_color),
                esc(base_color),
                esc(&nonce),
            );
        }
        "advanced" => {
            // Sub-navigation links: REST API | Webhooks | Multi-Currency | Legacy Migration | System Tools
            out.push_str("<ul class=\"subsubsub wc-subtabs\">");
            let sub_items = [
                ("rest_api", "REST API"),
                ("webhooks", "Webhooks"),
                ("currencies", "Multi-Currency"),
                ("migration", "Legacy Migration"),
                ("tools", "System Tools"),
            ];
            for (idx, (sec_key, sec_label)) in sub_items.iter().enumerate() {
                let cls = if section == *sec_key {
                    " class=\"current\""
                } else {
                    ""
                };
                if idx > 0 {
                    out.push_str("<li style=\"color:#c3c4c7\">|</li>");
                }
                let _ = write!(
                    out,
                    "<li><a href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=advanced&amp;section={sec_key}\"{cls}>{sec_label}</a></li>"
                );
            }
            out.push_str("</ul><br class=\"clear\">");

            if let Some(created) = newly_created_key {
                let _ = write!(
                    out,
                    "<div class=\"notice notice-warning\"><p><strong>New REST API Credentials (copy now — shown once):</strong><br>\
                     Consumer Key: <code>{}</code><br>Consumer Secret: <code>{}</code></p></div>",
                    esc(&created.consumer_key),
                    esc(&created.consumer_secret)
                );
            }

            let show_api = section == "rest_api" || legacy_mode == Some("api");
            let show_webhooks = section == "webhooks" || legacy_mode == Some("api");
            let show_currencies = section == "currencies";
            let show_migration = section == "migration" || legacy_mode == Some("tools");
            let show_tools = section == "tools" || legacy_mode == Some("tools");

            if show_api {
                let keys = list_api_keys(cx).unwrap_or_default();
                out.push_str(
                    "<div class=\"wc-card\">\
                       <div class=\"wc-card-header\"><h2>REST API keys (<code>/wp-json/wc/v3/*</code>)</h2></div>\
                       <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                         <thead><tr><th>Description</th><th>Permissions</th><th>Consumer key</th><th>Last access</th><th style=\"width:90px\"></th></tr></thead><tbody>",
                );
                for k in &keys {
                    let _ = write!(
                        out,
                        "<tr><td><strong>{}</strong></td><td><code>{}</code></td><td><code>…{}</code></td><td>{}</td><td style=\"text-align:right\">\
                         <form method=\"post\" style=\"display:inline\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"advanced\"><input type=\"hidden\" name=\"section\" value=\"rest_api\">\
                         <input type=\"hidden\" name=\"action\" value=\"revoke_api_key\"><input type=\"hidden\" name=\"key_id\" value=\"{}\">\
                         <button type=\"submit\" class=\"button button-small\" style=\"color:#b32d2e\">Revoke</button></form></td></tr>",
                        esc(&k.description),
                        esc(&k.permissions),
                        esc(&k.truncated_key),
                        if k.last_access.is_empty() {
                            "Never".into()
                        } else {
                            esc(&k.last_access)
                        },
                        esc(&nonce),
                        k.id,
                    );
                }
                if keys.is_empty() {
                    out.push_str("<tr><td colspan=\"5\">No REST API keys created yet.</td></tr>");
                }
                let _ = write!(
                    out,
                    "</tbody></table>\
                     <div class=\"wc-card-body\" style=\"background:#f9f9fb;border-top:1px solid #eee\">\
                       <form method=\"post\" style=\"display:flex;gap:8px;flex-wrap:wrap;align-items:center\">\
                         <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"advanced\"><input type=\"hidden\" name=\"section\" value=\"rest_api\">\
                         <input type=\"hidden\" name=\"action\" value=\"create_api_key\">\
                         <input type=\"text\" name=\"description\" placeholder=\"Key description\" required>\
                         <select name=\"permissions\"><option value=\"read_write\">Read/Write</option><option value=\"read\">Read</option><option value=\"write\">Write</option></select>\
                         <button type=\"submit\" class=\"button button-primary\">Generate API key</button>\
                       </form>\
                     </div></div>",
                    esc(&nonce),
                );
            }

            if show_webhooks {
                let hooks = list_webhooks(cx).unwrap_or_default();
                out.push_str(
                    "<div class=\"wc-card\">\
                       <div class=\"wc-card-header\"><h2>Outbound webhooks</h2></div>\
                       <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                         <thead><tr><th>Name</th><th>Topic</th><th>Delivery URL</th><th style=\"width:80px;text-align:center\">Failures</th><th style=\"width:80px\"></th></tr></thead><tbody>",
                );
                for h in &hooks {
                    let _ = write!(
                        out,
                        "<tr><td><strong>{}</strong></td><td><code>{}</code></td><td><code>{}</code></td><td style=\"text-align:center\">{}</td><td style=\"text-align:right\">\
                         <form method=\"post\" style=\"display:inline\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"advanced\"><input type=\"hidden\" name=\"section\" value=\"webhooks\">\
                         <input type=\"hidden\" name=\"action\" value=\"delete_webhook\"><input type=\"hidden\" name=\"webhook_id\" value=\"{}\">\
                         <button type=\"submit\" class=\"button button-small\" style=\"color:#b32d2e\">Delete</button></form></td></tr>",
                        esc(&h.name),
                        esc(&h.topic),
                        esc(&h.delivery_url),
                        h.failure_count,
                        esc(&nonce),
                        h.id,
                    );
                }
                if hooks.is_empty() {
                    out.push_str(
                        "<tr><td colspan=\"5\">No outbound webhooks configured yet.</td></tr>",
                    );
                }
                let _ = write!(
                    out,
                    "</tbody></table>\
                     <div class=\"wc-card-body\" style=\"background:#f9f9fb;border-top:1px solid #eee\">\
                       <form method=\"post\" style=\"display:flex;gap:8px;flex-wrap:wrap;align-items:center\">\
                         <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"advanced\"><input type=\"hidden\" name=\"section\" value=\"webhooks\">\
                         <input type=\"hidden\" name=\"action\" value=\"create_webhook\">\
                         <input type=\"text\" name=\"name\" placeholder=\"Webhook name\" required>\
                         <select name=\"topic\"><option value=\"order.created\">order.created</option><option value=\"order.updated\">order.updated</option><option value=\"product.created\">product.created</option><option value=\"product.updated\">product.updated</option></select>\
                         <input type=\"url\" name=\"delivery_url\" placeholder=\"https://example.com/hook\" class=\"regular-text\" required>\
                         <input type=\"text\" name=\"secret\" placeholder=\"Signing secret (opt)\" style=\"width:150px\">\
                         <button type=\"submit\" class=\"button button-primary\">Add webhook</button>\
                       </form>\
                     </div></div>",
                    esc(&nonce),
                );
            }

            if show_currencies {
                let cur_list = crate::currencies::list_currencies(cx).unwrap_or_default();
                out.push_str(
                    "<div class=\"wc-card\">\
                       <div class=\"wc-card-header\"><h2>Multi-currency exchange rates</h2></div>\
                       <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                         <thead><tr><th>Code</th><th>Currency name</th><th>Symbol</th><th>Rate vs Base</th></tr></thead><tbody>",
                );
                for c in &cur_list {
                    let _ = write!(
                        out,
                        "<tr><td><code>{}</code></td><td><strong>{}</strong></td><td>{}</td><td>{:.4}</td></tr>",
                        esc(&c.code),
                        esc(&c.name),
                        esc(&c.symbol),
                        c.rate_x10000 as f64 / 10_000.0,
                    );
                }
                let _ = write!(
                    out,
                    "</tbody></table>\
                     <div class=\"wc-card-body\" style=\"background:#f9f9fb;border-top:1px solid #eee\">\
                       <form method=\"post\" style=\"display:flex;gap:8px;flex-wrap:wrap;align-items:center\">\
                         <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                         <input type=\"hidden\" name=\"tab\" value=\"advanced\">\
                         <input type=\"hidden\" name=\"section\" value=\"currencies\">\
                         <input type=\"hidden\" name=\"action\" value=\"upsert_currency\">\
                         <input type=\"text\" name=\"code\" placeholder=\"Code (EUR)\" style=\"width:95px\" required>\
                         <input type=\"text\" name=\"name\" placeholder=\"Euro\" required>\
                         <input type=\"text\" name=\"symbol\" placeholder=\"€\" style=\"width:64px\" required>\
                         <input type=\"text\" name=\"rate\" placeholder=\"0.92\" style=\"width:95px\" required>\
                         <button type=\"submit\" class=\"button button-primary\">Save currency rate</button>\
                       </form>\
                     </div></div>",
                    esc(&nonce),
                );
            }

            if show_migration {
                let _ = write!(
                    out,
                    "<div class=\"wc-card\">\
                       <div class=\"wc-card-header\"><h2>One-click PHP Commerce database migrator</h2></div>\
                       <div class=\"wc-card-body\">\
                         <p style=\"margin-top:0\">Import legacy PHP Commerce products, variations, categories, tags, coupons, and orders from <code>wp_posts</code>/<code>wp_postmeta</code> into native WPRS Commerce tables. Safe to re-run (idempotent).</p>\
                         <div style=\"display:flex;gap:10px;flex-wrap:wrap\">\
                           <form method=\"post\" style=\"margin:0\">\
                             <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                             <input type=\"hidden\" name=\"tab\" value=\"advanced\">\
                             <input type=\"hidden\" name=\"section\" value=\"migration\">\
                             <input type=\"hidden\" name=\"action\" value=\"migrate_wp_dry\">\
                             <button type=\"submit\" class=\"button\">Preview Migration (Dry Run)</button>\
                           </form>\
                           <form method=\"post\" style=\"margin:0\">\
                             <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                             <input type=\"hidden\" name=\"tab\" value=\"advanced\">\
                             <input type=\"hidden\" name=\"section\" value=\"migration\">\
                             <input type=\"hidden\" name=\"action\" value=\"migrate_wp_run\">\
                             <button type=\"submit\" class=\"button button-primary\">Import from PHP Commerce</button>\
                           </form>\
                         </div>\
                       </div>\
                     </div>",
                    esc(&nonce),
                    esc(&nonce),
                );
            }

            if show_tools {
                let sitemap_url = format!(
                    "{}/wp-sitemap-products-1.xml",
                    cx.host_site_url().trim_end_matches('/')
                );
                let _ = write!(
                    out,
                    "<div class=\"wc-card\">\
                       <div class=\"wc-card-header\"><h2>Automation &amp; system tools</h2></div>\
                       <div class=\"wc-card-body\">\
                         <p style=\"margin-top:0\">Scheduled maintenance runs automatically on WPRS background cron (unpaid order stock hold expiry, expired cart session pruning, and low-stock alerts).</p>\
                         <div style=\"display:flex;gap:10px;flex-wrap:wrap;margin:14px 0\">\
                           <form method=\"post\" style=\"margin:0\">\
                             <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                             <input type=\"hidden\" name=\"tab\" value=\"advanced\">\
                             <input type=\"hidden\" name=\"section\" value=\"tools\">\
                             <input type=\"hidden\" name=\"action\" value=\"run_cron_now\">\
                             <button type=\"submit\" class=\"button button-primary\">Run Maintenance Cron Now</button>\
                           </form>\
                           <form method=\"post\" style=\"margin:0\">\
                             <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                             <input type=\"hidden\" name=\"tab\" value=\"advanced\">\
                             <input type=\"hidden\" name=\"section\" value=\"tools\">\
                             <input type=\"hidden\" name=\"action\" value=\"send_test_email\">\
                             <button type=\"submit\" class=\"button\">Send Test HTML Order Email</button>\
                           </form>\
                         </div>\
                         <hr style=\"border:0;border-top:1px solid #eee;margin:18px 0\">\
                         <h3 style=\"margin-top:0\">Product XML Sitemap</h3>\
                         <p><a href=\"{}\" target=\"_blank\"><code>{}</code></a></p>\
                         <h3>WP-CLI Commands</h3>\
                         <pre style=\"background:#f6f7f7;padding:12px;border:1px solid #dcdcde;border-radius:3px;overflow-x:auto\">wprs wp wc status\nwprs wp wc product list --format=json\nwprs wp wc analytics --format=table\nwprs wp wc migrate-from-wp --dry-run\nwprs wp wc tool run_cron</pre>\
                       </div>\
                     </div>",
                    esc(&nonce),
                    esc(&nonce),
                    esc(&sitemap_url),
                    esc(&sitemap_url),
                );
            }
        }
        _ => {
            // General tab
            let _ = write!(
                out,
                "<form method=\"post\">\
                   <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                   <input type=\"hidden\" name=\"tab\" value=\"general\">\
                   <input type=\"hidden\" name=\"settings_scope\" value=\"general_tab\">\
                   <input type=\"hidden\" name=\"action\" value=\"save_general\">\
                   <h2>Store Address</h2>\
                   <p class=\"description\">This is where your business is located. Tax rates and shipping rates will use this address.</p>\
                   <table class=\"form-table\">\
                     <tr><th scope=\"row\">Store name</th><td><input type=\"text\" name=\"store_name\" class=\"regular-text\" value=\"{}\"></td></tr>\
                     <tr><th scope=\"row\">Address line 1</th><td><input type=\"text\" name=\"store_address\" class=\"regular-text\" value=\"{}\"></td></tr>\
                     <tr><th scope=\"row\">City</th><td><input type=\"text\" name=\"store_city\" class=\"regular-text\" value=\"{}\"></td></tr>\
                     <tr><th scope=\"row\">Country / State</th><td>\
                       <input type=\"text\" name=\"store_country\" value=\"{}\" style=\"width:70px\" maxlength=\"2\" placeholder=\"US\"> \
                       <input type=\"text\" name=\"store_state\" value=\"{}\" placeholder=\"State\" style=\"width:120px\">\
                     </td></tr>\
                     <tr><th scope=\"row\">Postcode / ZIP</th><td><input type=\"text\" name=\"store_postcode\" value=\"{}\" style=\"width:140px\"></td></tr>\
                   </table>\
                   <h2>General options</h2>\
                   <table class=\"form-table\">\
                     <tr><th scope=\"row\">Order number prefix</th><td><input type=\"text\" name=\"order_number_prefix\" value=\"{}\" style=\"width:140px\"></td></tr>\
                     <tr><th scope=\"row\">Enable taxes</th><td><label><input type=\"checkbox\" name=\"taxes_enabled\" value=\"1\"{}> Enable tax rates and calculations</label></td></tr>\
                     <tr><th scope=\"row\">Enable shipping</th><td><label><input type=\"checkbox\" name=\"shipping_enabled\" value=\"1\"{}> Enable shipping zones and rate calculation</label></td></tr>\
                     <tr><th scope=\"row\">Enable coupons</th><td><label><input type=\"checkbox\" name=\"enable_coupons\" value=\"1\"{}> Enable the use of coupon codes</label></td></tr>\
                     <tr><th scope=\"row\">Multi-currency</th><td><label><input type=\"checkbox\" name=\"multi_currency_enabled\" value=\"1\"{}> Enable storefront multi-currency switcher</label> <a href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=advanced&amp;section=currencies\" style=\"margin-left:8px;font-size:12.5px\">Manage exchange rates &rarr;</a></td></tr>\
                     <tr><th scope=\"row\">Block theme wrapper</th><td><label><input type=\"checkbox\" name=\"theme_wrapper_enabled\" value=\"1\"{}> Wrap storefront pages inside active WordPress block theme header/footer</label></td></tr>\
                   </table>\
                   <h2>Currency options</h2>\
                   <table class=\"form-table\">\
                     <tr><th scope=\"row\">Currency</th><td><select name=\"currency\">",
                esc(&nonce),
                esc(&settings.store_name),
                esc(&settings.store_address),
                esc(&settings.store_city),
                esc(&settings.store_country),
                esc(&settings.store_state),
                esc(&settings.store_postcode),
                esc(&settings.order_number_prefix),
                chk(settings.taxes_enabled),
                chk(settings.shipping_enabled),
                chk(settings.enable_coupons),
                chk(settings.multi_currency_enabled),
                chk(settings.theme_wrapper_enabled),
            );
            for cur in SUPPORTED_CURRENCIES {
                let sel = sel_eq(cur.code, &settings.currency);
                let _ = write!(
                    out,
                    "<option value=\"{}\"{sel}>{} ({}) &mdash; {}</option>",
                    cur.code, cur.code, cur.symbol, cur.name
                );
            }
            let _ = write!(
                out,
                "</select></td></tr>\
                 <tr><th scope=\"row\">Currency position</th><td>\
                   <select name=\"currency_position\">\
                     <option value=\"left\"{}>Left ($99.99)</option>\
                     <option value=\"right\"{}>Right (99.99$)</option>\
                     <option value=\"left_space\"{}>Left with space ($ 99.99)</option>\
                     <option value=\"right_space\"{}>Right with space (99.99 $)</option>\
                   </select>\
                 </td></tr>\
                 <tr><th scope=\"row\">Thousand &amp; Decimal separator</th><td>\
                   Thousand: <input type=\"text\" name=\"thousand_sep\" value=\"{}\" style=\"width:44px\"> &nbsp;\
                   Decimal: <input type=\"text\" name=\"decimal_sep\" value=\"{}\" style=\"width:44px\">\
                 </td></tr>\
                 </table>\
                 <p class=\"submit\"><button type=\"submit\" class=\"button button-primary\">Save changes</button></p>\
                 </form>",
                sel_eq(settings.currency_position.as_str(), "left"),
                sel_eq(settings.currency_position.as_str(), "right"),
                sel_eq(settings.currency_position.as_str(), "left_space"),
                sel_eq(settings.currency_position.as_str(), "right_space"),
                esc(&settings.thousand_sep),
                esc(&settings.decimal_sep),
            );
        }
    }

    out.push_str("</div>");
    AdminPageResponse::Html(out)
}

// --- 8. Commerce Status (System Status | Tools | Logs) ---

fn handle_status<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let mut notice: Option<(bool, String)> = None;
    let tab = match req.param_str("tab").as_deref() {
        Some("tools") => "tools",
        Some("logs") => "logs",
        Some("scheduled-actions") => "scheduled-actions",
        _ => "status",
    };

    if req.is_post() {
        match req.post_str("action").as_deref() {
            Some("reseed_sample") => match seed_sample_catalog(cx) {
                Ok(0) => {
                    notice = Some((
                        false,
                        "Sample products already exist in the catalog (nothing duplicated).".into(),
                    ))
                }
                Ok(n) => {
                    notice = Some((
                        false,
                        format!("Seeded {n} sample products, 3 categories, and coupon WELCOME10."),
                    ))
                }
                Err(e) => notice = Some((true, e)),
            },
            Some("recount_ratings") => {
                let prods = list_products(
                    cx,
                    &ProductFilter {
                        per_page: 500,
                        ..Default::default()
                    },
                )
                .map(|p| p.products)
                .unwrap_or_default();
                let mut count = 0usize;
                for p in &prods {
                    if recalculate_product_rating(cx, p.id).is_ok() {
                        count += 1;
                    }
                }
                notice = Some((
                    false,
                    format!("Recounted product ratings for {count} product(s)."),
                ));
            }
            Some("run_cron_now") => match crate::automation::run_scheduled_tasks(cx) {
                Ok(rep) => {
                    notice = Some((
                        false,
                        format!(
                            "Maintenance cron complete: {} unpaid order(s) cancelled, {} session(s) pruned, {} low-stock alert(s).",
                            rep.cancelled_unpaid_orders, rep.pruned_sessions, rep.low_stock_alerts
                        ),
                    ));
                }
                Err(e) => notice = Some((true, e)),
            },
            Some("verify_tables") => match crate::schema::create_tables(cx) {
                Ok(()) => {
                    notice = Some((false, "All WPRS Commerce database tables verified.".into()))
                }
                Err(e) => notice = Some((true, e)),
            },
            Some("run_due_actions") => match crate::scheduler::run_due_actions(cx, 50) {
                Ok(rep) => {
                    let err_note = if rep.errors.is_empty() {
                        String::new()
                    } else {
                        format!(" First error: {}", rep.errors[0])
                    };
                    notice = Some((
                        rep.failed > 0,
                        format!(
                            "Processed {} due action(s): {} completed, {} rescheduled, {} failed.{err_note}",
                            rep.processed, rep.completed, rep.rescheduled, rep.failed
                        ),
                    ));
                }
                Err(e) => notice = Some((true, e)),
            },
            Some("ensure_default_actions") => {
                match crate::scheduler::ensure_default_recurring_actions(cx) {
                    Ok(()) => {
                        notice = Some((
                            false,
                            "Default recurring WPRS Commerce actions ensured in queue.".into(),
                        ))
                    }
                    Err(e) => notice = Some((true, e)),
                }
            }
            Some("run_action_now") => {
                if let Some(id) = req
                    .post_str("action_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    match crate::scheduler::run_action_by_id(cx, id) {
                        Ok(act) => {
                            notice = Some((
                                act.status == crate::scheduler::STATUS_FAILED,
                                format!(
                                    "Executed action #{} ({}) — status: {}.",
                                    act.id, act.hook, act.status
                                ),
                            ))
                        }
                        Err(e) => notice = Some((true, e)),
                    }
                }
            }
            Some("retry_action") => {
                if let Some(id) = req
                    .post_str("action_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    match crate::scheduler::retry_action(cx, id) {
                        Ok(true) => {
                            notice =
                                Some((false, format!("Action #{id} queued for immediate retry.")))
                        }
                        Ok(false) => notice = Some((true, format!("Action #{id} not found."))),
                        Err(e) => notice = Some((true, e)),
                    }
                }
            }
            Some("cancel_action") => {
                if let Some(id) = req
                    .post_str("action_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    match crate::scheduler::cancel_action(cx, id) {
                        Ok(true) => notice = Some((false, format!("Action #{id} canceled."))),
                        Ok(false) => {
                            notice = Some((
                                true,
                                format!("Action #{id} is already complete or canceled."),
                            ))
                        }
                        Err(e) => notice = Some((true, e)),
                    }
                }
            }
            Some("delete_action") => {
                if let Some(id) = req
                    .post_str("action_id")
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    match crate::scheduler::delete_action(cx, id) {
                        Ok(true) => notice = Some((false, format!("Action #{id} deleted."))),
                        Ok(false) => notice = Some((true, format!("Action #{id} not found."))),
                        Err(e) => notice = Some((true, e)),
                    }
                }
            }
            _ => {}
        }
    }

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let header = wc_admin_header(cx, &settings, SLUG_STATUS, &[("Status", None)]);
    let mut out = format!(
        "{header}<div class=\"wrap wc-wrap\">{}",
        notice_html(notice)
    );

    out.push_str("<nav class=\"nav-tab-wrapper woo-nav-tab-wrapper\">");
    for (t, label) in [
        ("status", "System status"),
        ("tools", "Tools"),
        ("logs", "Logs"),
        ("scheduled-actions", "Scheduled Actions"),
    ] {
        let cls = if tab == t {
            "nav-tab nav-tab-active"
        } else {
            "nav-tab"
        };
        let _ = write!(
            out,
            "<a class=\"{cls}\" href=\"admin.php?page={SLUG_STATUS}&amp;tab={t}\">{label}</a>"
        );
    }
    out.push_str("</nav>");

    let prefix = cx.host_table_prefix();
    match tab {
        "tools" => {
            let _ = write!(
                out,
                "<div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>WPRS Commerce tools</h2></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <tbody>\
                       <tr>\
                         <td><strong>Reseed sample catalog</strong><p class=\"description\">Populate demo products, categories, and coupon <code>WELCOME10</code> if the catalog is empty.</p></td>\
                         <td style=\"width:220px;text-align:right\">\
                           <form method=\"post\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"tools\"><input type=\"hidden\" name=\"action\" value=\"reseed_sample\">\
                           <button type=\"submit\" class=\"button\">Reseed sample catalog</button></form>\
                         </td>\
                       </tr>\
                       <tr>\
                         <td><strong>Recount product ratings</strong><p class=\"description\">Recalculates average star ratings and review counts for every product from approved reviews.</p></td>\
                         <td style=\"text-align:right\">\
                           <form method=\"post\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"tools\"><input type=\"hidden\" name=\"action\" value=\"recount_ratings\">\
                           <button type=\"submit\" class=\"button\">Recount ratings</button></form>\
                         </td>\
                       </tr>\
                       <tr>\
                         <td><strong>Run maintenance cron</strong><p class=\"description\">Cancels expired unpaid orders, prunes stale cart sessions, and runs low-stock alerts.</p></td>\
                         <td style=\"text-align:right\">\
                           <form method=\"post\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"tools\"><input type=\"hidden\" name=\"action\" value=\"run_cron_now\">\
                           <button type=\"submit\" class=\"button\">Run cron now</button></form>\
                         </td>\
                       </tr>\
                       <tr>\
                         <td><strong>Verify base database tables</strong><p class=\"description\">Ensure all HPOS-compatible <code>{}wc_*</code> tables exist and match the current schema.</p></td>\
                         <td style=\"text-align:right\">\
                           <form method=\"post\"><input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\"><input type=\"hidden\" name=\"tab\" value=\"tools\"><input type=\"hidden\" name=\"action\" value=\"verify_tables\">\
                           <button type=\"submit\" class=\"button\">Verify database</button></form>\
                         </td>\
                       </tr>\
                     </tbody>\
                   </table>\
                 </div>",
                esc(&nonce),
                esc(&nonce),
                esc(&nonce),
                esc(&prefix),
                esc(&nonce),
            );
        }
        "logs" => {
            let note_rows = cx
                .host_db_query(&format!(
                    "SELECT id, order_id, author, note, created_at FROM {prefix}wc_order_notes ORDER BY id DESC LIMIT 40"
                ))
                .unwrap_or_default();
            let hooks = list_webhooks(cx).unwrap_or_default();
            out.push_str(
                "<div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Recent commerce activity logs</h2></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th style=\"width:170px\">Timestamp</th><th style=\"width:100px\">Order</th><th style=\"width:130px\">Source</th><th>Message</th></tr></thead><tbody>",
            );
            for r in &note_rows {
                let oid = row_i64(r, "order_id").unwrap_or(0);
                let _ = write!(
                    out,
                    "<tr>\
                       <td><code>{}</code></td>\
                       <td><a href=\"admin.php?page={SLUG_ORDERS}&amp;action=edit&amp;id={oid}\">#{oid}</a></td>\
                       <td>{}</td>\
                       <td>{}</td>\
                     </tr>",
                    esc(&row_str(r, "created_at")),
                    esc(&row_str(r, "author")),
                    esc(&row_str(r, "note")),
                );
            }
            if note_rows.is_empty() {
                out.push_str(
                    "<tr><td colspan=\"4\">No order or system log entries recorded yet.</td></tr>",
                );
            }
            out.push_str(
                "</tbody></table></div>\
                 <div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Webhook delivery status</h2></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th>Name</th><th>Topic</th><th>Delivery URL</th><th style=\"width:100px;text-align:center\">Failures</th></tr></thead><tbody>",
            );
            for h in &hooks {
                let _ = write!(
                    out,
                    "<tr><td><strong>{}</strong></td><td><code>{}</code></td><td><code>{}</code></td><td style=\"text-align:center\">{}</td></tr>",
                    esc(&h.name),
                    esc(&h.topic),
                    esc(&h.delivery_url),
                    h.failure_count,
                );
            }
            if hooks.is_empty() {
                out.push_str("<tr><td colspan=\"4\">No webhooks registered.</td></tr>");
            }
            out.push_str("</tbody></table></div>");
        }
        "scheduled-actions" => {
            let status_filter = req.get_str("status").filter(|s| !s.trim().is_empty());
            let group_filter = req.get_str("group").filter(|s| !s.trim().is_empty());
            let search_filter = req.get_str("s").unwrap_or_default();

            let counts = crate::scheduler::count_actions_by_status(cx).unwrap_or_default();
            let actions = crate::scheduler::list_actions(
                cx,
                status_filter.as_deref(),
                group_filter.as_deref(),
                (!search_filter.trim().is_empty()).then_some(search_filter.as_str()),
                100,
                0,
            )
            .unwrap_or_default();

            let group_rows = cx
                .host_db_query(&format!(
                    "SELECT DISTINCT group_name FROM {prefix}wc_scheduled_actions ORDER BY group_name ASC"
                ))
                .unwrap_or_default();
            let mut group_opts = String::from("<option value=\"\">All groups</option>");
            for gr in &group_rows {
                let g = row_str(gr, "group_name");
                if g.is_empty() {
                    continue;
                }
                let sel = sel_eq(group_filter.as_deref().unwrap_or(""), &g);
                let _ = write!(
                    group_opts,
                    "<option value=\"{}\"{sel}>{}</option>",
                    esc(&g),
                    esc(&g)
                );
            }

            let status_tabs: [(&str, &str, i64); 6] = [
                ("", "All", counts.total),
                ("pending", "Pending", counts.pending),
                ("in-progress", "In-Progress", counts.in_progress),
                ("complete", "Complete", counts.complete),
                ("failed", "Failed", counts.failed),
                ("canceled", "Canceled", counts.canceled),
            ];
            out.push_str(
                "<div class=\"wc-table-toolbar\"><ul class=\"subsubsub\" style=\"margin:0\">",
            );
            for (idx, &(st_key, st_label, cnt)) in status_tabs.iter().enumerate() {
                if idx > 0 {
                    out.push_str(" | ");
                }
                let is_cur = if st_key.is_empty() {
                    status_filter.is_none()
                } else {
                    status_filter.as_deref() == Some(st_key)
                };
                let cls = if is_cur { " class=\"current\"" } else { "" };
                if st_key.is_empty() {
                    let _ = write!(
                        out,
                        "<li><a href=\"admin.php?page={SLUG_STATUS}&amp;tab=scheduled-actions\"{cls}>{st_label} <span class=\"count\">({cnt})</span></a></li>"
                    );
                } else {
                    let _ = write!(
                        out,
                        "<li><a href=\"admin.php?page={SLUG_STATUS}&amp;tab=scheduled-actions&amp;status={st_key}\"{cls}>{st_label} <span class=\"count\">({cnt})</span></a></li>"
                    );
                }
            }
            let items_label = render_items_count(actions.len());
            let hidden_status = status_filter
                .as_deref()
                .map(|s| {
                    format!(
                        "<input type=\"hidden\" name=\"status\" value=\"{}\">",
                        esc(s)
                    )
                })
                .unwrap_or_default();
            let _ = write!(
                out,
                "</ul>\
                 <span class=\"wc-displaying-num\">{items_label}</span>\
                 </div>\
                 <div class=\"tablenav top wc-tablenav\">\
                   <div class=\"wc-tablenav-left\">\
                     <form method=\"get\" style=\"display:inline-flex;gap:6px;align-items:center;flex-wrap:wrap;margin:0\">\
                       <input type=\"hidden\" name=\"page\" value=\"{SLUG_STATUS}\">\
                       <input type=\"hidden\" name=\"tab\" value=\"scheduled-actions\">\
                       {hidden_status}\
                       <select name=\"group\">{group_opts}</select>\
                       <input type=\"search\" name=\"s\" value=\"{}\" placeholder=\"Search hook, args, or error…\" style=\"min-width:210px\">\
                       <button type=\"submit\" class=\"button\">Filter</button>\
                     </form>\
                   </div>\
                   <div style=\"display:flex;gap:8px;align-items:center;flex-wrap:wrap\">\
                     <form method=\"post\" style=\"margin:0\">\
                       <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                       <input type=\"hidden\" name=\"tab\" value=\"scheduled-actions\">\
                       <input type=\"hidden\" name=\"action\" value=\"ensure_default_actions\">\
                       <button type=\"submit\" class=\"button\">Ensure default recurring actions</button>\
                     </form>\
                     <form method=\"post\" style=\"margin:0\">\
                       <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                       <input type=\"hidden\" name=\"tab\" value=\"scheduled-actions\">\
                       <input type=\"hidden\" name=\"action\" value=\"run_due_actions\">\
                       <button type=\"submit\" class=\"button button-primary\">Run due actions now</button>\
                     </form>\
                   </div>\
                 </div>\
                 <table class=\"wp-list-table widefat fixed striped\">\
                   <thead><tr>\
                     <th style=\"width:20%\">Hook</th>\
                     <th style=\"width:11%\">Status</th>\
                     <th style=\"width:14%\">Arguments</th>\
                     <th style=\"width:10%\">Group</th>\
                     <th style=\"width:10%\">Recurrence</th>\
                     <th style=\"width:13%\">Scheduled Date</th>\
                     <th style=\"width:7%;text-align:center\">Attempts</th>\
                     <th style=\"width:15%;text-align:right\">Actions</th>\
                   </tr></thead><tbody>",
                esc(&search_filter),
                esc(&nonce),
                esc(&nonce),
            );
            for a in &actions {
                let err_html = if a.last_error.trim().is_empty() {
                    String::new()
                } else {
                    format!(
                        "<div style=\"font-size:11.5px;color:#b32d2e;margin-top:3px;word-break:break-word\">{}</div>",
                        esc(&a.last_error)
                    )
                };
                let args_trimmed = a.args_json.trim();
                let args_html = if args_trimmed.is_empty() || args_trimmed == "{}" {
                    "<span style=\"color:#8c8f94\">&ndash;</span>".to_owned()
                } else {
                    let preview = if args_trimmed.len() > 80 {
                        let mut end = 80;
                        while !args_trimmed.is_char_boundary(end) {
                            end -= 1;
                        }
                        format!("{}…", &args_trimmed[..end])
                    } else {
                        args_trimmed.to_owned()
                    };
                    format!(
                        "<code style=\"word-break:break-word\" title=\"{}\">{}</code>",
                        esc(args_trimmed),
                        esc(&preview)
                    )
                };
                let _ = write!(
                    out,
                    "<tr>\
                       <td style=\"word-break:break-word\"><strong>{}</strong> <span style=\"font-size:11.5px;color:#646970\">#{}</span>{err_html}</td>\
                       <td>{}</td>\
                       <td>{args_html}</td>\
                       <td><code>{}</code></td>\
                       <td style=\"font-size:12.5px;color:#50575e\">{}</td>\
                       <td style=\"font-size:12px;color:#50575e\">{}</td>\
                       <td style=\"text-align:center\">{} / {}</td>\
                       <td style=\"text-align:right;line-height:1.6\">\
                         <form method=\"post\" style=\"display:inline;font-size:12px\">\
                           <input type=\"hidden\" name=\"wprs_commerce_nonce\" value=\"{}\">\
                           <input type=\"hidden\" name=\"tab\" value=\"scheduled-actions\">\
                           <input type=\"hidden\" name=\"action_id\" value=\"{}\">\
                           <button type=\"submit\" name=\"action\" value=\"run_action_now\" class=\"button-link\" style=\"cursor:pointer\">Run</button> | \
                           <button type=\"submit\" name=\"action\" value=\"retry_action\" class=\"button-link\" style=\"cursor:pointer\">Retry</button> | \
                           <button type=\"submit\" name=\"action\" value=\"cancel_action\" class=\"button-link\" style=\"cursor:pointer\">Cancel</button> | \
                           <button type=\"submit\" name=\"action\" value=\"delete_action\" class=\"button-link\" style=\"color:#b32d2e;cursor:pointer\">Delete</button>\
                         </form>\
                       </td>\
                     </tr>",
                    esc(&a.hook),
                    a.id,
                    render_action_status_pill(&a.status),
                    esc(&a.group_name),
                    esc(&format_recurrence(a.recurrence_seconds)),
                    esc(&format_unix_ts(a.scheduled_at)),
                    a.attempts,
                    a.max_attempts,
                    esc(&nonce),
                    a.id,
                );
            }
            if actions.is_empty() {
                out.push_str(
                    "<tr><td colspan=\"8\">No scheduled actions match this filter. Click <strong>Ensure default recurring actions</strong> to queue core WPRS Commerce maintenance jobs.</td></tr>",
                );
            }
            out.push_str("</tbody></table>");
        }
        _ => {
            let site_url = cx.host_site_url();
            let driver = cx.host_db_driver();
            let active_gws: Vec<String> =
                crate::payments::enabled_gateways_with_custom(cx, &settings)
                    .into_iter()
                    .map(|g| g.title)
                    .collect();
            let gw_summary = if active_gws.is_empty() {
                "None".to_owned()
            } else {
                active_gws.join(", ")
            };

            let _ = write!(
                out,
                "<div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>WPRS Commerce environment</h2></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <tbody>\
                       <tr><td style=\"width:28%\">Store URL</td><td><code>{}</code></td></tr>\
                       <tr><td>WPRS Commerce version</td><td><strong>{}</strong> (native Rust)</td></tr>\
                       <tr><td>Database engine</td><td><code>{}</code> (prefix: <code>{}</code>)</td></tr>\
                       <tr><td>Currency</td><td><strong>{}</strong> ({})</td></tr>\
                       <tr><td>Active payment gateways</td><td>{}</td></tr>\
                       <tr><td>Taxes / Shipping / Coupons</td><td>Taxes: {} &middot; Shipping: {} &middot; Coupons: {}</td></tr>\
                       <tr><td>Multi-currency / Theme wrapper</td><td>Multi-currency: {} &middot; Block theme wrapper: {}</td></tr>\
                     </tbody>\
                   </table>\
                 </div>",
                esc(&site_url),
                crate::WprsCommercePlugin::VERSION,
                esc(driver),
                esc(&prefix),
                esc(&settings.currency),
                esc(settings.currency_position.as_str()),
                esc(&gw_summary),
                if settings.taxes_enabled {
                    "Enabled"
                } else {
                    "Disabled"
                },
                if settings.shipping_enabled {
                    "Enabled"
                } else {
                    "Disabled"
                },
                if settings.enable_coupons {
                    "Enabled"
                } else {
                    "Disabled"
                },
                if settings.multi_currency_enabled {
                    "Enabled"
                } else {
                    "Disabled"
                },
                if settings.theme_wrapper_enabled {
                    "Enabled"
                } else {
                    "Disabled"
                },
            );

            // Database tables checkmarks
            out.push_str(
                "<div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Database tables</h2></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th>Table</th><th style=\"width:130px\">Status</th><th style=\"width:120px;text-align:right\">Rows</th></tr></thead><tbody>",
            );
            let tables = [
                "wc_products",
                "wc_product_variations",
                "wc_product_categories",
                "wc_product_tags",
                "wc_attributes",
                "wc_attribute_terms",
                "wc_product_reviews",
                "wc_orders",
                "wc_order_items",
                "wc_order_notes",
                "wc_order_refunds",
                "wc_coupons",
                "wc_tax_rates",
                "wc_shipping_zones",
                "wc_shipping_methods",
                "wc_shipping_classes",
                "wc_download_permissions",
                "wc_api_keys",
                "wc_webhooks",
                "wc_currencies",
                "wc_scheduled_actions",
            ];
            for tbl in tables {
                let full_tbl = format!("{prefix}{tbl}");
                let res = cx.host_db_query(&format!("SELECT COUNT(*) AS cnt FROM {full_tbl}"));
                match res {
                    Ok(rows) => {
                        let cnt = rows.first().and_then(|r| row_i64(r, "cnt")).unwrap_or(0);
                        let _ = write!(
                            out,
                            "<tr><td><code>{}</code></td><td><span class=\"wc-status-ok\">&#10003; Exists</span></td><td style=\"text-align:right\">{cnt}</td></tr>",
                            esc(&full_tbl)
                        );
                    }
                    Err(_) => {
                        let _ = write!(
                            out,
                            "<tr><td><code>{}</code></td><td><span class=\"wc-stock-out\">&#10007; Missing</span></td><td style=\"text-align:right\">&ndash;</td></tr>",
                            esc(&full_tbl)
                        );
                    }
                }
            }
            out.push_str("</tbody></table></div>");

            // Storefront & REST API Endpoints Table (moved cleanly from Home to Status)
            out.push_str(
                "<div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Storefront &amp; REST API endpoints</h2></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th style=\"width:30%\">Endpoint</th><th>Path</th><th style=\"width:120px;text-align:right\">Action</th></tr></thead>\
                     <tbody>\
                       <tr><td><strong>Shop catalog</strong></td><td><code>/shop/</code></td><td style=\"text-align:right\"><a href=\"/shop/\" target=\"_blank\" rel=\"noopener\">Open &#8599;</a></td></tr>\
                       <tr><td><strong>Shopping cart</strong></td><td><code>/cart/</code></td><td style=\"text-align:right\"><a href=\"/cart/\" target=\"_blank\" rel=\"noopener\">Open &#8599;</a></td></tr>\
                       <tr><td><strong>Checkout</strong></td><td><code>/checkout/</code></td><td style=\"text-align:right\"><a href=\"/checkout/\" target=\"_blank\" rel=\"noopener\">Open &#8599;</a></td></tr>\
                       <tr><td><strong>Customer account</strong></td><td><code>/my-account/</code></td><td style=\"text-align:right\"><a href=\"/my-account/\" target=\"_blank\" rel=\"noopener\">Open &#8599;</a></td></tr>\
                       <tr><td><strong>Product XML sitemap</strong></td><td><code>/wp-sitemap-products-1.xml</code></td><td style=\"text-align:right\"><a href=\"/wp-sitemap-products-1.xml\" target=\"_blank\" rel=\"noopener\">Open &#8599;</a></td></tr>\
                       <tr><td><strong>Admin REST API (v3)</strong></td><td><code>/wp-json/wc/v3/</code></td><td style=\"text-align:right\"><a href=\"admin.php?page=wprs-commerce-settings&amp;tab=advanced&amp;section=rest_api\">API keys</a></td></tr>\
                       <tr><td><strong>Headless Store API</strong></td><td><code>/wp-json/wc/store/v1/</code></td><td style=\"text-align:right\"><span class=\"wc-status-ok\">Active</span></td></tr>\
                     </tbody>\
                   </table>\
                 </div>",
            );
        }
    }

    out.push_str("</div>");
    AdminPageResponse::Html(out)
}

// --- 10. Modern WooCommerce 8-Report Analytics Suite & CSV Exports ---

fn handle_analytics<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    handle_analytics_report(cx, req, SLUG_ANALYTICS)
}

fn handle_analytics_products<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> AdminPageResponse {
    handle_analytics_report(cx, req, SLUG_ANALYTICS_PRODUCTS)
}

fn handle_analytics_revenue<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> AdminPageResponse {
    handle_analytics_report(cx, req, SLUG_ANALYTICS_REVENUE)
}

fn handle_analytics_orders<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    handle_analytics_report(cx, req, SLUG_ANALYTICS_ORDERS)
}

fn handle_analytics_categories<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> AdminPageResponse {
    handle_analytics_report(cx, req, SLUG_ANALYTICS_CATEGORIES)
}

fn handle_analytics_coupons<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> AdminPageResponse {
    handle_analytics_report(cx, req, SLUG_ANALYTICS_COUPONS)
}

fn handle_analytics_taxes<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    handle_analytics_report(cx, req, SLUG_ANALYTICS_TAXES)
}

fn handle_analytics_stock<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    handle_analytics_report(cx, req, SLUG_ANALYTICS_STOCK)
}

fn render_analytics_date_bar(
    page_slug: &str,
    active_preset: &str,
    dmin: Option<&str>,
    dmax: Option<&str>,
    q_export: &str,
    exports: &[(&str, &str)],
) -> String {
    let mut bar = String::from(
        "<div class=\"wc-filter-bar\"><div style=\"display:flex;align-items:center;gap:12px;flex-wrap:wrap\"><div class=\"wc-range-pills\">",
    );
    for (key, label) in [
        ("7d", "7d"),
        ("30d", "30d"),
        ("90d", "90d"),
        ("365d", "365d"),
        ("all", "All"),
    ] {
        let cls = if active_preset == key {
            " class=\"is-active\""
        } else {
            ""
        };
        let _ = write!(
            bar,
            "<a href=\"admin.php?page={page_slug}&amp;range={key}\"{cls}>{label}</a>"
        );
    }
    let _ = write!(
        bar,
        "</div>\
         <form method=\"get\" style=\"display:flex;gap:6px;align-items:center;flex-wrap:wrap;margin:0\">\
           <input type=\"hidden\" name=\"page\" value=\"{page_slug}\">\
           <input type=\"date\" name=\"date_min\" value=\"{}\" aria-label=\"Start date\">\
           <span style=\"color:#646970\">&ndash;</span>\
           <input type=\"date\" name=\"date_max\" value=\"{}\" aria-label=\"End date\">\
           <button type=\"submit\" class=\"button\">Apply</button>\
         </form></div><div style=\"display:flex;gap:6px;flex-wrap:wrap\">",
        esc(dmin.unwrap_or("")),
        esc(dmax.unwrap_or("")),
    );
    for (kind, label) in exports {
        let _ = write!(
            bar,
            "<a class=\"button\" href=\"admin.php?page={page_slug}&amp;export={kind}{q_export}\">&#8681; {label}</a>"
        );
    }
    bar.push_str("</div></div>");
    bar
}

fn handle_analytics_report<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    report_slug: &str,
) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let raw_range = req.get_str("range");
    let raw_dmin = req.get_str("date_min").filter(|s| !s.trim().is_empty());
    let raw_dmax = req.get_str("date_max").filter(|s| !s.trim().is_empty());
    let (active_preset, dmin, dmax) = crate::analytics::resolve_date_range(
        raw_range.as_deref(),
        raw_dmin.as_deref(),
        raw_dmax.as_deref(),
    );

    if let Some(export_kind) = req.get_str("export") {
        let (filename, res) = match export_kind.as_str() {
            "orders" => (
                "wprs-commerce-orders-report.csv",
                crate::analytics::export_orders_report_csv(cx, dmin.as_deref(), dmax.as_deref()),
            ),
            "daily" => (
                "wprs-commerce-daily-revenue.csv",
                crate::analytics::export_daily_revenue_csv(cx, dmin.as_deref(), dmax.as_deref()),
            ),
            "products" => (
                "wprs-commerce-products-analytics.csv",
                crate::analytics::export_products_analytics_csv(
                    cx,
                    dmin.as_deref(),
                    dmax.as_deref(),
                ),
            ),
            _ => ("report.csv", Err("Unknown export type".into())),
        };
        return match res {
            Ok(bytes) => AdminPageResponse::Download {
                content_type: "text/csv; charset=UTF-8".into(),
                filename: filename.into(),
                body: bytes,
            },
            Err(e) => AdminPageResponse::Error {
                status: 500,
                message: e,
            },
        };
    }

    let settings = load_settings(cx);
    let report_title = match report_slug {
        SLUG_ANALYTICS_PRODUCTS => "Products",
        SLUG_ANALYTICS_REVENUE => "Revenue",
        SLUG_ANALYTICS_ORDERS => "Orders",
        SLUG_ANALYTICS_CATEGORIES => "Categories",
        SLUG_ANALYTICS_COUPONS => "Coupons",
        SLUG_ANALYTICS_TAXES => "Taxes",
        SLUG_ANALYTICS_STOCK => "Stock",
        _ => "Overview",
    };
    let header = wc_admin_header(
        cx,
        &settings,
        report_slug,
        &[
            ("Analytics", Some("admin.php?page=wprs-commerce-analytics")),
            (report_title, None),
        ],
    );
    let mut out = format!("{header}<div class=\"wrap wc-wrap\">");

    // Special case: Analytics -> Stock (Inventory report with filter pills!)
    if report_slug == SLUG_ANALYTICS_STOCK {
        let stock_filter = req.get_str("stock_filter").unwrap_or_else(|| "all".into());
        let search = req.get_str("s").unwrap_or_default();
        let all_prods = list_products(
            cx,
            &ProductFilter {
                per_page: 250,
                ..Default::default()
            },
        )
        .map(|p| p.products)
        .unwrap_or_default();
        let cnt_all = all_prods.len();
        let cnt_oos = all_prods
            .iter()
            .filter(|p| p.stock_status == "outofstock" || (p.manage_stock && p.stock_quantity <= 0))
            .count();
        let cnt_low = all_prods
            .iter()
            .filter(|p| {
                p.manage_stock
                    && p.stock_quantity > 0
                    && p.stock_quantity <= settings.low_stock_threshold
            })
            .count();
        let cnt_in = all_prods
            .iter()
            .filter(|p| {
                p.stock_status == "instock"
                    && (!p.manage_stock || p.stock_quantity > settings.low_stock_threshold)
            })
            .count();
        let cnt_bo = all_prods
            .iter()
            .filter(|p| p.stock_status == "onbackorder")
            .count();

        let filtered: Vec<&Product> = all_prods
            .iter()
            .filter(|p| {
                let match_status = match stock_filter.as_str() {
                    "outofstock" => {
                        p.stock_status == "outofstock" || (p.manage_stock && p.stock_quantity <= 0)
                    }
                    "lowstock" => {
                        p.manage_stock
                            && p.stock_quantity > 0
                            && p.stock_quantity <= settings.low_stock_threshold
                    }
                    "instock" => p.stock_status == "instock",
                    "onbackorder" => p.stock_status == "onbackorder",
                    _ => true,
                };
                let match_search = if search.trim().is_empty() {
                    true
                } else {
                    let q = search.trim().to_ascii_lowercase();
                    p.name.to_ascii_lowercase().contains(&q)
                        || p.sku.to_ascii_lowercase().contains(&q)
                };
                match_status && match_search
            })
            .collect();

        let _ = write!(
            out,
            "<div class=\"wc-stats-card\">\
               <div class=\"wc-stats-card-head\"><h2>Stock overview</h2></div>\
               <div class=\"wc-stats-bar\">\
                 <a class=\"wc-stat-cell {}\" href=\"admin.php?page={SLUG_ANALYTICS_STOCK}&amp;stock_filter=all\"><div class=\"wc-stat-label\">All products</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{cnt_all}</span></div></a>\
                 <a class=\"wc-stat-cell {}\" href=\"admin.php?page={SLUG_ANALYTICS_STOCK}&amp;stock_filter=outofstock\"><div class=\"wc-stat-label\">Out of stock</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{cnt_oos}</span><span class=\"wc-stat-delta {}\">Critical</span></div></a>\
                 <a class=\"wc-stat-cell {}\" href=\"admin.php?page={SLUG_ANALYTICS_STOCK}&amp;stock_filter=lowstock\"><div class=\"wc-stat-label\">Low stock (&le; {})</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{cnt_low}</span></div></a>\
                 <a class=\"wc-stat-cell {}\" href=\"admin.php?page={SLUG_ANALYTICS_STOCK}&amp;stock_filter=instock\"><div class=\"wc-stat-label\">In stock</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{cnt_in}</span><span class=\"wc-stat-delta is-pos\">Healthy</span></div></a>\
               </div>\
             </div>\
             <div class=\"wc-filter-bar\">\
               <div class=\"wc-range-pills\">",
            if stock_filter == "all" {
                "is-active"
            } else {
                ""
            },
            if stock_filter == "outofstock" {
                "is-active"
            } else {
                ""
            },
            if cnt_oos > 0 { "is-neg" } else { "" },
            if stock_filter == "lowstock" {
                "is-active"
            } else {
                ""
            },
            settings.low_stock_threshold,
            if stock_filter == "instock" {
                "is-active"
            } else {
                ""
            },
        );
        for (key, label, cnt) in [
            ("all", "All", cnt_all),
            ("outofstock", "Out of stock", cnt_oos),
            ("lowstock", "Low stock", cnt_low),
            ("instock", "In stock", cnt_in),
            ("onbackorder", "On backorder", cnt_bo),
        ] {
            let cls = if stock_filter == key {
                " class=\"is-active\""
            } else {
                ""
            };
            let _ = write!(
                out,
                "<a href=\"admin.php?page={SLUG_ANALYTICS_STOCK}&amp;stock_filter={key}\"{cls}>{label} ({cnt})</a>"
            );
        }
        let _ = write!(
            out,
            "</div>\
             <form method=\"get\" style=\"display:flex;gap:6px;align-items:center;margin:0\">\
               <input type=\"hidden\" name=\"page\" value=\"{SLUG_ANALYTICS_STOCK}\">\
               <input type=\"hidden\" name=\"stock_filter\" value=\"{}\">\
               <input type=\"search\" name=\"s\" value=\"{}\" placeholder=\"Search product or SKU…\">\
               <button type=\"submit\" class=\"button\">Filter</button>\
             </form>\
           </div>\
           <div class=\"wc-card\">\
             <div class=\"wc-card-header\"><h2>Stock</h2><span class=\"wc-displaying-num\">{}</span></div>\
             <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
               <thead><tr><th>Product / Variation</th><th style=\"width:15%\">SKU</th><th style=\"width:15%\">Status</th><th style=\"width:12%;text-align:center\">Stock</th><th style=\"width:14%;text-align:right\">Price</th><th style=\"width:90px\"></th></tr></thead><tbody>",
            esc(&stock_filter),
            esc(&search),
            render_items_count(filtered.len()),
        );
        for p in &filtered {
            let status_html =
                if p.stock_status == "outofstock" || (p.manage_stock && p.stock_quantity <= 0) {
                    "<span class=\"wc-stock-out\">Out of stock</span>"
                } else if p.stock_status == "onbackorder" {
                    "<span class=\"wc-stock-backorder\">On backorder</span>"
                } else if p.manage_stock && p.stock_quantity <= settings.low_stock_threshold {
                    "<span class=\"wc-stock-backorder\">Low stock</span>"
                } else {
                    "<span class=\"wc-stock-in\">In stock</span>"
                };
            let qty_str = if p.manage_stock {
                p.stock_quantity.to_string()
            } else {
                "N/A".into()
            };
            let _ = write!(
                out,
                "<tr>\
                   <td><a href=\"admin.php?page={SLUG_PRODUCTS}&amp;action=edit&amp;id={}\"><strong>{}</strong></a></td>\
                   <td class=\"wc-sku-cell\">{}</td>\
                   <td>{status_html}</td>\
                   <td style=\"text-align:center\"><strong>{qty_str}</strong></td>\
                   <td style=\"text-align:right\">{}</td>\
                   <td style=\"text-align:right\"><a class=\"button button-small\" href=\"admin.php?page={SLUG_PRODUCTS}&amp;action=edit&amp;id={}\">Edit</a></td>\
                 </tr>",
                p.id,
                esc(&p.name),
                if p.sku.is_empty() {
                    "&ndash;".into()
                } else {
                    esc(&p.sku)
                },
                esc(&settings.format_price(p.active_price_cents())),
                p.id,
            );
        }
        if filtered.is_empty() {
            out.push_str("<tr><td colspan=\"6\">No products match this stock filter.</td></tr>");
        }
        out.push_str("</tbody></table></div></div>");
        return AdminPageResponse::Html(out);
    }

    // All date-ranged Analytics reports
    let dash = crate::analytics::compute_analytics(cx, dmin.as_deref(), dmax.as_deref())
        .unwrap_or_default();
    let q_export = if active_preset == "custom" {
        format!(
            "&amp;date_min={}&amp;date_max={}",
            esc(dmin.as_deref().unwrap_or("")),
            esc(dmax.as_deref().unwrap_or(""))
        )
    } else if active_preset != "all" {
        format!("&amp;range={}", esc(&active_preset))
    } else {
        String::new()
    };
    let range_caption = if !dash.date_min.is_empty() && !dash.date_max.is_empty() {
        format!("{} &ndash; {}", esc(&dash.date_min), esc(&dash.date_max))
    } else {
        "All time".into()
    };

    match report_slug {
        SLUG_ANALYTICS_PRODUCTS => {
            out.push_str(&render_analytics_date_bar(
                report_slug,
                &active_preset,
                dmin.as_deref(),
                dmax.as_deref(),
                &q_export,
                &[("products", "Download Products CSV")],
            ));
            let svg = crate::analytics::render_revenue_chart_svg(&dash.daily, &settings);
            let _ = write!(
                out,
                "<div class=\"wc-stats-card\">\
                   <div class=\"wc-stats-card-head\"><h2>Products performance</h2><span style=\"font-size:12.5px;color:#646970\">{range_caption}</span></div>\
                   <div class=\"wc-stats-bar cols-3\">\
                     <div class=\"wc-stat-cell is-active\"><div class=\"wc-stat-label\">Items sold</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Net sales</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Orders</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                   </div>\
                 </div>\
                 <div class=\"wc-card\"><div class=\"wc-card-header\"><h2>Net sales</h2><span style=\"font-size:12.5px;color:#646970\">{range_caption}</span></div><div class=\"wc-card-body\">{svg}</div></div>\
                 <div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Products</h2><span class=\"wc-displaying-num\">{}</span></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th>Product title</th><th style=\"width:15%\">SKU</th><th style=\"width:13%;text-align:center\">Items sold</th><th style=\"width:12%;text-align:center\">Orders</th><th style=\"width:18%;text-align:right\">Net sales</th></tr></thead><tbody>",
                dash.total_items,
                esc(&settings.format_price(dash.net_sales_cents)),
                dash.total_orders,
                render_items_count(dash.top_products.len()),
            );
            for pr in &dash.top_products {
                let link = if pr.product_id > 0 {
                    format!(
                        "<a href=\"admin.php?page={SLUG_PRODUCTS}&amp;action=edit&amp;id={}\"><strong>{}</strong></a>",
                        pr.product_id,
                        esc(&pr.name)
                    )
                } else {
                    format!("<strong>{}</strong>", esc(&pr.name))
                };
                let _ = write!(
                    out,
                    "<tr><td>{link}</td><td class=\"wc-sku-cell\">{}</td><td style=\"text-align:center\">{}</td><td style=\"text-align:center\">{}</td><td style=\"text-align:right\"><strong>{}</strong></td></tr>",
                    if pr.sku.is_empty() {
                        "&ndash;".into()
                    } else {
                        esc(&pr.sku)
                    },
                    pr.items_sold,
                    pr.orders_count,
                    esc(&settings.format_price(pr.net_revenue_cents)),
                );
            }
            if dash.top_products.is_empty() {
                out.push_str(
                    "<tr><td colspan=\"5\">No product sales in this date range.</td></tr>",
                );
            }
            out.push_str("</tbody></table></div>");
        }
        SLUG_ANALYTICS_REVENUE => {
            out.push_str(&render_analytics_date_bar(
                report_slug,
                &active_preset,
                dmin.as_deref(),
                dmax.as_deref(),
                &q_export,
                &[("daily", "Download Revenue CSV")],
            ));
            let svg = crate::analytics::render_revenue_chart_svg(&dash.daily, &settings);
            let _ = write!(
                out,
                "<div class=\"wc-stats-card\">\
                   <div class=\"wc-stats-card-head\"><h2>Revenue</h2><span style=\"font-size:12.5px;color:#646970\">{range_caption}</span></div>\
                   <div class=\"wc-stats-bar cols-5\">\
                     <div class=\"wc-stat-cell is-active\"><div class=\"wc-stat-label\">Gross sales</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Returns</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Coupons</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Net sales</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Taxes</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                   </div>\
                 </div>\
                 <div class=\"wc-card\"><div class=\"wc-card-header\"><h2>Gross sales</h2><span style=\"font-size:12.5px;color:#646970\">{range_caption}</span></div><div class=\"wc-card-body\">{svg}</div></div>\
                 <div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Daily revenue breakdown</h2></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th>Date</th><th style=\"text-align:center\">Orders</th><th style=\"text-align:right\">Gross sales</th><th style=\"text-align:right\">Refunds</th><th style=\"text-align:right\">Net sales</th><th style=\"text-align:right\">Taxes</th><th style=\"text-align:right\">Shipping</th></tr></thead><tbody>",
                esc(&settings.format_price(dash.gross_sales_cents)),
                esc(&settings.format_price(dash.total_refunds_cents)),
                esc(&settings.format_price(dash.total_discount_cents)),
                esc(&settings.format_price(dash.net_sales_cents)),
                esc(&settings.format_price(dash.total_tax_cents)),
            );
            for pt in &dash.daily {
                let _ = write!(
                    out,
                    "<tr><td><strong>{}</strong></td><td style=\"text-align:center\">{}</td><td style=\"text-align:right\">{}</td><td style=\"text-align:right\">{}</td><td style=\"text-align:right\"><strong>{}</strong></td><td style=\"text-align:right\">{}</td><td style=\"text-align:right\">{}</td></tr>",
                    esc(&pt.date),
                    pt.orders_count,
                    esc(&settings.format_price(pt.gross_sales_cents)),
                    esc(&settings.format_price(pt.refunds_cents)),
                    esc(&settings.format_price(pt.net_sales_cents)),
                    esc(&settings.format_price(pt.tax_cents)),
                    esc(&settings.format_price(pt.shipping_cents)),
                );
            }
            if dash.daily.is_empty() {
                out.push_str(
                    "<tr><td colspan=\"7\">No revenue recorded for this period.</td></tr>",
                );
            }
            out.push_str("</tbody></table></div>");
        }
        SLUG_ANALYTICS_ORDERS => {
            out.push_str(&render_analytics_date_bar(
                report_slug,
                &active_preset,
                dmin.as_deref(),
                dmax.as_deref(),
                &q_export,
                &[("orders", "Download Orders CSV")],
            ));
            let orders_svg = crate::analytics::render_orders_chart_svg(&dash.daily);
            let recent = list_orders(
                cx,
                &OrderFilter {
                    per_page: 50,
                    ..Default::default()
                },
            )
            .map(|p| p.orders)
            .unwrap_or_default();
            let _ = write!(
                out,
                "<div class=\"wc-stats-card\">\
                   <div class=\"wc-stats-card-head\"><h2>Orders</h2><span style=\"font-size:12.5px;color:#646970\">{range_caption}</span></div>\
                   <div class=\"wc-stats-bar\">\
                     <div class=\"wc-stat-cell is-active\"><div class=\"wc-stat-label\">Orders</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Net sales</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Average order value</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Items sold</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                   </div>\
                 </div>\
                 <div class=\"wc-card\"><div class=\"wc-card-header\"><h2>Order volume</h2><span style=\"font-size:12.5px;color:#646970\">{range_caption}</span></div><div class=\"wc-card-body\">{orders_svg}</div></div>\
                 <div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Orders</h2></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th>Date</th><th>Order #</th><th>Status</th><th>Customer</th><th style=\"text-align:center\">Items</th><th style=\"text-align:right\">Net sales</th></tr></thead><tbody>",
                dash.total_orders,
                esc(&settings.format_price(dash.net_sales_cents)),
                esc(&settings.format_price(dash.avg_order_value_cents)),
                dash.total_items,
            );
            for o in &recent {
                let (d_str, _) = format_wc_date(&o.created_at);
                let cust = o.billing.full_name();
                let items_cnt: i32 = o.items.iter().map(|i| i.quantity).sum();
                let _ = write!(
                    out,
                    "<tr><td>{}</td><td><a href=\"admin.php?page={SLUG_ORDERS}&amp;action=edit&amp;id={}\"><strong>{}</strong></a></td><td>{}</td><td>{}</td><td style=\"text-align:center\">{items_cnt}</td><td style=\"text-align:right\"><strong>{}</strong></td></tr>",
                    esc(&d_str),
                    o.id,
                    esc(&o.order_number),
                    render_status_pill(&o.status),
                    esc(if cust.is_empty() {
                        o.customer_email.as_str()
                    } else {
                        cust.as_str()
                    }),
                    esc(&settings.format_price(o.total_cents)),
                );
            }
            if recent.is_empty() {
                out.push_str("<tr><td colspan=\"6\">No orders found.</td></tr>");
            }
            out.push_str("</tbody></table></div>");
        }
        SLUG_ANALYTICS_CATEGORIES => {
            out.push_str(&render_analytics_date_bar(
                report_slug,
                &active_preset,
                dmin.as_deref(),
                dmax.as_deref(),
                &q_export,
                &[],
            ));
            let cat_items: i64 = dash.categories.iter().map(|c| c.items_sold).sum();
            let cat_rev: i64 = dash.categories.iter().map(|c| c.net_revenue_cents).sum();
            let _ = write!(
                out,
                "<div class=\"wc-stats-card\">\
                   <div class=\"wc-stats-card-head\"><h2>Categories</h2><span style=\"font-size:12.5px;color:#646970\">{range_caption}</span></div>\
                   <div class=\"wc-stats-bar cols-3\">\
                     <div class=\"wc-stat-cell is-active\"><div class=\"wc-stat-label\">Items sold</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{cat_items}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Net sales</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Active categories</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                   </div>\
                 </div>\
                 <div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Category performance</h2></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th>Category</th><th style=\"width:18%;text-align:center\">Items sold</th><th style=\"width:22%;text-align:right\">Net sales</th></tr></thead><tbody>",
                esc(&settings.format_price(cat_rev)),
                dash.categories.len(),
            );
            for cat in &dash.categories {
                let _ = write!(
                    out,
                    "<tr><td><a href=\"admin.php?page={SLUG_PRODUCTS}&amp;category_id={}\"><strong>{}</strong></a></td><td style=\"text-align:center\">{}</td><td style=\"text-align:right\"><strong>{}</strong></td></tr>",
                    cat.category_id,
                    esc(&cat.name),
                    cat.items_sold,
                    esc(&settings.format_price(cat.net_revenue_cents)),
                );
            }
            if dash.categories.is_empty() {
                out.push_str(
                    "<tr><td colspan=\"3\">No category sales recorded in this period.</td></tr>",
                );
            }
            out.push_str("</tbody></table></div>");
        }
        SLUG_ANALYTICS_COUPONS => {
            out.push_str(&render_analytics_date_bar(
                report_slug,
                &active_preset,
                dmin.as_deref(),
                dmax.as_deref(),
                &q_export,
                &[],
            ));
            let discounted_orders: i64 = dash.coupons.iter().map(|c| c.orders_count).sum();
            let all_coupons = list_coupons(cx).unwrap_or_default();
            let _ = write!(
                out,
                "<div class=\"wc-stats-card\">\
                   <div class=\"wc-stats-card-head\"><h2>Coupons</h2><span style=\"font-size:12.5px;color:#646970\">{range_caption}</span></div>\
                   <div class=\"wc-stats-bar cols-3\">\
                     <div class=\"wc-stat-cell is-active\"><div class=\"wc-stat-label\">Discounted orders</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{discounted_orders}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Amount discounted</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Configured coupons</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                   </div>\
                 </div>\
                 <div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Coupon redemptions</h2><a class=\"button button-small\" href=\"admin.php?page={SLUG_COUPONS}\">Manage coupons</a></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th>Coupon code</th><th style=\"width:20%;text-align:center\">Orders</th><th style=\"width:25%;text-align:right\">Amount discounted</th></tr></thead><tbody>",
                esc(&settings.format_price(dash.total_discount_cents)),
                all_coupons.len(),
            );
            for c in &dash.coupons {
                let _ = write!(
                    out,
                    "<tr><td><span class=\"wc-coupon-code\">{}</span></td><td style=\"text-align:center\">{}</td><td style=\"text-align:right\"><strong>{}</strong></td></tr>",
                    esc(&c.code),
                    c.orders_count,
                    esc(&settings.format_price(c.total_discount_cents)),
                );
            }
            if dash.coupons.is_empty() {
                out.push_str(
                    "<tr><td colspan=\"3\">No coupons redeemed in this date range.</td></tr>",
                );
            }
            out.push_str("</tbody></table></div>");
        }
        SLUG_ANALYTICS_TAXES => {
            out.push_str(&render_analytics_date_bar(
                report_slug,
                &active_preset,
                dmin.as_deref(),
                dmax.as_deref(),
                &q_export,
                &[],
            ));
            let tax_rows =
                crate::analytics::compute_tax_analytics(cx, dmin.as_deref(), dmax.as_deref())
                    .unwrap_or_default();
            let configured_rates = list_tax_rates(cx).unwrap_or_default();
            let _ = write!(
                out,
                "<div class=\"wc-stats-card\">\
                   <div class=\"wc-stats-card-head\"><h2>Taxes</h2><span style=\"font-size:12.5px;color:#646970\">{range_caption}</span></div>\
                   <div class=\"wc-stats-bar cols-3\">\
                     <div class=\"wc-stat-cell is-active\"><div class=\"wc-stat-label\">Total tax</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Taxed orders</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                     <div class=\"wc-stat-cell\"><div class=\"wc-stat-label\">Configured tax rates</div><div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div></div>\
                   </div>\
                 </div>\
                 <div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Taxes collected by region</h2><a class=\"button button-small\" href=\"admin.php?page={SLUG_SETTINGS}&amp;tab=tax\">Configure tax rates</a></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th>Tax region</th><th style=\"width:20%;text-align:center\">Orders</th><th style=\"width:24%;text-align:right\">Total tax</th></tr></thead><tbody>",
                esc(&settings.format_price(dash.total_tax_cents)),
                tax_rows.iter().map(|t| t.orders_count).sum::<i64>(),
                configured_rates.len(),
            );
            for tr in &tax_rows {
                let _ = write!(
                    out,
                    "<tr><td><strong>{}</strong></td><td style=\"text-align:center\">{}</td><td style=\"text-align:right\"><strong>{}</strong></td></tr>",
                    esc(&tr.tax_label),
                    tr.orders_count,
                    esc(&settings.format_price(tr.total_tax_cents)),
                );
            }
            if tax_rows.is_empty() {
                out.push_str("<tr><td colspan=\"3\">No taxes collected in this period.</td></tr>");
            }
            out.push_str("</tbody></table></div>");
        }
        _ => {
            // Analytics -> Overview
            let status_rows =
                crate::analytics::compute_status_breakdown(cx, dmin.as_deref(), dmax.as_deref())
                    .unwrap_or_default();
            let svg = crate::analytics::render_revenue_chart_svg(&dash.daily, &settings);

            out.push_str(&render_analytics_date_bar(
                SLUG_ANALYTICS,
                &active_preset,
                dmin.as_deref(),
                dmax.as_deref(),
                &q_export,
                &[
                    ("orders", "Orders CSV"),
                    ("daily", "Daily CSV"),
                    ("products", "Products CSV"),
                ],
            ));

            // Unified WooCommerce Performance 4-Column Bar
            let _ = write!(
                out,
                "<div class=\"wc-stats-card\">\
                   <div class=\"wc-stats-card-head\"><h2>Performance</h2><span style=\"font-size:12.5px;color:#646970\">{range_caption}</span></div>\
                   <div class=\"wc-stats-bar\">\
                     <a class=\"wc-stat-cell is-active\" href=\"admin.php?page={SLUG_ANALYTICS_REVENUE}\">\
                       <div class=\"wc-stat-label\">Total sales</div>\
                       <div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span><span class=\"wc-stat-delta {}\">Gross</span></div>\
                     </a>\
                     <a class=\"wc-stat-cell\" href=\"admin.php?page={SLUG_ANALYTICS_REVENUE}\">\
                       <div class=\"wc-stat-label\">Net sales</div>\
                       <div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div>\
                     </a>\
                     <a class=\"wc-stat-cell\" href=\"admin.php?page={SLUG_ANALYTICS_ORDERS}\">\
                       <div class=\"wc-stat-label\">Orders</div>\
                       <div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span><span class=\"wc-stat-delta\">AOV {}</span></div>\
                     </a>\
                     <a class=\"wc-stat-cell\" href=\"admin.php?page={SLUG_ANALYTICS_PRODUCTS}\">\
                       <div class=\"wc-stat-label\">Products sold</div>\
                       <div class=\"wc-stat-row\"><span class=\"wc-stat-val\">{}</span></div>\
                     </a>\
                   </div>\
                 </div>\
                 <div class=\"wc-mini-stats\">\
                   <div class=\"wc-mini-stat\"><div class=\"k\">Taxes collected</div><div class=\"v\">{}</div></div>\
                   <div class=\"wc-mini-stat\"><div class=\"k\">Shipping</div><div class=\"v\">{}</div></div>\
                   <div class=\"wc-mini-stat\"><div class=\"k\">Discounts</div><div class=\"v\">{}</div></div>\
                   <div class=\"wc-mini-stat\"><div class=\"k\">Refunds</div><div class=\"v\">{}</div></div>\
                 </div>\
                 <div class=\"wc-card\">\
                   <div class=\"wc-card-header\">\
                     <h2>Charts &mdash; Total sales</h2>\
                     <span style=\"font-size:12.5px;color:#646970\">{range_caption}</span>\
                   </div>\
                   <div class=\"wc-card-body\">{svg}</div>\
                 </div>",
                esc(&settings.format_price(dash.gross_sales_cents)),
                if dash.gross_sales_cents > 0 {
                    "is-pos"
                } else {
                    ""
                },
                esc(&settings.format_price(dash.net_sales_cents)),
                dash.total_orders,
                esc(&settings.format_price(dash.avg_order_value_cents)),
                dash.total_items,
                esc(&settings.format_price(dash.total_tax_cents)),
                esc(&settings.format_price(dash.total_shipping_cents)),
                esc(&settings.format_price(dash.total_discount_cents)),
                esc(&settings.format_price(dash.total_refunds_cents)),
            );

            // 2x2 Leaderboards Grid
            out.push_str(
                "<div class=\"wc-home-grid\">\
                   <div class=\"wc-card\">\
                     <div class=\"wc-card-header\"><h2>Top products - Items sold</h2><a href=\"admin.php?page=wprs-commerce-analytics-products\" style=\"font-size:12.5px;text-decoration:none\">View all &rarr;</a></div>\
                     <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                       <thead><tr><th>Product</th><th style=\"width:18%\">SKU</th><th style=\"width:16%;text-align:center\">Items</th><th style=\"width:22%;text-align:right\">Net sales</th></tr></thead><tbody>",
            );
            for pr in dash.top_products.iter().take(6) {
                let _ = write!(
                    out,
                    "<tr><td><strong>{}</strong></td><td class=\"wc-sku-cell\">{}</td><td style=\"text-align:center\">{}</td><td style=\"text-align:right\"><strong>{}</strong></td></tr>",
                    esc(&pr.name),
                    if pr.sku.is_empty() {
                        "&ndash;".into()
                    } else {
                        esc(&pr.sku)
                    },
                    pr.items_sold,
                    esc(&settings.format_price(pr.net_revenue_cents)),
                );
            }
            if dash.top_products.is_empty() {
                out.push_str("<tr><td colspan=\"4\">No product sales in this period.</td></tr>");
            }
            out.push_str(
                "</tbody></table></div>\
                 <div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Top categories - Items sold</h2><a href=\"admin.php?page=wprs-commerce-analytics-categories\" style=\"font-size:12.5px;text-decoration:none\">View all &rarr;</a></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th>Category</th><th style=\"width:22%;text-align:center\">Items</th><th style=\"width:28%;text-align:right\">Net sales</th></tr></thead><tbody>",
            );
            for cat in dash.categories.iter().take(6) {
                let _ = write!(
                    out,
                    "<tr><td><strong>{}</strong></td><td style=\"text-align:center\">{}</td><td style=\"text-align:right\">{}</td></tr>",
                    esc(&cat.name),
                    cat.items_sold,
                    esc(&settings.format_price(cat.net_revenue_cents)),
                );
            }
            if dash.categories.is_empty() {
                out.push_str("<tr><td colspan=\"3\">No category sales yet.</td></tr>");
            }
            out.push_str(
                "</tbody></table></div>\
                 <div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Top coupons</h2><a href=\"admin.php?page=wprs-commerce-analytics-coupons\" style=\"font-size:12.5px;text-decoration:none\">View all &rarr;</a></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th>Coupon</th><th style=\"width:22%;text-align:center\">Orders</th><th style=\"width:28%;text-align:right\">Discounted</th></tr></thead><tbody>",
            );
            for c in dash.coupons.iter().take(6) {
                let _ = write!(
                    out,
                    "<tr><td><span class=\"wc-coupon-code\">{}</span></td><td style=\"text-align:center\">{}</td><td style=\"text-align:right\">{}</td></tr>",
                    esc(&c.code),
                    c.orders_count,
                    esc(&settings.format_price(c.total_discount_cents)),
                );
            }
            if dash.coupons.is_empty() {
                out.push_str("<tr><td colspan=\"3\">No coupons redeemed yet.</td></tr>");
            }
            out.push_str(
                "</tbody></table></div>\
                 <div class=\"wc-card\">\
                   <div class=\"wc-card-header\"><h2>Order status breakdown</h2><a href=\"admin.php?page=wprs-commerce-analytics-orders\" style=\"font-size:12.5px;text-decoration:none\">View orders &rarr;</a></div>\
                   <table class=\"wp-list-table widefat fixed striped\" style=\"border:0;box-shadow:none\">\
                     <thead><tr><th>Status</th><th style=\"width:20%;text-align:center\">Orders</th><th style=\"width:28%;text-align:right\">Gross total</th></tr></thead><tbody>",
            );
            for (st, cnt, total_c) in &status_rows {
                let _ = write!(
                    out,
                    "<tr><td>{}</td><td style=\"text-align:center\"><strong>{cnt}</strong></td><td style=\"text-align:right\">{}</td></tr>",
                    render_status_pill(st),
                    esc(&settings.format_price(*total_c)),
                );
            }
            if status_rows.is_empty() {
                out.push_str("<tr><td colspan=\"3\">No orders in this period.</td></tr>");
            }
            out.push_str("</tbody></table></div></div>");
        }
    }

    out.push_str("</div>");
    AdminPageResponse::Html(out)
}
