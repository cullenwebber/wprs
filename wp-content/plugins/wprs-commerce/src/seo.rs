//! Schema.org structured data (Product + BreadcrumbList JSON-LD) and accessible
//! breadcrumb navigation HTML for WPRS Commerce storefront pages.

use crate::catalog::{Product, ProductCategory, ProductReview};
use crate::money::cents_to_decimal_str;
use crate::settings::CommerceSettings;
use crate::storefront::esc;
use serde_json::{Map, Value as JsonValue, json};
use std::fmt::Write as _;

/// Render a `<script type="application/ld+json">` block containing a Schema.org
/// `@graph` with both `Product` (including `Offer`, optional `AggregateRating`,
/// and up to 5 individual `Review` items) and `BreadcrumbList` nodes.
///
/// Escapes `</` as `<\/` (and `<!--` as `\u003c!--`) inside the serialized JSON
/// to prevent premature `</script>` termination and XSS.
pub fn render_product_json_ld(
    product: &Product,
    categories: &[ProductCategory],
    reviews: &[ProductReview],
    settings: &CommerceSettings,
    site_url: &str,
) -> String {
    let base = site_url.trim_end_matches('/');
    let product_url = format!("{base}/product/{}/", product.slug);

    let primary_category = resolve_primary_category(product, categories);

    let mut product_obj = Map::new();
    product_obj.insert("@type".into(), json!("Product"));
    product_obj.insert("@id".into(), json!(format!("{product_url}#product")));
    product_obj.insert("name".into(), json!(&product.name));

    let description = if !product.short_description.trim().is_empty() {
        product.short_description.trim()
    } else {
        product.description.trim()
    };
    if !description.is_empty() {
        product_obj.insert("description".into(), json!(description));
    }

    if !product.sku.trim().is_empty() {
        product_obj.insert("sku".into(), json!(product.sku.trim()));
    }

    product_obj.insert("url".into(), json!(&product_url));

    if !product.image_url.trim().is_empty() {
        product_obj.insert("image".into(), json!(product.image_url.trim()));
    }

    let price_str = cents_to_decimal_str(product.active_price_cents(), &settings.currency);
    let availability = schema_availability(product);
    product_obj.insert(
        "offers".into(),
        json!({
            "@type": "Offer",
            "price": &price_str,
            "priceCurrency": &settings.currency,
            "availability": availability,
            "url": &product_url,
        }),
    );

    let approved_reviews: Vec<&ProductReview> = reviews
        .iter()
        .filter(|r| r.status.is_empty() || r.status.eq_ignore_ascii_case("approved"))
        .collect();

    if !approved_reviews.is_empty() {
        let count = approved_reviews.len();
        let rating_sum: i64 = approved_reviews
            .iter()
            .map(|r| i64::from(r.rating.clamp(1, 5)))
            .sum();
        let avg = (rating_sum as f64) / (count as f64);
        product_obj.insert(
            "aggregateRating".into(),
            json!({
                "@type": "AggregateRating",
                "ratingValue": format!("{avg:.2}"),
                "reviewCount": count,
                "bestRating": "5",
                "worstRating": "1",
            }),
        );

        let review_nodes: Vec<JsonValue> = approved_reviews
            .iter()
            .take(5)
            .map(|r| {
                let author_name = if r.reviewer_name.trim().is_empty() {
                    "Anonymous"
                } else {
                    r.reviewer_name.trim()
                };
                let mut rev = Map::new();
                rev.insert("@type".into(), json!("Review"));
                rev.insert(
                    "author".into(),
                    json!({
                        "@type": "Person",
                        "name": author_name,
                    }),
                );
                rev.insert(
                    "reviewRating".into(),
                    json!({
                        "@type": "Rating",
                        "ratingValue": r.rating.clamp(1, 5),
                        "bestRating": "5",
                        "worstRating": "1",
                    }),
                );
                rev.insert("reviewBody".into(), json!(&r.review_text));
                if !r.created_at.trim().is_empty() {
                    rev.insert("datePublished".into(), json!(r.created_at.trim()));
                }
                JsonValue::Object(rev)
            })
            .collect();
        product_obj.insert("review".into(), JsonValue::Array(review_nodes));
    }

    let mut breadcrumb_items = Vec::with_capacity(4);
    let mut pos = 1usize;
    breadcrumb_items.push(json!({
        "@type": "ListItem",
        "position": pos,
        "name": "Home",
        "item": format!("{base}/"),
    }));
    pos += 1;
    breadcrumb_items.push(json!({
        "@type": "ListItem",
        "position": pos,
        "name": "Shop",
        "item": format!("{base}/shop/"),
    }));
    pos += 1;
    if let Some(cat) = primary_category
        && !cat.slug.trim().is_empty()
    {
        breadcrumb_items.push(json!({
            "@type": "ListItem",
            "position": pos,
            "name": &cat.name,
            "item": format!("{base}/product-category/{}/", cat.slug.trim()),
        }));
        pos += 1;
    }
    breadcrumb_items.push(json!({
        "@type": "ListItem",
        "position": pos,
        "name": &product.name,
        "item": &product_url,
    }));

    let breadcrumb_obj = json!({
        "@type": "BreadcrumbList",
        "itemListElement": breadcrumb_items,
    });

    let graph = json!({
        "@context": "https://schema.org",
        "@graph": [
            JsonValue::Object(product_obj),
            breadcrumb_obj,
        ],
    });

    let raw_json = serde_json::to_string(&graph).unwrap_or_else(|_| "{}".into());
    let safe_json = raw_json.replace("</", "<\\/").replace("<!--", "\\u003c!--");

    format!("<script type=\"application/ld+json\">{safe_json}</script>")
}

