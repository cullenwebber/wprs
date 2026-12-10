//! secure-custom-fields.php: the `ACF` class (settings, `initialize()` and
//! `init()`), run once per request from the plugin's `load()`.

use crate::includes::api::api_helpers::acf_get_setting;
use crate::includes::{
    acf_field_functions, acf_input_functions,
    acf_utility_functions::acf_register_store,
    acf_value_functions, acf_wp_functions, admin,
    api::api_template,
    blocks, fields, forms, local_fields, local_json, local_meta,
    post_types::{
        class_acf_field_group, class_acf_post_type, class_acf_taxonomy, class_acf_ui_options_page,
    },
    rest_api, revisions, validation,
};
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, post, state};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

const BOOT_PROBE_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
struct ScfBootProbe {
    table_prefix: String,
    load_paths: Vec<String>,
    checked_at: Instant,
    has_local_json: bool,
    custom_post_types: Vec<(String, Value)>,
    custom_taxonomies: Vec<(String, Value, Value)>,
    has_ui_options_pages: bool,
    has_field_groups: bool,
}

impl ScfBootProbe {
    fn has_dynamic_types(&self) -> bool {
        self.has_local_json
            || !self.custom_post_types.is_empty()
            || !self.custom_taxonomies.is_empty()
            || self.has_ui_options_pages
    }
}

#[derive(Default)]
struct ScfBootProbeCache(RwLock<Option<ScfBootProbe>>);

/// Invalidate the cached SCF boot probe (called on SCF post, option, or local-JSON mutations).
pub fn invalidate_boot_probe<C: ScfContext>(cx: &C) {
    let cell = cx
        .host_shared_state()
        .get_or_init(ScfBootProbeCache::default);
    if let Ok(mut guard) = cell.0.write() {
        *guard = None;
    }
}

fn read_boot_probe<C: ScfContext>(cx: &C) -> Option<ScfBootProbe> {
    let prefix = cx.host_table_prefix();
    let cell = cx
        .host_shared_state()
        .get_or_init(ScfBootProbeCache::default);
    let now = Instant::now();
    cell.0
        .read()
        .ok()
        .and_then(|g| g.clone())
        .filter(|p| p.table_prefix == prefix && now.duration_since(p.checked_at) < BOOT_PROBE_TTL)
}

/// True when the cached boot probe already confirmed that `load_paths` contain
/// no local-JSON files for this table prefix.
pub(crate) fn cached_local_json_empty<C: ScfContext>(cx: &C, load_paths: &[String]) -> bool {
    let prefix = cx.host_table_prefix();
    let cell = cx
        .host_shared_state()
        .get_or_init(ScfBootProbeCache::default);
    let now = Instant::now();
    cell.0
        .read()
        .ok()
        .and_then(|g| {
            g.as_ref().map(|p| {
                p.table_prefix == prefix
                    && now.duration_since(p.checked_at) < BOOT_PROBE_TTL
                    && !p.has_local_json
                    && p.load_paths == load_paths
            })
        })
        .unwrap_or(false)
}

fn write_boot_probe<C: ScfContext>(cx: &C, probe: ScfBootProbe) {
    let cell = cx
        .host_shared_state()
        .get_or_init(ScfBootProbeCache::default);
    if let Ok(mut guard) = cell.0.write() {
        *guard = Some(probe);
    }
}

struct CachedAcfShortcodes<C>(Arc<wprs_sdk::SharedShortcodeGroup<C>>);

fn register_acf_shared_shortcode<C: ScfContext>(cx: &mut C) {
    let cached = cx.host_shared_state().get_or_init(|| {
        CachedAcfShortcodes(Arc::new(wprs_sdk::SharedShortcodeGroup {
            tags: &["acf"],
            shortcodes: vec![wprs_sdk::ShortcodeRegistration {
                tag: "acf".into(),
                callback: Arc::new(|cx: &mut C, atts, _content, _tag| {
                    boot_full(cx);
                    let val = api_template::acf_shortcode(cx, &Value::Array(atts.clone()));
                    if matches!(val, Value::Null) {
                        String::new()
                    } else {
                        php::str_of(&val)
                    }
                }),
            }],
        }))
    });
    wprs_sdk::register_shared_shortcodes(cx, Arc::clone(&cached.0));
}

