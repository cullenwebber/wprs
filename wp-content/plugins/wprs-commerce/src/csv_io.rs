//! WooCommerce-compatible CSV product importer and exporter (RFC 4180).

use crate::catalog::{
    DownloadFile, Product, ProductAttribute, ProductCategory, ProductFilter, ProductType,
    ProductVariation, create_category, create_product, create_variation, get_product,
    list_categories, list_products, list_variations, update_product,
};
use crate::money::{cents_to_decimal_str, parse_decimal_to_cents};
use crate::settings::load_settings;
use crate::tags_attrs::{
    ProductTag, create_tag, get_product_relations, get_product_tags, list_tags,
    set_product_relations, set_product_tags,
};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use wprs_sdk::PluginHost;

pub const CSV_HEADERS: &[&str] = &[
    "ID",
    "Type",
    "SKU",
    "Name",
    "Published",
    "Is featured?",
    "Visibility in catalog",
    "Short description",
    "Description",
    "In stock?",
    "Stock",
    "Backorders allowed?",
    "Weight (g)",
    "Sale price",
    "Regular price",
    "Categories",
    "Images",
    "Download 1 name",
    "Download 1 URL",
    "External URL",
    "Button text",
    "Virtual",
    "Downloadable",
    "Parent",
    "Tags",
    "Tax class",
    "Shipping class",
    "Upsells",
    "Cross-sells",
    "Attribute 1 name",
    "Attribute 1 value(s)",
    "Attribute 2 name",
    "Attribute 2 value(s)",
];

