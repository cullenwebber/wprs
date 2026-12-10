//! Product tags, global attributes & terms, shipping classes, and product relations
//! (upsells, cross-sells, grouped products).

use crate::catalog::{dedup_positive_ids, join_i64_ids, slugify};
use crate::money::cents_to_decimal_str;
use crate::schema::{ensure_schema, insert_returning_id, row_i32, row_i64, row_str, sql_str};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, RwLock};
use wprs_sdk::PluginHost;

const MAX_CACHED_PRODUCT_TAGS: usize = 1024;
const MAX_CACHED_TAG_COUNTS: usize = 2048;
const MAX_CACHED_RELATIONS: usize = 2048;

#[derive(Default)]
struct PrefixTagsAttrsCache {
    shipping_classes: Option<Arc<Vec<ShippingClass>>>,
    attributes: Option<Arc<Vec<GlobalAttribute>>>,
    tags_by_product: HashMap<i64, Vec<ProductTag>>,
    tag_counts: HashMap<i64, i64>,
    relations_by_key: HashMap<(i64, &'static str), Vec<i64>>,
}

/// Process-wide cache for shipping classes, global attributes, product tags, and product relations,
/// keyed by table prefix inside `PluginHost::host_shared_state()`.
#[derive(Default)]
struct TagsAttrsCache {
    by_prefix: RwLock<Vec<(String, PrefixTagsAttrsCache)>>,
}

impl TagsAttrsCache {
    fn read_prefix<R>(
        &self,
        prefix: &str,
        f: impl FnOnce(&PrefixTagsAttrsCache) -> R,
    ) -> Option<R> {
        let guard = self.by_prefix.read().ok()?;
        guard.iter().find(|(p, _)| p == prefix).map(|(_, c)| f(c))
    }