/// Render accessible breadcrumb navigation HTML for Shop, Category, and Product pages.
///
/// Each item is `(label, optional_href)`. Items with `Some(href)` render as links;
/// the final item is marked with `aria-current="page"`.
pub fn render_breadcrumbs_html(items: &[(&str, Option<&str>)]) -> String {
    if items.is_empty() {
        return String::new();
    }

    let mut out = String::from("<nav class=\"wpc-breadcrumbs\" aria-label=\"Breadcrumb\">");
    let last_idx = items.len().saturating_sub(1);
    for (idx, (label, href_opt)) in items.iter().enumerate() {
        if idx > 0 {
            out.push_str("<span class=\"wpc-breadcrumb-sep\" aria-hidden=\"true\"> / </span>");
        }
        let is_last = idx == last_idx;
        let current_attr = if is_last {
            " aria-current=\"page\""
        } else {
            ""
        };
        if let Some(href) = href_opt.map(str::trim).filter(|h| !h.is_empty()) {
            let _ = write!(
                out,
                "<a href=\"{}\"{current_attr}>{}</a>",
                esc(href),
                esc(label)
            );
        } else {
            let _ = write!(out, "<span{current_attr}>{}</span>", esc(label));
        }
    }
    out.push_str("</nav>");
    out
}

fn resolve_primary_category<'a>(
    product: &Product,
    categories: &'a [ProductCategory],
) -> Option<&'a ProductCategory> {
    if !product.category_ids.is_empty() {
        return product
            .category_ids
            .iter()
            .find_map(|cid| categories.iter().find(|c| c.id == *cid));
    }
    // When a synthetic/unsaved product (id == 0) is passed alongside a caller-filtered
    // category slice, use the first category provided.
    if product.id == 0 {
        return categories.first();
    }
    None
}

fn schema_availability(product: &Product) -> &'static str {
    match product.stock_status.trim().to_ascii_lowercase().as_str() {
        "outofstock" => "https://schema.org/OutOfStock",
        "onbackorder" => "https://schema.org/BackOrder",
        _ => {
            if product.manage_stock && product.stock_quantity <= 0 {
                if product.backorders.is_empty() || product.backorders.eq_ignore_ascii_case("no") {
                    "https://schema.org/OutOfStock"
                } else {
                    "https://schema.org/BackOrder"
                }
            } else {
                "https://schema.org/InStock"
            }
        }
    }
}
