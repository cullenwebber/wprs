//! Native Gutenberg Dynamic Blocks for Block Themes (Twenty Twenty-Five, etc.).
//!
//! Full modern WooCommerce 9.x Gutenberg Blocks parity. Registers both
//! `woocommerce/*` and legacy `wprs-commerce/*` aliases:
//! - Product grids & collections: `woocommerce/product-grid`, `woocommerce/all-products`,
//!   `wprs-commerce/product-grid`, `woocommerce/product-collection`,
//!   `woocommerce/product-best-sellers`, `woocommerce/product-on-sale`,
//!   `woocommerce/product-new`, `woocommerce/product-top-rated`
//! - Cart & checkout: `woocommerce/mini-cart`, `wprs-commerce/mini-cart`,
//!   `woocommerce/cart`, `wprs-commerce/cart`, `woocommerce/checkout`, `wprs-commerce/checkout`
//! - Editorial & navigation: `woocommerce/featured-product`, `wprs-commerce/featured-product`,
//!   `woocommerce/featured-category`, `woocommerce/product-categories`,
//!   `woocommerce/breadcrumbs`, `woocommerce/product-search`,
//!   `woocommerce/customer-account`, `woocommerce/store-notices`
//! - Storefront filters: `woocommerce/price-filter`, `woocommerce/stock-filter`,
//!   `woocommerce/attribute-filter`, `woocommerce/rating-filter`, `woocommerce/active-filters`

use crate::cart::{
    CartSession, compute_cart_totals_with_context, load_session, resolve_session_key,
};
use crate::catalog::{
    Product, ProductCategory, ProductFilter, ProductType, get_product, get_product_by_slug,
    get_variations_for_products, list_categories, list_products, list_variations, slugify,
};
use crate::money::currency_info;
use crate::schema::{ensure_schema, row_i64};
use crate::seo::render_breadcrumbs_html;
use crate::settings::{CommerceSettings, load_settings_arc};
use crate::storefront::{esc, render_cart_fragment, render_checkout_fragment};
use crate::storefront_templates::format_wc_product_price_html;
use crate::storefront_theme::{
    WC_PLACEHOLDER_IMAGE, render_interactivity_importmap_and_state_with_context,
    render_interactivity_module_scripts, render_wc_core_stylesheets, render_wc_mini_cart_button,
    render_wc_mini_cart_drawer,
};
use crate::tags_attrs::{list_attribute_terms, list_attributes};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::Arc;
use wprs_php::{Key, PhpArray, Value};
use wprs_sdk::{
    DynamicBlockRegistration, DynamicBlockRenderFn, PluginHost, SharedDynamicBlockGroup,
    register_shared_dynamic_blocks,
};

/// Request-scoped deduplication flags stored in `cx.hooks().state()`, so block
/// render callbacks are stateless and can be cached across requests.
#[derive(Default)]
struct CommerceBlockRenderFlags {
    assets_emitted: bool,
    drawer_emitted: bool,
}

const COMMERCE_BLOCK_PREFIXES: &[&str] = &["woocommerce/", "wprs-commerce/"];

pub fn register_commerce_blocks<C: PluginHost + 'static>(cx: &mut C) {
    let regs = crate::cached_commerce_registrations(cx);
    register_shared_dynamic_blocks(cx, Arc::clone(&regs.blocks));
}

pub(crate) fn build_commerce_blocks<C: PluginHost + 'static>() -> SharedDynamicBlockGroup<C> {
    let mut blocks = Vec::with_capacity(27);
    let mut push = |name: &str, title: &str, render: DynamicBlockRenderFn<C>| {
        blocks.push(DynamicBlockRegistration {
            name: name.to_owned(),
            title: title.to_owned(),
            render,
        });
    };

    // --- Existing Product Grid, Mini-Cart, Cart, Checkout, Featured Product ---
    let grid: DynamicBlockRenderFn<C> = Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
        render_product_grid_block(cx, attrs)
    });
    push(
        "woocommerce/product-grid",
        "Product Grid",
        Arc::clone(&grid),
    );
    push(
        "woocommerce/all-products",
        "All Products",
        Arc::clone(&grid),
    );
    push("wprs-commerce/product-grid", "WPRS Product Grid", grid);

    let mini_cart: DynamicBlockRenderFn<C> =
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| render_mini_cart_block(cx, attrs));
    push("woocommerce/mini-cart", "Mini-Cart", Arc::clone(&mini_cart));
    push("wprs-commerce/mini-cart", "WPRS Mini-Cart", mini_cart);

    let cart_blk: DynamicBlockRenderFn<C> =
        Arc::new(|cx: &mut C, _attrs: &PhpArray, _inner: &[u8]| {
            format!(
                "<div class=\"wp-block-woocommerce-cart\">{}</div>",
                render_cart_fragment(cx, None)
            )
        });
    push("woocommerce/cart", "Cart", Arc::clone(&cart_blk));
    push("wprs-commerce/cart", "WPRS Cart", cart_blk);

    let checkout_blk: DynamicBlockRenderFn<C> =
        Arc::new(|cx: &mut C, _attrs: &PhpArray, _inner: &[u8]| {
            format!(
                "<div class=\"wp-block-woocommerce-checkout\">{}</div>",
                render_checkout_fragment(cx, None)
            )
        });
    push(
        "woocommerce/checkout",
        "Checkout",
        Arc::clone(&checkout_blk),
    );
    push("wprs-commerce/checkout", "WPRS Checkout", checkout_blk);

    let featured: DynamicBlockRenderFn<C> =
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_featured_product_block(cx, attrs)
        });
    push(
        "woocommerce/featured-product",
        "Featured Product",
        Arc::clone(&featured),
    );
    push(
        "wprs-commerce/featured-product",
        "WPRS Featured Product",
        featured,
    );

    // --- Modern WooCommerce 11.x Product Collection & Curated Query Blocks ---
    push(
        "woocommerce/product-collection",
        "Product Collection",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_product_collection_block(
                cx,
                attrs,
                &CollectionPreset {
                    wrapper_class: "wp-block-woocommerce-product-collection",
                    forced_orderby: None,
                    forced_on_sale: false,
                    empty_message: "No products available.",
                },
            )
        }),
    );
    push(
        "woocommerce/product-best-sellers",
        "Best Selling Products",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_product_collection_block(
                cx,
                attrs,
                &CollectionPreset {
                    wrapper_class: "wp-block-woocommerce-product-best-sellers",
                    forced_orderby: Some("popularity"),
                    forced_on_sale: false,
                    empty_message: "No best selling products available yet.",
                },
            )
        }),
    );
    push(
        "woocommerce/product-on-sale",
        "On Sale Products",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_product_collection_block(
                cx,
                attrs,
                &CollectionPreset {
                    wrapper_class: "wp-block-woocommerce-product-on-sale",
                    forced_orderby: None,
                    forced_on_sale: true,
                    empty_message: "No products are currently on sale.",
                },
            )
        }),
    );
    push(
        "woocommerce/product-new",
        "Newest Products",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_product_collection_block(
                cx,
                attrs,
                &CollectionPreset {
                    wrapper_class: "wp-block-woocommerce-product-new",
                    forced_orderby: Some("date"),
                    forced_on_sale: false,
                    empty_message: "No new products available.",
                },
            )
        }),
    );
    push(
        "woocommerce/product-top-rated",
        "Top Rated Products",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_product_collection_block(
                cx,
                attrs,
                &CollectionPreset {
                    wrapper_class: "wp-block-woocommerce-product-top-rated",
                    forced_orderby: Some("rating"),
                    forced_on_sale: false,
                    empty_message: "No rated products available yet.",
                },
            )
        }),
    );

    // --- Modern WooCommerce 9.x Category, Navigation, Search, Account & Notice Blocks ---
    push(
        "woocommerce/featured-category",
        "Featured Category",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_featured_category_block(cx, attrs)
        }),
    );
    push(
        "woocommerce/product-categories",
        "Product Categories List",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_product_categories_block(cx, attrs)
        }),
    );
    push(
        "woocommerce/breadcrumbs",
        "Store Breadcrumbs",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| render_breadcrumbs_block(cx, attrs)),
    );
    push(
        "woocommerce/product-search",
        "Product Search",
        Arc::new(|_cx: &mut C, attrs: &PhpArray, _inner: &[u8]| render_product_search_block(attrs)),
    );
    push(
        "woocommerce/customer-account",
        "Customer Account",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_customer_account_block(cx, attrs)
        }),
    );

    // --- Modern WooCommerce 9.x Storefront Filter & Notice Blocks ---
    push(
        "woocommerce/price-filter",
        "Filter by Price",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_price_filter_block(cx, attrs)
        }),
    );
    push(
        "woocommerce/stock-filter",
        "Filter by Stock",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_stock_filter_block(cx, attrs)
        }),
    );
    push(
        "woocommerce/attribute-filter",
        "Filter by Attribute",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_attribute_filter_block(cx, attrs)
        }),
    );
    push(
        "woocommerce/rating-filter",
        "Filter by Rating",
        Arc::new(|cx: &mut C, attrs: &PhpArray, _inner: &[u8]| {
            render_rating_filter_block(cx, attrs)
        }),
    );
    push(
        "woocommerce/active-filters",
        "Active Filters",
        Arc::new(|_cx: &mut C, attrs: &PhpArray, _inner: &[u8]| render_active_filters_block(attrs)),
    );
    push(
        "woocommerce/store-notices",
        "Store Notices",
        Arc::new(|_cx: &mut C, attrs: &PhpArray, _inner: &[u8]| render_store_notices_block(attrs)),
    );

    SharedDynamicBlockGroup {
        prefixes: COMMERCE_BLOCK_PREFIXES,
        blocks,
    }
}

struct CollectionPreset<'a> {
    wrapper_class: &'a str,
    forced_orderby: Option<&'a str>,
    forced_on_sale: bool,
    empty_message: &'a str,
}

fn attr_str(attrs: &PhpArray, key: &str) -> Option<String> {
    match attrs.get(&Key::from_bytes(key.as_bytes().to_vec())) {
        Some(Value::String(b)) => Some(String::from_utf8_lossy(b).into_owned()),
        Some(Value::Int(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn attr_i64(attrs: &PhpArray, key: &str) -> Option<i64> {
    match attrs.get(&Key::from_bytes(key.as_bytes().to_vec())) {
        Some(Value::Int(n)) => Some(*n),
        Some(Value::String(b)) => String::from_utf8_lossy(b).trim().parse().ok(),
        _ => None,
    }
}

fn attr_bool(attrs: &PhpArray, key: &str, default: bool) -> bool {
    match attrs.get(&Key::from_bytes(key.as_bytes().to_vec())) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Int(n)) => *n != 0,
        Some(Value::String(b)) => matches!(
            String::from_utf8_lossy(b)
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "1" | "true" | "yes"
        ),
        _ => default,
    }
}

fn url_encode_param(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn normalize_orderby(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "price" => "price".into(),
        "price-desc" | "price_desc" => "price-desc".into(),
        "popularity" => "popularity".into(),
        "rating" => "rating".into(),
        "title" => "title".into(),
        "menu_order" => "menu_order".into(),
        _ => "date".into(),
    }
}

/// Emit WooCommerce 11.3.1 stylesheets (before block markup) and Interactivity API
/// importmap + store state + module scripts (after block markup) at most once per request.
fn render_wc_block_assets_once<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    session: Option<&CartSession>,
    visible_products: Option<&[Product]>,
) -> (String, String) {
    let flags = cx.hooks().state().get_mut::<CommerceBlockRenderFlags>();
    if flags.assets_emitted {
        return (String::new(), String::new());
    }
    flags.assets_emitted = true;
    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');
    let current_url = cx
        .host_current_post_id()
        .and_then(|id| cx.host_post_summary(id))
        .map(|p| p.url)
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| format!("{site_base}/"));

    let mut head_css = render_wc_core_stylesheets();
    head_css.push('\n');

    let mut scripts = String::from("\n");
    scripts.push_str(&render_interactivity_importmap_and_state_with_context(
        cx,
        settings,
        site_base,
        &current_url,
        session,
        None,
        visible_products,
    ));
    scripts.push('\n');
    scripts.push_str(&render_interactivity_module_scripts(site_base, false));
    scripts.push('\n');
    (head_css, scripts)
}

