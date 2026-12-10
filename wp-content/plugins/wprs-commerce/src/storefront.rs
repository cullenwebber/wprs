#![allow(dead_code)]
//! Server-rendered storefront routes (`/shop`, `/product/<slug>`, `/product-category/<slug>`,
//! `/product-tag/<slug>`, `/cart`, `/checkout`, `/checkout/order-pay/<id>`,
//! `/checkout/order-received/<id>`, `/order-tracking`, `/my-account`,
//! `/my-account/view-order/<id>`, `/my-account/lost-password`, Stripe webhook)
//! and all 19 official WooCommerce-compatible shortcodes.

use crate::cart::{
    Address, CartSession, CartTotals, add_to_cart, apply_coupon_to_cart,
    compute_cart_totals_with_context, load_session, remove_cart_item, remove_coupon_from_cart,
    resolve_session_key, save_session, session_cookie_header, update_cart_item,
};
use crate::catalog::{
    Product, ProductCategory, ProductFilter, ProductReview, ProductType, create_review,
    get_category_by_slug, get_product, get_product_by_slug, list_categories, list_grouped_children,
    list_products, list_reviews, list_variations, slugify,
};
use crate::orders::{
    CheckoutInput, Order, add_order_note, get_order, list_order_notes, place_order_from_cart,
};
use crate::payments::{
    enabled_gateways, enabled_gateways_with_custom, find_gateway, handle_stripe_webhook,
    process_payment,
};
use crate::schema::{ensure_schema, format_unix, now_utc_str, row_i64, sql_str};
use crate::settings::{CommerceSettings, load_settings_arc};
use std::fmt::Write as _;
use std::sync::Arc;
use wprs_php::{Key, PhpArray, Value};
use wprs_sdk::{
    FrontendRouteHandler, PluginFrontendRequest, PluginFrontendResponse, PluginHost,
    SharedShortcodeGroup, ShortcodeCallback, ShortcodeRegistration,
    register_frontend_route_matching, register_shared_shortcodes,
};

const CHECKOUT_NONCE_ACTION: &str = "wprs_commerce_checkout";
const ORDER_PAY_NONCE_ACTION: &str = "wprs_commerce_order_pay";
const ORDER_TRACKING_NONCE_ACTION: &str = "wprs_commerce_order_tracking";

const COMMERCE_SHORTCODE_TAGS: &[&str] = &[
    "wprs_shop",
    "products",
    "wprs_cart",
    "woocommerce_cart",
    "wprs_checkout",
    "woocommerce_checkout",
    "wprs_my_account",
    "woocommerce_my_account",
    "wprs_product",
    "product",
    "product_page",
    "product_category",
    "product_categories",
    "add_to_cart",
    "add_to_cart_url",
    "recent_products",
    "sale_products",
    "best_selling_products",
    "top_rated_products",
    "featured_products",
    "product_attribute",
    "related_products",
    "shop_messages",
    "woocommerce_messages",
    "woocommerce_order_tracking",
];

#[inline]
fn has_non_empty_query_param(raw_query: &str, key: &str) -> bool {
    if raw_query.is_empty() {
        return false;
    }
    raw_query.split('&').any(|pair| {
        pair.strip_prefix(key)
            .and_then(|rest| rest.strip_prefix('='))
            .is_some_and(|val| !val.is_empty())
    })
}

/// Zero-allocation matcher for every front-end path and query parameter handled
/// by [`handle_frontend`]. Unrelated pages (such as `/` or `/sample-page/`) skip
/// materializing [`PluginFrontendRequest`] headers, cookies, and body.
pub fn matches_commerce_frontend(path: &str, raw_query: &str) -> bool {
    if !raw_query.is_empty()
        && (has_non_empty_query_param(raw_query, "wc-ajax")
            || has_non_empty_query_param(raw_query, "set_currency")
            || has_non_empty_query_param(raw_query, "add-to-cart"))
    {
        return true;
    }
    let trimmed = path.trim_end_matches('/');
    let p = if trimmed.is_empty() { "/" } else { trimmed };
    matches!(
        p,
        "/shop"
            | "/cart"
            | "/checkout"
            | "/order-tracking"
            | "/my-account"
            | "/wp-sitemap-products-1.xml"
            | "/product-sitemap.xml"
            | "/wp-content/plugins/wprs-commerce/assets/blocks-editor.js"
            | "/wprs-commerce/paypal/return"
            | "/wprs-commerce/download"
            | "/wprs-commerce/webhook/stripe"
    ) || p.starts_with("/product/")
        || p.starts_with("/product-category/")
        || p.starts_with("/product-tag/")
        || p.starts_with("/checkout/order-pay/")
        || p.starts_with("/checkout/order-received/")
        || p.starts_with("/my-account/")
}

pub fn register_storefront_route<C: PluginHost + 'static>(cx: &mut C) {
    let regs = crate::cached_commerce_registrations(cx);
    register_frontend_route_matching(
        cx,
        "wprs-commerce-storefront",
        matches_commerce_frontend,
        Arc::clone(&regs.frontend_route),
    );
}

pub fn register_storefront_shortcodes<C: PluginHost + 'static>(cx: &mut C) {
    let regs = crate::cached_commerce_registrations(cx);
    register_shared_shortcodes(cx, Arc::clone(&regs.shortcodes));
}

pub fn register_storefront_routes_and_shortcodes<C: PluginHost + 'static>(cx: &mut C) {
    let regs = crate::cached_commerce_registrations(cx);
    register_frontend_route_matching(
        cx,
        "wprs-commerce-storefront",
        matches_commerce_frontend,
        Arc::clone(&regs.frontend_route),
    );
    register_shared_shortcodes(cx, Arc::clone(&regs.shortcodes));
}

pub(crate) fn build_frontend_route_handler<C: PluginHost + 'static>() -> FrontendRouteHandler<C> {
    Arc::new(handle_frontend::<C>)
}

pub(crate) fn build_commerce_shortcodes<C: PluginHost + 'static>() -> SharedShortcodeGroup<C> {
    let mut shortcodes = Vec::with_capacity(COMMERCE_SHORTCODE_TAGS.len());
    let mut push = |tag: &str, callback: ShortcodeCallback<C>| {
        shortcodes.push(ShortcodeRegistration {
            tag: tag.to_owned(),
            callback,
        });
    };

    let shop_sc: ShortcodeCallback<C> = Arc::new(
        |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
            render_shop_shortcode(cx, atts)
        },
    );
    push("wprs_shop", Arc::clone(&shop_sc));
    push("products", shop_sc);

    let cart_sc: ShortcodeCallback<C> = Arc::new(
        |cx: &mut C, _atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
            render_cart_fragment(cx, None)
        },
    );
    push("wprs_cart", Arc::clone(&cart_sc));
    push("woocommerce_cart", cart_sc);

    let checkout_sc: ShortcodeCallback<C> = Arc::new(
        |cx: &mut C, _atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
            render_checkout_fragment(cx, None)
        },
    );
    push("wprs_checkout", Arc::clone(&checkout_sc));
    push("woocommerce_checkout", checkout_sc);

    let account_sc: ShortcodeCallback<C> = Arc::new(
        |cx: &mut C, _atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
            render_account_fragment(cx, None)
        },
    );
    push("wprs_my_account", Arc::clone(&account_sc));
    push("woocommerce_my_account", account_sc);

    let single_prod_sc: ShortcodeCallback<C> = Arc::new(
        |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
            render_single_product_shortcode(cx, atts)
        },
    );
    push("wprs_product", Arc::clone(&single_prod_sc));
    push("product", single_prod_sc);

    push(
        "product_page",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_product_page_shortcode(cx, atts)
            },
        ),
    );
    push(
        "product_category",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_product_category_shortcode(cx, atts)
            },
        ),
    );
    push(
        "product_categories",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_product_categories_shortcode(cx, atts)
            },
        ),
    );
    push(
        "add_to_cart",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_add_to_cart_shortcode(cx, atts)
            },
        ),
    );
    push(
        "add_to_cart_url",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_add_to_cart_url_shortcode(cx, atts)
            },
        ),
    );
    push(
        "recent_products",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_recent_products_shortcode(cx, atts)
            },
        ),
    );
    push(
        "sale_products",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_sale_products_shortcode(cx, atts)
            },
        ),
    );
    push(
        "best_selling_products",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_best_selling_products_shortcode(cx, atts)
            },
        ),
    );
    push(
        "top_rated_products",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_top_rated_products_shortcode(cx, atts)
            },
        ),
    );
    push(
        "featured_products",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_featured_products_shortcode(cx, atts)
            },
        ),
    );
    push(
        "product_attribute",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_product_attribute_shortcode(cx, atts)
            },
        ),
    );
    push(
        "related_products",
        Arc::new(
            |cx: &mut C, atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_related_products_shortcode(cx, atts)
            },
        ),
    );

    let messages_sc: ShortcodeCallback<C> = Arc::new(
        |_cx: &mut C, _atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
            render_shop_messages_shortcode()
        },
    );
    push("shop_messages", Arc::clone(&messages_sc));
    push("woocommerce_messages", messages_sc);

    push(
        "woocommerce_order_tracking",
        Arc::new(
            |cx: &mut C, _atts: &PhpArray, _content: Option<&[u8]>, _tag: &str| {
                render_order_tracking_shortcode(cx)
            },
        ),
    );

    SharedShortcodeGroup {
        tags: COMMERCE_SHORTCODE_TAGS,
        shortcodes,
    }
}

fn handle_frontend<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
) -> Option<PluginFrontendResponse> {
    let trimmed = req.path.trim_end_matches('/');
    let path = if trimmed.is_empty() { "/" } else { trimmed };

    // XML Product Sitemap (`/wp-sitemap-products-1.xml` & `/product-sitemap.xml`).
    if path == "/wp-sitemap-products-1.xml" || path == "/product-sitemap.xml" {
        return Some(match crate::sitemap::render_products_sitemap_xml(cx) {
            Ok(xml) => PluginFrontendResponse {
                status: 200,
                headers: vec![(
                    "Content-Type".into(),
                    "application/xml; charset=UTF-8".into(),
                )],
                body: xml.into_bytes(),
            },
            Err(e) => {
                PluginFrontendResponse::html(500, format!("<p>Sitemap error: {}</p>", esc(&e)))
            }
        });
    }

    // Handle WooCommerce `/?wc-ajax=<event>` AJAX requests cleanly before route matching.
    if let Some(wc_ajax_action) = req.get_str("wc-ajax")
        && !wc_ajax_action.trim().is_empty()
    {
        return Some(crate::admin_ajax::handle_wc_ajax_frontend(
            cx,
            req,
            wc_ajax_action.trim(),
        ));
    }

    // Serve Gutenberg block-editor registration JS as a compiled-in fallback for any install root.
    if path == "/wp-content/plugins/wprs-commerce/assets/blocks-editor.js" {
        return Some(PluginFrontendResponse {
            status: 200,
            headers: vec![(
                "Content-Type".into(),
                "application/javascript; charset=UTF-8".into(),
            )],
            body: include_str!("../assets/blocks-editor.js")
                .as_bytes()
                .to_vec(),
        });
    }

    // PayPal Orders v2 return/capture endpoint.
    if path == "/wprs-commerce/paypal/return" {
        let settings = load_settings_arc(cx);
        let order_id = req
            .get_str("order_id")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let key = req.get_str("key").unwrap_or_default();
        let token = req.get_str("token").unwrap_or_default();
        let base = cx.host_site_url().trim_end_matches('/').to_owned();
        if ensure_schema(cx).is_err() {
            return Some(PluginFrontendResponse::redirect(format!(
                "{base}/checkout/?err={}",
                url_encode_simple("Store database error")
            )));
        }
        let Some(order) = get_order(cx, order_id).ok().flatten() else {
            return Some(PluginFrontendResponse::redirect(format!(
                "{base}/checkout/?err={}",
                url_encode_simple("Order not found")
            )));
        };
        if key.is_empty()
            || !crate::crypto::constant_time_eq(order.order_key.as_bytes(), key.as_bytes())
        {
            return Some(PluginFrontendResponse::redirect(format!(
                "{base}/checkout/?err={}",
                url_encode_simple("Invalid order key")
            )));
        }
        if !matches!(order.status.as_str(), "pending" | "on-hold")
            || !order.payment_method.eq_ignore_ascii_case("paypal")
        {
            return Some(PluginFrontendResponse::redirect(format!(
                "{base}/checkout/?err={}",
                url_encode_simple("Order is not eligible for PayPal capture")
            )));
        }
        return Some(
            match crate::payments::capture_paypal_order(cx, order_id, &token, &settings) {
                Ok(order) => PluginFrontendResponse::redirect(format!(
                    "{base}/checkout/order-received/{}/?key={}",
                    order.id, order.order_key
                )),
                Err(e) => PluginFrontendResponse::redirect(format!(
                    "{base}/checkout/?err={}",
                    url_encode_simple(&e)
                )),
            },
        );
    }

    // Storefront currency switcher (`?set_currency=EUR`).
    if let Some(code) = req.get_str("set_currency")
        && !code.trim().is_empty()
    {
        let is_https = cx.host_site_url().starts_with("https://");
        let target = if path == "/" { "/shop/" } else { path };
        return Some(
            PluginFrontendResponse::redirect(target.to_string()).with_cookie(
                crate::currencies::currency_cookie_header(
                    &code.trim().to_ascii_uppercase(),
                    is_https,
                ),
            ),
        );
    }

    // Tokenized digital download delivery endpoint.
    if path == "/wprs-commerce/download" {
        let token = req.get_str("token").unwrap_or_default();
        let order_key = req.get_str("order").unwrap_or_default();
        return Some(crate::downloads::serve_tokenized_download(
            cx, &token, &order_key,
        ));
    }

    // Stripe webhook endpoint (raw JSON POST + Stripe-Signature header).
    if path == "/wprs-commerce/webhook/stripe" && req.is_post() {
        let sig = req.header("stripe-signature").unwrap_or("");
        return Some(match handle_stripe_webhook(cx, &req.body, sig) {
            Ok(v) => PluginFrontendResponse {
                status: 200,
                headers: vec![(
                    "Content-Type".into(),
                    "application/json; charset=UTF-8".into(),
                )],
                body: serde_json::to_vec(&v).unwrap_or_else(|_| b"{}".to_vec()),
            },
            Err(err) => PluginFrontendResponse {
                status: 400,
                headers: vec![(
                    "Content-Type".into(),
                    "application/json; charset=UTF-8".into(),
                )],
                body: serde_json::json!({"error": err}).to_string().into_bytes(),
            },
        });
    }

    // Handle quick `?add-to-cart=<id>` link from any storefront page.
    if let Some(add_id_str) = req.get_str("add-to-cart")
        && let Ok(pid) = add_id_str.parse::<i64>()
        && pid > 0
    {
        if ensure_schema(cx).is_err() {
            return None;
        }
        let vid = req
            .param_str("variation_id")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let qty = req
            .param_str("quantity")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(1)
            .max(1);
        let (session_key, _) = resolve_session_key(cx, &req.cookies, req.header("cart-token"));
        let is_https = cx.host_site_url().starts_with("https://");
        if let Ok(mut session) = load_session(cx, &session_key) {
            let notice = match add_to_cart(cx, &mut session, pid, vid, qty) {
                Ok(()) => "added=1".to_string(),
                Err(e) => format!("err={}", url_encode_simple(&e)),
            };
            let base = cx.host_site_url().trim_end_matches('/').to_owned();
            return Some(
                PluginFrontendResponse::redirect(format!("{base}/cart/?{notice}"))
                    .with_cookie(session_cookie_header(&session.session_key, is_https)),
            );
        }
    }

    // Route matching for storefront pages (WooCommerce 11.3.1 active-theme + Blocks parity).
    if path == "/shop" {
        return Some(serve_shop_v11(cx, req, None, None));
    }
    if let Some(slug) = path.strip_prefix("/product-category/")
        && !slug.is_empty()
        && !slug.contains('/')
    {
        return Some(serve_shop_v11(cx, req, Some(slug), None));
    }
    if let Some(slug) = path.strip_prefix("/product-tag/")
        && !slug.is_empty()
        && !slug.contains('/')
    {
        return Some(serve_shop_v11(cx, req, None, Some(slug)));
    }
    if let Some(slug) = path.strip_prefix("/product/")
        && !slug.is_empty()
        && !slug.contains('/')
    {
        return Some(serve_product_v11(cx, req, slug));
    }
    if path == "/cart" {
        if !req.is_post()
            && let Some(resp) = handle_cancel_order_link(cx, req)
        {
            return Some(resp);
        }
        if !req.is_post() {
            if let Err(e) = ensure_schema(cx) {
                return Some(PluginFrontendResponse::html(
                    500,
                    format!("<p>Store error: {}</p>", esc(&e)),
                ));
            }
            let settings = load_settings_arc(cx);
            return Some(crate::storefront_blocks::render_block_cart_page(
                cx, req, &settings,
            ));
        }
        return Some(serve_cart_page(cx, req));
    }
    if path == "/checkout" {
        if !req.is_post() {
            if let Err(e) = ensure_schema(cx) {
                return Some(PluginFrontendResponse::html(
                    500,
                    format!("<p>Store error: {}</p>", esc(&e)),
                ));
            }
            let settings = load_settings_arc(cx);
            return Some(crate::storefront_blocks::render_block_checkout_page(
                cx, req, &settings,
            ));
        }
        return Some(serve_checkout_page(cx, req));
    }
    if let Some(id_str) = path.strip_prefix("/checkout/order-pay/")
        && let Ok(order_id) = id_str.trim_matches('/').parse::<i64>()
    {
        if !req.is_post() {
            return Some(serve_order_pay_v11(cx, req, order_id));
        }
        return Some(serve_order_pay_page(cx, req, order_id));
    }
    if let Some(id_str) = path.strip_prefix("/checkout/order-received/")
        && let Ok(order_id) = id_str.trim_matches('/').parse::<i64>()
    {
        return Some(serve_order_received_v11(cx, req, order_id));
    }
    if path == "/order-tracking" {
        return Some(serve_order_tracking_v11(cx, req));
    }
    if path == "/my-account" {
        return Some(serve_my_account_v11(cx, req, None, None));
    }
    if path == "/my-account/lost-password" {
        if req.is_post() {
            return Some(serve_lost_password_page(cx, req));
        }
        return Some(serve_my_account_v11(cx, req, None, Some("lost-password")));
    }
    if let Some(id_str) = path.strip_prefix("/my-account/view-order/")
        && let Ok(order_id) = id_str.trim_matches('/').parse::<i64>()
    {
        return Some(serve_my_account_v11(
            cx,
            req,
            Some(order_id),
            Some("view-order"),
        ));
    }
    if let Some(ep) = path.strip_prefix("/my-account/")
        && !ep.is_empty()
    {
        return Some(serve_my_account_v11(
            cx,
            req,
            None,
            Some(ep.trim_matches('/')),
        ));
    }
    None
}

fn serve_shop_v11<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    category_slug: Option<&str>,
    tag_slug: Option<&str>,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let active_cat = category_slug.and_then(|s| get_category_by_slug(cx, s).ok().flatten());
    let search = req.get_str("s").unwrap_or_default();
    let orderby = req
        .get_str("orderby")
        .unwrap_or_else(|| "menu_order".into());
    let page = req
        .get_str("paged")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let filter = ProductFilter {
        search: if search.is_empty() {
            None
        } else {
            Some(search)
        },
        category_id: active_cat.as_ref().map(|c| c.id),
        tag_slug: tag_slug.map(str::to_owned),
        status: Some("publish".into()),
        orderby: orderby.clone(),
        page,
        per_page: 12,
        ..Default::default()
    };
    let product_page = list_products(cx, &filter).unwrap_or(crate::catalog::ProductPage {
        products: Vec::new(),
        total: 0,
        page,
        per_page: 12,
    });
    let (title, description, base_url, kind, crumbs) = if let Some(cat) = &active_cat {
        (
            cat.name.clone(),
            cat.description.clone(),
            format!("/product-category/{}/", cat.slug),
            crate::storefront_theme::StorefrontPageKind::Archive,
            vec![
                ("Home".to_string(), Some("/".to_string())),
                ("Shop".to_string(), Some("/shop/".to_string())),
                (cat.name.clone(), None),
            ],
        )
    } else if let Some(ts) = tag_slug {
        let tag_label = crate::tags_attrs::list_tags(cx)
            .unwrap_or_default()
            .into_iter()
            .find(|t| t.slug.eq_ignore_ascii_case(ts))
            .map(|t| t.name)
            .unwrap_or_else(|| ts.to_string());
        (
            tag_label.clone(),
            String::new(),
            format!("/product-tag/{ts}/"),
            crate::storefront_theme::StorefrontPageKind::Archive,
            vec![
                ("Home".to_string(), Some("/".to_string())),
                ("Shop".to_string(), Some("/shop/".to_string())),
                (tag_label, None),
            ],
        )
    } else {
        (
            "Shop".to_string(),
            String::new(),
            "/shop/".to_string(),
            crate::storefront_theme::StorefrontPageKind::Shop,
            vec![
                ("Home".to_string(), Some("/".to_string())),
                ("Shop".to_string(), None),
            ],
        )
    };
    let archive = crate::storefront_templates::ArchiveContext {
        title: &title,
        description: &description,
        breadcrumbs: crumbs,
        orderby: &orderby,
        base_url: &base_url,
        notices_html: "",
        columns: 3,
    };
    let main_html = crate::storefront_templates::render_shop_or_archive_html(
        cx,
        &product_page,
        &settings,
        &archive,
    );
    crate::storefront_theme::storefront_theme_response_with_context(
        cx,
        &settings,
        kind,
        &title,
        &[],
        "",
        &main_html,
        "",
        crate::storefront_theme::ThemeHydration {
            products: Some(&product_page.products),
            ..Default::default()
        },
    )
}

fn serve_product_v11<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    slug: &str,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let Some(product) = get_product_by_slug(cx, slug).ok().flatten() else {
        let html = "<div class=\"woocommerce\"><p class=\"woocommerce-info\">Product not found.</p><p><a class=\"button\" href=\"/shop/\">Return to shop</a></p></div>";
        return crate::storefront_theme::storefront_theme_response_with_context(
            cx,
            &settings,
            crate::storefront_theme::StorefrontPageKind::SingleProduct,
            "Product Not Found",
            &[],
            "",
            html,
            "",
            crate::storefront_theme::ThemeHydration {
                products: Some(&[]),
                ..Default::default()
            },
        );
    };

    let (session_key, mut set_cookie) =
        resolve_session_key(cx, &req.cookies, req.header("cart-token"));
    let is_new_session = set_cookie;
    let is_https = cx.host_site_url().starts_with("https://");
    let mut notices_html = String::new();
    let mut loaded_session: Option<CartSession> = None;

    if req.is_post() {
        let add_pid = req
            .post_str("add-to-cart")
            .or_else(|| req.get_str("add-to-cart"))
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|&id| id > 0);
        let grouped_qty_map = if product.product_type == ProductType::Grouped {
            parse_grouped_quantities(&req.post)
        } else {
            std::collections::HashMap::new()
        };

        if product.product_type == ProductType::Grouped && !grouped_qty_map.is_empty() {
            let children = list_grouped_children(cx, &product).unwrap_or_default();
            let mut added_count = 0i32;
            let mut session = if is_new_session {
                CartSession::new(session_key.clone())
            } else {
                load_session(cx, &session_key)
                    .unwrap_or_else(|_| CartSession::new(session_key.clone()))
            };
            for child in &children {
                if let Some(&qty) = grouped_qty_map.get(&child.id)
                    && qty > 0
                    && add_to_cart(cx, &mut session, child.id, 0, qty).is_ok()
                {
                    added_count += qty;
                }
            }
            loaded_session = Some(session);
            if added_count > 0 {
                set_cookie = true;
                let _ = write!(
                    notices_html,
                    "<div class=\"woocommerce-message\" role=\"alert\"><a href=\"/cart/\" tabindex=\"1\" class=\"button wc-forward\">View cart</a> &ldquo;{}&rdquo; has been added to your cart.</div>",
                    esc(&product.name),
                );
            } else {
                notices_html.push_str(
                    "<ul class=\"woocommerce-error\" role=\"alert\"><li>Please choose the quantity of items you wish to add to your cart&hellip;</li></ul>",
                );
            }
        } else if add_pid.is_some() || req.post_str("wpc_action").as_deref() == Some("add_to_cart")
        {
            let target_pid = add_pid.unwrap_or(product.id);
            let variation_id = req
                .post_str("variation_id")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            let qty = req
                .post_str("quantity")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(1)
                .max(1);
            let mut session = if is_new_session {
                CartSession::new(session_key.clone())
            } else {
                load_session(cx, &session_key)
                    .unwrap_or_else(|_| CartSession::new(session_key.clone()))
            };
            match add_to_cart(cx, &mut session, target_pid, variation_id, qty) {
                Ok(_) => {
                    set_cookie = true;
                    let qty_prefix = if qty > 1 {
                        format!("{qty} &times; ")
                    } else {
                        String::new()
                    };
                    let _ = write!(
                        notices_html,
                        "<div class=\"woocommerce-message\" role=\"alert\"><a href=\"/cart/\" tabindex=\"1\" class=\"button wc-forward\">View cart</a> {qty_prefix}&ldquo;{}&rdquo; has been added to your cart.</div>",
                        esc(&product.name),
                    );
                }
                Err(e) => {
                    let _ = write!(
                        notices_html,
                        "<ul class=\"woocommerce-error\" role=\"alert\"><li>{}</li></ul>",
                        esc(&e),
                    );
                }
            }
            loaded_session = Some(session);
        } else if req.post_str("comment").is_some()
            || req.post_str("wpc_action").as_deref() == Some("submit_review")
        {
            let rating = req
                .post_str("rating")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(5)
                .clamp(1, 5);
            let content = req
                .post_str("comment")
                .or_else(|| req.post_str("review"))
                .unwrap_or_default();
            let uid = cx.host_current_user_id();
            let user_info = if uid > 0 {
                cx.host_user_info(uid)
            } else {
                None
            };
            let author_name = req
                .post_str("author")
                .filter(|s| !s.trim().is_empty())
                .or_else(|| user_info.as_ref().map(|u| u.display_name.clone()))
                .unwrap_or_else(|| "Customer".into());
            let author_email = req
                .post_str("email")
                .filter(|s| !s.trim().is_empty())
                .or_else(|| user_info.as_ref().map(|u| u.email.clone()))
                .unwrap_or_default();
            if !content.trim().is_empty() {
                let _ = create_review(
                    cx,
                    ProductReview {
                        product_id: product.id,
                        user_id: uid as i64,
                        reviewer_name: author_name.trim().to_owned(),
                        reviewer_email: author_email.trim().to_owned(),
                        rating,
                        review_text: content.trim().to_owned(),
                        status: "approved".into(),
                        ..Default::default()
                    },
                );
                notices_html.push_str(
                    "<div class=\"woocommerce-message\" role=\"alert\">Your review has been submitted.</div>",
                );
            }
        }
    }

    if loaded_session.is_none() {
        loaded_session = Some(if is_new_session {
            CartSession::new(session_key.clone())
        } else {
            load_session(cx, &session_key).unwrap_or_else(|_| CartSession::new(session_key.clone()))
        });
    }

    let (main_html, extra_head, extra_footer, visible_products) =
        crate::storefront_templates::render_single_product_html_with_products(
            cx,
            &product,
            &settings,
            &notices_html,
        );
    let mut resp = crate::storefront_theme::storefront_theme_response_with_context(
        cx,
        &settings,
        crate::storefront_theme::StorefrontPageKind::SingleProduct,
        &product.name,
        &[],
        &extra_head,
        &main_html,
        &extra_footer,
        crate::storefront_theme::ThemeHydration {
            session: loaded_session.as_ref(),
            cart_json: None,
            products: Some(&visible_products),
        },
    );
    let effective_session_key = loaded_session
        .as_ref()
        .map(|s| s.session_key.as_str())
        .unwrap_or(&session_key);
    if set_cookie || effective_session_key != session_key {
        resp = resp.with_cookie(session_cookie_header(effective_session_key, is_https));
    }
    resp
}

fn serve_order_received_v11<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    order_id: i64,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let key = req.get_str("key").unwrap_or_default();
    let uid = cx.host_current_user_id();
    let can_manage = crate::roles::can_manage_commerce(cx);
    let order = get_order(cx, order_id).ok().flatten().filter(|o| {
        (!key.is_empty() && crate::crypto::constant_time_eq(o.order_key.as_bytes(), key.as_bytes()))
            || (uid != 0 && o.customer_id == uid)
            || can_manage
    });
    let main_html =
        crate::storefront_templates::render_order_received_html(cx, order.as_ref(), &settings);
    crate::storefront_theme::storefront_theme_response(
        cx,
        &settings,
        crate::storefront_theme::StorefrontPageKind::OrderReceived,
        "Order received",
        &[],
        "",
        &main_html,
        "",
    )
}

fn serve_order_pay_v11<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    order_id: i64,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let key = req.get_str("key").unwrap_or_default();
    let uid = cx.host_current_user_id();
    let can_manage = crate::roles::can_manage_commerce(cx);
    let Some(order) = get_order(cx, order_id).ok().flatten().filter(|o| {
        (!key.is_empty() && crate::crypto::constant_time_eq(o.order_key.as_bytes(), key.as_bytes()))
            || (uid != 0 && o.customer_id == uid)
            || can_manage
    }) else {
        let html = "<div class=\"woocommerce\"><div class=\"woocommerce-error\">Invalid order.</div></div>";
        return crate::storefront_theme::storefront_theme_response(
            cx,
            &settings,
            crate::storefront_theme::StorefrontPageKind::OrderPay,
            "Pay for order",
            &[],
            "",
            html,
            "",
        );
    };
    let nonce = cx.host_create_nonce(ORDER_PAY_NONCE_ACTION);
    let main_html =
        crate::storefront_templates::render_order_pay_html(cx, &order, &settings, "", &nonce);
    crate::storefront_theme::storefront_theme_response(
        cx,
        &settings,
        crate::storefront_theme::StorefrontPageKind::OrderPay,
        "Pay for order",
        &[],
        "",
        &main_html,
        "",
    )
}

fn serve_order_tracking_v11<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let order_id_val = req.param_str("orderid").unwrap_or_default();
    let email_val = req.param_str("order_email").unwrap_or_default();
    let mut notices = String::new();
    let mut tracked: Option<Order> = None;
    if req.is_post() && !order_id_val.is_empty() {
        let provided_nonce = req
            .post_str("woocommerce-order-tracking-nonce")
            .or_else(|| req.post_str("_wpnonce"))
            .unwrap_or_default();
        if !cx.host_verify_nonce(&provided_nonce, ORDER_TRACKING_NONCE_ACTION) {
            notices = "<ul class=\"woocommerce-error\" role=\"alert\"><li>Security check failed. Please refresh the page and try again.</li></ul>".to_string();
        } else {
            let cleaned = order_id_val.trim().trim_start_matches('#');
            let oid = cleaned
                .parse::<i64>()
                .ok()
                .or_else(|| {
                    cleaned
                        .rsplit('-')
                        .next()
                        .and_then(|tail| tail.parse::<i64>().ok())
                })
                .unwrap_or(0);
            if let Ok(Some(ord)) = get_order(cx, oid)
                && ord.billing.email.eq_ignore_ascii_case(email_val.trim())
            {
                tracked = Some(ord);
            } else {
                notices = "<ul class=\"woocommerce-error\" role=\"alert\"><li>Sorry, the order could not be found. Please contact us if you are having difficulty finding your order details.</li></ul>".to_string();
            }
        }
    }
    let nonce = cx.host_create_nonce(ORDER_TRACKING_NONCE_ACTION);
    let main_html = crate::storefront_templates::render_order_tracking_html(
        cx,
        tracked.as_ref(),
        &order_id_val,
        &email_val,
        &notices,
        &nonce,
        &settings,
    );
    crate::storefront_theme::storefront_theme_response(
        cx,
        &settings,
        crate::storefront_theme::StorefrontPageKind::OrderTracking,
        "Order tracking",
        &[],
        "",
        &main_html,
        "",
    )
}

fn serve_my_account_v11<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    view_order_id: Option<i64>,
    endpoint: Option<&str>,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    if let Some(oid) = view_order_id
        && let Some(redirect_resp) =
            crate::my_account::try_handle_order_again_redirect(cx, req, oid)
    {
        return redirect_resp;
    }
    let settings = load_settings_arc(cx);
    // `WC_Form_Handler` parity: save address / account details, then Post/Redirect/Get.
    let mut notices_html = String::new();
    match crate::storefront_templates::handle_my_account_post_v11(cx, req, endpoint, &settings) {
        Some(crate::storefront_templates::MyAccountPostOutcome::Redirect(target)) => {
            return PluginFrontendResponse::redirect(target);
        }
        Some(crate::storefront_templates::MyAccountPostOutcome::Errors(html)) => {
            notices_html = html;
        }
        None => {}
    }
    let main_html = crate::storefront_templates::render_my_account_html(
        cx,
        Some(req),
        view_order_id,
        endpoint,
        &settings,
        &notices_html,
    );
    let (extra_head, extra_footer) =
        crate::storefront_templates::my_account_endpoint_assets(Some(req), endpoint);
    crate::storefront_theme::storefront_theme_response(
        cx,
        &settings,
        crate::storefront_theme::StorefrontPageKind::MyAccount,
        "My account",
        &[],
        &extra_head,
        &main_html,
        &extra_footer,
    )
}

