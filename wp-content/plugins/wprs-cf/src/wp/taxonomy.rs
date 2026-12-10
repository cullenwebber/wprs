//! The `wp-includes/taxonomy.php` registry functions SCF calls:
//! `taxonomy_exists`, `get_taxonomy` and `get_taxonomies`, answered from
//! the runtime's taxonomy registry (core's and every plugin's
//! `register_taxonomy()`) through the plugin host.

use super::ScfContext;
use super::php::Value;

/// `taxonomy_exists( $taxonomy )`.
pub fn taxonomy_exists<C: ScfContext>(cx: &mut C, taxonomy: &str) -> bool {
    cx.host_taxonomy_exists(taxonomy)
}

/// `get_taxonomy( $taxonomy )`: the `WP_Taxonomy` object, or None (PHP false).
pub fn get_taxonomy<C: ScfContext>(cx: &mut C, taxonomy: &str) -> Option<Value> {
    cx.host_get_taxonomy(taxonomy)
}

/// `get_taxonomies( $args, $output, $operator )`.
pub fn get_taxonomies<C: ScfContext>(
    cx: &mut C,
    args: &Value,
    output: &str,
    operator: &str,
) -> Value {
    cx.host_get_taxonomies(args, output, operator)
}

/// `register_taxonomy( $taxonomy, $object_type, $args )`.
pub fn register_taxonomy<C: ScfContext>(
    cx: &mut C,
    taxonomy: &str,
    object_type: &Value,
    args: &Value,
) -> Value {
    cx.host_register_taxonomy(taxonomy, object_type, args)
}
