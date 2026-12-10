//! The core WordPress APIs `wprs_sdk::PluginHost` exposes to plugins
//! (`get_post`, `get_posts`, `wp_insert_post` and friends, the metadata
//! functions, `register_post_type`), answered from the runtime's own core
//! ports. The `PluginHost` impl in lib.rs delegates here.
//!
//! A call that reaches core behaviour wprs has not ported yet returns what
//! WordPress returns on failure and records the reason in [`HostErrors`]
//! (and the log), so a plugin request never silently diverges.

use crate::*;
use wprs_model::post_type_api::{PostTypeState, create_initial_post_types, register_post_type};
use wprs_php::{Key, PhpArray, Value};

/// Unported core behaviour plugin host calls reached this request.
#[derive(Debug, Default)]
pub struct HostErrors(pub Vec<String>);

/// The request's post type registry (`$wp_post_types` and friends), built
/// on first use with `create_initial_post_types()`.
#[derive(Default)]
struct PostTypes(Option<PostTypeState>);

fn unported(ctx: &mut Ctx, what: String) {
    tracing::warn!(what = %what, "plugin host call reached unported core behaviour");
    ctx.hooks.state().get_mut::<HostErrors>().0.push(what);
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

#[derive(Clone, PartialEq, Eq)]
struct InitialPostTypesKey {
    admin: bool,
    permalink: Vec<u8>,
    attachment_pages: bool,
    post_format_base: Vec<u8>,
    category_base: Vec<u8>,
    tag_base: Vec<u8>,
    theme_supports_post_formats: bool,
}

#[derive(Default)]
struct InitialPostTypesCache(std::sync::RwLock<Vec<(InitialPostTypesKey, PostTypeState)>>);

fn has_registration_hooks(ctx: &Ctx) -> bool {
    ctx.hooks.observes_filter("all")
        || ctx.hooks.observes_filter("register_post_type_args")
        || ctx.hooks.observes_filter("registered_post_type")
        || ctx.hooks.observes_filter("register_taxonomy_args")
        || ctx.hooks.observes_filter("registered_taxonomy")
        || ctx.hooks.observes_filter("post_type_labels_post")
        || ctx.hooks.observes_filter("post_type_labels_page")
        || ctx.hooks.observes_filter("taxonomy_labels_category")
        || ctx.hooks.observes_filter("taxonomy_labels_post_tag")
}

/// Run `f` with the request's post type registry. The registry is taken out
/// of the request while `f` runs (hooks fired inside see a fresh core one).
pub(crate) fn with_post_types<R>(
    ctx: &mut Ctx,
    f: impl FnOnce(&mut Ctx, &mut PostTypeState) -> R,
) -> R {
    let taken = ctx.hooks.state().get_mut::<PostTypes>().0.take();
    let mut state = match taken {
        Some(state) => state,
        None => {
            let admin = wprs_feeds::FeedContext::is_admin(ctx);
            let permalink = wprs_options::get(ctx, "permalink_structure", None)
                .map(|v| v.to_string_bytes())
                .unwrap_or_default();
            let attachment_pages = wprs_options::get(ctx, "wp_attachment_pages_enabled", None)
                .is_ok_and(|v| v.to_string_bytes() == b"1");
            // create_initial_taxonomies() as it last ran: again at `init`.
            let option = |ctx: &mut Ctx, name: &str| {
                wprs_options::get(ctx, name, None)
                    .map(|v| v.to_string_bytes())
                    .unwrap_or_default()
            };
            let post_format_base =
                wprs_hooks::apply_filters(ctx, "post_format_rewrite_base", text("type"), &[])
                    .to_string_bytes();
            let category_base = option(ctx, "category_base");
            let tag_base = option(ctx, "tag_base");
            let theme_supports_post_formats =
                wprs_theme::theme_info::current_theme_supports(ctx, "post-formats")
                    .unwrap_or(false);
            let cacheable = !has_registration_hooks(ctx);
            let cache_key = cacheable.then(|| InitialPostTypesKey {
                admin,
                permalink: permalink.clone(),
                attachment_pages,
                post_format_base: post_format_base.clone(),
                category_base: category_base.clone(),
                tag_base: tag_base.clone(),
                theme_supports_post_formats,
            });
            let cached = cache_key.as_ref().and_then(|key| {
                let cache = ctx.shared_state.get_or_init(InitialPostTypesCache::default);
                let guard = cache.0.read().ok()?;
                guard
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, st)| st.clone())
            });
            if let Some(st) = cached {
                st
            } else {
                let mut state = PostTypeState::new(admin, &permalink);
                let env = wprs_model::taxonomy_api::InitialTaxonomyEnv {
                    init_done: true,
                    post_format_base,
                    category_base,
                    tag_base,
                    using_index_permalinks: permalink.starts_with(b"/index.php"),
                    theme_supports_post_formats,
                    is_admin: admin,
                    permalink_structure: permalink,
                };
                state.taxonomies = wprs_model::taxonomy_api::TaxonomyRegistry::new();
                wprs_model::taxonomy_api::create_initial_taxonomies(
                    ctx,
                    &mut state.taxonomies,
                    &env,
                );
                create_initial_post_types(ctx, &mut state, attachment_pages);
                if let Some(key) = cache_key {
                    let cache = ctx.shared_state.get_or_init(InitialPostTypesCache::default);
                    if let Ok(mut guard) = cache.0.write() {
                        if let Some((_, slot)) = guard.iter_mut().find(|(k, _)| k == &key) {
                            *slot = state.clone();
                        } else {
                            if guard.len() >= 8 {
                                guard.remove(0);
                            }
                            guard.push((key, state.clone()));
                        }
                    }
                }
                state
            }
        }
    };
    let result = f(ctx, &mut state);
    ctx.hooks.state().get_mut::<PostTypes>().0 = Some(state);
    result
}