/// Handle WooCommerce's `?cancel_order=true&order=<key>&order_id=<id>&_wpnonce=<nonce>` link
/// from My Account → Orders (`WC_Form_Handler::cancel_order()`).
fn handle_cancel_order_link<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
) -> Option<PluginFrontendResponse> {
    if req.get_str("cancel_order").as_deref() != Some("true") {
        return None;
    }
    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/').to_owned();
    let account_url = format!("{site_base}/my-account/");
    let nonce = req.get_str("_wpnonce").unwrap_or_default();
    let order_id = req
        .get_str("order_id")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0);
    let order_key = req.get_str("order").unwrap_or_default();
    let uid = cx.host_current_user_id();
    if uid == 0 || order_id <= 0 || !cx.host_verify_nonce(&nonce, "woocommerce-cancel_order") {
        return Some(PluginFrontendResponse::redirect(account_url));
    }
    if ensure_schema(cx).is_err() {
        return Some(PluginFrontendResponse::redirect(account_url));
    }
    let Some(order) = crate::orders::get_order(cx, order_id).ok().flatten() else {
        return Some(PluginFrontendResponse::redirect(account_url));
    };
    let owns = (uid != 0 && order.customer_id == uid) || crate::roles::can_manage_commerce(cx);
    if owns
        && !order_key.is_empty()
        && crate::crypto::constant_time_eq(order.order_key.as_bytes(), order_key.as_bytes())
        && matches!(order.status.as_str(), "pending" | "failed")
        && crate::orders::update_order_status(
            cx,
            order_id,
            "cancelled",
            Some("Order cancelled by customer."),
            "customer",
        )
        .is_ok()
    {
        return Some(PluginFrontendResponse::redirect(format!(
            "{account_url}?wc_notice=order_cancelled"
        )));
    }
    Some(PluginFrontendResponse::redirect(account_url))
}

fn parse_price_param_to_cents(raw: &str, settings: &CommerceSettings) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let val = trimmed.parse::<f64>().ok()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    let info = crate::money::currency_info(&settings.currency);
    let scale = 10_f64.powi(i32::from(info.minor_units));
    Some((val * scale).round() as i64)
}

fn parse_bool_flag(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes"
    )
}

fn product_matches_stock_filter(product: &Product, wanted_raw: &str) -> bool {
    let tokens: Vec<String> = wanted_raw
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return true;
    }
    let is_out = product.stock_status.eq_ignore_ascii_case("outofstock")
        || (product.manage_stock && product.stock_quantity <= 0 && product.backorders == "no");
    let is_backorder = product.stock_status.eq_ignore_ascii_case("onbackorder")
        || (!product.stock_status.eq_ignore_ascii_case("outofstock")
            && product.manage_stock
            && product.stock_quantity <= 0
            && product.backorders != "no");
    let is_in = !is_out && !is_backorder;
    tokens.iter().any(|tok| match tok.as_str() {
        "instock" | "in_stock" | "in-stock" => is_in,
        "outofstock" | "out_of_stock" | "out-of-stock" => is_out,
        "onbackorder" | "on_backorder" | "on-backorder" => is_backorder,
        _ => false,
    })
}

fn product_matches_rating_filter(product: &Product, wanted_ratings: &[i32]) -> bool {
    if wanted_ratings.is_empty() {
        return true;
    }
    if product.review_count <= 0 {
        return false;
    }
    let rounded = ((product.rating_avg_x100 + 50) / 100).clamp(1, 5);
    wanted_ratings.contains(&rounded)
}

fn product_matches_attribute(product: &Product, attr_raw: &str, wanted_terms: &[String]) -> bool {
    let target_slug = slugify(attr_raw.trim().trim_start_matches("pa_"));
    if target_slug.is_empty() {
        return true;
    }
    for attr in &product.attributes {
        let name_slug = slugify(attr.name.trim().trim_start_matches("pa_"));
        if name_slug != target_slug && !attr.name.eq_ignore_ascii_case(attr_raw.trim()) {
            continue;
        }
        if wanted_terms.is_empty() {
            return !attr.options.is_empty();
        }
        for opt in &attr.options {
            let opt_slug = slugify(opt);
            if wanted_terms.iter().any(|t| {
                let ts = slugify(t);
                (!ts.is_empty() && opt_slug == ts) || opt.eq_ignore_ascii_case(t.trim())
            }) {
                return true;
            }
        }
    }
    false
}

fn collect_attribute_query_filters(query: &PhpArray) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (k, v) in query.iter() {
        let Key::String(kb) = k else { continue };
        let key_str = String::from_utf8_lossy(kb);
        let Some(attr_part) = key_str.strip_prefix("filter_") else {
            continue;
        };
        if attr_part.trim().is_empty() {
            continue;
        }
        let val_str = match v {
            Value::String(vb) => String::from_utf8_lossy(vb).trim().to_owned(),
            Value::Int(n) => n.to_string(),
            _ => String::new(),
        };
        if !val_str.is_empty() {
            out.push((attr_part.to_owned(), val_str));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn fetch_all_matching_products<C: PluginHost>(
    cx: &mut C,
    base_filter: &ProductFilter,
) -> Vec<Product> {
    let mut all = Vec::new();
    for page_num in 1..=10 {
        let mut f = base_filter.clone();
        f.page = page_num;
        f.per_page = 100;
        let Ok(page) = list_products(cx, &f) else {
            break;
        };
        let count = page.products.len();
        all.extend(page.products);
        if count < 100 || all.len() >= page.total.max(0) as usize {
            break;
        }
    }
    all
}

fn format_result_count(total: usize, shown: usize, page: usize, per_page: usize) -> String {
    if total == 0 || shown == 0 {
        "Showing 0 results".to_string()
    } else if total == 1 {
        "Showing the single result".to_string()
    } else {
        let start = (page.saturating_sub(1)) * per_page + 1;
        let end = (start + shown).saturating_sub(1).min(total);
        format!("Showing {start}&ndash;{end} of {total} results")
    }
}

fn serve_shop_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    category_slug: Option<&str>,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let categories = list_categories(cx).unwrap_or_default();
    let active_cat = category_slug.and_then(|s| get_category_by_slug(cx, s).ok().flatten());
    let search = req.get_str("s").unwrap_or_default();
    let orderby = req
        .get_str("orderby")
        .unwrap_or_else(|| "menu_order".into());
    let page = req
        .get_str("paged")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = 12usize;

    // WooCommerce Filter Block query params: min_price, max_price, stock_status, on_sale, rating_filter, filter_<attr>
    let min_price_raw = req.get_str("min_price").unwrap_or_default();
    let max_price_raw = req.get_str("max_price").unwrap_or_default();
    let min_price_cents = parse_price_param_to_cents(&min_price_raw, &settings);
    let max_price_cents = parse_price_param_to_cents(&max_price_raw, &settings);
    let stock_status_raw = req.get_str("stock_status").unwrap_or_default();
    let on_sale_only = req.get_str("on_sale").is_some_and(|v| parse_bool_flag(&v));
    let rating_filter_raw = req.get_str("rating_filter").unwrap_or_default();
    let wanted_ratings: Vec<i32> = rating_filter_raw
        .split(',')
        .filter_map(|s| s.trim().parse::<i32>().ok())
        .filter(|r| (1..=5).contains(r))
        .collect();
    let attr_filters = collect_attribute_query_filters(&req.query);

    let has_post_filters = !stock_status_raw.trim().is_empty()
        || !wanted_ratings.is_empty()
        || !attr_filters.is_empty()
        || on_sale_only;
    let has_any_shop_filters =
        min_price_cents.is_some() || max_price_cents.is_some() || has_post_filters;

    let base_filter = ProductFilter {
        search: (!search.trim().is_empty()).then(|| search.clone()),
        status: Some("publish".into()),
        category_slug: category_slug.map(str::to_owned),
        on_sale: on_sale_only.then_some(true),
        min_price_cents,
        max_price_cents,
        orderby: orderby.clone(),
        page,
        per_page,
        ..Default::default()
    };

    let result = if has_post_filters {
        let mut all = fetch_all_matching_products(cx, &base_filter);
        if on_sale_only {
            all.retain(Product::is_on_sale);
        }
        if !stock_status_raw.trim().is_empty() {
            all.retain(|p| product_matches_stock_filter(p, &stock_status_raw));
        }
        if !wanted_ratings.is_empty() {
            all.retain(|p| product_matches_rating_filter(p, &wanted_ratings));
        }
        for (attr_slug, val_raw) in &attr_filters {
            let terms: Vec<String> = val_raw
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            all.retain(|p| product_matches_attribute(p, attr_slug, &terms));
        }
        let total = all.len() as i64;
        let offset = (page - 1) * per_page;
        let page_items = if offset < all.len() {
            all.into_iter().skip(offset).take(per_page).collect()
        } else {
            Vec::new()
        };
        crate::catalog::ProductPage {
            products: page_items,
            total,
            page,
            per_page,
        }
    } else {
        list_products(cx, &base_filter).unwrap_or(crate::catalog::ProductPage {
            products: Vec::new(),
            total: 0,
            page: 1,
            per_page,
        })
    };

    let all_products_total =
        if category_slug.is_none() && search.trim().is_empty() && !has_any_shop_filters {
            result.total
        } else {
            list_products(
                cx,
                &ProductFilter {
                    status: Some("publish".into()),
                    page: 1,
                    per_page: 1,
                    ..Default::default()
                },
            )
            .map(|p| p.total)
            .unwrap_or(result.total)
        };

    let heading = active_cat
        .as_ref()
        .map(|c| c.name.clone())
        .unwrap_or_else(|| "Shop".into());

    let mut body = String::new();

    // Breadcrumbs (`Home / Shop` or `Home / Shop / Category Name`)
    let crumbs: Vec<(&str, Option<&str>)> = if let Some(ref cat) = active_cat {
        vec![
            ("Home", Some("/")),
            ("Shop", Some("/shop/")),
            (cat.name.as_str(), None),
        ]
    } else {
        vec![("Home", Some("/")), ("Shop", None)]
    };
    body.push_str(&crate::seo::render_breadcrumbs_html(&crumbs));

    // Archive Title & optional category description
    body.push_str("<header class=\"woocommerce-products-header\">");
    let _ = write!(
        body,
        "<h1 class=\"woocommerce-products-header__title page-title\">{}</h1>",
        esc(&heading)
    );
    if let Some(cat) = active_cat.as_ref().filter(|c| !c.description.is_empty()) {
        let _ = write!(
            body,
            "<div class=\"term-description\"><p>{}</p></div>",
            esc(&cat.description)
        );
    }
    body.push_str("</header>");

    // Result count string matching WooCommerce ("Showing 1–6 of 6 results")
    let result_count_text = format_result_count(
        result.total.max(0) as usize,
        result.products.len(),
        result.page,
        result.per_page,
    );

    // Hidden inputs to preserve active query filters when changing sort/search
    let mut hidden_filters = String::new();
    let mut extra_qs = String::new();
    if min_price_cents.is_some() {
        let _ = write!(
            hidden_filters,
            "<input type=\"hidden\" name=\"min_price\" value=\"{}\">",
            esc(min_price_raw.trim())
        );
        let _ = write!(
            extra_qs,
            "&min_price={}",
            url_encode_simple(min_price_raw.trim())
        );
    }
    if max_price_cents.is_some() {
        let _ = write!(
            hidden_filters,
            "<input type=\"hidden\" name=\"max_price\" value=\"{}\">",
            esc(max_price_raw.trim())
        );
        let _ = write!(
            extra_qs,
            "&max_price={}",
            url_encode_simple(max_price_raw.trim())
        );
    }
    if !stock_status_raw.trim().is_empty() {
        let _ = write!(
            hidden_filters,
            "<input type=\"hidden\" name=\"stock_status\" value=\"{}\">",
            esc(stock_status_raw.trim())
        );
        let _ = write!(
            extra_qs,
            "&stock_status={}",
            url_encode_simple(stock_status_raw.trim())
        );
    }
    if on_sale_only {
        hidden_filters.push_str("<input type=\"hidden\" name=\"on_sale\" value=\"1\">");
        extra_qs.push_str("&on_sale=1");
    }
    if !wanted_ratings.is_empty() {
        let _ = write!(
            hidden_filters,
            "<input type=\"hidden\" name=\"rating_filter\" value=\"{}\">",
            esc(rating_filter_raw.trim())
        );
        let _ = write!(
            extra_qs,
            "&rating_filter={}",
            url_encode_simple(rating_filter_raw.trim())
        );
    }
    for (attr_slug, val_raw) in &attr_filters {
        let _ = write!(
            hidden_filters,
            "<input type=\"hidden\" name=\"filter_{}\" value=\"{}\">",
            esc(attr_slug),
            esc(val_raw)
        );
        let _ = write!(
            extra_qs,
            "&filter_{}={}",
            url_encode_simple(attr_slug),
            url_encode_simple(val_raw)
        );
    }

    // Ordering & search toolbar
    let _ = write!(
        body,
        "<div class=\"woocommerce-ordering-bar\">\
           <p class=\"woocommerce-result-count\">{result_count_text}</p>\
           <form class=\"woocommerce-ordering\" method=\"get\" action=\"\">\
             {hidden_filters}\
             <select name=\"orderby\" class=\"orderby\" aria-label=\"Shop order\" onchange=\"this.form.submit()\">\
               <option value=\"menu_order\"{}>Default sorting</option>\
               <option value=\"popularity\"{}>Sort by popularity</option>\
               <option value=\"rating\"{}>Sort by average rating</option>\
               <option value=\"date\"{}>Sort by latest</option>\
               <option value=\"price\"{}>Sort by price: low to high</option>\
               <option value=\"price-desc\"{}>Sort by price: high to low</option>\
             </select>\
             <div class=\"wpc-search-wrap\">\
               <svg class=\"wpc-search-icon\" width=\"14\" height=\"14\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><circle cx=\"11\" cy=\"11\" r=\"8\"/><path d=\"m21 21-4.3-4.3\"/></svg>\
               <input type=\"search\" name=\"s\" value=\"{}\" placeholder=\"Search products…\" aria-label=\"Search products\">\
             </div>\
           </form>\
         </div>",
        selected(&orderby, "menu_order"),
        selected(&orderby, "popularity"),
        selected(&orderby, "rating"),
        selected(&orderby, "date"),
        selected(&orderby, "price"),
        selected(&orderby, "price-desc"),
        esc(&search),
    );

    if has_any_shop_filters {
        let clear_url = match category_slug {
            Some(slug) => format!("/product-category/{}/", esc(slug)),
            None => "/shop/".to_owned(),
        };
        body.push_str("<div class=\"wpc-active-filters\" aria-label=\"Active filters\">");
        if let Some(min_c) = min_price_cents {
            let _ = write!(
                body,
                "<span class=\"wpc-filter-chip\">Min: {}</span>",
                esc(&settings.format_price(min_c))
            );
        }
        if let Some(max_c) = max_price_cents {
            let _ = write!(
                body,
                "<span class=\"wpc-filter-chip\">Max: {}</span>",
                esc(&settings.format_price(max_c))
            );
        }
        if !stock_status_raw.trim().is_empty() {
            let _ = write!(
                body,
                "<span class=\"wpc-filter-chip\">Stock: {}</span>",
                esc(stock_status_raw.trim())
            );
        }
        if on_sale_only {
            body.push_str("<span class=\"wpc-filter-chip\">On sale</span>");
        }
        if !wanted_ratings.is_empty() {
            let _ = write!(
                body,
                "<span class=\"wpc-filter-chip\">Rating: {} &#9733;</span>",
                esc(rating_filter_raw.trim())
            );
        }
        for (attr_slug, val_raw) in &attr_filters {
            let _ = write!(
                body,
                "<span class=\"wpc-filter-chip\">{}: {}</span>",
                esc(&attr_slug.replace('_', " ")),
                esc(val_raw)
            );
        }
        let _ = write!(
            body,
            "<a class=\"wpc-filter-clear\" href=\"{clear_url}\">Clear all</a></div>"
        );
    }

    if !categories.is_empty() {
        body.push_str(
            "<div class=\"wpc-pills\" role=\"navigation\" aria-label=\"Product Categories\">",
        );
        let all_cls = if category_slug.is_none() {
            "wpc-pill active"
        } else {
            "wpc-pill"
        };
        let _ = write!(
            body,
            "<a class=\"{all_cls}\" href=\"/shop/\">All <span class=\"wpc-pill-count\">{all_products_total}</span></a>"
        );
        for cat in &categories {
            let cls = if category_slug == Some(cat.slug.as_str()) {
                "wpc-pill active"
            } else {
                "wpc-pill"
            };
            let _ = write!(
                body,
                "<a class=\"{cls}\" href=\"/product-category/{}/\">{} <span class=\"wpc-pill-count\">{}</span></a>",
                esc(&cat.slug),
                esc(&cat.name),
                cat.count
            );
        }
        body.push_str("</div>");
    }

    if result.products.is_empty() {
        body.push_str(
            "<div class=\"wpc-empty\">\
               <h3>No products were found matching your selection</h3>\
               <p class=\"wpc-muted\">Try clearing your search filter or add products from Commerce &rarr; Products in wp-admin.</p>\
               <p style=\"margin-top:16px\"><a class=\"wpc-btn wpc-btn-secondary\" href=\"/shop/\">View all products</a></p>\
             </div>",
        );
    } else {
        body.push_str(&render_product_grid(cx, &result.products, &settings));
    }

    let total_pages = (result.total.max(0) as usize)
        .div_ceil(result.per_page)
        .max(1);
    if total_pages > 1 {
        body.push_str(
            "<nav class=\"woocommerce-pagination wpc-pagination\" aria-label=\"Pagination\">",
        );
        for p in 1..=total_pages {
            let cls = if p == result.page {
                "wpc-page current"
            } else {
                "wpc-page"
            };
            let _ = write!(
                body,
                "<a class=\"{cls}\" href=\"?paged={p}&orderby={}&s={}{extra_qs}\">{p}</a>",
                url_encode_simple(&orderby),
                url_encode_simple(&search)
            );
        }
        body.push_str("</nav>");
    }

    render_page_shell(cx, &settings, &heading, &body, req)
}

fn serve_product_tag_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    tag_slug: &str,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let tags = crate::tags_attrs::list_tags(cx).unwrap_or_default();
    let active_tag = tags
        .into_iter()
        .find(|t| t.slug.eq_ignore_ascii_case(tag_slug));

    let search = req.get_str("s").unwrap_or_default();
    let orderby = req
        .get_str("orderby")
        .unwrap_or_else(|| "menu_order".into());
    let page = req
        .get_str("paged")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = 12usize;

    let (products, total) = if let Some(ref tag) = active_tag {
        let p = cx.host_table_prefix();
        let mut wheres = vec![
            format!("l.tag_id = {}", tag.id),
            "pr.status = 'publish'".into(),
        ];
        let trimmed_search = search.trim();
        if !trimmed_search.is_empty() {
            let like = sql_str(
                cx,
                &format!("%{}%", crate::schema::esc_like(trimmed_search)),
            );
            let esc = sql_str(cx, "\\");
            wheres.push(format!(
                "(pr.name LIKE {like} ESCAPE {esc} OR pr.sku LIKE {like} ESCAPE {esc} OR pr.short_description LIKE {like} ESCAPE {esc} OR pr.description LIKE {like} ESCAPE {esc})"
            ));
        }
        let where_clause = format!("WHERE {}", wheres.join(" AND "));
        let order_sql = match orderby.as_str() {
            "price" => "COALESCE(pr.sale_price_cents, pr.regular_price_cents) ASC, pr.id DESC",
            "price-desc" => {
                "COALESCE(pr.sale_price_cents, pr.regular_price_cents) DESC, pr.id DESC"
            }
            "title" => "pr.name ASC, pr.id DESC",
            "popularity" => "pr.total_sales DESC, pr.id DESC",
            "rating" => "pr.rating_avg DESC, pr.review_count DESC, pr.id DESC",
            "date" => "pr.id DESC",
            _ => "pr.menu_order ASC, pr.name ASC",
        };
        let count_rows = cx
            .host_db_query(&format!(
                "SELECT COUNT(DISTINCT pr.id) AS cnt \
                 FROM {p}wc_products pr \
                 INNER JOIN {p}wc_product_tag_links l ON l.product_id = pr.id \
                 {where_clause}"
            ))
            .unwrap_or_default();
        let tot = count_rows
            .first()
            .and_then(|r| row_i64(r, "cnt"))
            .unwrap_or(0)
            .max(0) as usize;
        let offset = (page - 1) * per_page;
        let id_rows = cx
            .host_db_query(&format!(
                "SELECT DISTINCT pr.id \
                 FROM {p}wc_products pr \
                 INNER JOIN {p}wc_product_tag_links l ON l.product_id = pr.id \
                 {where_clause} \
                 ORDER BY {order_sql} LIMIT {per_page} OFFSET {offset}"
            ))
            .unwrap_or_default();
        let mut list = Vec::with_capacity(id_rows.len());
        for row in &id_rows {
            if let Some(pid) = row_i64(row, "id")
                && let Ok(Some(prod)) = get_product(cx, pid)
            {
                list.push(prod);
            }
        }
        (list, tot)
    } else {
        (Vec::new(), 0)
    };

    let tag_display_name = active_tag
        .as_ref()
        .map(|t| t.name.clone())
        .unwrap_or_else(|| tag_slug.replace('-', " "));
    let heading = format!("Tag: {tag_display_name}");

    let mut body = String::new();
    let crumbs: Vec<(&str, Option<&str>)> = vec![
        ("Home", Some("/")),
        ("Shop", Some("/shop/")),
        (heading.as_str(), None),
    ];
    body.push_str(&crate::seo::render_breadcrumbs_html(&crumbs));

    body.push_str("<header class=\"woocommerce-products-header\">");
    let _ = write!(
        body,
        "<h1 class=\"woocommerce-products-header__title page-title\">{}</h1>",
        esc(&heading)
    );
    if let Some(ref tag) = active_tag
        && !tag.description.trim().is_empty()
    {
        let _ = write!(
            body,
            "<div class=\"term-description\"><p>{}</p></div>",
            esc(&tag.description)
        );
    }
    body.push_str("</header>");

    let result_count_text = format_result_count(total, products.len(), page, per_page);
    let _ = write!(
        body,
        "<div class=\"woocommerce-ordering-bar\">\
           <p class=\"woocommerce-result-count\">{result_count_text}</p>\
           <form class=\"woocommerce-ordering\" method=\"get\" action=\"\">\
             <select name=\"orderby\" class=\"orderby\" aria-label=\"Shop order\" onchange=\"this.form.submit()\">\
               <option value=\"menu_order\"{}>Default sorting</option>\
               <option value=\"popularity\"{}>Sort by popularity</option>\
               <option value=\"rating\"{}>Sort by average rating</option>\
               <option value=\"date\"{}>Sort by latest</option>\
               <option value=\"price\"{}>Sort by price: low to high</option>\
               <option value=\"price-desc\"{}>Sort by price: high to low</option>\
             </select>\
             <div class=\"wpc-search-wrap\">\
               <svg class=\"wpc-search-icon\" width=\"14\" height=\"14\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><circle cx=\"11\" cy=\"11\" r=\"8\"/><path d=\"m21 21-4.3-4.3\"/></svg>\
               <input type=\"search\" name=\"s\" value=\"{}\" placeholder=\"Search products…\" aria-label=\"Search products\">\
             </div>\
           </form>\
         </div>",
        selected(&orderby, "menu_order"),
        selected(&orderby, "popularity"),
        selected(&orderby, "rating"),
        selected(&orderby, "date"),
        selected(&orderby, "price"),
        selected(&orderby, "price-desc"),
        esc(&search),
    );

    if products.is_empty() {
        body.push_str(
            "<div class=\"wpc-empty\">\
               <h3>No products were found with this tag</h3>\
               <p class=\"wpc-muted\">Explore all products in our catalog.</p>\
               <p style=\"margin-top:16px\"><a class=\"wpc-btn wpc-btn-secondary\" href=\"/shop/\">View all products</a></p>\
             </div>",
        );
    } else {
        body.push_str(&render_product_grid(cx, &products, &settings));
    }

    let total_pages = total.div_ceil(per_page).max(1);
    if total_pages > 1 {
        body.push_str(
            "<nav class=\"woocommerce-pagination wpc-pagination\" aria-label=\"Pagination\">",
        );
        for p in 1..=total_pages {
            let cls = if p == page {
                "wpc-page current"
            } else {
                "wpc-page"
            };
            let _ = write!(
                body,
                "<a class=\"{cls}\" href=\"?paged={p}&orderby={}&s={}\">{p}</a>",
                url_encode_simple(&orderby),
                url_encode_simple(&search)
            );
        }
        body.push_str("</nav>");
    }

    render_page_shell(cx, &settings, &heading, &body, req)
}

fn serve_product_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    slug: &str,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let Some(product) = get_product_by_slug(cx, slug).ok().flatten() else {
        return render_page_shell(
            cx,
            &settings,
            "Product Not Found",
            "<div class=\"wpc-empty\"><h2>Product Not Found</h2><p class=\"wpc-muted\">The product you are looking for could not be found.</p><p style=\"margin-top:16px\"><a class=\"wpc-btn\" href=\"/shop/\">Back to Shop</a></p></div>",
            req,
        );
    };

    let (session_key, _) = resolve_session_key(cx, &req.cookies, req.header("cart-token"));
    let is_https = cx.host_site_url().starts_with("https://");
    let mut notice: Option<(bool, String)> = None;
    let mut open_reviews_tab = false;

    if req.is_post() {
        let action = req.post_str("wpc_action").unwrap_or_default();
        let grouped_qty_map = if product.product_type == ProductType::Grouped {
            parse_grouped_quantities(&req.post)
        } else {
            std::collections::HashMap::new()
        };
        if product.product_type == ProductType::Grouped
            && (action == "add_to_cart"
                || action == "add_grouped_to_cart"
                || (action.is_empty() && !grouped_qty_map.is_empty()))
        {
            let children = list_grouped_children(cx, &product).unwrap_or_default();
            let mut to_add: Vec<(i64, i32)> = Vec::new();
            for child in &children {
                if let Some(&qty) = grouped_qty_map.get(&child.id)
                    && qty > 0
                {
                    to_add.push((child.id, qty));
                }
            }
            if to_add.is_empty() {
                notice = Some((
                    true,
                    "Please choose the quantity of items you wish to add to your cart.".into(),
                ));
            } else if let Ok(mut session) = load_session(cx, &session_key) {
                let mut first_err: Option<String> = None;
                let mut added_any = false;
                for (cid, qty) in to_add {
                    match add_to_cart(cx, &mut session, cid, 0, qty) {
                        Ok(()) => added_any = true,
                        Err(e) => {
                            if first_err.is_none() {
                                first_err = Some(e);
                            }
                        }
                    }
                }
                if let Some(err) = first_err {
                    notice = Some((true, err));
                } else if added_any {
                    return PluginFrontendResponse::redirect("/cart/?added=1".into())
                        .with_cookie(session_cookie_header(&session.session_key, is_https));
                }
            }
        } else if action == "add_to_cart" {
            let qty = req
                .post_str("quantity")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(1)
                .max(1);
            let vid = req
                .post_str("variation_id")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            if let Ok(mut session) = load_session(cx, &session_key) {
                match add_to_cart(cx, &mut session, product.id, vid, qty) {
                    Ok(()) => {
                        return PluginFrontendResponse::redirect("/cart/?added=1".into())
                            .with_cookie(session_cookie_header(&session.session_key, is_https));
                    }
                    Err(e) => notice = Some((true, e)),
                }
            }
        } else if action == "submit_review" && settings.enable_reviews {
            open_reviews_tab = true;
            let reviewer = req.post_str("reviewer_name").unwrap_or_default();
            let email = req.post_str("reviewer_email").unwrap_or_default();
            let rating = req
                .post_str("rating")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(5);
            let text = req.post_str("review_text").unwrap_or_default();
            match create_review(
                cx,
                ProductReview {
                    product_id: product.id,
                    user_id: cx.host_current_user_id() as i64,
                    reviewer_name: reviewer,
                    reviewer_email: email,
                    rating,
                    review_text: text,
                    status: "approved".into(),
                    ..Default::default()
                },
            ) {
                Ok(_) => {
                    notice = Some((false, "Thank you! Your review has been published.".into()))
                }
                Err(e) => notice = Some((true, e)),
            }
        }
    }

    let product = get_product(cx, product.id)
        .ok()
        .flatten()
        .unwrap_or(product);
    let categories = list_categories(cx).unwrap_or_default();
    let prod_cats: Vec<ProductCategory> = product
        .category_ids
        .iter()
        .filter_map(|cid| categories.iter().find(|c| c.id == *cid).cloned())
        .collect();

    let mut body = String::new();
    let mut crumbs: Vec<(&str, Option<&str>)> = vec![("Home", Some("/")), ("Shop", Some("/shop/"))];
    let cat_url_owned;
    if let Some(first_cat) = prod_cats.first() {
        cat_url_owned = format!("/product-category/{}/", first_cat.slug);
        crumbs.push((first_cat.name.as_str(), Some(cat_url_owned.as_str())));
    }
    crumbs.push((product.name.as_str(), None));
    body.push_str(&crate::seo::render_breadcrumbs_html(&crumbs));

    if let Some((is_err, msg)) = notice {
        let cls = if is_err {
            "woocommerce-error wpc-alert err"
        } else {
            "woocommerce-message wpc-alert ok"
        };
        let _ = write!(
            body,
            "<div class=\"{cls}\" role=\"alert\">{}</div>",
            esc(&msg)
        );
    }

    body.push_str(&render_product_detail_core(
        cx,
        &product,
        &prod_cats,
        &settings,
        open_reviews_tab,
    ));

    // Upsells ("You may also like…") rendered above Related products.
    let upsells = crate::tags_attrs::list_upsell_products(cx, product.id, 3).unwrap_or_default();
    if !upsells.is_empty() {
        body.push_str(
            "<section class=\"up-sells upsells products wpc-section\"><h2>You may also like&hellip;</h2>",
        );
        body.push_str(&render_product_grid(cx, &upsells, &settings));
        body.push_str("</section>");
    }

    // Related Products (always backfill up to 3 from category/catalog, excluding self and upsells)
    let mut related: Vec<Product> = Vec::new();
    if let Some(first_cat) = prod_cats.first() {
        let rel_filter = ProductFilter {
            status: Some("publish".into()),
            category_slug: Some(first_cat.slug.clone()),
            page: 1,
            per_page: 8,
            ..Default::default()
        };
        if let Ok(page) = list_products(cx, &rel_filter) {
            for cand in page.products {
                if cand.id != product.id
                    && !upsells.iter().any(|u| u.id == cand.id)
                    && related.len() < 3
                {
                    related.push(cand);
                }
            }
        }
    }
    if related.len() < 3 {
        let backfill_filter = ProductFilter {
            status: Some("publish".into()),
            page: 1,
            per_page: 10,
            ..Default::default()
        };
        if let Ok(page) = list_products(cx, &backfill_filter) {
            for cand in page.products {
                if cand.id != product.id
                    && !upsells.iter().any(|u| u.id == cand.id)
                    && !related.iter().any(|existing| existing.id == cand.id)
                    && related.len() < 3
                {
                    related.push(cand);
                }
            }
        }
    }
    if !related.is_empty() {
        body.push_str("<section class=\"related products wpc-section\"><h2>Related products</h2>");
        body.push_str(&render_product_grid(cx, &related, &settings));
        body.push_str("</section>");
    }

    render_page_shell(cx, &settings, &product.name, &body, req)
}

