//! WooCommerce Analytics Dashboard, inline SVG revenue charts, and RFC-4180 CSV bookkeeping exports.

use crate::cart::Address;
use crate::csv_io::format_csv_row;
use crate::money::cents_to_decimal_str;
use crate::schema::{ensure_schema, row_i64, row_str, sql_str};
use crate::settings::{CommerceSettings, load_settings};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use wprs_sdk::PluginHost;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DailyRevenuePoint {
    pub date: String,
    pub orders_count: i64,
    pub gross_sales_cents: i64,
    pub net_sales_cents: i64,
    pub tax_cents: i64,
    pub shipping_cents: i64,
    pub refunds_cents: i64,
    pub items_sold: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProductAnalyticsRow {
    pub product_id: i64,
    pub name: String,
    pub sku: String,
    pub items_sold: i64,
    pub net_revenue_cents: i64,
    pub orders_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CategoryAnalyticsRow {
    pub category_id: i64,
    pub name: String,
    pub items_sold: i64,
    pub net_revenue_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CouponAnalyticsRow {
    pub code: String,
    pub orders_count: i64,
    pub total_discount_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TaxAnalyticsRow {
    pub tax_label: String,
    pub orders_count: i64,
    pub total_tax_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AnalyticsDashboard {
    pub date_min: String,
    pub date_max: String,
    pub currency: String,
    pub gross_sales_cents: i64,
    pub net_sales_cents: i64,
    pub total_orders: i64,
    pub avg_order_value_cents: i64,
    pub total_items: i64,
    pub total_tax_cents: i64,
    pub total_shipping_cents: i64,
    pub total_discount_cents: i64,
    pub total_refunds_cents: i64,
    pub daily: Vec<DailyRevenuePoint>,
    pub top_products: Vec<ProductAnalyticsRow>,
    pub categories: Vec<CategoryAnalyticsRow>,
    pub coupons: Vec<CouponAnalyticsRow>,
}

fn normalize_date_bound(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn format_date_max_bound(date_max: &str) -> String {
    if date_max.len() == 10 {
        format!("{date_max} 23:59:59")
    } else {
        date_max.to_owned()
    }
}

fn extract_date_slice(created_at: &str) -> String {
    let trimmed = created_at.trim();
    if let Some(slice) = trimmed.get(..10) {
        slice.to_owned()
    } else if !trimmed.is_empty() {
        trimmed.to_owned()
    } else {
        "unknown".into()
    }
}

fn build_order_date_wheres<C: PluginHost>(
    cx: &C,
    alias: &str,
    date_min: Option<&str>,
    date_max: Option<&str>,
    exclude_cancelled_failed: bool,
) -> String {
    let prefix = if alias.is_empty() {
        String::new()
    } else {
        format!("{alias}.")
    };
    let mut wheres = Vec::new();
    if exclude_cancelled_failed {
        wheres.push(format!("{prefix}status NOT IN ('cancelled', 'failed')"));
    }
    if let Some(min) = normalize_date_bound(date_min) {
        wheres.push(format!("{prefix}created_at >= {}", sql_str(cx, &min)));
    }
    if let Some(max) = normalize_date_bound(date_max) {
        let bound = format_date_max_bound(&max);
        wheres.push(format!("{prefix}created_at <= {}", sql_str(cx, &bound)));
    }
    if wheres.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", wheres.join(" AND "))
    }
}

/// Compute comprehensive sales, daily revenue, top products, category, and coupon analytics.
pub fn compute_analytics<C: PluginHost>(
    cx: &mut C,
    date_min: Option<&str>,
    date_max: Option<&str>,
) -> Result<AnalyticsDashboard, String> {
    ensure_schema(cx)?;
    let settings = load_settings(cx);
    let p = cx.host_table_prefix();

    let order_where = build_order_date_wheres(cx, "", date_min, date_max, true);
    let order_rows = cx.host_db_query(&format!(
        "SELECT id, total_cents, refunded_total_cents, tax_total_cents, \
                shipping_total_cents, discount_total_cents, coupons_json, created_at \
         FROM {p}wc_orders{order_where} \
         ORDER BY created_at ASC, id ASC"
    ))?;

    let mut gross_sales_cents: i64 = 0;
    let mut total_tax_cents: i64 = 0;
    let mut total_shipping_cents: i64 = 0;
    let mut total_discount_cents: i64 = 0;
    let mut total_refunds_cents: i64 = 0;
    let mut total_orders: i64 = 0;

    let mut daily_map: BTreeMap<String, DailyRevenuePoint> = BTreeMap::new();
    let mut coupon_map: HashMap<String, CouponAnalyticsRow> = HashMap::new();

    for r in &order_rows {
        let total = row_i64(r, "total_cents").unwrap_or(0);
        let refunds = row_i64(r, "refunded_total_cents").unwrap_or(0);
        let tax = row_i64(r, "tax_total_cents").unwrap_or(0);
        let shipping = row_i64(r, "shipping_total_cents").unwrap_or(0);
        let discount = row_i64(r, "discount_total_cents").unwrap_or(0);
        let date = extract_date_slice(&row_str(r, "created_at"));

        total_orders += 1;
        gross_sales_cents += total;
        total_refunds_cents += refunds;
        total_tax_cents += tax;
        total_shipping_cents += shipping;
        total_discount_cents += discount;

        let pt = daily_map
            .entry(date.clone())
            .or_insert_with(|| DailyRevenuePoint {
                date,
                ..Default::default()
            });
        pt.orders_count += 1;
        pt.gross_sales_cents += total;
        pt.tax_cents += tax;
        pt.shipping_cents += shipping;
        pt.refunds_cents += refunds;

        let coupons: Vec<String> =
            serde_json::from_str(&row_str(r, "coupons_json")).unwrap_or_default();
        let normalized_coupons: Vec<String> = coupons
            .into_iter()
            .map(|c| c.trim().to_ascii_uppercase())
            .filter(|c| !c.is_empty())
            .collect();
        if !normalized_coupons.is_empty() {
            let count = normalized_coupons.len() as i64;
            let per_coupon = discount / count;
            let remainder = discount % count;
            for (idx, code) in normalized_coupons.into_iter().enumerate() {
                let share = per_coupon + if idx == 0 { remainder } else { 0 };
                let entry = coupon_map
                    .entry(code.clone())
                    .or_insert_with(|| CouponAnalyticsRow {
                        code,
                        orders_count: 0,
                        total_discount_cents: 0,
                    });
                entry.orders_count += 1;
                entry.total_discount_cents += share;
            }
        }
    }

    // Aggregate order items across the same filtered orders.
    let join_where = build_order_date_wheres(cx, "o", date_min, date_max, true);
    let item_rows = cx.host_db_query(&format!(
        "SELECT oi.order_id, oi.product_id, oi.name, oi.sku, oi.quantity, \
                oi.total_cents, o.created_at \
         FROM {p}wc_order_items oi \
         INNER JOIN {p}wc_orders o ON o.id = oi.order_id{join_where}"
    ))?;

    // Map product_id -> categories via {p}wc_product_category_links + {p}wc_product_categories.
    let cat_link_rows = cx.host_db_query(&format!(
        "SELECT pcl.product_id, pc.id AS category_id, pc.name AS category_name \
         FROM {p}wc_product_category_links pcl \
         INNER JOIN {p}wc_product_categories pc ON pc.id = pcl.category_id"
    ))?;
    let mut prod_categories: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
    for r in &cat_link_rows {
        if let (Some(pid), Some(cid)) = (row_i64(r, "product_id"), row_i64(r, "category_id")) {
            let cname = row_str(r, "category_name");
            prod_categories.entry(pid).or_default().push((cid, cname));
        }
    }

    struct ProductAccumulator {
        row: ProductAnalyticsRow,
        order_ids: HashSet<i64>,
    }

    let mut total_items: i64 = 0;
    let mut product_map: HashMap<(i64, String), ProductAccumulator> = HashMap::new();
    let mut category_map: HashMap<i64, CategoryAnalyticsRow> = HashMap::new();

    for r in &item_rows {
        let order_id = row_i64(r, "order_id").unwrap_or(0);
        let product_id = row_i64(r, "product_id").unwrap_or(0);
        let name = row_str(r, "name");
        let sku = row_str(r, "sku");
        let qty = row_i64(r, "quantity").unwrap_or(0);
        let line_total = row_i64(r, "total_cents").unwrap_or(0);
        let date = extract_date_slice(&row_str(r, "created_at"));

        total_items += qty;
        if let Some(pt) = daily_map.get_mut(&date) {
            pt.items_sold += qty;
        }

        let key = if product_id > 0 {
            (product_id, String::new())
        } else {
            (0, name.clone())
        };
        let acc = product_map
            .entry(key)
            .or_insert_with(|| ProductAccumulator {
                row: ProductAnalyticsRow {
                    product_id,
                    name: name.clone(),
                    sku: sku.clone(),
                    items_sold: 0,
                    net_revenue_cents: 0,
                    orders_count: 0,
                },
                order_ids: HashSet::new(),
            });
        if acc.row.sku.is_empty() && !sku.is_empty() {
            acc.row.sku = sku;
        }
        acc.row.items_sold += qty;
        acc.row.net_revenue_cents += line_total;
        if order_id > 0 {
            acc.order_ids.insert(order_id);
        }

        if product_id > 0
            && let Some(cats) = prod_categories.get(&product_id)
        {
            for (cid, cname) in cats {
                let entry = category_map
                    .entry(*cid)
                    .or_insert_with(|| CategoryAnalyticsRow {
                        category_id: *cid,
                        name: cname.clone(),
                        items_sold: 0,
                        net_revenue_cents: 0,
                    });
                entry.items_sold += qty;
                entry.net_revenue_cents += line_total;
            }
        }
    }

    let daily: Vec<DailyRevenuePoint> = daily_map
        .into_values()
        .map(|mut pt| {
            pt.net_sales_cents =
                (pt.gross_sales_cents - pt.refunds_cents - pt.tax_cents - pt.shipping_cents).max(0);
            pt
        })
        .collect();

    let mut top_products: Vec<ProductAnalyticsRow> = product_map
        .into_values()
        .map(|mut acc| {
            acc.row.orders_count = acc.order_ids.len() as i64;
            acc.row
        })
        .collect();
    top_products.sort_by(|a, b| {
        b.net_revenue_cents
            .cmp(&a.net_revenue_cents)
            .then_with(|| b.items_sold.cmp(&a.items_sold))
            .then_with(|| a.product_id.cmp(&b.product_id))
    });

    let mut categories: Vec<CategoryAnalyticsRow> = category_map.into_values().collect();
    categories.sort_by(|a, b| {
        b.net_revenue_cents
            .cmp(&a.net_revenue_cents)
            .then_with(|| b.items_sold.cmp(&a.items_sold))
            .then_with(|| a.category_id.cmp(&b.category_id))
    });

    let mut coupons: Vec<CouponAnalyticsRow> = coupon_map.into_values().collect();
    coupons.sort_by(|a, b| {
        b.total_discount_cents
            .cmp(&a.total_discount_cents)
            .then_with(|| b.orders_count.cmp(&a.orders_count))
            .then_with(|| a.code.cmp(&b.code))
    });

    let net_sales_cents =
        (gross_sales_cents - total_refunds_cents - total_tax_cents - total_shipping_cents).max(0);
    let avg_order_value_cents = if total_orders > 0 {
        gross_sales_cents / total_orders
    } else {
        0
    };

    let resolved_min = normalize_date_bound(date_min)
        .or_else(|| daily.first().map(|d| d.date.clone()))
        .unwrap_or_default();
    let resolved_max = normalize_date_bound(date_max)
        .or_else(|| daily.last().map(|d| d.date.clone()))
        .unwrap_or_default();

    Ok(AnalyticsDashboard {
        date_min: resolved_min,
        date_max: resolved_max,
        currency: settings.currency,
        gross_sales_cents,
        net_sales_cents,
        total_orders,
        avg_order_value_cents,
        total_items,
        total_tax_cents,
        total_shipping_cents,
        total_discount_cents,
        total_refunds_cents,
        daily,
        top_products,
        categories,
        coupons,
    })
}

/// Resolve preset range (`7d`, `30d`, `90d`, `365d`, `all`) or explicit `date_min`/`date_max`
/// bounds into `(active_preset, resolved_date_min, resolved_date_max)`.
pub fn resolve_date_range(
    range: Option<&str>,
    date_min: Option<&str>,
    date_max: Option<&str>,
) -> (String, Option<String>, Option<String>) {
    let custom_min = normalize_date_bound(date_min);
    let custom_max = normalize_date_bound(date_max);
    if custom_min.is_some() || custom_max.is_some() {
        return ("custom".into(), custom_min, custom_max);
    }
    let today = Utc::now().date_naive();
    let today_str = today.format("%Y-%m-%d").to_string();
    match range.map(str::trim).unwrap_or("all") {
        "7d" => {
            let start = (today - Duration::days(6)).format("%Y-%m-%d").to_string();
            ("7d".into(), Some(start), Some(today_str))
        }
        "30d" => {
            let start = (today - Duration::days(29)).format("%Y-%m-%d").to_string();
            ("30d".into(), Some(start), Some(today_str))
        }
        "90d" => {
            let start = (today - Duration::days(89)).format("%Y-%m-%d").to_string();
            ("90d".into(), Some(start), Some(today_str))
        }
        "365d" => {
            let start = (today - Duration::days(364)).format("%Y-%m-%d").to_string();
            ("365d".into(), Some(start), Some(today_str))
        }
        _ => ("all".into(), None, None),
    }
}

/// Compute order counts and gross totals grouped by order status for the given date window.
pub fn compute_status_breakdown<C: PluginHost>(
    cx: &mut C,
    date_min: Option<&str>,
    date_max: Option<&str>,
) -> Result<Vec<(String, i64, i64)>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let where_clause = build_order_date_wheres(cx, "", date_min, date_max, false);
    let rows = cx.host_db_query(&format!(
        "SELECT status, COUNT(*) AS cnt, COALESCE(SUM(total_cents), 0) AS total_cents \
         FROM {p}wc_orders{where_clause} \
         GROUP BY status \
         ORDER BY cnt DESC, status ASC"
    ))?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                row_str(r, "status"),
                row_i64(r, "cnt").unwrap_or(0),
                row_i64(r, "total_cents").unwrap_or(0),
            )
        })
        .collect())
}