fn replay_cached_dynamic_types<C: ScfContext>(cx: &mut C, probe: &ScfBootProbe) {
    for (slug, obj_types, tax) in &probe.custom_taxonomies {
        if !slug.is_empty() && !crate::wp::taxonomy::taxonomy_exists(cx, slug) {
            cx.host_register_taxonomy(slug, obj_types, tax);
        }
    }
    for (slug, pt) in &probe.custom_post_types {
        if !slug.is_empty() && !post::post_type_exists(cx, slug) {
            post::register_post_type(cx, slug, pt);
        }
    }
}

/// The plugin directory slug (the crate keeps the wprs-cf path; see
/// docs/scf-plan.md, "Assets").
pub const PLUGIN_DIR: &str = "wprs-cf";

/// SCF's folder name upstream. The runtime serves this plugin's public files
/// under it too (`PluginMeta::upstream_slug`), so the `url` setting, and
/// every asset URL built from it, equals PHP's.
pub const UPSTREAM_DIR: &str = "secure-custom-fields";

#[derive(Debug, Default)]
struct Booted(bool);

type CachedSettingsEntry = (String, String, PhpArray);

#[derive(Default)]
struct DefaultSettingsCache(RwLock<Option<CachedSettingsEntry>>);

/// `ACF::$settings` defaults (cached per `(site_url, install_root)` via CoW `PhpArray`).
fn default_settings<C: ScfContext>(cx: &mut C) -> PhpArray {
    let site_url = cx.host_site_url();
    let root = cx
        .host_install_root()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let cache = cx
        .host_shared_state()
        .get_or_init(DefaultSettingsCache::default);
    if let Ok(guard) = cache.0.read()
        && let Some((cached_url, cached_root, settings)) = guard.as_ref()
        && cached_url == &site_url
        && cached_root == &root
    {
        return settings.clone();
    }
    let url = format!("{site_url}/wp-content/plugins/{UPSTREAM_DIR}/");
    let path = if root.is_empty() {
        String::new()
    } else {
        format!("{root}/wp-content/plugins/{PLUGIN_DIR}/")
    };
    let t = Value::Bool(true);
    let f = Value::Bool(false);
    let built = php::as_array(&php::assoc([
        ("name", s("Secure Custom Fields")),
        ("slug", s(PLUGIN_DIR)),
        ("version", s(crate::WprsCfPlugin::VERSION)),
        ("basename", s(crate::WprsCfPlugin::FILE)),
        ("path", s(&path)),
        ("file", s(&format!("{path}{PLUGIN_DIR}.php"))),
        ("url", s(&url)),
        ("show_admin", t.clone()),
        ("show_updates", t.clone()),
        ("show_settings", t.clone()),
        ("enable_post_types", t.clone()),
        ("enable_options_pages_ui", t.clone()),
        ("stripslashes", f.clone()),
        ("local", t.clone()),
        ("json", t.clone()),
        ("save_json", s("")),
        ("load_json", php::empty_array()),
        ("default_language", s("")),
        ("current_language", s("")),
        ("capability", s("manage_options")),
        ("uploader", s("wp")),
        ("autoload", f.clone()),
        ("l10n", t.clone()),
        ("l10n_textdomain", s("")),
        ("google_api_key", s("")),
        ("google_api_client", s("")),
        ("enqueue_google_maps", t.clone()),
        ("enqueue_select2", t.clone()),
        ("enqueue_datepicker", t.clone()),
        ("enqueue_datetimepicker", t.clone()),
        ("select2_version", Value::Int(4)),
        ("row_index_offset", Value::Int(1)),
        ("remove_wp_meta_box", t.clone()),
        ("rest_api_enabled", t.clone()),
        ("rest_api_format", s("light")),
        ("rest_api_embed_links", t.clone()),
        ("preload_blocks", t.clone()),
        ("enable_shortcode", t.clone()),
        ("enable_bidirection", t.clone()),
        ("enable_block_bindings", t.clone()),
        ("enable_abilities", t.clone()),
        ("enable_meta_box_cb_edit", t.clone()),
        ("enable_schema", f),
        ("pro", t),
    ]));
    if let Ok(mut guard) = cache.0.write() {
        *guard = Some((site_url, root, built.clone()));
    }
    built
}

