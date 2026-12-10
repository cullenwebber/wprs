//! includes/revisions.php: `acf_revisions` (`_acf_changed` REST meta registration).

use std::sync::Arc;

use crate::wp::ScfContext;
use crate::wp::meta::{MetaType, get_metadata};
use crate::wp::php::{self, Value};
use wprs_sdk::{RestPostFieldRegistration, register_rest_post_field};

/// `acf_revisions::register_meta()`: exposes `_acf_changed` (boolean) in REST `meta`.
pub fn register<C: ScfContext>(cx: &mut C) {
    register_rest_post_field(
        cx,
        RestPostFieldRegistration {
            field_name: "meta".into(),
            post_types: vec!["post".into(), "page".into()],
            get_callback: Arc::new(|cx: &mut C, post_id, _post_type| {
                let raw = get_metadata(cx, MetaType::Post, post_id, "_acf_changed", true);
                let changed = wprs_php::wp_validate_boolean(&raw);
                Some(php::assoc([("_acf_changed", Value::Bool(changed))]))
            }),
            update_callback: None,
        },
    );
}