/// Compute tax totals grouped by billing country/state for the given date window.
pub fn compute_tax_analytics<C: PluginHost>(
    cx: &mut C,
    date_min: Option<&str>,
    date_max: Option<&str>,
) -> Result<Vec<TaxAnalyticsRow>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let where_clause = build_order_date_wheres(cx, "", date_min, date_max, true);
    let rows = cx.host_db_query(&format!(
        "SELECT billing_json, tax_total_cents FROM {p}wc_orders{where_clause}"
    ))?;
    let mut map: HashMap<String, TaxAnalyticsRow> = HashMap::new();
    for r in &rows {
        let tax = row_i64(r, "tax_total_cents").unwrap_or(0);
        if tax <= 0 {
            continue;
        }
        let billing: Address =
            serde_json::from_str(&row_str(r, "billing_json")).unwrap_or_default();
        let label = match (billing.country.trim(), billing.state.trim()) {
            ("", "") => "Standard Tax".to_owned(),
            (c, "") => format!("{c} Tax"),
            (c, s) => format!("{c}-{s} Tax"),
        };
        let entry = map.entry(label.clone()).or_insert_with(|| TaxAnalyticsRow {
            tax_label: label,
            orders_count: 0,
            total_tax_cents: 0,
        });
        entry.orders_count += 1;
        entry.total_tax_cents += tax;
    }
    let mut out: Vec<TaxAnalyticsRow> = map.into_values().collect();
    out.sort_by(|a, b| {
        b.total_tax_cents
            .cmp(&a.total_tax_cents)
            .then_with(|| a.tax_label.cmp(&b.tax_label))
    });
    Ok(out)
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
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