fn render_wc_sale_badge_html() -> &'static str {
    "<div data-block-name=\"woocommerce/product-sale-badge\" data-is-inherited=\"1\" class=\"alignright wp-block-woocommerce-product-sale-badge\"><div class=\"wc-block-components-product-sale-badge alignright wc-block-components-product-sale-badge--align-right\"><span class=\"wc-block-components-product-sale-badge__text\" aria-hidden=\"true\">Sale</span><span class=\"screen-reader-text\">Product on sale: Sale</span></div></div>"
}

fn render_wc_interactive_product_button(
    p: &Product,
    site_base: &str,
    in_cart_qty: i32,
    align_cls: &str,
) -> String {
    let permalink = format!("{site_base}/product/{}/", p.slug);
    let type_str = p.product_type.as_str();
    let sku = esc(&p.sku);
    let name = esc(&p.name);

    if !p.is_in_stock() {
        return format!(
            "<div data-block-name=\"woocommerce/product-button\" data-font-size=\"small\" data-is-inherited=\"1\" style=\"margin-bottom:1rem\" class=\"wp-block-button wc-block-components-product-button {align_cls} wp-block-woocommerce-product-button has-small-font-size\">\
               <a href=\"{href}\" data-quantity=\"1\" class=\"wp-block-button__link wp-element-button wc-block-components-product-button__button product_type_{type_str} has-font-size has-small-font-size has-text-align-center\" data-product_id=\"{id}\" data-product_sku=\"{sku}\" aria-label=\"Read more about &ldquo;{name}&rdquo;\" rel=\"nofollow\">Read more</a>\
             </div>",
            href = esc(&permalink),
            id = p.id,
        );
    }

    match p.product_type {
        ProductType::Variable => format!(
            "<div data-block-name=\"woocommerce/product-button\" data-font-size=\"small\" data-is-inherited=\"1\" style=\"margin-bottom:1rem\" class=\"wp-block-button wc-block-components-product-button {align_cls} wp-block-woocommerce-product-button has-small-font-size\">\
               <a href=\"{href}\" data-quantity=\"1\" class=\"wp-block-button__link wp-element-button wc-block-components-product-button__button add_to_cart_button product_type_variable has-font-size has-small-font-size has-text-align-center\" data-product_id=\"{id}\" data-product_sku=\"{sku}\" aria-label=\"Select options for &ldquo;{name}&rdquo;\" rel=\"nofollow\">Select options</a>\
             </div>",
            href = esc(&permalink),
            id = p.id,
        ),
        ProductType::Grouped => format!(
            "<div data-block-name=\"woocommerce/product-button\" data-font-size=\"small\" data-is-inherited=\"1\" style=\"margin-bottom:1rem\" class=\"wp-block-button wc-block-components-product-button {align_cls} wp-block-woocommerce-product-button has-small-font-size\">\
               <a href=\"{href}\" data-quantity=\"1\" class=\"wp-block-button__link wp-element-button wc-block-components-product-button__button product_type_grouped has-font-size has-small-font-size has-text-align-center\" data-product_id=\"{id}\" data-product_sku=\"{sku}\" aria-label=\"View products in the &ldquo;{name}&rdquo; group\" rel=\"nofollow\">View products</a>\
             </div>",
            href = esc(&permalink),
            id = p.id,
        ),
        ProductType::External => {
            let target =
                crate::storefront::safe_http_url(&p.external_url).unwrap_or(permalink.as_str());
            let label = if p.button_text.trim().is_empty() {
                "Buy product"
            } else {
                p.button_text.trim()
            };
            format!(
                "<div data-block-name=\"woocommerce/product-button\" data-font-size=\"small\" data-is-inherited=\"1\" style=\"margin-bottom:1rem\" class=\"wp-block-button wc-block-components-product-button {align_cls} wp-block-woocommerce-product-button has-small-font-size\">\
                   <a href=\"{href}\" data-quantity=\"1\" class=\"wp-block-button__link wp-element-button wc-block-components-product-button__button product_type_external has-font-size has-small-font-size has-text-align-center\" data-product_id=\"{id}\" data-product_sku=\"{sku}\" rel=\"nofollow\">{label}</a>\
                 </div>",
                href = esc(target),
                id = p.id,
                label = esc(label),
            )
        }
        ProductType::Simple | ProductType::Digital => {
            let qty = in_cart_qty.max(0);
            let initial_label = if qty > 0 {
                format!("{qty} in cart")
            } else {
                "Add to cart".to_owned()
            };
            format!(
                "<div data-block-name=\"woocommerce/product-button\" data-font-size=\"small\" data-is-inherited=\"1\" style=\"margin-bottom:1rem\" class=\"wp-block-button wc-block-components-product-button {align_cls} wp-block-woocommerce-product-button has-small-font-size\" \
                   data-wp-interactive=\"woocommerce/product-button\" \
                   data-wp-context='{{\"quantityToAdd\":1,\"addToCartText\":\"Add to cart\",\"tempQuantity\":{qty},\"animationStatus\":\"IDLE\",\"inTheCartText\":\"### in cart\",\"noticeId\":\"\",\"hasPressedButton\":false}}'>\
                   <button \
                     class=\"wp-block-button__link wp-element-button wc-block-components-product-button__button add_to_cart_button ajax_add_to_cart product_type_{type_str} has-font-size has-small-font-size has-text-align-center wc-interactive\" \
                     type=\"button\" \
                     data-product_id=\"{id}\" \
                     data-product_sku=\"{sku}\" \
                     aria-label=\"Add to cart: &ldquo;{name}&rdquo;\" \
                     data-wp-on--click=\"actions.addCartItem\">\
                     <span \
                       data-wp-text=\"state.addToCartText\" \
                       data-wp-class--wc-block-slide-in=\"state.slideInAnimation\" \
                       data-wp-class--wc-block-slide-out=\"state.slideOutAnimation\" \
                       data-wp-on--animationend=\"actions.handleAnimationEnd\" \
                       data-wp-watch=\"callbacks.startAnimation\" \
                       data-wp-run=\"callbacks.syncTempQuantityOnLoad\">{initial_label}</span>\
                   </button>\
                   <span hidden data-wp-bind--hidden=\"!state.displayViewCart\">\
                     <a href=\"{cart_url}\" class=\"added_to_cart wc_forward\" title=\"View cart\">View cart</a>\
                   </span>\
                 </div>",
                id = p.id,
                cart_url = esc(&format!("{site_base}/cart/")),
            )
        }
    }
}

fn render_block_product_img(image_url: &str, name: &str, class: &str) -> String {
    let trimmed = image_url.trim();
    let (src, cls) = if trimmed.is_empty() {
        (
            WC_PLACEHOLDER_IMAGE,
            format!("woocommerce-placeholder wp-post-image {class}"),
        )
    } else {
        (trimmed, class.to_owned())
    };
    format!(
        "<img width=\"1024\" height=\"1024\" class=\"{cls}\" src=\"{src}\" alt=\"{alt}\" style=\"object-fit:cover;aspect-ratio:1/1;\" loading=\"lazy\" decoding=\"async\" />",
        cls = esc(cls.trim()),
        src = esc(src),
        alt = esc(name),
    )
}

fn render_product_grid_block<C: PluginHost>(cx: &mut C, attrs: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let columns = attr_i64(attrs, "columns").unwrap_or(3).clamp(1, 6);
    let limit = attr_i64(attrs, "limit")
        .or_else(|| attr_i64(attrs, "perPage"))
        .unwrap_or(6)
        .clamp(1, 48) as usize;
    let orderby_raw = attr_str(attrs, "orderby")
        .or_else(|| attr_str(attrs, "orderBy"))
        .unwrap_or_else(|| "date".into());

    let filter = ProductFilter {
        status: Some("publish".into()),
        category_slug: attr_str(attrs, "category").filter(|s| !s.is_empty()),
        featured: attrs
            .get(&Key::from_bytes(b"featured".to_vec()))
            .map(|_| attr_bool(attrs, "featured", false)),
        on_sale: attrs
            .get(&Key::from_bytes(b"onSale".to_vec()))
            .map(|_| attr_bool(attrs, "onSale", false)),
        orderby: normalize_orderby(&orderby_raw),
        page: 1,
        per_page: limit,
        ..Default::default()
    };

    render_products_markup(
        cx,
        attrs,
        columns,
        &filter,
        &CollectionPreset {
            wrapper_class: "wp-block-woocommerce-product-grid",
            forced_orderby: None,
            forced_on_sale: false,
            empty_message: "No products available.",
        },
        false,
    )
}

fn render_product_collection_block<C: PluginHost>(
    cx: &mut C,
    attrs: &PhpArray,
    preset: &CollectionPreset<'_>,
) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let columns = attr_i64(attrs, "columns").unwrap_or(3).clamp(1, 6);
    let limit = attr_i64(attrs, "perPage")
        .or_else(|| attr_i64(attrs, "limit"))
        .unwrap_or(6)
        .clamp(1, 48) as usize;

    let orderby_raw = preset
        .forced_orderby
        .map(str::to_owned)
        .or_else(|| attr_str(attrs, "orderBy"))
        .or_else(|| attr_str(attrs, "orderby"))
        .unwrap_or_else(|| "date".into());
    let on_sale = preset.forced_on_sale || attr_bool(attrs, "onSale", false);
    let featured = attr_bool(attrs, "featured", false);

    let filter = ProductFilter {
        status: Some("publish".into()),
        category_slug: attr_str(attrs, "category").filter(|s| !s.is_empty()),
        featured: featured.then_some(true),
        on_sale: on_sale.then_some(true),
        orderby: normalize_orderby(&orderby_raw),
        page: 1,
        per_page: limit,
        ..Default::default()
    };

    render_products_markup(cx, attrs, columns, &filter, preset, on_sale)
}

