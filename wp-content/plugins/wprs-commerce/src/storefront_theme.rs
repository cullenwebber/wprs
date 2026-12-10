//! Active WordPress block-theme wrapper (`twentytwentyfive`) for all public WooCommerce 11.3.1
//! storefront pages.
//!
//! Every storefront page (`/shop/`, `/product/<slug>/`, `/product-category/<slug>/`,
//! `/product-tag/<slug>/`, `/brand/<slug>/`, `/cart/`, `/checkout/`,
//! `/checkout/order-received/<id>/`, `/checkout/order-pay/<id>/`, `/order-tracking/`,
//! `/my-account/*`) renders inside the active WordPress block theme header, navigation,
//! global styles, block library styles, and footer, enqueuing WooCommerce 11.3.1's real
//! compiled stylesheets, WordPress Interactivity API importmap + hydrated state, real
//! Interactivity API ES modules (`mini-cart.js`, `product-button.js`, `product-collection.js`,
//! `catalog-sorting.js`, `customer-account.js`, `add-to-cart-form.js`), and the real
//! WooCommerce 11.3.1 Mini-Cart slide-out drawer.

use crate::cart::{CartSession, load_session, resolve_session_key};
use crate::catalog::{Product, ProductFilter, list_categories, list_products};
use crate::money::CurrencyPosition;
use crate::settings::CommerceSettings;
use crate::storefront::esc;
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use std::fmt::Write as _;
use wprs_sdk::{PluginFrontendResponse, PluginHost};

/// Base URL prefix for vendored WooCommerce 11.3.1 static assets.
pub const WC_ASSETS_BASE: &str = "/wp-content/plugins/wprs-commerce/assets";

/// Vendored WooCommerce 11.3.1 placeholder product image.
pub const WC_PLACEHOLDER_IMAGE: &str =
    "/wp-content/plugins/wprs-commerce/assets/images/placeholder.webp";

/// Upstream WooCommerce version whose pre-built assets are vendored.
pub const WC_ASSET_VERSION: &str = "11.3.1";

/// Public storefront page category controlling `<body>` classes and wrapper attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorefrontPageKind {
    Shop,
    Archive,
    SingleProduct,
    Cart,
    Checkout,
    OrderReceived,
    OrderPay,
    OrderTracking,
    MyAccount,
}

impl StorefrontPageKind {
    /// Page-specific WooCommerce 11.3.1 `<body>` classes.
    pub fn body_classes(self) -> &'static [&'static str] {
        match self {
            Self::Shop => &[
                "archive",
                "post-type-archive",
                "post-type-archive-product",
                "woocommerce-shop",
            ],
            Self::Archive => &["archive", "tax-product_cat", "woocommerce-shop"],
            Self::SingleProduct => &[
                "wp-singular",
                "product-template-default",
                "single",
                "single-product",
            ],
            Self::Cart => &[
                "wp-singular",
                "page-template-default",
                "page",
                "woocommerce-cart",
            ],
            Self::Checkout => &[
                "wp-singular",
                "page-template-default",
                "page",
                "woocommerce-checkout",
            ],
            Self::OrderReceived => &[
                "wp-singular",
                "page-template-default",
                "page",
                "woocommerce-checkout",
                "woocommerce-order-received",
            ],
            Self::OrderPay => &[
                "wp-singular",
                "page-template-default",
                "page",
                "woocommerce-checkout",
                "woocommerce-order-pay",
            ],
            Self::OrderTracking => &[
                "wp-singular",
                "page-template-default",
                "page",
                "woocommerce-order-tracking",
            ],
            Self::MyAccount => &[
                "wp-singular",
                "page-template-default",
                "page",
                "woocommerce-account",
            ],
        }
    }

    /// Optional `data-page` attribute for WooCommerce block page wrappers (`cart`, `checkout`).
    pub fn block_page_attr(self) -> Option<&'static str> {
        match self {
            Self::Cart => Some("cart"),
            Self::Checkout => Some("checkout"),
            _ => None,
        }
    }
}

/// Marker separating `extra_head` assets that must load before WooCommerce's core stylesheets.
pub const WC_PRE_CORE_HEAD_END: &str = "<!-- /wc-pre-core-head -->";

/// Escape JSON safely for embedding inside an HTML `<script>` element (`</script>` guard).
pub fn safe_inline_json(val: &serde_json::Value) -> String {
    val.to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

/// Percent-encode UTF-8 text matching JS `encodeURIComponent(...)` so WooCommerce's
/// `JSON.parse(decodeURIComponent('...'))` pattern works identically to PHP `rawurlencode()`.
pub fn js_encode_uri_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + input.len() / 3);
    for b in input.bytes() {
        let unreserved = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'(' | b')');
        if unreserved {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Optional pre-loaded request context passed to [`render_in_active_theme_with_context`]
/// so the active-theme wrapper reuses the caller's cart session, cart payload, and visible
/// products instead of re-querying `wp_wc_sessions` or fetching unrelated products.
#[derive(Default)]
pub struct ThemeHydration<'a> {
    pub session: Option<&'a CartSession>,
    pub cart_json: Option<&'a JsonValue>,
    pub products: Option<&'a [Product]>,
}

/// Render a full storefront HTML document inside WordPress's active block theme
/// (`twentytwentyfive` header, navigation, `global-styles-inline-css`, `wp-block-library` CSS,
/// and footer) with WooCommerce 11.3.1's real CSS/JS bundles, WordPress Interactivity API
/// importmap + state, and real Mini-Cart drawer.
#[allow(clippy::too_many_arguments)]
pub fn render_in_active_theme<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    kind: StorefrontPageKind,
    page_title: &str,
    body_classes: &[&str],
    extra_head: &str,
    main_html: &str,
    extra_footer: &str,
) -> String {
    render_in_active_theme_with_context(
        cx,
        settings,
        kind,
        page_title,
        body_classes,
        extra_head,
        main_html,
        extra_footer,
        ThemeHydration::default(),
    )
}

