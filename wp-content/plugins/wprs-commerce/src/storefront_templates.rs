//! Exact WooCommerce 11.3.1 HTML templates for public storefront routes.
//!
//! Ported directly from WooCommerce 11.3.1 `templates/`:
//! - Shop & taxonomy archives (`archive-product.php`, `content-product.php`, `loop/*`)
//! - Single product (`content-single-product.php`, `single-product/*`, `single-product-reviews.php`)
//! - Order received (`checkout/thankyou.php`, `order/order-details*.php`)
//! - Order pay (`checkout/form-pay.php`)
//! - Order tracking (`order/form-tracking.php`, `order/tracking.php`)
//! - My Account (`myaccount/*.php`)

use crate::cart::Address;
use crate::catalog::{
    Product, ProductFilter, ProductPage, ProductReview, ProductType, ProductVariation,
    get_variations_for_products, list_categories, list_grouped_children, list_products,
    list_reviews, list_variations, slugify,
};
use crate::customers::CustomerProfile;
use crate::downloads::{list_downloads_for_customer, list_downloads_for_order};
use crate::money::{CurrencyPosition, cents_to_decimal_str, currency_info};
use crate::my_account::{LOST_PASSWORD_NONCE_ACTION, MY_ACCOUNT_NONCE_ACTION};
use crate::orders::{Order, OrderFilter, get_order, list_order_notes, list_orders};
use crate::payments::{enabled_gateways_with_custom, find_gateway};
use crate::schema::format_unix;
use crate::settings::CommerceSettings;
use crate::storefront::{esc, format_status_label, render_country_options};
use crate::storefront_theme::{
    WC_ASSET_VERSION, WC_ASSETS_BASE, WC_PLACEHOLDER_IMAGE, safe_inline_json,
};
use crate::tags_attrs::{get_product_tags, list_upsell_products};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use std::collections::HashMap;
use std::fmt::Write as _;
use wprs_sdk::{PluginFrontendRequest, PluginHost};

/// Context describing a shop, category, tag, brand, or search product archive.
#[derive(Debug, Clone)]
pub struct ArchiveContext<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub breadcrumbs: Vec<(String, Option<String>)>,
    pub orderby: &'a str,
    pub base_url: &'a str,
    pub notices_html: &'a str,
    pub columns: usize,
}

impl Default for ArchiveContext<'_> {
    fn default() -> Self {
        Self {
            title: "Shop",
            description: "",
            breadcrumbs: vec![("Home".into(), Some("/".into())), ("Shop".into(), None)],
            orderby: "menu_order",
            base_url: "/shop/",
            notices_html: "",
            columns: 4,
        }
    }
}

/// Format a minor-unit price amount as WooCommerce's canonical
/// `<span class="woocommerce-Price-amount amount"><bdi>...</bdi></span>` HTML.
pub fn format_wc_price_amount(cents: i64, settings: &CommerceSettings) -> String {
    let info = currency_info(&settings.currency);
    let neg = cents < 0;
    let abs = cents.unsigned_abs();
    let num_str = if info.minor_units == 0 {
        format_with_thousands(abs, &settings.thousand_sep)
    } else {
        let scale = 10_u64.pow(u32::from(info.minor_units));
        let whole = format_with_thousands(abs / scale, &settings.thousand_sep);
        let frac = abs % scale;
        format!(
            "{whole}{}{frac:0width$}",
            esc(&settings.decimal_sep),
            width = usize::from(info.minor_units),
        )
    };
    let sym = format!(
        "<span class=\"woocommerce-Price-currencySymbol\">{}</span>",
        esc(info.symbol)
    );
    let sign = if neg { "-" } else { "" };
    let body = match settings.currency_position {
        CurrencyPosition::Left => format!("{sign}{sym}{num_str}"),
        CurrencyPosition::Right => format!("{sign}{num_str}{sym}"),
        CurrencyPosition::LeftSpace => format!("{sign}{sym}&nbsp;{num_str}"),
        CurrencyPosition::RightSpace => format!("{sign}{num_str}&nbsp;{sym}"),
    };
    format!("<span class=\"woocommerce-Price-amount amount\"><bdi>{body}</bdi></span>")
}

fn format_with_thousands(mut n: u64, sep: &str) -> String {
    if sep.is_empty() || n < 1000 {
        return n.to_string();
    }
    let mut groups = Vec::new();
    while n >= 1000 {
        groups.push(format!("{:03}", n % 1000));
        n /= 1000;
    }
    groups.push(n.to_string());
    groups.reverse();
    groups.join(&esc(sep))
}

/// Render a product's WooCommerce price HTML (sale `<del>/<ins>`, variable range, or regular).
pub fn format_wc_product_price_html(
    product: &Product,
    variations: &[ProductVariation],
    settings: &CommerceSettings,
) -> String {
    if product.product_type == ProductType::Variable && !variations.is_empty() {
        let prices: Vec<i64> = variations
            .iter()
            .filter(|v| v.status != "trash")
            .map(ProductVariation::active_price_cents)
            .collect();
        if let (Some(&min_p), Some(&max_p)) = (prices.iter().min(), prices.iter().max()) {
            if min_p == max_p {
                return format_wc_price_amount(min_p, settings);
            }
            return format!(
                "{} &ndash; {}",
                format_wc_price_amount(min_p, settings),
                format_wc_price_amount(max_p, settings)
            );
        }
    }
    if product.is_on_sale()
        && let Some(sale) = product.sale_price_cents
    {
        return format!(
            "<del aria-hidden=\"true\">{}</del> <span class=\"screen-reader-text\">Original price was: {}.</span><ins aria-hidden=\"true\">{}</ins><span class=\"screen-reader-text\">Current price is: {}.</span>",
            format_wc_price_amount(product.regular_price_cents, settings),
            esc(&settings.format_price(product.regular_price_cents)),
            format_wc_price_amount(sale, settings),
            esc(&settings.format_price(sale)),
        );
    }
    format_wc_price_amount(product.active_price_cents(), settings)
}

/// Render WooCommerce `.star-rating` HTML for a `rating_avg_x100` (0..=500).
pub fn render_star_rating_html(rating_avg_x100: i32, review_count: i32) -> String {
    if rating_avg_x100 <= 0 {
        return String::new();
    }
    let avg = f64::from(rating_avg_x100.clamp(0, 500)) / 100.0;
    let pct = (avg / 5.0 * 100.0).clamp(0.0, 100.0);
    let label = if review_count > 0 {
        format!("Rated {avg:.2} out of 5 based on {review_count} customer rating")
    } else {
        format!("Rated {avg:.2} out of 5")
    };
    format!(
        "<div class=\"star-rating\" role=\"img\" aria-label=\"{label}\"><span style=\"width:{pct:.0}%\">Rated <strong class=\"rating\">{avg:.2}</strong> out of 5</span></div>",
        label = esc(&label),
    )
}

/// Render WooCommerce `<nav class="woocommerce-breadcrumb">`.
pub fn render_breadcrumb_html(crumbs: &[(String, Option<String>)]) -> String {
    if crumbs.is_empty() {
        return String::new();
    }
    let mut out = String::from("<nav class=\"woocommerce-breadcrumb\" aria-label=\"Breadcrumb\">");
    for (idx, (label, href)) in crumbs.iter().enumerate() {
        if idx > 0 {
            out.push_str("&nbsp;&#47;&nbsp;");
        }
        if let Some(url) = href
            && idx + 1 < crumbs.len()
        {
            let _ = write!(out, "<a href=\"{}\">{}</a>", esc(url), esc(label));
        } else {
            out.push_str(&esc(label));
        }
    }
    out.push_str("</nav>");
    out
}

fn product_image_src(image_url: &str) -> &str {
    crate::storefront::safe_http_url(image_url).unwrap_or(WC_PLACEHOLDER_IMAGE)
}

fn render_loop_product_image(product: &Product) -> String {
    if let Some(safe_url) = crate::storefront::safe_http_url(&product.image_url) {
        format!(
            "<img width=\"300\" height=\"300\" src=\"{}\" class=\"attachment-woocommerce_thumbnail size-woocommerce_thumbnail wp-post-image\" alt=\"{}\" style=\"object-fit:cover;aspect-ratio:1/1;\" data-image-id=\"0\" decoding=\"async\" loading=\"lazy\" />",
            esc(safe_url),
            esc(&product.name),
        )
    } else {
        format!(
            "<img width=\"300\" height=\"300\" src=\"{WC_PLACEHOLDER_IMAGE}\" class=\"woocommerce-placeholder wp-post-image attachment-woocommerce_thumbnail size-woocommerce_thumbnail\" alt=\"{}\" style=\"object-fit:cover;aspect-ratio:1/1;\" data-image-id=\"0\" decoding=\"async\" loading=\"lazy\" />",
            esc(&product.name),
        )
    }
}

/// Render WooCommerce 11.3.1's `woocommerce/product-button` block HTML for a product card.
///
/// In-stock Simple and Digital products emit the exact Interactivity API markup
/// (`data-wp-interactive="woocommerce/product-button"`, `actions.addCartItem`, slide-out /
/// slide-in animation directives, and `View cart` reveal). Variable, Grouped, External, and
/// out-of-stock products emit the matching `.wp-block-button.wc-block-components-product-button`
/// pill link so button styling matches 1:1.
pub fn render_wc_product_button_html(
    product: &Product,
    permalink: &str,
    site_base: &str,
) -> String {
    let type_str = product.product_type.as_str();
    let base = site_base.trim_end_matches('/');

    if !product.is_in_stock() {
        return format!(
            "<div data-block-name=\"woocommerce/product-button\" data-font-size=\"small\" data-is-inherited=\"1\" data-text-align=\"center\" style=\"margin-bottom:1rem\" class=\"wp-block-button wc-block-components-product-button align-center wp-block-woocommerce-product-button has-small-font-size\">\
               <a href=\"{href}\" data-quantity=\"1\" class=\"wp-block-button__link wp-element-button wc-block-components-product-button__button product_type_{type_str} has-font-size has-small-font-size has-text-align-center\" data-product_id=\"{id}\" data-product_sku=\"{sku}\" aria-label=\"Read more about &ldquo;{name}&rdquo;\" rel=\"nofollow\"><span>Read more</span></a>\
             </div>",
            href = esc(permalink),
            id = product.id,
            sku = esc(&product.sku),
            name = esc(&product.name),
        );
    }

    match product.product_type {
        ProductType::Variable => format!(
            "<div data-block-name=\"woocommerce/product-button\" data-font-size=\"small\" data-is-inherited=\"1\" data-text-align=\"center\" style=\"margin-bottom:1rem\" class=\"wp-block-button wc-block-components-product-button align-center wp-block-woocommerce-product-button has-small-font-size\">\
               <a href=\"{href}\" data-quantity=\"1\" class=\"wp-block-button__link wp-element-button wc-block-components-product-button__button add_to_cart_button product_type_variable has-font-size has-small-font-size has-text-align-center\" data-product_id=\"{id}\" data-product_sku=\"{sku}\" aria-label=\"Select options for &ldquo;{name}&rdquo;\" rel=\"nofollow\"><span>Select options</span></a>\
             </div>",
            href = esc(permalink),
            id = product.id,
            sku = esc(&product.sku),
            name = esc(&product.name),
        ),
        ProductType::Grouped => format!(
            "<div data-block-name=\"woocommerce/product-button\" data-font-size=\"small\" data-is-inherited=\"1\" data-text-align=\"center\" style=\"margin-bottom:1rem\" class=\"wp-block-button wc-block-components-product-button align-center wp-block-woocommerce-product-button has-small-font-size\">\
               <a href=\"{href}\" data-quantity=\"1\" class=\"wp-block-button__link wp-element-button wc-block-components-product-button__button product_type_grouped has-font-size has-small-font-size has-text-align-center\" data-product_id=\"{id}\" data-product_sku=\"{sku}\" aria-label=\"View products in the &ldquo;{name}&rdquo; group\" rel=\"nofollow\"><span>View products</span></a>\
             </div>",
            href = esc(permalink),
            id = product.id,
            sku = esc(&product.sku),
            name = esc(&product.name),
        ),
        ProductType::External => {
            let target =
                crate::storefront::safe_http_url(&product.external_url).unwrap_or(permalink);
            let label = if product.button_text.trim().is_empty() {
                "Buy product"
            } else {
                product.button_text.trim()
            };
            format!(
                "<div data-block-name=\"woocommerce/product-button\" data-font-size=\"small\" data-is-inherited=\"1\" data-text-align=\"center\" style=\"margin-bottom:1rem\" class=\"wp-block-button wc-block-components-product-button align-center wp-block-woocommerce-product-button has-small-font-size\">\
                   <a href=\"{href}\" data-quantity=\"1\" class=\"wp-block-button__link wp-element-button wc-block-components-product-button__button product_type_external has-font-size has-small-font-size has-text-align-center\" data-product_id=\"{id}\" data-product_sku=\"{sku}\" rel=\"nofollow\"><span>{label}</span></a>\
                 </div>",
                href = esc(target),
                id = product.id,
                sku = esc(&product.sku),
                label = esc(label),
            )
        }
        ProductType::Simple | ProductType::Digital => format!(
            "<div data-block-name=\"woocommerce/product-button\" data-font-size=\"small\" data-is-inherited=\"1\" data-text-align=\"center\" style=\"margin-bottom:1rem\" class=\"wp-block-button wc-block-components-product-button align-center wp-block-woocommerce-product-button has-small-font-size\" data-wp-interactive=\"woocommerce/product-button\" data-wp-context='{{\"quantityToAdd\":1,\"addToCartText\":\"Add to cart\",\"tempQuantity\":0,\"animationStatus\":\"IDLE\",\"inTheCartText\":\"### in cart\",\"noticeId\":\"\",\"hasPressedButton\":false}}'>\
               <button class=\"wp-block-button__link wp-element-button wc-block-components-product-button__button add_to_cart_button ajax_add_to_cart product_type_simple has-font-size has-small-font-size has-text-align-center wc-interactive\" type=\"button\" data-product_id=\"{id}\" data-product_sku=\"{sku}\" aria-label=\"Add to cart: &ldquo;{name}&rdquo;\" data-wp-on--click=\"actions.addCartItem\">\
                 <span data-wp-text=\"state.addToCartText\" data-wp-class--wc-block-slide-in=\"state.slideInAnimation\" data-wp-class--wc-block-slide-out=\"state.slideOutAnimation\" data-wp-on--animationend=\"actions.handleAnimationEnd\" data-wp-watch=\"callbacks.startAnimation\" data-wp-run=\"callbacks.syncTempQuantityOnLoad\">Add to cart</span>\
               </button>\
               <span hidden data-wp-bind--hidden=\"!state.displayViewCart\">\
                 <a href=\"{cart_url}\" class=\"added_to_cart wc_forward\" title=\"View cart\">View cart</a>\
               </span>\
             </div>",
            id = product.id,
            sku = esc(&product.sku),
            name = esc(&product.name),
            cart_url = esc(&format!("{base}/cart/")),
        ),
    }
}

const WC_PRODUCT_COLLECTION_NOTICES_HTML: &str = "<div data-wp-interactive=\"woocommerce/store-notices\" class=\"wc-block-components-notices alignwide\">\
    <template data-wp-each--notice=\"state.notices\" data-wp-each-key=\"context.notice.id\">\
      <div class=\"wc-block-components-notice-banner\" data-wp-init=\"callbacks.scrollIntoView\" data-wp-class--is-error=\"state.isError\" data-wp-class--is-success=\"state.isSuccess\" data-wp-class--is-info=\"state.isInfo\" data-wp-class--is-dismissible=\"context.notice.dismissible\" data-wp-bind--role=\"state.role\" data-wp-watch=\"callbacks.injectIcon\">\
        <div class=\"wc-block-components-notice-banner__content\">\
          <span data-wp-init=\"callbacks.renderNoticeContent\" aria-live=\"assertive\" aria-atomic=\"true\"></span>\
        </div>\
        <button data-wp-bind--hidden=\"!context.notice.dismissible\" class=\"wc-block-components-button wp-element-button wc-block-components-notice-banner__dismiss contained\" aria-label=\"Dismiss this notice\" data-wp-on--click=\"actions.removeNotice\">\
          <svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path d=\"M13 11.8l6.1-6.3-1-1-6.1 6.2-6.1-6.2-1 1 6.1 6.3-6.5 6.7 1 1 6.5-6.6 6.5 6.6 1-1z\" /></svg>\
        </button>\
      </div>\
    </template>\
  </div>";

fn prefetch_variations_for_products<C: PluginHost>(
    cx: &mut C,
    products: &[&Product],
) -> HashMap<i64, Vec<ProductVariation>> {
    let mut var_ids: Vec<i64> = Vec::new();
    for p in products {
        if p.product_type == ProductType::Variable && !var_ids.contains(&p.id) {
            var_ids.push(p.id);
        }
    }
    if var_ids.is_empty() {
        HashMap::new()
    } else {
        get_variations_for_products(cx, &var_ids).unwrap_or_default()
    }
}

fn render_product_loop_card(
    product: &Product,
    variations: &[ProductVariation],
    settings: &CommerceSettings,
    site_base: &str,
    index: usize,
    columns: usize,
) -> String {
    let permalink = format!("{site_base}/product/{}/", product.slug);
    let cols = columns.max(1);
    let pos_cls = if index.is_multiple_of(cols) {
        " first"
    } else if (index + 1).is_multiple_of(cols) {
        " last"
    } else {
        ""
    };
    let stock_cls = if product.is_in_stock() {
        "instock"
    } else {
        "outofstock"
    };
    let sale_cls = if product.is_on_sale() { " sale" } else { "" };
    let featured_cls = if product.featured { " featured" } else { "" };
    let downloadable_cls = if product.downloadable || product.product_type == ProductType::Digital {
        " downloadable"
    } else {
        ""
    };
    let virtual_cls = if product.virtual_product || product.product_type == ProductType::Digital {
        " virtual"
    } else {
        ""
    };
    let type_str = product.product_type.as_str();

    let sale_badge = if product.is_on_sale() {
        "<div data-block-name=\"woocommerce/product-sale-badge\" data-is-inherited=\"1\" class=\"alignright wp-block-woocommerce-product-sale-badge\">\
           <div class=\"wc-block-components-product-sale-badge alignright wc-block-components-product-sale-badge--align-right\">\
             <span class=\"wc-block-components-product-sale-badge__text\" aria-hidden=\"true\">Sale</span>\
             <span class=\"screen-reader-text\">Product on sale: Sale</span>\
           </div>\
         </div>"
    } else {
        ""
    };

    let price_html = format_wc_product_price_html(product, variations, settings);
    let rating_html = if settings.enable_reviews && product.review_count > 0 {
        render_star_rating_html(product.rating_avg_x100, product.review_count)
    } else {
        String::new()
    };
    let img_html = render_loop_product_image(product);
    let add_to_cart_btn = render_wc_product_button_html(product, &permalink, site_base);

    format!(
        "<li class=\"wc-block-product post-{id} product type-product status-publish{pos_cls} {stock_cls}{sale_cls}{featured_cls}{downloadable_cls}{virtual_cls} shipping-taxable purchasable product-type-{type_str}\" data-wp-interactive=\"woocommerce/product-collection\" data-wp-context='woocommerce/products::{{\"productId\":{id},\"variationId\":null}}' data-wp-key=\"product-item-{id}\">\
           <div data-block-name=\"woocommerce/product-image\" data-image-sizing=\"thumbnail\" data-is-inherited=\"1\" data-show-sale-badge=\"false\" class=\"wc-block-components-product-image wc-block-grid__product-image wc-block-components-product-image--aspect-ratio-1-1 wp-block-woocommerce-product-image\">\
             <a href=\"{href}\" data-wp-on--click=\"woocommerce/product-collection::actions.viewProduct\">\
               {img_html}\
               <div class=\"wc-block-components-product-image__inner-container\">{sale_badge}</div>\
             </a>\
           </div>\
           <h2 style=\"line-height:1.4\" class=\"wp-block-post-title has-text-align-center has-medium-font-size woocommerce-loop-product__title\">\
             <a data-wp-on--click=\"woocommerce/product-collection::actions.viewProduct\" href=\"{href}\" target=\"_self\">{name}</a>\
           </h2>\
           {rating_html}\
           <div data-block-name=\"woocommerce/product-price\" data-font-size=\"small\" data-is-inherited=\"1\" data-text-align=\"center\" style=\"margin-bottom:1rem\" class=\"wp-block-woocommerce-product-price\">\
             <div class=\"wc-block-components-product-price wc-block-grid__product-price price has-font-size has-small-font-size has-text-align-center\" style=\"text-align:center\">{price_html}</div>\
           </div>\
           {add_to_cart_btn}\
         </li>",
        id = product.id,
        href = esc(&permalink),
        name = esc(&product.name),
    )
}

