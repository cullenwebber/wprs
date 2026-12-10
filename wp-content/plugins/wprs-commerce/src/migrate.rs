//! One-click migrator from legacy PHP WordPress / WooCommerce tables
//! (`{prefix}posts`, `{prefix}postmeta`, `{prefix}terms`, `{prefix}term_taxonomy`,
//! `{prefix}term_relationships`, `{prefix}woocommerce_order_items`, `{prefix}woocommerce_order_itemmeta`)
//! into WPRS Commerce normalized HPOS-style tables.

use crate::cart::Address;
use crate::catalog::{
    Product, ProductCategory, ProductType, ProductVariation, create_category, create_product,
    create_variation, list_categories, list_variations, slugify,
};
use crate::coupons::{Coupon, DiscountType, create_coupon, list_coupons, normalize_code};
use crate::money::{parse_decimal_to_cents, parse_percent_to_bps};
use crate::orders::VALID_ORDER_STATUSES;
use crate::schema::{
    ensure_schema, insert_returning_id, now_utc_str, row_i32, row_i64, row_str, sql_str,
};
use crate::settings::load_settings;
use crate::tags_attrs::{ProductTag, create_tag, list_tags, set_product_tags};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use wprs_sdk::PluginHost;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MigrationReport {
    pub dry_run: bool,
    pub categories_imported: usize,
    pub tags_imported: usize,
    pub products_imported: usize,
    pub variations_imported: usize,
    pub coupons_imported: usize,
    pub orders_imported: usize,
    pub skipped: usize,
    pub warnings: Vec<String>,
}

fn table_exists<C: PluginHost>(cx: &mut C, table: &str, probe_col: &str) -> bool {
    cx.host_db_query(&format!("SELECT {probe_col} FROM {table} LIMIT 0"))
        .is_ok()
}

fn load_postmeta_for_ids<C: PluginHost>(
    cx: &mut C,
    prefix: &str,
    ids: &[i64],
) -> Result<HashMap<i64, HashMap<String, String>>, String> {
    let mut out: HashMap<i64, HashMap<String, String>> = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    for chunk in ids.chunks(200) {
        let id_list = chunk
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let rows = cx.host_db_query(&format!(
            "SELECT post_id, meta_key, meta_value FROM {prefix}postmeta WHERE post_id IN ({id_list})"
        ))?;
        for r in &rows {
            if let Some(pid) = row_i64(r, "post_id") {
                let key = row_str(r, "meta_key");
                if !key.is_empty() {
                    let val = row_str(r, "meta_value");
                    out.entry(pid).or_default().insert(key, val);
                }
            }
        }
    }
    Ok(out)
}

fn load_attachment_guids<C: PluginHost>(
    cx: &mut C,
    prefix: &str,
    attachment_ids: &HashSet<i64>,
) -> Result<HashMap<i64, String>, String> {
    let mut out: HashMap<i64, String> = HashMap::new();
    let ids: Vec<i64> = attachment_ids
        .iter()
        .copied()
        .filter(|&id| id > 0)
        .collect();
    if ids.is_empty() {
        return Ok(out);
    }
    for chunk in ids.chunks(200) {
        let id_list = chunk
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let rows = cx.host_db_query(&format!(
            "SELECT ID, guid FROM {prefix}posts WHERE ID IN ({id_list})"
        ))?;
        for r in &rows {
            if let Some(id) = row_i64(r, "ID") {
                let guid = row_str(r, "guid");
                if !guid.trim().is_empty() {
                    out.insert(id, guid.trim().to_owned());
                }
            }
        }
    }
    Ok(out)
}

fn meta_str<'a>(meta: &'a HashMap<String, String>, key: &str) -> &'a str {
    meta.get(key).map_or("", |s| s.trim())
}

fn meta_bool(meta: &HashMap<String, String>, key: &str) -> bool {
    matches!(
        meta_str(meta, key).to_ascii_lowercase().as_str(),
        "yes" | "1" | "true" | "on"
    )
}

fn parse_stock_qty(raw: &str) -> Option<i32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<f64>().ok().map(|v| v.round() as i32)
}

fn parse_weight_grams(raw: &str, weight_unit: &str) -> i32 {
    let Ok(val) = raw.trim().parse::<f64>() else {
        return 0;
    };
    if val <= 0.0 {
        return 0;
    }
    let grams = match weight_unit.trim().to_ascii_lowercase().as_str() {
        "kg" => val * 1000.0,
        "lbs" | "lb" => val * 453.59237,
        "oz" => val * 28.349523,
        _ => val,
    };
    grams.round() as i32
}

fn parse_wp_timestamp(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return String::new();
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(ts) = trimmed.parse::<i64>()
            && ts > 0
            && let Some(dt) = chrono::DateTime::from_timestamp(ts, 0)
        {
            return dt.format("%Y-%m-%d %H:%M:%S").to_string();
        }
        return String::new();
    }
    trimmed.to_owned()
}