fn render_product_detail_core<C: PluginHost>(
    cx: &mut C,
    product: &Product,
    prod_cats: &[ProductCategory],
    settings: &CommerceSettings,
    open_reviews_tab: bool,
) -> String {
    let variations = list_variations(cx, product.id).unwrap_or_default();
    let grouped_children = if product.product_type == ProductType::Grouped {
        list_grouped_children(cx, product).unwrap_or_default()
    } else {
        Vec::new()
    };
    let reviews = list_reviews(cx, Some(product.id), Some("approved")).unwrap_or_default();
    let form_action = format!("/product/{}/", esc(&product.slug));
    let mut body = String::new();

    // 2-Column WooCommerce 9.x Product Layout
    body.push_str("<div class=\"woocommerce-product-layout wpc-single\">");

    // Left Column: Gallery
    body.push_str("<div class=\"woocommerce-product-gallery wpc-media\">");
    body.push_str(
        "<div id=\"wpc-gallery-stage\" class=\"wpc-gallery-stage\" data-studio-view=\"studio\">",
    );
    if product.is_on_sale() {
        body.push_str("<span class=\"wc-block-components-product-sale-badge onsale wpc-badge sale float\">Sale</span>");
    }
    if let Some(main_img) = safe_http_url(&product.image_url) {
        let _ = write!(
            body,
            "<img id=\"wpc-main-img\" class=\"wpc-main-media\" src=\"{}\" alt=\"{}\">",
            esc(main_img),
            esc(&product.name)
        );
    } else {
        body.push_str(&render_product_image_or_art(
            "",
            &product.slug,
            &product.name,
            "wpc-main-media",
        ));
    }
    body.push_str("</div>");

    let gallery: Vec<&str> = if !product.gallery_urls.is_empty() {
        product
            .gallery_urls
            .iter()
            .filter_map(|u| safe_http_url(u))
            .collect()
    } else {
        product
            .gallery
            .iter()
            .filter_map(|u| safe_http_url(u))
            .collect()
    };
    let safe_main_img = safe_http_url(&product.image_url);
    if !gallery.is_empty() {
        body.push_str("<div class=\"wpc-gallery-thumbs\">");
        if let Some(main_img) = safe_main_img {
            let _ = write!(
                body,
                "<button type=\"button\" class=\"wpc-thumb-btn is-active\" data-src=\"{}\" onclick=\"wpcSwapImg(this,this.dataset.src)\" aria-label=\"View main image\">\
                   <img src=\"{}\" alt=\"{}\">\
                 </button>",
                esc(main_img),
                esc(main_img),
                esc(&product.name)
            );
        }
        for (idx, gurl) in gallery.iter().enumerate() {
            let active = if safe_main_img.is_none() && idx == 0 {
                " is-active"
            } else {
                ""
            };
            let _ = write!(
                body,
                "<button type=\"button\" class=\"wpc-thumb-btn{active}\" data-src=\"{}\" onclick=\"wpcSwapImg(this,this.dataset.src)\" aria-label=\"View gallery image {}\">\
                   <img src=\"{}\" alt=\"{}\">\
                 </button>",
                esc(gurl),
                idx + 1,
                esc(gurl),
                esc(&product.name)
            );
        }
        body.push_str("</div>");
    } else if safe_main_img.is_none() {
        // 3-thumbnail studio framing switcher matching WooCommerce Product Gallery
        let thumb_art =
            render_product_image_or_art("", &product.slug, &product.name, "wpc-thumb-art");
        let _ = write!(
            body,
            "<div class=\"wpc-gallery-thumbs\" role=\"group\" aria-label=\"Product gallery views\">\
               <button type=\"button\" class=\"wpc-thumb-btn wpc-thumb-studio is-active\" data-view=\"studio\" onclick=\"wpcSwapStudioView(this,'studio')\" aria-label=\"Studio front view\">{thumb_art}</button>\
               <button type=\"button\" class=\"wpc-thumb-btn wpc-thumb-detail\" data-view=\"detail\" onclick=\"wpcSwapStudioView(this,'detail')\" aria-label=\"Close-up detail view\">{thumb_art}</button>\
               <button type=\"button\" class=\"wpc-thumb-btn wpc-thumb-wide\" data-view=\"wide\" onclick=\"wpcSwapStudioView(this,'wide')\" aria-label=\"Minimal editorial view\">{thumb_art}</button>\
             </div>"
        );
    }
    body.push_str("</div>");

    // Schema.org JSON-LD
    let site_url = cx.host_site_url();
    body.push_str(&crate::seo::render_product_json_ld(
        product, prod_cats, &reviews, settings, &site_url,
    ));

    // Right Column: Summary
    body.push_str("<div class=\"summary entry-summary wpc-summary\">");
    if product.virtual_product {
        body.push_str("<div class=\"wpc-summary-badges\">");
        body.push_str("<span class=\"wpc-badge neutral\">Digital Product</span>");
        body.push_str("</div>");
    }
    let _ = write!(
        body,
        "<h1 class=\"product_title entry-title\">{}</h1>",
        esc(&product.name)
    );

    if product.review_count > 0 {
        let _ = write!(
            body,
            "<div class=\"woocommerce-product-rating wpc-rating\">\
               {}\
               <a href=\"#tab-reviews\" class=\"woocommerce-review-link\" onclick=\"wpcOpenTab('tab-reviews')\">\
                 ({} customer review{})</a>\
             </div>",
            render_stars_html(product.rating_avg_x100),
            product.review_count,
            if product.review_count == 1 { "" } else { "s" }
        );
    }

    body.push_str("<p id=\"wpc-product-price\" class=\"price wpc-price-lg\">");
    if product.product_type == ProductType::Grouped
        && product.regular_price_cents == 0
        && let Some(range) = grouped_price_range_str(&grouped_children, settings)
    {
        let _ = write!(body, "<ins>{range}</ins>");
    } else if let Some(sale) = product.sale_price_cents
        && sale < product.regular_price_cents
    {
        let _ = write!(
            body,
            "<del>{}</del> <ins>{}</ins>",
            esc(&settings.format_price(product.regular_price_cents)),
            esc(&settings.format_price(sale))
        );
    } else {
        let _ = write!(
            body,
            "<ins>{}</ins>",
            esc(&settings.format_price(product.regular_price_cents))
        );
    }
    body.push_str("</p>");

    if !product.short_description.is_empty() {
        let _ = write!(
            body,
            "<div class=\"woocommerce-product-details__short-description wpc-lead\"><p>{}</p></div>",
            esc(&product.short_description)
        );
    }

    // Stock status indicator
    if product.product_type != ProductType::External && product.product_type != ProductType::Grouped
    {
        if product.is_in_stock() {
            let stock_text = if product.manage_stock {
                if product.stock_quantity > 0 && product.stock_quantity <= 5 {
                    format!("Only {} left in stock", product.stock_quantity)
                } else {
                    format!("{} in stock", product.stock_quantity)
                }
            } else if product.stock_status.eq_ignore_ascii_case("onbackorder") {
                "Available on backorder".to_string()
            } else {
                "In stock".to_string()
            };
            let _ = write!(
                body,
                "<p id=\"wpc-stock-status\" class=\"stock in-stock wpc-stock-indicator ok\"><span class=\"wpc-stock-dot\"></span><span class=\"wpc-stock-text\">{}</span></p>",
                esc(&stock_text)
            );
        } else {
            body.push_str(
                "<p id=\"wpc-stock-status\" class=\"stock out-of-stock wpc-stock-indicator err\"><span class=\"wpc-stock-dot\"></span><span class=\"wpc-stock-text\">Out of stock</span></p>",
            );
        }
    }

    if product.product_type == ProductType::Grouped {
        if grouped_children.is_empty() {
            body.push_str("<p class=\"wpc-muted\">No products in this group yet.</p>");
        } else {
            let _ = write!(
                body,
                "<form method=\"post\" action=\"{form_action}\" class=\"cart grouped_form wpc-grouped-form\">\
                   <input type=\"hidden\" name=\"wpc_action\" value=\"add_to_cart\">\
                   <table cellspacing=\"0\" class=\"woocommerce-grouped-product-list group_table wpc-table wpc-grouped-table\"><tbody>"
            );
            for child in &grouped_children {
                let thumb = render_product_image_or_art(
                    &child.image_url,
                    &child.slug,
                    &child.name,
                    "wpc-grouped-thumb-img",
                );
                let child_price_html = if let Some(sale) = child.sale_price_cents
                    && sale < child.regular_price_cents
                {
                    format!(
                        "<del>{}</del> <ins>{}</ins>",
                        esc(&settings.format_price(child.regular_price_cents)),
                        esc(&settings.format_price(sale))
                    )
                } else {
                    esc(&settings.format_price(child.active_price_cents()))
                };
                let (stock_cls, stock_label) = if child.is_in_stock() {
                    if child.manage_stock && child.stock_quantity > 0 && child.stock_quantity <= 5 {
                        ("ok", format!("Only {} left in stock", child.stock_quantity))
                    } else if child.manage_stock {
                        ("ok", format!("{} in stock", child.stock_quantity))
                    } else if child.stock_status.eq_ignore_ascii_case("onbackorder") {
                        ("ok", "Available on backorder".to_string())
                    } else {
                        ("ok", "In stock".to_string())
                    }
                } else {
                    ("err", "Out of stock".to_string())
                };
                let qty_cell = if child.product_type == ProductType::External
                    && let Some(ext_href) = safe_http_url(&child.external_url)
                {
                    let lbl = if child.button_text.trim().is_empty() {
                        "Buy product"
                    } else {
                        child.button_text.trim()
                    };
                    format!(
                        "<a class=\"wpc-btn-sm\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer sponsored\">{}</a>",
                        esc(ext_href),
                        esc(lbl)
                    )
                } else if child.product_type == ProductType::Variable {
                    format!(
                        "<a class=\"wpc-btn-sm\" href=\"/product/{}/\">Select options</a>",
                        esc(&child.slug)
                    )
                } else if !child.is_in_stock() {
                    "<span class=\"wpc-muted\">Out of stock</span>".to_string()
                } else {
                    format!(
                        "<div class=\"wpc-qty-stepper wpc-qty-stepper-sm\">\
                           <button type=\"button\" class=\"wpc-qty-btn\" onclick=\"wpcStepQty(this,-1)\" aria-label=\"Decrease quantity\">&minus;</button>\
                           <input type=\"number\" name=\"grouped_qty[{}]\" min=\"0\" max=\"99\" value=\"0\" aria-label=\"Quantity for {}\" class=\"wpc-qty-field\">\
                           <button type=\"button\" class=\"wpc-qty-btn\" onclick=\"wpcStepQty(this,1)\" aria-label=\"Increase quantity\">+</button>\
                         </div>",
                        child.id,
                        esc(&child.name)
                    )
                };
                let _ = write!(
                    body,
                    "<tr class=\"woocommerce-grouped-product-list-item\">\
                       <td class=\"wpc-grouped-thumb-cell\">\
                         <a href=\"/product/{}/\" class=\"wpc-grouped-thumb\">{thumb}</a>\
                       </td>\
                       <td class=\"woocommerce-grouped-product-list-item__label\">\
                         <a href=\"/product/{}/\" class=\"wpc-grouped-title\">{}</a>\
                         <div class=\"wpc-grouped-stock {stock_cls}\">{}</div>\
                       </td>\
                       <td class=\"woocommerce-grouped-product-list-item__price wpc-grouped-price\">{child_price_html}</td>\
                       <td class=\"woocommerce-grouped-product-list-item__quantity wpc-grouped-qty\">{qty_cell}</td>\
                     </tr>",
                    esc(&child.slug),
                    esc(&child.slug),
                    esc(&child.name),
                    esc(&stock_label),
                );
            }
            body.push_str(
                "</tbody></table>\
                   <button type=\"submit\" class=\"single_add_to_cart_button wpc-btn wpc-btn-lg\">Add to Cart</button>\
                 </form>",
            );
        }
    } else if product.product_type == ProductType::External {
        let label = if product.button_text.trim().is_empty() {
            "Buy product"
        } else {
            product.button_text.trim()
        };
        if let Some(ext_href) = safe_http_url(&product.external_url) {
            let _ = write!(
                body,
                "<div class=\"wpc-external-buy\">\
                   <a class=\"single_add_to_cart_button wpc-btn wpc-btn-lg\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer sponsored\">{}</a>\
                 </div>",
                esc(ext_href),
                esc(label)
            );
        } else {
            let _ = write!(
                body,
                "<div class=\"wpc-external-buy\">\
                   <span class=\"wpc-btn wpc-btn-lg wpc-btn-disabled\">{}</span>\
                 </div>",
                esc(label)
            );
        }
    } else if product.is_in_stock() {
        let _ = write!(
            body,
            "<form method=\"post\" action=\"{form_action}\" class=\"cart wpc-buy-form\">"
        );
        body.push_str("<input type=\"hidden\" name=\"wpc_action\" value=\"add_to_cart\">");
        if !variations.is_empty() {
            body.push_str("<label class=\"wpc-field wpc-var-field\"><span>Choose an option</span><select id=\"wpc-variation-select\" name=\"variation_id\" onchange=\"wpcSyncVariation(this)\" required>");
            for v in &variations {
                let v_regular = settings.format_price(v.regular_price_cents);
                let v_active = settings.format_price(v.active_price_cents());
                let v_on_sale = v
                    .sale_price_cents
                    .is_some_and(|s| s >= 0 && s < v.regular_price_cents);
                let v_in_stock =
                    v.stock_status != "outofstock" && (!v.manage_stock || v.stock_quantity > 0);
                let v_stock_text = if !v_in_stock {
                    "Out of stock".to_string()
                } else if v.manage_stock {
                    if v.stock_quantity <= 5 {
                        format!("Only {} left in stock", v.stock_quantity)
                    } else {
                        format!("{} in stock", v.stock_quantity)
                    }
                } else {
                    "In stock".to_string()
                };
                let _ = write!(
                    body,
                    "<option value=\"{}\" data-regular=\"{}\" data-active=\"{}\" data-onsale=\"{}\" data-stock=\"{}\" data-instock=\"{}\" data-sku=\"{}\">{} &mdash; {}{}</option>",
                    v.id,
                    esc(&v_regular),
                    esc(&v_active),
                    if v_on_sale { "1" } else { "0" },
                    esc(&v_stock_text),
                    if v_in_stock { "1" } else { "0" },
                    esc(&v.sku),
                    esc(&v.label()),
                    esc(&v_active),
                    if v.manage_stock {
                        format!(" ({} in stock)", v.stock_quantity)
                    } else {
                        String::new()
                    }
                );
            }
            body.push_str("</select></label>");
        }
        body.push_str(
            "<div class=\"wpc-buy-row\">\
               <div class=\"wpc-qty-stepper\">\
                 <button type=\"button\" class=\"wpc-qty-btn\" onclick=\"wpcStepQty(this,-1)\" aria-label=\"Decrease quantity\">&minus;</button>\
                 <input type=\"number\" name=\"quantity\" value=\"1\" min=\"1\" max=\"99\" aria-label=\"Quantity\" class=\"wpc-qty-field\">\
                 <button type=\"button\" class=\"wpc-qty-btn\" onclick=\"wpcStepQty(this,1)\" aria-label=\"Increase quantity\">+</button>\
               </div>\
               <button type=\"submit\" class=\"single_add_to_cart_button wpc-btn wpc-btn-lg\">Add to Cart</button>\
             </div></form>",
        );
    } else {
        body.push_str("<div class=\"woocommerce-error wpc-alert err\">This product is currently out of stock and unavailable.</div>");
    }

    // Product Meta Footer
    body.push_str("<div class=\"product_meta wpc-meta\">");
    if !product.sku.is_empty() {
        let _ = write!(
            body,
            "<span class=\"sku_wrapper\"><strong>SKU:</strong> <span id=\"wpc-product-sku\" class=\"sku\">{}</span></span>",
            esc(&product.sku)
        );
    }
    if !prod_cats.is_empty() {
        let cat_links: Vec<String> = prod_cats
            .iter()
            .map(|c| {
                format!(
                    "<a href=\"/product-category/{}/\">{}</a>",
                    esc(&c.slug),
                    esc(&c.name)
                )
            })
            .collect();
        let _ = write!(
            body,
            "<span class=\"posted_in\"><strong>Categor{}:</strong> {}</span>",
            if prod_cats.len() == 1 { "y" } else { "ies" },
            cat_links.join(", ")
        );
    }
    let prod_tags = crate::tags_attrs::get_product_tags(cx, product.id).unwrap_or_default();
    if !prod_tags.is_empty() {
        let tag_labels: Vec<String> = prod_tags
            .iter()
            .map(|t| {
                format!(
                    "<a class=\"wpc-meta-tag\" href=\"/product-tag/{}/\">{}</a>",
                    esc(&t.slug),
                    esc(&t.name)
                )
            })
            .collect();
        let _ = write!(
            body,
            "<span class=\"tagged_as\"><strong>Tags:</strong> {}</span>",
            tag_labels.join(" ")
        );
    }
    body.push_str("</div></div></div>");

    // Authentic WooCommerce Product Tabs: Description | Additional information | Reviews (N)
    let has_additional = product.weight_grams > 0
        || product.length_mm > 0
        || product.width_mm > 0
        || product.height_mm > 0
        || !product.attributes.is_empty()
        || !variations.is_empty();

    let default_tab = if open_reviews_tab && settings.enable_reviews {
        "tab-reviews"
    } else {
        "tab-description"
    };

    body.push_str("<section class=\"woocommerce-tabs wpc-tabs\">");
    body.push_str("<ul class=\"tabs wc-tabs wpc-tabs-nav\" role=\"tablist\">");
    let _ = write!(
        body,
        "<li role=\"presentation\"><button type=\"button\" role=\"tab\" class=\"wpc-tab-btn{}\" data-wpc-tab=\"tab-description\" aria-controls=\"tab-description\" aria-selected=\"{}\" onclick=\"wpcOpenTab('tab-description')\">Description</button></li>",
        if default_tab == "tab-description" {
            " is-active"
        } else {
            ""
        },
        if default_tab == "tab-description" {
            "true"
        } else {
            "false"
        },
    );
    if has_additional {
        body.push_str(
            "<li role=\"presentation\"><button type=\"button\" role=\"tab\" class=\"wpc-tab-btn\" data-wpc-tab=\"tab-additional-info\" aria-controls=\"tab-additional-info\" aria-selected=\"false\" onclick=\"wpcOpenTab('tab-additional-info')\">Additional information</button></li>",
        );
    }
    if settings.enable_reviews {
        let _ = write!(
            body,
            "<li role=\"presentation\"><button type=\"button\" role=\"tab\" class=\"wpc-tab-btn{}\" data-wpc-tab=\"tab-reviews\" aria-controls=\"tab-reviews\" aria-selected=\"{}\" onclick=\"wpcOpenTab('tab-reviews')\">Reviews ({})</button></li>",
            if default_tab == "tab-reviews" {
                " is-active"
            } else {
                ""
            },
            if default_tab == "tab-reviews" {
                "true"
            } else {
                "false"
            },
            reviews.len(),
        );
    }
    body.push_str("</ul>");

    // Tab 1: Description
    let desc_hidden = if default_tab == "tab-description" {
        ""
    } else {
        " hidden"
    };
    let desc_content = if !product.description.trim().is_empty() {
        esc(&product.description).replace('\n', "<br>")
    } else if !product.short_description.trim().is_empty() {
        esc(&product.short_description).replace('\n', "<br>")
    } else {
        "<span class=\"wpc-muted\">No additional product description provided.</span>".to_string()
    };
    let _ = write!(
        body,
        "<div id=\"tab-description\" class=\"woocommerce-Tabs-panel wpc-tab-panel{}\" role=\"tabpanel\"{desc_hidden}>\
           <h2>Description</h2>\
           <div class=\"wpc-prose\"><p>{desc_content}</p></div>\
         </div>",
        if default_tab == "tab-description" {
            " is-active"
        } else {
            ""
        },
    );

    // Tab 2: Additional information
    if has_additional {
        body.push_str(
            "<div id=\"tab-additional-info\" class=\"woocommerce-Tabs-panel wpc-tab-panel\" role=\"tabpanel\" hidden>\
               <h2>Additional information</h2>\
               <table class=\"woocommerce-product-attributes shop_attributes wpc-attr-table\"><tbody>",
        );
        if product.weight_grams > 0 {
            let weight_str = if product.weight_grams >= 1000 {
                format!("{:.2} kg", f64::from(product.weight_grams) / 1000.0)
            } else {
                format!("{} g", product.weight_grams)
            };
            let _ = write!(body, "<tr><th>Weight</th><td>{weight_str}</td></tr>");
        }
        if product.length_mm > 0 || product.width_mm > 0 || product.height_mm > 0 {
            let _ = write!(
                body,
                "<tr><th>Dimensions</th><td>{} &times; {} &times; {} mm</td></tr>",
                product.length_mm, product.width_mm, product.height_mm
            );
        }
        for attr in product.attributes.iter().filter(|a| a.visible) {
            let _ = write!(
                body,
                "<tr><th>{}</th><td>{}</td></tr>",
                esc(&attr.name),
                esc(&attr.options.join(", "))
            );
        }
        if !variations.is_empty() && product.attributes.is_empty() {
            let labels: Vec<String> = variations.iter().map(|v| esc(&v.label())).collect();
            let _ = write!(
                body,
                "<tr><th>Available Options</th><td>{}</td></tr>",
                labels.join(", ")
            );
        }
        body.push_str("</tbody></table></div>");
    }

    // Tab 3: Reviews
    if settings.enable_reviews {
        let rev_hidden = if default_tab == "tab-reviews" {
            ""
        } else {
            " hidden"
        };
        let _ = write!(
            body,
            "<div id=\"tab-reviews\" class=\"woocommerce-Tabs-panel wpc-tab-panel{}\" role=\"tabpanel\"{rev_hidden}>\
               <h2>Reviews</h2>",
            if default_tab == "tab-reviews" {
                " is-active"
            } else {
                ""
            },
        );
        if reviews.is_empty() {
            body.push_str(
                "<p class=\"wpc-muted\">There are no reviews yet. Be the first to review this product.</p>",
            );
        } else {
            body.push_str("<div class=\"wpc-reviews-list\">");
            for r in &reviews {
                let _ = write!(
                    body,
                    "<article class=\"wpc-review\">\
                       <div class=\"wpc-review-head\">\
                         <div><strong>{}</strong> <span class=\"wpc-muted\">&mdash; {}</span></div>\
                         {}\
                       </div>\
                       <p class=\"wpc-review-body\">{}</p>\
                     </article>",
                    esc(&r.reviewer_name),
                    esc(&r.created_at),
                    render_stars_html(r.rating.clamp(1, 5) * 100),
                    esc(&r.review_text)
                );
            }
            body.push_str("</div>");
        }
        let _ = write!(
            body,
            "<form method=\"post\" action=\"{form_action}\" class=\"wpc-review-form\">\
               <h3>Add a review</h3>"
        );
        body.push_str(
            "<p class=\"wpc-muted\" style=\"margin:0 0 8px\">Your email address will not be published. Required fields are marked *</p>\
               <input type=\"hidden\" name=\"wpc_action\" value=\"submit_review\">\
               <div class=\"wpc-field\">\
                 <span>Your rating *</span>\
                 <div class=\"wpc-star-picker-row\">\
                   <div class=\"wpc-star-picker\" role=\"radiogroup\" aria-label=\"Star rating\">\
                     <button type=\"button\" data-star=\"1\" onclick=\"wpcSetRating(1)\" aria-label=\"1 star\">&#9733;</button>\
                     <button type=\"button\" data-star=\"2\" onclick=\"wpcSetRating(2)\" aria-label=\"2 stars\">&#9733;</button>\
                     <button type=\"button\" data-star=\"3\" onclick=\"wpcSetRating(3)\" aria-label=\"3 stars\">&#9733;</button>\
                     <button type=\"button\" data-star=\"4\" onclick=\"wpcSetRating(4)\" aria-label=\"4 stars\">&#9733;</button>\
                     <button type=\"button\" data-star=\"5\" class=\"is-on\" onclick=\"wpcSetRating(5)\" aria-label=\"5 stars\">&#9733;</button>\
                   </div>\
                   <select id=\"wpc-rating-select\" name=\"rating\" onchange=\"wpcSyncStars(this.value)\">\
                     <option value=\"5\" selected>5 &mdash; Perfect</option>\
                     <option value=\"4\">4 &mdash; Good</option>\
                     <option value=\"3\">3 &mdash; Average</option>\
                     <option value=\"2\">2 &mdash; Not that bad</option>\
                     <option value=\"1\">1 &mdash; Very poor</option>\
                   </select>\
                 </div>\
               </div>\
               <label class=\"wpc-field\"><span>Your review *</span><textarea name=\"review_text\" rows=\"4\" required placeholder=\"Share your thoughts about this product…\"></textarea></label>\
               <div class=\"wpc-grid-2\">\
                 <label class=\"wpc-field\"><span>Name *</span><input type=\"text\" name=\"reviewer_name\" required></label>\
                 <label class=\"wpc-field\"><span>Email</span><input type=\"email\" name=\"reviewer_email\"></label>\
               </div>\
               <div><button type=\"submit\" class=\"wpc-btn\">Submit Review</button></div>\
             </form></div>",
        );
    }
    body.push_str("</section>");

    // Inline JS for gallery swap, studio views, variation price/stock sync, quantity stepper, tabs, and star rating picker
    body.push_str(
        "<script>(function(){\
          window.wpcSwapImg=function(btn,src){\
            var m=document.getElementById('wpc-main-img');if(m)m.src=src;\
            document.querySelectorAll('.wpc-thumb-btn').forEach(function(b){b.classList.remove('is-active');});\
            if(btn)btn.classList.add('is-active');\
          };\
          window.wpcSwapStudioView=function(btn,mode){\
            var st=document.getElementById('wpc-gallery-stage');\
            if(st)st.setAttribute('data-studio-view',mode);\
            document.querySelectorAll('.wpc-thumb-btn').forEach(function(b){b.classList.remove('is-active');});\
            if(btn)btn.classList.add('is-active');\
          };\
          window.wpcSyncVariation=function(sel){\
            if(!sel||!sel.options||sel.selectedIndex<0)return;\
            var opt=sel.options[sel.selectedIndex];\
            var reg=opt.getAttribute('data-regular')||'';\
            var act=opt.getAttribute('data-active')||'';\
            var onsale=opt.getAttribute('data-onsale')==='1';\
            var priceEl=document.getElementById('wpc-product-price');\
            if(priceEl&&act){\
              priceEl.textContent='';\
              if(onsale&&reg){\
                var d=document.createElement('del');d.textContent=reg;priceEl.appendChild(d);\
                priceEl.appendChild(document.createTextNode(' '));\
              }\
              var i=document.createElement('ins');i.textContent=act;priceEl.appendChild(i);\
            }\
            var stockText=opt.getAttribute('data-stock');\
            var inStock=opt.getAttribute('data-instock')!=='0';\
            var stockEl=document.getElementById('wpc-stock-status');\
            if(stockEl&&stockText){\
              stockEl.classList.toggle('ok',inStock);stockEl.classList.toggle('in-stock',inStock);\
              stockEl.classList.toggle('err',!inStock);stockEl.classList.toggle('out-of-stock',!inStock);\
              var span=stockEl.querySelector('.wpc-stock-text');if(span)span.textContent=stockText;\
            }\
            var sku=opt.getAttribute('data-sku');\
            var skuEl=document.getElementById('wpc-product-sku');\
            if(skuEl&&sku)skuEl.textContent=sku;\
          };\
          window.wpcStepQty=function(btn,delta){\
            var inp=btn.parentNode.querySelector('input[type=\"number\"]');if(!inp)return;\
            var min=inp.min!==''?parseInt(inp.min,10):1,max=inp.max!==''?parseInt(inp.max,10):99,cur=inp.value!==''?parseInt(inp.value,10):min;\
            var next=Math.min(max,Math.max(min,(isNaN(cur)?min:cur)+delta));inp.value=String(next);\
          };\
          window.wpcOpenTab=function(id){\
            document.querySelectorAll('.wpc-tab-btn').forEach(function(b){\
              var active=b.getAttribute('data-wpc-tab')===id;\
              b.classList.toggle('is-active',active);b.setAttribute('aria-selected',active?'true':'false');\
            });\
            document.querySelectorAll('.wpc-tab-panel').forEach(function(p){\
              var active=p.id===id;p.classList.toggle('is-active',active);p.hidden=!active;\
            });\
          };\
          window.wpcSyncStars=function(val){\
            var n=parseInt(val||'5',10);\
            document.querySelectorAll('.wpc-star-picker button').forEach(function(b){\
              b.classList.toggle('is-on',parseInt(b.getAttribute('data-star')||'0',10)<=n);\
            });\
          };\
          window.wpcSetRating=function(n){\
            var sel=document.getElementById('wpc-rating-select');if(sel)sel.value=String(n);\
            window.wpcSyncStars(n);\
          };\
          window.wpcSyncStars(5);\
        })();</script>",
    );

    body
}

fn serve_cart_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let (session_key, minted) = resolve_session_key(cx, &req.cookies, req.header("cart-token"));
    let is_https = cx.host_site_url().starts_with("https://");
    let mut session = load_session(cx, &session_key).unwrap_or_default();
    let mut notice: Option<(bool, String)> = None;

    if req.get_str("added").as_deref() == Some("1") {
        notice = Some((false, "Product has been added to your cart.".into()));
    } else if let Some(err) = req.get_str("err") {
        notice = Some((true, err));
    }

    if req.is_post() {
        let action = req.post_str("wpc_action").unwrap_or_default();
        match action.as_str() {
            "update_qty" => {
                let key = req.post_str("item_key").unwrap_or_default();
                let qty = req
                    .post_str("quantity")
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or(1);
                match update_cart_item(cx, &mut session, &key, qty) {
                    Ok(()) => notice = Some((false, "Cart updated.".into())),
                    Err(e) => notice = Some((true, e)),
                }
            }
            "remove_item" => {
                let key = req.post_str("item_key").unwrap_or_default();
                let _ = remove_cart_item(cx, &mut session, &key);
                notice = Some((false, "Item removed from cart.".into()));
            }
            "apply_coupon" => {
                let code = req.post_str("coupon_code").unwrap_or_default();
                match apply_coupon_to_cart(cx, &mut session, &code) {
                    Ok(()) => {
                        notice = Some((
                            false,
                            format!(
                                "Coupon code '{}' applied successfully.",
                                code.to_uppercase()
                            ),
                        ))
                    }
                    Err(e) => notice = Some((true, e)),
                }
            }
            "remove_coupon" => {
                let code = req.post_str("coupon_code").unwrap_or_default();
                let _ = remove_coupon_from_cart(cx, &mut session, &code);
                notice = Some((false, "Coupon has been removed.".into()));
            }
            "select_shipping" => {
                session.chosen_shipping_method =
                    req.post_str("shipping_method").unwrap_or_default();
                let _ = save_session(cx, &mut session);
                notice = Some((false, "Shipping method updated.".into()));
            }
            _ => {}
        }
    }

    let content = render_cart_inner(cx, &session, &settings, notice);
    let mut resp = render_page_shell(cx, &settings, "Cart", &content, req);
    if minted || req.is_post() || session.session_key != session_key {
        resp = resp.with_cookie(session_cookie_header(&session.session_key, is_https));
    }
    resp
}

fn render_cart_inner<C: PluginHost>(
    cx: &mut C,
    session: &crate::cart::CartSession,
    settings: &CommerceSettings,
    notice: Option<(bool, String)>,
) -> String {
    let totals = compute_cart_totals_with_context(cx, session, settings)
        .map(|b| b.totals)
        .unwrap_or(CartTotals {
            currency: settings.currency.clone(),
            prices_include_tax: settings.prices_include_tax,
            ..Default::default()
        });

    let mut out = String::from("<h1 class=\"wpc-page-title\">Cart</h1>");
    if let Some((is_err, msg)) = notice {
        let cls = if is_err {
            "woocommerce-error wpc-alert err"
        } else {
            "woocommerce-message wpc-alert ok"
        };
        let _ = write!(
            out,
            "<div class=\"{cls}\" role=\"alert\">{}</div>",
            esc(&msg)
        );
    }

    if totals.lines.is_empty() {
        out.push_str(
            "<div class=\"cart-empty wpc-empty\">\
               <h3>Your cart is currently empty</h3>\
               <p class=\"wpc-muted\">Looks like you haven't added any products to your cart yet.</p>\
               <p style=\"margin-top:18px\"><a class=\"wpc-btn\" href=\"/shop/\">Return to shop</a></p>\
             </div>",
        );
        return out;
    }

    out.push_str(
        "<div class=\"wc-block-cart wpc-cart-layout\">\
           <div class=\"wc-block-cart__main wpc-cart-main\">\
             <table class=\"shop_table shop_table_responsive cart wc-block-cart-items wpc-cart-table\">\
               <thead><tr>\
                 <th class=\"product-name\"><span>Product</span></th>\
                 <th class=\"product-subtotal\" style=\"text-align:right\"><span>Total</span></th>\
               </tr></thead><tbody>",
    );

    for line in &totals.lines {
        let thumb_html = render_product_image_or_art(
            &line.image_url,
            &line.slug,
            &line.name,
            "wpc-cart-thumb-media",
        );
        let var_html = if line.variation_label.is_empty() {
            String::new()
        } else {
            format!(
                "<div class=\"wpc-cart-var\">{}</div>",
                esc(&line.variation_label)
            )
        };
        let minus_disabled = if line.quantity <= 1 { " disabled" } else { "" };
        let _ = write!(
            out,
            "<tr class=\"woocommerce-cart-form__cart-item cart_item wc-block-cart-items__row\">\
               <td class=\"product-name wc-block-cart-item__product\">\
                 <div class=\"wpc-cart-prod\">\
                   <a href=\"/product/{}/\" class=\"wpc-cart-thumb-link\">{thumb_html}</a>\
                   <div class=\"wpc-cart-prod-info\">\
                     <a href=\"/product/{}/\" class=\"wc-block-components-product-name wpc-cart-prod-title\">{}</a>\
                     <div class=\"wpc-cart-unit-price\">{}</div>\
                     {var_html}\
                     <div class=\"wpc-cart-item-controls\">\
                       <form method=\"post\" action=\"/cart/\" class=\"wc-block-components-quantity-selector wpc-cart-qty-form\">\
                         <input type=\"hidden\" name=\"wpc_action\" value=\"update_qty\">\
                         <input type=\"hidden\" name=\"item_key\" value=\"{}\">\
                         <div class=\"wpc-qty-stepper wpc-qty-stepper-sm\">\
                           <button type=\"button\" class=\"wpc-qty-btn\" onclick=\"wpcCartStepQty(this,-1)\" aria-label=\"Reduce quantity\"{minus_disabled}>&minus;</button>\
                           <input type=\"number\" name=\"quantity\" class=\"wpc-qty-field\" value=\"{}\" min=\"1\" max=\"99\" aria-label=\"Quantity\" onchange=\"this.form.submit()\">\
                           <button type=\"button\" class=\"wpc-qty-btn\" onclick=\"wpcCartStepQty(this,1)\" aria-label=\"Increase quantity\">+</button>\
                         </div>\
                         <noscript><button type=\"submit\" class=\"wpc-btn-sm\">Update</button></noscript>\
                       </form>\
                       <form method=\"post\" action=\"/cart/\" class=\"wpc-remove-form\">\
                         <input type=\"hidden\" name=\"wpc_action\" value=\"remove_item\">\
                         <input type=\"hidden\" name=\"item_key\" value=\"{}\">\
                         <button type=\"submit\" class=\"wc-block-cart-item__remove-link wpc-remove-link\">Remove item</button>\
                       </form>\
                     </div>\
                   </div>\
                 </div>\
               </td>\
               <td class=\"product-subtotal wc-block-cart-item__total\" style=\"text-align:right\">\
                 <strong class=\"wpc-line-total\">{}</strong>\
               </td>\
             </tr>",
            esc(&line.slug),
            esc(&line.slug),
            esc(&line.name),
            esc(&settings.format_price(line.unit_price_cents)),
            esc(&line.key),
            line.quantity,
            esc(&line.key),
            esc(&settings.format_price(line.line_subtotal_cents)),
        );
    }
    out.push_str("</tbody></table></div>");

    // Sticky Cart Totals Card (WooCommerce 9.x Cart Block sidebar)
    out.push_str(
        "<aside class=\"wc-block-cart__sidebar cart_totals wpc-card wpc-totals-card wpc-sticky-card\">\
           <h2 class=\"wc-block-cart__totals-title\">Cart totals</h2>",
    );

    if settings.enable_coupons {
        out.push_str(
            "<details class=\"wc-block-components-totals-coupon wpc-coupon-accordion\">\
               <summary class=\"wpc-coupon-summary\">\
                 <span>Add a coupon</span>\
                 <svg class=\"wpc-chevron\" width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"m6 9 6 6 6-6\"/></svg>\
               </summary>\
               <form method=\"post\" action=\"/cart/\" class=\"wpc-coupon-panel\">\
                 <input type=\"hidden\" name=\"wpc_action\" value=\"apply_coupon\">\
                 <input type=\"text\" name=\"coupon_code\" class=\"wpc-coupon-field\" placeholder=\"Enter code (e.g. WELCOME10)\" aria-label=\"Coupon code\" required>\
                 <button type=\"submit\" class=\"wpc-btn wpc-btn-secondary wpc-btn-compact\">Apply</button>\
               </form>\
             </details>",
        );
    }

    let _ = write!(
        out,
        "<div class=\"wpc-row\"><span>Subtotal</span><strong class=\"wpc-num\">{}</strong></div>",
        esc(&settings.format_price(totals.subtotal_cents))
    );
    for c in &totals.coupons {
        let _ = write!(
            out,
            "<div class=\"wpc-row wpc-discount-row\">\
               <span class=\"wpc-coupon-line\">Discount <span class=\"wpc-coupon-pill\">{}</span>\
                 <form method=\"post\" action=\"/cart/\" style=\"display:inline\">\
                   <input type=\"hidden\" name=\"wpc_action\" value=\"remove_coupon\">\
                   <input type=\"hidden\" name=\"coupon_code\" value=\"{}\">\
                   <button type=\"submit\" class=\"wpc-chip-rm\" aria-label=\"Remove coupon {}\">&times;</button>\
                 </form>\
               </span>\
               <span class=\"wpc-discount-amt wpc-num\">&minus;{}</span>\
             </div>",
            esc(&c.code),
            esc(&c.code),
            esc(&c.code),
            esc(&settings.format_price(c.discount_cents))
        );
    }
    if totals.needs_shipping && !totals.shipping_rates.is_empty() {
        out.push_str(
            "<form method=\"post\" action=\"/cart/\" class=\"wpc-ship-box\">\
               <input type=\"hidden\" name=\"wpc_action\" value=\"select_shipping\">\
               <div class=\"wpc-ship-title\">Shipping</div>",
        );
        let chosen_id = totals
            .chosen_shipping
            .as_ref()
            .map(|r| r.id.as_str())
            .unwrap_or("");
        for rate in &totals.shipping_rates {
            let is_chosen = rate.id == chosen_id;
            let chk = if is_chosen { " checked" } else { "" };
            let active_cls = if is_chosen { " is-selected" } else { "" };
            let _ = write!(
                out,
                "<label class=\"wpc-radio{active_cls}\">\
                   <input type=\"radio\" name=\"shipping_method\" value=\"{}\"{chk} onchange=\"this.form.submit()\">\
                   <span>{}</span>\
                   <strong class=\"wpc-num\">{}</strong>\
                 </label>",
                esc(&rate.id),
                esc(&rate.label),
                if rate.cost_cents == 0 {
                    "Free".to_string()
                } else {
                    esc(&settings.format_price(rate.cost_cents))
                }
            );
        }
        out.push_str("</form>");
    }
    if totals.tax_total_cents > 0 {
        let _ = write!(
            out,
            "<div class=\"wpc-row\"><span>Estimated tax{}</span><span class=\"wpc-num\">{}</span></div>",
            if totals.prices_include_tax {
                " (incl.)"
            } else {
                ""
            },
            esc(&settings.format_price(totals.tax_total_cents))
        );
    }
    let _ = write!(
        out,
        "<div class=\"wpc-row total\"><span>Estimated total</span><strong class=\"wpc-num\">{}</strong></div>\
         <div class=\"wc-proceed-to-checkout\" style=\"margin-top:20px\">\
           <a class=\"checkout-button wpc-btn wpc-btn-lg wpc-btn-full\" href=\"/checkout/\">Proceed to Checkout</a>\
         </div>\
         </aside></div>\
         <script>(function(){{\
           window.wpcCartStepQty=function(btn,delta){{\
             var form=btn.closest('form');if(!form)return;\
             var inp=form.querySelector('input[name=\"quantity\"]');if(!inp)return;\
             var min=parseInt(inp.min||'1',10),max=parseInt(inp.max||'99',10),cur=parseInt(inp.value||'1',10);\
             var next=Math.min(max,Math.max(min,(isNaN(cur)?1:cur)+delta));\
             if(next!==cur){{inp.value=String(next);form.submit();}}\
           }};\
         }})();</script>",
        esc(&settings.format_price(totals.total_cents))
    );

    let cart_pids: Vec<i64> = totals.lines.iter().map(|l| l.product_id).collect();
    let cross_sells =
        crate::tags_attrs::list_cross_sell_products_for_cart(cx, &cart_pids, 3).unwrap_or_default();
    if !cross_sells.is_empty() {
        out.push_str(
            "<section class=\"cross-sells wpc-section\"><h2>You may be interested in&hellip;</h2>",
        );
        out.push_str(&render_product_grid(cx, &cross_sells, settings));
        out.push_str("</section>");
    }
    out
}

