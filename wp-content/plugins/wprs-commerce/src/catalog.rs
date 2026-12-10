//! Product catalog, variations, categories, reviews, and inventory management.

use crate::money::cents_to_decimal_str;
use crate::schema::{
    ensure_schema, insert_returning_id, now_utc_str, row_bool, row_i32, row_i64, row_opt_str,
    row_str, row_str_ref, sql_str,
};
use crate::settings::CommerceSettings;
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::sync::RwLock;
use std::time::{Duration, Instant};
use wprs_sdk::PluginHost;

const CATEGORY_CACHE_TTL: Duration = Duration::from_secs(5);
const MAX_CACHED_PRODUCTS: usize = 512;
const MAX_CACHED_CATEGORY_LINKS: usize = 1024;
const MAX_CACHED_VARIATIONS: usize = 1024;
const MAX_CACHED_VARIATION_LISTS: usize = 512;
const MAX_CACHED_PRODUCT_PAGES: usize = 64;

#[derive(Default)]
struct CategoryListCache {
    by_prefix: RwLock<Vec<(String, Instant, Vec<ProductCategory>)>>,
}

#[derive(Default)]
struct PrefixCatalogCache {
    products_by_id: HashMap<i64, Product>,
    slug_to_id: HashMap<String, i64>,
    category_ids_by_product: HashMap<i64, Vec<i64>>,
    variations_by_id: HashMap<i64, ProductVariation>,
    variations_by_product: HashMap<i64, Vec<ProductVariation>>,
    product_pages: HashMap<ProductFilter, ProductPage>,
}

impl PrefixCatalogCache {
    fn put_product(&mut self, mut prod: Product) {
        if prod.id <= 0 {
            return;
        }
        prod.category_ids.clear();
        if self.products_by_id.len() >= MAX_CACHED_PRODUCTS
            && !self.products_by_id.contains_key(&prod.id)
        {
            self.products_by_id.clear();
            self.slug_to_id.clear();
        }
        if let Some(prev) = self.products_by_id.get(&prod.id)
            && prev.slug != prod.slug
        {
            self.slug_to_id.remove(&prev.slug);
        }
        if !prod.slug.is_empty() {
            self.slug_to_id.insert(prod.slug.clone(), prod.id);
        }
        self.products_by_id.insert(prod.id, prod);
    }

    fn put_category_ids(&mut self, product_id: i64, cat_ids: Vec<i64>) {
        if product_id <= 0 {
            return;
        }
        if self.category_ids_by_product.len() >= MAX_CACHED_CATEGORY_LINKS
            && !self.category_ids_by_product.contains_key(&product_id)
        {
            self.category_ids_by_product.clear();
        }
        self.category_ids_by_product.insert(product_id, cat_ids);
    }

    fn put_variation(&mut self, var: ProductVariation) {
        if var.id <= 0 {
            return;
        }
        if self.variations_by_id.len() >= MAX_CACHED_VARIATIONS
            && !self.variations_by_id.contains_key(&var.id)
        {
            self.variations_by_id.clear();
        }
        self.variations_by_id.insert(var.id, var);
    }

    fn put_variations_for_product(&mut self, product_id: i64, vars: Vec<ProductVariation>) {
        if product_id <= 0 {
            return;
        }
        for v in &vars {
            self.put_variation(v.clone());
        }
        if self.variations_by_product.len() >= MAX_CACHED_VARIATION_LISTS
            && !self.variations_by_product.contains_key(&product_id)
        {
            self.variations_by_product.clear();
        }
        self.variations_by_product.insert(product_id, vars);
    }

    fn put_product_page(&mut self, filter: ProductFilter, page: ProductPage) {
        if self.product_pages.len() >= MAX_CACHED_PRODUCT_PAGES
            && !self.product_pages.contains_key(&filter)
        {
            self.product_pages.clear();
        }
        self.product_pages.insert(filter, page);
    }

    fn invalidate_product(&mut self, product_id: i64) {
        if let Some(old) = self.products_by_id.remove(&product_id)
            && !old.slug.is_empty()
        {
            self.slug_to_id.remove(&old.slug);
        }
        self.slug_to_id.retain(|_, id| *id != product_id);
        self.product_pages.clear();
    }

    fn invalidate_product_and_children(&mut self, product_id: i64) {
        self.invalidate_product(product_id);
        self.category_ids_by_product.remove(&product_id);
        self.variations_by_product.remove(&product_id);
        self.variations_by_id
            .retain(|_, var| var.product_id != product_id);
    }

    fn invalidate_variation(&mut self, variation_id: i64, product_id: Option<i64>) {
        let removed_pid = self
            .variations_by_id
            .remove(&variation_id)
            .map(|v| v.product_id);
        if let Some(pid) = product_id.or(removed_pid) {
            self.variations_by_product.remove(&pid);
        }
        self.variations_by_product
            .retain(|_, list| !list.iter().any(|v| v.id == variation_id));
        self.product_pages.clear();
    }
}

/// Process-wide bounded read-through cache for products, slugs, category links, and variations,
/// keyed by table prefix inside `PluginHost::host_shared_state()`.
#[derive(Default)]
struct CatalogCache {
    by_prefix: RwLock<Vec<(String, PrefixCatalogCache)>>,
}

impl CatalogCache {
    fn read_prefix<R>(&self, prefix: &str, f: impl FnOnce(&PrefixCatalogCache) -> R) -> Option<R> {
        let guard = self.by_prefix.read().ok()?;
        guard.iter().find(|(p, _)| p == prefix).map(|(_, c)| f(c))
    }

    fn write_prefix<R>(&self, prefix: &str, f: impl FnOnce(&mut PrefixCatalogCache) -> R) -> R {
        let mut guard = self.by_prefix.write().unwrap_or_else(|e| e.into_inner());
        if let Some((_, c)) = guard.iter_mut().find(|(p, _)| p == prefix) {
            return f(c);
        }
        guard.push((prefix.to_owned(), PrefixCatalogCache::default()));
        f(&mut guard.last_mut().expect("just pushed").1)
    }
}

/// Invalidate the in-process category list cache for the current site's table prefix.
pub fn invalidate_category_cache<C: PluginHost>(cx: &C) {
    let cache = cx
        .host_shared_state()
        .get_or_init(CategoryListCache::default);
    let prefix = cx.host_table_prefix();
    let mut guard = cache.by_prefix.write().unwrap_or_else(|e| e.into_inner());
    guard.retain(|(p, _, _)| p != &prefix);
    invalidate_product_pages_cache(cx);
}

/// Invalidate cached `list_products` pages for the current site's table prefix.
pub(crate) fn invalidate_product_pages_cache<C: PluginHost>(cx: &C) {
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    let prefix = cx.host_table_prefix();
    cache.write_prefix(&prefix, |c| c.product_pages.clear());
}

/// Invalidate all in-process catalog caches (products, variations, categories) for this site.
pub fn invalidate_catalog_cache<C: PluginHost>(cx: &C) {
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    let prefix = cx.host_table_prefix();
    let mut guard = cache.by_prefix.write().unwrap_or_else(|e| e.into_inner());
    guard.retain(|(p, _)| p != &prefix);
    invalidate_category_cache(cx);
}

fn invalidate_product_cache<C: PluginHost>(cx: &C, product_id: i64) {
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    let prefix = cx.host_table_prefix();
    cache.write_prefix(&prefix, |c| c.invalidate_product(product_id));
}

fn invalidate_product_and_children_cache<C: PluginHost>(cx: &C, product_id: i64) {
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    let prefix = cx.host_table_prefix();
    cache.write_prefix(&prefix, |c| c.invalidate_product_and_children(product_id));
}

fn invalidate_product_category_links_cache<C: PluginHost>(cx: &C, product_id: i64) {
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    let prefix = cx.host_table_prefix();
    cache.write_prefix(&prefix, |c| {
        c.category_ids_by_product.remove(&product_id);
        c.product_pages.clear();
    });
}

fn invalidate_all_category_links_cache<C: PluginHost>(cx: &C) {
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    let prefix = cx.host_table_prefix();
    cache.write_prefix(&prefix, |c| {
        c.category_ids_by_product.clear();
        c.product_pages.clear();
    });
}

fn invalidate_variation_cache<C: PluginHost>(cx: &C, variation_id: i64, product_id: Option<i64>) {
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    let prefix = cx.host_table_prefix();
    cache.write_prefix(&prefix, |c| {
        c.invalidate_variation(variation_id, product_id);
    });
}

fn parse_json_vec<T: serde::de::DeserializeOwned>(
    row: &HashMap<String, Option<String>>,
    col: &str,
) -> Vec<T> {
    match row_str_ref(row, col) {
        None | Some("") | Some("[]") => Vec::new(),
        Some(raw) => serde_json::from_str(raw).unwrap_or_default(),
    }
}

fn parse_json_btree(row: &HashMap<String, Option<String>>, col: &str) -> BTreeMap<String, String> {
    match row_str_ref(row, col) {
        None | Some("") | Some("{}") => BTreeMap::new(),
        Some(raw) => serde_json::from_str(raw).unwrap_or_default(),
    }
}