fn render_products_markup<C: PluginHost>(
    cx: &mut C,
    attrs: &PhpArray,
    columns: i64,
    filter: &ProductFilter,
    preset: &CollectionPreset<'_>,
    require_active_sale: bool,
) -> String {
    let settings = load_settings_arc(cx);
    let show_price = attr_bool(attrs, "showPrice", true);
    let show_cta = attr_bool(attrs, "showAddToCart", true);

    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');

    let cookies = cx.host_cookies();
    let cart_token = cx.host_request_header("cart-token");
    let (session_key, is_new) = resolve_session_key(cx, &cookies, cart_token.as_deref());
    let session = if is_new {
        CartSession::new(session_key)
    } else {
        load_session(cx, &session_key).unwrap_or_else(|_| CartSession::new(session_key))
    };

    let mut products = list_products(cx, filter)
        .map(|p| p.products)
        .unwrap_or_default();
    if require_active_sale {
        products.retain(|p| p.is_on_sale());
    }

    let (head_css, interactivity_scripts) =
        render_wc_block_assets_once(cx, &settings, Some(&session), Some(&products));

    let outer_classes = if preset.wrapper_class == "wp-block-woocommerce-product-collection" {
        "wp-block-woocommerce-product-collection alignwide is-layout-flow wp-block-woocommerce-product-collection-is-layout-flow".to_owned()
    } else {
        format!(
            "{} wp-block-woocommerce-product-collection alignwide is-layout-flow wp-block-woocommerce-product-collection-is-layout-flow",
            preset.wrapper_class
        )
    };

    let mut out = format!(
        "{head_css}<style>{BLOCK_CSS}</style>\
         <div \
           data-wp-context='{{\"notices\":[],\"hideNextPreviousButtons\":false,\"isDisabledPrevious\":true,\"isDisabledNext\":false,\"ariaLabelPrevious\":\"Previous products\",\"ariaLabelNext\":\"Next products\"}}' \
           data-wp-init=\"callbacks.onRender\" \
           data-wp-interactive=\"woocommerce/product-collection\" \
           data-wp-router-region=\"wc-product-collection-0\" \
           data-block-name=\"woocommerce/product-collection\" \
           data-display-layout='{{\"type\":\"flex\",\"columns\":{columns},\"shrinkColumns\":true}}' \
           class=\"{outer_classes}\">"
    );
    if products.is_empty() {
        let _ = write!(
            out,
            "<p class=\"wpc-blk-empty\">{}</p></div>{interactivity_scripts}",
            esc(preset.empty_message)
        );
        return out;
    }

    let cols = columns.clamp(1, 6) as usize;
    let _ = write!(
        out,
        "<div data-wp-interactive=\"woocommerce/store-notices\" class=\"wc-block-components-notices alignwide\">\
           <template data-wp-each--notice=\"state.notices\" data-wp-each-key=\"context.notice.id\">\
             <div class=\"wc-block-components-notice-banner\" data-wp-init=\"callbacks.scrollIntoView\" data-wp-class--is-error=\"state.isError\" data-wp-class--is-success=\"state.isSuccess\" data-wp-class--is-info=\"state.isInfo\" data-wp-class--is-dismissible=\"context.notice.dismissible\" data-wp-bind--role=\"state.role\" data-wp-watch=\"callbacks.injectIcon\">\
               <div class=\"wc-block-components-notice-banner__content\"><span data-wp-init=\"callbacks.renderNoticeContent\" aria-live=\"assertive\" aria-atomic=\"true\"></span></div>\
               <button data-wp-bind--hidden=\"!context.notice.dismissible\" class=\"wc-block-components-button wp-element-button wc-block-components-notice-banner__dismiss contained\" aria-label=\"Dismiss this notice\" data-wp-on--click=\"actions.removeNotice\"><svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M13 11.8l6.1-6.3-1-1-6.1 6.2-6.1-6.2-1 1 6.1 6.3-6.5 6.7 1 1 6.5-6.6 6.5 6.6 1-1z\" /></svg></button>\
             </div>\
           </template>\
         </div>\
         <ul data-block-name=\"woocommerce/product-template\" data-is-inherited=\"1\" class=\"wc-block-product-template__responsive columns-{cols} wc-block-product-template wp-block-woocommerce-product-template is-layout-flow wp-block-woocommerce-product-template-is-layout-flow\" data-wp-on--scroll=\"actions.watchScroll\" data-wp-init=\"callbacks.initResizeObserver\">"
    );

    let variations_map = if show_price {
        let var_ids: Vec<i64> = products
            .iter()
            .filter(|p| p.product_type == ProductType::Variable)
            .map(|p| p.id)
            .collect();
        if var_ids.is_empty() {
            HashMap::new()
        } else {
            get_variations_for_products(cx, &var_ids).unwrap_or_default()
        }
    } else {
        HashMap::new()
    };

    for (idx, p) in products.iter().enumerate() {
        let permalink = format!("{site_base}/product/{}/", p.slug);
        let pos_cls = if idx.is_multiple_of(cols) {
            " first"
        } else if (idx + 1).is_multiple_of(cols) {
            " last"
        } else {
            ""
        };
        let stock_cls = if p.is_in_stock() {
            "instock"
        } else {
            "outofstock"
        };
        let sale_cls = if p.is_on_sale() { " sale" } else { "" };
        let type_str = p.product_type.as_str();
        let img_html = render_block_product_img(&p.image_url, &p.name, "");
        let sale_badge = if p.is_on_sale() {
            render_wc_sale_badge_html()
        } else {
            ""
        };

        let _ = write!(
            out,
            "<li class=\"wc-block-product post-{id} product type-product status-publish{pos_cls} {stock_cls}{sale_cls} shipping-taxable purchasable product-type-{type_str}\" \
               data-wp-interactive=\"woocommerce/product-collection\" \
               data-wp-context='woocommerce/products::{{\"productId\":{id},\"variationId\":null}}' \
               data-wp-key=\"product-item-{id}\">\
               <div data-block-name=\"woocommerce/product-image\" data-image-sizing=\"thumbnail\" data-is-inherited=\"1\" data-show-sale-badge=\"false\" class=\"wc-block-components-product-image wc-block-grid__product-image wc-block-components-product-image--aspect-ratio-1-1 wp-block-woocommerce-product-image\">\
                 <a href=\"{href}\" data-wp-on--click=\"woocommerce/product-collection::actions.viewProduct\">\
                   {img_html}\
                   <div class=\"wc-block-components-product-image__inner-container\">{sale_badge}</div>\
                 </a>\
               </div>\
               <h2 style=\"line-height:1.4\" class=\"has-text-align-center wp-block-post-title has-medium-font-size\">\
                 <a data-wp-on--click=\"woocommerce/product-collection::actions.viewProduct\" href=\"{href}\" target=\"_self\">{name}</a>\
               </h2>",
            id = p.id,
            href = esc(&permalink),
            name = esc(&p.name),
        );

        if p.review_count > 0 && p.rating_avg_x100 > 0 {
            let rounded = ((p.rating_avg_x100 + 50) / 100).clamp(1, 5) as usize;
            let filled = "&#9733;".repeat(rounded);
            let empty = "&#9734;".repeat(5 - rounded);
            let _ = write!(
                out,
                "<div class=\"wpc-blk-card-rating\" aria-label=\"Rated {:.1} out of 5\">\
                   <span class=\"wpc-blk-stars-on\">{filled}</span><span class=\"wpc-blk-stars-off\">{empty}</span>\
                   <span class=\"wpc-blk-rating-cnt\">({})</span>\
                 </div>",
                f64::from(p.rating_avg_x100) / 100.0,
                p.review_count,
            );
        }

        if show_price {
            let variations = variations_map.get(&p.id).map_or(&[][..], Vec::as_slice);
            let price_html = format_wc_product_price_html(p, variations, &settings);
            let _ = write!(
                out,
                "<div data-block-name=\"woocommerce/product-price\" data-font-size=\"small\" data-is-inherited=\"1\" style=\"margin-bottom:1rem\" class=\"wp-block-woocommerce-product-price\">\
                   <div class=\"wc-block-components-product-price wc-block-grid__product-price has-font-size has-small-font-size has-text-align-center\">{price_html}</div>\
                 </div>"
            );
        }

        if show_cta {
            let in_cart_qty: i32 = session
                .items
                .iter()
                .filter(|item| item.product_id == p.id && item.variation_id == 0)
                .map(|item| item.quantity)
                .sum();
            out.push_str(&render_wc_interactive_product_button(
                p,
                site_base,
                in_cart_qty,
                "align-center",
            ));
        }

        out.push_str("</li>");
    }
    out.push_str("</ul></div>");
    out.push_str(&interactivity_scripts);
    out
}

fn render_mini_cart_block<C: PluginHost>(cx: &mut C, _attrs: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');

    let cookies = cx.host_cookies();
    let cart_token = cx.host_request_header("cart-token");
    let (key, is_new) = resolve_session_key(cx, &cookies, cart_token.as_deref());
    let session = if is_new {
        CartSession::new(key)
    } else {
        load_session(cx, &key).unwrap_or_else(|_| CartSession::new(key))
    };
    let count: i32 = compute_cart_totals_with_context(cx, &session, &settings)
        .map(|b| b.totals.item_count)
        .unwrap_or_else(|_| session.items.iter().map(|i| i.quantity).sum());

    let (head_css, interactivity_scripts) =
        render_wc_block_assets_once(cx, &settings, Some(&session), Some(&[]));
    let button_html = render_wc_mini_cart_button(count);
    let drawer_html = {
        let flags = cx.hooks().state().get_mut::<CommerceBlockRenderFlags>();
        if flags.drawer_emitted {
            String::new()
        } else {
            flags.drawer_emitted = true;
            render_wc_mini_cart_drawer(site_base)
        }
    };

    format!(
        "{head_css}<style>{BLOCK_CSS}</style>\
         <div class=\"wpc-mc alignwide\">{button_html}</div>\
         {drawer_html}{interactivity_scripts}"
    )
}

fn render_featured_product_block<C: PluginHost>(cx: &mut C, attrs: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let prod = attr_i64(attrs, "productId")
        .or_else(|| attr_i64(attrs, "id"))
        .and_then(|id| get_product(cx, id).ok().flatten())
        .or_else(|| {
            attr_str(attrs, "slug").and_then(|s| get_product_by_slug(cx, &s).ok().flatten())
        })
        .or_else(|| {
            list_products(
                cx,
                &ProductFilter {
                    status: Some("publish".into()),
                    featured: Some(true),
                    per_page: 1,
                    ..Default::default()
                },
            )
            .ok()
            .and_then(|p| p.products.into_iter().next())
        });
    let Some(p) = prod else {
        return String::new();
    };
    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');
    let permalink = format!("{site_base}/product/{}/", p.slug);
    let cookies = cx.host_cookies();
    let cart_token = cx.host_request_header("cart-token");
    let (session_key, is_new) = resolve_session_key(cx, &cookies, cart_token.as_deref());
    let session = if is_new {
        CartSession::new(session_key)
    } else {
        load_session(cx, &session_key).unwrap_or_else(|_| CartSession::new(session_key))
    };
    let (head_css, interactivity_scripts) = render_wc_block_assets_once(
        cx,
        &settings,
        Some(&session),
        Some(std::slice::from_ref(&p)),
    );

    let cta = attr_str(attrs, "ctaText")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Shop now".into());
    let media = render_block_product_img(&p.image_url, &p.name, "wpc-blk-feat-img");
    let sale_badge = if p.is_on_sale() {
        render_wc_sale_badge_html()
    } else {
        ""
    };
    let variations = if p.product_type == ProductType::Variable {
        list_variations(cx, p.id).unwrap_or_default()
    } else {
        Vec::new()
    };
    let price_html = format_wc_product_price_html(&p, &variations, &settings);
    let in_cart_qty: i32 = session
        .items
        .iter()
        .filter(|item| item.product_id == p.id && item.variation_id == 0)
        .map(|item| item.quantity)
        .sum();

    let can_quick_add =
        p.is_in_stock() && matches!(p.product_type, ProductType::Simple | ProductType::Digital);
    let actions_html = if can_quick_add {
        let add_btn =
            render_wc_interactive_product_button(&p, site_base, in_cart_qty, "align-left");
        format!(
            "<div class=\"wpc-blk-feat-actions\">\
               {add_btn}\
               <div class=\"wp-block-button is-style-outline\">\
                 <a class=\"wp-block-button__link wp-element-button has-small-font-size\" href=\"{href}\">{cta}</a>\
               </div>\
             </div>",
            href = esc(&permalink),
            cta = esc(&cta),
        )
    } else {
        format!(
            "<div class=\"wpc-blk-feat-actions\">\
               <div class=\"wp-block-button\">\
                 <a class=\"wp-block-button__link wp-element-button has-small-font-size\" href=\"{href}\">{cta}</a>\
               </div>\
             </div>",
            href = esc(&permalink),
            cta = esc(&cta),
        )
    };

    format!(
        "{head_css}<style>{BLOCK_CSS}</style>\
         <section class=\"wp-block-woocommerce-featured-product wpc-blk-featured alignwide\" \
           data-wp-interactive=\"woocommerce/product-collection\" \
           data-wp-context='woocommerce/products::{{\"productId\":{id},\"variationId\":null}}'>\
           <div data-block-name=\"woocommerce/product-image\" data-image-sizing=\"thumbnail\" data-is-inherited=\"1\" data-show-sale-badge=\"false\" class=\"wc-block-components-product-image wc-block-components-product-image--aspect-ratio-1-1 wp-block-woocommerce-product-image wpc-blk-feat-media\">\
             <a href=\"{href}\" data-wp-on--click=\"woocommerce/product-collection::actions.viewProduct\">\
               {media}\
               <div class=\"wc-block-components-product-image__inner-container\">{sale_badge}</div>\
             </a>\
           </div>\
           <div class=\"wpc-blk-feat-inner\">\
             <span class=\"wpc-blk-kicker\">Featured Product</span>\
             <h2 class=\"wp-block-post-title\"><a href=\"{href}\" data-wp-on--click=\"woocommerce/product-collection::actions.viewProduct\">{name}</a></h2>\
             <p>{desc}</p>\
             <div class=\"wpc-blk-feat-price wc-block-components-product-price\">{price_html}</div>\
             {actions_html}\
           </div>\
         </section>{interactivity_scripts}",
        id = p.id,
        href = esc(&permalink),
        name = esc(&p.name),
        desc = esc(&p.short_description),
    )
}