/// Render exact WooCommerce 11.3.1 shop or taxonomy archive HTML (`archive-product.php` +
/// `woocommerce/product-collection` + `woocommerce/product-button` Interactivity API markup).
pub fn render_shop_or_archive_html<C: PluginHost>(
    cx: &mut C,
    page: &ProductPage,
    settings: &CommerceSettings,
    archive: &ArchiveContext<'_>,
) -> String {
    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');
    let cols = archive.columns.clamp(1, 6);

    let mut out = String::from("<div class=\"woocommerce alignwide\">");
    let _ = write!(
        out,
        "<div data-block-name=\"woocommerce/breadcrumbs\" class=\"woocommerce wc-block-breadcrumbs alignwide has-font-size has-small-font-size wp-block-woocommerce-breadcrumbs\">{}</div>",
        render_breadcrumb_html(&archive.breadcrumbs)
    );

    out.push_str("<header class=\"woocommerce-products-header\">");
    let _ = write!(
        out,
        "<h1 class=\"woocommerce-products-header__title page-title alignwide wp-block-query-title\">{}</h1>",
        esc(archive.title)
    );
    if !archive.description.trim().is_empty() {
        let _ = write!(
            out,
            "<div class=\"term-description\"><p>{}</p></div>",
            esc(archive.description.trim())
        );
    }
    out.push_str("</header>");

    let _ = write!(
        out,
        "<div data-block-name=\"woocommerce/store-notices\" class=\"wc-block-store-notices woocommerce alignwide wp-block-woocommerce-store-notices\"><div class=\"woocommerce-notices-wrapper\">{}</div></div>",
        archive.notices_html
    );

    if page.products.is_empty() {
        out.push_str(
            "<div class=\"woocommerce-no-products-found\">\
               <div class=\"woocommerce-info\">No products were found matching your selection.</div>\
             </div></div>",
        );
        return out;
    }

    // Exact WooCommerce result-count.php phrasing.
    let total = page.total.max(page.products.len() as i64);
    let per_page = page.per_page.max(1) as i64;
    let current = page.page.max(1) as i64;
    let result_count_text = if total <= 1 {
        "Showing the single result".to_owned()
    } else if total <= per_page {
        format!("Showing all {total} results")
    } else {
        let first = (per_page * (current - 1)) + 1;
        let last = (per_page * current).min(total);
        format!("Showing {first}&ndash;{last} of {total} results")
    };

    out.push_str(
        "<div class=\"wp-block-group alignwide is-content-justification-space-between is-nowrap is-layout-flex wp-block-group-is-layout-flex\" style=\"display:flex;justify-content:space-between;align-items:center;flex-wrap:nowrap;margin-bottom:1.25rem\">",
    );
    let _ = write!(
        out,
        "<div data-block-name=\"woocommerce/product-results-count\" class=\"woocommerce wc-block-product-results-count wp-block-woocommerce-product-results-count\" data-wp-interactive=\"woocommerce/product-results-count\" data-wp-router-region=\"wc-product-results-count-0\">\
           <p class=\"woocommerce-result-count\" role=\"status\" aria-relevant=\"all\">{result_count_text}</p>\
         </div>"
    );

    // Exact WooCommerce 11.3.1 `woocommerce/catalog-sorting` Interactivity API form.
    let order_options: &[(&str, &str)] = &[
        ("menu_order", "Default sorting"),
        ("popularity", "Sort by popularity"),
        ("rating", "Sort by average rating"),
        ("date", "Sort by latest"),
        ("price", "Sort by price: low to high"),
        ("price-desc", "Sort by price: high to low"),
    ];
    out.push_str(
        "<div data-block-name=\"woocommerce/catalog-sorting\" class=\"woocommerce wc-block-catalog-sorting has-font-size has-small-font-size wp-block-woocommerce-catalog-sorting\">\
           <form data-wp-interactive=\"woocommerce/catalog-sorting\" data-wp-on--submit=\"actions.preventSubmit\" class=\"woocommerce-ordering\" method=\"get\">\
             <select data-wp-on--change=\"actions.handleSortChange\" name=\"orderby\" class=\"orderby\" aria-label=\"Shop order\">",
    );
    for &(val, label) in order_options {
        let sel = if archive.orderby == val || (archive.orderby.is_empty() && val == "menu_order") {
            " selected=\"selected\""
        } else {
            ""
        };
        let _ = write!(out, "<option value=\"{val}\"{sel}>{label}</option>");
    }
    out.push_str(
        "</select><input type=\"hidden\" name=\"paged\" value=\"1\" /></form></div></div>",
    );

    // Product Collection block wrapper + responsive product template list.
    let _ = write!(
        out,
        "<div data-wp-context=\"{{&quot;notices&quot;:[],&quot;hideNextPreviousButtons&quot;:false,&quot;isDisabledPrevious&quot;:true,&quot;isDisabledNext&quot;:false,&quot;ariaLabelPrevious&quot;:&quot;Previous products&quot;,&quot;ariaLabelNext&quot;:&quot;Next products&quot;}}\" data-wp-init=\"callbacks.onRender\" data-wp-interactive=\"woocommerce/product-collection\" data-wp-router-region=\"wc-product-collection-0\" data-block-name=\"woocommerce/product-collection\" data-converted-from-products=\"false\" data-dimensions=\"{{&quot;widthType&quot;:&quot;fill&quot;,&quot;fixedWidth&quot;:&quot;&quot;}}\" data-display-layout=\"{{&quot;type&quot;:&quot;flex&quot;,&quot;columns&quot;:{cols},&quot;shrinkColumns&quot;:true}}\" data-is-inherited=\"1\" data-query-context-includes=\"[&quot;collection&quot;]\" data-query-id=\"0\" data-tag-name=\"div\" class=\"wp-block-woocommerce-product-collection alignwide is-layout-flow wp-block-woocommerce-product-collection-is-layout-flow\">\
           {notices}\
           <ul data-block-name=\"woocommerce/product-template\" data-is-inherited=\"1\" class=\"wc-block-product-template__responsive columns-{cols} wc-block-product-template wp-block-woocommerce-product-template products is-layout-flow wp-block-woocommerce-product-template-is-layout-flow\" data-wp-on--scroll=\"actions.watchScroll\" data-wp-init=\"callbacks.initResizeObserver\">",
        notices = WC_PRODUCT_COLLECTION_NOTICES_HTML,
    );
    let product_refs: Vec<&Product> = page.products.iter().collect();
    let variations_map = prefetch_variations_for_products(cx, &product_refs);
    for (idx, product) in page.products.iter().enumerate() {
        let vars = variations_map
            .get(&product.id)
            .map_or(&[][..], Vec::as_slice);
        out.push_str(&render_product_loop_card(
            product, vars, settings, site_base, idx, cols,
        ));
    }
    out.push_str("</ul>");

    // Pagination (`<nav class="woocommerce-pagination">`).
    let total_pages = ((total.saturating_add(per_page - 1)) / per_page).max(1);
    if total_pages > 1 {
        let sep = if archive.base_url.contains('?') {
            "&"
        } else {
            "?"
        };
        let order_qs = if archive.orderby.is_empty() || archive.orderby == "menu_order" {
            String::new()
        } else {
            format!("&orderby={}", esc(archive.orderby))
        };
        out.push_str("<nav class=\"woocommerce-pagination\" aria-label=\"Product Pagination\"><ul class=\"page-numbers\">");
        if current > 1 {
            let _ = write!(
                out,
                "<li><a class=\"prev page-numbers\" href=\"{}{sep}paged={}{order_qs}\">&larr;</a></li>",
                esc(archive.base_url),
                current - 1,
            );
        }
        for p_num in 1..=total_pages {
            if p_num == current {
                let _ = write!(
                    out,
                    "<li><span aria-current=\"page\" class=\"page-numbers current\">{p_num}</span></li>"
                );
            } else {
                let _ = write!(
                    out,
                    "<li><a class=\"page-numbers\" href=\"{}{sep}paged={p_num}{order_qs}\">{p_num}</a></li>",
                    esc(archive.base_url),
                );
            }
        }
        if current < total_pages {
            let _ = write!(
                out,
                "<li><a class=\"next page-numbers\" href=\"{}{sep}paged={}{order_qs}\">&rarr;</a></li>",
                esc(archive.base_url),
                current + 1,
            );
        }
        out.push_str("</ul></nav>");
    }

    out.push_str("</div></div>");
    out
}

/// Render exact WooCommerce 11.3.1 single product HTML (`content-single-product.php` &
/// `single-product/*`), returning `(main_html, extra_head, extra_footer)` with FlexSlider,
/// Zoom, PhotoSwipe, and `add-to-cart-variation.min.js` support.
pub fn render_single_product_html<C: PluginHost>(
    cx: &mut C,
    product: &Product,
    settings: &CommerceSettings,
    notices_html: &str,
) -> (String, String, String) {
    let (main_html, extra_head, extra_footer, _) =
        render_single_product_html_with_products(cx, product, settings, notices_html);
    (main_html, extra_head, extra_footer)
}