/// Variant of [`render_in_active_theme`] that accepts pre-loaded session, cart payload, and
/// visible page products to eliminate duplicate session lookups and product queries.
#[allow(clippy::too_many_arguments)]
pub fn render_in_active_theme_with_context<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    kind: StorefrontPageKind,
    page_title: &str,
    body_classes: &[&str],
    extra_head: &str,
    main_html: &str,
    extra_footer: &str,
    hydration: ThemeHydration<'_>,
) -> String {
    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');
    let store_name = if settings.store_name.trim().is_empty() {
        cx.host_blogname()
    } else {
        settings.store_name.clone()
    };

    let is_cart_or_checkout = matches!(
        kind,
        StorefrontPageKind::Cart | StorefrontPageKind::Checkout
    );
    let uses_product_interactivity = matches!(
        kind,
        StorefrontPageKind::Shop | StorefrontPageKind::Archive | StorefrontPageKind::SingleProduct
    );

    // Resolve live cart session at most once; anonymous requests with no cart cookie stay
    // purely in memory without touching `wp_wc_sessions`.
    let owned_session: Option<CartSession> = if is_cart_or_checkout || hydration.session.is_some() {
        None
    } else {
        let cookies = cx.host_cookies();
        let cart_token = cx.host_request_header("cart-token");
        let (session_key, is_new) = resolve_session_key(cx, &cookies, cart_token.as_deref());
        Some(if is_new {
            CartSession::new(session_key)
        } else {
            load_session(cx, &session_key).unwrap_or_else(|_| CartSession::new(session_key))
        })
    };
    let active_session: Option<&CartSession> = hydration.session.or(owned_session.as_ref());
    let cart_count: i32 = active_session.map_or(0, |s| s.items.iter().map(|i| i.quantity).sum());
    let is_logged_in = cx.host_current_user_id() > 0;

    let current_url = match kind {
        StorefrontPageKind::Shop | StorefrontPageKind::Archive => format!("{site_base}/shop/"),
        StorefrontPageKind::SingleProduct => format!("{site_base}/product/"),
        StorefrontPageKind::Cart => format!("{site_base}/cart/"),
        StorefrontPageKind::Checkout => format!("{site_base}/checkout/"),
        StorefrontPageKind::OrderReceived => format!("{site_base}/checkout/order-received/"),
        StorefrontPageKind::OrderPay => format!("{site_base}/checkout/order-pay/"),
        StorefrontPageKind::OrderTracking => format!("{site_base}/order-tracking/"),
        StorefrontPageKind::MyAccount => format!("{site_base}/my-account/"),
    };

    // Always render inside WordPress's active block theme chrome.
    let (theme_head_css, raw_header_html, footer_html) = match cx.host_theme_chrome() {
        Some((head_css, th, tf)) => (head_css, th, tf),
        None => (
            String::new(),
            render_fallback_block_header(site_base, &store_name),
            render_fallback_block_footer(&store_name),
        ),
    };

    let header_actions = render_header_account_and_mini_cart(
        site_base,
        cart_count,
        is_logged_in,
        !is_cart_or_checkout,
    );
    let header_html = inject_mini_cart_into_header(&raw_header_html, &header_actions);

    let admin_bar = if is_logged_in {
        cx.host_frontend_admin_bar()
    } else {
        None
    };
    let (admin_bar_head, admin_bar_html, admin_bar_foot) = match admin_bar {
        Some((h, bar, f)) => (h, bar, f),
        None => (String::new(), String::new(), String::new()),
    };
    let has_admin_bar = !admin_bar_html.is_empty();

    // Build deduplicated WooCommerce 11.3.1 + Twenty Twenty-Five body class list.
    let mut classes: Vec<String> = Vec::with_capacity(24);
    let mut push_cls = |cls: &str| {
        for part in cls.split_whitespace() {
            if !part.is_empty() && !classes.iter().any(|c| c == part) {
                classes.push(part.to_owned());
            }
        }
    };
    for &c in kind.body_classes() {
        push_cls(c);
    }
    if is_logged_in {
        push_cls("logged-in");
        if has_admin_bar {
            push_cls("admin-bar");
            push_cls("no-customize-support");
        }
    }
    push_cls("wp-embed-responsive");
    push_cls("wp-theme-twentytwentyfive");
    push_cls("theme-twentytwentyfive");
    push_cls("woocommerce");
    push_cls("woocommerce-page");
    push_cls("woocommerce-uses-block-theme");
    push_cls("woocommerce-block-theme-has-button-styles");
    push_cls("woocommerce-js");
    for &c in body_classes {
        push_cls(c);
    }
    let body_class_attr = classes.join(" ");

    let wc_stylesheets = render_wc_core_stylesheets();
    // Cart & Checkout do not mount the Interactivity API mini-cart or product modules.
    // Account / Order routes mount the mini-cart only and hydrate zero products.
    let interactivity_head = if is_cart_or_checkout {
        String::new()
    } else {
        let hydrated_products = if uses_product_interactivity {
            hydration.products
        } else {
            Some(&[][..])
        };
        render_interactivity_importmap_and_state_with_context(
            cx,
            settings,
            site_base,
            &current_url,
            active_session,
            hydration.cart_json,
            hydrated_products,
        )
    };
    let wc_scripts = render_wc_core_scripts(cx);
    let mini_cart_drawer = if is_cart_or_checkout {
        String::new()
    } else {
        render_wc_mini_cart_drawer(site_base)
    };
    let interactivity_modules = if is_cart_or_checkout {
        String::new()
    } else {
        render_interactivity_module_scripts(
            site_base,
            matches!(kind, StorefrontPageKind::SingleProduct),
        )
    };

    let main_open = match kind.block_page_attr() {
        Some(page_slug) => format!(
            "<main id=\"wp--skip-link--target\" data-block-name=\"woocommerce/page-content-wrapper\" data-page=\"{page_slug}\" class=\"wp-block-group has-global-padding is-layout-constrained wp-block-group-is-layout-constrained\">"
        ),
        // Twenty Twenty-Five `page.html` (My Account is a regular WordPress page).
        None if matches!(kind, StorefrontPageKind::MyAccount) => String::from(
            "<main id=\"wp--skip-link--target\" class=\"wp-block-group has-global-padding is-layout-constrained wp-block-group-is-layout-constrained\" style=\"margin-top:var(--wp--preset--spacing--60)\">",
        ),
        None => String::from(
            "<main id=\"wp--skip-link--target\" class=\"wp-block-group has-global-padding is-layout-constrained wp-block-group-is-layout-constrained\" style=\"margin-top:var(--wp--preset--spacing--40);margin-bottom:var(--wp--preset--spacing--60)\">",
        ),
    };

    // Stylesheets that WooCommerce enqueues *before* its core CSS (e.g. `select2.css`, which
    // `woocommerce.css` must override) are passed ahead of the `WC_PRE_CORE_HEAD_END` marker.
    let (pre_core_head, extra_head) = extra_head
        .split_once(WC_PRE_CORE_HEAD_END)
        .unwrap_or(("", extra_head));

    let title_text = if page_title.trim().is_empty() {
        esc(&store_name)
    } else {
        format!("{} &#8211; {}", esc(page_title), esc(&store_name))
    };

    format!(
        "<!DOCTYPE html>\n\
         <html lang=\"en-US\">\n\
         <head>\n\
           <meta charset=\"UTF-8\">\n\
           <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
           <title>{title_text}</title>\n\
           {admin_bar_head}\n\
           {theme_head_css}\n\
           {pre_core_head}\n\
           {wc_stylesheets}\n\
           {BLOCKTHEME_COMPAT_CSS}\n\
           {interactivity_head}\n\
           {extra_head}\n\
         </head>\n\
         <body class=\"{body_class}\">\n\
           {admin_bar_html}\n\
           <div class=\"wp-site-blocks\">\n\
             {header_html}\n\
             {main_open}\n\
               {main_html}\n\
             </main>\n\
             {footer_html}\n\
           </div>\n\
           {mini_cart_drawer}\n\
           {wc_scripts}\n\
           {interactivity_modules}\n\
           {extra_footer}\n\
           {admin_bar_foot}\n\
         </body>\n\
         </html>",
        body_class = esc(&body_class_attr),
    )
}

/// Convenience helper returning a `200 OK` HTML [`PluginFrontendResponse`] wrapped in the active theme.
#[allow(clippy::too_many_arguments)]
pub fn storefront_theme_response<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    kind: StorefrontPageKind,
    page_title: &str,
    body_classes: &[&str],
    extra_head: &str,
    main_html: &str,
    extra_footer: &str,
) -> PluginFrontendResponse {
    storefront_theme_response_with_context(
        cx,
        settings,
        kind,
        page_title,
        body_classes,
        extra_head,
        main_html,
        extra_footer,
        ThemeHydration::default(),
    )
}

/// Variant of [`storefront_theme_response`] passing pre-loaded [`ThemeHydration`].
#[allow(clippy::too_many_arguments)]
pub fn storefront_theme_response_with_context<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    kind: StorefrontPageKind,
    page_title: &str,
    body_classes: &[&str],
    extra_head: &str,
    main_html: &str,
    extra_footer: &str,
    hydration: ThemeHydration<'_>,
) -> PluginFrontendResponse {
    let html = render_in_active_theme_with_context(
        cx,
        settings,
        kind,
        page_title,
        body_classes,
        extra_head,
        main_html,
        extra_footer,
        hydration,
    );
    PluginFrontendResponse::html(200, html)
}

