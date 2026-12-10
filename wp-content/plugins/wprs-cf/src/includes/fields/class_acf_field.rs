//! includes/fields/class-acf-field.php: `acf_field`, the field type base class.
//!
//! A PHP subclass becomes a type implementing [`AcfField`]. `methods()` lists
//! the methods the PHP subclass defines, because `acf_field::add_filter()`
//! only hooks callable methods; [`register`] adds exactly those hooks, with
//! the same names, priorities and argument counts as `__construct()`.

use std::sync::Arc;

use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

/// The overridable `acf_field` methods that `__construct()` hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    LoadValue,
    UpdateValue,
    FormatValue,
    ValidateValue,
    DeleteValue,
    LoadField,
    UpdateField,
    DuplicateField,
    DeleteField,
    RenderField,
    RenderFieldSettings,
    PrepareField,
    TranslateField,
}

/// `acf_register_field_type_info()` data (the class's public properties).
#[derive(Debug, Clone, Default)]
pub struct FieldTypeInfo {
    pub name: &'static str,
    pub label: String,
    pub category: &'static str,
    pub description: String,
    pub doc_url: String,
    pub tutorial_url: String,
    pub preview_image: String,
    pub pro: bool,
    pub public: bool,
}

/// An `acf_field` subclass.
pub trait AcfField<C: ScfContext>: Send + Sync + 'static {
    /// `initialize()`: name, label, category and the other properties.
    fn info(&self, cx: &mut C) -> FieldTypeInfo;

    /// `$this->defaults`.
    fn defaults(&self) -> Value {
        php::empty_array()
    }

    /// `$this->supports`.
    fn supports(&self) -> Value {
        php::assoc([
            ("escaping_html", Value::Bool(false)),
            ("required", Value::Bool(true)),
        ])
    }

    /// `$this->have_rows` (`'single'` for group and clone).
    fn have_rows(&self) -> &'static str {
        ""
    }

    /// `$this->show_in_rest` (default `true`; layout fields override to `false`).
    fn show_in_rest(&self) -> bool {
        true
    }

    /// The hooked methods this PHP class defines.
    fn methods(&self) -> &'static [Method] {
        &[]
    }

    fn load_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        value
    }

    fn update_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        value
    }

    fn format_value(
        &self,
        _cx: &mut C,
        value: Value,
        _post_id: &Value,
        _field: &Value,
        _escape_html: bool,
    ) -> Value {
        value
    }

    fn validate_value(
        &self,
        _cx: &mut C,
        valid: Value,
        _value: &Value,
        _field: &Value,
        _input: &Value,
    ) -> Value {
        valid
    }

    fn delete_value(&self, _cx: &mut C, _post_id: &Value, _key: &Value, _field: &Value) {}

    fn load_field(&self, _cx: &mut C, field: Value) -> Value {
        field
    }

    fn update_field(&self, _cx: &mut C, field: Value) -> Value {
        field
    }

    fn duplicate_field(&self, _cx: &mut C, field: Value) -> Value {
        field
    }

    fn delete_field(&self, _cx: &mut C, _field: &Value) {}

    fn render_field(&self, _cx: &mut C, _field: &Value) {}

    fn render_field_settings(&self, _cx: &mut C, _field: &Value) {}

    fn prepare_field(&self, _cx: &mut C, field: Value) -> Value {
        field
    }

    fn translate_field(&self, _cx: &mut C, field: Value) -> Value {
        field
    }

    /// `acf_field::validate_field()`: fill unset settings from `$defaults`.
    fn validate_field(&self, _cx: &mut C, mut field: Value) -> Value {
        if let Value::Array(defaults) = self.defaults() {
            for (k, v) in defaults.iter() {
                let present = match &field {
                    Value::Array(a) => a.get(k).is_some_and(|x| !matches!(x, Value::Null)),
                    _ => false,
                };
                if !present {
                    if let Value::Array(a) = &mut field {
                        a.insert(k.clone(), v.clone());
                    } else {
                        let mut a = php::PhpArray::new();
                        a.insert(k.clone(), v.clone());
                        field = Value::Array(a);
                    }
                }
            }
        }
        field
    }

    /// `acf_field::validate_rest_value()`.
    fn validate_rest_value(
        &self,
        _cx: &mut C,
        valid: Value,
        _value: &Value,
        _field: &Value,
    ) -> Value {
        valid
    }
}

type Shared<C> = Arc<dyn AcfField<C>>;

fn arg(args: &[Value], i: usize) -> Value {
    args.get(i).cloned().unwrap_or(Value::Null)
}

