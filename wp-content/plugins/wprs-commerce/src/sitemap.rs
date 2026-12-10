//! XML Product Sitemap (Sitemaps 0.9) and site-wide product search results fragment.

use crate::catalog::{ProductFilter, ProductType, list_categories, list_products};
use crate::schema::ensure_schema;
use crate::settings::load_settings_arc;
use crate::storefront::esc;
use std::fmt::Write as _;
use wprs_sdk::PluginHost;

/// Generate a valid Sitemaps 0.9 XML document covering `/shop/`, all product categories
/// (`/product-category/<slug>/`), and all published products (`/product/<slug>/`) with `<lastmod>`.
pub fn render_products_sitemap_xml<C: PluginHost>(cx: &mut C) -> Result<String, String> {
    ensure_schema(cx)?;
    let base = cx.host_site_url().trim_end_matches('/').to_owned();

    let mut all_products = Vec::new();
    let mut page = 1usize;
    loop {
        let res = list_products(
            cx,
            &ProductFilter {
                status: Some("publish".into()),
                page,
                per_page: 100,
                ..Default::default()
            },
        )?;
        if res.products.is_empty() {
            break;
        }
        all_products.extend(res.products);
        if (page * 100) as i64 >= res.total {
            break;
        }
        page += 1;
    }

    let categories = list_categories(cx)?;
    let latest_lastmod = all_products
        .iter()
        .filter_map(|p| format_sitemap_lastmod(&p.updated_at, &p.created_at))
        .max();

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );

    // Shop index URL
    let _ = writeln!(xml, "  <url>");
    let _ = writeln!(xml, "    <loc>{}/shop/</loc>", xml_esc(&base));
    if let Some(ref lm) = latest_lastmod {
        let _ = writeln!(xml, "    <lastmod>{}</lastmod>", xml_esc(lm));
    }
    let _ = writeln!(xml, "    <changefreq>daily</changefreq>");
    let _ = writeln!(xml, "    <priority>0.9</priority>");
    let _ = writeln!(xml, "  </url>");

    // Product category archive URLs
    for cat in &categories {
        if cat.slug.is_empty() {
            continue;
        }
        let _ = writeln!(xml, "  <url>");
        let _ = writeln!(
            xml,
            "    <loc>{}/product-category/{}/</loc>",
            xml_esc(&base),
            xml_esc(&cat.slug)
        );
        let _ = writeln!(xml, "    <changefreq>weekly</changefreq>");
        let _ = writeln!(xml, "    <priority>0.7</priority>");
        let _ = writeln!(xml, "  </url>");
    }

    // Published product URLs
    for p in &all_products {
        if p.slug.is_empty() {
            continue;
        }
        let _ = writeln!(xml, "  <url>");
        let _ = writeln!(
            xml,
            "    <loc>{}/product/{}/</loc>",
            xml_esc(&base),
            xml_esc(&p.slug)
        );
        if let Some(lm) = format_sitemap_lastmod(&p.updated_at, &p.created_at) {
            let _ = writeln!(xml, "    <lastmod>{}</lastmod>", xml_esc(&lm));
        }
        let _ = writeln!(xml, "    <changefreq>weekly</changefreq>");
        let _ = writeln!(xml, "    <priority>0.8</priority>");
        let _ = writeln!(xml, "  </url>");
    }

    xml.push_str("</urlset>\n");
    Ok(xml)
}

