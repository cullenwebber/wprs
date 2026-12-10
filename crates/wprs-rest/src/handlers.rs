//! The callbacks of the ported REST route handlers.
//!
//! Each endpoint module lists its own handlers in a `handlers()` function, the
//! way each WordPress controller registers its own routes in
//! `register_routes()`. Adding or porting a handler touches only that module.
//! [`all`] lists each module once; a new module adds one line there.
//!
//! The route table itself ([`crate::routes::ROUTES`]) is generated from the
//! reference installation and decides which routes exist (`rest_no_route`).
//! A registered route without a ported handler raises Unsupported.
//!
//! The permission callbacks are listed the same way, in each module's
//! `permissions()`, separately from the handlers: rest_send_allow_header asks
//! the permission callback of every method a route registers, including
//! methods whose handler is not ported yet.
//!
//! A logged-in request reaches only routes with at least one handler
//! registered by [`Handler::new`]. A handler ported for logged-out requests
//! only is registered by [`Handler::logged_out`], so a logged-in request to
//! its route still raises Unsupported.
//!
//! The argument checks WP_REST_Request::has_valid_params makes after the
//! generic collection parameters (required arguments, validate_callbacks)
//! are listed in each module's `validators()`. They run before the
//! permission callback, and also for a batch request's validation pass.
//!
//! Write arguments a handler validates itself, which the generic parameter
//! validation of a write must skip, are listed in [`HANDLER_VALIDATED_ARGS`].

use crate::media_writes::{Multipart, UploadedFile};
use crate::{
    Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc, list, params,
    text,
};
use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};
use wprs_php::{PhpArray, Value};

/// WP_REST_Server::READABLE.
pub(crate) const READABLE: &[&str] = &["GET"];
/// WP_REST_Server::CREATABLE.
pub(crate) const CREATABLE: &[&str] = &["POST"];
/// WP_REST_Server::EDITABLE.
pub(crate) const EDITABLE: &[&str] = &["POST", "PUT", "PATCH"];
/// WP_REST_Server::DELETABLE.
pub(crate) const DELETABLE: &[&str] = &["DELETE"];

/// What a handler callback receives besides the context: the request as
/// WP_REST_Request carries it after validation and the permission check.
pub(crate) struct Call<'a> {
    /// A HEAD request matched this route through its GET handler.
    pub head: bool,
    /// The matched route pattern, as registered.
    pub route: &'static str,
    pub matched: &'a Matched,
    /// The validated and sanitized query parameters.
    pub query: &'a params::Query,
    /// The raw request arguments (query string and body parameters).
    pub args: &'a PhpArray,
    /// The parsed multipart/form-data body, when the request had one.
    pub multipart: Option<&'a Multipart>,
    /// Every uploaded file field ( $_FILES ).
    pub files: &'a [(Vec<u8>, UploadedFile)],
}

pub(crate) type Callback<C> = fn(&mut C, &Call<'_>) -> Outcome;

/// One endpoint of a route: its methods and its callback.
pub(crate) struct Handler<C> {
    pub route: &'static str,
    pub methods: &'static [&'static str],
    pub callback: Callback<C>,
    /// Whether the callback is ported for logged-in users too.
    pub logged_in: bool,
}

impl<C> Handler<C> {
    /// A handler ported for logged-in and logged-out requests.
    pub(crate) fn new(
        route: &'static str,
        methods: &'static [&'static str],
        callback: Callback<C>,
    ) -> Self {
        Handler {
            route,
            methods,
            callback,
            logged_in: true,
        }
    }

    /// A handler ported for logged-out requests only.
    #[allow(dead_code)]
    pub(crate) fn logged_out(
        route: &'static str,
        methods: &'static [&'static str],
        callback: Callback<C>,
    ) -> Self {
        Handler {
            logged_in: false,
            ..Handler::new(route, methods, callback)
        }
    }
}

/// What a permission callback receives: the request as the
/// permission_callback sees it, before the handler runs.
pub(crate) struct Check<'a> {
    /// The matched route pattern, as registered.
    pub route: &'static str,
    /// The effective dispatched HTTP method of the current request.
    pub request_method: &'a str,
    /// True when evaluated only to populate the `Allow` response header.
    pub for_allow_header: bool,
    pub matched: &'a Matched,
    /// The validated and sanitized query parameters.
    pub query: &'a params::Query,
    /// The raw request arguments (query string and body parameters).
    pub args: &'a PhpArray,
    /// The type of the uploaded file, for the media create check.
    pub upload_type: Option<&'a [u8]>,
}

/// A permission callback's verdict: allowed, or the WP_Error it returns.
pub(crate) type Verdict = Result<Result<(), RestErrorResponse>, RestError>;