/// Enqueue all real WooCommerce 11.3.1 core & block stylesheets plus the inline drawer CSS
/// variables (`--drawer-width: 480px`) emitted by PHP WooCommerce 11.3.1.
pub fn render_wc_core_stylesheets() -> String {
    format!(
        "<link rel=\"stylesheet\" id=\"wc-blocks-style-css\" href=\"{base}/client/blocks/wc-blocks.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-packages-style-css\" href=\"{base}/client/blocks/packages-style.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-mini-cart-contents-css\" href=\"{base}/client/blocks/mini-cart-contents.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-store-notices-css\" href=\"{base}/client/blocks/store-notices.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-breadcrumbs-css\" href=\"{base}/client/blocks/breadcrumbs.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-product-results-count-css\" href=\"{base}/client/blocks/product-results-count.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-product-image-css\" href=\"{base}/client/blocks/product-image.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-product-sale-badge-css\" href=\"{base}/client/blocks/product-sale-badge.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-product-image-gallery-css\" href=\"{base}/client/blocks/product-image-gallery.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-product-sku-css\" href=\"{base}/client/blocks/product-sku.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-product-details-css\" href=\"{base}/client/blocks/product-details.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-product-price-css\" href=\"{base}/client/blocks/product-price.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"woocommerce-mini-cart-style-css\" href=\"{base}/client/blocks/woocommerce/mini-cart-style.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"woocommerce-product-button-style-css\" href=\"{base}/client/blocks/woocommerce/product-button-style.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"woocommerce-product-collection-style-css\" href=\"{base}/client/blocks/woocommerce/product-collection-style.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"woocommerce-product-template-style-css\" href=\"{base}/client/blocks/woocommerce/product-template-style.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"woocommerce-catalog-sorting-style-css\" href=\"{base}/client/blocks/woocommerce/catalog-sorting-style.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"woocommerce-customer-account-style-css\" href=\"{base}/client/blocks/woocommerce/customer-account-style.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"woocommerce-add-to-cart-form-style-css\" href=\"{base}/client/blocks/woocommerce/add-to-cart-form-style.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"woocommerce-blocktheme-css\" href=\"{base}/css/woocommerce-blocktheme.css?ver={ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"woocommerce-layout-css\" href=\"{base}/css/woocommerce-layout.css?ver={ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"woocommerce-smallscreen-css\" href=\"{base}/css/woocommerce-smallscreen.css?ver={ver}\" media=\"only screen and (max-width: 768px)\" />\n\
         <link rel=\"stylesheet\" id=\"woocommerce-general-css\" href=\"{base}/css/woocommerce.css?ver={ver}\" media=\"all\" />\n\
         <style id=\"wc-blocks-style-inline-css\">\n\
         :root {{ --drawer-width: 480px; --neg-drawer-width: calc(var(--drawer-width) * -1); }}\n\
         </style>\n\
         <style id=\"woocommerce-inline-inline-css\">\n\
         .woocommerce form .form-row .required {{ visibility: visible; }}\n\
         </style>\n\
         <style id=\"wp-interactivity-router-animations-inline-css\">\n\
         .wp-interactivity-router-loading-bar {{ position: fixed; top: 0; left: 0; margin: 0; padding: 0; width: 100vw; max-width: 100vw !important; height: 4px; background-color: #000; opacity: 0 }}\n\
         .wp-interactivity-router-loading-bar.start-animation {{ animation: wp-interactivity-router-loading-bar-start-animation 30s cubic-bezier(0.03, 0.5, 0, 1) forwards }}\n\
         .wp-interactivity-router-loading-bar.finish-animation {{ animation: wp-interactivity-router-loading-bar-finish-animation 300ms ease-in }}\n\
         @keyframes wp-interactivity-router-loading-bar-start-animation {{ 0% {{ transform: scaleX(0); transform-origin: 0 0; opacity: 1 }} 100% {{ transform: scaleX(1); transform-origin: 0 0; opacity: 1 }} }}\n\
         @keyframes wp-interactivity-router-loading-bar-finish-animation {{ 0% {{ opacity: 1 }} 50% {{ opacity: 1 }} 100% {{ opacity: 0 }} }}\n\
         </style>",
        base = WC_ASSETS_BASE,
        ver = WC_ASSET_VERSION,
    )
}

/// Emit the WordPress Interactivity API `<script type="importmap" id="wp-importmap">`,
/// `<link rel="modulepreload">` hints, and `<script type="application/json">` hydrated store state
/// matching PHP WooCommerce 11.3.1. Must be placed in `<head>` BEFORE any `<script type="module">`.
pub fn render_interactivity_importmap_and_state<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    site_base: &str,
    current_url: &str,
) -> String {
    render_interactivity_importmap_and_state_with_context(
        cx,
        settings,
        site_base,
        current_url,
        None,
        None,
        None,
    )
}