    fn write_prefix<R>(&self, prefix: &str, f: impl FnOnce(&mut PrefixTagsAttrsCache) -> R) -> R {
        let mut guard = self.by_prefix.write().unwrap_or_else(|e| e.into_inner());
        if let Some((_, c)) = guard.iter_mut().find(|(p, _)| p == prefix) {
            return f(c);
        }
        guard.push((prefix.to_owned(), PrefixTagsAttrsCache::default()));
        f(&mut guard.last_mut().expect("just pushed").1)
    }
}

/// Invalidate all cached tags, attributes, shipping classes, and product relations for this site.
pub fn invalidate_tags_attrs_cache<C: PluginHost>(cx: &C) {
    let cache = cx.host_shared_state().get_or_init(TagsAttrsCache::default);
    let prefix = cx.host_table_prefix();
    let mut guard = cache.by_prefix.write().unwrap_or_else(|e| e.into_inner());
    guard.retain(|(p, _)| p != &prefix);
}

fn invalidate_shipping_classes_cache<C: PluginHost>(cx: &C) {
    let cache = cx.host_shared_state().get_or_init(TagsAttrsCache::default);
    let prefix = cx.host_table_prefix();
    cache.write_prefix(&prefix, |c| {
        c.shipping_classes = None;
    });
}

fn invalidate_attributes_cache<C: PluginHost>(cx: &C) {
    let cache = cx.host_shared_state().get_or_init(TagsAttrsCache::default);
    let prefix = cx.host_table_prefix();
    cache.write_prefix(&prefix, |c| {
        c.attributes = None;
    });
}

fn invalidate_all_product_tags_cache<C: PluginHost>(cx: &C) {
    let cache = cx.host_shared_state().get_or_init(TagsAttrsCache::default);
    let prefix = cx.host_table_prefix();
    cache.write_prefix(&prefix, |c| {
        c.tags_by_product.clear();
        c.tag_counts.clear();
    });
}

fn invalidate_product_tags_cache<C: PluginHost>(cx: &C, product_id: i64) {
    let cache = cx.host_shared_state().get_or_init(TagsAttrsCache::default);
    let prefix = cx.host_table_prefix();
    cache.write_prefix(&prefix, |c| {
        c.tags_by_product.remove(&product_id);
        c.tag_counts.clear();
    });
}

fn invalidate_product_relations_cache<C: PluginHost>(cx: &C, product_id: i64, rtype: &'static str) {
    let cache = cx.host_shared_state().get_or_init(TagsAttrsCache::default);
    let prefix = cx.host_table_prefix();
    cache.write_prefix(&prefix, |c| {
        c.relations_by_key.remove(&(product_id, rtype));
    });
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProductTag {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub description: String,
    pub count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GlobalAttribute {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub attr_type: String,
    pub order_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AttributeTerm {
    pub id: i64,
    pub attribute_id: i64,
    pub name: String,
    pub slug: String,
    pub description: String,
    pub sort_order: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ShippingClass {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub description: String,
    pub extra_cost_cents: i64,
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

fn ensure_unique_term_slug<C: PluginHost>(
    cx: &mut C,
    table: &str,
    attribute_id: i64,
    desired: &str,
    exclude_id: i64,
) -> Result<String, String> {
    let base = slugify(desired);
    let mut candidate = base.clone();
    for suffix in 2..=999 {
        let sql = format!(
            "SELECT id FROM {table} WHERE attribute_id = {attribute_id} AND slug = {} AND id != {exclude_id} LIMIT 1",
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

// --- Product Tags ---

pub fn create_tag<C: PluginHost>(cx: &mut C, mut tag: ProductTag) -> Result<ProductTag, String> {
    ensure_schema(cx)?;
    if tag.name.trim().is_empty() {
        return Err("Tag name is required".into());
    }
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_product_tags");
    let desired = if tag.slug.trim().is_empty() {
        tag.name.clone()
    } else {
        tag.slug.clone()
    };
    tag.slug = ensure_unique_slug(cx, &table, &desired, 0)?;
    let sql = format!(
        "INSERT INTO {table} (name, slug, description) VALUES ({name}, {slug}, {desc})",
        name = sql_str(cx, tag.name.trim()),
        slug = sql_str(cx, &tag.slug),
        desc = sql_str(cx, &tag.description),
    );
    tag.name = tag.name.trim().to_owned();
    tag.id = insert_returning_id(cx, &sql, &table)?;
    tag.count = 0;
    crate::catalog::invalidate_product_pages_cache(cx);
    Ok(tag)
}

pub fn delete_tag<C: PluginHost>(cx: &mut C, id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_product_tag_links WHERE tag_id = {id}"
    ))?;
    let n = cx.host_db_execute(&format!("DELETE FROM {p}wc_product_tags WHERE id = {id}"))?;
    invalidate_all_product_tags_cache(cx);
    crate::catalog::invalidate_product_pages_cache(cx);
    Ok(n > 0)
}

pub fn list_tags<C: PluginHost>(cx: &mut C) -> Result<Vec<ProductTag>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT t.id, t.name, t.slug, t.description, COUNT(l.product_id) AS prod_count \
         FROM {p}wc_product_tags t \
         LEFT JOIN {p}wc_product_tag_links l ON l.tag_id = t.id \
         GROUP BY t.id, t.name, t.slug, t.description \
         ORDER BY t.name ASC, t.id ASC"
    ))?;
    Ok(rows
        .iter()
        .map(|r| ProductTag {
            id: row_i64(r, "id").unwrap_or(0),
            name: row_str(r, "name"),
            slug: row_str(r, "slug"),
            description: row_str(r, "description"),
            count: row_i64(r, "prod_count").unwrap_or(0),
        })
        .collect())
}

pub fn set_product_tags<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    tag_ids: &[i64],
) -> Result<(), String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_product_tag_links WHERE product_id = {product_id}"
    ))?;
    let unique = dedup_positive_ids(tag_ids);
    if !unique.is_empty() {
        let mut sql = format!("INSERT INTO {p}wc_product_tag_links (product_id, tag_id) VALUES ");
        for (idx, tid) in unique.iter().enumerate() {
            if idx > 0 {
                sql.push(',');
            }
            let _ = write!(sql, "({product_id},{tid})");
        }
        cx.host_db_execute(&sql)?;
    }
    invalidate_product_tags_cache(cx, product_id);
    crate::catalog::invalidate_product_pages_cache(cx);
    Ok(())
}