pub fn can_register_at_checkout<C: PluginHost>(cx: &mut C, settings: &CommerceSettings) -> bool {
    let users_can_register =
        wprs_sdk::options::get_option_as::<_, String>(cx, "users_can_register").is_some_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
        });
    if !users_can_register {
        return false;
    }
    if let Some(opt) = wprs_sdk::options::get_option_as::<_, String>(
        cx,
        "woocommerce_enable_signup_and_login_from_checkout",
    ) {
        return matches!(
            opt.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        );
    }
    settings.enable_signup_and_login_from_checkout
}

fn serve_checkout_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let (session_key, minted) = resolve_session_key(cx, &req.cookies, req.header("cart-token"));
    let is_https = cx.host_site_url().starts_with("https://");
    let mut session = load_session(cx, &session_key).unwrap_or_default();
    let mut err_msg: Option<String> = req.get_str("err").filter(|s| !s.trim().is_empty());
    let mut ok_msg: Option<String> = None;

    if req.is_post() {
        let sent_nonce = req.post_str("wpc_checkout_nonce").unwrap_or_default();
        if !cx.host_verify_nonce(&sent_nonce, CHECKOUT_NONCE_ACTION) {
            err_msg = Some("Security check failed. Please reload and try again.".into());
        } else {
            let action = req.post_str("wpc_action").unwrap_or_default();
            if action == "apply_coupon" {
                let code = req.post_str("coupon_code").unwrap_or_default();
                match apply_coupon_to_cart(cx, &mut session, &code) {
                    Ok(()) => {
                        ok_msg = Some(format!(
                            "Coupon code '{}' applied successfully.",
                            code.to_uppercase()
                        ));
                    }
                    Err(e) => err_msg = Some(e),
                }
            } else if action == "remove_coupon" {
                let code = req.post_str("coupon_code").unwrap_or_default();
                let _ = remove_coupon_from_cart(cx, &mut session, &code);
                ok_msg = Some("Coupon has been removed.".into());
            } else {
                let billing = Address {
                    first_name: req.post_str("billing_first_name").unwrap_or_default(),
                    last_name: req.post_str("billing_last_name").unwrap_or_default(),
                    company: req.post_str("billing_company").unwrap_or_default(),
                    address_1: req.post_str("billing_address_1").unwrap_or_default(),
                    address_2: req.post_str("billing_address_2").unwrap_or_default(),
                    city: req.post_str("billing_city").unwrap_or_default(),
                    state: req.post_str("billing_state").unwrap_or_default(),
                    postcode: req.post_str("billing_postcode").unwrap_or_default(),
                    country: req
                        .post_str("billing_country")
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| settings.store_country.clone()),
                    email: req.post_str("billing_email").unwrap_or_default(),
                    phone: req.post_str("billing_phone").unwrap_or_default(),
                };
                let shipping = if req.post_str("ship_to_different_address").is_some() {
                    Some(Address {
                        first_name: req.post_str("shipping_first_name").unwrap_or_default(),
                        last_name: req.post_str("shipping_last_name").unwrap_or_default(),
                        company: req.post_str("shipping_company").unwrap_or_default(),
                        address_1: req.post_str("shipping_address_1").unwrap_or_default(),
                        address_2: req.post_str("shipping_address_2").unwrap_or_default(),
                        city: req.post_str("shipping_city").unwrap_or_default(),
                        state: req.post_str("shipping_state").unwrap_or_default(),
                        postcode: req.post_str("shipping_postcode").unwrap_or_default(),
                        country: req
                            .post_str("shipping_country")
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| billing.country.clone()),
                        email: billing.email.clone(),
                        phone: billing.phone.clone(),
                    })
                } else {
                    None
                };
                if session.items.is_empty() {
                    err_msg = Some("Your cart is empty.".into());
                } else if !crate::locale::validate_postcode(&billing.country, &billing.postcode) {
                    err_msg = Some(format!(
                        "Please enter a valid postcode / ZIP for {}.",
                        billing.country
                    ));
                } else if let Some(ref ship) = shipping
                    && !ship.postcode.trim().is_empty()
                    && !crate::locale::validate_postcode(&ship.country, &ship.postcode)
                {
                    err_msg = Some(format!(
                        "Please enter a valid shipping postcode / ZIP for {}.",
                        ship.country
                    ));
                } else {
                    let wants_create_account =
                        cx.host_current_user_id() == 0 && req.post_str("create_account").is_some();
                    let raw_pw = req.post_str("account_password").unwrap_or_default();
                    if wants_create_account && !can_register_at_checkout(cx, &settings) {
                        err_msg = Some("Account creation during checkout is disabled.".into());
                    } else if wants_create_account
                        && !raw_pw.trim().is_empty()
                        && raw_pw.trim().len() < 8
                    {
                        err_msg =
                            Some("Account password must be at least 8 characters long.".into());
                    } else {
                        let payment_method = req.post_str("payment_method").unwrap_or_default();
                        let shipping_method = req.post_str("shipping_method");
                        let customer_note = req.post_str("order_comments").unwrap_or_default();
                        let stripe_payment_intent_id = req
                            .post_str("stripe_payment_intent_id")
                            .filter(|s| !s.trim().is_empty());

                        match place_order_from_cart(
                            cx,
                            &mut session,
                            CheckoutInput {
                                billing: billing.clone(),
                                shipping: shipping.clone(),
                                payment_method,
                                shipping_method,
                                customer_note,
                                created_via: "checkout".into(),
                                stripe_payment_intent_id,
                            },
                        ) {
                            Ok(res) => {
                                if wants_create_account {
                                    let pw = if raw_pw.trim().is_empty() {
                                        crate::crypto::generate_order_key()
                                    } else {
                                        raw_pw
                                    };
                                    let login = billing
                                        .email
                                        .split('@')
                                        .next()
                                        .unwrap_or("customer")
                                        .chars()
                                        .filter(|c| {
                                            c.is_ascii_alphanumeric() || *c == '_' || *c == '-'
                                        })
                                        .collect::<String>();
                                    let login = if login.is_empty() {
                                        "customer".to_string()
                                    } else {
                                        login
                                    };
                                    let mut created_uid = 0u64;
                                    if let Ok(new_uid) = cx.host_create_user(
                                        &login,
                                        &billing.email,
                                        &pw,
                                        crate::roles::ROLE_CUSTOMER,
                                    ) && new_uid > 0
                                    {
                                        created_uid = new_uid;
                                        let p = cx.host_table_prefix();
                                        let _ = cx.host_db_execute(&format!(
                                            "UPDATE {p}wc_orders SET customer_id = {new_uid} WHERE id = {}",
                                            res.order.id
                                        ));
                                    }
                                    let _ = crate::customers::create_customer(
                                        cx,
                                        crate::customers::CustomerProfile {
                                            user_id: created_uid,
                                            email: billing.email.clone(),
                                            first_name: billing.first_name.clone(),
                                            last_name: billing.last_name.clone(),
                                            username: login,
                                            billing: billing.clone(),
                                            shipping: shipping
                                                .clone()
                                                .unwrap_or_else(|| billing.clone()),
                                            ..Default::default()
                                        },
                                        None,
                                    );
                                }
                                return PluginFrontendResponse::redirect(res.redirect_url)
                                    .with_cookie(session_cookie_header(
                                        &session.session_key,
                                        is_https,
                                    ));
                            }
                            Err(e) => err_msg = Some(e),
                        }
                    }
                }
            }
        }
    }

    let content = render_checkout_inner(
        cx,
        &session,
        &settings,
        err_msg.as_deref(),
        ok_msg.as_deref(),
    );
    let mut resp = render_page_shell(cx, &settings, "Checkout", &content, req);
    if minted || req.is_post() || session.session_key != session_key {
        resp = resp.with_cookie(session_cookie_header(&session.session_key, is_https));
    }
    resp
}

fn render_checkout_inner<C: PluginHost>(
    cx: &mut C,
    session: &crate::cart::CartSession,
    settings: &CommerceSettings,
    err_msg: Option<&str>,
    ok_msg: Option<&str>,
) -> String {
    let totals = match compute_cart_totals_with_context(cx, session, settings) {
        Ok(b) => b.totals,
        Err(e) => {
            return format!(
                "<div class=\"woocommerce-error wpc-alert err\">{}</div>",
                esc(&e)
            );
        }
    };
    if totals.lines.is_empty() {
        return "<div class=\"wpc-empty\"><h2>Checkout</h2><p class=\"wpc-muted\">Your cart is currently empty.</p>\
                <p style=\"margin-top:16px\"><a class=\"wpc-btn\" href=\"/shop/\">Return to shop</a></p></div>"
            .into();
    }

    let nonce = cx.host_create_nonce(CHECKOUT_NONCE_ACTION);
    let user_info = {
        let uid = cx.host_current_user_id();
        if uid > 0 {
            cx.host_user_info(uid)
        } else {
            None
        }
    };
    let b = &session.customer.billing;
    let default_email = if !b.email.is_empty() {
        b.email.clone()
    } else {
        user_info
            .as_ref()
            .map(|u| u.email.clone())
            .unwrap_or_default()
    };
    let default_country = if !b.country.is_empty() {
        b.country.clone()
    } else {
        settings.store_country.clone()
    };

    let mut out = String::from("<h1 class=\"wpc-page-title\">Checkout</h1>");
    if let Some(ok) = ok_msg {
        let _ = write!(
            out,
            "<div class=\"woocommerce-message wpc-alert ok\" role=\"status\">{}</div>",
            esc(ok)
        );
    }
    if let Some(err) = err_msg {
        let _ = write!(
            out,
            "<div class=\"woocommerce-error wpc-alert err\" role=\"alert\">{}</div>",
            esc(err)
        );
    }

    let billing_country_opts = render_country_options(&default_country);
    let shipping_country_opts = render_country_options(&default_country);
    let has_shipping = totals.needs_shipping && !totals.shipping_rates.is_empty();
    let payment_step_num = if has_shipping { 4 } else { 3 };
    let guest_account_block = if cx.host_current_user_id() == 0
        && can_register_at_checkout(cx, settings)
    {
        "<div class=\"wpc-check-row wpc-check-compact\">\
           <label class=\"wpc-checkbox-label\"><input type=\"checkbox\" id=\"wpc-create-acct\" name=\"create_account\" value=\"1\"> <span>Create an account?</span></label>\
         </div>\
         <div id=\"wpc-acct-pw\" class=\"wpc-sub-fields\" style=\"display:none\">\
           <label class=\"wpc-field\" style=\"margin-bottom:0\"><span>Create account password <span class=\"optional\">(optional, auto-generated if blank)</span></span><input type=\"password\" name=\"account_password\" autocomplete=\"new-password\"></label>\
         </div>"
    } else {
        ""
    };
    let wc_co_nonce = esc(&cx.host_create_nonce("woocommerce-process_checkout"));

    out.push_str("<div class=\"wc-block-checkout wpc-checkout-layout\">");

    // Left Column: Numbered WooCommerce 9.x Checkout Block Form
    let _ = write!(
        out,
        "<form method=\"post\" action=\"/checkout/\" id=\"wpc-checkout-form\" class=\"checkout woocommerce-checkout wc-block-checkout__form wpc-checkout-fields\">\
           <input type=\"hidden\" name=\"wpc_checkout_nonce\" value=\"{}\">\
           <input type=\"hidden\" id=\"woocommerce-process-checkout-nonce\" name=\"woocommerce-process-checkout-nonce\" value=\"{wc_co_nonce}\">\
           <section class=\"wc-block-components-checkout-step wpc-co-step\">\
             <div class=\"wpc-co-step-num\" aria-hidden=\"true\">1</div>\
             <div class=\"wpc-co-step-body\">\
               <div class=\"wpc-co-step-head\">\
                 <h2>Contact information</h2>\
                 <p class=\"wpc-co-step-desc\">We'll use this email to send you details and updates about your order.</p>\
               </div>\
               <label class=\"wpc-field\"><span>Email address <abbr class=\"required\" title=\"required\">*</abbr></span><input type=\"email\" name=\"billing_email\" value=\"{}\" autocomplete=\"email\" placeholder=\"you@example.com\" required></label>\
               {guest_account_block}\
             </div>\
           </section>\
           <section class=\"wc-block-components-checkout-step wpc-co-step woocommerce-billing-fields\">\
             <div class=\"wpc-co-step-num\" aria-hidden=\"true\">2</div>\
             <div class=\"wpc-co-step-body\">\
               <div class=\"wpc-co-step-head\">\
                 <h2>Billing &amp; Shipping address</h2>\
                 <p class=\"wpc-co-step-desc\">Enter the address where you want your order delivered.</p>\
               </div>\
               <div class=\"wpc-grid-2\">\
                 <label class=\"wpc-field\"><span>First name <abbr class=\"required\" title=\"required\">*</abbr></span><input type=\"text\" name=\"billing_first_name\" value=\"{}\" autocomplete=\"given-name\" required></label>\
                 <label class=\"wpc-field\"><span>Last name <abbr class=\"required\" title=\"required\">*</abbr></span><input type=\"text\" name=\"billing_last_name\" value=\"{}\" autocomplete=\"family-name\" required></label>\
               </div>\
               <label class=\"wpc-field\"><span>Company <span class=\"optional\">(optional)</span></span><input type=\"text\" name=\"billing_company\" value=\"{}\" autocomplete=\"organization\"></label>\
               <label class=\"wpc-field\"><span>Country / Region <abbr class=\"required\" title=\"required\">*</abbr></span><select name=\"billing_country\" autocomplete=\"country\" required>{billing_country_opts}</select></label>\
               <label class=\"wpc-field\"><span>Street address <abbr class=\"required\" title=\"required\">*</abbr></span><input type=\"text\" name=\"billing_address_1\" value=\"{}\" placeholder=\"House number and street name\" autocomplete=\"address-line1\" required></label>\
               <label class=\"wpc-field\"><span class=\"screen-reader-text\">Apartment, suite, unit, etc. (optional)</span><input type=\"text\" name=\"billing_address_2\" value=\"{}\" placeholder=\"Apartment, suite, unit, etc. (optional)\" autocomplete=\"address-line2\"></label>\
               <div class=\"wpc-grid-3\">\
                 <label class=\"wpc-field\"><span>City <abbr class=\"required\" title=\"required\">*</abbr></span><input type=\"text\" name=\"billing_city\" value=\"{}\" autocomplete=\"address-level2\" required></label>\
                 <label class=\"wpc-field\"><span>State / County</span><input type=\"text\" name=\"billing_state\" value=\"{}\" autocomplete=\"address-level1\"></label>\
                 <label class=\"wpc-field\"><span>ZIP / Postcode <abbr class=\"required\" title=\"required\">*</abbr></span><input type=\"text\" name=\"billing_postcode\" value=\"{}\" autocomplete=\"postal-code\" required></label>\
               </div>\
               <label class=\"wpc-field\"><span>Phone <span class=\"optional\">(optional)</span></span><input type=\"tel\" name=\"billing_phone\" value=\"{}\" autocomplete=\"tel\"></label>\
               <div class=\"wpc-check-row wpc-check-compact\">\
                 <label class=\"wpc-checkbox-label\"><input type=\"checkbox\" id=\"wpc-ship-diff\" name=\"ship_to_different_address\" value=\"1\"> <span>Use different shipping address</span></label>\
               </div>\
               <div id=\"wpc-shipping-fields\" class=\"wpc-sub-fields\" style=\"display:none\">\
                 <h3>Shipping address</h3>\
                 <div class=\"wpc-grid-2\">\
                   <label class=\"wpc-field\"><span>First name</span><input type=\"text\" name=\"shipping_first_name\"></label>\
                   <label class=\"wpc-field\"><span>Last name</span><input type=\"text\" name=\"shipping_last_name\"></label>\
                 </div>\
                 <label class=\"wpc-field\"><span>Company <span class=\"optional\">(optional)</span></span><input type=\"text\" name=\"shipping_company\"></label>\
                 <label class=\"wpc-field\"><span>Country / Region</span><select name=\"shipping_country\">{shipping_country_opts}</select></label>\
                 <label class=\"wpc-field\"><span>Street address</span><input type=\"text\" name=\"shipping_address_1\" placeholder=\"House number and street name\"></label>\
                 <label class=\"wpc-field\"><input type=\"text\" name=\"shipping_address_2\" placeholder=\"Apartment, suite, unit, etc. (optional)\"></label>\
                 <div class=\"wpc-grid-3\">\
                   <label class=\"wpc-field\"><span>City</span><input type=\"text\" name=\"shipping_city\"></label>\
                   <label class=\"wpc-field\"><span>State / County</span><input type=\"text\" name=\"shipping_state\"></label>\
                   <label class=\"wpc-field\"><span>ZIP / Postcode</span><input type=\"text\" name=\"shipping_postcode\"></label>\
                 </div>\
               </div>\
             </div>\
           </section>",
        esc(&nonce),
        esc(&default_email),
        esc(&b.first_name),
        esc(&b.last_name),
        esc(&b.company),
        esc(&b.address_1),
        esc(&b.address_2),
        esc(&b.city),
        esc(&b.state),
        esc(&b.postcode),
        esc(&b.phone),
    );

    // Step 3: Shipping options (if order needs shipping)
    if has_shipping {
        out.push_str(
            "<section class=\"wc-block-components-checkout-step wpc-co-step\">\
               <div class=\"wpc-co-step-num\" aria-hidden=\"true\">3</div>\
               <div class=\"wpc-co-step-body\">\
                 <div class=\"wpc-co-step-head\">\
                   <h2>Shipping options</h2>\
                   <p class=\"wpc-co-step-desc\">Select how you would like your order delivered.</p>\
                 </div>\
                 <div class=\"wpc-ship-list\">",
        );
        let chosen = totals
            .chosen_shipping
            .as_ref()
            .map(|r| r.id.as_str())
            .unwrap_or("");
        for rate in &totals.shipping_rates {
            let is_chosen = rate.id == chosen;
            let chk = if is_chosen { " checked" } else { "" };
            let active_cls = if is_chosen { " is-selected" } else { "" };
            let price_label = if rate.cost_cents == 0 {
                "Free".to_string()
            } else {
                settings.format_price(rate.cost_cents)
            };
            let _ = write!(
                out,
                "<label class=\"wpc-radio{active_cls}\">\
                   <input type=\"radio\" name=\"shipping_method\" value=\"{}\" data-price-label=\"{}\"{chk}>\
                   <span>{}</span>\
                   <strong class=\"wpc-num\">{}</strong>\
                 </label>",
                esc(&rate.id),
                esc(&price_label),
                esc(&rate.label),
                esc(&price_label),
            );
        }
        out.push_str("</div></div></section>");
    }

    // Step 4 (or 3): Payment options accordion (.wc_payment_methods)
    let gateways = enabled_gateways(settings);
    let stripe_embedded = settings.stripe_enabled
        && settings.stripe_embedded_checkout
        && !settings.stripe_publishable_key.is_empty();
    let mut stripe_rendered_inside = false;

    let _ = write!(
        out,
        "<section id=\"payment\" class=\"wc-block-components-checkout-step wpc-co-step woocommerce-checkout-payment\">\
           <div class=\"wpc-co-step-num\" aria-hidden=\"true\">{payment_step_num}</div>\
           <div class=\"wpc-co-step-body\">\
             <div class=\"wpc-co-step-head\">\
               <h2>Payment options</h2>\
               <p class=\"wpc-co-step-desc\">All transactions are secure and encrypted.</p>\
             </div>\
             <ul class=\"wc_payment_methods payment_methods methods\">"
    );
    for (idx, gw) in gateways.iter().enumerate() {
        let is_first = idx == 0;
        let chk = if is_first { " checked" } else { "" };
        let sel_cls = if is_first { " is-selected" } else { "" };
        let box_style = if is_first {
            ""
        } else {
            " style=\"display:none\""
        };
        let _ = write!(
            out,
            "<li class=\"wc_payment_method payment_method_{}{sel_cls}\">\
               <label class=\"wpc-pm-label\">\
                 <input type=\"radio\" name=\"payment_method\" value=\"{}\"{chk}>\
                 <span class=\"wpc-pm-title\">{}</span>\
               </label>\
               <div class=\"payment_box payment_method_{}\" data-wpc-pm-box=\"{}\"{box_style}>",
            esc(&gw.id),
            esc(&gw.id),
            esc(&gw.title),
            esc(&gw.id),
            esc(&gw.id),
        );
        if !gw.description.is_empty() {
            let _ = write!(out, "<p>{}</p>", esc(&gw.description));
        }
        if !gw.instructions.is_empty() && gw.instructions != gw.description {
            let _ = write!(
                out,
                "<p class=\"wpc-pm-inst\">{}</p>",
                esc(&gw.instructions)
            );
        }
        if gw.id == "stripe" && stripe_embedded {
            stripe_rendered_inside = true;
            out.push_str(
                "<div id=\"wpc-stripe-element-wrap\" class=\"wpc-stripe-box\">\
                   <div id=\"wpc-stripe-payment-element\"></div>\
                   <input type=\"hidden\" id=\"wpc-stripe-pi\" name=\"stripe_payment_intent_id\" value=\"\">\
                   <div id=\"wpc-stripe-err\" class=\"wpc-stripe-err\"></div>\
                 </div>",
            );
        }
        out.push_str("</div></li>");
    }
    out.push_str("</ul>");

    if stripe_embedded && !stripe_rendered_inside {
        out.push_str(
            "<div id=\"wpc-stripe-element-wrap\" class=\"wpc-stripe-box\">\
               <div id=\"wpc-stripe-payment-element\"></div>\
               <input type=\"hidden\" id=\"wpc-stripe-pi\" name=\"stripe_payment_intent_id\" value=\"\">\
               <div id=\"wpc-stripe-err\" class=\"wpc-stripe-err\"></div>\
             </div>",
        );
    }

    // Order Note collapsible checkbox + Privacy text + Place Order CTA
    out.push_str(
        "</div></section>\
         <div class=\"wpc-co-footer-actions\">\
           <label class=\"wpc-checkbox-label wpc-note-toggle\">\
             <input type=\"checkbox\" id=\"wpc-order-note-toggle\">\
             <span>Add a note to your order</span>\
           </label>\
           <div id=\"wpc-order-note-box\" style=\"display:none;margin-top:10px\">\
             <label class=\"wpc-field\" style=\"margin-bottom:0\">\
               <span class=\"screen-reader-text\">Order notes</span>\
               <textarea name=\"order_comments\" rows=\"3\" placeholder=\"Notes about your order, e.g. special notes for delivery.\"></textarea>\
             </label>\
           </div>\
           <div class=\"woocommerce-privacy-policy-text\">\
             <p>By proceeding with your purchase you agree to our Terms and Conditions and Privacy Policy.</p>\
           </div>\
           <div class=\"wpc-co-submit-row\">\
             <a class=\"wpc-co-back-link\" href=\"/cart/\">&larr; Return to Cart</a>\
             <button type=\"submit\" id=\"place_order\" class=\"wpc-btn wpc-btn-lg wpc-co-place-btn\">Place Order</button>\
           </div>\
         </div>\
         </form>",
    );

    // Right Column: Sticky Order Summary Card (sibling of checkout form so coupon form is never nested!)
    let _ = write!(
        out,
        "<aside class=\"wc-block-checkout__sidebar woocommerce-checkout-review-order wpc-card wpc-totals-card wpc-sticky-card\">\
           <h2 id=\"order_review_heading\" class=\"wc-block-cart__totals-title\">Order summary</h2>\
           <details open class=\"wpc-co-items-details\">\
             <summary class=\"wpc-co-items-summary\">\
               <span>Order items ({})</span>\
               <svg class=\"wpc-chevron\" width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"m6 9 6 6 6-6\"/></svg>\
             </summary>\
             <ul class=\"wpc-co-item-list\">",
        totals.item_count
    );
    for l in &totals.lines {
        let thumb_html =
            render_product_image_or_art(&l.image_url, &l.slug, &l.name, "wpc-co-thumb-media");
        let var_suffix = if l.variation_label.is_empty() {
            String::new()
        } else {
            format!(
                "<div class=\"wpc-cart-var\">{}</div>",
                esc(&l.variation_label)
            )
        };
        let _ = write!(
            out,
            "<li class=\"wpc-co-item\">\
               <div class=\"wpc-co-thumb-wrap\">\
                 <div class=\"wpc-co-thumb\">{thumb_html}</div>\
                 <span class=\"wpc-co-qty-badge\" aria-label=\"Quantity {}\">{}</span>\
               </div>\
               <div class=\"wpc-co-item-meta\">\
                 <div class=\"wpc-co-item-name\">{}</div>\
                 <div class=\"wpc-co-item-unit\">{}</div>\
                 {var_suffix}\
               </div>\
               <div class=\"wpc-co-item-total wpc-num\">{}</div>\
             </li>",
            l.quantity,
            l.quantity,
            esc(&l.name),
            esc(&settings.format_price(l.unit_price_cents)),
            esc(&settings.format_price(l.line_subtotal_cents)),
        );
    }
    out.push_str("</ul></details>");

    if settings.enable_coupons {
        let _ = write!(
            out,
            "<details class=\"wc-block-components-totals-coupon wpc-coupon-accordion\">\
               <summary class=\"wpc-coupon-summary\">\
                 <span>Add a coupon</span>\
                 <svg class=\"wpc-chevron\" width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"m6 9 6 6 6-6\"/></svg>\
               </summary>\
               <form method=\"post\" action=\"/checkout/\" class=\"wpc-coupon-panel\">\
                 <input type=\"hidden\" name=\"wpc_checkout_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"wpc_action\" value=\"apply_coupon\">\
                 <input type=\"text\" name=\"coupon_code\" class=\"wpc-coupon-field\" placeholder=\"Enter code\" aria-label=\"Coupon code\" required>\
                 <button type=\"submit\" class=\"wpc-btn wpc-btn-secondary wpc-btn-compact\">Apply</button>\
               </form>\
             </details>",
            esc(&nonce),
        );
    }

    let _ = write!(
        out,
        "<div class=\"wpc-row\"><span>Subtotal</span><strong class=\"wpc-num\">{}</strong></div>",
        esc(&settings.format_price(totals.subtotal_cents))
    );
    for c in &totals.coupons {
        let _ = write!(
            out,
            "<div class=\"wpc-row wpc-discount-row\">\
               <span class=\"wpc-coupon-line\">Discount <span class=\"wpc-coupon-pill\">{}</span>\
                 <form method=\"post\" action=\"/checkout/\" style=\"display:inline\">\
                   <input type=\"hidden\" name=\"wpc_checkout_nonce\" value=\"{}\">\
                   <input type=\"hidden\" name=\"wpc_action\" value=\"remove_coupon\">\
                   <input type=\"hidden\" name=\"coupon_code\" value=\"{}\">\
                   <button type=\"submit\" class=\"wpc-chip-rm\" aria-label=\"Remove coupon {}\">&times;</button>\
                 </form>\
               </span>\
               <span class=\"wpc-discount-amt wpc-num\">&minus;{}</span>\
             </div>",
            esc(&c.code),
            esc(&nonce),
            esc(&c.code),
            esc(&c.code),
            esc(&settings.format_price(c.discount_cents))
        );
    }
    if totals.needs_shipping {
        let ship_str = if totals.shipping_total_cents == 0 {
            "Free".to_string()
        } else {
            settings.format_price(totals.shipping_total_cents)
        };
        let _ = write!(
            out,
            "<div class=\"wpc-row\"><span>Shipping</span><span id=\"wpc-co-shipping-amt\" class=\"wpc-num\">{}</span></div>",
            esc(&ship_str)
        );
    }
    if totals.tax_total_cents > 0 {
        let _ = write!(
            out,
            "<div class=\"wpc-row\"><span>Estimated tax{}</span><span class=\"wpc-num\">{}</span></div>",
            if totals.prices_include_tax {
                " (incl.)"
            } else {
                ""
            },
            esc(&settings.format_price(totals.tax_total_cents))
        );
    }
    let _ = write!(
        out,
        "<div class=\"wpc-row total\"><span>Total</span><strong id=\"wpc-co-total-amt\" class=\"wpc-num\">{}</strong></div>\
         </aside></div>",
        esc(&settings.format_price(totals.total_cents))
    );

    let store_api_nonce = cx.host_create_nonce("wc_store_api");
    if stripe_embedded {
        let _ = write!(
            out,
            "<script src=\"https://js.stripe.com/v3/\"></script>\
             <script>(function(){{\
               if(!window.Stripe)return;\
               var stripe=window.Stripe('{}'),elements=null,form=document.getElementById('wpc-checkout-form');\
               fetch('/wp-json/wc/store/v1/checkout/stripe-intent',{{method:'POST',headers:{{'Content-Type':'application/json','Nonce':'{}'}},body:'{{}}'}})\
                 .then(function(r){{return r.ok?r.json():null;}})\
                 .then(function(d){{\
                   if(!d||!d.client_secret)return;\
                   elements=stripe.elements({{clientSecret:d.client_secret}});\
                   elements.create('payment').mount('#wpc-stripe-payment-element');\
                   var piInput=document.getElementById('wpc-stripe-pi');\
                   if(piInput)piInput.value=d.payment_intent_id||'';\
                 }}).catch(function(){{}});\
               if(form){{form.addEventListener('submit',function(ev){{\
                 var sel=form.querySelector('input[name=\"payment_method\"]:checked');\
                 if(!sel||sel.value!=='stripe'||!elements)return;\
                 ev.preventDefault();\
                 stripe.confirmPayment({{elements:elements,redirect:'if_required'}}).then(function(res){{\
                   if(res.error){{var e=document.getElementById('wpc-stripe-err');if(e)e.textContent=res.error.message;}}\
                   else{{if(res.paymentIntent){{var pi=document.getElementById('wpc-stripe-pi');if(pi)pi.value=res.paymentIntent.id;}}form.submit();}}\
                 }});\
               }});}}\
             }})();</script>",
            esc(&settings.stripe_publishable_key),
            esc(&store_api_nonce),
        );
    }

    let _ = write!(
        out,
        "<script>(function(){{\
           var storeNonce='{}';\
           var sd=document.getElementById('wpc-ship-diff'),sf=document.getElementById('wpc-shipping-fields');\
           if(sd&&sf){{sd.addEventListener('change',function(){{sf.style.display=sd.checked?'block':'none';}});}}\
           var ca=document.getElementById('wpc-create-acct'),ap=document.getElementById('wpc-acct-pw');\
           if(ca&&ap){{ca.addEventListener('change',function(){{ap.style.display=ca.checked?'block':'none';}});}}\
           var nt=document.getElementById('wpc-order-note-toggle'),nb=document.getElementById('wpc-order-note-box');\
           if(nt&&nb){{nt.addEventListener('change',function(){{nb.style.display=nt.checked?'block':'none';}});}}\
           function syncPaymentBoxes(){{\
             document.querySelectorAll('.wc_payment_method').forEach(function(li){{\
               var r=li.querySelector('input[name=\"payment_method\"]');\
               var box=li.querySelector('.payment_box');\
               var active=!!(r&&r.checked);\
               li.classList.toggle('is-selected',active);\
               if(box)box.style.display=active?'block':'none';\
             }});\
           }}\
           document.querySelectorAll('input[name=\"payment_method\"]').forEach(function(r){{\
             r.addEventListener('change',syncPaymentBoxes);\
           }});\
           syncPaymentBoxes();\
           document.querySelectorAll('input[name=\"shipping_method\"]').forEach(function(r){{\
             r.addEventListener('change',function(){{\
               document.querySelectorAll('.wpc-ship-list .wpc-radio').forEach(function(lbl){{\
                 var inp=lbl.querySelector('input[name=\"shipping_method\"]');\
                 lbl.classList.toggle('is-selected',!!(inp&&inp.checked));\
               }});\
               var shipEl=document.getElementById('wpc-co-shipping-amt');\
               var pl=r.getAttribute('data-price-label');\
               if(shipEl&&pl)shipEl.textContent=pl;\
               fetch('/wp-json/wc/store/v1/cart/select-shipping-rate',{{method:'POST',headers:{{'Content-Type':'application/json','Nonce':storeNonce}},body:JSON.stringify({{rate_id:r.value}})}})\
                 .then(function(res){{return res.ok?res.json():null;}})\
                 .then(function(data){{\
                   if(data&&data.totals&&data.totals.total_price_formatted){{\
                     var el=document.getElementById('wpc-co-total-amt');\
                     if(el)el.textContent=data.totals.total_price_formatted;\
                   }}\
                 }}).catch(function(){{}});\
             }});\
           }});\
         }})();</script>",
        esc(&store_api_nonce),
    );
    out
}