fn render_featured_category_block<C: PluginHost>(cx: &mut C, attrs: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let categories = list_categories(cx).unwrap_or_default();
    let cat: Option<ProductCategory> = attr_i64(attrs, "categoryId")
        .or_else(|| attr_i64(attrs, "id"))
        .and_then(|id| categories.iter().find(|c| c.id == id).cloned())
        .or_else(|| {
            attr_str(attrs, "slug")
                .or_else(|| attr_str(attrs, "category"))
                .filter(|s| !s.trim().is_empty())
                .and_then(|slug| categories.iter().find(|c| c.slug == slug).cloned())
        })
        .or_else(|| categories.iter().find(|c| c.count > 0).cloned())
        .or_else(|| categories.into_iter().next());

    let Some(cat) = cat else {
        return format!(
            "<style>{BLOCK_CSS}</style>\
             <section class=\"wp-block-woocommerce-featured-category wpc-blk-feat-cat\">\
               <p class=\"wpc-blk-empty\">No product categories available.</p>\
             </section>"
        );
    };

    let cta = attr_str(attrs, "ctaText")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Shop now".into());
    let media = render_block_product_img(&cat.image_url, &cat.name, "wpc-blk-feat-img");
    let desc = if cat.description.trim().is_empty() {
        format!("Explore curated essentials in {}.", cat.name)
    } else {
        cat.description.clone()
    };
    let count_word = if cat.count == 1 {
        "product"
    } else {
        "products"
    };

    format!(
        "<style>{BLOCK_CSS}</style>\
         <section class=\"wp-block-woocommerce-featured-category wpc-blk-featured wpc-blk-feat-cat alignwide\">\
           <a class=\"wpc-blk-feat-media\" href=\"/product-category/{slug}/\">{media}</a>\
           <div class=\"wpc-blk-feat-inner\">\
             <span class=\"wpc-blk-kicker\">Featured Category</span>\
             <h2><a href=\"/product-category/{slug}/\">{name}</a></h2>\
             <p>{desc}</p>\
             <div class=\"wpc-blk-cat-meta\">{count} {count_word}</div>\
             <a class=\"wpc-blk-btn\" href=\"/product-category/{slug}/\">{cta}</a>\
           </div>\
         </section>",
        slug = esc(&cat.slug),
        name = esc(&cat.name),
        desc = esc(&desc),
        count = cat.count,
        cta = esc(&cta),
    )
}

fn render_product_categories_block<C: PluginHost>(cx: &mut C, attrs: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let is_dropdown = attr_bool(attrs, "isDropdown", false);
    let show_count = attr_bool(attrs, "showCount", true);
    let show_empty = attr_bool(attrs, "showEmpty", true);
    let heading = attr_str(attrs, "heading").filter(|s| !s.trim().is_empty());

    let mut categories = list_categories(cx).unwrap_or_default();
    if !show_empty {
        categories.retain(|c| c.count > 0);
    }

    let mut out = format!(
        "<style>{BLOCK_CSS}</style>\
         <div class=\"wp-block-woocommerce-product-categories wpc-blk-cats\">"
    );
    if let Some(title) = heading {
        let _ = write!(
            out,
            "<h3 class=\"wpc-blk-filter-title\">{}</h3>",
            esc(&title)
        );
    }
    if categories.is_empty() {
        out.push_str("<p class=\"wpc-blk-empty\">No product categories found.</p></div>");
        return out;
    }

    if is_dropdown {
        out.push_str(
            "<div class=\"wc-block-product-categories-dropdown wpc-blk-cat-dropdown-wrap\">\
             <select class=\"wpc-blk-cat-select\" aria-label=\"Product categories\" \
               onchange=\"if(this.value)window.location.href=this.value\">\
               <option value=\"\">Select a category</option>",
        );
        for cat in &categories {
            let count_suffix = if show_count {
                format!(" ({})", cat.count)
            } else {
                String::new()
            };
            let _ = write!(
                out,
                "<option value=\"/product-category/{}/\">{}{}</option>",
                esc(&cat.slug),
                esc(&cat.name),
                esc(&count_suffix),
            );
        }
        out.push_str("</select></div>");
    } else {
        out.push_str("<ul class=\"wc-block-product-categories-list wpc-blk-cat-list\">");
        for cat in &categories {
            let count_html = if show_count {
                format!("<span class=\"wpc-blk-count\">{}</span>", cat.count)
            } else {
                String::new()
            };
            let _ = write!(
                out,
                "<li class=\"wc-block-product-categories-list-item\">\
                   <a href=\"/product-category/{}/\">\
                     <span class=\"wpc-blk-cat-name\">{}</span>{count_html}\
                   </a>\
                 </li>",
                esc(&cat.slug),
                esc(&cat.name),
            );
        }
        out.push_str("</ul>");
    }

    out.push_str("</div>");
    out
}

fn render_breadcrumbs_block<C: PluginHost>(cx: &mut C, attrs: &PhpArray) -> String {
    let category_slug = attr_str(attrs, "category").filter(|s| !s.trim().is_empty());
    let current = attr_str(attrs, "current").filter(|s| !s.trim().is_empty());

    let resolved_cat = category_slug.and_then(|slug| {
        if ensure_schema(cx).is_err() {
            return None;
        }
        list_categories(cx)
            .ok()
            .and_then(|cats| cats.into_iter().find(|c| c.slug == slug))
    });

    let owned_cat_url = resolved_cat
        .as_ref()
        .map(|c| format!("/product-category/{}/", c.slug));
    let mut crumbs: Vec<(&str, Option<&str>)> = vec![("Home", Some("/"))];
    if let Some(ref cat) = resolved_cat {
        crumbs.push(("Shop", Some("/shop/")));
        if let Some(ref cur) = current {
            crumbs.push((cat.name.as_str(), owned_cat_url.as_deref()));
            crumbs.push((cur.as_str(), None));
        } else {
            crumbs.push((cat.name.as_str(), None));
        }
    } else if let Some(ref cur) = current {
        crumbs.push(("Shop", Some("/shop/")));
        crumbs.push((cur.as_str(), None));
    } else {
        crumbs.push(("Shop", None));
    }

    format!(
        "<style>{BLOCK_CSS}</style>\
         <div class=\"wp-block-woocommerce-breadcrumbs woocommerce-breadcrumb wpc-blk-breadcrumbs\">{}</div>",
        render_breadcrumbs_html(&crumbs)
    )
}

fn render_product_search_block(attrs: &PhpArray) -> String {
    let label = attr_str(attrs, "label")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Search products".into());
    let placeholder = attr_str(attrs, "placeholder")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Search products…".into());
    let has_label = attr_bool(attrs, "hasLabel", true);
    let label_cls = if has_label {
        "wc-block-product-search__label wpc-blk-search-label"
    } else {
        "wc-block-product-search__label wpc-blk-sr-only"
    };
    let search_svg = "<svg width=\"15\" height=\"15\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><circle cx=\"11\" cy=\"11\" r=\"8\"/><path d=\"m21 21-4.3-4.3\"/></svg>";

    format!(
        "<style>{BLOCK_CSS}</style>\
         <div class=\"wp-block-woocommerce-product-search wc-block-product-search wpc-blk-search\">\
           <form class=\"wc-block-product-search__fields wpc-blk-search-form\" role=\"search\" method=\"get\" action=\"/shop/\">\
             <label class=\"{label_cls}\" for=\"wpc-blk-search-input\">{}</label>\
             <div class=\"wpc-blk-search-row\">\
               <input id=\"wpc-blk-search-input\" class=\"wc-block-product-search__field wpc-blk-search-input\" type=\"search\" name=\"s\" placeholder=\"{}\" aria-label=\"{}\">\
               <button type=\"submit\" class=\"wc-block-product-search__button wpc-blk-btn wpc-blk-search-btn\" aria-label=\"Search\">{search_svg}<span>Search</span></button>\
             </div>\
           </form>\
         </div>",
        esc(&label),
        esc(&placeholder),
        esc(&label),
    )
}

fn render_customer_account_block<C: PluginHost>(cx: &mut C, attrs: &PhpArray) -> String {
    let logged_in = cx.host_current_user_id() > 0;
    let label = if logged_in { "My Account" } else { "Log in" };
    let style = attr_str(attrs, "displayStyle")
        .unwrap_or_else(|| "icon_and_text".into())
        .trim()
        .to_ascii_lowercase();
    let show_icon = style != "text_only";
    let show_text = style != "icon_only";

    let user_svg = "<svg width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.85\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2\"/><circle cx=\"12\" cy=\"7\" r=\"4\"/></svg>";
    let icon_html = if show_icon {
        format!("<span class=\"wpc-blk-account-icon\" aria-hidden=\"true\">{user_svg}</span>")
    } else {
        String::new()
    };
    let text_html = if show_text {
        format!("<span class=\"wpc-blk-account-label\">{label}</span>")
    } else {
        String::new()
    };

    format!(
        "<style>{BLOCK_CSS}</style>\
         <div class=\"wp-block-woocommerce-customer-account wc-block-customer-account wpc-blk-account\">\
           <a class=\"wpc-blk-account-link\" href=\"/my-account/\" aria-label=\"{label}\">{icon_html}{text_html}</a>\
         </div>"
    )
}