/// The request's post status registry (`$wp_post_statuses`).
#[derive(Default)]
struct PostStatuses(Option<wprs_model::post_api::PostStatusRegistry>);

/// Plugin-registered post statuses and the flags `WP_Query` reads, after
/// the core ones (interned: their names live as long as the core table).
#[derive(Default)]
struct PluginStatuses(Vec<&'static wprs_model::registry::PostStatus>);

/// `register_post_status( $post_status, $args )`.
pub(crate) fn host_register_post_status(ctx: &mut Ctx, post_status: &str, args: &Value) -> Value {
    let mut registry = ctx
        .hooks
        .state()
        .get_mut::<PostStatuses>()
        .0
        .take()
        .unwrap_or_else(wprs_model::post_api::PostStatusRegistry::initial);
    let object = wprs_model::post_api::register_post_status(
        ctx,
        &mut registry,
        post_status.as_bytes(),
        args,
    );
    ctx.hooks.state().get_mut::<PostStatuses>().0 = Some(registry);
    let flag = |name: &str| {
        object
            .get(&Key::from_bytes(name.as_bytes().to_vec()))
            .is_some_and(Value::to_bool)
    };
    let status = wprs_model::registry::PostStatus {
        name: intern(post_status),
        public: flag("public"),
        protected: flag("protected"),
        private: flag("private"),
        internal: flag("internal"),
        exclude_from_search: flag("exclude_from_search"),
        show_in_admin_all_list: flag("show_in_admin_all_list"),
    };
    let interned = intern_status(status);
    let plugin = &mut ctx.hooks.state().get_mut::<PluginStatuses>().0;
    plugin.retain(|s| s.name != post_status);
    if wprs_model::registry::post_status(post_status.as_bytes()).is_none() {
        plugin.push(interned);
    }
    Value::Object {
        class: "stdClass".to_owned(),
        properties: object,
    }
}

/// `QueryContext::registered_post_statuses`.
pub(crate) fn registered_post_statuses(
    ctx: &mut Ctx,
) -> Vec<&'static wprs_model::registry::PostStatus> {
    ctx.hooks.state().get_mut::<PluginStatuses>().0.clone()
}

/// `QueryContext::registered_post_types`: the non-builtin registered types.
pub(crate) fn registered_post_types(ctx: &mut Ctx) -> Vec<&'static wprs_model::registry::PostType> {
    if ctx.hooks.state().get::<PostTypes>().is_none() {
        // No plugin registered a type: only the core table.
        return Vec::new();
    }
    with_post_types(ctx, |_, state| {
        state
            .types
            .iter()
            .filter(|object| {
                !object
                    .props
                    .get(&Key::from_bytes(b"_builtin".to_vec()))
                    .is_some_and(Value::to_bool)
            })
            .map(|object| {
                let prop = |key: &str| object.props.get(&Key::from_bytes(key.as_bytes().to_vec()));
                let flag = |key: &str| prop(key).is_some_and(Value::to_bool);
                let query_var = match prop("query_var") {
                    Some(Value::String(var)) if !var.is_empty() => {
                        Some(intern(&String::from_utf8_lossy(var)))
                    }
                    _ => None,
                };
                intern_type(wprs_model::registry::PostType {
                    name: intern(&String::from_utf8_lossy(&object.name)),
                    public: flag("public"),
                    publicly_queryable: flag("publicly_queryable"),
                    exclude_from_search: flag("exclude_from_search"),
                    hierarchical: flag("hierarchical"),
                    query_var,
                    has_archive: flag("has_archive"),
                    builtin: false,
                })
            })
            .collect()
    })
}