fn serve_order_received_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    order_id: i64,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let key = req.get_str("key").unwrap_or_default();
    let uid = cx.host_current_user_id();
    let can_manage = crate::roles::can_manage_commerce(cx);
    let order = get_order(cx, order_id).ok().flatten().filter(|o| {
        (!key.is_empty() && crate::crypto::constant_time_eq(o.order_key.as_bytes(), key.as_bytes()))
            || (uid != 0 && o.customer_id == uid)
            || can_manage
    });
    let Some(order) = order else {
        return render_page_shell(
            cx,
            &settings,
            "Order Not Found",
            "<div class=\"wpc-empty\"><h2>Order Not Found</h2><p class=\"wpc-muted\">Invalid order link or permissions.</p><p style=\"margin-top:16px\"><a class=\"wpc-btn wpc-btn-secondary\" href=\"/shop/\">Return to shop</a></p></div>",
            req,
        );
    };
    let html = render_order_receipt_html(cx, &order, &settings, true);
    render_page_shell(
        cx,
        &settings,
        &format!("Order {} Received", order.order_number),
        &html,
        req,
    )
}

fn serve_order_pay_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    order_id: i64,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let key = req.param_str("key").unwrap_or_default();
    let order = get_order(cx, order_id).ok().flatten().filter(|o| {
        !key.is_empty() && crate::crypto::constant_time_eq(o.order_key.as_bytes(), key.as_bytes())
    });

    let Some(order) = order else {
        return render_page_shell(
            cx,
            &settings,
            "Pay for Order",
            "<div class=\"wpc-empty\">\
               <h2>Invalid Order</h2>\
               <p class=\"wpc-muted\">Sorry, this order is invalid and cannot be paid for.</p>\
               <p style=\"margin-top:16px\"><a class=\"wpc-btn wpc-btn-secondary\" href=\"/shop/\">Return to shop</a></p>\
             </div>",
            req,
        );
    };

    let needs_payment = matches!(
        order.status.trim().to_ascii_lowercase().as_str(),
        "pending" | "failed" | "on-hold"
    );
    let mut err_msg: Option<String> = None;
    let gateways = enabled_gateways_with_custom(cx, &settings);

    if req.is_post() && needs_payment {
        let provided_nonce = req
            .post_str("woocommerce-pay-nonce")
            .or_else(|| req.post_str("_wpnonce"))
            .unwrap_or_default();
        if !cx.host_verify_nonce(&provided_nonce, ORDER_PAY_NONCE_ACTION) {
            err_msg = Some("Security check failed. Please refresh the page and try again.".into());
        } else {
            let chosen_id = req
                .post_str("payment_method")
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| gateways.first().map(|g| g.id.clone()))
                .unwrap_or_default();
            let chosen_gw = gateways
                .iter()
                .find(|g| g.id.eq_ignore_ascii_case(&chosen_id));
            if let Some(gw) = chosen_gw {
                let cod_blocked_for_digital = gw.id.eq_ignore_ascii_case("cod")
                    && order.total_cents > 0
                    && !order.items.is_empty()
                    && order.items.iter().all(|it| {
                        get_product(cx, it.product_id)
                            .ok()
                            .flatten()
                            .is_some_and(|p| p.virtual_product || p.downloadable)
                    });
                if cod_blocked_for_digital {
                    err_msg = Some(
                        "Cash on delivery is not available for virtual or downloadable orders."
                            .into(),
                    );
                } else {
                    let mut pay_order = order.clone();
                    pay_order.payment_method = gw.id.clone();
                    pay_order.payment_method_title = gw.title.clone();
                    match process_payment(cx, &pay_order, &settings) {
                        Ok(outcome) => {
                            let prev_status = order.status.clone();
                            let now = now_utc_str(cx);
                            let date_paid = if outcome.paid && order.date_paid.is_empty() {
                                now.clone()
                            } else {
                                order.date_paid.clone()
                            };
                            let p = cx.host_table_prefix();
                            let _ = cx.host_db_execute(&format!(
                                "UPDATE {p}wc_orders SET status = {st}, payment_method = {pm}, payment_method_title = {pmt}, transaction_id = {tx}, date_paid = {dp}, updated_at = {upd} WHERE id = {oid}",
                                st = sql_str(cx, &outcome.next_status),
                                pm = sql_str(cx, &pay_order.payment_method),
                                pmt = sql_str(cx, &pay_order.payment_method_title),
                                tx = sql_str(cx, &outcome.transaction_id),
                                dp = sql_str(cx, &date_paid),
                                upd = sql_str(cx, &now),
                                oid = order.id,
                            ));
                            let _ = add_order_note(cx, order.id, "System", &outcome.note, false);
                            if let Ok(Some(updated)) = get_order(cx, order.id) {
                                if matches!(updated.status.as_str(), "processing" | "completed") {
                                    let _ =
                                        crate::downloads::grant_downloads_for_order(cx, &updated);
                                    crate::hooks::fire_payment_complete(
                                        cx,
                                        updated.id,
                                        &updated.transaction_id,
                                    );
                                }
                                if prev_status != updated.status {
                                    crate::hooks::fire_order_status_changed(
                                        cx,
                                        updated.id,
                                        &prev_status,
                                        &updated.status,
                                    );
                                    let _ = crate::emails::send_order_status_email(
                                        cx, &updated, &settings,
                                    );
                                }
                            }
                            let target = outcome.redirect_url.unwrap_or_else(|| {
                                format!(
                                    "/checkout/order-received/{}/?key={}",
                                    order.id, order.order_key
                                )
                            });
                            return PluginFrontendResponse::redirect(target);
                        }
                        Err(e) => err_msg = Some(e),
                    }
                }
            } else {
                err_msg = Some("Please select a valid payment method.".into());
            }
        }
    }

    let mut body = String::new();
    let crumbs: Vec<(&str, Option<&str>)> = vec![
        ("Home", Some("/")),
        ("Checkout", Some("/checkout/")),
        ("Pay for order", None),
    ];
    body.push_str(&crate::seo::render_breadcrumbs_html(&crumbs));
    let _ = write!(
        body,
        "<h1 class=\"wpc-page-title\">Pay for order #{}</h1>",
        esc(&order.order_number)
    );

    if !needs_payment {
        let _ = write!(
            body,
            "<div class=\"woocommerce-info wpc-alert info\" role=\"status\">\
               This order&rsquo;s status is &ldquo;{}&rdquo; &mdash; it cannot be paid for. Please contact us if you need assistance.\
             </div>\
             <p><a class=\"wpc-btn\" href=\"/checkout/order-received/{}/?key={}\">View order receipt</a></p>",
            esc(&format_status_label(&order.status)),
            order.id,
            url_encode_simple(&order.order_key),
        );
        return render_page_shell(
            cx,
            &settings,
            &format!("Pay for Order {}", order.order_number),
            &body,
            req,
        );
    }

    if let Some(ref err) = err_msg {
        let _ = write!(
            body,
            "<div class=\"woocommerce-error wpc-alert err\" role=\"alert\">{}</div>",
            esc(err)
        );
    }

    let nonce = cx.host_create_nonce(ORDER_PAY_NONCE_ACTION);
    let _ = write!(
        body,
        "<form id=\"order_review\" method=\"post\" action=\"/checkout/order-pay/{}/?key={}\" class=\"wpc-order-pay-form\">\
           <div class=\"wpc-card\" style=\"margin-bottom:24px\">\
             <h2>Order summary</h2>\
             <div class=\"wpc-table-wrap\">\
               <table class=\"shop_table wpc-table\">\
                 <thead><tr>\
                   <th class=\"product-name\">Product</th>\
                   <th class=\"product-quantity\">Qty</th>\
                   <th class=\"product-total\" style=\"text-align:right\">Totals</th>\
                 </tr></thead><tbody>",
        order.id,
        url_encode_simple(&order.order_key),
    );
    for item in &order.items {
        let _ = write!(
            body,
            "<tr class=\"order_item\">\
               <td class=\"product-name\">{}</td>\
               <td class=\"product-quantity\"><strong class=\"product-quantity\">&times;&nbsp;{}</strong></td>\
               <td class=\"product-subtotal\" style=\"text-align:right\">{}</td>\
             </tr>",
            esc(&item.name),
            item.quantity,
            esc(&settings.format_price(item.total_cents)),
        );
    }
    let ship_label = if order.shipping_method_title.is_empty() {
        "Shipping".to_string()
    } else {
        format!("Shipping ({})", order.shipping_method_title)
    };
    let _ = write!(
        body,
        "</tbody><tfoot>\
           <tr><th scope=\"row\" colspan=\"2\">Subtotal:</th><td class=\"product-total\" style=\"text-align:right\">{}</td></tr>",
        esc(&settings.format_price(order.subtotal_cents))
    );
    if order.discount_total_cents > 0 {
        let _ = write!(
            body,
            "<tr><th scope=\"row\" colspan=\"2\">Discount:</th><td class=\"product-total wpc-discount-amt\" style=\"text-align:right\">&minus;{}</td></tr>",
            esc(&settings.format_price(order.discount_total_cents))
        );
    }
    let _ = write!(
        body,
        "<tr><th scope=\"row\" colspan=\"2\">{}:</th><td class=\"product-total\" style=\"text-align:right\">{}</td></tr>",
        esc(&ship_label),
        esc(&settings.format_price(order.shipping_total_cents))
    );
    if order.tax_total_cents > 0 {
        let _ = write!(
            body,
            "<tr><th scope=\"row\" colspan=\"2\">Tax:</th><td class=\"product-total\" style=\"text-align:right\">{}</td></tr>",
            esc(&settings.format_price(order.tax_total_cents))
        );
    }
    let _ = write!(
        body,
        "<tr class=\"wpc-order-total-row\"><th scope=\"row\" colspan=\"2\">Total:</th><td class=\"product-total\" style=\"text-align:right\"><strong>{}</strong></td></tr>\
         </tfoot></table></div></div>",
        esc(&settings.format_price(order.total_cents)),
    );

    body.push_str("<div id=\"payment\" class=\"wpc-card\"><h2>Payment method</h2>");
    if gateways.is_empty() {
        body.push_str(
            "<div class=\"woocommerce-info wpc-alert info\">\
               Sorry, it seems that there are no available payment methods for your location. Please contact us if you require assistance.\
             </div>",
        );
    } else {
        body.push_str(
            "<ul class=\"wc_payment_methods payment_methods methods\" aria-label=\"Payment methods\">",
        );
        let preferred = if !order.payment_method.is_empty()
            && gateways
                .iter()
                .any(|g| g.id.eq_ignore_ascii_case(&order.payment_method))
        {
            order.payment_method.as_str()
        } else {
            gateways[0].id.as_str()
        };
        for gw in &gateways {
            let is_sel = gw.id.eq_ignore_ascii_case(preferred);
            let chk = if is_sel { " checked" } else { "" };
            let sel_cls = if is_sel { " is-selected" } else { "" };
            let box_style = if is_sel {
                ""
            } else {
                " style=\"display:none\""
            };
            let _ = write!(
                body,
                "<li class=\"wc_payment_method payment_method_{}{sel_cls}\">\
                   <label class=\"wpc-pm-label\">\
                     <input type=\"radio\" name=\"payment_method\" value=\"{}\"{chk}>\
                     <span class=\"wpc-pm-title\">{}</span>\
                   </label>\
                   <div class=\"payment_box payment_method_{}\"{box_style}>",
                esc(&gw.id),
                esc(&gw.id),
                esc(&gw.title),
                esc(&gw.id),
            );
            if !gw.description.is_empty() {
                let _ = write!(body, "<p>{}</p>", esc(&gw.description));
            }
            if !gw.instructions.is_empty() && gw.instructions != gw.description {
                let _ = write!(
                    body,
                    "<p class=\"wpc-pm-inst\">{}</p>",
                    esc(&gw.instructions)
                );
            }
            body.push_str("</div></li>");
        }
        body.push_str("</ul>");
        let _ = write!(
            body,
            "<div class=\"form-row\" style=\"margin-top:20px\">\
               <input type=\"hidden\" name=\"woocommerce_pay\" value=\"1\">\
               <input type=\"hidden\" name=\"key\" value=\"{}\">\
               <input type=\"hidden\" name=\"woocommerce-pay-nonce\" value=\"{}\">\
               <button type=\"submit\" class=\"button alt wpc-btn wpc-btn-lg\" id=\"place_order\" value=\"Pay for order\">Pay for order</button>\
             </div>",
            esc(&order.order_key),
            esc(&nonce),
        );
    }
    body.push_str(
        "</div></form>\
         <script>(function(){\
           function sync(){\
             document.querySelectorAll('.wc_payment_method').forEach(function(li){\
               var r=li.querySelector('input[name=\"payment_method\"]');\
               var box=li.querySelector('.payment_box');\
               var active=!!(r&&r.checked);\
               li.classList.toggle('is-selected',active);\
               if(box)box.style.display=active?'block':'none';\
             });\
           }\
           document.querySelectorAll('input[name=\"payment_method\"]').forEach(function(r){\
             r.addEventListener('change',sync);\
           });\
           sync();\
         })();</script>",
    );

    render_page_shell(
        cx,
        &settings,
        &format!("Pay for Order {}", order.order_number),
        &body,
        req,
    )
}

fn find_order_for_tracking<C: PluginHost>(cx: &mut C, raw_input: &str) -> Option<Order> {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = trimmed.trim_start_matches('#').trim();
    let lower_raw = trimmed.to_ascii_lowercase();
    let lower_stripped = stripped.to_ascii_lowercase();
    let p = cx.host_table_prefix();
    if let Ok(rows) = cx.host_db_query(&format!(
        "SELECT id FROM {p}wc_orders WHERE LOWER(order_number) = {} OR LOWER(order_number) = {} ORDER BY id DESC LIMIT 1",
        sql_str(cx, &lower_raw),
        sql_str(cx, &lower_stripped),
    )) && let Some(id) = rows.first().and_then(|r| row_i64(r, "id"))
        && let Ok(Some(order)) = get_order(cx, id)
    {
        return Some(order);
    }
    if let Ok(id) = stripped.parse::<i64>()
        && id > 0
        && let Ok(Some(order)) = get_order(cx, id)
    {
        return Some(order);
    }
    None
}

fn render_order_tracking_inner<C: PluginHost>(
    cx: &mut C,
    req: Option<&PluginFrontendRequest>,
    settings: &CommerceSettings,
) -> String {
    let mut err_msg: Option<String> = None;
    let mut order_input = String::new();
    let mut email_input = String::new();

    if let Some(r) = req
        && r.is_post()
    {
        let provided_nonce = r
            .post_str("woocommerce-order-tracking-nonce")
            .or_else(|| r.post_str("_wpnonce"))
            .unwrap_or_default();
        if !cx.host_verify_nonce(&provided_nonce, ORDER_TRACKING_NONCE_ACTION) {
            err_msg = Some("Security check failed. Please refresh the page and try again.".into());
        } else {
            order_input = r
                .post_str("orderid")
                .or_else(|| r.post_str("order_id"))
                .or_else(|| r.post_str("order_number"))
                .unwrap_or_default()
                .trim()
                .to_owned();
            email_input = r
                .post_str("order_email")
                .or_else(|| r.post_str("billing_email"))
                .unwrap_or_default()
                .trim()
                .to_owned();
            if order_input.is_empty() {
                err_msg = Some("Please enter a valid order ID.".into());
            } else if email_input.is_empty() {
                err_msg = Some("Please enter a valid billing email.".into());
            } else {
                let matched = find_order_for_tracking(cx, &order_input).filter(|o| {
                    o.billing.email.trim().eq_ignore_ascii_case(&email_input)
                        || o.customer_email.trim().eq_ignore_ascii_case(&email_input)
                });
                if let Some(order) = matched {
                    return render_order_tracking_result(cx, &order, settings);
                }
                err_msg = Some(
                    "Sorry, the order could not be found. Please contact us if you are having difficulty finding your order details.".into(),
                );
            }
        }
    }

    let nonce = cx.host_create_nonce(ORDER_TRACKING_NONCE_ACTION);
    let mut out = String::new();
    if let Some(err) = err_msg {
        let _ = write!(
            out,
            "<div class=\"woocommerce-error wpc-alert err\" role=\"alert\">{}</div>",
            esc(&err)
        );
    }
    let _ = write!(
        out,
        "<div class=\"wpc-card wpc-tracking-card\">\
           <form action=\"/order-tracking/\" method=\"post\" class=\"woocommerce-form woocommerce-form-track-order track_order\">\
             <p class=\"wpc-muted\" style=\"margin:0 0 18px\">To track your order please enter your Order ID in the box below and press the &ldquo;Track&rdquo; button. This was given to you on your receipt and in the confirmation email you should have received.</p>\
             <div class=\"wpc-grid-2\">\
               <label class=\"wpc-field form-row form-row-first\" for=\"orderid\">\
                 <span>Order ID</span>\
                 <input class=\"input-text\" type=\"text\" name=\"orderid\" id=\"orderid\" value=\"{}\" placeholder=\"Found in your order confirmation email.\" required>\
               </label>\
               <label class=\"wpc-field form-row form-row-last\" for=\"order_email\">\
                 <span>Billing email</span>\
                 <input class=\"input-text\" type=\"email\" name=\"order_email\" id=\"order_email\" value=\"{}\" placeholder=\"Email you used during checkout.\" required>\
               </label>\
             </div>\
             <div class=\"clear\"></div>\
             <p class=\"form-row\" style=\"margin:16px 0 0\">\
               <input type=\"hidden\" name=\"woocommerce-order-tracking-nonce\" value=\"{}\">\
               <button type=\"submit\" class=\"button wpc-btn wpc-btn-lg\" name=\"track\" value=\"Track\">Track</button>\
             </p>\
           </form>\
         </div>",
        esc(&order_input),
        esc(&email_input),
        esc(&nonce),
    );
    out
}

fn render_order_tracking_result<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
) -> String {
    let mut out = String::from("<div class=\"woocommerce-order wpc-order-tracking-result\">");
    let _ = write!(
        out,
        "<p class=\"order-info wpc-order-tracking-info\">Order <mark class=\"order-number\">{}</mark> was placed on <mark class=\"order-date\">{}</mark> and is currently <mark class=\"order-status\">{}</mark>.</p>\
         <ul class=\"woocommerce-order-overview order_details\">\
           <li class=\"woocommerce-order-overview__order order\"><span>Order number:</span><strong>{}</strong></li>\
           <li class=\"woocommerce-order-overview__date date\"><span>Date:</span><strong>{}</strong></li>\
           <li class=\"woocommerce-order-overview__total total\"><span>Total:</span><strong>{}</strong></li>\
           <li class=\"woocommerce-order-overview__payment-method method\"><span>Payment method:</span><strong>{}</strong></li>\
         </ul>",
        esc(&order.order_number),
        esc(&order.created_at),
        esc(&format_status_label(&order.status)),
        esc(&order.order_number),
        esc(&order.created_at),
        esc(&settings.format_price(order.total_cents)),
        esc(&order.payment_method_title),
    );

    // Customer-visible order updates (matching templates/order/tracking.php)
    let notes: Vec<_> = list_order_notes(cx, order.id)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| n.is_customer_note)
        .collect();
    if !notes.is_empty() {
        out.push_str(
            "<section class=\"wpc-card\" style=\"margin-bottom:24px\">\
               <h2>Order updates</h2>\
               <ol class=\"commentlist notes wpc-tracking-notes\">",
        );
        for note in &notes {
            let _ = write!(
                out,
                "<li class=\"comment note\">\
                   <div class=\"comment_container\">\
                     <div class=\"comment-text\">\
                       <p class=\"meta wpc-muted\">{} &middot; {}</p>\
                       <div class=\"description\"><p>{}</p></div>\
                     </div>\
                   </div>\
                 </li>",
                esc(&note.author),
                esc(&note.created_at),
                esc(&note.note),
            );
        }
        out.push_str("</ol></section>");
    }

    // Order items table
    let _ = write!(
        out,
        "<section class=\"woocommerce-order-details wpc-card\">\
           <div class=\"wpc-receipt-head\">\
             <h2 style=\"margin:0\">Order details</h2>\
             <span class=\"wpc-status st-{}\">{}</span>\
           </div>\
           <div class=\"wpc-table-wrap\" style=\"margin-top:16px\">\
             <table class=\"woocommerce-table woocommerce-table--order-details shop_table order_details wpc-table\">\
               <thead><tr><th>Product</th><th style=\"text-align:right\">Total</th></tr></thead>\
               <tbody>",
        esc(&order.status),
        esc(&format_status_label(&order.status)),
    );
    for item in &order.items {
        let _ = write!(
            out,
            "<tr><td>{} <strong class=\"product-quantity\">&times;&nbsp;{}</strong></td>\
             <td style=\"text-align:right\">{}</td></tr>",
            esc(&item.name),
            item.quantity,
            esc(&settings.format_price(item.total_cents))
        );
    }
    let ship_label = if order.shipping_method_title.is_empty() {
        "Shipping".to_string()
    } else {
        format!("Shipping ({})", order.shipping_method_title)
    };
    let _ = write!(
        out,
        "</tbody><tfoot>\
           <tr><th>Subtotal:</th><td style=\"text-align:right\">{}</td></tr>\
           {}\
           <tr><th>{}:</th><td style=\"text-align:right\">{}</td></tr>\
           <tr><th>Tax:</th><td style=\"text-align:right\">{}</td></tr>\
           <tr class=\"wpc-order-total-row\"><th>Total:</th><td style=\"text-align:right\"><strong>{}</strong></td></tr>\
         </tfoot></table></div></section>",
        esc(&settings.format_price(order.subtotal_cents)),
        if order.discount_total_cents > 0 {
            format!(
                "<tr><th>Discount:</th><td style=\"text-align:right\" class=\"wpc-discount-amt\">&minus;{}</td></tr>",
                esc(&settings.format_price(order.discount_total_cents))
            )
        } else {
            String::new()
        },
        esc(&ship_label),
        esc(&settings.format_price(order.shipping_total_cents)),
        esc(&settings.format_price(order.tax_total_cents)),
        esc(&settings.format_price(order.total_cents)),
    );

    let shipping_addr = if order.shipping.is_empty() {
        &order.billing
    } else {
        &order.shipping
    };
    let _ = write!(
        out,
        "<section class=\"woocommerce-customer-details wpc-grid-2\" style=\"margin-top:24px\">\
           <div class=\"wpc-card\"><h2>Billing address</h2>{}</div>\
           <div class=\"wpc-card\"><h2>Shipping address</h2>{}</div>\
         </section>\
         <div class=\"wpc-receipt-actions\">\
           <a class=\"wpc-btn wpc-btn-secondary\" href=\"/order-tracking/\">Track another order</a>\
           <a class=\"wpc-btn\" href=\"/shop/\">Continue shopping</a>\
         </div>\
         </div>",
        render_address_block(&order.billing),
        render_address_block(shipping_addr),
    );
    out
}

fn serve_order_tracking_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let mut body = String::new();
    let crumbs: Vec<(&str, Option<&str>)> = vec![
        ("Home", Some("/")),
        ("Shop", Some("/shop/")),
        ("Order tracking", None),
    ];
    body.push_str(&crate::seo::render_breadcrumbs_html(&crumbs));
    body.push_str("<h1 class=\"wpc-page-title\">Order tracking</h1>");
    body.push_str(&render_order_tracking_inner(cx, Some(req), &settings));
    render_page_shell(cx, &settings, "Order Tracking", &body, req)
}

fn serve_lost_password_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    let settings = load_settings_arc(cx);
    let content = crate::my_account::render_lost_password_page(cx, Some(req), &settings);
    render_page_shell(cx, &settings, "Lost Password", &content, req)
}

fn serve_my_account_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    view_order_id: Option<i64>,
) -> PluginFrontendResponse {
    if let Err(e) = ensure_schema(cx) {
        return PluginFrontendResponse::html(500, format!("<p>Store error: {}</p>", esc(&e)));
    }
    if let Some(oid) = view_order_id
        && let Some(redirect_resp) =
            crate::my_account::try_handle_order_again_redirect(cx, req, oid)
    {
        return redirect_resp;
    }
    let settings = load_settings_arc(cx);
    let content =
        crate::my_account::render_my_account_portal(cx, Some(req), view_order_id, &settings);
    render_page_shell(cx, &settings, "My Account", &content, req)
}

fn render_account_fragment<C: PluginHost>(cx: &mut C, view_order_id: Option<i64>) -> String {
    let settings = load_settings_arc(cx);
    crate::my_account::render_my_account_portal(cx, None, view_order_id, &settings)
}

fn render_order_receipt_html<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    thank_you: bool,
) -> String {
    let mut out = String::from("<div class=\"woocommerce-order\">");
    out.push_str("<h1 class=\"wpc-page-title\">Order received</h1>");
    if thank_you {
        out.push_str(
            "<div class=\"woocommerce-notice woocommerce-notice--success woocommerce-thankyou-order-received woocommerce-message wpc-alert ok\">\
               Thank you. Your order has been received.\
             </div>",
        );
    }

    // 4-Column Dashed WooCommerce Order Overview Strip
    let _ = write!(
        out,
        "<ul class=\"woocommerce-order-overview woocommerce-thankyou-order-details order_details\">\
           <li class=\"woocommerce-order-overview__order order\"><span>Order number:</span><strong>{}</strong></li>\
           <li class=\"woocommerce-order-overview__date date\"><span>Date:</span><strong>{}</strong></li>\
           <li class=\"woocommerce-order-overview__total total\"><span>Total:</span><strong>{}</strong></li>\
           <li class=\"woocommerce-order-overview__payment-method method\"><span>Payment method:</span><strong>{}</strong></li>\
         </ul>",
        esc(&order.order_number),
        esc(&order.created_at),
        esc(&settings.format_price(order.total_cents)),
        esc(&order.payment_method_title),
    );

    if let Some(gw) = find_gateway(settings, &order.payment_method)
        && !gw.instructions.is_empty()
        && matches!(order.status.as_str(), "on-hold" | "pending")
    {
        let _ = write!(
            out,
            "<div class=\"woocommerce-info wpc-alert info\"><strong>Payment instructions:</strong> {}</div>",
            esc(&gw.instructions)
        );
    }

    let thankyou_extra = match wprs_sdk::hooks::apply_filters_dynamic(
        cx,
        "woocommerce_thankyou_html",
        wprs_php::Value::String(Vec::new()),
        &[wprs_php::Value::Int(order.id)],
    ) {
        wprs_php::Value::String(b) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    };
    if !thankyou_extra.is_empty() {
        out.push_str(&thankyou_extra);
    }

    // Digital Downloads Table (if any)
    let downloads = crate::downloads::list_downloads_for_order(cx, order.id).unwrap_or_default();
    if !downloads.is_empty() {
        let site_url = cx.host_site_url();
        let now = cx.host_unix_time();
        out.push_str(
            "<section class=\"woocommerce-order-downloads wpc-card\" style=\"margin-bottom:24px\">\
               <h2>Downloads</h2>\
               <div class=\"wpc-table-wrap\">\
                 <table class=\"woocommerce-table woocommerce-table--order-downloads shop_table wpc-table\">\
                   <thead><tr>\
                     <th>Product</th><th>Downloads remaining</th><th>Expires</th><th style=\"text-align:right\">Download</th>\
                   </tr></thead><tbody>",
        );
        for dl in &downloads {
            let rem = if dl.downloads_remaining < 0 {
                "&infin;".to_string()
            } else {
                dl.downloads_remaining.to_string()
            };
            let exp = if dl.expires_at <= 0 {
                "Never".to_string()
            } else {
                esc(&format_unix(dl.expires_at))
            };
            let btn = if dl.is_expired(now) {
                "<span class=\"wpc-muted\">Expired</span>".to_string()
            } else if !dl.has_downloads_left() {
                "<span class=\"wpc-muted\">Limit reached</span>".to_string()
            } else {
                format!(
                    "<a class=\"woocommerce-MyAccount-downloads-file wpc-btn wpc-btn-compact\" href=\"{}\">Download</a>",
                    esc(&dl.download_url(&site_url))
                )
            };
            let _ = write!(
                out,
                "<tr><td><strong>{}</strong></td><td>{rem}</td><td>{exp}</td><td style=\"text-align:right\">{btn}</td></tr>",
                esc(&dl.file_name),
            );
        }
        out.push_str("</tbody></table></div></section>");
    }

    // Order Details Card
    out.push_str(
        "<section class=\"woocommerce-order-details wpc-card\">\
           <div class=\"wpc-receipt-head\">\
             <h2 style=\"margin:0\">Order details</h2>\
             <span class=\"wpc-status st-",
    );
    let _ = write!(
        out,
        "{}\">{}</span></div>\
         <div class=\"wpc-table-wrap\" style=\"margin-top:16px\">\
           <table class=\"woocommerce-table woocommerce-table--order-details shop_table order_details wpc-table\">\
             <thead><tr><th>Product</th><th style=\"text-align:right\">Total</th></tr></thead>\
             <tbody>",
        esc(&order.status),
        esc(&format_status_label(&order.status)),
    );
    for item in &order.items {
        let _ = write!(
            out,
            "<tr><td>{} <strong class=\"product-quantity\">&times;&nbsp;{}</strong></td>\
             <td style=\"text-align:right\">{}</td></tr>",
            esc(&item.name),
            item.quantity,
            esc(&settings.format_price(item.total_cents))
        );
    }
    let ship_label = if order.shipping_method_title.is_empty() {
        "Shipping".to_string()
    } else {
        format!("Shipping ({})", order.shipping_method_title)
    };
    let _ = write!(
        out,
        "</tbody><tfoot>\
           <tr><th>Subtotal:</th><td style=\"text-align:right\">{}</td></tr>\
           {}\
           <tr><th>{}:</th><td style=\"text-align:right\">{}</td></tr>\
           <tr><th>Tax:</th><td style=\"text-align:right\">{}</td></tr>\
           <tr><th>Payment method:</th><td style=\"text-align:right\">{}</td></tr>\
           <tr class=\"wpc-order-total-row\"><th>Total:</th><td style=\"text-align:right\"><strong>{}</strong></td></tr>\
         </tfoot></table></div></section>",
        esc(&settings.format_price(order.subtotal_cents)),
        if order.discount_total_cents > 0 {
            format!(
                "<tr><th>Discount:</th><td style=\"text-align:right\" class=\"wpc-discount-amt\">&minus;{}</td></tr>",
                esc(&settings.format_price(order.discount_total_cents))
            )
        } else {
            String::new()
        },
        esc(&ship_label),
        esc(&settings.format_price(order.shipping_total_cents)),
        esc(&settings.format_price(order.tax_total_cents)),
        esc(&order.payment_method_title),
        esc(&settings.format_price(order.total_cents)),
    );

    // 2-Column Billing & Shipping Address Cards
    let shipping_addr = if order.shipping.is_empty() {
        &order.billing
    } else {
        &order.shipping
    };
    let _ = write!(
        out,
        "<section class=\"woocommerce-customer-details wpc-grid-2\" style=\"margin-top:24px\">\
           <div class=\"wpc-card\">\
             <h2>Billing address</h2>\
             {}\
           </div>\
           <div class=\"wpc-card\">\
             <h2>Shipping address</h2>\
             {}\
           </div>\
         </section>\
         <div class=\"wpc-receipt-actions\">\
           <a class=\"wpc-btn\" href=\"/shop/\">Continue shopping</a>\
           <a class=\"wpc-btn wpc-btn-secondary\" href=\"/my-account/?tab=orders\">View my orders</a>\
         </div>\
         </div>",
        render_address_block(&order.billing),
        render_address_block(shipping_addr),
    );
    out
}