/// Entry point called from `WprsCfPlugin::load()`.
///
/// On public front-end and REST requests where the site has no SCF custom post
/// types, taxonomies, UI options pages, or `acf-json` files, this performs a
/// lightweight lazy boot: only the `[acf]` shortcode, `acf/field` block
/// binding, or `acf` REST post field are registered, and [`boot_full`] runs
/// on demand if any of those actually invoke SCF. On `wp-admin`, AJAX, CLI,
/// cron, or unit-test (`RequestSurface::ALL`) contexts, [`boot_full`] runs
/// immediately.
pub fn boot<C: ScfContext>(cx: &mut C) {
    let surface = cx.host_request_surface();
    let pure_frontend = surface.frontend
        && !surface.admin
        && !surface.rest
        && !surface.ajax
        && !surface.cli
        && !surface.cron;
    let pure_rest =
        surface.rest && !surface.admin && !surface.ajax && !surface.cli && !surface.cron;

    if (pure_frontend || pure_rest)
        && !cx.hooks().observes_filter("acf/init")
        && !cx.hooks().observes_filter("acf/include_fields")
        && !cx.hooks().observes_filter("acf/include_field_types")
        && let Some(probe) = read_boot_probe(cx)
    {
        if pure_frontend && !probe.has_local_json && !probe.has_ui_options_pages {
            replay_cached_dynamic_types(cx, &probe);
            wprs_sdk::register_block_bindings_source(
                cx,
                wprs_sdk::BlockBindingSource {
                    name: "acf/field".into(),
                    label: "Custom Fields".into(),
                    get_value: Arc::new(|cx: &mut C, args, block_context, attribute| {
                        boot_full(cx);
                        blocks::bindings::get_value(cx, args, block_context, attribute)
                    }),
                },
            );
            register_acf_shared_shortcode(cx);
            return;
        }
        if pure_rest && !probe.has_dynamic_types() {
            let has_groups = probe.has_field_groups;
            wprs_sdk::register_rest_post_field(
                cx,
                wprs_sdk::RestPostFieldRegistration {
                    field_name: "acf".into(),
                    post_types: vec!["post".into(), "page".into(), "attachment".into()],
                    get_callback: Arc::new(move |cx: &mut C, post_id, post_type| {
                        if !has_groups {
                            return Some(php::empty_array());
                        }
                        boot_full(cx);
                        Some(rest_api::class_acf_rest_api::load_fields(
                            cx, post_id, post_type,
                        ))
                    }),
                    update_callback: Some(Arc::new(|cx: &mut C, post_id, post_type, incoming| {
                        boot_full(cx);
                        rest_api::class_acf_rest_api::update_fields(
                            cx, post_id, post_type, incoming,
                        )
                    })),
                },
            );
            return;
        }
    }

    boot_full(cx);
}

