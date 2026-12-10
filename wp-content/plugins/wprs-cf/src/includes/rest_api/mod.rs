//! includes/rest-api/: SCF REST API integration (`ACF_Rest_Api`, `SCF_Rest_Types_Endpoint`).

pub mod acf_rest_api_functions;
pub mod class_acf_rest_api;
pub mod class_acf_rest_types_endpoint;

use crate::wp::ScfContext;

/// Register SCF's REST API fields (`acf`, `scf_post_id`, `scf_field_groups`).
pub fn register<C: ScfContext>(cx: &mut C) {
    acf_rest_api_functions::register(cx);
    class_acf_rest_api::register(cx);
    class_acf_rest_types_endpoint::register(cx);
}