pub(crate) fn dedup_positive_ids(ids: &[i64]) -> Vec<i64> {
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids {
        if id > 0 && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

pub(crate) fn join_i64_ids(ids: &[i64]) -> String {
    let mut s = String::with_capacity(ids.len() * 6);
    for (idx, id) in ids.iter().enumerate() {
        if idx > 0 {
            s.push(',');
        }
        let _ = write!(s, "{id}");
    }
    s
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProductType {
    #[default]
    Simple,
    Variable,
    Digital,
    External,
    Grouped,
}

impl ProductType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Simple => "simple",
            Self::Variable => "variable",
            Self::Digital => "digital",
            Self::External => "external",
            Self::Grouped => "grouped",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "variable" => Self::Variable,
            "digital" | "virtual" => Self::Digital,
            "external" => Self::External,
            "grouped" => Self::Grouped,
            _ => Self::Simple,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductAttribute {
    pub name: String,
    pub options: Vec<String>,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub variation: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DownloadFile {
    pub id: String,
    pub name: String,
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Product {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub product_type: ProductType,
    pub status: String,
    pub sku: String,
    pub regular_price_cents: i64,
    pub sale_price_cents: Option<i64>,
    pub sale_start: String,
    pub sale_end: String,
    #[serde(default)]
    pub date_on_sale_from: String,
    #[serde(default)]
    pub date_on_sale_to: String,
    pub description: String,
    pub short_description: String,
    pub manage_stock: bool,
    pub stock_quantity: i32,
    pub stock_status: String,
    pub backorders: String,
    pub weight_grams: i32,
    pub length_mm: i32,
    pub width_mm: i32,
    pub height_mm: i32,
    pub virtual_product: bool,
    pub downloadable: bool,
    pub downloads: Vec<DownloadFile>,
    pub image_url: String,
    pub gallery: Vec<String>,
    #[serde(default)]
    pub gallery_urls: Vec<String>,
    pub attributes: Vec<ProductAttribute>,
    #[serde(default)]
    pub grouped_ids: Vec<i64>,
    pub tax_status: String,
    pub tax_class: String,
    pub shipping_class: String,
    pub external_url: String,
    pub button_text: String,
    pub featured: bool,
    pub catalog_visibility: String,
    pub menu_order: i32,
    pub rating_avg_x100: i32,
    pub review_count: i32,
    pub total_sales: i32,
    pub category_ids: Vec<i64>,
    pub created_at: String,
    pub updated_at: String,
}

impl Default for Product {
    fn default() -> Self {
        Self {
            id: 0,
            slug: String::new(),
            name: String::new(),
            product_type: ProductType::Simple,
            status: "publish".into(),
            sku: String::new(),
            regular_price_cents: 0,
            sale_price_cents: None,
            sale_start: String::new(),
            sale_end: String::new(),
            date_on_sale_from: String::new(),
            date_on_sale_to: String::new(),
            description: String::new(),
            short_description: String::new(),
            manage_stock: false,
            stock_quantity: 0,
            stock_status: "instock".into(),
            backorders: "no".into(),
            weight_grams: 0,
            length_mm: 0,
            width_mm: 0,
            height_mm: 0,
            virtual_product: false,
            downloadable: false,
            downloads: Vec::new(),
            image_url: String::new(),
            gallery: Vec::new(),
            gallery_urls: Vec::new(),
            attributes: Vec::new(),
            grouped_ids: Vec::new(),
            tax_status: "taxable".into(),
            tax_class: String::new(),
            shipping_class: String::new(),
            external_url: String::new(),
            button_text: String::new(),
            featured: false,
            catalog_visibility: "visible".into(),
            menu_order: 0,
            rating_avg_x100: 0,
            review_count: 0,
            total_sales: 0,
            category_ids: Vec::new(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

impl Product {
    fn has_sale_schedule(&self) -> bool {
        !self.date_on_sale_from.trim().is_empty()
            || !self.date_on_sale_to.trim().is_empty()
            || !self.sale_start.trim().is_empty()
            || !self.sale_end.trim().is_empty()
    }

    /// Whether the product is on sale at the given UTC timestamp (`YYYY-MM-DD` or `YYYY-MM-DD HH:MM:SS`).
    pub fn is_on_sale_at(&self, now_utc: &str) -> bool {
        let Some(sale) = self.sale_price_cents else {
            return false;
        };
        if sale < 0 || sale >= self.regular_price_cents {
            return false;
        }
        let from = if !self.date_on_sale_from.trim().is_empty() {
            self.date_on_sale_from.trim()
        } else {
            self.sale_start.trim()
        };
        let to = if !self.date_on_sale_to.trim().is_empty() {
            self.date_on_sale_to.trim()
        } else {
            self.sale_end.trim()
        };
        let now = now_utc.trim();
        if !from.is_empty() && now < from {
            return false;
        }
        if !to.is_empty() {
            let after_end = if to.len() == 10 && now.len() > 10 && now.is_char_boundary(10) {
                &now[..10] > to
            } else {
                now > to
            };
            if after_end {
                return false;
            }
        }
        true
    }

    /// Active selling price at `now_utc` (sale price if `is_on_sale_at(now_utc)`, else regular price).
    pub fn active_price_cents_at(&self, now_utc: &str) -> i64 {
        if self.is_on_sale_at(now_utc) {
            self.sale_price_cents.unwrap_or(self.regular_price_cents)
        } else {
            self.regular_price_cents
        }
    }

    /// Active selling price (sale price when set and lower than regular price).
    pub fn active_price_cents(&self) -> i64 {
        if self.has_sale_schedule() {
            let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
            return self.active_price_cents_at(&now);
        }
        match self.sale_price_cents {
            Some(sale)
                if sale >= 0
                    && (self.regular_price_cents == 0 || sale < self.regular_price_cents) =>
            {
                sale
            }
            _ => self.regular_price_cents,
        }
    }

    pub fn is_on_sale(&self) -> bool {
        if self.has_sale_schedule() {
            let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
            return self.is_on_sale_at(&now);
        }
        self.sale_price_cents
            .is_some_and(|s| s >= 0 && s < self.regular_price_cents)
    }

    pub fn is_in_stock(&self) -> bool {
        if self.stock_status == "outofstock" {
            return false;
        }
        if self.manage_stock && self.stock_quantity <= 0 && self.backorders == "no" {
            return false;
        }
        true
    }

    pub fn rating_average_str(&self) -> String {
        format!("{:.2}", f64::from(self.rating_avg_x100) / 100.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProductVariation {
    pub id: i64,
    pub product_id: i64,
    pub sku: String,
    pub attributes: BTreeMap<String, String>,
    pub regular_price_cents: i64,
    pub sale_price_cents: Option<i64>,
    pub manage_stock: bool,
    pub stock_quantity: i32,
    pub stock_status: String,
    pub image_url: String,
    pub weight_grams: i32,
    pub status: String,
    pub created_at: String,
}

impl ProductVariation {
    pub fn active_price_cents(&self) -> i64 {
        match self.sale_price_cents {
            Some(sale)
                if sale >= 0
                    && (self.regular_price_cents == 0 || sale < self.regular_price_cents) =>
            {
                sale
            }
            _ => self.regular_price_cents,
        }
    }

    pub fn label(&self) -> String {
        self.attributes
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProductCategory {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub parent_id: i64,
    pub description: String,
    pub image_url: String,
    pub display_order: i32,
    pub count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProductReview {
    pub id: i64,
    pub product_id: i64,
    pub user_id: i64,
    pub reviewer_name: String,
    pub reviewer_email: String,
    pub rating: i32,
    pub review_text: String,
    pub verified_purchase: bool,
    pub status: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ProductFilter {
    pub search: Option<String>,
    pub status: Option<String>,
    pub product_type: Option<String>,
    pub category_id: Option<i64>,
    pub category_slug: Option<String>,
    pub tag_slug: Option<String>,
    pub sku: Option<String>,
    pub featured: Option<bool>,
    pub on_sale: Option<bool>,
    pub min_price_cents: Option<i64>,
    pub max_price_cents: Option<i64>,
    pub orderby: String,
    pub page: usize,
    pub per_page: usize,
}

#[derive(Debug, Clone)]
pub struct ProductPage {
    pub products: Vec<Product>,
    pub total: i64,
    pub page: usize,
    pub per_page: usize,
}

/// Sanitize a human title into a clean URL slug.
pub fn slugify(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "item".into() } else { out }
}

fn ensure_unique_slug<C: PluginHost>(
    cx: &mut C,
    table: &str,
    desired: &str,
    exclude_id: i64,
) -> Result<String, String> {
    let base = slugify(desired);
    let mut candidate = base.clone();
    for suffix in 2..=999 {
        let sql = format!(
            "SELECT id FROM {table} WHERE slug = {} AND id != {exclude_id} LIMIT 1",
            sql_str(cx, &candidate)
        );
        let rows = cx.host_db_query(&sql)?;
        if rows.is_empty() {
            return Ok(candidate);
        }
        candidate = format!("{base}-{suffix}");
    }
    Ok(format!("{base}-{}", crate::crypto::random_hex(3)))
}

fn parse_product_row(row: &HashMap<String, Option<String>>) -> Product {
    Product {
        id: row_i64(row, "id").unwrap_or(0),
        slug: row_str(row, "slug"),
        name: row_str(row, "name"),
        product_type: ProductType::parse(&row_str(row, "product_type")),
        status: row_str(row, "status"),
        sku: row_str(row, "sku"),
        regular_price_cents: row_i64(row, "regular_price_cents").unwrap_or(0),
        sale_price_cents: row_i64(row, "sale_price_cents"),
        sale_start: row_str(row, "sale_start"),
        sale_end: row_str(row, "sale_end"),
        date_on_sale_from: row_str(row, "date_on_sale_from"),
        date_on_sale_to: row_str(row, "date_on_sale_to"),
        description: row_str(row, "description"),
        short_description: row_str(row, "short_description"),
        manage_stock: row_bool(row, "manage_stock"),
        stock_quantity: row_i32(row, "stock_quantity"),
        stock_status: row_str(row, "stock_status"),
        backorders: row_str(row, "backorders"),
        weight_grams: row_i32(row, "weight_grams"),
        length_mm: row_i32(row, "length_mm"),
        width_mm: row_i32(row, "width_mm"),
        height_mm: row_i32(row, "height_mm"),
        virtual_product: row_bool(row, "virtual_product"),
        downloadable: row_bool(row, "downloadable"),
        downloads: parse_json_vec(row, "downloads_json"),
        image_url: row_str(row, "image_url"),
        gallery: parse_json_vec(row, "gallery_json"),
        gallery_urls: parse_json_vec(row, "gallery_urls_json"),
        attributes: parse_json_vec(row, "attributes_json"),
        grouped_ids: parse_json_vec(row, "grouped_ids_json"),
        tax_status: row_str(row, "tax_status"),
        tax_class: row_str(row, "tax_class"),
        shipping_class: row_str(row, "shipping_class"),
        external_url: row_str(row, "external_url"),
        button_text: row_str(row, "button_text"),
        featured: row_bool(row, "featured"),
        catalog_visibility: row_str(row, "catalog_visibility"),
        menu_order: row_i32(row, "menu_order"),
        rating_avg_x100: row_i32(row, "rating_avg"),
        review_count: row_i32(row, "review_count"),
        total_sales: row_i32(row, "total_sales"),
        category_ids: Vec::new(),
        created_at: row_str(row, "created_at"),
        updated_at: row_str(row, "updated_at"),
    }
}

pub(crate) fn attach_category_ids<C: PluginHost>(
    cx: &mut C,
    products: &mut [Product],
) -> Result<(), String> {
    if products.is_empty() {
        return Ok(());
    }
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);

    let mut missing_ids: Vec<i64> = Vec::new();
    let cached_hits = cache.read_prefix(&p, |c| {
        let mut hits: Vec<Option<Vec<i64>>> = Vec::with_capacity(products.len());
        for pr in products.iter() {
            hits.push(c.category_ids_by_product.get(&pr.id).cloned());
        }
        hits
    });
    if let Some(hits) = cached_hits {
        for (pr, hit) in products.iter_mut().zip(hits) {
            if let Some(cats) = hit {
                pr.category_ids = cats;
            } else if pr.id > 0 && !missing_ids.contains(&pr.id) {
                missing_ids.push(pr.id);
            }
        }
    } else {
        for pr in products.iter() {
            if pr.id > 0 && !missing_ids.contains(&pr.id) {
                missing_ids.push(pr.id);
            }
        }
    }

    if missing_ids.is_empty() {
        return Ok(());
    }

    let in_clause = join_i64_ids(&missing_ids);
    let rows = cx.host_db_query(&format!(
        "SELECT product_id, category_id FROM {p}wc_product_category_links WHERE product_id IN ({in_clause})"
    ))?;
    let mut map: HashMap<i64, Vec<i64>> = HashMap::with_capacity(missing_ids.len());
    for r in rows {
        if let (Some(pid), Some(cid)) = (row_i64(&r, "product_id"), row_i64(&r, "category_id")) {
            map.entry(pid).or_default().push(cid);
        }
    }

    cache.write_prefix(&p, |c| {
        for &pid in &missing_ids {
            let cats = map.get(&pid).cloned().unwrap_or_default();
            c.put_category_ids(pid, cats);
        }
    });

    for pr in products {
        if missing_ids.contains(&pr.id) {
            pr.category_ids = map.get(&pr.id).cloned().unwrap_or_default();
        }
    }
    Ok(())
}

pub fn create_product<C: PluginHost>(cx: &mut C, mut product: Product) -> Result<Product, String> {
    ensure_schema(cx)?;
    if product.name.trim().is_empty() {
        return Err("Product name is required".into());
    }
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_products");
    let raw_slug = if product.slug.trim().is_empty() {
        product.name.clone()
    } else {
        product.slug.clone()
    };
    product.slug = ensure_unique_slug(cx, &table, &raw_slug, 0)?;
    if product.status.is_empty() {
        product.status = "publish".into();
    }
    if product.stock_status.is_empty() {
        product.stock_status = if product.manage_stock && product.stock_quantity <= 0 {
            "outofstock".into()
        } else {
            "instock".into()
        };
    }
    if product.tax_status.is_empty() {
        product.tax_status = "taxable".into();
    }
    if product.backorders.is_empty() {
        product.backorders = "no".into();
    }
    if product.catalog_visibility.is_empty() {
        product.catalog_visibility = "visible".into();
    }
    if product.product_type == ProductType::Digital {
        product.virtual_product = true;
    }
    let now = now_utc_str(cx);
    if product.created_at.trim().is_empty() {
        product.created_at = now.clone();
    }
    product.updated_at = now;

    let sale_sql = match product.sale_price_cents {
        Some(v) => v.to_string(),
        None => "NULL".into(),
    };
    for dl in &product.downloads {
        crate::downloads::validate_download_file_path(&dl.file)?;
    }
    let downloads_json = serde_json::to_string(&product.downloads).unwrap_or_else(|_| "[]".into());
    let gallery_json = serde_json::to_string(&product.gallery).unwrap_or_else(|_| "[]".into());
    let gallery_urls_json =
        serde_json::to_string(&product.gallery_urls).unwrap_or_else(|_| "[]".into());
    let attrs_json = serde_json::to_string(&product.attributes).unwrap_or_else(|_| "[]".into());
    let grouped_ids_json =
        serde_json::to_string(&product.grouped_ids).unwrap_or_else(|_| "[]".into());

    let sql = format!(
        "INSERT INTO {table} (
            slug, name, product_type, status, sku, regular_price_cents, sale_price_cents,
            sale_start, sale_end, date_on_sale_from, date_on_sale_to, description, short_description,
            manage_stock, stock_quantity, stock_status, backorders,
            weight_grams, length_mm, width_mm, height_mm,
            virtual_product, downloadable, downloads_json,
            image_url, gallery_json, gallery_urls_json, attributes_json, grouped_ids_json,
            tax_status, tax_class, shipping_class, external_url, button_text,
            featured, catalog_visibility, menu_order, rating_avg, review_count, total_sales,
            created_at, updated_at
        ) VALUES (
            {slug}, {name}, {ptype}, {status}, {sku}, {reg}, {sale},
            {sale_start}, {sale_end}, {date_from}, {date_to}, {desc}, {short_desc},
            {manage_stock}, {stock_qty}, {stock_status}, {backorders},
            {weight}, {len}, {wid}, {hgt},
            {virt}, {dl}, {dl_json},
            {img}, {gal_json}, {gal_urls_json}, {attr_json}, {grouped_json},
            {tax_status}, {tax_class}, {ship_class}, {ext_url}, {btn_text},
            {featured}, {vis}, {menu_order}, 0, 0, 0,
            {created}, {updated}
        )",
        slug = sql_str(cx, &product.slug),
        name = sql_str(cx, &product.name),
        ptype = sql_str(cx, product.product_type.as_str()),
        status = sql_str(cx, &product.status),
        sku = sql_str(cx, &product.sku),
        reg = product.regular_price_cents,
        sale = sale_sql,
        sale_start = sql_str(cx, &product.sale_start),
        sale_end = sql_str(cx, &product.sale_end),
        date_from = sql_str(cx, &product.date_on_sale_from),
        date_to = sql_str(cx, &product.date_on_sale_to),
        desc = sql_str(cx, &product.description),
        short_desc = sql_str(cx, &product.short_description),
        manage_stock = i32::from(product.manage_stock),
        stock_qty = product.stock_quantity,
        stock_status = sql_str(cx, &product.stock_status),
        backorders = sql_str(cx, &product.backorders),
        weight = product.weight_grams,
        len = product.length_mm,
        wid = product.width_mm,
        hgt = product.height_mm,
        virt = i32::from(product.virtual_product),
        dl = i32::from(product.downloadable),
        dl_json = sql_str(cx, &downloads_json),
        img = sql_str(cx, &product.image_url),
        gal_json = sql_str(cx, &gallery_json),
        gal_urls_json = sql_str(cx, &gallery_urls_json),
        attr_json = sql_str(cx, &attrs_json),
        grouped_json = sql_str(cx, &grouped_ids_json),
        tax_status = sql_str(cx, &product.tax_status),
        tax_class = sql_str(cx, &product.tax_class),
        ship_class = sql_str(cx, &product.shipping_class),
        ext_url = sql_str(cx, &product.external_url),
        btn_text = sql_str(cx, &product.button_text),
        featured = i32::from(product.featured),
        vis = sql_str(cx, &product.catalog_visibility),
        menu_order = product.menu_order,
        created = sql_str(cx, &product.created_at),
        updated = sql_str(cx, &product.updated_at),
    );
    product.id = insert_returning_id(cx, &sql, &table)?;
    invalidate_product_cache(cx, product.id);
    if !product.category_ids.is_empty() {
        set_product_categories(cx, product.id, &product.category_ids)?;
    } else {
        invalidate_product_category_links_cache(cx, product.id);
    }
    Ok(product)
}

pub fn update_product<C: PluginHost>(cx: &mut C, mut product: Product) -> Result<Product, String> {
    ensure_schema(cx)?;
    if product.id <= 0 {
        return Err("Invalid product ID".into());
    }
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_products");
    let raw_slug = if product.slug.trim().is_empty() {
        product.name.clone()
    } else {
        product.slug.clone()
    };
    product.slug = ensure_unique_slug(cx, &table, &raw_slug, product.id)?;
    product.updated_at = now_utc_str(cx);

    let sale_sql = match product.sale_price_cents {
        Some(v) => v.to_string(),
        None => "NULL".into(),
    };
    for dl in &product.downloads {
        crate::downloads::validate_download_file_path(&dl.file)?;
    }
    let downloads_json = serde_json::to_string(&product.downloads).unwrap_or_else(|_| "[]".into());
    let gallery_json = serde_json::to_string(&product.gallery).unwrap_or_else(|_| "[]".into());
    let gallery_urls_json =
        serde_json::to_string(&product.gallery_urls).unwrap_or_else(|_| "[]".into());
    let attrs_json = serde_json::to_string(&product.attributes).unwrap_or_else(|_| "[]".into());
    let grouped_ids_json =
        serde_json::to_string(&product.grouped_ids).unwrap_or_else(|_| "[]".into());

    let created_clause = if !product.created_at.trim().is_empty() {
        format!(", created_at = {}", sql_str(cx, product.created_at.trim()))
    } else {
        String::new()
    };

    let sql = format!(
        "UPDATE {table} SET
            slug = {slug},
            name = {name},
            product_type = {ptype},
            status = {status},
            sku = {sku},
            regular_price_cents = {reg},
            sale_price_cents = {sale},
            sale_start = {sale_start},
            sale_end = {sale_end},
            date_on_sale_from = {date_from},
            date_on_sale_to = {date_to},
            description = {desc},
            short_description = {short_desc},
            manage_stock = {manage_stock},
            stock_quantity = {stock_qty},
            stock_status = {stock_status},
            backorders = {backorders},
            weight_grams = {weight},
            length_mm = {len},
            width_mm = {wid},
            height_mm = {hgt},
            virtual_product = {virt},
            downloadable = {dl},
            downloads_json = {dl_json},
            image_url = {img},
            gallery_json = {gal_json},
            gallery_urls_json = {gal_urls_json},
            attributes_json = {attr_json},
            grouped_ids_json = {grouped_json},
            tax_status = {tax_status},
            tax_class = {tax_class},
            shipping_class = {ship_class},
            external_url = {ext_url},
            button_text = {btn_text},
            featured = {featured},
            catalog_visibility = {vis},
            menu_order = {menu_order},
            updated_at = {updated}{created_clause}
        WHERE id = {id}",
        id = product.id,
        slug = sql_str(cx, &product.slug),
        name = sql_str(cx, &product.name),
        ptype = sql_str(cx, product.product_type.as_str()),
        status = sql_str(cx, &product.status),
        sku = sql_str(cx, &product.sku),
        reg = product.regular_price_cents,
        sale = sale_sql,
        sale_start = sql_str(cx, &product.sale_start),
        sale_end = sql_str(cx, &product.sale_end),
        date_from = sql_str(cx, &product.date_on_sale_from),
        date_to = sql_str(cx, &product.date_on_sale_to),
        desc = sql_str(cx, &product.description),
        short_desc = sql_str(cx, &product.short_description),
        manage_stock = i32::from(product.manage_stock),
        stock_qty = product.stock_quantity,
        stock_status = sql_str(cx, &product.stock_status),
        backorders = sql_str(cx, &product.backorders),
        weight = product.weight_grams,
        len = product.length_mm,
        wid = product.width_mm,
        hgt = product.height_mm,
        virt = i32::from(product.virtual_product),
        dl = i32::from(product.downloadable),
        dl_json = sql_str(cx, &downloads_json),
        img = sql_str(cx, &product.image_url),
        gal_json = sql_str(cx, &gallery_json),
        gal_urls_json = sql_str(cx, &gallery_urls_json),
        attr_json = sql_str(cx, &attrs_json),
        grouped_json = sql_str(cx, &grouped_ids_json),
        tax_status = sql_str(cx, &product.tax_status),
        tax_class = sql_str(cx, &product.tax_class),
        ship_class = sql_str(cx, &product.shipping_class),
        ext_url = sql_str(cx, &product.external_url),
        btn_text = sql_str(cx, &product.button_text),
        featured = i32::from(product.featured),
        vis = sql_str(cx, &product.catalog_visibility),
        menu_order = product.menu_order,
        updated = sql_str(cx, &product.updated_at),
    );
    cx.host_db_execute(&sql)?;
    invalidate_product_cache(cx, product.id);
    set_product_categories(cx, product.id, &product.category_ids)?;
    Ok(product)
}

pub fn delete_product<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    force: bool,
) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    if force {
        cx.host_db_execute(&format!(
            "DELETE FROM {p}wc_product_variations WHERE product_id = {product_id}"
        ))?;
        cx.host_db_execute(&format!(
            "DELETE FROM {p}wc_product_category_links WHERE product_id = {product_id}"
        ))?;
        cx.host_db_execute(&format!(
            "DELETE FROM {p}wc_product_reviews WHERE product_id = {product_id}"
        ))?;
        let n = cx.host_db_execute(&format!(
            "DELETE FROM {p}wc_products WHERE id = {product_id}"
        ))?;
        invalidate_product_and_children_cache(cx, product_id);
        invalidate_category_cache(cx);
        Ok(n > 0)
    } else {
        let now = sql_str(cx, &now_utc_str(cx));
        let n = cx.host_db_execute(&format!(
            "UPDATE {p}wc_products SET status = 'trash', updated_at = {now} WHERE id = {product_id}"
        ))?;
        invalidate_product_and_children_cache(cx, product_id);
        Ok(n > 0)
    }
}

/// Fetch a single product row without loading its category link rows.
pub(crate) fn get_product_raw<C: PluginHost>(
    cx: &mut C,
    id: i64,
) -> Result<Option<Product>, String> {
    if id <= 0 {
        return Ok(None);
    }
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    if let Some(Some(cached)) = cache.read_prefix(&p, |c| c.products_by_id.get(&id).cloned()) {
        return Ok(Some(cached));
    }
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_products WHERE id = {id} LIMIT 1"
    ))?;
    let found = rows.first().map(parse_product_row);
    if let Some(ref prod) = found {
        cache.write_prefix(&p, |c| c.put_product(prod.clone()));
    }
    Ok(found)
}

pub fn get_product<C: PluginHost>(cx: &mut C, id: i64) -> Result<Option<Product>, String> {
    let Some(prod) = get_product_raw(cx, id)? else {
        return Ok(None);
    };
    let mut list = vec![prod];
    attach_category_ids(cx, &mut list)?;
    Ok(list.into_iter().next())
}

/// Batch-fetch products by ID in a single `IN (...)` query (plus one query for category links).
pub fn get_products_by_ids<C: PluginHost>(
    cx: &mut C,
    ids: &[i64],
) -> Result<HashMap<i64, Product>, String> {
    get_products_by_ids_with_categories(cx, ids, true)
}

/// Batch-fetch products by ID in a single `IN (...)` query, optionally attaching `category_ids`.
pub(crate) fn get_products_by_ids_with_categories<C: PluginHost>(
    cx: &mut C,
    ids: &[i64],
    include_categories: bool,
) -> Result<HashMap<i64, Product>, String> {
    let unique = dedup_positive_ids(ids);
    if unique.is_empty() {
        return Ok(HashMap::new());
    }
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);

    let (mut products, missing) = if let Some((hits, misses)) = cache.read_prefix(&p, |c| {
        let mut hits = Vec::with_capacity(unique.len());
        let mut misses = Vec::new();
        for &id in &unique {
            if let Some(prod) = c.products_by_id.get(&id) {
                hits.push(prod.clone());
            } else {
                misses.push(id);
            }
        }
        (hits, misses)
    }) {
        (hits, misses)
    } else {
        (Vec::with_capacity(unique.len()), unique)
    };

    if !missing.is_empty() {
        let in_clause = join_i64_ids(&missing);
        let rows = cx.host_db_query(&format!(
            "SELECT * FROM {p}wc_products WHERE id IN ({in_clause})"
        ))?;
        let fetched: Vec<Product> = rows.iter().map(parse_product_row).collect();
        if !fetched.is_empty() {
            cache.write_prefix(&p, |c| {
                for prod in &fetched {
                    c.put_product(prod.clone());
                }
            });
            products.extend(fetched);
        }
    }

    if include_categories && !products.is_empty() {
        attach_category_ids(cx, &mut products)?;
    }
    let mut map = HashMap::with_capacity(products.len());
    for prod in products {
        map.insert(prod.id, prod);
    }
    Ok(map)
}

pub fn get_product_by_slug<C: PluginHost>(
    cx: &mut C,
    slug: &str,
) -> Result<Option<Product>, String> {
    if slug.is_empty() {
        return Ok(None);
    }
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    if let Some(Some(cached)) = cache.read_prefix(&p, |c| {
        c.slug_to_id
            .get(slug)
            .and_then(|id| c.products_by_id.get(id).cloned())
    }) {
        let mut list = vec![cached];
        attach_category_ids(cx, &mut list)?;
        return Ok(list.into_iter().next());
    }
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_products WHERE slug = {} LIMIT 1",
        sql_str(cx, slug)
    ))?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let prod = parse_product_row(row);
    cache.write_prefix(&p, |c| c.put_product(prod.clone()));
    let mut list = vec![prod];
    attach_category_ids(cx, &mut list)?;
    Ok(list.into_iter().next())
}

pub fn list_products<C: PluginHost>(
    cx: &mut C,
    filter: &ProductFilter,
) -> Result<ProductPage, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    if let Some(cached) = cache
        .read_prefix(&p, |c| c.product_pages.get(filter).cloned())
        .flatten()
    {
        return Ok(cached);
    }

    let mut wheres: Vec<String> = Vec::new();
    let mut join = String::new();

    if let Some(ref st) = filter.status {
        if st != "any" && !st.is_empty() {
            wheres.push(format!("pr.status = {}", sql_str(cx, st)));
        }
    } else {
        wheres.push("pr.status != 'trash'".into());
    }
    if let Some(ref pt) = filter.product_type
        && !pt.is_empty()
    {
        wheres.push(format!("pr.product_type = {}", sql_str(cx, pt)));
    }
    if let Some(ref sku) = filter.sku
        && !sku.is_empty()
    {
        wheres.push(format!("pr.sku = {}", sql_str(cx, sku)));
    }
    if let Some(feat) = filter.featured {
        wheres.push(format!("pr.featured = {}", i32::from(feat)));
    }
    if filter.on_sale == Some(true) {
        wheres.push(
            "pr.sale_price_cents IS NOT NULL AND pr.sale_price_cents < pr.regular_price_cents"
                .into(),
        );
    }
    if let Some(min) = filter.min_price_cents {
        wheres.push(format!(
            "COALESCE(pr.sale_price_cents, pr.regular_price_cents) >= {min}"
        ));
    }
    if let Some(max) = filter.max_price_cents {
        wheres.push(format!(
            "COALESCE(pr.sale_price_cents, pr.regular_price_cents) <= {max}"
        ));
    }
    if let Some(ref q) = filter.search {
        let trimmed = q.trim();
        if !trimmed.is_empty() {
            let like = sql_str(cx, &format!("%{}%", crate::schema::esc_like(trimmed)));
            let esc = sql_str(cx, "\\");
            wheres.push(format!(
                "(pr.name LIKE {like} ESCAPE {esc} OR pr.sku LIKE {like} ESCAPE {esc} OR pr.short_description LIKE {like} ESCAPE {esc} OR pr.description LIKE {like} ESCAPE {esc})"
            ));
        }
    }
    if let Some(cat_id) = filter.category_id {
        join.push_str(&format!(
            " INNER JOIN {p}wc_product_category_links pcl ON pcl.product_id = pr.id"
        ));
        wheres.push(format!("pcl.category_id = {cat_id}"));
    } else if let Some(ref cat_slug) = filter.category_slug
        && !cat_slug.is_empty()
    {
        join.push_str(&format!(
            " INNER JOIN {p}wc_product_category_links pcl ON pcl.product_id = pr.id \
              INNER JOIN {p}wc_product_categories pc ON pc.id = pcl.category_id"
        ));
        wheres.push(format!("pc.slug = {}", sql_str(cx, cat_slug)));
    }
    if let Some(ref tag_slug) = filter.tag_slug {
        let trimmed = tag_slug.trim();
        if !trimmed.is_empty() {
            join.push_str(&format!(
                " INNER JOIN {p}wc_product_tag_links ptl ON ptl.product_id = pr.id \
                  INNER JOIN {p}wc_product_tags pt ON pt.id = ptl.tag_id"
            ));
            wheres.push(format!("LOWER(pt.slug) = LOWER({})", sql_str(cx, trimmed)));
        }
    }

    let where_clause = if wheres.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", wheres.join(" AND "))
    };

    let order = match filter.orderby.as_str() {
        "price" => "COALESCE(pr.sale_price_cents, pr.regular_price_cents) ASC, pr.id DESC",
        "price-desc" => "COALESCE(pr.sale_price_cents, pr.regular_price_cents) DESC, pr.id DESC",
        "title" => "pr.name ASC, pr.id DESC",
        "popularity" => "pr.total_sales DESC, pr.id DESC",
        "rating" => "pr.rating_avg DESC, pr.review_count DESC, pr.id DESC",
        "menu_order" => "pr.menu_order ASC, pr.name ASC",
        _ => "pr.id DESC",
    };

    let page = filter.page.max(1);
    let per_page = if filter.per_page == 0 {
        20
    } else {
        filter.per_page.min(100)
    };
    let offset = (page - 1) * per_page;

    let (count_expr, select_cols) = if join.is_empty() {
        ("COUNT(*)", "pr.*")
    } else {
        ("COUNT(DISTINCT pr.id)", "DISTINCT pr.*")
    };
    let count_rows = cx.host_db_query(&format!(
        "SELECT {count_expr} AS cnt FROM {p}wc_products pr{join}{where_clause}"
    ))?;
    let total = count_rows
        .first()
        .and_then(|r| row_i64(r, "cnt"))
        .unwrap_or(0);

    if total == 0 || (offset as i64) >= total {
        let empty = ProductPage {
            products: Vec::new(),
            total,
            page,
            per_page,
        };
        cache.write_prefix(&p, |c| c.put_product_page(filter.clone(), empty.clone()));
        return Ok(empty);
    }

    let rows = cx.host_db_query(&format!(
        "SELECT {select_cols} FROM {p}wc_products pr{join}{where_clause} ORDER BY {order} LIMIT {per_page} OFFSET {offset}"
    ))?;
    let mut products: Vec<Product> = rows.iter().map(parse_product_row).collect();
    if !products.is_empty() {
        cache.write_prefix(&p, |c| {
            for prod in &products {
                c.put_product(prod.clone());
            }
        });
    }
    attach_category_ids(cx, &mut products)?;
    let result = ProductPage {
        products,
        total,
        page,
        per_page,
    };
    cache.write_prefix(&p, |c| c.put_product_page(filter.clone(), result.clone()));
    Ok(result)
}

/// Atomically deduct `qty` units of stock for checkout, enforcing `stock_quantity >= qty`
/// in SQL to prevent concurrent overselling. Returns `Ok(true)` if a stock-managed row was
/// decremented, `Ok(false)` if stock management is disabled for the item.
pub fn deduct_stock_atomic<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    variation_id: i64,
    qty: i32,
) -> Result<bool, String> {
    ensure_schema(cx)?;
    if qty <= 0 {
        return Err("Quantity must be at least 1".into());
    }
    let p = cx.host_table_prefix();
    if variation_id > 0
        && let Some(var) = get_variation(cx, variation_id)?
        && var.manage_stock
    {
        let affected = cx.host_db_execute(&format!(
            "UPDATE {p}wc_product_variations \
             SET stock_quantity = stock_quantity - {qty}, \
                 stock_status = CASE WHEN stock_quantity - {qty} > 0 THEN 'instock' ELSE 'outofstock' END \
             WHERE id = {variation_id} AND manage_stock = 1 AND stock_quantity >= {qty}"
        ))?;
        invalidate_variation_cache(cx, variation_id, Some(var.product_id));
        if affected == 0 {
            return Err("Insufficient stock for selected product variation".into());
        }
        return Ok(true);
    }
    if let Some(prod) = get_product_raw(cx, product_id)?
        && prod.manage_stock
    {
        let affected = if prod.backorders != "no" {
            cx.host_db_execute(&format!(
                "UPDATE {p}wc_products \
                 SET stock_quantity = CASE WHEN stock_quantity - {qty} > 0 THEN stock_quantity - {qty} ELSE 0 END, \
                     stock_status = CASE WHEN stock_quantity - {qty} > 0 THEN 'instock' ELSE 'onbackorder' END \
                 WHERE id = {product_id} AND manage_stock = 1"
            ))?
        } else {
            cx.host_db_execute(&format!(
                "UPDATE {p}wc_products \
                 SET stock_quantity = stock_quantity - {qty}, \
                     stock_status = CASE WHEN stock_quantity - {qty} > 0 THEN 'instock' ELSE 'outofstock' END \
                 WHERE id = {product_id} AND manage_stock = 1 AND stock_quantity >= {qty}"
            ))?
        };
        invalidate_product_cache(cx, product_id);
        if affected == 0 {
            return Err(format!("Insufficient stock for '{}'", prod.name));
        }
        return Ok(true);
    }
    Ok(false)
}

/// Adjust stock atomically by `delta` (negative to deduct, positive to restock on cancel/refund/rollback).
pub fn adjust_stock<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    variation_id: i64,
    delta: i32,
) -> Result<(), String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    if variation_id > 0
        && let Some(var) = get_variation(cx, variation_id)?
        && var.manage_stock
    {
        cx.host_db_execute(&format!(
            "UPDATE {p}wc_product_variations \
             SET stock_quantity = CASE WHEN stock_quantity + ({delta}) > 0 THEN stock_quantity + ({delta}) ELSE 0 END, \
                 stock_status = CASE WHEN stock_quantity + ({delta}) > 0 THEN 'instock' ELSE 'outofstock' END \
             WHERE id = {variation_id} AND manage_stock = 1"
        ))?;
        invalidate_variation_cache(cx, variation_id, Some(var.product_id));
        return Ok(());
    }
    if let Some(prod) = get_product_raw(cx, product_id)?
        && prod.manage_stock
    {
        let zero_status = if prod.backorders != "no" {
            "onbackorder"
        } else {
            "outofstock"
        };
        cx.host_db_execute(&format!(
            "UPDATE {p}wc_products \
             SET stock_quantity = CASE WHEN stock_quantity + ({delta}) > 0 THEN stock_quantity + ({delta}) ELSE 0 END, \
                 stock_status = CASE WHEN stock_quantity + ({delta}) > 0 THEN 'instock' ELSE '{zero_status}' END \
             WHERE id = {product_id} AND manage_stock = 1"
        ))?;
        invalidate_product_cache(cx, product_id);
    }
    Ok(())
}

pub fn increment_total_sales<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    qty: i32,
) -> Result<(), String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    cx.host_db_execute(&format!(
        "UPDATE {p}wc_products \
         SET total_sales = CASE WHEN total_sales + ({qty}) > 0 THEN total_sales + ({qty}) ELSE 0 END \
         WHERE id = {product_id}"
    ))?;
    invalidate_product_cache(cx, product_id);
    Ok(())
}