fn humanize_attribute_key(meta_key: &str) -> String {
    let stripped = meta_key
        .strip_prefix("attribute_")
        .unwrap_or(meta_key)
        .trim();
    let without_pa = stripped.strip_prefix("pa_").unwrap_or(stripped);
    without_pa
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_order_status(raw_post_status: &str) -> String {
    let stripped = raw_post_status
        .trim()
        .strip_prefix("wc-")
        .unwrap_or(raw_post_status.trim())
        .to_ascii_lowercase();
    if VALID_ORDER_STATUSES.contains(&stripped.as_str()) {
        stripped
    } else {
        "pending".into()
    }
}

/// Migrate categories, tags, products, variations, coupons, and orders from legacy
/// PHP WooCommerce tables into WPRS Commerce native tables.
///
/// When `dry_run` is `true`, counts every entity that would be imported or skipped
/// without inserting or modifying any catalog/coupon/order rows.
pub fn migrate_from_php_woocommerce<C: PluginHost>(
    cx: &mut C,
    dry_run: bool,
) -> Result<MigrationReport, String> {
    ensure_schema(cx)?;
    let mut report = MigrationReport {
        dry_run,
        ..Default::default()
    };

    let p = cx.host_table_prefix();
    if !table_exists(cx, &format!("{p}posts"), "ID")
        || !table_exists(cx, &format!("{p}postmeta"), "post_id")
    {
        report.warnings.push(
            "Legacy WordPress posts/postmeta tables were not found; nothing to migrate.".into(),
        );
        return Ok(report);
    }

    let settings = load_settings(cx);
    let weight_unit: String =
        wprs_sdk::options::get_option_as(cx, "woocommerce_weight_unit").unwrap_or_default();

    // -------------------------------------------------------------------------
    // Step 1: Migrate product_cat & product_tag taxonomies
    // -------------------------------------------------------------------------
    let mut tt_id_to_cat_id: HashMap<i64, i64> = HashMap::new();
    let mut term_id_to_cat_id: HashMap<i64, i64> = HashMap::new();
    let mut tt_id_to_tag_id: HashMap<i64, i64> = HashMap::new();
    let mut tt_id_to_product_type: HashMap<i64, String> = HashMap::new();
    let mut object_taxonomies: HashMap<i64, Vec<i64>> = HashMap::new();

    let has_tax_tables = table_exists(cx, &format!("{p}term_taxonomy"), "term_taxonomy_id")
        && table_exists(cx, &format!("{p}terms"), "term_id");

    if has_tax_tables {
        let mut existing_cat_slugs: HashMap<String, i64> = list_categories(cx)?
            .into_iter()
            .map(|c| (c.slug.to_ascii_lowercase(), c.id))
            .collect();
        let mut existing_tag_slugs: HashMap<String, i64> = list_tags(cx)?
            .into_iter()
            .map(|t| (t.slug.to_ascii_lowercase(), t.id))
            .collect();

        let tax_rows = cx.host_db_query(&format!(
            "SELECT tt.term_taxonomy_id, tt.term_id, tt.taxonomy, tt.description, tt.parent, \
                    t.name, t.slug \
             FROM {p}term_taxonomy tt \
             INNER JOIN {p}terms t ON t.term_id = tt.term_id \
             WHERE tt.taxonomy IN ('product_cat', 'product_tag', 'product_type') \
             ORDER BY tt.parent ASC, tt.term_taxonomy_id ASC"
        ))?;

        let mut pending_parent_fixups: Vec<(i64, i64)> = Vec::new();

        for r in &tax_rows {
            let tt_id = row_i64(r, "term_taxonomy_id").unwrap_or(0);
            let term_id = row_i64(r, "term_id").unwrap_or(0);
            let taxonomy = row_str(r, "taxonomy");
            let name = row_str(r, "name").trim().to_owned();
            let raw_slug = row_str(r, "slug");
            let description = row_str(r, "description");
            let legacy_parent_term_id = row_i64(r, "parent").unwrap_or(0);

            if taxonomy == "product_type" {
                let ptype_slug = if raw_slug.trim().is_empty() {
                    name.to_ascii_lowercase()
                } else {
                    raw_slug.trim().to_ascii_lowercase()
                };
                if tt_id > 0 && !ptype_slug.is_empty() {
                    tt_id_to_product_type.insert(tt_id, ptype_slug);
                }
                continue;
            }

            if name.is_empty() {
                report.skipped += 1;
                continue;
            }
            let norm_slug = if raw_slug.trim().is_empty() {
                slugify(&name)
            } else {
                slugify(&raw_slug)
            };

            if taxonomy == "product_cat" {
                if let Some(&existing_id) = existing_cat_slugs.get(&norm_slug) {
                    tt_id_to_cat_id.insert(tt_id, existing_id);
                    term_id_to_cat_id.insert(term_id, existing_id);
                    report.skipped += 1;
                    continue;
                }
                let parent_id = if legacy_parent_term_id > 0 {
                    term_id_to_cat_id
                        .get(&legacy_parent_term_id)
                        .copied()
                        .unwrap_or(0)
                } else {
                    0
                };
                if dry_run {
                    let synth_id = -tt_id.max(1);
                    existing_cat_slugs.insert(norm_slug, synth_id);
                    tt_id_to_cat_id.insert(tt_id, synth_id);
                    term_id_to_cat_id.insert(term_id, synth_id);
                    report.categories_imported += 1;
                } else {
                    match create_category(
                        cx,
                        ProductCategory {
                            name: name.clone(),
                            slug: norm_slug.clone(),
                            parent_id,
                            description,
                            ..Default::default()
                        },
                    ) {
                        Ok(created) => {
                            existing_cat_slugs
                                .insert(created.slug.to_ascii_lowercase(), created.id);
                            tt_id_to_cat_id.insert(tt_id, created.id);
                            term_id_to_cat_id.insert(term_id, created.id);
                            if legacy_parent_term_id > 0 && parent_id == 0 {
                                pending_parent_fixups.push((created.id, legacy_parent_term_id));
                            }
                            report.categories_imported += 1;
                        }
                        Err(e) => {
                            report.skipped += 1;
                            report
                                .warnings
                                .push(format!("Category '{name}' skipped: {e}"));
                        }
                    }
                }
            } else if taxonomy == "product_tag" {
                if let Some(&existing_id) = existing_tag_slugs.get(&norm_slug) {
                    tt_id_to_tag_id.insert(tt_id, existing_id);
                    report.skipped += 1;
                    continue;
                }
                if dry_run {
                    let synth_id = -tt_id.max(1);
                    existing_tag_slugs.insert(norm_slug, synth_id);
                    tt_id_to_tag_id.insert(tt_id, synth_id);
                    report.tags_imported += 1;
                } else {
                    match create_tag(
                        cx,
                        ProductTag {
                            name: name.clone(),
                            slug: norm_slug.clone(),
                            description,
                            ..Default::default()
                        },
                    ) {
                        Ok(created) => {
                            existing_tag_slugs
                                .insert(created.slug.to_ascii_lowercase(), created.id);
                            tt_id_to_tag_id.insert(tt_id, created.id);
                            report.tags_imported += 1;
                        }
                        Err(e) => {
                            report.skipped += 1;
                            report.warnings.push(format!("Tag '{name}' skipped: {e}"));
                        }
                    }
                }
            }
        }

        if !dry_run {
            for (new_cat_id, legacy_parent_term_id) in pending_parent_fixups {
                if let Some(&new_parent_id) = term_id_to_cat_id.get(&legacy_parent_term_id)
                    && new_parent_id > 0
                    && new_parent_id != new_cat_id
                {
                    let _ = cx.host_db_execute(&format!(
                        "UPDATE {p}wc_product_categories SET parent_id = {new_parent_id} WHERE id = {new_cat_id}"
                    ));
                }
            }
        }

        if table_exists(cx, &format!("{p}term_relationships"), "object_id") {
            let rel_rows = cx.host_db_query(&format!(
                "SELECT object_id, term_taxonomy_id FROM {p}term_relationships"
            ))?;
            for r in &rel_rows {
                if let (Some(obj_id), Some(tt_id)) =
                    (row_i64(r, "object_id"), row_i64(r, "term_taxonomy_id"))
                {
                    object_taxonomies.entry(obj_id).or_default().push(tt_id);
                }
            }
        }
    } else {
        report.warnings.push(
            "Legacy terms/term_taxonomy tables not found; skipping category and tag migration."
                .into(),
        );
    }

    // -------------------------------------------------------------------------
    // Step 2: Migrate post_type = 'product'
    // -------------------------------------------------------------------------
    let existing_prod_rows =
        cx.host_db_query(&format!("SELECT id, slug, sku FROM {p}wc_products"))?;
    let mut existing_prod_slugs: HashMap<String, i64> = HashMap::new();
    let mut existing_prod_skus: HashMap<String, i64> = HashMap::new();
    for r in &existing_prod_rows {
        let id = row_i64(r, "id").unwrap_or(0);
        let slug = row_str(r, "slug").to_ascii_lowercase();
        let sku = row_str(r, "sku").trim().to_ascii_lowercase();
        if !slug.is_empty() {
            existing_prod_slugs.insert(slug, id);
        }
        if !sku.is_empty() {
            existing_prod_skus.insert(sku, id);
        }
    }

    let product_rows = cx.host_db_query(&format!(
        "SELECT ID, post_title, post_name, post_content, post_excerpt, post_status, menu_order \
         FROM {p}posts \
         WHERE post_type = 'product' AND post_status != 'auto-draft' \
         ORDER BY ID ASC"
    ))?;

    let product_old_ids: Vec<i64> = product_rows
        .iter()
        .filter_map(|r| row_i64(r, "ID"))
        .collect();
    let product_meta_map = load_postmeta_for_ids(cx, &p, &product_old_ids)?;

    // Gather all attachment IDs referenced by _thumbnail_id or _product_image_gallery.
    let mut attachment_ids: HashSet<i64> = HashSet::new();
    for meta in product_meta_map.values() {
        if let Ok(tid) = meta_str(meta, "_thumbnail_id").parse::<i64>()
            && tid > 0
        {
            attachment_ids.insert(tid);
        }
        for tok in meta_str(meta, "_product_image_gallery").split(',') {
            if let Ok(gid) = tok.trim().parse::<i64>()
                && gid > 0
            {
                attachment_ids.insert(gid);
            }
        }
    }

    // Also pre-load variation rows & meta so we can resolve variation thumbnails in one attachment batch.
    let variation_rows = cx.host_db_query(&format!(
        "SELECT ID, post_parent, post_status \
         FROM {p}posts \
         WHERE post_type = 'product_variation' AND post_status != 'auto-draft' \
         ORDER BY ID ASC"
    ))?;
    let variation_old_ids: Vec<i64> = variation_rows
        .iter()
        .filter_map(|r| row_i64(r, "ID"))
        .collect();
    let variation_meta_map = load_postmeta_for_ids(cx, &p, &variation_old_ids)?;
    for meta in variation_meta_map.values() {
        if let Ok(tid) = meta_str(meta, "_thumbnail_id").parse::<i64>()
            && tid > 0
        {
            attachment_ids.insert(tid);
        }
    }

    let attachment_guids = load_attachment_guids(cx, &p, &attachment_ids)?;
    let mut old_product_id_to_new_id: HashMap<i64, i64> = HashMap::new();
    let mut parents_with_variations: HashSet<i64> = HashSet::new();
    for r in &variation_rows {
        if let Some(parent) = row_i64(r, "post_parent")
            && parent > 0
        {
            parents_with_variations.insert(parent);
        }
    }

    for r in &product_rows {
        let old_id = row_i64(r, "ID").unwrap_or(0);
        let name = row_str(r, "post_title").trim().to_owned();
        if name.is_empty() {
            report.skipped += 1;
            report
                .warnings
                .push(format!("Product #{old_id} skipped: empty post_title"));
            continue;
        }
        let raw_slug = row_str(r, "post_name");
        let slug = if raw_slug.trim().is_empty() {
            slugify(&name)
        } else {
            slugify(&raw_slug)
        };
        let empty_meta = HashMap::new();
        let meta = product_meta_map.get(&old_id).unwrap_or(&empty_meta);
        let sku = meta_str(meta, "_sku").to_owned();
        let sku_lower = sku.to_ascii_lowercase();

        if let Some(&existing_id) = existing_prod_slugs.get(&slug).or_else(|| {
            if sku_lower.is_empty() {
                None
            } else {
                existing_prod_skus.get(&sku_lower)
            }
        }) {
            old_product_id_to_new_id.insert(old_id, existing_id);
            report.skipped += 1;
            continue;
        }

        let reg_raw = meta_str(meta, "_regular_price");
        let price_fallback = meta_str(meta, "_price");
        let regular_price_cents = parse_decimal_to_cents(
            if reg_raw.is_empty() {
                price_fallback
            } else {
                reg_raw
            },
            &settings.currency,
        )
        .unwrap_or(0);
        let sale_raw = meta_str(meta, "_sale_price");
        let sale_price_cents = if sale_raw.is_empty() {
            None
        } else {
            parse_decimal_to_cents(sale_raw, &settings.currency)
        };

        let manage_stock = meta_bool(meta, "_manage_stock");
        let stock_quantity = parse_stock_qty(meta_str(meta, "_stock")).unwrap_or(0);
        let stock_status_raw = meta_str(meta, "_stock_status");
        let stock_status = if stock_status_raw.is_empty() {
            if manage_stock && stock_quantity <= 0 {
                "outofstock".into()
            } else {
                "instock".into()
            }
        } else {
            stock_status_raw.to_owned()
        };
        let backorders_raw = meta_str(meta, "_backorders");
        let backorders = if backorders_raw.is_empty() {
            "no".into()
        } else {
            backorders_raw.to_owned()
        };
        let virtual_product = meta_bool(meta, "_virtual");
        let downloadable = meta_bool(meta, "_downloadable");
        let weight_grams = parse_weight_grams(meta_str(meta, "_weight"), &weight_unit);
        let tax_status_raw = meta_str(meta, "_tax_status");
        let tax_status = if tax_status_raw.is_empty() {
            "taxable".into()
        } else {
            tax_status_raw.to_owned()
        };
        let tax_class = meta_str(meta, "_tax_class").to_owned();
        let external_url = meta_str(meta, "_product_url").to_owned();
        let button_text = meta_str(meta, "_button_text").to_owned();

        let image_url = meta_str(meta, "_thumbnail_id")
            .parse::<i64>()
            .ok()
            .and_then(|id| attachment_guids.get(&id))
            .cloned()
            .unwrap_or_default();
        let mut gallery: Vec<String> = Vec::new();
        for tok in meta_str(meta, "_product_image_gallery").split(',') {
            if let Ok(aid) = tok.trim().parse::<i64>()
                && let Some(url) = attachment_guids.get(&aid)
                && !gallery.contains(url)
            {
                gallery.push(url.clone());
            }
        }

        // Resolve categories, tags, and taxonomy-based product type.
        let mut category_ids: Vec<i64> = Vec::new();
        let mut tag_ids: Vec<i64> = Vec::new();
        let mut tax_product_type: Option<String> = None;
        if let Some(tt_ids) = object_taxonomies.get(&old_id) {
            for &tt_id in tt_ids {
                if let Some(&cid) = tt_id_to_cat_id.get(&tt_id)
                    && !category_ids.contains(&cid)
                {
                    category_ids.push(cid);
                }
                if let Some(&tid) = tt_id_to_tag_id.get(&tt_id)
                    && !tag_ids.contains(&tid)
                {
                    tag_ids.push(tid);
                }
                if let Some(pt) = tt_id_to_product_type.get(&tt_id) {
                    tax_product_type = Some(pt.clone());
                }
            }
        }

        let product_type = if let Some(ref pt) = tax_product_type {
            match pt.as_str() {
                "variable" => ProductType::Variable,
                "external" => ProductType::External,
                "grouped" => ProductType::Grouped,
                _ if parents_with_variations.contains(&old_id) => ProductType::Variable,
                _ if !external_url.is_empty() => ProductType::External,
                _ if virtual_product && downloadable => ProductType::Digital,
                _ => ProductType::Simple,
            }
        } else if parents_with_variations.contains(&old_id) {
            ProductType::Variable
        } else if !external_url.is_empty() {
            ProductType::External
        } else if virtual_product && downloadable {
            ProductType::Digital
        } else {
            ProductType::Simple
        };

        let status_raw = row_str(r, "post_status");
        let status = if status_raw.is_empty() {
            "publish".into()
        } else {
            status_raw
        };

        let sale_start = parse_wp_timestamp(meta_str(meta, "_sale_price_dates_from"));
        let sale_end = parse_wp_timestamp(meta_str(meta, "_sale_price_dates_to"));
        let prod = Product {
            slug: slug.clone(),
            name: name.clone(),
            product_type,
            status,
            sku: sku.clone(),
            regular_price_cents,
            sale_price_cents,
            sale_start: sale_start.clone(),
            sale_end: sale_end.clone(),
            date_on_sale_from: sale_start,
            date_on_sale_to: sale_end,
            description: row_str(r, "post_content"),
            short_description: row_str(r, "post_excerpt"),
            manage_stock,
            stock_quantity,
            stock_status,
            backorders,
            weight_grams,
            virtual_product,
            downloadable,
            image_url,
            gallery: gallery.clone(),
            gallery_urls: gallery,
            attributes: Vec::new(),
            tax_status,
            tax_class,
            external_url,
            button_text,
            menu_order: row_i32(r, "menu_order"),
            category_ids: category_ids.iter().copied().filter(|&id| id > 0).collect(),
            ..Default::default()
        };

        if dry_run {
            let synth_id = -old_id.max(1);
            old_product_id_to_new_id.insert(old_id, synth_id);
            existing_prod_slugs.insert(slug, synth_id);
            if !sku_lower.is_empty() {
                existing_prod_skus.insert(sku_lower, synth_id);
            }
            report.products_imported += 1;
        } else {
            match create_product(cx, prod) {
                Ok(created) => {
                    let real_tag_ids: Vec<i64> = tag_ids.into_iter().filter(|&id| id > 0).collect();
                    if !real_tag_ids.is_empty()
                        && let Err(e) = set_product_tags(cx, created.id, &real_tag_ids)
                    {
                        report.warnings.push(format!(
                            "Product '{}' imported (#{}), but failed to attach tags: {e}",
                            created.name, created.id
                        ));
                    }
                    old_product_id_to_new_id.insert(old_id, created.id);
                    existing_prod_slugs.insert(created.slug.to_ascii_lowercase(), created.id);
                    if !sku_lower.is_empty() {
                        existing_prod_skus.insert(sku_lower, created.id);
                    }
                    report.products_imported += 1;
                }
                Err(e) => {
                    report.skipped += 1;
                    report
                        .warnings
                        .push(format!("Product #{old_id} ('{name}') skipped: {e}"));
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Step 3: Migrate post_type = 'product_variation'
    // -------------------------------------------------------------------------
    let mut old_variation_id_to_new_id: HashMap<i64, i64> = HashMap::new();
    let mut existing_vars_cache: HashMap<i64, Vec<ProductVariation>> = HashMap::new();

    for r in &variation_rows {
        let old_id = row_i64(r, "ID").unwrap_or(0);
        let old_parent = row_i64(r, "post_parent").unwrap_or(0);
        let Some(&new_parent_id) = old_product_id_to_new_id.get(&old_parent) else {
            report.skipped += 1;
            report.warnings.push(format!(
                "Variation #{old_id} skipped: parent product #{old_parent} not found"
            ));
            continue;
        };

        let empty_meta = HashMap::new();
        let meta = variation_meta_map.get(&old_id).unwrap_or(&empty_meta);

        let mut attributes: BTreeMap<String, String> = BTreeMap::new();
        for (k, v) in meta {
            if k.starts_with("attribute_") {
                let attr_name = humanize_attribute_key(k);
                let attr_val = v.trim();
                if !attr_name.is_empty() && !attr_val.is_empty() {
                    attributes.insert(attr_name, attr_val.to_owned());
                }
            }
        }

        let sku = meta_str(meta, "_sku").to_owned();
        if new_parent_id > 0 {
            if let std::collections::hash_map::Entry::Vacant(e) =
                existing_vars_cache.entry(new_parent_id)
            {
                e.insert(list_variations(cx, new_parent_id)?);
            }
            let existing_list = &existing_vars_cache[&new_parent_id];
            let duplicate = existing_list.iter().find(|v| {
                (!sku.is_empty() && v.sku.eq_ignore_ascii_case(&sku))
                    || (!attributes.is_empty() && v.attributes == attributes)
            });
            if let Some(dup) = duplicate {
                old_variation_id_to_new_id.insert(old_id, dup.id);
                report.skipped += 1;
                continue;
            }
        }

        let reg_raw = meta_str(meta, "_regular_price");
        let price_fallback = meta_str(meta, "_price");
        let regular_price_cents = parse_decimal_to_cents(
            if reg_raw.is_empty() {
                price_fallback
            } else {
                reg_raw
            },
            &settings.currency,
        )
        .unwrap_or(0);
        let sale_raw = meta_str(meta, "_sale_price");
        let sale_price_cents = if sale_raw.is_empty() {
            None
        } else {
            parse_decimal_to_cents(sale_raw, &settings.currency)
        };
        let stock_qty_opt = parse_stock_qty(meta_str(meta, "_stock"));
        let manage_stock = meta_bool(meta, "_manage_stock") || stock_qty_opt.is_some();
        let stock_quantity = stock_qty_opt.unwrap_or(0);
        let stock_status_raw = meta_str(meta, "_stock_status");
        let stock_status = if stock_status_raw.is_empty() {
            if manage_stock && stock_quantity <= 0 {
                "outofstock".into()
            } else {
                "instock".into()
            }
        } else {
            stock_status_raw.to_owned()
        };
        let weight_grams = parse_weight_grams(meta_str(meta, "_weight"), &weight_unit);
        let image_url = meta_str(meta, "_thumbnail_id")
            .parse::<i64>()
            .ok()
            .and_then(|id| attachment_guids.get(&id))
            .cloned()
            .unwrap_or_default();
        let status_raw = row_str(r, "post_status");
        let status = if status_raw.is_empty() {
            "publish".into()
        } else {
            status_raw
        };

        if dry_run {
            let synth_id = -old_id.max(1);
            old_variation_id_to_new_id.insert(old_id, synth_id);
            report.variations_imported += 1;
        } else {
            let variation = ProductVariation {
                product_id: new_parent_id,
                sku,
                attributes,
                regular_price_cents,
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
                Ok(created) => {
                    old_variation_id_to_new_id.insert(old_id, created.id);
                    existing_vars_cache
                        .entry(new_parent_id)
                        .or_default()
                        .push(created);
                    report.variations_imported += 1;
                }
                Err(e) => {
                    report.skipped += 1;
                    report
                        .warnings
                        .push(format!("Variation #{old_id} skipped: {e}"));
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Step 4: Migrate post_type = 'shop_coupon'
    // -------------------------------------------------------------------------
    let mut existing_coupon_codes: HashSet<String> = list_coupons(cx)?
        .into_iter()
        .map(|c| normalize_code(&c.code))
        .collect();

    let coupon_rows = cx.host_db_query(&format!(
        "SELECT ID, post_title, post_excerpt, post_status \
         FROM {p}posts \
         WHERE post_type = 'shop_coupon' AND post_status NOT IN ('auto-draft', 'trash') \
         ORDER BY ID ASC"
    ))?;
    let coupon_old_ids: Vec<i64> = coupon_rows
        .iter()
        .filter_map(|r| row_i64(r, "ID"))
        .collect();
    let coupon_meta_map = load_postmeta_for_ids(cx, &p, &coupon_old_ids)?;

    for r in &coupon_rows {
        let old_id = row_i64(r, "ID").unwrap_or(0);
        let code = normalize_code(&row_str(r, "post_title"));
        if code.is_empty() {
            report.skipped += 1;
            report
                .warnings
                .push(format!("Coupon #{old_id} skipped: empty coupon code"));
            continue;
        }
        if existing_coupon_codes.contains(&code) {
            report.skipped += 1;
            continue;
        }

        let empty_meta = HashMap::new();
        let meta = coupon_meta_map.get(&old_id).unwrap_or(&empty_meta);
        let raw_dtype = meta_str(meta, "discount_type");
        let discount_type = match raw_dtype.to_ascii_lowercase().as_str() {
            "fixed_cart" => DiscountType::FixedCart,
            "fixed_product" => DiscountType::FixedProduct,
            _ => DiscountType::Percent,
        };
        let raw_amount = meta_str(meta, "coupon_amount");
        let amount = match discount_type {
            DiscountType::Percent => parse_percent_to_bps(raw_amount).unwrap_or(0),
            DiscountType::FixedCart | DiscountType::FixedProduct => {
                parse_decimal_to_cents(raw_amount, &settings.currency).unwrap_or(0)
            }
        };
        let usage_limit = meta_str(meta, "usage_limit").parse::<i32>().unwrap_or(0);
        let usage_limit_per_user = meta_str(meta, "usage_limit_per_user")
            .parse::<i32>()
            .unwrap_or(0);
        let usage_count = meta_str(meta, "usage_count").parse::<i32>().unwrap_or(0);
        let minimum_amount_cents =
            parse_decimal_to_cents(meta_str(meta, "minimum_amount"), &settings.currency)
                .unwrap_or(0);
        let maximum_amount_cents =
            parse_decimal_to_cents(meta_str(meta, "maximum_amount"), &settings.currency)
                .unwrap_or(0);
        let individual_use = meta_bool(meta, "individual_use");
        let free_shipping = meta_bool(meta, "free_shipping");
        let raw_exp = meta_str(meta, "date_expires");
        let expires_at = parse_wp_timestamp(if raw_exp.is_empty() {
            meta_str(meta, "expiry_date")
        } else {
            raw_exp
        });
        let status_raw = row_str(r, "post_status");
        let status = if status_raw.is_empty() {
            "publish".into()
        } else {
            status_raw
        };

        if dry_run {
            existing_coupon_codes.insert(code);
            report.coupons_imported += 1;
        } else {
            let coupon = Coupon {
                code: code.clone(),
                discount_type,
                amount,
                description: row_str(r, "post_excerpt"),
                minimum_amount_cents,
                maximum_amount_cents,
                individual_use,
                free_shipping,
                usage_limit,
                usage_limit_per_user,
                usage_count,
                expires_at,
                status,
                ..Default::default()
            };
            match create_coupon(cx, coupon) {
                Ok(created) => {
                    if usage_count > 0 {
                        let _ = cx.host_db_execute(&format!(
                            "UPDATE {p}wc_coupons SET usage_count = {usage_count} WHERE id = {}",
                            created.id
                        ));
                    }
                    existing_coupon_codes.insert(code);
                    report.coupons_imported += 1;
                }
                Err(e) => {
                    report.skipped += 1;
                    report
                        .warnings
                        .push(format!("Coupon '{code}' skipped: {e}"));
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Step 5: Migrate post_type = 'shop_order' (+ legacy order items if present)
    // -------------------------------------------------------------------------
    let existing_key_rows = cx.host_db_query(&format!("SELECT order_key FROM {p}wc_orders"))?;
    let mut existing_order_keys: HashSet<String> = existing_key_rows
        .iter()
        .map(|r| row_str(r, "order_key"))
        .filter(|k| !k.is_empty())
        .collect();

    let order_rows = cx.host_db_query(&format!(
        "SELECT ID, post_status, post_date, post_modified, post_excerpt \
         FROM {p}posts \
         WHERE post_type = 'shop_order' AND post_status NOT IN ('auto-draft', 'trash') \
         ORDER BY ID ASC"
    ))?;
    let order_old_ids: Vec<i64> = order_rows.iter().filter_map(|r| row_i64(r, "ID")).collect();
    let order_meta_map = load_postmeta_for_ids(cx, &p, &order_old_ids)?;

    let has_legacy_order_items =
        table_exists(cx, &format!("{p}woocommerce_order_items"), "order_item_id")
            && table_exists(
                cx,
                &format!("{p}woocommerce_order_itemmeta"),
                "order_item_id",
            );

    let now = now_utc_str(cx);
    let orders_table = format!("{p}wc_orders");
    let items_table = format!("{p}wc_order_items");

    for r in &order_rows {
        let old_order_id = row_i64(r, "ID").unwrap_or(0);
        let empty_meta = HashMap::new();
        let meta = order_meta_map.get(&old_order_id).unwrap_or(&empty_meta);

        let raw_key = meta_str(meta, "_order_key");
        let order_key = if raw_key.is_empty() {
            format!("wc_migrated_order_{old_order_id}")
        } else {
            raw_key.to_owned()
        };

        if existing_order_keys.contains(&order_key) {
            report.skipped += 1;
            continue;
        }

        if dry_run {
            existing_order_keys.insert(order_key);
            report.orders_imported += 1;
            continue;
        }

        let status = normalize_order_status(&row_str(r, "post_status"));
        let cur_raw = meta_str(meta, "_order_currency");
        let currency = if cur_raw.is_empty() {
            settings.currency.clone()
        } else {
            cur_raw.to_ascii_uppercase()
        };

        let billing = Address {
            first_name: meta_str(meta, "_billing_first_name").to_owned(),
            last_name: meta_str(meta, "_billing_last_name").to_owned(),
            company: meta_str(meta, "_billing_company").to_owned(),
            address_1: meta_str(meta, "_billing_address_1").to_owned(),
            address_2: meta_str(meta, "_billing_address_2").to_owned(),
            city: meta_str(meta, "_billing_city").to_owned(),
            state: meta_str(meta, "_billing_state").to_owned(),
            postcode: meta_str(meta, "_billing_postcode").to_owned(),
            country: meta_str(meta, "_billing_country").to_owned(),
            email: meta_str(meta, "_billing_email").to_owned(),
            phone: meta_str(meta, "_billing_phone").to_owned(),
        };
        let raw_shipping = Address {
            first_name: meta_str(meta, "_shipping_first_name").to_owned(),
            last_name: meta_str(meta, "_shipping_last_name").to_owned(),
            company: meta_str(meta, "_shipping_company").to_owned(),
            address_1: meta_str(meta, "_shipping_address_1").to_owned(),
            address_2: meta_str(meta, "_shipping_address_2").to_owned(),
            city: meta_str(meta, "_shipping_city").to_owned(),
            state: meta_str(meta, "_shipping_state").to_owned(),
            postcode: meta_str(meta, "_shipping_postcode").to_owned(),
            country: meta_str(meta, "_shipping_country").to_owned(),
            email: String::new(),
            phone: meta_str(meta, "_shipping_phone").to_owned(),
        };
        let shipping = if raw_shipping.is_empty() {
            billing.clone()
        } else {
            raw_shipping
        };

        let total_cents =
            parse_decimal_to_cents(meta_str(meta, "_order_total"), &currency).unwrap_or(0);
        let order_tax =
            parse_decimal_to_cents(meta_str(meta, "_order_tax"), &currency).unwrap_or(0);
        let ship_tax =
            parse_decimal_to_cents(meta_str(meta, "_order_shipping_tax"), &currency).unwrap_or(0);
        let tax_total_cents = order_tax + ship_tax;
        let shipping_total_cents =
            parse_decimal_to_cents(meta_str(meta, "_order_shipping"), &currency).unwrap_or(0);
        let discount_total_cents =
            parse_decimal_to_cents(meta_str(meta, "_cart_discount"), &currency).unwrap_or(0);

        let payment_method = meta_str(meta, "_payment_method").to_owned();
        let payment_method_title = meta_str(meta, "_payment_method_title").to_owned();
        let transaction_id = meta_str(meta, "_transaction_id").to_owned();
        let customer_id = meta_str(meta, "_customer_user").parse::<i64>().unwrap_or(0);
        let customer_email = billing.email.clone();
        let customer_note = row_str(r, "post_excerpt");

        let created_raw = row_str(r, "post_date");
        let created_at = if created_raw.trim().is_empty() {
            now.clone()
        } else {
            created_raw
        };
        let updated_raw = row_str(r, "post_modified");
        let updated_at = if updated_raw.trim().is_empty() {
            created_at.clone()
        } else {
            updated_raw
        };
        let date_paid_raw = meta_str(meta, "_date_paid");
        let date_paid = parse_wp_timestamp(if date_paid_raw.is_empty() {
            meta_str(meta, "_paid_date")
        } else {
            date_paid_raw
        });
        let date_completed_raw = meta_str(meta, "_date_completed");
        let date_completed = parse_wp_timestamp(if date_completed_raw.is_empty() {
            meta_str(meta, "_completed_date")
        } else {
            date_completed_raw
        });

        let raw_order_num = meta_str(meta, "_order_number");
        let order_number = if raw_order_num.is_empty() {
            format!("{}{old_order_id}", settings.order_number_prefix)
        } else {
            raw_order_num.to_owned()
        };

        // Load legacy order items (line_item, coupon, shipping) if the legacy tables exist.
        let mut parsed_line_items: Vec<LegacyLineItem> = Vec::new();
        let mut order_coupons: Vec<String> = Vec::new();
        let mut shipping_method = String::new();
        let mut shipping_method_title = String::new();

        if has_legacy_order_items {
            let legacy_items = cx.host_db_query(&format!(
                "SELECT order_item_id, order_item_name, order_item_type \
                 FROM {p}woocommerce_order_items \
                 WHERE order_id = {old_order_id} \
                 ORDER BY order_item_id ASC"
            ))?;
            for item_row in &legacy_items {
                let item_id = row_i64(item_row, "order_item_id").unwrap_or(0);
                let item_name = row_str(item_row, "order_item_name");
                let item_type = row_str(item_row, "order_item_type");

                let imeta_rows = cx.host_db_query(&format!(
                    "SELECT meta_key, meta_value FROM {p}woocommerce_order_itemmeta \
                     WHERE order_item_id = {item_id}"
                ))?;
                let mut imeta: HashMap<String, String> = HashMap::new();
                for mr in &imeta_rows {
                    let k = row_str(mr, "meta_key");
                    if !k.is_empty() {
                        imeta.insert(k, row_str(mr, "meta_value"));
                    }
                }

                match item_type.as_str() {
                    "line_item" => {
                        let legacy_pid =
                            meta_str(&imeta, "_product_id").parse::<i64>().unwrap_or(0);
                        let legacy_vid = meta_str(&imeta, "_variation_id")
                            .parse::<i64>()
                            .unwrap_or(0);
                        let mapped_pid = old_product_id_to_new_id
                            .get(&legacy_pid)
                            .copied()
                            .filter(|&id| id > 0)
                            .unwrap_or(0);
                        let mapped_vid = old_variation_id_to_new_id
                            .get(&legacy_vid)
                            .copied()
                            .filter(|&id| id > 0)
                            .unwrap_or(0);
                        let qty = meta_str(&imeta, "_qty").parse::<i32>().unwrap_or(1).max(1);
                        let line_total =
                            parse_decimal_to_cents(meta_str(&imeta, "_line_total"), &currency)
                                .unwrap_or(0);
                        let line_sub =
                            parse_decimal_to_cents(meta_str(&imeta, "_line_subtotal"), &currency)
                                .unwrap_or(line_total);
                        let line_tax =
                            parse_decimal_to_cents(meta_str(&imeta, "_line_tax"), &currency)
                                .unwrap_or(0);
                        let unit_price = line_sub / i64::from(qty);
                        parsed_line_items.push(LegacyLineItem {
                            product_id: mapped_pid,
                            variation_id: mapped_vid,
                            name: item_name,
                            sku: meta_str(&imeta, "_sku").to_owned(),
                            quantity: qty,
                            unit_price_cents: unit_price,
                            subtotal_cents: line_sub,
                            total_cents: line_total,
                            tax_cents: line_tax,
                        });
                    }
                    "coupon" => {
                        let code = normalize_code(&item_name);
                        if !code.is_empty() && !order_coupons.contains(&code) {
                            order_coupons.push(code);
                        }
                    }
                    "shipping" => {
                        if shipping_method_title.is_empty() {
                            shipping_method_title = item_name;
                        }
                        if shipping_method.is_empty() {
                            shipping_method = meta_str(&imeta, "method_id").to_owned();
                        }
                    }
                    _ => {}
                }
            }
        }

        let subtotal_cents = if !parsed_line_items.is_empty() {
            parsed_line_items.iter().map(|i| i.subtotal_cents).sum()
        } else {
            (total_cents - shipping_total_cents - tax_total_cents + discount_total_cents).max(0)
        };

        let billing_json = serde_json::to_string(&billing).unwrap_or_else(|_| "{}".into());
        let shipping_json = serde_json::to_string(&shipping).unwrap_or_else(|_| "{}".into());
        let coupons_json = serde_json::to_string(&order_coupons).unwrap_or_else(|_| "[]".into());
        let refunded_total_cents = if status == "refunded" { total_cents } else { 0 };

        let order_sql = format!(
            "INSERT INTO {orders_table} (
                order_number, order_key, status, currency, customer_id, customer_email,
                billing_json, shipping_json, payment_method, payment_method_title, transaction_id,
                shipping_method, shipping_method_title,
                subtotal_cents, discount_total_cents, shipping_total_cents, tax_total_cents, total_cents, refunded_total_cents,
                coupons_json, customer_note, created_via, date_paid, date_completed, created_at, updated_at
            ) VALUES (
                {onum}, {okey}, {st}, {cur}, {cid}, {cemail},
                {bjson}, {sjson}, {pm}, {pmt}, {txid},
                {sm}, {smt},
                {sub}, {disc}, {ship}, {tax}, {tot}, {ref_tot},
                {cjson}, {note}, 'php-migration', {dp}, {dc}, {cr}, {upd}
            )",
            onum = sql_str(cx, &order_number),
            okey = sql_str(cx, &order_key),
            st = sql_str(cx, &status),
            cur = sql_str(cx, &currency),
            cid = customer_id,
            cemail = sql_str(cx, &customer_email),
            bjson = sql_str(cx, &billing_json),
            sjson = sql_str(cx, &shipping_json),
            pm = sql_str(cx, &payment_method),
            pmt = sql_str(cx, &payment_method_title),
            txid = sql_str(cx, &transaction_id),
            sm = sql_str(cx, &shipping_method),
            smt = sql_str(cx, &shipping_method_title),
            sub = subtotal_cents,
            disc = discount_total_cents,
            ship = shipping_total_cents,
            tax = tax_total_cents,
            tot = total_cents,
            ref_tot = refunded_total_cents,
            cjson = sql_str(cx, &coupons_json),
            note = sql_str(cx, &customer_note),
            dp = sql_str(cx, &date_paid),
            dc = sql_str(cx, &date_completed),
            cr = sql_str(cx, &created_at),
            upd = sql_str(cx, &updated_at),
        );

        match insert_returning_id(cx, &order_sql, &orders_table) {
            Ok(new_order_id) => {
                for item in &parsed_line_items {
                    let item_sql = format!(
                        "INSERT INTO {items_table} (
                            order_id, product_id, variation_id, name, sku, quantity,
                            unit_price_cents, subtotal_cents, total_cents, tax_cents, meta_json
                        ) VALUES (
                            {new_order_id}, {pid}, {vid}, {name}, {sku}, {qty},
                            {unit}, {sub}, {tot}, {tax}, '{{}}'
                        )",
                        pid = item.product_id,
                        vid = item.variation_id,
                        name = sql_str(cx, &item.name),
                        sku = sql_str(cx, &item.sku),
                        qty = item.quantity,
                        unit = item.unit_price_cents,
                        sub = item.subtotal_cents,
                        tot = item.total_cents,
                        tax = item.tax_cents,
                    );
                    if let Err(e) = cx.host_db_execute(&item_sql) {
                        report.warnings.push(format!(
                            "Order #{old_order_id} item '{}' failed: {e}",
                            item.name
                        ));
                    }
                }
                existing_order_keys.insert(order_key);
                report.orders_imported += 1;
            }
            Err(e) => {
                report.skipped += 1;
                report
                    .warnings
                    .push(format!("Order #{old_order_id} skipped: {e}"));
            }
        }
    }

    Ok(report)
}

struct LegacyLineItem {
    product_id: i64,
    variation_id: i64,
    name: String,
    sku: String,
    quantity: i32,
    unit_price_cents: i64,
    subtotal_cents: i64,
    total_cents: i64,
    tax_cents: i64,
}