/// Variant of [`render_single_product_html`] that also returns the visible products rendered on
/// the page (main product + upsells + related) so the active-theme shell can hydrate only those
/// products in a single batch without re-querying the catalog.
pub(crate) fn render_single_product_html_with_products<C: PluginHost>(
    cx: &mut C,
    product: &Product,
    settings: &CommerceSettings,
    notices_html: &str,
) -> (String, String, String, Vec<Product>) {
    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');
    let permalink = format!("{site_base}/product/{}/", product.slug);

    let all_cats = list_categories(cx).unwrap_or_default();
    let prod_cats: Vec<_> = all_cats
        .iter()
        .filter(|c| product.category_ids.contains(&c.id))
        .collect();
    let prod_tags = get_product_tags(cx, product.id).unwrap_or_default();
    let variations = if product.product_type == ProductType::Variable {
        list_variations(cx, product.id).unwrap_or_default()
    } else {
        Vec::new()
    };
    let reviews = list_reviews(cx, Some(product.id), Some("approved")).unwrap_or_default();

    // Breadcrumbs: Home / Shop / [Primary Category] / Product Name
    let mut crumbs: Vec<(String, Option<String>)> = vec![
        ("Home".into(), Some(format!("{site_base}/"))),
        ("Shop".into(), Some(format!("{site_base}/shop/"))),
    ];
    if let Some(primary_cat) = prod_cats.first() {
        crumbs.push((
            primary_cat.name.clone(),
            Some(format!(
                "{site_base}/product-category/{}/",
                primary_cat.slug
            )),
        ));
    }
    crumbs.push((product.name.clone(), None));

    let mut out = String::from("<div class=\"woocommerce alignwide\">");
    let _ = write!(
        out,
        "<div data-block-name=\"woocommerce/breadcrumbs\" class=\"woocommerce wc-block-breadcrumbs alignwide has-font-size has-small-font-size wp-block-woocommerce-breadcrumbs\">{}</div>",
        render_breadcrumb_html(&crumbs)
    );
    let _ = write!(
        out,
        "<div data-block-name=\"woocommerce/store-notices\" class=\"wc-block-store-notices woocommerce alignwide wp-block-woocommerce-store-notices\"><div class=\"woocommerce-notices-wrapper\">{notices_html}</div></div>"
    );

    let stock_cls = if product.is_in_stock() {
        "instock"
    } else {
        "outofstock"
    };
    let sale_cls = if product.is_on_sale() { " sale" } else { "" };
    let type_str = product.product_type.as_str();

    let _ = write!(
        out,
        "<div id=\"product-{id}\" class=\"product type-product post-{id} status-publish first {stock_cls}{sale_cls} shipping-taxable purchasable product-type-{type_str}\">",
        id = product.id,
    );

    if product.is_on_sale() {
        out.push_str("<span class=\"onsale\">Sale!</span>");
    }

    // 1. Product Gallery (FlexSlider + Zoom + PhotoSwipe).
    let mut gallery_imgs: Vec<String> = Vec::new();
    let has_main_img = crate::storefront::safe_http_url(&product.image_url).is_some();
    let main_src = product_image_src(&product.image_url).to_owned();
    gallery_imgs.push(main_src.clone());
    let extra_gallery = if !product.gallery_urls.is_empty() {
        &product.gallery_urls
    } else {
        &product.gallery
    };
    for url in extra_gallery {
        if let Some(u) = crate::storefront::safe_http_url(url)
            && !gallery_imgs.iter().any(|existing| existing == u)
        {
            gallery_imgs.push(u.to_owned());
        }
    }
    let gallery_state_cls = "woocommerce-product-gallery--with-images";
    let _ = write!(
        out,
        "<div class=\"woocommerce-product-gallery {gallery_state_cls} woocommerce-product-gallery--columns-4 images\" data-columns=\"4\" style=\"opacity: 0; transition: opacity .25s ease-in-out;\">\
           <div class=\"woocommerce-product-gallery__wrapper\">"
    );
    for (idx, src) in gallery_imgs.iter().enumerate() {
        let img_cls = if idx == 0 {
            if has_main_img {
                "wp-post-image"
            } else {
                "woocommerce-placeholder wp-post-image"
            }
        } else {
            ""
        };
        let _ = write!(
            out,
            "<div data-thumb=\"{src}\" data-thumb-alt=\"{alt}\" class=\"woocommerce-product-gallery__image\">\
               <a href=\"{src}\">\
                 <img width=\"600\" height=\"600\" src=\"{src}\" class=\"{img_cls}\" alt=\"{alt}\" title=\"{alt}\" data-caption=\"\" data-src=\"{src}\" data-large_image=\"{src}\" data-large_image_width=\"1200\" data-large_image_height=\"1200\" decoding=\"async\" />\
               </a>\
             </div>",
            src = esc(src),
            alt = esc(&product.name),
        );
    }
    out.push_str("</div></div>");

    // 2. Summary (`div.summary.entry-summary`).
    out.push_str("<div class=\"summary entry-summary\">");
    let _ = write!(
        out,
        "<h1 class=\"product_title entry-title\">{}</h1>",
        esc(&product.name)
    );

    if settings.enable_reviews && product.review_count > 0 {
        let stars = render_star_rating_html(product.rating_avg_x100, product.review_count);
        let plural = if product.review_count == 1 {
            "review"
        } else {
            "reviews"
        };
        let _ = write!(
            out,
            "<div class=\"woocommerce-product-rating\">{stars}<a href=\"#reviews\" class=\"woocommerce-review-link\" rel=\"nofollow\">(<span class=\"count\">{}</span> customer {plural})</a></div>",
            product.review_count
        );
    }

    let price_html = format_wc_product_price_html(product, &variations, settings);
    let _ = write!(out, "<p class=\"price\">{price_html}</p>");

    if !product.short_description.trim().is_empty() {
        let _ = write!(
            out,
            "<div class=\"woocommerce-product-details__short-description\"><p>{}</p></div>",
            esc(product.short_description.trim())
        );
    }

    // Stock availability line.
    if !product.is_in_stock() {
        out.push_str("<p class=\"stock out-of-stock\">Out of stock</p>");
    } else if product.manage_stock && product.stock_quantity > 0 {
        let _ = write!(
            out,
            "<p class=\"stock in-stock\">{} in stock</p>",
            product.stock_quantity
        );
    }

    // Add to cart form per product type.
    match product.product_type {
        ProductType::Variable => {
            out.push_str(&render_variable_add_to_cart_form(
                product,
                &variations,
                settings,
                &permalink,
            ));
        }
        ProductType::Grouped => {
            out.push_str(&render_grouped_add_to_cart_form(
                cx, product, settings, &permalink, site_base,
            ));
        }
        ProductType::External => {
            let target = crate::storefront::safe_http_url(&product.external_url)
                .unwrap_or(permalink.as_str());
            let btn_text = if product.button_text.trim().is_empty() {
                "Buy product"
            } else {
                product.button_text.trim()
            };
            let _ = write!(
                out,
                "<form class=\"cart\" action=\"{}\" method=\"get\">\
                   <button type=\"submit\" class=\"single_add_to_cart_button button alt wp-element-button\">{}</button>\
                 </form>",
                esc(target),
                esc(btn_text),
            );
        }
        ProductType::Simple | ProductType::Digital => {
            if product.is_in_stock() {
                let max_attr = if product.manage_stock && product.stock_quantity > 0 {
                    format!(" max=\"{}\"", product.stock_quantity)
                } else {
                    String::new()
                };
                let before_atc_html = match wprs_sdk::hooks::apply_filters_dynamic(
                    cx,
                    "woocommerce_before_add_to_cart_button_html",
                    wprs_php::Value::String(Vec::new()),
                    &[wprs_php::Value::Int(product.id)],
                ) {
                    wprs_php::Value::String(b) => String::from_utf8_lossy(&b).into_owned(),
                    _ => String::new(),
                };
                let _ = write!(
                    out,
                    "<form class=\"cart\" action=\"{href}\" method=\"post\">\
                       {before_atc}\
                       <div class=\"quantity\">\
                         <label class=\"screen-reader-text\" for=\"quantity_{id}\">{name} quantity</label>\
                         <input type=\"number\" id=\"quantity_{id}\" class=\"input-text qty text\" name=\"quantity\" value=\"1\" aria-label=\"Product quantity\" min=\"1\"{max_attr} step=\"1\" inputmode=\"numeric\" autocomplete=\"off\" />\
                       </div>\
                       <button type=\"submit\" name=\"add-to-cart\" value=\"{id}\" class=\"single_add_to_cart_button button alt wp-element-button\">Add to cart</button>\
                     </form>",
                    href = esc(&permalink),
                    before_atc = before_atc_html,
                    id = product.id,
                    name = esc(&product.name),
                );
            }
        }
    }

    // Product meta (SKU, Categories, Tags).
    out.push_str("<div class=\"product_meta\">");
    if !product.sku.trim().is_empty() {
        let _ = write!(
            out,
            "<span class=\"sku_wrapper\">SKU: <span class=\"sku\">{}</span></span>",
            esc(product.sku.trim())
        );
    }
    if !prod_cats.is_empty() {
        let label = if prod_cats.len() == 1 {
            "Category: "
        } else {
            "Categories: "
        };
        let links: Vec<String> = prod_cats
            .iter()
            .map(|c| {
                format!(
                    "<a href=\"{site_base}/product-category/{}/\" rel=\"tag\">{}</a>",
                    esc(&c.slug),
                    esc(&c.name)
                )
            })
            .collect();
        let _ = write!(
            out,
            "<span class=\"posted_in\">{label}{}</span>",
            links.join(", ")
        );
    }
    if !prod_tags.is_empty() {
        let label = if prod_tags.len() == 1 {
            "Tag: "
        } else {
            "Tags: "
        };
        let links: Vec<String> = prod_tags
            .iter()
            .map(|t| {
                format!(
                    "<a href=\"{site_base}/product-tag/{}/\" rel=\"tag\">{}</a>",
                    esc(&t.slug),
                    esc(&t.name)
                )
            })
            .collect();
        let _ = write!(
            out,
            "<span class=\"tagged_as\">{label}{}</span>",
            links.join(", ")
        );
    }
    out.push_str("</div>"); // .product_meta
    out.push_str("</div>"); // .summary.entry-summary

    // 3. Product Data Tabs (`div.woocommerce-tabs.wc-tabs-wrapper`).
    let has_additional = product.weight_grams > 0
        || product.length_mm > 0
        || product.width_mm > 0
        || product.height_mm > 0
        || product.attributes.iter().any(|a| a.visible);
    out.push_str("<div class=\"woocommerce-tabs wc-tabs-wrapper\"><ul class=\"tabs wc-tabs\" role=\"tablist\">");
    out.push_str(
        "<li role=\"presentation\" class=\"description_tab active\" id=\"tab-title-description\">\
           <a href=\"#tab-description\" role=\"tab\" aria-controls=\"tab-description\">Description</a>\
         </li>",
    );
    if has_additional {
        out.push_str(
            "<li role=\"presentation\" class=\"additional_information_tab\" id=\"tab-title-additional_information\">\
               <a href=\"#tab-additional_information\" role=\"tab\" aria-controls=\"tab-additional_information\">Additional information</a>\
             </li>",
        );
    }
    if settings.enable_reviews {
        let _ = write!(
            out,
            "<li role=\"presentation\" class=\"reviews_tab\" id=\"tab-title-reviews\">\
               <a href=\"#tab-reviews\" role=\"tab\" aria-controls=\"tab-reviews\">Reviews ({})</a>\
             </li>",
            reviews.len()
        );
    }
    out.push_str("</ul>");

    // Description panel
    out.push_str(
        "<div class=\"woocommerce-Tabs-panel woocommerce-Tabs-panel--description panel entry-content wc-tab\" id=\"tab-description\" role=\"tabpanel\" aria-labelledby=\"tab-title-description\">\
           <h2>Description</h2>",
    );
    if product.description.trim().is_empty() {
        if !product.short_description.trim().is_empty() {
            let _ = write!(out, "<p>{}</p>", esc(product.short_description.trim()));
        }
    } else {
        for para in product.description.split("\n\n") {
            let p = para.trim();
            if !p.is_empty() {
                let _ = write!(out, "<p>{}</p>", esc(p).replace('\n', "<br />"));
            }
        }
    }
    out.push_str("</div>");

    // Additional information panel
    if has_additional {
        out.push_str(
            "<div class=\"woocommerce-Tabs-panel woocommerce-Tabs-panel--additional_information panel entry-content wc-tab\" id=\"tab-additional_information\" role=\"tabpanel\" aria-labelledby=\"tab-title-additional_information\">\
               <h2>Additional information</h2>\
               <table class=\"woocommerce-product-attributes shop_attributes\" aria-label=\"Product Details\">",
        );
        if product.weight_grams > 0 {
            let _ = write!(
                out,
                "<tr class=\"woocommerce-product-attributes-item woocommerce-product-attributes-item--weight\">\
                   <th class=\"woocommerce-product-attributes-item__label\" scope=\"row\">Weight</th>\
                   <td class=\"woocommerce-product-attributes-item__value\">{} {}</td>\
                 </tr>",
                product.weight_grams,
                esc(&settings.weight_unit),
            );
        }
        if product.length_mm > 0 || product.width_mm > 0 || product.height_mm > 0 {
            let _ = write!(
                out,
                "<tr class=\"woocommerce-product-attributes-item woocommerce-product-attributes-item--dimensions\">\
                   <th class=\"woocommerce-product-attributes-item__label\" scope=\"row\">Dimensions</th>\
                   <td class=\"woocommerce-product-attributes-item__value\">{} &times; {} &times; {} {}</td>\
                 </tr>",
                product.length_mm,
                product.width_mm,
                product.height_mm,
                esc(&settings.dimension_unit),
            );
        }
        for attr in product.attributes.iter().filter(|a| a.visible) {
            let key = slugify(&attr.name);
            let _ = write!(
                out,
                "<tr class=\"woocommerce-product-attributes-item woocommerce-product-attributes-item--attribute_{key}\">\
                   <th class=\"woocommerce-product-attributes-item__label\" scope=\"row\">{}</th>\
                   <td class=\"woocommerce-product-attributes-item__value\"><p>{}</p></td>\
                 </tr>",
                esc(&attr.name),
                esc(&attr.options.join(", ")),
            );
        }
        out.push_str("</table></div>");
    }

    // Reviews panel (`single-product-reviews.php`).
    if settings.enable_reviews {
        out.push_str(&render_reviews_tab_panel(cx, product, &reviews, &permalink));
    }
    out.push_str("</div>"); // .woocommerce-tabs

    // 4 & 5. Upsells and Related Products — batch-prefetch variations across both grids in 1 query.
    let upsells = list_upsell_products(cx, product.id, 4).unwrap_or_default();
    let related = collect_related_products(cx, product, 4);
    let grid_refs: Vec<&Product> = upsells.iter().chain(related.iter()).collect();
    let grid_variations = prefetch_variations_for_products(cx, &grid_refs);

    // 4. Upsells (`section.up-sells.upsells.products` + `woocommerce/product-collection`).
    if !upsells.is_empty() {
        let _ = write!(
            out,
            "<section class=\"up-sells upsells products wp-block-woocommerce-product-collection alignwide is-layout-flow wp-block-woocommerce-product-collection-is-layout-flow\" data-wp-context=\"{{&quot;notices&quot;:[],&quot;hideNextPreviousButtons&quot;:false,&quot;isDisabledPrevious&quot;:true,&quot;isDisabledNext&quot;:false,&quot;ariaLabelPrevious&quot;:&quot;Previous products&quot;,&quot;ariaLabelNext&quot;:&quot;Next products&quot;,&quot;collection&quot;:&quot;woocommerce\\/product-collection\\/upsells&quot;}}\" data-wp-init=\"callbacks.onRender\" data-wp-interactive=\"woocommerce/product-collection\" data-wp-router-region=\"wc-product-collection-upsells\" data-block-name=\"woocommerce/product-collection\" data-collection=\"woocommerce/product-collection/upsells\" data-display-layout=\"{{&quot;type&quot;:&quot;flex&quot;,&quot;columns&quot;:4,&quot;shrinkColumns&quot;:true}}\">\
               {notices}\
               <h2 class=\"wp-block-heading\">You may also like&hellip;</h2>\
               <ul data-block-name=\"woocommerce/product-template\" class=\"wc-block-product-template__responsive columns-4 wc-block-product-template wp-block-woocommerce-product-template products is-layout-flow wp-block-woocommerce-product-template-is-layout-flow\" data-wp-on--scroll=\"actions.watchScroll\" data-wp-init=\"callbacks.initResizeObserver\">",
            notices = WC_PRODUCT_COLLECTION_NOTICES_HTML,
        );
        for (idx, up) in upsells.iter().enumerate() {
            let vars = grid_variations.get(&up.id).map_or(&[][..], Vec::as_slice);
            out.push_str(&render_product_loop_card(
                up, vars, settings, site_base, idx, 4,
            ));
        }
        out.push_str("</ul></section>");
    }

    // 5. Related Products (`section.related.products` + `woocommerce/product-collection`).
    if !related.is_empty() {
        let _ = write!(
            out,
            "<section class=\"related products wp-block-woocommerce-product-collection alignwide is-layout-flow wp-block-woocommerce-product-collection-is-layout-flow\" data-wp-context=\"{{&quot;notices&quot;:[],&quot;hideNextPreviousButtons&quot;:false,&quot;isDisabledPrevious&quot;:true,&quot;isDisabledNext&quot;:false,&quot;ariaLabelPrevious&quot;:&quot;Previous products&quot;,&quot;ariaLabelNext&quot;:&quot;Next products&quot;,&quot;collection&quot;:&quot;woocommerce\\/product-collection\\/related&quot;}}\" data-wp-init=\"callbacks.onRender\" data-wp-interactive=\"woocommerce/product-collection\" data-wp-router-region=\"wc-product-collection-related\" data-block-name=\"woocommerce/product-collection\" data-collection=\"woocommerce/product-collection/related\" data-display-layout=\"{{&quot;type&quot;:&quot;flex&quot;,&quot;columns&quot;:4,&quot;shrinkColumns&quot;:true}}\">\
               {notices}\
               <h2 class=\"wp-block-heading\">Related products</h2>\
               <ul data-block-name=\"woocommerce/product-template\" class=\"wc-block-product-template__responsive columns-4 wc-block-product-template wp-block-woocommerce-product-template products is-layout-flow wp-block-woocommerce-product-template-is-layout-flow\" data-wp-on--scroll=\"actions.watchScroll\" data-wp-init=\"callbacks.initResizeObserver\">",
            notices = WC_PRODUCT_COLLECTION_NOTICES_HTML,
        );
        for (idx, rel) in related.iter().enumerate() {
            let vars = grid_variations.get(&rel.id).map_or(&[][..], Vec::as_slice);
            out.push_str(&render_product_loop_card(
                rel, vars, settings, site_base, idx, 4,
            ));
        }
        out.push_str("</ul></section>");
    }

    out.push_str("</div></div>"); // #product-{id}, .woocommerce

    let extra_head = format!(
        "<link rel=\"stylesheet\" id=\"photoswipe-css\" href=\"{base}/css/photoswipe/photoswipe.min.css?ver={ver}\" media=\"all\" />\n\
         <link rel=\"stylesheet\" id=\"photoswipe-default-skin-css\" href=\"{base}/css/photoswipe/default-skin/default-skin.min.css?ver={ver}\" media=\"all\" />\n\
         <noscript><style>.woocommerce-product-gallery{{ opacity: 1 !important; }}</style></noscript>",
        base = WC_ASSETS_BASE,
        ver = WC_ASSET_VERSION,
    );

    let single_params = json!({
        "i18n_required_rating_text": "Please select a rating",
        "i18n_rating_options": [
            "1 of 5 stars",
            "2 of 5 stars",
            "3 of 5 stars",
            "4 of 5 stars",
            "5 of 5 stars"
        ],
        "i18n_product_gallery_trigger_text": "View full-screen image gallery",
        "review_rating_required": "yes",
        "flexslider": {
            "rtl": false,
            "animation": "slide",
            "smoothHeight": true,
            "directionNav": false,
            "controlNav": "thumbnails",
            "slideshow": false,
            "animationSpeed": 500,
            "animationLoop": false,
            "allowOneSlide": false
        },
        "zoom_enabled": "1",
        "zoom_options": [],
        "photoswipe_enabled": "1",
        "photoswipe_options": {
            "shareEl": false,
            "closeOnScroll": false,
            "history": false,
            "hideAnimationDuration": 0,
            "showAnimationDuration": 0
        },
        "flexslider_enabled": "1"
    });

    let mut extra_footer = String::from(PHOTOSWIPE_HTML);
    if product.product_type == ProductType::Variable {
        let var_params = json!({
            "wc_ajax_url": "/?wc-ajax=%%endpoint%%",
            "i18n_no_matching_variations_text": "Sorry, no products matched your selection. Please choose a different combination.",
            "i18n_make_a_selection_text": "Please select some product options before adding this product to your cart.",
            "i18n_unavailable_text": "Sorry, this product is unavailable. Please choose a different combination.",
            "i18n_reset_alert_text": "Your selection has been reset. Please select some product options before adding this product to your cart."
        });
        let _ = write!(
            extra_footer,
            "\n<script type=\"text/template\" id=\"tmpl-variation-template\">\
               <div class=\"woocommerce-variation-description\">{{{{{{ data.variation.variation_description }}}}}}</div>\
               <div class=\"woocommerce-variation-price\">{{{{{{ data.variation.price_html }}}}}}</div>\
               <div class=\"woocommerce-variation-availability\">{{{{{{ data.variation.availability_html }}}}}}</div>\
             </script>\n\
             <script type=\"text/template\" id=\"tmpl-unavailable-variation-template\">\
               <p role=\"alert\">Sorry, this product is unavailable. Please choose a different combination.</p>\
             </script>\n\
             <script src=\"/wp-includes/js/underscore.min.js\" id=\"underscore-js\"></script>\n\
             <script src=\"/wp-includes/js/wp-util.min.js\" id=\"wp-util-js\"></script>\n\
             <script id=\"wc-add-to-cart-variation-js-extra\">var wc_add_to_cart_variation_params = {vp};</script>\n\
             <script src=\"{base}/js/frontend/add-to-cart-variation.min.js?ver={ver}\" id=\"wc-add-to-cart-variation-js\"></script>",
            vp = safe_inline_json(&var_params),
            base = WC_ASSETS_BASE,
            ver = WC_ASSET_VERSION,
        );
    }
    let _ = write!(
        extra_footer,
        "\n<script src=\"{base}/js/zoom/jquery.zoom.min.js?ver=1.7.21-wc.{ver}\" id=\"wc-zoom-js\"></script>\n\
         <script src=\"{base}/js/flexslider/jquery.flexslider.min.js?ver=2.7.2-wc.{ver}\" id=\"wc-flexslider-js\"></script>\n\
         <script src=\"{base}/js/photoswipe/photoswipe.min.js?ver=4.1.1-wc.{ver}\" id=\"wc-photoswipe-js\"></script>\n\
         <script src=\"{base}/js/photoswipe/photoswipe-ui-default.min.js?ver=4.1.1-wc.{ver}\" id=\"wc-photoswipe-ui-default-js\"></script>\n\
         <script id=\"wc-single-product-js-extra\">var wc_single_product_params = {sp};</script>\n\
         <script src=\"{base}/js/frontend/single-product.min.js?ver={ver}\" id=\"wc-single-product-js\"></script>",
        base = WC_ASSETS_BASE,
        ver = WC_ASSET_VERSION,
        sp = safe_inline_json(&single_params),
    );

    let mut visible_products = Vec::with_capacity(1 + upsells.len() + related.len());
    visible_products.push(product.clone());
    for p in upsells.into_iter().chain(related) {
        if !visible_products.iter().any(|existing| existing.id == p.id) {
            visible_products.push(p);
        }
    }

    (out, extra_head, extra_footer, visible_products)
}

fn render_variable_add_to_cart_form(
    product: &Product,
    variations: &[ProductVariation],
    settings: &CommerceSettings,
    permalink: &str,
) -> String {
    let var_attrs: Vec<_> = product.attributes.iter().filter(|a| a.variation).collect();
    let var_json_items: Vec<JsonValue> = variations
        .iter()
        .filter(|v| v.status != "trash")
        .map(|v| {
            let mut attrs_map = JsonMap::new();
            for (k, val) in &v.attributes {
                let key = format!("attribute_{}", slugify(k));
                attrs_map.insert(key, JsonValue::String(val.clone()));
            }
            let in_stock = v.stock_status != "outofstock"
                && (!v.manage_stock || v.stock_quantity > 0);
            let avail_html = if !in_stock {
                "<p class=\"stock out-of-stock\">Out of stock</p>".to_owned()
            } else if v.manage_stock && v.stock_quantity > 0 {
                format!("<p class=\"stock in-stock\">{} in stock</p>", v.stock_quantity)
            } else {
                String::new()
            };
            let active_cents = v.active_price_cents();
            let reg_cents = if v.regular_price_cents > 0 {
                v.regular_price_cents
            } else {
                active_cents
            };
            let var_price_html = if v.sale_price_cents.is_some_and(|s| s >= 0 && s < reg_cents) {
                format!(
                    "<span class=\"price\"><del aria-hidden=\"true\">{}</del> <ins aria-hidden=\"true\">{}</ins></span>",
                    format_wc_price_amount(reg_cents, settings),
                    format_wc_price_amount(active_cents, settings),
                )
            } else {
                format!(
                    "<span class=\"price\">{}</span>",
                    format_wc_price_amount(active_cents, settings)
                )
            };
            let img_url = crate::storefront::safe_http_url(&v.image_url)
                .unwrap_or_else(|| product_image_src(&product.image_url));
            let disp_price: f64 = cents_to_decimal_str(active_cents, &settings.currency)
                .parse()
                .unwrap_or(0.0);
            let disp_reg: f64 = cents_to_decimal_str(reg_cents, &settings.currency)
                .parse()
                .unwrap_or(disp_price);
            json!({
                "attributes": attrs_map,
                "availability_html": avail_html,
                "backorders_allowed": false,
                "dimensions": { "length": "", "width": "", "height": "" },
                "dimensions_html": "N/A",
                "display_price": disp_price,
                "display_regular_price": disp_reg,
                "image": {
                    "title": product.name,
                    "caption": "",
                    "url": img_url,
                    "alt": product.name,
                    "src": img_url,
                    "srcset": false,
                    "sizes": "(max-width: 600px) 100vw, 600px",
                    "full_src": img_url,
                    "full_src_w": 1200,
                    "full_src_h": 1200,
                    "gallery_thumbnail_src": img_url,
                    "gallery_thumbnail_src_w": 100,
                    "gallery_thumbnail_src_h": 100,
                    "thumb_src": img_url,
                    "thumb_src_w": 300,
                    "thumb_src_h": 300,
                    "src_w": 600,
                    "src_h": 600
                },
                "image_id": 0,
                "is_downloadable": product.downloadable,
                "is_in_stock": in_stock,
                "is_purchasable": true,
                "is_sold_individually": false,
                "is_virtual": product.virtual_product,
                "max_qty": if v.manage_stock && v.stock_quantity > 0 { json!(v.stock_quantity) } else { json!("") },
                "min_qty": 1,
                "price_html": var_price_html,
                "sku": if v.sku.trim().is_empty() { &product.sku } else { &v.sku },
                "variation_description": "",
                "variation_id": v.id,
                "variation_is_active": true,
                "variation_is_visible": true,
                "weight": v.weight_grams.to_string(),
                "weight_html": if v.weight_grams > 0 { format!("{} {}", v.weight_grams, settings.weight_unit) } else { "N/A".into() }
            })
        })
        .collect();

    let variations_json = serde_json::to_string(&var_json_items).unwrap_or_else(|_| "[]".into());
    let mut out = format!(
        "<form class=\"variations_form cart\" action=\"{href}\" method=\"post\" data-product_id=\"{id}\" data-product_variations=\"{vjson}\">",
        href = esc(permalink),
        id = product.id,
        vjson = esc(&variations_json),
    );

    if var_json_items.is_empty() {
        out.push_str(
            "<p class=\"stock out-of-stock\">This product is currently out of stock and unavailable.</p></form>",
        );
        return out;
    }

    out.push_str("<table class=\"variations\" cellspacing=\"0\" role=\"presentation\"><tbody>");
    for (idx, attr) in var_attrs.iter().enumerate() {
        let slug = slugify(&attr.name);
        let clear_link = if idx + 1 == var_attrs.len() {
            "<a class=\"reset_variations\" href=\"#\" aria-label=\"Clear options\">Clear</a>"
        } else {
            ""
        };
        let _ = write!(
            out,
            "<tr><th class=\"label\"><label for=\"{slug}\">{name}</label></th>\
             <td class=\"value\">\
               <select id=\"{slug}\" class=\"\" name=\"attribute_{slug}\" data-attribute_name=\"attribute_{slug}\" data-show_option_none=\"yes\">\
                 <option value=\"\">Choose an option</option>",
            name = esc(&attr.name),
        );
        for opt in &attr.options {
            let _ = write!(
                out,
                "<option value=\"{v}\">{v}</option>",
                v = esc(opt.trim())
            );
        }
        let _ = write!(out, "</select>{clear_link}</td></tr>");
    }
    out.push_str("</tbody></table>");
    out.push_str(
        "<div class=\"reset_variations_alert screen-reader-text\" role=\"alert\" aria-live=\"polite\" aria-relevant=\"all\"></div>",
    );
    let _ = write!(
        out,
        "<div class=\"single_variation_wrap\">\
           <div class=\"woocommerce-variation single_variation\"></div>\
           <div class=\"woocommerce-variation-add-to-cart variations_button\">\
             <div class=\"quantity\">\
               <label class=\"screen-reader-text\" for=\"quantity_{id}\">{name} quantity</label>\
               <input type=\"number\" id=\"quantity_{id}\" class=\"input-text qty text\" name=\"quantity\" value=\"1\" aria-label=\"Product quantity\" min=\"1\" step=\"1\" inputmode=\"numeric\" autocomplete=\"off\" />\
             </div>\
             <button type=\"submit\" class=\"single_add_to_cart_button button alt wp-element-button\">Add to cart</button>\
             <input type=\"hidden\" name=\"add-to-cart\" value=\"{id}\" />\
             <input type=\"hidden\" name=\"product_id\" value=\"{id}\" />\
             <input type=\"hidden\" name=\"variation_id\" class=\"variation_id\" value=\"0\" />\
           </div>\
         </div></form>",
        id = product.id,
        name = esc(&product.name),
    );
    out
}