/// A name that lives as long as the core tables (bounded by the names
/// plugins register).
fn intern(name: &str) -> &'static str {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static NAMES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut names = NAMES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(found) = names.get(name) {
        return found;
    }
    let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.insert(leaked);
    leaked
}

fn intern_status(
    status: wprs_model::registry::PostStatus,
) -> &'static wprs_model::registry::PostStatus {
    use std::sync::{Mutex, OnceLock};
    static STATUSES: OnceLock<Mutex<Vec<&'static wprs_model::registry::PostStatus>>> =
        OnceLock::new();
    let mut all = STATUSES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(found) = all.iter().find(|s| ***s == status) {
        return found;
    }
    let leaked: &'static wprs_model::registry::PostStatus = Box::leak(Box::new(status));
    all.push(leaked);
    leaked
}

fn intern_type(ty: wprs_model::registry::PostType) -> &'static wprs_model::registry::PostType {
    use std::sync::{Mutex, OnceLock};
    static TYPES: OnceLock<Mutex<Vec<&'static wprs_model::registry::PostType>>> = OnceLock::new();
    let mut all = TYPES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(found) = all.iter().find(|t| ***t == ty) {
        return found;
    }
    let leaked: &'static wprs_model::registry::PostType = Box::leak(Box::new(ty));
    all.push(leaked);
    leaked
}