/// Render a responsive inline `<svg viewBox="0 0 800 250">` daily revenue area + trend chart
/// styled after modern WooCommerce Analytics (`#7f54b3` purple stroke + gradient fill).
pub fn render_revenue_chart_svg(
    daily: &[DailyRevenuePoint],
    settings: &CommerceSettings,
) -> String {
    const WIDTH: f64 = 800.0;
    const HEIGHT: f64 = 250.0;
    const LEFT: f64 = 74.0;
    const RIGHT: f64 = 20.0;
    const TOP: f64 = 24.0;
    const BOTTOM: f64 = 38.0;
    let plot_w = WIDTH - LEFT - RIGHT;
    let plot_h = HEIGHT - TOP - BOTTOM;
    let baseline_y = TOP + plot_h;

    if daily.is_empty() {
        return format!(
            "<svg viewBox=\"0 0 800 250\" xmlns=\"http://www.w3.org/2000/svg\" role=\"img\" \
             aria-label=\"Daily Gross Revenue Chart\" \
             style=\"width:100%;height:auto;display:block;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;\">\
             <rect x=\"0\" y=\"0\" width=\"800\" height=\"250\" rx=\"4\" fill=\"#ffffff\"/>\
             <line x1=\"{LEFT:.0}\" y1=\"{baseline_y:.0}\" x2=\"{:.0}\" y2=\"{baseline_y:.0}\" stroke=\"#e0e0e0\" stroke-width=\"1\"/>\
             <line x1=\"{LEFT:.0}\" y1=\"{:.0}\" x2=\"{:.0}\" y2=\"{:.0}\" stroke=\"#f0f0f1\" stroke-width=\"1\" stroke-dasharray=\"4 4\"/>\
             <line x1=\"{LEFT:.0}\" y1=\"{:.0}\" x2=\"{:.0}\" y2=\"{:.0}\" stroke=\"#f0f0f1\" stroke-width=\"1\" stroke-dasharray=\"4 4\"/>\
             <text x=\"400\" y=\"122\" text-anchor=\"middle\" fill=\"#646970\" font-size=\"13\" font-weight=\"500\">No revenue data recorded for this period</text>\
             <text x=\"400\" y=\"142\" text-anchor=\"middle\" fill=\"#8c8f94\" font-size=\"11\">Orders placed in the selected date range will plot here automatically.</text>\
             </svg>",
            WIDTH - RIGHT,
            TOP + plot_h * 0.5,
            WIDTH - RIGHT,
            TOP + plot_h * 0.5,
            TOP,
            WIDTH - RIGHT,
            TOP,
        );
    }

    let raw_max = daily
        .iter()
        .map(|d| d.gross_sales_cents.max(0))
        .max()
        .unwrap_or(0)
        .max(1);
    // Add 15% headroom on single-day data so the value sits gracefully below the top border.
    let max_gross = if daily.len() == 1 {
        ((raw_max as f64) * 1.25).ceil() as i64
    } else {
        raw_max
    };

    let mut svg = String::with_capacity(3072 + daily.len() * 256);
    svg.push_str(
        "<svg viewBox=\"0 0 800 250\" xmlns=\"http://www.w3.org/2000/svg\" role=\"img\" \
         aria-label=\"Daily Gross Revenue Chart\" \
         style=\"width:100%;height:auto;display:block;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;\">\
         <defs>\
           <linearGradient id=\"wcRevAreaGrad\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\">\
             <stop offset=\"0%\" stop-color=\"#7f54b3\" stop-opacity=\"0.18\"/>\
             <stop offset=\"100%\" stop-color=\"#7f54b3\" stop-opacity=\"0.01\"/>\
           </linearGradient>\
         </defs>\
         <rect x=\"0\" y=\"0\" width=\"800\" height=\"250\" rx=\"4\" fill=\"#ffffff\"/>",
    );

    // Horizontal dashed gridlines & Y-axis labels (0%, 25%, 50%, 75%, 100%).
    for step in 0..=4 {
        let ratio = f64::from(step) / 4.0;
        let y = baseline_y - ratio * plot_h;
        let tick_cents = ((max_gross as f64) * ratio).round() as i64;
        let label = xml_escape(&settings.format_price(tick_cents));
        let stroke = if step == 0 { "#dcdcde" } else { "#efefef" };
        let dash = if step == 0 {
            ""
        } else {
            " stroke-dasharray=\"3 3\""
        };
        let _ = write!(
            svg,
            "<line x1=\"{LEFT:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"{stroke}\" stroke-width=\"1\"{dash}/>",
            WIDTH - RIGHT
        );
        let _ = write!(
            svg,
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\" fill=\"#757575\" font-size=\"11\">{label}</text>",
            LEFT - 10.0,
            y + 3.5
        );
    }

    let count = daily.len();
    if count == 1 {
        // Single-day dataset: render a clean smooth bell/baseline curve + callout pill so it never looks like a lone giant slab.
        let pt = &daily[0];
        let val = pt.gross_sales_cents.max(0) as f64;
        let ratio = (val / (max_gross as f64)).clamp(0.0, 1.0);
        let cx = LEFT + plot_w * 0.5;
        let y = baseline_y - (ratio * plot_h).max(if pt.gross_sales_cents > 0 { 4.0 } else { 0.0 });
        let gross_fmt = settings.format_price(pt.gross_sales_cents);
        let net_fmt = settings.format_price(pt.net_sales_cents);
        let tooltip = xml_escape(&format!(
            "{}: Gross {} | Net {} | {} orders ({} items)",
            pt.date, gross_fmt, net_fmt, pt.orders_count, pt.items_sold
        ));
        let x_left = LEFT + plot_w * 0.12;
        let x_right = LEFT + plot_w * 0.88;
        let _ = write!(
            svg,
            "<path d=\"M {x_left:.1},{baseline_y:.1} C {:.1},{baseline_y:.1} {:.1},{y:.1} {cx:.1},{y:.1} C {:.1},{y:.1} {:.1},{baseline_y:.1} {x_right:.1},{baseline_y:.1} Z\" fill=\"url(#wcRevAreaGrad)\"/>\
             <path d=\"M {x_left:.1},{baseline_y:.1} C {:.1},{baseline_y:.1} {:.1},{y:.1} {cx:.1},{y:.1} C {:.1},{y:.1} {:.1},{baseline_y:.1} {x_right:.1},{baseline_y:.1}\" fill=\"none\" stroke=\"#7f54b3\" stroke-width=\"2.2\" stroke-linecap=\"round\"/>\
             <line x1=\"{cx:.1}\" y1=\"{y:.1}\" x2=\"{cx:.1}\" y2=\"{baseline_y:.1}\" stroke=\"#7f54b3\" stroke-opacity=\"0.28\" stroke-width=\"1\" stroke-dasharray=\"3 3\"/>\
             <circle cx=\"{cx:.1}\" cy=\"{y:.1}\" r=\"5\" fill=\"#7f54b3\" stroke=\"#ffffff\" stroke-width=\"2.5\"><title>{tooltip}</title></circle>\
             <rect x=\"{:.1}\" y=\"{:.1}\" width=\"96\" height=\"22\" rx=\"4\" fill=\"#1e1e1e\" fill-opacity=\"0.88\"/>\
             <text x=\"{cx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" fill=\"#ffffff\" font-size=\"11\" font-weight=\"600\">{}</text>\
             <text x=\"{cx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" fill=\"#646970\" font-size=\"11\" font-weight=\"500\">{}</text>",
            x_left + plot_w * 0.18,
            cx - plot_w * 0.14,
            cx + plot_w * 0.14,
            x_right - plot_w * 0.18,
            x_left + plot_w * 0.18,
            cx - plot_w * 0.14,
            cx + plot_w * 0.14,
            x_right - plot_w * 0.18,
            cx - 48.0,
            (y - 32.0).max(4.0),
            (y - 17.0).max(19.0),
            xml_escape(&gross_fmt),
            baseline_y + 20.0,
            xml_escape(&pt.date),
        );
        svg.push_str("</svg>");
        return svg;
    }

    // Subtle bars, purple gradient area fill, and smooth stroke polyline.
    let slot_w = plot_w / (count as f64);
    let bar_w = (slot_w * 0.36).clamp(4.0, 26.0);
    let mut polyline_points = String::new();
    let mut area_points = String::new();
    let mut bars = String::new();
    let mut dots = String::new();
    let mut first_cx = LEFT;
    let mut last_cx = LEFT;

    for (idx, pt) in daily.iter().enumerate() {
        let val = pt.gross_sales_cents.max(0) as f64;
        let ratio = (val / (max_gross as f64)).clamp(0.0, 1.0);
        let bar_h = (ratio * plot_h).max(if pt.gross_sales_cents > 0 { 2.0 } else { 0.0 });
        let cx = LEFT + (idx as f64 + 0.5) * slot_w;
        let x = cx - bar_w / 2.0;
        let y = baseline_y - bar_h;
        if idx == 0 {
            first_cx = cx;
        }
        last_cx = cx;

        let gross_fmt = settings.format_price(pt.gross_sales_cents);
        let net_fmt = settings.format_price(pt.net_sales_cents);
        let tooltip = xml_escape(&format!(
            "{}: Gross {} | Net {} | {} orders ({} items)",
            pt.date, gross_fmt, net_fmt, pt.orders_count, pt.items_sold
        ));

        let _ = write!(
            bars,
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{bar_w:.1}\" height=\"{bar_h:.1}\" rx=\"2\" fill=\"#7f54b3\" fill-opacity=\"0.12\">\
             <title>{tooltip}</title></rect>"
        );

        if !polyline_points.is_empty() {
            polyline_points.push(' ');
            area_points.push(' ');
        }
        let _ = write!(polyline_points, "{cx:.1},{y:.1}");
        let _ = write!(area_points, "{cx:.1},{y:.1}");
        let _ = write!(
            dots,
            "<circle cx=\"{cx:.1}\" cy=\"{y:.1}\" r=\"3.5\" fill=\"#7f54b3\" stroke=\"#ffffff\" stroke-width=\"2\">\
             <title>{tooltip}</title></circle>"
        );
    }

    let _ = write!(
        svg,
        "<polygon fill=\"url(#wcRevAreaGrad)\" points=\"{first_cx:.1},{baseline_y:.1} {area_points} {last_cx:.1},{baseline_y:.1}\"/>"
    );
    svg.push_str(&bars);
    let _ = write!(
        svg,
        "<polyline fill=\"none\" stroke=\"#7f54b3\" stroke-width=\"2.2\" stroke-linejoin=\"round\" stroke-linecap=\"round\" points=\"{polyline_points}\"/>"
    );
    svg.push_str(&dots);

    // X-axis date labels (evenly distributed, up to 8 labels).
    let max_labels = 8usize;
    let label_step = if count <= max_labels {
        1
    } else {
        (count - 1).div_ceil(max_labels - 1)
    };
    for (idx, pt) in daily.iter().enumerate() {
        let is_edge = idx == 0 || idx == count - 1;
        let is_tick = idx.is_multiple_of(label_step);
        let too_close_to_end = !is_edge && count > max_labels && (count - 1 - idx) < label_step / 2;
        if (is_edge || is_tick) && !too_close_to_end {
            let cx = LEFT + (idx as f64 + 0.5) * slot_w;
            let short_date = pt.date.get(5..10).unwrap_or(&pt.date);
            let label = xml_escape(short_date);
            let _ = write!(
                svg,
                "<text x=\"{cx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" fill=\"#757575\" font-size=\"11\">{label}</text>",
                baseline_y + 20.0
            );
        }
    }

    svg.push_str("</svg>");
    svg
}

