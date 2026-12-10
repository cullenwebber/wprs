//! includes/fields/class-acf-field-taxonomy.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::api::api_helpers::acf_get_array;
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, db};

pub struct Taxonomy;

fn load_wp_term_object<C: ScfContext>(cx: &mut C, term_id: i64, taxonomy: &str) -> Option<Value> {
    let sql = format!(
        "SELECT t.term_id, t.name, t.slug, t.term_group, tt.term_taxonomy_id, tt.taxonomy, tt.description, tt.parent, tt.count FROM {} t INNER JOIN {} tt ON t.term_id = tt.term_id WHERE t.term_id = {term_id} AND tt.taxonomy = {} LIMIT 1",
        db::table(cx, "terms"),
        db::table(cx, "term_taxonomy"),
        db::quote(cx, taxonomy)
    );
    let row = db::rows(cx, &sql).into_iter().next()?;
    let mut props = PhpArray::new();
    props.insert(
        php::key("term_id"),
        Value::Int(db::col(&row, "term_id").parse().unwrap_or(0)),
    );
    props.insert(php::key("name"), s(&db::col(&row, "name")));
    props.insert(php::key("slug"), s(&db::col(&row, "slug")));
    props.insert(
        php::key("term_group"),
        Value::Int(db::col(&row, "term_group").parse().unwrap_or(0)),
    );
    props.insert(
        php::key("term_taxonomy_id"),
        Value::Int(db::col(&row, "term_taxonomy_id").parse().unwrap_or(0)),
    );
    props.insert(php::key("taxonomy"), s(&db::col(&row, "taxonomy")));
    props.insert(php::key("description"), s(&db::col(&row, "description")));
    props.insert(
        php::key("parent"),
        Value::Int(db::col(&row, "parent").parse().unwrap_or(0)),
    );
    props.insert(
        php::key("count"),
        Value::Int(db::col(&row, "count").parse().unwrap_or(0)),
    );
    props.insert(php::key("filter"), s("raw"));
    Some(Value::Object {
        class: "WP_Term".into(),
        properties: props,
    })
}

impl<C: ScfContext> AcfField<C> for Taxonomy {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "taxonomy",
            "Taxonomy",
            "relational",
            "Allows the selection of one or more taxonomy terms based on the criteria and options specified in the fields settings.",
            "taxonomy",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("taxonomy", s("category")),
            ("field_type", s("checkbox")),
            ("multiple", Value::Int(0)),
            ("allow_null", Value::Int(0)),
            ("return_format", s("id")),
            ("add_term", Value::Int(1)),
            ("load_terms", Value::Int(0)),
            ("save_terms", Value::Int(0)),
            ("bidirectional_target", php::empty_array()),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::LoadValue, Method::UpdateValue, Method::FormatValue]
    }

    /// `acf_field_taxonomy::load_value()`.
    fn load_value(&self, cx: &mut C, value: Value, post_id: &Value, field: &Value) -> Value {
        let taxonomy = php::at_str(field, "taxonomy");
        let mut ids: Vec<Value> = if !php::empty(&value) {
            php::values(&acf_get_array(&value, ""))
                .into_iter()
                .map(|v| Value::Int(v.to_int()))
                .filter(|v| v.to_int() > 0)
                .collect()
        } else {
            Vec::new()
        };
        if !php::empty_at(field, "load_terms") {
            let decoded = crate::includes::acf_wp_functions::acf_decode_post_id(cx, post_id);
            let obj_id = php::at(&decoded, "id").to_int();
            let sql = format!(
                "SELECT tt.term_id FROM {} tt INNER JOIN {} tr ON tt.term_taxonomy_id = tr.term_taxonomy_id WHERE tt.taxonomy = {} AND tr.object_id = {obj_id}",
                db::table(cx, "term_taxonomy"),
                db::table(cx, "term_relationships"),
                db::quote(cx, &taxonomy)
            );
            let term_ids: Vec<Value> = db::rows(cx, &sql)
                .iter()
                .filter_map(|r| db::col(r, "term_id").parse::<i64>().ok().map(Value::Int))
                .collect();
            if term_ids.is_empty() {
                return Value::Bool(false);
            }
            ids = term_ids;
        }
        let ft = php::at_str(field, "field_type");
        if ft == "select" || ft == "radio" {
            ids.into_iter().next().unwrap_or(Value::Null)
        } else {
            php::list(ids)
        }
    }

    /// `acf_field_taxonomy::update_value()`.
    fn update_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        if php::is_array(&value) {
            php::array_filter(&value)
        } else {
            value
        }
    }

    /// `acf_field_taxonomy::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        if php::empty(&value) {
            return Value::Bool(false);
        }
        let taxonomy = php::at_str(field, "taxonomy");
        let mut items: Vec<Value> = php::values(&acf_get_array(&value, ""));
        if php::at_str(field, "return_format") == "object" {
            items = items
                .into_iter()
                .filter_map(|v| load_wp_term_object(cx, v.to_int(), &taxonomy))
                .collect();
        }
        let ft = php::at_str(field, "field_type");
        if ft == "select" || ft == "radio" {
            items.into_iter().next().unwrap_or(Value::Null)
        } else {
            php::list(items)
        }
    }
}