/// `ACF::initialize()` + `ACF::init()`: settings, stores, hooks, field types,
/// then `acf/include_field_types`, `acf/include_fields` and `acf/init`.
pub fn boot_full<C: ScfContext>(cx: &mut C) {
    if state::get::<C, Booted>(cx).0 {
        return;
    }
    state::get::<C, Booted>(cx).0 = true;
    let surface = cx.host_request_surface();
    let settings = default_settings(cx);
    state::get::<C, crate::includes::api::api_helpers::AcfInstance>(cx).settings = settings;
    for store in ["hook-variations", "deprecated-hooks", "filters"] {
        acf_register_store(cx, store);
    }
    acf_input_functions::register(cx);
    acf_field_functions::register(cx);
    acf_value_functions::register(cx);
    local_fields::register(cx);
    local_meta::register(cx);
    local_json::register(cx);
    validation::register(cx);
    acf_wp_functions::register(cx);
    class_acf_field_group::construct(cx);
    // add_filter( 'posts_where', array( $this, 'posts_where' ), 10, 2 ).
    let cb = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, args: &[Value]| posts_where(cx, args)),
        accepted_args: 2,
    };
    cx.hooks().add("posts_where", "ACF::posts_where", 10, cb);
    // The `init` callbacks in PHP's order: register_post_status (4), then
    // init and register_post_types (both 5, in that order).
    register_post_status(cx);
    // ACF::init(): the internal post types its includes construct.
    if acf_get_setting(cx, "enable_post_types", Value::Null).to_bool() {
        class_acf_taxonomy::construct(cx);
        class_acf_post_type::construct(cx);
        class_acf_taxonomy::register_post_type(cx);
        class_acf_post_type::register_post_type(cx);
    }
    if acf_get_setting(cx, "enable_options_pages_ui", Value::Null).to_bool() {
        class_acf_ui_options_page::construct(cx);
        class_acf_ui_options_page::register_post_type(cx);
    }
    wprs_hooks::do_action(cx, "acf/init_internal_post_types", &[]);
    fields::register_all(cx);
    wprs_hooks::do_action(cx, "acf/include_field_types", &[Value::Int(5)]);
    wprs_hooks::do_action(cx, "acf/include_fields", &[Value::Int(5)]);
    wprs_hooks::do_action(cx, "acf/init", &[]);
    register_post_types(cx);
    // Register user-defined post types, taxonomies, and UI options pages from SCF storage.
    let cached_probe = read_boot_probe(cx);
    if let Some(ref probe) = cached_probe {
        if acf_get_setting(cx, "enable_post_types", Value::Null).to_bool() {
            replay_cached_dynamic_types(cx, probe);
        }
        if probe.has_ui_options_pages
            && acf_get_setting(cx, "enable_options_pages_ui", Value::Null).to_bool()
        {
            class_acf_ui_options_page::register_ui_options_pages(cx);
        }
    } else {
        let has_local_json = local_json::has_any_files(cx);
        let (custom_taxonomies, custom_post_types) =
            if acf_get_setting(cx, "enable_post_types", Value::Null).to_bool() {
                (
                    class_acf_taxonomy::register_custom_taxonomies_collect(cx),
                    class_acf_post_type::register_custom_post_types_collect(cx),
                )
            } else {
                (Vec::new(), Vec::new())
            };
        let has_ui_options_pages = acf_get_setting(cx, "enable_options_pages_ui", Value::Null)
            .to_bool()
            && class_acf_ui_options_page::register_ui_options_pages(cx) > 0;
        if !surface.admin {
            let groups = crate::includes::acf_field_group_functions::acf_get_field_groups(
                cx,
                &php::empty_array(),
            );
            let has_field_groups = !php::empty(&groups);
            let load_paths = local_json::current_load_paths(cx);
            write_boot_probe(
                cx,
                ScfBootProbe {
                    table_prefix: cx.host_table_prefix(),
                    load_paths,
                    checked_at: Instant::now(),
                    has_local_json,
                    custom_post_types,
                    custom_taxonomies,
                    has_ui_options_pages,
                    has_field_groups,
                },
            );
        }
    }
    // Integrations: Block Bindings (`acf/field`), Shortcode (`[acf]`), REST API (`acf`, `scf_post_id`), Revisions (`_acf_changed`).
    blocks::bindings::register(cx);
    register_acf_shared_shortcode(cx);
    if surface.rest || surface.admin {
        rest_api::register(cx);
    }
    if surface.admin || surface.rest {
        revisions::register(cx);
    }
    if surface.admin || surface.ajax || surface.cli || surface.rest {
        forms::register(cx);
    }
    if surface.admin && acf_get_setting(cx, "show_admin", Value::Null).to_bool() {
        admin::register(cx);
    }
}

/// `ACF::register_post_types()`.
pub fn register_post_types<C: ScfContext>(cx: &mut C) {
    let cap = acf_get_setting(cx, "capability", Value::Null);
    let capabilities = php::assoc([
        ("edit_post", cap.clone()),
        ("delete_post", cap.clone()),
        ("edit_posts", cap.clone()),
        ("delete_posts", cap),
    ]);
    let labels = |plural: &str, singular: &str| {
        php::assoc([
            ("name", s(plural)),
            ("singular_name", s(singular)),
            ("add_new", s("Add New")),
            ("add_new_item", s(&format!("Add New {singular}"))),
            ("edit_item", s(&format!("Edit {singular}"))),
            ("new_item", s(&format!("New {singular}"))),
            ("view_item", s(&format!("View {singular}"))),
            ("search_items", s(&format!("Search {plural}"))),
            ("not_found", s(&format!("No {plural} found"))),
            (
                "not_found_in_trash",
                s(&format!("No {plural} found in Trash")),
            ),
        ])
    };
    let args = |labels: Value, show_ui: bool, supports: Value| {
        php::assoc([
            ("labels", labels),
            ("public", Value::Bool(false)),
            ("hierarchical", Value::Bool(true)),
            ("show_ui", Value::Bool(show_ui)),
            ("show_in_menu", Value::Bool(false)),
            ("_builtin", Value::Bool(false)),
            ("capability_type", s("post")),
            ("capabilities", capabilities.clone()),
            ("supports", supports),
            ("rewrite", Value::Bool(false)),
            ("query_var", Value::Bool(false)),
        ])
    };
    let group = args(
        labels("Field Groups", "Field Group"),
        true,
        Value::Bool(false),
    );
    post::register_post_type(cx, "acf-field-group", &group);
    let field = args(labels("Fields", "Field"), false, php::list([s("title")]));
    post::register_post_type(cx, "acf-field", &field);
}