/// `RestContext::registered_post_type`: a non-builtin registered type.
pub(crate) fn registered_post_type(
    ctx: &mut Ctx,
    name: &[u8],
) -> Option<wprs_rest::RegisteredPostType> {
    with_post_types(ctx, |_, state| {
        let object = state.types.get(name)?;
        let prop = |key: &str| object.props.get(&Key::from_bytes(key.as_bytes().to_vec()));
        if prop("_builtin").is_some_and(Value::to_bool) {
            return None;
        }
        let supports = match state.supports.features.get(&Key::from_bytes(name.to_vec())) {
            Some(Value::Array(features)) => features
                .iter()
                .map(|(key, _)| String::from_utf8_lossy(&key_bytes(key)).into_owned())
                .collect(),
            _ => Vec::new(),
        };
        let taxonomies = wprs_model::taxonomy_api::get_object_taxonomies(
            &state.taxonomies,
            &Value::String(name.to_vec()),
            b"names",
        )
        .iter()
        .map(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
        .collect();
        Some(wprs_rest::RegisteredPostType {
            name: String::from_utf8_lossy(name).into_owned(),
            hierarchical: prop("hierarchical").is_some_and(Value::to_bool),
            viewable: prop("publicly_queryable").is_some_and(Value::to_bool),
            supports,
            taxonomies,
        })
    })
}

fn key_bytes(key: &Key) -> Vec<u8> {
    match key {
        Key::Int(i) => i.to_string().into_bytes(),
        Key::String(s) => s.clone(),
    }
}

/// `register_post_type( $post_type, $args )`.
pub(crate) fn host_register_post_type(ctx: &mut Ctx, post_type: &str, args: &Value) -> Value {
    with_post_types(ctx, |ctx, state| {
        match register_post_type(ctx, state, post_type.as_bytes(), args) {
            Ok(object) => object.to_value(),
            Err(error) => wp_error(error.code, error.message),
        }
    })
}

/// `register_taxonomy( $taxonomy, $object_type, $args )`.
pub(crate) fn host_register_taxonomy(
    ctx: &mut Ctx,
    taxonomy: &str,
    object_type: &Value,
    args: &Value,
) -> Value {
    with_post_types(ctx, |ctx, state| {
        let admin = state.is_admin;
        let permalink = state.permalink_structure.clone();
        match wprs_model::taxonomy_api::register_taxonomy(
            ctx,
            &mut state.taxonomies,
            taxonomy.as_bytes(),
            object_type,
            args,
            admin,
            &permalink,
        ) {
            Ok(object) => object.to_value(),
            Err(error) => wp_error(error.code, error.message),
        }
    })
}

fn array_args(args: &Value) -> PhpArray {
    match args {
        Value::Array(args) => args.clone(),
        // wp_filter_object_list() reads `(array) $args`; a string query
        // string is not parsed by get_post_types().
        _ => PhpArray::new(),
    }
}

/// `post_type_exists( $post_type )`.
pub(crate) fn host_post_type_exists(ctx: &mut Ctx, post_type: &str) -> bool {
    with_post_types(ctx, |_, state| state.exists(post_type.as_bytes()))
}

/// `get_post_type_object( $post_type )`.
pub(crate) fn host_get_post_type_object(ctx: &mut Ctx, post_type: &str) -> Option<Value> {
    with_post_types(ctx, |_, state| {
        state
            .types
            .get(post_type.as_bytes())
            .map(|object| object.to_value())
    })
}

/// `get_post_types( $args, $output, $operator )`.
pub(crate) fn host_get_post_types(
    ctx: &mut Ctx,
    args: &Value,
    output: &str,
    operator: &str,
) -> Value {
    with_post_types(ctx, |_, state| {
        let mut list = PhpArray::new();
        for object in state.types.iter() {
            list.insert(Key::from_bytes(object.name.clone()), object.to_value());
        }
        let field = if output == "names" {
            text("name")
        } else {
            Value::Bool(false)
        };
        Value::Array(wprs_php::functions_php::wp_filter_object_list(
            &Value::Array(list),
            &array_args(args),
            operator.as_bytes(),
            &field,
        ))
    })
}

/// `taxonomy_exists( $taxonomy )`.
pub(crate) fn host_taxonomy_exists(ctx: &mut Ctx, taxonomy: &str) -> bool {
    with_post_types(ctx, |_, state| {
        wprs_model::taxonomy_api::taxonomy_exists(&state.taxonomies, &text(taxonomy))
    })
}

/// `get_taxonomy( $taxonomy )`.
pub(crate) fn host_get_taxonomy(ctx: &mut Ctx, taxonomy: &str) -> Option<Value> {
    with_post_types(ctx, |_, state| {
        state
            .taxonomies
            .get(taxonomy.as_bytes())
            .map(|object| object.to_value())
    })
}

/// `get_taxonomies( $args, $output, $operator )`.
pub(crate) fn host_get_taxonomies(
    ctx: &mut Ctx,
    args: &Value,
    output: &str,
    operator: &str,
) -> Value {
    with_post_types(ctx, |_, state| {
        Value::Array(wprs_model::taxonomy_api::get_taxonomies(
            &state.taxonomies,
            &array_args(args),
            output.as_bytes(),
            operator.as_bytes(),
        ))
    })
}

/// `get_queried_object()` / `get_queried_object_id()`: the global
/// `$wp_query`'s, null and 0 while no main query ran (REST, admin-ajax).
/// A post type archive's `WP_Post_Type` is not modelled by the query port
/// yet and reads as null.
pub(crate) fn host_get_queried_object(ctx: &mut Ctx) -> (Value, i64) {
    use wprs_query::wp_query::QueriedObject;
    let Some(query) = ctx.feed.wp_query.clone() else {
        return (Value::Null, 0);
    };
    let (object, id) = match wprs_query::wp_query::get_queried_object(ctx, &query) {
        Ok(found) => found,
        Err(error) => {
            unported(ctx, format!("get_queried_object: {error:?}"));
            return (Value::Null, 0);
        }
    };
    let value = match object {
        Some(QueriedObject::Post(row)) => wprs_query::post_functions::wp_post_value(&row),
        Some(QueriedObject::Term(row)) => {
            let mut properties = PhpArray::new();
            for (name, value) in &row {
                properties.insert(
                    Key::from_bytes(name.as_bytes().to_vec()),
                    match (name.as_str(), value) {
                        // WP_Term casts its integer fields.
                        (
                            "term_id" | "term_taxonomy_id" | "parent" | "count" | "term_group",
                            Some(v),
                        ) => Value::Int(Value::String(v.clone()).to_int()),
                        (_, Some(v)) => Value::String(v.clone()),
                        (_, None) => Value::Null,
                    },
                );
            }
            properties.insert(Key::from_bytes(b"filter".to_vec()), text("raw"));
            Value::Object {
                class: "WP_Term".to_owned(),
                properties,
            }
        }
        Some(QueriedObject::User(user_id)) => {
            match wprs_auth::capabilities::get_userdata(ctx, &Value::Int(user_id)) {
                Ok(Some(user)) => wprs_auth::capabilities::user_object(&user),
                _ => Value::Null,
            }
        }
        None => Value::Null,
    };
    (value, id)
}

/// A `WP_Error( $code, $message )` object.
pub(crate) fn wp_error(code: &str, message: &str) -> Value {
    let mut messages = PhpArray::new();
    messages.insert(Key::Int(0), text(message));
    let mut errors = PhpArray::new();
    errors.insert(
        Key::from_bytes(code.as_bytes().to_vec()),
        Value::Array(messages),
    );
    let mut properties = PhpArray::new();
    properties.insert(Key::from_bytes(b"errors".to_vec()), Value::Array(errors));
    properties.insert(
        Key::from_bytes(b"error_data".to_vec()),
        Value::Array(PhpArray::new()),
    );
    properties.insert(
        Key::from_bytes(b"additional_data".to_vec()),
        Value::Array(PhpArray::new()),
    );
    Value::Object {
        class: "WP_Error".to_owned(),
        properties,
    }
}

/// `get_post( $post_id )`.
pub(crate) fn host_get_post(ctx: &mut Ctx, post_id: i64) -> Option<Value> {
    if post_id <= 0 {
        return None;
    }
    match wprs_query::cache::get_post(ctx, post_id) {
        Ok(row) => row.map(|row| wprs_query::post_functions::wp_post_value(&row)),
        Err(error) => {
            unported(ctx, format!("get_post: {error:?}"));
            None
        }
    }
}

/// `get_posts( $args )`.
pub(crate) fn host_get_posts(ctx: &mut Ctx, args: &Value) -> Value {
    match wprs_query::post_functions::get_posts(ctx, args) {
        Ok(rows) => {
            let mut list = PhpArray::new();
            for (index, row) in rows.iter().enumerate() {
                list.insert(
                    Key::Int(index as i64),
                    wprs_query::post_functions::wp_post_value(row),
                );
            }
            Value::Array(list)
        }
        Err(error) => {
            unported(ctx, format!("get_posts: {error:?}"));
            Value::Array(PhpArray::new())
        }
    }
}

fn save_error(message: &str, wp_error: bool) -> Value {
    if !wp_error {
        return Value::Int(0);
    }
    let code = match message {
        "Invalid post ID." => "invalid_post",
        "Content, title, and excerpt are empty." => "empty_content",
        _ => "db_insert_error",
    };
    self::wp_error(code, message)
}

/// `wp_insert_post( $postarr, $wp_error, $fire_after_hooks )` and
/// `wp_update_post()` (`update_only`). `$postarr` arrives slashed, as PHP
/// callers pass it; core's port takes the unslashed fields.
pub(crate) fn host_save_post(
    ctx: &mut Ctx,
    postarr: &Value,
    wp_error: bool,
    fire_after_hooks: bool,
    update_only: bool,
) -> Value {
    let name = if update_only {
        "wp_update_post"
    } else {
        "wp_insert_post"
    };
    if !fire_after_hooks {
        unported(ctx, format!("{name} with fire_after_hooks false"));
        return save_error("", wp_error);
    }
    let postarr = match postarr {
        Value::Object { properties, .. } => Value::Array(properties.clone()),
        Value::Array(_) => wprs_formatting::deep::wp_unslash(postarr.clone()),
        _ => Value::Array(PhpArray::new()),
    };
    let Value::Array(postarr) = postarr else {
        return save_error("", wp_error);
    };
    match wprs_rest::wp_save_post_array(ctx, &postarr, update_only) {
        Ok(Ok(id)) => Value::Int(id),
        Ok(Err(message)) => save_error(message, wp_error),
        Err(error) => {
            unported(ctx, format!("{name}: {error}"));
            save_error("", wp_error)
        }
    }
}

/// `wp_delete_post( $post_id, $force_delete )`.
pub(crate) fn host_wp_delete_post(ctx: &mut Ctx, post_id: i64, force: bool) -> Value {
    let Some(post) = host_get_post(ctx, post_id) else {
        return Value::Bool(false);
    };
    match wprs_rest::wp_delete_post(ctx, post_id, force) {
        Ok(true) => post,
        Ok(false) => Value::Bool(false),
        Err(error) => {
            unported(ctx, format!("wp_delete_post: {error}"));
            Value::Bool(false)
        }
    }
}

/// `wp_trash_post( $post_id )` and `wp_untrash_post( $post_id )`.
pub(crate) fn host_trash_post(ctx: &mut Ctx, post_id: i64, untrash: bool) -> Value {
    let result = if untrash {
        wprs_rest::wp_untrash_post_api(ctx, post_id)
    } else {
        wprs_rest::wp_trash_post_api(ctx, post_id)
    };
    result.unwrap_or_else(|error| {
        let name = if untrash {
            "wp_untrash_post"
        } else {
            "wp_trash_post"
        };
        unported(ctx, format!("{name}: {error}"));
        Value::Bool(false)
    })
}

fn meta_type(meta_type: &str) -> Option<wprs_model::meta::MetaType> {
    use wprs_model::meta::MetaType;
    Some(match meta_type {
        "post" => MetaType::Post,
        "term" => MetaType::Term,
        "user" => MetaType::User,
        "comment" => MetaType::Comment,
        _ => return None,
    })
}

/// `get_metadata()` / `get_metadata_raw()` (`raw`).
pub(crate) fn host_get_metadata(
    ctx: &mut Ctx,
    ty: &str,
    object_id: i64,
    key: &str,
    single: bool,
    raw: bool,
) -> Value {
    let result = if raw {
        wprs_query::meta::get_metadata_raw(ctx, ty, object_id, key, single)
    } else {
        wprs_query::meta::get_metadata(ctx, ty, object_id, key, single)
    };
    result.unwrap_or_else(|error| {
        unported(ctx, format!("get_metadata: {error:?}"));
        Value::Bool(false)
    })
}

/// `metadata_exists()`.
pub(crate) fn host_metadata_exists(ctx: &mut Ctx, ty: &str, object_id: i64, key: &str) -> bool {
    wprs_query::meta::metadata_exists(ctx, ty, object_id, key).unwrap_or_else(|error| {
        unported(ctx, format!("metadata_exists: {error:?}"));
        false
    })
}

fn unslash_key(key: &str) -> Vec<u8> {
    wprs_formatting::deep::wp_unslash(text(key)).to_string_bytes()
}

/// `add_metadata()`: the meta ID or false.
pub(crate) fn host_add_metadata(
    ctx: &mut Ctx,
    ty: &str,
    object_id: i64,
    key: &str,
    value: &Value,
    unique: bool,
) -> Value {
    let (Some(mt), Ok(id)) = (meta_type(ty), u64::try_from(object_id)) else {
        return Value::Bool(false);
    };
    let value = wprs_formatting::deep::wp_unslash(value.clone());
    match wprs_model::meta::add(ctx, mt, id, &unslash_key(key), value, unique) {
        Ok(Some(meta_id)) => Value::Int(meta_id as i64),
        Ok(None) => Value::Bool(false),
        Err(error) => {
            unported(ctx, format!("add_metadata: {error}"));
            Value::Bool(false)
        }
    }
}

/// `update_metadata()`: a new meta ID, true, or false.
pub(crate) fn host_update_metadata(
    ctx: &mut Ctx,
    ty: &str,
    object_id: i64,
    key: &str,
    value: &Value,
    prev_value: &Value,
) -> Value {
    let (Some(mt), Ok(id)) = (meta_type(ty), u64::try_from(object_id)) else {
        return Value::Bool(false);
    };
    let value = wprs_formatting::deep::wp_unslash(value.clone());
    let prev_value = wprs_formatting::deep::wp_unslash(prev_value.clone());
    match wprs_model::meta::update_value_prev(ctx, mt, id, &unslash_key(key), value, &prev_value) {
        Ok(result) => result,
        Err(error) => {
            unported(ctx, format!("update_metadata: {error}"));
            Value::Bool(false)
        }
    }
}

/// `delete_metadata()`.
pub(crate) fn host_delete_metadata(
    ctx: &mut Ctx,
    ty: &str,
    object_id: i64,
    key: &str,
    value: &Value,
    delete_all: bool,
) -> bool {
    let Some(mt) = meta_type(ty) else {
        return false;
    };
    let id = u64::try_from(object_id).unwrap_or(0);
    let value = wprs_formatting::deep::wp_unslash(value.clone());
    match wprs_model::meta::delete_metadata(ctx, mt, id, &unslash_key(key), value, delete_all) {
        Ok(deleted) => deleted,
        Err(error) => {
            unported(ctx, format!("delete_metadata: {error}"));
            false
        }
    }
}
