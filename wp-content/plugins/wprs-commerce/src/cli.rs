//! WP-CLI command suite (`wprs wp wc ...`) for managing WPRS Commerce from the terminal.

use crate::catalog::{
    Product, ProductFilter, ProductType, create_product, delete_product, get_product,
    list_categories, list_products, product_to_wc_json, seed_sample_catalog,
};
use crate::coupons::{Coupon, DiscountType, coupon_to_wc_json, create_coupon, list_coupons};
use crate::csv_io::{export_products_csv, import_products_csv};
use crate::money::{bps_to_percent_str, parse_decimal_to_cents, parse_percent_to_bps};
use crate::orders::{OrderFilter, get_order, list_orders, order_to_wc_json, update_order_status};
use crate::schema::{ensure_schema, row_i64};
use crate::settings::load_settings;
use serde_json::{Value as JsonValue, json};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;
use wprs_sdk::PluginHost;

/// Register the `wc` WP-CLI command namespace (`wprs wp wc ...`).
pub fn register_commerce_cli<C: PluginHost + 'static>(cx: &mut C) {
    wprs_sdk::register_cli_command(
        cx,
        "wc",
        "Manage WPRS Commerce store, products, orders, coupons, and CSV import/export.",
        Arc::new(handle_wc_cli),
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Table,
    Json,
    Ids,
}

impl OutputFormat {
    fn from_flags(flags: &HashMap<String, String>) -> Result<Self, String> {
        match flags
            .get("format")
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("") | Some("table") => Ok(Self::Table),
            Some("json") => Ok(Self::Json),
            Some("ids") => Ok(Self::Ids),
            Some(other) => Err(format!(
                "Invalid --format '{other}'. Expected one of: table, json, ids"
            )),
        }
    }
}

/// Dispatch a `wprs wp wc ...` CLI command.
pub fn handle_wc_cli<C: PluginHost>(
    cx: &mut C,
    args: &[String],
    flags: &HashMap<String, String>,
) -> Result<String, String> {
    if args.is_empty()
        || args[0].eq_ignore_ascii_case("help")
        || args[0] == "--help"
        || args[0] == "-h"
        || flags.contains_key("help")
    {
        return Ok(usage_help().to_owned());
    }

    let format = OutputFormat::from_flags(flags)?;
    let cmd = args[0].to_ascii_lowercase();
    let rest = &args[1..];

    match cmd.as_str() {
        "status" => cmd_status(cx, format),
        "product" | "products" => cmd_product(cx, rest, flags, format),
        "order" | "orders" => cmd_order(cx, rest, flags, format),
        "coupon" | "coupons" => cmd_coupon(cx, rest, flags, format),
        "csv" => cmd_csv(cx, rest, flags, format),
        "tool" | "tools" => cmd_tool(cx, rest),
        "migrate-from-wp" | "migrate" => cmd_migrate(cx, rest, flags, format),
        "analytics" => cmd_analytics(cx, flags, format),
        "currency" | "currencies" => cmd_currency(cx, rest, format),
        "seed" => cmd_seed(cx, format),
        other => Err(format!(
            "Unknown wc subcommand '{other}'. Run `wprs wp wc help` for available commands."
        )),
    }
}

fn usage_help() -> &'static str {
    "\
WPRS Commerce CLI (`wprs wp wc <command> [subcommand] [flags]`)

Global Flags:
  --format=table|json|ids       Output format (default: table)

Commands:
  wc status                     Show store info, DB driver, and catalog/order counts
  wc product list               List products [--status=] [--search=] [--type=] [--limit=]
  wc product get <id>           Show a single product
  wc product create             Create a product --name=... [--price=...] [--sku=...]
                                [--type=simple|variable|digital|grouped] [--stock=...]
  wc product delete <id>        Trash a product (pass --force to permanently delete)
  wc order list                 List orders [--status=] [--search=] [--limit=]
  wc order get <id>             Show a single order
  wc order update <id>          Update an order --status=<status> [--note=...]
  wc coupon list                List coupons
  wc coupon create              Create a coupon --code=... --amount=...
                                [--type=percent|fixed_cart|fixed_product]
  wc csv export                 Export products as CSV (stdout or --file=<path>)
  wc csv import <file_path>     Import products from a Commerce CSV file
  wc tool run_cron              Run scheduled commerce maintenance tasks (JSON summary)
  wc migrate-from-wp [--dry-run] Migrate legacy PHP Commerce posts/meta into WPRS Commerce
  wc analytics                  Show revenue, orders, top products & category analytics [--date-min=] [--date-max=]
  wc currency list              List configured store currencies & exchange rates
  wc seed                       Seed the sample product catalog
  wc help                       Show this help message
