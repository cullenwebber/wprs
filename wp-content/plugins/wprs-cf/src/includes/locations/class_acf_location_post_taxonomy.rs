//! includes/locations/class-acf-location-post-taxonomy.php.

use super::LocationType;
use crate::wp::php::{self, Value};
use crate::wp::{ScfContext, db};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "post_taxonomy",
        label: "Post Taxonomy",
        category: "post",
        object_type: "post",
        match_rule: match_rule::<C>,
    }
}

/// Decode `taxonomy:slug` or numeric term ID into `(term_id, taxonomy, slug)`.
fn resolve_term<C: ScfContext>(cx: &mut C, val: &str) -> Option<(i64, String, String)> {
    let terms_t = db::table(cx, "terms");
    let tt_t = db::table(cx, "term_taxonomy");
    if let Some((tax, slug)) = val.split_once(':') {
        let sql = format!(
            "SELECT t.term_id, tt.taxonomy, t.slug FROM {terms_t} t INNER JOIN {tt_t} tt ON t.term_id = tt.term_id WHERE tt.taxonomy = {} AND t.slug = {} LIMIT 1",
            db::quote(cx, tax),
            db::quote(cx, slug)
        );
        let row = db::rows(cx, &sql).into_iter().next()?;
        let tid: i64 = db::col(&row, "term_id").parse().ok()?;
        return Some((tid, db::col(&row, "taxonomy"), db::col(&row, "slug")));
    }
    if let Ok(tid) = val.parse::<i64>() {
        let sql = format!(
            "SELECT t.term_id, tt.taxonomy, t.slug FROM {terms_t} t INNER JOIN {tt_t} tt ON t.term_id = tt.term_id WHERE t.term_id = {tid} LIMIT 1"
        );
        let row = db::rows(cx, &sql).into_iter().next()?;
        return Some((tid, db::col(&row, "taxonomy"), db::col(&row, "slug")));
    }
    None
}

/// `ACF_Location_Post_Taxonomy::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, _group: &Value) -> bool {
    let post_id = if php::isset(screen, "post_id") {
        php::at(screen, "post_id").to_int()
    } else if php::isset(screen, "attachment_id") {
        php::at(screen, "attachment_id").to_int()
    } else {
        return false;
    };

    let rule_val = php::at_str(rule, "value");
    let Some((term_id, taxonomy, slug)) = resolve_term(cx, &rule_val) else {
        return false;
    };

    let mut post_terms: Vec<Value> = if php::isset(screen, "post_terms") {
        let map = php::at(screen, "post_terms");
        php::values(&php::at(&map, &taxonomy))
    } else {
        let sql = format!(
            "SELECT tt.term_id FROM {} tt INNER JOIN {} tr ON tt.term_taxonomy_id = tr.term_taxonomy_id WHERE tt.taxonomy = {} AND tr.object_id = {post_id}",
            db::table(cx, "term_taxonomy"),
            db::table(cx, "term_relationships"),
            db::quote(cx, &taxonomy)
        );
        db::rows(cx, &sql)
            .iter()
            .filter_map(|r| db::col(r, "term_id").parse::<i64>().ok().map(Value::Int))
            .collect()
    };

    if post_terms.is_empty() && taxonomy == "category" {
        post_terms.push(Value::Int(1));
    }

    let tid_val = Value::Int(term_id);
    let slug_val = php::s(&slug);
    let result = post_terms
        .iter()
        .any(|t| t.loose_eq(&tid_val) || t.loose_eq(&slug_val));

    if php::at_str(rule, "operator") == "!=" {
        !result
    } else {
        result
    }
}