/// Pure in-memory stock validation against an already-loaded `Product` and optional `ProductVariation`.
pub(crate) fn validate_stock_for_loaded(
    product: &Product,
    variation: Option<&ProductVariation>,
    product_id: i64,
    variation_id: i64,
    requested_qty: i32,
) -> Result<(), String> {
    if requested_qty <= 0 {
        return Err("Quantity must be at least 1".into());
    }
    if product.status != "publish" {
        return Err(format!(
            "Product '{}' is not available for purchase",
            product.name
        ));
    }
    if variation_id > 0 {
        let var = variation.ok_or_else(|| format!("Variation #{variation_id} not found"))?;
        if var.product_id != product_id {
            return Err("Variation does not belong to this product".into());
        }
        if var.stock_status == "outofstock" {
            return Err(format!(
                "'{}' ({}) is out of stock",
                product.name,
                var.label()
            ));
        }
        if var.manage_stock && var.stock_quantity < requested_qty {
            return Err(format!(
                "Only {} left in stock for '{}' ({})",
                var.stock_quantity,
                product.name,
                var.label()
            ));
        }
        return Ok(());
    }
    if !product.is_in_stock() {
        return Err(format!("'{}' is out of stock", product.name));
    }
    if product.manage_stock && product.backorders == "no" && product.stock_quantity < requested_qty
    {
        return Err(format!(
            "Only {} left in stock for '{}'",
            product.stock_quantity, product.name
        ));
    }
    Ok(())
}

