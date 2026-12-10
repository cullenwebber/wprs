//! The per-request object term cache: update_object_term_cache (primed by
//! WP_Query::get_posts through update_post_caches) and get_the_terms.
//!
//! Terms that tie on name come back in whatever order MySQL's plan yields, so
//! the cache is filled with the same SQL PHP runs: one batched query for a
//! query's posts and all their taxonomies, or a single-object, single-taxonomy
//! query on a cache miss. Each (object, taxonomy) keeps that result order.
use crate::{FeedContext, FeedError};
use wprs_query::Row;
use wprs_query::wp_query::post_id;

fn unsupported<T>(part: &str) -> Result<T, FeedError> {
    Err(FeedError::Unsupported(part.into()))
}

fn field(row: &Row, name: &str) -> Vec<u8> {
    crate::content::field(row, name)
}

fn int(bytes: &[u8]) -> i64 {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// get_object_taxonomies( $post_type ) for the registered core types.
fn object_taxonomies(post_type: &[u8]) -> Option<&'static [&'static str]> {
    match post_type {
        b"post" => Some(&["category", "post_tag", "post_format"]),
        b"page" | b"attachment" | b"revision" | b"nav_menu_item" | b"wp_block"
        | b"wp_navigation" | b"wp_global_styles" | b"wp_font_family" | b"wp_font_face" => Some(&[]),
        b"wp_template" | b"wp_template_part" => None,
        _ => None,
    }
}

fn require_unhooked<C: FeedContext>(ctx: &mut C) -> Result<(), FeedError> {
    for hook in [
        "get_object_terms",
        "wp_get_object_terms",
        "wp_get_object_terms_args",
        "get_terms_args",
        "terms_clauses",
        "get_terms_orderby",
        "get_terms_fields",
        "terms_pre_query",
        "get_terms",
        "get_term",
    ] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return Err(FeedError::Unsupported(format!("{hook} callbacks")));
        }
    }
    Ok(())
}

/// The term rows for the IDs wp_get_object_terms found, keyed by term ID.
fn term_rows<C: FeedContext>(ctx: &mut C, ids: &[i64]) -> Result<Vec<Row>, FeedError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut rows = Vec::new();
    let mut missing = Vec::new();
    for &id in ids {
        if let Some(cached) = ctx.cache().get_term(id) {
            rows.push(cached);
        } else if !missing.contains(&id) {
            missing.push(id);
        }
    }
    if !missing.is_empty() {
        let p = ctx.table_prefix();
        let list = missing
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let fresh = ctx.query_rows(&format!(
            "SELECT t.*, tt.term_taxonomy_id, tt.taxonomy, tt.description, tt.parent, tt.count FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE t.term_id IN ({list})"
        ))?;
        let mut seen = std::collections::HashSet::new();
        for row in &fresh {
            if !seen.insert(int(&field(row, "term_id"))) {
                return unsupported("shared terms across taxonomies");
            }
        }
        wprs_query::cache::update_term_cache(ctx, &fresh);
        rows.extend(fresh);
    }
    Ok(rows)
}

/// update_object_term_cache( $ids, $post_type ) as update_post_caches calls
/// it for a query's posts.
pub fn prime_post_terms<C: FeedContext>(ctx: &mut C, posts: &[Row]) -> Result<(), FeedError> {
    // update_post_caches with post_type = 'any' collects the types in the
    // result, then update_object_term_cache primes their taxonomies together.
    let mut taxonomies = Vec::new();
    for post in posts {
        let Some(names) = object_taxonomies(&field(post, "post_type")) else {
            return unsupported("term cache priming for this post type");
        };
        for &name in names {
            if !taxonomies.contains(&name) {
                taxonomies.push(name);
            }
        }
    }
    let mut ids: Vec<i64> = Vec::new();
    // PHP collects cache misses taxonomy-first, preserving the first occurrence
    // of each object ID before asking wp_get_object_terms for the batch.
    for taxonomy in &taxonomies {
        for post in posts {
            let id = post_id(post);
            if !ctx
                .feed_state()
                .object_terms
                .contains_key(&(id, (*taxonomy).to_string()))
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
    }
    if ids.is_empty() {
        return Ok(());
    }
    require_unhooked(ctx)?;
    let p = ctx.table_prefix();
    let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let names = taxonomies
        .iter()
        .map(|t| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let pairs = ctx.query_rows(&format!(
        "SELECT DISTINCT t.term_id, tr.object_id FROM {p}terms AS t  INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id INNER JOIN {p}term_relationships AS tr ON tr.term_taxonomy_id = tt.term_taxonomy_id WHERE tt.taxonomy IN ({names}) AND tr.object_id IN ({list}) ORDER BY t.name ASC"
    ))?;
    let mut term_ids: Vec<i64> = Vec::new();
    for pair in &pairs {
        let term = int(&field(pair, "term_id"));
        if !term_ids.contains(&term) {
            term_ids.push(term);
        }
    }
    let rows = term_rows(ctx, &term_ids)?;
    let mut cache: std::collections::HashMap<(i64, String), Vec<Row>> = Default::default();
    for id in &ids {
        for taxonomy in &taxonomies {
            cache.insert((*id, (*taxonomy).to_string()), Vec::new());
        }
    }
    for pair in &pairs {
        let term = int(&field(pair, "term_id"));
        let object = int(&field(pair, "object_id"));
        let Some(row) = rows.iter().find(|r| int(&field(r, "term_id")) == term) else {
            continue;
        };
        let taxonomy = String::from_utf8_lossy(&field(row, "taxonomy")).into_owned();
        if let Some(list) = cache.get_mut(&(object, taxonomy)) {
            list.push(row.clone());
        }
    }
    // wp_cache_add_multiple keeps entries that already exist.
    for (key, value) in cache {
        ctx.feed_state().object_terms.entry(key).or_insert(value);
    }
    Ok(())
}

/// get_the_terms( $post, $taxonomy ) before its `get_the_terms` filter: the
/// cached term rows, or wp_get_object_terms( $id, $taxonomy ) on a miss.
pub fn get_the_terms<C: FeedContext>(
    ctx: &mut C,
    id: i64,
    taxonomy: &str,
) -> Result<Vec<Row>, FeedError> {
    let key = (id, taxonomy.to_string());
    if let Some(rows) = ctx.feed_state().object_terms.get(&key) {
        return Ok(rows.clone());
    }
    require_unhooked(ctx)?;
    let p = ctx.table_prefix();
    let escaped_taxonomy =
        String::from_utf8_lossy(&wprs_db::esc_sql(taxonomy.as_bytes())).into_owned();
    let found = ctx.query_column(&format!(
        "SELECT DISTINCT t.term_id FROM {p}terms AS t  INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id INNER JOIN {p}term_relationships AS tr ON tr.term_taxonomy_id = tt.term_taxonomy_id WHERE tt.taxonomy IN ('{escaped_taxonomy}') AND tr.object_id IN ({id}) ORDER BY t.name ASC"
    ))?;
    let ids: Vec<i64> = found.iter().map(|v| int(v)).collect();
    let rows = term_rows(ctx, &ids)?;
    let ordered: Vec<Row> = ids
        .iter()
        .filter_map(|term| {
            rows.iter()
                .find(|r| int(&field(r, "term_id")) == *term)
                .cloned()
        })
        .collect();
    ctx.feed_state().object_terms.insert(key, ordered.clone());
    Ok(ordered)
}