/// Context-aware variant of [`render_interactivity_importmap_and_state`] that reuses an
/// already-loaded [`CartSession`], precomputed Store API cart payload, and visible page
/// products (batch-serialized via [`crate::rest_api::serialize_store_products_batch`]).
pub fn render_interactivity_importmap_and_state_with_context<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    site_base: &str,
    current_url: &str,
    prefetched_session: Option<&CartSession>,
    prefetched_cart_json: Option<&JsonValue>,
    visible_products: Option<&[Product]>,
) -> String {
    let base = site_base.trim_end_matches('/');

    let owned_session = if prefetched_session.is_some() {
        None
    } else {
        let cookies = cx.host_cookies();
        let cart_token = cx.host_request_header("cart-token");
        let (session_key, is_new) = resolve_session_key(cx, &cookies, cart_token.as_deref());
        Some(if is_new {
            CartSession::new(session_key)
        } else {
            load_session(cx, &session_key).unwrap_or_else(|_| CartSession::new(session_key))
        })
    };
    let session = prefetched_session
        .or(owned_session.as_ref())
        .expect("session resolved");
    let owned_cart_json = if prefetched_cart_json.is_some() {
        None
    } else {
        Some(crate::storefront_blocks::build_store_api_cart_payload(
            cx, session, settings, base,
        ))
    };
    let cart_json = prefetched_cart_json
        .or(owned_cart_json.as_ref())
        .expect("cart_json resolved");
    let count: i32 = cart_json["items_count"]
        .as_i64()
        .map(|n| n as i32)
        .unwrap_or_else(|| session.items.iter().map(|i| i.quantity).sum());
    let subtotal_cents: i64 = cart_json["totals"]["total_items"]
        .as_str()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let formatted_subtotal = settings.format_price(subtotal_cents);
    let store_api_nonce = cx.host_create_nonce("wc_store_api");

    let cur_info = crate::money::currency_info(&settings.currency);
    let price_format = match settings.currency_position {
        CurrencyPosition::Left => "%1$s%2$s",
        CurrencyPosition::Right => "%2$s%1$s",
        CurrencyPosition::LeftSpace => "%1$s&nbsp;%2$s",
        CurrencyPosition::RightSpace => "%2$s&nbsp;%1$s",
    };

    // Populate `state["woocommerce/products"].products` keyed by product ID string using
    // only the page's visible products (batch-serialized in at most 2 queries) instead of
    // fetching 200 catalog products one by one.
    let mut products_map = JsonMap::new();
    let fallback_products: Vec<Product>;
    let slice_to_hydrate: &[Product] = match visible_products {
        Some(prods) => prods,
        None => {
            let filter = ProductFilter {
                status: Some("publish".into()),
                page: 1,
                per_page: 24,
                ..Default::default()
            };
            fallback_products = list_products(cx, &filter)
                .map(|p| p.products)
                .unwrap_or_default();
            &fallback_products
        }
    };
    if !slice_to_hydrate.is_empty() {
        let cats = list_categories(cx).unwrap_or_default();
        let serialized = crate::rest_api::serialize_store_products_batch(
            cx,
            slice_to_hydrate,
            base,
            settings,
            &cats,
        );
        for (product, mut pj) in slice_to_hydrate.iter().zip(serialized) {
            if let Some(obj) = pj.as_object_mut() {
                obj.remove("_links");
            }
            products_map.insert(product.id.to_string(), pj);
        }
    }

    let importmap = json!({
        "imports": {
            "@wordpress/interactivity": format!("{base}/wp-includes/js/dist/script-modules/interactivity/index.min.js"),
            "@wordpress/interactivity-router": format!("{base}/wp-includes/js/dist/script-modules/interactivity-router/index.min.js"),
            "@wordpress/a11y": format!("{base}/wp-includes/js/dist/script-modules/a11y/index.min.js"),
            "@woocommerce/stores/store-notices": format!("{base}{WC_ASSETS_BASE}/client/blocks/@woocommerce/stores/store-notices.js"),
            "@woocommerce/stores/woocommerce/cart": format!("{base}{WC_ASSETS_BASE}/client/blocks/@woocommerce/stores/woocommerce/cart.js"),
            "@woocommerce/stores/woocommerce/products": format!("{base}{WC_ASSETS_BASE}/client/blocks/@woocommerce/stores/woocommerce/products.js"),
        }
    });

    let interactivity_data = json!({
        "config": {
            "woocommerce": {
                "nonOptimisticProperties": [],
                "currency": {
                    "code": settings.currency,
                    "precision": cur_info.minor_units,
                    "symbol": cur_info.symbol,
                    "symbolPosition": settings.currency_position.as_str(),
                    "decimalSeparator": settings.decimal_sep,
                    "thousandSeparator": settings.thousand_sep,
                    "priceFormat": price_format,
                },
                "locale": {
                    "siteLocale": "en_US",
                    "userLocale": "en_US",
                    "weekdaysShort": ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
                },
                "placeholderImgSrc": format!("{base}{WC_PLACEHOLDER_IMAGE}"),
                "messages": {
                    "addedToCartText": "Added to cart",
                },
            },
            "woocommerce/mini-cart": {
                "displayCartPriceIncludingTax": false,
                "onCartClickBehaviour": "open_drawer",
                "checkoutUrl": format!("{base}/checkout/"),
                "buttonAriaLabelTemplate": "Number of items in the cart: %d",
            },
            "woocommerce/mini-cart-title-items-counter-block": {
                "itemsInCartTextTemplate": "(items: %d)",
            },
            "woocommerce/mini-cart-products-table-block": {
                "reduceQuantityLabel": "Reduce quantity of %s",
                "increaseQuantityLabel": "Increase quantity of %s",
                "quantityDescriptionLabel": "Quantity of %s in your cart.",
                "removeFromCartLabel": "Remove %s from cart",
            },
        },
        "state": {
            "woocommerce": {
                "cart": cart_json,
                "nonce": store_api_nonce,
                "noticeId": "",
                "restUrl": format!("{base}/wp-json/"),
            },
            "woocommerce/mini-cart": {
                "isOpen": false,
                "totalItemsInCart": count,
                "shouldShowTaxLabel": false,
                "badgeIsVisible": count > 0,
                "formattedSubtotal": formatted_subtotal,
                "buttonAriaLabel": {},
                "productCountColor": "",
                "contentsBackgroundColor": "#ffffff",
            },
            "woocommerce/mini-cart-title-items-counter-block": {
                "itemsInCartText": format!("(items: {count})"),
            },
            "woocommerce/mini-cart-products-table-block": {
                "cartItem": {},
            },
            "woocommerce/mini-cart-footer-block": {
                "formattedSubtotal": formatted_subtotal,
            },
            "core/router": {
                "url": current_url,
            },
            "woocommerce/product-button": {
                "addToCartText": {},
            },
            "woocommerce/products": {
                "mainProductInContext": {},
                "productVariationInContext": {},
                "productInContext": {},
                "products": JsonValue::Object(products_map),
            },
            "woocommerce/store-notices": {
                "notices": [],
            },
        },
        "derivedStateClosures": {
            "woocommerce/mini-cart": ["state.buttonAriaLabel"],
            "woocommerce/product-button": ["state.addToCartText"],
        },
    });

    let base_esc = esc(base);
    format!(
        "<script type=\"importmap\" id=\"wp-importmap\">{importmap}</script>\n\
         <link rel=\"modulepreload\" href=\"{base_esc}{assets}/client/blocks/@woocommerce/stores/store-notices.js\" id=\"@woocommerce/stores/store-notices-js-modulepreload\">\n\
         <link rel=\"modulepreload\" href=\"{base_esc}{assets}/client/blocks/@woocommerce/stores/woocommerce/products.js\" id=\"@woocommerce/stores/woocommerce/products-js-modulepreload\">\n\
         <link rel=\"modulepreload\" href=\"{base_esc}{assets}/client/blocks/@woocommerce/stores/woocommerce/cart.js\" id=\"@woocommerce/stores/woocommerce/cart-js-modulepreload\">\n\
         <script type=\"application/json\" id=\"wp-script-module-data-@wordpress/interactivity\">{data}</script>\n\
         <script type=\"application/json\" id=\"wp-script-module-data-@wordpress/interactivity-router\">{{\"i18n\":{{\"loading\":\"Loading page, please wait.\",\"loaded\":\"Page Loaded.\"}}}}</script>",
        assets = WC_ASSETS_BASE,
        importmap = safe_inline_json(&importmap),
        data = safe_inline_json(&interactivity_data),
    )
}

/// Emit WooCommerce 11.3.1's real Interactivity API `<script type="module">` view modules.
pub fn render_interactivity_module_scripts(
    site_base: &str,
    include_add_to_cart_form: bool,
) -> String {
    let base = esc(site_base.trim_end_matches('/'));
    let mut out = format!(
        "<script src=\"{base}/wp-includes/js/dist/hooks.min.js?ver=6.9\" id=\"wp-hooks-js\"></script>\n\
         <script type=\"module\" src=\"{base}{assets}/client/blocks/woocommerce/customer-account.js?ver={ver}\" id=\"woocommerce/customer-account-js-module\"></script>\n\
         <script type=\"module\" src=\"{base}{assets}/client/blocks/woocommerce/mini-cart.js?ver={ver}\" id=\"woocommerce/mini-cart-js-module\"></script>\n\
         <script type=\"module\" src=\"{base}{assets}/client/blocks/woocommerce/product-button.js?ver={ver}\" id=\"woocommerce/product-button-js-module\"></script>\n\
         <script type=\"module\" src=\"{base}{assets}/client/blocks/woocommerce/product-collection.js?ver={ver}\" id=\"woocommerce/product-collection-js-module\"></script>\n\
         <script type=\"module\" src=\"{base}{assets}/client/blocks/woocommerce/catalog-sorting.js?ver={ver}\" id=\"woocommerce/catalog-sorting-js-module\"></script>",
        assets = WC_ASSETS_BASE,
        ver = WC_ASSET_VERSION,
    );
    if include_add_to_cart_form {
        let _ = write!(
            out,
            "\n<script type=\"module\" src=\"{base}{assets}/client/blocks/woocommerce/add-to-cart-form.js?ver={ver}\" id=\"woocommerce/add-to-cart-form-js-module\"></script>",
            assets = WC_ASSETS_BASE,
            ver = WC_ASSET_VERSION,
        );
    }
    out
}

