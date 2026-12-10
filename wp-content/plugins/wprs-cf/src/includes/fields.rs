//! includes/fields.php (`acf_fields`), and includes/fields/ as its submodules.
//!
//! [`register_all`] is the `acf/include_field_types` step: all 39 SCF field
//! types (37 public + `output` + `separator`) are registered in SCF's order.

pub mod class_acf_field;
pub mod class_acf_field_accordion;
pub mod class_acf_field_button_group;
pub mod class_acf_field_checkbox;
pub mod class_acf_field_clone;
pub mod class_acf_field_color_picker;
pub mod class_acf_field_date_picker;
pub mod class_acf_field_date_time_picker;
pub mod class_acf_field_email;
pub mod class_acf_field_file;
pub mod class_acf_field_flexible_content;
pub mod class_acf_field_gallery;
pub mod class_acf_field_google_map;
pub mod class_acf_field_group;
pub mod class_acf_field_icon_picker;
pub mod class_acf_field_image;
pub mod class_acf_field_link;
pub mod class_acf_field_message;
pub mod class_acf_field_nav_menu;
pub mod class_acf_field_number;
pub mod class_acf_field_oembed;
pub mod class_acf_field_output;
pub mod class_acf_field_page_link;
pub mod class_acf_field_password;
pub mod class_acf_field_post_object;
pub mod class_acf_field_radio;
pub mod class_acf_field_range;
pub mod class_acf_field_relationship;
pub mod class_acf_field_repeater;
pub mod class_acf_field_select;
pub mod class_acf_field_separator;
pub mod class_acf_field_tab;
pub mod class_acf_field_taxonomy;
pub mod class_acf_field_text;
pub mod class_acf_field_textarea;
pub mod class_acf_field_time_picker;
pub mod class_acf_field_true_false;
pub mod class_acf_field_url;
pub mod class_acf_field_user;
pub mod class_acf_field_wysiwyg;

use std::sync::{Arc, RwLock};

use class_acf_field::{AcfField, FieldTypeInfo};

use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, state};

type FieldTypeEntry<C> = (String, Arc<dyn AcfField<C>>, FieldTypeInfo);

type CachedFieldEntries<C> = (String, Arc<Vec<FieldTypeEntry<C>>>);

struct SharedFieldTypesCache<C: ScfContext>(RwLock<Option<CachedFieldEntries<C>>>);

impl<C: ScfContext> Default for SharedFieldTypesCache<C> {
    fn default() -> Self {
        Self(RwLock::new(None))
    }
}

/// `acf()->fields->types`, in registration order.
pub struct FieldTypes<C: ScfContext> {
    pub types: Arc<Vec<FieldTypeEntry<C>>>,
}

impl<C: ScfContext> Default for FieldTypes<C> {
    fn default() -> Self {
        Self {
            types: Arc::new(Vec::new()),
        }
    }
}

/// `acf_fields::register_field_type()` (+ `register_field_type_info()`).
pub fn register_field_type<C: ScfContext>(
    cx: &mut C,
    ty: Arc<dyn AcfField<C>>,
    info: FieldTypeInfo,
) {
    let types = Arc::make_mut(&mut state::get::<C, FieldTypes<C>>(cx).types);
    let name = info.name.to_string();
    match types.iter_mut().find(|(n, _, _)| *n == name) {
        Some(slot) => *slot = (name, ty, info),
        None => types.push((name, ty, info)),
    }
}

/// `acf_get_field_type( $name )`.
pub fn acf_get_field_type<C: ScfContext>(cx: &mut C, name: &str) -> Option<Arc<dyn AcfField<C>>> {
    state::get::<C, FieldTypes<C>>(cx)
        .types
        .iter()
        .find(|(n, _, _)| n == name)
        .map(|(_, t, _)| t.clone())
}

/// `acf_is_field_type( $name )` / `acf_field_type_exists( $type )`.
pub fn acf_is_field_type<C: ScfContext>(cx: &mut C, name: &str) -> bool {
    acf_get_field_type(cx, name).is_some()
}

/// `acf_get_field_type_prop( $name, 'label' )` and the other info props.
pub fn acf_get_field_type_info<C: ScfContext>(cx: &mut C, name: &str) -> Option<FieldTypeInfo> {
    state::get::<C, FieldTypes<C>>(cx)
        .types
        .iter()
        .find(|(n, _, _)| n == name)
        .map(|(_, _, i)| i.clone())
}