/// Batch-fetch tags for multiple `product_id`s in a single `IN (...)` query (without tag counts),
/// served from an in-process read-through cache on warm hits.
pub(crate) fn get_tags_for_products_light<C: PluginHost>(
    cx: &mut C,
    product_ids: &[i64],
) -> Result<HashMap<i64, Vec<ProductTag>>, String> {
    let unique = dedup_positive_ids(product_ids);
    if unique.is_empty() {
        return Ok(HashMap::new());
    }
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(TagsAttrsCache::default);

    let mut map: HashMap<i64, Vec<ProductTag>> = HashMap::with_capacity(unique.len());
    let missing = if let Some((hits, misses)) = cache.read_prefix(&p, |c| {
        let mut hits = Vec::with_capacity(unique.len());
        let mut misses = Vec::new();
        for &pid in &unique {
            if let Some(tags) = c.tags_by_product.get(&pid) {
                hits.push((pid, tags.clone()));
            } else {
                misses.push(pid);
            }
        }
        (hits, misses)
    }) {
        for (pid, tags) in hits {
            if !tags.is_empty() {
                map.insert(pid, tags);
            }
        }
        misses
    } else {
        unique
    };

    if !missing.is_empty() {
        let in_clause = join_i64_ids(&missing);
        let rows = cx.host_db_query(&format!(
            "SELECT l.product_id, t.id, t.name, t.slug, t.description \
             FROM {p}wc_product_tag_links l \
             INNER JOIN {p}wc_product_tags t ON t.id = l.tag_id \
             WHERE l.product_id IN ({in_clause}) \
             ORDER BY t.name ASC, t.id ASC"
        ))?;
        let mut fetched: HashMap<i64, Vec<ProductTag>> = HashMap::with_capacity(missing.len());
        for r in &rows {
            if let Some(pid) = row_i64(r, "product_id") {
                fetched.entry(pid).or_default().push(ProductTag {
                    id: row_i64(r, "id").unwrap_or(0),
                    name: row_str(r, "name"),
                    slug: row_str(r, "slug"),
                    description: row_str(r, "description"),
                    count: 0,
                });
            }
        }
        cache.write_prefix(&p, |c| {
            for &pid in &missing {
                if c.tags_by_product.len() >= MAX_CACHED_PRODUCT_TAGS
                    && !c.tags_by_product.contains_key(&pid)
                {
                    c.tags_by_product.clear();
                }
                let tags = fetched.get(&pid).cloned().unwrap_or_default();
                c.tags_by_product.insert(pid, tags);
            }
        });
        for (pid, tags) in fetched {
            if !tags.is_empty() {
                map.insert(pid, tags);
            }
        }
    }
    Ok(map)
}

/// Batch-fetch tags (with cached usage counts) for multiple `product_id`s in at most 2 queries
/// on a cold cache and 0 queries on warm hits.
pub fn get_tags_for_products<C: PluginHost>(
    cx: &mut C,
    product_ids: &[i64],
) -> Result<HashMap<i64, Vec<ProductTag>>, String> {
    let mut map = get_tags_for_products_light(cx, product_ids)?;
    if map.is_empty() {
        return Ok(map);
    }
    let mut tag_ids: Vec<i64> = Vec::new();
    for tags in map.values() {
        for t in tags {
            if t.id > 0 && !tag_ids.contains(&t.id) {
                tag_ids.push(t.id);
            }
        }
    }
    if !tag_ids.is_empty() {
        let p = cx.host_table_prefix();
        let cache = cx.host_shared_state().get_or_init(TagsAttrsCache::default);
        let mut counts: HashMap<i64, i64> = HashMap::with_capacity(tag_ids.len());
        let missing = if let Some((hits, misses)) = cache.read_prefix(&p, |c| {
            let mut hits = Vec::with_capacity(tag_ids.len());
            let mut misses = Vec::new();
            for &tid in &tag_ids {
                if let Some(&cnt) = c.tag_counts.get(&tid) {
                    hits.push((tid, cnt));
                } else {
                    misses.push(tid);
                }
            }
            (hits, misses)
        }) {
            for (tid, cnt) in hits {
                counts.insert(tid, cnt);
            }
            misses
        } else {
            tag_ids
        };

        if !missing.is_empty() {
            let in_clause = join_i64_ids(&missing);
            let count_rows = cx.host_db_query(&format!(
                "SELECT tag_id, COUNT(*) AS prod_count \
                 FROM {p}wc_product_tag_links \
                 WHERE tag_id IN ({in_clause}) \
                 GROUP BY tag_id"
            ))?;
            let mut fetched: HashMap<i64, i64> = HashMap::with_capacity(missing.len());
            for r in &count_rows {
                if let Some(tid) = row_i64(r, "tag_id") {
                    fetched.insert(tid, row_i64(r, "prod_count").unwrap_or(0));
                }
            }
            cache.write_prefix(&p, |c| {
                for &tid in &missing {
                    if c.tag_counts.len() >= MAX_CACHED_TAG_COUNTS
                        && !c.tag_counts.contains_key(&tid)
                    {
                        c.tag_counts.clear();
                    }
                    let cnt = fetched.get(&tid).copied().unwrap_or(0);
                    c.tag_counts.insert(tid, cnt);
                    counts.insert(tid, cnt);
                }
            });
        }

        for tags in map.values_mut() {
            for t in tags.iter_mut() {
                t.count = counts.get(&t.id).copied().unwrap_or(0);
            }
        }
    }
    Ok(map)
}