/// Render WooCommerce 11.3.1's real Interactivity API Mini-Cart header button.
pub fn render_wc_mini_cart_button(count: i32) -> String {
    let hidden_attr = if count <= 0 { " hidden" } else { "" };
    format!(
        "<div data-block-name=\"woocommerce/mini-cart\" data-style=\"{{&quot;typography&quot;:{{&quot;fontSize&quot;:&quot;var(--wp--preset--font-size--medium)&quot;}}}}\" \
         data-wp-interactive=\"woocommerce/mini-cart\" \
         data-wp-init=\"callbacks.setupJQueryEventBridge\" \
         data-wp-on-document--wc-blocks_added_to_cart=\"woocommerce::actions.refreshCartItems\" \
         data-wp-on-document--wc-blocks_removed_from_cart=\"woocommerce::actions.refreshCartItems\" \
         data-wp-watch=\"callbacks.disableScrollingOnBody\" \
         data-wp-init---mark-as-hydrated=\"callbacks.markAsHydrated\" \
         data-wp-context=\"{{&quot;productCountVisibility&quot;:&quot;greater_than_zero&quot;}}\" \
         class=\"wc-block-mini-cart wp-block-woocommerce-mini-cart \" \
         style=\"font-size: var(--wp--preset--font-size--medium);\">\n\
         \t<button aria-label=\"Number of items in the cart: {count}\" \
         data-wp-on--click=\"actions.openDrawer\" \
         data-wp-bind--aria-label=\"state.buttonAriaLabel\" \
         class=\"wc-block-mini-cart__button\">\n\
         \t\t<span class=\"wc-block-mini-cart__quantity-badge\">\n\
         \t\t\t<svg xmlns=\"http://www.w3.org/2000/svg\" fill=\"currentColor\" class=\"wc-block-mini-cart__icon\" viewBox=\"0 0 32 32\"><circle cx=\"12.667\" cy=\"24.667\" r=\"2\"/><circle cx=\"23.333\" cy=\"24.667\" r=\"2\"/><path fill-rule=\"evenodd\" d=\"M9.285 10.036a1 1 0 0 1 .776-.37h15.272a1 1 0 0 1 .99 1.142l-1.333 9.333A1 1 0 0 1 24 21H12a1 1 0 0 1-.98-.797L9.083 10.87a1 1 0 0 1 .203-.834m2.005 1.63L12.814 19h10.319l1.047-7.333z\" clip-rule=\"evenodd\"/><path fill-rule=\"evenodd\" d=\"M5.667 6.667a1 1 0 0 1 1-1h2.666a1 1 0 0 1 .984.82l.727 4a1 1 0 1 1-1.967.359l-.578-3.18H6.667a1 1 0 0 1-1-1\" clip-rule=\"evenodd\"/></svg>\n\
         \t\t\t<span{hidden_attr} \
         data-wp-style--background-color=\"state.badgeBackgroundColor\" \
         data-wp-style--color=\"state.badgeTextColor\" \
         data-wp-bind--hidden=\"!state.badgeIsVisible\" \
         data-wp-text=\"state.totalItemsInCart\" \
         class=\"wc-block-mini-cart__badge\" \
         style=\"\">{count}</span>\n\
         \t\t</span>\n\
         \t</button>\n\
         </div>"
    )
}

