//! Classic WP-Admin Products screens (`Products List`, `Add New Product`, `Edit Product`,
//! `CSV Import/Export`) matching WooCommerce 11.3.1 DOM structure, CSS classes, form field names,
//! tabbed Product Data metabox, Quick/Bulk Edit, and sidebar metaboxes 1:1.

use crate::catalog::{
    DownloadFile, Product, ProductAttribute, ProductFilter, ProductQuickPatch, ProductType,
    ProductVariation, create_product, create_variation, delete_product, delete_variation,
    duplicate_product, generate_variations_from_attributes, get_product, list_categories,
    list_products, list_variations, quick_update_product, set_product_categories, slugify,
    update_product,
};
use crate::csv_io::{export_products_csv, import_products_csv};
use crate::money::{cents_to_decimal_str, parse_decimal_to_cents};
use crate::schema::ensure_schema;
use crate::settings::{CommerceSettings, load_settings};
use crate::storefront::esc;
use crate::tags_attrs::{
    ProductTag, create_tag, get_product_relations, get_product_tags, list_attributes,
    list_shipping_classes, list_tags, set_product_relations, set_product_tags,
};
use crate::wc_settings_js::{ClassicScreenKind, classic_admin_head_and_footer, wc_11_chrome_bar};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use wprs_php::{Key, Value as PhpValue};
use wprs_sdk::{AdminPageRequest, AdminPageResponse, PluginHost};

const ADMIN_NONCE_ACTION: &str = "wprs_commerce_admin";
const PLACEHOLDER_IMG: &str = "/wp-content/plugins/wprs-commerce/assets/images/placeholder.webp";
const INFO_ICON_URL: &str = "/wp-content/plugins/wprs-commerce/assets/images/icons/info.svg";
const OPTION_BRANDS: &str = "wprs_wc_brands";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredBrand {
    id: i64,
    name: String,
    slug: String,
    parent_id: i64,
    description: String,
    image_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProductCustomField {
    id: i64,
    key: String,
    value: String,
}

fn check_admin_access<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> Result<(), AdminPageResponse> {
    if !crate::roles::can_manage_commerce(cx) {
        return Err(AdminPageResponse::Error {
            status: 403,
            message: "Sorry, you are not allowed to manage Commerce products.".into(),
        });
    }
    if let Err(e) = ensure_schema(cx) {
        return Err(AdminPageResponse::Error {
            status: 500,
            message: format!("Commerce database error: {e}"),
        });
    }
    if req.is_post() {
        let sent = req
            .post_str("wprs_commerce_nonce")
            .or_else(|| req.post_str("_wpnonce"))
            .unwrap_or_default();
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

fn post_str_list(req: &AdminPageRequest, name: &str) -> Vec<String> {
    match req.post.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(PhpValue::Array(arr)) => arr
            .iter()
            .filter_map(|(_, v)| match v {
                PhpValue::String(b) => Some(String::from_utf8_lossy(b).into_owned()),
                PhpValue::Int(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        Some(PhpValue::String(b)) => vec![String::from_utf8_lossy(b).into_owned()],
        _ => Vec::new(),
    }
}

fn post_i64_list(req: &AdminPageRequest, name: &str) -> Vec<i64> {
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
            ids
        }
        Some(PhpValue::Int(n)) if *n > 0 => vec![*n],
        Some(PhpValue::String(b)) => String::from_utf8_lossy(b)
            .split(',')
            .filter_map(|p| p.trim().parse::<i64>().ok())
            .filter(|&id| id > 0)
            .collect(),
        _ => Vec::new(),
    }
}

fn post_tax_input_ids(req: &AdminPageRequest, taxonomy: &str) -> Vec<i64> {
    // Support both nested `tax_input[product_cat][]` and flat `category_ids[]`
    if let Some(PhpValue::Array(tax_map)) = req.post.get(&Key::from_bytes(b"tax_input".to_vec()))
        && let Some(PhpValue::Array(arr)) =
            tax_map.get(&Key::from_bytes(taxonomy.as_bytes().to_vec()))
    {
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
        return ids;
    }
    post_i64_list(req, &format!("tax_input[{taxonomy}]"))
}

fn post_tax_input_text(req: &AdminPageRequest, taxonomy: &str) -> String {
    if let Some(PhpValue::Array(tax_map)) = req.post.get(&Key::from_bytes(b"tax_input".to_vec()))
        && let Some(PhpValue::String(b)) =
            tax_map.get(&Key::from_bytes(taxonomy.as_bytes().to_vec()))
    {
        return String::from_utf8_lossy(b).into_owned();
    }
    req.post_str(&format!("tax_input[{taxonomy}]"))
        .unwrap_or_default()
}

fn load_brands<C: PluginHost>(cx: &mut C) -> Vec<StoredBrand> {
    wprs_sdk::options::get_option_as::<_, String>(cx, OPTION_BRANDS)
        .and_then(|raw| serde_json::from_str::<Vec<StoredBrand>>(&raw).ok())
        .unwrap_or_default()
}

fn load_product_brand_ids<C: PluginHost>(cx: &mut C, product_id: i64) -> Vec<i64> {
    if product_id <= 0 {
        return Vec::new();
    }
    let key = format!("wprs_wc_product_brands_{product_id}");
    wprs_sdk::options::get_option_as::<_, String>(cx, &key)
        .and_then(|raw| serde_json::from_str::<Vec<i64>>(&raw).ok())
        .unwrap_or_default()
}

fn save_product_brand_ids<C: PluginHost>(cx: &mut C, product_id: i64, ids: &[i64]) {
    if product_id <= 0 {
        return;
    }
    let key = format!("wprs_wc_product_brands_{product_id}");
    if let Ok(json) = serde_json::to_string(ids) {
        let _ = wprs_sdk::options::update_option(cx, &key, json);
    }
}

fn load_product_gtin<C: PluginHost>(cx: &mut C, product_id: i64) -> String {
    if product_id <= 0 {
        return String::new();
    }
    wprs_sdk::options::get_option_as::<_, String>(cx, &format!("wprs_wc_product_gtin_{product_id}"))
        .unwrap_or_default()
}

fn save_product_gtin<C: PluginHost>(cx: &mut C, product_id: i64, gtin: &str) {
    if product_id <= 0 {
        return;
    }
    let _ = wprs_sdk::options::update_option(
        cx,
        &format!("wprs_wc_product_gtin_{product_id}"),
        gtin.trim().to_owned(),
    );
}

fn load_product_custom_fields<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
) -> Vec<ProductCustomField> {
    if product_id <= 0 {
        return Vec::new();
    }
    wprs_sdk::options::get_option_as::<_, String>(cx, &format!("wprs_wc_product_meta_{product_id}"))
        .and_then(|raw| serde_json::from_str::<Vec<ProductCustomField>>(&raw).ok())
        .unwrap_or_default()
}

fn save_product_custom_fields<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    fields: &[ProductCustomField],
) {
    if product_id <= 0 {
        return;
    }
    if let Ok(json) = serde_json::to_string(fields) {
        let _ = wprs_sdk::options::update_option(
            cx,
            &format!("wprs_wc_product_meta_{product_id}"),
            json,
        );
    }
}

fn render_postbox(
    id: &str,
    title_html: &str,
    aria_label: &str,
    extra_class: &str,
    inside_html: &str,
) -> String {
    format!(
        r##"<div id="{id}" class="postbox {extra_class}" role="region" aria-label="{aria}">
<div class="postbox-header"><h2 class="hndle" id="{id}-title">{title_html}</h2>
<div class="handle-actions hide-if-no-js">
<button type="button" class="handle-order-higher" aria-disabled="false" aria-describedby="{id}-title"><span class="screen-reader-text">Move up</span><span class="order-higher-indicator" aria-hidden="true"></span></button>
<button type="button" class="handle-order-lower" aria-disabled="false" aria-describedby="{id}-title"><span class="screen-reader-text">Move down</span><span class="order-lower-indicator" aria-hidden="true"></span></button>
<button type="button" class="handlediv" aria-expanded="true" aria-describedby="{id}-title"><span class="screen-reader-text">Toggle panel: {aria}</span><span class="toggle-indicator" aria-hidden="true"></span></button>
</div></div><div class="inside">{inside_html}</div>
</div>"##,
        id = esc(id),
        extra_class = esc(extra_class),
        aria = esc(aria_label),
    )
}

fn notice_banner(notice: Option<&(bool, String)>) -> String {
    let Some((ok, msg)) = notice else {
        return String::new();
    };
    let cls = if *ok {
        "notice notice-success is-dismissible"
    } else {
        "notice notice-error is-dismissible"
    };
    format!(
        r##"<div id="message" class="{cls}"><p>{}</p></div>"##,
        esc(msg)
    )
}

fn format_product_price_html(p: &Product, settings: &CommerceSettings) -> String {
    if p.regular_price_cents == 0 && p.sale_price_cents.is_none() {
        return r##"<span class="na">&ndash;</span>"##.to_owned();
    }
    if let Some(sale) = p.sale_price_cents
        && sale >= 0
        && sale < p.regular_price_cents
    {
        return format!(
            r##"<del aria-hidden="true"><span class="woocommerce-Price-amount amount">{}</span></del> <ins aria-hidden="true"><span class="woocommerce-Price-amount amount">{}</span></ins>"##,
            esc(&settings.format_price(p.regular_price_cents)),
            esc(&settings.format_price(sale)),
        );
    }
    format!(
        r##"<span class="woocommerce-Price-amount amount">{}</span>"##,
        esc(&settings.format_price(p.regular_price_cents))
    )
}

fn format_product_date_cell(status: &str, raw: &str) -> String {
    let label = match status {
        "publish" => "Published",
        "draft" => "Draft",
        "pending" => "Pending",
        "private" => "Private",
        "trash" => "Trash",
        _ => "Last Modified",
    };
    // `WP_Posts_List_Table::column_date()`: `Y/m/d \a\t g:i a`.
    let t = raw.trim().replace('T', " ");
    let date_fmt =
        match chrono::NaiveDateTime::parse_from_str(t.get(..19).unwrap_or(&t), "%Y-%m-%d %H:%M:%S")
        {
            Ok(dt) => format!("{} at {}", dt.format("%Y/%m/%d"), dt.format("%-I:%M %P")),
            Err(_) if t.len() >= 16 => format!("{} at {}", t[..10].replace('-', "/"), &t[11..16]),
            Err(_) => t.replace('-', "/"),
        };
    format!("{label}<br />{}", esc(&date_fmt))
}

/// Main entrypoint for WooCommerce 11.3.1 Products List & Edit Product (`page=wc-products` / `edit.php?post_type=product`).
pub fn handle_wc_products<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let action = req.get_str("action").unwrap_or_default();
    let product_id = req
        .get_str("id")
        .or_else(|| req.get_str("post"))
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);

    if action == "export" || req.get_str("export").as_deref() == Some("csv") {
        let bytes = export_products_csv(cx).unwrap_or_default();
        return AdminPageResponse::Download {
            content_type: "text/csv; charset=utf-8".into(),
            filename: "wc-product-export.csv".into(),
            body: bytes,
        };
    }

    if action == "import" {
        return handle_product_import_screen(cx, req, &settings);
    }

    if action == "duplicate_product" && product_id > 0 {
        let sent = req.get_str("_wpnonce").unwrap_or_default();
        if !cx.host_verify_nonce(&sent, &format!("duplicate-product_{product_id}")) {
            return AdminPageResponse::Error {
                status: 403,
                message: "Security check failed (invalid nonce). Please refresh and try again."
                    .into(),
            };
        }
        if let Ok(dup) = duplicate_product(cx, product_id) {
            return AdminPageResponse::Redirect(format!(
                "/wp-admin/admin.php?page=wc-products&action=edit&id={}&duplicated=1",
                dup.id
            ));
        }
        return AdminPageResponse::Redirect("/wp-admin/admin.php?page=wc-products".into());
    }

    if (action == "trash" || action == "delete") && product_id > 0 {
        let sent = req.get_str("_wpnonce").unwrap_or_default();
        if !cx.host_verify_nonce(&sent, &format!("{action}-product_{product_id}")) {
            return AdminPageResponse::Error {
                status: 403,
                message: "Security check failed (invalid nonce). Please refresh and try again."
                    .into(),
            };
        }
        let _ = delete_product(cx, product_id, action == "delete");
        return AdminPageResponse::Redirect(
            "/wp-admin/admin.php?page=wc-products&trashed=1".into(),
        );
    }

    if action == "new" {
        return handle_product_edit_screen(cx, req, &settings, true, 0);
    }
    if (action == "edit" && product_id > 0) || product_id > 0 {
        return handle_product_edit_screen(cx, req, &settings, false, product_id);
    }

    handle_products_list_screen(cx, req, &settings)
}

/// Main entrypoint for WooCommerce 11.3.1 Add New Product (`page=wc-product-new` / `post-new.php?post_type=product`).
pub fn handle_wc_product_new<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> AdminPageResponse {
    if let Err(resp) = check_admin_access(cx, req) {
        return resp;
    }
    let settings = load_settings(cx);
    let edit_id = req
        .get_str("id")
        .or_else(|| req.get_str("post"))
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    handle_product_edit_screen(cx, req, &settings, edit_id == 0, edit_id)
}