pub(crate) type PermissionCallback<C> = fn(&mut C, &Check<'_>) -> Verdict;

/// One endpoint's permission_callback.
pub(crate) struct Permission<C> {
    pub route: &'static str,
    pub methods: &'static [&'static str],
    pub callback: PermissionCallback<C>,
}

impl<C> Permission<C> {
    pub(crate) fn new(
        route: &'static str,
        methods: &'static [&'static str],
        callback: PermissionCallback<C>,
    ) -> Self {
        Permission {
            route,
            methods,
            callback,
        }
    }
}

/// What an argument check receives: the request before the permission
/// check.
pub(crate) struct Validate<'a> {
    /// The matched route pattern, as registered.
    pub route: &'static str,
    pub method: &'a str,
    /// The validated and sanitized query parameters.
    pub query: &'a params::Query,
    /// The raw request arguments (query string and body parameters).
    pub args: &'a PhpArray,
    /// Every uploaded file field ( $_FILES ).
    pub files: &'a [(Vec<u8>, UploadedFile)],
}

/// The error response of a failed check, or `None` when the arguments pass.
pub(crate) type ValidateCallback<C> =
    fn(&mut C, &Validate<'_>) -> Result<Option<RestResponse>, RestError>;

/// One endpoint's argument check.
pub(crate) struct Validator<C> {
    pub route: &'static str,
    pub methods: &'static [&'static str],
    pub callback: ValidateCallback<C>,
}

impl<C> Validator<C> {
    pub(crate) fn new(
        route: &'static str,
        methods: &'static [&'static str],
        callback: ValidateCallback<C>,
    ) -> Self {
        Validator {
            route,
            methods,
            callback,
        }
    }
}

/// WP_REST_Request::has_valid_params: the rest_missing_callback_param error
/// for required arguments the request lacks.
pub(crate) fn missing_params_response(names: &[&str]) -> RestResponse {
    let mut response = RestResponse::new(assoc(vec![
        ("code", text(b"rest_missing_callback_param")),
        (
            "message",
            text(format!("Missing parameter(s): {}", names.join(", ")).as_bytes()),
        ),
        (
            "data",
            assoc(vec![
                ("status", Value::Int(400)),
                (
                    "params",
                    list(names.iter().map(|m| text(m.as_bytes())).collect()),
                ),
            ]),
        ),
    ]));
    response.status = 400;
    response
}

/// Every module's handlers. Order does not matter: a route and method pair
/// has at most one handler.
fn all<C: RestContext + 'static>() -> Vec<Handler<C>> {
    [
        crate::abilities::handlers(),
        crate::application_passwords::handlers(),
        crate::batch::handlers(),
        crate::block_patterns::handlers(),
        crate::block_renderer::handlers(),
        crate::block_types::handlers(),
        crate::comment_writes::handlers(),
        crate::comments::handlers(),
        crate::discovery::handlers(),
        crate::entity_actions::handlers(),
        crate::entity_fields::handlers(),
        crate::font_families::handlers(),
        crate::gated::handlers(),
        crate::global_styles::handlers(),
        crate::icons::handlers(),
        crate::index::handlers(),
        crate::media_edit::handlers(),
        crate::media_sideload::handlers(),
        crate::media_writes::handlers(),
        crate::menu_items::handlers(),
        crate::navigation_fallback::handlers(),
        crate::oembed::handlers(),
        crate::plugins::handlers(),
        crate::post_deletes::handlers(),
        crate::post_save::handlers(),
        crate::posts::handlers(),
        crate::registries::handlers(),
        crate::revisions::handlers(),
        crate::search::handlers(),
        crate::settings::handlers(),
        crate::sidebars::handlers(),
        crate::site_health::handlers(),
        crate::templates::handlers(),
        crate::term_writes::handlers(),
        crate::terms::handlers(),
        crate::themes::handlers(),
        crate::url_details::handlers(),
        crate::block_directory::handlers(),
        crate::edit_site_export::handlers(),
        crate::pattern_directory::handlers(),
        crate::users::handlers(),
        crate::view_config::handlers(),
        crate::widget_types::handlers(),
        crate::widget_writes::handlers(),
        crate::widgets::handlers(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

struct HandlerTables<C> {
    by_route_method: HashMap<(&'static str, &'static str), Callback<C>>,
    logged_in_routes: HashSet<&'static str>,
}

fn handler_tables_for<C: RestContext + 'static>() -> Arc<HandlerTables<C>> {
    static GLOBAL: OnceLock<RwLock<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>> = OnceLock::new();
    let tid = TypeId::of::<C>();
    let global = GLOBAL.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some(existing) = global.read().expect("rest handler table lock").get(&tid) {
        return Arc::clone(existing)
            .downcast::<HandlerTables<C>>()
            .expect("rest handler table type");
    }
    let entries = all::<C>();
    let mut by_route_method = HashMap::with_capacity(entries.len() * 2);
    let mut logged_in_routes = HashSet::with_capacity(entries.len());
    for h in entries {
        if h.logged_in {
            logged_in_routes.insert(h.route);
        }
        for &m in h.methods {
            let prev = by_route_method.insert((h.route, m), h.callback);
            debug_assert!(prev.is_none(), "two REST handlers for {m} {}", h.route);
        }
    }
    let arc = Arc::new(HandlerTables {
        by_route_method,
        logged_in_routes,
    });
    let erased: Arc<dyn Any + Send + Sync> = Arc::clone(&arc) as Arc<dyn Any + Send + Sync>;
    global
        .write()
        .expect("rest handler table lock")
        .entry(tid)
        .or_insert(erased);
    arc
}

fn with_handler_tables<C: RestContext + 'static, R>(f: impl FnOnce(&HandlerTables<C>) -> R) -> R {
    thread_local! {
        static TLS: RefCell<Option<(TypeId, Arc<dyn Any + Send + Sync>)>> = const { RefCell::new(None) };
    }
    let tid = TypeId::of::<C>();
    TLS.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some((cached_tid, ref erased)) = *guard
            && cached_tid == tid
        {
            return f(erased
                .downcast_ref::<HandlerTables<C>>()
                .expect("rest handler table type"));
        }
        let arc = handler_tables_for::<C>();
        let result = f(&arc);
        *guard = Some((tid, arc as Arc<dyn Any + Send + Sync>));
        result
    })
}

