//! WooCommerce 11.3.1 Cart (`/cart/`) and Checkout (`/checkout/`) pages.
//!
//! By default, renders **Pure Rust SSR** Cart and Checkout with exact WooCommerce 11.3.1
//! visual parity (`cart.css` & `checkout.css`), zero React/Redux bundles, zero loading
//! skeletons, and a lightweight vanilla JS controller wired directly to `/wp-json/wc/store/v1/*`
//! with instant zero-debounce updates.
//!
//! Passing `?wc_blocks=1` opts into the legacy React Block Cart / Block Checkout bundles
//! (`cart-frontend.js` / `checkout-frontend.js`) for backwards-compatibility testing.

use crate::cart::{
    Address, CartSession, CartTotals, compute_cart_totals_with_context, load_session,
    resolve_session_key, session_cookie_header,
};
use crate::locale::{find_country, list_countries, states_for_country};
use crate::money::{CurrencyPosition, currency_info};
use crate::payments::{PaymentGatewayInfo, enabled_gateways_with_custom};
use crate::settings::CommerceSettings;
use crate::storefront::esc;
use crate::storefront_theme::{
    StorefrontPageKind, ThemeHydration, WC_ASSET_VERSION, WC_ASSETS_BASE, WC_PLACEHOLDER_IMAGE,
    js_encode_uri_component, render_in_active_theme_with_context, safe_inline_json,
};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use std::fmt::Write as _;
use std::sync::OnceLock;
use wprs_sdk::{PluginFrontendRequest, PluginFrontendResponse, PluginHost};

const TRASH_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\" aria-hidden=\"true\" focusable=\"false\"><path fill-rule=\"evenodd\" clip-rule=\"evenodd\" d=\"M12 5.5A2.25 2.25 0 0 0 9.878 7h4.244A2.251 2.251 0 0 0 12 5.5ZM12 4a3.751 3.751 0 0 0-3.675 3H5v1.5h1.27l.818 8.997a2.75 2.75 0 0 0 2.739 2.501h4.347a2.75 2.75 0 0 0 2.738-2.5L17.73 8.5H19V7h-3.325A3.751 3.751 0 0 0 12 4Zm4.224 4.5H7.776l.806 8.861a1.25 1.25 0 0 0 1.245 1.137h4.347a1.25 1.25 0 0 0 1.245-1.137l.805-8.861Z\"></path></svg>";

const CHEVRON_DOWN_SVG: &str = "<svg viewBox=\"0 0 24 24\" xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" aria-hidden=\"true\" class=\"wc-block-components-panel__button-icon\" focusable=\"false\"><path d=\"M17.5 11.6L12 16l-5.5-4.4.9-1.2L12 14l4.5-3.6 1 1.2z\"></path></svg>";

const SELECT_CHEVRON_SVG: &str = "<svg viewBox=\"0 0 24 24\" xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" class=\"wc-blocks-components-select__expand\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M17.5 11.6L12 16l-5.5-4.4.9-1.2L12 14l4.5-3.6 1 1.2z\"></path></svg>";

const CHECK_SVG: &str = "<svg class=\"wc-block-components-checkbox__mark\" aria-hidden=\"true\" viewBox=\"0 0 24 20\"><path d=\"M9 16.2L4.8 12l-1.4 1.4L9 19 21 7l-1.4-1.4L9 16.2z\"></path></svg>";

const CHIP_REMOVE_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"16\" height=\"16\" class=\"wc-block-components-chip__remove-icon\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M12 13.06l3.712 3.713 1.061-1.06L13.061 12l3.712-3.712-1.06-1.06L12 10.938 8.288 7.227l-1.061 1.06L10.939 12l-3.712 3.712 1.06 1.061L12 13.061z\"></path></svg>";

/// Render the Cart page (`/cart/`).
///
/// Uses Pure Rust SSR + lightweight Store API JS by default; falls back to legacy
/// React Blocks when `?wc_blocks=1` is present in the query string.
pub fn render_block_cart_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    settings: &CommerceSettings,
) -> PluginFrontendResponse {
    if req.param_str("wc_blocks").as_deref() == Some("1") {
        return render_legacy_react_cart_page(cx, req, settings);
    }
    render_ssr_cart_page(cx, req, settings)
}

/// Render the Checkout page (`/checkout/`).
///
/// Uses Pure Rust SSR + lightweight Store API JS by default; falls back to legacy
/// React Blocks when `?wc_blocks=1` is present in the query string.
pub fn render_block_checkout_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    settings: &CommerceSettings,
) -> PluginFrontendResponse {
    if req.param_str("wc_blocks").as_deref() == Some("1") {
        return render_legacy_react_checkout_page(cx, req, settings);
    }
    render_ssr_checkout_page(cx, req, settings)
}

// ---------------------------------------------------------------------------
// Pure Rust SSR Cart (`/cart/`)
// ---------------------------------------------------------------------------

fn render_ssr_cart_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    settings: &CommerceSettings,
) -> PluginFrontendResponse {
    let (session_key, is_new) = resolve_session_key(cx, &req.cookies, req.header("cart-token"));
    let session = if is_new {
        CartSession::new(session_key.clone())
    } else {
        load_session(cx, &session_key).unwrap_or_else(|_| CartSession::new(session_key.clone()))
    };

    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');
    let store_api_nonce = cx.host_create_nonce("wc_store_api");
    let cart_json = build_store_api_cart_payload(cx, &session, settings, site_base);
    let placeholder_url = format!("{site_base}{WC_PLACEHOLDER_IMAGE}");

    let extra_head = format!(
        "<link rel=\"stylesheet\" id=\"wc-blocks-style-cart-css\" href=\"{base}/client/blocks/cart.css?ver=wc-{ver}\" media=\"all\" />\n\
         {SSR_CART_CSS}",
        base = WC_ASSETS_BASE,
        ver = WC_ASSET_VERSION,
    );

    let main_html = render_ssr_cart_main(&cart_json, settings, site_base, &placeholder_url);

    let boot_data = json!({
        "siteBase": site_base,
        "nonce": store_api_nonce,
        "cartToken": session_key,
        "placeholderImg": placeholder_url,
        "cart": cart_json,
    });
    let extra_footer = format!(
        "<script id=\"wprs-ssr-cart-data\" type=\"application/json\">{data}</script>\n\
         <script id=\"wprs-ssr-cart-js\">{SSR_CART_JS}</script>",
        data = safe_inline_json(&boot_data),
    );

    let html = render_in_active_theme_with_context(
        cx,
        settings,
        StorefrontPageKind::Cart,
        "Cart",
        &[],
        &extra_head,
        &main_html,
        &extra_footer,
        ThemeHydration {
            session: Some(&session),
            cart_json: Some(&cart_json),
            products: Some(&[]),
        },
    );
    let mut resp = PluginFrontendResponse::html(200, html);
    if is_new {
        resp = resp.with_cookie(session_cookie_header(
            &session_key,
            site_base.starts_with("https://"),
        ));
    }
    resp
}

fn render_ssr_cart_main(
    cart_json: &JsonValue,
    settings: &CommerceSettings,
    site_base: &str,
    placeholder_url: &str,
) -> String {
    let items = cart_json["items"].as_array().map_or(&[][..], Vec::as_slice);
    let inner = if items.is_empty() {
        render_empty_cart_block(site_base)
    } else {
        let mut rows_html = String::with_capacity(items.len() * 1024);
        for item in items {
            rows_html.push_str(&render_cart_item_row(item, settings, placeholder_url));
        }
        let totals_html = render_cart_summary_totals(cart_json, settings);
        let total_cents = parse_json_cents(&cart_json["totals"]["total_price"]);
        let total_formatted = format_money_html(
            total_cents,
            settings,
            "wc-block-components-totals-footer-item-tax-value",
        );
        let coupon_panel = render_coupon_panel_html("wc-block-components-totals-coupon__input-0");

        format!(
            "<div class=\"wc-block-components-notices\" id=\"wprs-cart-inline-notices\"></div>\
             <div class=\"wc-block-components-sidebar-layout wc-block-cart wp-block-woocommerce-filled-cart-block alignwide is-large\">\
               <div class=\"wc-block-components-main wc-block-cart__main wp-block-woocommerce-cart-items-block\">\
                 <table class=\"wc-block-cart-items wp-block-woocommerce-cart-line-items-block\" tabindex=\"-1\">\
                   <caption class=\"screen-reader-text\"><h2>Products in cart</h2></caption>\
                   <thead>\
                     <tr class=\"wc-block-cart-items__header\">\
                       <th scope=\"col\" aria-hidden=\"true\" class=\"wc-block-cart-items__header-image\"><span>Product</span></th>\
                       <th scope=\"col\" class=\"wc-block-cart-items__header-product\"><span class=\"screen-reader-text\">Details</span></th>\
                       <th scope=\"col\" class=\"wc-block-cart-items__header-total\"><span>Total</span></th>\
                     </tr>\
                   </thead>\
                   <tbody id=\"wprs-cart-items-body\">{rows_html}</tbody>\
                 </table>\
               </div>\
               <div class=\"wc-block-components-sidebar wc-block-cart__sidebar wp-block-woocommerce-cart-totals-block\">\
                 <div class=\"wp-block-woocommerce-cart-order-summary-block\">\
                   <h2 class=\"wp-block-woocommerce-cart-order-summary-heading-block wc-block-cart__totals-title\">Cart totals</h2>\
                   <div class=\"wp-block-woocommerce-cart-order-summary-coupon-form-block wc-block-components-totals-wrapper\">{coupon_panel}</div>\
                   <div class=\"wp-block-woocommerce-cart-order-summary-totals-block\" id=\"wprs-cart-summary-totals\">{totals_html}</div>\
                   <div class=\"wc-block-components-totals-wrapper\">\
                     <div class=\"wc-block-components-totals-item wc-block-components-totals-footer-item\">\
                       <span class=\"wc-block-components-totals-item__label\">Estimated total</span>\
                       <div class=\"wc-block-components-totals-item__value\" id=\"wprs-cart-estimated-total\">{total_formatted}</div>\
                       <div class=\"wc-block-components-totals-item__description\"></div>\
                     </div>\
                   </div>\
                 </div>\
                 <div class=\"wc-block-cart__payment-options\"></div>\
                 <div class=\"wc-block-cart__submit wp-block-woocommerce-proceed-to-checkout-block\">\
                   <div class=\"wc-block-cart__submit-container\">\
                     <a href=\"{base}/checkout/\" class=\"wc-block-components-button wp-element-button wc-block-cart__submit-button contained\">\
                       <div class=\"wc-block-components-button__text\">Proceed to Checkout</div>\
                     </a>\
                   </div>\
                 </div>\
               </div>\
             </div>",
            base = esc(site_base),
        )
    };

    format!(
        "<div data-block-name=\"woocommerce/store-notices\" class=\"wc-block-store-notices woocommerce alignwide wp-block-woocommerce-store-notices\"><div class=\"woocommerce-notices-wrapper\" id=\"wprs-cart-notices\"></div></div>\n\
         <h1 class=\"alignwide wp-block-post-title\">Cart</h1>\n\
         <div class=\"entry-content alignwide wp-block-post-content is-layout-flow wp-block-post-content-is-layout-flow\">\n\
           <div data-block-name=\"woocommerce/cart\" class=\"wp-block-woocommerce-cart alignwide\" id=\"wprs-ssr-cart\">\n\
             {inner}\n\
           </div>\n\
         </div>"
    )
}

fn render_cart_item_row(
    item: &JsonValue,
    settings: &CommerceSettings,
    placeholder_url: &str,
) -> String {
    let key = item["key"].as_str().unwrap_or("");
    let name = item["name"].as_str().unwrap_or("");
    let permalink = item["permalink"].as_str().unwrap_or("#");
    let img_src = item["images"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|im| im["thumbnail"].as_str().or_else(|| im["src"].as_str()))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(placeholder_url);

    let qty = item["quantity"].as_i64().unwrap_or(1).max(1);
    let min_qty = item["quantity_limits"]["minimum"]
        .as_i64()
        .unwrap_or(1)
        .max(1);
    let max_qty = item["quantity_limits"]["maximum"]
        .as_i64()
        .unwrap_or(9999)
        .max(min_qty);

    let unit_cents = parse_json_cents(&item["prices"]["price"]);
    let reg_cents = parse_json_cents(&item["prices"]["regular_price"]).max(unit_cents);
    let line_subtotal = parse_json_cents(&item["totals"]["line_subtotal"]);
    let on_sale = reg_cents > unit_cents;

    let unit_price_html = if on_sale {
        let save_unit = reg_cents - unit_cents;
        format!(
            "<span class=\"price wc-block-components-product-price\">\
               <span class=\"screen-reader-text\">Previous price:</span>\
               <del class=\"wc-block-components-product-price__regular\">{reg}</del>\
               <span class=\"screen-reader-text\">Discounted price:</span>\
               <ins class=\"wc-block-components-product-price__value is-discounted\">{cur}</ins>\
             </span>\
             <div class=\"wc-block-components-product-badge wc-block-components-sale-badge\">Save {save}</div>",
            reg = format_money_html(reg_cents, settings, ""),
            cur = format_money_html(unit_cents, settings, ""),
            save = format_money_html(save_unit, settings, ""),
        )
    } else {
        format!(
            "<span class=\"price wc-block-components-product-price\">{cur}</span>",
            cur = format_money_html(
                unit_cents,
                settings,
                "wc-block-components-product-price__value"
            ),
        )
    };

    let line_total_html = if on_sale {
        let save_line = (reg_cents - unit_cents).saturating_mul(qty);
        format!(
            "<span class=\"price wc-block-components-product-price\">{tot}</span>\
             <div class=\"wc-block-components-product-badge wc-block-components-sale-badge\">Save {save}</div>",
            tot = format_money_html(
                line_subtotal,
                settings,
                "wc-block-components-product-price__value"
            ),
            save = format_money_html(save_line, settings, ""),
        )
    } else {
        format!(
            "<span class=\"price wc-block-components-product-price\">{tot}</span>",
            tot = format_money_html(
                line_subtotal,
                settings,
                "wc-block-components-product-price__value"
            ),
        )
    };

    let short_desc = item["short_description"].as_str().unwrap_or("");
    let desc_html = if short_desc.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<div class=\"wc-block-components-product-metadata__description\">{short_desc}</div>"
        )
    };

    let variation_html = render_variation_meta_html(item);
    let metadata_html = if desc_html.is_empty() && variation_html.is_empty() {
        String::new()
    } else {
        format!(
            "<div class=\"wc-block-components-product-metadata\">{desc_html}{variation_html}</div>"
        )
    };

    let minus_disabled = if qty <= min_qty { " disabled" } else { "" };
    let plus_disabled = if qty >= max_qty { " disabled" } else { "" };
    let key_esc = esc(key);
    let name_esc = esc(name);
    let link_esc = esc(permalink);

    format!(
        "<tr role=\"row\" data-key=\"{key_esc}\" data-cart-item-key=\"{key_esc}\" class=\"wc-block-cart-items__row\" tabindex=\"-1\">\
           <td class=\"wc-block-cart-item__image\" aria-hidden=\"true\">\
             <a href=\"{link_esc}\" tabindex=\"-1\"><img src=\"{img}\" alt=\"\" width=\"80\" height=\"80\" onerror=\"this.onerror=null;this.src='{ph}'\"></a>\
           </td>\
           <td role=\"rowheader\" aria-label=\"{name_esc}\" class=\"wc-block-cart-item__product\">\
             <div class=\"wc-block-cart-item__wrap\">\
               <a class=\"wc-block-components-product-name\" href=\"{link_esc}\">{name_esc}</a>\
               <div class=\"wc-block-cart-item__prices\">{unit_price_html}</div>\
               {metadata_html}\
               <div class=\"wc-block-cart-item__quantity\">\
                 <div class=\"wc-block-components-quantity-selector\">\
                   <button type=\"button\" aria-label=\"Reduce quantity of {name_esc}\" class=\"wc-block-components-quantity-selector__button wc-block-components-quantity-selector__button--minus\"{minus_disabled}>\u{2212}</button>\
                   <input class=\"wc-block-components-quantity-selector__input\" type=\"number\" step=\"1\" min=\"{min_qty}\" max=\"{max_qty}\" aria-label=\"Quantity of {name_esc} in your cart.\" value=\"{qty}\">\
                   <button type=\"button\" aria-label=\"Increase quantity of {name_esc}\" class=\"wc-block-components-quantity-selector__button wc-block-components-quantity-selector__button--plus\"{plus_disabled}>+</button>\
                 </div>\
                 <button type=\"button\" class=\"wc-block-cart-item__remove-link\" aria-label=\"Remove {name_esc} from cart\">{TRASH_SVG}</button>\
               </div>\
             </div>\
           </td>\
           <td class=\"wc-block-cart-item__total\">\
             <div class=\"wc-block-cart-item__total-price-and-sale-badge-wrapper\">{line_total_html}</div>\
           </td>\
         </tr>",
        img = esc(img_src),
        ph = esc(placeholder_url),
    )
}