/// Render an inline SVG bar/line chart of daily order volume for Analytics -> Orders.
pub fn render_orders_chart_svg(daily: &[DailyRevenuePoint]) -> String {
    const WIDTH: f64 = 800.0;
    const HEIGHT: f64 = 220.0;
    const LEFT: f64 = 52.0;
    const RIGHT: f64 = 20.0;
    const TOP: f64 = 22.0;
    const BOTTOM: f64 = 34.0;
    let plot_w = WIDTH - LEFT - RIGHT;
    let plot_h = HEIGHT - TOP - BOTTOM;
    let baseline_y = TOP + plot_h;

    if daily.is_empty() {
        return format!(
            "<svg viewBox=\"0 0 800 220\" xmlns=\"http://www.w3.org/2000/svg\" role=\"img\" \
             aria-label=\"Daily Orders Chart\" \
             style=\"width:100%;height:auto;display:block;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;\">\
             <rect x=\"0\" y=\"0\" width=\"800\" height=\"220\" rx=\"4\" fill=\"#ffffff\"/>\
             <line x1=\"{LEFT:.0}\" y1=\"{baseline_y:.0}\" x2=\"{:.0}\" y2=\"{baseline_y:.0}\" stroke=\"#e0e0e0\" stroke-width=\"1\"/>\
             <text x=\"400\" y=\"108\" text-anchor=\"middle\" fill=\"#646970\" font-size=\"13\">No order volume recorded for this period</text>\
             </svg>",
            WIDTH - RIGHT,
        );
    }

    let raw_max = daily
        .iter()
        .map(|d| d.orders_count.max(0))
        .max()
        .unwrap_or(0)
        .max(1);
    let max_orders = if daily.len() == 1 {
        ((raw_max as f64) * 1.25).ceil() as i64
    } else {
        raw_max
    };

    let mut svg = String::with_capacity(2048 + daily.len() * 192);
    svg.push_str(
        "<svg viewBox=\"0 0 800 220\" xmlns=\"http://www.w3.org/2000/svg\" role=\"img\" \
         aria-label=\"Daily Orders Chart\" \
         style=\"width:100%;height:auto;display:block;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;\">\
         <rect x=\"0\" y=\"0\" width=\"800\" height=\"220\" rx=\"4\" fill=\"#ffffff\"/>",
    );

    for step in 0..=4 {
        let ratio = f64::from(step) / 4.0;
        let y = baseline_y - ratio * plot_h;
        let tick = ((max_orders as f64) * ratio).round() as i64;
        let stroke = if step == 0 { "#dcdcde" } else { "#efefef" };
        let dash = if step == 0 {
            ""
        } else {
            " stroke-dasharray=\"3 3\""
        };
        let _ = write!(
            svg,
            "<line x1=\"{LEFT:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"{stroke}\" stroke-width=\"1\"{dash}/>\
             <text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\" fill=\"#757575\" font-size=\"11\">{tick}</text>",
            WIDTH - RIGHT,
            LEFT - 8.0,
            y + 3.5,
        );
    }

    let count = daily.len();
    let slot_w = plot_w / (count as f64);
    let bar_w = if count == 1 {
        36.0
    } else {
        (slot_w * 0.42).clamp(6.0, 32.0)
    };
    for (idx, pt) in daily.iter().enumerate() {
        let ratio = (pt.orders_count.max(0) as f64 / (max_orders as f64)).clamp(0.0, 1.0);
        let bar_h = (ratio * plot_h).max(if pt.orders_count > 0 { 4.0 } else { 0.0 });
        let cx = LEFT + (idx as f64 + 0.5) * slot_w;
        let x = cx - bar_w / 2.0;
        let y = baseline_y - bar_h;
        let tooltip = xml_escape(&format!("{}: {} orders", pt.date, pt.orders_count));
        let _ = write!(
            svg,
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{bar_w:.1}\" height=\"{bar_h:.1}\" rx=\"3\" fill=\"#7f54b3\" fill-opacity=\"0.85\"><title>{tooltip}</title></rect>"
        );
        if count == 1 {
            let _ = write!(
                svg,
                "<text x=\"{cx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" fill=\"#1e1e1e\" font-size=\"11\" font-weight=\"600\">{} order{}</text>",
                (y - 8.0).max(14.0),
                pt.orders_count,
                if pt.orders_count == 1 { "" } else { "s" }
            );
        }
    }

    let max_labels = 8usize;
    let label_step = if count <= max_labels {
        1
    } else {
        (count - 1).div_ceil(max_labels - 1)
    };
    for (idx, pt) in daily.iter().enumerate() {
        let is_edge = idx == 0 || idx == count - 1;
        let is_tick = idx.is_multiple_of(label_step);
        if is_edge || is_tick {
            let cx = LEFT + (idx as f64 + 0.5) * slot_w;
            let short_date = if count == 1 {
                pt.date.as_str()
            } else {
                pt.date.get(5..10).unwrap_or(&pt.date)
            };
            let _ = write!(
                svg,
                "<text x=\"{cx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" fill=\"#757575\" font-size=\"11\">{}</text>",
                baseline_y + 18.0,
                xml_escape(short_date)
            );
        }
    }

    svg.push_str("</svg>");
    svg
}