pub fn get_product_tags<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
) -> Result<Vec<ProductTag>, String> {
    if product_id <= 0 {
        return Ok(Vec::new());
    }
    let mut map = get_tags_for_products(cx, &[product_id])?;
    Ok(map.remove(&product_id).unwrap_or_default())
}

pub fn tag_to_wc_json(t: &ProductTag) -> JsonValue {
    json!({
        "id": t.id,
        "name": t.name,
        "slug": t.slug,
        "description": t.description,
        "count": t.count,
    })
}

// --- Global Attributes & Terms ---

pub fn create_attribute<C: PluginHost>(
    cx: &mut C,
    mut attr: GlobalAttribute,
) -> Result<GlobalAttribute, String> {
    ensure_schema(cx)?;
    if attr.name.trim().is_empty() {
        return Err("Attribute name is required".into());
    }
    attr.name = attr.name.trim().to_owned();
    if attr.attr_type.trim().is_empty() {
        attr.attr_type = "select".into();
    }
    if attr.order_by.trim().is_empty() {
        attr.order_by = "menu_order".into();
    }
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_attributes");
    let desired = if attr.slug.trim().is_empty() {
        attr.name.clone()
    } else {
        attr.slug.clone()
    };
    attr.slug = ensure_unique_slug(cx, &table, &desired, 0)?;
    let sql = format!(
        "INSERT INTO {table} (name, slug, attr_type, order_by) \
         VALUES ({name}, {slug}, {atype}, {ord})",
        name = sql_str(cx, &attr.name),
        slug = sql_str(cx, &attr.slug),
        atype = sql_str(cx, &attr.attr_type),
        ord = sql_str(cx, &attr.order_by),
    );
    attr.id = insert_returning_id(cx, &sql, &table)?;
    invalidate_attributes_cache(cx);
    Ok(attr)
}

pub fn delete_attribute<C: PluginHost>(cx: &mut C, id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_attribute_terms WHERE attribute_id = {id}"
    ))?;
    let n = cx.host_db_execute(&format!("DELETE FROM {p}wc_attributes WHERE id = {id}"))?;
    invalidate_attributes_cache(cx);
    Ok(n > 0)
}

pub fn list_attributes<C: PluginHost>(cx: &mut C) -> Result<Vec<GlobalAttribute>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(TagsAttrsCache::default);
    if let Some(Some(cached)) = cache.read_prefix(&p, |c| c.attributes.clone()) {
        return Ok((*cached).clone());
    }
    let rows = cx.host_db_query(&format!("SELECT * FROM {p}wc_attributes ORDER BY id ASC"))?;
    let attrs: Vec<GlobalAttribute> = rows
        .iter()
        .map(|r| GlobalAttribute {
            id: row_i64(r, "id").unwrap_or(0),
            name: row_str(r, "name"),
            slug: row_str(r, "slug"),
            attr_type: row_str(r, "attr_type"),
            order_by: row_str(r, "order_by"),
        })
        .collect();
    let arc = Arc::new(attrs);
    cache.write_prefix(&p, |c| {
        c.attributes = Some(Arc::clone(&arc));
    });
    Ok((*arc).clone())
}

