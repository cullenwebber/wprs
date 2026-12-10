//! includes/fields/class-acf-field-nav-menu.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, db};

pub struct NavMenu;

impl<C: ScfContext> AcfField<C> for NavMenu {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        let mut info = type_info(
            cx,
            "nav_menu",
            "Nav Menu",
            "choice",
            "A dropdown list with a selection of menu choices that you can chose.",
            "nav_menu",
        );
        info.preview_image = format!(
            "{}/assets/images/field-type-previews/field-preview-select.png",
            crate::includes::acf_utility_functions::acf_get_url(cx, "")
        );
        info
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("save_format", s("id")),
            ("allow_null", Value::Int(0)),
            ("container", s("div")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::FormatValue]
    }

    /// `acf_field_nav_menu::format_value()`.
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
        match php::at_str(field, "save_format").as_str() {
            "object" => {
                let id = value.to_int();
                let sql = format!(
                    "SELECT t.term_id, t.name, t.slug, tt.count FROM {} t INNER JOIN {} tt ON t.term_id = tt.term_id WHERE tt.taxonomy = 'nav_menu' AND t.term_id = {id} LIMIT 1",
                    db::table(cx, "terms"),
                    db::table(cx, "term_taxonomy")
                );
                let Some(row) = db::rows(cx, &sql).into_iter().next() else {
                    return Value::Bool(false);
                };
                let mut props = PhpArray::new();
                props.insert(
                    php::key("ID"),
                    Value::Int(db::col(&row, "term_id").parse().unwrap_or(0)),
                );
                props.insert(php::key("name"), s(&db::col(&row, "name")));
                props.insert(php::key("slug"), s(&db::col(&row, "slug")));
                props.insert(
                    php::key("count"),
                    Value::Int(db::col(&row, "count").parse().unwrap_or(0)),
                );
                Value::Object {
                    class: "stdClass".into(),
                    properties: props,
                }
            }
            "menu" => s(""),
            _ => value,
        }
    }
}