fn render_grouped_add_to_cart_form<C: PluginHost>(
    cx: &mut C,
    product: &Product,
    settings: &CommerceSettings,
    permalink: &str,
    site_base: &str,
) -> String {
    let children = list_grouped_children(cx, product).unwrap_or_default();
    let mut out = format!(
        "<form class=\"cart grouped_form\" action=\"{}\" method=\"post\">\
           <table cellspacing=\"0\" class=\"woocommerce-grouped-product-list group_table\"><tbody>",
        esc(permalink)
    );
    for child in &children {
        let child_href = format!("{site_base}/product/{}/", child.slug);
        let child_price = format_wc_product_price_html(child, &[], settings);
        let _ = write!(
            out,
            "<tr id=\"product-{cid}\" class=\"woocommerce-grouped-product-list-item product\">\
               <td class=\"woocommerce-grouped-product-list-item__quantity\">\
                 <div class=\"quantity\">\
                   <input type=\"number\" id=\"quantity_{cid}\" class=\"input-text qty text\" name=\"quantity[{cid}]\" value=\"0\" min=\"0\" step=\"1\" aria-label=\"{cname} quantity\" />\
                 </div>\
               </td>\
               <td class=\"woocommerce-grouped-product-list-item__label\">\
                 <label for=\"quantity_{cid}\"><a href=\"{href}\">{cname}</a></label>\
               </td>\
               <td class=\"woocommerce-grouped-product-list-item__price\">{child_price}</td>\
             </tr>",
            cid = child.id,
            cname = esc(&child.name),
            href = esc(&child_href),
        );
    }
    let _ = write!(
        out,
        "</tbody></table>\
         <input type=\"hidden\" name=\"add-to-cart\" value=\"{}\" />\
         <button type=\"submit\" class=\"single_add_to_cart_button button alt wp-element-button\">Add to cart</button>\
         </form>",
        product.id
    );
    out
}

fn render_reviews_tab_panel<C: PluginHost>(
    cx: &mut C,
    product: &Product,
    reviews: &[ProductReview],
    permalink: &str,
) -> String {
    let mut out = String::from(
        "<div class=\"woocommerce-Tabs-panel woocommerce-Tabs-panel--reviews panel entry-content wc-tab\" id=\"tab-reviews\" role=\"tabpanel\" aria-labelledby=\"tab-title-reviews\">\
           <div id=\"reviews\" class=\"woocommerce-Reviews\">\
             <div id=\"comments\">",
    );
    if reviews.is_empty() {
        out.push_str("<h2 class=\"woocommerce-Reviews-title\">Reviews</h2>");
        out.push_str("<p class=\"woocommerce-noreviews\">There are no reviews yet.</p>");
    } else {
        let noun = if reviews.len() == 1 {
            "review"
        } else {
            "reviews"
        };
        let _ = write!(
            out,
            "<h2 class=\"woocommerce-Reviews-title\">{} {noun} for <span>{}</span></h2><ol class=\"commentlist\">",
            reviews.len(),
            esc(&product.name),
        );
        for rev in reviews {
            let stars = render_star_rating_html(rev.rating * 100, 0);
            let verified = if rev.verified_purchase {
                " <em class=\"woocommerce-review__verified verified\">(verified owner)</em>"
            } else {
                ""
            };
            let _ = write!(
                out,
                "<li class=\"review even thread-even depth-1\" id=\"li-comment-{rid}\">\
                   <div id=\"comment-{rid}\" class=\"comment_container\">\
                     <div class=\"comment-text\">\
                       {stars}\
                       <p class=\"meta\">\
                         <strong class=\"woocommerce-review__author\">{author}</strong>{verified}\
                         <span class=\"woocommerce-review__dash\">&ndash;</span>\
                         <time class=\"woocommerce-review__published-date\" datetime=\"{date}\">{date}</time>\
                       </p>\
                       <div class=\"description\"><p>{body}</p></div>\
                     </div>\
                   </div>\
                 </li>",
                rid = rev.id,
                author = esc(&rev.reviewer_name),
                date = esc(&rev.created_at),
                body = esc(&rev.review_text),
            );
        }
        out.push_str("</ol>");
    }
    out.push_str("</div>"); // #comments

    let uid = cx.host_current_user_id();
    let user = if uid > 0 {
        cx.host_user_info(uid)
    } else {
        None
    };
    let author_val = user.as_ref().map_or("", |u| u.display_name.as_str());
    let email_val = user.as_ref().map_or("", |u| u.email.as_str());
    let reply_title = if reviews.is_empty() {
        format!(
            "Be the first to review &ldquo;{}&rdquo;",
            esc(&product.name)
        )
    } else {
        "Add a review".into()
    };
    let nonce = cx.host_create_nonce("wprs_commerce_review");

    let _ = write!(
        out,
        "<div id=\"review_form_wrapper\"><div id=\"review_form\">\
           <div id=\"respond\" class=\"comment-respond\">\
             <span id=\"reply-title\" class=\"comment-reply-title\" role=\"heading\" aria-level=\"3\">{reply_title}</span>\
             <form action=\"{href}#reviews\" method=\"post\" id=\"commentform\" class=\"comment-form\">\
               <div class=\"comment-form-rating\">\
                 <label for=\"rating\" id=\"comment-form-rating-label\">Your rating&nbsp;<span class=\"required\">*</span></label>\
                 <select name=\"rating\" id=\"rating\" required>\
                   <option value=\"\">Rate&hellip;</option>\
                   <option value=\"5\">Perfect</option>\
                   <option value=\"4\">Good</option>\
                   <option value=\"3\">Average</option>\
                   <option value=\"2\">Not that bad</option>\
                   <option value=\"1\">Very poor</option>\
                 </select>\
               </div>\
               <p class=\"comment-form-comment\">\
                 <label for=\"comment\">Your review&nbsp;<span class=\"required\">*</span></label>\
                 <textarea id=\"comment\" name=\"comment\" cols=\"45\" rows=\"8\" required></textarea>\
               </p>\
               <p class=\"comment-form-author\">\
                 <label for=\"author\">Name&nbsp;<span class=\"required\">*</span></label>\
                 <input id=\"author\" name=\"author\" type=\"text\" value=\"{author}\" size=\"30\" autocomplete=\"name\" required />\
               </p>\
               <p class=\"comment-form-email\">\
                 <label for=\"email\">Email&nbsp;<span class=\"required\">*</span></label>\
                 <input id=\"email\" name=\"email\" type=\"email\" value=\"{email}\" size=\"30\" autocomplete=\"email\" required />\
               </p>\
               <p class=\"form-submit\">\
                 <input type=\"hidden\" name=\"wpc_action\" value=\"submit_review\" />\
                 <input type=\"hidden\" name=\"product_id\" value=\"{pid}\" />\
                 <input type=\"hidden\" name=\"_wpnonce\" value=\"{nonce}\" />\
                 <input name=\"submit\" type=\"submit\" id=\"submit\" class=\"submit wp-element-button\" value=\"Submit\" />\
               </p>\
             </form>\
           </div>\
         </div></div>\
         <div class=\"clear\"></div>\
         </div></div>",
        href = esc(permalink),
        author = esc(author_val),
        email = esc(email_val),
        pid = product.id,
        nonce = esc(&nonce),
    );
    out
}

fn collect_related_products<C: PluginHost>(
    cx: &mut C,
    anchor: &Product,
    limit: usize,
) -> Vec<Product> {
    let mut related = Vec::new();
    if let Some(&cat_id) = anchor.category_ids.first() {
        let filter = ProductFilter {
            status: Some("publish".into()),
            category_id: Some(cat_id),
            page: 1,
            per_page: limit + 2,
            ..Default::default()
        };
        if let Ok(p) = list_products(cx, &filter) {
            for cand in p.products {
                if cand.id != anchor.id && related.len() < limit {
                    related.push(cand);
                }
            }
        }
    }
    if related.len() < limit {
        let filter = ProductFilter {
            status: Some("publish".into()),
            page: 1,
            per_page: limit + 4,
            ..Default::default()
        };
        if let Ok(p) = list_products(cx, &filter) {
            for cand in p.products {
                if cand.id != anchor.id
                    && !related.iter().any(|r| r.id == cand.id)
                    && related.len() < limit
                {
                    related.push(cand);
                }
            }
        }
    }
    related
}

/// Format an address exactly like WooCommerce's `WC_Countries::get_formatted_address()`:
/// country-specific line order, and the country line omitted when it matches the store's
/// base country (`woocommerce_default_country`).
fn format_address_html(addr: &Address, base_country: &str) -> String {
    let formatted = crate::locale::format_address(addr);
    let mut lines: Vec<&str> = formatted
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let cc = addr.country.trim().to_ascii_uppercase();
    if !cc.is_empty() && cc.eq_ignore_ascii_case(base_country.trim()) {
        let name = crate::locale::country_name(&cc);
        if lines.last().is_some_and(|l| *l == name) {
            lines.pop();
        }
    }
    if lines.is_empty() {
        "N/A".into()
    } else {
        lines
            .iter()
            .map(|l| esc(l))
            .collect::<Vec<_>>()
            .join("<br/>")
    }
}

/// Parse a stored `YYYY-MM-DD HH:MM:SS` (UTC) timestamp into
/// `(ISO-8601 datetime attribute, WordPress "F j, Y" display date)`.
pub(crate) fn wc_date_display(raw: &str) -> (String, String) {
    let t = raw.trim().replace('T', " ");
    let head = t.get(..19).unwrap_or(&t);
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(head, "%Y-%m-%d %H:%M:%S") {
        return (
            format!("{}+00:00", dt.format("%Y-%m-%dT%H:%M:%S")),
            dt.format("%B %-d, %Y").to_string(),
        );
    }
    let day = t.get(..10).unwrap_or(&t);
    if let Ok(d) = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") {
        return (
            d.format("%Y-%m-%d").to_string(),
            d.format("%B %-d, %Y").to_string(),
        );
    }
    (t.clone(), t)
}

/// WooCommerce order-note date (`l jS \o\f F Y, h:ia`), e.g. `Friday 4th of December 2026, 11:44am`.
fn wc_note_date_display(raw: &str) -> String {
    let t = raw.trim().replace('T', " ");
    let head = t.get(..19).unwrap_or(&t);
    let Ok(dt) = chrono::NaiveDateTime::parse_from_str(head, "%Y-%m-%d %H:%M:%S") else {
        return t;
    };
    let day: u32 = dt.format("%-d").to_string().parse().unwrap_or(0);
    let suffix = match (day % 10, day % 100) {
        (1, n) if n != 11 => "st",
        (2, n) if n != 12 => "nd",
        (3, n) if n != 13 => "rd",
        _ => "th",
    };
    format!(
        "{} {day}{suffix} of {}, {}",
        dt.format("%A"),
        dt.format("%B %Y"),
        dt.format("%I:%M%P")
    )
}

/// Product permalink + name lookup cache used by order/download tables.
fn product_link_cached<C: PluginHost>(
    cx: &mut C,
    cache: &mut std::collections::HashMap<i64, Option<(String, String)>>,
    product_id: i64,
    site_base: &str,
) -> Option<(String, String)> {
    if product_id <= 0 {
        return None;
    }
    cache
        .entry(product_id)
        .or_insert_with(|| {
            crate::catalog::get_product(cx, product_id)
                .ok()
                .flatten()
                .filter(|p| !p.slug.is_empty())
                .map(|p| (format!("{site_base}/product/{}/", p.slug), p.name))
        })
        .clone()
}

/// WooCommerce `order/order-downloads.php` / `myaccount/downloads.php` table.
fn render_downloads_table<C: PluginHost>(
    cx: &mut C,
    downloads: &[crate::downloads::DownloadPermission],
    site_base: &str,
    with_title: bool,
) -> String {
    let mut out = String::from("<section class=\"woocommerce-order-downloads\">");
    if with_title {
        out.push_str("<h2 class=\"woocommerce-order-downloads__title\">Downloads</h2>");
    }
    out.push_str(
        "<table class=\"woocommerce-table woocommerce-table--order-downloads shop_table shop_table_responsive order_details\">\
           <thead><tr>\
             <th class=\"download-product\"><span class=\"nobr\">Product</span></th>\
             <th class=\"download-remaining\"><span class=\"nobr\">Downloads remaining</span></th>\
             <th class=\"download-expires\"><span class=\"nobr\">Expires</span></th>\
             <th class=\"download-file\"><span class=\"nobr\">Download</span></th>\
           </tr></thead><tbody>",
    );
    let mut cache = std::collections::HashMap::new();
    for dl in downloads {
        let rem = if dl.downloads_remaining < 0 {
            "&infin;".to_owned()
        } else {
            dl.downloads_remaining.to_string()
        };
        let exp = if dl.expires_at <= 0 {
            "Never".to_owned()
        } else {
            match chrono::DateTime::from_timestamp(dl.expires_at, 0) {
                Some(dt) => format!(
                    "<time datetime=\"{}\" title=\"{}\">{}</time>",
                    dt.format("%Y-%m-%d"),
                    dl.expires_at,
                    dt.format("%B %-d, %Y")
                ),
                None => format_unix(dl.expires_at),
            }
        };
        let product_cell = match product_link_cached(cx, &mut cache, dl.product_id, site_base) {
            Some((href, name)) => format!("<a href=\"{}\">{}</a>", esc(&href), esc(&name)),
            None => esc(&dl.file_name),
        };
        let _ = write!(
            out,
            "<tr>\
               <td class=\"download-product\" data-title=\"Product\">{product_cell}</td>\
               <td class=\"download-remaining\" data-title=\"Downloads remaining\">{rem}</td>\
               <td class=\"download-expires\" data-title=\"Expires\">{exp}</td>\
               <td class=\"download-file\" data-title=\"Download\"><a href=\"{url}\" class=\"woocommerce-MyAccount-downloads-file button alt\">{name}</a></td>\
             </tr>",
            name = esc(&dl.file_name),
            url = esc(&dl.download_url(site_base)),
        );
    }
    out.push_str("</tbody></table></section>");
    out
}

/// WooCommerce `order/order-details.php` (downloads first, then the details table).
fn render_order_details_section<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    site_base: &str,
) -> String {
    let mut out = String::new();

    // `order/order-downloads.php` renders above the order details when permissions exist.
    let downloads = list_downloads_for_order(cx, order.id).unwrap_or_default();
    if !downloads.is_empty() {
        out.push_str(&render_downloads_table(cx, &downloads, site_base, true));
    }

    out.push_str(
        "<section class=\"woocommerce-order-details\">\
           <h2 class=\"woocommerce-order-details__title\">Order details</h2>\
           <table class=\"woocommerce-table woocommerce-table--order-details shop_table order_details\">\
             <thead><tr>\
               <th class=\"woocommerce-table__product-name product-name\">Product</th>\
               <th class=\"woocommerce-table__product-table product-total\">Total</th>\
             </tr></thead><tbody>",
    );

    let mut cache = std::collections::HashMap::new();
    for item in &order.items {
        let name_html = match product_link_cached(cx, &mut cache, item.product_id, site_base) {
            Some((href, _)) => format!("<a href=\"{}\">{}</a>", esc(&href), esc(&item.name)),
            None => esc(&item.name),
        };
        let _ = write!(
            out,
            "<tr class=\"woocommerce-table__line-item order_item\">\
               <td class=\"woocommerce-table__product-name product-name\">{name_html} <strong class=\"product-quantity\">&times;&nbsp;{qty}</strong></td>\
               <td class=\"woocommerce-table__product-total product-total\">{sub}</td>\
             </tr>",
            qty = item.quantity,
            sub = format_wc_price_amount(item.subtotal_cents, settings),
        );
    }

    out.push_str("</tbody><tfoot>");
    let _ = write!(
        out,
        "<tr><th scope=\"row\">Subtotal:</th><td>{}</td></tr>",
        format_wc_price_amount(order.subtotal_cents, settings)
    );
    if order.discount_total_cents > 0 {
        let _ = write!(
            out,
            "<tr><th scope=\"row\">Discount:</th><td>-{}</td></tr>",
            format_wc_price_amount(order.discount_total_cents, settings)
        );
    }
    if order.shipping_total_cents > 0 || !order.shipping_method_title.is_empty() {
        let ship_val = if order.shipping_total_cents > 0 {
            format!(
                "{}{}",
                format_wc_price_amount(order.shipping_total_cents, settings),
                if order.shipping_method_title.is_empty() {
                    String::new()
                } else {
                    format!(
                        "&nbsp;<small class=\"shipped_via\">via {}</small>",
                        esc(&order.shipping_method_title)
                    )
                }
            )
        } else {
            esc(&order.shipping_method_title)
        };
        let _ = write!(
            out,
            "<tr><th scope=\"row\">Shipping:</th><td>{ship_val}</td></tr>"
        );
    }
    if order.tax_total_cents > 0 {
        let _ = write!(
            out,
            "<tr><th scope=\"row\">Tax:</th><td>{}</td></tr>",
            format_wc_price_amount(order.tax_total_cents, settings)
        );
    }
    // WooCommerce 11.3.1 `get_order_item_totals()` order: ... Total, then Payment method.
    let _ = write!(
        out,
        "<tr><th scope=\"row\">Total:</th><td>{}</td></tr>",
        format_wc_price_amount(order.total_cents, settings)
    );
    if !order.payment_method_title.is_empty() {
        let _ = write!(
            out,
            "<tr><th scope=\"row\">Payment method:</th><td>{}</td></tr>",
            esc(&order.payment_method_title)
        );
    }
    if !order.customer_note.trim().is_empty() {
        let _ = write!(
            out,
            "<tr><th>Note:</th><td>{}</td></tr>",
            esc(order.customer_note.trim()).replace('\n', "<br/>")
        );
    }
    out.push_str("</tfoot></table></section>");
    out
}

/// WooCommerce `order/order-details-customer.php`. The shipping column only renders when the
/// order actually needs a shipping address (it has a shipping line), mirroring
/// `$order->needs_shipping_address()`.
fn render_customer_details_section(order: &Order, settings: &CommerceSettings) -> String {
    let needs_shipping =
        order.shipping_total_cents > 0 || !order.shipping_method_title.trim().is_empty();
    let has_shipping = needs_shipping && !order.shipping.is_empty();
    let base_country = settings.store_country.as_str();
    let mut out = String::from("<section class=\"woocommerce-customer-details\">");
    if has_shipping {
        out.push_str(
            "<section class=\"woocommerce-columns woocommerce-columns--2 woocommerce-columns--addresses col2-set addresses\">\
               <div class=\"woocommerce-column woocommerce-column--1 woocommerce-column--billing-address col-1\">",
        );
    }
    out.push_str("<h2 class=\"woocommerce-column__title\">Billing address</h2><address>");
    out.push_str(&format_address_html(&order.billing, base_country));
    if !order.billing.phone.trim().is_empty() {
        let _ = write!(
            out,
            "<p class=\"woocommerce-customer-details--phone\">{}</p>",
            esc(order.billing.phone.trim())
        );
    }
    let email = if !order.billing.email.trim().is_empty() {
        order.billing.email.trim()
    } else {
        order.customer_email.trim()
    };
    if !email.is_empty() {
        let _ = write!(
            out,
            "<p class=\"woocommerce-customer-details--email\">{}</p>",
            esc(email)
        );
    }
    out.push_str("</address>");
    if has_shipping {
        out.push_str(
            "</div><div class=\"woocommerce-column woocommerce-column--2 woocommerce-column--shipping-address col-2\">\
               <h2 class=\"woocommerce-column__title\">Shipping address</h2><address>",
        );
        out.push_str(&format_address_html(&order.shipping, base_country));
        if !order.shipping.phone.trim().is_empty() {
            let _ = write!(
                out,
                "<p class=\"woocommerce-customer-details--phone\">{}</p>",
                esc(order.shipping.phone.trim())
            );
        }
        out.push_str("</address></div></section>");
    }
    out.push_str("</section>");
    out
}