/// Export orders bookkeeping report as RFC-4180 UTF-8 CSV bytes.
pub fn export_orders_report_csv<C: PluginHost>(
    cx: &mut C,
    date_min: Option<&str>,
    date_max: Option<&str>,
) -> Result<Vec<u8>, String> {
    ensure_schema(cx)?;
    let settings = load_settings(cx);
    let p = cx.host_table_prefix();
    let where_clause = build_order_date_wheres(cx, "", date_min, date_max, false);

    let rows = cx.host_db_query(&format!(
        "SELECT order_number, created_at, status, customer_email, billing_json, \
                payment_method, payment_method_title, currency, \
                subtotal_cents, discount_total_cents, shipping_total_cents, \
                tax_total_cents, refunded_total_cents, total_cents \
         FROM {p}wc_orders{where_clause} \
         ORDER BY created_at DESC, id DESC"
    ))?;

    let mut out = String::new();
    out.push_str(&format_csv_row(&[
        "Order Number",
        "Date",
        "Status",
        "Customer Name",
        "Email",
        "Payment Method",
        "Currency",
        "Subtotal",
        "Discount",
        "Shipping",
        "Tax",
        "Refunds",
        "Total",
    ]));

    for r in &rows {
        let billing: Address =
            serde_json::from_str(&row_str(r, "billing_json")).unwrap_or_default();
        let email_col = row_str(r, "customer_email");
        let email = if email_col.is_empty() {
            billing.email.clone()
        } else {
            email_col
        };
        let pm_title = row_str(r, "payment_method_title");
        let payment = if pm_title.is_empty() {
            row_str(r, "payment_method")
        } else {
            pm_title
        };
        let cur_col = row_str(r, "currency");
        let cur = if cur_col.is_empty() {
            settings.currency.as_str()
        } else {
            cur_col.as_str()
        };

        let order_number = row_str(r, "order_number");
        let date = row_str(r, "created_at");
        let status = row_str(r, "status");
        let customer_name = billing.full_name();
        let subtotal = cents_to_decimal_str(row_i64(r, "subtotal_cents").unwrap_or(0), cur);
        let discount = cents_to_decimal_str(row_i64(r, "discount_total_cents").unwrap_or(0), cur);
        let shipping = cents_to_decimal_str(row_i64(r, "shipping_total_cents").unwrap_or(0), cur);
        let tax = cents_to_decimal_str(row_i64(r, "tax_total_cents").unwrap_or(0), cur);
        let refunds = cents_to_decimal_str(row_i64(r, "refunded_total_cents").unwrap_or(0), cur);
        let total = cents_to_decimal_str(row_i64(r, "total_cents").unwrap_or(0), cur);

        out.push_str(&format_csv_row(&[
            &order_number,
            &date,
            &status,
            &customer_name,
            &email,
            &payment,
            cur,
            &subtotal,
            &discount,
            &shipping,
            &tax,
            &refunds,
            &total,
        ]));
    }

    Ok(out.into_bytes())
}