fn render_address_block(addr: &Address) -> String {
    if addr.is_empty() {
        return "<p class=\"wpc-muted\">Not provided.</p>".into();
    }
    let mut lines: Vec<String> = Vec::new();
    let full = addr.full_name();
    if !full.is_empty() {
        lines.push(format!("<strong>{}</strong>", esc(&full)));
    }
    if !addr.company.trim().is_empty() {
        lines.push(esc(addr.company.trim()));
    }
    if !addr.address_1.trim().is_empty() {
        lines.push(esc(addr.address_1.trim()));
    }
    if !addr.address_2.trim().is_empty() {
        lines.push(esc(addr.address_2.trim()));
    }
    let csz = [addr.city.trim(), addr.state.trim(), addr.postcode.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if !csz.is_empty() {
        lines.push(esc(&csz));
    }
    if !addr.country.trim().is_empty() {
        lines.push(esc(addr.country.trim()));
    }
    if !addr.phone.trim().is_empty() {
        lines.push(format!(
            "<span class=\"wpc-muted\">{}</span>",
            esc(addr.phone.trim())
        ));
    }
    if !addr.email.trim().is_empty() {
        lines.push(format!(
            "<span class=\"wpc-muted\">{}</span>",
            esc(addr.email.trim())
        ));
    }
    format!(
        "<address class=\"wpc-address\">{}</address>",
        lines.join("<br>")
    )
}

fn parse_grouped_quantities(post: &PhpArray) -> std::collections::HashMap<i64, i32> {
    let mut map = std::collections::HashMap::new();
    let parse_qty = |v: &Value| -> Option<i32> {
        match v {
            Value::Int(n) => Some(*n as i32),
            Value::String(b) => String::from_utf8_lossy(b).trim().parse::<i32>().ok(),
            _ => None,
        }
    };
    if let Some(Value::Array(arr)) = post.get(&Key::from_bytes(b"grouped_qty".to_vec())) {
        for (k, v) in arr.iter() {
            let cid = match k {
                Key::Int(n) => Some(*n),
                Key::String(b) => String::from_utf8_lossy(b).trim().parse::<i64>().ok(),
            };
            if let (Some(id), Some(qty)) = (cid, parse_qty(v))
                && id > 0
                && qty > 0
            {
                map.insert(id, qty);
            }
        }
    }
    for (k, v) in post.iter() {
        if let Key::String(b) = k {
            let ks = String::from_utf8_lossy(b);
            if let Some(inner) = ks
                .strip_prefix("grouped_qty[")
                .and_then(|s| s.strip_suffix(']'))
                && let (Ok(id), Some(qty)) = (inner.trim().parse::<i64>(), parse_qty(v))
                && id > 0
                && qty > 0
            {
                map.insert(id, qty);
            }
        }
    }
    map
}

fn grouped_price_range_str(children: &[Product], settings: &CommerceSettings) -> Option<String> {
    let mut min_p: Option<i64> = None;
    let mut max_p: Option<i64> = None;
    for child in children {
        let price = child.active_price_cents();
        min_p = Some(min_p.map_or(price, |m| m.min(price)));
        max_p = Some(max_p.map_or(price, |m| m.max(price)));
    }
    let (min_c, max_c) = (min_p?, max_p?);
    if min_c == max_c {
        Some(esc(&settings.format_price(min_c)))
    } else {
        Some(format!(
            "{} &ndash; {}",
            esc(&settings.format_price(min_c)),
            esc(&settings.format_price(max_c))
        ))
    }
}

fn render_product_grid<C: PluginHost>(
    cx: &mut C,
    products: &[Product],
    settings: &CommerceSettings,
) -> String {
    render_product_grid_with_columns(cx, products, settings, None)
}

fn render_product_grid_with_columns<C: PluginHost>(
    cx: &mut C,
    products: &[Product],
    settings: &CommerceSettings,
    columns: Option<usize>,
) -> String {
    let mut out = match columns.map(|c| c.clamp(1, 6)) {
        Some(cols) => format!(
            "<div class=\"products wc-block-product-template wpc-grid columns-{cols}\" style=\"--wpc-cols:{cols}\">"
        ),
        None => String::from("<div class=\"products wc-block-product-template wpc-grid\">"),
    };
    for p in products {
        let img = render_product_image_or_art(&p.image_url, &p.slug, &p.name, "wpc-prod-img");
        let rating_html = if p.review_count > 0 {
            format!(
                "<div class=\"wpc-card-rating\">{} <span class=\"wpc-muted\">({})</span></div>",
                render_stars_html(p.rating_avg_x100),
                p.review_count
            )
        } else {
            String::new()
        };
        let price_html = if p.product_type == ProductType::Grouped && p.regular_price_cents == 0 {
            let children = list_grouped_children(cx, p).unwrap_or_default();
            if let Some(range) = grouped_price_range_str(&children, settings) {
                format!("<strong>{range}</strong>")
            } else {
                format!("<strong>{}</strong>", esc(&settings.format_price(0)))
            }
        } else if let Some(sale) = p.sale_price_cents
            && sale < p.regular_price_cents
        {
            format!(
                "<del>{}</del> <strong>{}</strong>",
                esc(&settings.format_price(p.regular_price_cents)),
                esc(&settings.format_price(sale))
            )
        } else {
            format!(
                "<strong>{}</strong>",
                esc(&settings.format_price(p.regular_price_cents))
            )
        };
        let cta = if p.product_type == ProductType::Variable {
            format!(
                "<a class=\"wpc-btn wpc-btn-secondary wpc-btn-full\" href=\"/product/{}/\">Select options</a>",
                esc(&p.slug)
            )
        } else if p.product_type == ProductType::Grouped {
            format!(
                "<a class=\"wpc-btn wpc-btn-secondary wpc-btn-full\" href=\"/product/{}/\">View products</a>",
                esc(&p.slug)
            )
        } else if p.product_type == ProductType::External {
            let lbl = if p.button_text.trim().is_empty() {
                "Buy product"
            } else {
                p.button_text.trim()
            };
            if let Some(ext_href) = safe_http_url(&p.external_url) {
                format!(
                    "<a class=\"wpc-btn wpc-btn-secondary wpc-btn-full\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer sponsored\">{}</a>",
                    esc(ext_href),
                    esc(lbl)
                )
            } else {
                format!(
                    "<a class=\"wpc-btn wpc-btn-secondary wpc-btn-full\" href=\"/product/{}/\">{}</a>",
                    esc(&p.slug),
                    esc(lbl)
                )
            }
        } else if !p.is_in_stock() {
            "<span class=\"wpc-btn wpc-btn-disabled wpc-btn-full\">Out of stock</span>".into()
        } else {
            format!(
                "<a class=\"wpc-btn wpc-btn-full\" href=\"/shop/?add-to-cart={}\">Add to cart</a>",
                p.id
            )
        };
        let _ = write!(
            out,
            "<article class=\"product wc-block-grid__product wpc-prod-card\">\
               <a class=\"wpc-prod-thumb\" href=\"/product/{}/\">{}{}</a>\
               <div class=\"wpc-prod-body\">\
                 <h3 class=\"woocommerce-loop-product__title\"><a href=\"/product/{}/\">{}</a></h3>\
                 {rating_html}\
                 <div class=\"price wpc-prod-price wpc-num\">{price_html}</div>\
                 <div class=\"wpc-prod-cta\">{cta}</div>\
               </div>\
             </article>",
            esc(&p.slug),
            if p.is_on_sale() {
                "<span class=\"wc-block-components-product-sale-badge onsale wpc-badge sale float\">Sale</span>"
            } else {
                ""
            },
            img,
            esc(&p.slug),
            esc(&p.name),
        );
    }
    out.push_str("</div>");
    out
}

/// Render either a real product `<img>` (when `image_url` is non-empty) or a crisp
/// studio-minimalist editorial SVG product illustration matched to the product slug/name.
pub fn render_product_image_or_art(
    image_url: &str,
    slug: &str,
    name: &str,
    class_attr: &str,
) -> String {
    let cls_part = if class_attr.trim().is_empty() {
        String::new()
    } else {
        format!(" class=\"{}\"", esc(class_attr.trim()))
    };
    if let Some(safe_url) = safe_http_url(image_url) {
        return format!(
            "<img{cls_part} src=\"{}\" alt=\"{}\" loading=\"lazy\">",
            esc(safe_url),
            esc(name)
        );
    }

    let hay = format!(
        "{} {}",
        slug.to_ascii_lowercase(),
        name.to_ascii_lowercase()
    );
    let has_word = |needle: &str| {
        hay.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == needle)
    };

    let svg_inner: &str = if hay.contains("tee") || hay.contains("shirt") || hay.contains("hoodie")
    {
        // Minimalist structured crewneck t-shirt silhouette in matte charcoal
        r##"<defs>
          <radialGradient id="wpc-bg-tee" cx="50%" cy="42%" r="60%">
            <stop offset="0%" stop-color="#fafaf8"/>
            <stop offset="100%" stop-color="#efeee9"/>
          </radialGradient>
          <linearGradient id="wpc-tee-body" x1="0%" y1="0%" x2="100%" y2="100%">
            <stop offset="0%" stop-color="#2e3136"/>
            <stop offset="55%" stop-color="#222428"/>
            <stop offset="100%" stop-color="#191b1e"/>
          </linearGradient>
        </defs>
        <rect width="400" height="400" fill="url(#wpc-bg-tee)"/>
        <ellipse cx="200" cy="336" rx="96" ry="12" fill="#000000" opacity="0.07"/>
        <path d="M150 96 L112 112 L72 156 L102 184 L126 164 L126 318 C126 323 130 326 135 326 L265 326 C270 326 274 323 274 318 L274 164 L298 184 L328 156 L288 112 L250 96 C238 118 221 128 200 128 C179 128 162 118 150 96 Z" fill="url(#wpc-tee-body)"/>
        <path d="M150 96 C162 118 179 128 200 128 C221 128 238 118 250 96 C236 105 219 110 200 110 C181 110 164 105 150 96 Z" fill="#141619"/>
        <path d="M146 98 C160 122 178 134 200 134 C222 134 240 122 254 98" fill="none" stroke="#3c4047" stroke-width="5.5" stroke-linecap="round"/>
        <path d="M152 100 C164 120 181 129 200 129 C219 129 236 120 248 100" fill="none" stroke="#4a4f57" stroke-width="1.2" stroke-dasharray="2.5 2.5"/>
        <rect x="190" y="114" width="20" height="8" rx="1.5" fill="#e6e2da" opacity="0.88"/>
        <path d="M126 164 L126 150 M274 164 L274 150" stroke="#141619" stroke-width="1.5" opacity="0.5"/>
        <path d="M79 162 L106 187 M321 162 L294 187" stroke="#3c4047" stroke-width="1.2" stroke-dasharray="3 2.5"/>
        <path d="M132 315 L268 315" stroke="#3c4047" stroke-width="1.2" stroke-dasharray="3.5 3"/>
        <path d="M132 319 L268 319" stroke="#3c4047" stroke-width="1.2" stroke-dasharray="3.5 3"/>
        <path d="M144 128 C140 186 141 248 144 310" stroke="#353940" stroke-width="2" opacity="0.45"/>
        <path d="M256 128 C260 186 259 248 256 310" stroke="#141619" stroke-width="2" opacity="0.4"/>
        <g transform="translate(228 164)">
          <rect x="0" y="0" width="16" height="3" rx="1.5" fill="#c87a56"/>
          <circle cx="21" cy="1.5" r="2" fill="#e6e2da" opacity="0.85"/>
        </g>"##
    } else if hay.contains("keycap") || hay.contains("keyboard") {
        // Top-down minimalist 65% mechanical keycap cluster with slate/off-white & accent Esc/Enter
        r##"<defs>
          <radialGradient id="wpc-bg-kc" cx="50%" cy="45%" r="60%">
            <stop offset="0%" stop-color="#fafaf8"/>
            <stop offset="100%" stop-color="#eeede8"/>
          </radialGradient>
        </defs>
        <rect width="400" height="400" fill="url(#wpc-bg-kc)"/>
        <rect x="52" y="132" width="296" height="156" rx="14" fill="#000000" opacity="0.07" transform="translate(0 8)"/>
        <rect x="48" y="124" width="304" height="156" rx="14" fill="#e3e2dc" stroke="#d0cfc8" stroke-width="1.5"/>
        <rect x="58" y="134" width="284" height="136" rx="8" fill="#c9c8c0"/>
        <!-- Row 1: Esc (Rust Accent) + Number keys + Backspace (Slate) -->
        <rect x="64" y="140" width="24" height="24" rx="4" fill="#b44f2c"/><rect x="66.5" y="141.5" width="19" height="18" rx="3" fill="#cf633c"/>
        <g fill="#e4e2da">
          <rect x="92" y="140" width="24" height="24" rx="4"/><rect x="120" y="140" width="24" height="24" rx="4"/>
          <rect x="148" y="140" width="24" height="24" rx="4"/><rect x="176" y="140" width="24" height="24" rx="4"/>
          <rect x="204" y="140" width="24" height="24" rx="4"/><rect x="232" y="140" width="24" height="24" rx="4"/>
          <rect x="260" y="140" width="24" height="24" rx="4"/>
        </g>
        <g fill="#f8f7f3">
          <rect x="94.5" y="141.5" width="19" height="18" rx="3"/><rect x="122.5" y="141.5" width="19" height="18" rx="3"/>
          <rect x="150.5" y="141.5" width="19" height="18" rx="3"/><rect x="178.5" y="141.5" width="19" height="18" rx="3"/>
          <rect x="206.5" y="141.5" width="19" height="18" rx="3"/><rect x="234.5" y="141.5" width="19" height="18" rx="3"/>
          <rect x="262.5" y="141.5" width="19" height="18" rx="3"/>
        </g>
        <rect x="288" y="140" width="48" height="24" rx="4" fill="#3c424c"/><rect x="291" y="141.5" width="42" height="18" rx="3" fill="#4f5662"/>
        <!-- Row 2: Tab + QWERTY + Pipe -->
        <rect x="64" y="168" width="36" height="24" rx="4" fill="#3c424c"/><rect x="67" y="169.5" width="30" height="18" rx="3" fill="#4f5662"/>
        <g fill="#e4e2da">
          <rect x="104" y="168" width="24" height="24" rx="4"/><rect x="132" y="168" width="24" height="24" rx="4"/>
          <rect x="160" y="168" width="24" height="24" rx="4"/><rect x="188" y="168" width="24" height="24" rx="4"/>
          <rect x="216" y="168" width="24" height="24" rx="4"/><rect x="244" y="168" width="24" height="24" rx="4"/>
          <rect x="272" y="168" width="24" height="24" rx="4"/>
        </g>
        <g fill="#f8f7f3">
          <rect x="106.5" y="169.5" width="19" height="18" rx="3"/><rect x="134.5" y="169.5" width="19" height="18" rx="3"/>
          <rect x="162.5" y="169.5" width="19" height="18" rx="3"/><rect x="190.5" y="169.5" width="19" height="18" rx="3"/>
          <rect x="218.5" y="169.5" width="19" height="18" rx="3"/><rect x="246.5" y="169.5" width="19" height="18" rx="3"/>
          <rect x="274.5" y="169.5" width="19" height="18" rx="3"/>
        </g>
        <rect x="300" y="168" width="36" height="24" rx="4" fill="#3c424c"/><rect x="303" y="169.5" width="30" height="18" rx="3" fill="#4f5662"/>
        <!-- Row 3: Caps + ASDF + Enter (WooCommerce Purple Accent) -->
        <rect x="64" y="196" width="44" height="24" rx="4" fill="#3c424c"/><rect x="67" y="197.5" width="38" height="18" rx="3" fill="#4f5662"/>
        <g fill="#e4e2da">
          <rect x="112" y="196" width="24" height="24" rx="4"/><rect x="140" y="196" width="24" height="24" rx="4"/>
          <rect x="168" y="196" width="24" height="24" rx="4"/><rect x="196" y="196" width="24" height="24" rx="4"/>
          <rect x="224" y="196" width="24" height="24" rx="4"/><rect x="252" y="196" width="24" height="24" rx="4"/>
        </g>
        <g fill="#f8f7f3">
          <rect x="114.5" y="197.5" width="19" height="18" rx="3"/><rect x="142.5" y="197.5" width="19" height="18" rx="3"/>
          <rect x="170.5" y="197.5" width="19" height="18" rx="3"/><rect x="198.5" y="197.5" width="19" height="18" rx="3"/>
          <rect x="226.5" y="197.5" width="19" height="18" rx="3"/><rect x="254.5" y="197.5" width="19" height="18" rx="3"/>
        </g>
        <rect x="280" y="196" width="56" height="24" rx="4" fill="#633e91"/><rect x="283" y="197.5" width="50" height="18" rx="3" fill="#7f54b3"/>
        <!-- Row 4: Shift + Spacebar + Arrows -->
        <rect x="64" y="224" width="52" height="24" rx="4" fill="#3c424c"/><rect x="67" y="225.5" width="46" height="18" rx="3" fill="#4f5662"/>
        <rect x="120" y="224" width="128" height="24" rx="4" fill="#e4e2da"/><rect x="124" y="225.5" width="120" height="18" rx="3" fill="#f8f7f3"/>
        <rect x="252" y="224" width="24" height="24" rx="4" fill="#3c424c"/><rect x="254.5" y="225.5" width="19" height="18" rx="3" fill="#4f5662"/>
        <rect x="280" y="224" width="24" height="24" rx="4" fill="#3c424c"/><rect x="282.5" y="225.5" width="19" height="18" rx="3" fill="#4f5662"/>
        <rect x="308" y="224" width="28" height="24" rx="4" fill="#3c424c"/><rect x="311" y="225.5" width="22" height="18" rx="3" fill="#4f5662"/>
        <!-- Subtle homing bars on F and J -->
        <rect x="176" y="211" width="8" height="1.5" rx="0.75" fill="#9ca3af"/>
        <rect x="232" y="211" width="8" height="1.5" rx="0.75" fill="#9ca3af"/>"##
    } else if hay.contains("stand") || hay.contains("laptop") || hay.contains("riser") {
        // Sleek brushed-silver geometric anodized aluminum laptop riser stand in profile
        r##"<defs>
          <radialGradient id="wpc-bg-st" cx="50%" cy="46%" r="58%">
            <stop offset="0%" stop-color="#fafaf8"/>
            <stop offset="100%" stop-color="#efeee9"/>
          </radialGradient>
          <linearGradient id="wpc-alu-main" x1="0%" y1="0%" x2="100%" y2="100%">
            <stop offset="0%" stop-color="#eceef1"/>
            <stop offset="48%" stop-color="#cfd5dc"/>
            <stop offset="100%" stop-color="#aeb6c0"/>
          </linearGradient>
          <linearGradient id="wpc-alu-edge" x1="0%" y1="0%" x2="0%" y2="100%">
            <stop offset="0%" stop-color="#ffffff"/>
            <stop offset="100%" stop-color="#b4bcc6"/>
          </linearGradient>
        </defs>
        <rect width="400" height="400" fill="url(#wpc-bg-st)"/>
        <ellipse cx="204" cy="306" rx="118" ry="12" fill="#000000" opacity="0.08"/>
        <!-- Back subtle angled support plane -->
        <path d="M108 166 L282 114 L298 122 L124 176 Z" fill="#c2c8d0"/>
        <!-- Side-profile CNC cantilevered C-stand -->
        <path d="M96 168 L280 112 C289 109 298 116 297 125 L278 274 C276 286 266 294 254 294 L118 294 C112 294 108 290 108 284 C108 278 112 274 118 274 L244 274 C252 274 258 268 259 260 L273 142 C274 137 269 133 264 135 L108 183 C102 185 95 182 92 176 L86 162 C84 157 88 152 93 154 L99 166 Z" fill="url(#wpc-alu-main)" stroke="#9da6b0" stroke-width="1.2"/>
        <!-- Chamfered highlight line -->
        <path d="M100 166 L278 113 M256 280 L118 280" stroke="url(#wpc-alu-edge)" stroke-width="1.8" stroke-linecap="round" opacity="0.85"/>
        <!-- Silicone grip pads -->
        <path d="M124 156 L256 116" stroke="#2c3036" stroke-width="4.5" stroke-linecap="round"/>
        <rect x="132" y="293" width="44" height="3.5" rx="1.75" fill="#2c3036" opacity="0.75"/>
        <rect x="216" y="293" width="42" height="3.5" rx="1.75" fill="#2c3036" opacity="0.75"/>
        <!-- Machined cable pass-through slot -->
        <rect x="266" y="196" width="10" height="34" rx="5" fill="#f5f5f3" stroke="#adb5bf" stroke-width="1.2" transform="rotate(7 271 213)"/>"##
    } else if hay.contains("dripper")
        || hay.contains("coffee")
        || hay.contains("mug")
        || hay.contains("pour-over")
        || hay.contains("espresso")
        || hay.contains("grinder")
    {
        // Matte stoneware V60 fluted pour-over cone resting on a borosilicate glass carafe
        r##"<defs>
          <radialGradient id="wpc-bg-cf" cx="50%" cy="46%" r="58%">
            <stop offset="0%" stop-color="#fafaf8"/>
            <stop offset="100%" stop-color="#eeede8"/>
          </radialGradient>
          <linearGradient id="wpc-ceramic" x1="0%" y1="0%" x2="100%" y2="0%">
            <stop offset="0%" stop-color="#ece6dc"/>
            <stop offset="55%" stop-color="#e2dad0"/>
            <stop offset="100%" stop-color="#cdc3b4"/>
          </linearGradient>
          <linearGradient id="wpc-brew" x1="0%" y1="0%" x2="0%" y2="100%">
            <stop offset="0%" stop-color="#7c4727"/>
            <stop offset="100%" stop-color="#472512"/>
          </linearGradient>
        </defs>
        <rect width="400" height="400" fill="url(#wpc-bg-cf)"/>
        <ellipse cx="198" cy="332" rx="76" ry="11" fill="#000000" opacity="0.08"/>
        <!-- Glass carafe handle -->
        <path d="M250 218 C286 218 292 276 266 296 C258 302 250 302 246 298" fill="none" stroke="#b9c2ca" stroke-width="7" stroke-linecap="round"/>
        <path d="M250 218 C286 218 292 276 266 296" fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" opacity="0.8"/>
        <!-- Glass carafe body -->
        <path d="M150 198 L246 198 L264 304 C266 318 255 328 240 328 L156 328 C141 328 130 318 132 304 Z" fill="#ffffff" fill-opacity="0.52" stroke="#b7c0c8" stroke-width="2"/>
        <!-- Coffee brew inside carafe -->
        <path d="M138 268 L258 268 L263 304 C265 317 254 326 240 326 L156 326 C142 326 131 317 133 304 Z" fill="url(#wpc-brew)"/>
        <ellipse cx="198" cy="268" rx="60" ry="6" fill="#9a5c36"/>
        <!-- Glass reflection -->
        <path d="M156 214 L146 308" stroke="#ffffff" stroke-width="4" stroke-linecap="round" opacity="0.72"/>
        <!-- Stoneware V60 dripper handle -->
        <path d="M258 118 C290 118 292 162 254 176" fill="none" stroke="#cfc6b8" stroke-width="9" stroke-linecap="round"/>
        <path d="M258 118 C286 118 288 158 255 173" fill="none" stroke="#ebe5dc" stroke-width="3" stroke-linecap="round"/>
        <!-- Stoneware V60 cone -->
        <path d="M126 104 L270 104 L224 192 L172 192 Z" fill="url(#wpc-ceramic)" stroke="#bfb5a6" stroke-width="1.5"/>
        <!-- Collar base ring -->
        <rect x="142" y="190" width="112" height="10" rx="5" fill="#d9d0c3" stroke="#bfb5a6" stroke-width="1.3"/>
        <!-- Top rim ellipse -->
        <ellipse cx="198" cy="104" rx="72" ry="9" fill="#d5cbbd" stroke="#bfb5a6" stroke-width="1.4"/>
        <ellipse cx="198" cy="104" rx="64" ry="6" fill="#c5b9a8" opacity="0.65"/>
        <!-- Subtle vertical-spiral ceramic fluting lines -->
        <path d="M152 114 C160 142 170 166 182 188 M176 114 C180 142 186 166 193 188 M200 114 C202 142 203 166 204 188 M224 114 C220 142 216 166 212 188 M246 114 C238 142 228 166 218 188" fill="none" stroke="#b9ae9e" stroke-width="1.5" stroke-linecap="round" opacity="0.75"/>"##
    } else if hay.contains("rust")
        || hay.contains("book")
        || hay.contains("guide")
        || hay.contains("pdf")
        || hay.contains("handbook")
        || hay.contains("architecture")
    {
        // Crisp modern hardcover technical book mockup with minimal geometric spine, title bars, and gear emblem
        r##"<defs>
          <radialGradient id="wpc-bg-bk" cx="50%" cy="46%" r="58%">
            <stop offset="0%" stop-color="#fafaf8"/>
            <stop offset="100%" stop-color="#eeede8"/>
          </radialGradient>
          <linearGradient id="wpc-book-cov" x1="0%" y1="0%" x2="100%" y2="100%">
            <stop offset="0%" stop-color="#252c3b"/>
            <stop offset="100%" stop-color="#171c26"/>
          </linearGradient>
        </defs>
        <rect width="400" height="400" fill="url(#wpc-bg-bk)"/>
        <ellipse cx="204" cy="336" rx="88" ry="11" fill="#000000" opacity="0.09"/>
        <!-- Page block fore-edge -->
        <path d="M274 88 L292 94 L292 316 L274 322 Z" fill="#ece8df" stroke="#d5cfc3" stroke-width="1.2"/>
        <path d="M280 94 L280 316 M285 95 L285 315" stroke="#d9d4c9" stroke-width="1"/>
        <!-- Hardcover front + spine -->
        <rect x="112" y="82" width="166" height="242" rx="6" fill="url(#wpc-book-cov)"/>
        <path d="M112 88 C112 84.7 114.7 82 118 82 L134 82 L134 324 L118 324 C114.7 324 112 321.3 112 318 Z" fill="#12161f"/>
        <line x1="135" y1="82" x2="135" y2="324" stroke="#364054" stroke-width="1"/>
        <!-- Editorial cover accent + Swiss title bars -->
        <rect x="152" y="108" width="38" height="4" rx="2" fill="#d46b42"/>
        <rect x="152" y="126" width="102" height="10" rx="2.5" fill="#f3f4f6"/>
        <rect x="152" y="144" width="78" height="10" rx="2.5" fill="#f3f4f6" opacity="0.88"/>
        <rect x="152" y="164" width="60" height="5" rx="2" fill="#8b95a8" opacity="0.7"/>
        <!-- Minimal geometric Rust gear emblem -->
        <g transform="translate(206 238)" fill="none" stroke="#d46b42" stroke-width="2.2">
          <circle cx="0" cy="0" r="24" stroke-dasharray="6 4.5"/>
          <circle cx="0" cy="0" r="16" stroke="#f3f4f6" stroke-opacity="0.85" stroke-width="1.8"/>
          <circle cx="0" cy="0" r="6" fill="#d46b42" stroke="none"/>
        </g>
        <!-- Bottom edition mark -->
        <rect x="152" y="294" width="32" height="3.5" rx="1.75" fill="#8b95a8" opacity="0.5"/>
        <rect x="234" y="294" width="20" height="3.5" rx="1.75" fill="#d46b42" opacity="0.8"/>"##
    } else if hay.contains("membership") || hay.contains("pass") || has_word("pro") {
        // Sleek dark obsidian membership pass card with subtle metallic accent shimmer and PRO badge
        r##"<defs>
          <radialGradient id="wpc-bg-pro" cx="50%" cy="46%" r="58%">
            <stop offset="0%" stop-color="#fafaf8"/>
            <stop offset="100%" stop-color="#eeede8"/>
          </radialGradient>
          <linearGradient id="wpc-card-obs" x1="0%" y1="0%" x2="100%" y2="100%">
            <stop offset="0%" stop-color="#272b35"/>
            <stop offset="50%" stop-color="#15181e"/>
            <stop offset="100%" stop-color="#0d0f13"/>
          </linearGradient>
          <linearGradient id="wpc-shimmer" x1="0%" y1="0%" x2="100%" y2="100%">
            <stop offset="0%" stop-color="#c4b5fd" stop-opacity="0"/>
            <stop offset="50%" stop-color="#c4b5fd" stop-opacity="0.22"/>
            <stop offset="100%" stop-color="#ffffff" stop-opacity="0"/>
          </linearGradient>
        </defs>
        <rect width="400" height="400" fill="url(#wpc-bg-pro)"/>
        <ellipse cx="200" cy="306" rx="116" ry="12" fill="#000000" opacity="0.1"/>
        <rect x="58" y="114" width="284" height="176" rx="16" fill="url(#wpc-card-obs)" stroke="#353b47" stroke-width="1.2"/>
        <!-- Subtle metallic diagonal shimmer -->
        <path d="M138 114 L224 114 L154 290 L68 290 Z" fill="url(#wpc-shimmer)"/>
        <!-- Decorative minimal concentric rings -->
        <circle cx="288" cy="236" r="34" fill="none" stroke="#c4b5fd" stroke-width="1" opacity="0.22"/>
        <circle cx="288" cy="236" r="22" fill="none" stroke="#c4b5fd" stroke-width="1" opacity="0.35"/>
        <!-- Metallic chip -->
        <rect x="84" y="142" width="34" height="24" rx="5" fill="#d8cfc0" stroke="#b5aa97" stroke-width="1"/>
        <path d="M84 154 H118 M101 142 V166" stroke="#9e937f" stroke-width="1"/>
        <!-- PRO pill badge -->
        <rect x="272" y="138" width="46" height="22" rx="11" fill="#7f54b3" fill-opacity="0.25" stroke="#c4b5fd" stroke-width="1.1"/>
        <text x="295" y="153" text-anchor="middle" font-family="-apple-system,BlinkMacSystemFont,sans-serif" font-size="10.5" font-weight="700" letter-spacing="1.2" fill="#e9e4ff">PRO</text>
        <!-- Member pass detail bars -->
        <rect x="84" y="226" width="116" height="7" rx="3.5" fill="#f3f4f6" opacity="0.88"/>
        <rect x="84" y="244" width="76" height="5" rx="2.5" fill="#9ca3af" opacity="0.6"/>
        <rect x="84" y="258" width="44" height="4" rx="2" fill="#c4b5fd" opacity="0.7"/>"##
    } else {
        // Exact WooCommerce classic minimalist mountain/gallery placeholder SVG
        r##"<rect width="400" height="400" fill="#f5f5f3"/>
        <rect x="88" y="106" width="224" height="188" rx="10" fill="none" stroke="#dcdcd6" stroke-width="3"/>
        <circle cx="146" cy="158" r="18" fill="#d5d5ce"/>
        <path d="M98 282 L176 196 L226 248 L258 214 L302 282 Z" fill="#d2d2cb"/>
        <path d="M168 282 L236 210 L302 282 Z" fill="#c3c3bc" opacity="0.85"/>"##
    };

    let svg_cls = if class_attr.trim().is_empty() {
        "wpc-product-art".to_string()
    } else {
        format!("wpc-product-art {}", esc(class_attr.trim()))
    };
    format!(
        "<svg class=\"{svg_cls}\" viewBox=\"0 0 400 400\" xmlns=\"http://www.w3.org/2000/svg\" role=\"img\" aria-label=\"{}\" preserveAspectRatio=\"xMidYMid slice\">{svg_inner}</svg>",
        esc(name)
    )
}

/// Format an order status slug into sentence-case WooCommerce display copy.
pub(crate) fn format_status_label(status: &str) -> String {
    match status.trim().to_ascii_lowercase().as_str() {
        "processing" => "Processing".into(),
        "completed" => "Completed".into(),
        "on-hold" => "On hold".into(),
        "pending" => "Pending payment".into(),
        "cancelled" => "Cancelled".into(),
        "refunded" => "Refunded".into(),
        "failed" => "Failed".into(),
        "active" => "Active".into(),
        "trialing" => "Trialing".into(),
        "pending-cancel" => "Pending cancellation".into(),
        "expired" => "Expired".into(),
        other => {
            let clean = other.replace('-', " ");
            let mut chars = clean.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => "Pending".into(),
            }
        }
    }
}

fn render_stars_html(rating_x100: i32) -> String {
    let rounded = ((rating_x100 + 50) / 100).clamp(0, 5) as usize;
    let filled = "&#9733;".repeat(rounded);
    let empty = "&#9734;".repeat(5 - rounded);
    format!(
        "<span class=\"star-rating wpc-stars\" aria-label=\"Rated {:.1} out of 5\">\
           <span class=\"wpc-stars-on\">{filled}</span><span class=\"wpc-stars-off\">{empty}</span>\
         </span>",
        f64::from(rating_x100.clamp(0, 500)) / 100.0
    )
}

pub(crate) fn render_country_options(selected_code: &str) -> String {
    let norm = selected_code.trim().to_ascii_uppercase();
    let mut out = String::new();
    let mut matched = false;
    for country in crate::locale::list_countries() {
        let sel = if country.code.eq_ignore_ascii_case(&norm) {
            matched = true;
            " selected"
        } else {
            ""
        };
        let _ = write!(
            out,
            "<option value=\"{}\"{sel}>{}</option>",
            esc(country.code),
            esc(country.name)
        );
    }
    if !norm.is_empty() && !matched {
        let _ = write!(
            out,
            "<option value=\"{}\" selected>{}</option>",
            esc(&norm),
            esc(&norm)
        );
    }
    out
}

// --- Shortcodes ---

fn sc_att(atts: &PhpArray, key: &str) -> Option<String> {
    match atts.get(&Key::from_bytes(key.as_bytes().to_vec())) {
        Some(Value::String(b)) => Some(String::from_utf8_lossy(b).into_owned()),
        Some(Value::Int(n)) => Some(n.to_string()),
        Some(Value::Bool(b)) => Some(if *b { "true" } else { "false" }.to_owned()),
        _ => None,
    }
}

fn sc_usize(atts: &PhpArray, key: &str, default: usize) -> usize {
    sc_att(atts, key)
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(default)
}

fn sc_bool(atts: &PhpArray, key: &str, default: bool) -> bool {
    match sc_att(atts, key) {
        Some(v) => match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => true,
            "0" | "false" | "no" => false,
            _ => default,
        },
        None => default,
    }
}