fn handle_product_import_screen<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    settings: &CommerceSettings,
) -> AdminPageResponse {
    let mut notice: Option<(bool, String)> = None;
    if req.is_post() {
        let csv_text = req.post_str("csv_data").unwrap_or_default();
        let update_existing = req.post_str("update_existing").is_some();
        if csv_text.trim().is_empty() {
            notice = Some((false, "Please paste CSV rows to import.".into()));
        } else {
            match import_products_csv(cx, &csv_text, update_existing) {
                Ok(rep) => {
                    notice = Some((
                        true,
                        format!(
                            "Import complete: {} created, {} updated, {} skipped.",
                            rep.created, rep.updated, rep.skipped
                        ),
                    ));
                }
                Err(e) => notice = Some((false, e)),
            }
        }
    }

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let (head_html, footer_html) =
        classic_admin_head_and_footer(cx, settings, ClassicScreenKind::ProductsList);
    let mut html = String::with_capacity(4096);
    html.push_str(&wc_11_chrome_bar("Import Products"));
    html.push_str(r##"<div class="wrap woocommerce">"##);
    html.push_str(r##"<h1 class="wp-heading-inline">Import Products</h1>"##);
    html.push_str(r##" <a href="/wp-admin/admin.php?page=wc-products" class="page-title-action">Back to Products</a>"##);
    html.push_str(r##"<hr class="wp-header-end">"##);
    html.push_str(&notice_banner(notice.as_ref()));
    let _ = write!(
        html,
        r##"<form method="post" action="/wp-admin/admin.php?page=wc-products&amp;action=import" class="wc-progress-form-content">
<input type="hidden" name="_wpnonce" value="{n}" />
<input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<table class="form-table">
<tr><th scope="row"><label for="csv_data">CSV content</label></th>
<td><textarea id="csv_data" name="csv_data" rows="12" class="large-text code" placeholder="name,sku,regular_price,sale_price,stock_quantity,description"></textarea>
<p class="description">Paste Commerce product CSV data including the header row.</p></td></tr>
<tr><th scope="row">Update existing products</th>
<td><label><input type="checkbox" name="update_existing" value="1" checked="checked" /> Existing products that match by SKU will be updated.</label></td></tr>
</table>
<p class="submit"><button type="submit" class="button button-primary">Run the importer</button></p>
</form></div>"##,
        n = esc(&nonce),
    );

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "post-type-product".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

fn handle_products_list_screen<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    settings: &CommerceSettings,
) -> AdminPageResponse {
    let mut notice: Option<(bool, String)> = None;
    if req.get_str("trashed").as_deref() == Some("1") {
        notice = Some((true, "Product moved to the Trash.".into()));
    } else if let Some(n) = req.get_str("bulk_updated") {
        notice = Some((true, format!("{n} product(s) updated.")));
    } else if req.get_str("updated").as_deref() == Some("1") {
        notice = Some((true, "Product(s) updated.".into()));
    }

    if req.is_post() {
        let op = req.post_str("op").unwrap_or_default();
        if op == "quick_edit" {
            let pid = req
                .post_str("product_id")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            if pid > 0 {
                let patch = ProductQuickPatch {
                    name: req.post_str("post_title").filter(|s| !s.trim().is_empty()),
                    slug: req.post_str("post_name").filter(|s| !s.trim().is_empty()),
                    sku: req.post_str("_sku"),
                    status: req.post_str("_status").filter(|s| !s.is_empty()),
                    regular_price_cents: req
                        .post_str("_regular_price")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency)),
                    sale_price_cents: req.post_str("_sale_price").map(|s| {
                        if s.trim().is_empty() {
                            None
                        } else {
                            parse_decimal_to_cents(&s, &settings.currency)
                        }
                    }),
                    manage_stock: Some(req.post_str("_manage_stock").is_some()),
                    stock_quantity: req
                        .post_str("_stock")
                        .and_then(|s| s.trim().parse::<i32>().ok()),
                    stock_status: req.post_str("_stock_status").filter(|s| !s.is_empty()),
                    featured: Some(req.post_str("_featured").is_some()),
                    catalog_visibility: req.post_str("_visibility").filter(|s| !s.is_empty()),
                    tax_class: None,
                    shipping_class: None,
                };
                match quick_update_product(cx, pid, &patch) {
                    Ok(_) => {
                        return AdminPageResponse::Redirect(
                            "/wp-admin/admin.php?page=wc-products&updated=1".into(),
                        );
                    }
                    Err(e) => notice = Some((false, e)),
                }
            }
        } else if op == "toggle_featured" {
            let pid = req
                .post_str("product_id")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            if let Ok(Some(p)) = get_product(cx, pid) {
                let patch = ProductQuickPatch {
                    name: None,
                    slug: None,
                    sku: None,
                    status: None,
                    regular_price_cents: None,
                    sale_price_cents: None,
                    manage_stock: None,
                    stock_quantity: None,
                    stock_status: None,
                    featured: Some(!p.featured),
                    catalog_visibility: None,
                    tax_class: None,
                    shipping_class: None,
                };
                let _ = quick_update_product(cx, pid, &patch);
                return AdminPageResponse::Redirect(
                    "/wp-admin/admin.php?page=wc-products&updated=1".into(),
                );
            }
        } else if op == "bulk_edit" {
            let mut ids = post_i64_list(req, "post");
            if ids.is_empty() {
                ids = req
                    .post_str("bulk_product_ids")
                    .unwrap_or_default()
                    .split(',')
                    .filter_map(|s| s.trim().parse::<i64>().ok())
                    .filter(|&id| id > 0)
                    .collect();
            }
            let bulk_status = req
                .post_str("_status")
                .filter(|s| !s.is_empty() && s != "-1");
            let bulk_stock_status = req
                .post_str("_stock_status")
                .filter(|s| !s.is_empty() && s != "-1");
            let bulk_vis = req
                .post_str("_visibility")
                .filter(|s| !s.is_empty() && s != "-1");
            let bulk_featured = match req.post_str("_featured").as_deref() {
                Some("yes") => Some(true),
                Some("no") => Some(false),
                _ => None,
            };
            let bulk_manage_stock = match req.post_str("_manage_stock").as_deref() {
                Some("yes") => Some(true),
                Some("no") => Some(false),
                _ => None,
            };
            let bulk_ship_class = req
                .post_str("_shipping_class")
                .filter(|s| !s.is_empty() && s != "-1");
            let price_op = req.post_str("change_regular_price").unwrap_or_default();
            let price_val_str = req.post_str("_regular_price").unwrap_or_default();
            let sale_op = req.post_str("change_sale_price").unwrap_or_default();
            let sale_val_str = req.post_str("_sale_price").unwrap_or_default();
            let stock_op = req.post_str("change_stock").unwrap_or_default();
            let stock_val = req
                .post_str("_stock")
                .and_then(|s| s.trim().parse::<i32>().ok());

            let adjust_price = |cur: i64, mode: &str, raw: &str| -> Option<i64> {
                let raw = raw.trim();
                if mode.is_empty() || mode == "0" || raw.is_empty() {
                    return None;
                }
                let is_pct = raw.ends_with('%');
                let num_str = raw.trim_end_matches('%').trim();
                match mode {
                    "1" => parse_decimal_to_cents(num_str, &settings.currency),
                    "2" => {
                        if is_pct {
                            let pct: f64 = num_str.parse().ok()?;
                            Some(((cur as f64) * (1.0 + pct / 100.0)).round().max(0.0) as i64)
                        } else {
                            let delta = parse_decimal_to_cents(num_str, &settings.currency)?;
                            Some(cur.saturating_add(delta).max(0))
                        }
                    }
                    "3" => {
                        if is_pct {
                            let pct: f64 = num_str.parse().ok()?;
                            Some(((cur as f64) * (1.0 - pct / 100.0)).round().max(0.0) as i64)
                        } else {
                            let delta = parse_decimal_to_cents(num_str, &settings.currency)?;
                            Some(cur.saturating_sub(delta).max(0))
                        }
                    }
                    _ => None,
                }
            };

            let mut updated_count = 0usize;
            for pid in ids {
                let Ok(Some(existing)) = get_product(cx, pid) else {
                    continue;
                };
                let new_reg = adjust_price(existing.regular_price_cents, &price_op, &price_val_str);
                let new_sale = if sale_op == "clear" {
                    Some(None)
                } else if sale_op == "4" {
                    // Decrease regular price by fixed/% and set as sale price
                    adjust_price(
                        new_reg.unwrap_or(existing.regular_price_cents),
                        "3",
                        &sale_val_str,
                    )
                    .map(Some)
                } else {
                    let base = existing
                        .sale_price_cents
                        .unwrap_or(existing.regular_price_cents);
                    adjust_price(base, &sale_op, &sale_val_str).map(Some)
                };
                let new_stock = match (stock_op.as_str(), stock_val) {
                    ("1", Some(v)) => Some(v.max(0)),
                    ("2", Some(v)) => Some(existing.stock_quantity.saturating_add(v).max(0)),
                    ("3", Some(v)) => Some(existing.stock_quantity.saturating_sub(v).max(0)),
                    _ => None,
                };
                let patch = ProductQuickPatch {
                    name: None,
                    slug: None,
                    sku: None,
                    status: bulk_status.clone(),
                    regular_price_cents: new_reg,
                    sale_price_cents: new_sale,
                    manage_stock: bulk_manage_stock,
                    stock_quantity: new_stock,
                    stock_status: bulk_stock_status.clone(),
                    featured: bulk_featured,
                    catalog_visibility: bulk_vis.clone(),
                    tax_class: None,
                    shipping_class: bulk_ship_class.clone(),
                };
                if quick_update_product(cx, pid, &patch).is_ok() {
                    updated_count += 1;
                }
            }
            return AdminPageResponse::Redirect(format!(
                "/wp-admin/admin.php?page=wc-products&bulk_updated={updated_count}"
            ));
        } else {
            let bulk = req
                .post_str("action")
                .filter(|a| !a.is_empty() && a != "-1")
                .or_else(|| {
                    req.post_str("action2")
                        .filter(|a| !a.is_empty() && a != "-1")
                })
                .unwrap_or_default();
            let ids = post_i64_list(req, "post");
            if (bulk == "trash" || bulk == "delete") && !ids.is_empty() {
                for pid in ids {
                    let _ = delete_product(cx, pid, bulk == "delete");
                }
                return AdminPageResponse::Redirect(
                    "/wp-admin/admin.php?page=wc-products&trashed=1".into(),
                );
            }
        }
    }

    let status_q = req
        .get_str("post_status")
        .filter(|s| !s.is_empty() && s != "all");
    let cat_slug_q = req.get_str("product_cat").filter(|s| !s.is_empty());
    let type_q = req.get_str("product_type").filter(|s| !s.is_empty());
    let stock_q = req.get_str("stock_status").filter(|s| !s.is_empty());
    let brand_q = req.get_str("product_brand").filter(|s| !s.is_empty());
    let search_q = req.get_str("s").filter(|s| !s.trim().is_empty());
    let orderby_q = req.get_str("orderby").unwrap_or_default();
    let paged = req
        .get_str("paged")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = 20usize;

    let all_products = list_products(
        cx,
        &ProductFilter {
            page: 1,
            per_page: 2000,
            ..Default::default()
        },
    )
    .map(|p| p.products)
    .unwrap_or_default();

    let mut count_all = 0usize;
    let mut count_publish = 0usize;
    let mut count_draft = 0usize;
    let mut count_trash = 0usize;
    for p in &all_products {
        if p.status == "trash" {
            count_trash += 1;
        } else {
            count_all += 1;
            match p.status.as_str() {
                "publish" => count_publish += 1,
                "draft" => count_draft += 1,
                _ => {}
            }
        }
    }

    let categories = list_categories(cx).unwrap_or_default();
    let cat_map: HashMap<i64, (&str, &str)> = categories
        .iter()
        .map(|c| (c.id, (c.name.as_str(), c.slug.as_str())))
        .collect();
    let brands = load_brands(cx);
    let brand_map: HashMap<i64, (&str, &str)> = brands
        .iter()
        .map(|b| (b.id, (b.name.as_str(), b.slug.as_str())))
        .collect();

    let mut page = list_products(
        cx,
        &ProductFilter {
            search: search_q.clone(),
            status: status_q.clone(),
            product_type: type_q
                .as_deref()
                .filter(|t| !matches!(*t, "downloadable" | "virtual"))
                .map(str::to_owned),
            category_slug: cat_slug_q.clone(),
            orderby: orderby_q.clone(),
            page: paged,
            per_page,
            ..Default::default()
        },
    )
    .unwrap_or(crate::catalog::ProductPage {
        products: Vec::new(),
        total: 0,
        page: paged,
        per_page,
    });

    // Apply virtual/downloadable, stock_status, brand filters
    if type_q.as_deref() == Some("downloadable") {
        page.products.retain(|p| p.downloadable);
        page.total = page.products.len() as i64;
    } else if type_q.as_deref() == Some("virtual") {
        page.products.retain(|p| p.virtual_product);
        page.total = page.products.len() as i64;
    }
    if let Some(ref st) = stock_q {
        page.products.retain(|p| p.stock_status == *st);
        page.total = page.products.len() as i64;
    }
    if let Some(ref bslug) = brand_q {
        let matching_brand_id = brands.iter().find(|b| b.slug == *bslug).map(|b| b.id);
        if let Some(bid) = matching_brand_id {
            let mut keep = Vec::new();
            for p in page.products {
                if load_product_brand_ids(cx, p.id).contains(&bid) {
                    keep.push(p);
                }
            }
            page.total = keep.len() as i64;
            page.products = keep;
        }
    }

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let total_pages = ((page.total as usize).max(1)).div_ceil(per_page);
    let (head_html, mut footer_html) =
        classic_admin_head_and_footer(cx, settings, ClassicScreenKind::ProductsList);

    let mut html = String::with_capacity(24576);
    html.push_str(&wc_11_chrome_bar("Products"));
    html.push_str(r##"<div class="wrap">"##);
    html.push_str(r##"<h1 class="wp-heading-inline">Products</h1>"##);
    html.push_str(r##" <a href="/wp-admin/admin.php?page=wc-product-new" class="page-title-action">Add new product</a>"##);
    html.push_str(r##"<hr class="wp-header-end">"##);
    html.push_str(&notice_banner(notice.as_ref()));

    // Subsubsub tabs
    html.push_str(r##"<h2 class="screen-reader-text">Filter products</h2><ul class="subsubsub">"##);
    let cur_all = if status_q.is_none() && orderby_q != "menu_order" {
        r##" class="current" aria-current="page""##
    } else {
        ""
    };
    let cur_pub = if status_q.as_deref() == Some("publish") {
        r##" class="current" aria-current="page""##
    } else {
        ""
    };
    let cur_draft = if status_q.as_deref() == Some("draft") {
        r##" class="current" aria-current="page""##
    } else {
        ""
    };
    let cur_trash = if status_q.as_deref() == Some("trash") {
        r##" class="current" aria-current="page""##
    } else {
        ""
    };
    let cur_sort = if orderby_q == "menu_order" {
        r##" class="current""##
    } else {
        ""
    };
    let _ = write!(
        html,
        r##"<li class="all"><a href="/wp-admin/admin.php?page=wc-products"{cur_all}>All <span class="count">({count_all})</span></a> |</li>
<li class="publish"><a href="/wp-admin/admin.php?page=wc-products&amp;post_status=publish"{cur_pub}>Published <span class="count">({count_publish})</span></a> |</li>"##
    );
    if count_draft > 0 {
        let _ = write!(
            html,
            r##"<li class="draft"><a href="/wp-admin/admin.php?page=wc-products&amp;post_status=draft"{cur_draft}>Draft <span class="count">({count_draft})</span></a> |</li>"##
        );
    }
    if count_trash > 0 {
        let _ = write!(
            html,
            r##"<li class="trash"><a href="/wp-admin/admin.php?page=wc-products&amp;post_status=trash"{cur_trash}>Trash <span class="count">({count_trash})</span></a> |</li>"##
        );
    }
    let _ = write!(
        html,
        r##"<li class="byorder"><a href="/wp-admin/admin.php?page=wc-products&amp;orderby=menu_order"{cur_sort}>Sorting</a></li></ul>"##
    );

    // Search form
    html.push_str(r##"<form id="posts-search-form" method="get" action="/wp-admin/admin.php">"##);
    html.push_str(r##"<input type="hidden" name="page" value="wc-products" />"##);
    let _ = write!(
        html,
        r##"<p class="search-box">
<label class="screen-reader-text" for="post-search-input">Search products:</label>
<input type="search" id="post-search-input" name="s" value="{}" />
<input type="submit" id="search-submit" class="button button-compact" value="Search products" />
</p></form>"##,
        esc(search_q.as_deref().unwrap_or(""))
    );

    // Main bulk-action & table form
    html.push_str(
        r##"<form id="posts-filter" method="post" action="/wp-admin/admin.php?page=wc-products">"##,
    );
    let _ = write!(
        html,
        r##"<input type="hidden" id="_wpnonce" name="_wpnonce" value="{n}" /><input type="hidden" name="wprs_commerce_nonce" value="{n}" />"##,
        n = esc(&nonce)
    );

    // Top tablenav
    html.push_str(r##"<div class="tablenav top">"##);
    html.push_str(
        r##"<div class="alignleft actions bulkactions">
<label for="bulk-action-selector-top" class="screen-reader-text">Select bulk action</label>
<select name="action" id="bulk-action-selector-top">
<option value="-1">Bulk actions</option>
<option value="edit" class="hide-if-no-js">Bulk edit</option>
<option value="trash">Move to Trash</option>
</select>
<input type="submit" name="bulk_action" id="doaction" class="button action button-compact" value="Apply" />
</div>"##,
    );

    // Filters: Category, Product type, Stock status, Brand
    html.push_str(r##"<div class="alignleft actions">"##);
    html.push_str(r##"<select name="product_cat" id="product_cat" class="dropdown_product_cat"><option value="">Select a category</option>"##);
    for c in &categories {
        let sel = if cat_slug_q.as_deref() == Some(c.slug.as_str()) {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(
            html,
            r##"<option class="level-0" value="{}"{sel}>{}</option>"##,
            esc(&c.slug),
            esc(&c.name)
        );
    }
    html.push_str("</select> ");

    html.push_str(r##"<select name="product_type" id="dropdown_product_type"><option value="">Filter by product type</option>"##);
    for (val, label) in [
        ("simple", "Simple product"),
        ("downloadable", " &rarr; Downloadable"),
        ("virtual", " &rarr; Virtual"),
        ("grouped", "Grouped product"),
        ("external", "External/Affiliate product"),
        ("variable", "Variable product"),
    ] {
        let sel = if type_q.as_deref() == Some(val) {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(html, r##"<option value="{val}"{sel}>{label}</option>"##);
    }
    html.push_str("</select> ");

    html.push_str(r##"<select name="stock_status" id="dropdown_stock_status"><option value="">Filter by stock status</option>"##);
    for (val, label) in [
        ("instock", "In stock"),
        ("outofstock", "Out of stock"),
        ("onbackorder", "On backorder"),
    ] {
        let sel = if stock_q.as_deref() == Some(val) {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(html, r##"<option value="{val}"{sel}>{label}</option>"##);
    }
    html.push_str("</select> ");

    html.push_str(r##"<select name="product_brand" id="product_brand" class="dropdown_product_brand"><option value="">Filter by brand</option>"##);
    for b in &brands {
        let sel = if brand_q.as_deref() == Some(b.slug.as_str()) {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(
            html,
            r##"<option value="{}"{sel}>{}</option>"##,
            esc(&b.slug),
            esc(&b.name)
        );
    }
    html.push_str(r##"</select> <button type="button" id="post-query-submit" class="button button-compact">Filter</button></div>"##);

    let one_page = if total_pages <= 1 { " one-page" } else { "" };
    let _ = write!(
        html,
        r##"<div class="tablenav-pages{one_page}"><span class="displaying-num">{} {}</span>
<span class="pagination-links"><span class="tablenav-pages-navspan button disabled" aria-hidden="true">&laquo;</span>
<span class="tablenav-pages-navspan button disabled" aria-hidden="true">&lsaquo;</span>
<span class="paging-input"><span class="tablenav-paging-text">{paged} of <span class="total-pages">{total_pages}</span></span></span>
<span class="tablenav-pages-navspan button disabled" aria-hidden="true">&rsaquo;</span>
<span class="tablenav-pages-navspan button disabled" aria-hidden="true">&raquo;</span></span></div>
<br class="clear" /></div>"##,
        page.total,
        if page.total == 1 { "item" } else { "items" }
    );

    // Table with all 11 WooCommerce 11.3.1 columns + cb
    let table_head_row = r##"<tr>
<td id="cb" class="manage-column column-cb check-column"><input id="cb-select-all-1" type="checkbox" /><label for="cb-select-all-1"><span class="screen-reader-text">Select All</span></label></td>
<th scope="col" id="thumb" class="manage-column column-thumb"><span class="wc-image tips" data-tip="Image">Image</span></th>
<th scope="col" id="name" class="manage-column column-name column-primary sortable desc"><a href="/wp-admin/admin.php?page=wc-products&amp;orderby=title"><span>Name</span><span class="sorting-indicators"><span class="sorting-indicator asc" aria-hidden="true"></span><span class="sorting-indicator desc" aria-hidden="true"></span></span></a></th>
<th scope="col" id="sku" class="manage-column column-sku sortable desc"><a href="/wp-admin/admin.php?page=wc-products&amp;orderby=sku"><span>SKU</span><span class="sorting-indicators"><span class="sorting-indicator asc" aria-hidden="true"></span><span class="sorting-indicator desc" aria-hidden="true"></span></span></a></th>
<th scope="col" id="global_unique_id" class="manage-column column-global_unique_id hidden sortable desc"><span>GTIN, UPC, EAN, or ISBN</span></th>
<th scope="col" id="is_in_stock" class="manage-column column-is_in_stock">Stock</th>
<th scope="col" id="price" class="manage-column column-price sortable desc"><a href="/wp-admin/admin.php?page=wc-products&amp;orderby=price"><span>Price</span><span class="sorting-indicators"><span class="sorting-indicator asc" aria-hidden="true"></span><span class="sorting-indicator desc" aria-hidden="true"></span></span></a></th>
<th scope="col" id="product_cat" class="manage-column column-product_cat">Categories</th>
<th scope="col" id="product_tag" class="manage-column column-product_tag">Tags</th>
<th scope="col" id="taxonomy-product_brand" class="manage-column column-taxonomy-product_brand">Product brands</th>
<th scope="col" id="featured" class="manage-column column-featured"><span class="wc-featured parent-tips" data-tip="Featured">Featured</span></th>
<th scope="col" id="date" class="manage-column column-date sorted desc" aria-sort="descending"><a href="/wp-admin/admin.php?page=wc-products&amp;orderby=date"><span>Date</span><span class="sorting-indicators"><span class="sorting-indicator asc" aria-hidden="true"></span><span class="sorting-indicator desc" aria-hidden="true"></span></span></a></th>
</tr>"##;

    html.push_str(r##"<h2 class="screen-reader-text">Products list</h2><table class="wp-list-table widefat fixed striped table-view-list posts"><thead>"##);
    html.push_str(table_head_row);
    html.push_str(r##"</thead><tbody id="the-list">"##);

    if page.products.is_empty() {
        html.push_str(
            r##"<tr class="no-items"><td class="colspanchange" colspan="12">No products found.</td></tr>"##,
        );
    } else {
        let feature_nonce = cx.host_create_nonce("woocommerce-feature-product");
        for p in &page.products {
            let edit_url = format!(
                "/wp-admin/admin.php?page=wc-products&amp;action=edit&amp;id={}",
                p.id
            );
            let trash_nonce = cx.host_create_nonce(&format!("trash-product_{}", p.id));
            let dup_nonce = cx.host_create_nonce(&format!("duplicate-product_{}", p.id));
            let trash_url = format!(
                "/wp-admin/admin.php?page=wc-products&amp;action=trash&amp;post={}&amp;_wpnonce={}",
                p.id,
                esc(&trash_nonce),
            );
            let dup_url = format!(
                "/wp-admin/admin.php?page=wc-products&amp;action=duplicate_product&amp;post={}&amp;_wpnonce={}",
                p.id,
                esc(&dup_nonce),
            );
            let view_url = format!("/product/{}/", esc(&p.slug));
            let thumb_src = if p.image_url.is_empty() {
                PLACEHOLDER_IMG
            } else {
                &p.image_url
            };
            let gtin = load_product_gtin(cx, p.id);
            let gtin_html = if gtin.is_empty() {
                r##"<span class="na">&ndash;</span>"##.to_owned()
            } else {
                esc(&gtin)
            };
            let stock_html = match p.stock_status.as_str() {
                "outofstock" => r##"<mark class="outofstock">Out of stock</mark>"##.to_owned(),
                "onbackorder" => r##"<mark class="onbackorder">On backorder</mark>"##.to_owned(),
                _ => {
                    if p.manage_stock {
                        format!(
                            r##"<mark class="instock">In stock</mark> ({})"##,
                            p.stock_quantity
                        )
                    } else {
                        r##"<mark class="instock">In stock</mark>"##.to_owned()
                    }
                }
            };
            let cats_html = if p.category_ids.is_empty() {
                r##"<span class="na">&ndash;</span>"##.to_owned()
            } else {
                let links: Vec<String> = p
                    .category_ids
                    .iter()
                    .filter_map(|cid| cat_map.get(cid))
                    .map(|(name, slug)| {
                        format!(
                            r##"<a href="/wp-admin/admin.php?page=wc-products&amp;product_cat={}">{}</a>"##,
                            esc(slug),
                            esc(name)
                        )
                    })
                    .collect();
                if links.is_empty() {
                    r##"<span class="na">&ndash;</span>"##.to_owned()
                } else {
                    links.join(", ")
                }
            };
            let prod_tags = get_product_tags(cx, p.id).unwrap_or_default();
            let tags_html = if prod_tags.is_empty() {
                r##"<span class="na">&ndash;</span>"##.to_owned()
            } else {
                prod_tags
                    .iter()
                    .map(|t| esc(&t.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let prod_brand_ids = load_product_brand_ids(cx, p.id);
            let brands_html = if prod_brand_ids.is_empty() {
                r##"<span aria-hidden="true">&#8212;</span><span class="screen-reader-text">No brands</span>"##
                    .to_owned()
            } else {
                let links: Vec<String> = prod_brand_ids
                    .iter()
                    .filter_map(|bid| brand_map.get(bid))
                    .map(|(name, slug)| {
                        format!(
                            r##"<a href="/wp-admin/admin.php?page=wc-products&amp;product_brand={}">{}</a>"##,
                            esc(slug),
                            esc(name)
                        )
                    })
                    .collect();
                if links.is_empty() {
                    r##"<span aria-hidden="true">&#8212;</span>"##.to_owned()
                } else {
                    links.join(", ")
                }
            };
            let feat_cls = if p.featured {
                "wc-featured tips"
            } else {
                "wc-featured not-featured tips"
            };
            let feat_tip = if p.featured { "Yes" } else { "No" };
            let reg_dec = cents_to_decimal_str(p.regular_price_cents, &settings.currency);
            let sale_dec = p
                .sale_price_cents
                .map(|c| cents_to_decimal_str(c, &settings.currency))
                .unwrap_or_default();
            let sku_cell = if p.sku.is_empty() {
                r##"<span class="na">&ndash;</span>"##.to_owned()
            } else {
                esc(&p.sku)
            };

            let _ = write!(
                html,
                r##"<tr id="post-{pid}" class="iedit author-self level-0 post-{pid} type-product status-{st} hentry">
<th scope="row" class="check-column"><input id="cb-select-{pid}" type="checkbox" name="post[]" value="{pid}" /><label for="cb-select-{pid}"><span class="screen-reader-text">Select {name}</span></label></th>
<td class="thumb column-thumb" data-colname="Image"><a href="{edit_url}"><img width="40" height="40" src="{thumb}" class="woocommerce-placeholder wp-post-image" alt="" /></a></td>
<td class="name column-name has-row-actions column-primary" data-colname="Name"><strong><a class="row-title" href="{edit_url}">{name}</a></strong>
<div class="hidden" id="inline_{pid}">
<div class="post_title">{name}</div>
<div class="post_name">{slug}</div>
<div class="_status">{st}</div>
</div>
<div class="hidden" id="woocommerce_inline_{pid}">
<div class="menu_order">{menu_order}</div>
<div class="sku">{sku_raw}</div>
<div class="global_unique_id">{gtin_raw}</div>
<div class="regular_price">{reg_dec}</div>
<div class="sale_price">{sale_dec}</div>
<div class="visibility">{vis}</div>
<div class="stock_status">{stock_st}</div>
<div class="stock">{stock_qty}</div>
<div class="manage_stock">{ms_yn}</div>
<div class="featured">{feat_yn}</div>
<div class="product_type">{ptype}</div>
</div>
<div class="row-actions">
<span class="id">ID: {pid} | </span>
<span class="edit"><a href="{edit_url}">Edit</a> | </span>
<span class="inline hide-if-no-js"><button type="button" class="button-link editinline wprs-quick-edit-btn" data-product-id="{pid}">Quick&nbsp;Edit</button> | </span>
<span class="trash"><a href="{trash_url}" class="submitdelete">Trash</a> | </span>
<span class="view"><a href="{view_url}" rel="bookmark">View</a> | </span>
<span class="duplicate"><a href="{dup_url}">Duplicate</a></span>
</div>
<button type="button" class="toggle-row"><span class="screen-reader-text">Show more details</span></button>
</td>
<td class="sku column-sku" data-colname="SKU">{sku_cell}</td>
<td class="global_unique_id column-global_unique_id hidden" data-colname="GTIN, UPC, EAN, or ISBN">{gtin_html}</td>
<td class="is_in_stock column-is_in_stock" data-colname="Stock">{stock_html}</td>
<td class="price column-price" data-colname="Price">{price_html}</td>
<td class="product_cat column-product_cat" data-colname="Categories">{cats_html}</td>
<td class="product_tag column-product_tag" data-colname="Tags">{tags_html}</td>
<td class="taxonomy-product_brand column-taxonomy-product_brand" data-colname="Product brands">{brands_html}</td>
<td class="featured column-featured" data-colname="Featured"><a href="/wp-admin/admin-ajax.php?action=woocommerce_feature_product&amp;product_id={pid}&amp;_wpnonce={nonce}" class="wprs-feature-toggle" data-product-id="{pid}" aria-label="Toggle featured"><span class="{feat_cls}" data-tip="{feat_tip}">{feat_tip}</span></a></td>
<td class="date column-date" data-colname="Date">{date_cell}</td>
</tr>"##,
                pid = p.id,
                st = esc(&p.status),
                name = esc(&p.name),
                slug = esc(&p.slug),
                thumb = esc(thumb_src),
                menu_order = p.menu_order,
                sku_raw = esc(&p.sku),
                gtin_raw = esc(&gtin),
                reg_dec = esc(&reg_dec),
                sale_dec = esc(&sale_dec),
                vis = esc(&p.catalog_visibility),
                stock_st = esc(&p.stock_status),
                stock_qty = p.stock_quantity,
                ms_yn = if p.manage_stock { "yes" } else { "no" },
                feat_yn = if p.featured { "yes" } else { "no" },
                ptype = p.product_type.as_str(),
                price_html = format_product_price_html(p, settings),
                nonce = esc(&feature_nonce),
                date_cell = format_product_date_cell(&p.status, &p.created_at),
            );
        }
    }

    html.push_str("</tbody><tfoot>");
    html.push_str(table_head_row);
    html.push_str("</tfoot></table>");

    // Bottom tablenav
    html.push_str(
        r##"<div class="tablenav bottom">
<div class="alignleft actions bulkactions">
<label for="bulk-action-selector-bottom" class="screen-reader-text">Select bulk action</label>
<select name="action2" id="bulk-action-selector-bottom">
<option value="-1">Bulk actions</option>
<option value="edit" class="hide-if-no-js">Bulk edit</option>
<option value="trash">Move to Trash</option>
</select>
<input type="submit" name="bulk_action" id="doaction2" class="button action button-compact" value="Apply" />
</div>"##,
    );
    let _ = write!(
        html,
        r##"<div class="alignleft actions"></div><div class="tablenav-pages{one_page}"><span class="displaying-num">{} {}</span></div><br class="clear" /></div></form>"##,
        page.total,
        if page.total == 1 { "item" } else { "items" }
    );

    // Inline Quick Edit + Bulk Edit hidden template rows
    let _ = write!(
        html,
        r##"<div id="wprs-quick-edit-modal" style="display:none;margin-top:16px;" class="postbox">
<div class="postbox-header"><h2 class="hndle">Quick Edit</h2></div>
<div class="inside">
<form method="post" action="/wp-admin/admin.php?page=wc-products">
<input type="hidden" name="_wpnonce" value="{n}" />
<input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<input type="hidden" name="op" value="quick_edit" />
<input type="hidden" name="product_id" id="qe_product_id" value="0" />
<table class="form-table">
<tr><th><label for="qe_title">Title</label></th><td><input type="text" name="post_title" id="qe_title" class="regular-text" /></td>
<th><label for="qe_slug">Slug</label></th><td><input type="text" name="post_name" id="qe_slug" class="regular-text" /></td></tr>
<tr><th><label for="qe_sku">SKU</label></th><td><input type="text" name="_sku" id="qe_sku" /></td>
<th><label for="qe_price">Price</label></th><td><input type="text" name="_regular_price" id="qe_price" class="small-text" /> Sale: <input type="text" name="_sale_price" id="qe_sale" class="small-text" /></td></tr>
<tr><th><label for="qe_status">Status</label></th><td><select name="_status" id="qe_status"><option value="publish">Published</option><option value="draft">Draft</option><option value="pending">Pending Review</option><option value="private">Private</option></select></td>
<th><label for="qe_stock_status">Stock</label></th><td><select name="_stock_status" id="qe_stock_status"><option value="instock">In stock</option><option value="outofstock">Out of stock</option><option value="onbackorder">On backorder</option></select> Qty: <input type="number" name="_stock" id="qe_stock" class="small-text" /> <label><input type="checkbox" name="_manage_stock" id="qe_manage_stock" value="yes" /> Manage stock</label></td></tr>
</table>
<p class="submit"><button type="submit" class="button button-primary">Update</button> <button type="button" class="button" id="qe_cancel">Cancel</button></p>
</form>
</div></div>
<div id="wprs-bulk-edit-modal" style="display:none;margin-top:16px;" class="postbox">
<div class="postbox-header"><h2 class="hndle">Bulk Edit</h2></div>
<div class="inside">
<form method="post" action="/wp-admin/admin.php?page=wc-products" id="wprs-bulk-edit-form">
<input type="hidden" name="_wpnonce" value="{n}" />
<input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<input type="hidden" name="op" value="bulk_edit" />
<input type="hidden" name="bulk_product_ids" id="be_product_ids" value="" />
<div id="be_selected_list" style="display:flex;flex-wrap:wrap;gap:6px;margin-bottom:12px;padding:8px;background:#f6f7f7;border:1px solid #dcdcde;"></div>
<table class="form-table">
<tr>
  <th><label for="be_status">Status</label></th>
  <td><select name="_status" id="be_status"><option value="-1">&mdash; No Change &mdash;</option><option value="publish">Published</option><option value="draft">Draft</option><option value="pending">Pending Review</option><option value="private">Private</option></select></td>
  <th><label for="be_visibility">Visibility</label></th>
  <td><select name="_visibility" id="be_visibility"><option value="-1">&mdash; No Change &mdash;</option><option value="visible">Catalog &amp; search</option><option value="catalog">Catalog</option><option value="search">Search</option><option value="hidden">Hidden</option></select></td>
</tr>
<tr>
  <th><label for="be_change_price">Price</label></th>
  <td>
    <select name="change_regular_price" id="be_change_price" onchange="document.getElementById('be_regular_price').style.display=this.value?'inline-block':'none';">
      <option value="">&mdash; No Change &mdash;</option>
      <option value="1">Change to:</option>
      <option value="2">Increase existing price by (fixed amount or %):</option>
      <option value="3">Decrease existing price by (fixed amount or %):</option>
    </select>
    <input type="text" name="_regular_price" id="be_regular_price" class="small-text" placeholder="e.g. 19.99 or 10%" style="display:none;margin-left:6px;width:120px;" />
  </td>
  <th><label for="be_change_sale">Sale</label></th>
  <td>
    <select name="change_sale_price" id="be_change_sale" onchange="document.getElementById('be_sale_price').style.display=(this.value&amp;&amp;this.value!=='clear')?'inline-block':'none';">
      <option value="">&mdash; No Change &mdash;</option>
      <option value="1">Change to:</option>
      <option value="2">Increase existing sale price by (fixed or %):</option>
      <option value="3">Decrease existing sale price by (fixed or %):</option>
      <option value="4">Set to regular price decreased by (fixed or %):</option>
      <option value="clear">Clear sale price</option>
    </select>
    <input type="text" name="_sale_price" id="be_sale_price" class="small-text" placeholder="e.g. 14.99 or 15%" style="display:none;margin-left:6px;width:120px;" />
  </td>
</tr>
<tr>
  <th><label for="be_stock_status">In stock?</label></th>
  <td><select name="_stock_status" id="be_stock_status"><option value="-1">&mdash; No Change &mdash;</option><option value="instock">In stock</option><option value="outofstock">Out of stock</option><option value="onbackorder">On backorder</option></select></td>
  <th><label for="be_manage_stock">Manage stock?</label></th>
  <td>
    <select name="_manage_stock" id="be_manage_stock"><option value="-1">&mdash; No Change &mdash;</option><option value="yes">Yes</option><option value="no">No</option></select>
    <select name="change_stock" id="be_change_stock" style="margin-left:6px;" onchange="document.getElementById('be_stock_qty').style.display=this.value?'inline-block':'none';">
      <option value="">Stock qty: No Change</option>
      <option value="1">Change to:</option>
      <option value="2">Increase by:</option>
      <option value="3">Decrease by:</option>
    </select>
    <input type="number" name="_stock" id="be_stock_qty" class="small-text" style="display:none;margin-left:4px;width:70px;" />
  </td>
</tr>
<tr>
  <th><label for="be_featured">Featured</label></th>
  <td><select name="_featured" id="be_featured"><option value="-1">&mdash; No Change &mdash;</option><option value="yes">Yes</option><option value="no">No</option></select></td>
  <th><label for="be_shipping_class">Shipping class</label></th>
  <td><input type="text" name="_shipping_class" id="be_shipping_class" placeholder="No change (leave blank)" /></td>
</tr>
</table>
<p class="submit"><button type="submit" class="button button-primary" id="be_update">Update</button> <button type="button" class="button" id="be_cancel">Cancel</button></p>
</form>
</div></div></div>"##,
        n = esc(&nonce),
    );

    footer_html.push_str(&products_list_js(&nonce));

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            "edit-product".into(),
            "edit-php".into(),
            "post-type-product".into(),
            "wc-wp-version-gte-53".into(),
            "wc-wp-version-gte-55".into(),
            "wc-wp-version-gte-70".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

fn handle_product_edit_screen<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    settings: &CommerceSettings,
    is_new_req: bool,
    product_id_param: i64,
) -> AdminPageResponse {
    let mut notice: Option<(bool, String)> = None;
    if req.get_str("saved").as_deref() == Some("1") {
        notice = Some((true, "Product updated.".into()));
    } else if req.get_str("created").as_deref() == Some("1") {
        notice = Some((true, "Product published.".into()));
    } else if req.get_str("duplicated").as_deref() == Some("1") {
        notice = Some((true, "Product duplicated.".into()));
    }

    let product_id = if product_id_param > 0 {
        product_id_param
    } else {
        req.post_str("post_ID")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
    };

    if req.is_post() {
        let op = req.post_str("op").unwrap_or_default();

        // Variation & custom field sub-operations
        if product_id > 0 && !op.is_empty() {
            match op.as_str() {
                "generate_variations" => {
                    let def_price = get_product(cx, product_id)
                        .ok()
                        .flatten()
                        .map(|p| p.regular_price_cents)
                        .unwrap_or(0);
                    match generate_variations_from_attributes(cx, product_id, def_price) {
                        Ok(_) => {
                            return AdminPageResponse::Redirect(format!(
                                "/wp-admin/admin.php?page=wc-products&action=edit&id={product_id}&saved=1"
                            ));
                        }
                        Err(e) => notice = Some((false, e)),
                    }
                }
                "add_variation" => {
                    let var_sku = req.post_str("var_sku").unwrap_or_default();
                    let var_price = req
                        .post_str("var_regular_price")
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency))
                        .unwrap_or(0);
                    let var_sale = req
                        .post_str("var_sale_price")
                        .filter(|s| !s.trim().is_empty())
                        .and_then(|s| parse_decimal_to_cents(&s, &settings.currency));
                    let var_stock = req
                        .post_str("var_stock")
                        .and_then(|s| s.trim().parse::<i32>().ok())
                        .unwrap_or(0);
                    let raw_attrs = req.post_str("var_attributes").unwrap_or_default();
                    let mut attrs = BTreeMap::new();
                    for pair in raw_attrs.split(',') {
                        if let Some((k, v)) = pair.split_once('=') {
                            let kk = k.trim();
                            let vv = v.trim();
                            if !kk.is_empty() && !vv.is_empty() {
                                attrs.insert(kk.to_owned(), vv.to_owned());
                            }
                        }
                    }
                    let var = ProductVariation {
                        id: 0,
                        product_id,
                        sku: var_sku,
                        attributes: attrs,
                        regular_price_cents: var_price,
                        sale_price_cents: var_sale,
                        manage_stock: var_stock > 0,
                        stock_quantity: var_stock,
                        stock_status: "instock".into(),
                        image_url: String::new(),
                        weight_grams: 0,
                        status: "publish".into(),
                        created_at: String::new(),
                    };
                    match create_variation(cx, var) {
                        Ok(_) => {
                            return AdminPageResponse::Redirect(format!(
                                "/wp-admin/admin.php?page=wc-products&action=edit&id={product_id}&saved=1"
                            ));
                        }
                        Err(e) => notice = Some((false, e)),
                    }
                }
                "delete_variation" => {
                    let vid = req
                        .post_str("variation_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    if vid > 0 {
                        let _ = delete_variation(cx, vid);
                        return AdminPageResponse::Redirect(format!(
                            "/wp-admin/admin.php?page=wc-products&action=edit&id={product_id}&saved=1"
                        ));
                    }
                }
                "delete_meta" => {
                    let mid = req
                        .post_str("meta_id")
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    let mut fields = load_product_custom_fields(cx, product_id);
                    fields.retain(|f| f.id != mid);
                    save_product_custom_fields(cx, product_id, &fields);
                    return AdminPageResponse::Redirect(format!(
                        "/wp-admin/admin.php?page=wc-products&action=edit&id={product_id}&saved=1"
                    ));
                }
                _ => {}
            }
        }

        // Handle "Add Custom Field" submit button
        if req.post_str("addmeta").is_some() && product_id > 0 {
            let key_new = req.post_str("metakeyinput").unwrap_or_default();
            let key_sel = req.post_str("metakeyselect").unwrap_or_default();
            let key = if !key_new.trim().is_empty() {
                key_new.trim().to_owned()
            } else if !key_sel.trim().is_empty() && key_sel != "#NONE#" {
                key_sel.trim().to_owned()
            } else {
                String::new()
            };
            let val = req.post_str("metavalue").unwrap_or_default();
            if !key.is_empty() {
                let mut fields = load_product_custom_fields(cx, product_id);
                let next_id = fields.iter().map(|f| f.id).max().unwrap_or(0) + 1;
                fields.push(ProductCustomField {
                    id: next_id,
                    key,
                    value: val,
                });
                save_product_custom_fields(cx, product_id, &fields);
                return AdminPageResponse::Redirect(format!(
                    "/wp-admin/admin.php?page=wc-products&action=edit&id={product_id}&saved=1"
                ));
            }
        }

        // Main Publish / Update / Save Draft submit
        if op.is_empty() && req.post_str("addmeta").is_none() {
            let existing = if product_id > 0 {
                get_product(cx, product_id).ok().flatten()
            } else {
                None
            };
            let mut prod = existing.clone().unwrap_or_default();

            let title = req.post_str("post_title").unwrap_or_default();
            if !title.trim().is_empty() {
                prod.name = title.trim().to_owned();
            }
            let slug_in = req.post_str("post_name").unwrap_or_default();
            if !slug_in.trim().is_empty() {
                prod.slug = slugify(&slug_in);
            } else if prod.slug.is_empty() {
                prod.slug = slugify(&prod.name);
            }

            if let Some(content) = req.post_str("content") {
                prod.description = content;
            }
            if let Some(excerpt) = req.post_str("excerpt") {
                prod.short_description = excerpt;
            }

            // Status: "Save Draft" button forces draft; "Publish" forces publish
            if req.post_str("save").as_deref() == Some("Save Draft") {
                prod.status = "draft".into();
            } else if req.post_str("publish").is_some() {
                prod.status = "publish".into();
            } else if let Some(st) = req.post_str("post_status").filter(|s| !s.is_empty()) {
                prod.status = st;
            }

            if let Some(pt) = req.post_str("product-type") {
                prod.product_type = ProductType::parse(&pt);
            }
            prod.virtual_product = req.post_str("_virtual").is_some();
            prod.downloadable = req.post_str("_downloadable").is_some();

            if let Some(rp) = req.post_str("_regular_price") {
                prod.regular_price_cents =
                    parse_decimal_to_cents(&rp, &settings.currency).unwrap_or(0);
            }
            if let Some(sp) = req.post_str("_sale_price") {
                prod.sale_price_cents = if sp.trim().is_empty() {
                    None
                } else {
                    parse_decimal_to_cents(&sp, &settings.currency)
                };
            }
            if let Some(df) = req.post_str("_sale_price_dates_from") {
                prod.date_on_sale_from = df.trim().to_owned();
                prod.sale_start = prod.date_on_sale_from.clone();
            }
            if let Some(dt) = req.post_str("_sale_price_dates_to") {
                prod.date_on_sale_to = dt.trim().to_owned();
                prod.sale_end = prod.date_on_sale_to.clone();
            }

            // Downloads
            let dl_names = post_str_list(req, "_wc_file_names");
            let dl_urls = post_str_list(req, "_wc_file_urls");
            if !dl_urls.is_empty() {
                let mut dls = Vec::new();
                for (idx, url) in dl_urls.iter().enumerate() {
                    let u = url.trim();
                    if !u.is_empty() {
                        let name = dl_names
                            .get(idx)
                            .map(|s| s.trim())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Download")
                            .to_owned();
                        dls.push(DownloadFile {
                            id: format!("dl-{}", idx + 1),
                            name,
                            file: u.to_owned(),
                        });
                    }
                }
                prod.downloads = dls;
            }

            // Inventory
            if let Some(sku) = req.post_str("_sku") {
                prod.sku = sku.trim().to_owned();
            }
            prod.manage_stock = req.post_str("_manage_stock").is_some();
            if let Some(qty) = req
                .post_str("_stock")
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                prod.stock_quantity = qty;
            }
            if let Some(bo) = req.post_str("_backorders").filter(|s| !s.is_empty()) {
                prod.backorders = bo;
            }
            if let Some(ss) = req.post_str("_stock_status").filter(|s| !s.is_empty()) {
                prod.stock_status = ss;
            }

            // Shipping
            if let Some(w) = req
                .post_str("_weight")
                .and_then(|s| s.trim().parse::<f64>().ok())
            {
                prod.weight_grams = w.round() as i32;
            }
            if let Some(l) = req
                .post_str("_length")
                .and_then(|s| s.trim().parse::<f64>().ok())
            {
                prod.length_mm = l.round() as i32;
            }
            if let Some(w) = req
                .post_str("_width")
                .and_then(|s| s.trim().parse::<f64>().ok())
            {
                prod.width_mm = w.round() as i32;
            }
            if let Some(h) = req
                .post_str("_height")
                .and_then(|s| s.trim().parse::<f64>().ok())
            {
                prod.height_mm = h.round() as i32;
            }
            if let Some(sc) = req.post_str("product_shipping_class") {
                prod.shipping_class = if sc == "-1" { String::new() } else { sc };
            }

            // Tax
            if let Some(ts) = req.post_str("_tax_status").filter(|s| !s.is_empty()) {
                prod.tax_status = ts;
            }
            if let Some(tc) = req.post_str("_tax_class") {
                prod.tax_class = tc;
            }

            // External
            if let Some(eu) = req.post_str("_product_url") {
                prod.external_url = eu.trim().to_owned();
            }
            if let Some(bt) = req.post_str("_button_text") {
                prod.button_text = bt.trim().to_owned();
            }

            // Visibility, featured, menu order
            if let Some(vis) = req.post_str("_visibility").filter(|s| !s.is_empty()) {
                prod.catalog_visibility = vis;
            }
            prod.featured = req.post_str("_featured").is_some();
            if let Some(mo) = req
                .post_str("menu_order")
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                prod.menu_order = mo;
            }

            // Publish date override from inline #timestampdiv editor
            if req.post_str("wprs_timestamp_edited").as_deref() == Some("1")
                && let (Some(aa), Some(mm), Some(jj), Some(hh), Some(mn)) = (
                    req.post_str("aa")
                        .and_then(|s| s.trim().parse::<u32>().ok()),
                    req.post_str("mm")
                        .and_then(|s| s.trim().parse::<u32>().ok()),
                    req.post_str("jj")
                        .and_then(|s| s.trim().parse::<u32>().ok()),
                    req.post_str("hh")
                        .and_then(|s| s.trim().parse::<u32>().ok()),
                    req.post_str("mn")
                        .and_then(|s| s.trim().parse::<u32>().ok()),
                )
            {
                let mm = mm.clamp(1, 12);
                let jj = jj.clamp(1, 31);
                let hh = hh.min(23);
                let mn = mn.min(59);
                prod.created_at = format!("{aa:04}-{mm:02}-{jj:02} {hh:02}:{mn:02}:00");
            }

            // Product image & gallery
            if let Some(img) = req.post_str("_product_image_url") {
                prod.image_url = img.trim().to_owned();
            }
            if let Some(gal) = req.post_str("_product_gallery_urls") {
                let urls: Vec<String> = gal
                    .lines()
                    .flat_map(|l| l.split(','))
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                prod.gallery = urls.clone();
                prod.gallery_urls = urls;
            }

            // Grouped products
            let grouped = post_i64_list(req, "grouped_products");
            if !grouped.is_empty() || prod.product_type == ProductType::Grouped {
                prod.grouped_ids = grouped;
            }

            // Attributes from form
            let attr_names = post_str_list(req, "attribute_names");
            let attr_values = post_str_list(req, "attribute_values");
            let attr_vis = post_str_list(req, "attribute_visibility");
            let attr_var = post_str_list(req, "attribute_variation");
            if !attr_names.is_empty() {
                let mut attrs = Vec::new();
                for (idx, name) in attr_names.iter().enumerate() {
                    let n = name.trim();
                    if n.is_empty() {
                        continue;
                    }
                    let opts: Vec<String> = attr_values
                        .get(idx)
                        .map(|v| {
                            v.split('|')
                                .map(|s| s.trim().to_owned())
                                .filter(|s| !s.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();
                    let visible = attr_vis
                        .get(idx)
                        .map(|s| s == "1" || s == "yes" || s == "true")
                        .unwrap_or(true);
                    let variation = attr_var
                        .get(idx)
                        .map(|s| s == "1" || s == "yes" || s == "true")
                        .unwrap_or(false);
                    attrs.push(ProductAttribute {
                        name: n.to_owned(),
                        options: opts,
                        visible,
                        variation,
                    });
                }
                prod.attributes = attrs;
            }

            // Save categories
            let cat_ids = post_tax_input_ids(req, "product_cat");
            prod.category_ids = cat_ids.clone();

            let is_create = existing.is_none();
            let saved_res = if is_create {
                create_product(cx, prod)
            } else {
                update_product(cx, prod)
            };

            match saved_res {
                Ok(saved) => {
                    let _ = set_product_categories(cx, saved.id, &cat_ids);

                    // Save tags (comma-separated names)
                    let tag_text = post_tax_input_text(req, "product_tag");
                    if !tag_text.trim().is_empty() {
                        let existing_tags = list_tags(cx).unwrap_or_default();
                        let mut tag_ids = Vec::new();
                        for raw_name in tag_text.split(',') {
                            let tn = raw_name.trim();
                            if tn.is_empty() {
                                continue;
                            }
                            if let Some(found) = existing_tags
                                .iter()
                                .find(|t| t.name.eq_ignore_ascii_case(tn))
                            {
                                tag_ids.push(found.id);
                            } else if let Ok(created_tag) = create_tag(
                                cx,
                                ProductTag {
                                    name: tn.to_owned(),
                                    ..Default::default()
                                },
                            ) {
                                tag_ids.push(created_tag.id);
                            }
                        }
                        let _ = set_product_tags(cx, saved.id, &tag_ids);
                    }

                    // Save brands
                    let brand_ids = post_tax_input_ids(req, "product_brand");
                    save_product_brand_ids(cx, saved.id, &brand_ids);

                    // Save GTIN
                    if let Some(gtin) = req.post_str("_global_unique_id") {
                        save_product_gtin(cx, saved.id, &gtin);
                    }

                    // Save linked product relations (upsells & cross-sells)
                    let upsells = post_i64_list(req, "upsell_ids");
                    let _ = set_product_relations(cx, saved.id, "upsell", &upsells);
                    let crosssells = post_i64_list(req, "crosssell_ids");
                    let _ = set_product_relations(cx, saved.id, "cross_sell", &crosssells);

                    let flag = if is_create { "created=1" } else { "saved=1" };
                    return AdminPageResponse::Redirect(format!(
                        "/wp-admin/admin.php?page=wc-products&action=edit&id={}&{flag}",
                        saved.id
                    ));
                }
                Err(e) => notice = Some((false, e)),
            }
        }
    }

    let prod_opt = if product_id > 0 {
        get_product(cx, product_id).ok().flatten()
    } else {
        None
    };
    let is_new = is_new_req || prod_opt.is_none();
    let prod = prod_opt.unwrap_or_default();

    let categories = list_categories(cx).unwrap_or_default();
    let brands = load_brands(cx);
    let prod_brand_ids = load_product_brand_ids(cx, prod.id);
    let prod_tags = if prod.id > 0 {
        get_product_tags(cx, prod.id).unwrap_or_default()
    } else {
        Vec::new()
    };
    let tags_csv = prod_tags
        .iter()
        .map(|t| t.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let gtin = load_product_gtin(cx, prod.id);
    let custom_fields = load_product_custom_fields(cx, prod.id);
    let shipping_classes = list_shipping_classes(cx).unwrap_or_default();
    let global_attrs = list_attributes(cx).unwrap_or_default();
    let variations = if prod.id > 0 {
        list_variations(cx, prod.id).unwrap_or_default()
    } else {
        Vec::new()
    };
    let upsell_ids = if prod.id > 0 {
        get_product_relations(cx, prod.id, "upsell").unwrap_or_default()
    } else {
        Vec::new()
    };
    let crosssell_ids = if prod.id > 0 {
        get_product_relations(cx, prod.id, "cross_sell").unwrap_or_default()
    } else {
        Vec::new()
    };
    let all_products = list_products(
        cx,
        &ProductFilter {
            page: 1,
            per_page: 200,
            ..Default::default()
        },
    )
    .map(|p| p.products)
    .unwrap_or_default();

    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let page_title = if is_new {
        "Add new product"
    } else {
        "Edit product"
    };
    let (head_html, mut footer_html) =
        classic_admin_head_and_footer(cx, settings, ClassicScreenKind::ProductEdit);

    let form_action = if is_new {
        "/wp-admin/admin.php?page=wc-product-new".to_owned()
    } else {
        format!(
            "/wp-admin/admin.php?page=wc-products&amp;action=edit&amp;id={}",
            prod.id
        )
    };

    let mut html = String::with_capacity(40960);
    html.push_str(&wc_11_chrome_bar(page_title));
    html.push_str(r##"<div class="wrap">"##);
    let _ = write!(html, r##"<h1 class="wp-heading-inline">{page_title}</h1>"##);
    if !is_new {
        html.push_str(
            r##" <a href="/wp-admin/admin.php?page=wc-product-new" class="page-title-action">Add new product</a>"##,
        );
    }
    html.push_str(r##"<hr class="wp-header-end">"##);
    html.push_str(&notice_banner(notice.as_ref()));

    let _ = write!(
        html,
        r##"<form name="post" action="{form_action}" method="post" id="post">
<input type="hidden" id="_wpnonce" name="_wpnonce" value="{n}" />
<input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<input type="hidden" id="woocommerce_meta_nonce" name="woocommerce_meta_nonce" value="{n}" />
<input type="hidden" id="post_type" name="post_type" value="product" />
<input type="hidden" id="post_ID" name="post_ID" value="{pid}" />
<div id="poststuff">
<div id="post-body" class="metabox-holder columns-2">"##,
        n = esc(&nonce),
        pid = prod.id,
    );

    // =========================================================================
    // #post-body-content (Title + Permalink + Classic Description Editor)
    // =========================================================================
    let site_url = cx.host_site_url();
    let permalink_box = if !is_new && !prod.slug.is_empty() {
        format!(
            r##"<div id="edit-slug-box" class="hide-if-no-js"><strong>Permalink:</strong> <span id="sample-permalink"><a href="{site}/product/{slug}/">{site}/product/<span id="editable-post-name">{slug}</span>/</a></span></div>"##,
            site = esc(site_url.trim_end_matches('/')),
            slug = esc(&prod.slug),
        )
    } else {
        r##"<div id="edit-slug-box" class="hide-if-no-js"></div>"##.to_owned()
    };
    let word_count = prod.description.split_whitespace().count();

    let _ = write!(
        html,
        r##"<div id="post-body-content">
<div id="titlediv">
<div id="titlewrap">
<label class="screen-reader-text" id="title-prompt-text" for="title">Product name</label>
<input type="text" name="post_title" size="30" value="{name}" id="title" placeholder="Product name" spellcheck="true" autocomplete="off"{autofocus} />
</div>
<div class="inside">{permalink_box}</div>
</div>
<div id="postdivrich" class="postarea wp-editor-expand">
<div id="wp-content-wrap" class="wp-core-ui wp-editor-wrap tmce-active has-dfw"><link rel="stylesheet" id="editor-buttons-css" href="/wp-includes/css/editor.min.css?ver=7.1.5" media="all" />
<div id="wp-content-editor-tools" class="wp-editor-tools hide-if-no-js"><div id="wp-content-media-buttons" class="wp-media-buttons"><button type="button" id="insert-media-button" class="button insert-media add_media" data-editor="content" aria-haspopup="dialog" aria-controls="wp-media-modal"><span class="wp-media-buttons-icon" aria-hidden="true"></span> Add Media</button></div>
<div class="wp-editor-tabs"><button type="button" id="content-tmce" aria-pressed="true" class="wp-switch-editor switch-tmce" data-wp-editor-id="content">Visual</button>
<button type="button" id="content-html" class="wp-switch-editor switch-html" data-wp-editor-id="content">Code</button>
</div>
</div>
<div id="wp-content-editor-container" class="wp-editor-container"><div id="ed_toolbar" class="quicktags-toolbar hide-if-no-js"></div><textarea class="wp-editor-area" style="height: 300px" autocomplete="off" cols="40" name="content" id="content">{desc}</textarea></div>
</div>
<table id="post-status-info" role="presentation"><tbody><tr>
<td id="wp-word-count" class="hide-if-no-js">Word count: <span class="word-count">{word_count}</span></td>
<td class="autosave-info"><span class="autosave-message">&nbsp;</span></td>
<td id="content-resize-handle" class="hide-if-no-js"><br /></td>
</tr></tbody></table>
</div>
</div>"##,
        name = esc(&prod.name),
        desc = esc(&prod.description),
        autofocus = if is_new { " autofocus" } else { "" },
    );

    // =========================================================================
    // RIGHT SIDEBAR (#postbox-container-1, fixed 280px)
    // =========================================================================
    html.push_str(
        r##"<div id="postbox-container-1" class="postbox-container"><div id="side-sortables" class="meta-box-sortables">"##,
    );

    // 1. Publish metabox (#submitdiv)
    // New products start as drafts (`post-new.php` auto-draft).
    let edit_status = if is_new {
        "draft"
    } else {
        prod.status.as_str()
    };
    let status_display = match edit_status {
        "publish" => "Published",
        "pending" => "Pending Review",
        "private" => "Private",
        _ => "Draft",
    };
    let vis_display = match prod.catalog_visibility.as_str() {
        "catalog" => "Shop only",
        "search" => "Search results only",
        "hidden" => "Hidden",
        _ => "Shop and search results",
    };
    let pub_btn_label = if is_new || prod.status != "publish" {
        "Publish"
    } else {
        "Update"
    };
    let preview_href = if !prod.slug.is_empty() {
        format!("/product/{}/", esc(&prod.slug))
    } else {
        "/shop/".to_owned()
    };
    let dup_action = if !is_new {
        let dup_nonce = cx.host_create_nonce(&format!("duplicate-product_{}", prod.id));
        format!(
            r##"<div id="duplicate-action"><a class="submitduplicate duplication" href="/wp-admin/admin.php?page=wc-products&amp;action=duplicate_product&amp;post={}&amp;_wpnonce={}">Copy to a new draft</a></div>"##,
            prod.id,
            esc(&dup_nonce),
        )
    } else {
        String::new()
    };
    let trash_action = if !is_new {
        let trash_nonce = cx.host_create_nonce(&format!("trash-product_{}", prod.id));
        format!(
            r##"<div id="delete-action"><a class="submitdelete deletion" href="/wp-admin/admin.php?page=wc-products&amp;action=trash&amp;post={}&amp;_wpnonce={}">Move to Trash</a></div>"##,
            prod.id,
            esc(&trash_nonce),
        )
    } else {
        String::new()
    };

    let (ts_aa, ts_mm, ts_jj, ts_hh, ts_mn) = {
        let raw = prod.created_at.trim();
        if raw.len() >= 16 {
            (
                raw[0..4].to_owned(),
                raw[5..7].to_owned(),
                raw[8..10].to_owned(),
                raw[11..13].to_owned(),
                raw[14..16].to_owned(),
            )
        } else {
            (
                "2026".to_owned(),
                "12".to_owned(),
                "05".to_owned(),
                "12".to_owned(),
                "00".to_owned(),
            )
        }
    };
    let month_opts: String = [
        ("01", "01-Jan"),
        ("02", "02-Feb"),
        ("03", "03-Mar"),
        ("04", "04-Apr"),
        ("05", "05-May"),
        ("06", "06-Jun"),
        ("07", "07-Jul"),
        ("08", "08-Aug"),
        ("09", "09-Sep"),
        ("10", "10-Oct"),
        ("11", "11-Nov"),
        ("12", "12-Dec"),
    ]
    .iter()
    .map(|(val, lbl)| {
        let sel = if ts_mm == *val {
            r##" selected="selected""##
        } else {
            ""
        };
        format!(r##"<option value="{val}"{sel}>{lbl}</option>"##)
    })
    .collect();

    let publish_inside = format!(
        r##"<div class="submitbox" id="submitpost">
<div id="minor-publishing">
<div id="minor-publishing-actions">
<div id="save-action"><input type="submit" name="save" id="save-post" value="Save Draft" class="button" /></div>
<div id="preview-action"><a class="preview button" href="{preview_href}" target="_blank" id="post-preview">Preview</a></div>
<div class="clear"></div>
</div>
<div id="misc-publishing-actions">
<div class="misc-pub-section misc-pub-post-status">
Status: <span id="post-status-display">{status_display}</span>
<a href="#post_status" class="edit-post-status hide-if-no-js" onclick="var e=document.getElementById('post-status-select');e.style.display=e.style.display==='block'?'none':'block';return false;">Edit</a>
<div id="post-status-select" style="display:none;margin-top:6px;">
<select name="post_status" id="post_status">
<option value="publish"{s_pub}>Published</option>
<option value="pending"{s_pen}>Pending Review</option>
<option value="draft"{s_dra}>Draft</option>
<option value="private"{s_pri}>Private</option>
</select>
</div>
</div>
<div class="misc-pub-section misc-pub-visibility" id="visibility">
Visibility: <span id="post-visibility-display">{vis_label}</span>
<a href="#visibility" class="edit-visibility hide-if-no-js" role="button" onclick="var e=document.getElementById('post-visibility-select');e.style.display=e.style.display==='block'?'none':'block';return false;"><span aria-hidden="true">Edit</span> <span class="screen-reader-text">Edit visibility</span></a>
<div id="post-visibility-select" style="display:none">
<input type="radio" name="visibility" id="visibility-radio-public" value="public"{vis_pub} onchange="var s=document.getElementById('post_status');if(s&amp;&amp;s.value==='private'){{s.value='draft';}}document.getElementById('post-visibility-display').textContent='Public';" /> <label for="visibility-radio-public" class="selectit">Public</label><br />
<input type="radio" name="visibility" id="visibility-radio-private" value="private"{vis_pri} onchange="var s=document.getElementById('post_status');if(s){{s.value='private';}}document.getElementById('post-visibility-display').textContent='Private';" /> <label for="visibility-radio-private" class="selectit">Private</label><br />
<p><a href="#visibility" class="save-post-visibility hide-if-no-js button" onclick="document.getElementById('post-visibility-select').style.display='none';return false;">OK</a></p>
</div>
</div>
<div class="misc-pub-section curtime misc-pub-curtime">
<span id="timestamp">Publish <b>{when_pub}</b></span>
<a href="#edit_timestamp" class="edit-timestamp hide-if-no-js" role="button" onclick="var d=document.getElementById('timestampdiv');d.style.display=d.style.display==='block'?'none':'block';return false;"><span aria-hidden="true">Edit</span> <span class="screen-reader-text">Edit date and time</span></a>
<input type="hidden" name="wprs_timestamp_edited" id="wprs_timestamp_edited" value="0" />
<fieldset id="timestampdiv" style="display:none;margin-top:6px;">
<legend class="screen-reader-text">Date and time</legend>
<div class="timestamp-wrap">
<select id="mm" name="mm" style="width:auto;">{month_opts}</select>
<input type="text" id="jj" name="jj" value="{ts_jj}" size="2" maxlength="2" style="width:32px;" />,
<input type="text" id="aa" name="aa" value="{ts_aa}" size="4" maxlength="4" style="width:52px;" /> at
<input type="text" id="hh" name="hh" value="{ts_hh}" size="2" maxlength="2" style="width:32px;" />:<input type="text" id="mn" name="mn" value="{ts_mn}" size="2" maxlength="2" style="width:32px;" />
</div>
<p style="margin-top:6px;">
<a href="#edit_timestamp" class="save-timestamp hide-if-no-js button" onclick="var mm=document.getElementById('mm'),jj=document.getElementById('jj'),aa=document.getElementById('aa'),hh=document.getElementById('hh'),mn=document.getElementById('mn');var months=['Jan','Feb','Mar','Apr','May','Jun','Jul','Aug','Sep','Oct','Nov','Dec'];var mName=months[Math.max(0,Math.min(11,parseInt(mm.value,10)-1))];document.getElementById('timestamp').innerHTML='Publish on: <b>'+mName+' '+parseInt(jj.value,10)+', '+aa.value+' at '+hh.value+':'+mn.value+'</b>';document.getElementById('wprs_timestamp_edited').value='1';document.getElementById('timestampdiv').style.display='none';return false;">OK</a>
<a href="#edit_timestamp" class="cancel-timestamp hide-if-no-js button-cancel" onclick="document.getElementById('timestampdiv').style.display='none';return false;" style="margin-left:6px;">Cancel</a>
</p>
</fieldset>
</div>
<div class="misc-pub-section misc-pub-catalog-visibility" id="catalog-visibility">
Catalog visibility: <strong id="catalog-visibility-display">{vis_display}</strong>
<a href="#catalog-visibility" class="edit-catalog-visibility hide-if-no-js" onclick="var e=document.getElementById('catalog-visibility-select');e.style.display=e.style.display==='block'?'none':'block';return false;">Edit</a>
<div id="catalog-visibility-select" style="display:none;margin-top:6px;">
<input type="radio" name="_visibility" id="_visibility_visible" value="visible"{v_vis} /> <label for="_visibility_visible">Shop and search results</label><br />
<input type="radio" name="_visibility" id="_visibility_catalog" value="catalog"{v_cat} /> <label for="_visibility_catalog">Shop only</label><br />
<input type="radio" name="_visibility" id="_visibility_search" value="search"{v_sea} /> <label for="_visibility_search">Search results only</label><br />
<input type="radio" name="_visibility" id="_visibility_hidden" value="hidden"{v_hid} /> <label for="_visibility_hidden">Hidden</label><br />
<input type="checkbox" name="_featured" id="_featured" value="yes"{feat_chk} /> <label for="_featured">This is a featured product</label>
</div>
</div>
</div>
<div class="clear"></div>
</div>
<div id="major-publishing-actions">
{dup_action}
{trash_action}
<div id="publishing-action">
<span class="spinner"></span>
<input type="submit" name="publish" id="publish" class="button button-primary button-large" value="{pub_btn_label}" />
</div>
<div class="clear"></div>
</div>
</div>"##,
        s_pub = if edit_status == "publish" {
            r##" selected="selected""##
        } else {
            ""
        },
        s_pen = if edit_status == "pending" {
            r##" selected="selected""##
        } else {
            ""
        },
        s_dra = if edit_status == "draft" {
            r##" selected="selected""##
        } else {
            ""
        },
        s_pri = if edit_status == "private" {
            r##" selected="selected""##
        } else {
            ""
        },
        vis_label = if edit_status == "private" {
            "Private"
        } else {
            "Public"
        },
        vis_pub = if edit_status == "private" {
            ""
        } else {
            r##" checked="checked""##
        },
        vis_pri = if edit_status == "private" {
            r##" checked="checked""##
        } else {
            ""
        },
        when_pub = if is_new {
            "immediately"
        } else {
            &prod.created_at
        },
        v_vis = if prod.catalog_visibility == "visible" || prod.catalog_visibility.is_empty() {
            r##" checked="checked""##
        } else {
            ""
        },
        v_cat = if prod.catalog_visibility == "catalog" {
            r##" checked="checked""##
        } else {
            ""
        },
        v_sea = if prod.catalog_visibility == "search" {
            r##" checked="checked""##
        } else {
            ""
        },
        v_hid = if prod.catalog_visibility == "hidden" {
            r##" checked="checked""##
        } else {
            ""
        },
        feat_chk = if prod.featured {
            r##" checked="checked""##
        } else {
            ""
        },
    );
    html.push_str(&render_postbox(
        "submitdiv",
        "Publish",
        "Publish",
        "",
        &publish_inside,
    ));

    // 2. Product image metabox (#postimagediv, `_wp_post_thumbnail_html()`). The image URL is
    //    kept in a hidden field that the "Set product image" picker fills in.
    let product_image_inside = if prod.image_url.trim().is_empty() {
        String::from(
            r##"<p class="hide-if-no-js"><a href="#" id="set-post-thumbnail" role="button" aria-haspopup="dialog" aria-controls="wp-media-modal">Set product image</a></p><input type="hidden" id="_thumbnail_id" name="_thumbnail_id" value="-1" /><input type="hidden" id="_product_image_url" name="_product_image_url" value="" />"##,
        )
    } else {
        format!(
            r##"<p class="hide-if-no-js"><a href="#" id="set-post-thumbnail" role="button" aria-describedby="set-post-thumbnail-desc" aria-haspopup="dialog" aria-controls="wp-media-modal"><img width="266" height="266" src="{url}" class="attachment-266x266 size-266x266" alt="" decoding="async" /></a></p><p class="hide-if-no-js howto" id="set-post-thumbnail-desc">Click the image to edit or update</p><p class="hide-if-no-js"><a href="#" id="remove-post-thumbnail">Remove product image</a></p><input type="hidden" id="_thumbnail_id" name="_thumbnail_id" value="0" /><input type="hidden" id="_product_image_url" name="_product_image_url" value="{url}" />"##,
            url = esc(&prod.image_url)
        )
    };
    html.push_str(&render_postbox(
        "postimagediv",
        "Product image",
        "Product image",
        "",
        &product_image_inside,
    ));

    // 3. Product gallery metabox (#woocommerce-product-images, `WC_Meta_Box_Product_Images`)
    let mut gallery_thumbs = String::new();
    for gurl in &prod.gallery {
        let _ = write!(
            gallery_thumbs,
            r##"<li class="image" data-attachment_id="0" data-url="{u}"><img width="150" height="150" src="{u}" class="attachment-thumbnail size-thumbnail" alt="" decoding="async" /><ul class="actions"><li><a href="#" class="delete tips" data-tip="Delete image">Delete</a></li></ul></li>"##,
            u = esc(gurl)
        );
    }
    let gallery_joined = prod.gallery.join("\n");
    let product_gallery_inside = format!(
        r##"<div id="product_images_container">
<ul class="product_images">{gallery_thumbs}</ul>
<input type="hidden" id="product_image_gallery" name="product_image_gallery" value="" />
<textarea name="_product_gallery_urls" id="_product_gallery_urls" hidden="hidden" style="display:none">{}</textarea>
</div>
<p class="add_product_images hide-if-no-js"><a href="#" data-choose="Add images to product gallery" data-update="Add to gallery" data-delete="Delete image" data-text="Delete" data-allow_videos="no">Add product gallery images</a></p>"##,
        esc(&gallery_joined)
    );
    html.push_str(&render_postbox(
        "woocommerce-product-images",
        "Product gallery",
        "Product gallery",
        "",
        &product_gallery_inside,
    ));

    // 4. Product categories metabox (#product_catdiv)
    let mut cat_checks = String::new();
    for c in &categories {
        let chk = if prod.category_ids.contains(&c.id) {
            r##" checked="checked""##
        } else {
            ""
        };
        let _ = write!(
            cat_checks,
            r##"<li id="product_cat-{cid}"><label class="selectit"><input value="{cid}" type="checkbox" name="tax_input[product_cat][]"{chk} /> {cname}</label></li>"##,
            cid = c.id,
            cname = esc(&c.name),
        );
    }
    let product_cat_inside = format!(
        r##"<div id="taxonomy-product_cat" class="categorydiv">
<ul id="product_cat-tabs" class="category-tabs" role="tablist">
<li class="tabs"><a href="#product_cat-all" role="tab" aria-selected="true">All categories</a></li>
<li class="hide-if-no-js"><a href="#product_cat-pop" role="tab">Most Used</a></li>
</ul>
<div id="product_cat-all" class="tabs-panel" role="tabpanel">
<input type="hidden" name="tax_input[product_cat][]" value="0" />
<ul id="product_catchecklist" class="categorychecklist form-no-clear">{cat_checks}</ul>
</div>
<div id="product_cat-adder"><a href="/wp-admin/admin.php?page=wc-categories" class="taxonomy-add-new">+ Add new category</a></div>
</div>"##
    );
    html.push_str(&render_postbox(
        "product_catdiv",
        "Product categories",
        "Product categories",
        "",
        &product_cat_inside,
    ));

    // 5. Product tags metabox (#tagsdiv-product_tag, `post_tags_meta_box()`)
    let mut tag_chips = String::new();
    for (i, t) in prod_tags.iter().enumerate() {
        let _ = write!(
            tag_chips,
            r##"<li><button type="button" id="product_tag-check-num-{i}" class="ntdelbutton"><span class="remove-tag-icon" aria-hidden="true"></span><span class="screen-reader-text">Remove term: {n}</span></button>&nbsp;{n}</li>"##,
            n = esc(&t.name)
        );
    }
    let mut tag_cloud = String::new();
    for t in list_tags(cx).unwrap_or_default().iter().take(45) {
        let _ = write!(
            tag_cloud,
            r##"<a href="#" class="tag-cloud-link" role="button">{}</a> "##,
            esc(&t.name)
        );
    }
    let product_tags_inside = format!(
        r##"<div class="tagsdiv" id="product_tag">
<div class="jaxtag">
<div class="nojs-tags hide-if-js">
<label for="tax-input-product_tag">Add or remove tags</label>
<p><textarea name="tax_input[product_tag]" rows="3" cols="20" class="the-tags" id="tax-input-product_tag" aria-describedby="new-tag-product_tag-desc">{csv}</textarea></p>
</div>
<div class="ajaxtag hide-if-no-js">
<label class="screen-reader-text" for="new-tag-product_tag">Add new tag</label>
<input data-wp-taxonomy="product_tag" type="text" id="new-tag-product_tag" name="newtag[product_tag]" class="newtag form-input-tip" size="16" autocomplete="off" aria-describedby="new-tag-product_tag-desc" value="" />
<input type="button" class="button tagadd" value="Add" />
</div>
<p class="howto" id="new-tag-product_tag-desc">Separate tags with commas</p>
</div>
<ul class="tagchecklist" role="list">{tag_chips}</ul>
</div>
<p class="hide-if-no-js"><button type="button" class="button-link tagcloud-link" id="link-product_tag" aria-expanded="false">Choose from the most used tags</button></p>
<div id="tagcloud-product_tag" class="the-tagcloud" style="display:none">{tag_cloud}</div>
<script>
(function(){{
  var box = document.getElementById('product_tag');
  if (!box) return;
  var ta = document.getElementById('tax-input-product_tag');
  var input = document.getElementById('new-tag-product_tag');
  var list = box.querySelector('ul.tagchecklist');
  function tags(){{ return ta.value.split(',').map(function(t){{return t.trim();}}).filter(Boolean); }}
  function render(){{
    list.innerHTML = '';
    tags().forEach(function(t, i){{
      var li = document.createElement('li');
      var b = document.createElement('button');
      b.type = 'button'; b.className = 'ntdelbutton'; b.id = 'product_tag-check-num-' + i;
      b.innerHTML = '<span class="remove-tag-icon" aria-hidden="true"></span><span class="screen-reader-text"></span>';
      b.lastChild.textContent = 'Remove term: ' + t;
      b.addEventListener('click', function(){{ ta.value = tags().filter(function(x){{return x !== t;}}).join(', '); render(); }});
      li.appendChild(b); li.appendChild(document.createTextNode(' ' + t)); list.appendChild(li);
    }});
  }}
  function add(raw){{
    var cur = tags();
    raw.split(',').map(function(t){{return t.trim();}}).filter(Boolean).forEach(function(t){{ if (cur.indexOf(t) < 0) cur.push(t); }});
    ta.value = cur.join(', '); render();
  }}
  box.querySelector('.tagadd').addEventListener('click', function(){{ add(input.value); input.value = ''; }});
  input.addEventListener('keydown', function(e){{ if (e.key === 'Enter') {{ e.preventDefault(); add(input.value); input.value = ''; }} }});
  var cloudBtn = document.getElementById('link-product_tag');
  var cloud = document.getElementById('tagcloud-product_tag');
  cloudBtn.addEventListener('click', function(){{ var open = cloud.style.display !== 'none'; cloud.style.display = open ? 'none' : 'block'; cloudBtn.setAttribute('aria-expanded', String(!open)); }});
  cloud.addEventListener('click', function(e){{ var a = e.target.closest('a'); if (!a) return; e.preventDefault(); add(a.textContent); }});
  render();
}})();
</script>"##,
        csv = esc(&tags_csv),
    );
    html.push_str(&render_postbox(
        "tagsdiv-product_tag",
        "Product tags",
        "Product tags",
        "",
        &product_tags_inside,
    ));

    // 6. Product brands metabox (#product_branddiv)
    let mut brand_checks = String::new();
    for b in &brands {
        let chk = if prod_brand_ids.contains(&b.id) {
            r##" checked="checked""##
        } else {
            ""
        };
        let _ = write!(
            brand_checks,
            r##"<li id="product_brand-{bid}"><label class="selectit"><input value="{bid}" type="checkbox" name="tax_input[product_brand][]"{chk} /> {bname}</label></li>"##,
            bid = b.id,
            bname = esc(&b.name),
        );
    }
    let product_brands_inside = format!(
        r##"<div id="taxonomy-product_brand" class="categorydiv">
<ul id="product_brand-tabs" class="category-tabs" role="tablist">
<li class="tabs"><a href="#product_brand-all" role="tab" aria-selected="true">All Brands</a></li>
<li class="hide-if-no-js"><a href="#product_brand-pop" role="tab">Most Used</a></li>
</ul>
<div id="product_brand-all" class="tabs-panel" role="tabpanel">
<input type="hidden" name="tax_input[product_brand][]" value="0" />
<ul id="product_brandchecklist" class="categorychecklist form-no-clear">{brand_checks}</ul>
</div>
<div id="product_brand-adder"><a href="/wp-admin/admin.php?page=wc-brands" class="taxonomy-add-new">+ Add New Brand</a></div>
</div>"##
    );
    html.push_str(&render_postbox(
        "product_branddiv",
        "Product brands",
        "Product brands",
        "",
        &product_brands_inside,
    ));

    html.push_str("</div></div>"); // end #side-sortables, #postbox-container-1

    // =========================================================================
    // LEFT COLUMN (#postbox-container-2, fluid width)
    // =========================================================================
    html.push_str(
        r##"<div id="postbox-container-2" class="postbox-container"><div id="normal-sortables" class="meta-box-sortables">"##,
    );

    // 1. #woocommerce-product-data metabox
    let pt_str = prod.product_type.as_str();
    let cur_sym = crate::money::currency_info(&settings.currency).symbol;
    let reg_price_str = if prod.regular_price_cents > 0 {
        cents_to_decimal_str(prod.regular_price_cents, &settings.currency)
    } else {
        String::new()
    };
    let sale_price_str = prod
        .sale_price_cents
        .map(|c| cents_to_decimal_str(c, &settings.currency))
        .unwrap_or_default();

    let mut download_rows = String::new();
    for dl in &prod.downloads {
        let _ = write!(
            download_rows,
            r##"<tr>
<td class="sort"></td>
<td class="file_name"><input type="text" class="input_text" placeholder="File name" name="_wc_file_names[]" value="{}" /></td>
<td class="file_url"><input type="text" class="input_text" placeholder="https://" name="_wc_file_urls[]" value="{}" /></td>
<td width="1%"><a href="#" class="delete" onclick="this.closest('tr').remove();return false;">Delete</a></td>
</tr>"##,
            esc(&dl.name),
            esc(&dl.file),
        );
    }

    let mut ship_class_opts = format!(
        r##"<option value="-1"{}>No shipping class</option>"##,
        if prod.shipping_class.is_empty() {
            r##" selected="selected""##
        } else {
            ""
        }
    );
    for sc in &shipping_classes {
        let sel = if prod.shipping_class == sc.slug {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(
            ship_class_opts,
            r##"<option value="{}"{sel}>{}</option>"##,
            esc(&sc.slug),
            esc(&sc.name)
        );
    }

    let render_prod_opts = |selected: &[i64]| -> String {
        let mut s = String::new();
        for p in &all_products {
            if p.id == prod.id {
                continue;
            }
            let sel = if selected.contains(&p.id) {
                r##" selected="selected""##
            } else {
                ""
            };
            let _ = write!(
                s,
                r##"<option value="{}"{sel}>{} (#{})</option>"##,
                p.id,
                esc(&p.name),
                p.id
            );
        }
        s
    };

    let grouped_opts = render_prod_opts(&prod.grouped_ids);
    let upsell_opts = render_prod_opts(&upsell_ids);
    let crosssell_opts = render_prod_opts(&crosssell_ids);

    // Existing attributes accordions
    let mut attr_boxes = String::new();
    for attr in &prod.attributes {
        let vals_pipe = attr.options.join(" | ");
        let vis_chk = if attr.visible {
            r##" checked="checked""##
        } else {
            ""
        };
        let var_chk = if attr.variation {
            r##" checked="checked""##
        } else {
            ""
        };
        let _ = write!(
            attr_boxes,
            r##"<div class="woocommerce_attribute wc-metabox open">
<h3><a href="#" class="remove_row delete" onclick="this.closest('.woocommerce_attribute').remove();return false;">Remove</a><strong class="attribute_name">{aname}</strong></h3>
<div class="woocommerce_attribute_data wc-metabox-content">
<table cellpadding="0" cellspacing="0">
<tbody>
<tr>
<td class="attribute_name"><label>Name:</label><input type="text" class="attribute_name" name="attribute_names[]" value="{aname}" /></td>
<td rowspan="3"><label>Value(s):</label><textarea name="attribute_values[]" cols="5" rows="4" placeholder="Enter options for customers to choose from, f.e. &quot;Blue&quot; or &quot;Large&quot;. Use &quot;|&quot; to separate different options.">{vals}</textarea></td>
</tr>
<tr><td><label><input type="checkbox" class="checkbox" name="attribute_visibility[]" value="1"{vis_chk} /> Visible on the product page</label></td></tr>
<tr><td><div class="enable_variation show_if_variable"><label><input type="checkbox" class="checkbox" name="attribute_variation[]" value="1"{var_chk} /> Used for variations</label></div></td></tr>
</tbody>
</table>
</div>
</div>"##,
            aname = esc(&attr.name),
            vals = esc(&vals_pipe),
        );
    }

    let mut global_attr_opts = String::from(r##"<option value="">Add existing</option>"##);
    for ga in &global_attrs {
        let _ = write!(
            global_attr_opts,
            r##"<option value="{}">{}</option>"##,
            esc(&ga.name),
            esc(&ga.name)
        );
    }

    // Variations panel
    let has_var_attrs = prod.attributes.iter().any(|a| a.variation);
    let variations_panel_inner = if !has_var_attrs && variations.is_empty() {
        format!(
            r##"<div class="add-attributes-container">
<div class="add-attributes-message">
<img src="{INFO_ICON_URL}" alt="" />
<p>Add some attributes in the <a class="variations-add-attributes-link" href="#product_attributes">Attributes</a> tab to generate variations. Make sure to check the <b>Used for variations</b> box.</p>
</div>
</div>"##
        )
    } else {
        let mut v_html = String::new();
        v_html.push_str(
            r##"<div class="toolbar toolbar-variations-defaults">
<div class="variations-defaults">
<button type="button" class="button generate_variations" id="wprs-gen-variations">Generate variations</button>
</div>
</div>
<div class="woocommerce_variations wc-metaboxes">"##,
        );
        for v in &variations {
            let label = v.label();
            let vprice = cents_to_decimal_str(v.regular_price_cents, &settings.currency);
            let _ = write!(
                v_html,
                r##"<div class="woocommerce_variation wc-metabox open">
<h3><strong>#{vid}</strong> &mdash; {vlabel} ({vsku}, {vprice_fmt}, stock: {vstock})
<a href="#" class="remove_variation delete wprs-del-variation" data-variation-id="{vid}">Remove</a></h3>
</div>"##,
                vid = v.id,
                vlabel = esc(&label),
                vsku = esc(&v.sku),
                vprice_fmt = esc(&vprice),
                vstock = v.stock_quantity,
            );
        }
        v_html.push_str(
            r##"</div>
<div class="toolbar" style="padding:12px;">
<strong>Add variation manually:</strong>
<input type="text" id="wprs_var_attrs" placeholder="Color=Black, Size=M" style="width:200px;" />
<input type="text" id="wprs_var_sku" placeholder="SKU" style="width:110px;" />
<input type="text" id="wprs_var_price" placeholder="Price" style="width:90px;" />
<input type="number" id="wprs_var_stock" placeholder="Qty" style="width:70px;" value="10" />
<button type="button" class="button button-primary" id="wprs-add-variation">Add variation</button>
</div>"##,
        );
        v_html
    };

    let product_data_title_html = format!(
        r##"Product data <span class="product-data-wrapper type_box"> &mdash;
<label for="product-type">
<select id="product-type" name="product-type">
<optgroup label="Product Type">
<option value="simple"{pt_simple}>Simple product</option>
<option value="grouped"{pt_grouped}>Grouped product</option>
<option value="external"{pt_external}>External/Affiliate product</option>
<option value="variable"{pt_variable}>Variable product</option>
</optgroup>
</select>
</label>
<label for="_virtual" class="show_if_simple tips has-checkbox" data-tip="Virtual products are intangible and are not shipped.">
<input type="checkbox" name="_virtual" id="_virtual"{virt_chk} /> Virtual
</label>
<label for="_downloadable" class="show_if_simple tips has-checkbox" data-tip="Downloadable products give access to a file upon purchase.">
<input type="checkbox" name="_downloadable" id="_downloadable"{dl_chk} /> Downloadable
</label>
</span>"##,
        pt_simple = if pt_str == "simple" || pt_str == "digital" {
            r##" selected="selected""##
        } else {
            ""
        },
        pt_grouped = if pt_str == "grouped" {
            r##" selected="selected""##
        } else {
            ""
        },
        pt_external = if pt_str == "external" {
            r##" selected="selected""##
        } else {
            ""
        },
        pt_variable = if pt_str == "variable" {
            r##" selected="selected""##
        } else {
            ""
        },
        virt_chk = if prod.virtual_product {
            r##" checked="checked""##
        } else {
            ""
        },
        dl_chk = if prod.downloadable {
            r##" checked="checked""##
        } else {
            ""
        },
    );

    let tax_classes = crate::tax_shipping::list_tax_classes(settings);
    let mut tax_class_opts = String::new();
    for (slug, label) in &tax_classes {
        let sel = if prod.tax_class == *slug {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(
            tax_class_opts,
            r##"<option value="{}"{sel}>{}</option>"##,
            esc(slug),
            esc(label)
        );
    }

    let product_data_inside = format!(
        r##"<div class="panel-wrap product_data">
<ul class="product_data_tabs wc-tabs">
<li class="general_options general_tab hide_if_grouped active"><a href="#general_product_data"><span>General</span></a></li>
<li class="inventory_options inventory_tab show_if_simple show_if_variable show_if_grouped show_if_external"><a href="#inventory_product_data"><span>Inventory</span></a></li>
<li class="shipping_options shipping_tab hide_if_virtual hide_if_grouped hide_if_external"><a href="#shipping_product_data"><span>Shipping</span></a></li>
<li class="linked_product_options linked_product_tab"><a href="#linked_product_data"><span>Linked Products</span></a></li>
<li class="attribute_options attribute_tab"><a href="#product_attributes"><span>Attributes</span></a></li>
<li class="variations_options variations_tab show_if_variable"><a href="#variable_product_options"><span>Variations</span></a></li>
<li class="advanced_options advanced_tab"><a href="#advanced_product_data"><span>Advanced</span></a></li>
<li class="marketplace-suggestions_options marketplace-suggestions_tab"><a href="#marketplace_suggestions"><span>Get more options</span></a></li>
</ul>
<style>#woocommerce-product-data ul.wc-tabs li.marketplace-suggestions_options a::before{{font-family:Dashicons;content:"\f513";}}</style>
<div id="marketplace_suggestions" class="panel woocommerce_options_panel hidden"><div class="options_group"><p class="form-field">Configure additional product options, attributes, and extensions from <a href="/wp-admin/admin.php?page=wc-settings">Commerce Settings</a>.</p></div></div>

<div id="general_product_data" class="panel woocommerce_options_panel">
<div class="options_group show_if_external">
<p class="form-field _product_url_field"><label for="_product_url">Product URL</label><input type="text" class="short" name="_product_url" id="_product_url" value="{ext_url}" placeholder="https://" /><span class="description">Enter the external URL to the product.</span></p>
<p class="form-field _button_text_field"><label for="_button_text">Button text</label><input type="text" class="short" name="_button_text" id="_button_text" value="{btn_txt}" placeholder="Buy product" /><span class="description">This text will be shown on the button linking to the external product.</span></p>
</div>
<div class="options_group pricing show_if_simple show_if_external">
<p class="form-field _regular_price_field"><label for="_regular_price">Regular price ({cur_sym})</label><input type="text" class="short wc_input_price" name="_regular_price" id="_regular_price" value="{reg_price_str}" /></p>
<p class="form-field _sale_price_field"><label for="_sale_price">Sale price ({cur_sym})</label><input type="text" class="short wc_input_price" name="_sale_price" id="_sale_price" value="{sale_price_str}" /><span class="description"><a href="#" class="sale_schedule">Schedule</a></span></p>
<p class="form-field sale_price_dates_fields">
<label for="_sale_price_dates_from">Sale price dates</label>
<input type="text" class="short" name="_sale_price_dates_from" id="_sale_price_dates_from" value="{sale_from}" placeholder="From&hellip; YYYY-MM-DD" maxlength="10" />
<input type="text" class="short" name="_sale_price_dates_to" id="_sale_price_dates_to" value="{sale_to}" placeholder="To&hellip; YYYY-MM-DD" maxlength="10" />
<a href="#" class="description cancel_sale_schedule">Cancel</a>
</p>
</div>
<div class="options_group show_if_simple show_if_external show_if_variable">
<p class="form-field _tax_status_field"><label for="_tax_status">Tax status</label>
<select id="_tax_status" name="_tax_status" class="select short">
<option value="taxable"{ts_tax}>Taxable</option>
<option value="shipping"{ts_ship}>Shipping only</option>
<option value="none"{ts_none}>None</option>
</select></p>
<p class="form-field _tax_class_field"><label for="_tax_class">Tax class</label>
<select id="_tax_class" name="_tax_class" class="select short">{tax_class_opts}</select></p>
</div>
<div class="options_group show_if_downloadable">
<div class="form-field downloadable_files">
<label>Downloadable files</label>
<table class="widefat">
<thead><tr><th class="sort">&nbsp;</th><th>Name</th><th>File URL</th><th>&nbsp;</th></tr></thead>
<tbody id="wprs-downloadable-rows">{download_rows}</tbody>
<tfoot><tr><th colspan="4"><a href="#" class="button insert" id="wprs-add-download-row">Add File</a></th></tr></tfoot>
</table>
</div>
<p class="form-field _download_limit_field"><label for="_download_limit">Download limit</label><input type="number" class="short" name="_download_limit" id="_download_limit" placeholder="Unlimited" min="0" /></p>
<p class="form-field _download_expiry_field"><label for="_download_expiry">Download expiry</label><input type="number" class="short" name="_download_expiry" id="_download_expiry" placeholder="Never" min="0" /></p>
</div>
</div>

<div id="inventory_product_data" class="panel woocommerce_options_panel hidden">
<div class="options_group">
<p class="form-field _sku_field"><label for="_sku"><abbr title="Stock Keeping Unit">SKU</abbr></label><input type="text" class="short" name="_sku" id="_sku" value="{sku}" /></p>
<p class="form-field _global_unique_id_field"><label for="_global_unique_id">GTIN, UPC, EAN, or ISBN</label><input type="text" class="short" name="_global_unique_id" id="_global_unique_id" value="{gtin}" /></p>
<p class="form-field _manage_stock_field show_if_simple show_if_variable"><label for="_manage_stock">Stock management</label><input type="checkbox" name="_manage_stock" id="_manage_stock" value="yes" class="checkbox"{ms_chk} /><span class="description">Track stock quantity for this product</span></p>
<div class="stock_fields show_if_simple show_if_variable">
<p class="form-field _stock_field"><label for="_stock">Quantity</label><input type="number" class="short wc_input_stock" name="_stock" id="_stock" value="{stock_qty}" step="1" /></p>
<fieldset class="form-field _backorders_field"><legend>Allow backorders?</legend><ul class="wc-radios">
<li><label><input name="_backorders" value="no" type="radio"{bo_no} /> Do not allow</label></li>
<li><label><input name="_backorders" value="notify" type="radio"{bo_not} /> Allow, but notify customer</label></li>
<li><label><input name="_backorders" value="yes" type="radio"{bo_yes} /> Allow</label></li>
</ul></fieldset>
</div>
<fieldset class="form-field _stock_status_field stock_status_field hide_if_variable hide_if_external hide_if_grouped"><legend>Stock status</legend><ul class="wc-radios">
<li><label><input name="_stock_status" value="instock" type="radio"{ss_in} /> In stock</label></li>
<li><label><input name="_stock_status" value="outofstock" type="radio"{ss_out} /> Out of stock</label></li>
<li><label><input name="_stock_status" value="onbackorder" type="radio"{ss_bo} /> On backorder</label></li>
</ul></fieldset>
</div>
</div>

<div id="shipping_product_data" class="panel woocommerce_options_panel hidden">
<div class="options_group">
<p class="form-field _weight_field"><label for="_weight">Weight ({w_unit})</label><input type="text" class="short wc_input_decimal" name="_weight" id="_weight" value="{weight}" placeholder="0" /></p>
<p class="form-field dimensions_field"><label for="product_length">Dimensions ({d_unit})</label>
<span class="wrap">
<input id="product_length" placeholder="Length" class="input-text wc_input_decimal" size="6" type="text" name="_length" value="{len}" />
<input id="product_width" placeholder="Width" class="input-text wc_input_decimal" size="6" type="text" name="_width" value="{wid}" />
<input id="product_height" placeholder="Height" class="input-text wc_input_decimal last" size="6" type="text" name="_height" value="{hei}" />
</span></p>
</div>
<div class="options_group">
<p class="form-field shipping_class_field"><label for="product_shipping_class">Shipping class</label>
<select name="product_shipping_class" id="product_shipping_class" class="select short">{ship_class_opts}</select></p>
</div>
</div>

<div id="linked_product_data" class="panel woocommerce_options_panel hidden">
<div class="options_group show_if_grouped">
<p class="form-field"><label for="grouped_products">Grouped products</label>
<select class="wc-product-search" multiple="multiple" style="width:55%;" id="grouped_products" name="grouped_products[]" data-placeholder="Search for a product&hellip;">{grouped_opts}</select></p>
</div>
<div class="options_group">
<p class="form-field"><label for="upsell_ids">Upsells</label>
<select class="wc-product-search" multiple="multiple" style="width:55%;" id="upsell_ids" name="upsell_ids[]" data-placeholder="Search for a product&hellip;">{upsell_opts}</select></p>
<p class="form-field hide_if_grouped hide_if_external"><label for="crosssell_ids">Cross-sells</label>
<select class="wc-product-search" multiple="multiple" style="width:55%;" id="crosssell_ids" name="crosssell_ids[]" data-placeholder="Search for a product&hellip;">{crosssell_opts}</select></p>
</div>
</div>

<div id="product_attributes" class="panel wc-metaboxes-wrapper hidden">
<div class="toolbar toolbar-top">
<span class="expand-close"><a href="#" class="expand_all">Expand</a> / <a href="#" class="close_all">Close</a></span>
<div class="actions">
<button type="button" class="button add_custom_attribute" id="wprs-add-custom-attr">Add new</button>
<select id="wprs-global-attr-select" class="wc-attribute-search">{global_attr_opts}</select>
</div>
</div>
<div class="product_attributes wc-metaboxes" id="wprs-product-attributes-list">{attr_boxes}</div>
<div class="toolbar toolbar-buttons">
<button type="submit" class="button save_attributes button-primary">Save attributes</button>
</div>
</div>

<div id="variable_product_options" class="panel wc-metaboxes-wrapper hidden">
<div id="variable_product_options_inner">{variations_panel_inner}</div>
</div>

<div id="advanced_product_data" class="panel woocommerce_options_panel hidden">
<div class="options_group hide_if_external hide_if_grouped">
<p class="form-field _purchase_note_field"><label for="_purchase_note">Purchase note</label><textarea class="short" name="_purchase_note" id="_purchase_note" rows="2" cols="20"></textarea></p>
</div>
<div class="options_group">
<p class="form-field menu_order_field"><label for="menu_order">Menu order</label><input type="number" class="short" name="menu_order" id="menu_order" value="{menu_order}" step="1" /></p>
</div>
<div class="options_group reviews">
<p class="form-field comment_status_field"><label for="comment_status">Enable reviews</label><input type="checkbox" name="comment_status" id="comment_status" value="open" checked="checked" class="checkbox" /></p>
</div>
</div>
<div class="clear"></div>
</div>"##,
        ext_url = esc(&prod.external_url),
        btn_txt = esc(&prod.button_text),
        cur_sym = esc(cur_sym),
        reg_price_str = esc(&reg_price_str),
        sale_price_str = esc(&sale_price_str),
        sale_from = esc(&prod.date_on_sale_from),
        sale_to = esc(&prod.date_on_sale_to),
        ts_tax = if prod.tax_status == "taxable" {
            r##" selected="selected""##
        } else {
            ""
        },
        ts_ship = if prod.tax_status == "shipping" {
            r##" selected="selected""##
        } else {
            ""
        },
        ts_none = if prod.tax_status == "none" {
            r##" selected="selected""##
        } else {
            ""
        },
        sku = esc(&prod.sku),
        gtin = esc(&gtin),
        ms_chk = if prod.manage_stock {
            r##" checked="checked""##
        } else {
            ""
        },
        stock_qty = prod.stock_quantity,
        bo_no = if prod.backorders == "no" || prod.backorders.is_empty() {
            r##" checked="checked""##
        } else {
            ""
        },
        bo_not = if prod.backorders == "notify" {
            r##" checked="checked""##
        } else {
            ""
        },
        bo_yes = if prod.backorders == "yes" {
            r##" checked="checked""##
        } else {
            ""
        },
        ss_in = if prod.stock_status == "instock" || prod.stock_status.is_empty() {
            r##" checked="checked""##
        } else {
            ""
        },
        ss_out = if prod.stock_status == "outofstock" {
            r##" checked="checked""##
        } else {
            ""
        },
        ss_bo = if prod.stock_status == "onbackorder" {
            r##" checked="checked""##
        } else {
            ""
        },
        w_unit = esc(&settings.weight_unit),
        d_unit = esc(&settings.dimension_unit),
        weight = if prod.weight_grams > 0 {
            prod.weight_grams.to_string()
        } else {
            String::new()
        },
        len = if prod.length_mm > 0 {
            prod.length_mm.to_string()
        } else {
            String::new()
        },
        wid = if prod.width_mm > 0 {
            prod.width_mm.to_string()
        } else {
            String::new()
        },
        hei = if prod.height_mm > 0 {
            prod.height_mm.to_string()
        } else {
            String::new()
        },
        menu_order = prod.menu_order,
    );
    html.push_str(&render_postbox(
        "woocommerce-product-data",
        &product_data_title_html,
        "Product data",
        "",
        &product_data_inside,
    ));

    // 2. #postcustom (Custom Fields metabox)
    let list_table_style = if custom_fields.is_empty() {
        r##" style="display: none;""##
    } else {
        ""
    };
    let mut meta_rows = String::new();
    for cf in &custom_fields {
        let _ = write!(
            meta_rows,
            r##"<tr id="meta-{mid}"><td class="left"><input type="text" value="{k}" readonly="readonly" />
<div class="submit"><button type="button" class="button deletemeta button-small" data-meta-id="{mid}">Delete</button></div></td>
<td><textarea rows="2" cols="30" readonly="readonly">{v}</textarea></td></tr>"##,
            mid = cf.id,
            k = esc(&cf.key),
            v = esc(&cf.value),
        );
    }
    let postcustom_inside = format!(
        r##"<div id="postcustomstuff">
<div id="ajax-response"></div>
<table id="list-table"{list_table_style}>
<thead><tr><th class="left">Name</th><th>Value</th></tr></thead>
<tbody id="the-list" data-wp-lists="list:meta">{meta_rows}</tbody>
</table>
<p><strong>Add Custom Field:</strong></p>
<table id="newmeta">
<thead><tr><th class="left"><label for="metakeyselect">Name</label></th><th><label for="metavalue">Value</label></th></tr></thead>
<tbody><tr>
<td id="newmetaleft" class="left">
<select id="metakeyselect" name="metakeyselect">
<option value="#NONE#">&mdash; Select &mdash;</option>
<option value="total_sales">total_sales</option>
<option value="_material">_material</option>
<option value="_warranty">_warranty</option>
</select>
<input class="hidden" type="text" id="metakeyinput" name="metakeyinput" value="" aria-label="New custom field name" />
<button type="button" id="newmeta-button" class="button button-small hide-if-no-js" onclick="var i=document.getElementById('metakeyinput'),s=document.getElementById('metakeyselect'),e=document.getElementById('enternew'),c=document.getElementById('cancelnew');i.classList.toggle('hidden');s.classList.toggle('hidden');e.classList.toggle('hidden');c.classList.toggle('hidden');">
<span id="enternew">Enter new</span><span id="cancelnew" class="hidden">Cancel</span>
</button>
</td>
<td><textarea id="metavalue" name="metavalue" rows="2" cols="25"></textarea></td>
</tr></tbody>
</table>
<div class="submit add-custom-field"><input type="submit" name="addmeta" id="newmeta-submit" class="button" value="Add Custom Field" /></div>
</div>
<p>Custom fields can be used to add extra metadata to a product that you can use in your theme.</p>"##
    );
    html.push_str(&render_postbox(
        "postcustom",
        "Custom Fields",
        "Custom Fields",
        "hide-if-js",
        &postcustom_inside,
    ));

    // 3. #postexcerpt (Product short description)
    let short_desc_inside = format!(
        r##"<div id="wp-excerpt-wrap" class="wp-core-ui wp-editor-wrap tmce-active"><style>#wp-excerpt-editor-container .wp-editor-area{{height:175px; width:100%;}}</style>
<div id="wp-excerpt-editor-tools" class="wp-editor-tools hide-if-no-js"><div id="wp-excerpt-media-buttons" class="wp-media-buttons"><button type="button" class="button insert-media add_media" data-editor="excerpt" aria-haspopup="dialog" aria-controls="wp-media-modal"><span class="wp-media-buttons-icon" aria-hidden="true"></span> Add Media</button></div>
<div class="wp-editor-tabs"><button type="button" id="excerpt-tmce" aria-pressed="true" class="wp-switch-editor switch-tmce" data-wp-editor-id="excerpt">Visual</button>
<button type="button" id="excerpt-html" class="wp-switch-editor switch-html" data-wp-editor-id="excerpt">Code</button>
</div>
</div>
<div id="wp-excerpt-editor-container" class="wp-editor-container"><div id="qt_excerpt_toolbar" class="quicktags-toolbar hide-if-no-js"></div><textarea class="wp-editor-area" rows="20" autocomplete="off" cols="40" name="excerpt" id="excerpt">{}</textarea></div>
</div>"##,
        esc(&prod.short_description)
    );
    html.push_str(&render_postbox(
        "postexcerpt",
        "Product short description",
        "Product short description",
        "",
        &short_desc_inside,
    ));

    html.push_str(
        r##"</div><div id="advanced-sortables" class="meta-box-sortables"></div></div>
</div>
<br class="clear" />
</div>
</form>
</div>"##,
    );

    footer_html.push_str(&product_edit_fallback_js(prod.id, &nonce));
    footer_html.push_str(&classic_editor_scripts(&["content", "excerpt"]));
    footer_html.push_str(&crate::wc_settings_js::media_library_modal_html(cx));
    footer_html.push_str(PRODUCT_IMAGE_PICKER_JS);

    AdminPageResponse::Page {
        body_classes: vec![
            "woocommerce-page".into(),
            "woocommerce-admin-page".into(),
            "woocommerce-embed-page".into(),
            if is_new {
                "product-add".into()
            } else {
                "product-edit".into()
            },
            if is_new {
                "post-new-php".into()
            } else {
                "post-php".into()
            },
            "post-type-product".into(),
            "wc-wp-version-gte-53".into(),
            "wc-wp-version-gte-55".into(),
            "wc-wp-version-gte-70".into(),
        ],
        head_html,
        content: html,
        footer_html,
    }
}

fn products_list_js(nonce: &str) -> String {
    format!(
        r##"<script>
(function(){{
  window.inlineEditPost = window.inlineEditPost || {{ revert: function(){{}} }};
  window.woocommerce_quick_edit = window.woocommerce_quick_edit || {{ strings: {{ allow_reviews: 'Allow reviews' }} }};
  var sa = document.getElementById('cb-select-all-1');
  if (sa) sa.addEventListener('change', function(){{
    document.querySelectorAll('#the-list input[type="checkbox"]').forEach(function(cb){{ cb.checked = sa.checked; }});
  }});
  var fbtn = document.getElementById('post-query-submit');
  if (fbtn) fbtn.addEventListener('click', function(){{
    var qs = new URLSearchParams({{ page: 'wc-products' }});
    ['product_cat','dropdown_product_type','dropdown_stock_status','product_brand'].forEach(function(id){{
      var el = document.getElementById(id);
      if (el && el.value) qs.set(el.name, el.value);
    }});
    window.location = '/wp-admin/admin.php?' + qs.toString();
  }});
  document.querySelectorAll('.wprs-quick-edit-btn').forEach(function(btn){{
    btn.addEventListener('click', function(){{
      var pid = btn.dataset.productId;
      var inl = document.getElementById('inline_' + pid);
      var wci = document.getElementById('woocommerce_inline_' + pid);
      var box = document.getElementById('wprs-quick-edit-modal');
      if (!box || !inl || !wci) return;
      var txt = function(root, cls){{ var e = root.querySelector('.' + cls); return e ? e.textContent : ''; }};
      document.getElementById('qe_product_id').value = pid;
      document.getElementById('qe_title').value = txt(inl, 'post_title');
      document.getElementById('qe_slug').value = txt(inl, 'post_name');
      document.getElementById('qe_status').value = txt(inl, '_status') || 'publish';
      document.getElementById('qe_sku').value = txt(wci, 'sku');
      document.getElementById('qe_price').value = txt(wci, 'regular_price');
      document.getElementById('qe_sale').value = txt(wci, 'sale_price');
      document.getElementById('qe_stock_status').value = txt(wci, 'stock_status') || 'instock';
      document.getElementById('qe_stock').value = txt(wci, 'stock');
      document.getElementById('qe_manage_stock').checked = (txt(wci, 'manage_stock') === 'yes');
      box.style.display = 'block';
      box.scrollIntoView({{ behavior: 'smooth', block: 'nearest' }});
    }});
  }});
  var cancel = document.getElementById('qe_cancel');
  if (cancel) cancel.addEventListener('click', function(){{
    var box = document.getElementById('wprs-quick-edit-modal');
    if (box) box.style.display = 'none';
  }});
  function openBulkEdit(){{
    var checked = Array.prototype.slice.call(document.querySelectorAll('#the-list input[name="post[]"]:checked'));
    if (!checked.length) return false;
    var box = document.getElementById('wprs-bulk-edit-modal');
    var listEl = document.getElementById('be_selected_list');
    var idsInput = document.getElementById('be_product_ids');
    if (!box || !listEl || !idsInput) return false;
    function syncSelected(){{
      var cur = Array.prototype.slice.call(document.querySelectorAll('#the-list input[name="post[]"]:checked'));
      idsInput.value = cur.map(function(cb){{ return cb.value; }}).join(',');
      listEl.innerHTML = '';
      if (!cur.length) {{ box.style.display = 'none'; return; }}
      cur.forEach(function(cb){{
        var tr = cb.closest('tr');
        var titleEl = tr ? tr.querySelector('a.row-title') : null;
        var title = titleEl ? titleEl.textContent : ('Product #' + cb.value);
        var chip = document.createElement('span');
        chip.style.cssText = 'display:inline-flex;align-items:center;gap:4px;padding:2px 8px;background:#fff;border:1px solid #c3c4c7;border-radius:3px;font-size:12px;';
        var rm = document.createElement('button');
        rm.type = 'button'; rm.textContent = '\u00d7'; rm.title = 'Remove from bulk edit';
        rm.style.cssText = 'border:0;background:none;cursor:pointer;color:#b32d2e;font-weight:700;padding:0 2px;font-size:14px;line-height:1;';
        rm.addEventListener('click', function(){{ cb.checked = false; syncSelected(); }});
        chip.appendChild(rm);
        chip.appendChild(document.createTextNode(title));
        listEl.appendChild(chip);
      }});
    }}
    syncSelected();
    var qe = document.getElementById('wprs-quick-edit-modal');
    if (qe) qe.style.display = 'none';
    box.style.display = 'block';
    box.scrollIntoView({{ behavior: 'smooth', block: 'nearest' }});
    return true;
  }}
  ['doaction','doaction2'].forEach(function(btnId){{
    var b = document.getElementById(btnId);
    if (!b) return;
    b.addEventListener('click', function(e){{
      var selId = btnId === 'doaction' ? 'bulk-action-selector-top' : 'bulk-action-selector-bottom';
      var sel = document.getElementById(selId);
      if (sel && sel.value === 'edit') {{
        e.preventDefault();
        openBulkEdit();
      }}
    }});
  }});
  var beCancel = document.getElementById('be_cancel');
  if (beCancel) beCancel.addEventListener('click', function(){{
    var box = document.getElementById('wprs-bulk-edit-modal');
    if (box) box.style.display = 'none';
  }});
  document.querySelectorAll('.wprs-feature-toggle').forEach(function(a){{
    a.addEventListener('click', function(e){{
      e.preventDefault();
      var f = document.createElement('form');
      f.method = 'post'; f.action = '/wp-admin/admin.php?page=wc-products';
      [['wprs_commerce_nonce','{nonce}'],['_wpnonce','{nonce}'],['op','toggle_featured'],['product_id',a.dataset.productId]].forEach(function(kv){{
        var i = document.createElement('input'); i.type='hidden'; i.name=kv[0]; i.value=kv[1]; f.appendChild(i);
      }});
      document.body.appendChild(f); f.submit();
    }});
  }});
}})();
</script>"##,
        nonce = esc(nonce)
    )
}

/// `_WP_Editors::editor_js()` for the classic TinyMCE + Quicktags editors (`wp_editor()`),
/// including `tinyMCEPreInit` exactly as WordPress 7.1 prints it for the product screen.
fn classic_editor_scripts(ids: &[&str]) -> String {
    let mce_for = |id: &str| -> String {
        let (resize, toolbar1, extra) = if id == "content" {
            (
                "false",
                "formatselect,bold,italic,bullist,numlist,blockquote,alignleft,aligncenter,alignright,link,wp_more,spellchecker,wp_adv,dfw",
                ",wp_autoresize_on:true,add_unload_trigger:false",
            )
        } else {
            (
                "\"vertical\"",
                "formatselect,bold,italic,bullist,numlist,blockquote,alignleft,aligncenter,alignright,link,wp_more,spellchecker,fullscreen,wp_adv",
                "",
            )
        };
        format!(
            "'{id}':{{theme:\"modern\",skin:\"lightgray\",language:\"en\",formats:{{alignleft: [{{selector: \"p,h1,h2,h3,h4,h5,h6,td,th,div,ul,ol,li\", styles: {{textAlign:\"left\"}}}},{{selector: \"img,table,dl.wp-caption\", classes: \"alignleft\"}}],aligncenter: [{{selector: \"p,h1,h2,h3,h4,h5,h6,td,th,div,ul,ol,li\", styles: {{textAlign:\"center\"}}}},{{selector: \"img,table,dl.wp-caption\", classes: \"aligncenter\"}}],alignright: [{{selector: \"p,h1,h2,h3,h4,h5,h6,td,th,div,ul,ol,li\", styles: {{textAlign:\"right\"}}}},{{selector: \"img,table,dl.wp-caption\", classes: \"alignright\"}}],strikethrough: {{inline: \"del\"}}}},relative_urls:false,remove_script_host:false,convert_urls:false,browser_spellcheck:true,fix_list_elements:true,entities:\"38,amp,60,lt,62,gt\",entity_encoding:\"raw\",keep_styles:false,cache_suffix:\"wp-mce-49110-20250317\",resize:{resize},menubar:false,branding:false,preview_styles:\"font-family font-size font-weight font-style text-decoration text-transform\",end_container_on_empty_block:true,wpeditimage_html5_captions:true,wp_lang_attr:\"en-US\",content_css:\"/wp-includes/css/dashicons.min.css?ver=7.1.5,/wp-includes/js/tinymce/skins/wordpress/wp-content.css?ver=7.1.5\",plugins:\"charmap,colorpicker,hr,lists,media,paste,tabfocus,textcolor,fullscreen,wordpress,wpautoresize,wpeditimage,wpemoji,wpgallery,wplink,wpdialogs,wptextpattern,wpview\",selector:\"#{id}\",wpautop:true,indent:false,toolbar1:\"{toolbar1}\",toolbar2:\"strikethrough,hr,forecolor,pastetext,removeformat,charmap,outdent,indent,undo,redo,wp_help\",toolbar3:\"\",toolbar4:\"\",tabfocus_elements:\":prev,:next\",body_class:\"{id} post-type-product locale-en-us\"{extra}}}"
        )
    };
    let mce_init = ids
        .iter()
        .map(|id| mce_for(id))
        .collect::<Vec<_>>()
        .join(",");
    let qt_init = ids
        .iter()
        .map(|id| {
            let buttons = if *id == "content" {
                "strong,em,link,block,del,ins,img,ul,ol,li,code,more,close,dfw"
            } else {
                "em,strong,link"
            };
            format!("'{id}':{{id:\"{id}\",buttons:\"{buttons}\"}}")
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r##"<script>window.userSettings = window.userSettings || {{"url":"/","uid":"0","time":"0","secure":""}};</script>
<script src="/wp-includes/js/utils.min.js?ver=7.1.5" id="utils-js"></script>
<script src="/wp-admin/js/editor.min.js?ver=7.1.5" id="editor-js"></script>
<script id="editor-js-after">window.wp = window.wp || {{}}; window.wp.oldEditor = window.wp.editor;</script>
<script id="quicktags-js-extra">var quicktagsL10n = {QUICKTAGS_L10N};</script>
<script src="/wp-includes/js/quicktags.min.js?ver=7.1.5" id="quicktags-js"></script>
<script id="wplink-js-extra">var wpLinkL10n = {{"title":"Insert/edit link","update":"Update","save":"Add Link","noTitle":"(no title)","noMatchesFound":"No results found.","linkSelected":"Link selected.","linkInserted":"Link inserted.","minInputLength":"3"}};</script>
<script src="/wp-includes/js/wplink.min.js?ver=7.1.5" id="wplink-js"></script>
<script>tinyMCEPreInit = {{baseURL: "/wp-includes/js/tinymce", suffix: ".min", dragDropUpload: true, mceInit: {{{mce_init}}}, qtInit: {{{qt_init}}}, ref: {{plugins:"charmap,colorpicker,hr,lists,media,paste,tabfocus,textcolor,fullscreen,wordpress,wpautoresize,wpeditimage,wpemoji,wpgallery,wplink,wpdialogs,wptextpattern,wpview",theme:"modern",language:"en"}}, load_ext: function(url,lang){{var sl=tinymce.ScriptLoader;sl.markDone(url+'/langs/'+lang+'.js');sl.markDone(url+'/langs/'+lang+'_dlg.js');}}}};</script>
<script>
(function(){{
  function patchProto(et) {{
    if (!et || et.__wprsUnloadPatched) return;
    et.__wprsUnloadPatched = true;
    var orig = et.addEventListener;
    et.addEventListener = function(type, fn, opts) {{
      return orig.call(this, type === 'unload' ? 'pagehide' : type, fn, opts);
    }};
  }}
  patchProto(EventTarget.prototype);
  var origAppend = Node.prototype.appendChild;
  if (origAppend && !Node.prototype.__wprsIframePatched) {{
    Node.prototype.__wprsIframePatched = true;
    Node.prototype.appendChild = function(node) {{
      var res = origAppend.call(this, node);
      if (node && node.tagName === 'IFRAME') {{
        try {{ if (node.contentWindow && node.contentWindow.EventTarget) patchProto(node.contentWindow.EventTarget.prototype); }} catch(_e) {{}}
      }}
      return res;
    }};
  }}
}})();
</script>
<script src="/wp-includes/js/tinymce/wp-tinymce.js?ver=49110-20250317" id="wp-tinymce-js"></script>
<script>
(function() {{
  var initialized = [];
  var initialize = function() {{
    var init, id, inPostbox, $wrap;
    var readyState = document.readyState;
    if ( readyState !== 'complete' && readyState !== 'interactive' ) {{ return; }}
    for ( id in tinyMCEPreInit.mceInit ) {{
      if ( initialized.indexOf( id ) > -1 ) {{ continue; }}
      init = tinyMCEPreInit.mceInit[id];
      $wrap = tinymce.$( '#wp-' + id + '-wrap' );
      inPostbox = $wrap.parents( '.postbox' ).length > 0;
      if ( ! init.wp_skip_init && ( $wrap.hasClass( 'tmce-active' ) || ! tinyMCEPreInit.qtInit.hasOwnProperty( id ) ) && ( readyState === 'complete' || ( ! inPostbox && readyState === 'interactive' ) ) ) {{
        tinymce.init( init );
        initialized.push( id );
        if ( ! window.wpActiveEditor ) {{ window.wpActiveEditor = id; }}
      }}
    }}
  }};
  if ( typeof tinymce !== 'undefined' ) {{
    if ( document.readyState === 'complete' ) {{ initialize(); }} else {{ document.addEventListener( 'readystatechange', initialize ); }}
  }}
  if ( typeof quicktags !== 'undefined' ) {{
    for ( var qid in tinyMCEPreInit.qtInit ) {{
      quicktags( tinyMCEPreInit.qtInit[qid] );
      if ( ! window.wpActiveEditor ) {{ window.wpActiveEditor = qid; }}
    }}
  }}
}}());
</script>
"##
    )
}

/// `quicktagsL10n` exactly as WordPress 7.1 localizes it.
const QUICKTAGS_L10N: &str = r#"{"closeAllOpenTags":"Close all open tags","closeTags":"close tags","enterURL":"Enter the URL","enterImageURL":"Enter the URL of the image","enterImageDescription":"Enter a description of the image","textdirection":"text direction","toggleTextdirection":"Switch Editor Text Direction","dfw":"Distraction-free writing mode","strong":"Bold","strongClose":"Close bold tag","em":"Italic","emClose":"Close italic tag","link":"Insert link","blockquote":"Blockquote","blockquoteClose":"Close blockquote tag","del":"Deleted text (strikethrough)","delClose":"Close deleted text tag","ins":"Inserted text","insClose":"Close inserted text tag","image":"Insert image","ul":"Bulleted list","ulClose":"Close bulleted list tag","ol":"Numbered list","olClose":"Close numbered list tag","li":"List item","liClose":"Close list item tag","code":"Code","codeClose":"Close code tag","more":"Insert Read More tag"}"#;

/// Product image / gallery pickers backed by the native WPRS Media Library modal
/// (`window.wprsOpenMediaModal`), supporting Media Library browse, direct file upload,
/// multi-select gallery additions, and external URL insertion.
const PRODUCT_IMAGE_PICKER_JS: &str = r##"<script id="wprs-product-image-picker">
(function(){
  var imgBox = document.getElementById('postimagediv');
  function renderImage(url){
    var inside = imgBox && imgBox.querySelector('.inside');
    if (!inside) return;
    var esc = function(v){ var d=document.createElement('div'); d.textContent=v; return d.innerHTML.replace(/"/g,'&quot;'); };
    if (url) {
      inside.innerHTML = '<p class="hide-if-no-js"><a href="#" id="set-post-thumbnail" role="button" aria-describedby="set-post-thumbnail-desc"><img width="266" height="266" src="'+esc(url)+'" class="attachment-266x266 size-266x266" alt="" /></a></p><p class="hide-if-no-js howto" id="set-post-thumbnail-desc">Click the image to edit or update</p><p class="hide-if-no-js"><a href="#" id="remove-post-thumbnail">Remove product image</a></p><input type="hidden" id="_thumbnail_id" name="_thumbnail_id" value="0" /><input type="hidden" id="_product_image_url" name="_product_image_url" value="'+esc(url)+'" />';
    } else {
      inside.innerHTML = '<p class="hide-if-no-js"><a href="#" id="set-post-thumbnail" role="button">Set product image</a></p><input type="hidden" id="_thumbnail_id" name="_thumbnail_id" value="-1" /><input type="hidden" id="_product_image_url" name="_product_image_url" value="" />';
    }
  }
  function syncGalleryTextarea(list, ta){
    ta.value = Array.prototype.map.call(list.querySelectorAll('li.image'), function(li){ return li.getAttribute('data-url') || ''; }).filter(Boolean).join('\n');
  }
  function appendGalleryItem(list, item){
    var url = (item && item.url ? item.url : '').trim();
    if (!url) return;
    var li2 = document.createElement('li'); li2.className = 'image';
    li2.setAttribute('data-attachment_id', String(item.id || 0));
    li2.setAttribute('data-url', url);
    var img = document.createElement('img'); img.width = 150; img.height = 150; img.src = url; img.className = 'attachment-thumbnail size-thumbnail';
    li2.appendChild(img);
    var ul = document.createElement('ul'); ul.className = 'actions'; ul.innerHTML = '<li><a href="#" class="delete tips" data-tip="Delete image">Delete</a></li>';
    li2.appendChild(ul); list.appendChild(li2);
  }
  document.addEventListener('click', function(e){
    var t = e.target.closest ? e.target.closest('#set-post-thumbnail, #remove-post-thumbnail, .add_product_images a, #product_images_container .actions a.delete') : null;
    if (!t) return;
    e.preventDefault(); e.stopImmediatePropagation();
    if (t.id === 'set-post-thumbnail') {
      var cur = document.getElementById('_product_image_url');
      if (typeof window.wprsOpenMediaModal === 'function') {
        window.wprsOpenMediaModal({
          title: 'Product image',
          buttonText: 'Set product image',
          multiple: false,
          currentUrl: cur ? cur.value : '',
          onSelect: function(items){ if (items && items[0] && items[0].url) renderImage(items[0].url); }
        });
      }
    } else if (t.id === 'remove-post-thumbnail') {
      renderImage('');
    } else {
      var ta = document.getElementById('_product_gallery_urls');
      var list = document.querySelector('#product_images_container ul.product_images');
      if (!ta || !list) return;
      if (t.classList.contains('delete')) {
        var li = t.closest('li.image'); if (li) li.remove();
        syncGalleryTextarea(list, ta);
      } else if (typeof window.wprsOpenMediaModal === 'function') {
        window.wprsOpenMediaModal({
          title: 'Add images to product gallery',
          buttonText: 'Add to gallery',
          multiple: true,
          onSelect: function(items){
            (items || []).forEach(function(it){ appendGalleryItem(list, it); });
            syncGalleryTextarea(list, ta);
          }
        });
      }
    }
  }, true);
})();
</script>"##;

fn product_edit_fallback_js(product_id: i64, nonce: &str) -> String {
    format!(
        r##"<script>
(function(){{
  // Postbox collapse toggle
  document.querySelectorAll('.postbox .handlediv').forEach(function(btn){{
    btn.addEventListener('click', function(){{
      var box = btn.closest('.postbox');
      if (!box) return;
      var closed = box.classList.toggle('closed');
      btn.setAttribute('aria-expanded', String(!closed));
    }});
  }});
  // Product data tabs & type visibility (works cleanly even without jQuery)
  function refreshProductTypeUI() {{
    var sel = document.getElementById('product-type');
    var ptype = sel ? sel.value : 'simple';
    var isVirt = !!(document.getElementById('_virtual') && document.getElementById('_virtual').checked);
    var isDl = !!(document.getElementById('_downloadable') && document.getElementById('_downloadable').checked);
    var wrap = document.getElementById('woocommerce-product-data');
    if (!wrap) return;
    wrap.querySelectorAll('.show_if_simple, .show_if_grouped, .show_if_external, .show_if_variable, .show_if_downloadable, .hide_if_grouped, .hide_if_external, .hide_if_virtual, .hide_if_variable').forEach(function(el){{
      var show = true;
      var hasShow = el.classList.contains('show_if_simple') || el.classList.contains('show_if_grouped') || el.classList.contains('show_if_external') || el.classList.contains('show_if_variable') || el.classList.contains('show_if_downloadable');
      if (hasShow) {{
        show = (el.classList.contains('show_if_' + ptype)) || (isDl && el.classList.contains('show_if_downloadable'));
      }}
      if (el.classList.contains('hide_if_' + ptype)) show = false;
      if (isVirt && el.classList.contains('hide_if_virtual')) show = false;
      el.style.display = show ? '' : 'none';
    }});
  }}
  var ptSel = document.getElementById('product-type');
  if (ptSel) ptSel.addEventListener('change', refreshProductTypeUI);
  var vCb = document.getElementById('_virtual');
  if (vCb) vCb.addEventListener('change', refreshProductTypeUI);
  var dCb = document.getElementById('_downloadable');
  if (dCb) dCb.addEventListener('change', refreshProductTypeUI);
  refreshProductTypeUI();

  document.querySelectorAll('#woocommerce-product-data ul.product_data_tabs a').forEach(function(a){{
    a.addEventListener('click', function(e){{
      e.preventDefault();
      var target = a.getAttribute('href');
      document.querySelectorAll('#woocommerce-product-data ul.product_data_tabs li').forEach(function(li){{ li.classList.remove('active'); }});
      a.parentElement.classList.add('active');
      document.querySelectorAll('#woocommerce-product-data .panel').forEach(function(p){{ p.style.display = 'none'; p.classList.add('hidden'); }});
      var panel = document.querySelector(target);
      if (panel) {{ panel.style.display = 'block'; panel.classList.remove('hidden'); }}
    }});
  }});

  var addDl = document.getElementById('wprs-add-download-row');
  if (addDl) addDl.addEventListener('click', function(e){{
    e.preventDefault();
    var tb = document.getElementById('wprs-downloadable-rows');
    if (!tb) return;
    var tr = document.createElement('tr');
    tr.innerHTML = '<td class="sort"></td><td class="file_name"><input type="text" class="input_text" placeholder="File name" name="_wc_file_names[]" value="" /></td><td class="file_url"><input type="text" class="input_text" placeholder="https://" name="_wc_file_urls[]" value="" /></td><td width="1%"><a href="#" class="delete" onclick="this.closest(\'tr\').remove();return false;">Delete</a></td>';
    tb.appendChild(tr);
  }});

  function appendAttrBox(name) {{
    var list = document.getElementById('wprs-product-attributes-list');
    if (!list) return;
    var div = document.createElement('div');
    div.className = 'woocommerce_attribute wc-metabox open';
    div.innerHTML = '<h3><a href="#" class="remove_row delete" onclick="this.closest(\'.woocommerce_attribute\').remove();return false;">Remove</a><strong class="attribute_name">' + (name || 'New attribute') + '</strong></h3><div class="woocommerce_attribute_data wc-metabox-content"><table cellpadding="0" cellspacing="0"><tbody><tr><td class="attribute_name"><label>Name:</label><input type="text" class="attribute_name" name="attribute_names[]" value="' + (name || '') + '" /></td><td rowspan="3"><label>Value(s):</label><textarea name="attribute_values[]" cols="5" rows="4" placeholder="Use | to separate options"></textarea></td></tr><tr><td><label><input type="checkbox" name="attribute_visibility[]" value="1" checked="checked" /> Visible on the product page</label></td></tr><tr><td><label><input type="checkbox" name="attribute_variation[]" value="1" /> Used for variations</label></td></tr></tbody></table></div>';
    list.appendChild(div);
  }}
  var addAttrBtn = document.getElementById('wprs-add-custom-attr');
  if (addAttrBtn) addAttrBtn.addEventListener('click', function(){{ appendAttrBox(''); }});
  var gAttrSel = document.getElementById('wprs-global-attr-select');
  if (gAttrSel) gAttrSel.addEventListener('change', function(){{ if (gAttrSel.value) {{ appendAttrBox(gAttrSel.value); gAttrSel.value = ''; }} }});

  function submitOp(op, extra) {{
    var f = document.createElement('form');
    f.method = 'post'; f.action = window.location.href;
    var add = function(k, v) {{ var i = document.createElement('input'); i.type='hidden'; i.name=k; i.value=v; f.appendChild(i); }};
    add('wprs_commerce_nonce', '{nonce}'); add('_wpnonce', '{nonce}'); add('post_ID', '{product_id}'); add('op', op);
    Object.keys(extra || {{}}).forEach(function(k){{ add(k, extra[k]); }});
    document.body.appendChild(f); f.submit();
  }}
  var genVar = document.getElementById('wprs-gen-variations');
  if (genVar && {product_id} > 0) genVar.addEventListener('click', function(){{ submitOp('generate_variations', {{}}); }});
  var addVar = document.getElementById('wprs-add-variation');
  if (addVar && {product_id} > 0) addVar.addEventListener('click', function(){{
    submitOp('add_variation', {{
      var_attributes: (document.getElementById('wprs_var_attrs') || {{}}).value || '',
      var_sku: (document.getElementById('wprs_var_sku') || {{}}).value || '',
      var_regular_price: (document.getElementById('wprs_var_price') || {{}}).value || '0',
      var_stock: (document.getElementById('wprs_var_stock') || {{}}).value || '0'
    }});
  }});
  document.querySelectorAll('.wprs-del-variation').forEach(function(a){{
    a.addEventListener('click', function(e){{ e.preventDefault(); submitOp('delete_variation', {{ variation_id: a.dataset.variationId }}); }});
  }});
  document.querySelectorAll('#postcustom button.deletemeta').forEach(function(btn){{
    btn.addEventListener('click', function(){{ submitOp('delete_meta', {{ meta_id: btn.dataset.metaId }}); }});
  }});
}})();
</script>"##,
        nonce = esc(nonce)
    )
}
