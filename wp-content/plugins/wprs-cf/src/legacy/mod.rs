//! wprs-cf 1.x ("WPRS Custom Fields"), the pre-SCF implementation.
//!
//! Kept only while the SCF port replaces it: `includes::upgrades` reads its
//! storage (`wprs_cf_field_groups`, `wprs_cf_options_*`) to migrate sites to
//! SCF storage, and its Block Bindings, shortcode and REST field integrations
//! stay registered until the SCF equivalents land (see docs/scf-plan.md).

pub mod admin_ui;
pub mod integrations;
pub mod meta_box;
pub mod model;
pub mod storage;
pub mod upgrade;

pub use model::{
    AttachmentInfo, FieldDef, FieldGroup, FieldType, GroupSource, LocationOperator, LocationParam,
    LocationRule, LocationTarget, PostSummary, ReturnFormat, export_group_json, parse_acf_json,
    sanitize_field_name,
};
pub use storage::{
    OPTION_FIELD_GROUPS, OPTIONS_POST_ID, OPTIONS_VALUE_PREFIX, WprsCfContext, delete_field,
    delete_field_group, format_field_for_display, get_field, get_fields, get_rest_fields,
    get_rest_fields_for_post_type, invalidate_legacy_field_groups_cache, load_all_field_groups,
    load_db_field_groups, matching_field_groups, matching_field_groups_for_post,
    save_db_field_groups, update_field, upsert_field_group,
};

struct CachedLegacyCompatShortcodes<C>(std::sync::Arc<wprs_sdk::SharedShortcodeGroup<C>>);

fn register_compat_shared_shortcode<C: WprsCfContext + 'static>(cx: &mut C) {
    let cached = cx.host_shared_state().get_or_init(|| {
        CachedLegacyCompatShortcodes(std::sync::Arc::new(wprs_sdk::SharedShortcodeGroup {
            tags: &["wprs_cf"],
            shortcodes: vec![wprs_sdk::ShortcodeRegistration {
                tag: "wprs_cf".into(),
                callback: std::sync::Arc::new(|cx: &mut C, atts, _content, _tag| {
                    integrations::render_shortcode(cx, atts)
                }),
            }],
        }))
    });
    wprs_sdk::register_shared_shortcodes(cx, std::sync::Arc::clone(&cached.0));
}

/// Registers the 1.x admin screen, meta box and integrations.
pub fn register<C: WprsCfContext + 'static>(cx: &mut C) {
    admin_ui::register_cf_admin_page(cx);
    meta_box::register_post_meta_box(cx);
    integrations::register_block_bindings(cx);
    integrations::register_shortcodes(cx);
    integrations::register_rest_fields(cx);
}

/// Registers only the remaining 1.x compat shims that do not shadow SCF 6.9.10
/// (`wprs-cf/field`, `[wprs_cf]`, `wprs_cf` REST). The native SCF admin screens
/// replace the legacy `admin.php?page=wprs-cf` menu/page.
pub fn register_compat<C: WprsCfContext + 'static>(cx: &mut C) {
    let surface = cx.host_request_surface();
    if surface.frontend || surface.rest || surface.admin {
        wprs_sdk::register_block_bindings_source(
            cx,
            wprs_sdk::BlockBindingSource {
                name: "wprs-cf/field".into(),
                label: "WPRS Custom Fields".into(),
                get_value: std::sync::Arc::new(|cx: &mut C, args, block_context, attribute| {
                    integrations::resolve_block_binding(cx, args, block_context, attribute)
                }),
            },
        );
        register_compat_shared_shortcode(cx);
    }
    if surface.rest {
        wprs_sdk::register_rest_post_field(
            cx,
            wprs_sdk::RestPostFieldRegistration {
                field_name: "wprs_cf".into(),
                post_types: vec!["post".into(), "page".into()],
                get_callback: std::sync::Arc::new(|cx: &mut C, post_id, post_type| {
                    let map = storage::get_rest_fields_for_post_type(cx, post_id, post_type)?;
                    Some(integrations::json_to_php(&serde_json::Value::Object(map)))
                }),
                update_callback: Some(std::sync::Arc::new(
                    |cx: &mut C, post_id, post_type, incoming| {
                        integrations::update_rest_fields(cx, post_id, post_type, incoming)
                    },
                )),
            },
        );
    }
}

#[cfg(test)]
mod tests;