/// All registered public field types as `(name, label, category)`.
pub fn acf_get_grouped_field_types<C: ScfContext>(
    cx: &mut C,
) -> Vec<(String, String, &'static str)> {
    state::get::<C, FieldTypes<C>>(cx)
        .types
        .iter()
        .filter(|(_, _, i)| i.public)
        .map(|(_, _, i)| (i.name.to_string(), i.label.clone(), i.category))
        .collect()
}

/// `acf_get_field_types_info()`.
pub fn acf_get_field_types_info<C: ScfContext>(cx: &mut C) -> Value {
    let infos: Vec<FieldTypeInfo> = state::get::<C, FieldTypes<C>>(cx)
        .types
        .iter()
        .map(|(_, _, i)| i.clone())
        .filter(|i| i.public)
        .collect();
    let mut out = php::PhpArray::new();
    for i in infos {
        let row = php::assoc([
            ("label", s(&i.label)),
            ("name", s(i.name)),
            ("description", s(&i.description)),
            ("category", s(i.category)),
            ("public", Value::Bool(i.public)),
            ("doc_url", s(&i.doc_url)),
            ("tutorial_url", s(&i.tutorial_url)),
            ("preview_image", s(&i.preview_image)),
            ("pro", Value::Bool(i.pro)),
        ]);
        out.insert(php::key(i.name), php::array_filter(&row));
    }
    Value::Array(out)
}

/// `acf/include_field_types`: register all 37 SCF field types in SCF's exact order.
pub fn register_all<C: ScfContext>(cx: &mut C) {
    let site_url = cx.host_site_url();
    let cache = cx
        .host_shared_state()
        .get_or_init(SharedFieldTypesCache::<C>::default);
    if let Ok(guard) = cache.0.read()
        && let Some((cached_url, cached_types)) = guard.as_ref()
        && *cached_url == site_url
    {
        state::get::<C, FieldTypes<C>>(cx).types = Arc::clone(cached_types);
        register_compound_import_export_filters(cx);
        return;
    }

    use class_acf_field::register;
    // Basic
    register(cx, Arc::new(class_acf_field_text::Text));
    register(cx, Arc::new(class_acf_field_textarea::Textarea));
    register(cx, Arc::new(class_acf_field_number::Number));
    register(cx, Arc::new(class_acf_field_range::Range));
    register(cx, Arc::new(class_acf_field_email::Email));
    register(cx, Arc::new(class_acf_field_url::Url));
    register(cx, Arc::new(class_acf_field_password::Password));
    // Content
    register(cx, Arc::new(class_acf_field_image::Image));
    register(cx, Arc::new(class_acf_field_file::File));
    register(cx, Arc::new(class_acf_field_wysiwyg::Wysiwyg));
    register(cx, Arc::new(class_acf_field_oembed::Oembed));
    // Choice
    register(cx, Arc::new(class_acf_field_select::Select));
    register(cx, Arc::new(class_acf_field_checkbox::Checkbox));
    register(cx, Arc::new(class_acf_field_radio::Radio));
    register(cx, Arc::new(class_acf_field_button_group::ButtonGroup));
    register(cx, Arc::new(class_acf_field_true_false::TrueFalse));
    // Relational
    register(cx, Arc::new(class_acf_field_link::Link));
    register(cx, Arc::new(class_acf_field_post_object::PostObject));
    register(cx, Arc::new(class_acf_field_page_link::PageLink));
    register(cx, Arc::new(class_acf_field_relationship::Relationship));
    register(cx, Arc::new(class_acf_field_taxonomy::Taxonomy));
    register(cx, Arc::new(class_acf_field_user::User));
    // Advanced
    register(cx, Arc::new(class_acf_field_google_map::GoogleMap));
    register(cx, Arc::new(class_acf_field_date_picker::DatePicker));
    register(
        cx,
        Arc::new(class_acf_field_date_time_picker::DateTimePicker),
    );
    register(cx, Arc::new(class_acf_field_time_picker::TimePicker));
    register(cx, Arc::new(class_acf_field_color_picker::ColorPicker));
    register(cx, Arc::new(class_acf_field_icon_picker::IconPicker));
    // Layout & Structural
    register(cx, Arc::new(class_acf_field_message::Message));
    register(cx, Arc::new(class_acf_field_accordion::Accordion));
    register(cx, Arc::new(class_acf_field_tab::Tab));
    register(cx, Arc::new(class_acf_field_group::Group));
    register(cx, Arc::new(class_acf_field_repeater::Repeater));
    register(
        cx,
        Arc::new(class_acf_field_flexible_content::FlexibleContent),
    );
    register(cx, Arc::new(class_acf_field_gallery::Gallery));
    register(cx, Arc::new(class_acf_field_clone::CloneField));
    register(cx, Arc::new(class_acf_field_nav_menu::NavMenu));

    let built = Arc::clone(&state::get::<C, FieldTypes<C>>(cx).types);
    let cache = cx
        .host_shared_state()
        .get_or_init(SharedFieldTypesCache::<C>::default);
    if let Ok(mut guard) = cache.0.write() {
        *guard = Some((site_url, built));
    }
    register_compound_import_export_filters(cx);
}