/// `ACF::register_post_status()`.
pub fn register_post_status<C: ScfContext>(cx: &mut C) {
    // _n_noop( 'Inactive <span class="count">(%s)</span>', ... ).
    let noop = s("Inactive <span class=\"count\">(%s)</span>");
    let label_count = php::assoc([
        (0.to_string().as_str(), noop.clone()),
        (1.to_string().as_str(), noop.clone()),
        ("singular", noop.clone()),
        ("plural", noop),
        ("context", Value::Null),
        ("domain", s("secure-custom-fields")),
    ]);
    let args = php::assoc([
        ("label", s("Inactive")),
        ("public", Value::Bool(true)),
        ("exclude_from_search", Value::Bool(false)),
        ("show_in_admin_all_list", Value::Bool(true)),
        ("show_in_admin_status_list", Value::Bool(true)),
        ("label_count", label_count),
    ]);
    post::register_post_status(cx, "acf-disabled", &args);
}

/// `ACF::posts_where( $where, $wp_query )`: SCF's `acf_*_key` and
/// `acf_field_name` query vars.
pub fn posts_where<C: ScfContext>(cx: &mut C, args: &[Value]) -> Value {
    let mut where_ = php::str_of(args.first().unwrap_or(&Value::Null));
    let vars = args
        .get(1)
        .map(|query| match query {
            Value::Object { properties, .. } => properties
                .get(&php::key("query_vars"))
                .cloned()
                .unwrap_or(Value::Null),
            _ => Value::Null,
        })
        .unwrap_or(Value::Null);
    // WP_Query::get( $key ): the query var, or ''.
    let get = |name: &str| php::at(&vars, name);
    let posts = crate::wp::db::table(cx, "posts");
    for (var, column) in [
        ("acf_field_key", "post_name"),
        ("acf_field_name", "post_excerpt"),
        ("acf_group_key", "post_name"),
        ("acf_post_type_key", "post_name"),
        ("acf_ui_options_page_key", "post_name"),
        ("acf_taxonomy_key", "post_name"),
    ] {
        let value = get(var);
        if value.to_bool() {
            // $wpdb->prepare( " AND {$wpdb->posts}.{column} = %s", $value ).
            let quoted = crate::wp::db::quote(cx, &php::str_of(&value));
            where_.push_str(&format!(" AND {posts}.{column} = {quoted}"));
        }
    }
    s(&where_)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wprs_sdk::{ExtensionContext, PluginHost};

    #[test]
    fn shared_shortcode_and_probe_survive_admin_get_and_invalidate_on_mutation() {
        let mut cx = crate::vectors::new_ctx("scf-boot-probe");

        // Warm the boot probe via a simulated frontend probe write (matching what
        // frontend boot_full writes when no dynamic types exist).
        boot(&mut cx);
        assert!(
            cx.extensions_ref().shortcodes.is_empty(),
            "[acf] should be registered via shared_shortcodes, not per-request shortcodes"
        );
        assert!(cx.extensions_ref().has_shortcode("acf"));

        write_boot_probe(
            &cx,
            ScfBootProbe {
                table_prefix: cx.host_table_prefix(),
                load_paths: Vec::new(),
                checked_at: Instant::now(),
                has_local_json: false,
                custom_post_types: Vec::new(),
                custom_taxonomies: Vec::new(),
                has_ui_options_pages: false,
                has_field_groups: false,
            },
        );
        assert!(read_boot_probe(&cx).is_some());

        // An admin GET boot must NOT invalidate the cached boot probe.
        state::get::<_, Booted>(&mut cx).0 = false;
        boot(&mut cx);
        assert!(
            read_boot_probe(&cx).is_some(),
            "admin GET must not unconditionally nuke the SCF boot probe"
        );

        // Mutating an SCF entity invalidates the boot probe immediately.
        let group = php::assoc([
            ("key", s("group_probe_test")),
            ("title", s("Probe Test")),
            ("active", Value::Bool(true)),
        ]);
        crate::includes::acf_field_group_functions::acf_update_field_group(&mut cx, group);
        assert!(
            read_boot_probe(&cx).is_none(),
            "SCF post mutation must invalidate the boot probe"
        );
    }
}