pub fn create_attribute_term<C: PluginHost>(
    cx: &mut C,
    mut term: AttributeTerm,
) -> Result<AttributeTerm, String> {
    ensure_schema(cx)?;
    if term.attribute_id <= 0 {
        return Err("Valid attribute_id is required".into());
    }
    if term.name.trim().is_empty() {
        return Err("Attribute term name is required".into());
    }
    term.name = term.name.trim().to_owned();
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_attribute_terms");
    let desired = if term.slug.trim().is_empty() {
        term.name.clone()
    } else {
        term.slug.clone()
    };
    term.slug = ensure_unique_term_slug(cx, &table, term.attribute_id, &desired, 0)?;
    let sql = format!(
        "INSERT INTO {table} (attribute_id, name, slug, description, sort_order) \
         VALUES ({aid}, {name}, {slug}, {desc}, {ord})",
        aid = term.attribute_id,
        name = sql_str(cx, &term.name),
        slug = sql_str(cx, &term.slug),
        desc = sql_str(cx, &term.description),
        ord = term.sort_order,
    );
    term.id = insert_returning_id(cx, &sql, &table)?;
    Ok(term)
}

pub fn delete_attribute_term<C: PluginHost>(cx: &mut C, term_id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let n = cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_attribute_terms WHERE id = {term_id}"
    ))?;
    Ok(n > 0)
}

pub fn list_attribute_terms<C: PluginHost>(
    cx: &mut C,
    attribute_id: i64,
) -> Result<Vec<AttributeTerm>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_attribute_terms WHERE attribute_id = {attribute_id} \
         ORDER BY sort_order ASC, name ASC, id ASC"
    ))?;
    Ok(rows
        .iter()
        .map(|r| AttributeTerm {
            id: row_i64(r, "id").unwrap_or(0),
            attribute_id: row_i64(r, "attribute_id").unwrap_or(0),
            name: row_str(r, "name"),
            slug: row_str(r, "slug"),
            description: row_str(r, "description"),
            sort_order: row_i32(r, "sort_order"),
        })
        .collect())
}

pub fn attribute_to_wc_json(a: &GlobalAttribute) -> JsonValue {
    json!({
        "id": a.id,
        "name": a.name,
        "slug": a.slug,
        "type": a.attr_type,
        "order_by": a.order_by,
        "has_archives": false,
    })
}

pub fn attribute_term_to_wc_json(t: &AttributeTerm) -> JsonValue {
    json!({
        "id": t.id,
        "attribute_id": t.attribute_id,
        "name": t.name,
        "slug": t.slug,
        "description": t.description,
        "menu_order": t.sort_order,
        "count": 0,
    })
}

// --- Shipping Classes ---

pub fn create_shipping_class<C: PluginHost>(
    cx: &mut C,
    mut sc: ShippingClass,
) -> Result<ShippingClass, String> {
    ensure_schema(cx)?;
    if sc.name.trim().is_empty() {
        return Err("Shipping class name is required".into());
    }
    sc.name = sc.name.trim().to_owned();
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_shipping_classes");
    let desired = if sc.slug.trim().is_empty() {
        sc.name.clone()
    } else {
        sc.slug.clone()
    };
    sc.slug = ensure_unique_slug(cx, &table, &desired, 0)?;
    let sql = format!(
        "INSERT INTO {table} (name, slug, description, extra_cost_cents) \
         VALUES ({name}, {slug}, {desc}, {cost})",
        name = sql_str(cx, &sc.name),
        slug = sql_str(cx, &sc.slug),
        desc = sql_str(cx, &sc.description),
        cost = sc.extra_cost_cents,
    );
    sc.id = insert_returning_id(cx, &sql, &table)?;
    invalidate_shipping_classes_cache(cx);
    Ok(sc)
}

pub fn delete_shipping_class<C: PluginHost>(cx: &mut C, id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let n = cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_shipping_classes WHERE id = {id}"
    ))?;
    invalidate_shipping_classes_cache(cx);
    Ok(n > 0)
}