fn resolve_shortcode_product<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> Option<Product> {
    if let Some(id_str) = sc_att(atts, "id")
        && let Ok(id) = id_str.trim().parse::<i64>()
        && id > 0
        && let Ok(Some(prod)) = get_product(cx, id)
    {
        return Some(prod);
    }
    if let Some(sku) = sc_att(atts, "sku") {
        let trimmed = sku.trim();
        if !trimmed.is_empty() {
            let filter = ProductFilter {
                status: Some("publish".into()),
                sku: Some(trimmed.to_owned()),
                page: 1,
                per_page: 1,
                ..Default::default()
            };
            if let Ok(page) = list_products(cx, &filter)
                && let Some(prod) = page.products.into_iter().next()
            {
                return Some(prod);
            }
        }
    }
    None
}

fn format_shortcode_price_html(product: &Product, settings: &CommerceSettings) -> String {
    if let Some(sale) = product.sale_price_cents
        && sale < product.regular_price_cents
        && product.is_on_sale()
    {
        format!(
            "<del><span class=\"woocommerce-Price-amount amount\">{}</span></del> \
             <ins><span class=\"woocommerce-Price-amount amount\">{}</span></ins>",
            esc(&settings.format_price(product.regular_price_cents)),
            esc(&settings.format_price(sale))
        )
    } else {
        format!(
            "<span class=\"woocommerce-Price-amount amount\">{}</span>",
            esc(&settings.format_price(product.active_price_cents()))
        )
    }
}

fn wrap_shortcode_grid<C: PluginHost>(
    cx: &mut C,
    products: &[Product],
    settings: &CommerceSettings,
    columns: Option<usize>,
) -> String {
    let cols_cls = columns
        .map(|c| format!(" columns-{}", c.clamp(1, 6)))
        .unwrap_or_default();
    format!(
        "<style>{STORE_CSS}</style><div class=\"woocommerce{cols_cls} wpc-embed\">{}</div>",
        render_product_grid_with_columns(cx, products, settings, columns)
    )
}

fn render_shop_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let columns = sc_att(atts, "columns")
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&c| c > 0);
    let limit = sc_usize(atts, "limit", 12);
    let featured = sc_att(atts, "featured").map(|v| parse_bool_flag(&v));
    let on_sale = sc_att(atts, "on_sale").map(|v| parse_bool_flag(&v));
    let best_selling = sc_bool(atts, "best_selling", false);
    let top_rated = sc_bool(atts, "top_rated", false);
    let orderby = sc_att(atts, "orderby").unwrap_or_else(|| {
        if best_selling {
            "popularity".into()
        } else if top_rated {
            "rating".into()
        } else {
            String::new()
        }
    });

    // Optional explicit IDs or SKUs list
    if let Some(ids_raw) = sc_att(atts, "ids") {
        let ids: Vec<i64> = ids_raw
            .split(',')
            .filter_map(|s| s.trim().parse::<i64>().ok())
            .filter(|&id| id > 0)
            .collect();
        if !ids.is_empty() {
            let mut prods = Vec::new();
            for id in ids.into_iter().take(limit) {
                if let Ok(Some(p)) = get_product(cx, id)
                    && p.status == "publish"
                {
                    prods.push(p);
                }
            }
            return wrap_shortcode_grid(cx, &prods, &settings, columns);
        }
    }
    if let Some(skus_raw) = sc_att(atts, "skus") {
        let skus: Vec<String> = skus_raw
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        if !skus.is_empty() {
            let mut prods = Vec::new();
            for sku in skus.into_iter().take(limit) {
                let f = ProductFilter {
                    status: Some("publish".into()),
                    sku: Some(sku),
                    page: 1,
                    per_page: 1,
                    ..Default::default()
                };
                if let Ok(page) = list_products(cx, &f)
                    && let Some(p) = page.products.into_iter().next()
                {
                    prods.push(p);
                }
            }
            return wrap_shortcode_grid(cx, &prods, &settings, columns);
        }
    }

    let filter = ProductFilter {
        status: Some("publish".into()),
        category_slug: sc_att(atts, "category")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        featured,
        on_sale,
        orderby,
        page: 1,
        per_page: limit,
        ..Default::default()
    };
    let mut res = list_products(cx, &filter)
        .map(|p| p.products)
        .unwrap_or_default();
    if on_sale == Some(true) {
        res.retain(Product::is_on_sale);
    }
    if let Some(attr_name) = sc_att(atts, "attribute").filter(|s| !s.trim().is_empty()) {
        let terms_raw = sc_att(atts, "terms")
            .or_else(|| sc_att(atts, "filter"))
            .unwrap_or_default();
        let terms: Vec<String> = terms_raw
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        res.retain(|p| product_matches_attribute(p, &attr_name, &terms));
    }
    wrap_shortcode_grid(cx, &res, &settings, columns)
}

pub(crate) fn render_cart_fragment<C: PluginHost>(
    cx: &mut C,
    notice: Option<(bool, String)>,
) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let cookies = cx.host_cookies();
    let (key, _) = resolve_session_key(cx, &cookies, None);
    let session = load_session(cx, &key).unwrap_or_default();
    format!(
        "<style>{STORE_CSS}</style><div class=\"wpc-embed\">{}</div>",
        render_cart_inner(cx, &session, &settings, notice)
    )
}

pub(crate) fn render_checkout_fragment<C: PluginHost>(cx: &mut C, err: Option<&str>) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let cookies = cx.host_cookies();
    let (key, _) = resolve_session_key(cx, &cookies, None);
    let session = load_session(cx, &key).unwrap_or_default();
    format!(
        "<style>{STORE_CSS}</style><div class=\"wpc-embed\">{}</div>",
        render_checkout_inner(cx, &session, &settings, err, None)
    )
}

fn render_single_product_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let Some(prod) = resolve_shortcode_product(cx, atts) else {
        return String::new();
    };
    let columns = sc_att(atts, "columns")
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&c| c > 0);
    wrap_shortcode_grid(cx, &[prod], &settings, columns)
}

fn render_product_page_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let Some(product) = resolve_shortcode_product(cx, atts) else {
        return String::new();
    };
    let settings = load_settings_arc(cx);
    let categories = list_categories(cx).unwrap_or_default();
    let prod_cats: Vec<ProductCategory> = product
        .category_ids
        .iter()
        .filter_map(|cid| categories.iter().find(|c| c.id == *cid).cloned())
        .collect();
    let core = render_product_detail_core(cx, &product, &prod_cats, &settings, false);
    format!(
        "<style>{STORE_CSS}</style><div class=\"woocommerce single-product wpc-embed\">{core}</div>"
    )
}

fn render_product_category_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let Some(cat_raw) = sc_att(atts, "category").filter(|s| !s.trim().is_empty()) else {
        return String::new();
    };
    let settings = load_settings_arc(cx);
    let limit = sc_usize(atts, "limit", 12);
    let columns = sc_usize(atts, "columns", 4);
    let orderby = sc_att(atts, "orderby").unwrap_or_else(|| "menu_order".into());
    let slugs: Vec<String> = cat_raw
        .split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let mut products: Vec<Product> = Vec::new();
    for slug in slugs {
        let filter = ProductFilter {
            status: Some("publish".into()),
            category_slug: Some(slug),
            orderby: orderby.clone(),
            page: 1,
            per_page: limit,
            ..Default::default()
        };
        if let Ok(page) = list_products(cx, &filter) {
            for p in page.products {
                if !products.iter().any(|existing| existing.id == p.id) && products.len() < limit {
                    products.push(p);
                }
            }
        }
    }
    wrap_shortcode_grid(cx, &products, &settings, Some(columns))
}

fn render_product_categories_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let mut cats = list_categories(cx).unwrap_or_default();
    let hide_empty = sc_bool(atts, "hide_empty", true);
    if hide_empty {
        cats.retain(|c| c.count > 0);
    }
    if let Some(parent_str) = sc_att(atts, "parent")
        && let Ok(parent_id) = parent_str.trim().parse::<i64>()
    {
        cats.retain(|c| c.parent_id == parent_id);
    }
    if let Some(ids_raw) = sc_att(atts, "ids") {
        let wanted: Vec<i64> = ids_raw
            .split(',')
            .filter_map(|s| s.trim().parse::<i64>().ok())
            .collect();
        if !wanted.is_empty() {
            cats.retain(|c| wanted.contains(&c.id));
        }
    }
    let orderby = sc_att(atts, "orderby")
        .unwrap_or_else(|| "name".into())
        .to_ascii_lowercase();
    let desc = sc_att(atts, "order").is_some_and(|o| o.trim().eq_ignore_ascii_case("desc"));
    match orderby.as_str() {
        "count" => cats.sort_by_key(|c| c.count),
        "id" => cats.sort_by_key(|c| c.id),
        "slug" => cats.sort_by(|a, b| a.slug.cmp(&b.slug)),
        "menu_order" => cats.sort_by_key(|c| c.display_order),
        _ => cats.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        }),
    }
    if desc {
        cats.reverse();
    }
    let limit = sc_att(atts, "number")
        .or_else(|| sc_att(atts, "limit"))
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&n| n > 0)
        .map(|n| n as usize);
    if let Some(n) = limit {
        cats.truncate(n);
    }
    let columns = sc_usize(atts, "columns", 4).clamp(1, 6);

    let mut out = format!(
        "<style>{STORE_CSS}</style>\
         <div class=\"woocommerce columns-{columns} wpc-embed\">\
           <div class=\"products wpc-grid wpc-cat-grid columns-{columns}\" style=\"--wpc-cols:{columns}\">"
    );
    for cat in &cats {
        let media = if let Some(cat_img) = safe_http_url(&cat.image_url) {
            format!(
                "<img class=\"wpc-prod-img\" src=\"{}\" alt=\"{}\" loading=\"lazy\">",
                esc(cat_img),
                esc(&cat.name)
            )
        } else {
            let initial = cat
                .name
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "C".to_owned());
            format!(
                "<div class=\"wpc-cat-placeholder\" aria-hidden=\"true\">{}</div>",
                esc(&initial)
            )
        };
        let _ = write!(
            out,
            "<article class=\"product-category product wpc-cat-card\">\
               <a href=\"/product-category/{}/\">\
                 <div class=\"wpc-prod-thumb wpc-cat-thumb\">{media}</div>\
                 <h3 class=\"woocommerce-loop-category__title wpc-cat-title\">{} <mark class=\"count wpc-cat-count\">({})</mark></h3>\
               </a>\
             </article>",
            esc(&cat.slug),
            esc(&cat.name),
            cat.count,
        );
    }
    out.push_str("</div></div>");
    out
}

fn render_add_to_cart_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let Some(product) = resolve_shortcode_product(cx, atts) else {
        return String::new();
    };
    let settings = load_settings_arc(cx);
    let show_price = sc_bool(atts, "show_price", true);
    let quantity = sc_usize(atts, "quantity", 1);
    let extra_class = sc_att(atts, "class").unwrap_or_default();
    let inline_style = sc_att(atts, "style").unwrap_or_default();

    let price_html = if show_price {
        format!(
            "<span class=\"wpc-inline-price\">{}</span>",
            format_shortcode_price_html(&product, &settings)
        )
    } else {
        String::new()
    };

    let btn_html = if product.product_type == ProductType::Variable {
        format!(
            "<a class=\"button wpc-btn wpc-btn-secondary wpc-btn-compact\" href=\"/product/{}/\">Select options</a>",
            esc(&product.slug)
        )
    } else if product.product_type == ProductType::Grouped {
        format!(
            "<a class=\"button wpc-btn wpc-btn-secondary wpc-btn-compact\" href=\"/product/{}/\">View products</a>",
            esc(&product.slug)
        )
    } else if product.product_type == ProductType::External
        && let Some(ext_href) = safe_http_url(&product.external_url)
    {
        let lbl = if product.button_text.trim().is_empty() {
            "Buy product"
        } else {
            product.button_text.trim()
        };
        format!(
            "<a class=\"button wpc-btn wpc-btn-compact\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer sponsored\">{}</a>",
            esc(ext_href),
            esc(lbl)
        )
    } else if !product.is_in_stock() {
        "<span class=\"button wpc-btn wpc-btn-disabled wpc-btn-compact\">Out of stock</span>"
            .to_owned()
    } else {
        let href = if quantity > 1 {
            format!("/shop/?add-to-cart={}&amp;quantity={quantity}", product.id)
        } else {
            format!("/shop/?add-to-cart={}", product.id)
        };
        format!(
            "<a class=\"button add_to_cart_button wpc-btn wpc-btn-compact\" href=\"{href}\" data-quantity=\"{quantity}\" data-product_id=\"{}\">Add to cart</a>",
            product.id
        )
    };

    let cls_attr = if extra_class.trim().is_empty() {
        "product woocommerce add_to_cart_inline wpc-add-to-cart-inline".to_owned()
    } else {
        format!(
            "product woocommerce add_to_cart_inline wpc-add-to-cart-inline {}",
            esc(extra_class.trim())
        )
    };
    let style_attr = if inline_style.trim().is_empty() {
        String::new()
    } else {
        format!(" style=\"{}\"", esc(inline_style.trim()))
    };

    format!(
        "<style>{STORE_CSS}</style><p class=\"{cls_attr}\"{style_attr}>{price_html}{btn_html}</p>"
    )
}

fn render_add_to_cart_url_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let Some(product) = resolve_shortcode_product(cx, atts) else {
        return String::new();
    };
    format!("/shop/?add-to-cart={}", product.id)
}

fn render_recent_products_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let limit = sc_usize(atts, "limit", 12);
    let columns = sc_usize(atts, "columns", 4);
    let filter = ProductFilter {
        status: Some("publish".into()),
        category_slug: sc_att(atts, "category")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        orderby: sc_att(atts, "orderby").unwrap_or_else(|| "date".into()),
        page: 1,
        per_page: limit,
        ..Default::default()
    };
    let products = list_products(cx, &filter)
        .map(|p| p.products)
        .unwrap_or_default();
    wrap_shortcode_grid(cx, &products, &settings, Some(columns))
}

fn render_sale_products_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let limit = sc_usize(atts, "limit", 12);
    let columns = sc_usize(atts, "columns", 4);
    let filter = ProductFilter {
        status: Some("publish".into()),
        category_slug: sc_att(atts, "category")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        on_sale: Some(true),
        orderby: sc_att(atts, "orderby").unwrap_or_else(|| "title".into()),
        page: 1,
        per_page: limit,
        ..Default::default()
    };
    let mut products = list_products(cx, &filter)
        .map(|p| p.products)
        .unwrap_or_default();
    products.retain(Product::is_on_sale);
    wrap_shortcode_grid(cx, &products, &settings, Some(columns))
}

fn render_best_selling_products_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let limit = sc_usize(atts, "limit", 12);
    let columns = sc_usize(atts, "columns", 4);
    let filter = ProductFilter {
        status: Some("publish".into()),
        category_slug: sc_att(atts, "category")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        orderby: "popularity".into(),
        page: 1,
        per_page: limit,
        ..Default::default()
    };
    let products = list_products(cx, &filter)
        .map(|p| p.products)
        .unwrap_or_default();
    wrap_shortcode_grid(cx, &products, &settings, Some(columns))
}

fn render_top_rated_products_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let limit = sc_usize(atts, "limit", 12);
    let columns = sc_usize(atts, "columns", 4);
    let filter = ProductFilter {
        status: Some("publish".into()),
        category_slug: sc_att(atts, "category")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        orderby: "rating".into(),
        page: 1,
        per_page: limit,
        ..Default::default()
    };
    let products = list_products(cx, &filter)
        .map(|p| p.products)
        .unwrap_or_default();
    wrap_shortcode_grid(cx, &products, &settings, Some(columns))
}

fn render_featured_products_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let limit = sc_usize(atts, "limit", 12);
    let columns = sc_usize(atts, "columns", 4);
    let filter = ProductFilter {
        status: Some("publish".into()),
        category_slug: sc_att(atts, "category")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        featured: Some(true),
        orderby: sc_att(atts, "orderby").unwrap_or_else(|| "date".into()),
        page: 1,
        per_page: limit,
        ..Default::default()
    };
    let products = list_products(cx, &filter)
        .map(|p| p.products)
        .unwrap_or_default();
    wrap_shortcode_grid(cx, &products, &settings, Some(columns))
}

fn render_product_attribute_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let Some(attr_name) = sc_att(atts, "attribute").filter(|s| !s.trim().is_empty()) else {
        return String::new();
    };
    let settings = load_settings_arc(cx);
    let limit = sc_usize(atts, "limit", 12);
    let columns = sc_usize(atts, "columns", 4);
    let terms_raw = sc_att(atts, "filter")
        .or_else(|| sc_att(atts, "terms"))
        .unwrap_or_default();
    let wanted_terms: Vec<String> = terms_raw
        .split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let base_filter = ProductFilter {
        status: Some("publish".into()),
        orderby: sc_att(atts, "orderby").unwrap_or_else(|| "title".into()),
        ..Default::default()
    };
    let mut products = fetch_all_matching_products(cx, &base_filter);
    products.retain(|p| product_matches_attribute(p, &attr_name, &wanted_terms));
    products.truncate(limit);
    wrap_shortcode_grid(cx, &products, &settings, Some(columns))
}

fn render_related_products_shortcode<C: PluginHost>(cx: &mut C, atts: &PhpArray) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    let limit = sc_att(atts, "limit")
        .or_else(|| sc_att(atts, "per_page"))
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(4);
    let columns = sc_usize(atts, "columns", 4);
    let orderby = sc_att(atts, "orderby").unwrap_or_else(|| "date".into());

    let anchor_id = sc_att(atts, "id")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&id| id > 0)
        .or_else(|| cx.host_current_post_id());
    let anchor = anchor_id.and_then(|id| get_product(cx, id).ok().flatten());

    let mut related: Vec<Product> = Vec::new();
    if let Some(ref prod) = anchor {
        let categories = list_categories(cx).unwrap_or_default();
        if let Some(cat) = prod
            .category_ids
            .iter()
            .find_map(|cid| categories.iter().find(|c| c.id == *cid))
        {
            let rel_filter = ProductFilter {
                status: Some("publish".into()),
                category_slug: Some(cat.slug.clone()),
                orderby: orderby.clone(),
                page: 1,
                per_page: limit + 4,
                ..Default::default()
            };
            if let Ok(page) = list_products(cx, &rel_filter) {
                for cand in page.products {
                    if cand.id != prod.id && related.len() < limit {
                        related.push(cand);
                    }
                }
            }
        }
    }
    if related.len() < limit {
        let backfill_filter = ProductFilter {
            status: Some("publish".into()),
            orderby,
            page: 1,
            per_page: limit + 4,
            ..Default::default()
        };
        if let Ok(page) = list_products(cx, &backfill_filter) {
            let exclude_id = anchor.as_ref().map(|p| p.id).unwrap_or(0);
            for cand in page.products {
                if cand.id != exclude_id
                    && !related.iter().any(|existing| existing.id == cand.id)
                    && related.len() < limit
                {
                    related.push(cand);
                }
            }
        }
    }
    if related.is_empty() {
        return String::new();
    }
    format!(
        "<style>{STORE_CSS}</style><section class=\"related products woocommerce wpc-embed\"><h2>Related products</h2>{}</section>",
        render_product_grid_with_columns(cx, &related, &settings, Some(columns))
    )
}

fn render_shop_messages_shortcode() -> String {
    format!(
        "<style>{STORE_CSS}</style><div class=\"woocommerce woocommerce-notices-wrapper wpc-notices-slot\" role=\"status\" aria-live=\"polite\"></div>"
    )
}

fn render_order_tracking_shortcode<C: PluginHost>(cx: &mut C) -> String {
    if ensure_schema(cx).is_err() {
        return String::new();
    }
    let settings = load_settings_arc(cx);
    format!(
        "<style>{STORE_CSS}</style><div class=\"woocommerce wpc-embed\">{}</div>",
        render_order_tracking_inner(cx, None, &settings)
    )
}

/// Render a clean, fast, theme-consistent responsive storefront page.
///
/// When `theme_wrapper_enabled` is true and an active block theme is present, injects the
/// real block-theme `<head>` styles before `STORE_CSS`, wraps `<main>` inside the theme's
/// header and footer with a compact store utility bar (no duplicate site header).
pub(crate) fn render_page_shell<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    title: &str,
    content_html: &str,
    req: &PluginFrontendRequest,
) -> PluginFrontendResponse {
    let (session_key, is_new) = resolve_session_key(cx, &req.cookies, req.header("cart-token"));
    let session = if is_new {
        CartSession::new(session_key)
    } else {
        load_session(cx, &session_key).unwrap_or_else(|_| CartSession::new(session_key))
    };
    let cart_count: i32 = session.items.iter().map(|i| i.quantity).sum();
    let cart_subtotal_cents: i64 = if session.items.is_empty() {
        0
    } else {
        compute_cart_totals_with_context(cx, &session, settings)
            .map(|b| b.totals.subtotal_cents)
            .unwrap_or(0)
    };
    let cart_subtotal_str = settings.format_price(cart_subtotal_cents);
    let store_name = &settings.store_name;
    let req_path = req.path.trim_end_matches('/');
    let is_shop = req_path == "/shop"
        || req_path.starts_with("/product/")
        || req_path.starts_with("/product-category/")
        || req_path.starts_with("/product-tag/");
    let is_account = req_path == "/my-account" || req_path.starts_with("/my-account/");

    let currency_switcher = if settings.multi_currency_enabled {
        let active_cur = crate::currencies::resolve_active_currency(
            cx,
            &req.cookies,
            req.get_str("currency").as_deref(),
            settings,
        );
        let list = crate::currencies::list_currencies(cx).unwrap_or_default();
        let mut s = String::from(
            "<select class=\"wpc-currency-select\" aria-label=\"Currency\" onchange=\"location.href='?set_currency='+encodeURIComponent(this.value)\">",
        );
        for c in list.into_iter().filter(|c| c.enabled) {
            let sel = if c.code.eq_ignore_ascii_case(&active_cur.code) {
                " selected"
            } else {
                ""
            };
            let _ = write!(
                s,
                "<option value=\"{}\"{sel}>{} ({})</option>",
                esc(&c.code),
                esc(&c.code),
                esc(&c.symbol)
            );
        }
        s.push_str("</select>");
        s
    } else {
        String::new()
    };

    let cart_svg = "<svg width=\"15\" height=\"15\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.85\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"M6 2 3 6v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V6l-3-4Z\"/><path d=\"M3 6h18\"/><path d=\"M16 10a4 4 0 0 1-8 0\"/></svg>";
    let mini_cart_pill = format!(
        "<a class=\"wpc-cart-pill\" href=\"/cart/\" aria-label=\"View cart ({cart_count} items, {sub})\">\
           <span class=\"wpc-cart-pill-icon\">{cart_svg}</span>\
           <span class=\"wpc-cart-pill-total wpc-num\">{sub}</span>\
           <span class=\"wpc-cart-pill-badge\">{cart_count}</span>\
         </a>",
        sub = esc(&cart_subtotal_str),
    );

    let theme_chrome = if settings.theme_wrapper_enabled {
        cx.host_theme_chrome()
    } else {
        None
    };

    let (body_class, theme_head_css, header_html, main_prefix, footer_html) = if let Some((
        head_css,
        th,
        tf,
    )) = theme_chrome
    {
        let shop_cls = if is_shop {
            "wpc-util-link active"
        } else {
            "wpc-util-link"
        };
        let acct_cls = if is_account {
            "wpc-util-link active"
        } else {
            "wpc-util-link"
        };
        let utility_bar = format!(
            "<div class=\"wpc-utility-bar\" role=\"navigation\" aria-label=\"Store Navigation\">\
                   <div class=\"wpc-utility-links\">\
                     <a class=\"{shop_cls}\" href=\"/shop/\">Shop</a>\
                     <span class=\"wpc-utility-dot\" aria-hidden=\"true\">&middot;</span>\
                     <a class=\"{acct_cls}\" href=\"/my-account/\">My Account</a>\
                   </div>\
                   <div class=\"wpc-utility-actions\">\
                     {currency_switcher}\
                     {mini_cart_pill}\
                   </div>\
                 </div>"
        );
        ("wpc-themed", head_css, th, utility_bar, tf)
    } else {
        let h = format!(
            "<header class=\"wpc-header\"><div class=\"wpc-wrap wpc-nav\">\
                   <a class=\"wpc-brand\" href=\"/\">{store}</a>\
                   <nav class=\"wpc-links\">\
                     <a class=\"{}\" href=\"/shop/\">Shop</a>\
                     <a class=\"{}\" href=\"/my-account/\">My Account</a>\
                     {currency_switcher}\
                     {mini_cart_pill}\
                   </nav>\
                 </div></header>",
            if is_shop { "active" } else { "" },
            if is_account { "active" } else { "" },
            store = esc(store_name),
        );
        let f = format!(
            "<footer class=\"wpc-footer\"><div class=\"wpc-wrap\">\
                   <span>&copy; {store}</span> &middot; <span>Powered by WPRS Commerce</span>\
                 </div></footer>",
            store = esc(store_name),
        );
        ("wpc-standalone", String::new(), h, String::new(), f)
    };

    let html = format!(
        "<!doctype html><html lang=\"en\"><head>\
         <meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title} &mdash; {store}</title>\
         {theme_head_css}\
         <style>{STORE_CSS}</style>\
         </head><body class=\"{body_class}\"><div class=\"wp-site-blocks\">\
         {header_html}\
         <main class=\"wpc-wrap wpc-main\">{main_prefix}{content_html}</main>\
         {footer_html}\
         </div></body></html>",
        title = esc(title),
        store = esc(store_name),
    );
    PluginFrontendResponse::html(200, html)
}

fn selected(current: &str, value: &str) -> &'static str {
    if current == value { " selected" } else { "" }
}