fn render_price_filter_block<C: PluginHost>(cx: &mut C, attrs: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let info = currency_info(&settings.currency);
    let heading = attr_str(attrs, "heading")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Filter by price".into());

    let p = cx.host_table_prefix();
    let rows = cx
        .host_db_query(&format!(
            "SELECT MIN(COALESCE(sale_price_cents, regular_price_cents)) AS min_c, \
                    MAX(COALESCE(sale_price_cents, regular_price_cents)) AS max_c \
             FROM {p}wc_products WHERE status = 'publish'"
        ))
        .unwrap_or_default();
    let min_cents = rows
        .first()
        .and_then(|r| row_i64(r, "min_c"))
        .unwrap_or(0)
        .max(0);
    let max_cents = rows
        .first()
        .and_then(|r| row_i64(r, "max_c"))
        .unwrap_or(10_000)
        .max(min_cents);

    let scale = 10_i64.pow(u32::from(info.minor_units));
    let min_whole = min_cents / scale;
    let max_whole = (max_cents.saturating_add(scale - 1)) / scale;

    format!(
        "<style>{BLOCK_CSS}</style>\
         <div class=\"wp-block-woocommerce-price-filter wc-block-price-filter wpc-blk-filter\">\
           <h3 class=\"wpc-blk-filter-title\">{heading}</h3>\
           <div class=\"wpc-blk-price-range-meta\">Range: <span>{min_fmt}</span> &ndash; <span>{max_fmt}</span></div>\
           <form class=\"wpc-blk-price-form\" method=\"get\" action=\"/shop/\">\
             <div class=\"wpc-blk-price-inputs\">\
               <label class=\"wpc-blk-price-field\">\
                 <span>Min ({sym})</span>\
                 <input type=\"number\" name=\"min_price\" min=\"{min_whole}\" max=\"{max_whole}\" step=\"1\" value=\"{min_whole}\" aria-label=\"Minimum price\">\
               </label>\
               <label class=\"wpc-blk-price-field\">\
                 <span>Max ({sym})</span>\
                 <input type=\"number\" name=\"max_price\" min=\"{min_whole}\" max=\"{max_whole}\" step=\"1\" value=\"{max_whole}\" aria-label=\"Maximum price\">\
               </label>\
             </div>\
             <button type=\"submit\" class=\"wpc-blk-btn wpc-blk-filter-submit\">Apply</button>\
           </form>\
         </div>",
        heading = esc(&heading),
        min_fmt = esc(&settings.format_price(min_cents)),
        max_fmt = esc(&settings.format_price(max_cents)),
        sym = esc(info.symbol),
    )
}

fn render_stock_filter_block<C: PluginHost>(cx: &mut C, attrs: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let heading = attr_str(attrs, "heading")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Filter by stock status".into());
    let show_counts = attr_bool(attrs, "showCounts", true);

    let p = cx.host_table_prefix();
    let rows = cx
        .host_db_query(&format!(
            "SELECT \
               SUM(CASE WHEN stock_status = 'outofstock' OR (manage_stock = 1 AND stock_quantity <= 0 AND backorders = 'no') THEN 1 ELSE 0 END) AS out_cnt, \
               SUM(CASE WHEN stock_status = 'onbackorder' OR (stock_status != 'outofstock' AND manage_stock = 1 AND stock_quantity <= 0 AND backorders != 'no') THEN 1 ELSE 0 END) AS back_cnt, \
               SUM(CASE WHEN stock_status != 'outofstock' AND stock_status != 'onbackorder' AND NOT (manage_stock = 1 AND stock_quantity <= 0) THEN 1 ELSE 0 END) AS in_cnt \
             FROM {p}wc_products WHERE status = 'publish'"
        ))
        .unwrap_or_default();

    let in_cnt = rows.first().and_then(|r| row_i64(r, "in_cnt")).unwrap_or(0);
    let out_cnt = rows
        .first()
        .and_then(|r| row_i64(r, "out_cnt"))
        .unwrap_or(0);
    let back_cnt = rows
        .first()
        .and_then(|r| row_i64(r, "back_cnt"))
        .unwrap_or(0);

    let options = [
        ("instock", "In stock", in_cnt),
        ("outofstock", "Out of stock", out_cnt),
        ("onbackorder", "On backorder", back_cnt),
    ];

    let mut out = format!(
        "<style>{BLOCK_CSS}</style>\
         <div class=\"wp-block-woocommerce-stock-filter wc-block-stock-filter wpc-blk-filter\">\
           <h3 class=\"wpc-blk-filter-title\">{}</h3>\
           <ul class=\"wpc-blk-filter-list\">",
        esc(&heading)
    );
    for (slug, label, cnt) in options {
        let count_html = if show_counts {
            format!("<span class=\"wpc-blk-count\">{cnt}</span>")
        } else {
            String::new()
        };
        let _ = write!(
            out,
            "<li><a class=\"wpc-blk-filter-link\" href=\"/shop/?stock_status={slug}\">\
               <span>{label}</span>{count_html}\
             </a></li>"
        );
    }
    out.push_str("</ul></div>");
    out
}

fn render_attribute_filter_block<C: PluginHost>(cx: &mut C, attrs: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let heading = attr_str(attrs, "heading")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Filter by attribute".into());
    let filter_attr_id = attr_i64(attrs, "attributeId");
    let filter_attr_slug = attr_str(attrs, "attribute")
        .or_else(|| attr_str(attrs, "slug"))
        .filter(|s| !s.trim().is_empty());

    struct AttributeFilterGroup {
        name: String,
        slug: String,
        terms: Vec<(String, String)>,
    }

    let mut groups: Vec<AttributeFilterGroup> = Vec::new();
    if let Ok(global_attrs) = list_attributes(cx) {
        for ga in global_attrs {
            if let Some(id) = filter_attr_id
                && ga.id != id
            {
                continue;
            }
            if let Some(ref slug) = filter_attr_slug
                && !ga.slug.eq_ignore_ascii_case(slug)
                && !ga.name.eq_ignore_ascii_case(slug)
            {
                continue;
            }
            let terms = list_attribute_terms(cx, ga.id).unwrap_or_default();
            if !terms.is_empty() {
                let term_pairs = terms
                    .into_iter()
                    .map(|t| (t.name, t.slug))
                    .collect::<Vec<_>>();
                groups.push(AttributeFilterGroup {
                    name: ga.name,
                    slug: ga.slug,
                    terms: term_pairs,
                });
            }
        }
    }

    // Fallback to product-level attributes if no global attributes/terms are configured.
    if groups.is_empty() {
        let products = list_products(
            cx,
            &ProductFilter {
                status: Some("publish".into()),
                page: 1,
                per_page: 100,
                ..Default::default()
            },
        )
        .map(|p| p.products)
        .unwrap_or_default();
        let mut by_name: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for prod in products {
            for pa in prod.attributes {
                let name = pa.name.trim();
                if name.is_empty() {
                    continue;
                }
                if let Some(ref wanted) = filter_attr_slug
                    && !name.eq_ignore_ascii_case(wanted)
                    && !slugify(name).eq_ignore_ascii_case(wanted)
                {
                    continue;
                }
                let entry = by_name.entry(name.to_owned()).or_default();
                for opt in pa.options {
                    let trimmed = opt.trim();
                    if !trimmed.is_empty() {
                        entry.insert(trimmed.to_owned());
                    }
                }
            }
        }
        for (name, opts) in by_name {
            if !opts.is_empty() {
                let attr_slug = slugify(&name);
                let term_pairs = opts
                    .into_iter()
                    .map(|opt| {
                        let tslug = slugify(&opt);
                        (opt, tslug)
                    })
                    .collect();
                groups.push(AttributeFilterGroup {
                    name,
                    slug: attr_slug,
                    terms: term_pairs,
                });
            }
        }
    }

    let mut out = format!(
        "<style>{BLOCK_CSS}</style>\
         <div class=\"wp-block-woocommerce-attribute-filter wc-block-attribute-filter wpc-blk-filter\">\
           <h3 class=\"wpc-blk-filter-title\">{}</h3>",
        esc(&heading)
    );
    if groups.is_empty() {
        out.push_str("<p class=\"wpc-blk-empty\">No product attributes available.</p></div>");
        return out;
    }

    for group in &groups {
        let _ = write!(
            out,
            "<div class=\"wpc-blk-attr-group\">\
               <div class=\"wpc-blk-attr-name\">{}</div>\
               <div class=\"wpc-blk-chips\">",
            esc(&group.name)
        );
        let enc_attr = url_encode_param(&group.slug);
        for (term_name, term_slug) in &group.terms {
            let enc_term = url_encode_param(term_slug);
            let _ = write!(
                out,
                "<a class=\"wpc-blk-chip\" href=\"/shop/?filter_{enc_attr}={enc_term}\">{}</a>",
                esc(term_name)
            );
        }
        out.push_str("</div></div>");
    }
    out.push_str("</div>");
    out
}

fn render_rating_filter_block<C: PluginHost>(cx: &mut C, attrs: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let heading = attr_str(attrs, "heading")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Filter by rating".into());
    let show_counts = attr_bool(attrs, "showCounts", true);

    let p = cx.host_table_prefix();
    let rows = cx
        .host_db_query(&format!(
            "SELECT rating, COUNT(*) AS cnt \
             FROM {p}wc_product_reviews \
             WHERE status = 'approved' \
             GROUP BY rating"
        ))
        .unwrap_or_default();

    let mut counts = [0i64; 6];
    for r in &rows {
        let star = row_i64(r, "rating").unwrap_or(0);
        if (1..=5).contains(&star) {
            counts[star as usize] = row_i64(r, "cnt").unwrap_or(0);
        }
    }

    let mut out = format!(
        "<style>{BLOCK_CSS}</style>\
         <div class=\"wp-block-woocommerce-rating-filter wc-block-rating-filter wpc-blk-filter\">\
           <h3 class=\"wpc-blk-filter-title\">{}</h3>\
           <ul class=\"wpc-blk-filter-list\">",
        esc(&heading)
    );
    for star in (1..=5).rev() {
        let filled = "&#9733;".repeat(star);
        let empty = "&#9734;".repeat(5 - star);
        let cnt = counts[star];
        let count_html = if show_counts {
            format!("<span class=\"wpc-blk-count\">({cnt})</span>")
        } else {
            String::new()
        };
        let _ = write!(
            out,
            "<li><a class=\"wpc-blk-filter-link wpc-blk-rating-row\" href=\"/shop/?rating_filter={star}\" aria-label=\"Rated {star} out of 5\">\
               <span class=\"wpc-blk-stars\" aria-hidden=\"true\">\
                 <span class=\"wpc-blk-stars-on\">{filled}</span><span class=\"wpc-blk-stars-off\">{empty}</span>\
               </span>\
               {count_html}\
             </a></li>"
        );
    }
    out.push_str("</ul></div>");
    out
}

fn render_active_filters_block(attrs: &PhpArray) -> String {
    let heading = attr_str(attrs, "heading")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Active filters".into());

    format!(
        "<style>{BLOCK_CSS}</style>\
         <div class=\"wp-block-woocommerce-active-filters wc-block-active-filters wpc-blk-filter wpc-blk-active-filters\">\
           <div class=\"wpc-blk-active-head\">\
             <h3 class=\"wpc-blk-filter-title\">{heading}</h3>\
             <a class=\"wpc-blk-reset-link\" href=\"/shop/\">Reset</a>\
           </div>\
           <div class=\"wpc-blk-chips wpc-blk-active-chips\" data-wpc-active-filters=\"1\">\
             <span class=\"wpc-blk-empty\">No active filters.</span>\
           </div>\
           <script>(function(){{var qs=new URLSearchParams(window.location.search);var chips=[];qs.forEach(function(v,k){{if(!v)return;if(k==='s'||k==='min_price'||k==='max_price'||k==='stock_status'||k==='rating_filter'||k.indexOf('filter_')===0){{chips.push([k,v]);}}}});if(!chips.length)return;document.querySelectorAll('[data-wpc-active-filters]').forEach(function(el){{el.innerHTML='';chips.forEach(function(pair){{var next=new URLSearchParams(window.location.search);next.delete(pair[0]);var a=document.createElement('a');a.className='wpc-blk-chip is-active';a.href='/shop/'+(next.toString()?'?'+next.toString():'');a.textContent=pair[0].replace(/^filter_/,'').replace(/_/g,' ')+': '+pair[1]+' \\u00d7';el.appendChild(a);}});}});}})();</script>\
         </div>",
        heading = esc(&heading),
    )
}