/// Render exact WooCommerce 11.3.1 Order Received / Thank You page (`checkout/thankyou.php`).
pub fn render_order_received_html<C: PluginHost>(
    cx: &mut C,
    order: Option<&Order>,
    settings: &CommerceSettings,
) -> String {
    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');

    let mut out = String::from(
        "<div class=\"woocommerce alignwide\">\
           <h1 class=\"wp-block-post-title\">Order received</h1>\
           <div class=\"woocommerce-order\">",
    );

    let Some(ord) = order else {
        out.push_str(
            "<p class=\"woocommerce-notice woocommerce-notice--success woocommerce-thankyou-order-received\">Thank you. Your order has been received.</p>\
             </div></div>",
        );
        return out;
    };

    if ord.status == "failed" {
        let _ = write!(
            out,
            "<p class=\"woocommerce-notice woocommerce-notice--error woocommerce-thankyou-order-failed\">\
               Unfortunately your order cannot be processed as the originating bank/merchant has declined your transaction. Please attempt your purchase again.\
             </p>\
             <p class=\"woocommerce-notice woocommerce-notice--error woocommerce-thankyou-order-failed-actions\">\
               <a href=\"{base}/checkout/order-pay/{id}/?key={key}\" class=\"button pay wp-element-button\">Pay</a>\
               <a href=\"{base}/my-account/\" class=\"button pay wp-element-button\">My account</a>\
             </p>",
            base = esc(site_base),
            id = ord.id,
            key = esc(&ord.order_key),
        );
    } else {
        out.push_str(
            "<p class=\"woocommerce-notice woocommerce-notice--success woocommerce-thankyou-order-received\">Thank you. Your order has been received.</p>",
        );
        out.push_str("<ul class=\"woocommerce-order-overview woocommerce-thankyou-order-details order_details\">");
        let _ = write!(
            out,
            "<li class=\"woocommerce-order-overview__order order\">Order number: <strong>{}</strong></li>",
            esc(&ord.order_number)
        );
        let _ = write!(
            out,
            "<li class=\"woocommerce-order-overview__date date\">Date: <strong>{}</strong></li>",
            esc(&ord.created_at)
        );
        let email = if !ord.billing.email.trim().is_empty() {
            ord.billing.email.trim()
        } else {
            ord.customer_email.trim()
        };
        if !email.is_empty() {
            let _ = write!(
                out,
                "<li class=\"woocommerce-order-overview__email email\">Email: <strong>{}</strong></li>",
                esc(email)
            );
        }
        let _ = write!(
            out,
            "<li class=\"woocommerce-order-overview__total total\">Total: <strong>{}</strong></li>",
            format_wc_price_amount(ord.total_cents, settings)
        );
        if !ord.payment_method_title.is_empty() {
            let _ = write!(
                out,
                "<li class=\"woocommerce-order-overview__payment-method method\">Payment method: <strong>{}</strong></li>",
                esc(&ord.payment_method_title)
            );
        }
        out.push_str("</ul>");

        if let Some(gw) = find_gateway(settings, &ord.payment_method)
            && !gw.instructions.trim().is_empty()
        {
            let _ = write!(
                out,
                "<p class=\"woocommerce-bacs-bank-details\">{}</p>",
                esc(gw.instructions.trim())
            );
        }
    }

    let thankyou_extra = match wprs_sdk::hooks::apply_filters_dynamic(
        cx,
        "woocommerce_thankyou_html",
        wprs_php::Value::String(Vec::new()),
        &[wprs_php::Value::Int(ord.id)],
    ) {
        wprs_php::Value::String(b) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    };
    if !thankyou_extra.is_empty() {
        out.push_str(&thankyou_extra);
    }

    out.push_str(&render_order_details_section(cx, ord, settings, site_base));
    out.push_str(&render_customer_details_section(ord, settings));
    out.push_str("</div></div>");
    out
}

/// Render exact WooCommerce 11.3.1 Pay for Order page (`checkout/form-pay.php`).
pub fn render_order_pay_html<C: PluginHost>(
    cx: &mut C,
    order: &Order,
    settings: &CommerceSettings,
    notices_html: &str,
    pay_nonce: &str,
) -> String {
    let gateways = enabled_gateways_with_custom(cx, settings);
    let mut out = format!(
        "<div class=\"woocommerce alignwide\">\
           <h1 class=\"wp-block-post-title\">Pay for order #{num}</h1>\
           <div class=\"woocommerce-notices-wrapper\">{notices_html}</div>\
           <form id=\"order_review\" method=\"post\">\
             <table class=\"shop_table\">\
               <thead><tr>\
                 <th class=\"product-name\">Product</th>\
                 <th class=\"product-quantity\">Qty</th>\
                 <th class=\"product-total\">Totals</th>\
               </tr></thead><tbody>",
        num = esc(&order.order_number),
    );
    for item in &order.items {
        let _ = write!(
            out,
            "<tr class=\"order_item\">\
               <td class=\"product-name\">{name}</td>\
               <td class=\"product-quantity\"><strong class=\"product-quantity\">&times;&nbsp;{qty}</strong></td>\
               <td class=\"product-subtotal\">{sub}</td>\
             </tr>",
            name = esc(&item.name),
            qty = item.quantity,
            sub = format_wc_price_amount(item.subtotal_cents, settings),
        );
    }
    out.push_str("</tbody><tfoot>");
    let _ = write!(
        out,
        "<tr><th scope=\"row\" colspan=\"2\">Subtotal:</th><td class=\"product-total\">{}</td></tr>",
        format_wc_price_amount(order.subtotal_cents, settings)
    );
    if order.discount_total_cents > 0 {
        let _ = write!(
            out,
            "<tr><th scope=\"row\" colspan=\"2\">Discount:</th><td class=\"product-total\">-{}</td></tr>",
            format_wc_price_amount(order.discount_total_cents, settings)
        );
    }
    if order.shipping_total_cents > 0 {
        let _ = write!(
            out,
            "<tr><th scope=\"row\" colspan=\"2\">Shipping:</th><td class=\"product-total\">{}</td></tr>",
            format_wc_price_amount(order.shipping_total_cents, settings)
        );
    }
    if order.tax_total_cents > 0 {
        let _ = write!(
            out,
            "<tr><th scope=\"row\" colspan=\"2\">Tax:</th><td class=\"product-total\">{}</td></tr>",
            format_wc_price_amount(order.tax_total_cents, settings)
        );
    }
    let _ = write!(
        out,
        "<tr><th scope=\"row\" colspan=\"2\">Total:</th><td class=\"product-total\">{}</td></tr>",
        format_wc_price_amount(order.total_cents, settings)
    );
    out.push_str("</tfoot></table>");

    out.push_str("<div id=\"payment\">");
    out.push_str(
        "<ul class=\"wc_payment_methods payment_methods methods\" aria-label=\"Payment methods\">",
    );
    if gateways.is_empty() {
        out.push_str(
            "<li><div class=\"woocommerce-info\">Sorry, it seems that there are no available payment methods for your location. Please contact us if you require assistance or wish to make alternate arrangements.</div></li>",
        );
    } else {
        for (idx, gw) in gateways.iter().enumerate() {
            let checked = if (!order.payment_method.is_empty()
                && gw.id.eq_ignore_ascii_case(&order.payment_method))
                || (order.payment_method.is_empty() && idx == 0)
            {
                " checked=\"checked\""
            } else {
                ""
            };
            let _ = write!(
                out,
                "<li class=\"wc_payment_method payment_method_{id}\">\
                   <input id=\"payment_method_{id}\" type=\"radio\" class=\"input-radio\" name=\"payment_method\" value=\"{id}\"{checked} />\
                   <label for=\"payment_method_{id}\">{title}</label>\
                   <div class=\"payment_box payment_method_{id}\"><p>{desc}</p></div>\
                 </li>",
                id = esc(&gw.id),
                title = esc(&gw.title),
                desc = esc(&gw.description),
            );
        }
    }
    let _ = write!(
        out,
        "</ul>\
         <div class=\"form-row\">\
           <input type=\"hidden\" name=\"woocommerce_pay\" value=\"1\" />\
           <input type=\"hidden\" name=\"woocommerce-pay-nonce\" value=\"{nonce}\" />\
           <button type=\"submit\" class=\"button alt wp-element-button\" id=\"place_order\" value=\"Pay for order\" data-value=\"Pay for order\">Pay for order</button>\
         </div></div></form></div>",
        nonce = esc(pay_nonce),
    );
    out
}

/// Render exact WooCommerce 11.3.1 Order Tracking page (`order/form-tracking.php` &
/// `order/tracking.php`).
pub fn render_order_tracking_html<C: PluginHost>(
    cx: &mut C,
    tracked_order: Option<&Order>,
    order_id_val: &str,
    email_val: &str,
    notices_html: &str,
    tracking_nonce: &str,
    settings: &CommerceSettings,
) -> String {
    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');

    let mut out = format!(
        "<div class=\"woocommerce alignwide\">\
           <h1 class=\"wp-block-post-title\">Order tracking</h1>\
           <div class=\"woocommerce-notices-wrapper\">{notices_html}</div>"
    );

    if let Some(ord) = tracked_order {
        let _ = write!(
            out,
            "<p class=\"order-info\">Order #<mark class=\"order-number\">{num}</mark> was placed on <mark class=\"order-date\">{date}</mark> and is currently <mark class=\"order-status\">{status}</mark>.</p>",
            num = esc(&ord.order_number),
            date = esc(&ord.created_at),
            status = esc(&format_status_label(&ord.status)),
        );
        let notes: Vec<_> = list_order_notes(cx, ord.id)
            .unwrap_or_default()
            .into_iter()
            .filter(|n| n.is_customer_note)
            .collect();
        if !notes.is_empty() {
            out.push_str("<h2>Order updates</h2><ol class=\"commentlist notes\">");
            for note in &notes {
                let _ = write!(
                    out,
                    "<li class=\"comment note\"><div class=\"comment_container\"><div class=\"comment-text\">\
                       <p class=\"meta\">{date}</p>\
                       <div class=\"description\"><p>{body}</p></div>\
                       <div class=\"clear\"></div>\
                     </div><div class=\"clear\"></div></div></li>",
                    date = esc(&note.created_at),
                    body = esc(&note.note),
                );
            }
            out.push_str("</ol>");
        }
        out.push_str(&render_order_details_section(cx, ord, settings, site_base));
        out.push_str(&render_customer_details_section(ord, settings));
    } else {
        let _ = write!(
            out,
            "<form action=\"{base}/order-tracking/\" method=\"post\" class=\"woocommerce-form woocommerce-form-track-order track_order\">\
               <p>To track your order please enter your Order ID in the box below and press the &ldquo;Track&rdquo; button. This was given to you on your receipt and in the confirmation email you should have received.</p>\
               <p class=\"form-row form-row-first\">\
                 <label for=\"orderid\">Order ID</label>\
                 <input class=\"input-text\" type=\"text\" name=\"orderid\" id=\"orderid\" value=\"{oid}\" placeholder=\"Found in your order confirmation email.\" />\
               </p>\
               <p class=\"form-row form-row-last\">\
                 <label for=\"order_email\">Billing email</label>\
                 <input class=\"input-text\" type=\"text\" name=\"order_email\" id=\"order_email\" value=\"{email}\" placeholder=\"Email you used during checkout.\" />\
               </p>\
               <div class=\"clear\"></div>\
               <p class=\"form-row\">\
                 <button type=\"submit\" class=\"button wp-element-button\" name=\"track\" value=\"Track\">Track</button>\
               </p>\
               <input type=\"hidden\" name=\"woocommerce-order-tracking-nonce\" value=\"{nonce}\" />\
             </form>",
            base = esc(site_base),
            oid = esc(order_id_val),
            email = esc(email_val),
            nonce = esc(tracking_nonce),
        );
    }

    out.push_str("</div>");
    out
}

/// WooCommerce 11.3.1 block-theme notice banner (`templates/block-notices/{success,error,notice}.php`).
pub(crate) fn wc_notice_banner(kind: &str, message_html: &str) -> String {
    let (cls, path) = match kind {
        "success" => (
            "is-success",
            "M16.7 7.1l-6.3 8.5-3.3-2.5-.9 1.2 4.5 3.4L17.9 8z",
        ),
        "error" => (
            "is-error",
            "M12 3.2c-4.8 0-8.8 3.9-8.8 8.8 0 4.8 3.9 8.8 8.8 8.8 4.8 0 8.8-3.9 8.8-8.8 0-4.8-4-8.8-8.8-8.8zm0 16c-4 0-7.2-3.3-7.2-7.2C4.8 8 8 4.8 12 4.8s7.2 3.3 7.2 7.2c0 4-3.2 7.2-7.2 7.2zM11 17h2v-6h-2v6zm0-8h2V7h-2v2z",
        ),
        _ => (
            "is-info",
            "M12 3.2c-4.8 0-8.8 3.9-8.8 8.8 0 4.8 3.9 8.8 8.8 8.8 4.8 0 8.8-3.9 8.8-8.8 0-4.8-4-8.8-8.8-8.8zm0 16c-4 0-7.2-3.3-7.2-7.2C4.8 8 8 4.8 12 4.8s7.2 3.3 7.2 7.2c0 4-3.2 7.2-7.2 7.2zM11 17h2v-6h-2v6zm0-8h2V7h-2v2z",
        ),
    };
    let role = if kind == "error" || kind == "success" {
        "alert"
    } else {
        "status"
    };
    format!(
        "<div class=\"wc-block-components-notice-banner {cls}\" role=\"{role}\">\
           <svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\" aria-hidden=\"true\" focusable=\"false\"><path d=\"{path}\"></path></svg>\
           <div class=\"wc-block-components-notice-banner__content\">{message_html}</div>\
         </div>"
    )
}

/// Wrap My Account content in Twenty Twenty-Five's `page.html` template structure exactly as
/// PHP WooCommerce renders `/my-account/*` (`group.alignfull` > `post-title` > `post-content`).
fn wc_account_page_wrap(title: &str, woocommerce_inner: &str) -> String {
    format!(
        "<div class=\"wp-block-group alignfull has-global-padding is-layout-constrained wp-block-group-is-layout-constrained\" style=\"padding-top:var(--wp--preset--spacing--60);padding-bottom:var(--wp--preset--spacing--60)\">\
           <h1 class=\"wp-block-post-title\">{title}</h1>\
           <div class=\"entry-content alignfull wp-block-post-content has-global-padding is-layout-constrained wp-block-post-content-is-layout-constrained\">\
             <div class=\"woocommerce\">{woocommerce_inner}</div>\
           </div>\
         </div>",
        title = esc(title),
    )
}

/// Normalize the My Account endpoint from the path (`/my-account/<ep>/`) or legacy `?tab=`.
fn resolve_account_endpoint(req: Option<&PluginFrontendRequest>, endpoint: Option<&str>) -> String {
    let ep = endpoint
        .map(|s| s.trim().trim_matches('/').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            req.and_then(|r| r.get_str("tab"))
                .map(|s| s.trim().to_ascii_lowercase())
        })
        .unwrap_or_default();
    match ep.as_str() {
        "addresses" => req
            .and_then(|r| r.get_str("edit"))
            .map(|k| format!("edit-address/{}", k.trim().to_ascii_lowercase()))
            .unwrap_or_else(|| "edit-address".into()),
        "account" => "edit-account".into(),
        "dashboard" => String::new(),
        _ => ep,
    }
}

/// Returns `(state_label, state_required, postcode_label)` for the WooCommerce address locale.
fn address_locale_labels(cc: &str) -> (&'static str, bool, &'static str) {
    match cc {
        "US" => ("State", true, "ZIP Code"),
        "AU" => ("State", true, "Postcode"),
        "CA" => ("Province", true, "Postal code"),
        "GB" => ("County", false, "Postcode"),
        "NZ" => ("Region", true, "Postcode"),
        "IN" => ("State", true, "PIN Code"),
        "IE" => ("County", true, "Eircode"),
        _ => ("State / County", false, "Postcode / ZIP"),
    }
}

/// `wc_country_select_params.countries` JSON string (`{"US":{"AL":"Alabama",...},...}`).
fn wc_country_states_json() -> &'static str {
    static JSON: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    JSON.get_or_init(|| {
        let mut map = JsonMap::new();
        for c in crate::locale::list_countries() {
            let states = crate::locale::states_for_country(c.code);
            if states.is_empty() {
                continue;
            }
            let mut inner = JsonMap::new();
            for s in states {
                inner.insert(s.code.to_owned(), JsonValue::String(s.name.to_owned()));
            }
            map.insert(c.code.to_owned(), JsonValue::Object(inner));
        }
        JsonValue::Object(map).to_string()
    })
}

/// Extra `<head>` / footer assets WooCommerce enqueues on specific My Account endpoints
/// (`select2.css`, `selectWoo`, `wc-country-select`, `wc-address-i18n` on Edit Address).
pub fn my_account_endpoint_assets(
    req: Option<&PluginFrontendRequest>,
    endpoint: Option<&str>,
) -> (String, String) {
    let ep = resolve_account_endpoint(req, endpoint);
    if !ep.starts_with("edit-address/") {
        return (String::new(), String::new());
    }
    let head = format!(
        "<link rel=\"stylesheet\" id=\"select2-css\" href=\"{base}/css/select2.css?ver={ver}\" media=\"all\" />{marker}",
        marker = crate::storefront_theme::WC_PRE_CORE_HEAD_END,
        base = WC_ASSETS_BASE,
        ver = WC_ASSET_VERSION,
    );
    let country_params = json!({
        "countries": wc_country_states_json(),
        "i18n_select_state_text": "Select an option\u{2026}",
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
    });
    let footer = format!(
        "<script src=\"{base}/js/selectWoo/selectWoo.full.min.js?ver=1.0.9-wc.{ver}\" id=\"selectWoo-js\"></script>\n\
         <script id=\"wc-country-select-js-extra\">var wc_country_select_params = {cparams};</script>\n\
         <script src=\"{base}/js/frontend/country-select.min.js?ver={ver}\" id=\"wc-country-select-js\"></script>\n\
         <script id=\"wc-address-i18n-js-extra\">var wc_address_i18n_params = {WC_ADDRESS_I18N_PARAMS_JSON};</script>\n\
         <script src=\"{base}/js/frontend/address-i18n.min.js?ver={ver}\" id=\"wc-address-i18n-js\"></script>",
        base = WC_ASSETS_BASE,
        ver = WC_ASSET_VERSION,
        cparams = safe_inline_json(&country_params),
    );
    (head, footer)
}

/// Result of a WooCommerce My Account form submission (`WC_Form_Handler` parity).
pub enum MyAccountPostOutcome {
    /// Success: redirect (Post/Redirect/Get) to this absolute URL.
    Redirect(String),
    /// Validation failed: re-render the form with these notice banners.
    Errors(String),
}