fn render_cart_summary_totals(cart_json: &JsonValue, settings: &CommerceSettings) -> String {
    let totals = &cart_json["totals"];
    let subtotal_cents = parse_json_cents(&totals["total_items"]);
    let discount_cents = parse_json_cents(&totals["total_discount"]);
    let tax_cents = parse_json_cents(&totals["total_tax"]);
    let coupons = cart_json["coupons"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let shipping_rates = extract_first_package_rates(cart_json);
    let has_shipping = !shipping_rates.is_empty();
    let has_discount = discount_cents > 0 || !coupons.is_empty();
    let has_tax = tax_cents > 0;

    let mut out = String::new();

    if has_discount || has_shipping || has_tax {
        let _ = write!(
            out,
            "<div class=\"wp-block-woocommerce-cart-order-summary-subtotal-block wc-block-components-totals-wrapper\">\
               <div class=\"wc-block-components-totals-item\">\
                 <span class=\"wc-block-components-totals-item__label\">Subtotal</span>\
                 {val}\
                 <div class=\"wc-block-components-totals-item__description\"></div>\
               </div>\
             </div>",
            val = format_money_html(
                subtotal_cents,
                settings,
                "wc-block-components-totals-item__value"
            ),
        );
    }

    if has_discount {
        let chips = render_coupon_chips_html(coupons);
        let disc_val = if discount_cents > 0 {
            format_money_html(
                -discount_cents,
                settings,
                "wc-block-components-totals-item__value",
            )
        } else {
            format_money_html(0, settings, "wc-block-components-totals-item__value")
        };
        let _ = write!(
            out,
            "<div class=\"wp-block-woocommerce-cart-order-summary-discount-block wc-block-components-totals-wrapper\">\
               <div class=\"wc-block-components-totals-item wc-block-components-totals-discount\">\
                 <span class=\"wc-block-components-totals-item__label\">Discount</span>\
                 {disc_val}\
                 <div class=\"wc-block-components-totals-item__description\">{chips}</div>\
               </div>\
             </div>"
        );
    }

    if has_shipping {
        let chosen = shipping_rates
            .iter()
            .find(|r| r["selected"].as_bool() == Some(true))
            .unwrap_or(&shipping_rates[0]);
        let chosen_price = parse_json_cents(&chosen["price"]);
        let chosen_name = chosen["name"].as_str().unwrap_or("Shipping");
        let chosen_val = if chosen_price == 0 {
            "<span class=\"wc-block-components-totals-item__value\"><strong>FREE</strong></span>"
                .to_owned()
        } else {
            format_money_html(
                chosen_price,
                settings,
                "wc-block-components-totals-item__value",
            )
        };

        let mut radios_html = String::new();
        if shipping_rates.len() > 1 {
            radios_html.push_str("<div class=\"wc-block-components-totals-shipping__options wprs-cart-shipping-radios\">");
            for (i, rate) in shipping_rates.iter().enumerate() {
                let rid = rate["rate_id"].as_str().unwrap_or("");
                let rname = rate["name"].as_str().unwrap_or("");
                let rprice = parse_json_cents(&rate["price"]);
                let is_sel = rate["selected"].as_bool() == Some(true)
                    || (i == 0
                        && !shipping_rates
                            .iter()
                            .any(|x| x["selected"].as_bool() == Some(true)));
                let checked = if is_sel { " checked" } else { "" };
                let rprice_str = if rprice == 0 {
                    "FREE".to_owned()
                } else {
                    format_money_html(rprice, settings, "")
                };
                let _ = write!(
                    radios_html,
                    "<label class=\"wprs-cart-ship-opt\">\
                       <input type=\"radio\" name=\"wprs-cart-shipping\" value=\"{rid}\"{checked}>\
                       <span class=\"wprs-cart-ship-opt__name\">{rname}</span>\
                       <span class=\"wprs-cart-ship-opt__price\">{rprice_str}</span>\
                     </label>",
                    rid = esc(rid),
                    rname = esc(rname),
                );
            }
            radios_html.push_str("</div>");
        }

        let _ = write!(
            out,
            "<div class=\"wp-block-woocommerce-cart-order-summary-shipping-block wc-block-components-totals-wrapper\">\
               <div class=\"wc-block-components-totals-shipping\">\
                 <div class=\"wc-block-components-totals-item\">\
                   <span class=\"wc-block-components-totals-item__label\">Shipping</span>\
                   {chosen_val}\
                   <div class=\"wc-block-components-totals-item__description\">\
                     <span class=\"wc-block-components-shipping-rates-control__package-name\">{name}</span>\
                     {radios_html}\
                   </div>\
                 </div>\
               </div>\
             </div>",
            name = esc(chosen_name),
        );
    }

    if has_tax {
        let tax_label = totals["tax_lines"]
            .as_array()
            .filter(|a| a.len() == 1)
            .and_then(|a| a[0]["name"].as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Taxes");
        let _ = write!(
            out,
            "<div class=\"wp-block-woocommerce-cart-order-summary-taxes-block wc-block-components-totals-wrapper\">\
               <div class=\"wc-block-components-totals-item wc-block-components-totals-taxes\">\
                 <span class=\"wc-block-components-totals-item__label\">{label}</span>\
                 {val}\
                 <div class=\"wc-block-components-totals-item__description\"></div>\
               </div>\
             </div>",
            label = esc(tax_label),
            val = format_money_html(
                tax_cents,
                settings,
                "wc-block-components-totals-item__value"
            ),
        );
    }

    out
}

// ---------------------------------------------------------------------------
// Pure Rust SSR Checkout (`/checkout/`)
// ---------------------------------------------------------------------------

fn render_ssr_checkout_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    settings: &CommerceSettings,
) -> PluginFrontendResponse {
    let (session_key, is_new) = resolve_session_key(cx, &req.cookies, req.header("cart-token"));
    let session = if is_new {
        CartSession::new(session_key.clone())
    } else {
        load_session(cx, &session_key).unwrap_or_else(|_| CartSession::new(session_key.clone()))
    };

    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');
    let store_api_nonce = cx.host_create_nonce("wc_store_api");
    let cart_json = build_store_api_cart_payload(cx, &session, settings, site_base);
    let gateways = enabled_gateways_with_custom(cx, settings);
    let is_guest = cx.host_current_user_id() == 0;
    let placeholder_url = format!("{site_base}{WC_PLACEHOLDER_IMAGE}");

    let extra_head = format!(
        "<link rel=\"stylesheet\" id=\"wc-blocks-style-checkout-css\" href=\"{base}/client/blocks/checkout.css?ver=wc-{ver}\" media=\"all\" />\n\
         {SSR_CHECKOUT_CSS}",
        base = WC_ASSETS_BASE,
        ver = WC_ASSET_VERSION,
    );

    let after_notes_html = match wprs_sdk::hooks::apply_filters_dynamic(
        cx,
        "woocommerce_after_order_notes_html",
        wprs_php::Value::String(Vec::new()),
        &[],
    ) {
        wprs_php::Value::String(b) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    };

    let main_html = {
        let base_html = render_ssr_checkout_main(
            &cart_json,
            &gateways,
            settings,
            site_base,
            &placeholder_url,
            is_guest,
        );
        if after_notes_html.is_empty() {
            base_html
        } else {
            let marker = "<div class=\"wc-block-checkout__terms ";
            if let Some(pos) = base_html.find(marker) {
                format!(
                    "{}{}{}",
                    &base_html[..pos],
                    after_notes_html,
                    &base_html[pos..]
                )
            } else {
                format!("{base_html}{after_notes_html}")
            }
        }
    };

    let needs_shipping = cart_json["needs_shipping"].as_bool().unwrap_or(false);
    let boot_data_json = format!(
        "{{\"siteBase\":{site_base},\"nonce\":{nonce},\"cartToken\":{cart_token},\"placeholderImg\":{placeholder},\"needsShipping\":{needs_shipping},\"statesMap\":{states},\"postcodeLabels\":{postcodes},\"cart\":{cart}}}",
        site_base = safe_inline_json(&json!(site_base)),
        nonce = safe_inline_json(&json!(store_api_nonce)),
        cart_token = safe_inline_json(&json!(session_key)),
        placeholder = safe_inline_json(&json!(placeholder_url)),
        states = cached_locale_states_safe_json(),
        postcodes = cached_locale_postcode_labels_safe_json(),
        cart = safe_inline_json(&cart_json),
    );
    let extra_footer = format!(
        "<script id=\"wprs-ssr-checkout-data\" type=\"application/json\">{boot_data_json}</script>\n\
         <script id=\"wprs-ssr-checkout-js\">{SSR_CHECKOUT_JS}</script>",
    );

    let html = render_in_active_theme_with_context(
        cx,
        settings,
        StorefrontPageKind::Checkout,
        "Checkout",
        &[],
        &extra_head,
        &main_html,
        &extra_footer,
        ThemeHydration {
            session: Some(&session),
            cart_json: Some(&cart_json),
            products: Some(&[]),
        },
    );
    let mut resp = PluginFrontendResponse::html(200, html);
    if is_new {
        resp = resp.with_cookie(session_cookie_header(
            &session_key,
            site_base.starts_with("https://"),
        ));
    }
    resp
}

fn render_ssr_checkout_main(
    cart_json: &JsonValue,
    gateways: &[PaymentGatewayInfo],
    settings: &CommerceSettings,
    site_base: &str,
    placeholder_url: &str,
    is_guest: bool,
) -> String {
    let items = cart_json["items"].as_array().map_or(&[][..], Vec::as_slice);
    let inner = if items.is_empty() {
        render_empty_cart_block(site_base)
    } else {
        let needs_shipping = cart_json["needs_shipping"].as_bool().unwrap_or(false);
        let needs_payment = cart_json["needs_payment"].as_bool().unwrap_or(true);
        let billing_addr = &cart_json["billing_address"];
        let shipping_addr = &cart_json["shipping_address"];
        let email = billing_addr["email"].as_str().unwrap_or("");
        let email_active = if email.is_empty() { "" } else { " is-active" };
        let guest_notice = if is_guest {
            "<p id=\"wc-guest-checkout-notice\" class=\"wc-block-checkout__guest-checkout-notice\">You are currently checking out as a guest.</p>"
        } else {
            ""
        };

        let shipping_fieldset = if needs_shipping {
            let fields = render_address_fields_html("shipping", shipping_addr, settings);
            format!(
                "<fieldset class=\"wc-block-checkout__shipping-fields wp-block-woocommerce-checkout-shipping-address-block wc-block-components-checkout-step\" id=\"shipping-fields\">\
                   <legend class=\"screen-reader-text\">Shipping address</legend>\
                   <div class=\"wc-block-components-checkout-step__heading-container\">\
                     <div class=\"wc-block-components-checkout-step__heading\">\
                       <h2 class=\"wc-block-components-title wc-block-components-checkout-step__title\">Shipping address</h2>\
                     </div>\
                   </div>\
                   <div class=\"wc-block-components-checkout-step__content\">\
                     <div class=\"wc-block-components-address-address-wrapper is-editing\">\
                       <div class=\"wc-block-components-address-form-wrapper\">\
                         <div id=\"shipping\" class=\"wc-block-components-address-form\">{fields}</div>\
                       </div>\
                     </div>\
                     <div class=\"wc-block-checkout__use-address-for-billing\">\
                       <div class=\"wc-block-components-checkbox\">\
                         <label for=\"use-same-billing\">\
                           <input id=\"use-same-billing\" class=\"wc-block-components-checkbox__input\" type=\"checkbox\" checked>\
                           {CHECK_SVG}\
                           <span class=\"wc-block-components-checkbox__label\">Use same address for billing</span>\
                         </label>\
                       </div>\
                     </div>\
                   </div>\
                 </fieldset>"
            )
        } else {
            String::new()
        };

        let billing_hidden = if needs_shipping { " hidden" } else { "" };
        let billing_fields_inner = render_address_fields_html("billing", billing_addr, settings);
        let billing_fieldset = format!(
            "<fieldset class=\"wc-block-checkout__billing-fields wp-block-woocommerce-checkout-billing-address-block wc-block-components-checkout-step\" id=\"billing-fields\"{billing_hidden}>\
               <legend class=\"screen-reader-text\">Billing address</legend>\
               <div class=\"wc-block-components-checkout-step__heading-container\">\
                 <div class=\"wc-block-components-checkout-step__heading\">\
                   <h2 class=\"wc-block-components-title wc-block-components-checkout-step__title\">Billing address</h2>\
                 </div>\
               </div>\
               <div class=\"wc-block-components-checkout-step__content\">\
                 <div class=\"wc-block-components-address-address-wrapper is-editing\">\
                   <div class=\"wc-block-components-address-form-wrapper\">\
                     <div id=\"billing\" class=\"wc-block-components-address-form\">{billing_fields_inner}</div>\
                   </div>\
                 </div>\
               </div>\
             </fieldset>"
        );

        let shipping_options_fieldset = if needs_shipping {
            let rates = extract_first_package_rates(cart_json);
            let hidden = if rates.is_empty() { " hidden" } else { "" };
            let radios = render_checkout_shipping_options_html(cart_json, settings);
            format!(
                "<fieldset class=\"wc-block-checkout__shipping-option wp-block-woocommerce-checkout-shipping-methods-block wc-block-components-checkout-step\" id=\"shipping-option\"{hidden}>\
                   <legend class=\"screen-reader-text\">Shipping options</legend>\
                   <div class=\"wc-block-components-checkout-step__heading-container\">\
                     <div class=\"wc-block-components-checkout-step__heading\">\
                       <h2 class=\"wc-block-components-title wc-block-components-checkout-step__title\">Shipping options</h2>\
                     </div>\
                   </div>\
                   <div class=\"wc-block-components-checkout-step__content\" id=\"wprs-checkout-shipping-options\">{radios}</div>\
                 </fieldset>"
            )
        } else {
            String::new()
        };

        let payment_hidden = if needs_payment { "" } else { " hidden" };
        let payment_inner = render_checkout_payment_options_html(gateways);
        let payment_fieldset = format!(
            "<fieldset class=\"wc-block-checkout__payment-method wp-block-woocommerce-checkout-payment-block wc-block-components-checkout-step\" id=\"payment-method\"{payment_hidden}>\
               <legend class=\"screen-reader-text\">Payment options</legend>\
               <div class=\"wc-block-components-checkout-step__heading-container\">\
                 <div class=\"wc-block-components-checkout-step__heading\">\
                   <h2 class=\"wc-block-components-title wc-block-components-checkout-step__title\">Payment options</h2>\
                 </div>\
               </div>\
               <div class=\"wc-block-components-checkout-step__content\">{payment_inner}</div>\
             </fieldset>"
        );

        let summary_items =
            render_checkout_order_summary_items_html(cart_json, settings, placeholder_url);
        let coupon_panel =
            render_coupon_panel_html("wc-block-components-totals-coupon__input-checkout");
        let summary_totals = render_checkout_summary_totals_html(cart_json, settings);
        let total_cents = parse_json_cents(&cart_json["totals"]["total_price"]);
        let total_formatted = format_money_html(
            total_cents,
            settings,
            "wc-block-components-totals-footer-item-tax-value",
        );
        let title_total_formatted = format_money_html(
            total_cents,
            settings,
            "wc-block-components-checkout-order-summary__title-price",
        );

        format!(
            "<div class=\"wc-block-components-notices\" id=\"wprs-checkout-inline-notices\"></div>\
             <div class=\"wc-block-components-sidebar-layout wc-block-checkout alignwide is-large\">\
               <div class=\"wc-block-components-main wc-block-checkout__main wp-block-woocommerce-checkout-fields-block\">\
                 <form aria-label=\"Checkout\" class=\"wc-block-components-form wc-block-checkout__form\" id=\"wprs-checkout-form\" novalidate>\
                   <fieldset class=\"wc-block-checkout__contact-fields wp-block-woocommerce-checkout-contact-information-block wc-block-components-checkout-step\" id=\"contact-fields\">\
                     <legend class=\"screen-reader-text\">Contact information</legend>\
                     <div class=\"wc-block-components-checkout-step__heading-container\">\
                       <div class=\"wc-block-components-checkout-step__heading\">\
                         <h2 class=\"wc-block-components-title wc-block-components-checkout-step__title\">Contact information</h2>\
                       </div>\
                     </div>\
                     <div class=\"wc-block-components-checkout-step__content\">\
                       <div id=\"contact\" class=\"wc-block-components-address-form\">\
                         <div class=\"wc-block-components-text-input wc-block-components-address-form__email{email_active}\">\
                           <input type=\"email\" id=\"email\" autocapitalize=\"none\" autocomplete=\"email\" aria-label=\"Email address\" aria-describedby=\"wc-guest-checkout-notice\" required aria-invalid=\"false\" name=\"contact_email\" value=\"{email_esc}\">\
                           <label for=\"email\">Email address</label>\
                         </div>\
                         {guest_notice}\
                       </div>\
                     </div>\
                   </fieldset>\
                   {shipping_fieldset}\
                   {billing_fieldset}\
                   {shipping_options_fieldset}\
                   {payment_fieldset}\
                   <div class=\"wc-block-checkout__order-notes wp-block-woocommerce-checkout-order-note-block wc-block-components-checkout-step\" id=\"order-notes-step\">\
                     <div class=\"wc-block-components-checkout-step__content\">\
                       <div class=\"wc-block-checkout__add-note\">\
                         <div class=\"wc-block-components-checkbox\">\
                           <label for=\"wprs-order-note-toggle\">\
                             <input id=\"wprs-order-note-toggle\" class=\"wc-block-components-checkbox__input\" type=\"checkbox\" aria-invalid=\"false\">\
                             {CHECK_SVG}\
                             <span class=\"wc-block-components-checkbox__label\">Add a note to your order</span>\
                           </label>\
                         </div>\
                         <div class=\"wprs-order-note-box\" id=\"wprs-order-note-box\" hidden>\
                           <textarea id=\"order-notes\" name=\"order_notes\" class=\"wc-block-components-textarea\" rows=\"3\" placeholder=\"Notes about your order, e.g. special notes for delivery.\"></textarea>\
                         </div>\
                       </div>\
                     </div>\
                   </div>\
                   <div class=\"wc-block-checkout__terms wc-block-checkout__terms--with-separator wp-block-woocommerce-checkout-terms-block\">\
                     <span class=\"wc-block-components-checkbox__label\">By proceeding with your purchase you agree to our Terms and Conditions and Privacy Policy</span>\
                   </div>\
                   <div class=\"wc-block-checkout__actions wp-block-woocommerce-checkout-actions-block\">\
                     <div class=\"wc-block-checkout__actions_row wc-block-checkout__actions_row--justify-flex-end\">\
                       <button class=\"wc-block-components-button wp-element-button wc-block-components-checkout-place-order-button wc-block-components-checkout-place-order-button--full-width contained\" type=\"submit\" id=\"wprs-place-order-btn\">\
                         <div class=\"wc-block-components-button__text\">\
                           <div class=\"wc-block-components-checkout-place-order-button__text\">Place Order</div>\
                         </div>\
                       </button>\
                     </div>\
                   </div>\
                 </form>\
               </div>\
               <div class=\"wc-block-components-sidebar wc-block-checkout__sidebar wp-block-woocommerce-checkout-totals-block is-sticky is-large\">\
                 <div class=\"wp-block-woocommerce-checkout-order-summary-block\">\
                   <div class=\"wc-block-components-checkout-order-summary__title\" data-wprs-summary-toggle>\
                     <p class=\"wc-block-components-checkout-order-summary__title-text\" role=\"heading\" aria-level=\"2\">Order summary</p>\
                     <span id=\"wprs-co-title-price\">{title_total_formatted}</span>\
                     <span class=\"wc-block-components-checkout-order-summary__title-icon\">{CHEVRON_DOWN_SVG}</span>\
                   </div>\
                   <div class=\"wc-block-components-checkout-order-summary__content\" data-wprs-summary-content>\
                     <div class=\"wc-block-components-checkout-order-summary__content-container\">\
                       <div class=\"wp-block-woocommerce-checkout-order-summary-cart-items-block wc-block-components-totals-wrapper\">\
                         <div class=\"wc-block-components-order-summary is-large\">\
                           <div class=\"wc-block-components-order-summary__content\" id=\"wprs-co-items\">{summary_items}</div>\
                         </div>\
                       </div>\
                       <div class=\"wp-block-woocommerce-checkout-order-summary-coupon-form-block wc-block-components-totals-wrapper\">{coupon_panel}</div>\
                       <div data-block-name=\"woocommerce/checkout-order-summary-totals-block\" class=\"wp-block-woocommerce-checkout-order-summary-totals-block\" id=\"wprs-co-summary-totals\">{summary_totals}</div>\
                       <div class=\"wc-block-components-totals-wrapper\">\
                         <div class=\"wc-block-components-totals-item wc-block-components-totals-footer-item\">\
                           <span class=\"wc-block-components-totals-item__label\">Total</span>\
                           <div class=\"wc-block-components-totals-item__value\" id=\"wprs-co-total\">{total_formatted}</div>\
                           <div class=\"wc-block-components-totals-item__description\"></div>\
                         </div>\
                       </div>\
                     </div>\
                   </div>\
                 </div>\
               </div>\
             </div>",
            email_esc = esc(email),
        )
    };

    format!(
        "<div data-block-name=\"woocommerce/store-notices\" class=\"wc-block-store-notices woocommerce alignwide wp-block-woocommerce-store-notices\"><div class=\"woocommerce-notices-wrapper\" id=\"wprs-checkout-notices\"></div></div>\n\
         <div class=\"entry-content alignwide wp-block-post-content is-layout-flow wp-block-post-content-is-layout-flow\">\n\
           <div data-block-name=\"woocommerce/checkout\" class=\"wp-block-woocommerce-checkout alignwide\" id=\"wprs-ssr-checkout\">\n\
             {inner}\n\
           </div>\n\
         </div>"
    )
}

fn render_address_fields_html(
    prefix: &str,
    addr: &JsonValue,
    settings: &CommerceSettings,
) -> String {
    let default_country = if settings.store_country.trim().is_empty() {
        "US"
    } else {
        settings.store_country.trim()
    };
    let country = addr["country"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(default_country);
    let state = addr["state"].as_str().unwrap_or("");
    let first_name = addr["first_name"].as_str().unwrap_or("");
    let last_name = addr["last_name"].as_str().unwrap_or("");
    let address_1 = addr["address_1"].as_str().unwrap_or("");
    let address_2 = addr["address_2"].as_str().unwrap_or("");
    let city = addr["city"].as_str().unwrap_or("");
    let postcode = addr["postcode"].as_str().unwrap_or("");
    let phone = addr["phone"].as_str().unwrap_or("");

    let postcode_label = find_country(country).map_or("Postal code", |c| c.postcode_label);

    let mut country_opts =
        String::from("<option value=\"\" disabled>Select a country/region</option>");
    for c in list_countries() {
        let sel = if c.code.eq_ignore_ascii_case(country) {
            " selected"
        } else {
            ""
        };
        let _ = write!(
            country_opts,
            "<option value=\"{code}\"{sel}>{name}</option>",
            code = esc(c.code),
            name = esc(c.name),
        );
    }

    let states = states_for_country(country);
    let state_field_html = if !states.is_empty() {
        let mut st_opts = String::from("<option value=\"\">Select a state</option>");
        for s in states {
            let sel = if s.code.eq_ignore_ascii_case(state) {
                " selected"
            } else {
                ""
            };
            let _ = write!(
                st_opts,
                "<option value=\"{code}\"{sel}>{name}</option>",
                code = esc(s.code),
                name = esc(s.name),
            );
        }
        format!(
            "<div class=\"wc-block-components-address-form__state wc-block-components-state-input\" data-wprs-state-wrap=\"{prefix}\">\
               <div class=\"wc-blocks-components-select\">\
                 <div class=\"wc-blocks-components-select__container\">\
                   <label for=\"{prefix}-state\" class=\"wc-blocks-components-select__label\">State</label>\
                   <select size=\"1\" class=\"wc-blocks-components-select__select\" id=\"{prefix}-state\" name=\"{prefix}_state\" aria-invalid=\"false\" autocomplete=\"section-{prefix} {prefix} address-level1\">{st_opts}</select>\
                   {SELECT_CHEVRON_SVG}\
                 </div>\
               </div>\
             </div>"
        )
    } else {
        let active = if state.is_empty() { "" } else { " is-active" };
        format!(
            "<div class=\"wc-block-components-text-input wc-block-components-address-form__state wc-block-components-state-input{active}\" data-wprs-state-wrap=\"{prefix}\">\
               <input type=\"text\" id=\"{prefix}-state\" name=\"{prefix}_state\" autocomplete=\"section-{prefix} {prefix} address-level1\" aria-label=\"State / County (optional)\" aria-invalid=\"false\" value=\"{val}\">\
               <label for=\"{prefix}-state\">State / County (optional)</label>\
             </div>",
            val = esc(state),
        )
    };

    let address_2_html = if address_2.is_empty() {
        format!(
            "<span class=\"wc-block-components-address-form__address_2-toggle\" tabindex=\"0\" role=\"button\" data-wprs-addr2-toggle=\"{prefix}\">+ Add apartment, suite, etc.</span>\
             <div class=\"wc-block-components-text-input wc-block-components-address-form__address_2\" data-wprs-addr2-wrap=\"{prefix}\" hidden>\
               <input type=\"text\" id=\"{prefix}-address_2\" name=\"{prefix}_address_2\" autocapitalize=\"sentences\" autocomplete=\"section-{prefix} {prefix} address-line2\" aria-label=\"Apartment, suite, etc. (optional)\" aria-invalid=\"false\" value=\"\">\
               <label for=\"{prefix}-address_2\">Apartment, suite, etc. (optional)</label>\
             </div>"
        )
    } else {
        format!(
            "<div class=\"wc-block-components-text-input wc-block-components-address-form__address_2 is-active\" data-wprs-addr2-wrap=\"{prefix}\">\
               <input type=\"text\" id=\"{prefix}-address_2\" name=\"{prefix}_address_2\" autocapitalize=\"sentences\" autocomplete=\"section-{prefix} {prefix} address-line2\" aria-label=\"Apartment, suite, etc. (optional)\" aria-invalid=\"false\" value=\"{val}\">\
               <label for=\"{prefix}-address_2\">Apartment, suite, etc. (optional)</label>\
             </div>",
            val = esc(address_2),
        )
    };

    let active_cls = |v: &str| if v.is_empty() { "" } else { " is-active" };

    format!(
        "<div class=\"wc-block-components-address-form__country wc-block-components-country-input\">\
           <div class=\"wc-blocks-components-select\">\
             <div class=\"wc-blocks-components-select__container\">\
               <label for=\"{prefix}-country\" class=\"wc-blocks-components-select__label\">Country/Region</label>\
               <select size=\"1\" class=\"wc-blocks-components-select__select\" id=\"{prefix}-country\" name=\"{prefix}_country\" data-wprs-country=\"{prefix}\" aria-invalid=\"false\" autocomplete=\"section-{prefix} {prefix} country\">{country_opts}</select>\
               {SELECT_CHEVRON_SVG}\
             </div>\
           </div>\
         </div>\
         <div class=\"wc-block-components-text-input wc-block-components-address-form__first_name{fn_act}\">\
           <input type=\"text\" id=\"{prefix}-first_name\" name=\"{prefix}_first_name\" autocapitalize=\"sentences\" autocomplete=\"section-{prefix} {prefix} given-name\" aria-label=\"First name\" required aria-invalid=\"false\" value=\"{fn_val}\">\
           <label for=\"{prefix}-first_name\">First name</label>\
         </div>\
         <div class=\"wc-block-components-text-input wc-block-components-address-form__last_name{ln_act}\">\
           <input type=\"text\" id=\"{prefix}-last_name\" name=\"{prefix}_last_name\" autocapitalize=\"sentences\" autocomplete=\"section-{prefix} {prefix} family-name\" aria-label=\"Last name\" required aria-invalid=\"false\" value=\"{ln_val}\">\
           <label for=\"{prefix}-last_name\">Last name</label>\
         </div>\
         <div class=\"wc-block-components-text-input wc-block-components-address-form__address_1{a1_act}\">\
           <input type=\"text\" id=\"{prefix}-address_1\" name=\"{prefix}_address_1\" autocapitalize=\"sentences\" autocomplete=\"section-{prefix} {prefix} address-line1\" aria-label=\"Address\" required aria-invalid=\"false\" value=\"{a1_val}\">\
           <label for=\"{prefix}-address_1\">Address</label>\
         </div>\
         {address_2_html}\
         <div class=\"wc-block-components-text-input wc-block-components-address-form__city{city_act}\">\
           <input type=\"text\" id=\"{prefix}-city\" name=\"{prefix}_city\" autocapitalize=\"sentences\" autocomplete=\"section-{prefix} {prefix} address-level2\" aria-label=\"City\" required aria-invalid=\"false\" value=\"{city_val}\">\
           <label for=\"{prefix}-city\">City</label>\
         </div>\
         {state_field_html}\
         <div class=\"wc-block-components-text-input wc-block-components-address-form__postcode{pc_act}\">\
           <input type=\"text\" id=\"{prefix}-postcode\" name=\"{prefix}_postcode\" autocapitalize=\"characters\" autocomplete=\"section-{prefix} {prefix} postal-code\" aria-label=\"{pc_lbl}\" required aria-invalid=\"false\" value=\"{pc_val}\">\
           <label for=\"{prefix}-postcode\" data-wprs-postcode-label=\"{prefix}\">{pc_lbl}</label>\
         </div>\
         <div class=\"wc-block-components-text-input wc-block-components-address-form__phone{ph_act}\">\
           <input type=\"tel\" id=\"{prefix}-phone\" name=\"{prefix}_phone\" autocomplete=\"section-{prefix} {prefix} tel\" aria-label=\"Phone (optional)\" aria-invalid=\"false\" value=\"{ph_val}\">\
           <label for=\"{prefix}-phone\">Phone (optional)</label>\
         </div>",
        fn_act = active_cls(first_name),
        fn_val = esc(first_name),
        ln_act = active_cls(last_name),
        ln_val = esc(last_name),
        a1_act = active_cls(address_1),
        a1_val = esc(address_1),
        city_act = active_cls(city),
        city_val = esc(city),
        pc_act = active_cls(postcode),
        pc_val = esc(postcode),
        pc_lbl = esc(postcode_label),
        ph_act = active_cls(phone),
        ph_val = esc(phone),
    )
}

fn render_checkout_shipping_options_html(
    cart_json: &JsonValue,
    settings: &CommerceSettings,
) -> String {
    let rates = extract_first_package_rates(cart_json);
    if rates.is_empty() {
        return String::new();
    }
    let has_selected = rates.iter().any(|r| r["selected"].as_bool() == Some(true));
    let mut out = String::from(
        "<div class=\"wc-block-components-shipping-rates-control\">\
           <div class=\"wc-block-components-shipping-rates-control__package\">\
             <div class=\"wc-block-components-radio-control wc-block-components-radio-control--highlight-checked\">",
    );
    for (idx, rate) in rates.iter().enumerate() {
        let rid = rate["rate_id"].as_str().unwrap_or("");
        let rname = rate["name"].as_str().unwrap_or("Shipping");
        let rprice = parse_json_cents(&rate["price"]);
        let selected = rate["selected"].as_bool() == Some(true) || (!has_selected && idx == 0);
        let checked = if selected { " checked" } else { "" };
        let opt_cls = if selected {
            "wc-block-components-radio-control__option wc-block-components-radio-control__option-checked wc-block-components-radio-control__option--checked-option-highlighted"
        } else {
            "wc-block-components-radio-control__option"
        };
        let price_html = if rprice == 0 {
            "<span class=\"wc-block-checkout__shipping-option--free\">FREE</span>".to_owned()
        } else {
            format_money_html(rprice, settings, "")
        };
        let input_id = format!("radio-control-shipping-{idx}");
        let _ = write!(
            out,
            "<label class=\"{opt_cls}\" for=\"{input_id}\">\
               <input id=\"{input_id}\" class=\"wc-block-components-radio-control__input\" type=\"radio\" name=\"wprs-shipping-rate\" value=\"{rid}\"{checked}>\
               <div class=\"wc-block-components-radio-control__option-layout\">\
                 <div class=\"wc-block-components-radio-control__label-group\">\
                   <span class=\"wc-block-components-radio-control__label\">{rname}</span>\
                   <span class=\"wc-block-components-radio-control__secondary-label\">{price_html}</span>\
                 </div>\
               </div>\
             </label>",
            rid = esc(rid),
            rname = esc(rname),
        );
    }
    out.push_str("</div></div></div>");
    out
}

fn render_checkout_payment_options_html(gateways: &[PaymentGatewayInfo]) -> String {
    if gateways.is_empty() {
        return String::from(
            "<div class=\"wc-block-components-notice-banner is-info\" role=\"status\">\
               <div class=\"wc-block-components-notice-banner__content\">There are no payment methods available.</div>\
             </div>",
        );
    }

    let mut out = String::from(
        "<div class=\"wc-block-components-radio-control wc-block-components-radio-control--highlight-checked wc-block-components-radio-control--highlight-checked--first-selected\" id=\"wprs-payment-options\">",
    );
    for (idx, gw) in gateways.iter().enumerate() {
        let selected = idx == 0;
        let id_esc = esc(&gw.id);
        let input_id = format!("radio-control-wc-payment-method-options-{id_esc}");
        let content_id = format!("{input_id}__content");
        let label_id = format!("{input_id}__label");
        let wrap_cls = if selected {
            "wc-block-components-radio-control-accordion-option wc-block-components-radio-control-accordion-option--checked-option-highlighted"
        } else {
            "wc-block-components-radio-control-accordion-option"
        };
        let lbl_cls = if selected {
            "wc-block-components-radio-control__option wc-block-components-radio-control__option-checked"
        } else {
            "wc-block-components-radio-control__option"
        };
        let checked = if selected { " checked" } else { "" };
        let desc_hidden = if selected { "" } else { " hidden" };
        let desc_html = if gw.description.trim().is_empty() {
            String::new()
        } else {
            format!(
                "<div id=\"{content_id}\" class=\"wc-block-components-radio-control-accordion-content\" data-wprs-pm-desc{desc_hidden}><div>{desc}</div></div>",
                desc = esc(gw.description.trim()),
            )
        };
        let _ = write!(
            out,
            "<div class=\"{wrap_cls}\" data-wprs-pm-option>\
               <label class=\"{lbl_cls}\" for=\"{input_id}\">\
                 <input id=\"{input_id}\" class=\"wc-block-components-radio-control__input\" type=\"radio\" name=\"radio-control-wc-payment-method-options\" aria-describedby=\"{content_id}\" value=\"{id_esc}\"{checked}>\
                 <div class=\"wc-block-components-radio-control__option-layout\">\
                   <div class=\"wc-block-components-radio-control__label-group\">\
                     <span id=\"{label_id}\" class=\"wc-block-components-radio-control__label\">\
                       <span class=\"wc-block-components-payment-method-label\">{title}</span>\
                     </span>\
                   </div>\
                 </div>\
               </label>\
               {desc_html}\
             </div>",
            title = esc(&gw.title),
        );
    }
    out.push_str("</div>");
    out
}

fn render_checkout_order_summary_items_html(
    cart_json: &JsonValue,
    settings: &CommerceSettings,
    placeholder_url: &str,
) -> String {
    let items = cart_json["items"].as_array().map_or(&[][..], Vec::as_slice);
    let mut out = String::with_capacity(items.len() * 768);
    for item in items {
        let name = item["name"].as_str().unwrap_or("");
        let qty = item["quantity"].as_i64().unwrap_or(1).max(1);
        let img_src = item["images"]
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(|im| im["thumbnail"].as_str().or_else(|| im["src"].as_str()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(placeholder_url);

        let unit_cents = parse_json_cents(&item["prices"]["price"]);
        let reg_cents = parse_json_cents(&item["prices"]["regular_price"]).max(unit_cents);
        let line_subtotal = parse_json_cents(&item["totals"]["line_subtotal"]);
        let on_sale = reg_cents > unit_cents;

        let unit_html = if on_sale {
            format!(
                "<span class=\"wc-block-components-order-summary-item__individual-prices price wc-block-components-product-price\">\
                   <del class=\"wc-block-components-product-price__regular\">{reg}</del>\
                   <ins class=\"wc-block-components-product-price__value is-discounted wc-block-components-order-summary-item__individual-price\">{cur}</ins>\
                 </span>",
                reg = format_money_html(reg_cents, settings, ""),
                cur = format_money_html(unit_cents, settings, ""),
            )
        } else {
            format!(
                "<span class=\"wc-block-components-order-summary-item__individual-prices price wc-block-components-product-price\">{cur}</span>",
                cur = format_money_html(
                    unit_cents,
                    settings,
                    "wc-block-components-product-price__value wc-block-components-order-summary-item__individual-price"
                ),
            )
        };

        let total_html = if on_sale {
            let save_line = (reg_cents - unit_cents).saturating_mul(qty);
            format!(
                "<span class=\"price wc-block-components-product-price\">{tot}</span>\
                 <div class=\"wc-block-components-product-badge wc-block-components-sale-badge\">Save {save}</div>",
                tot = format_money_html(
                    line_subtotal,
                    settings,
                    "wc-block-components-product-price__value"
                ),
                save = format_money_html(save_line, settings, ""),
            )
        } else {
            format!(
                "<span class=\"price wc-block-components-product-price\">{tot}</span>",
                tot = format_money_html(
                    line_subtotal,
                    settings,
                    "wc-block-components-product-price__value"
                ),
            )
        };

        let short_desc = item["short_description"].as_str().unwrap_or("");
        let desc_html = if short_desc.trim().is_empty() {
            String::new()
        } else {
            format!(
                "<div class=\"wc-block-components-product-metadata__description\">{short_desc}</div>"
            )
        };
        let var_html = render_variation_meta_html(item);
        let meta_html = if desc_html.is_empty() && var_html.is_empty() {
            String::new()
        } else {
            format!(
                "<div class=\"wc-block-components-product-metadata\">{desc_html}{var_html}</div>"
            )
        };

        let qty_label = if qty == 1 {
            "1 item".to_owned()
        } else {
            format!("{qty} items")
        };

        let _ = write!(
            out,
            "<div class=\"wc-block-components-order-summary-item\">\
               <div class=\"wc-block-components-order-summary-item__image\">\
                 <div class=\"wc-block-components-order-summary-item__quantity\">\
                   <span aria-hidden=\"true\">{qty}</span>\
                   <span class=\"screen-reader-text\">{qty_label}</span>\
                 </div>\
                 <img src=\"{img}\" alt=\"\" width=\"48\" height=\"48\" onerror=\"this.onerror=null;this.src='{ph}'\">\
               </div>\
               <div class=\"wc-block-components-order-summary-item__description\">\
                 <h3 class=\"wc-block-components-product-name\">{name}</h3>\
                 <div class=\"wc-block-cart-item__prices\">{unit_html}</div>\
                 {meta_html}\
               </div>\
               <div class=\"wc-block-components-order-summary-item__total-price\" aria-hidden=\"true\">\
                 <div class=\"wc-block-cart-item__total-price-and-sale-badge-wrapper\">{total_html}</div>\
               </div>\
             </div>",
            img = esc(img_src),
            ph = esc(placeholder_url),
            name = esc(name),
        );
    }
    out
}

fn render_checkout_summary_totals_html(
    cart_json: &JsonValue,
    settings: &CommerceSettings,
) -> String {
    let totals = &cart_json["totals"];
    let subtotal_cents = parse_json_cents(&totals["total_items"]);
    let discount_cents = parse_json_cents(&totals["total_discount"]);
    let tax_cents = parse_json_cents(&totals["total_tax"]);
    let coupons = cart_json["coupons"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let shipping_rates = extract_first_package_rates(cart_json);

    let mut out = format!(
        "<div class=\"wp-block-woocommerce-checkout-order-summary-subtotal-block wc-block-components-totals-wrapper\">\
           <div class=\"wc-block-components-totals-item\">\
             <span class=\"wc-block-components-totals-item__label\">Subtotal</span>\
             {sub}\
             <div class=\"wc-block-components-totals-item__description\"></div>\
           </div>\
         </div>",
        sub = format_money_html(
            subtotal_cents,
            settings,
            "wc-block-components-totals-item__value"
        ),
    );

    if discount_cents > 0 || !coupons.is_empty() {
        let chips = render_coupon_chips_html(coupons);
        let disc_val = if discount_cents > 0 {
            format_money_html(
                -discount_cents,
                settings,
                "wc-block-components-totals-item__value",
            )
        } else {
            format_money_html(0, settings, "wc-block-components-totals-item__value")
        };
        let _ = write!(
            out,
            "<div class=\"wp-block-woocommerce-checkout-order-summary-discount-block wc-block-components-totals-wrapper\">\
               <div class=\"wc-block-components-totals-item wc-block-components-totals-discount\">\
                 <span class=\"wc-block-components-totals-item__label\">Discount</span>\
                 {disc_val}\
                 <div class=\"wc-block-components-totals-item__description\">{chips}</div>\
               </div>\
             </div>"
        );
    }

    if !shipping_rates.is_empty() {
        let chosen = shipping_rates
            .iter()
            .find(|r| r["selected"].as_bool() == Some(true))
            .unwrap_or(&shipping_rates[0]);
        let chosen_price = parse_json_cents(&chosen["price"]);
        let chosen_name = chosen["name"].as_str().unwrap_or("Shipping");
        let val = if chosen_price == 0 {
            "<span class=\"wc-block-components-totals-item__value\"><strong>FREE</strong></span>"
                .to_owned()
        } else {
            format_money_html(
                chosen_price,
                settings,
                "wc-block-components-totals-item__value",
            )
        };
        let _ = write!(
            out,
            "<div class=\"wp-block-woocommerce-checkout-order-summary-shipping-block wc-block-components-totals-wrapper\">\
               <div class=\"wc-block-components-totals-item wc-block-components-totals-shipping\">\
                 <span class=\"wc-block-components-totals-item__label\">Shipping</span>\
                 {val}\
                 <div class=\"wc-block-components-totals-item__description\">{name}</div>\
               </div>\
             </div>",
            name = esc(chosen_name),
        );
    }

    if tax_cents > 0 {
        let tax_label = totals["tax_lines"]
            .as_array()
            .filter(|a| a.len() == 1)
            .and_then(|a| a[0]["name"].as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Taxes");
        let _ = write!(
            out,
            "<div class=\"wp-block-woocommerce-checkout-order-summary-taxes-block wc-block-components-totals-wrapper\">\
               <div class=\"wc-block-components-totals-item wc-block-components-totals-taxes\">\
                 <span class=\"wc-block-components-totals-item__label\">{label}</span>\
                 {val}\
                 <div class=\"wc-block-components-totals-item__description\"></div>\
               </div>\
             </div>",
            label = esc(tax_label),
            val = format_money_html(
                tax_cents,
                settings,
                "wc-block-components-totals-item__value"
            ),
        );
    }

    out
}

// ---------------------------------------------------------------------------
// Shared Pure Rust SSR Rendering Helpers
// ---------------------------------------------------------------------------

fn render_empty_cart_block(site_base: &str) -> String {
    format!(
        "<div data-block-name=\"woocommerce/empty-cart-block\" class=\"wp-block-woocommerce-empty-cart-block\">\
           <h2 class=\"wp-block-heading has-text-align-center wc-block-cart__empty-cart__title\">Your cart is currently empty!</h2>\
           <div class=\"wp-block-buttons is-content-justification-center is-layout-flex wprs-empty-cart-actions\">\
             <div class=\"wp-block-button\"><a class=\"wp-block-button__link wp-element-button\" href=\"{base}/shop/\">Return to shop</a></div>\
           </div>\
         </div>",
        base = esc(site_base),
    )
}

fn render_coupon_panel_html(input_id: &str) -> String {
    let id_esc = esc(input_id);
    format!(
        "<div role=\"heading\" aria-level=\"2\" class=\"wc-block-components-totals-coupon wc-block-components-panel\">\
           <div aria-expanded=\"false\" class=\"wc-block-components-panel__button\" tabindex=\"0\" role=\"button\" data-wprs-coupon-toggle>\
             {CHEVRON_DOWN_SVG}Add coupons\
           </div>\
           <div class=\"wc-block-components-panel__content\" data-wprs-coupon-panel hidden>\
             <form class=\"wc-block-components-totals-coupon__form\" data-wprs-coupon-form novalidate>\
               <div class=\"wc-block-components-text-input wc-block-components-totals-coupon__input\">\
                 <input type=\"text\" id=\"{id_esc}\" autocomplete=\"off\" aria-label=\"Enter code\" value=\"\" data-wprs-coupon-input>\
                 <label for=\"{id_esc}\">Enter code</label>\
               </div>\
               <button type=\"submit\" class=\"wc-block-components-button wp-element-button wc-block-components-totals-coupon__button contained\">\
                 <span class=\"wc-block-components-button__text\">Apply</span>\
               </button>\
             </form>\
           </div>\
         </div>"
    )
}

fn render_coupon_chips_html(coupons: &[JsonValue]) -> String {
    if coupons.is_empty() {
        return String::new();
    }
    let mut out = String::from("<ul class=\"wc-block-components-totals-discount__coupon-list\">");
    for c in coupons {
        let code = c["code"].as_str().unwrap_or("");
        if code.is_empty() {
            continue;
        }
        let code_esc = esc(code);
        let _ = write!(
            out,
            "<li class=\"wc-block-components-totals-discount__coupon-list-item wc-block-components-chip wc-block-components-chip--radius-large\">\
               <span aria-hidden=\"true\" class=\"wc-block-components-chip__text\">{code_esc}</span>\
               <span class=\"screen-reader-text\">Coupon: {code_esc}</span>\
               <button type=\"button\" class=\"wc-block-components-chip__remove\" data-wprs-remove-coupon=\"{code_esc}\" aria-label=\"Remove coupon &quot;{code_esc}&quot;\">{CHIP_REMOVE_SVG}</button>\
             </li>"
        );
    }
    out.push_str("</ul>");
    out
}

fn render_variation_meta_html(item: &JsonValue) -> String {
    let vars = item["variation"].as_array().map_or(&[][..], Vec::as_slice);
    if vars.is_empty() {
        return String::new();
    }
    let mut out = String::from("<ul class=\"wc-block-components-product-details\">");
    for v in vars {
        let attr = v["attribute"].as_str().unwrap_or("").trim();
        let val = v["value"].as_str().unwrap_or("").trim();
        if attr.is_empty() && val.is_empty() {
            continue;
        }
        let _ = write!(
            out,
            "<li class=\"wc-block-components-product-details__item\">\
               <span class=\"wc-block-components-product-details__name\">{attr}:</span> \
               <span class=\"wc-block-components-product-details__value\">{val}</span>\
             </li>",
            attr = esc(attr),
            val = esc(val),
        );
    }
    out.push_str("</ul>");
    out
}

fn extract_first_package_rates(cart_json: &JsonValue) -> &[JsonValue] {
    cart_json["shipping_rates"]
        .as_array()
        .and_then(|pkgs| pkgs.first())
        .and_then(|pkg| pkg["shipping_rates"].as_array())
        .map_or(&[][..], Vec::as_slice)
}

fn parse_json_cents(v: &JsonValue) -> i64 {
    if let Some(s) = v.as_str() {
        s.parse::<i64>().unwrap_or(0)
    } else {
        v.as_i64().unwrap_or(0)
    }
}

fn format_money_html(cents: i64, settings: &CommerceSettings, extra_class: &str) -> String {
    let info = currency_info(&settings.currency);
    let minor = u32::from(info.minor_units);
    let negative = cents < 0;
    let abs = cents.unsigned_abs();
    let divisor = 10_u64.pow(minor);
    let whole = abs / divisor;
    let frac = abs % divisor;

    let whole_str = format_with_thousands(whole, &settings.thousand_sep);
    let num = if minor == 0 {
        whole_str
    } else {
        let width = minor as usize;
        format!("{whole_str}{}{frac:0width$}", settings.decimal_sep)
    };

    let sym = format!(
        "<span class=\"wc-block-components-formatted-money-amount__currency-symbol\" dir=\"auto\">{}</span>",
        esc(info.symbol),
    );
    let sign = if negative { "-" } else { "" };
    let body = match settings.currency_position {
        CurrencyPosition::Left => format!("{sign}{sym}{num}"),
        CurrencyPosition::LeftSpace => format!("{sign}{sym}\u{00a0}{num}"),
        CurrencyPosition::Right => format!("{sign}{num}{sym}"),
        CurrencyPosition::RightSpace => format!("{sign}{num}\u{00a0}{sym}"),
    };
    let cls = if extra_class.is_empty() {
        "wc-block-formatted-money-amount wc-block-components-formatted-money-amount".to_owned()
    } else {
        format!(
            "wc-block-formatted-money-amount wc-block-components-formatted-money-amount {extra_class}"
        )
    };
    format!("<span class=\"{cls}\" translate=\"no\"><bdi>{body}</bdi></span>")
}

fn format_with_thousands(val: u64, sep: &str) -> String {
    let s = val.to_string();
    if sep.is_empty() || s.len() <= 3 {
        return s;
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push_str(sep);
        }
        out.push(b as char);
    }
    out
}

static LOCALE_STATES_SAFE_JSON: OnceLock<String> = OnceLock::new();
static LOCALE_POSTCODE_LABELS_SAFE_JSON: OnceLock<String> = OnceLock::new();

fn cached_locale_states_safe_json() -> &'static str {
    LOCALE_STATES_SAFE_JSON
        .get_or_init(|| safe_inline_json(&build_locale_states_json()))
        .as_str()
}

fn cached_locale_postcode_labels_safe_json() -> &'static str {
    LOCALE_POSTCODE_LABELS_SAFE_JSON
        .get_or_init(|| safe_inline_json(&build_locale_postcode_labels_json()))
        .as_str()
}

fn build_locale_states_json() -> JsonValue {
    let mut map = JsonMap::new();
    for c in list_countries() {
        let states = states_for_country(c.code);
        if !states.is_empty() {
            let arr: Vec<JsonValue> = states.iter().map(|s| json!([s.code, s.name])).collect();
            map.insert(c.code.to_owned(), JsonValue::Array(arr));
        }
    }
    JsonValue::Object(map)
}

fn build_locale_postcode_labels_json() -> JsonValue {
    let mut map = JsonMap::new();
    for c in list_countries() {
        if c.postcode_label != "Postal code" {
            map.insert(
                c.code.to_owned(),
                JsonValue::String(c.postcode_label.to_owned()),
            );
        }
    }
    JsonValue::Object(map)
}

const SSR_CART_CSS: &str = r#"<style id="wprs-ssr-cart-css">
.wp-block-woocommerce-cart [hidden]{display:none!important}
.wc-block-components-panel__button[aria-expanded="true"] .wc-block-components-panel__button-icon{transform:translateY(-50%) rotate(180deg)}
.wc-block-components-panel__button .wc-block-components-panel__button-icon{transition:transform .15s ease}
.wc-block-components-totals-coupon__form{margin-top:0}
.wc-block-components-totals-coupon__form .wc-block-components-totals-coupon__button{height:50px;min-height:50px}
.wc-block-components-totals-discount__coupon-list{display:flex;flex-wrap:wrap;gap:6px;margin:8px 0 0;padding:0;list-style:none}
.wc-block-components-chip{gap:6px;padding:4px 8px 4px 10px;border-radius:999px;font-size:.8125em}
.wc-block-components-chip__remove{display:inline-flex;align-items:center;justify-content:center;cursor:pointer}
.wc-block-cart-item__prices .wc-block-components-product-price__regular{margin-right:.35em;opacity:.65}
.wc-block-cart-item__prices .wc-block-components-sale-badge{margin-top:4px}
.wc-block-components-product-details{list-style:none;margin:4px 0 0;padding:0}
.wc-block-components-product-details li{display:inline;margin-right:8px}
.wprs-cart-shipping-radios{display:flex;flex-direction:column;gap:6px;margin-top:8px}
.wprs-cart-ship-opt{display:flex;align-items:center;gap:8px;cursor:pointer;font-size:.875em}
.wprs-cart-ship-opt__name{flex:1}
.wprs-empty-cart-actions{display:flex;justify-content:center;margin-top:1.5rem}
.wp-block-woocommerce-empty-cart-block{padding:2.5rem 0;text-align:center}
.wc-block-cart-item__image img{width:80px;height:80px;object-fit:cover;display:block}
</style>"#;

const SSR_CHECKOUT_CSS: &str = r#"<style id="wprs-ssr-checkout-css">
.wp-block-woocommerce-checkout [hidden]{display:none!important}
.wc-block-components-panel__button[aria-expanded="true"] .wc-block-components-panel__button-icon{transform:translateY(-50%) rotate(180deg)}
.wc-block-components-panel__button .wc-block-components-panel__button-icon{transition:transform .15s ease}
.wc-block-components-totals-coupon__form .wc-block-components-totals-coupon__button{height:50px;min-height:50px}
.wc-block-components-totals-discount__coupon-list{display:flex;flex-wrap:wrap;gap:6px;margin:8px 0 0;padding:0;list-style:none}
.wc-block-components-chip{gap:6px;padding:4px 8px 4px 10px;border-radius:999px;font-size:.8125em}
.wc-block-components-chip__remove{display:inline-flex;align-items:center;justify-content:center;cursor:pointer}
.wc-block-components-product-details{list-style:none;margin:4px 0 0;padding:0}
.wc-block-components-product-details li{display:inline;margin-right:8px}
.wprs-order-note-box{margin-top:12px}
.wprs-order-note-box textarea{width:100%;min-height:84px;padding:12px}
.wc-block-components-address-form .wc-block-components-address-form__state.wc-block-components-text-input{margin-top:12px}
.wc-block-components-order-summary-item__image img{width:48px;height:48px;object-fit:cover;display:block}
.wprs-empty-cart-actions{display:flex;justify-content:center;margin-top:1.5rem}
.wp-block-woocommerce-empty-cart-block{padding:2.5rem 0;text-align:center}
.wc-block-components-checkout-place-order-button[disabled]{opacity:.65;cursor:wait}
</style>"#;

const SSR_CART_JS: &str = r#"(function(){
var bootEl=document.getElementById('wprs-ssr-cart-data');
var root=document.getElementById('wprs-ssr-cart');
if(!bootEl||!root)return;
var st;
try{st=JSON.parse(bootEl.textContent);}catch(_){return;}
var notices=document.getElementById('wprs-cart-notices');
var seq={};
var CHIP_X='<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="16" height="16" class="wc-block-components-chip__remove-icon" aria-hidden="true" focusable="false"><path d="M12 13.06l3.712 3.713 1.061-1.06L13.061 12l3.712-3.712-1.06-1.06L12 10.938 8.288 7.227l-1.061 1.06L10.939 12l-3.712 3.712 1.06 1.061L12 13.061z"></path></svg>';
var ERR_SVG='<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" aria-hidden="true" focusable="false"><path d="M12 3.2c-4.8 0-8.8 3.9-8.8 8.8 0 4.8 3.9 8.8 8.8 8.8 4.8 0 8.8-3.9 8.8-8.8 0-4.8-4-8.8-8.8-8.8zm0 16c-4 0-7.2-3.3-7.2-7.2C4.8 8 8 4.8 12 4.8s7.2 3.3 7.2 7.2c0 4-3.2 7.2-7.2 7.2zM11 17h2v-6h-2v6zm0-8h2V7h-2v2z"></path></svg>';

function esc(s){return String(s==null?'':s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;').replace(/'/g,'&#39;');}
function centsOf(v){var n=parseInt(v,10);return isNaN(n)?0:n;}
function fmtMoney(cents,cur,cls){
  cur=cur||(st.cart&&st.cart.totals)||{};
  var minor=typeof cur.currency_minor_unit==='number'?cur.currency_minor_unit:2;
  var dec=cur.currency_decimal_separator||'.';
  var thou=cur.currency_thousand_separator!=null?cur.currency_thousand_separator:',';
  var pre=cur.currency_prefix||'',suf=cur.currency_suffix||'',sym=cur.currency_symbol||'$';
  var neg=cents<0,abs=Math.abs(cents),div=Math.pow(10,minor);
  var w=String(Math.floor(abs/div)),f=minor>0?String(abs%div).padStart(minor,'0'):'';
  if(thou&&w.length>3)w=w.replace(/\B(?=(\d{3})+(?!\d))/g,thou);
  var num=minor>0?w+dec+f:w;
  var symSpan='<span class="wc-block-components-formatted-money-amount__currency-symbol" dir="auto">'+esc(sym)+'</span>';
  var pHtml=pre?esc(pre).replace(esc(sym),symSpan):'';
  var sHtml=suf?esc(suf).replace(esc(sym),symSpan):'';
  var c='wc-block-formatted-money-amount wc-block-components-formatted-money-amount'+(cls?' '+cls:'');
  return '<span class="'+c+'" translate="no"><bdi>'+(neg?'-':'')+pHtml+num+sHtml+'</bdi></span>';
}
function showNotice(msg,kind){
  if(!notices)return;
  if(!msg){notices.innerHTML='';return;}
  notices.innerHTML='<div class="wc-block-components-notice-banner is-'+(kind||'error')+'" role="alert">'+ERR_SVG+'<div class="wc-block-components-notice-banner__content">'+esc(msg)+'</div></div>';
}
function postApi(path,payload){
  var hdr={'Content-Type':'application/json'};
  if(st.nonce)hdr['Nonce']=st.nonce;
  if(st.cartToken)hdr['Cart-Token']=st.cartToken;
  return fetch(st.siteBase+'/wp-json/wc/store/v1/'+path,{method:'POST',credentials:'same-origin',headers:hdr,body:JSON.stringify(payload||{})}).then(function(r){
    var nn=r.headers.get('Nonce'),ct=r.headers.get('Cart-Token');
    if(nn)st.nonce=nn;if(ct)st.cartToken=ct;
    return r.text().then(function(t){
      var d={};try{d=t?JSON.parse(t):{};}catch(_){}
      if(!r.ok)throw new Error(d.message||('Request failed ('+r.status+')'));
      return d;
    });
  });
}
function renderEmpty(){
  root.innerHTML='<div data-block-name="woocommerce/empty-cart-block" class="wp-block-woocommerce-empty-cart-block"><h2 class="wp-block-heading has-text-align-center wc-block-cart__empty-cart__title">Your cart is currently empty!</h2><div class="wp-block-buttons is-content-justification-center is-layout-flex wprs-empty-cart-actions"><div class="wp-block-button"><a class="wp-block-button__link wp-element-button" href="'+esc(st.siteBase)+'/shop/">Return to shop</a></div></div></div>';
}
function renderSummaryTotals(cart){
  var t=cart.totals||{},sub=centsOf(t.total_items),disc=centsOf(t.total_discount),tax=centsOf(t.total_tax);
  var coupons=cart.coupons||[];
  var rates=(cart.shipping_rates&&cart.shipping_rates[0]&&cart.shipping_rates[0].shipping_rates)||[];
  var hasShip=rates.length>0,hasDisc=disc>0||coupons.length>0,hasTax=tax>0;
  var h='';
  if(hasDisc||hasShip||hasTax){
    h+='<div class="wp-block-woocommerce-cart-order-summary-subtotal-block wc-block-components-totals-wrapper"><div class="wc-block-components-totals-item"><span class="wc-block-components-totals-item__label">Subtotal</span>'+fmtMoney(sub,t,'wc-block-components-totals-item__value')+'<div class="wc-block-components-totals-item__description"></div></div></div>';
  }
  if(hasDisc){
    var chips='';
    if(coupons.length){
      chips='<ul class="wc-block-components-totals-discount__coupon-list">';
      coupons.forEach(function(c){
        var code=esc(c.code||'');
        chips+='<li class="wc-block-components-totals-discount__coupon-list-item wc-block-components-chip wc-block-components-chip--radius-large"><span aria-hidden="true" class="wc-block-components-chip__text">'+code+'</span><span class="screen-reader-text">Coupon: '+code+'</span><button type="button" class="wc-block-components-chip__remove" data-wprs-remove-coupon="'+code+'" aria-label="Remove coupon &quot;'+code+'&quot;">'+CHIP_X+'</button></li>';
      });
      chips+='</ul>';
    }
    h+='<div class="wp-block-woocommerce-cart-order-summary-discount-block wc-block-components-totals-wrapper"><div class="wc-block-components-totals-item wc-block-components-totals-discount"><span class="wc-block-components-totals-item__label">Discount</span>'+fmtMoney(disc>0?-disc:0,t,'wc-block-components-totals-item__value')+'<div class="wc-block-components-totals-item__description">'+chips+'</div></div></div>';
  }
  if(hasShip){
    var chosen=rates.find(function(r){return r.selected;})||rates[0];
    var cp=centsOf(chosen.price);
    var cval=cp===0?'<span class="wc-block-components-totals-item__value"><strong>FREE</strong></span>':fmtMoney(cp,t,'wc-block-components-totals-item__value');
    var radios='';
    if(rates.length>1){
      radios='<div class="wc-block-components-totals-shipping__options wprs-cart-shipping-radios">';
      rates.forEach(function(r,idx){
        var rp=centsOf(r.price),sel=r.selected||(idx===0&&!rates.some(function(x){return x.selected;}));
        radios+='<label class="wprs-cart-ship-opt"><input type="radio" name="wprs-cart-shipping" value="'+esc(r.rate_id)+'"'+(sel?' checked':'')+'><span class="wprs-cart-ship-opt__name">'+esc(r.name)+'</span><span class="wprs-cart-ship-opt__price">'+(rp===0?'FREE':fmtMoney(rp,t,''))+'</span></label>';
      });
      radios+='</div>';
    }
    h+='<div class="wp-block-woocommerce-cart-order-summary-shipping-block wc-block-components-totals-wrapper"><div class="wc-block-components-totals-shipping"><div class="wc-block-components-totals-item"><span class="wc-block-components-totals-item__label">Shipping</span>'+cval+'<div class="wc-block-components-totals-item__description"><span class="wc-block-components-shipping-rates-control__package-name">'+esc(chosen.name||'Shipping')+'</span>'+radios+'</div></div></div></div>';
  }
  if(hasTax){
    var tlbl=(t.tax_lines&&t.tax_lines.length===1&&t.tax_lines[0].name)||'Taxes';
    h+='<div class="wp-block-woocommerce-cart-order-summary-taxes-block wc-block-components-totals-wrapper"><div class="wc-block-components-totals-item wc-block-components-totals-taxes"><span class="wc-block-components-totals-item__label">'+esc(tlbl)+'</span>'+fmtMoney(tax,t,'wc-block-components-totals-item__value')+'<div class="wc-block-components-totals-item__description"></div></div></div>';
  }
  return h;
}
function patchCart(cart){
  st.cart=cart;
  var items=cart.items||[];
  if(!items.length){renderEmpty();return;}
  var tbody=document.getElementById('wprs-cart-items-body');
  if(tbody){
    var byKey={};items.forEach(function(it){byKey[it.key]=it;});
    Array.prototype.slice.call(tbody.querySelectorAll('tr[data-key]')).forEach(function(tr){
      var k=tr.getAttribute('data-key'),it=byKey[k];
      if(!it){tr.parentNode.removeChild(tr);return;}
      var qty=it.quantity||1,lim=it.quantity_limits||{};
      var minQ=lim.minimum||1,maxQ=lim.maximum||9999;
      var inp=tr.querySelector('.wc-block-components-quantity-selector__input');
      if(inp&&document.activeElement!==inp)inp.value=String(qty);
      var mBtn=tr.querySelector('.wc-block-components-quantity-selector__button--minus');
      var pBtn=tr.querySelector('.wc-block-components-quantity-selector__button--plus');
      if(mBtn)mBtn.disabled=qty<=minQ;
      if(pBtn)pBtn.disabled=qty>=maxQ;
      var totWrap=tr.querySelector('.wc-block-cart-item__total-price-and-sale-badge-wrapper');
      if(totWrap){
        var p=it.prices||{},uC=centsOf(p.price),rC=Math.max(centsOf(p.regular_price),uC);
        var lineSub=centsOf(it.totals&&it.totals.line_subtotal);
        var th='<span class="price wc-block-components-product-price">'+fmtMoney(lineSub,it.totals||cart.totals,'wc-block-components-product-price__value')+'</span>';
        if(rC>uC)th+='<div class="wc-block-components-product-badge wc-block-components-sale-badge">Save '+fmtMoney((rC-uC)*qty,p,'')+'</div>';
        totWrap.innerHTML=th;
      }
    });
  }
  var sumEl=document.getElementById('wprs-cart-summary-totals');
  if(sumEl)sumEl.innerHTML=renderSummaryTotals(cart);
  var estEl=document.getElementById('wprs-cart-estimated-total');
  if(estEl)estEl.innerHTML=fmtMoney(centsOf(cart.totals&&cart.totals.total_price),cart.totals,'wc-block-components-totals-footer-item-tax-value');
}
function syncFloat(wrap){
  if(!wrap)return;
  var inp=wrap.querySelector('input');
  if(!inp)return;
  wrap.classList.toggle('is-active',document.activeElement===inp||inp.value.length>0);
}
function updateQty(tr,nextQty){
  var key=tr.getAttribute('data-key');
  var inp=tr.querySelector('.wc-block-components-quantity-selector__input');
  var minQ=parseInt(inp.min,10)||1,maxQ=parseInt(inp.max,10)||9999;
  if(nextQty<=0){removeItem(tr);return;}
  nextQty=Math.max(minQ,Math.min(maxQ,nextQty));
  inp.value=String(nextQty);
  var mBtn=tr.querySelector('.wc-block-components-quantity-selector__button--minus');
  var pBtn=tr.querySelector('.wc-block-components-quantity-selector__button--plus');
  if(mBtn)mBtn.disabled=nextQty<=minQ;
  if(pBtn)pBtn.disabled=nextQty>=maxQ;
  var id=(seq[key]=(seq[key]||0)+1);
  postApi('cart/update-item',{key:key,quantity:nextQty}).then(function(cart){
    if(seq[key]!==id)return;
    showNotice('');
    patchCart(cart);
  }).catch(function(err){
    if(seq[key]!==id)return;
    showNotice(err.message,'error');
    patchCart(st.cart);
  });
}
function removeItem(tr){
  var key=tr.getAttribute('data-key');
  var btn=tr.querySelector('.wc-block-cart-item__remove-link');
  if(btn)btn.disabled=true;
  postApi('cart/remove-item',{key:key}).then(function(cart){
    showNotice('');
    patchCart(cart);
  }).catch(function(err){
    if(btn)btn.disabled=false;
    showNotice(err.message,'error');
  });
}
root.addEventListener('click',function(e){
  var minus=e.target.closest('.wc-block-components-quantity-selector__button--minus');
  if(minus&&!minus.disabled){
    var tr=minus.closest('tr[data-key]');
    var inp=tr&&tr.querySelector('.wc-block-components-quantity-selector__input');
    if(tr&&inp)updateQty(tr,(parseInt(inp.value,10)||1)-1);
    return;
  }
  var plus=e.target.closest('.wc-block-components-quantity-selector__button--plus');
  if(plus&&!plus.disabled){
    var tr2=plus.closest('tr[data-key]');
    var inp2=tr2&&tr2.querySelector('.wc-block-components-quantity-selector__input');
    if(tr2&&inp2)updateQty(tr2,(parseInt(inp2.value,10)||1)+1);
    return;
  }
  var rem=e.target.closest('.wc-block-cart-item__remove-link');
  if(rem&&!rem.disabled){
    var tr3=rem.closest('tr[data-key]');
    if(tr3)removeItem(tr3);
    return;
  }
  var cToggle=e.target.closest('[data-wprs-coupon-toggle]');
  if(cToggle){
    var exp=cToggle.getAttribute('aria-expanded')==='true';
    var panel=cToggle.parentNode.querySelector('[data-wprs-coupon-panel]');
    cToggle.setAttribute('aria-expanded',exp?'false':'true');
    if(panel){
      panel.hidden=exp;
      if(!exp){var ci=panel.querySelector('[data-wprs-coupon-input]');if(ci)ci.focus();}
    }
    return;
  }
  var rmC=e.target.closest('[data-wprs-remove-coupon]');
  if(rmC){
    var code=rmC.getAttribute('data-wprs-remove-coupon');
    rmC.disabled=true;
    postApi('cart/remove-coupon',{code:code}).then(function(cart){
      showNotice('');
      patchCart(cart);
    }).catch(function(err){
      rmC.disabled=false;
      showNotice(err.message,'error');
    });
  }
});
root.addEventListener('keydown',function(e){
  var cToggle=e.target.closest('[data-wprs-coupon-toggle]');
  if(cToggle&&(e.key==='Enter'||e.key===' ')){e.preventDefault();cToggle.click();}
});
root.addEventListener('change',function(e){
  if(e.target.classList&&e.target.classList.contains('wc-block-components-quantity-selector__input')){
    var tr=e.target.closest('tr[data-key]');
    if(tr)updateQty(tr,parseInt(e.target.value,10)||1);
    return;
  }
  if(e.target.name==='wprs-cart-shipping'){
    postApi('cart/select-shipping-rate',{package_id:0,rate_id:e.target.value}).then(function(cart){
      showNotice('');
      patchCart(cart);
    }).catch(function(err){showNotice(err.message,'error');});
  }
});
root.addEventListener('submit',function(e){
  var cForm=e.target.closest('[data-wprs-coupon-form]');
  if(!cForm)return;
  e.preventDefault();
  var inp=cForm.querySelector('[data-wprs-coupon-input]');
  var wrap=inp&&inp.closest('.wc-block-components-text-input');
  var btn=cForm.querySelector('button[type="submit"]');
  var code=(inp&&inp.value||'').trim();
  if(!code){if(wrap)wrap.classList.add('has-error');showNotice('Please enter a coupon code.','error');return;}
  if(btn)btn.disabled=true;
  postApi('cart/apply-coupon',{code:code}).then(function(cart){
    if(btn)btn.disabled=false;
    if(wrap)wrap.classList.remove('has-error');
    if(inp){inp.value='';syncFloat(wrap);}
    showNotice('');
    patchCart(cart);
  }).catch(function(err){
    if(btn)btn.disabled=false;
    if(wrap)wrap.classList.add('has-error');
    showNotice(err.message,'error');
  });
});
root.addEventListener('focusin',function(e){var w=e.target.closest('.wc-block-components-text-input');if(w)syncFloat(w);});
root.addEventListener('focusout',function(e){var w=e.target.closest('.wc-block-components-text-input');if(w)syncFloat(w);});
root.addEventListener('input',function(e){var w=e.target.closest('.wc-block-components-text-input');if(w){w.classList.remove('has-error');syncFloat(w);}});
})();"#;

const SSR_CHECKOUT_JS: &str = r#"(function(){
var bootEl=document.getElementById('wprs-ssr-checkout-data');
var root=document.getElementById('wprs-ssr-checkout');
if(!bootEl||!root)return;
var st;
try{st=JSON.parse(bootEl.textContent);}catch(_){return;}
var form=document.getElementById('wprs-checkout-form');
if(!form)return;
var notices=document.getElementById('wprs-checkout-notices');
var CHIP_X='<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="16" height="16" class="wc-block-components-chip__remove-icon" aria-hidden="true" focusable="false"><path d="M12 13.06l3.712 3.713 1.061-1.06L13.061 12l3.712-3.712-1.06-1.06L12 10.938 8.288 7.227l-1.061 1.06L10.939 12l-3.712 3.712 1.06 1.061L12 13.061z"></path></svg>';
var SEL_CHEV='<svg viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" width="24" height="24" class="wc-blocks-components-select__expand" aria-hidden="true" focusable="false"><path d="M17.5 11.6L12 16l-5.5-4.4.9-1.2L12 14l4.5-3.6 1 1.2z"></path></svg>';
var ERR_SVG='<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" aria-hidden="true" focusable="false"><path d="M12 3.2c-4.8 0-8.8 3.9-8.8 8.8 0 4.8 3.9 8.8 8.8 8.8 4.8 0 8.8-3.9 8.8-8.8 0-4.8-4-8.8-8.8-8.8zm0 16c-4 0-7.2-3.3-7.2-7.2C4.8 8 8 4.8 12 4.8s7.2 3.3 7.2 7.2c0 4-3.2 7.2-7.2 7.2zM11 17h2v-6h-2v6zm0-8h2V7h-2v2z"></path></svg>';

function esc(s){return String(s==null?'':s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;').replace(/'/g,'&#39;');}
function centsOf(v){var n=parseInt(v,10);return isNaN(n)?0:n;}
function valOf(id){var el=document.getElementById(id);return el?el.value.trim():'';}
function fmtMoney(cents,cur,cls){
  cur=cur||(st.cart&&st.cart.totals)||{};
  var minor=typeof cur.currency_minor_unit==='number'?cur.currency_minor_unit:2;
  var dec=cur.currency_decimal_separator||'.';
  var thou=cur.currency_thousand_separator!=null?cur.currency_thousand_separator:',';
  var pre=cur.currency_prefix||'',suf=cur.currency_suffix||'',sym=cur.currency_symbol||'$';
  var neg=cents<0,abs=Math.abs(cents),div=Math.pow(10,minor);
  var w=String(Math.floor(abs/div)),f=minor>0?String(abs%div).padStart(minor,'0'):'';
  if(thou&&w.length>3)w=w.replace(/\B(?=(\d{3})+(?!\d))/g,thou);
  var num=minor>0?w+dec+f:w;
  var symSpan='<span class="wc-block-components-formatted-money-amount__currency-symbol" dir="auto">'+esc(sym)+'</span>';
  var pHtml=pre?esc(pre).replace(esc(sym),symSpan):'';
  var sHtml=suf?esc(suf).replace(esc(sym),symSpan):'';
  var c='wc-block-formatted-money-amount wc-block-components-formatted-money-amount'+(cls?' '+cls:'');
  return '<span class="'+c+'" translate="no"><bdi>'+(neg?'-':'')+pHtml+num+sHtml+'</bdi></span>';
}
function showNotice(msg,kind){
  if(!notices)return;
  if(!msg){notices.innerHTML='';return;}
  notices.innerHTML='<div class="wc-block-components-notice-banner is-'+(kind||'error')+'" role="alert">'+ERR_SVG+'<div class="wc-block-components-notice-banner__content">'+esc(msg)+'</div></div>';
  notices.scrollIntoView({behavior:'smooth',block:'nearest'});
}
function postApi(path,payload){
  var hdr={'Content-Type':'application/json'};
  if(st.nonce)hdr['Nonce']=st.nonce;
  if(st.cartToken)hdr['Cart-Token']=st.cartToken;
  return fetch(st.siteBase+'/wp-json/wc/store/v1/'+path,{method:'POST',credentials:'same-origin',headers:hdr,body:JSON.stringify(payload||{})}).then(function(r){
    var nn=r.headers.get('Nonce'),ct=r.headers.get('Cart-Token');
    if(nn)st.nonce=nn;if(ct)st.cartToken=ct;
    return r.text().then(function(t){
      var d={};try{d=t?JSON.parse(t):{};}catch(_){}
      if(!r.ok)throw new Error(d.message||('Request failed ('+r.status+')'));
      return d;
    });
  });
}
function syncFloat(wrap){
  if(!wrap)return;
  var inp=wrap.querySelector('input');
  if(!inp)return;
  wrap.classList.toggle('is-active',document.activeElement===inp||inp.value.length>0);
}
function readAddress(prefix,includeEmail){
  var o={
    first_name:valOf(prefix+'-first_name'),
    last_name:valOf(prefix+'-last_name'),
    company:'',
    address_1:valOf(prefix+'-address_1'),
    address_2:valOf(prefix+'-address_2'),
    city:valOf(prefix+'-city'),
    state:valOf(prefix+'-state'),
    postcode:valOf(prefix+'-postcode'),
    country:valOf(prefix+'-country')||'US',
    phone:valOf(prefix+'-phone')
  };
  if(includeEmail)o.email=valOf('email');
  return o;
}
function collectAddresses(){
  var sameCb=document.getElementById('use-same-billing');
  var useSame=st.needsShipping&&(!sameCb||sameCb.checked);
  if(st.needsShipping){
    var ship=readAddress('shipping',false);
    var bill=useSame?Object.assign({},ship,{email:valOf('email')}):readAddress('billing',true);
    return {billing:bill,shipping:ship,useSame:useSame};
  }
  var b=readAddress('billing',true);
  return {billing:b,shipping:null,useSame:true};
}
function updateStateField(prefix,cc){
  var wrap=root.querySelector('[data-wprs-state-wrap="'+prefix+'"]');
  if(!wrap)return;
  var prev=valOf(prefix+'-state');
  var list=(st.statesMap&&st.statesMap[cc])||[];
  if(list.length){
    wrap.className='wc-block-components-address-form__state wc-block-components-state-input';
    var opts='<option value="">Select a state</option>';
    var matched=false;
    list.forEach(function(pair){
      var sel=pair[0]===prev;if(sel)matched=true;
      opts+='<option value="'+esc(pair[0])+'"'+(sel?' selected':'')+'>'+esc(pair[1])+'</option>';
    });
    wrap.innerHTML='<div class="wc-blocks-components-select"><div class="wc-blocks-components-select__container"><label for="'+prefix+'-state" class="wc-blocks-components-select__label">State</label><select size="1" class="wc-blocks-components-select__select" id="'+prefix+'-state" name="'+prefix+'_state" aria-invalid="false" autocomplete="section-'+prefix+' '+prefix+' address-level1">'+opts+'</select>'+SEL_CHEV+'</div></div>';
    if(!matched){var selEl=document.getElementById(prefix+'-state');if(selEl)selEl.value='';}
  }else{
    wrap.className='wc-block-components-text-input wc-block-components-address-form__state wc-block-components-state-input'+(prev?' is-active':'');
    wrap.innerHTML='<input type="text" id="'+prefix+'-state" name="'+prefix+'_state" autocomplete="section-'+prefix+' '+prefix+' address-level1" aria-label="State / County (optional)" aria-invalid="false" value="'+esc(prev)+'"><label for="'+prefix+'-state">State / County (optional)</label>';
  }
  var pcLbl=root.querySelector('[data-wprs-postcode-label="'+prefix+'"]');
  var pcInp=document.getElementById(prefix+'-postcode');
  var lbl=(st.postcodeLabels&&st.postcodeLabels[cc])||'Postal code';
  if(pcLbl)pcLbl.textContent=lbl;
  if(pcInp)pcInp.setAttribute('aria-label',lbl);
}
function renderShippingRadios(cart){
  var box=document.getElementById('wprs-checkout-shipping-options');
  var fs=document.getElementById('shipping-option');
  if(!box||!fs)return;
  var rates=(cart.shipping_rates&&cart.shipping_rates[0]&&cart.shipping_rates[0].shipping_rates)||[];
  if(!rates.length){fs.hidden=true;box.innerHTML='';return;}
  fs.hidden=false;
  var hasSel=rates.some(function(r){return r.selected;});
  var h='<div class="wc-block-components-shipping-rates-control"><div class="wc-block-components-shipping-rates-control__package"><div class="wc-block-components-radio-control wc-block-components-radio-control--highlight-checked">';
  rates.forEach(function(r,i){
    var sel=r.selected||(!hasSel&&i===0),rp=centsOf(r.price),id='radio-control-shipping-'+i;
    var cls='wc-block-components-radio-control__option'+(sel?' wc-block-components-radio-control__option-checked wc-block-components-radio-control__option--checked-option-highlighted':'');
    var pHtml=rp===0?'<span class="wc-block-checkout__shipping-option--free">FREE</span>':fmtMoney(rp,cart.totals,'');
    h+='<label class="'+cls+'" for="'+id+'"><input id="'+id+'" class="wc-block-components-radio-control__input" type="radio" name="wprs-shipping-rate" value="'+esc(r.rate_id)+'"'+(sel?' checked':'')+'><div class="wc-block-components-radio-control__option-layout"><div class="wc-block-components-radio-control__label-group"><span class="wc-block-components-radio-control__label">'+esc(r.name)+'</span><span class="wc-block-components-radio-control__secondary-label">'+pHtml+'</span></div></div></label>';
  });
  h+='</div></div></div>';
  box.innerHTML=h;
}
function patchSummary(cart){
  st.cart=cart;
  var t=cart.totals||{},sub=centsOf(t.total_items),disc=centsOf(t.total_discount),tax=centsOf(t.total_tax),tot=centsOf(t.total_price);
  var coupons=cart.coupons||[];
  var rates=(cart.shipping_rates&&cart.shipping_rates[0]&&cart.shipping_rates[0].shipping_rates)||[];
  var h='<div class="wp-block-woocommerce-checkout-order-summary-subtotal-block wc-block-components-totals-wrapper"><div class="wc-block-components-totals-item"><span class="wc-block-components-totals-item__label">Subtotal</span>'+fmtMoney(sub,t,'wc-block-components-totals-item__value')+'<div class="wc-block-components-totals-item__description"></div></div></div>';
  if(disc>0||coupons.length){
    var chips='';
    if(coupons.length){
      chips='<ul class="wc-block-components-totals-discount__coupon-list">';
      coupons.forEach(function(c){
        var code=esc(c.code||'');
        chips+='<li class="wc-block-components-totals-discount__coupon-list-item wc-block-components-chip wc-block-components-chip--radius-large"><span aria-hidden="true" class="wc-block-components-chip__text">'+code+'</span><span class="screen-reader-text">Coupon: '+code+'</span><button type="button" class="wc-block-components-chip__remove" data-wprs-remove-coupon="'+code+'" aria-label="Remove coupon &quot;'+code+'&quot;">'+CHIP_X+'</button></li>';
      });
      chips+='</ul>';
    }
    h+='<div class="wp-block-woocommerce-checkout-order-summary-discount-block wc-block-components-totals-wrapper"><div class="wc-block-components-totals-item wc-block-components-totals-discount"><span class="wc-block-components-totals-item__label">Discount</span>'+fmtMoney(disc>0?-disc:0,t,'wc-block-components-totals-item__value')+'<div class="wc-block-components-totals-item__description">'+chips+'</div></div></div>';
  }
  if(rates.length){
    var ch=rates.find(function(r){return r.selected;})||rates[0],cp=centsOf(ch.price);
    var sv=cp===0?'<span class="wc-block-components-totals-item__value"><strong>FREE</strong></span>':fmtMoney(cp,t,'wc-block-components-totals-item__value');
    h+='<div class="wp-block-woocommerce-checkout-order-summary-shipping-block wc-block-components-totals-wrapper"><div class="wc-block-components-totals-item wc-block-components-totals-shipping"><span class="wc-block-components-totals-item__label">Shipping</span>'+sv+'<div class="wc-block-components-totals-item__description">'+esc(ch.name||'Shipping')+'</div></div></div>';
  }
  if(tax>0){
    var tl=(t.tax_lines&&t.tax_lines.length===1&&t.tax_lines[0].name)||'Taxes';
    h+='<div class="wp-block-woocommerce-checkout-order-summary-taxes-block wc-block-components-totals-wrapper"><div class="wc-block-components-totals-item wc-block-components-totals-taxes"><span class="wc-block-components-totals-item__label">'+esc(tl)+'</span>'+fmtMoney(tax,t,'wc-block-components-totals-item__value')+'<div class="wc-block-components-totals-item__description"></div></div></div>';
  }
  var sumEl=document.getElementById('wprs-co-summary-totals');
  if(sumEl)sumEl.innerHTML=h;
  var totEl=document.getElementById('wprs-co-total');
  if(totEl)totEl.innerHTML=fmtMoney(tot,t,'wc-block-components-totals-footer-item-tax-value');
  var titleEl=document.getElementById('wprs-co-title-price');
  if(titleEl)titleEl.innerHTML=fmtMoney(tot,t,'wc-block-components-checkout-order-summary__title-price');
  var pmFs=document.getElementById('payment-method');
  if(pmFs)pmFs.hidden=(cart.needs_payment===false);
  renderShippingRadios(cart);
}
function syncCustomer(){
  var a=collectAddresses();
  var payload={billing_address:a.billing};
  if(a.shipping)payload.shipping_address=a.shipping;
  postApi('cart/update-customer',payload).then(function(cart){patchSummary(cart);}).catch(function(){});
}
function clearFieldError(inp){
  if(!inp)return;
  inp.setAttribute('aria-invalid','false');
  var wrap=inp.closest('.wc-block-components-text-input');
  if(wrap){
    wrap.classList.remove('has-error');
    var err=wrap.querySelector('.wc-block-components-validation-error');
    if(err)err.parentNode.removeChild(err);
  }
}
function setFieldError(inp,msg){
  if(!inp)return;
  inp.setAttribute('aria-invalid','true');
  var wrap=inp.closest('.wc-block-components-text-input');
  if(!wrap)return;
  wrap.classList.add('has-error');
  var err=wrap.querySelector('.wc-block-components-validation-error');
  if(!err){err=document.createElement('div');err.className='wc-block-components-validation-error';err.setAttribute('role','alert');wrap.appendChild(err);}
  err.innerHTML='<p>'+esc(msg)+'</p>';
}
function validateForm(){
  var firstBad=null,errors=[];
  function req(id,msg,check){
    var inp=document.getElementById(id);
    if(!inp)return;
    clearFieldError(inp);
    var v=inp.value.trim();
    if(!v||(check&&!check(v))){
      setFieldError(inp,msg);
      errors.push(msg);
      if(!firstBad)firstBad=inp;
    }
  }
  req('email','Please enter a valid email address.',function(v){return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(v);});
  var a=collectAddresses();
  function reqAddr(prefix){
    req(prefix+'-first_name','Please enter a first name.');
    req(prefix+'-last_name','Please enter a last name.');
    req(prefix+'-address_1','Please enter an address.');
    req(prefix+'-city','Please enter a city.');
    req(prefix+'-postcode','Please enter a valid postal code.');
  }
  if(st.needsShipping){
    reqAddr('shipping');
    if(!a.useSame)reqAddr('billing');
  }else{
    reqAddr('billing');
  }
  if(firstBad){
    showNotice(errors[0],'error');
    firstBad.focus();
    firstBad.scrollIntoView({behavior:'smooth',block:'center'});
    return false;
  }
  showNotice('');
  return true;
}

root.addEventListener('click',function(e){
  var a2=e.target.closest('[data-wprs-addr2-toggle]');
  if(a2){
    var p=a2.getAttribute('data-wprs-addr2-toggle');
    var wrap=root.querySelector('[data-wprs-addr2-wrap="'+p+'"]');
    a2.hidden=true;
    if(wrap){wrap.hidden=false;var i=wrap.querySelector('input');if(i)i.focus();}
    return;
  }
  var cToggle=e.target.closest('[data-wprs-coupon-toggle]');
  if(cToggle){
    var exp=cToggle.getAttribute('aria-expanded')==='true';
    var panel=cToggle.parentNode.querySelector('[data-wprs-coupon-panel]');
    cToggle.setAttribute('aria-expanded',exp?'false':'true');
    if(panel){panel.hidden=exp;if(!exp){var ci=panel.querySelector('[data-wprs-coupon-input]');if(ci)ci.focus();}}
    return;
  }
  var rmC=e.target.closest('[data-wprs-remove-coupon]');
  if(rmC){
    var code=rmC.getAttribute('data-wprs-remove-coupon');
    rmC.disabled=true;
    postApi('cart/remove-coupon',{code:code}).then(function(cart){showNotice('');patchSummary(cart);}).catch(function(err){rmC.disabled=false;showNotice(err.message,'error');});
    return;
  }
  var sumT=e.target.closest('[data-wprs-summary-toggle]');
  if(sumT){
    sumT.classList.toggle('is-open');
    var sc=root.querySelector('[data-wprs-summary-content]');
    if(sc)sc.classList.toggle('is-open');
  }
});
root.addEventListener('keydown',function(e){
  var t=e.target.closest('[data-wprs-coupon-toggle],[data-wprs-addr2-toggle]');
  if(t&&(e.key==='Enter'||e.key===' ')){e.preventDefault();t.click();}
});
root.addEventListener('change',function(e){
  var el=e.target;
  if(el.hasAttribute('data-wprs-country')){
    updateStateField(el.getAttribute('data-wprs-country'),el.value);
    syncCustomer();
    return;
  }
  if(el.id==='shipping-state'||el.id==='billing-state'){syncCustomer();return;}
  if(el.id==='use-same-billing'){
    var bf=document.getElementById('billing-fields');
    if(bf)bf.hidden=el.checked;
    syncCustomer();
    return;
  }
  if(el.id==='wprs-order-note-toggle'){
    var box=document.getElementById('wprs-order-note-box');
    if(box){box.hidden=!el.checked;if(el.checked){var ta=document.getElementById('order-notes');if(ta)ta.focus();}}
    return;
  }
  if(el.name==='wprs-shipping-rate'){
    Array.prototype.slice.call(root.querySelectorAll('input[name="wprs-shipping-rate"]')).forEach(function(r){
      var lbl=r.closest('label');
      if(lbl){
        lbl.classList.toggle('wc-block-components-radio-control__option-checked',r.checked);
        lbl.classList.toggle('wc-block-components-radio-control__option--checked-option-highlighted',r.checked);
      }
    });
    postApi('cart/select-shipping-rate',{package_id:0,rate_id:el.value}).then(function(cart){patchSummary(cart);}).catch(function(err){showNotice(err.message,'error');});
    return;
  }
  if(el.name==='radio-control-wc-payment-method-options'){
    Array.prototype.slice.call(root.querySelectorAll('[data-wprs-pm-option]')).forEach(function(opt){
      var r=opt.querySelector('input[type="radio"]'),lbl=opt.querySelector('label'),desc=opt.querySelector('[data-wprs-pm-desc]');
      var on=!!(r&&r.checked);
      opt.classList.toggle('wc-block-components-radio-control-accordion-option--checked-option-highlighted',on);
      if(lbl)lbl.classList.toggle('wc-block-components-radio-control__option-checked',on);
      if(desc)desc.hidden=!on;
    });
  }
});
root.addEventListener('focusin',function(e){var w=e.target.closest('.wc-block-components-text-input');if(w)syncFloat(w);});
root.addEventListener('focusout',function(e){
  var el=e.target;
  var w=el.closest('.wc-block-components-text-input');
  if(w)syncFloat(w);
  if(el.id==='shipping-postcode'||el.id==='billing-postcode'||el.id==='shipping-state'||el.id==='billing-state'){syncCustomer();}
});
root.addEventListener('input',function(e){
  clearFieldError(e.target);
  var w=e.target.closest('.wc-block-components-text-input');
  if(w)syncFloat(w);
});
root.addEventListener('submit',function(e){
  var cForm=e.target.closest('[data-wprs-coupon-form]');
  if(cForm){
    e.preventDefault();
    var inp=cForm.querySelector('[data-wprs-coupon-input]');
    var wrap=inp&&inp.closest('.wc-block-components-text-input');
    var btn=cForm.querySelector('button[type="submit"]');
    var code=(inp&&inp.value||'').trim();
    if(!code){if(wrap)wrap.classList.add('has-error');showNotice('Please enter a coupon code.','error');return;}
    if(btn)btn.disabled=true;
    postApi('cart/apply-coupon',{code:code}).then(function(cart){
      if(btn)btn.disabled=false;
      if(wrap)wrap.classList.remove('has-error');
      if(inp){inp.value='';syncFloat(wrap);}
      showNotice('');
      patchSummary(cart);
    }).catch(function(err){
      if(btn)btn.disabled=false;
      if(wrap)wrap.classList.add('has-error');
      showNotice(err.message,'error');
    });
  }
});
form.addEventListener('submit',function(e){
  e.preventDefault();
  if(!validateForm())return;
  var btn=document.getElementById('wprs-place-order-btn');
  var btnText=btn&&btn.querySelector('.wc-block-components-checkout-place-order-button__text');
  if(btn)btn.disabled=true;
  if(btnText)btnText.textContent='Processing\u2026';
  var a=collectAddresses();
  var pmEl=form.querySelector('input[name="radio-control-wc-payment-method-options"]:checked');
  var noteCb=document.getElementById('wprs-order-note-toggle');
  var noteTa=document.getElementById('order-notes');
  var payload={
    billing_address:a.billing,
    shipping_address:a.shipping||a.billing,
    payment_method:pmEl?pmEl.value:'',
    customer_note:(noteCb&&noteCb.checked&&noteTa)?noteTa.value.trim():'',
    create_account:false
  };
  postApi('checkout',payload).then(function(res){
    var url=res&&res.payment_result&&res.payment_result.redirect_url;
    if(!url&&res&&res.order_id){
      url=st.siteBase+'/checkout/order-received/'+res.order_id+'/?key='+encodeURIComponent(res.order_key||'');
    }
    if(url){window.location.href=url;return;}
    if(btn)btn.disabled=false;
    if(btnText)btnText.textContent='Place Order';
  }).catch(function(err){
    if(btn)btn.disabled=false;
    if(btnText)btnText.textContent='Place Order';
    showNotice(err.message,'error');
  });
});
})();"#;