/// Export daily revenue series as RFC-4180 UTF-8 CSV bytes.
pub fn export_daily_revenue_csv<C: PluginHost>(
    cx: &mut C,
    date_min: Option<&str>,
    date_max: Option<&str>,
) -> Result<Vec<u8>, String> {
    let dash = compute_analytics(cx, date_min, date_max)?;
    let mut out = String::new();
    out.push_str(&format_csv_row(&[
        "Date",
        "Orders",
        "Items Sold",
        "Gross Sales",
        "Net Sales",
        "Tax",
        "Shipping",
        "Refunds",
    ]));

    for pt in &dash.daily {
        let orders = pt.orders_count.to_string();
        let items = pt.items_sold.to_string();
        let gross = cents_to_decimal_str(pt.gross_sales_cents, &dash.currency);
        let net = cents_to_decimal_str(pt.net_sales_cents, &dash.currency);
        let tax = cents_to_decimal_str(pt.tax_cents, &dash.currency);
        let shipping = cents_to_decimal_str(pt.shipping_cents, &dash.currency);
        let refunds = cents_to_decimal_str(pt.refunds_cents, &dash.currency);

        out.push_str(&format_csv_row(&[
            &pt.date, &orders, &items, &gross, &net, &tax, &shipping, &refunds,
        ]));
    }

    Ok(out.into_bytes())
}

/// Export product-level revenue and unit sales analytics as RFC-4180 UTF-8 CSV bytes.
pub fn export_products_analytics_csv<C: PluginHost>(
    cx: &mut C,
    date_min: Option<&str>,
    date_max: Option<&str>,
) -> Result<Vec<u8>, String> {
    let dash = compute_analytics(cx, date_min, date_max)?;
    let mut out = String::new();
    out.push_str(&format_csv_row(&[
        "Product ID",
        "Name",
        "SKU",
        "Items Sold",
        "Net Revenue",
        "Orders",
    ]));

    for row in &dash.top_products {
        let pid = row.product_id.to_string();
        let items = row.items_sold.to_string();
        let rev = cents_to_decimal_str(row.net_revenue_cents, &dash.currency);
        let orders = row.orders_count.to_string();

        out.push_str(&format_csv_row(&[
            &pid, &row.name, &row.sku, &items, &rev, &orders,
        ]));
    }

    Ok(out.into_bytes())
}