fn post_val(req: &PluginFrontendRequest, key: &str) -> String {
    req.post_str(key)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// Handle My Account POSTs (`edit_address`, `save_account_details`, delete payment method),
/// mirroring `WC_Form_Handler::save_address()` / `save_account_details()`.
pub fn handle_my_account_post_v11<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    endpoint: Option<&str>,
    settings: &CommerceSettings,
) -> Option<MyAccountPostOutcome> {
    if !req.is_post() {
        return None;
    }
    let uid = cx.host_current_user_id();
    if uid == 0 {
        return None;
    }
    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/').to_owned();
    let ep = resolve_account_endpoint(Some(req), endpoint);
    let action = req.post_str("action").unwrap_or_default();
    let user = cx.host_user_info(uid);
    let user_email = user
        .as_ref()
        .map(|u| u.email.trim().to_owned())
        .filter(|e| !e.is_empty());
    let load_profile = |cx: &mut C| -> Option<CustomerProfile> {
        let p = cx.host_table_prefix();
        let rows = cx
            .host_db_query(&format!(
                "SELECT id FROM {p}wc_customer_profiles WHERE user_id = {uid} ORDER BY id DESC LIMIT 1"
            ))
            .ok()?;
        let id = rows.first().and_then(|r| crate::schema::row_i64(r, "id"))?;
        crate::customers::get_customer(cx, id).ok().flatten()
    };

    match action.trim() {
        "edit_address" => {
            let nonce = post_val(req, "woocommerce-edit-address-nonce");
            if !cx.host_verify_nonce(&nonce, "woocommerce-edit_address") {
                return Some(MyAccountPostOutcome::Errors(wc_notice_banner(
                    "error",
                    "Your session has expired. Please reload the page and try again.",
                )));
            }
            let kind = match ep.strip_prefix("edit-address/") {
                Some("shipping") => "shipping",
                Some("billing") => "billing",
                _ => return None,
            };
            let f = |k: &str| post_val(req, &format!("{kind}_{k}"));
            let country = f("country").to_ascii_uppercase();
            let has_states = !crate::locale::states_for_country(&country).is_empty();
            let locale_cc = if country.is_empty() {
                settings.store_country.to_ascii_uppercase()
            } else {
                country.clone()
            };
            let (state_label, state_req, postcode_label) = address_locale_labels(&locale_cc);
            let mut required: Vec<(&str, &str)> = vec![
                ("first_name", "First name"),
                ("last_name", "Last name"),
                ("country", "Country / Region"),
                ("address_1", "Street address"),
                ("city", "Town / City"),
            ];
            if state_req || has_states {
                required.push(("state", state_label));
            }
            required.push(("postcode", postcode_label));
            if kind == "billing" {
                required.push(("email", "Email address"));
            }
            let mut errors = String::new();
            for (key, label) in &required {
                if f(key).is_empty() {
                    errors.push_str(&wc_notice_banner(
                        "error",
                        &format!("<strong>{}</strong> is a required field.", esc(label)),
                    ));
                }
            }
            let email = f("email");
            if kind == "billing" && !email.is_empty() && !email.contains('@') {
                errors.push_str(&wc_notice_banner(
                    "error",
                    "<strong>Email address</strong> is not a valid email address.",
                ));
            }
            if !errors.is_empty() {
                return Some(MyAccountPostOutcome::Errors(errors));
            }
            let addr = Address {
                first_name: f("first_name"),
                last_name: f("last_name"),
                company: f("company"),
                address_1: f("address_1"),
                address_2: f("address_2"),
                city: f("city"),
                state: f("state"),
                postcode: f("postcode"),
                country,
                email: if kind == "billing" {
                    email
                } else {
                    String::new()
                },
                phone: f("phone"),
            };
            let result = if let Some(mut profile) = load_profile(cx) {
                profile.user_id = uid;
                if kind == "billing" {
                    if profile.first_name.trim().is_empty() {
                        profile.first_name = addr.first_name.clone();
                    }
                    if profile.last_name.trim().is_empty() {
                        profile.last_name = addr.last_name.clone();
                    }
                    profile.billing = addr;
                } else {
                    profile.shipping = addr;
                }
                crate::customers::update_customer(cx, profile).map(|_| ())
            } else {
                let email = user_email.clone().unwrap_or_else(|| addr.email.clone());
                let mut profile = CustomerProfile {
                    user_id: uid,
                    email,
                    username: user.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
                    ..Default::default()
                };
                if kind == "billing" {
                    profile.first_name = addr.first_name.clone();
                    profile.last_name = addr.last_name.clone();
                    profile.billing = addr;
                } else {
                    profile.shipping = addr;
                }
                crate::customers::create_customer(cx, profile, None).map(|_| ())
            };
            Some(match result {
                Ok(()) => MyAccountPostOutcome::Redirect(format!(
                    "{site_base}/my-account/edit-address/?wc_notice=address_saved"
                )),
                Err(e) => MyAccountPostOutcome::Errors(wc_notice_banner("error", &esc(&e))),
            })
        }
        "save_account_details" => {
            let nonce = post_val(req, "save-account-details-nonce");
            if !cx.host_verify_nonce(&nonce, "save_account_details") {
                return Some(MyAccountPostOutcome::Errors(wc_notice_banner(
                    "error",
                    "Your session has expired. Please reload the page and try again.",
                )));
            }
            let first = post_val(req, "account_first_name");
            let last = post_val(req, "account_last_name");
            let display = post_val(req, "account_display_name");
            let email = post_val(req, "account_email").to_ascii_lowercase();
            let pass_cur = req.post_str("password_current").unwrap_or_default();
            let pass1 = req.post_str("password_1").unwrap_or_default();
            let pass2 = req.post_str("password_2").unwrap_or_default();

            let mut errors = String::new();
            for (val, label) in [
                (&first, "First name"),
                (&last, "Last name"),
                (&display, "Display name"),
                (&email, "Email address"),
            ] {
                if val.is_empty() {
                    errors.push_str(&wc_notice_banner(
                        "error",
                        &format!("<strong>{label}</strong> is a required field."),
                    ));
                }
            }
            if !email.is_empty() && !email.contains('@') {
                errors.push_str(&wc_notice_banner(
                    "error",
                    "Please provide a valid email address.",
                ));
            }
            let prev_email = user.as_ref().map(|u| u.email.trim()).unwrap_or("");
            let email_changed = !prev_email.is_empty() && !prev_email.eq_ignore_ascii_case(&email);
            let wants_password_change = !pass1.is_empty() || !pass2.is_empty();
            if (wants_password_change || email_changed) && pass_cur.is_empty() {
                errors.push_str(&wc_notice_banner(
                    "error",
                    "Please enter your current password.",
                ));
            } else if (wants_password_change || email_changed)
                && !cx.host_verify_user_password(uid, &pass_cur)
            {
                errors.push_str(&wc_notice_banner(
                    "error",
                    "Your current password is incorrect.",
                ));
            }
            if !pass_cur.is_empty() && !wants_password_change && !email_changed {
                errors.push_str(&wc_notice_banner(
                    "error",
                    "Please fill out all password fields.",
                ));
            }
            if wants_password_change && pass1 != pass2 {
                errors.push_str(&wc_notice_banner("error", "New passwords do not match."));
            }
            if !errors.is_empty() {
                return Some(MyAccountPostOutcome::Errors(errors));
            }

            if let Err(e) = cx.host_update_user(uid, Some(&email), Some(&display)) {
                return Some(MyAccountPostOutcome::Errors(wc_notice_banner(
                    "error",
                    &esc(&e),
                )));
            }
            if !pass1.is_empty()
                && let Err(e) = cx.host_update_user_password(uid, &pass1)
            {
                return Some(MyAccountPostOutcome::Errors(wc_notice_banner(
                    "error",
                    &esc(&e),
                )));
            }
            let res = if let Some(mut profile) = load_profile(cx) {
                let prev_email = profile.email.clone();
                profile.user_id = uid;
                profile.first_name = first;
                profile.last_name = last;
                if profile.billing.email.trim().is_empty()
                    || profile.billing.email.eq_ignore_ascii_case(&prev_email)
                {
                    profile.billing.email = email.clone();
                }
                profile.email = email;
                crate::customers::update_customer(cx, profile).map(|_| ())
            } else {
                let profile = CustomerProfile {
                    user_id: uid,
                    email,
                    first_name: first,
                    last_name: last,
                    username: user.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
                    ..Default::default()
                };
                crate::customers::create_customer(cx, profile, None).map(|_| ())
            };
            Some(match res {
                Ok(()) => MyAccountPostOutcome::Redirect(format!(
                    "{site_base}/my-account/?wc_notice=account_saved"
                )),
                Err(e) => MyAccountPostOutcome::Errors(wc_notice_banner("error", &esc(&e))),
            })
        }
        "delete_payment_method" => {
            let nonce = post_val(req, "wpc_account_nonce");
            if !cx.host_verify_nonce(&nonce, MY_ACCOUNT_NONCE_ACTION) {
                return None;
            }
            if let Some(mut profile) = load_profile(cx) {
                profile.stripe_payment_method_id.clear();
                let _ = crate::customers::update_customer(cx, profile);
            }
            Some(MyAccountPostOutcome::Redirect(format!(
                "{site_base}/my-account/payment-methods/?wc_notice=payment_method_deleted"
            )))
        }
        _ => None,
    }
}

/// Render exact WooCommerce 11.3.1 My Account HTML (`templates/myaccount/*.php`),
/// supporting logged-out Login/Register (`#customer_login.u-columns.col2-set`), Lost Password
/// (`form-lost-password.php`), and logged-in `nav.woocommerce-MyAccount-navigation` +
/// `div.woocommerce-MyAccount-content` across Dashboard, Orders, View Order, Downloads,
/// Addresses, Edit Address, Payment Methods, and Account Details.
///
/// The output is wrapped in Twenty Twenty-Five's `page.html` group/post-title/post-content
/// structure with the per-endpoint title (`Orders`, `Order #37`, `Addresses`, ...).
pub fn render_my_account_html<C: PluginHost>(
    cx: &mut C,
    req: Option<&PluginFrontendRequest>,
    view_order_id: Option<i64>,
    endpoint: Option<&str>,
    settings: &CommerceSettings,
    notices_html: &str,
) -> String {
    let site_url = cx.host_site_url();
    let site_base = site_url.trim_end_matches('/');

    let ep = resolve_account_endpoint(req, endpoint);

    // Lost password endpoint works both logged out and logged in.
    if ep == "lost-password" {
        let nonce = cx.host_create_nonce(LOST_PASSWORD_NONCE_ACTION);
        let login_val = req
            .and_then(|r| r.post_str("user_login"))
            .unwrap_or_default();
        let inner = format!(
            "<div class=\"woocommerce-notices-wrapper\">{notices_html}</div>\
             <form method=\"post\" action=\"{base}/my-account/lost-password/\" class=\"woocommerce-ResetPassword lost_reset_password\">\
               <p>Lost your password? Please enter your username or email address. You will receive a link to create a new password via email.</p>\
               <p class=\"woocommerce-form-row woocommerce-form-row--first form-row form-row-first\">\
                 <label for=\"user_login\">Username or email&nbsp;<span class=\"required\" aria-hidden=\"true\">*</span><span class=\"screen-reader-text\">Required</span></label>\
                 <input class=\"woocommerce-Input woocommerce-Input--text input-text\" type=\"text\" name=\"user_login\" id=\"user_login\" value=\"{login}\" autocomplete=\"username\" required aria-required=\"true\" />\
               </p>\
               <div class=\"clear\"></div>\
               <p class=\"woocommerce-form-row form-row\">\
                 <input type=\"hidden\" name=\"wc_reset_password\" value=\"true\" />\
                 <input type=\"hidden\" name=\"woocommerce-lost-password-nonce\" value=\"{nonce}\" />\
                 <button type=\"submit\" class=\"woocommerce-Button button wp-element-button\" value=\"Reset password\">Reset password</button>\
               </p>\
             </form>",
            base = esc(site_base),
            login = esc(&login_val),
            nonce = esc(&nonce),
        );
        return wc_account_page_wrap("Lost password", &inner);
    }

    let uid = cx.host_current_user_id();
    if uid == 0 {
        let inner = render_my_account_logged_out(cx, site_base, notices_html);
        return wc_account_page_wrap("My account", &inner);
    }

    let user = cx.host_user_info(uid);
    let login_name = user.as_ref().map_or("Customer", |u| {
        if !u.display_name.trim().is_empty() {
            u.display_name.as_str()
        } else {
            u.login.as_str()
        }
    });
    let user_email = user
        .as_ref()
        .map(|u| u.email.trim())
        .filter(|e| !e.is_empty());

    let profile = {
        let p = cx.host_table_prefix();
        cx.host_db_query(&format!(
            "SELECT id FROM {p}wc_customer_profiles WHERE user_id = {uid} ORDER BY id DESC LIMIT 1"
        ))
        .ok()
        .and_then(|rows| rows.first().and_then(|r| crate::schema::row_i64(r, "id")))
        .and_then(|id| crate::customers::get_customer(cx, id).ok().flatten())
    }
    .unwrap_or_else(|| CustomerProfile {
        user_id: uid,
        email: user_email.unwrap_or("").to_owned(),
        ..Default::default()
    });

    // `Payment methods` only appears when a tokenization-capable gateway is enabled.
    let show_payment_methods =
        settings.stripe_enabled || !profile.stripe_payment_method_id.trim().is_empty();

    let active_nav = if view_order_id.is_some() || ep == "orders" {
        "orders"
    } else if ep == "downloads" {
        "downloads"
    } else if ep == "edit-address" || ep.starts_with("edit-address/") {
        "edit-address"
    } else if ep == "payment-methods" && show_payment_methods {
        "payment-methods"
    } else if ep == "edit-account" {
        "edit-account"
    } else {
        "dashboard"
    };

    let mut nav_items: Vec<(&str, &str, String)> = vec![
        ("dashboard", "Dashboard", format!("{site_base}/my-account/")),
        (
            "orders",
            "Orders",
            format!("{site_base}/my-account/orders/"),
        ),
        (
            "downloads",
            "Downloads",
            format!("{site_base}/my-account/downloads/"),
        ),
        (
            "edit-address",
            "Addresses",
            format!("{site_base}/my-account/edit-address/"),
        ),
    ];
    if show_payment_methods {
        nav_items.push((
            "payment-methods",
            "Payment methods",
            format!("{site_base}/my-account/payment-methods/"),
        ));
    }
    nav_items.push((
        "edit-account",
        "Account details",
        format!("{site_base}/my-account/edit-account/"),
    ));
    let logout_url = format!(
        "{site_base}/wp-login.php?action=logout&redirect_to={}",
        url_encode_component(&format!("{site_base}/my-account/"))
    );
    nav_items.push(("customer-logout", "Log out", logout_url.clone()));

    let mut out = String::from(
        "<nav class=\"woocommerce-MyAccount-navigation\" aria-label=\"Account pages\"><ul>",
    );
    for (slug, label, href) in &nav_items {
        let is_active = *slug == active_nav;
        let _ = write!(
            out,
            "<li class=\"woocommerce-MyAccount-navigation-link woocommerce-MyAccount-navigation-link--{slug}{active_cls}\">\
               <a href=\"{href}\"{aria_cur}>{label}</a>\
             </li>",
            active_cls = if is_active { " is-active" } else { "" },
            aria_cur = if is_active {
                " aria-current=\"page\""
            } else {
                ""
            },
            href = esc(href),
        );
    }
    out.push_str("</ul></nav>");

    // Success notices carried across the Post/Redirect/Get hop.
    let mut notices = String::from(notices_html);
    if let Some(code) = req.and_then(|r| r.get_str("wc_notice")) {
        let msg = match code.trim() {
            "address_saved" => Some("Address changed successfully."),
            "account_saved" => Some("Account details changed successfully."),
            "order_cancelled" => Some("Your order was cancelled."),
            "payment_method_deleted" => Some("Payment method deleted."),
            _ => None,
        };
        if let Some(m) = msg {
            notices.push_str(&wc_notice_banner("success", m));
        }
    }
    let _ = write!(
        out,
        "<div class=\"woocommerce-MyAccount-content\"><div class=\"woocommerce-notices-wrapper\">{notices}</div>"
    );

    let acct_nonce = cx.host_create_nonce(MY_ACCOUNT_NONCE_ACTION);
    let mut title = match active_nav {
        "orders" => "Orders".to_owned(),
        "downloads" => "Downloads".to_owned(),
        "edit-address" => "Addresses".to_owned(),
        "payment-methods" => "Payment methods".to_owned(),
        "edit-account" => "Account details".to_owned(),
        _ => "My account".to_owned(),
    };
    if let Some(oid) = view_order_id {
        let (html, order_title) = render_my_account_view_order(
            cx,
            uid,
            user_email,
            oid,
            settings,
            site_base,
            &acct_nonce,
        );
        if let Some(t) = order_title {
            title = t;
        }
        out.push_str(&html);
    } else {
        match active_nav {
            "orders" => {
                out.push_str(&render_my_account_orders(
                    cx, uid, user_email, settings, site_base,
                ));
            }
            "downloads" => {
                out.push_str(&render_my_account_downloads(cx, uid, user_email, site_base));
            }
            "edit-address" => {
                let edit_kind = ep.strip_prefix("edit-address/");
                out.push_str(&render_my_account_addresses(
                    cx, req, &profile, edit_kind, settings, site_base,
                ));
            }
            "payment-methods" => {
                out.push_str(&render_my_account_payment_methods(
                    &profile,
                    site_base,
                    &acct_nonce,
                ));
            }
            "edit-account" => {
                out.push_str(&render_my_account_edit_details(
                    cx,
                    req,
                    &profile,
                    login_name,
                    user_email.unwrap_or(""),
                    settings,
                ));
            }
            _ => {
                let _ = write!(
                    out,
                    "<p>Hello <strong>{name}</strong> (not <strong>{name}</strong>? <a href=\"{logout}\">Log out</a>)</p>\
                     <p>From your account dashboard you can view your <a href=\"{base}/my-account/orders/\">recent orders</a>, manage your <a href=\"{base}/my-account/edit-address/\">shipping and billing addresses</a>, and <a href=\"{base}/my-account/edit-account/\">edit your password and account details</a>.</p>",
                    name = esc(login_name),
                    base = esc(site_base),
                    logout = esc(&logout_url),
                );
            }
        }
    }

    out.push_str("</div>");
    wc_account_page_wrap(&title, &out)
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn render_my_account_logged_out<C: PluginHost>(
    cx: &mut C,
    site_base: &str,
    notices_html: &str,
) -> String {
    let login_nonce = cx.host_create_nonce("woocommerce-login");
    let reg_nonce = cx.host_create_nonce("woocommerce-register");
    format!(
        "<div class=\"woocommerce-notices-wrapper\">{notices_html}</div>\
         <div class=\"u-columns col2-set\" id=\"customer_login\">\
           <div class=\"u-column1 col-1\">\
             <h2>Login</h2>\
             <form class=\"woocommerce-form woocommerce-form-login login\" method=\"post\" action=\"{base}/wp-login.php\" novalidate>\
               <p class=\"woocommerce-form-row woocommerce-form-row--wide form-row form-row-wide\">\
                 <label for=\"username\">Username or email address&nbsp;<span class=\"required\" aria-hidden=\"true\">*</span><span class=\"screen-reader-text\">Required</span></label>\
                 <input type=\"text\" class=\"woocommerce-Input woocommerce-Input--text input-text\" name=\"log\" id=\"username\" autocomplete=\"username\" value=\"\" required aria-required=\"true\" />\
               </p>\
               <p class=\"woocommerce-form-row woocommerce-form-row--wide form-row form-row-wide\">\
                 <label for=\"password\">Password&nbsp;<span class=\"required\" aria-hidden=\"true\">*</span><span class=\"screen-reader-text\">Required</span></label>\
                 <input class=\"woocommerce-Input woocommerce-Input--text input-text\" type=\"password\" name=\"pwd\" id=\"password\" autocomplete=\"current-password\" required aria-required=\"true\" />\
               </p>\
               <p class=\"form-row\">\
                 <label class=\"woocommerce-form__label woocommerce-form__label-for-checkbox woocommerce-form-login__rememberme\">\
                   <input class=\"woocommerce-form__input woocommerce-form__input-checkbox\" name=\"rememberme\" type=\"checkbox\" id=\"rememberme\" value=\"forever\" /> <span>Remember me</span>\
                 </label>\
                 <input type=\"hidden\" name=\"redirect_to\" value=\"{base}/my-account/\" />\
                 <input type=\"hidden\" id=\"woocommerce-login-nonce\" name=\"woocommerce-login-nonce\" value=\"{lnonce}\" />\
                 <button type=\"submit\" class=\"woocommerce-button button woocommerce-form-login__submit wp-element-button\" name=\"login\" value=\"Log in\">Log in</button>\
               </p>\
               <p class=\"woocommerce-LostPassword lost_password\">\
                 <a href=\"{base}/my-account/lost-password/\">Lost your password?</a>\
               </p>\
             </form>\
           </div>\
           <div class=\"u-column2 col-2\">\
             <h2>Register</h2>\
             <form method=\"post\" action=\"{base}/my-account/\" class=\"woocommerce-form woocommerce-form-register register\">\
               <p class=\"woocommerce-form-row woocommerce-form-row--wide form-row form-row-wide\">\
                 <label for=\"reg_username\">Username&nbsp;<span class=\"required\" aria-hidden=\"true\">*</span><span class=\"screen-reader-text\">Required</span></label>\
                 <input type=\"text\" class=\"woocommerce-Input woocommerce-Input--text input-text\" name=\"username\" id=\"reg_username\" autocomplete=\"username\" value=\"\" required aria-required=\"true\" />\
               </p>\
               <p class=\"woocommerce-form-row woocommerce-form-row--wide form-row form-row-wide\">\
                 <label for=\"reg_email\">Email address&nbsp;<span class=\"required\" aria-hidden=\"true\">*</span><span class=\"screen-reader-text\">Required</span></label>\
                 <input type=\"email\" class=\"woocommerce-Input woocommerce-Input--text input-text\" name=\"email\" id=\"reg_email\" autocomplete=\"email\" value=\"\" required aria-required=\"true\" />\
               </p>\
               <p class=\"woocommerce-form-row woocommerce-form-row--wide form-row form-row-wide\">\
                 <label for=\"reg_password\">Password&nbsp;<span class=\"required\" aria-hidden=\"true\">*</span><span class=\"screen-reader-text\">Required</span></label>\
                 <input type=\"password\" class=\"woocommerce-Input woocommerce-Input--text input-text\" name=\"password\" id=\"reg_password\" autocomplete=\"new-password\" required aria-required=\"true\" />\
               </p>\
               <p class=\"woocommerce-form-row form-row\">\
                 <input type=\"hidden\" name=\"wpc_action\" value=\"register\" />\
                 <input type=\"hidden\" id=\"woocommerce-register-nonce\" name=\"woocommerce-register-nonce\" value=\"{rnonce}\" />\
                 <button type=\"submit\" class=\"woocommerce-Button woocommerce-button button wp-element-button woocommerce-form-register__submit\" name=\"register\" value=\"Register\">Register</button>\
               </p>\
             </form>\
           </div>\
         </div>",
        base = esc(site_base),
        lnonce = esc(&login_nonce),
        rnonce = esc(&reg_nonce),
    )
}

fn render_my_account_orders<C: PluginHost>(
    cx: &mut C,
    uid: u64,
    _user_email: Option<&str>,
    settings: &CommerceSettings,
    site_base: &str,
) -> String {
    if uid == 0 {
        return wc_notice_banner(
            "info",
            &format!(
                "No order has been made yet. <a class=\"woocommerce-Button wc-forward button wp-element-button\" href=\"{}/shop/\">Browse products</a>",
                esc(site_base),
            ),
        );
    }
    let filter = OrderFilter {
        customer_id: Some(uid),
        customer_email: None,
        page: 1,
        per_page: 50,
        ..Default::default()
    };
    let orders = list_orders(cx, &filter)
        .map(|p| p.orders)
        .unwrap_or_default();

    if orders.is_empty() {
        return wc_notice_banner(
            "info",
            &format!(
                "No order has been made yet. <a class=\"woocommerce-Button wc-forward button wp-element-button\" href=\"{}/shop/\">Browse products</a>",
                esc(site_base),
            ),
        );
    }

    let cancel_nonce = cx.host_create_nonce("woocommerce-cancel_order");
    let mut out = String::from(
        "<table class=\"woocommerce-orders-table woocommerce-MyAccount-orders shop_table shop_table_responsive my_account_orders account-orders-table\">\
           <thead><tr>\
             <th scope=\"col\" class=\"woocommerce-orders-table__header woocommerce-orders-table__header-order-number\"><span class=\"nobr\">Order</span></th>\
             <th scope=\"col\" class=\"woocommerce-orders-table__header woocommerce-orders-table__header-order-date\"><span class=\"nobr\">Date</span></th>\
             <th scope=\"col\" class=\"woocommerce-orders-table__header woocommerce-orders-table__header-order-status\"><span class=\"nobr\">Status</span></th>\
             <th scope=\"col\" class=\"woocommerce-orders-table__header woocommerce-orders-table__header-order-total\"><span class=\"nobr\">Total</span></th>\
             <th scope=\"col\" class=\"woocommerce-orders-table__header woocommerce-orders-table__header-order-actions\"><span class=\"nobr\">Actions</span></th>\
           </tr></thead><tbody>",
    );
    for ord in &orders {
        let item_count: i32 = ord.items.iter().map(|i| i.quantity).sum();
        let item_word = if item_count == 1 { "item" } else { "items" };
        let view_url = format!("{site_base}/my-account/view-order/{}/", ord.id);
        let num = esc(&ord.order_number);
        let unpaid = matches!(ord.status.as_str(), "pending" | "failed");
        // `wc_get_account_orders_actions()`: pay (needs payment), view, cancel (pending/failed).
        let mut actions = String::new();
        if unpaid && ord.total_cents > 0 {
            let _ = write!(
                actions,
                "<a href=\"{base}/checkout/order-pay/{id}/?pay_for_order=true&amp;key={key}\" class=\"woocommerce-button wp-element-button button pay\" aria-label=\"Pay for order {num}\">Pay</a>",
                base = esc(site_base),
                id = ord.id,
                key = esc(&ord.order_key),
            );
        }
        let _ = write!(
            actions,
            "<a href=\"{}\" class=\"woocommerce-button wp-element-button button view\" aria-label=\"View order {num}\">View</a>",
            esc(&view_url)
        );
        if unpaid {
            let cancel_url = format!(
                "{site_base}/cart/?cancel_order=true&order={key}&order_id={id}&redirect={redir}&_wpnonce={nonce}",
                key = url_encode_component(&ord.order_key),
                id = ord.id,
                redir = url_encode_component(&format!("{site_base}/my-account/")),
                nonce = url_encode_component(&cancel_nonce),
            );
            let _ = write!(
                actions,
                "<a href=\"{}\" class=\"woocommerce-button wp-element-button button cancel\" aria-label=\"Cancel order {num}\">Cancel</a>",
                esc(&cancel_url)
            );
        }
        let (iso, human) = wc_date_display(&ord.created_at);
        let _ = write!(
            out,
            "<tr class=\"woocommerce-orders-table__row woocommerce-orders-table__row--status-{st} order\">\
               <th class=\"woocommerce-orders-table__cell woocommerce-orders-table__cell-order-number\" data-title=\"Order\" scope=\"row\">\
                 <a href=\"{view_url}\" aria-label=\"View order number {num}\">#{num}</a>\
               </th>\
               <td class=\"woocommerce-orders-table__cell woocommerce-orders-table__cell-order-date\" data-title=\"Date\">\
                 <time datetime=\"{iso}\">{human}</time>\
               </td>\
               <td class=\"woocommerce-orders-table__cell woocommerce-orders-table__cell-order-status\" data-title=\"Status\">{st_label}</td>\
               <td class=\"woocommerce-orders-table__cell woocommerce-orders-table__cell-order-total\" data-title=\"Total\">{total} for {item_count} {item_word}</td>\
               <td class=\"woocommerce-orders-table__cell woocommerce-orders-table__cell-order-actions\" data-title=\"Actions\">{actions}</td>\
             </tr>",
            st = esc(&ord.status),
            view_url = esc(&view_url),
            iso = esc(&iso),
            human = esc(&human),
            st_label = esc(&format_status_label(&ord.status)),
            total = format_wc_price_amount(ord.total_cents, settings),
        );
    }
    out.push_str("</tbody></table>");
    out
}

/// Returns the View Order content plus the endpoint title (`Order #37`).
fn render_my_account_view_order<C: PluginHost>(
    cx: &mut C,
    uid: u64,
    _user_email: Option<&str>,
    order_id: i64,
    settings: &CommerceSettings,
    site_base: &str,
    nonce: &str,
) -> (String, Option<String>) {
    let invalid = || {
        (
            wc_notice_banner(
                "error",
                &format!(
                    "Invalid order. <a href=\"{}/my-account/\" class=\"wc-forward\">My account</a>",
                    esc(site_base)
                ),
            ),
            None,
        )
    };
    let Some(ord) = get_order(cx, order_id).ok().flatten() else {
        return invalid();
    };
    let owns = uid > 0 && ord.customer_id == uid;
    if !owns && !crate::roles::can_manage_commerce(cx) {
        return invalid();
    }

    let (_, human_date) = wc_date_display(&ord.created_at);
    let mut out = format!(
        "<p>Order #<mark class=\"order-number\">{num}</mark> was placed on <mark class=\"order-date\">{date}</mark> and is currently <mark class=\"order-status\">{status}</mark>.</p>",
        num = esc(&ord.order_number),
        date = esc(&human_date),
        status = esc(&format_status_label(&ord.status)),
    );
    let notes: Vec<_> = list_order_notes(cx, ord.id)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| n.is_customer_note)
        .collect();
    if !notes.is_empty() {
        out.push_str(
            "<h2>Order updates</h2><ol class=\"woocommerce-OrderUpdates commentlist notes\">",
        );
        for note in &notes {
            let _ = write!(
                out,
                "<li class=\"woocommerce-OrderUpdate comment note\"><div class=\"woocommerce-OrderUpdate-inner comment_container\"><div class=\"woocommerce-OrderUpdate-text comment-text\">\
                   <p class=\"woocommerce-OrderUpdate-meta meta\">{date}</p>\
                   <div class=\"woocommerce-OrderUpdate-description description\"><p>{body}</p></div>\
                   <div class=\"clear\"></div>\
                 </div><div class=\"clear\"></div></div></li>",
                date = esc(&wc_note_date_display(&note.created_at)),
                body = esc(&note.note),
            );
        }
        out.push_str("</ol>");
    }
    let view_order_extra = match wprs_sdk::hooks::apply_filters_dynamic(
        cx,
        "woocommerce_view_order_html",
        wprs_php::Value::String(Vec::new()),
        &[wprs_php::Value::Int(ord.id)],
    ) {
        wprs_php::Value::String(b) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    };
    if !view_order_extra.is_empty() {
        out.push_str(&view_order_extra);
    }
    out.push_str(&render_order_details_section(cx, &ord, settings, site_base));
    if ord.status == "completed" {
        let _ = write!(
            out,
            "<form method=\"post\" action=\"{base}/my-account/view-order/{id}/\">\
               <p class=\"order-again\">\
                 <input type=\"hidden\" name=\"wpc_action\" value=\"order_again\" />\
                 <input type=\"hidden\" name=\"order_id\" value=\"{id}\" />\
                 <input type=\"hidden\" name=\"wpc_account_nonce\" value=\"{nonce}\" />\
                 <button type=\"submit\" class=\"button wp-element-button\">Order again</button>\
               </p>\
             </form>",
            base = esc(site_base),
            id = ord.id,
            nonce = esc(nonce),
        );
    }
    out.push_str(&render_customer_details_section(&ord, settings));
    (out, Some(format!("Order #{}", ord.order_number)))
}