/// Check stock availability and return the loaded `(Product, Option<ProductVariation>)` so callers
/// can reuse them without re-querying the database.
pub(crate) fn check_stock_available_returning<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    variation_id: i64,
    requested_qty: i32,
) -> Result<(Product, Option<ProductVariation>), String> {
    if requested_qty <= 0 {
        return Err("Quantity must be at least 1".into());
    }
    let product = get_product_raw(cx, product_id)?
        .ok_or_else(|| format!("Product #{product_id} not found"))?;
    let variation = if variation_id > 0 {
        Some(
            get_variation(cx, variation_id)?
                .ok_or_else(|| format!("Variation #{variation_id} not found"))?,
        )
    } else {
        None
    };
    validate_stock_for_loaded(
        &product,
        variation.as_ref(),
        product_id,
        variation_id,
        requested_qty,
    )?;
    Ok((product, variation))
}

/// Check if `requested_qty` can be purchased for `(product_id, variation_id)`.
pub fn check_stock_available<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    variation_id: i64,
    requested_qty: i32,
) -> Result<(), String> {
    check_stock_available_returning(cx, product_id, variation_id, requested_qty).map(|_| ())
}

// --- Variations ---

fn parse_variation_row(row: &HashMap<String, Option<String>>) -> ProductVariation {
    ProductVariation {
        id: row_i64(row, "id").unwrap_or(0),
        product_id: row_i64(row, "product_id").unwrap_or(0),
        sku: row_str(row, "sku"),
        attributes: parse_json_btree(row, "attributes_json"),
        regular_price_cents: row_i64(row, "regular_price_cents").unwrap_or(0),
        sale_price_cents: row_i64(row, "sale_price_cents"),
        manage_stock: row_bool(row, "manage_stock"),
        stock_quantity: row_i32(row, "stock_quantity"),
        stock_status: row_str(row, "stock_status"),
        image_url: row_str(row, "image_url"),
        weight_grams: row_i32(row, "weight_grams"),
        status: row_str(row, "status"),
        created_at: row_str(row, "created_at"),
    }
}

