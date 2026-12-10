//! Ported `wp-includes/block-bindings/term-data.php`:
//! `_block_bindings_term_data_get_value` and `_register_block_bindings_term_data_source`.

use crate::Ctx;
use wprs_blocks::registries::{BlockBindingsRegistry, DoingItWrong};
use wprs_formatting::escaping::esc_html;
use wprs_formatting::url::esc_url;
use wprs_model::taxonomy_api::TaxonomyRegistry;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::taxonomy_functions::{Output, get_term, get_term_link};

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn php_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::Int(i) => *i == 0,
        Value::Float(f) => *f == 0.0,
        Value::String(b) => b.is_empty() || b == b"0",
        Value::Array(a) => a.is_empty(),
        Value::Object { .. } => false,
    }
}

/// Lightweight view of `$block_instance` as consumed by `_block_bindings_term_data_get_value`.
#[derive(Debug, Clone, Default)]
pub(crate) struct TermDataBlockInstance {
    pub name: String,
    pub attributes: PhpArray,
    pub context: PhpArray,
}

/// `_block_bindings_term_data_get_value( array $source_args, $block_instance )`.
pub(crate) fn block_bindings_term_data_get_value(
    ctx: &mut Ctx,
    reg: &TaxonomyRegistry,
    source_args: &PhpArray,
    block_instance: &TermDataBlockInstance,
    can_read: bool,
) -> Value {
    let Some(field_val) = source_args.get(&key("field")) else {
        return Value::Null;
    };
    if php_empty(field_val) {
        return Value::Null;
    }
    let field = String::from_utf8_lossy(&field_val.to_string_bytes()).into_owned();

    let is_navigation_block = matches!(
        block_instance.name.as_str(),
        "core/navigation-link" | "core/navigation-submenu"
    );

    let (term_id_val, taxonomy_str) = if is_navigation_block {
        let tid = block_instance
            .attributes
            .get(&key("id"))
            .cloned()
            .unwrap_or(Value::Null);
        let type_str = block_instance
            .attributes
            .get(&key("type"))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        let tax = if type_str == "tag" {
            "post_tag".to_string()
        } else {
            type_str
        };
        (tid, tax)
    } else {
        let tid = block_instance
            .context
            .get(&key("termId"))
            .cloned()
            .unwrap_or(Value::Null);
        let tax = block_instance
            .context
            .get(&key("taxonomy"))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        (tid, tax)
    };

    if php_empty(&term_id_val) || taxonomy_str.is_empty() || taxonomy_str == "0" {
        return Value::Null;
    }

    let term = match get_term(
        ctx,
        reg,
        &term_id_val,
        taxonomy_str.as_bytes(),
        Output::Object,
        b"raw",
    ) {
        Ok(v) if matches!(v, Value::Object { ref class, .. } if class != "WP_Error") => v,
        _ => return Value::Null,
    };

    let publicly_queryable = reg
        .get(taxonomy_str.as_bytes())
        .is_some_and(|t| t.publicly_queryable);
    if !publicly_queryable && !can_read {
        return Value::Null;
    }

    let Value::Object { ref properties, .. } = term else {
        return Value::Null;
    };
    let prop_bytes = |name: &str| -> Vec<u8> {
        properties
            .get(&key(name))
            .map(|v| v.to_string_bytes())
            .unwrap_or_default()
    };

    match field.as_str() {
        "id" => {
            let raw = term_id_val.to_string_bytes();
            esc_html(ctx, &raw).unwrap_or_else(|_| Value::String(Vec::new()))
        }
        "name" => {
            let raw = prop_bytes("name");
            esc_html(ctx, &raw).unwrap_or_else(|_| Value::String(Vec::new()))
        }
        "link" => match get_term_link(ctx, reg, &term, taxonomy_str.as_bytes()) {
            Ok(Value::String(url)) => {
                esc_url(ctx, Value::String(url), Value::Null, text("display"))
                    .unwrap_or(Value::Null)
            }
            _ => Value::Null,
        },
        "slug" => {
            let raw = prop_bytes("slug");
            esc_html(ctx, &raw).unwrap_or_else(|_| Value::String(Vec::new()))
        }
        "description" => {
            let raw = prop_bytes("description");
            let cleaned = match wprs_theme::classic::general::wp_kses_post(ctx, &raw) {
                Ok(c) => c,
                Err(_) => esc_html(ctx, &raw)
                    .map(|v| v.to_string_bytes())
                    .unwrap_or_default(),
            };
            Value::String(cleaned)
        }
        "parent" => {
            let raw = prop_bytes("parent");
            esc_html(ctx, &raw).unwrap_or_else(|_| Value::String(Vec::new()))
        }
        "count" => {
            let raw = prop_bytes("count");
            esc_html(ctx, &raw).unwrap_or_else(|_| Value::String(Vec::new()))
        }
        _ => Value::Null,
    }
}

/// `_register_block_bindings_term_data_source()`.
pub(crate) fn register_block_bindings_term_data_source(
    registry: &mut BlockBindingsRegistry,
) -> (bool, Vec<DoingItWrong>) {
    if registry.is_registered_bytes(Some(b"core/term-data")) {
        return (false, Vec::new());
    }
    let mut uses_context = PhpArray::new();
    uses_context.insert(Key::Int(0), text("termId"));
    uses_context.insert(Key::Int(1), text("taxonomy"));

    let mut props = PhpArray::new();
    props.insert(key("label"), text("Term Data"));
    props.insert(
        key("get_value_callback"),
        text("_block_bindings_term_data_get_value"),
    );
    props.insert(key("uses_context"), Value::Array(uses_context));

    let mut notices = Vec::new();
    let registered = registry
        .register(b"core/term-data", &props, |_| true, &mut notices)
        .is_some();
    (registered, notices)
}
