//! includes/fields/class-acf-field-wysiwyg.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::acf_input_functions::acf_esc_html;
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Wysiwyg;

impl<C: ScfContext> AcfField<C> for Wysiwyg {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "wysiwyg",
            "WYSIWYG Editor",
            "content",
            "Displays the WordPress WYSIWYG editor as seen in Posts and Pages allowing for a rich text-editing experience that also allows for multimedia content. We do not recommend using this field in ACF Blocks.",
            "wysiwyg",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("tabs", s("all")),
            ("toolbar", s("full")),
            ("media_upload", Value::Int(1)),
            ("default_value", s("")),
            ("delay", Value::Int(0)),
        ])
    }

    fn supports(&self) -> Value {
        php::assoc([("escaping_html", Value::Bool(true))])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::FormatValue]
    }

    /// `acf_field_wysiwyg::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        _post_id: &Value,
        _field: &Value,
        escape_html: bool,
    ) -> Value {
        if php::empty(&value) || !php::is_string(&value) {
            return value;
        }
        let mut val = value;
        if escape_html {
            val = acf_esc_html(cx, &val);
        }
        let text = php::str_of(&val);
        let p = wprs_formatting::autop::wpautop(text.as_bytes(), true)
            .unwrap_or_else(|_| text.into_bytes());
        let out = String::from_utf8_lossy(&p).replace("]]>", "]]&gt;");
        let filtered = wprs_hooks::apply_filters(cx, "acf_the_content", s(&out), &[]);
        s(&php::str_of(&filtered).replace("]]>", "]]&gt;"))
    }
}