/// Render a clean HTML section of matching published products for injection into
/// WordPress site-wide search results or search shortcodes.
///
/// Returns an empty string if `query` is blank or no products match.
pub fn search_products_html_section<C: PluginHost>(
    cx: &mut C,
    query: &str,
    limit: usize,
) -> String {
    let trimmed = query.trim();
    if trimmed.is_empty() || ensure_schema(cx).is_err() {
        return String::new();
    }

    let per_page = if limit == 0 { 8 } else { limit.min(48) };
    let Ok(page_res) = list_products(
        cx,
        &ProductFilter {
            status: Some("publish".into()),
            search: Some(trimmed.to_owned()),
            page: 1,
            per_page,
            ..Default::default()
        },
    ) else {
        return String::new();
    };

    if page_res.products.is_empty() {
        return String::new();
    }

    let settings = load_settings_arc(cx);
    let mut out = format!(
        "<style>{SEARCH_CSS}</style>\
         <section class=\"wpc-search-products\" aria-label=\"Matching Products\">\
           <div class=\"wpc-sp-head\">\
             <h2 class=\"wpc-sp-heading\">Products matching &ldquo;{}&rdquo; <span class=\"wpc-sp-count\">({})</span></h2>\
             <a class=\"wpc-sp-all\" href=\"/shop/?s={}\">View all in Shop &rarr;</a>\
           </div>\
           <div class=\"wpc-sp-grid\">",
        esc(trimmed),
        page_res.total,
        url_encode_query(trimmed),
    );

    for p in &page_res.products {
        let thumb = if !p.image_url.is_empty() {
            format!(
                "<img src=\"{}\" alt=\"{}\">",
                esc(&p.image_url),
                esc(&p.name)
            )
        } else {
            let initials: String = p.name.chars().take(2).collect::<String>().to_uppercase();
            format!("<div class=\"wpc-sp-ph\">{}</div>", esc(&initials))
        };

        let _ = write!(
            out,
            "<article class=\"wpc-sp-card\">\
               <a class=\"wpc-sp-thumb\" href=\"/product/{}/\">{}{}</a>\
               <div class=\"wpc-sp-body\">\
                 <h3 class=\"wpc-sp-title\"><a href=\"/product/{}/\">{}</a></h3>",
            esc(&p.slug),
            if p.is_on_sale() {
                "<span class=\"wpc-sp-sale\">Sale</span>"
            } else {
                ""
            },
            thumb,
            esc(&p.slug),
            esc(&p.name),
        );

        let excerpt = p.short_description.trim();
        if !excerpt.is_empty() {
            let clipped: String = excerpt.chars().take(110).collect();
            let ellipsis = if excerpt.chars().count() > 110 {
                "…"
            } else {
                ""
            };
            let _ = write!(
                out,
                "<p class=\"wpc-sp-excerpt\">{}{}</p>",
                esc(&clipped),
                ellipsis
            );
        }

        out.push_str("<div class=\"wpc-sp-price\">");
        if let Some(sale) = p.sale_price_cents
            && sale < p.regular_price_cents
        {
            let _ = write!(
                out,
                "<del>{}</del> <strong>{}</strong>",
                esc(&settings.format_price(p.regular_price_cents)),
                esc(&settings.format_price(sale))
            );
        } else {
            let _ = write!(
                out,
                "<strong>{}</strong>",
                esc(&settings.format_price(p.regular_price_cents))
            );
        }
        out.push_str("</div>");

        if p.product_type == ProductType::Variable {
            let _ = write!(
                out,
                "<a class=\"wpc-sp-btn secondary\" href=\"/product/{}/\">Select Options</a>",
                esc(&p.slug)
            );
        } else if p.is_in_stock() {
            let _ = write!(
                out,
                "<a class=\"wpc-sp-btn\" href=\"/shop/?add-to-cart={}\">Add to Cart</a>",
                p.id
            );
        } else {
            out.push_str("<span class=\"wpc-sp-btn disabled\">Out of Stock</span>");
        }

        out.push_str("</div></article>");
    }

    out.push_str("</div></section>");
    out
}

fn format_sitemap_lastmod(updated_at: &str, created_at: &str) -> Option<String> {
    let raw = if !updated_at.trim().is_empty() {
        updated_at.trim()
    } else if !created_at.trim().is_empty() {
        created_at.trim()
    } else {
        return None;
    };
    if raw.len() == 19 && raw.as_bytes().get(10) == Some(&b' ') {
        Some(format!("{}T{}Z", &raw[..10], &raw[11..]))
    } else {
        Some(raw.to_owned())
    }
}

fn xml_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

fn url_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for byte in s.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            b => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

const SEARCH_CSS: &str = r#"
.wpc-search-products{margin:2rem 0;padding:1.5rem 0;border-top:1px solid color-mix(in srgb,currentColor 14%,transparent);border-bottom:1px solid color-mix(in srgb,currentColor 14%,transparent)}
.wpc-sp-head{display:flex;justify-content:space-between;align-items:baseline;flex-wrap:wrap;gap:.75rem;margin-bottom:1.25rem}
.wpc-sp-heading{margin:0;font-size:1.35rem;line-height:1.3}
.wpc-sp-count{font-weight:400;opacity:.65;font-size:1rem}
.wpc-sp-all{font-size:.9rem;font-weight:600;text-decoration:none;color:inherit}
.wpc-sp-all:hover{text-decoration:underline}
.wpc-sp-grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(220px,1fr));gap:1.25rem}
.wpc-sp-card{border:1px solid color-mix(in srgb,currentColor 14%,transparent);border-radius:10px;overflow:hidden;display:flex;flex-direction:column;background:var(--wp--preset--color--base,#fff)}
.wpc-sp-thumb{position:relative;display:block;aspect-ratio:4/3;background:color-mix(in srgb,currentColor 6%,transparent);overflow:hidden}
.wpc-sp-thumb img{width:100%;height:100%;object-fit:cover;display:block}
.wpc-sp-ph{width:100%;height:100%;display:flex;align-items:center;justify-content:center;font-size:1.6rem;font-weight:700;opacity:.45}
.wpc-sp-sale{position:absolute;top:10px;left:10px;background:#dc2626;color:#fff;font-size:.72rem;font-weight:700;padding:2px 8px;border-radius:4px;text-transform:uppercase}
.wpc-sp-body{padding:1rem;display:flex;flex-direction:column;gap:.5rem;flex:1}
.wpc-sp-title{margin:0;font-size:1rem;line-height:1.35}
.wpc-sp-title a{text-decoration:none;color:inherit}
.wpc-sp-excerpt{margin:0;font-size:.86rem;opacity:.75;line-height:1.4}
.wpc-sp-price{font-size:1rem;margin-top:.25rem}
.wpc-sp-price del{opacity:.55;margin-right:6px}
.wpc-sp-sub{font-size:.82rem;opacity:.7}
.wpc-sp-btn{display:inline-block;margin-top:auto;padding:.55rem .9rem;border-radius:8px;background:var(--wp--preset--color--contrast,#111827);color:var(--wp--preset--color--base,#fff);text-align:center;text-decoration:none;font-weight:600;font-size:.88rem}
.wpc-sp-btn.secondary{background:transparent;color:inherit;border:1px solid color-mix(in srgb,currentColor 25%,transparent)}
.wpc-sp-btn.disabled{opacity:.5;pointer-events:none}
"#;