fn render_store_notices_block(attrs: &PhpArray) -> String {
    let text = attr_str(attrs, "text").filter(|s| !s.trim().is_empty());
    let notice_type = attr_str(attrs, "type")
        .unwrap_or_else(|| "info".into())
        .trim()
        .to_ascii_lowercase();
    let (wc_cls, tone_cls) = match notice_type.as_str() {
        "success" | "message" => ("woocommerce-message", "is-success"),
        "error" => ("woocommerce-error", "is-error"),
        _ => ("woocommerce-info", "is-info"),
    };

    let inner = match text {
        Some(msg) => format!(
            "<div class=\"{wc_cls} wpc-blk-notice {tone_cls}\">{}</div>",
            esc(&msg)
        ),
        None => String::new(),
    };

    format!(
        "<style>{BLOCK_CSS}</style>\
         <div class=\"wp-block-woocommerce-store-notices woocommerce-notices-wrapper wpc-blk-notices\" role=\"status\" aria-live=\"polite\">{inner}</div>"
    )
}

const BLOCK_CSS: &str = r#"
.wc-block-product-template.wc-block-product-template__responsive{display:grid!important;grid-template-columns:repeat(3,minmax(0,1fr))!important;gap:1.25rem!important;list-style:none!important;margin:0 0 2rem!important;padding:0!important;width:100%!important}
.wc-block-product-template__responsive.columns-1{grid-template-columns:1fr!important}
.wc-block-product-template__responsive.columns-2{grid-template-columns:repeat(2,minmax(0,1fr))!important}
.wc-block-product-template__responsive.columns-4{grid-template-columns:repeat(4,minmax(0,1fr))!important}
.wc-block-product-template li.wc-block-product{width:100%!important;max-width:none!important;margin:0!important;float:none!important;text-align:center;display:flex;flex-direction:column;align-items:center}
.wc-block-product-template .wc-block-components-product-image,.wc-block-product-template .wc-block-components-product-image a,.wc-block-product-template .wc-block-components-product-image img{width:100%!important;height:auto!important;aspect-ratio:1/1!important;object-fit:cover!important;display:block}
.wc-block-product-template .wc-block-components-product-image{position:relative;margin-bottom:0.75rem}
.wc-block-product-template .wp-block-post-title{font-size:1rem;font-weight:500;margin:0 0 0.35rem;line-height:1.4}
.wc-block-product-template .wp-block-post-title a{text-decoration:none;color:inherit}
.wc-block-product-template .wc-block-components-product-price{font-size:0.95rem;margin:0 0 0.75rem;display:block}
.wp-block-woocommerce-product-button .wp-block-button__link.wc-block-components-product-button__button{border-radius:9999px;padding:0.75rem 1.75rem;min-width:116px;white-space:nowrap;font-weight:500}
.wp-block-woocommerce-product-button a.added_to_cart{display:inline-block;margin-top:0.5rem;text-decoration:underline;color:inherit;font-size:0.875rem}
@media(max-width:782px){.wc-block-product-template.wc-block-product-template__responsive{grid-template-columns:repeat(2,minmax(0,1fr))!important}}
.wpc-blk-card-rating{display:flex;align-items:center;justify-content:center;gap:4px;font-size:.82rem;margin:.25rem 0 .4rem}
.wpc-blk-stars-on{color:#111111;letter-spacing:1px}
.wpc-blk-stars-off{color:#d4d4d8;letter-spacing:1px}
.wpc-blk-rating-cnt{font-size:.78rem;opacity:.65}
.wpc-blk-btn{display:inline-flex;align-items:center;justify-content:center;gap:6px;margin-top:auto;padding:.65rem 1.5rem;border-radius:9999px;background:var(--wp--preset--color--contrast,#111111);color:var(--wp--preset--color--base,#ffffff);text-align:center;text-decoration:none;font-weight:500;font-size:.9rem;border:0;cursor:pointer;font-family:inherit;transition:background .15s}
.wpc-blk-btn:hover{background:#333333;color:#ffffff}
.wpc-blk-btn.secondary{background:#ffffff;color:var(--wp--preset--color--contrast,#111111);border:1px solid #111111}
.wpc-blk-btn.secondary:hover{background:#f5f5f5}
.wpc-blk-btn.disabled{opacity:.45;pointer-events:none}
.wpc-blk-empty{opacity:.7;margin:.5rem 0;font-size:.9rem}
.wpc-blk-sr-only{position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border:0}
.wpc-mc{display:flex;justify-content:flex-end;margin:0.5rem auto}
.wpc-blk-featured{display:grid;grid-template-columns:minmax(220px,420px) 1fr;gap:2.5rem;align-items:center;border-radius:0;padding:0;border:0;background:transparent;margin:2rem auto}
.wpc-blk-feat-media{position:relative;display:block;aspect-ratio:1/1;border-radius:0;overflow:hidden;background:#f6f6f6;border:0}
.wpc-blk-feat-img{width:100%;height:100%;object-fit:cover;display:block;transition:transform .25s ease}
.wpc-blk-feat-media:hover .wpc-blk-feat-img{transform:scale(1.03)}
.wpc-blk-feat-inner h2{margin:.4rem 0 .6rem;font-size:1.65rem;line-height:1.2}
.wpc-blk-feat-inner h2 a{text-decoration:none;color:inherit}
.wpc-blk-feat-inner p{margin:0;color:var(--wp--preset--color--accent-4,#686868);line-height:1.6}
.wpc-blk-kicker{font-size:.74rem;text-transform:uppercase;letter-spacing:.08em;font-weight:700;opacity:.6}
.wpc-blk-feat-price{font-size:1.15rem;margin:14px 0 18px;font-variant-numeric:tabular-nums}
.wpc-blk-feat-price del{opacity:.55;font-weight:400;margin-right:8px}
.wpc-blk-feat-price ins{text-decoration:none}
.wpc-blk-feat-actions{display:flex;flex-wrap:wrap;align-items:flex-start;gap:.75rem}
.wpc-blk-feat-actions .wp-block-woocommerce-product-button{margin-bottom:0!important}
.wpc-blk-feat-actions .wp-block-button.is-style-outline .wp-block-button__link{background-color:transparent;color:var(--wp--preset--color--contrast,#111111);border:1px solid currentColor}
.wpc-blk-feat-actions .wp-block-button.is-style-outline .wp-block-button__link:hover{background-color:var(--wp--preset--color--contrast,#111111);color:var(--wp--preset--color--base,#ffffff);border-color:var(--wp--preset--color--contrast,#111111)}
.wpc-blk-cat-meta{display:inline-block;margin:12px 0 18px;padding:4px 10px;border-radius:999px;background:#ffffff;border:1px solid #e5e5e5;font-size:.8rem;font-weight:600}
.wpc-blk-cats{margin:1.25rem 0}
.wpc-blk-cat-list{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:4px}
.wpc-blk-cat-list a{display:flex;justify-content:space-between;align-items:center;padding:8px 10px;border-radius:6px;text-decoration:none;color:inherit;font-size:.92rem;transition:background .15s}
.wpc-blk-cat-list a:hover{background:#f5f5f3}
.wpc-blk-cat-select{width:100%;max-width:320px;padding:9px 12px;border:1px solid #d4d4d8;border-radius:6px;background:#fff;color:inherit;font:inherit;font-size:.9rem}
.wpc-blk-count{font-size:.78rem;opacity:.68;font-variant-numeric:tabular-nums}
.wpc-blk-breadcrumbs{margin:.75rem 0;font-size:.86rem;color:#6b7280}
.wpc-blk-breadcrumbs a{color:inherit;text-decoration:none}
.wpc-blk-breadcrumbs a:hover{text-decoration:underline}
.wpc-blk-search{margin:1rem 0}
.wpc-blk-search-label{display:block;font-size:.85rem;font-weight:600;margin-bottom:6px}
.wpc-blk-search-row{display:flex;gap:8px;max-width:480px}
.wpc-blk-search-input{flex:1;min-width:0;padding:9px 12px;border:1px solid #d4d4d8;border-radius:4px;font:inherit;font-size:.9rem;background:#fff;color:inherit}
.wpc-blk-search-btn{margin-top:0;white-space:nowrap}
.wpc-blk-account{display:inline-flex;align-items:center;margin:.5rem 0}
.wpc-blk-account-link{display:inline-flex;align-items:center;gap:7px;padding:6px 12px;border-radius:999px;border:1px solid #e5e5e5;background:#fff;color:inherit;text-decoration:none;font-size:.86rem;font-weight:600;transition:border-color .15s}
.wpc-blk-account-link:hover{border-color:#9ca3af}
.wpc-blk-account-icon{display:inline-flex;align-items:center}
.wpc-blk-filter{margin:1.25rem 0;padding:1rem 1.1rem;border:1px solid #eaeaea;border-radius:8px;background:#fff}
.wpc-blk-filter-title{margin:0 0 10px;font-size:.95rem;font-weight:700}
.wpc-blk-filter-list{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:4px}
.wpc-blk-filter-link{display:flex;justify-content:space-between;align-items:center;padding:6px 8px;border-radius:5px;text-decoration:none;color:inherit;font-size:.88rem;transition:background .15s}
.wpc-blk-filter-link:hover{background:#f5f5f3}
.wpc-blk-price-range-meta{font-size:.82rem;opacity:.7;margin-bottom:10px;font-variant-numeric:tabular-nums}
.wpc-blk-price-inputs{display:grid;grid-template-columns:1fr 1fr;gap:8px;margin-bottom:10px}
.wpc-blk-price-field{display:flex;flex-direction:column;gap:4px;font-size:.78rem;font-weight:600}
.wpc-blk-price-field input{padding:7px 9px;border:1px solid #d4d4d8;border-radius:4px;font:inherit;font-size:.88rem;font-variant-numeric:tabular-nums}
.wpc-blk-filter-submit{width:100%;margin-top:0}
.wpc-blk-attr-group{margin-bottom:10px}
.wpc-blk-attr-group:last-child{margin-bottom:0}
.wpc-blk-attr-name{font-size:.8rem;font-weight:600;opacity:.72;margin-bottom:6px}
.wpc-blk-chips{display:flex;flex-wrap:wrap;gap:6px}
.wpc-blk-chip{display:inline-flex;align-items:center;padding:4px 10px;border-radius:999px;border:1px solid #d4d4d8;background:#fafaf8;color:inherit;text-decoration:none;font-size:.82rem;font-weight:500;transition:background .15s,border-color .15s}
.wpc-blk-chip:hover,.wpc-blk-chip.is-active{background:var(--wp--preset--color--contrast,#111111);color:var(--wp--preset--color--base,#ffffff);border-color:var(--wp--preset--color--contrast,#111111)}
.wpc-blk-stars{display:inline-flex;align-items:center;font-size:.95rem}
.wpc-blk-active-head{display:flex;justify-content:space-between;align-items:center;margin-bottom:8px}
.wpc-blk-active-head .wpc-blk-filter-title{margin:0}
.wpc-blk-reset-link{font-size:.82rem;color:inherit;opacity:.75;text-decoration:underline;text-underline-offset:2px}
.wpc-blk-reset-link:hover{opacity:1}
.wpc-blk-notices{margin:1rem 0}
.wpc-blk-notice{padding:12px 16px;border-radius:6px;border:1px solid #e5e5e5;background:#f8fafc;font-size:.9rem;line-height:1.45}
.wpc-blk-notice.is-success{border-color:#bbf7d0;background:#f0fdf4;color:#166534}
.wpc-blk-notice.is-error{border-color:#fecaca;background:#fef2f2;color:#991b1b}
@media(max-width:760px){.wpc-blk-featured{grid-template-columns:1fr;gap:1.25rem}}
@media(max-width:480px){.wpc-blk-search-row{flex-direction:column}}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cart::{SESSION_COOKIE_NAME, add_to_cart, load_session};
    use crate::catalog::{
        Product, ProductAttribute, ProductReview, ProductVariation, create_category,
        create_product, create_review, create_variation, increment_total_sales,
        set_product_categories,
    };
    use crate::tags_attrs::{
        AttributeTerm, GlobalAttribute, create_attribute, create_attribute_term,
    };
    use std::collections::HashMap;
    use wprs_formatting::{
        entities::EntityTables,
        escaping::EscapeContext,
        kses::{KsesContext, KsesState},
        protocols::{ProtocolContext, ProtocolState},
        url::UrlContext,
        utf8::Utf8Context,
    };
    use wprs_hooks::{HookContext, Hooks};
    use wprs_options::{Flags, OptionError, OptionsContext, OptionsWriteContext, Rows};
    use wprs_sdk::cache::ObjectCache;
    use wprs_sdk::{ExtensionContext, ExtensionRegistry, SharedStateMap};

    struct BlockTestCtx {
        conn: rusqlite::Connection,
        hooks: Hooks<Self>,
        ext: ExtensionRegistry<Self>,
        cache: ObjectCache,
        entities: EntityTables,
        utf8_charset: Option<bool>,
        protocols: ProtocolState,
        kses: KsesState<OptionError>,
        options: HashMap<Vec<u8>, Vec<u8>>,
        shared_state: SharedStateMap,
        current_user: u64,
        cookies: Vec<(String, String)>,
    }

    impl BlockTestCtx {
        fn new() -> Self {
            Self {
                conn: rusqlite::Connection::open_in_memory().expect("in-memory sqlite"),
                hooks: Hooks::default(),
                ext: ExtensionRegistry::new(),
                cache: ObjectCache::default(),
                entities: EntityTables::default(),
                utf8_charset: Some(true),
                protocols: ProtocolState::default(),
                kses: KsesState::default(),
                options: HashMap::new(),
                shared_state: SharedStateMap::new(),
                current_user: 0,
                cookies: Vec::new(),
            }
        }

        fn render_block(&mut self, name: &str, attrs: &PhpArray) -> String {
            let reg = self
                .extensions_ref()
                .find_dynamic_block(name)
                .unwrap_or_else(|| panic!("block `{name}` should be registered"));
            (reg.render)(self, attrs, b"")
        }
    }

    impl ExtensionContext for BlockTestCtx {
        fn extensions(&mut self) -> &mut ExtensionRegistry<Self> {
            &mut self.ext
        }
        fn extensions_ref(&self) -> &ExtensionRegistry<Self> {
            &self.ext
        }
    }

    impl HookContext for BlockTestCtx {
        fn hooks(&mut self) -> &mut Hooks<Self> {
            &mut self.hooks
        }
    }

    impl Utf8Context for BlockTestCtx {
        type Error = OptionError;
        fn blog_charset(&mut self) -> Result<Value, Self::Error> {
            Ok(Value::String(b"UTF-8".to_vec()))
        }
        fn cached_utf8_charset(&mut self) -> &mut Option<bool> {
            &mut self.utf8_charset
        }
    }

    impl EscapeContext for BlockTestCtx {
        fn entity_tables(&self) -> &EntityTables {
            &self.entities
        }
    }

    impl ProtocolContext for BlockTestCtx {
        fn protocol_state(&mut self) -> &mut ProtocolState {
            &mut self.protocols
        }
    }

    impl UrlContext for BlockTestCtx {
        fn url_entity_tables(&self) -> &EntityTables {
            &self.entities
        }
    }

    impl KsesContext for BlockTestCtx {
        fn kses_state(&mut self) -> &mut KsesState<Self::Error> {
            &mut self.kses
        }
    }

    impl wprs_formatting::OptionSanitizeContext for BlockTestCtx {}

    impl OptionsContext for BlockTestCtx {
        fn cache(&mut self) -> &mut ObjectCache {
            &mut self.cache
        }
        fn option_flags(&self) -> Flags {
            Flags::default()
        }
        fn option_rows(&mut self, _autoload: Option<&[Vec<u8>]>) -> Result<Rows, OptionError> {
            Ok(self
                .options
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect())
        }
        fn option_rows_named(&mut self, names: &[Vec<u8>]) -> Result<Rows, OptionError> {
            Ok(names
                .iter()
                .filter_map(|n| self.options.get(n).map(|v| (n.clone(), v.clone())))
                .collect())
        }
        fn option_value(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
            Ok(self.options.get(name).cloned())
        }
    }

    impl OptionsWriteContext for BlockTestCtx {
        fn insert_option_row(
            &mut self,
            name: &[u8],
            value: &[u8],
            _autoload: &[u8],
        ) -> Result<bool, OptionError> {
            if self.options.contains_key(name) {
                return Ok(false);
            }
            self.options.insert(name.to_vec(), value.to_vec());
            Ok(true)
        }
        fn update_option_row(
            &mut self,
            name: &[u8],
            value: &[u8],
            _autoload: Option<&[u8]>,
        ) -> Result<bool, OptionError> {
            self.options.insert(name.to_vec(), value.to_vec());
            Ok(true)
        }
        fn delete_option_row(&mut self, name: &[u8]) -> Result<bool, OptionError> {
            Ok(self.options.remove(name).is_some())
        }
        fn option_autoload(&mut self, name: &[u8]) -> Result<Option<Vec<u8>>, OptionError> {
            Ok(self.options.contains_key(name).then(|| b"auto".to_vec()))
        }
        fn autoload_candidates(
            &mut self,
            names: &[Vec<u8>],
            _values: &[Vec<u8>],
        ) -> Result<Vec<Vec<u8>>, OptionError> {
            Ok(names
                .iter()
                .filter(|n| self.options.contains_key(*n))
                .cloned()
                .collect())
        }
        fn set_autoload_rows(
            &mut self,
            _names: &[Vec<u8>],
            _autoload: &[u8],
        ) -> Result<bool, OptionError> {
            Ok(true)
        }
    }

    impl PluginHost for BlockTestCtx {
        fn host_site_url(&mut self) -> String {
            "https://shop.wprs.dev".into()
        }
        fn host_admin_url(&mut self, path: &str) -> String {
            format!("https://shop.wprs.dev/wp-admin/{path}")
        }
        fn host_current_user_can(&mut self, _cap: &str) -> bool {
            true
        }
        fn host_create_nonce(&mut self, action: &str) -> String {
            format!("nonce:{action}")
        }
        fn host_verify_nonce(&mut self, nonce: &str, action: &str) -> bool {
            nonce == format!("nonce:{action}")
        }
        fn host_shared_state(&self) -> &SharedStateMap {
            &self.shared_state
        }
        fn host_esc_sql(&self, value: &str) -> String {
            value.replace('\'', "''")
        }
        fn host_db_query(
            &mut self,
            sql: &str,
        ) -> Result<Vec<HashMap<String, Option<String>>>, String> {
            let mut stmt = self.conn.prepare(sql).map_err(|e| format!("{e}: {sql}"))?;
            let col_names: Vec<String> = stmt
                .column_names()
                .iter()
                .map(|s| (*s).to_owned())
                .collect();
            let rows = stmt
                .query_map([], |row| {
                    let mut map = HashMap::new();
                    for (idx, name) in col_names.iter().enumerate() {
                        let val = match row.get_ref(idx)? {
                            rusqlite::types::ValueRef::Null => None,
                            rusqlite::types::ValueRef::Integer(i) => Some(i.to_string()),
                            rusqlite::types::ValueRef::Real(f) => Some(f.to_string()),
                            rusqlite::types::ValueRef::Text(t) => {
                                Some(String::from_utf8_lossy(t).into_owned())
                            }
                            rusqlite::types::ValueRef::Blob(b) => {
                                Some(String::from_utf8_lossy(b).into_owned())
                            }
                        };
                        map.insert(name.clone(), val);
                    }
                    Ok(map)
                })
                .map_err(|e| format!("{e}: {sql}"))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(|e| e.to_string())?);
            }
            Ok(out)
        }
        fn host_db_execute(&mut self, sql: &str) -> Result<u64, String> {
            self.conn
                .execute(sql, [])
                .map(|n| n as u64)
                .map_err(|e| format!("{e}: {sql}"))
        }
        fn host_current_user_id(&self) -> u64 {
            self.current_user
        }
        fn host_cookies(&self) -> Vec<(String, String)> {
            self.cookies.clone()
        }
    }

    fn attrs_with(entries: &[(&str, Value)]) -> PhpArray {
        let mut arr = PhpArray::new();
        for (k, v) in entries {
            arr.insert(Key::from_bytes(k.as_bytes().to_vec()), v.clone());
        }
        arr
    }

    #[test]
    fn registers_all_woocommerce_9x_dynamic_blocks() {
        let mut cx = BlockTestCtx::new();
        register_commerce_blocks(&mut cx);

        let expected = [
            // Existing blocks
            "woocommerce/product-grid",
            "woocommerce/all-products",
            "wprs-commerce/product-grid",
            "woocommerce/mini-cart",
            "wprs-commerce/mini-cart",
            "woocommerce/cart",
            "wprs-commerce/cart",
            "woocommerce/checkout",
            "wprs-commerce/checkout",
            "woocommerce/featured-product",
            "wprs-commerce/featured-product",
            // Modern WooCommerce 9.x blocks
            "woocommerce/product-collection",
            "woocommerce/product-best-sellers",
            "woocommerce/product-on-sale",
            "woocommerce/product-new",
            "woocommerce/product-top-rated",
            "woocommerce/featured-category",
            "woocommerce/product-categories",
            "woocommerce/breadcrumbs",
            "woocommerce/product-search",
            "woocommerce/customer-account",
            "woocommerce/price-filter",
            "woocommerce/stock-filter",
            "woocommerce/attribute-filter",
            "woocommerce/rating-filter",
            "woocommerce/active-filters",
            "woocommerce/store-notices",
        ];

        for name in expected {
            let reg = cx
                .extensions_ref()
                .find_dynamic_block(name)
                .unwrap_or_else(|| panic!("missing dynamic block: {name}"));
            assert!(!reg.title.is_empty(), "block {name} should have a title");
        }
    }

    #[test]
    fn mini_cart_renders_slide_out_drawer_with_items_and_actions() {
        let mut cx = BlockTestCtx::new();
        register_commerce_blocks(&mut cx);

        let prod = create_product(
            &mut cx,
            Product {
                name: "Canvas Tote".into(),
                slug: "canvas-tote".into(),
                product_type: ProductType::Variable,
                regular_price_cents: 2800,
                ..Default::default()
            },
        )
        .unwrap();
        let var = create_variation(
            &mut cx,
            ProductVariation {
                product_id: prod.id,
                attributes: BTreeMap::from([("Color".into(), "Olive".into())]),
                regular_price_cents: 2800,
                ..Default::default()
            },
        )
        .unwrap();

        let sess_key = crate::cart::generate_signed_session_key(&mut cx);
        let mut sess = load_session(&mut cx, &sess_key).unwrap();
        add_to_cart(&mut cx, &mut sess, prod.id, var.id, 2).unwrap();
        cx.cookies = vec![(SESSION_COOKIE_NAME.into(), sess.session_key.clone())];

        let html = cx.render_block("woocommerce/mini-cart", &PhpArray::new());
        assert!(html.contains("wp-block-woocommerce-mini-cart"));
        assert!(html.contains("wc-block-components-drawer__screen-overlay--with-slide-out"));
        assert!(html.contains("wc-block-mini-cart__drawer"));
        assert!(html.contains("Your cart"));
        assert!(html.contains("(items: 2)"));
        assert!(html.contains("/cart/"));
        assert!(html.contains("/checkout/"));
        assert!(html.contains("data-wp-interactive=\"woocommerce/mini-cart\""));
        assert!(html.contains("data-wp-each--cart-item"));
    }

    #[test]
    fn product_collection_and_curated_query_blocks_render_expected_products() {
        let mut cx = BlockTestCtx::new();
        register_commerce_blocks(&mut cx);

        let regular = create_product(
            &mut cx,
            Product {
                name: "Standard Kettle".into(),
                regular_price_cents: 6000,
                featured: true,
                ..Default::default()
            },
        )
        .unwrap();
        let sale_item = create_product(
            &mut cx,
            Product {
                name: "Discount Mug".into(),
                regular_price_cents: 3000,
                sale_price_cents: Some(1900),
                ..Default::default()
            },
        )
        .unwrap();
        let best_seller = create_product(
            &mut cx,
            Product {
                name: "Hero Grinder".into(),
                regular_price_cents: 12000,
                ..Default::default()
            },
        )
        .unwrap();
        increment_total_sales(&mut cx, best_seller.id, 42).unwrap();
        create_review(
            &mut cx,
            ProductReview {
                product_id: regular.id,
                reviewer_name: "Ada".into(),
                rating: 5,
                review_text: "Superb kettle".into(),
                ..Default::default()
            },
        )
        .unwrap();

        let collection = cx.render_block(
            "woocommerce/product-collection",
            &attrs_with(&[
                ("columns", Value::Int(2)),
                ("perPage", Value::Int(4)),
                ("orderBy", Value::String(b"price".to_vec())),
            ]),
        );
        assert!(collection.contains("wp-block-woocommerce-product-collection"));
        assert!(collection.contains("data-wp-interactive=\"woocommerce/product-collection\""));
        assert!(collection.contains("data-wp-context='woocommerce/products::{\"productId\":"));
        assert!(collection.contains("data-wp-interactive=\"woocommerce/product-button\""));
        assert!(collection.contains("data-wp-on--click=\"actions.addCartItem\""));
        assert!(collection.contains("data-wp-class--wc-block-slide-in=\"state.slideInAnimation\""));
        assert!(
            collection.contains("data-wp-class--wc-block-slide-out=\"state.slideOutAnimation\"")
        );
        assert!(collection.contains("### in cart"));
        assert!(collection.contains("View cart"));
        assert!(collection.contains("wc-block-components-product-sale-badge"));
        let mug_pos = collection.find("Discount Mug").unwrap();
        let grinder_pos = collection.find("Hero Grinder").unwrap();
        assert!(mug_pos < grinder_pos);

        let on_sale = cx.render_block("woocommerce/product-on-sale", &PhpArray::new());
        assert!(on_sale.contains("wp-block-woocommerce-product-on-sale"));
        assert!(on_sale.contains("wc-block-components-product-sale-badge"));
        assert!(on_sale.contains(&sale_item.name));
        assert!(!on_sale.contains("Hero Grinder"));
        // Per-request deduplication: second block on the same request must not emit a duplicate importmap.
        assert!(!on_sale.contains("type=\"importmap\""));

        let best = cx.render_block(
            "woocommerce/product-best-sellers",
            &attrs_with(&[("perPage", Value::Int(1))]),
        );
        assert!(best.contains("wp-block-woocommerce-product-best-sellers"));
        assert!(best.contains("Hero Grinder"));

        let newest = cx.render_block("woocommerce/product-new", &PhpArray::new());
        assert!(newest.contains("wp-block-woocommerce-product-new"));
        assert!(newest.contains("Hero Grinder"));

        let top_rated = cx.render_block(
            "woocommerce/product-top-rated",
            &attrs_with(&[("perPage", Value::Int(1))]),
        );
        assert!(top_rated.contains("wp-block-woocommerce-product-top-rated"));
        assert!(top_rated.contains("Standard Kettle"));
        assert!(top_rated.contains("Rated 5.0 out of 5"));
    }

    #[test]
    fn navigation_account_filter_and_notice_blocks_render_valid_html() {
        let mut cx = BlockTestCtx::new();
        register_commerce_blocks(&mut cx);

        let cat = create_category(
            &mut cx,
            ProductCategory {
                name: "Coffee Gear".into(),
                slug: "coffee-gear".into(),
                description: "Precision brewing tools.".into(),
                ..Default::default()
            },
        )
        .unwrap();

        let p_in = create_product(
            &mut cx,
            Product {
                name: "Glass Carafe".into(),
                regular_price_cents: 2500,
                stock_status: "instock".into(),
                attributes: vec![ProductAttribute {
                    name: "Material".into(),
                    options: vec!["Borosilicate".into()],
                    visible: true,
                    variation: false,
                }],
                ..Default::default()
            },
        )
        .unwrap();
        set_product_categories(&mut cx, p_in.id, &[cat.id]).unwrap();

        let _p_out = create_product(
            &mut cx,
            Product {
                name: "Limited Roaster".into(),
                regular_price_cents: 18000,
                stock_status: "outofstock".into(),
                ..Default::default()
            },
        )
        .unwrap();

        let _p_back = create_product(
            &mut cx,
            Product {
                name: "Custom Scale".into(),
                regular_price_cents: 8500,
                stock_status: "onbackorder".into(),
                ..Default::default()
            },
        )
        .unwrap();

        // Product-attribute fallback before global attributes exist
        let attr_fallback = cx.render_block("woocommerce/attribute-filter", &PhpArray::new());
        assert!(attr_fallback.contains("wp-block-woocommerce-attribute-filter"));
        assert!(attr_fallback.contains("Borosilicate"));
        assert!(attr_fallback.contains("/shop/?filter_material=borosilicate"));

        // Global attribute + terms take precedence
        let color_attr = create_attribute(
            &mut cx,
            GlobalAttribute {
                name: "Color".into(),
                ..Default::default()
            },
        )
        .unwrap();
        create_attribute_term(
            &mut cx,
            AttributeTerm {
                attribute_id: color_attr.id,
                name: "Matte Black".into(),
                ..Default::default()
            },
        )
        .unwrap();

        create_review(
            &mut cx,
            ProductReview {
                product_id: p_in.id,
                reviewer_name: "Grace".into(),
                rating: 4,
                review_text: "Clean pour".into(),
                ..Default::default()
            },
        )
        .unwrap();

        let feat_cat = cx.render_block("woocommerce/featured-category", &PhpArray::new());
        assert!(feat_cat.contains("wp-block-woocommerce-featured-category"));
        assert!(feat_cat.contains("Coffee Gear"));
        assert!(feat_cat.contains("1 product"));
        assert!(feat_cat.contains("/product-category/coffee-gear/"));
        assert!(feat_cat.contains("Shop now"));

        let cats_list = cx.render_block("woocommerce/product-categories", &PhpArray::new());
        assert!(cats_list.contains("wp-block-woocommerce-product-categories"));
        assert!(cats_list.contains("<ul"));
        assert!(cats_list.contains("/product-category/coffee-gear/"));

        let cats_dd = cx.render_block(
            "woocommerce/product-categories",
            &attrs_with(&[("isDropdown", Value::Bool(true))]),
        );
        assert!(cats_dd.contains("<select"));
        assert!(cats_dd.contains("Coffee Gear (1)"));

        let crumbs = cx.render_block("woocommerce/breadcrumbs", &PhpArray::new());
        assert!(crumbs.contains("wp-block-woocommerce-breadcrumbs"));
        assert!(crumbs.contains("Home"));
        assert!(crumbs.contains("Shop"));

        let search = cx.render_block("woocommerce/product-search", &PhpArray::new());
        assert!(search.contains("wp-block-woocommerce-product-search"));
        assert!(search.contains("action=\"/shop/\""));
        assert!(search.contains("name=\"s\""));

        cx.current_user = 0;
        let acct_guest = cx.render_block("woocommerce/customer-account", &PhpArray::new());
        assert!(acct_guest.contains("wp-block-woocommerce-customer-account"));
        assert!(acct_guest.contains("/my-account/"));
        assert!(acct_guest.contains("Log in"));

        cx.current_user = 7;
        let acct_user = cx.render_block("woocommerce/customer-account", &PhpArray::new());
        assert!(acct_user.contains("My Account"));

        let price = cx.render_block("woocommerce/price-filter", &PhpArray::new());
        assert!(price.contains("wp-block-woocommerce-price-filter"));
        assert!(price.contains("$25.00"));
        assert!(price.contains("$180.00"));
        assert!(price.contains("name=\"min_price\""));
        assert!(price.contains("name=\"max_price\""));

        let stock = cx.render_block("woocommerce/stock-filter", &PhpArray::new());
        assert!(stock.contains("wp-block-woocommerce-stock-filter"));
        assert!(stock.contains("/shop/?stock_status=instock"));
        assert!(stock.contains("/shop/?stock_status=outofstock"));
        assert!(stock.contains("/shop/?stock_status=onbackorder"));

        let attr_global = cx.render_block("woocommerce/attribute-filter", &PhpArray::new());
        assert!(attr_global.contains("Matte Black"));
        assert!(attr_global.contains("/shop/?filter_color=matte-black"));

        let rating = cx.render_block("woocommerce/rating-filter", &PhpArray::new());
        assert!(rating.contains("wp-block-woocommerce-rating-filter"));
        assert!(rating.contains("/shop/?rating_filter=5"));
        assert!(rating.contains("/shop/?rating_filter=4"));
        assert!(rating.contains("(1)"));
        assert!(rating.contains("/shop/?rating_filter=1"));

        let active = cx.render_block("woocommerce/active-filters", &PhpArray::new());
        assert!(active.contains("wp-block-woocommerce-active-filters"));
        assert!(active.contains("Reset"));
        assert!(active.contains("/shop/"));

        let notice_empty = cx.render_block("woocommerce/store-notices", &PhpArray::new());
        assert!(notice_empty.contains("wp-block-woocommerce-store-notices"));

        let notice_msg = cx.render_block(
            "woocommerce/store-notices",
            &attrs_with(&[
                ("text", Value::String(b"Free shipping over $50!".to_vec())),
                ("type", Value::String(b"success".to_vec())),
            ]),
        );
        assert!(notice_msg.contains("Free shipping over $50!"));
        assert!(notice_msg.contains("woocommerce-message"));
    }
}