#[derive(Debug, Clone, Default, Serialize)]
pub struct CsvImportReport {
    pub created: usize,
    pub updated: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

/// Export all non-trashed products (including variations, tags, tax/shipping classes,
/// upsells, cross-sells, and attributes) to a WooCommerce-compatible UTF-8 CSV (with BOM for Excel).
pub fn export_products_csv<C: PluginHost>(cx: &mut C) -> Result<Vec<u8>, String> {
    let settings = load_settings(cx);
    let cats = list_categories(cx)?;
    let cat_map: HashMap<i64, String> = cats.into_iter().map(|c| (c.id, c.name)).collect();

    // Collect all products first so upsell/cross-sell IDs can be resolved to SKUs.
    let mut all_products: Vec<Product> = Vec::new();
    let mut page = 1usize;
    loop {
        let res = list_products(
            cx,
            &ProductFilter {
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

    let id_to_ref: HashMap<i64, String> = all_products
        .iter()
        .map(|p| {
            let r = if p.sku.is_empty() {
                format!("id:{}", p.id)
            } else {
                p.sku.clone()
            };
            (p.id, r)
        })
        .collect();

    let mut out = String::from("\u{FEFF}");
    out.push_str(&format_csv_row(CSV_HEADERS));

    for p in &all_products {
        let cat_names = p
            .category_ids
            .iter()
            .filter_map(|id| cat_map.get(id))
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let mut imgs = Vec::new();
        if !p.image_url.is_empty() {
            imgs.push(p.image_url.clone());
        }
        imgs.extend(p.gallery.iter().cloned());
        let images_str = imgs.join(", ");

        let (dl_name, dl_url) = p
            .downloads
            .first()
            .map(|d| (d.name.clone(), d.file.clone()))
            .unwrap_or_default();

        let tags_str = get_product_tags(cx, p.id)?
            .into_iter()
            .map(|t| t.name)
            .collect::<Vec<_>>()
            .join(", ");

        let upsells_str = get_product_relations(cx, p.id, "upsell")?
            .into_iter()
            .map(|rid| {
                id_to_ref
                    .get(&rid)
                    .cloned()
                    .unwrap_or_else(|| format!("id:{rid}"))
            })
            .collect::<Vec<_>>()
            .join(", ");

        let cross_sells_str = get_product_relations(cx, p.id, "cross_sell")?
            .into_iter()
            .map(|rid| {
                id_to_ref
                    .get(&rid)
                    .cloned()
                    .unwrap_or_else(|| format!("id:{rid}"))
            })
            .collect::<Vec<_>>()
            .join(", ");

        let (attr1_name, attr1_vals) = p
            .attributes
            .first()
            .map(|a| (a.name.clone(), a.options.join(", ")))
            .unwrap_or_default();
        let (attr2_name, attr2_vals) = p
            .attributes
            .get(1)
            .map(|a| (a.name.clone(), a.options.join(", ")))
            .unwrap_or_default();

        let row = [
            p.id.to_string(),
            p.product_type.as_str().to_owned(),
            p.sku.clone(),
            p.name.clone(),
            if p.status == "publish" { "1" } else { "0" }.to_owned(),
            if p.featured { "1" } else { "0" }.to_owned(),
            p.catalog_visibility.clone(),
            p.short_description.clone(),
            p.description.clone(),
            if p.stock_status == "instock" {
                "1"
            } else {
                "0"
            }
            .to_owned(),
            if p.manage_stock {
                p.stock_quantity.to_string()
            } else {
                String::new()
            },
            match p.backorders.as_str() {
                "notify" => "notify",
                "yes" => "1",
                _ => "0",
            }
            .to_owned(),
            if p.weight_grams > 0 {
                p.weight_grams.to_string()
            } else {
                String::new()
            },
            p.sale_price_cents
                .map(|c| cents_to_decimal_str(c, &settings.currency))
                .unwrap_or_default(),
            cents_to_decimal_str(p.regular_price_cents, &settings.currency),
            cat_names,
            images_str,
            dl_name,
            dl_url,
            p.external_url.clone(),
            p.button_text.clone(),
            if p.virtual_product { "1" } else { "0" }.to_owned(),
            if p.downloadable { "1" } else { "0" }.to_owned(),
            String::new(), // Parent
            tags_str,
            p.tax_class.clone(),
            p.shipping_class.clone(),
            upsells_str,
            cross_sells_str,
            attr1_name,
            attr1_vals,
            attr2_name,
            attr2_vals,
        ];
        let refs: Vec<&str> = row.iter().map(String::as_str).collect();
        out.push_str(&format_csv_row(&refs));

        // Emit variation child rows for variable products.
        if p.product_type == ProductType::Variable {
            let parent_ref = if p.sku.is_empty() {
                format!("id:{}", p.id)
            } else {
                p.sku.clone()
            };
            let variations = list_variations(cx, p.id)?;
            for v in variations {
                let mut var_attrs = v.attributes.iter();
                let (va1_name, va1_val) = var_attrs
                    .next()
                    .map(|(k, val)| (k.clone(), val.clone()))
                    .unwrap_or_default();
                let (va2_name, va2_val) = var_attrs
                    .next()
                    .map(|(k, val)| (k.clone(), val.clone()))
                    .unwrap_or_default();
                let vlabel = v.label();
                let vname = if vlabel.is_empty() {
                    p.name.clone()
                } else {
                    format!("{} - {vlabel}", p.name)
                };

                let vrow = [
                    v.id.to_string(),
                    "variation".to_owned(),
                    v.sku.clone(),
                    vname,
                    if v.status == "publish" { "1" } else { "0" }.to_owned(),
                    "0".to_owned(),
                    String::new(),
                    String::new(),
                    String::new(),
                    if v.stock_status == "instock" {
                        "1"
                    } else {
                        "0"
                    }
                    .to_owned(),
                    if v.manage_stock {
                        v.stock_quantity.to_string()
                    } else {
                        String::new()
                    },
                    "0".to_owned(),
                    if v.weight_grams > 0 {
                        v.weight_grams.to_string()
                    } else {
                        String::new()
                    },
                    v.sale_price_cents
                        .map(|c| cents_to_decimal_str(c, &settings.currency))
                        .unwrap_or_default(),
                    cents_to_decimal_str(v.regular_price_cents, &settings.currency),
                    String::new(),
                    v.image_url.clone(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    "0".to_owned(),
                    "0".to_owned(),
                    parent_ref.clone(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    va1_name,
                    va1_val,
                    va2_name,
                    va2_val,
                ];
                let vrefs: Vec<&str> = vrow.iter().map(String::as_str).collect();
                out.push_str(&format_csv_row(&vrefs));
            }
        }
    }

    Ok(out.into_bytes())
}

fn csv_col(header_map: &HashMap<String, usize>, row: &[String], names: &[&str]) -> String {
    for name in names {
        if let Some(&idx) = header_map.get(&name.to_ascii_lowercase())
            && let Some(val) = row.get(idx)
        {
            return val.trim().to_owned();
        }
    }
    String::new()
}

fn csv_weight_grams(headers: &HashMap<String, usize>, row: &[String]) -> Option<i32> {
    if headers.contains_key("weight (g)") || !headers.contains_key("weight (kg)") {
        return csv_col(headers, row, &["weight (g)", "weight"])
            .parse()
            .ok();
    }
    let kg = csv_col(headers, row, &["weight (kg)"])
        .parse::<f64>()
        .ok()?;
    let grams = (kg * 1000.0).round();
    (0.0..=f64::from(i32::MAX))
        .contains(&grams)
        .then_some(grams as i32)
}

fn resolve_product_ref<C: PluginHost>(
    cx: &mut C,
    raw: &str,
    sku_to_id: &mut HashMap<String, i64>,
    csv_id_to_prod_id: &HashMap<i64, i64>,
) -> Option<i64> {
    let token = raw.trim();
    if token.is_empty() {
        return None;
    }
    if let Some(id_str) = token
        .strip_prefix("id:")
        .or_else(|| token.strip_prefix("ID:"))
    {
        let parsed = id_str.trim().parse::<i64>().ok()?;
        if let Some(&mapped) = csv_id_to_prod_id.get(&parsed) {
            return Some(mapped);
        }
        return get_product(cx, parsed).ok().flatten().map(|p| p.id);
    }
    let key = token.to_ascii_lowercase();
    if let Some(&id) = sku_to_id.get(&key) {
        return Some(id);
    }
    if let Ok(page) = list_products(
        cx,
        &ProductFilter {
            sku: Some(token.to_owned()),
            status: Some("any".into()),
            per_page: 1,
            ..Default::default()
        },
    ) && let Some(found) = page.products.into_iter().next()
    {
        sku_to_id.insert(key, found.id);
        return Some(found.id);
    }
    if let Ok(parsed) = token.parse::<i64>()
        && parsed > 0
    {
        if let Some(&mapped) = csv_id_to_prod_id.get(&parsed) {
            return Some(mapped);
        }
        return get_product(cx, parsed).ok().flatten().map(|p| p.id);
    }
    None
}

/// Import products (including variations, tags, tax/shipping classes, attributes,
/// upsells, and cross-sells) from WooCommerce-compatible CSV text.
///
/// When `update_existing_by_sku` is `true`, rows matching an existing non-empty SKU
/// update that product in place instead of creating a duplicate.
pub fn import_products_csv<C: PluginHost>(
    cx: &mut C,
    csv_text: &str,
    update_existing_by_sku: bool,
) -> Result<CsvImportReport, String> {
    let cleaned = csv_text.strip_prefix('\u{FEFF}').unwrap_or(csv_text);
    let rows = parse_csv(cleaned);
    if rows.len() < 2 {
        return Err("CSV must include a header row and at least one product row".into());
    }

    let settings = load_settings(cx);
    let header_map: HashMap<String, usize> = rows[0]
        .iter()
        .enumerate()
        .map(|(i, h)| (h.trim().to_ascii_lowercase(), i))
        .collect();

    if !header_map.contains_key("name") && !header_map.contains_key("parent") {
        return Err("CSV header is missing required 'Name' column".into());
    }

    let mut cat_cache: HashMap<String, i64> = list_categories(cx)?
        .into_iter()
        .map(|c| (c.name.to_ascii_lowercase(), c.id))
        .collect();
    let mut tag_cache: HashMap<String, i64> = list_tags(cx)?
        .into_iter()
        .map(|t| (t.name.to_ascii_lowercase(), t.id))
        .collect();

    let mut sku_to_id: HashMap<String, i64> = HashMap::new();
    let mut csv_id_to_prod_id: HashMap<i64, i64> = HashMap::new();
    let mut variation_rows: Vec<(usize, &[String])> = Vec::new();
    let mut pending_relations: Vec<(i64, &'static str, String)> = Vec::new();
    let mut report = CsvImportReport::default();

    // Pass 1: Import parent/non-variation products.
    for (row_idx, row) in rows.iter().enumerate().skip(1) {
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        let col = |names: &[&str]| csv_col(&header_map, row, names);

        let ptype = col(&["type"]);
        if ptype.eq_ignore_ascii_case("variation") {
            variation_rows.push((row_idx, row.as_slice()));
            continue;
        }

        let name = col(&["name"]);
        if name.is_empty() {
            report.skipped += 1;
            report
                .errors
                .push(format!("Row {}: missing product Name", row_idx + 1));
            continue;
        }
        let sku = col(&["sku"]);

        // Look up existing product by SKU if updating is enabled.
        let existing = if update_existing_by_sku && !sku.is_empty() {
            list_products(
                cx,
                &ProductFilter {
                    sku: Some(sku.clone()),
                    status: Some("any".into()),
                    per_page: 1,
                    ..Default::default()
                },
            )
            .ok()
            .and_then(|p| p.products.into_iter().next())
        } else {
            None
        };

        let mut prod = existing.clone().unwrap_or_default();
        prod.name = name;
        if !sku.is_empty() {
            prod.sku = sku;
        }
        if !ptype.is_empty() {
            prod.product_type = ProductType::parse(&ptype);
        }
        let published = col(&["published", "status"]);
        if !published.is_empty() {
            prod.status = match published.to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "publish" => "publish".into(),
                "0" | "false" | "no" | "draft" => "draft".into(),
                "-1" | "private" => "private".into(),
                other => other.to_owned(),
            };
        }
        let feat = col(&["is featured?", "featured"]);
        if !feat.is_empty() {
            prod.featured = matches!(feat.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
        }
        let vis = col(&["visibility in catalog", "catalog_visibility"]);
        if !vis.is_empty() {
            prod.catalog_visibility = vis;
        }
        let short_desc = col(&["short description", "short_description"]);
        if !short_desc.is_empty() {
            prod.short_description = short_desc;
        }
        let desc = col(&["description"]);
        if !desc.is_empty() {
            prod.description = desc;
        }
        let reg_price = col(&["regular price", "regular_price", "price"]);
        if let Some(cents) = parse_decimal_to_cents(&reg_price, &settings.currency) {
            prod.regular_price_cents = cents;
        }
        let sale_price = col(&["sale price", "sale_price"]);
        if !sale_price.is_empty() {
            prod.sale_price_cents = parse_decimal_to_cents(&sale_price, &settings.currency);
        }
        let stock = col(&["stock", "stock_quantity"]);
        if let Ok(qty) = stock.parse::<i32>() {
            prod.manage_stock = true;
            prod.stock_quantity = qty;
        }
        let in_stock = col(&["in stock?", "stock_status"]);
        if !in_stock.is_empty() {
            prod.stock_status = match in_stock.to_ascii_lowercase().as_str() {
                "0" | "false" | "no" | "outofstock" => "outofstock".into(),
                "backorder" | "onbackorder" => "onbackorder".into(),
                _ => "instock".into(),
            };
        }
        let backorders = col(&["backorders allowed?", "backorders"]);
        if !backorders.is_empty() {
            prod.backorders = match backorders.to_ascii_lowercase().as_str() {
                "1" | "yes" | "true" => "yes".into(),
                "notify" => "notify".into(),
                _ => "no".into(),
            };
        }
        if let Some(g) = csv_weight_grams(&header_map, row) {
            prod.weight_grams = g;
        }
        let virt = col(&["virtual"]);
        if !virt.is_empty() {
            prod.virtual_product =
                matches!(virt.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
        }
        let dl_flag = col(&["downloadable"]);
        if !dl_flag.is_empty() {
            prod.downloadable =
                matches!(dl_flag.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
        }
        let dl_name = col(&["download 1 name"]);
        let dl_url = col(&["download 1 url"]);
        if !dl_url.is_empty() {
            if let Err(e) = crate::downloads::validate_download_file_path(&dl_url) {
                report.skipped += 1;
                report.errors.push(format!("Row {}: {e}", row_idx + 1));
                continue;
            }
            prod.downloadable = true;
            prod.downloads = vec![DownloadFile {
                id: "dl_1".into(),
                name: if dl_name.is_empty() {
                    prod.name.clone()
                } else {
                    dl_name
                },
                file: dl_url,
            }];
        }
        let ext_url = col(&["external url", "external_url"]);
        if !ext_url.is_empty() {
            prod.external_url = ext_url;
        }
        let btn_txt = col(&["button text", "button_text"]);
        if !btn_txt.is_empty() {
            prod.button_text = btn_txt;
        }
        let tax_class = col(&["tax class", "tax_class"]);
        if !tax_class.is_empty() {
            prod.tax_class = tax_class;
        }
        let shipping_class = col(&["shipping class", "shipping_class"]);
        if !shipping_class.is_empty() {
            prod.shipping_class = shipping_class;
        }

        // Attributes 1 & 2
        let mut parsed_attrs: Vec<ProductAttribute> = Vec::new();
        for idx in 1..=2 {
            let name_key = format!("attribute {idx} name");
            let vals_key_a = format!("attribute {idx} value(s)");
            let vals_key_b = format!("attribute {idx} values");
            let aname = col(&[name_key.as_str()]);
            if !aname.is_empty() {
                let avals = col(&[vals_key_a.as_str(), vals_key_b.as_str()]);
                let options: Vec<String> = avals
                    .split(',')
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                parsed_attrs.push(ProductAttribute {
                    name: aname,
                    options,
                    visible: true,
                    variation: prod.product_type == ProductType::Variable,
                });
            }
        }
        if !parsed_attrs.is_empty() {
            prod.attributes = parsed_attrs;
        }

        // Images (comma-separated URLs)
        let imgs = col(&["images", "image_url"]);
        if !imgs.is_empty() {
            let list: Vec<String> = imgs
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            if let Some((first, rest)) = list.split_first() {
                prod.image_url = first.clone();
                prod.gallery = rest.to_vec();
            }
        }

        // Categories (comma-separated, supports "Parent > Child" WooCommerce syntax)
        let cats_raw = col(&["categories"]);
        if !cats_raw.is_empty() {
            let mut cat_ids = Vec::new();
            for entry in cats_raw.split(',') {
                let mut parent_id = 0i64;
                for segment in entry.split('>') {
                    let cname = segment.trim();
                    if cname.is_empty() {
                        continue;
                    }
                    let key = cname.to_ascii_lowercase();
                    let cid = if let Some(&id) = cat_cache.get(&key) {
                        id
                    } else {
                        match create_category(
                            cx,
                            ProductCategory {
                                name: cname.to_owned(),
                                parent_id,
                                ..Default::default()
                            },
                        ) {
                            Ok(created_cat) => {
                                cat_cache.insert(key, created_cat.id);
                                created_cat.id
                            }
                            Err(_) => continue,
                        }
                    };
                    parent_id = cid;
                }
                if parent_id > 0 && !cat_ids.contains(&parent_id) {
                    cat_ids.push(parent_id);
                }
            }
            prod.category_ids = cat_ids;
        }

        let is_update = existing.is_some();
        let saved = if is_update {
            update_product(cx, prod)
        } else {
            create_product(cx, prod)
        };
        match saved {
            Ok(saved_prod) => {
                if is_update {
                    report.updated += 1;
                } else {
                    report.created += 1;
                }
                if !saved_prod.sku.is_empty() {
                    sku_to_id.insert(saved_prod.sku.to_ascii_lowercase(), saved_prod.id);
                }
                if let Ok(csv_id) = col(&["id"]).parse::<i64>()
                    && csv_id > 0
                {
                    csv_id_to_prod_id.insert(csv_id, saved_prod.id);
                }

                // Auto-create and attach Tags
                let tags_raw = col(&["tags"]);
                if !tags_raw.is_empty() {
                    let mut tag_ids = Vec::new();
                    for raw_tag in tags_raw.split(',') {
                        let tname = raw_tag.trim();
                        if tname.is_empty() {
                            continue;
                        }
                        let key = tname.to_ascii_lowercase();
                        let tid = if let Some(&id) = tag_cache.get(&key) {
                            id
                        } else {
                            match create_tag(
                                cx,
                                ProductTag {
                                    name: tname.to_owned(),
                                    ..Default::default()
                                },
                            ) {
                                Ok(created_tag) => {
                                    tag_cache.insert(key, created_tag.id);
                                    created_tag.id
                                }
                                Err(_) => continue,
                            }
                        };
                        if tid > 0 && !tag_ids.contains(&tid) {
                            tag_ids.push(tid);
                        }
                    }
                    set_product_tags(cx, saved_prod.id, &tag_ids)?;
                }

                // Queue upsells & cross-sells for resolution after all products are imported
                let upsells_raw = col(&["upsells", "upsell_ids"]);
                if !upsells_raw.is_empty() {
                    pending_relations.push((saved_prod.id, "upsell", upsells_raw));
                }
                let cross_sells_raw = col(&["cross-sells", "cross_sells", "cross_sell_ids"]);
                if !cross_sells_raw.is_empty() {
                    pending_relations.push((saved_prod.id, "cross_sell", cross_sells_raw));
                }
            }
            Err(e) => {
                report.skipped += 1;
                report.errors.push(format!("Row {}: {e}", row_idx + 1));
            }
        }
    }

    // Pass 2: Import variation child rows.
    for (row_idx, row) in variation_rows {
        let col = |names: &[&str]| csv_col(&header_map, row, names);
        let parent_raw = col(&["parent"]);
        let Some(parent_id) =
            resolve_product_ref(cx, &parent_raw, &mut sku_to_id, &csv_id_to_prod_id)
        else {
            report.skipped += 1;
            report.errors.push(format!(
                "Row {}: variation parent '{}' not found",
                row_idx + 1,
                parent_raw
            ));
            continue;
        };

        let mut attributes = BTreeMap::new();
        for idx in 1..=2 {
            let name_key = format!("attribute {idx} name");
            let vals_key_a = format!("attribute {idx} value(s)");
            let vals_key_b = format!("attribute {idx} values");
            let aname = col(&[name_key.as_str()]);
            let aval = col(&[vals_key_a.as_str(), vals_key_b.as_str()]);
            if !aname.is_empty() && !aval.is_empty() {
                attributes.insert(aname, aval);
            }
        }

        let reg_price = parse_decimal_to_cents(
            &col(&["regular price", "regular_price", "price"]),
            &settings.currency,
        )
        .unwrap_or(0);
        let sale_price_raw = col(&["sale price", "sale_price"]);
        let sale_price_cents = if sale_price_raw.is_empty() {
            None
        } else {
            parse_decimal_to_cents(&sale_price_raw, &settings.currency)
        };
        let stock_raw = col(&["stock", "stock_quantity"]);
        let (manage_stock, stock_quantity) = match stock_raw.parse::<i32>() {
            Ok(qty) => (true, qty),
            Err(_) => (false, 0),
        };
        let in_stock = col(&["in stock?", "stock_status"]);
        let stock_status = if in_stock.is_empty() {
            if manage_stock && stock_quantity <= 0 {
                "outofstock".into()
            } else {
                "instock".into()
            }
        } else {
            match in_stock.to_ascii_lowercase().as_str() {
                "0" | "false" | "no" | "outofstock" => "outofstock".into(),
                "backorder" | "onbackorder" => "onbackorder".into(),
                _ => "instock".into(),
            }
        };
        let weight_grams = csv_weight_grams(&header_map, row).unwrap_or(0);
        let image_url = col(&["images", "image_url"])
            .split(',')
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or_default()
            .to_owned();
        let published = col(&["published", "status"]);
        let status = if published.is_empty() {
            "publish".into()
        } else {
            match published.to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "publish" => "publish".into(),
                "0" | "false" | "no" | "draft" => "draft".into(),
                "-1" | "private" => "private".into(),
                other => other.to_owned(),
            }
        };

        let variation = ProductVariation {
            product_id: parent_id,
            sku: col(&["sku"]),
            attributes,
            regular_price_cents: reg_price,
            sale_price_cents,
            manage_stock,
            stock_quantity,
            stock_status,
            image_url,
            weight_grams,
            status,
            ..Default::default()
        };

        match create_variation(cx, variation) {
            Ok(_) => report.created += 1,
            Err(e) => {
                report.skipped += 1;
                report.errors.push(format!("Row {}: {e}", row_idx + 1));
            }
        }
    }

    // Pass 3: Resolve and save Upsells & Cross-sells now that all parent products exist.
    for (product_id, rel_type, raw_refs) in pending_relations {
        let mut related_ids: Vec<i64> = Vec::new();
        for tok in raw_refs.split(',') {
            if let Some(rid) = resolve_product_ref(cx, tok, &mut sku_to_id, &csv_id_to_prod_id)
                && rid != product_id
                && !related_ids.contains(&rid)
            {
                related_ids.push(rid);
            }
        }
        set_product_relations(cx, product_id, rel_type, &related_ids)?;
    }

    Ok(report)
}

/// Neutralize CSV formula injection (Excel/Sheets/Calc DDE & formula evaluation)
/// by prefixing non-numeric cells starting with `=`, `+`, `-`, `@`, `\t`, or `\r`
/// with a single quote `'`.
fn sanitize_csv_cell(field: &str) -> std::borrow::Cow<'_, str> {
    let first = field.chars().next();
    let trimmed_first = field.trim_start().chars().next();
    let dangerous = matches!(first, Some('=' | '+' | '-' | '@' | '\t' | '\r'))
        || matches!(trimmed_first, Some('=' | '+' | '-' | '@' | '\t' | '\r'));
    if dangerous {
        let trimmed = field.trim();
        let is_pure_negative_number = trimmed.starts_with('-')
            && trimmed.len() > 1
            && trimmed[1..]
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'.')
            && trimmed[1..].bytes().filter(|&b| b == b'.').count() <= 1
            && trimmed[1..].bytes().any(|b| b.is_ascii_digit());
        if !is_pure_negative_number {
            let mut safe = String::with_capacity(field.len() + 1);
            safe.push('\'');
            safe.push_str(field);
            return std::borrow::Cow::Owned(safe);
        }
    }
    std::borrow::Cow::Borrowed(field)
}

/// Format a single CSV line with RFC-4180 quoting and formula-injection neutralization.
pub fn format_csv_row(fields: &[&str]) -> String {
    let mut line = String::new();
    for (idx, raw_field) in fields.iter().enumerate() {
        if idx > 0 {
            line.push(',');
        }
        let field = sanitize_csv_cell(raw_field);
        if field.contains([',', '"', '\n', '\r']) {
            line.push('"');
            for ch in field.chars() {
                if ch == '"' {
                    line.push_str("\"\"");
                } else {
                    line.push(ch);
                }
            }
            line.push('"');
        } else {
            line.push_str(&field);
        }
    }
    line.push_str("\r\n");
    line
}

/// Parse RFC-4180 CSV text (supporting quoted fields, `""` escapes, and embedded newlines).
pub fn parse_csv(input: &str) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' if field.is_empty() => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                other => field.push(other),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}