// ---------------------------------------------------------------------------
// Legacy React Block Cart & Checkout (`?wc_blocks=1` opt-in)
// ---------------------------------------------------------------------------

fn render_legacy_react_cart_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    settings: &CommerceSettings,
) -> PluginFrontendResponse {
    let (session_key, is_new) = resolve_session_key(cx, &req.cookies, req.header("cart-token"));
    let session = if is_new {
        CartSession::new(session_key.clone())
    } else {
        load_session(cx, &session_key).unwrap_or_else(|_| CartSession::new(session_key.clone()))
    };

    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');
    let store_api_nonce = cx.host_create_nonce("wc_store_api");
    let wp_rest_nonce = cx.host_create_nonce("wp_rest");
    let now_unix = cx.host_unix_time();

    let cart_json = build_store_api_cart_payload(cx, &session, settings, site_base);
    let mut wc_settings = crate::wc_settings_js::build_storefront_wc_settings_json(cx, settings);
    if let Some(obj) = wc_settings.as_object_mut() {
        obj.insert("isCheckoutBlock".into(), json!(false));
        obj.insert(
            "preloadedApiRequestPaths".into(),
            json!(["/wc/store/v1/cart"]),
        );
    }

    let preload_map = build_preload_map(
        cx.host_current_user_id(),
        &session_key,
        &store_api_nonce,
        now_unix,
        &cart_json,
        None,
    );

    let extra_head = format!(
        "<link rel=\"stylesheet\" id=\"wc-blocks-style-all-products-css\" href=\"{base}/client/blocks/all-products.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-cart-css\" href=\"{base}/client/blocks/cart.css?ver=wc-{ver}\" media=\"all\" />",
        base = WC_ASSETS_BASE,
        ver = WC_ASSET_VERSION,
    );

    let main_html = render_cart_block_mount(site_base);
    let extra_footer = render_blocks_scripts(
        site_base,
        &wp_rest_nonce,
        &store_api_nonce,
        now_unix,
        &wc_settings,
        &preload_map,
        BlocksPageScripts::Cart,
        settings,
    );

    let html = render_in_active_theme_with_context(
        cx,
        settings,
        StorefrontPageKind::Cart,
        "Cart",
        &[],
        &extra_head,
        &main_html,
        &extra_footer,
        ThemeHydration {
            session: Some(&session),
            cart_json: Some(&cart_json),
            products: Some(&[]),
        },
    );
    let mut resp = PluginFrontendResponse::html(200, html);
    if is_new {
        resp = resp.with_cookie(session_cookie_header(
            &session_key,
            site_base.starts_with("https://"),
        ));
    }
    resp
}