/// Render WooCommerce 11.3.1's real Interactivity API Mini-Cart slide-out drawer overlay
/// (matching PHP's exact `woocommerce/mini-cart` + `woocommerce/mini-cart-contents` SSR markup).
pub fn render_wc_mini_cart_drawer(site_base: &str) -> String {
    let base = esc(site_base.trim_end_matches('/'));
    format!(
        r#"<div
			data-wp-interactive="woocommerce/mini-cart"
			data-wp-router-region='{{ "id": "woocommerce/mini-cart-overlay", "attachTo": "body" }}'
			data-wp-key="wc-mini-cart-overlay"
			data-wp-on--click="actions.overlayCloseDrawer"
			data-wp-on--keydown="actions.handleOverlayKeydown"
			data-wp-watch="callbacks.focusFirstElement"
			data-wp-class--wc-block-components-drawer__screen-overlay--with-slide-in="state.isOpen"
			data-wp-class--wc-block-components-drawer__screen-overlay--is-hidden="!state.isOpen"
			class="wc-block-components-drawer__screen-overlay wc-block-components-drawer__screen-overlay--with-slide-out wc-block-components-drawer__screen-overlay--is-hidden"
		>
			<div aria-hidden="true" aria-modal="false"
				data-wp-bind--role="state.drawerRole"
				data-wp-bind--aria-modal="state.isOpen"
				data-wp-bind--aria-hidden="!state.isOpen"
				data-wp-bind--tabindex="state.drawerTabIndex"
				class="wc-block-mini-cart__drawer wc-block-components-drawer is-mobile"
			>
				<div class="wc-block-components-drawer__content">
					<div class="wc-block-mini-cart__template-part">
						<div data-block-name="woocommerce/mini-cart-contents" class="wp-block-woocommerce-mini-cart-contents" data-wp-interactive="woocommerce/mini-cart-contents" data-wp-style--background-color="woocommerce/mini-cart::state.contentsBackgroundColor">
							<div class="wc-block-components-drawer__close-wrapper">
								<button data-wp-on--click="woocommerce/mini-cart::actions.closeDrawer" class="wc-block-components-button wp-element-button wc-block-components-drawer__close contained" aria-label="Close" type="button">
									<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" aria-hidden="true" focusable="false">
										<path d="M13 11.8l6.1-6.3-1-1-6.1 6.2-6.1-6.2-1 1 6.1 6.3-6.5 6.7 1 1 6.5-6.6 6.5 6.6 1-1z"></path>
									</svg>
								</button>
							</div>
							<div data-block-name="woocommerce/filled-mini-cart-contents-block" class="wp-block-woocommerce-filled-mini-cart-contents-block" data-wp-interactive="woocommerce/mini-cart" data-wp-context="woocommerce/store-notices::{{&quot;notices&quot;:[]}}" data-wp-bind--hidden="state.cartIsEmpty">
								<div
									class="wc-block-components-notices"
									data-wp-interactive="woocommerce/store-notices"
								><template
										data-wp-each--notice="context.notices"
										data-wp-each-key="context.notice.id"
									>
										<div
											class="wc-block-components-notice-banner"
											data-wp-class--is-error="state.isError"
											data-wp-class--is-success="state.isSuccess"
											data-wp-class--is-info="state.isInfo"
											data-wp-class--is-dismissible="context.notice.dismissible"
											data-wp-bind--role="state.role"
											data-wp-watch="callbacks.injectIcon"
										>
											<div class="wc-block-components-notice-banner__content">
												<span data-wp-init="callbacks.renderNoticeContent"></span>
											</div>
											<button
												data-wp-bind--hidden="!context.notice.dismissible"
												class="wc-block-components-button wp-element-button wc-block-components-notice-banner__dismiss contained"
												aria-label="Dismiss this notice"
												data-wp-on--click="actions.removeNotice"
											>
												<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
													<path d="M13 11.8l6.1-6.3-1-1-6.1 6.2-6.1-6.2-1 1 6.1 6.3-6.5 6.7 1 1 6.5-6.6 6.5 6.6 1-1z" />
												</svg>
											</button>
										</div>
									</template>
								</div>
								<h2 data-block-name="woocommerce/mini-cart-title-block" class="wc-block-mini-cart__title wp-block-woocommerce-mini-cart-title-block">
									<span data-block-name="woocommerce/mini-cart-title-label-block" class="wp-block-woocommerce-mini-cart-title-label-block">Your cart</span>
									<span data-block-name="woocommerce/mini-cart-title-items-counter-block" class="wp-block-woocommerce-mini-cart-title-items-counter-block" data-wp-text="state.itemsInCartText" data-wp-interactive="woocommerce/mini-cart-title-items-counter-block">(items: 0)</span>
								</h2>
								<div data-block-name="woocommerce/mini-cart-items-block" class="wc-block-mini-cart__items wp-block-woocommerce-mini-cart-items-block" tabindex="-1">
									<div data-block-name="woocommerce/mini-cart-products-table-block" class="wc-block-mini-cart__products-table wp-block-woocommerce-mini-cart-products-table-block" data-wp-interactive="woocommerce/mini-cart-products-table-block">
										<table class="wc-block-cart-items wc-block-mini-cart-items" tabindex="-1">
											<caption class="screen-reader-text">
												<h2>Products in cart</h2>
											</caption>
											<thead>
												<tr class="wc-block-cart-items__header">
													<th class="wc-block-cart-items__header-image">
														<span>Product</span>
													</th>
													<th class="wc-block-cart-items__header-product">
														<span>Details</span>
													</th>
													<th class="wc-block-cart-items__header-total">
														<span>Total</span>
													</th>
												</tr>
											</thead>
											<tbody>
												<template
													data-wp-each--cart-item="woocommerce::state.cart.items"
													data-wp-each-key="state.cartItem.key"
												>
													<tr
														class="wc-block-cart-items__row"
														data-wp-bind--hidden="!state.cartItem.key"
														data-wp-run="callbacks.filterCartItemClass"
														tabindex="-1"
													>
														<td data-wp-context='{{ "isImageHidden": false }}' class="wc-block-cart-item__image" aria-hidden="true">
															<img
																data-wp-bind--hidden="!state.isProductHiddenFromCatalog"
																data-wp-bind--src="state.itemThumbnail"
																data-wp-bind--alt="state.cartItemName"
																data-wp-bind--srcset="state.itemSrcset"
																data-wp-bind--sizes="state.itemSizes"
																data-wp-on--error="actions.hideImage"
															>
															<a data-wp-bind--hidden="state.isProductHiddenFromCatalog" data-wp-bind--href="state.cartItem.permalink" tabindex="-1">
																<img
																	data-wp-bind--hidden="context.isImageHidden"
																	data-wp-bind--src="state.itemThumbnail"
																	data-wp-bind--alt="state.cartItemName"
																	data-wp-bind--srcset="state.itemSrcset"
																	data-wp-bind--sizes="state.itemSizes"
																	data-wp-on--error="actions.hideImage"
																>
															</a>
														</td>
														<td class="wc-block-cart-item__product">
															<div class="wc-block-cart-item__wrap">
																<span data-wp-bind--hidden="!state.isProductHiddenFromCatalog" data-wp-text="state.cartItemName" class="wc-block-components-product-name"></span>
																<a data-wp-bind--hidden="state.isProductHiddenFromCatalog" data-wp-text="state.cartItemName" data-wp-bind--href="state.cartItem.permalink" class="wc-block-components-product-name"></a>
																<div data-wp-bind--hidden="!state.cartItem.show_backorder_badge" class="wc-block-components-product-badge wc-block-components-product-backorder-badge">
																	Available on backorder
																</div>
																<div class="wc-block-cart-item__prices">
																	<span data-wp-bind--hidden="!state.cartItemHasDiscount" class="price wc-block-components-product-price">
																		<span data-wp-text="state.beforeItemPrice"></span>
																		<span class="screen-reader-text">Previous price:</span>
																		<del data-wp-text="state.priceWithoutDiscount" class="wc-block-components-product-price__regular notranslate" translate="no"></del>
																		<span class="screen-reader-text">Discounted price:</span>
																		<ins data-wp-text="state.itemPrice" class="wc-block-components-product-price__value is-discounted notranslate" translate="no"></ins>
																		<span data-wp-text="state.afterItemPrice"></span>
																	</span>
																	<span data-wp-bind--hidden="state.cartItemHasDiscount" class="price wc-block-components-product-price">
																		<span data-wp-text="state.beforeItemPrice"></span>
																		<span data-wp-text="state.itemPrice" class="wc-block-formatted-money-amount wc-block-components-formatted-money-amount wc-block-components-product-price__value notranslate" translate="no"></span>
																		<span data-wp-text="state.afterItemPrice"></span>
																	</span>
																</div>
																<div class="wc-block-components-product-metadata">
																	<div data-wp-watch="callbacks.itemShortDescription">
																		<div class="wc-block-components-product-metadata__description"></div>
																	</div>
																	<div
																		data-wp-context='{{"dataProperty":"item_data"}}'
																		class="wc-block-components-product-details"
																		data-wp-bind--hidden="state.shouldHideProductDetails"
																	>
																		<template
																			data-wp-each--item-data="state.cartItem.item_data"
																			data-wp-each-key="state.cartItemDataKey"
																		>
																			<span
																				data-wp-bind--hidden="state.cartItemDataAttrHidden"
																				data-wp-bind--class="state.cartItemDataAttr.className"
																			>
																				<span class="wc-block-components-product-details__name" data-wp-watch="callbacks.itemDataNameInnerHTML"></span>
																				<span class="wc-block-components-product-details__value" data-wp-watch="callbacks.itemDataValueInnerHTML"></span>
																				<span aria-hidden="true" data-wp-bind--hidden="state.isLastCartItemDataAttr"> / </span>
																			</span>
																		</template>
																	</div>
																	<div
																		data-wp-context='{{"dataProperty":"variation"}}'
																		class="wc-block-components-product-details"
																		data-wp-bind--hidden="state.shouldHideProductDetails"
																	>
																		<template
																			data-wp-each--item-data="state.cartItem.variation"
																			data-wp-each-key="state.cartItemDataKey"
																		>
																			<span
																				data-wp-bind--hidden="state.cartItemDataAttrHidden"
																				data-wp-bind--class="state.cartItemDataAttr.className"
																			>
																				<span class="wc-block-components-product-details__name" data-wp-text="state.cartItemDataAttr.name"></span>
																				<span class="wc-block-components-product-details__value" data-wp-text="state.cartItemDataAttr.value"></span>
																				<span aria-hidden="true" data-wp-bind--hidden="state.isLastCartItemDataAttr"> / </span>
																			</span>
																		</template>
																	</div>
																</div>
																<div class="wc-block-cart-item__quantity">
																	<div class="wc-block-components-quantity-selector" data-wp-bind--hidden="state.cartItem.sold_individually">
																		<button
																			data-wp-bind--disabled="state.minimumReached"
																			data-wp-on--click="actions.decrementQuantity"
																			data-wp-bind--aria-label="state.reduceQuantityLabel"
																			data-wp-bind--hidden="!state.cartItem.quantity_limits.editable"
																			class="wc-block-components-quantity-selector__button wc-block-components-quantity-selector__button--minus"
																		>
																			−
																		</button>
																		<input
																			data-wp-on--input="actions.overrideInvalidQuantity"
																			data-wp-on--change="actions.changeQuantity"
																			data-wp-bind--aria-label="state.quantityDescriptionLabel"
																			data-wp-bind--min="state.cartItem.quantity_limits.minimum"
																			data-wp-bind--max="state.cartItem.quantity_limits.maximum"
																			data-wp-bind--value="state.cartItem.quantity"
																			data-wp-bind--readonly="!state.cartItem.quantity_limits.editable"
																			class="wc-block-components-quantity-selector__input"
																			type="number"
																			step="1"
																		>
																		<button
																			data-wp-bind--disabled="state.maximumReached"
																			data-wp-on--click="actions.incrementQuantity"
																			data-wp-bind--aria-label="state.increaseQuantityLabel"
																			data-wp-bind--hidden="!state.cartItem.quantity_limits.editable"
																			class="wc-block-components-quantity-selector__button wc-block-components-quantity-selector__button--plus"
																		>
																			+
																		</button>
																	</div>
																	<button
																		data-wp-bind--hidden="!state.itemShowRemoveItemLink"
																		data-wp-on--click="actions.removeItemFromCart"
																		data-wp-bind--aria-label="state.removeFromCartLabel"
																		class="wc-block-cart-item__remove-link"
																	>
																		<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" aria-hidden="true" focusable="false">
																			<path fill-rule="evenodd" clip-rule="evenodd" d="M12 5.5A2.25 2.25 0 0 0 9.878 7h4.244A2.251 2.251 0 0 0 12 5.5ZM12 4a3.751 3.751 0 0 0-3.675 3H5v1.5h1.27l.818 8.997a2.75 2.75 0 0 0 2.739 2.501h4.347a2.75 2.75 0 0 0 2.738-2.5L17.73 8.5H19V7h-3.325A3.751 3.751 0 0 0 12 4Zm4.224 4.5H7.776l.806 8.861a1.25 1.25 0 0 0 1.245 1.137h4.347a1.25 1.25 0 0 0 1.245-1.137l.805-8.861Z"/>
																		</svg>
																	</button>
																</div>
															</div>
														</td>
														<td class="wc-block-cart-item__total">
															<div class="wc-block-cart-item__total-price-and-sale-badge-wrapper">
																<span class="price wc-block-components-product-price">
																	<span data-wp-text="state.lineItemTotal" class="wc-block-formatted-money-amount wc-block-components-formatted-money-amount wc-block-components-product-price__value notranslate" translate="no"></span>
																</span>
																<div
																	data-wp-bind--hidden="!state.cartItemHasDiscount"
																	class="wc-block-components-product-badge wc-block-components-sale-badge"
																>
																	Save <span data-wp-text="state.lineItemDiscount" class="wc-block-formatted-money-amount wc-block-components-formatted-money-amount"></span>
																</div>
															</div>
														</td>
													</tr>
												</template>
											</tbody>
										</table>
									</div>
								</div>
								<div data-block-name="woocommerce/mini-cart-footer-block" class="wc-block-mini-cart__footer wp-block-woocommerce-mini-cart-footer-block" data-wp-interactive="woocommerce/mini-cart-footer-block">
									<div class="wc-block-components-totals-item wc-block-mini-cart__footer-subtotal" data-wp-bind--aria-busy="woocommerce/mini-cart::state.isCartUpdating">
										<span class="wc-block-components-totals-item__label">Subtotal</span>
										<span data-wp-text="woocommerce/mini-cart::state.formattedSubtotal" data-wp-class--is-loading="woocommerce/mini-cart::state.isCartUpdating" data-wp-bind--aria-hidden="woocommerce/mini-cart::state.isCartUpdating" class="wc-block-formatted-money-amount wc-block-components-formatted-money-amount wc-block-components-totals-item__value notranslate">$0.00</span>
										<span class="screen-reader-text" hidden data-wp-bind--hidden="woocommerce/mini-cart::!state.isCartUpdating">Updating</span>
										<div class="wc-block-components-totals-item__description">Shipping and discounts calculated at checkout.</div>
									</div>
									<div class="wc-block-mini-cart__footer-actions">
										<a data-block-name="woocommerce/mini-cart-cart-button-block" class="wc-block-components-button wp-element-button wc-block-mini-cart__footer-cart is-style-outline wp-block-woocommerce-mini-cart-cart-button-block" href="{base}/cart/">
											<div class="wc-block-components-button__text">Cart</div>
										</a>
										<a data-block-name="woocommerce/mini-cart-checkout-button-block" class="wc-block-components-button wp-element-button wc-block-mini-cart__footer-checkout wp-block-woocommerce-mini-cart-checkout-button-block" href="{base}/checkout/" data-wp-bind--aria-disabled="woocommerce/mini-cart::state.isCartUpdating" data-wp-on--click="woocommerce/mini-cart::actions.preventCheckoutWhileUpdating">
											<div class="wc-block-components-button__text">Checkout</div>
										</a>
									</div>
								</div>
							</div>
							<div aria-hidden="true" hidden data-block-name="woocommerce/empty-mini-cart-contents-block" class="wp-block-woocommerce-empty-mini-cart-contents-block" data-wp-bind--aria-hidden="!state.cartIsEmpty" data-wp-bind--hidden="!state.cartIsEmpty" data-wp-interactive="woocommerce/mini-cart">
								<div class="wc-block-mini-cart__empty-cart-wrapper">
									<h2 class="wp-block-heading has-text-align-center">Your cart is empty</h2>
									<div data-block-name="woocommerce/mini-cart-shopping-button-block" class="wp-block-button has-text-align-center">
										<a href="{base}/shop/" class="wp-block-button__link wp-element-button wc-block-mini-cart__shopping-button wp-block-woocommerce-mini-cart-shopping-button-block">Return to shop</a>
									</div>
								</div>
							</div>
						</div>
					</div>
				</div>
			</div>
		</div>"#
    )
}