"
}

fn flag_str<'a>(flags: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    flags
        .get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn flag_bool(flags: &HashMap<String, String>, args: &[String], key: &str) -> bool {
    if let Some(raw) = flags.get(key) {
        let lower = raw.trim().to_ascii_lowercase();
        return !matches!(lower.as_str(), "0" | "false" | "no");
    }
    let long = format!("--{key}");
    args.iter().any(|a| a == &long)
}

fn parse_id_arg(args: &[String], entity: &str) -> Result<i64, String> {
    let raw = args
        .first()
        .ok_or_else(|| format!("Missing required {entity} ID argument"))?;
    raw.trim()
        .parse::<i64>()
        .ok()
        .filter(|&id| id > 0)
        .ok_or_else(|| format!("Invalid {entity} ID '{raw}'"))
}

fn count_table<C: PluginHost>(
    cx: &mut C,
    table_suffix: &str,
    where_sql: &str,
) -> Result<i64, String> {
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT COUNT(*) AS cnt FROM {p}{table_suffix}{where_sql}"
    ))?;
    Ok(rows.first().and_then(|r| row_i64(r, "cnt")).unwrap_or(0))
}

fn cmd_status<C: PluginHost>(cx: &mut C, format: OutputFormat) -> Result<String, String> {
    ensure_schema(cx)?;
    let settings = load_settings(cx);
    let driver = cx.host_db_driver();
    let products = count_table(cx, "wc_products", " WHERE status != 'trash'")?;
    let orders = count_table(cx, "wc_orders", "")?;
    let coupons = count_table(cx, "wc_coupons", "")?;

    match format {
        OutputFormat::Json => {
            let payload = json!({
                "store_name": settings.store_name,
                "currency": settings.currency,
                "db_driver": driver,
                "products": products,
                "orders": orders,
                "coupons": coupons,
            });
            serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
        }
        OutputFormat::Ids => Ok(format!("{products} {orders}")),
        OutputFormat::Table => Ok(render_table(
            &["Field", "Value"],
            &[
                vec!["store_name".into(), settings.store_name],
                vec!["currency".into(), settings.currency],
                vec!["db_driver".into(), driver.into()],
                vec!["products".into(), products.to_string()],
                vec!["orders".into(), orders.to_string()],
                vec!["coupons".into(), coupons.to_string()],
            ],
        )),
    }
}

fn cmd_product<C: PluginHost>(
    cx: &mut C,
    args: &[String],
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    let Some(sub) = args.first().map(|s| s.to_ascii_lowercase()) else {
        return Err(
            "Missing product subcommand. Expected one of: list, get, create, delete".into(),
        );
    };
    let rest = &args[1..];
    match sub.as_str() {
        "list" => cmd_product_list(cx, flags, format),
        "get" => cmd_product_get(cx, rest, format),
        "create" => cmd_product_create(cx, flags, format),
        "delete" => cmd_product_delete(cx, rest, flags, format),
        other => Err(format!(
            "Unknown `wc product` subcommand '{other}'. Expected: list, get, create, delete"
        )),
    }
}