pub fn list_shipping_classes<C: PluginHost>(cx: &mut C) -> Result<Vec<ShippingClass>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(TagsAttrsCache::default);
    if let Some(Some(cached)) = cache.read_prefix(&p, |c| c.shipping_classes.clone()) {
        return Ok((*cached).clone());
    }
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_shipping_classes ORDER BY name ASC, id ASC"
    ))?;
    let classes: Vec<ShippingClass> = rows
        .iter()
        .map(|r| ShippingClass {
            id: row_i64(r, "id").unwrap_or(0),
            name: row_str(r, "name"),
            slug: row_str(r, "slug"),
            description: row_str(r, "description"),
            extra_cost_cents: row_i64(r, "extra_cost_cents").unwrap_or(0),
        })
        .collect();
    let arc = Arc::new(classes);
    cache.write_prefix(&p, |c| {
        c.shipping_classes = Some(Arc::clone(&arc));
    });
    Ok((*arc).clone())
}

pub fn shipping_class_to_wc_json(sc: &ShippingClass) -> JsonValue {
    json!({
        "id": sc.id,
        "name": sc.name,
        "slug": sc.slug,
        "description": sc.description,
        "extra_cost_cents": sc.extra_cost_cents,
        "extra_cost": cents_to_decimal_str(sc.extra_cost_cents, "USD"),
        "count": 0,
    })
}

// --- Product Relations (upsell, cross_sell, grouped) ---

fn normalize_relation_type(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "upsell" | "upsells" => Ok("upsell"),
        "cross_sell" | "cross-sell" | "cross_sells" | "cross-sells" => Ok("cross_sell"),
        "grouped" => Ok("grouped"),
        other => Err(format!("Unsupported product relation type '{other}'")),
    }
}

pub fn set_product_relations<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    relation_type: &str,
    related_ids: &[i64],
) -> Result<(), String> {
    ensure_schema(cx)?;
    let rtype = normalize_relation_type(relation_type)?;
    let p = cx.host_table_prefix();
    let rtype_sql = sql_str(cx, rtype);
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_product_relations \
         WHERE product_id = {product_id} AND relation_type = {rtype_sql}"
    ))?;
    let mut seen = Vec::new();
    for &rid in related_ids {
        if rid > 0 && rid != product_id && !seen.contains(&rid) {
            seen.push(rid);
        }
    }
    if !seen.is_empty() {
        let mut sql = format!(
            "INSERT INTO {p}wc_product_relations (product_id, related_id, relation_type) VALUES "
        );
        for (idx, rid) in seen.iter().enumerate() {
            if idx > 0 {
                sql.push(',');
            }
            let _ = write!(sql, "({product_id},{rid},{rtype_sql})");
        }
        cx.host_db_execute(&sql)?;
    }
    invalidate_product_relations_cache(cx, product_id, rtype);
    Ok(())
}