fn render_wc_core_scripts<C: PluginHost>(cx: &mut C) -> String {
    let ajax_nonce = cx.host_create_nonce("wprs_commerce_nonce");
    let checkout_nonce = cx.host_create_nonce("woocommerce-process_checkout");
    let update_order_review_nonce = cx.host_create_nonce("update-order-review");
    let apply_coupon_nonce = cx.host_create_nonce("apply-coupon");
    let remove_coupon_nonce = cx.host_create_nonce("remove-coupon");
    let update_shipping_method_nonce = cx.host_create_nonce("update-shipping-method");
    let woo_params = json!({
        "ajax_url": "/wp-admin/admin-ajax.php",
        "wc_ajax_url": "/?wc-ajax=%%endpoint%%",
        "nonce": ajax_nonce,
        "wprs_commerce_nonce": ajax_nonce,
        "checkout_nonce": checkout_nonce,
        "update_order_review_nonce": update_order_review_nonce,
        "apply_coupon_nonce": apply_coupon_nonce,
        "remove_coupon_nonce": remove_coupon_nonce,
        "update_shipping_method_nonce": update_shipping_method_nonce,
        "i18n_password_show": "Show password",
        "i18n_password_hide": "Hide password"
    });

    format!(
        "<script src=\"/wp-includes/js/jquery/jquery.min.js?ver=3.7.1\" id=\"jquery-core-js\"></script>\n\
         <script src=\"/wp-includes/js/jquery/jquery-migrate.min.js?ver=3.4.1\" id=\"jquery-migrate-js\"></script>\n\
         <script src=\"{base}/js/jquery-blockui/jquery.blockUI.min.js?ver=2.7.0-wc.{ver}\" id=\"jquery-blockui-js\"></script>\n\
         <script src=\"{base}/js/js-cookie/js.cookie.min.js?ver=2.1.4-wc.{ver}\" id=\"js-cookie-js\"></script>\n\
         <script id=\"woocommerce-js-extra\">var woocommerce_params = {woo};</script>\n\
         <script src=\"{base}/js/frontend/woocommerce.min.js?ver={ver}\" id=\"woocommerce-js\"></script>",
        base = WC_ASSETS_BASE,
        ver = WC_ASSET_VERSION,
        woo = safe_inline_json(&woo_params),
    )
}

fn render_header_account_and_mini_cart(
    site_base: &str,
    cart_count: i32,
    is_logged_in: bool,
    enable_mini_cart: bool,
) -> String {
    let account_label = if is_logged_in { "My Account" } else { "Login" };
    let account_btn = format!(
        "<div data-block-name=\"woocommerce/customer-account\" data-display-style=\"icon_only\" data-icon-class=\"wc-block-customer-account__account-icon\" data-icon-style=\"line\" data-style=\"{{&quot;typography&quot;:{{&quot;fontSize&quot;:&quot;var(--wp--preset--font-size--medium)&quot;}}}}\" class=\"wp-block-woocommerce-customer-account \" style=\"font-size: var(--wp--preset--font-size--medium);\">\
           <a class=\"wc-block-customer-account__link\" href=\"{base}/my-account/\" aria-label=\"{account_label}\">\
             <div class=\"wc-block-customer-account__visual\">\
               <svg class=\"wc-block-customer-account__account-icon\" viewBox=\"1 1 29 29\" fill=\"none\" xmlns=\"http://www.w3.org/2000/svg\">\
                 <circle cx=\"16\" cy=\"10.5\" r=\"3.5\" stroke=\"currentColor\" stroke-width=\"2\" fill=\"none\"/>\
                 <path fill-rule=\"evenodd\" clip-rule=\"evenodd\" d=\"M11.5 18.5H20.5C21.8807 18.5 23 19.6193 23 21V25.5H25V21C25 18.5147 22.9853 16.5 20.5 16.5H11.5C9.01472 16.5 7 18.5147 7 21V25.5H9V21C9 19.6193 10.1193 18.5 11.5 18.5Z\" fill=\"currentColor\"/>\
               </svg>\
             </div>\
           </a>\
         </div>",
        base = esc(site_base),
    );
    if !enable_mini_cart {
        return format!("<div class=\"wprs-wc-header-actions\">{account_btn}</div>");
    }
    let mini_cart_btn = render_wc_mini_cart_button(cart_count);
    format!("<div class=\"wprs-wc-header-actions\">{account_btn}{mini_cart_btn}</div>")
}