fn cmd_product_list<C: PluginHost>(
    cx: &mut C,
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    ensure_schema(cx)?;
    let settings = load_settings(cx);
    let per_page = flag_str(flags, "limit")
        .or_else(|| flag_str(flags, "per-page"))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(100);
    let page = flag_str(flags, "page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1);

    let filter = ProductFilter {
        status: flag_str(flags, "status").map(str::to_owned),
        search: flag_str(flags, "search").map(str::to_owned),
        product_type: flag_str(flags, "type").map(str::to_owned),
        category_slug: flag_str(flags, "category").map(str::to_owned),
        page,
        per_page,
        ..Default::default()
    };
    let page_res = list_products(cx, &filter)?;

    match format {
        OutputFormat::Json => {
            let site_url = cx.host_site_url();
            let cats = list_categories(cx)?;
            let items: Vec<JsonValue> = page_res
                .products
                .iter()
                .map(|p| product_to_wc_json(p, &site_url, &settings, &cats))
                .collect();
            serde_json::to_string_pretty(&items).map_err(|e| e.to_string())
        }
        OutputFormat::Ids => Ok(page_res
            .products
            .iter()
            .map(|p| p.id.to_string())
            .collect::<Vec<_>>()
            .join(" ")),
        OutputFormat::Table => {
            let rows: Vec<Vec<String>> = page_res
                .products
                .iter()
                .map(|p| {
                    let stock = if p.manage_stock {
                        format!("{} ({})", p.stock_quantity, p.stock_status)
                    } else {
                        p.stock_status.clone()
                    };
                    vec![
                        p.id.to_string(),
                        p.name.clone(),
                        p.sku.clone(),
                        p.product_type.as_str().into(),
                        p.status.clone(),
                        settings.format_price(p.active_price_cents()),
                        stock,
                    ]
                })
                .collect();
            Ok(render_table(
                &["ID", "Name", "SKU", "Type", "Status", "Price", "Stock"],
                &rows,
            ))
        }
    }
}

fn cmd_product_get<C: PluginHost>(
    cx: &mut C,
    args: &[String],
    format: OutputFormat,
) -> Result<String, String> {
    let id = parse_id_arg(args, "product")?;
    let p = get_product(cx, id)?.ok_or_else(|| format!("Product #{id} not found"))?;
    let settings = load_settings(cx);

    match format {
        OutputFormat::Json => {
            let site_url = cx.host_site_url();
            let cats = list_categories(cx)?;
            let payload = product_to_wc_json(&p, &site_url, &settings, &cats);
            serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
        }
        OutputFormat::Ids => Ok(p.id.to_string()),
        OutputFormat::Table => {
            let sale = p
                .sale_price_cents
                .map(|c| settings.format_price(c))
                .unwrap_or_else(|| "—".into());
            let stock_qty = if p.manage_stock {
                p.stock_quantity.to_string()
            } else {
                "unmanaged".into()
            };
            Ok(render_table(
                &["Field", "Value"],
                &[
                    vec!["id".into(), p.id.to_string()],
                    vec!["name".into(), p.name.clone()],
                    vec!["slug".into(), p.slug.clone()],
                    vec!["type".into(), p.product_type.as_str().into()],
                    vec!["status".into(), p.status.clone()],
                    vec!["sku".into(), p.sku.clone()],
                    vec![
                        "regular_price".into(),
                        settings.format_price(p.regular_price_cents),
                    ],
                    vec!["sale_price".into(), sale],
                    vec!["stock_status".into(), p.stock_status.clone()],
                    vec!["stock_quantity".into(), stock_qty],
                    vec!["created_at".into(), p.created_at.clone()],
                    vec!["updated_at".into(), p.updated_at.clone()],
                ],
            ))
        }
    }
}

fn cmd_product_create<C: PluginHost>(
    cx: &mut C,
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    ensure_schema(cx)?;
    let settings = load_settings(cx);
    let name = flag_str(flags, "name")
        .ok_or_else(|| "Missing required flag --name=<product name>".to_string())?
        .to_owned();

    let regular_price_cents =
        match flag_str(flags, "price").or_else(|| flag_str(flags, "regular-price")) {
            Some(raw) => parse_decimal_to_cents(raw, &settings.currency)
                .ok_or_else(|| format!("Invalid --price value '{raw}'"))?,
            None => 0,
        };
    let sale_price_cents = match flag_str(flags, "sale-price") {
        Some(raw) => Some(
            parse_decimal_to_cents(raw, &settings.currency)
                .ok_or_else(|| format!("Invalid --sale-price value '{raw}'"))?,
        ),
        None => None,
    };

    let product_type = flag_str(flags, "type")
        .map(ProductType::parse)
        .unwrap_or(ProductType::Simple);
    let status = flag_str(flags, "status").unwrap_or("publish").to_owned();
    let sku = flag_str(flags, "sku").unwrap_or("").to_owned();
    let description = flag_str(flags, "description").unwrap_or("").to_owned();
    let short_description = flag_str(flags, "short-description")
        .unwrap_or("")
        .to_owned();

    let (manage_stock, stock_quantity, stock_status) = match flag_str(flags, "stock") {
        Some(raw) => {
            let qty = raw
                .parse::<i32>()
                .map_err(|_| format!("Invalid --stock integer '{raw}'"))?;
            let st = if qty > 0 { "instock" } else { "outofstock" };
            (true, qty, st.to_owned())
        }
        None => (false, 0, "instock".to_owned()),
    };

    let created = create_product(
        cx,
        Product {
            name,
            product_type,
            status,
            sku,
            regular_price_cents,
            sale_price_cents,
            description,
            short_description,
            manage_stock,
            stock_quantity,
            stock_status,
            ..Default::default()
        },
    )?;

    match format {
        OutputFormat::Json => {
            let site_url = cx.host_site_url();
            let cats = list_categories(cx)?;
            let payload = product_to_wc_json(&created, &site_url, &settings, &cats);
            serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
        }
        OutputFormat::Ids => Ok(created.id.to_string()),
        OutputFormat::Table => Ok(format!(
            "Created product #{} '{}' (slug: {}, price: {}).",
            created.id,
            created.name,
            created.slug,
            settings.format_price(created.active_price_cents()),
        )),
    }
}

fn cmd_product_delete<C: PluginHost>(
    cx: &mut C,
    args: &[String],
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    let id = parse_id_arg(args, "product")?;
    let force = flag_bool(flags, args, "force");
    let deleted = delete_product(cx, id, force)?;
    if !deleted {
        return Err(format!("Product #{id} not found"));
    }

    match format {
        OutputFormat::Json => {
            let payload = json!({
                "id": id,
                "deleted": true,
                "force": force,
            });
            serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
        }
        OutputFormat::Ids => Ok(id.to_string()),
        OutputFormat::Table => {
            if force {
                Ok(format!("Permanently deleted product #{id}."))
            } else {
                Ok(format!("Trashed product #{id}."))
            }
        }
    }
}

fn cmd_order<C: PluginHost>(
    cx: &mut C,
    args: &[String],
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    let Some(sub) = args.first().map(|s| s.to_ascii_lowercase()) else {
        return Err("Missing order subcommand. Expected one of: list, get, update".into());
    };
    let rest = &args[1..];
    match sub.as_str() {
        "list" => cmd_order_list(cx, flags, format),
        "get" => cmd_order_get(cx, rest, format),
        "update" => cmd_order_update(cx, rest, flags, format),
        other => Err(format!(
            "Unknown `wc order` subcommand '{other}'. Expected: list, get, update"
        )),
    }
}

fn cmd_order_list<C: PluginHost>(
    cx: &mut C,
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    ensure_schema(cx)?;
    let settings = load_settings(cx);
    let per_page = flag_str(flags, "limit")
        .or_else(|| flag_str(flags, "per-page"))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(100);
    let page = flag_str(flags, "page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1);

    let filter = OrderFilter {
        status: flag_str(flags, "status").map(str::to_owned),
        search: flag_str(flags, "search").map(str::to_owned),
        customer_email: flag_str(flags, "email").map(str::to_owned),
        page,
        per_page,
        ..Default::default()
    };
    let page_res = list_orders(cx, &filter)?;

    match format {
        OutputFormat::Json => {
            let items: Vec<JsonValue> = page_res
                .orders
                .iter()
                .map(|o| order_to_wc_json(o, &settings))
                .collect();
            serde_json::to_string_pretty(&items).map_err(|e| e.to_string())
        }
        OutputFormat::Ids => Ok(page_res
            .orders
            .iter()
            .map(|o| o.id.to_string())
            .collect::<Vec<_>>()
            .join(" ")),
        OutputFormat::Table => {
            let rows: Vec<Vec<String>> = page_res
                .orders
                .iter()
                .map(|o| {
                    vec![
                        o.id.to_string(),
                        o.order_number.clone(),
                        o.status.clone(),
                        o.customer_email.clone(),
                        settings.format_price(o.total_cents),
                        o.payment_method.clone(),
                        o.created_at.clone(),
                    ]
                })
                .collect();
            Ok(render_table(
                &[
                    "ID", "Number", "Status", "Customer", "Total", "Payment", "Date",
                ],
                &rows,
            ))
        }
    }
}

fn cmd_order_get<C: PluginHost>(
    cx: &mut C,
    args: &[String],
    format: OutputFormat,
) -> Result<String, String> {
    let id = parse_id_arg(args, "order")?;
    let order = get_order(cx, id)?.ok_or_else(|| format!("Order #{id} not found"))?;
    let settings = load_settings(cx);

    match format {
        OutputFormat::Json => {
            let payload = order_to_wc_json(&order, &settings);
            serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
        }
        OutputFormat::Ids => Ok(order.id.to_string()),
        OutputFormat::Table => {
            let items_summary = if order.items.is_empty() {
                "—".into()
            } else {
                order
                    .items
                    .iter()
                    .map(|i| format!("{} x{}", i.name, i.quantity))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            Ok(render_table(
                &["Field", "Value"],
                &[
                    vec!["id".into(), order.id.to_string()],
                    vec!["order_number".into(), order.order_number.clone()],
                    vec!["status".into(), order.status.clone()],
                    vec!["customer_email".into(), order.customer_email.clone()],
                    vec!["payment_method".into(), order.payment_method.clone()],
                    vec![
                        "subtotal".into(),
                        settings.format_price(order.subtotal_cents),
                    ],
                    vec![
                        "discount".into(),
                        settings.format_price(order.discount_total_cents),
                    ],
                    vec![
                        "shipping".into(),
                        settings.format_price(order.shipping_total_cents),
                    ],
                    vec!["tax".into(), settings.format_price(order.tax_total_cents)],
                    vec!["total".into(), settings.format_price(order.total_cents)],
                    vec!["items".into(), items_summary],
                    vec!["created_at".into(), order.created_at.clone()],
                ],
            ))
        }
    }
}

fn cmd_order_update<C: PluginHost>(
    cx: &mut C,
    args: &[String],
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    let id = parse_id_arg(args, "order")?;
    let status = flag_str(flags, "status")
        .ok_or_else(|| "Missing required flag --status=<status>".to_string())?;
    let note = flag_str(flags, "note");
    let updated = update_order_status(cx, id, status, note, "WP-CLI")?;
    let settings = load_settings(cx);

    match format {
        OutputFormat::Json => {
            let payload = order_to_wc_json(&updated, &settings);
            serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
        }
        OutputFormat::Ids => Ok(updated.id.to_string()),
        OutputFormat::Table => Ok(format!(
            "Updated order #{} ({}) status to '{}'.",
            updated.id, updated.order_number, updated.status
        )),
    }
}

fn cmd_coupon<C: PluginHost>(
    cx: &mut C,
    args: &[String],
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    let Some(sub) = args.first().map(|s| s.to_ascii_lowercase()) else {
        return Err("Missing coupon subcommand. Expected one of: list, create".into());
    };
    match sub.as_str() {
        "list" => cmd_coupon_list(cx, format),
        "create" => cmd_coupon_create(cx, flags, format),
        other => Err(format!(
            "Unknown `wc coupon` subcommand '{other}'. Expected: list, create"
        )),
    }
}

fn cmd_coupon_list<C: PluginHost>(cx: &mut C, format: OutputFormat) -> Result<String, String> {
    let settings = load_settings(cx);
    let coupons = list_coupons(cx)?;

    match format {
        OutputFormat::Json => {
            let items: Vec<JsonValue> = coupons
                .iter()
                .map(|c| coupon_to_wc_json(c, &settings))
                .collect();
            serde_json::to_string_pretty(&items).map_err(|e| e.to_string())
        }
        OutputFormat::Ids => Ok(coupons
            .iter()
            .map(|c| c.id.to_string())
            .collect::<Vec<_>>()
            .join(" ")),
        OutputFormat::Table => {
            let rows: Vec<Vec<String>> = coupons
                .iter()
                .map(|c| {
                    let amt = match c.discount_type {
                        DiscountType::Percent => format!("{}%", bps_to_percent_str(c.amount)),
                        _ => settings.format_price(c.amount),
                    };
                    let usage = if c.usage_limit > 0 {
                        format!("{}/{}", c.usage_count, c.usage_limit)
                    } else {
                        c.usage_count.to_string()
                    };
                    vec![
                        c.id.to_string(),
                        c.code.clone(),
                        c.discount_type.as_str().into(),
                        amt,
                        usage,
                        if c.expires_at.is_empty() {
                            "—".into()
                        } else {
                            c.expires_at.clone()
                        },
                        c.status.clone(),
                    ]
                })
                .collect();
            Ok(render_table(
                &["ID", "Code", "Type", "Amount", "Usage", "Expires", "Status"],
                &rows,
            ))
        }
    }
}

fn cmd_coupon_create<C: PluginHost>(
    cx: &mut C,
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    let settings = load_settings(cx);
    let code = flag_str(flags, "code")
        .ok_or_else(|| "Missing required flag --code=<coupon code>".to_string())?
        .to_owned();
    let amount_raw = flag_str(flags, "amount")
        .ok_or_else(|| "Missing required flag --amount=<discount amount>".to_string())?;
    let discount_type = flag_str(flags, "type")
        .map(DiscountType::parse)
        .unwrap_or(DiscountType::Percent);

    let amount = match discount_type {
        DiscountType::Percent => parse_percent_to_bps(amount_raw)
            .ok_or_else(|| format!("Invalid percentage --amount '{amount_raw}'"))?,
        DiscountType::FixedCart | DiscountType::FixedProduct => {
            parse_decimal_to_cents(amount_raw, &settings.currency)
                .ok_or_else(|| format!("Invalid currency --amount '{amount_raw}'"))?
        }
    };

    let minimum_amount_cents = match flag_str(flags, "min-spend") {
        Some(raw) => parse_decimal_to_cents(raw, &settings.currency)
            .ok_or_else(|| format!("Invalid --min-spend '{raw}'"))?,
        None => 0,
    };
    let usage_limit = match flag_str(flags, "usage-limit") {
        Some(raw) => raw
            .parse::<i32>()
            .map_err(|_| format!("Invalid --usage-limit '{raw}'"))?,
        None => 0,
    };

    let created = create_coupon(
        cx,
        Coupon {
            code,
            discount_type,
            amount,
            description: flag_str(flags, "description").unwrap_or("").to_owned(),
            minimum_amount_cents,
            usage_limit,
            expires_at: flag_str(flags, "expires").unwrap_or("").to_owned(),
            ..Default::default()
        },
    )?;

    match format {
        OutputFormat::Json => {
            let payload = coupon_to_wc_json(&created, &settings);
            serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
        }
        OutputFormat::Ids => Ok(created.id.to_string()),
        OutputFormat::Table => {
            let amt_label = match created.discount_type {
                DiscountType::Percent => format!("{}%", bps_to_percent_str(created.amount)),
                _ => settings.format_price(created.amount),
            };
            Ok(format!(
                "Created coupon #{} '{}' ({}, {}).",
                created.id,
                created.code,
                created.discount_type.as_str(),
                amt_label
            ))
        }
    }
}

fn cmd_csv<C: PluginHost>(
    cx: &mut C,
    args: &[String],
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    let Some(sub) = args.first().map(|s| s.to_ascii_lowercase()) else {
        return Err("Missing csv subcommand. Expected one of: export, import".into());
    };
    let rest = &args[1..];
    match sub.as_str() {
        "export" => {
            let bytes = export_products_csv(cx)?;
            if let Some(path) = flag_str(flags, "file") {
                std::fs::write(path, &bytes)
                    .map_err(|e| format!("Failed to write CSV to '{path}': {e}"))?;
                match format {
                    OutputFormat::Json => {
                        let payload = json!({
                            "file": path,
                            "bytes": bytes.len(),
                        });
                        serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
                    }
                    OutputFormat::Ids => Ok(bytes.len().to_string()),
                    OutputFormat::Table => Ok(format!("Exported {} bytes to {path}.", bytes.len())),
                }
            } else {
                String::from_utf8(bytes).map_err(|e| e.to_string())
            }
        }
        "import" => {
            let path = rest
                .first()
                .map(String::as_str)
                .or_else(|| flag_str(flags, "file"))
                .ok_or_else(|| "Missing required CSV <file_path> argument".to_string())?;
            let csv_text = std::fs::read_to_string(path)
                .map_err(|e| format!("Failed to read CSV file '{path}': {e}"))?;
            let update_existing = !matches!(
                flag_str(flags, "update-existing")
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("0" | "false" | "no")
            );
            let report = import_products_csv(cx, &csv_text, update_existing)?;
            match format {
                OutputFormat::Json => {
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())
                }
                OutputFormat::Ids => Ok(format!("{} {}", report.created, report.updated)),
                OutputFormat::Table => {
                    let mut out = render_table(
                        &["Metric", "Count"],
                        &[
                            vec!["created".into(), report.created.to_string()],
                            vec!["updated".into(), report.updated.to_string()],
                            vec!["skipped".into(), report.skipped.to_string()],
                            vec!["errors".into(), report.errors.len().to_string()],
                        ],
                    );
                    for err in &report.errors {
                        let _ = writeln!(out, "Error: {err}");
                    }
                    Ok(out)
                }
            }
        }
        other => Err(format!(
            "Unknown `wc csv` subcommand '{other}'. Expected: export, import"
        )),
    }
}

fn cmd_tool<C: PluginHost>(cx: &mut C, args: &[String]) -> Result<String, String> {
    let Some(sub) = args.first().map(|s| s.to_ascii_lowercase()) else {
        return Err("Missing tool subcommand. Expected: run_cron".into());
    };
    match sub.as_str() {
        "run_cron" | "run-cron" => {
            let report = crate::automation::run_scheduled_tasks(cx)?;
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())
        }
        other => Err(format!(
            "Unknown `wc tool` subcommand '{other}'. Expected: run_cron"
        )),
    }
}

fn cmd_migrate<C: PluginHost>(
    cx: &mut C,
    args: &[String],
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    let dry_run = flag_bool(flags, args, "dry-run") || flag_bool(flags, args, "dry_run");
    let rep = crate::migrate::migrate_from_php_woocommerce(cx, dry_run)?;
    match format {
        OutputFormat::Json => serde_json::to_string_pretty(&rep).map_err(|e| e.to_string()),
        OutputFormat::Ids => Ok(format!(
            "{} {} {} {}",
            rep.products_imported,
            rep.variations_imported,
            rep.coupons_imported,
            rep.orders_imported
        )),
        OutputFormat::Table => Ok(render_table(
            &["Entity", "Count"],
            &[
                vec!["dry_run".into(), rep.dry_run.to_string()],
                vec!["categories".into(), rep.categories_imported.to_string()],
                vec!["tags".into(), rep.tags_imported.to_string()],
                vec!["products".into(), rep.products_imported.to_string()],
                vec!["variations".into(), rep.variations_imported.to_string()],
                vec!["coupons".into(), rep.coupons_imported.to_string()],
                vec!["orders".into(), rep.orders_imported.to_string()],
                vec!["skipped".into(), rep.skipped.to_string()],
            ],
        )),
    }
}

fn cmd_analytics<C: PluginHost>(
    cx: &mut C,
    flags: &HashMap<String, String>,
    format: OutputFormat,
) -> Result<String, String> {
    let settings = load_settings(cx);
    let dmin = flag_str(flags, "date-min").or_else(|| flag_str(flags, "date_min"));
    let dmax = flag_str(flags, "date-max").or_else(|| flag_str(flags, "date_max"));
    let dash = crate::analytics::compute_analytics(cx, dmin, dmax)?;
    match format {
        OutputFormat::Json => serde_json::to_string_pretty(&dash).map_err(|e| e.to_string()),
        OutputFormat::Ids => Ok(format!("{} {}", dash.total_orders, dash.gross_sales_cents)),
        OutputFormat::Table => Ok(render_table(
            &["Metric", "Value"],
            &[
                vec![
                    "gross_sales".into(),
                    settings.format_price(dash.gross_sales_cents),
                ],
                vec![
                    "net_sales".into(),
                    settings.format_price(dash.net_sales_cents),
                ],
                vec!["total_orders".into(), dash.total_orders.to_string()],
                vec![
                    "avg_order_value".into(),
                    settings.format_price(dash.avg_order_value_cents),
                ],
                vec!["total_items".into(), dash.total_items.to_string()],
                vec![
                    "total_tax".into(),
                    settings.format_price(dash.total_tax_cents),
                ],
                vec![
                    "total_shipping".into(),
                    settings.format_price(dash.total_shipping_cents),
                ],
                vec![
                    "total_refunds".into(),
                    settings.format_price(dash.total_refunds_cents),
                ],
            ],
        )),
    }
}

fn cmd_currency<C: PluginHost>(
    cx: &mut C,
    args: &[String],
    format: OutputFormat,
) -> Result<String, String> {
    let sub = args
        .first()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "list".into());
    if sub != "list" {
        return Err(format!(
            "Unknown `wc currency` subcommand '{sub}'. Expected: list"
        ));
    }
    let list = crate::currencies::list_currencies(cx)?;
    match format {
        OutputFormat::Json => serde_json::to_string_pretty(
            &list
                .iter()
                .map(crate::currencies::currency_to_wc_json)
                .collect::<Vec<_>>(),
        )
        .map_err(|e| e.to_string()),
        OutputFormat::Ids => Ok(list
            .iter()
            .map(|c| c.code.as_str())
            .collect::<Vec<_>>()
            .join(" ")),
        OutputFormat::Table => {
            let rows: Vec<Vec<String>> = list
                .iter()
                .map(|c| {
                    vec![
                        c.code.clone(),
                        c.symbol.clone(),
                        c.name.clone(),
                        format!("{:.4}", c.rate_x10000 as f64 / 10_000.0),
                        if c.enabled { "yes" } else { "no" }.into(),
                    ]
                })
                .collect();
            Ok(render_table(
                &["Code", "Symbol", "Name", "Rate", "Enabled"],
                &rows,
            ))
        }
    }
}