pub fn create_variation<C: PluginHost>(
    cx: &mut C,
    mut var: ProductVariation,
) -> Result<ProductVariation, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_product_variations");
    if var.stock_status.is_empty() {
        var.stock_status = "instock".into();
    }
    if var.status.is_empty() {
        var.status = "publish".into();
    }
    var.created_at = now_utc_str(cx);
    let attrs_json = serde_json::to_string(&var.attributes).unwrap_or_else(|_| "{}".into());
    let sale_sql = match var.sale_price_cents {
        Some(v) => v.to_string(),
        None => "NULL".into(),
    };
    let sql = format!(
        "INSERT INTO {table} (
            product_id, sku, attributes_json, regular_price_cents, sale_price_cents,
            manage_stock, stock_quantity, stock_status, image_url, weight_grams, status, created_at
        ) VALUES (
            {pid}, {sku}, {attrs}, {reg}, {sale}, {ms}, {sq}, {ss}, {img}, {wt}, {st}, {cr}
        )",
        pid = var.product_id,
        sku = sql_str(cx, &var.sku),
        attrs = sql_str(cx, &attrs_json),
        reg = var.regular_price_cents,
        sale = sale_sql,
        ms = i32::from(var.manage_stock),
        sq = var.stock_quantity,
        ss = sql_str(cx, &var.stock_status),
        img = sql_str(cx, &var.image_url),
        wt = var.weight_grams,
        st = sql_str(cx, &var.status),
        cr = sql_str(cx, &var.created_at),
    );
    var.id = insert_returning_id(cx, &sql, &table)?;
    invalidate_variation_cache(cx, var.id, Some(var.product_id));
    Ok(var)
}

pub fn get_variation<C: PluginHost>(
    cx: &mut C,
    variation_id: i64,
) -> Result<Option<ProductVariation>, String> {
    if variation_id <= 0 {
        return Ok(None);
    }
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    if let Some(Some(cached)) =
        cache.read_prefix(&p, |c| c.variations_by_id.get(&variation_id).cloned())
    {
        return Ok(Some(cached));
    }
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_product_variations WHERE id = {variation_id} LIMIT 1"
    ))?;
    let found = rows.first().map(parse_variation_row);
    if let Some(ref var) = found {
        cache.write_prefix(&p, |c| c.put_variation(var.clone()));
    }
    Ok(found)
}

/// Batch-fetch variations by variation ID in a single `IN (...)` query.
pub fn get_variations_by_ids<C: PluginHost>(
    cx: &mut C,
    ids: &[i64],
) -> Result<HashMap<i64, ProductVariation>, String> {
    let unique = dedup_positive_ids(ids);
    if unique.is_empty() {
        return Ok(HashMap::new());
    }
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);

    let mut map = HashMap::with_capacity(unique.len());
    let missing = if let Some((hits, misses)) = cache.read_prefix(&p, |c| {
        let mut hits = Vec::with_capacity(unique.len());
        let mut misses = Vec::new();
        for &id in &unique {
            if let Some(v) = c.variations_by_id.get(&id) {
                hits.push(v.clone());
            } else {
                misses.push(id);
            }
        }
        (hits, misses)
    }) {
        for v in hits {
            map.insert(v.id, v);
        }
        misses
    } else {
        unique
    };

    if !missing.is_empty() {
        let in_clause = join_i64_ids(&missing);
        let rows = cx.host_db_query(&format!(
            "SELECT * FROM {p}wc_product_variations WHERE id IN ({in_clause})"
        ))?;
        let mut fetched = Vec::with_capacity(rows.len());
        for r in &rows {
            let var = parse_variation_row(r);
            fetched.push(var);
        }
        if !fetched.is_empty() {
            cache.write_prefix(&p, |c| {
                for v in &fetched {
                    c.put_variation(v.clone());
                }
            });
            for v in fetched {
                map.insert(v.id, v);
            }
        }
    }
    Ok(map)
}

/// Batch-fetch all variations for a list of `product_id`s in a single `IN (...)` query.
pub fn get_variations_for_products<C: PluginHost>(
    cx: &mut C,
    product_ids: &[i64],
) -> Result<HashMap<i64, Vec<ProductVariation>>, String> {
    let unique = dedup_positive_ids(product_ids);
    if unique.is_empty() {
        return Ok(HashMap::new());
    }
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);

    let mut map: HashMap<i64, Vec<ProductVariation>> = HashMap::with_capacity(unique.len());
    let missing = if let Some((hits, misses)) = cache.read_prefix(&p, |c| {
        let mut hits = Vec::with_capacity(unique.len());
        let mut misses = Vec::new();
        for &pid in &unique {
            if let Some(vars) = c.variations_by_product.get(&pid) {
                hits.push((pid, vars.clone()));
            } else {
                misses.push(pid);
            }
        }
        (hits, misses)
    }) {
        for (pid, vars) in hits {
            if !vars.is_empty() {
                map.insert(pid, vars);
            }
        }
        misses
    } else {
        unique
    };

    if !missing.is_empty() {
        let in_clause = join_i64_ids(&missing);
        let rows = cx.host_db_query(&format!(
            "SELECT * FROM {p}wc_product_variations WHERE product_id IN ({in_clause}) ORDER BY id ASC"
        ))?;
        let mut fetched_map: HashMap<i64, Vec<ProductVariation>> =
            HashMap::with_capacity(missing.len());
        for r in &rows {
            let var = parse_variation_row(r);
            fetched_map.entry(var.product_id).or_default().push(var);
        }
        cache.write_prefix(&p, |c| {
            for &pid in &missing {
                let list = fetched_map.get(&pid).cloned().unwrap_or_default();
                c.put_variations_for_product(pid, list);
            }
        });
        for (pid, vars) in fetched_map {
            if !vars.is_empty() {
                map.insert(pid, vars);
            }
        }
    }
    Ok(map)
}

pub fn list_variations<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
) -> Result<Vec<ProductVariation>, String> {
    if product_id <= 0 {
        return Ok(Vec::new());
    }
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);
    if let Some(Some(cached)) =
        cache.read_prefix(&p, |c| c.variations_by_product.get(&product_id).cloned())
    {
        return Ok(cached);
    }
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_product_variations WHERE product_id = {product_id} ORDER BY id ASC"
    ))?;
    let vars: Vec<ProductVariation> = rows.iter().map(parse_variation_row).collect();
    cache.write_prefix(&p, |c| {
        c.put_variations_for_product(product_id, vars.clone());
    });
    Ok(vars)
}

pub fn delete_variation<C: PluginHost>(cx: &mut C, variation_id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let n = cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_product_variations WHERE id = {variation_id}"
    ))?;
    invalidate_variation_cache(cx, variation_id, None);
    Ok(n > 0)
}

