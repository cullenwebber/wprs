//! includes/fields/class-acf-field-page_link.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::api::api_helpers::{acf_get_array, acf_is_sequential_array, acf_maybe_idval};
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, post};

pub struct PageLink;

impl<C: ScfContext> AcfField<C> for PageLink {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "page_link",
            "Page Link",
            "relational",
            "An interactive dropdown to select one or more posts, pages, custom post type items or archive URLs, with the option to search.",
            "page_link",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("post_type", php::empty_array()),
            ("taxonomy", php::empty_array()),
            ("allow_null", Value::Int(0)),
            ("multiple", Value::Int(0)),
            ("allow_archives", Value::Int(1)),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::FormatValue, Method::UpdateValue]
    }

    /// `acf_field_page_link::update_value()`.
    fn update_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        if php::empty(&value) {
            return value;
        }
        if acf_is_sequential_array(&value) {
            let items: Vec<Value> = php::values(&value)
                .iter()
                .map(|v| s(&php::str_of(&acf_maybe_idval(v))))
                .collect();
            php::list(items)
        } else {
            acf_maybe_idval(&value)
        }
    }

    /// `acf_field_page_link::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        if php::identical(&value, &s("null")) {
            return Value::Bool(false);
        }
        if php::empty(&value) {
            return value;
        }
        let arr = acf_get_array(&value, "");
        let base = cx.host_site_url();
        let base = base.trim_end_matches('/');
        let mut urls = Vec::new();
        for item in php::values(&arr) {
            if php::is_numeric(&item) {
                let id = item.to_int();
                if let Some(p) = post::get_post(cx, id) {
                    if !p.post_name.is_empty() && p.post_status == "publish" {
                        urls.push(s(&format!("{base}/{}/", p.post_name)));
                    } else {
                        urls.push(s(&format!("{base}/?p={id}")));
                    }
                }
            } else {
                urls.push(item);
            }
        }
        if php::empty_at(field, "multiple") {
            urls.into_iter().next().unwrap_or(Value::Null)
        } else {
            php::list(urls)
        }
    }
}