fn cmd_seed<C: PluginHost>(cx: &mut C, format: OutputFormat) -> Result<String, String> {
    let count = seed_sample_catalog(cx)?;
    match format {
        OutputFormat::Json => {
            let payload = json!({ "seeded_products": count });
            serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
        }
        OutputFormat::Ids => Ok(count.to_string()),
        OutputFormat::Table => {
            if count == 0 {
                Ok("Catalog already contains products; skipped seeding.".into())
            } else {
                Ok(format!("Seeded {count} sample products."))
            }
        }
    }
}

/// Format headers and rows into a clean fixed-width ASCII table.
fn render_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (idx, cell) in row.iter().enumerate() {
            if let Some(w) = widths.get_mut(idx) {
                *w = (*w).max(cell.chars().count());
            }
        }
    }

    let mut out = String::new();
    write_table_row(&mut out, &widths, headers.iter().copied());
    for (idx, width) in widths.iter().enumerate() {
        if idx > 0 {
            out.push_str("-+-");
        }
        for _ in 0..*width {
            out.push('-');
        }
    }
    out.push('\n');
    for row in rows {
        write_table_row(&mut out, &widths, row.iter().map(String::as_str));
    }
    out
}

fn write_table_row<'a>(out: &mut String, widths: &[usize], cells: impl Iterator<Item = &'a str>) {
    for (idx, (cell, width)) in cells.zip(widths.iter()).enumerate() {
        if idx > 0 {
            out.push_str(" | ");
        }
        out.push_str(cell);
        let len = cell.chars().count();
        for _ in len..*width {
            out.push(' ');
        }
    }
    out.push('\n');
}