/// Generate missing `ProductVariation` rows from the Cartesian product of a product's variation attributes.
///
/// Uses attributes marked `variation == true`, or falls back to all attributes with non-empty options
/// when none are explicitly flagged. Caps the generated matrix at 200 combinations for safety and skips
/// attribute combinations that already exist on the product.
pub fn generate_variations_from_attributes<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    default_regular_price_cents: i64,
) -> Result<Vec<ProductVariation>, String> {
    const MAX_COMBINATIONS: usize = 200;
    ensure_schema(cx)?;
    let product =
        get_product(cx, product_id)?.ok_or_else(|| format!("Product #{product_id} not found"))?;

    let collect_attrs = |only_variation: bool| -> Vec<(String, Vec<String>)> {
        product
            .attributes
            .iter()
            .filter(|a| !only_variation || a.variation)
            .filter_map(|a| {
                let name = a.name.trim();
                if name.is_empty() {
                    return None;
                }
                let mut opts = Vec::new();
                for opt in &a.options {
                    let trimmed = opt.trim();
                    if !trimmed.is_empty() && !opts.iter().any(|o: &String| o == trimmed) {
                        opts.push(trimmed.to_owned());
                    }
                }
                if opts.is_empty() {
                    None
                } else {
                    Some((name.to_owned(), opts))
                }
            })
            .collect()
    };

    let mut attr_specs = collect_attrs(true);
    if attr_specs.is_empty() {
        attr_specs = collect_attrs(false);
    }
    if attr_specs.is_empty() {
        return Ok(Vec::new());
    }

    let mut combos: Vec<Vec<(String, String)>> = vec![Vec::new()];
    for (attr_name, opts) in &attr_specs {
        let mut next = Vec::new();
        'outer: for base in &combos {
            for opt in opts {
                if next.len() >= MAX_COMBINATIONS {
                    break 'outer;
                }
                let mut entry = base.clone();
                entry.push((attr_name.clone(), opt.clone()));
                next.push(entry);
            }
        }
        combos = next;
    }

    let existing = list_variations(cx, product_id)?;
    let parent_sku = product.sku.trim();
    let mut created = Vec::new();

    for pairs in combos {
        let mut attr_map = BTreeMap::new();
        for (k, v) in &pairs {
            attr_map.insert(k.clone(), v.clone());
        }
        if existing.iter().any(|v| v.attributes == attr_map) {
            continue;
        }
        let sku = if parent_sku.is_empty() {
            String::new()
        } else {
            let parts: Vec<String> = pairs
                .iter()
                .map(|(_, opt)| slugify(opt).to_ascii_uppercase())
                .collect();
            format!("{parent_sku}-{}", parts.join("-"))
        };
        let var = create_variation(
            cx,
            ProductVariation {
                product_id,
                sku,
                attributes: attr_map,
                regular_price_cents: default_regular_price_cents.max(0),
                sale_price_cents: None,
                manage_stock: false,
                stock_quantity: 0,
                stock_status: "instock".into(),
                weight_grams: product.weight_grams,
                status: "publish".into(),
                ..Default::default()
            },
        )?;
        created.push(var);
    }

    Ok(created)
}

/// Clone an existing product into a new draft copy with a unique slug, cleared SKU,
/// and copied categories, tags, upsells/cross-sells/grouped relations, and variations.
pub fn duplicate_product<C: PluginHost>(cx: &mut C, product_id: i64) -> Result<Product, String> {
    ensure_schema(cx)?;
    let orig =
        get_product(cx, product_id)?.ok_or_else(|| format!("Product #{product_id} not found"))?;

    let draft_copy = Product {
        id: 0,
        slug: format!("{}-copy", orig.slug),
        name: format!("{} (Copy)", orig.name),
        product_type: orig.product_type,
        status: "draft".into(),
        sku: String::new(),
        regular_price_cents: orig.regular_price_cents,
        sale_price_cents: orig.sale_price_cents,
        sale_start: orig.sale_start,
        sale_end: orig.sale_end,
        date_on_sale_from: orig.date_on_sale_from,
        date_on_sale_to: orig.date_on_sale_to,
        description: orig.description,
        short_description: orig.short_description,
        manage_stock: orig.manage_stock,
        stock_quantity: orig.stock_quantity,
        stock_status: orig.stock_status,
        backorders: orig.backorders,
        weight_grams: orig.weight_grams,
        length_mm: orig.length_mm,
        width_mm: orig.width_mm,
        height_mm: orig.height_mm,
        virtual_product: orig.virtual_product,
        downloadable: orig.downloadable,
        downloads: orig.downloads,
        image_url: orig.image_url,
        gallery: orig.gallery,
        gallery_urls: orig.gallery_urls,
        attributes: orig.attributes,
        grouped_ids: orig.grouped_ids,
        tax_status: orig.tax_status,
        tax_class: orig.tax_class,
        shipping_class: orig.shipping_class,
        external_url: orig.external_url,
        button_text: orig.button_text,
        featured: orig.featured,
        catalog_visibility: orig.catalog_visibility,
        menu_order: orig.menu_order,
        rating_avg_x100: 0,
        review_count: 0,
        total_sales: 0,
        category_ids: orig.category_ids,
        created_at: String::new(),
        updated_at: String::new(),
    };

    let created = create_product(cx, draft_copy)?;

    let tag_ids: Vec<i64> = crate::tags_attrs::get_product_tags(cx, product_id)?
        .into_iter()
        .map(|t| t.id)
        .collect();
    if !tag_ids.is_empty() {
        crate::tags_attrs::set_product_tags(cx, created.id, &tag_ids)?;
    }

    for rel in ["upsell", "cross_sell", "grouped"] {
        let related_ids = crate::tags_attrs::get_product_relations(cx, product_id, rel)?;
        if !related_ids.is_empty() {
            crate::tags_attrs::set_product_relations(cx, created.id, rel, &related_ids)?;
        }
    }

    for mut var in list_variations(cx, product_id)? {
        var.id = 0;
        var.product_id = created.id;
        var.sku.clear();
        create_variation(cx, var)?;
    }

    Ok(created)
}

/// Partial update payload used by admin Quick Edit and Bulk Edit actions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProductQuickPatch {
    pub name: Option<String>,
    pub slug: Option<String>,
    pub sku: Option<String>,
    pub status: Option<String>,
    pub regular_price_cents: Option<i64>,
    pub sale_price_cents: Option<Option<i64>>,
    pub manage_stock: Option<bool>,
    pub stock_quantity: Option<i32>,
    pub stock_status: Option<String>,
    pub featured: Option<bool>,
    pub catalog_visibility: Option<String>,
    pub tax_class: Option<String>,
    pub shipping_class: Option<String>,
}

/// Apply a partial quick/bulk edit patch to an existing product and persist it.
pub fn quick_update_product<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    patch: &ProductQuickPatch,
) -> Result<Product, String> {
    ensure_schema(cx)?;
    let mut product =
        get_product(cx, product_id)?.ok_or_else(|| format!("Product #{product_id} not found"))?;

    if let Some(ref name) = patch.name {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            product.name = trimmed.to_owned();
        }
    }
    if let Some(ref slug) = patch.slug {
        let trimmed = slug.trim();
        if !trimmed.is_empty() {
            product.slug = trimmed.to_owned();
        }
    }
    if let Some(ref sku) = patch.sku {
        product.sku = sku.trim().to_owned();
    }
    if let Some(ref status) = patch.status {
        let trimmed = status.trim();
        if !trimmed.is_empty() {
            product.status = trimmed.to_owned();
        }
    }
    if let Some(reg) = patch.regular_price_cents {
        product.regular_price_cents = reg.max(0);
    }
    if let Some(sale) = patch.sale_price_cents {
        product.sale_price_cents = sale.map(|c| c.max(0));
    }
    if let Some(ms) = patch.manage_stock {
        product.manage_stock = ms;
    }
    if let Some(sq) = patch.stock_quantity {
        product.stock_quantity = sq;
    }
    if let Some(ref ss) = patch.stock_status {
        let trimmed = ss.trim();
        if !trimmed.is_empty() {
            product.stock_status = trimmed.to_owned();
        }
    }
    if let Some(feat) = patch.featured {
        product.featured = feat;
    }
    if let Some(ref vis) = patch.catalog_visibility {
        let trimmed = vis.trim();
        if !trimmed.is_empty() {
            product.catalog_visibility = trimmed.to_owned();
        }
    }
    if let Some(ref tc) = patch.tax_class {
        product.tax_class = tc.trim().to_owned();
    }
    if let Some(ref sc) = patch.shipping_class {
        product.shipping_class = sc.trim().to_owned();
    }

    update_product(cx, product)
}

/// Return all published child products for a grouped product, preserving order.
pub fn list_grouped_children<C: PluginHost>(
    cx: &mut C,
    product: &Product,
) -> Result<Vec<Product>, String> {
    ensure_schema(cx)?;
    let raw_ids: Vec<i64> = if !product.grouped_ids.is_empty() {
        product.grouped_ids.clone()
    } else if product.id > 0 {
        crate::tags_attrs::get_product_relations(cx, product.id, "grouped")?
    } else {
        Vec::new()
    };

    let mut ordered_ids: Vec<i64> = Vec::new();
    for cid in raw_ids {
        if cid > 0 && cid != product.id && !ordered_ids.contains(&cid) {
            ordered_ids.push(cid);
        }
    }
    if ordered_ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut by_id = get_products_by_ids(cx, &ordered_ids)?;
    let mut ordered = Vec::with_capacity(ordered_ids.len());
    for cid in ordered_ids {
        if let Some(child) = by_id.remove(&cid)
            && child.status == "publish"
        {
            ordered.push(child);
        }
    }
    Ok(ordered)
}

// --- Categories ---

pub fn create_category<C: PluginHost>(
    cx: &mut C,
    mut cat: ProductCategory,
) -> Result<ProductCategory, String> {
    ensure_schema(cx)?;
    if cat.name.trim().is_empty() {
        return Err("Category name is required".into());
    }
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_product_categories");
    let desired = if cat.slug.trim().is_empty() {
        cat.name.clone()
    } else {
        cat.slug.clone()
    };
    cat.slug = ensure_unique_slug(cx, &table, &desired, 0)?;
    let sql = format!(
        "INSERT INTO {table} (name, slug, parent_id, description, image_url, display_order) \
         VALUES ({name}, {slug}, {parent}, {desc}, {img}, {ord})",
        name = sql_str(cx, &cat.name),
        slug = sql_str(cx, &cat.slug),
        parent = cat.parent_id,
        desc = sql_str(cx, &cat.description),
        img = sql_str(cx, &cat.image_url),
        ord = cat.display_order,
    );
    cat.id = insert_returning_id(cx, &sql, &table)?;
    invalidate_category_cache(cx);
    Ok(cat)
}

pub fn delete_category<C: PluginHost>(cx: &mut C, category_id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_product_category_links WHERE category_id = {category_id}"
    ))?;
    let n = cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_product_categories WHERE id = {category_id}"
    ))?;
    invalidate_all_category_links_cache(cx);
    invalidate_category_cache(cx);
    Ok(n > 0)
}

pub fn list_categories<C: PluginHost>(cx: &mut C) -> Result<Vec<ProductCategory>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx
        .host_shared_state()
        .get_or_init(CategoryListCache::default);
    if let Ok(guard) = cache.by_prefix.read()
        && let Some((_, inserted_at, cats)) = guard.iter().find(|(pref, _, _)| pref == &p)
        && inserted_at.elapsed() < CATEGORY_CACHE_TTL
    {
        return Ok(cats.clone());
    }
    let rows = cx.host_db_query(&format!(
        "SELECT c.*, COUNT(l.product_id) AS prod_count \
         FROM {p}wc_product_categories c \
         LEFT JOIN {p}wc_product_category_links l ON l.category_id = c.id \
         GROUP BY c.id, c.name, c.slug, c.parent_id, c.description, c.image_url, c.display_order \
         ORDER BY c.display_order ASC, c.name ASC"
    ))?;
    let cats: Vec<ProductCategory> = rows
        .iter()
        .map(|r| ProductCategory {
            id: row_i64(r, "id").unwrap_or(0),
            name: row_str(r, "name"),
            slug: row_str(r, "slug"),
            parent_id: row_i64(r, "parent_id").unwrap_or(0),
            description: row_str(r, "description"),
            image_url: row_str(r, "image_url"),
            display_order: row_i32(r, "display_order"),
            count: row_i64(r, "prod_count").unwrap_or(0),
        })
        .collect();
    {
        let mut guard = cache.by_prefix.write().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if let Some((_, ts, slot)) = guard.iter_mut().find(|(pref, _, _)| pref == &p) {
            *ts = now;
            *slot = cats.clone();
        } else {
            guard.push((p, now, cats.clone()));
        }
    }
    Ok(cats)
}