/// Dispatch a built-in `AcfField` method directly without registering 200+
/// per-field-type hook closures on every request.
pub fn dispatch_method<C: ScfContext>(
    cx: &mut C,
    filter: &str,
    field_type: &str,
    args: &[Value],
) -> Option<Value> {
    let ty = super::super::fields::acf_get_field_type(cx, field_type)?;
    let has = |m: Method| ty.methods().contains(&m);
    let out = match filter {
        "acf/load_value" if has(Method::LoadValue) => {
            ty.load_value(cx, arg(args, 0), &arg(args, 1), &arg(args, 2))
        }
        "acf/update_value" if has(Method::UpdateValue) => {
            ty.update_value(cx, arg(args, 0), &arg(args, 1), &arg(args, 2))
        }
        "acf/format_value" if has(Method::FormatValue) => ty.format_value(
            cx,
            arg(args, 0),
            &arg(args, 1),
            &arg(args, 2),
            arg(args, 3).to_bool(),
        ),
        "acf/validate_value" if has(Method::ValidateValue) => ty.validate_value(
            cx,
            arg(args, 0),
            &arg(args, 1),
            &arg(args, 2),
            &arg(args, 3),
        ),
        "acf/delete_value" if has(Method::DeleteValue) => {
            ty.delete_value(cx, &arg(args, 0), &arg(args, 1), &arg(args, 2));
            arg(args, 0)
        }
        "acf/load_field" if has(Method::LoadField) => ty.load_field(cx, arg(args, 0)),
        "acf/update_field" if has(Method::UpdateField) => ty.update_field(cx, arg(args, 0)),
        "acf/duplicate_field" if has(Method::DuplicateField) => {
            ty.duplicate_field(cx, arg(args, 0))
        }
        "acf/delete_field" if has(Method::DeleteField) => {
            ty.delete_field(cx, &arg(args, 0));
            arg(args, 0)
        }
        "acf/render_field" if has(Method::RenderField) => {
            ty.render_field(cx, &arg(args, 0));
            arg(args, 0)
        }
        "acf/render_field_settings" if has(Method::RenderFieldSettings) => {
            ty.render_field_settings(cx, &arg(args, 0));
            arg(args, 0)
        }
        "acf/prepare_field" if has(Method::PrepareField) => ty.prepare_field(cx, arg(args, 0)),
        "acf/translate_field" if has(Method::TranslateField) => {
            ty.translate_field(cx, arg(args, 0))
        }
        "acf/validate_field" => ty.validate_field(cx, arg(args, 0)),
        "acf/validate_rest_value" => {
            ty.validate_rest_value(cx, arg(args, 0), &arg(args, 1), &arg(args, 2))
        }
        _ => return None,
    };
    Some(out)
}

/// `acf_field::__construct()`: register the field type in `FieldTypes<C>`.
/// Built-in field methods are dispatched directly via [`dispatch_method`] from
/// `acf_hook_functions::apply_hook_variations` and `validation::validate_value`,
/// avoiding ~200+ per-request `Arc` closure & hook allocations.
pub fn register<C: ScfContext>(cx: &mut C, ty: Shared<C>) {
    let info = ty.info(cx);
    super::super::fields::register_field_type(cx, ty, info);
    let _ = s;
}

/// The `initialize()` properties shared by the core field types.
pub fn type_info<C: ScfContext>(
    cx: &mut C,
    name: &'static str,
    label: &str,
    category: &'static str,
    description: &str,
    slug: &str,
) -> FieldTypeInfo {
    let preview = slug.replace('_', "-");
    let preview = match name {
        "radio" => "radio-button".to_string(),
        _ => preview,
    };
    let doc_slug = slug.replace('_', "-");
    FieldTypeInfo {
        name,
        label: label.to_string(),
        category,
        description: description.to_string(),
        doc_url: format!(
            "https://developer.wordpress.org/secure-custom-fields/features/fields/{doc_slug}/"
        ),
        tutorial_url: format!(
            "https://developer.wordpress.org/secure-custom-fields/features/fields/{doc_slug}/{doc_slug}-tutorial/"
        ),
        preview_image: format!(
            "{}/assets/images/field-type-previews/field-preview-{preview}.png",
            super::super::acf_utility_functions::acf_get_url(cx, "")
        ),
        pro: false,
        public: true,
    }
}

/// `acf_strlen( $str )`.
pub fn acf_strlen(value: &Value) -> usize {
    let unslashed = php::wp_unslash(value.clone());
    let decoded = wprs_formatting::decode::wp_specialchars_decode(
        &unslashed.to_string_bytes(),
        wprs_formatting::decode::Quotes::None,
    );
    let text = String::from_utf8_lossy(&decoded).replace("\r\n", "\n");
    text.chars().count()
}