fn render_my_account_downloads<C: PluginHost>(
    cx: &mut C,
    uid: u64,
    user_email: Option<&str>,
    site_base: &str,
) -> String {
    let downloads = list_downloads_for_customer(cx, uid, user_email).unwrap_or_default();
    if downloads.is_empty() {
        return wc_notice_banner(
            "info",
            &format!(
                "No downloads available yet. <a class=\"button wc-forward wp-element-button\" href=\"{}/shop/\">Browse products</a>",
                esc(site_base),
            ),
        );
    }
    render_downloads_table(cx, &downloads, site_base, false)
}

/// One `woocommerce_form_field()` row (`<p class="form-row ..." id="{id}_field">`).
fn wc_form_field_row(
    id: &str,
    row_classes: &str,
    priority: u32,
    label: &str,
    required: bool,
    label_class: &str,
    control_html: &str,
) -> String {
    let label_html = if label.is_empty() {
        String::new()
    } else if required {
        format!(
            "<label for=\"{id}\" class=\"required_field\">{label}&nbsp;<span class=\"required\" aria-hidden=\"true\">*</span></label>",
            label = esc(label)
        )
    } else {
        format!(
            "<label for=\"{id}\" class=\"{label_class}\">{label}&nbsp;<span class=\"optional\">(optional)</span></label>",
            label = esc(label)
        )
    };
    format!(
        "<p class=\"form-row {row_classes}\" id=\"{id}_field\" data-priority=\"{priority}\">{label_html}<span class=\"woocommerce-input-wrapper\">{control_html}</span></p>"
    )
}

fn wc_text_input(
    input_type: &str,
    id: &str,
    value: &str,
    placeholder: &str,
    required: bool,
    autocomplete: &str,
) -> String {
    format!(
        "<input type=\"{input_type}\" class=\"input-text \" name=\"{id}\" id=\"{id}\" placeholder=\"{ph}\" value=\"{val}\"{req} autocomplete=\"{autocomplete}\" />",
        ph = esc(placeholder),
        val = esc(value),
        req = if required {
            " aria-required=\"true\""
        } else {
            ""
        },
    )
}

fn render_my_account_addresses<C: PluginHost>(
    cx: &mut C,
    req: Option<&PluginFrontendRequest>,
    profile: &CustomerProfile,
    edit_kind: Option<&str>,
    settings: &CommerceSettings,
    site_base: &str,
) -> String {
    if let Some(kind @ ("billing" | "shipping")) = edit_kind {
        let saved = if kind == "shipping" {
            &profile.shipping
        } else {
            &profile.billing
        };
        // Re-populate from the submitted form after a failed save (`WC_Form_Handler`).
        let posted = req.filter(|r| r.is_post());
        let val = |key: &str, saved_val: &str| -> String {
            match posted {
                Some(r) => r.post_str(&format!("{kind}_{key}")).unwrap_or_default(),
                None => saved_val.to_owned(),
            }
        };
        let email_default = if saved.email.is_empty() {
            profile.email.as_str()
        } else {
            saved.email.as_str()
        };
        let country = val("country", &saved.country).trim().to_ascii_uppercase();
        let locale_cc = if country.is_empty() {
            settings.store_country.trim().to_ascii_uppercase()
        } else {
            country.clone()
        };
        let (state_label, state_req, postcode_label) = address_locale_labels(&locale_cc);
        let states = crate::locale::states_for_country(&locale_cc);
        let state_val = val("state", &saved.state);
        let ac = |field: &str| format!("section-{kind} {kind} {field}");
        let id = |key: &str| format!("{kind}_{key}");

        let mut fields = String::new();
        fields.push_str(&wc_form_field_row(
            &id("first_name"),
            "form-row-first validate-required",
            10,
            "First name",
            true,
            "",
            &wc_text_input(
                "text",
                &id("first_name"),
                &val("first_name", &saved.first_name),
                "",
                true,
                &ac("given-name"),
            ),
        ));
        fields.push_str(&wc_form_field_row(
            &id("last_name"),
            "form-row-last validate-required",
            20,
            "Last name",
            true,
            "",
            &wc_text_input(
                "text",
                &id("last_name"),
                &val("last_name", &saved.last_name),
                "",
                true,
                &ac("family-name"),
            ),
        ));
        let country_select = format!(
            "<select name=\"{cid}\" id=\"{cid}\" class=\"country_to_state country_select\" aria-required=\"true\" autocomplete=\"{acv}\" data-placeholder=\"Select a country / region&hellip;\" data-label=\"Country / Region\">\
               <option value=\"\">Select a country / region&hellip;</option>{opts}\
             </select>\
             <noscript><button type=\"submit\" name=\"woocommerce_checkout_update_totals\" value=\"Update country / region\">Update country / region</button></noscript>",
            cid = id("country"),
            acv = ac("country"),
            opts = if country.is_empty() {
                render_country_options("")
            } else {
                render_country_options(&country)
            },
        );
        fields.push_str(&wc_form_field_row(
            &id("country"),
            "form-row-wide address-field update_totals_on_change validate-required",
            40,
            "Country / Region",
            true,
            "",
            &country_select,
        ));
        fields.push_str(&wc_form_field_row(
            &id("address_1"),
            "form-row-wide address-field validate-required",
            50,
            "Street address",
            true,
            "",
            &wc_text_input(
                "text",
                &id("address_1"),
                &val("address_1", &saved.address_1),
                "House number and street name",
                true,
                &ac("address-line1"),
            ),
        ));
        fields.push_str(&wc_form_field_row(
            &id("address_2"),
            "form-row-wide address-field",
            60,
            "Apartment, suite, unit, etc.",
            false,
            "screen-reader-text",
            &wc_text_input(
                "text",
                &id("address_2"),
                &val("address_2", &saved.address_2),
                "Apartment, suite, unit, etc. (optional)",
                false,
                &ac("address-line2"),
            ),
        ));
        fields.push_str(&wc_form_field_row(
            &id("city"),
            "form-row-wide address-field validate-required",
            70,
            "Town / City",
            true,
            "",
            &wc_text_input(
                "text",
                &id("city"),
                &val("city", &saved.city),
                "",
                true,
                &ac("address-level2"),
            ),
        ));
        let state_required = state_req || !states.is_empty();
        let state_control = if states.is_empty() {
            wc_text_input(
                "text",
                &id("state"),
                &state_val,
                "",
                state_required,
                &ac("address-level1"),
            )
        } else {
            let mut opts = String::from("<option value=\"\">Select an option&hellip;</option>");
            for s in states {
                let _ = write!(
                    opts,
                    "<option value=\"{code}\"{sel}>{name}</option>",
                    code = esc(s.code),
                    name = esc(s.name),
                    sel = if s.code.eq_ignore_ascii_case(state_val.trim()) {
                        " selected=\"selected\""
                    } else {
                        ""
                    },
                );
            }
            format!(
                "<select name=\"{sid}\" id=\"{sid}\" class=\"state_select\" aria-required=\"true\" autocomplete=\"{acv}\" data-placeholder=\"Select an option&hellip;\" data-input-classes=\"\" data-label=\"{label}\">{opts}</select>",
                sid = id("state"),
                acv = ac("address-level1"),
                label = esc(state_label),
            )
        };
        fields.push_str(&wc_form_field_row(
            &id("state"),
            if state_required {
                "form-row-wide address-field validate-required validate-state"
            } else {
                "form-row-wide address-field validate-state"
            },
            80,
            state_label,
            state_required,
            "",
            &state_control,
        ));
        fields.push_str(&wc_form_field_row(
            &id("postcode"),
            "form-row-wide address-field validate-required validate-postcode",
            90,
            postcode_label,
            true,
            "",
            &wc_text_input(
                "text",
                &id("postcode"),
                &val("postcode", &saved.postcode),
                "",
                true,
                &ac("postal-code"),
            ),
        ));
        fields.push_str(&wc_form_field_row(
            &id("phone"),
            "form-row-wide validate-phone",
            100,
            "Phone",
            false,
            "",
            &wc_text_input(
                "tel",
                &id("phone"),
                &val("phone", &saved.phone),
                "",
                false,
                &ac("tel"),
            ),
        ));
        if kind == "billing" {
            fields.push_str(&wc_form_field_row(
                &id("email"),
                "form-row-wide validate-required validate-email",
                110,
                "Email address",
                true,
                "",
                &wc_text_input(
                    "email",
                    &id("email"),
                    &val("email", email_default),
                    "",
                    true,
                    &ac("email"),
                ),
            ));
        }
        let heading = if kind == "shipping" {
            "Shipping address"
        } else {
            "Billing address"
        };
        let nonce = cx.host_create_nonce("woocommerce-edit_address");
        return format!(
            "<form method=\"post\" novalidate>\
               <h2>{heading}</h2>\
               <div class=\"woocommerce-address-fields\">\
                 <div class=\"woocommerce-address-fields__field-wrapper\">{fields}</div>\
                 <p>\
                   <button type=\"submit\" class=\"button wp-element-button\" name=\"save_address\" value=\"Save address\">Save address</button>\
                   <input type=\"hidden\" id=\"woocommerce-edit-address-nonce\" name=\"woocommerce-edit-address-nonce\" value=\"{nonce}\" /><input type=\"hidden\" name=\"_wp_http_referer\" value=\"/my-account/edit-address/{kind}/\" /> \
                   <input type=\"hidden\" name=\"action\" value=\"edit_address\" />\
                 </p>\
               </div>\
             </form>",
            nonce = esc(&nonce),
        );
    }

    let base_country = settings.store_country.as_str();
    let render_col = |label: &str, slug: &str, addr: &Address, col: &str| -> String {
        let has_addr = !crate::locale::format_address(addr).trim().is_empty();
        let body = if has_addr {
            format_address_html(addr, base_country)
        } else {
            "You have not set up this type of address yet.".into()
        };
        format!(
            "<div class=\"u-column{col} col-{col} woocommerce-Address\">\
               <header class=\"woocommerce-Address-title title\">\
                 <h2>{label}</h2>\
                 <a href=\"{base}/my-account/edit-address/{slug}/\" class=\"edit\">{verb} {label}</a>\
               </header>\
               <address>{body}</address>\
             </div>",
            base = esc(site_base),
            verb = if has_addr { "Edit" } else { "Add" },
        )
    };
    format!(
        "<p>The following addresses will be used on the checkout page by default.</p>\
         <div class=\"u-columns woocommerce-Addresses col2-set addresses\">{b}{s}</div>",
        b = render_col("Billing address", "billing", &profile.billing, "1"),
        s = render_col("Shipping address", "shipping", &profile.shipping, "2"),
    )
}