/// Batch-fetch categories for a list of `product_id`s in a single `IN (...)` query
/// combined with the cached category table and cached product-category links.
pub fn get_categories_for_products<C: PluginHost>(
    cx: &mut C,
    product_ids: &[i64],
) -> Result<HashMap<i64, Vec<ProductCategory>>, String> {
    let unique = dedup_positive_ids(product_ids);
    if unique.is_empty() {
        return Ok(HashMap::new());
    }
    ensure_schema(cx)?;
    let all_cats = list_categories(cx)?;
    if all_cats.is_empty() {
        return Ok(HashMap::new());
    }
    let cat_by_id: HashMap<i64, &ProductCategory> = all_cats.iter().map(|c| (c.id, c)).collect();
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(CatalogCache::default);

    let mut link_map: HashMap<i64, Vec<i64>> = HashMap::with_capacity(unique.len());
    let missing = if let Some((hits, misses)) = cache.read_prefix(&p, |c| {
        let mut hits = Vec::with_capacity(unique.len());
        let mut misses = Vec::new();
        for &pid in &unique {
            if let Some(cids) = c.category_ids_by_product.get(&pid) {
                hits.push((pid, cids.clone()));
            } else {
                misses.push(pid);
            }
        }
        (hits, misses)
    }) {
        for (pid, cids) in hits {
            if !cids.is_empty() {
                link_map.insert(pid, cids);
            }
        }
        misses
    } else {
        unique
    };

    if !missing.is_empty() {
        let in_clause = join_i64_ids(&missing);
        let rows = cx.host_db_query(&format!(
            "SELECT product_id, category_id FROM {p}wc_product_category_links WHERE product_id IN ({in_clause})"
        ))?;
        let mut fetched: HashMap<i64, Vec<i64>> = HashMap::with_capacity(missing.len());
        for r in &rows {
            if let (Some(pid), Some(cid)) = (row_i64(r, "product_id"), row_i64(r, "category_id")) {
                fetched.entry(pid).or_default().push(cid);
            }
        }
        cache.write_prefix(&p, |c| {
            for &pid in &missing {
                let cids = fetched.get(&pid).cloned().unwrap_or_default();
                c.put_category_ids(pid, cids);
            }
        });
        for (pid, cids) in fetched {
            if !cids.is_empty() {
                link_map.insert(pid, cids);
            }
        }
    }

    let mut map: HashMap<i64, Vec<ProductCategory>> = HashMap::with_capacity(link_map.len());
    for (pid, cids) in link_map {
        let mut cats_for_prod = Vec::with_capacity(cids.len());
        for cid in cids {
            if let Some(&cat) = cat_by_id.get(&cid) {
                cats_for_prod.push(cat.clone());
            }
        }
        if !cats_for_prod.is_empty() {
            map.insert(pid, cats_for_prod);
        }
    }
    Ok(map)
}

pub fn get_category_by_slug<C: PluginHost>(
    cx: &mut C,
    slug: &str,
) -> Result<Option<ProductCategory>, String> {
    ensure_schema(cx)?;
    let cats = list_categories(cx)?;
    Ok(cats.into_iter().find(|c| c.slug == slug))
}

pub fn set_product_categories<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    category_ids: &[i64],
) -> Result<(), String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_product_category_links WHERE product_id = {product_id}"
    ))?;
    let unique = dedup_positive_ids(category_ids);
    if !unique.is_empty() {
        let mut sql =
            format!("INSERT INTO {p}wc_product_category_links (product_id, category_id) VALUES ");
        for (idx, cid) in unique.iter().enumerate() {
            if idx > 0 {
                sql.push(',');
            }
            let _ = write!(sql, "({product_id},{cid})");
        }
        cx.host_db_execute(&sql)?;
    }
    invalidate_product_category_links_cache(cx, product_id);
    invalidate_category_cache(cx);
    Ok(())
}

// --- Reviews ---

pub fn create_review<C: PluginHost>(
    cx: &mut C,
    mut review: ProductReview,
) -> Result<ProductReview, String> {
    ensure_schema(cx)?;
    if review.reviewer_name.trim().is_empty() {
        return Err("Reviewer name is required".into());
    }
    review.rating = review.rating.clamp(1, 5);
    if review.status.is_empty() {
        review.status = "approved".into();
    }
    review.created_at = now_utc_str(cx);
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_product_reviews");
    let sql = format!(
        "INSERT INTO {table} (
            product_id, user_id, reviewer_name, reviewer_email, rating,
            review_text, verified_purchase, status, created_at
        ) VALUES ({pid}, {uid}, {name}, {email}, {rating}, {text}, {vp}, {st}, {cr})",
        pid = review.product_id,
        uid = review.user_id,
        name = sql_str(cx, &review.reviewer_name),
        email = sql_str(cx, &review.reviewer_email),
        rating = review.rating,
        text = sql_str(cx, &review.review_text),
        vp = i32::from(review.verified_purchase),
        st = sql_str(cx, &review.status),
        cr = sql_str(cx, &review.created_at),
    );
    review.id = insert_returning_id(cx, &sql, &table)?;
    recalculate_product_rating(cx, review.product_id)?;
    Ok(review)
}

pub fn list_reviews<C: PluginHost>(
    cx: &mut C,
    product_id: Option<i64>,
    status_filter: Option<&str>,
) -> Result<Vec<ProductReview>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let mut wheres = Vec::new();
    if let Some(pid) = product_id {
        wheres.push(format!("product_id = {pid}"));
    }
    if let Some(st) = status_filter
        && !st.is_empty()
        && st != "all"
    {
        wheres.push(format!("status = {}", sql_str(cx, st)));
    }
    let wc = if wheres.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", wheres.join(" AND "))
    };
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_product_reviews{wc} ORDER BY id DESC LIMIT 200"
    ))?;
    Ok(rows
        .iter()
        .map(|r| ProductReview {
            id: row_i64(r, "id").unwrap_or(0),
            product_id: row_i64(r, "product_id").unwrap_or(0),
            user_id: row_i64(r, "user_id").unwrap_or(0),
            reviewer_name: row_str(r, "reviewer_name"),
            reviewer_email: row_str(r, "reviewer_email"),
            rating: row_i32(r, "rating"),
            review_text: row_str(r, "review_text"),
            verified_purchase: row_bool(r, "verified_purchase"),
            status: row_str(r, "status"),
            created_at: row_str(r, "created_at"),
        })
        .collect())
}

pub fn update_review_status<C: PluginHost>(
    cx: &mut C,
    review_id: i64,
    status: &str,
) -> Result<(), String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT product_id FROM {p}wc_product_reviews WHERE id = {review_id} LIMIT 1"
    ))?;
    let pid = rows
        .first()
        .and_then(|r| row_i64(r, "product_id"))
        .unwrap_or(0);
    cx.host_db_execute(&format!(
        "UPDATE {p}wc_product_reviews SET status = {} WHERE id = {review_id}",
        sql_str(cx, status)
    ))?;
    if pid > 0 {
        recalculate_product_rating(cx, pid)?;
    }
    Ok(())
}

pub fn delete_review<C: PluginHost>(cx: &mut C, review_id: i64) -> Result<(), String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT product_id FROM {p}wc_product_reviews WHERE id = {review_id} LIMIT 1"
    ))?;
    let pid = rows
        .first()
        .and_then(|r| row_i64(r, "product_id"))
        .unwrap_or(0);
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_product_reviews WHERE id = {review_id}"
    ))?;
    if pid > 0 {
        recalculate_product_rating(cx, pid)?;
    }
    Ok(())
}

pub fn recalculate_product_rating<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
) -> Result<(), String> {
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT COUNT(*) AS cnt, COALESCE(SUM(rating), 0) AS total \
         FROM {p}wc_product_reviews WHERE product_id = {product_id} AND status = 'approved'"
    ))?;
    let count = rows.first().and_then(|r| row_i64(r, "cnt")).unwrap_or(0);
    let total = rows.first().and_then(|r| row_i64(r, "total")).unwrap_or(0);
    let avg_x100 = if count > 0 {
        ((total * 100) + (count / 2)) / count
    } else {
        0
    };
    cx.host_db_execute(&format!(
        "UPDATE {p}wc_products SET rating_avg = {avg_x100}, review_count = {count} WHERE id = {product_id}"
    ))?;
    invalidate_product_cache(cx, product_id);
    Ok(())
}

/// Seed a rich sample catalog (3 categories, 5 products including variable + digital, 1 coupon).
pub fn seed_sample_catalog<C: PluginHost>(cx: &mut C) -> Result<usize, String> {
    ensure_schema(cx)?;
    let existing = list_products(
        cx,
        &ProductFilter {
            per_page: 1,
            ..Default::default()
        },
    )?;
    if existing.total > 0 {
        return Ok(0);
    }

    let apparel = create_category(
        cx,
        ProductCategory {
            name: "Apparel".into(),
            slug: "apparel".into(),
            description: "Everyday essentials built to last.".into(),
            display_order: 1,
            ..Default::default()
        },
    )?;
    let hardware = create_category(
        cx,
        ProductCategory {
            name: "Desk & Hardware".into(),
            slug: "desk-hardware".into(),
            description: "Tactile tools for focused engineering.".into(),
            display_order: 2,
            ..Default::default()
        },
    )?;
    let digital = create_category(
        cx,
        ProductCategory {
            name: "Digital Guides".into(),
            slug: "digital-guides".into(),
            description: "Instant downloadable handbooks and templates.".into(),
            display_order: 3,
            ..Default::default()
        },
    )?;

    let tshirt = create_product(
        cx,
        Product {
            name: "WPRS Heavyweight Tee".into(),
            slug: "wprs-heavyweight-tee".into(),
            product_type: ProductType::Variable,
            sku: "WPRS-TEE".into(),
            regular_price_cents: 3200,
            sale_price_cents: Some(2800),
            short_description: "240 GSM organic combed cotton t-shirt with subtle embroidered mark.".into(),
            description: "Crafted from 100% organic ring-spun cotton with a structured collar and pre-shrunk fit. Available in multiple sizes and colorways.".into(),
            manage_stock: true,
            stock_quantity: 80,
            weight_grams: 260,
            featured: true,
            attributes: vec![
                ProductAttribute {
                    name: "Size".into(),
                    options: vec!["S".into(), "M".into(), "L".into(), "XL".into()],
                    visible: true,
                    variation: true,
                },
                ProductAttribute {
                    name: "Color".into(),
                    options: vec!["Jet Black".into(), "Chalk White".into()],
                    visible: true,
                    variation: true,
                },
            ],
            category_ids: vec![apparel.id],
            ..Default::default()
        },
    )?;

    for (size, color, qty) in [
        ("M", "Jet Black", 25),
        ("L", "Jet Black", 30),
        ("M", "Chalk White", 15),
        ("L", "Chalk White", 10),
    ] {
        let mut attrs = BTreeMap::new();
        attrs.insert("Size".into(), size.into());
        attrs.insert("Color".into(), color.into());
        create_variation(
            cx,
            ProductVariation {
                product_id: tshirt.id,
                sku: format!("WPRS-TEE-{}-{}", size, color[..3].to_ascii_uppercase()),
                attributes: attrs,
                regular_price_cents: 3200,
                sale_price_cents: Some(2800),
                manage_stock: true,
                stock_quantity: qty,
                stock_status: "instock".into(),
                weight_grams: 260,
                status: "publish".into(),
                ..Default::default()
            },
        )?;
    }

    create_product(
        cx,
        Product {
            name: "Mechanical Keycap Set".into(),
            slug: "mechanical-keycap-set".into(),
            product_type: ProductType::Simple,
            sku: "WPRS-CAPS-01".into(),
            regular_price_cents: 6900,
            short_description: "Double-shot PBT Cherry-profile keycaps (142 keys).".into(),
            description: "Oil-resistant double-shot PBT keycap set compatible with 60%, 65%, 75%, TKL, and full-size layouts.".into(),
            manage_stock: true,
            stock_quantity: 24,
            weight_grams: 540,
            featured: true,
            category_ids: vec![hardware.id],
            ..Default::default()
        },
    )?;

    create_product(
        cx,
        Product {
            name: "Anodized Aluminum Laptop Stand".into(),
            slug: "aluminum-laptop-stand".into(),
            product_type: ProductType::Simple,
            sku: "WPRS-STAND-02".into(),
            regular_price_cents: 8900,
            sale_price_cents: Some(7400),
            short_description: "CNC-milled bead-blasted aluminum stand with silicone grips.".into(),
            description: "Elevates your workstation by 15 cm for ergonomic posture while maximizing passive airflow.".into(),
            manage_stock: true,
            stock_quantity: 12,
            weight_grams: 920,
            featured: true,
            category_ids: vec![hardware.id],
            ..Default::default()
        },
    )?;

    create_product(
        cx,
        Product {
            name: "Ceramic Pour-Over Coffee Dripper".into(),
            slug: "ceramic-coffee-dripper".into(),
            product_type: ProductType::Simple,
            sku: "WPRS-MUG-03".into(),
            regular_price_cents: 3800,
            short_description: "Hand-glazed matte stoneware V60-compatible dripper.".into(),
            description: "Thermal-retaining spiral ribs engineered for clean, balanced extractions every morning.".into(),
            manage_stock: true,
            stock_quantity: 40,
            weight_grams: 390,
            category_ids: vec![hardware.id],
            ..Default::default()
        },
    )?;

    create_product(
        cx,
        Product {
            name: "High-Performance Rust Web Architecture (PDF + EPUB)".into(),
            slug: "rust-web-architecture-book".into(),
            product_type: ProductType::Digital,
            sku: "WPRS-BOOK-01".into(),
            regular_price_cents: 2900,
            short_description: "320-page field guide to single-binary Rust web systems.".into(),
            description: "Covers zero-allocation parsers, SQLite/Postgres connection pooling, edge container deployments, and production benchmarking.".into(),
            virtual_product: true,
            downloadable: true,
            downloads: vec![DownloadFile {
                id: "dl_pdf".into(),
                name: "Rust Web Architecture (PDF)".into(),
                file: "/downloads/rust-web-architecture.pdf".into(),
            }],
            featured: true,
            category_ids: vec![digital.id],
            ..Default::default()
        },
    )?;

    // Ensure the seeded digital product's sample PDF exists on disk under uploads/.
    if let Some(root) = cx.host_install_root() {
        let dir = root.join("wp-content/uploads/downloads");
        let pdf_path = dir.join("rust-web-architecture.pdf");
        if !pdf_path.exists() && std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::write(&pdf_path, sample_ebook_pdf_bytes());
        }
    }

    // Seed a welcome 10% coupon if none exists.
    let _ = crate::coupons::create_coupon(
        cx,
        crate::coupons::Coupon {
            code: "WELCOME10".into(),
            discount_type: crate::coupons::DiscountType::Percent,
            amount: 1000, // 10.00%
            description: "10% off your first order".into(),
            minimum_amount_cents: 2000,
            status: "publish".into(),
            ..Default::default()
        },
    );

    Ok(5)
}