fn render_legacy_react_checkout_page<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    settings: &CommerceSettings,
) -> PluginFrontendResponse {
    let (session_key, is_new) = resolve_session_key(cx, &req.cookies, req.header("cart-token"));
    let session = if is_new {
        CartSession::new(session_key.clone())
    } else {
        load_session(cx, &session_key).unwrap_or_else(|_| CartSession::new(session_key.clone()))
    };

    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');
    let store_api_nonce = cx.host_create_nonce("wc_store_api");
    let wp_rest_nonce = cx.host_create_nonce("wp_rest");
    let now_unix = cx.host_unix_time();

    let cart_json = build_store_api_cart_payload(cx, &session, settings, site_base);
    let checkout_json = build_store_api_checkout_payload(cx, &session, settings, &cart_json);

    let mut wc_settings = crate::wc_settings_js::build_storefront_wc_settings_json(cx, settings);
    if let Some(obj) = wc_settings.as_object_mut() {
        obj.insert("isCheckoutBlock".into(), json!(true));
        obj.insert("checkoutData".into(), checkout_json.clone());
        obj.insert(
            "preloadedApiRequestPaths".into(),
            json!(["/wc/store/v1/cart", "/wc/store/v1/checkout"]),
        );
    }

    let preload_map = build_preload_map(
        cx.host_current_user_id(),
        &session_key,
        &store_api_nonce,
        now_unix,
        &cart_json,
        Some(&checkout_json),
    );

    let extra_head = format!(
        "<link rel=\"stylesheet\" id=\"wc-blocks-style-cart-link-css\" href=\"{base}/client/blocks/cart-link.css?ver=wc-{ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"wc-blocks-style-checkout-css\" href=\"{base}/client/blocks/checkout.css?ver=wc-{ver}\" media=\"all\" />",
        base = WC_ASSETS_BASE,
        ver = WC_ASSET_VERSION,
    );

    let main_html = render_checkout_block_mount();
    let extra_footer = render_blocks_scripts(
        site_base,
        &wp_rest_nonce,
        &store_api_nonce,
        now_unix,
        &wc_settings,
        &preload_map,
        BlocksPageScripts::Checkout,
        settings,
    );

    let html = render_in_active_theme_with_context(
        cx,
        settings,
        StorefrontPageKind::Checkout,
        "Checkout",
        &[],
        &extra_head,
        &main_html,
        &extra_footer,
        ThemeHydration {
            session: Some(&session),
            cart_json: Some(&cart_json),
            products: Some(&[]),
        },
    );
    let mut resp = PluginFrontendResponse::html(200, html);
    if is_new {
        resp = resp.with_cookie(session_cookie_header(
            &session_key,
            site_base.starts_with("https://"),
        ));
    }
    resp
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlocksPageScripts {
    Cart,
    Checkout,
}

fn render_cart_block_mount(site_base: &str) -> String {
    format!(
        "<div data-block-name=\"woocommerce/store-notices\" class=\"wc-block-store-notices woocommerce alignwide wp-block-woocommerce-store-notices\"><div class=\"woocommerce-notices-wrapper\"></div></div>\n\
         <h1 class=\"alignwide wp-block-post-title\">Cart</h1>\n\
         <div class=\"entry-content alignwide wp-block-post-content is-layout-flow wp-block-post-content-is-layout-flow\">\n\
           <div data-block-name=\"woocommerce/cart\" class=\"wp-block-woocommerce-cart alignwide is-loading\">\n\
             <div data-block-name=\"woocommerce/filled-cart-block\" class=\"wp-block-woocommerce-filled-cart-block\">\n\
               <div data-block-name=\"woocommerce/cart-items-block\" class=\"wp-block-woocommerce-cart-items-block\">\n\
                 <div data-block-name=\"woocommerce/cart-line-items-block\" class=\"wp-block-woocommerce-cart-line-items-block\"></div>\n\
               </div>\n\
               <div data-block-name=\"woocommerce/cart-totals-block\" class=\"wp-block-woocommerce-cart-totals-block\">\n\
                 <div data-block-name=\"woocommerce/cart-order-summary-block\" class=\"wp-block-woocommerce-cart-order-summary-block\">\n\
                   <div data-block-name=\"woocommerce/cart-order-summary-heading-block\" class=\"wp-block-woocommerce-cart-order-summary-heading-block\"></div>\n\
                   <div data-block-name=\"woocommerce/cart-order-summary-coupon-form-block\" class=\"wp-block-woocommerce-cart-order-summary-coupon-form-block\"></div>\n\
                   <div data-block-name=\"woocommerce/cart-order-summary-totals-block\" class=\"wp-block-woocommerce-cart-order-summary-totals-block\">\n\
                     <div data-block-name=\"woocommerce/cart-order-summary-subtotal-block\" class=\"wp-block-woocommerce-cart-order-summary-subtotal-block\"></div>\n\
                     <div data-block-name=\"woocommerce/cart-order-summary-discount-block\" class=\"wp-block-woocommerce-cart-order-summary-discount-block\"></div>\n\
                     <div data-block-name=\"woocommerce/cart-order-summary-fee-block\" class=\"wp-block-woocommerce-cart-order-summary-fee-block\"></div>\n\
                     <div data-block-name=\"woocommerce/cart-order-summary-shipping-block\" class=\"wp-block-woocommerce-cart-order-summary-shipping-block\"></div>\n\
                     <div data-block-name=\"woocommerce/cart-order-summary-taxes-block\" class=\"wp-block-woocommerce-cart-order-summary-taxes-block\"></div>\n\
                   </div>\n\
                 </div>\n\
                 <div data-block-name=\"woocommerce/cart-express-payment-block\" class=\"wp-block-woocommerce-cart-express-payment-block\"></div>\n\
                 <div data-block-name=\"woocommerce/proceed-to-checkout-block\" class=\"wp-block-woocommerce-proceed-to-checkout-block\"></div>\n\
                 <div data-block-name=\"woocommerce/cart-accepted-payment-methods-block\" class=\"wp-block-woocommerce-cart-accepted-payment-methods-block\"></div>\n\
               </div>\n\
             </div>\n\
             <div data-block-name=\"woocommerce/empty-cart-block\" class=\"wp-block-woocommerce-empty-cart-block\">\n\
               <h2 class=\"wp-block-heading has-text-align-center wc-block-cart__empty-cart__title\">Your cart is currently empty!</h2>\n\
               <div class=\"wp-block-buttons is-content-justification-center is-layout-flex\">\n\
                 <div class=\"wp-block-button\"><a class=\"wp-block-button__link wp-element-button\" href=\"{base}/shop/\">Return to shop</a></div>\n\
               </div>\n\
             </div>\n\
           </div>\n\
         </div>",
        base = esc(site_base),
    )
}

fn render_checkout_block_mount() -> String {
    String::from(
        "<div data-block-name=\"woocommerce/store-notices\" class=\"wc-block-store-notices woocommerce alignwide wp-block-woocommerce-store-notices\"><div class=\"woocommerce-notices-wrapper\"></div></div>\n\
         <div class=\"entry-content alignwide wp-block-post-content is-layout-flow wp-block-post-content-is-layout-flow\">\n\
           <div data-block-name=\"woocommerce/checkout\" class=\"wp-block-woocommerce-checkout alignwide wc-block-checkout is-loading\">\n\
             <div data-block-name=\"woocommerce/checkout-fields-block\" class=\"wp-block-woocommerce-checkout-fields-block\">\n\
               <div data-block-name=\"woocommerce/checkout-express-payment-block\" class=\"wp-block-woocommerce-checkout-express-payment-block\"></div>\n\
               <div data-block-name=\"woocommerce/checkout-contact-information-block\" class=\"wp-block-woocommerce-checkout-contact-information-block\"></div>\n\
               <div data-block-name=\"woocommerce/checkout-shipping-method-block\" class=\"wp-block-woocommerce-checkout-shipping-method-block\"></div>\n\
               <div data-block-name=\"woocommerce/checkout-pickup-options-block\" class=\"wp-block-woocommerce-checkout-pickup-options-block\"></div>\n\
               <div data-block-name=\"woocommerce/checkout-shipping-address-block\" class=\"wp-block-woocommerce-checkout-shipping-address-block\"></div>\n\
               <div data-block-name=\"woocommerce/checkout-billing-address-block\" class=\"wp-block-woocommerce-checkout-billing-address-block\"></div>\n\
               <div data-block-name=\"woocommerce/checkout-shipping-methods-block\" class=\"wp-block-woocommerce-checkout-shipping-methods-block\"></div>\n\
               <div data-block-name=\"woocommerce/checkout-payment-block\" class=\"wp-block-woocommerce-checkout-payment-block\"></div>\n\
               <div data-block-name=\"woocommerce/checkout-additional-information-block\" class=\"wp-block-woocommerce-checkout-additional-information-block\"></div>\n\
               <div data-block-name=\"woocommerce/checkout-order-note-block\" class=\"wp-block-woocommerce-checkout-order-note-block\"></div>\n\
               <div data-block-name=\"woocommerce/checkout-terms-block\" class=\"wp-block-woocommerce-checkout-terms-block\"></div>\n\
               <div data-block-name=\"woocommerce/checkout-actions-block\" class=\"wp-block-woocommerce-checkout-actions-block\"></div>\n\
             </div>\n\
             <div data-block-name=\"woocommerce/checkout-totals-block\" class=\"wp-block-woocommerce-checkout-totals-block\">\n\
               <div data-block-name=\"woocommerce/checkout-order-summary-block\" class=\"wp-block-woocommerce-checkout-order-summary-block\">\n\
                 <div data-block-name=\"woocommerce/checkout-order-summary-cart-items-block\" class=\"wp-block-woocommerce-checkout-order-summary-cart-items-block\"></div>\n\
                 <div data-block-name=\"woocommerce/checkout-order-summary-coupon-form-block\" class=\"wp-block-woocommerce-checkout-order-summary-coupon-form-block\"></div>\n\
                 <div data-block-name=\"woocommerce/checkout-order-summary-totals-block\" class=\"wp-block-woocommerce-checkout-order-summary-totals-block\">\n\
                   <div data-block-name=\"woocommerce/checkout-order-summary-subtotal-block\" class=\"wp-block-woocommerce-checkout-order-summary-subtotal-block\"></div>\n\
                   <div data-block-name=\"woocommerce/checkout-order-summary-discount-block\" class=\"wp-block-woocommerce-checkout-order-summary-discount-block\"></div>\n\
                   <div data-block-name=\"woocommerce/checkout-order-summary-fee-block\" class=\"wp-block-woocommerce-checkout-order-summary-fee-block\"></div>\n\
                   <div data-block-name=\"woocommerce/checkout-order-summary-shipping-block\" class=\"wp-block-woocommerce-checkout-order-summary-shipping-block\"></div>\n\
                   <div data-block-name=\"woocommerce/checkout-order-summary-taxes-block\" class=\"wp-block-woocommerce-checkout-order-summary-taxes-block\"></div>\n\
                 </div>\n\
               </div>\n\
             </div>\n\
           </div>\n\
         </div>",
    )
}

#[allow(clippy::too_many_arguments)]
fn render_blocks_scripts(
    site_base: &str,
    wp_rest_nonce: &str,
    store_api_nonce: &str,
    now_unix: i64,
    wc_settings: &JsonValue,
    preload_map: &JsonValue,
    page: BlocksPageScripts,
    settings: &CommerceSettings,
) -> String {
    let rest_root = format!("{site_base}/wp-json/");
    let encoded_settings = js_encode_uri_component(&wc_settings.to_string());
    let encoded_preload = js_encode_uri_component(&preload_map.to_string());

    let mut out = String::with_capacity(8192);
    let push_script = |buf: &mut String, id: &str, src: &str| {
        let _ = writeln!(buf, "<script src=\"{src}\" id=\"{id}\"></script>");
    };

    // Exact topological script order captured from live WooCommerce 11.3.1 (/cart/ & /checkout/).
    push_script(
        &mut out,
        "wp-polyfill-js",
        "/wp-includes/js/dist/vendor/wp-polyfill.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-hooks-js",
        "/wp-includes/js/dist/hooks.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-i18n-js",
        "/wp-includes/js/dist/i18n.min.js?ver=6.9",
    );
    let _ = writeln!(
        out,
        "<script id=\"wp-i18n-js-after\">wp.i18n.setLocaleData( {{ 'text direction\\u0004ltr': [ 'ltr' ] }} );</script>"
    );

    push_script(
        &mut out,
        "wc-cart-checkout-vendors-js",
        &format!(
            "{WC_ASSETS_BASE}/client/blocks/wc-cart-checkout-vendors-frontend.js?ver=wc-{WC_ASSET_VERSION}"
        ),
    );
    push_script(
        &mut out,
        "wc-cart-checkout-base-js",
        &format!(
            "{WC_ASSETS_BASE}/client/blocks/wc-cart-checkout-base-frontend.js?ver=wc-{WC_ASSET_VERSION}-fast"
        ),
    );
    push_script(
        &mut out,
        "react-js",
        "/wp-includes/js/dist/vendor/react.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "react-jsx-runtime-js",
        "/wp-includes/js/dist/vendor/react-jsx-runtime.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "react-dom-js",
        "/wp-includes/js/dist/vendor/react-dom.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wc-types-js",
        &format!("{WC_ASSETS_BASE}/client/blocks/wc-types.js?ver=wc-{WC_ASSET_VERSION}"),
    );
    push_script(
        &mut out,
        "wc-blocks-checkout-events-js",
        &format!(
            "{WC_ASSETS_BASE}/client/blocks/blocks-checkout-events.js?ver=wc-{WC_ASSET_VERSION}"
        ),
    );
    push_script(
        &mut out,
        "wp-private-apis-js",
        "/wp-includes/js/dist/private-apis.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-url-js",
        "/wp-includes/js/dist/url.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-api-fetch-js",
        "/wp-includes/js/dist/api-fetch.min.js?ver=6.9",
    );
    let _ = writeln!(
        out,
        "<script id=\"wp-api-fetch-js-after\">\n\
         wp.apiFetch.use( wp.apiFetch.createRootURLMiddleware( {root} ) );\n\
         wp.apiFetch.nonceMiddleware = wp.apiFetch.createNonceMiddleware( {nonce} );\n\
         wp.apiFetch.use( wp.apiFetch.nonceMiddleware );\n\
         wp.apiFetch.nonceEndpoint = {ep};\n\
         </script>",
        root = serde_json::to_string(&rest_root).unwrap_or_else(|_| "\"/wp-json/\"".into()),
        nonce = serde_json::to_string(wp_rest_nonce).unwrap_or_else(|_| "\"\"".into()),
        ep = serde_json::to_string(&format!(
            "{site_base}/wp-admin/admin-ajax.php?action=rest-nonce"
        ))
        .unwrap_or_else(|_| "\"/wp-admin/admin-ajax.php?action=rest-nonce\"".into()),
    );

    let _ = writeln!(
        out,
        "<script id=\"wc-settings-js-before\">\n\
         var wcSettings = JSON.parse( decodeURIComponent( '{encoded_settings}' ) );\n\
         var __wprsPreload = JSON.parse( decodeURIComponent( '{encoded_preload}' ) );\n\
         wp.apiFetch.use( wp.apiFetch.createPreloadingMiddleware( __wprsPreload ) );\n\
         </script>"
    );
    push_script(
        &mut out,
        "wc-settings-js",
        &format!("{WC_ASSETS_BASE}/client/blocks/wc-settings.js?ver=wc-{WC_ASSET_VERSION}"),
    );

    push_script(
        &mut out,
        "wp-deprecated-js",
        "/wp-includes/js/dist/deprecated.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-dom-js",
        "/wp-includes/js/dist/dom.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-escape-html-js",
        "/wp-includes/js/dist/escape-html.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-element-js",
        "/wp-includes/js/dist/element.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-is-shallow-equal-js",
        "/wp-includes/js/dist/is-shallow-equal.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-keycodes-js",
        "/wp-includes/js/dist/keycodes.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-priority-queue-js",
        "/wp-includes/js/dist/priority-queue.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-undo-manager-js",
        "/wp-includes/js/dist/undo-manager.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-compose-js",
        "/wp-includes/js/dist/compose.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-redux-routine-js",
        "/wp-includes/js/dist/redux-routine.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-data-js",
        "/wp-includes/js/dist/data.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wc-blocks-registry-js",
        &format!("{WC_ASSETS_BASE}/client/blocks/wc-blocks-registry.js?ver=wc-{WC_ASSET_VERSION}"),
    );
    push_script(
        &mut out,
        "wp-data-controls-js",
        "/wp-includes/js/dist/data-controls.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-html-entities-js",
        "/wp-includes/js/dist/html-entities.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-dom-ready-js",
        "/wp-includes/js/dist/dom-ready.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-a11y-js",
        "/wp-includes/js/dist/a11y.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "moment-js",
        "/wp-includes/js/dist/vendor/moment.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-date-js",
        "/wp-includes/js/dist/date.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-primitives-js",
        "/wp-includes/js/dist/primitives.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-rich-text-js",
        "/wp-includes/js/dist/rich-text.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-theme-js",
        "/wp-includes/js/dist/theme.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-warning-js",
        "/wp-includes/js/dist/warning.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-components-js",
        "/wp-includes/js/dist/components.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-notices-js",
        "/wp-includes/js/dist/notices.min.js?ver=6.9",
    );

    let _ = writeln!(
        out,
        "<script id=\"wc-blocks-middleware-js-before\">\n\
         var wcBlocksMiddlewareConfig = {{ storeApiNonce: {nonce}, wcStoreApiNonceTimestamp: '{now_unix}' }};\n\
         </script>",
        nonce = serde_json::to_string(store_api_nonce).unwrap_or_else(|_| "\"\"".into()),
    );
    push_script(
        &mut out,
        "wc-blocks-middleware-js",
        &format!(
            "{WC_ASSETS_BASE}/client/blocks/wc-blocks-middleware.js?ver=wc-{WC_ASSET_VERSION}"
        ),
    );
    push_script(
        &mut out,
        "wc-blocks-data-store-js",
        &format!("{WC_ASSETS_BASE}/client/blocks/wc-blocks-data.js?ver=wc-{WC_ASSET_VERSION}"),
    );
    let _ = writeln!(
        out,
        "<script id=\"wc-blocks-data-store-js-after\">\n\
         (function(){{\n\
           try{{\n\
             var d=window.wp&&wp.data&&wp.data.dispatch&&wp.data.dispatch('wc/store/cart');\n\
             var c=window.__wprsPreload&&window.__wprsPreload['/wc/store/v1/cart'];\n\
             if(d&&c&&c.body){{\n\
               d.receiveCart(c.body);\n\
               d.startResolution('getCartData',[]);\n\
               d.finishResolution('getCartData',[]);\n\
               d.startResolution('getCartTotals',[]);\n\
               d.finishResolution('getCartTotals',[]);\n\
             }}\n\
             delete window.__wprsPreload;\n\
           }}catch(e){{}}\n\
         }})();\n\
         </script>"
    );
    push_script(
        &mut out,
        "wc-sanitize-js",
        &format!("{WC_ASSETS_BASE}/client/admin/sanitize/index.js?ver=wc-{WC_ASSET_VERSION}"),
    );
    push_script(
        &mut out,
        "wc-blocks-components-js",
        &format!("{WC_ASSETS_BASE}/client/blocks/blocks-components.js?ver=wc-{WC_ASSET_VERSION}"),
    );
    push_script(
        &mut out,
        "wc-blocks-checkout-js",
        &format!("{WC_ASSETS_BASE}/client/blocks/blocks-checkout.js?ver=wc-{WC_ASSET_VERSION}"),
    );
    push_script(
        &mut out,
        "wc-blocks-shared-context-js",
        &format!(
            "{WC_ASSETS_BASE}/client/blocks/wc-blocks-shared-context.js?ver=wc-{WC_ASSET_VERSION}"
        ),
    );
    push_script(
        &mut out,
        "wc-blocks-shared-hocs-js",
        &format!(
            "{WC_ASSETS_BASE}/client/blocks/wc-blocks-shared-hocs.js?ver=wc-{WC_ASSET_VERSION}"
        ),
    );
    push_script(
        &mut out,
        "wc-price-format-js",
        &format!("{WC_ASSETS_BASE}/client/blocks/price-format.js?ver=wc-{WC_ASSET_VERSION}"),
    );
    push_script(
        &mut out,
        "wp-autop-js",
        "/wp-includes/js/dist/autop.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-plugins-js",
        "/wp-includes/js/dist/plugins.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-style-engine-js",
        "/wp-includes/js/dist/style-engine.min.js?ver=6.9",
    );
    push_script(
        &mut out,
        "wp-wordcount-js",
        "/wp-includes/js/dist/wordcount.min.js?ver=6.9",
    );

    match page {
        BlocksPageScripts::Cart => {
            push_script(
                &mut out,
                "wc-cart-block-frontend-js",
                &format!(
                    "{WC_ASSETS_BASE}/client/blocks/cart-frontend.js?ver=wc-{WC_ASSET_VERSION}"
                ),
            );
        }
        BlocksPageScripts::Checkout => {
            if settings.bacs_enabled {
                push_script(
                    &mut out,
                    "wc-payment-method-bacs-js",
                    &format!(
                        "{WC_ASSETS_BASE}/client/blocks/wc-payment-method-bacs.js?ver=wc-{WC_ASSET_VERSION}"
                    ),
                );
            }
            if settings.cheque_enabled {
                push_script(
                    &mut out,
                    "wc-payment-method-cheque-js",
                    &format!(
                        "{WC_ASSETS_BASE}/client/blocks/wc-payment-method-cheque.js?ver=wc-{WC_ASSET_VERSION}"
                    ),
                );
            }
            if settings.cod_enabled {
                push_script(
                    &mut out,
                    "wc-payment-method-cod-js",
                    &format!(
                        "{WC_ASSETS_BASE}/client/blocks/wc-payment-method-cod.js?ver=wc-{WC_ASSET_VERSION}"
                    ),
                );
            }
            if settings.paypal_enabled {
                push_script(
                    &mut out,
                    "wc-payment-method-paypal-js",
                    &format!(
                        "{WC_ASSETS_BASE}/client/blocks/wc-payment-method-paypal.js?ver=wc-{WC_ASSET_VERSION}"
                    ),
                );
            }
            push_script(
                &mut out,
                "wc-checkout-block-frontend-js",
                &format!(
                    "{WC_ASSETS_BASE}/client/blocks/checkout-frontend.js?ver=wc-{WC_ASSET_VERSION}"
                ),
            );
        }
    }

    out
}

fn build_preload_map(
    user_id: u64,
    session_key: &str,
    store_api_nonce: &str,
    now_unix: i64,
    cart_json: &JsonValue,
    checkout_json: Option<&JsonValue>,
) -> JsonValue {
    let headers = json!({
        "Nonce": store_api_nonce,
        "Nonce-Timestamp": now_unix,
        "User-ID": user_id,
        "Cache-Control": "no-store",
        "Cart-Token": session_key,
    });
    let mut map = JsonMap::new();
    map.insert(
        "/wc/store/v1/cart".into(),
        json!({
            "body": cart_json,
            "headers": headers,
        }),
    );
    if let Some(co) = checkout_json {
        map.insert(
            "/wc/store/v1/checkout".into(),
            json!({
                "body": co,
                "headers": headers,
            }),
        );
    }
    JsonValue::Object(map)
}

fn currency_prefix_suffix(settings: &CommerceSettings, symbol: &str) -> (String, String) {
    match settings.currency_position {
        CurrencyPosition::Left => (symbol.to_owned(), String::new()),
        CurrencyPosition::Right => (String::new(), symbol.to_owned()),
        CurrencyPosition::LeftSpace => (format!("{symbol} "), String::new()),
        CurrencyPosition::RightSpace => (String::new(), format!(" {symbol}")),
    }
}

fn address_to_store_billing_json(
    addr: &Address,
    default_country: &str,
    default_state: &str,
    fallback_email: &str,
) -> JsonValue {
    json!({
        "first_name": addr.first_name,
        "last_name": addr.last_name,
        "company": addr.company,
        "address_1": addr.address_1,
        "address_2": addr.address_2,
        "city": addr.city,
        "state": if addr.state.is_empty() { default_state } else { addr.state.as_str() },
        "postcode": addr.postcode,
        "country": if addr.country.is_empty() { default_country } else { addr.country.as_str() },
        "email": if addr.email.is_empty() { fallback_email } else { addr.email.as_str() },
        "phone": addr.phone,
    })
}

fn address_to_store_shipping_json(
    addr: &Address,
    default_country: &str,
    default_state: &str,
) -> JsonValue {
    json!({
        "first_name": addr.first_name,
        "last_name": addr.last_name,
        "company": addr.company,
        "address_1": addr.address_1,
        "address_2": addr.address_2,
        "city": addr.city,
        "state": if addr.state.is_empty() { default_state } else { addr.state.as_str() },
        "postcode": addr.postcode,
        "country": if addr.country.is_empty() { default_country } else { addr.country.as_str() },
        "phone": addr.phone,
    })
}

/// Build an exact WooCommerce 11.3.1 Store API v1 `/wc/store/v1/cart` JSON object for
/// SSR hydration, Mini-Cart bootstrapping, and legacy React Blocks preloading.
pub fn build_store_api_cart_payload<C: PluginHost>(
    cx: &mut C,
    session: &CartSession,
    settings: &CommerceSettings,
    site_base: &str,
) -> JsonValue {
    let bundle = compute_cart_totals_with_context(cx, session, settings).ok();
    let empty_totals = CartTotals {
        currency: settings.currency.clone(),
        ..Default::default()
    };
    let totals = bundle.as_ref().map_or(&empty_totals, |b| &b.totals);
    let info = currency_info(&totals.currency);
    let (prefix, suffix) = currency_prefix_suffix(settings, info.symbol);
    let precision_scale: i64 = 10_i64.pow(u32::from(6u8.saturating_sub(info.minor_units)));

    let mut items_weight: i64 = 0;
    let items: Vec<JsonValue> = totals
        .lines
        .iter()
        .map(|l| {
            let prod = bundle.as_ref().and_then(|b| b.products.get(&l.product_id));
            let var = bundle
                .as_ref()
                .filter(|_| l.variation_id > 0)
                .and_then(|b| b.variations.get(&l.variation_id));
            let reg_cents = var
                .map(|v| v.regular_price_cents)
                .or_else(|| prod.map(|p| p.regular_price_cents))
                .unwrap_or(l.unit_price_cents)
                .max(l.unit_price_cents);
            let sale_cents = l.unit_price_cents;
            let (prod_type, short_desc, desc, max_qty, backorders_allowed, weight_g) =
                if let Some(p) = prod {
                    let max_q = if p.manage_stock && p.stock_quantity > 0 {
                        p.stock_quantity
                    } else {
                        9999
                    };
                    (
                        if l.variation_id > 0 {
                            "variation".to_owned()
                        } else {
                            p.product_type.as_str().to_owned()
                        },
                        if p.short_description.trim().is_empty() {
                            String::new()
                        } else {
                            format!("<p>{}</p>", esc(p.short_description.trim()))
                        },
                        if p.description.trim().is_empty() {
                            String::new()
                        } else {
                            format!("<p>{}</p>", esc(p.description.trim()))
                        },
                        max_q,
                        p.backorders != "no",
                        i64::from(p.weight_grams.max(0)),
                    )
                } else {
                    (
                        "simple".to_owned(),
                        String::new(),
                        String::new(),
                        9999,
                        false,
                        0,
                    )
                };
            items_weight += weight_g * i64::from(l.quantity.max(0));

            let images = if l.image_url.trim().is_empty() {
                Vec::new()
            } else {
                vec![json!({
                    "id": 0,
                    "src": l.image_url,
                    "thumbnail": l.image_url,
                    "srcset": "",
                    "sizes": "",
                    "name": l.name,
                    "alt": l.name,
                })]
            };

            let variation: Vec<JsonValue> = if l.variation_label.trim().is_empty() {
                Vec::new()
            } else {
                l.variation_label
                    .split(',')
                    .filter_map(|part| {
                        let (k, v) = part.split_once(':')?;
                        Some(json!({
                            "raw_attribute": k.trim(),
                            "attribute": k.trim(),
                            "value": v.trim(),
                        }))
                    })
                    .collect()
            };

            json!({
                "key": l.key,
                "parent_item_key": JsonValue::Null,
                "id": l.product_id,
                "type": prod_type,
                "quantity": l.quantity,
                "quantity_limits": {
                    "minimum": 1,
                    "maximum": max_qty,
                    "multiple_of": 1,
                    "editable": true,
                },
                "name": l.name,
                "short_description": short_desc,
                "description": desc,
                "sku": l.sku,
                "low_stock_remaining": JsonValue::Null,
                "backorders_allowed": backorders_allowed,
                "show_backorder_badge": false,
                "sold_individually": false,
                "permalink": format!("{site_base}/product/{}/", l.slug),
                "images": images,
                "variation": variation,
                "item_data": [],
                "prices": {
                    "price": l.unit_price_cents.to_string(),
                    "regular_price": reg_cents.to_string(),
                    "sale_price": sale_cents.to_string(),
                    "price_range": JsonValue::Null,
                    "currency_code": totals.currency,
                    "currency_symbol": info.symbol,
                    "currency_minor_unit": info.minor_units,
                    "currency_decimal_separator": settings.decimal_sep,
                    "currency_thousand_separator": settings.thousand_sep,
                    "currency_prefix": prefix,
                    "currency_suffix": suffix,
                    "raw_prices": {
                        "precision": 6,
                        "price": (l.unit_price_cents * precision_scale).to_string(),
                        "regular_price": (reg_cents * precision_scale).to_string(),
                        "sale_price": (sale_cents * precision_scale).to_string(),
                    }
                },
                "totals": {
                    "line_subtotal": l.line_subtotal_cents.to_string(),
                    "line_subtotal_tax": "0",
                    "line_total": l.line_subtotal_cents.to_string(),
                    "line_total_tax": "0",
                    "currency_code": totals.currency,
                    "currency_symbol": info.symbol,
                    "currency_minor_unit": info.minor_units,
                    "currency_decimal_separator": settings.decimal_sep,
                    "currency_thousand_separator": settings.thousand_sep,
                    "currency_prefix": prefix,
                    "currency_suffix": suffix,
                },
                "catalog_visibility": "visible",
                "extensions": {},
            })
        })
        .collect();

    let coupons: Vec<JsonValue> = totals
        .coupons
        .iter()
        .map(|c| {
            json!({
                "code": c.code,
                "discount_type": "fixed_cart",
                "totals": {
                    "total_discount": c.discount_cents.to_string(),
                    "total_discount_tax": "0",
                    "currency_code": totals.currency,
                    "currency_symbol": info.symbol,
                    "currency_minor_unit": info.minor_units,
                    "currency_decimal_separator": settings.decimal_sep,
                    "currency_thousand_separator": settings.thousand_sep,
                    "currency_prefix": prefix,
                    "currency_suffix": suffix,
                }
            })
        })
        .collect();

    let default_country = if settings.store_country.trim().is_empty() {
        "US"
    } else {
        settings.store_country.trim()
    };
    let default_state = settings.store_state.trim();
    let uid = cx.host_current_user_id();
    let user_email = if uid > 0 {
        cx.host_user_info(uid).map(|u| u.email).unwrap_or_default()
    } else {
        String::new()
    };
    let billing_json = address_to_store_billing_json(
        &session.customer.billing,
        default_country,
        default_state,
        &user_email,
    );
    let shipping_json =
        address_to_store_shipping_json(&session.customer.shipping, default_country, default_state);

    let chosen_id = totals
        .chosen_shipping
        .as_ref()
        .map_or("", |r| r.id.as_str());
    let shipping_packages = if totals.needs_shipping && !totals.shipping_rates.is_empty() {
        let package_items: Vec<JsonValue> = totals
            .lines
            .iter()
            .filter(|l| !l.virtual_product)
            .map(|l| json!({ "key": l.key, "name": l.name, "quantity": l.quantity }))
            .collect();
        let rates: Vec<JsonValue> = totals
            .shipping_rates
            .iter()
            .enumerate()
            .map(|(idx, r)| {
                let selected = if !chosen_id.is_empty() {
                    r.id == chosen_id
                } else {
                    idx == 0
                };
                json!({
                    "rate_id": r.id,
                    "name": r.label,
                    "description": "",
                    "delivery_time": "",
                    "price": r.cost_cents.to_string(),
                    "taxes": "0",
                    "instance_id": r.method_id.max(0),
                    "method_id": r.method_type,
                    "meta_data": [],
                    "selected": selected,
                    "currency_code": totals.currency,
                    "currency_symbol": info.symbol,
                    "currency_minor_unit": info.minor_units,
                    "currency_decimal_separator": settings.decimal_sep,
                    "currency_thousand_separator": settings.thousand_sep,
                    "currency_prefix": prefix,
                    "currency_suffix": suffix,
                })
            })
            .collect();
        vec![json!({
            "package_id": 0,
            "name": "Shipment 1",
            "destination": {
                "address_1": session.customer.shipping.address_1,
                "address_2": session.customer.shipping.address_2,
                "city": session.customer.shipping.city,
                "state": if session.customer.shipping.state.is_empty() { default_state } else { session.customer.shipping.state.as_str() },
                "postcode": session.customer.shipping.postcode,
                "country": if session.customer.shipping.country.is_empty() { default_country } else { session.customer.shipping.country.as_str() },
            },
            "items": package_items,
            "shipping_rates": rates,
        })]
    } else {
        Vec::new()
    };

    let tax_lines: Vec<JsonValue> = totals
        .tax_lines
        .iter()
        .map(|tl| {
            let pct = (tl.rate_bps as f64) / 100.0;
            json!({
                "name": tl.name,
                "price": tl.amount_cents.to_string(),
                "rate": format!("{pct:.2}%"),
            })
        })
        .collect();

    let payment_methods: Vec<String> = enabled_gateways_with_custom(cx, settings)
        .into_iter()
        .map(|g| g.id)
        .collect();

    let total_shipping_val = if totals.needs_shipping {
        JsonValue::String(totals.shipping_total_cents.to_string())
    } else {
        JsonValue::Null
    };
    let total_shipping_tax_val = if totals.needs_shipping {
        JsonValue::String("0".into())
    } else {
        JsonValue::Null
    };

    json!({
        "items": items,
        "coupons": coupons,
        "fees": [],
        "totals": {
            "total_items": totals.subtotal_cents.to_string(),
            "total_items_tax": "0",
            "total_fees": "0",
            "total_fees_tax": "0",
            "total_discount": totals.discount_total_cents.to_string(),
            "total_discount_tax": "0",
            "total_shipping": total_shipping_val,
            "total_shipping_tax": total_shipping_tax_val,
            "total_price": totals.total_cents.to_string(),
            "total_tax": totals.tax_total_cents.to_string(),
            "tax_lines": tax_lines,
            "currency_code": totals.currency,
            "currency_symbol": info.symbol,
            "currency_minor_unit": info.minor_units,
            "currency_decimal_separator": settings.decimal_sep,
            "currency_thousand_separator": settings.thousand_sep,
            "currency_prefix": prefix,
            "currency_suffix": suffix,
        },
        "shipping_address": shipping_json,
        "billing_address": billing_json,
        "needs_payment": totals.total_cents > 0,
        "needs_shipping": totals.needs_shipping,
        "payment_requirements": ["products"],
        "has_calculated_shipping": !shipping_packages.is_empty(),
        "shipping_rates": shipping_packages,
        "items_count": totals.item_count,
        "items_weight": items_weight,
        "cross_sells": [],
        "errors": [],
        "payment_methods": payment_methods,
        "extensions": {},
    })
}

fn build_store_api_checkout_payload<C: PluginHost>(
    cx: &mut C,
    session: &CartSession,
    settings: &CommerceSettings,
    cart_json: &JsonValue,
) -> JsonValue {
    let default_country = if settings.store_country.trim().is_empty() {
        "US"
    } else {
        settings.store_country.trim()
    };
    let default_state = settings.store_state.trim();
    let uid = cx.host_current_user_id();
    let user_email = if uid > 0 {
        cx.host_user_info(uid).map(|u| u.email).unwrap_or_default()
    } else {
        String::new()
    };
    let billing_json = address_to_store_billing_json(
        &session.customer.billing,
        default_country,
        default_state,
        &user_email,
    );
    let shipping_json =
        address_to_store_shipping_json(&session.customer.shipping, default_country, default_state);
    let default_gateway = enabled_gateways_with_custom(cx, settings)
        .into_iter()
        .next()
        .map(|g| g.id)
        .unwrap_or_default();

    json!({
        "order_id": 0,
        "status": "checkout-draft",
        "order_key": "",
        "order_number": "0",
        "customer_note": "",
        "customer_id": uid,
        "billing_address": billing_json,
        "shipping_address": shipping_json,
        "payment_method": default_gateway,
        "payment_result": JsonValue::Null,
        "additional_fields": {},
        "__experimentalCart": cart_json,
        "extensions": {},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_settings() -> CommerceSettings {
        CommerceSettings {
            currency: "USD".into(),
            currency_position: CurrencyPosition::Left,
            decimal_sep: ".".into(),
            thousand_sep: ",".into(),
            store_country: "US".into(),
            store_state: "CA".into(),
            ..Default::default()
        }
    }

    fn sample_cart_json() -> JsonValue {
        json!({
            "items": [
                {
                    "key": "10:0",
                    "id": 10,
                    "name": "Ceramic Pour-Over Mug",
                    "quantity": 2,
                    "quantity_limits": { "minimum": 1, "maximum": 20, "multiple_of": 1, "editable": true },
                    "short_description": "<p>Stoneware coffee mug.</p>",
                    "permalink": "https://shop.test/product/ceramic-pour-over-mug/",
                    "images": [],
                    "variation": [{ "attribute": "Color", "value": "Sand" }],
                    "prices": {
                        "price": "2000",
                        "regular_price": "2500",
                        "sale_price": "2000"
                    },
                    "totals": {
                        "line_subtotal": "4000",
                        "line_total": "4000"
                    }
                }
            ],
            "coupons": [
                { "code": "save10", "totals": { "total_discount": "500" } }
            ],
            "totals": {
                "total_items": "4000",
                "total_discount": "500",
                "total_shipping": "700",
                "total_tax": "280",
                "total_price": "4480",
                "tax_lines": [{ "name": "CA Sales Tax", "price": "280", "rate": "8.00%" }]
            },
            "billing_address": {
                "first_name": "Ada",
                "last_name": "Lovelace",
                "address_1": "1 Main St",
                "address_2": "",
                "city": "San Francisco",
                "state": "CA",
                "postcode": "94107",
                "country": "US",
                "email": "ada@example.com",
                "phone": ""
            },
            "shipping_address": {
                "first_name": "",
                "last_name": "",
                "address_1": "",
                "address_2": "",
                "city": "",
                "state": "CA",
                "postcode": "",
                "country": "US",
                "phone": ""
            },
            "needs_payment": true,
            "needs_shipping": true,
            "shipping_rates": [
                {
                    "package_id": 0,
                    "name": "Shipment 1",
                    "shipping_rates": [
                        { "rate_id": "flat_rate:1", "name": "Flat rate", "price": "700", "selected": true },
                        { "rate_id": "free_shipping:2", "name": "Free shipping", "price": "0", "selected": false }
                    ]
                }
            ]
        })
    }

    #[test]
    fn money_html_formats_positive_negative_and_thousands() {
        let s = sample_settings();
        assert!(format_money_html(2450, &s, "v").contains("$</span>24.50</bdi>"));
        assert!(format_money_html(-500, &s, "").contains("-<span"));
        assert!(format_money_html(123456, &s, "").contains("1,234.56"));
    }

    #[test]
    fn ssr_cart_renders_filled_and_empty_states() {
        let s = sample_settings();
        let cart = sample_cart_json();
        let html = render_ssr_cart_main(
            &cart,
            &s,
            "https://shop.test",
            "https://shop.test/wp-content/plugins/wprs-commerce/assets/images/placeholder.webp",
        );
        assert!(html.contains("wc-block-cart-items__row"));
        assert!(html.contains("data-key=\"10:0\""));
        assert!(html.contains("Ceramic Pour-Over Mug"));
        assert!(html.contains("Save <span"));
        assert!(html.contains("Color:</span>"));
        assert!(html.contains("wc-block-components-totals-coupon__form"));
        assert!(html.contains("data-wprs-remove-coupon=\"save10\""));
        assert!(html.contains("wprs-cart-shipping"));
        assert!(html.contains("CA Sales Tax"));
        assert!(html.contains("Proceed to Checkout"));
        assert!(!html.contains("is-loading"));

        let empty = json!({ "items": [], "totals": { "total_price": "0" } });
        let empty_html = render_ssr_cart_main(
            &empty,
            &s,
            "https://shop.test",
            "https://shop.test/placeholder.webp",
        );
        assert!(empty_html.contains("wp-block-woocommerce-empty-cart-block"));
        assert!(empty_html.contains("Your cart is currently empty!"));
        assert!(empty_html.contains("Return to shop"));
    }

    #[test]
    fn ssr_checkout_renders_shipping_billing_payment_and_summary() {
        let s = sample_settings();
        let cart = sample_cart_json();
        let gateways = vec![
            PaymentGatewayInfo {
                id: "bacs".into(),
                title: "Direct bank transfer".into(),
                description: "Pay directly into our bank account.".into(),
                instructions: String::new(),
                enabled: true,
                supports: vec!["products".into()],
            },
            PaymentGatewayInfo {
                id: "cod".into(),
                title: "Cash on delivery".into(),
                description: "Pay with cash upon delivery.".into(),
                instructions: String::new(),
                enabled: true,
                supports: vec!["products".into()],
            },
        ];

        let html = render_ssr_checkout_main(
            &cart,
            &gateways,
            &s,
            "https://shop.test",
            "https://shop.test/placeholder.webp",
            true,
        );
        assert!(html.contains("id=\"email\""));
        assert!(html.contains("You are currently checking out as a guest."));
        assert!(html.contains("id=\"shipping-country\""));
        assert!(html.contains("id=\"shipping-state\""));
        assert!(html.contains("id=\"use-same-billing\""));
        assert!(html.contains("id=\"billing-fields\" hidden"));
        assert!(html.contains("id=\"billing-country\""));
        assert!(html.contains("id=\"shipping-option\""));
        assert!(html.contains("Flat rate"));
        assert!(html.contains("Direct bank transfer"));
        assert!(html.contains("Cash on delivery"));
        assert!(html.contains("textarea id=\"order-notes\""));
        assert!(html.contains("wc-block-components-checkout-place-order-button"));
        assert!(html.contains("Order summary"));
        assert!(html.contains("wc-block-components-order-summary-item__quantity"));
        assert!(!html.contains("is-loading"));

        // Virtual cart (needs_shipping = false) reveals Billing address directly.
        let mut virtual_cart = cart;
        virtual_cart["needs_shipping"] = json!(false);
        let v_html = render_ssr_checkout_main(
            &virtual_cart,
            &gateways,
            &s,
            "https://shop.test",
            "https://shop.test/placeholder.webp",
            false,
        );
        assert!(!v_html.contains("id=\"shipping-fields\""));
        assert!(v_html.contains("id=\"billing-fields\">"));
        assert!(!v_html.contains("You are currently checking out as a guest."));
    }

    #[test]
    fn locale_maps_export_states_and_postcode_labels() {
        let states = build_locale_states_json();
        assert!(states["US"].as_array().unwrap().len() >= 51);
        assert_eq!(states["CA"].as_array().unwrap().len(), 13);
        let labels = build_locale_postcode_labels_json();
        assert_eq!(labels["US"], "ZIP Code");
        assert_eq!(labels["GB"], "Postcode");
    }
}