/// Register `acf/prepare_field_for_import` and `acf/prepare_field_for_export`
/// for `group`, `repeater`, and `flexible_content`, matching PHP's `initialize()`.
fn register_compound_import_export_filters<C: ScfContext>(cx: &mut C) {
    use crate::includes::acf_field_functions::{
        acf_get_valid_field, acf_prepare_fields_for_export,
    };
    use crate::includes::api::api_helpers::acf_extract_var;

    for ftype in ["group", "repeater"] {
        let cb_import = wprs_hooks::Callback {
            function: Arc::new(|cx: &mut C, args: &[Value]| {
                let mut field = args.first().cloned().unwrap_or(Value::Null);
                let sub_fields = acf_extract_var(&mut field, "sub_fields", php::empty_array());
                if php::empty(&sub_fields) {
                    return field;
                }
                let parent_key = php::at(&field, "key");
                let mut out = vec![field];
                for mut sub in php::values(&sub_fields) {
                    php::set(&mut sub, "parent", parent_key.clone());
                    let sub = acf_get_valid_field(cx, sub);
                    out.push(sub);
                }
                php::list(out)
            }),
            accepted_args: 1,
        };
        cx.hooks().add(
            &format!("acf/prepare_field_for_import/type={ftype}"),
            &format!("acf_field_{ftype}::prepare_field_for_import"),
            10,
            cb_import,
        );

        let cb_export = wprs_hooks::Callback {
            function: Arc::new(|cx: &mut C, args: &[Value]| {
                let mut field = args.first().cloned().unwrap_or(Value::Null);
                if !php::empty_at(&field, "sub_fields") {
                    let exported =
                        acf_prepare_fields_for_export(cx, &php::at(&field, "sub_fields"));
                    php::set(&mut field, "sub_fields", exported);
                }
                field
            }),
            accepted_args: 1,
        };
        cx.hooks().add(
            &format!("acf/prepare_field_for_export/type={ftype}"),
            &format!("acf_field_{ftype}::prepare_field_for_export"),
            10,
            cb_export,
        );
    }

    let cb_fc_import = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, args: &[Value]| {
            let mut field = args.first().cloned().unwrap_or(Value::Null);
            if php::empty_at(&field, "layouts") {
                return field;
            }
            let parent_key = php::at(&field, "key");
            let mut extra = Vec::new();
            let mut clean_layouts = php::PhpArray::new();
            if let Value::Array(layouts) = php::at(&field, "layouts") {
                for (k, mut layout) in layouts.iter().map(|(k, v)| (k.clone(), v.clone())) {
                    let lkey = php::at(&layout, "key");
                    let subs = acf_extract_var(&mut layout, "sub_fields", php::empty_array());
                    for mut sub in php::values(&subs) {
                        php::set(&mut sub, "parent", parent_key.clone());
                        php::set(&mut sub, "parent_layout", lkey.clone());
                        let sub = acf_get_valid_field(cx, sub);
                        extra.push(sub);
                    }
                    clean_layouts.insert(k, layout);
                }
            }
            php::set(&mut field, "layouts", Value::Array(clean_layouts));
            if extra.is_empty() {
                return field;
            }
            let mut out = vec![field];
            out.extend(extra);
            php::list(out)
        }),
        accepted_args: 1,
    };
    cx.hooks().add(
        "acf/prepare_field_for_import/type=flexible_content",
        "acf_field_flexible_content::prepare_field_for_import",
        10,
        cb_fc_import,
    );
}

/// `acf_field_type_supports( $name, $prop, $default )`.
pub fn acf_field_type_supports<C: ScfContext>(
    cx: &mut C,
    name: &str,
    prop: &str,
    default: Value,
) -> Value {
    let Some(ty) = acf_get_field_type(cx, name) else {
        return default;
    };
    let supports = ty.supports();
    if !php::is_array(&supports) {
        return default;
    }
    if php::isset(&supports, prop) {
        php::at(&supports, prop)
    } else {
        default
    }
}

/// `acf_get_field_type_prop( $name, 'have_rows' )`.
pub fn acf_get_field_type_have_rows<C: ScfContext>(cx: &mut C, name: &str) -> Option<&'static str> {
    acf_get_field_type(cx, name).map(|t| t.have_rows())
}