/// Generate a minimal valid PDF 1.4 sample eBook so seeded digital product downloads work immediately.
fn sample_ebook_pdf_bytes() -> Vec<u8> {
    let stream = concat!(
        "BT\n",
        "/F1 20 Tf\n",
        "72 720 Td\n",
        "(Rust Web Architecture - Sample eBook) Tj\n",
        "/F1 12 Tf\n",
        "0 -32 Td\n",
        "(Delivered via WPRS Commerce tokenized digital downloads.) Tj\n",
        "0 -20 Td\n",
        "(Order verified, download limits enforced, zero PHP runtime.) Tj\n",
        "ET\n",
    );
    let objs = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n".to_string(),
        format!(
            "4 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n",
            stream.len(),
            stream
        ),
        "5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
    ];
    let mut buf = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0usize];
    for obj in &objs {
        offsets.push(buf.len());
        buf.extend_from_slice(obj.as_bytes());
    }
    let xref_pos = buf.len();
    buf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in &offsets[1..] {
        buf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    buf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    buf
}

/// Serialize a product to WooCommerce REST API v3 JSON shape.
pub fn product_to_wc_json(
    p: &Product,
    site_url: &str,
    settings: &CommerceSettings,
    categories: &[ProductCategory],
) -> JsonValue {
    let base = site_url.trim_end_matches('/');
    let cat_objs: Vec<JsonValue> = p
        .category_ids
        .iter()
        .filter_map(|cid| categories.iter().find(|c| c.id == *cid))
        .map(|c| {
            json!({
                "id": c.id,
                "name": c.name,
                "slug": c.slug,
            })
        })
        .collect();
    let mut images = Vec::new();
    if !p.image_url.is_empty() {
        images.push(json!({"id": 0, "src": p.image_url, "name": p.name, "alt": p.name}));
    }
    let mut next_img_id = 1usize;
    for img in &p.gallery {
        if !img.is_empty() {
            images.push(json!({"id": next_img_id, "src": img, "name": p.name, "alt": p.name}));
            next_img_id += 1;
        }
    }
    for img in &p.gallery_urls {
        if !img.is_empty() && !p.gallery.contains(img) && img != &p.image_url {
            images.push(json!({"id": next_img_id, "src": img, "name": p.name, "alt": p.name}));
            next_img_id += 1;
        }
    }
    let sale_from = if !p.date_on_sale_from.is_empty() {
        p.date_on_sale_from.as_str()
    } else {
        p.sale_start.as_str()
    };
    let sale_to = if !p.date_on_sale_to.is_empty() {
        p.date_on_sale_to.as_str()
    } else {
        p.sale_end.as_str()
    };
    let price_html = if let Some(sale) = p.sale_price_cents {
        format!(
            "<del><span class=\"woocommerce-Price-amount amount\">{}</span></del> <ins><span class=\"woocommerce-Price-amount amount\">{}</span></ins>",
            settings.format_price(p.regular_price_cents),
            settings.format_price(sale)
        )
    } else {
        format!(
            "<span class=\"woocommerce-Price-amount amount\">{}</span>",
            settings.format_price(p.regular_price_cents)
        )
    };
    let backorders_allowed = p.backorders == "yes" || p.backorders == "notify";
    json!({
        "id": p.id,
        "name": p.name,
        "slug": p.slug,
        "permalink": format!("{base}/product/{}/", p.slug),
        "date_created": p.created_at,
        "date_created_gmt": p.created_at,
        "date_modified": p.updated_at,
        "date_modified_gmt": p.updated_at,
        "type": p.product_type.as_str(),
        "status": p.status,
        "featured": p.featured,
        "catalog_visibility": p.catalog_visibility,
        "description": p.description,
        "short_description": p.short_description,
        "sku": p.sku,
        "price": cents_to_decimal_str(p.active_price_cents(), &settings.currency),
        "regular_price": cents_to_decimal_str(p.regular_price_cents, &settings.currency),
        "sale_price": p.sale_price_cents.map(|c| cents_to_decimal_str(c, &settings.currency)).unwrap_or_default(),
        "date_on_sale_from": if sale_from.is_empty() { JsonValue::Null } else { json!(sale_from) },
        "date_on_sale_from_gmt": if sale_from.is_empty() { JsonValue::Null } else { json!(sale_from) },
        "date_on_sale_to": if sale_to.is_empty() { JsonValue::Null } else { json!(sale_to) },
        "date_on_sale_to_gmt": if sale_to.is_empty() { JsonValue::Null } else { json!(sale_to) },
        "on_sale": p.is_on_sale(),
        "purchasable": p.status == "publish",
        "total_sales": p.total_sales,
        "virtual": p.virtual_product,
        "downloadable": p.downloadable,
        "downloads": p.downloads,
        "download_limit": -1,
        "download_expiry": -1,
        "external_url": p.external_url,
        "button_text": p.button_text,
        "tax_status": p.tax_status,
        "tax_class": p.tax_class,
        "manage_stock": p.manage_stock,
        "stock_quantity": if p.manage_stock { json!(p.stock_quantity) } else { JsonValue::Null },
        "backorders": p.backorders,
        "backorders_allowed": backorders_allowed,
        "backordered": p.stock_status == "onbackorder",
        "low_stock_amount": JsonValue::Null,
        "sold_individually": false,
        "weight": p.weight_grams.to_string(),
        "dimensions": {
            "length": p.length_mm.to_string(),
            "width": p.width_mm.to_string(),
            "height": p.height_mm.to_string(),
        },
        "shipping_required": !p.virtual_product,
        "shipping_taxable": !p.virtual_product && p.tax_status != "none",
        "shipping_class": p.shipping_class,
        "shipping_class_id": 0,
        "reviews_allowed": settings.enable_reviews,
        "average_rating": p.rating_average_str(),
        "rating_count": p.review_count,
        "upsell_ids": [],
        "cross_sell_ids": [],
        "parent_id": 0,
        "purchase_note": "",
        "categories": cat_objs,
        "brands": [],
        "tags": [],
        "images": images,
        "attributes": p.attributes,
        "default_attributes": [],
        "variations": [],
        "grouped_products": p.grouped_ids,
        "menu_order": p.menu_order,
        "price_html": price_html,
        "related_ids": [],
        "meta_data": [],
        "stock_status": p.stock_status,
        "has_options": p.product_type == ProductType::Variable,
        "post_password": "",
        "global_unique_id": "",
        "customs_commodity_code": "",
        "customs_country_of_origin": "",
        "customs_description": "",
    })
}

pub fn variation_to_wc_json(v: &ProductVariation, settings: &CommerceSettings) -> JsonValue {
    let attrs: Vec<JsonValue> = v
        .attributes
        .iter()
        .map(|(name, option)| json!({"name": name, "option": option}))
        .collect();
    json!({
        "id": v.id,
        "product_id": v.product_id,
        "sku": v.sku,
        "price": cents_to_decimal_str(v.active_price_cents(), &settings.currency),
        "regular_price": cents_to_decimal_str(v.regular_price_cents, &settings.currency),
        "sale_price": v.sale_price_cents.map(|c| cents_to_decimal_str(c, &settings.currency)).unwrap_or_default(),
        "manage_stock": v.manage_stock,
        "stock_quantity": if v.manage_stock { json!(v.stock_quantity) } else { JsonValue::Null },
        "stock_status": v.stock_status,
        "weight": v.weight_grams.to_string(),
        "status": v.status,
        "image": if v.image_url.is_empty() { JsonValue::Null } else { json!({"src": v.image_url}) },
        "attributes": attrs,
        "date_created": v.created_at,
    })
}

pub fn category_to_wc_json(c: &ProductCategory) -> JsonValue {
    json!({
        "id": c.id,
        "name": c.name,
        "slug": c.slug,
        "parent": c.parent_id,
        "description": c.description,
        "display": "default",
        "image": if c.image_url.is_empty() { JsonValue::Null } else { json!({"src": c.image_url}) },
        "menu_order": c.display_order,
        "count": c.count,
    })
}

pub fn review_to_wc_json(r: &ProductReview) -> JsonValue {
    json!({
        "id": r.id,
        "product_id": r.product_id,
        "status": r.status,
        "reviewer": r.reviewer_name,
        "reviewer_email": r.reviewer_email,
        "review": r.review_text,
        "rating": r.rating,
        "verified": r.verified_purchase,
        "date_created": r.created_at,
    })
}

pub fn opt_str_nonempty(row: &HashMap<String, Option<String>>, col: &str) -> Option<String> {
    row_opt_str(row, col).filter(|s| !s.is_empty())
}