fn url_encode_simple(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Permit only safe `http://`, `https://`, or root-relative (`/path`) URLs.
/// Rejects `javascript:`, `data:`, `vbscript:`, protocol-relative `//`, and control characters.
pub fn safe_http_url(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://")
        || lower.starts_with("http://")
        || (trimmed.starts_with('/') && !trimmed.starts_with("//") && !trimmed.starts_with("/\\"))
    {
        Some(trimmed)
    } else {
        None
    }
}

pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

const STORE_CSS: &str = r#"
:root{
  --wpc-bg:#ffffff;
  --wpc-card:#ffffff;
  --wpc-surface:#f9f9f8;
  --wpc-studio:#f5f5f3;
  --wpc-ink:#111111;
  --wpc-ink-soft:#3c434a;
  --wpc-muted:#646970;
  --wpc-line:#e5e5e5;
  --wpc-line-soft:#eaeaea;
  --wpc-line-strong:#d4d4d8;
  --wpc-accent:#111111;
  --wpc-accent-hover:#2c2c2c;
  --wpc-wc:#7f54b3;
  --wpc-wc-hover:#6b429d;
  --wpc-wc-tint:#f5f0fa;
  --wpc-sale:#c81e1e;
  --wpc-ok:#2c7a2c;
  --wpc-err:#cc1818;
  --wpc-info:#3d9cd2;
  --wpc-star:#111111;
  --wpc-radius:6px;
  --wpc-radius-lg:8px;
  --card:var(--wpc-card);
  --ink:var(--wpc-ink);
  --muted:var(--wpc-muted);
  --line:var(--wpc-line);
  --accent:var(--wpc-accent);
  --sale:var(--wpc-sale);
  --radius:var(--wpc-radius);
}

/* Defensive block-theme nav rules so mobile drawer buttons never leak unstyled on desktop */
@media(min-width:600px){
  .wp-block-navigation__responsive-container-open:not(.always-shown){display:none!important}
  .wp-block-navigation__responsive-container:not(.hidden-by-default):not(.is-menu-open){display:block;width:100%;position:relative;z-index:auto;background-color:inherit}
  .wp-block-navigation__responsive-container:not(.hidden-by-default):not(.is-menu-open) .wp-block-navigation__responsive-container-close{display:none!important}
}

/* Standalone shell only — never clobber active block-theme body/header/footer */
body.wpc-standalone{margin:0;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Inter,sans-serif;background:#fafafa;color:var(--wpc-ink);line-height:1.6;-webkit-font-smoothing:antialiased}
body.wpc-standalone a{color:inherit;text-decoration:none}

.wpc-main,.wpc-embed,.wpc-header,.wpc-footer{box-sizing:border-box;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Inter,sans-serif;color:var(--wpc-ink);line-height:1.55}
.wpc-main *,.wpc-embed *,.wpc-header *,.wpc-footer *{box-sizing:border-box}
.wpc-main a,.wpc-embed a{color:inherit;text-decoration:none}
.wpc-wrap{max-width:1180px;margin:0 auto;padding:0 24px}
.wpc-num{font-variant-numeric:tabular-nums}

/* Standalone header/footer */
.wpc-header{background:var(--wpc-card);border-bottom:1px solid var(--wpc-line-soft);position:sticky;top:0;z-index:20}
.wpc-nav{display:flex;align-items:center;justify-content:space-between;height:62px;gap:16px}
.wpc-brand{font-weight:700;font-size:1.08rem;letter-spacing:-.02em;color:var(--wpc-ink);text-decoration:none}
.wpc-links{display:flex;align-items:center;gap:20px;font-size:.92rem}
.wpc-links a{color:var(--wpc-ink-soft);font-weight:500;text-decoration:none}
.wpc-links a:hover,.wpc-links a.active{color:var(--wpc-ink)}
.wpc-footer{border-top:1px solid var(--wpc-line-soft);padding:28px 0;color:var(--wpc-muted);font-size:.86rem;background:var(--wpc-card);margin-top:56px}

/* Refined, unobtrusive Store Utility Bar (WooCommerce 9.x + Twenty Twenty-Five) */
.wpc-main{padding:12px 24px 80px;min-height:68vh}
.wpc-utility-bar{display:flex;align-items:center;justify-content:space-between;gap:14px;padding:6px 0 11px;margin-bottom:24px;border-bottom:1px solid var(--wpc-line-soft);flex-wrap:wrap}
.wpc-utility-links{display:flex;align-items:center;gap:10px;font-size:.86rem}
.wpc-util-link{color:var(--wpc-muted);font-weight:500;padding:3px 0;border-bottom:1.5px solid transparent;transition:color .15s,border-color .15s}
.wpc-util-link:hover,.wpc-util-link.active{color:var(--wpc-ink)}
.wpc-util-link.active{border-bottom-color:var(--wpc-ink);font-weight:600}
.wpc-utility-dot{color:#d4d4d8}
.wpc-utility-actions{display:flex;align-items:center;gap:8px;margin-left:auto}
.wpc-currency-select{padding:5px 10px!important;border:1px solid var(--wpc-line)!important;border-radius:999px!important;background:#fff;color:var(--wpc-ink-soft);font-size:.8rem!important;font-family:inherit;cursor:pointer;line-height:1.2}
.wpc-cart-pill{display:inline-flex;align-items:center;gap:7px;background:#fff;color:var(--wpc-ink)!important;border:1px solid var(--wpc-line);padding:5px 7px 5px 11px;border-radius:999px;font-weight:600;font-size:.82rem;line-height:1;transition:border-color .15s,background .15s}
.wpc-cart-pill:hover{border-color:#9ca3af;background:#fafafa}
.wpc-cart-pill-icon{display:inline-flex;align-items:center;color:var(--wpc-ink)}
.wpc-cart-pill-total{color:var(--wpc-ink);font-weight:600}
.wpc-cart-pill-badge{display:inline-flex;align-items:center;justify-content:center;min-width:20px;height:20px;padding:0 6px;border-radius:999px;background:var(--wpc-ink);color:#fff;font-size:.72rem;font-weight:700;line-height:1}

/* Breadcrumbs & Headings */
.wpc-breadcrumbs{display:flex;flex-wrap:wrap;align-items:center;gap:4px;margin:0 0 14px;font-size:.82rem;color:var(--wpc-muted)}
.wpc-breadcrumbs a{color:var(--wpc-muted);transition:color .15s}
.wpc-breadcrumbs a:hover{color:var(--wpc-ink);text-decoration:underline}
.wpc-breadcrumbs [aria-current="page"]{color:var(--wpc-ink-soft);font-weight:500}
.wpc-breadcrumb-sep{color:#c4c7cc;margin:0 3px}
.wpc-page-title,.woocommerce-products-header__title{margin:0 0 22px;font-size:2rem;font-weight:700;letter-spacing:-.025em;line-height:1.2;color:var(--wpc-ink)}
.woocommerce-products-header{margin-bottom:14px}
.woocommerce-products-header__title{margin-bottom:6px}
.woocommerce-products-header .term-description p{margin:4px 0 0;color:var(--wpc-muted);max-width:65ch;font-size:.94rem}
.wpc-muted{color:var(--wpc-muted);font-size:.88rem}
.screen-reader-text{position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border:0}

/* Ordering Bar & Category Pills */
.woocommerce-ordering-bar{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:14px;margin-bottom:18px;padding-bottom:14px;border-bottom:1px solid var(--wpc-line-soft)}
.woocommerce-result-count{margin:0;font-size:.86rem;color:var(--wpc-muted)}
.woocommerce-ordering{display:flex;flex-wrap:wrap;align-items:center;gap:8px;margin:0}
.wpc-search-wrap{position:relative;display:inline-flex;align-items:center}
.wpc-search-icon{position:absolute;left:10px;color:var(--wpc-muted);pointer-events:none}
.wpc-search-wrap input[type="search"]{width:205px;padding-left:31px!important}
.wpc-pills{display:flex;gap:8px;flex-wrap:wrap;margin-bottom:26px}
.wpc-pill{display:inline-flex;align-items:center;gap:6px;padding:6px 13px;border-radius:999px;border:1px solid var(--wpc-line);background:#fff;font-size:.84rem;font-weight:500;color:var(--wpc-ink-soft);transition:all .15s}
.wpc-pill:hover{border-color:#9ca3af;color:var(--wpc-ink)}
.wpc-pill.active{background:var(--wpc-ink);color:#fff!important;border-color:var(--wpc-ink)}
.wpc-pill-count{font-size:.75rem;opacity:.7;font-variant-numeric:tabular-nums}

/* Unified Form Inputs — Zero Browser Defaults */
.wpc-main input[type="text"],
.wpc-main input[type="email"],
.wpc-main input[type="tel"],
.wpc-main input[type="password"],
.wpc-main input[type="search"],
.wpc-main input[type="number"],
.wpc-main select,
.wpc-main textarea,
.wpc-embed input[type="text"],
.wpc-embed input[type="email"],
.wpc-embed input[type="tel"],
.wpc-embed input[type="password"],
.wpc-embed input[type="search"],
.wpc-embed input[type="number"],
.wpc-embed select,
.wpc-embed textarea{
  padding:10px 12px;
  border:1px solid #d4d4d8;
  border-radius:4px;
  font:inherit;
  font-size:.92rem;
  background:#fff;
  color:var(--wpc-ink);
  transition:border-color .15s,box-shadow .15s;
}
.wpc-main input:focus,
.wpc-main select:focus,
.wpc-main textarea:focus,
.wpc-embed input:focus,
.wpc-embed select:focus,
.wpc-embed textarea:focus{
  outline:none;
  border-color:var(--wpc-ink);
  box-shadow:0 0 0 2px rgba(17,17,17,.12);
}
.wpc-field{display:flex;flex-direction:column;gap:5px;margin-bottom:14px;font-size:.85rem;font-weight:500;color:var(--wpc-ink-soft)}
.wpc-field input,.wpc-field select,.wpc-field textarea{width:100%}
.wpc-field .required{color:var(--wpc-err);text-decoration:none;border:none}
.wpc-field .optional{color:var(--wpc-muted);font-weight:400;font-size:.8rem}
.woocommerce-ordering input,.woocommerce-ordering select{padding:7px 11px;font-size:.85rem;border-color:var(--wpc-line)}

/* Buttons — WooCommerce 9.x crisp dark / subtle outline */
.wpc-btn{display:inline-flex;align-items:center;justify-content:center;gap:8px;padding:10px 18px;border-radius:4px;background:var(--wpc-accent);color:#fff!important;border:1px solid var(--wpc-accent);font:inherit;font-size:.88rem;font-weight:600;cursor:pointer;text-align:center;line-height:1.25;transition:background .15s,border-color .15s,color .15s}
.wpc-btn:hover{background:var(--wpc-accent-hover);border-color:var(--wpc-accent-hover)}
.wpc-btn-lg{padding:13px 22px;font-size:.94rem}
.wpc-btn-compact{padding:8px 14px;font-size:.84rem}
.wpc-btn-secondary{background:#fff;color:var(--wpc-ink)!important;border:1px solid var(--wpc-line-strong)}
.wpc-btn-secondary:hover{background:#f5f5f5;border-color:#9ca3af}
.wpc-btn-disabled{background:#efefef;border-color:#e5e5e5;color:#787c82!important;cursor:not-allowed}
.wpc-btn-full{display:flex;width:100%}
.wpc-btn-sm{display:inline-flex;align-items:center;justify-content:center;padding:6px 12px;border-radius:4px;border:1px solid var(--wpc-line-strong);background:#fff;color:var(--wpc-ink)!important;cursor:pointer;font:inherit;font-size:.82rem;font-weight:500;transition:background .15s,border-color .15s}
.wpc-btn-sm:hover{background:#f5f5f5;border-color:#9ca3af}
.wpc-link-btn{background:none;border:none;color:var(--wpc-err);cursor:pointer;font:inherit;font-size:.82rem;font-weight:500;padding:2px 4px;text-decoration:underline}

/* WooCommerce Notices */
.wpc-alert{padding:13px 16px;border-radius:4px;margin-bottom:20px;font-size:.9rem;line-height:1.5;border:1px solid var(--wpc-line);background:var(--wpc-surface);color:var(--wpc-ink)}
.wpc-alert.ok,.woocommerce-message{background:#f2faf4;border-color:#c6e5cc;border-left:3px solid var(--wpc-ok);color:#174e17}
.wpc-alert.err,.woocommerce-error{background:#fef4f4;border-color:#f5c6c6;border-left:3px solid var(--wpc-err);color:#8a1616}
.wpc-alert.info,.woocommerce-info{background:#f4f8fc;border-color:#c7def2;border-left:3px solid var(--wpc-info);color:#1c4f73}

/* Product Grid — Modern WooCommerce 9.x 3-col editorial cards */
.wpc-grid{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:28px 24px}
.wpc-grid[style*="--wpc-cols"]{grid-template-columns:repeat(var(--wpc-cols),minmax(0,1fr))}
.wpc-active-filters{display:flex;flex-wrap:wrap;align-items:center;gap:8px;margin-bottom:18px}
.wpc-filter-chip{display:inline-flex;align-items:center;padding:4px 10px;border-radius:999px;background:#f4f4f5;border:1px solid var(--wpc-line);font-size:.8rem;font-weight:500;color:var(--wpc-ink-soft)}
.wpc-filter-clear{font-size:.82rem;font-weight:600;color:var(--wpc-ink);text-decoration:underline;text-underline-offset:2px;margin-left:4px}
.wpc-cat-card a{display:flex;flex-direction:column;gap:8px}
.wpc-cat-placeholder{width:100%;height:100%;display:flex;align-items:center;justify-content:center;font-size:2.4rem;font-weight:700;color:var(--wpc-muted);background:var(--wpc-studio)}
.wpc-cat-title{margin:4px 0 0;font-size:15px;font-weight:600;color:var(--wpc-ink)}
.wpc-cat-count{background:none;color:var(--wpc-muted);font-weight:500}
.wpc-add-to-cart-inline{display:inline-flex;align-items:center;gap:12px;flex-wrap:wrap;margin:12px 0;padding:12px 14px;border:1px solid var(--wpc-line);border-radius:var(--wpc-radius);background:var(--wpc-card)}
.wpc-inline-price{font-size:.96rem;font-weight:600;font-variant-numeric:tabular-nums}
.wpc-inline-price del{color:var(--wpc-muted);font-weight:400;margin-right:6px}
.wpc-inline-price ins{text-decoration:none}
.wpc-tracking-card{max-width:680px}
.wpc-order-tracking-info{margin:0 0 18px;font-size:.95rem;color:var(--wpc-ink-soft);line-height:1.6}
.wpc-order-tracking-info mark{background:#f4f4f5;color:var(--wpc-ink);padding:2px 6px;border-radius:4px;font-weight:600}
.wpc-tracking-notes{list-style:decimal;margin:0;padding-left:20px;display:flex;flex-direction:column;gap:12px}
.wpc-tracking-notes .meta{margin:0 0 4px;font-size:.82rem}
.wpc-tracking-notes .description p{margin:0}
.wpc-prod-card{background:transparent;display:flex;flex-direction:column}
.wpc-prod-thumb{position:relative;display:block;aspect-ratio:1/1;background:var(--wpc-studio);border-radius:6px;overflow:hidden;border:1px solid var(--wpc-line-soft)}
.wpc-prod-thumb img,.wpc-prod-thumb svg.wpc-product-art{width:100%;height:100%;object-fit:cover;display:block;transition:transform .32s cubic-bezier(.22,1,.36,1)}
.wpc-prod-card:hover .wpc-prod-thumb img,.wpc-prod-card:hover .wpc-prod-thumb svg.wpc-product-art{transform:scale(1.03)}
.wpc-prod-body{padding:12px 2px 4px;display:flex;flex-direction:column;gap:5px;flex:1}
.wpc-prod-body h3{margin:0;font-size:15px;font-weight:600;line-height:1.35;color:var(--wpc-ink)}
.wpc-prod-body h3 a:hover{text-decoration:underline;text-underline-offset:3px}
.wpc-card-rating{display:flex;align-items:center;gap:4px;font-size:.8rem}
.wpc-prod-price{font-size:.94rem;color:var(--wpc-ink);margin-top:1px}
.wpc-prod-price del,.wpc-price-lg del{color:var(--wpc-muted);font-weight:400;margin-right:6px;text-decoration:line-through}
.wpc-prod-price strong,.wpc-prod-price ins,.wpc-price-lg ins{text-decoration:none;font-weight:600;color:var(--wpc-ink)}
.wpc-price-interval,.wpc-price-interval-sm{font-size:.82rem;font-weight:400;color:var(--wpc-muted)}
.wpc-prod-cta{margin-top:auto;padding-top:10px}
.wpc-prod-cta .wpc-btn{padding:9px 14px;font-size:.84rem}

/* Badges — Exact WooCommerce Blocks wc-block-components-product-sale-badge */
.wpc-badge{display:inline-flex;align-items:center;padding:3px 8px;border-radius:4px;font-size:.7rem;font-weight:600;letter-spacing:.04em;text-transform:uppercase;line-height:1.2}
.wc-block-components-product-sale-badge,.wpc-badge.sale,.onsale{background:#ffffff;color:#111111;border:1px solid #dcdcde;box-shadow:0 1px 2px rgba(0,0,0,.05)}
.wpc-badge.neutral{background:#f3f4f6;color:var(--wpc-ink-soft);border:1px solid var(--wpc-line)}
.wpc-badge.accent{background:var(--wpc-wc-tint);color:var(--wpc-wc);border:1px solid #e3d5f5}
.wpc-badge.float{position:absolute;top:10px;right:10px;z-index:2}

/* Stars */
.wpc-stars{display:inline-flex;align-items:center;letter-spacing:1px;font-size:.9rem}
.wpc-stars-on{color:var(--wpc-star)}
.wpc-stars-off{color:#d4d4d8}

/* Single Product — Exact WooCommerce 9.x 2-col layout */
.wpc-single{display:grid;grid-template-columns:1.05fr 1fr;gap:48px;align-items:start}
.wpc-gallery-stage{position:relative;border:1px solid var(--wpc-line-soft);border-radius:6px;overflow:hidden;background:var(--wpc-studio);aspect-ratio:1/1}
.wpc-gallery-stage img,.wpc-gallery-stage svg.wpc-product-art{width:100%;height:100%;object-fit:cover;display:block;transition:transform .3s ease}
.wpc-gallery-stage[data-studio-view="detail"] svg.wpc-product-art{transform:scale(1.28)}
.wpc-gallery-stage[data-studio-view="wide"] svg.wpc-product-art{transform:scale(0.86)}
.wpc-gallery-thumbs{display:flex;gap:10px;flex-wrap:wrap;margin-top:12px}
.wpc-thumb-btn{padding:0;width:76px;height:76px;border:1.5px solid var(--wpc-line);border-radius:6px;overflow:hidden;cursor:pointer;background:var(--wpc-studio);transition:border-color .15s,opacity .15s;opacity:.78}
.wpc-thumb-btn img,.wpc-thumb-btn svg.wpc-product-art{width:100%;height:100%;object-fit:cover;display:block}
.wpc-thumb-detail svg.wpc-product-art{transform:scale(1.32)}
.wpc-thumb-wide svg.wpc-product-art{transform:scale(0.82)}
.wpc-thumb-btn:hover,.wpc-thumb-btn.is-active{border-color:var(--wpc-ink);opacity:1}
.wpc-summary-badges{display:flex;gap:6px;margin-bottom:10px}
.wpc-summary .product_title{margin:0 0 10px;font-size:2rem;font-weight:700;letter-spacing:-.025em;line-height:1.18;color:var(--wpc-ink)}
.wpc-rating{display:flex;align-items:center;gap:8px;margin-bottom:12px;font-size:.86rem}
.woocommerce-review-link{color:var(--wpc-muted)}
.woocommerce-review-link:hover{color:var(--wpc-ink);text-decoration:underline}
.wpc-price-lg{font-size:1.55rem;margin:0 0 16px;line-height:1.2;font-variant-numeric:tabular-nums}
.wpc-price-lg ins{font-weight:700}
.wpc-lead{color:var(--wpc-ink-soft);margin:0 0 16px;font-size:.96rem;line-height:1.6}
.wpc-lead p{margin:0}
.wpc-stock-indicator{display:inline-flex;align-items:center;gap:7px;font-size:.86rem;font-weight:600;margin:0 0 18px}
.wpc-stock-dot{width:7px;height:7px;border-radius:50%;display:inline-block}
.wpc-stock-indicator.ok{color:#2c7a2c}
.wpc-stock-indicator.ok .wpc-stock-dot{background:#2c7a2c}
.wpc-stock-indicator.err{color:var(--wpc-err)}
.wpc-stock-indicator.err .wpc-stock-dot{background:var(--wpc-err)}
.wpc-buy-form{display:flex;flex-direction:column;gap:14px;margin:0 0 24px}
.wpc-buy-row{display:flex;gap:12px;align-items:stretch}
.wpc-qty-stepper{display:inline-flex;align-items:stretch;border:1px solid #d4d4d8;border-radius:4px;overflow:hidden;background:#fff}
.wpc-qty-btn{width:36px;background:#fff;border:none;color:var(--wpc-ink);font-size:1.05rem;font-weight:500;cursor:pointer;transition:background .15s}
.wpc-qty-btn:hover:not(:disabled){background:#f4f4f5}
.wpc-qty-btn:disabled{opacity:.35;cursor:not-allowed}
.wpc-qty-stepper .wpc-qty-field{width:46px;border:none!important;border-radius:0!important;text-align:center;padding:8px 2px;box-shadow:none!important;font-variant-numeric:tabular-nums;-moz-appearance:textfield}
.wpc-qty-stepper .wpc-qty-field::-webkit-outer-spin-button,.wpc-qty-stepper .wpc-qty-field::-webkit-inner-spin-button{-webkit-appearance:none;margin:0}
.wpc-qty-stepper-sm .wpc-qty-btn{width:30px;height:32px;font-size:.95rem}
.wpc-qty-stepper-sm .wpc-qty-field{width:38px;padding:4px 2px;font-size:.86rem}
.wpc-buy-row .single_add_to_cart_button{flex:1}
.wpc-grouped-form,.wpc-external-buy{margin:0 0 24px}
.wpc-grouped-table{margin-bottom:16px;border:1px solid var(--wpc-line);border-radius:var(--wpc-radius);overflow:hidden}
.wpc-grouped-table td{padding:11px 12px}
.wpc-grouped-thumb-cell{width:64px;padding-right:4px!important}
.wpc-grouped-thumb{display:block;width:48px;height:48px;border-radius:4px;overflow:hidden;border:1px solid var(--wpc-line-soft);background:var(--wpc-studio)}
.wpc-grouped-thumb-img{width:100%;height:100%;object-fit:cover;display:block}
.wpc-grouped-title{font-weight:600;color:var(--wpc-ink)}
.wpc-grouped-title:hover{text-decoration:underline;text-underline-offset:2px}
.wpc-grouped-stock{font-size:.78rem;margin-top:2px}
.wpc-grouped-stock.ok{color:var(--wpc-ok)}
.wpc-grouped-stock.err{color:var(--wpc-err)}
.wpc-grouped-price{white-space:nowrap;font-variant-numeric:tabular-nums}
.wpc-grouped-price del{color:var(--wpc-muted);margin-right:4px}
.wpc-grouped-price ins{text-decoration:none;font-weight:600}
.wpc-grouped-qty{width:118px;text-align:right}
.wpc-meta{border-top:1px solid var(--wpc-line-soft);padding-top:16px;font-size:.84rem;color:var(--wpc-muted);display:flex;flex-direction:column;gap:6px}
.wpc-meta strong{color:var(--wpc-ink-soft);font-weight:600}
.wpc-meta a{color:var(--wpc-ink);text-decoration:underline;text-underline-offset:2px}
.wpc-meta-tag{display:inline-block;padding:2px 8px;border-radius:4px;background:#f4f4f5;color:var(--wpc-ink-soft)!important;font-size:.78rem;margin-right:4px;text-decoration:none!important}
.wpc-meta-tag:hover{background:#e5e7eb;color:var(--wpc-ink)!important}

/* WooCommerce Product Tabs */
.wpc-tabs{margin-top:52px}
.wpc-tabs-nav{display:flex;flex-wrap:wrap;gap:6px;list-style:none;margin:0;padding:0;border-bottom:1px solid var(--wpc-line)}
.wpc-tab-btn{background:none;border:none;border-bottom:2px solid transparent;margin-bottom:-1px;padding:12px 18px;font:inherit;font-size:.92rem;font-weight:600;color:var(--wpc-muted);cursor:pointer;transition:color .15s,border-color .15s}
.wpc-tab-btn:hover{color:var(--wpc-ink)}
.wpc-tab-btn.is-active{color:var(--wpc-ink);border-bottom-color:var(--wpc-ink)}
.wpc-tab-panel{padding:28px 0 8px}
.wpc-tab-panel h2{margin:0 0 14px;font-size:1.2rem;font-weight:700}
.wpc-prose{max-width:72ch;color:var(--wpc-ink-soft);line-height:1.7}
.wpc-attr-table{width:100%;max-width:680px;border-collapse:collapse;border:1px solid var(--wpc-line);border-radius:var(--wpc-radius);overflow:hidden}
.wpc-attr-table th,.wpc-attr-table td{padding:11px 16px;border-bottom:1px solid var(--wpc-line);text-align:left;font-size:.9rem}
.wpc-attr-table tr:nth-child(even) th,.wpc-attr-table tr:nth-child(even) td{background:var(--wpc-surface)}
.wpc-attr-table th{width:200px;color:var(--wpc-ink);font-weight:600}
.wpc-reviews-list{display:flex;flex-direction:column;gap:14px;margin-bottom:28px}
.wpc-review{padding:16px 18px;border:1px solid var(--wpc-line);border-radius:var(--wpc-radius);background:var(--wpc-card)}
.wpc-review-head{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap;margin-bottom:8px}
.wpc-review-body{margin:0;color:var(--wpc-ink-soft)}
.wpc-review-form{max-width:600px;padding:24px;border:1px solid var(--wpc-line);border-radius:var(--wpc-radius-lg);background:var(--wpc-surface);display:flex;flex-direction:column;gap:4px}
.wpc-review-form h3{margin:0 0 4px;font-size:1.08rem}
.wpc-star-picker-row{display:flex;align-items:center;gap:14px;flex-wrap:wrap}
.wpc-star-picker{display:inline-flex;gap:2px}
.wpc-star-picker button{background:none;border:none;font-size:1.45rem;line-height:1;cursor:pointer;color:#d4d4d8;padding:2px;transition:color .12s}
.wpc-star-picker button.is-on,.wpc-star-picker button:hover{color:#f59e0b}
.wpc-star-picker-row select{width:auto;min-width:170px}

/* Sections, Cards, Tables */
.wpc-section{margin-top:52px;padding-top:32px;border-top:1px solid var(--wpc-line-soft)}
.wpc-section h2{margin:0 0 22px;font-size:1.3rem;font-weight:700;letter-spacing:-.015em}
.wpc-card{background:var(--wpc-card);border:1px solid var(--wpc-line);border-radius:var(--wpc-radius);padding:24px}
.wpc-card h2{margin:0 0 18px;font-size:1.15rem;font-weight:700;letter-spacing:-.01em}
.wpc-card h3{margin:0 0 12px;font-size:.98rem;font-weight:600}
.wpc-sticky-card{position:sticky;top:24px}
.wpc-table-wrap{overflow-x:auto;border:1px solid var(--wpc-line);border-radius:var(--wpc-radius);background:var(--wpc-card)}
.wpc-table{width:100%;border-collapse:collapse;background:var(--wpc-card)}
.wpc-table th,.wpc-table td{padding:14px 16px;text-align:left;border-bottom:1px solid var(--wpc-line-soft);vertical-align:middle;font-size:.9rem}
.wpc-table tbody tr:last-child td,.wpc-table tfoot tr:last-child th,.wpc-table tfoot tr:last-child td{border-bottom:none}
.wpc-table thead th{background:var(--wpc-surface);font-size:.74rem;font-weight:600;letter-spacing:.05em;text-transform:uppercase;color:var(--wpc-muted)}
.wpc-table tfoot th{font-weight:600;color:var(--wpc-ink-soft);background:var(--wpc-surface)}
.wpc-order-total-row th,.wpc-order-total-row td{font-size:1.05rem;border-top:1.5px solid var(--wpc-ink)}

/* Cart Page — Exact WooCommerce 9.x Cart Block (wc-block-cart) */
.wpc-cart-layout{display:grid;grid-template-columns:1fr 380px;gap:40px;align-items:start}
.wpc-cart-table{width:100%;border-collapse:collapse}
.wpc-cart-table thead th{padding:0 0 12px;border-bottom:1px solid var(--wpc-line);font-size:.73rem;font-weight:600;letter-spacing:.06em;text-transform:uppercase;color:var(--wpc-muted);text-align:left}
.wpc-cart-table tbody td{padding:20px 0;border-bottom:1px solid var(--wpc-line-soft);vertical-align:top}
.wpc-cart-prod{display:flex;align-items:flex-start;gap:16px}
.wpc-cart-thumb-link{flex-shrink:0;width:72px;height:72px;border-radius:4px;overflow:hidden;border:1px solid var(--wpc-line-soft);background:var(--wpc-studio);display:block}
.wpc-cart-thumb-media{width:100%;height:100%;object-fit:cover;display:block}
.wpc-cart-prod-info{display:flex;flex-direction:column;gap:4px;min-width:0}
.wpc-cart-prod-title{font-weight:600;font-size:.95rem;color:var(--wpc-ink);line-height:1.35}
.wpc-cart-prod-title:hover{text-decoration:underline;text-underline-offset:2px}
.wpc-cart-unit-price{font-size:.86rem;color:var(--wpc-ink-soft);font-variant-numeric:tabular-nums}
.wpc-cart-var{font-size:.8rem;color:var(--wpc-muted)}
.wpc-cart-item-controls{display:flex;flex-direction:column;align-items:flex-start;gap:6px;margin-top:8px}
.wpc-cart-qty-form{margin:0}
.wpc-remove-form{margin:0}
.wpc-remove-link{background:none;border:none;padding:0;font:inherit;font-size:.78rem;color:var(--wpc-muted);cursor:pointer;text-decoration:underline;text-underline-offset:2px}
.wpc-remove-link:hover{color:var(--wpc-err)}
.wpc-line-total{font-size:.96rem;font-weight:600;font-variant-numeric:tabular-nums;white-space:nowrap}
.wpc-inline-form{display:inline-flex;gap:8px;align-items:center}

/* Cart Totals & Checkout Order Summary Shared Card */
.wpc-totals-card{border:1px solid var(--wpc-line);border-radius:6px;padding:24px;background:#fff}
.wc-block-cart__totals-title{margin:0 0 14px!important;padding-bottom:12px;border-bottom:1px solid var(--wpc-line-soft);font-size:.76rem!important;font-weight:700!important;letter-spacing:.06em;text-transform:uppercase;color:var(--wpc-muted)}
.wpc-coupon-accordion{border-bottom:1px solid var(--wpc-line-soft);padding:10px 0}
.wpc-coupon-summary{display:flex;align-items:center;justify-content:space-between;cursor:pointer;list-style:none;font-size:.9rem;font-weight:500;color:var(--wpc-ink);padding:4px 0}
.wpc-coupon-summary::-webkit-details-marker{display:none}
.wpc-coupon-accordion[open] .wpc-chevron{transform:rotate(180deg)}
.wpc-chevron{transition:transform .18s ease;color:var(--wpc-muted);flex-shrink:0}
.wpc-coupon-panel{display:flex;gap:8px;margin-top:10px;padding-bottom:4px}
.wpc-coupon-field{flex:1;min-width:0;padding:8px 10px!important;font-size:.86rem!important}
.wpc-coupon-line{display:inline-flex;align-items:center;gap:6px;flex-wrap:wrap}
.wpc-coupon-pill{display:inline-flex;align-items:center;padding:2px 7px;border-radius:4px;background:#f4f4f5;border:1px solid var(--wpc-line);font-size:.74rem;font-weight:600;letter-spacing:.03em;color:var(--wpc-ink)}
.wpc-chip-rm{background:none;border:none;padding:0 2px;font:inherit;font-size:1rem;line-height:1;color:var(--wpc-muted);cursor:pointer}
.wpc-chip-rm:hover{color:var(--wpc-err)}

/* Rows & Totals */
.wpc-row{display:flex;justify-content:space-between;align-items:center;padding:11px 0;font-size:.9rem;border-bottom:1px solid var(--wpc-line-soft);gap:12px}
.wpc-row:last-of-type{border-bottom:none}
.wpc-row.total{border-top:1px solid var(--wpc-line);border-bottom:none;margin-top:6px;padding-top:14px;font-size:1.15rem;font-weight:700}
.wpc-discount-amt{color:var(--wpc-ok);font-weight:600}
.wpc-ship-box{border-bottom:1px solid var(--wpc-line-soft);padding:12px 0}
.wpc-ship-title{font-size:.76rem;font-weight:600;text-transform:uppercase;letter-spacing:.05em;color:var(--wpc-muted);margin-bottom:8px}
.wpc-ship-list{display:flex;flex-direction:column;gap:8px}
.wpc-radio{display:flex;gap:10px;align-items:center;padding:11px 13px;border:1px solid var(--wpc-line);border-radius:4px;margin:0;cursor:pointer;background:#fff;font-size:.9rem;transition:border-color .15s,background .15s}
.wpc-ship-box .wpc-radio{margin:6px 0}
.wpc-radio:hover{border-color:#9ca3af}
.wpc-radio.is-selected{border-color:var(--wpc-ink);background:#fafafa}
.wpc-radio input[type="radio"]{accent-color:var(--wpc-ink);margin:0}
.wpc-radio strong{margin-left:auto}

/* Checkout Page — Exact WooCommerce 9.x Checkout Block (wc-block-checkout) */
.wpc-checkout-layout{display:grid;grid-template-columns:1.2fr 0.85fr;gap:44px;align-items:start}
.wpc-co-step{display:grid;grid-template-columns:28px 1fr;gap:16px;padding-bottom:28px;margin-bottom:28px;border-bottom:1px solid var(--wpc-line-soft);position:relative}
.wpc-co-step-num{width:28px;height:28px;border-radius:999px;border:1.5px solid var(--wpc-ink);color:var(--wpc-ink);font-size:.8rem;font-weight:700;display:flex;align-items:center;justify-content:center;margin-top:1px;background:#fff}
.wpc-co-step-body{min-width:0}
.wpc-co-step-head{margin-bottom:16px}
.wpc-co-step-head h2{margin:0 0 4px;font-size:1.18rem;font-weight:700;letter-spacing:-.015em;color:var(--wpc-ink)}
.wpc-co-step-desc{margin:0;font-size:.85rem;color:var(--wpc-muted)}
.wpc-check-row{margin:14px 0 6px;padding-top:12px;border-top:1px solid var(--wpc-line-soft)}
.wpc-check-compact{border-top:none;padding-top:2px;margin:8px 0 0}
.wpc-checkbox-label{display:inline-flex;align-items:center;gap:8px;font-weight:500;font-size:.9rem;cursor:pointer;color:var(--wpc-ink)}
.wpc-checkbox-label input{accent-color:var(--wpc-ink);width:16px;height:16px;margin:0}
.wpc-sub-fields{margin-top:14px;padding-top:14px;border-top:1px dashed var(--wpc-line-strong)}
.wpc-sub-fields h3{margin:0 0 12px;font-size:.95rem;font-weight:600}
.wc_payment_methods{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:8px}
.wc_payment_method{border:1px solid var(--wpc-line);border-radius:4px;background:#fff;overflow:hidden;transition:border-color .15s}
.wc_payment_method.is-selected{border-color:var(--wpc-ink)}
.wpc-pm-label{display:flex;align-items:center;gap:10px;padding:13px 14px;cursor:pointer;font-weight:600;font-size:.92rem}
.wpc-pm-label input[type="radio"]{accent-color:var(--wpc-ink);margin:0}
.payment_box{padding:12px 14px 14px 38px;border-top:1px solid var(--wpc-line-soft);background:#fafafa;font-size:.85rem;color:var(--wpc-ink-soft);line-height:1.55}
.payment_box p{margin:0}
.payment_box .wpc-pm-inst{margin-top:6px;color:var(--wpc-muted)}
.wpc-stripe-box{margin-top:12px;padding:12px;border:1px solid var(--wpc-line);border-radius:4px;background:#fff}
.wpc-stripe-err{color:var(--wpc-err);font-size:.84rem;margin-top:6px}
.wpc-co-footer-actions{padding-left:44px}
.woocommerce-privacy-policy-text{font-size:.8rem;color:var(--wpc-muted);line-height:1.5;margin:16px 0 18px}
.woocommerce-privacy-policy-text p{margin:0}
.wpc-co-submit-row{display:flex;align-items:center;justify-content:space-between;gap:16px;flex-wrap:wrap}
.wpc-co-back-link{font-size:.88rem;color:var(--wpc-ink-soft);font-weight:500}
.wpc-co-back-link:hover{color:var(--wpc-ink);text-decoration:underline}
.wpc-co-place-btn{flex:1;min-width:200px}

/* Checkout Order Summary Items with 48x48 thumb + circular qty bubble */
.wpc-co-items-details{border-bottom:1px solid var(--wpc-line-soft);padding-bottom:10px}
.wpc-co-items-summary{display:flex;align-items:center;justify-content:space-between;cursor:pointer;list-style:none;font-size:.88rem;font-weight:600;color:var(--wpc-ink);padding:4px 0 10px}
.wpc-co-items-summary::-webkit-details-marker{display:none}
.wpc-co-items-details[open] .wpc-chevron{transform:rotate(180deg)}
.wpc-co-item-list{list-style:none;margin:0;padding:4px 0 0;display:flex;flex-direction:column;gap:14px}
.wpc-co-item{display:flex;align-items:flex-start;gap:12px}
.wpc-co-thumb-wrap{position:relative;flex-shrink:0;width:48px;height:48px}
.wpc-co-thumb{width:48px;height:48px;border-radius:4px;overflow:hidden;border:1px solid var(--wpc-line-soft);background:var(--wpc-studio)}
.wpc-co-thumb-media{width:100%;height:100%;object-fit:cover;display:block}
.wpc-co-qty-badge{position:absolute;top:-7px;right:-7px;min-width:20px;height:20px;padding:0 5px;border-radius:999px;background:#111111;color:#ffffff;border:2px solid #ffffff;font-size:11px;font-weight:700;display:inline-flex;align-items:center;justify-content:center;line-height:1;font-variant-numeric:tabular-nums}
.wpc-co-item-meta{flex:1;min-width:0}
.wpc-co-item-name{font-size:.88rem;font-weight:600;color:var(--wpc-ink);line-height:1.35}
.wpc-co-item-unit{font-size:.8rem;color:var(--wpc-muted);margin-top:1px;font-variant-numeric:tabular-nums}
.wpc-co-item-total{font-size:.88rem;font-weight:600;color:var(--wpc-ink);white-space:nowrap}

/* Order Received 4-Col Dashed Strip */
.woocommerce-order-overview{display:grid;grid-template-columns:repeat(4,1fr);list-style:none;margin:0 0 24px;padding:18px 20px;background:var(--wpc-card);border:1px solid var(--wpc-line);border-radius:var(--wpc-radius)}
.woocommerce-order-overview li{padding:4px 18px;border-right:1px dashed #cfd4dc;display:flex;flex-direction:column;gap:4px}
.woocommerce-order-overview li:first-child{padding-left:0}
.woocommerce-order-overview li:last-child{border-right:none;padding-right:0}
.woocommerce-order-overview li span{font-size:.72rem;text-transform:uppercase;letter-spacing:.06em;color:var(--wpc-muted);font-weight:600}
.woocommerce-order-overview li strong{font-size:.96rem;color:var(--wpc-ink)}
.wpc-receipt-head{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap}
.wpc-receipt-actions{display:flex;gap:12px;flex-wrap:wrap;margin-top:24px}
.wpc-address{font-style:normal;line-height:1.65;font-size:.9rem;color:var(--wpc-ink-soft)}

/* Grids, Empty, Pagination, WooCommerce Sentence-Case Status Pills */
.wpc-grid-2{display:grid;grid-template-columns:1fr 1fr;gap:14px}
.wpc-grid-3{display:grid;grid-template-columns:1fr 1fr 1fr;gap:12px}
.wpc-empty{background:var(--wpc-card);border:1px solid var(--wpc-line);border-radius:var(--wpc-radius);padding:48px 24px;text-align:center}
.wpc-empty h2,.wpc-empty h3{margin:0 0 8px}
.wpc-pagination{display:flex;gap:6px;margin-top:32px;justify-content:center}
.wpc-page{min-width:36px;height:36px;display:inline-flex;align-items:center;justify-content:center;padding:0 11px;border:1px solid var(--wpc-line);border-radius:4px;background:#fff;font-size:.88rem;font-weight:500}
.wpc-page:hover{border-color:#9ca3af}
.wpc-page.current{background:var(--wpc-ink);color:#fff!important;border-color:var(--wpc-ink)}
.wpc-status{display:inline-flex;align-items:center;padding:3px 10px;border-radius:4px;font-size:.78rem;font-weight:600;line-height:1.4;background:#e5e5e5;color:#555555;white-space:nowrap}
.wpc-status.st-processing,.wpc-status.st-active{background:#c6e1c6;color:#2c5e1a}
.wpc-status.st-completed,.wpc-status.st-trialing{background:#c8d7e1;color:#2e4453}
.wpc-status.st-on-hold,.wpc-status.st-pending-cancel{background:#f8dda7;color:#7a5309}
.wpc-status.st-pending,.wpc-status.st-refunded,.wpc-status.st-cancelled,.wpc-status.st-expired{background:#e5e5e5;color:#50575e}
.wpc-status.st-failed{background:#eba3a3;color:#761919}
.wpc-summary-totals{max-width:360px;margin-left:auto;margin-top:16px}

@media(max-width:960px){
  .wpc-grid,.wpc-grid[style*="--wpc-cols"]{grid-template-columns:repeat(2,minmax(0,1fr))}
  .wpc-cart-layout,.wpc-checkout-layout,.wpc-single{grid-template-columns:1fr}
  .wpc-sticky-card{position:static}
  .woocommerce-order-overview{grid-template-columns:repeat(2,1fr);gap:14px}
  .woocommerce-order-overview li{border-right:none;padding:0}
}
@media(max-width:600px){
  .wpc-wrap,.wpc-main{padding-left:16px;padding-right:16px}
  .wpc-grid,.wpc-grid[style*="--wpc-cols"],.wpc-grid-2,.wpc-grid-3,.woocommerce-order-overview{grid-template-columns:1fr}
  .wpc-co-step{grid-template-columns:1fr;gap:10px}
  .wpc-co-footer-actions{padding-left:0}
  .wpc-buy-row{flex-direction:column}
  .wpc-search-wrap input[type="search"]{width:100%}
}
"#;