fn inject_mini_cart_into_header(header_html: &str, mini_cart_html: &str) -> String {
    if mini_cart_html.is_empty() || header_html.contains("wc-block-mini-cart") {
        return header_html.to_owned();
    }
    if let Some(pos) = header_html.rfind("</nav>") {
        let idx = pos + "</nav>".len();
        let mut out = String::with_capacity(header_html.len() + mini_cart_html.len());
        out.push_str(&header_html[..idx]);
        out.push_str(mini_cart_html);
        out.push_str(&header_html[idx..]);
        return out;
    }
    if let Some(pos) = header_html.rfind("</header>") {
        let mut out = String::with_capacity(header_html.len() + mini_cart_html.len());
        out.push_str(&header_html[..pos]);
        out.push_str(mini_cart_html);
        out.push_str(&header_html[pos..]);
        return out;
    }
    format!("{header_html}{mini_cart_html}")
}

fn render_fallback_block_header(site_base: &str, store_name: &str) -> String {
    let base = esc(site_base);
    format!(
        "<header class=\"wp-block-template-part\">\
           <div class=\"wp-block-group alignfull is-layout-flow\">\
             <div class=\"wp-block-group has-global-padding is-layout-constrained\">\
               <div class=\"wp-block-group alignwide is-content-justification-space-between is-nowrap is-layout-flex\" style=\"padding-top:1.5rem;padding-bottom:1.5rem;display:flex;align-items:center;justify-content:space-between;gap:1.5rem\">\
                 <p class=\"wp-block-site-title\" style=\"margin:0;font-weight:600\"><a href=\"{base}/\" rel=\"home\">{name}</a></p>\
                 <div class=\"wp-block-group is-content-justification-right is-nowrap is-layout-flex\" style=\"display:flex;align-items:center;gap:1.25rem\">\
                   <nav class=\"wp-block-navigation is-layout-flex\" aria-label=\"Primary\">\
                     <ul class=\"wp-block-navigation__container\" style=\"display:flex;list-style:none;margin:0;padding:0;gap:1.25rem\">\
                       <li class=\"wp-block-navigation-item\"><a class=\"wp-block-navigation-item__content\" href=\"{base}/shop/\">Shop</a></li>\
                       <li class=\"wp-block-navigation-item\"><a class=\"wp-block-navigation-item__content\" href=\"{base}/cart/\">Cart</a></li>\
                       <li class=\"wp-block-navigation-item\"><a class=\"wp-block-navigation-item__content\" href=\"{base}/checkout/\">Checkout</a></li>\
                       <li class=\"wp-block-navigation-item\"><a class=\"wp-block-navigation-item__content\" href=\"{base}/my-account/\">My account</a></li>\
                     </ul>\
                   </nav>\
                 </div>\
               </div>\
             </div>\
           </div>\
         </header>",
        name = esc(store_name),
    )
}

fn render_fallback_block_footer(store_name: &str) -> String {
    format!(
        "<footer class=\"wp-block-template-part\">\
           <div class=\"wp-block-group has-global-padding is-layout-constrained\" style=\"padding-top:3rem;padding-bottom:3rem\">\
             <div class=\"wp-block-group alignwide is-content-justification-space-between is-layout-flex\" style=\"display:flex;justify-content:space-between;font-size:0.875rem\">\
               <p style=\"margin:0\">{name}</p>\
               <p style=\"margin:0\">Powered by WordPress</p>\
             </div>\
           </div>\
         </footer>",
        name = esc(store_name),
    )
}

const BLOCKTHEME_COMPAT_CSS: &str = r#"<style id="wprs-wc-blocktheme-compat">
.wprs-wc-header-actions{display:inline-flex;align-items:center;gap:0.25rem}
body.woocommerce-cart h1.wp-block-post-title.alignwide{max-width:var(--wp--style--global--wide-size,1340px);width:100%;margin-left:auto;margin-right:auto}
.woocommerce .woocommerce-order,.woocommerce-account .woocommerce{width:100%}
.woocommerce ul.products,.wc-block-product-template.wc-block-product-template__responsive{clear:both;display:grid!important;grid-template-columns:repeat(3,minmax(0,1fr))!important;gap:1.25rem!important;list-style:none!important;margin:0 0 2rem!important;padding:0!important;width:100%!important}
.woocommerce ul.products.columns-2,.wc-block-product-template.wc-block-product-template__responsive.columns-2{grid-template-columns:repeat(2,minmax(0,1fr))!important}
.woocommerce ul.products.columns-4,.wc-block-product-template.wc-block-product-template__responsive.columns-4{grid-template-columns:repeat(4,minmax(0,1fr))!important}
.woocommerce div.product .product_meta{display:flex;flex-wrap:wrap;gap:0.5rem 1.25rem;font-size:0.9rem;color:#555;margin-top:1rem}
.woocommerce ul.products::before,.woocommerce ul.products::after,.wc-block-product-template::before,.wc-block-product-template::after{display:none!important}
.woocommerce ul.products li.product,.wc-block-product-template li.wc-block-product{width:100%!important;max-width:none!important;margin:0!important;float:none!important;text-align:center;display:flex;flex-direction:column;align-items:center}
.wc-block-product-template .wc-block-components-product-image,.wc-block-product-template .wc-block-components-product-image a,.wc-block-product-template .wc-block-components-product-image img{width:100%!important;height:auto!important;aspect-ratio:1/1!important;object-fit:cover!important;display:block}
.wc-block-product-template .wc-block-components-product-image{position:relative;margin-bottom:0.75rem}
.wc-block-product-template .wp-block-post-title{font-size:1rem;font-weight:500;margin:0 0 0.35rem;line-height:1.4}
.wc-block-product-template .wp-block-post-title a{text-decoration:none;color:inherit}
.wc-block-product-template .wc-block-components-product-price{font-size:0.95rem;margin:0 0 0.75rem;display:block}
.wp-block-woocommerce-product-button .wp-block-button__link.wc-block-components-product-button__button{border-radius:9999px;padding:0.75rem 1.75rem;min-width:116px;white-space:nowrap;font-weight:500}
.wp-block-woocommerce-product-button a.added_to_cart{display:inline-block;margin-top:0.5rem;text-decoration:underline;color:inherit;font-size:0.875rem}
.woocommerce div.product form.cart{display:flex;align-items:stretch;gap:0.65rem;flex-wrap:wrap;margin:1.5rem 0}
.woocommerce div.product form.cart .quantity .qty{width:3.8rem;height:44px;padding:0 0.5rem;border:1px solid #949494;border-radius:2px;font-size:1rem;text-align:center;box-sizing:border-box}
.woocommerce div.product form.cart .single_add_to_cart_button{height:44px;padding:0 1.5rem;background:#111;color:#fff;border:0;border-radius:0;font-size:0.95rem;font-weight:500;cursor:pointer}
.woocommerce div.product .woocommerce-tabs ul.tabs{padding:0!important;margin:0 0 1.5rem!important;border-bottom:1px solid #e0e0e0}
.woocommerce div.product .woocommerce-tabs ul.tabs::before{display:none!important}
.woocommerce div.product .woocommerce-tabs ul.tabs li{background:transparent!important;border:0!important;border-radius:0!important;margin:0 1.5rem 0 0!important;padding:0!important}
.woocommerce div.product .woocommerce-tabs ul.tabs li::before,.woocommerce div.product .woocommerce-tabs ul.tabs li::after{display:none!important}
.woocommerce div.product .woocommerce-tabs ul.tabs li a{padding:0.75rem 0!important;font-weight:600;color:#646970;border-bottom:2px solid transparent;display:inline-block}
.woocommerce div.product .woocommerce-tabs ul.tabs li.active a{color:#111;border-bottom-color:#111}
@media(max-width:782px){.woocommerce ul.products,.wc-block-product-template.wc-block-product-template__responsive{grid-template-columns:repeat(2,minmax(0,1fr))!important}}
</style>"#;