fn render_my_account_payment_methods(
    profile: &CustomerProfile,
    site_base: &str,
    nonce: &str,
) -> String {
    if profile.stripe_payment_method_id.trim().is_empty() {
        return wc_notice_banner("info", "No saved methods found.");
    }
    format!(
        "<table class=\"woocommerce-MyAccount-paymentMethods shop_table shop_table_responsive account-payment-methods-table\">\
           <thead><tr>\
             <th class=\"woocommerce-PaymentMethod woocommerce-PaymentMethod--method payment-method-method\"><span class=\"nobr\">Method</span></th>\
             <th class=\"woocommerce-PaymentMethod woocommerce-PaymentMethod--actions payment-method-actions\"><span class=\"nobr\">&nbsp;</span></th>\
           </tr></thead>\
           <tbody>\
             <tr class=\"payment-method default-payment-method\">\
               <td class=\"woocommerce-PaymentMethod woocommerce-PaymentMethod--method payment-method-method\" data-title=\"Method\">Saved Card (<code>{pm}</code>)</td>\
               <td class=\"woocommerce-PaymentMethod woocommerce-PaymentMethod--actions payment-method-actions\" data-title=\"&nbsp;\">\
                 <form method=\"post\" action=\"{base}/my-account/payment-methods/\" style=\"display:inline\">\
                   <input type=\"hidden\" name=\"action\" value=\"delete_payment_method\" />\
                   <input type=\"hidden\" name=\"wpc_account_nonce\" value=\"{nonce}\" />\
                   <button type=\"submit\" class=\"button delete wp-element-button\">Delete</button>\
                 </form>\
               </td>\
             </tr>\
           </tbody>\
         </table>",
        pm = esc(profile.stripe_payment_method_id.trim()),
        base = esc(site_base),
        nonce = esc(nonce),
    )
}

fn render_my_account_edit_details<C: PluginHost>(
    cx: &mut C,
    req: Option<&PluginFrontendRequest>,
    profile: &CustomerProfile,
    display_name: &str,
    email: &str,
    settings: &CommerceSettings,
) -> String {
    let display_hint = if settings.enable_reviews {
        "This will be how your name will be displayed in the account section and in reviews"
    } else {
        "This will be how your name will be displayed in the account section"
    };
    let posted = req.filter(|r| r.is_post());
    let val = |key: &str, saved: &str| -> String {
        match posted {
            Some(r) => r.post_str(key).unwrap_or_default(),
            None => saved.to_owned(),
        }
    };
    let nonce = cx.host_create_nonce("save_account_details");
    format!(
        "<form class=\"woocommerce-EditAccountForm edit-account\" action=\"\" method=\"post\">\
           <p class=\"woocommerce-form-row woocommerce-form-row--first form-row form-row-first\">\
             <label for=\"account_first_name\">First name&nbsp;<span class=\"required\" aria-hidden=\"true\">*</span></label>\
             <input type=\"text\" class=\"woocommerce-Input woocommerce-Input--text input-text\" name=\"account_first_name\" id=\"account_first_name\" autocomplete=\"given-name\" value=\"{first}\" aria-required=\"true\" />\
           </p>\
           <p class=\"woocommerce-form-row woocommerce-form-row--last form-row form-row-last\">\
             <label for=\"account_last_name\">Last name&nbsp;<span class=\"required\" aria-hidden=\"true\">*</span></label>\
             <input type=\"text\" class=\"woocommerce-Input woocommerce-Input--text input-text\" name=\"account_last_name\" id=\"account_last_name\" autocomplete=\"family-name\" value=\"{last}\" aria-required=\"true\" />\
           </p>\
           <div class=\"clear\"></div>\
           <p class=\"woocommerce-form-row woocommerce-form-row--wide form-row form-row-wide\">\
             <label for=\"account_display_name\">Display name&nbsp;<span class=\"required\" aria-hidden=\"true\">*</span></label>\
             <input type=\"text\" class=\"woocommerce-Input woocommerce-Input--text input-text\" name=\"account_display_name\" id=\"account_display_name\" aria-describedby=\"account_display_name_description\" value=\"{disp}\" aria-required=\"true\" />\
             <span id=\"account_display_name_description\"><em>{display_hint}</em></span>\
           </p>\
           <div class=\"clear\"></div>\
           <p class=\"woocommerce-form-row woocommerce-form-row--wide form-row form-row-wide\">\
             <label for=\"account_email\">Email address&nbsp;<span class=\"required\" aria-hidden=\"true\">*</span></label>\
             <input type=\"email\" class=\"woocommerce-Input woocommerce-Input--email input-text\" name=\"account_email\" id=\"account_email\" autocomplete=\"email\" value=\"{email}\" aria-required=\"true\" />\
           </p>\
           <fieldset>\
             <legend>Password change</legend>\
             <p class=\"woocommerce-form-row woocommerce-form-row--wide form-row form-row-wide\">\
               <label for=\"password_current\">Current password (leave blank to leave unchanged)</label>\
               <input type=\"password\" class=\"woocommerce-Input woocommerce-Input--password input-text\" name=\"password_current\" id=\"password_current\" autocomplete=\"current-password\" />\
             </p>\
             <p class=\"woocommerce-form-row woocommerce-form-row--wide form-row form-row-wide\">\
               <label for=\"password_1\">New password (leave blank to leave unchanged)</label>\
               <input type=\"password\" class=\"woocommerce-Input woocommerce-Input--password input-text\" name=\"password_1\" id=\"password_1\" autocomplete=\"new-password\" />\
             </p>\
             <p class=\"woocommerce-form-row woocommerce-form-row--wide form-row form-row-wide\">\
               <label for=\"password_2\">Confirm new password</label>\
               <input type=\"password\" class=\"woocommerce-Input woocommerce-Input--password input-text\" name=\"password_2\" id=\"password_2\" autocomplete=\"new-password\" />\
             </p>\
           </fieldset>\
           <div class=\"clear\"></div>\
           <p>\
             <input type=\"hidden\" id=\"save-account-details-nonce\" name=\"save-account-details-nonce\" value=\"{nonce}\" /><input type=\"hidden\" name=\"_wp_http_referer\" value=\"/my-account/edit-account/\" /> \
             <button type=\"submit\" class=\"woocommerce-Button button wp-element-button\" name=\"save_account_details\" value=\"Save changes\">Save changes</button>\
             <input type=\"hidden\" name=\"action\" value=\"save_account_details\" />\
           </p>\
         </form>",
        first = esc(&val("account_first_name", &profile.first_name)),
        last = esc(&val("account_last_name", &profile.last_name)),
        disp = esc(&val("account_display_name", display_name)),
        email = esc(&val("account_email", email)),
        nonce = esc(&nonce),
    )
}

/// `wc_address_i18n_params` exactly as WooCommerce 11.3.1 localizes it (`WC_Countries::get_country_locale()`).
const WC_ADDRESS_I18N_PARAMS_JSON: &str = r##"{"locale":"{\"AE\":{\"postcode\":{\"required\":false,\"hidden\":true},\"state\":{\"required\":false}},\"AF\":{\"state\":{\"required\":false,\"hidden\":true}},\"AL\":{\"state\":{\"label\":\"County\"}},\"AO\":{\"postcode\":{\"required\":false,\"hidden\":true},\"state\":{\"label\":\"Province\"}},\"AT\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"AU\":{\"city\":{\"label\":\"Suburb\"},\"postcode\":{\"label\":\"Postcode\"},\"state\":{\"label\":\"State\"}},\"AX\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"BA\":{\"postcode\":{\"priority\":65},\"state\":{\"label\":\"Canton\",\"required\":false,\"hidden\":true}},\"BD\":{\"postcode\":{\"required\":false},\"state\":{\"label\":\"District\"}},\"BE\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"BG\":{\"state\":{\"required\":false}},\"BH\":{\"postcode\":{\"required\":false},\"state\":{\"required\":false,\"hidden\":true}},\"BI\":{\"state\":{\"required\":false,\"hidden\":true}},\"BO\":{\"postcode\":{\"required\":false,\"hidden\":true},\"state\":{\"label\":\"Department\"}},\"BS\":{\"postcode\":{\"required\":false,\"hidden\":true}},\"BW\":{\"postcode\":{\"required\":false,\"hidden\":true},\"state\":{\"required\":false,\"hidden\":true,\"label\":\"District\"}},\"BZ\":{\"postcode\":{\"required\":false,\"hidden\":true},\"state\":{\"required\":false}},\"CA\":{\"postcode\":{\"label\":\"Postal code\"},\"state\":{\"label\":\"Province\"}},\"CH\":{\"postcode\":{\"priority\":65},\"state\":{\"label\":\"Canton\",\"required\":false}},\"CL\":{\"city\":{\"required\":true},\"postcode\":{\"required\":false,\"hidden\":false},\"state\":{\"label\":\"Region\"}},\"CN\":{\"state\":{\"label\":\"Province\"}},\"CO\":{\"postcode\":{\"required\":false},\"state\":{\"label\":\"Department\"}},\"CR\":{\"state\":{\"label\":\"Province\"}},\"CW\":{\"postcode\":{\"required\":false,\"hidden\":true},\"state\":{\"required\":false}},\"CY\":{\"state\":{\"required\":false,\"hidden\":true}},\"CZ\":{\"state\":{\"required\":false,\"hidden\":true}},\"DE\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false}},\"DK\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"DO\":{\"state\":{\"label\":\"Province\"}},\"EC\":{\"state\":{\"label\":\"Province\"}},\"EE\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"ET\":{\"state\":{\"required\":false,\"hidden\":true}},\"FI\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"FR\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"GG\":{\"state\":{\"required\":false,\"label\":\"Parish\"}},\"GH\":{\"postcode\":{\"required\":false},\"state\":{\"label\":\"Region\"}},\"GP\":{\"state\":{\"required\":false,\"hidden\":true}},\"GF\":{\"state\":{\"required\":false,\"hidden\":true}},\"GR\":{\"state\":{\"required\":false}},\"GT\":{\"postcode\":{\"required\":false},\"state\":{\"label\":\"Department\"}},\"HK\":{\"postcode\":{\"required\":false},\"city\":{\"label\":\"Town / District\"},\"state\":{\"label\":\"Region\"}},\"HN\":{\"state\":{\"label\":\"Department\"}},\"HU\":{\"last_name\":{\"class\":[\"form-row-first\"],\"priority\":10},\"first_name\":{\"class\":[\"form-row-last\"],\"priority\":20},\"postcode\":{\"class\":[\"form-row-first\",\"address-field\"],\"priority\":65},\"city\":{\"class\":[\"form-row-last\",\"address-field\"]},\"address_1\":{\"priority\":71},\"address_2\":{\"priority\":72},\"state\":{\"label\":\"County\",\"required\":false}},\"ID\":{\"state\":{\"label\":\"Province\"}},\"IE\":{\"postcode\":{\"required\":true,\"label\":\"Eircode\"},\"state\":{\"label\":\"County\"}},\"IS\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"IL\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"IM\":{\"state\":{\"required\":false,\"hidden\":true}},\"IN\":{\"postcode\":{\"label\":\"PIN Code\"},\"state\":{\"label\":\"State\"}},\"IR\":{\"state\":{\"priority\":50},\"city\":{\"priority\":60},\"address_1\":{\"priority\":70},\"address_2\":{\"priority\":80}},\"IT\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":true,\"label\":\"Province\"}},\"JM\":{\"city\":{\"label\":\"Town / City / Post Office\"},\"postcode\":{\"required\":false,\"label\":\"Postal Code\"},\"state\":{\"required\":true,\"label\":\"Parish\"}},\"JP\":{\"last_name\":{\"class\":[\"form-row-first\"],\"priority\":10},\"first_name\":{\"class\":[\"form-row-last\"],\"priority\":20},\"postcode\":{\"class\":[\"form-row-first\",\"address-field\"],\"priority\":65},\"state\":{\"label\":\"Prefecture\",\"class\":[\"form-row-last\",\"address-field\"],\"priority\":66},\"city\":{\"priority\":67},\"address_1\":{\"priority\":68},\"address_2\":{\"priority\":69}},\"KN\":{\"postcode\":{\"required\":false,\"label\":\"Postal code\"},\"state\":{\"required\":true,\"label\":\"Parish\"}},\"KR\":{\"state\":{\"required\":false,\"hidden\":true}},\"KW\":{\"state\":{\"required\":false,\"hidden\":true}},\"LV\":{\"state\":{\"label\":\"Municipality\",\"required\":false}},\"LB\":{\"state\":{\"required\":false,\"hidden\":true}},\"MF\":{\"state\":{\"required\":false,\"hidden\":true}},\"MQ\":{\"state\":{\"required\":false,\"hidden\":true}},\"MT\":{\"state\":{\"required\":false,\"hidden\":true}},\"MZ\":{\"postcode\":{\"required\":false,\"hidden\":true},\"state\":{\"label\":\"Province\"}},\"NI\":{\"state\":{\"label\":\"Department\"}},\"NL\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"NG\":{\"postcode\":{\"label\":\"Postcode\",\"required\":false,\"hidden\":true},\"state\":{\"label\":\"State\"}},\"NZ\":{\"postcode\":{\"label\":\"Postcode\"},\"state\":{\"required\":false,\"label\":\"Region\"}},\"NO\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"NP\":{\"state\":{\"label\":\"State / Zone\"},\"postcode\":{\"required\":false}},\"PA\":{\"state\":{\"label\":\"Province\"}},\"PL\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"PR\":{\"city\":{\"label\":\"Municipality\"},\"state\":{\"required\":false,\"hidden\":true}},\"PT\":{\"state\":{\"required\":false,\"hidden\":true}},\"PY\":{\"state\":{\"label\":\"Department\"}},\"QA\":{\"postcode\":{\"required\":false,\"hidden\":true},\"state\":{\"required\":false}},\"RE\":{\"state\":{\"required\":false,\"hidden\":true}},\"RO\":{\"state\":{\"label\":\"County\",\"required\":true}},\"RS\":{\"city\":{\"required\":true},\"postcode\":{\"required\":true},\"state\":{\"label\":\"District\",\"required\":false}},\"RW\":{\"state\":{\"required\":false,\"hidden\":true}},\"SG\":{\"state\":{\"required\":false,\"hidden\":true},\"city\":{\"required\":false}},\"SK\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"SI\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"SR\":{\"postcode\":{\"required\":false,\"hidden\":true}},\"SV\":{\"state\":{\"label\":\"Department\"}},\"ES\":{\"postcode\":{\"priority\":65},\"state\":{\"label\":\"Province\"}},\"LI\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"LK\":{\"state\":{\"required\":false,\"hidden\":true}},\"LU\":{\"state\":{\"required\":false,\"hidden\":true}},\"MD\":{\"state\":{\"label\":\"Municipality / District\"}},\"SE\":{\"postcode\":{\"priority\":65},\"state\":{\"required\":false,\"hidden\":true}},\"TR\":{\"postcode\":{\"priority\":65},\"state\":{\"label\":\"Province\"}},\"UG\":{\"postcode\":{\"required\":false,\"hidden\":true},\"city\":{\"label\":\"Town / Village\",\"required\":true},\"state\":{\"label\":\"District\",\"required\":true}},\"US\":{\"postcode\":{\"label\":\"ZIP Code\"},\"state\":{\"label\":\"State\"}},\"UY\":{\"state\":{\"label\":\"Department\"}},\"GB\":{\"postcode\":{\"label\":\"Postcode\"},\"state\":{\"label\":\"County\",\"required\":false}},\"ST\":{\"postcode\":{\"required\":false,\"hidden\":true},\"state\":{\"label\":\"District\"}},\"VN\":{\"state\":{\"required\":false,\"hidden\":true},\"postcode\":{\"priority\":65,\"required\":false,\"hidden\":false},\"address_2\":{\"required\":false,\"hidden\":false}},\"WS\":{\"postcode\":{\"required\":false,\"hidden\":true}},\"YT\":{\"state\":{\"required\":false,\"hidden\":true}},\"ZA\":{\"state\":{\"label\":\"Province\"}},\"ZW\":{\"postcode\":{\"required\":false,\"hidden\":true}},\"default\":{\"first_name\":{\"label\":\"First name\",\"required\":true,\"class\":[\"form-row-first\"],\"autocomplete\":\"given-name\",\"priority\":10},\"last_name\":{\"label\":\"Last name\",\"required\":true,\"class\":[\"form-row-last\"],\"autocomplete\":\"family-name\",\"priority\":20},\"country\":{\"type\":\"country\",\"label\":\"Country / Region\",\"required\":true,\"class\":[\"form-row-wide\",\"address-field\",\"update_totals_on_change\"],\"autocomplete\":\"country\",\"priority\":40,\"hidden\":false},\"address_1\":{\"label\":\"Street address\",\"placeholder\":\"House number and street name\",\"required\":true,\"class\":[\"form-row-wide\",\"address-field\"],\"autocomplete\":\"address-line1\",\"priority\":50},\"address_2\":{\"label\":\"Apartment, suite, unit, etc.\",\"label_class\":[\"screen-reader-text\"],\"placeholder\":\"Apartment, suite, unit, etc. (optional)\",\"class\":[\"form-row-wide\",\"address-field\"],\"autocomplete\":\"address-line2\",\"priority\":60,\"required\":false},\"city\":{\"label\":\"Town / City\",\"required\":true,\"class\":[\"form-row-wide\",\"address-field\"],\"autocomplete\":\"address-level2\",\"priority\":70},\"state\":{\"type\":\"state\",\"label\":\"State / County\",\"required\":true,\"class\":[\"form-row-wide\",\"address-field\"],\"validate\":[\"state\"],\"autocomplete\":\"address-level1\",\"priority\":80},\"postcode\":{\"label\":\"Postcode / ZIP\",\"required\":true,\"class\":[\"form-row-wide\",\"address-field\"],\"validate\":[\"postcode\"],\"autocomplete\":\"postal-code\",\"priority\":90},\"phone\":{\"label\":\"Phone\",\"required\":false,\"type\":\"tel\",\"class\":[\"form-row-wide\"],\"validate\":[\"phone\"],\"autocomplete\":\"tel\",\"priority\":100}}}","locale_fields":"{\"address_1\":\"#billing_address_1_field, #shipping_address_1_field\",\"address_2\":\"#billing_address_2_field, #shipping_address_2_field\",\"state\":\"#billing_state_field, #shipping_state_field, #calc_shipping_state_field\",\"postcode\":\"#billing_postcode_field, #shipping_postcode_field, #calc_shipping_postcode_field\",\"city\":\"#billing_city_field, #shipping_city_field, #calc_shipping_city_field\",\"country\":\"#billing_country_field, #shipping_country_field, #calc_shipping_country_field\",\"phone\":\"#billing_phone_field, #shipping_phone_field\"}","i18n_required_text":"required","i18n_optional_text":"optional"}"##;

const PHOTOSWIPE_HTML: &str = r#"<div id="photoswipe-fullscreen-dialog" class="pswp" tabindex="-1" role="dialog" aria-modal="true" aria-hidden="true" aria-label="Full screen image">
	<div class="pswp__bg"></div>
	<div class="pswp__scroll-wrap">
		<div class="pswp__container">
			<div class="pswp__item"></div>
			<div class="pswp__item"></div>
			<div class="pswp__item"></div>
		</div>
		<div class="pswp__ui pswp__ui--hidden">
			<div class="pswp__top-bar">
				<div class="pswp__counter"></div>
				<button class="pswp__button pswp__button--zoom" aria-label="Zoom in/out"></button>
				<button class="pswp__button pswp__button--fs" aria-label="Toggle fullscreen"></button>
				<button class="pswp__button pswp__button--share" aria-label="Share"></button>
				<button class="pswp__button pswp__button--close" aria-label="Close (Esc)"></button>
				<div class="pswp__preloader">
					<div class="pswp__preloader__icn">
						<div class="pswp__preloader__cut">
							<div class="pswp__preloader__donut"></div>
						</div>
					</div>
				</div>
			</div>
			<div class="pswp__share-modal pswp__share-modal--hidden pswp__single-tap">
				<div class="pswp__share-tooltip"></div>
			</div>
			<button class="pswp__button pswp__button--arrow--left" aria-label="Previous (arrow left)"></button>
			<button class="pswp__button pswp__button--arrow--right" aria-label="Next (arrow right)"></button>
			<div class="pswp__caption">
				<div class="pswp__caption__center"></div>
			</div>
		</div>
	</div>
</div>"#;