/// Batch-fetch related product IDs for multiple `product_id`s in a single `IN (...)` query,
/// served from an in-process read-through cache on warm hits.
pub fn get_relations_for_products<C: PluginHost>(
    cx: &mut C,
    product_ids: &[i64],
    relation_type: &str,
) -> Result<HashMap<i64, Vec<i64>>, String> {
    let unique = dedup_positive_ids(product_ids);
    if unique.is_empty() {
        return Ok(HashMap::new());
    }
    ensure_schema(cx)?;
    let rtype = normalize_relation_type(relation_type)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(TagsAttrsCache::default);

    let mut map: HashMap<i64, Vec<i64>> = HashMap::with_capacity(unique.len());
    let missing = if let Some((hits, misses)) = cache.read_prefix(&p, |c| {
        let mut hits = Vec::with_capacity(unique.len());
        let mut misses = Vec::new();
        for &pid in &unique {
            if let Some(rel_ids) = c.relations_by_key.get(&(pid, rtype)) {
                hits.push((pid, rel_ids.clone()));
            } else {
                misses.push(pid);
            }
        }
        (hits, misses)
    }) {
        for (pid, rel_ids) in hits {
            if !rel_ids.is_empty() {
                map.insert(pid, rel_ids);
            }
        }
        misses
    } else {
        unique
    };

    if !missing.is_empty() {
        let in_clause = join_i64_ids(&missing);
        let rows = cx.host_db_query(&format!(
            "SELECT product_id, related_id FROM {p}wc_product_relations \
             WHERE product_id IN ({in_clause}) AND relation_type = {} \
             ORDER BY related_id ASC",
            sql_str(cx, rtype)
        ))?;
        let mut fetched: HashMap<i64, Vec<i64>> = HashMap::with_capacity(missing.len());
        for r in &rows {
            if let (Some(pid), Some(rid)) = (row_i64(r, "product_id"), row_i64(r, "related_id")) {
                fetched.entry(pid).or_default().push(rid);
            }
        }
        cache.write_prefix(&p, |c| {
            for &pid in &missing {
                if c.relations_by_key.len() >= MAX_CACHED_RELATIONS
                    && !c.relations_by_key.contains_key(&(pid, rtype))
                {
                    c.relations_by_key.clear();
                }
                let rel_ids = fetched.get(&pid).cloned().unwrap_or_default();
                c.relations_by_key.insert((pid, rtype), rel_ids);
            }
        });
        for (pid, rel_ids) in fetched {
            if !rel_ids.is_empty() {
                map.insert(pid, rel_ids);
            }
        }
    }
    Ok(map)
}

pub fn get_product_relations<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    relation_type: &str,
) -> Result<Vec<i64>, String> {
    if product_id <= 0 {
        return Ok(Vec::new());
    }
    let mut map = get_relations_for_products(cx, &[product_id], relation_type)?;
    Ok(map.remove(&product_id).unwrap_or_default())
}

/// Aggregate unique cross-sell products across all products in `cart_product_ids`,
/// excluding products already in the cart, returning published products capped at `limit`.
pub fn list_cross_sell_products_for_cart<C: PluginHost>(
    cx: &mut C,
    cart_product_ids: &[i64],
    limit: usize,
) -> Result<Vec<crate::catalog::Product>, String> {
    if cart_product_ids.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let cart_ids = dedup_positive_ids(cart_product_ids);
    if cart_ids.is_empty() {
        return Ok(Vec::new());
    }

    let rel_map = get_relations_for_products(cx, &cart_ids, "cross_sell")?;
    let mut candidate_ids: Vec<i64> = Vec::new();
    for pid in &cart_ids {
        if let Some(rel_ids) = rel_map.get(pid) {
            for &rid in rel_ids {
                if rid > 0 && !cart_ids.contains(&rid) && !candidate_ids.contains(&rid) {
                    candidate_ids.push(rid);
                }
            }
        }
    }
    candidate_ids.sort_unstable();
    if candidate_ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut by_id = crate::catalog::get_products_by_ids(cx, &candidate_ids)?;
    let mut products = Vec::with_capacity(limit.min(candidate_ids.len()));
    for rid in candidate_ids {
        if products.len() >= limit {
            break;
        }
        if let Some(prod) = by_id.remove(&rid)
            && prod.status == "publish"
        {
            products.push(prod);
        }
    }
    Ok(products)
}

/// Return published upsell products linked to `product_id`, capped at `limit`.
pub fn list_upsell_products<C: PluginHost>(
    cx: &mut C,
    product_id: i64,
    limit: usize,
) -> Result<Vec<crate::catalog::Product>, String> {
    if product_id <= 0 || limit == 0 {
        return Ok(Vec::new());
    }
    let ids = get_product_relations(cx, product_id, "upsell")?;
    let mut candidate_ids = Vec::with_capacity(ids.len());
    for rid in ids {
        if rid > 0 && rid != product_id && !candidate_ids.contains(&rid) {
            candidate_ids.push(rid);
        }
    }
    if candidate_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_id = crate::catalog::get_products_by_ids(cx, &candidate_ids)?;
    let mut products = Vec::with_capacity(limit.min(candidate_ids.len()));
    for rid in candidate_ids {
        if products.len() >= limit {
            break;
        }
        if let Some(prod) = by_id.remove(&rid)
            && prod.status == "publish"
        {
            products.push(prod);
        }
    }
    Ok(products)
}