/// The ported callback for `method` on `route`, if any.
pub(crate) fn find<C: RestContext + 'static>(route: &str, method: &str) -> Option<Callback<C>> {
    with_handler_tables::<C, _>(|tables| tables.by_route_method.get(&(route, method)).copied())
}

/// Whether a logged-in request may reach `route`: some handler of the route
/// is ported for logged-in users.
pub(crate) fn logged_in_ported<C: RestContext + 'static>(route: &str) -> bool {
    with_handler_tables::<C, _>(|tables| tables.logged_in_routes.contains(route))
}

/// Every module's permission callbacks. Order does not matter: a route and
/// method pair has at most one.
fn all_permissions<C: RestContext>() -> Vec<Permission<C>> {
    [
        crate::abilities::permissions(),
        crate::application_passwords::permissions(),
        crate::batch::permissions(),
        crate::block_patterns::permissions(),
        crate::block_renderer::permissions(),
        crate::block_types::permissions(),
        crate::comment_writes::permissions(),
        crate::comments::permissions(),
        crate::discovery::permissions(),
        crate::entity_actions::permissions(),
        crate::entity_fields::permissions(),
        crate::font_families::permissions(),
        crate::gated::permissions(),
        crate::global_styles::permissions(),
        crate::icons::permissions(),
        crate::media_edit::permissions(),
        crate::media_sideload::permissions(),
        crate::media_writes::permissions(),
        crate::menu_items::permissions(),
        crate::navigation_fallback::permissions(),
        crate::oembed::permissions(),
        crate::plugins::permissions(),
        crate::post_deletes::permissions(),
        crate::post_save::permissions(),
        crate::posts::permissions(),
        crate::registries::permissions(),
        crate::revisions::permissions(),
        crate::search::permissions(),
        crate::settings::permissions(),
        crate::sidebars::permissions(),
        crate::site_health::permissions(),
        crate::templates::permissions(),
        crate::term_writes::permissions(),
        crate::terms::permissions(),
        crate::themes::permissions(),
        crate::url_details::permissions(),
        crate::users::permissions(),
        crate::view_config::permissions(),
        crate::widget_types::permissions(),
        crate::widgets::permissions(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The ported permission callback for `method` on `route`, if any.
pub(crate) fn find_permission<C: RestContext>(
    route: &str,
    method: &str,
) -> Option<PermissionCallback<C>> {
    type Table<C> = HashMap<(&'static str, &'static str), PermissionCallback<C>>;

    fn table_for<C: RestContext>() -> Arc<Table<C>> {
        static GLOBAL: OnceLock<RwLock<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>> =
            OnceLock::new();
        let tid = TypeId::of::<C>();
        let global = GLOBAL.get_or_init(|| RwLock::new(HashMap::new()));
        if let Some(existing) = global.read().expect("rest perm table lock").get(&tid) {
            return Arc::clone(existing)
                .downcast::<Table<C>>()
                .expect("rest perm table type");
        }
        let entries = all_permissions::<C>();
        let mut map: Table<C> = HashMap::with_capacity(entries.len() * 2);
        for p in entries {
            for &m in p.methods {
                let prev = map.insert((p.route, m), p.callback);
                debug_assert!(
                    prev.is_none(),
                    "two REST permission callbacks for {m} {}",
                    p.route
                );
            }
        }
        let arc = Arc::new(map);
        let erased: Arc<dyn Any + Send + Sync> = Arc::clone(&arc) as Arc<dyn Any + Send + Sync>;
        global
            .write()
            .expect("rest perm table lock")
            .entry(tid)
            .or_insert(erased);
        arc
    }

    thread_local! {
        static TLS: RefCell<Option<(TypeId, Arc<dyn Any + Send + Sync>)>> = const { RefCell::new(None) };
    }
    let tid = TypeId::of::<C>();
    TLS.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some((cached_tid, ref erased)) = *guard
            && cached_tid == tid
        {
            return erased
                .downcast_ref::<Table<C>>()
                .expect("rest perm table type")
                .get(&(route, method))
                .copied();
        }
        let arc = table_for::<C>();
        let result = arc.get(&(route, method)).copied();
        *guard = Some((tid, arc as Arc<dyn Any + Send + Sync>));
        result
    })
}

/// Every module's argument checks. Order does not matter: a route and method
/// pair has at most one.
fn all_validators<C: RestContext>() -> Vec<Validator<C>> {
    [
        crate::application_passwords::validators(),
        crate::batch::validators(),
        crate::entity_actions::validators(),
        crate::entity_fields::validators(),
        crate::font_families::validators(),
        crate::media_sideload::validators(),
        crate::media_writes::validators(),
        crate::menu_items::validators(),
        crate::oembed::validators(),
        crate::posts::validators(),
        crate::templates::validators(),
        crate::term_writes::validators(),
        crate::url_details::validators(),
        crate::users::validators(),
        crate::view_config::validators(),
        crate::widget_writes::validators(),
        crate::sidebars::validators(),
        crate::settings::validators(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The argument check for `method` on `route`, if any.
pub(crate) fn find_validator<C: RestContext>(
    route: &str,
    method: &str,
) -> Option<ValidateCallback<C>> {
    type Table<C> = HashMap<(&'static str, &'static str), ValidateCallback<C>>;

    fn table_for<C: RestContext>() -> Arc<Table<C>> {
        static GLOBAL: OnceLock<RwLock<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>> =
            OnceLock::new();
        let tid = TypeId::of::<C>();
        let global = GLOBAL.get_or_init(|| RwLock::new(HashMap::new()));
        if let Some(existing) = global.read().expect("rest validator table lock").get(&tid) {
            return Arc::clone(existing)
                .downcast::<Table<C>>()
                .expect("rest validator table type");
        }
        let entries = all_validators::<C>();
        let mut map: Table<C> = HashMap::with_capacity(entries.len() * 2);
        for v in entries {
            for &m in v.methods {
                let prev = map.insert((v.route, m), v.callback);
                debug_assert!(
                    prev.is_none(),
                    "two REST argument checks for {m} {}",
                    v.route
                );
            }
        }
        let arc = Arc::new(map);
        let erased: Arc<dyn Any + Send + Sync> = Arc::clone(&arc) as Arc<dyn Any + Send + Sync>;
        global
            .write()
            .expect("rest validator table lock")
            .entry(tid)
            .or_insert(erased);
        arc
    }

    thread_local! {
        static TLS: RefCell<Option<(TypeId, Arc<dyn Any + Send + Sync>)>> = const { RefCell::new(None) };
    }
    let tid = TypeId::of::<C>();
    TLS.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some((cached_tid, ref erased)) = *guard
            && cached_tid == tid
        {
            return erased
                .downcast_ref::<Table<C>>()
                .expect("rest validator table type")
                .get(&(route, method))
                .copied();
        }
        let arc = table_for::<C>();
        let result = arc.get(&(route, method)).copied();
        *guard = Some((tid, arc as Arc<dyn Any + Send + Sync>));
        result
    })
}

/// Write arguments validated by their handlers rather than by the generic
/// parameter validation: (route prefix, names). The empty prefix matches
/// every route.
const HANDLER_VALIDATED_ARGS: &[(&str, &[&str])] = &[
    ("", &crate::post_save::HANDLER_VALIDATED_ARGS),
    (
        "/wp/v2/comments",
        &crate::comment_writes::HANDLER_VALIDATED_ARGS,
    ),
    (crate::widget_writes::COLLECTION, &["sidebar"]),
    (
        crate::menu_items::COLLECTION,
        &crate::menu_items::HANDLER_VALIDATED_ARGS,
    ),
];

/// The arguments the generic parameter validation of `method` on `route`
/// leaves to the handler: none for GET.
pub(crate) fn handler_validated_args(
    route: &str,
    method: &str,
) -> impl Iterator<Item = &'static str> {
    HANDLER_VALIDATED_ARGS
        .iter()
        .filter(move |(prefix, _)| method != "GET" && route.starts_with(prefix))
        .flat_map(|(_, names)| names.iter().copied())
}
