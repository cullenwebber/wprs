#![forbid(unsafe_code)]
//! WP_REST_Server front controller (rest-api.php::rest_api_loaded and
//! class-wp-rest-server.php::serve_request/dispatch) for anonymous GET
//! requests on plain permalinks, plus the ported wp/v2 endpoints.
//!
//! Scope: the request may carry only the `rest_route` query parameter.
//! JSONP, envelopes, embedding, `_fields`, method overrides, CORS origins,
//! authenticated users and callbacks on object-valued REST filters are not
//! ported and raise [`RestError::Unsupported`] before any output is produced.
//! Routes that are registered by core but not ported also raise Unsupported,
//! so an unported endpoint is never reported as `rest_no_route`.
#[path = "endpoints/wp_rest_application_passwords_controller.rs"]
mod application_passwords;
pub mod auth_cookies;
#[path = "wp_rest_server/batch.rs"]
mod batch;
#[path = "endpoints/wp_rest_block_patterns_controller.rs"]
mod block_patterns;
#[path = "endpoints/wp_rest_block_renderer_controller.rs"]
mod block_renderer;
#[path = "endpoints/wp_rest_block_types_controller.rs"]
mod block_types;
pub mod class_wp_abilities_registry;
pub mod class_wp_ability_compat;
#[path = "comment/delete.rs"]
mod comment_deletes;
pub use comment_deletes::{
    delete_or_trash_comment, force_delete_comment, set_comment_status, spam_comment, trash_comment,
    unspam_comment, untrash_comment, update_comment_count,
};
#[path = "comment/note_meta.rs"]
mod comment_note_meta;
#[path = "endpoints/wp_rest_comments_controller/write.rs"]
mod comment_writes;
#[path = "endpoints/wp_rest_comments_controller/read.rs"]
mod comments;
#[path = "wp_rest_controller.rs"]
pub mod controller;
pub mod cron;
pub mod meta_fields;
pub mod post_formats;
#[path = "post/meta.rs"]
pub mod post_meta;
#[path = "wp_rest_request/core.rs"]
pub mod request;
pub mod response;
pub mod rest_hooks;
#[path = "rest_api/helpers.rs"]
pub mod rest_misc;
#[path = "revision/api.rs"]
pub mod revisions_api;
#[path = "rest_api/schema.rs"]
pub mod schema;
#[path = "wp_rest_server/registry.rs"]
pub mod server_registry;
pub mod user_counts;
pub use cron::wp_cron;
pub use cron::{
    clear_hook as cron_clear_hook, scheduled_events as cron_scheduled_events,
    wp_schedule_update_user_counts,
};
mod abilities;
#[path = "default_filters.rs"]
mod cron_core_hooks;
mod discovery;
#[path = "endpoints/wp_rest_entity_actions_controller.rs"]
mod entity_actions;
#[path = "endpoints/wp_rest_entity_fields_controller.rs"]
mod entity_fields;
mod font_families;
mod gated;
#[path = "endpoints/wp_rest_global_styles_controller.rs"]
mod global_styles;
mod handlers;
mod icons;
pub mod icons_api;
pub use global_styles::get_or_create_user_global_styles_post_id;
#[path = "wp_rest_server/index.rs"]
mod index;
pub use post_deletes::{
    wp_delete_post, wp_delete_post_for_ajax, wp_delete_post_unforced,
    wp_delete_post_unforced_check, wp_trash_post, wp_trash_post_api, wp_untrash_post,
    wp_untrash_post_api,
};
pub use post_save::{
    gmt_from_date, set_post_format, update_term_count, wp_insert_draft_page, wp_save_post_array,
    wp_save_post_fields, wp_set_object_terms, wp_unique_post_slug, wp_unique_post_slug_value,
    wp_update_post_fields,
};
pub use post_writes::KsesFiltersRemoved;
pub use users_delete::wp_delete_user;
pub mod json;
#[path = "endpoints/wp_rest_attachments_controller/read.rs"]
mod media;
#[path = "endpoints/wp_rest_attachments_controller/edit.rs"]
mod media_edit;
#[path = "endpoints/wp_rest_attachments_controller/sideload.rs"]
mod media_sideload;
#[path = "endpoints/wp_rest_attachments_controller/upload.rs"]
pub mod media_writes;
#[path = "endpoints/wp_rest_menu_items_controller.rs"]
mod menu_items;
pub use menu_items::{nav_menu_item_menu, save_nav_menu_item_move, wp_update_nav_menu_item};
pub mod navigation_fallback;
#[path = "taxonomy.rs"]
mod object_terms;
pub use object_terms::{
    ObjectTerm, term_exists, wp_delete_object_term_relationships, wp_remove_object_terms,
    wp_set_object_terms_mixed,
};
pub mod oembed;
#[path = "rest_api/options.rs"]
mod options;
mod params;
#[path = "endpoints/wp_rest_plugins_controller.rs"]
mod plugins;
#[path = "post/api_writes.rs"]
pub mod post_api_writes;
mod post_deletes;
#[path = "endpoints/wp_rest_posts_controller/save.rs"]
mod post_save;
#[path = "revision/post_updated.rs"]
mod post_updates;
mod post_writes;
#[path = "endpoints/wp_rest_posts_controller/read.rs"]
mod posts;
pub mod posts_tax_media;
#[path = "query.rs"]
pub mod query_api;
pub mod registries;
mod revisions;
pub mod routes;
mod search;
pub mod search_controller;
#[path = "endpoints/wp_rest_settings_controller.rs"]
mod settings;
#[path = "endpoints/wp_rest_sidebars_controller/read.rs"]
mod sidebars;
#[path = "endpoints/wp_rest_sidebars_controller/controller.rs"]
pub mod sidebars_controller;
#[path = "user/api.rs"]
pub mod user_api;
pub use sidebars::{registered_sidebars, retrieve_widgets};
#[path = "endpoints/wp_rest_site_health_controller.rs"]
mod site_health;
#[path = "post/site_terms.rs"]
mod site_terms;
#[path = "endpoints/wp_rest_templates_controller.rs"]
mod templates;
mod term_writes;
mod widget_media;
#[path = "endpoints/wp_rest_widget_types_controller/read.rs"]
mod widget_types;
#[path = "endpoints/wp_rest_widget_types_controller/controller.rs"]
pub mod widget_types_controller;
mod widget_update;
pub use widget_update::{
    factory_has as widget_factory_has, factory_update as widget_factory_update,
};
#[path = "endpoints/wp_rest_widgets_controller/write.rs"]
mod widget_writes;
#[path = "endpoints/wp_rest_widgets_controller/read.rs"]
mod widgets;
#[path = "endpoints/wp_rest_widgets_controller/controller.rs"]
pub mod widgets_controller;
pub use term_writes::wp_get_nav_menu_object_id;
pub use term_writes::{
    Deleted, TermError, TermUpdate, clean_term_cache, delete_menu_item_post, wp_delete_nav_menu,
    wp_delete_term, wp_insert_term, wp_insert_term_suspended, wp_update_nav_menu_name,
    wp_update_term,
};
pub mod abilities_controllers;
pub mod ability_categories;
#[path = "endpoints/wp_rest_attachments_controller/controller.rs"]
pub mod attachments_controller;
#[path = "endpoints/wp_rest_block_directory_controller.rs"]
mod block_directory;
pub mod block_patterns_controller;
#[path = "endpoints/wp_rest_edit_site_export_controller.rs"]
pub mod edit_site_export;
pub mod font_collections_controller;
pub mod icons_controllers;
pub mod navigation_fallback_controller;
#[path = "endpoints/wp_rest_pattern_directory_controller.rs"]
pub mod pattern_directory;
pub mod taxonomy_controllers;
#[path = "endpoints/wp_rest_terms_controller/read.rs"]
mod terms;
#[path = "endpoints/wp_rest_themes_controller.rs"]
pub mod themes;
mod type_objects;
pub use type_objects::{PostTypeObject, TaxonomyObject, post_type_object, taxonomy_object};
pub mod url;
mod url_details;
pub mod url_details_controller;
#[path = "user/requests.rs"]
pub mod user_requests;
pub use user_requests::{
    REQUEST_TYPES, UserRequest, get_user_request, mark_user_request_admin_notified,
    mark_user_request_user_notified, user_request_admin_notified, user_request_user_notified,
    wp_create_user_request, wp_delete_user_request, wp_generate_user_request_key,
    wp_personal_data_cleanup_requests, wp_privacy_account_request_confirmed,
    wp_privacy_completed_request,
};
#[path = "endpoints/wp_rest_users_controller/read.rs"]
mod users;
#[path = "endpoints/wp_rest_users_controller/create.rs"]
mod users_create;
#[path = "endpoints/wp_rest_users_controller/delete.rs"]
mod users_delete;
#[path = "endpoints/wp_rest_users_controller/update.rs"]
mod users_update;
#[path = "endpoints/wp_rest_view_config_controller.rs"]
mod view_config;
pub mod view_config_controller;

use indexmap::IndexMap;
use std::fmt;
use wprs_feeds::{FeedContext, FeedError, Response};
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestError {
    Unsupported(String),
    Database,
}
impl fmt::Display for RestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(part) => write!(f, "REST behavior is not implemented: {part}"),
            Self::Database => f.write_str("REST database operation failed"),
        }
    }
}
impl std::error::Error for RestError {}
pub(crate) fn unsupported<T>(part: impl Into<String>) -> Result<T, RestError> {
    Err(RestError::Unsupported(part.into()))
}
impl From<FeedError> for RestError {
    fn from(error: FeedError) -> Self {
        match error {
            FeedError::Database => Self::Database,
            FeedError::Unsupported(part) => Self::Unsupported(part),
        }
    }
}
impl From<wprs_query::QueryError> for RestError {
    fn from(error: wprs_query::QueryError) -> Self {
        match error {
            wprs_query::QueryError::Database => Self::Database,
            other => Self::Unsupported(other.to_string()),
        }
    }
}
impl From<wprs_options::OptionError> for RestError {
    fn from(error: wprs_options::OptionError) -> Self {
        Self::Unsupported(error.to_string())
    }
}
impl From<wprs_php::pcre::PcreError> for RestError {
    fn from(error: wprs_php::pcre::PcreError) -> Self {
        Self::Unsupported(error.to_string())
    }
}

/// The registration facts of a plugin-registered post type that the post
/// write paths read (`get_post_type_object()` and `post_type_supports()`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RegisteredPostType {
    pub name: String,
    pub hierarchical: bool,
    /// is_post_type_viewable().
    pub viewable: bool,
    /// The `$_wp_post_type_features` keys.
    pub supports: Vec<String>,
    /// get_object_taxonomies( $post_type ).
    pub taxonomies: Vec<String>,
}

pub trait RestContext:
    FeedContext
    + wprs_theme::ThemeContext
    + wprs_auth::cookie::AuthContext
    + wprs_auth::cookie::SessionStore
    + wprs_auth::capabilities::CapabilityContext
    + wprs_model::RowContext
    + wprs_model::user::UserContext
    + wprs_mail::MailContext
    + wprs_http_client::HttpContext
    + wprs_options::OptionsWriteContext
{
    /// wp_set_current_user.
    fn set_current_user(&mut self, user_id: u64);
    /// A post type a plugin registered this request (`register_post_type`),
    /// for the post write paths; None for core types and unknown names.
    fn registered_post_type(&mut self, _name: &[u8]) -> Option<RegisteredPostType> {
        None
    }
    /// get_http_origin(): the request's Origin header, if any.
    fn http_origin(&self) -> Option<Vec<u8>>;
    /// `$_SERVER['HTTP_X_HTTP_METHOD_OVERRIDE']`, if sent.
    fn method_override(&self) -> Option<Vec<u8>>;
    /// `$_SERVER['REQUEST_METHOD']`.
    fn request_method(&self) -> &str;
    /// `$_COOKIE[$name]`.
    fn cookie(&self, name: &[u8]) -> Option<&[u8]>;
    /// The names of all request cookies.
    fn cookie_names(&self) -> Vec<&[u8]>;
    /// `$_SERVER['HTTP_X_WP_NONCE']`.
    fn wp_nonce_header(&self) -> Option<&[u8]>;
    /// Whether the request carries an Authorization header.
    fn has_authorization(&self) -> bool;
    /// Whether the incoming request arrived over HTTPS (`is_ssl()`).
    fn is_ssl(&self) -> bool {
        false
    }
    fn request_body(&self) -> (&[u8], Option<&[u8]>) {
        (&[], None)
    }
    /// `$_SERVER['REMOTE_ADDR']`.
    fn remote_addr(&self) -> Option<Vec<u8>> {
        None
    }
    /// A request header by lower-case name (`$_SERVER['HTTP_*']`).
    fn request_header(&self, _name: &str) -> Option<Vec<u8>> {
        None
    }
    /// WP_CONTENT_DIR . '/uploads', where uploads are written.
    fn uploads_basedir(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Called after a media file (original or generated size) is written under
    /// `uploads_basedir`, allowing remote object storage (S3/R2/Vercel Blob) to mirror it.
    fn on_upload_written(&self, _abs_path: &std::path::Path, _data: &[u8]) {}
    /// Called after a media file is deleted under `uploads_basedir`, allowing remote
    /// object storage (S3/R2/Vercel Blob) to delete the corresponding object.
    fn on_upload_deleted(&self, _abs_path: &std::path::Path) {}
    /// Whether an active security policy blocks unauthenticated `/wp/v2/users` reads.
    fn block_rest_user_enum(&self) -> bool {
        false
    }
    /// Whether an active security policy disables WordPress Application Passwords.
    fn disable_application_passwords(&self) -> bool {
        false
    }
    /// If the client IP is currently locked out by the active security policy,
    /// record the blocked attempt and return remaining lockout minutes.
    fn auth_check_lockout(&self, _username: &str, _kind: &str) -> Option<u64> {
        None
    }
    /// Record a failed authentication attempt for the current client IP.
    fn auth_record_failure(&self, _username: &str, _kind: &str) {}
    /// Clear tracked failed authentication attempts for the current client IP.
    fn auth_clear_failures(&self) {}
    /// A configured EMPTY_TRASH_DAYS/WP_POST_REVISIONS-style constant whose
    /// write behaviour is not ported; writes refuse while one is set.
    fn unported_write_constant(&self) -> Option<&'static str> {
        None
    }
    /// WP_Site_Health::get_test_{check}() for the REST test routes.
    fn site_health_test(&mut self, check: &str) -> Result<serde_json::Value, String> {
        Err(format!("the Site Health {check} test"))
    }
    /// WP_Debug_Data::get_sizes() shaped as the directory-sizes route returns
    /// it; Err(sizes) when the total is not available.
    fn site_health_sizes(
        &mut self,
    ) -> Result<Result<serde_json::Value, serde_json::Value>, String> {
        Err("Site Health directory sizes".into())
    }
    /// WP_Site_Health::wp_cron_scheduled_check() for the
    /// `wp_site_health_scheduled_check` cron hook.
    fn site_health_scheduled_check(&mut self, run: bool) -> Result<(), String> {
        let _ = run;
        Err("the wp_site_health_scheduled_check cron event".into())
    }
    /// generic_ping(), the outbound update-service callback on do_all_pings.
    fn generic_ping(&mut self) -> Result<(), String> {
        Err("the generic_ping cron callback".into())
    }
    /// l10n.php::get_available_languages() (WP_LANG_DIR `.mo` files).
    fn available_languages(&mut self) -> Result<Vec<Vec<u8>>, String> {
        Err("get_available_languages".into())
    }
    /// Whether this server has compiled-in Rust plugins.
    fn has_compiled_plugins(&self) -> bool {
        false
    }
    /// Dynamic Gutenberg block types registered by active compiled-in plugins: `(name, title)`.
    fn plugin_dynamic_blocks(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    /// Routes registered by active compiled-in plugins (`register_rest_pattern_route`).
    /// `None` falls through to the core route table.
    fn plugin_rest_dispatch(
        &mut self,
        _route: &[u8],
        _method: &str,
        _get: &PhpArray,
    ) -> Result<Option<PluginRestResponse>, RestError> {
        Ok(None)
    }
    /// Extra top-level JSON fields registered by active compiled-in plugins
    /// (`register_rest_field`) for `/wp/v2/posts` & `/wp/v2/pages`.
    fn plugin_rest_post_fields(
        &mut self,
        _post_id: i64,
        _post_type: &str,
    ) -> Result<Vec<(String, Value)>, RestError> {
        Ok(Vec::new())
    }
    /// Extra top-level JSON fields registered by active compiled-in plugins
    /// (`register_rest_field('type', ...)`) for `/wp/v2/types`.
    fn plugin_rest_type_fields(
        &mut self,
        _post_type: &str,
        _edit: bool,
    ) -> Result<Vec<(String, Value)>, RestError> {
        Ok(Vec::new())
    }
    /// Persist extra top-level JSON fields submitted on `POST`/`PUT`/`PATCH`
    /// to `/wp/v2/posts` & `/wp/v2/pages` for active compiled-in plugins.
    fn plugin_rest_update_post_fields(
        &mut self,
        _post_id: i64,
        _post_type: &str,
        _args: &PhpArray,
    ) -> Result<(), RestError> {
        Ok(())
    }
    /// The comment write of WP_REST_Comments_Controller::create_item:
    /// wp_allow_comment( $comment, true ), then
    /// wp_insert_comment( wp_filter_comment( wp_slash( $comment ) ) ).
    fn insert_rest_comment(&mut self, _comment: &NewRestComment) -> Result<CommentInsert, String> {
        Err("REST comment creation".into())
    }
    /// wp_update_comment( wp_slash( $prepared_args ), true ) for the
    /// controller's update_item: Ok(false) when no comment was found.
    fn update_rest_comment(&mut self, _update: &RestCommentUpdate) -> Result<bool, String> {
        Err("REST comment updates".into())
    }
    /// wp_set_comment_status()'s 'approve' case adds
    /// wp_new_comment_notify_postauthor to the wp_set_comment_status action
    /// for the rest of the request. Called before the write with the status
    /// being set (`approving` for 'approve'/'1'): records the add_action and
    /// refuses what the callback could not do. Default: mail is unavailable.
    fn comment_status_notify_check(
        &mut self,
        _comment_id: i64,
        _status: &[u8],
        approving: bool,
    ) -> Result<(), String> {
        if approving {
            Err("approving comments (post author notification mail)".into())
        } else {
            Ok(())
        }
    }
    /// do_action( 'wp_set_comment_status', $comment_id, $status ) with the
    /// callback above when it was added.
    fn comment_status_set(&mut self, _comment_id: i64) -> Result<(), String> {
        Ok(())
    }
    /// do_action( 'rest_insert_comment', $comment, $request, $creating )
    /// core callbacks (wp_new_comment_via_rest_notify_postauthor).
    fn rest_insert_comment(&mut self, _comment_id: i64, _creating: bool) -> Result<(), String> {
        Ok(())
    }
}

/// update_item's prepared arguments (unslashed); `comment_author_IP` and
/// the user agent come from the request in the binary.
#[derive(Debug, Clone, Default)]
pub struct RestCommentUpdate {
    pub id: i64,
    pub content: Option<Vec<u8>>,
    pub author: Option<Vec<u8>>,
    pub email: Option<Vec<u8>>,
    pub url: Option<Vec<u8>>,
    pub user_id: Option<i64>,
    pub parent: Option<i64>,
    /// comment_post_ID (only the new post's comment count is updated).
    pub post_id: Option<i64>,
    /// comment_date (wp_update_comment recomputes the GMT date from it).
    pub date: Option<Vec<u8>>,
    /// A moderator's `author_ip` (else REMOTE_ADDR or 127.0.0.1).
    pub ip: Option<Vec<u8>>,
    /// The sanitized `author_user_agent` (else the User-Agent header).
    pub agent: Option<Vec<u8>>,
}

/// A REST comment ready for wp_allow_comment (unslashed values).
#[derive(Debug, Clone, Default)]
pub struct NewRestComment {
    pub post_id: i64,
    pub parent: i64,
    pub user_id: i64,
    pub author: Vec<u8>,
    pub email: Vec<u8>,
    pub url: Vec<u8>,
    pub content: Vec<u8>,
    pub agent: Vec<u8>,
    /// A moderator's `author_ip` (else REMOTE_ADDR or 127.0.0.1).
    pub ip: Option<Vec<u8>>,
    /// comment_type 'note': approved without wp_allow_comment.
    pub note: bool,
    /// comment_date when the request set one (else the current local time).
    pub date: Option<Vec<u8>>,
    pub date_gmt: Vec<u8>,
}

/// The outcome of insert_rest_comment.
#[derive(Debug, Clone)]
pub enum CommentInsert {
    Inserted(i64),
    /// wp_allow_comment's WP_Error: code and (filtered) message.
    Refused {
        code: &'static str,
        message: Vec<u8>,
    },
}

pub(crate) fn text(bytes: &[u8]) -> Value {
    Value::String(bytes.to_vec())
}
pub(crate) fn assoc(pairs: Vec<(&str, Value)>) -> Value {
    let mut array = PhpArray::new();
    for (key, value) in pairs {
        array.insert(Key::from_bytes(key.as_bytes().to_vec()), value);
    }
    Value::Array(array)
}
pub(crate) fn list(items: Vec<Value>) -> Value {
    let mut array = PhpArray::new();
    for (i, item) in items.into_iter().enumerate() {
        array.insert(Key::Int(i as i64), item);
    }
    Value::Array(array)
}
pub(crate) fn string_of(value: Value, what: &str) -> Result<Vec<u8>, RestError> {
    match value {
        Value::String(s) => Ok(s),
        _ => unsupported(format!("non-string {what}")),
    }
}
/// Object-valued filters (WP_REST_Response, WP_REST_Request, WP_User, ...)
/// run only their core defaults natively; extra callbacks are not ported.
pub(crate) fn require_unhooked<C: RestContext>(ctx: &mut C, name: &str) -> Result<(), RestError> {
    if ctx.hooks().has(name, None, None).to_bool() {
        return unsupported(format!("callbacks on the {name} filter"));
    }
    Ok(())
}

/// A WP_REST_Response's links: rel => [(href, attributes)].
pub(crate) type Links = IndexMap<String, Vec<(Vec<u8>, Vec<(String, Value)>)>>;

pub(crate) fn add_link(
    links: &mut Links,
    rel: &str,
    href: Vec<u8>,
    attributes: Vec<(String, Value)>,
) {
    links
        .entry(rel.to_string())
        .or_default()
        .push((href, attributes));
}

/// A response produced by a compiled-in plugin REST route.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginRestResponse {
    pub status: u16,
    pub data: Value,
    pub headers: Vec<(String, String)>,
}

/// WP_REST_Response state carried through dispatch.
pub(crate) struct RestResponse {
    pub status: u16,
    /// WP_REST_Response::header keyed by the given name.
    pub headers: IndexMap<String, String>,
    pub data: Value,
    pub links: Links,
    pub matched_route: Option<usize>,
    pub matched_state: Option<Matched>,
    pub matched_query: Option<params::Query>,
    /// The handler already applied the `_fields` link check itself
    /// (WP_REST_Server::get_index), so every link it added is output.
    pub links_checked: bool,
    /// When set, the endpoint streams raw bytes and exits immediately
    /// (e.g. `WP_REST_Edit_Site_Export_Controller::export` streaming a ZIP),
    /// bypassing `rest_post_dispatch`, JSON serialization, and trailing headers.
    pub raw_body: Option<Vec<u8>>,
}
impl RestResponse {
    pub fn new(data: Value) -> Self {
        Self {
            status: 200,
            headers: IndexMap::new(),
            data,
            links: Links::new(),
            matched_route: None,
            matched_state: None,
            matched_query: None,
            links_checked: false,
            raw_body: None,
        }
    }
    /// WP_REST_Response::header($key, $value, $replace).
    pub fn header(&mut self, key: &str, value: String, replace: bool) {
        match self.headers.get_mut(key) {
            Some(existing) if !replace => {
                existing.push_str(", ");
                existing.push_str(&value);
            }
            _ => {
                self.headers.insert(key.to_string(), value);
            }
        }
    }
    /// WP_REST_Response::link_header.
    pub fn link_header(&mut self, rel: &str, link: &[u8], attributes: &[(&str, &str)]) {
        let mut header = format!("<{}>; rel=\"{}\"", String::from_utf8_lossy(link), rel);
        for (key, value) in attributes {
            header.push_str(&format!("; {key}={value}"));
        }
        self.header("Link", header, false);
    }
}

/// A WP_Error converted by WP_REST_Server::error_to_response.
pub(crate) struct RestErrorResponse {
    pub code: &'static str,
    pub message: &'static str,
    pub status: u16,
}
impl RestErrorResponse {
    pub fn into_response(self) -> RestResponse {
        let message = self.message;
        self.into_response_with_message(message.as_bytes())
    }

    pub fn into_response_localized<C: RestContext>(self, ctx: &mut C) -> RestResponse {
        let translated = wprs_feeds::i18n::translate(ctx, self.message)
            .unwrap_or_else(|_| self.message.to_owned());
        self.into_response_with_message(translated.as_bytes())
    }

    fn into_response_with_message(self, message: &[u8]) -> RestResponse {
        let mut response = RestResponse::new(assoc(vec![
            ("code", text(self.code.as_bytes())),
            ("message", text(message)),
            (
                "data",
                assoc(vec![("status", Value::Int(i64::from(self.status)))]),
            ),
        ]));
        response.status = self.status;
        response
    }
}
pub(crate) type Outcome = Result<Result<RestResponse, RestErrorResponse>, RestError>;

/// rest_authorization_required_code() for a logged-out request.
pub(crate) const UNAUTHORIZED: u16 = 401;

/// rest_authorization_required_code(): 403 when logged in, 401 otherwise.
pub(crate) fn auth_required_code<C: RestContext>(ctx: &C) -> u16 {
    if wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) != 0 {
        403
    } else {
        401
    }
}

/// current_user_can.
pub(crate) fn can<C: RestContext>(
    ctx: &mut C,
    cap: &[u8],
    args: &[Value],
) -> Result<bool, RestError> {
    wprs_auth::capabilities::current_user_can(ctx, cap, args).map_err(|e| match e {
        wprs_auth::capabilities::CapError::Database => RestError::Database,
        other => RestError::Unsupported(other.to_string()),
    })
}

pub(crate) fn forbidden() -> RestErrorResponse {
    RestErrorResponse {
        code: "rest_forbidden",
        message: "Sorry, you are not allowed to do that.",
        status: UNAUTHORIZED,
    }
}

/// A matched route: the route-table index and its named URL parameters.
pub(crate) struct Matched {
    pub index: usize,
    pub params: Vec<(String, Vec<u8>)>,
}
impl Matched {
    pub fn param(&self, name: &str) -> Option<&[u8]> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_slice())
    }
}

/// Precompiled route entry for fast REST dispatch without per-request PCRE compilation
/// or linear scans across unrelated prefixes.
struct CompiledRouteEntry {
    index: usize,
    methods: &'static [&'static str],
    client_media_only: bool,
    /// Non-empty ASCII lowercase literal prefix before the first regex metacharacter.
    literal_prefix: Vec<u8>,
    /// True when the entire pattern is literal ASCII (no regex metacharacters).
    exact_literal: bool,
    regex: std::sync::Arc<wprs_php::pcre::Regex>,
    named_captures: Vec<(usize, String)>,
}

struct CompiledRouteTable {
    entries: Vec<CompiledRouteEntry>,
    /// Case-insensitive exact route -> route indices in registration order.
    /// Used when an exact literal route matches AND no earlier non-literal route
    /// in `entries` can match that path.
    exact_safe: std::collections::HashMap<Vec<u8>, Vec<usize>>,
}

fn compiled_routes() -> &'static CompiledRouteTable {
    static TABLE: std::sync::OnceLock<CompiledRouteTable> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut entries = Vec::with_capacity(routes::ROUTES.len());
        let mut exact_candidates: std::collections::HashMap<Vec<u8>, Vec<usize>> =
            std::collections::HashMap::new();
        for (index, &(pattern, methods)) in routes::ROUTES.iter().enumerate() {
            let client_media_only = routes::CLIENT_MEDIA_ROUTES.contains(&pattern);
            let regex = wprs_php::pcre::compile(format!("@^{pattern}$@i").as_bytes())
                .expect("pinned REST route regex");
            let named_captures = regex
                .capture_names()
                .iter()
                .enumerate()
                .filter_map(|(i, n)| n.as_ref().map(|name| (i, name.clone())))
                .collect();
            let meta_pos = pattern.bytes().position(|b| {
                matches!(
                    b,
                    b'(' | b'[' | b'\\' | b'.' | b'*' | b'+' | b'?' | b'^' | b'$' | b'|' | b'{'
                )
            });
            let exact_literal = meta_pos.is_none() && pattern.is_ascii();
            let literal_prefix = pattern[..meta_pos.unwrap_or(pattern.len())]
                .to_ascii_lowercase()
                .into_bytes();
            if exact_literal {
                exact_candidates
                    .entry(literal_prefix.clone())
                    .or_default()
                    .push(index);
            }
            entries.push(CompiledRouteEntry {
                index,
                methods,
                client_media_only,
                literal_prefix,
                exact_literal,
                regex,
                named_captures,
            });
        }
        // Only put a literal route in `exact_safe` if NO earlier dynamic route
        // matches that exact literal path (preserving exact first-match semantics).
        let mut exact_safe = std::collections::HashMap::with_capacity(exact_candidates.len());
        for (lit, indices) in exact_candidates {
            let first_idx = indices[0];
            let shadowed = entries[..first_idx]
                .iter()
                .any(|e| !e.exact_literal && e.regex.captures(&lit).ok().flatten().is_some());
            if !shadowed {
                exact_safe.insert(lit, indices);
            }
        }
        CompiledRouteTable {
            entries,
            exact_safe,
        }
    })
}

/// WP_REST_Server::match_request_to_handler: the first route whose pattern
/// matches and that has a handler for the method.
pub(crate) fn match_route<C: RestContext>(
    ctx: &mut C,
    path: &[u8],
    method: &str,
) -> Result<Option<Matched>, RestError> {
    let client_media = index::client_side_media_processing(ctx)?;
    let table = compiled_routes();
    // Fast O(1) path for exact static ASCII routes (e.g. `/wp/v2/posts`, `/`, `/wp/v2`).
    if path.is_ascii() {
        let lower = path.to_ascii_lowercase();
        if let Some(indices) = table.exact_safe.get(&lower) {
            for &idx in indices {
                let entry = &table.entries[idx];
                if !client_media && entry.client_media_only {
                    continue;
                }
                if method == "*" || entry.methods.contains(&method) {
                    return Ok(Some(Matched {
                        index: entry.index,
                        params: Vec::new(),
                    }));
                }
            }
            // Note: an exact match may still fall through to a later dynamic route
            // if the method did not match; continue scanning after the last checked index.
        }
        for entry in &table.entries {
            if !client_media && entry.client_media_only {
                continue;
            }
            if !lower.starts_with(&entry.literal_prefix) {
                continue;
            }
            if entry.exact_literal {
                if lower.len() != entry.literal_prefix.len() {
                    continue;
                }
                if method != "*" && !entry.methods.contains(&method) {
                    continue;
                }
                return Ok(Some(Matched {
                    index: entry.index,
                    params: Vec::new(),
                }));
            }
            if method != "*" && !entry.methods.contains(&method) {
                continue;
            }
            let captures = entry
                .regex
                .captures(path)
                .map_err(|e| RestError::Unsupported(e.to_string()))?;
            let Some(captures) = captures else { continue };
            let mut params = Vec::with_capacity(entry.named_captures.len());
            for (i, name) in &entry.named_captures {
                if let Some(m) = captures.get(*i) {
                    params.push((name.clone(), m.as_bytes().to_vec()));
                }
            }
            return Ok(Some(Matched {
                index: entry.index,
                params,
            }));
        }
        return Ok(None);
    }
    for entry in &table.entries {
        if !client_media && entry.client_media_only {
            continue;
        }
        if method != "*" && !entry.methods.contains(&method) {
            continue;
        }
        let captures = entry
            .regex
            .captures(path)
            .map_err(|e| RestError::Unsupported(e.to_string()))?;
        let Some(captures) = captures else { continue };
        let mut params = Vec::with_capacity(entry.named_captures.len());
        for (i, name) in &entry.named_captures {
            if let Some(m) = captures.get(*i) {
                params.push((name.clone(), m.as_bytes().to_vec()));
            }
        }
        return Ok(Some(Matched {
            index: entry.index,
            params,
        }));
    }
    Ok(None)
}

/// The permission_callback of each ported route handler, for an anonymous
/// request with only URL parameters (used by dispatch and rest_send_allow_header).
#[allow(clippy::too_many_arguments)]
fn permission<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    method: &str,
    q: &params::Query,
    args: &PhpArray,
    upload_type: Option<&[u8]>,
    for_allow_header: bool,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let route = routes::ROUTES[matched.index].0;
    if method == "GET" && (route == "/" || index::NAMESPACE_ROUTES.contains(&route)) {
        // The index routes register no permission_callback.
        return Ok(Ok(()));
    }
    let Some(callback) = handlers::find_permission::<C>(route, method) else {
        return unsupported(format!("REST route {method} {route}"));
    };
    let check = handlers::Check {
        route,
        request_method: method,
        for_allow_header,
        matched,
        query: q,
        args,
        upload_type,
    };
    callback(ctx, &check)
}

fn anon_no_cap_hooks<C: RestContext>(ctx: &mut C) -> bool {
    wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) == 0
        && !ctx.hooks().observes_filter("all")
        && !ctx.hooks().observes_filter("user_has_cap")
        && !ctx.hooks().observes_filter("map_meta_cap")
}

fn is_anon_readonly_item_route(route: &str) -> bool {
    matches!(
        route,
        r"/wp/v2/posts/(?P<id>[\d]+)"
            | r"/wp/v2/pages/(?P<id>[\d]+)"
            | r"/wp/v2/media/(?P<id>[\d]+)"
            | r"/wp/v2/categories/(?P<id>[\d]+)"
            | r"/wp/v2/tags/(?P<id>[\d]+)"
            | r"/wp/v2/comments/(?P<id>[\d]+)"
            | r"/wp/v2/users/(?P<id>[\d]+)"
    )
}

fn allow_get_hint() -> Value {
    assoc(vec![("allow", list(vec![text(b"GET")]))])
}

fn parse_positive_item_id(suffix: &[u8]) -> Option<i64> {
    if suffix.is_empty() || !suffix.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let id = std::str::from_utf8(suffix).ok()?.parse::<i64>().ok()?;
    (id > 0).then_some(id)
}

fn strip_ascii_prefix_ci<'a>(slice: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    if slice.len() > prefix.len() && slice[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&slice[prefix.len()..])
    } else {
        None
    }
}

fn anon_item_target_hints<C: RestContext>(
    ctx: &mut C,
    route: &[u8],
) -> Result<Option<Value>, RestError> {
    if let Some(id) =
        strip_ascii_prefix_ci(route, b"/wp/v2/posts/").and_then(parse_positive_item_id)
    {
        if let Some(post) = wprs_query::cache::get_post(ctx, id)?
            && wprs_query::wp_query::post_field(&post, "post_type") == Some(b"post")
            && wprs_query::wp_query::post_field(&post, "post_status") == Some(b"publish")
        {
            return Ok(Some(allow_get_hint()));
        }
        return Ok(None);
    }
    if let Some(id) =
        strip_ascii_prefix_ci(route, b"/wp/v2/pages/").and_then(parse_positive_item_id)
    {
        if let Some(post) = wprs_query::cache::get_post(ctx, id)?
            && wprs_query::wp_query::post_field(&post, "post_type") == Some(b"page")
            && wprs_query::wp_query::post_field(&post, "post_status") == Some(b"publish")
        {
            return Ok(Some(allow_get_hint()));
        }
        return Ok(None);
    }
    if let Some(id) =
        strip_ascii_prefix_ci(route, b"/wp/v2/media/").and_then(parse_positive_item_id)
    {
        if let Some(post) = wprs_query::cache::get_post(ctx, id)?
            && wprs_query::wp_query::post_field(&post, "post_type") == Some(b"attachment")
            && wprs_query::wp_query::post_field(&post, "post_status") == Some(b"publish")
        {
            return Ok(Some(allow_get_hint()));
        }
        return Ok(None);
    }
    if let Some(id) =
        strip_ascii_prefix_ci(route, b"/wp/v2/categories/").and_then(parse_positive_item_id)
    {
        if terms::get_term(ctx, &terms::CATEGORY, id)?.is_some() {
            return Ok(Some(allow_get_hint()));
        }
        return Ok(None);
    }
    if let Some(id) = strip_ascii_prefix_ci(route, b"/wp/v2/tags/").and_then(parse_positive_item_id)
    {
        if terms::get_term(ctx, &terms::POST_TAG, id)?.is_some() {
            return Ok(Some(allow_get_hint()));
        }
        return Ok(None);
    }
    Ok(None)
}

/// rest_send_allow_header's method list for a matched route.
pub(crate) fn allowed_methods<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &params::Query,
    args: &PhpArray,
    request_method: &str,
) -> Result<Vec<&'static str>, RestError> {
    let (route, methods) = routes::ROUTES[matched.index];
    // One handler registered for every method: rest_send_allow_header
    // checks its permission_callback once, for the request's own method.
    if route == abilities::RUN {
        let method = methods
            .iter()
            .find(|m| **m == request_method)
            .unwrap_or(&"GET");
        return Ok(
            if permission(ctx, matched, method, q, args, None, true)?.is_ok() {
                methods.to_vec()
            } else {
                Vec::new()
            },
        );
    }
    let dedup = !ctx.hooks().observes_filter("all")
        && !ctx.hooks().observes_filter("user_has_cap")
        && !ctx.hooks().observes_filter("map_meta_cap");
    let skip_anon_writes = dedup
        && wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) == 0
        && is_anon_readonly_item_route(route);
    let mut seen: Vec<(usize, bool)> = Vec::new();
    let mut allowed = Vec::with_capacity(methods.len());
    let check = handlers::Check {
        route,
        request_method,
        for_allow_header: true,
        matched,
        query: q,
        args,
        upload_type: None,
    };
    for method in methods {
        if skip_anon_writes && *method != "GET" {
            continue;
        }
        if *method == "GET" && (route == "/" || index::NAMESPACE_ROUTES.contains(&route)) {
            allowed.push(*method);
            continue;
        }
        let Some(callback) = handlers::find_permission::<C>(route, method) else {
            return unsupported(format!("REST route {method} {route}"));
        };
        if dedup {
            let key = callback as usize;
            if let Some(&(_, ok)) = seen.iter().find(|(k, _)| *k == key) {
                if ok {
                    allowed.push(*method);
                }
                continue;
            }
            let ok = callback(ctx, &check)?.is_ok();
            seen.push((key, ok));
            if ok {
                allowed.push(*method);
            }
        } else if callback(ctx, &check)?.is_ok() {
            allowed.push(*method);
        }
    }
    Ok(allowed)
}

/// WP_REST_Server::get_target_hints_for_link for a self link built by core,
/// with WP_REST_Request::from_url for the request it builds.
pub(crate) fn target_hints<C: RestContext>(
    ctx: &mut C,
    href: &[u8],
) -> Result<Option<Value>, RestError> {
    // parse_url( $url ): the query ends at a fragment.
    let query = href
        .iter()
        .position(|c| *c == b'?')
        .map_or(&[][..], |at| &href[at + 1..]);
    let query = query
        .iter()
        .position(|c| *c == b'#')
        .map_or(query, |at| &query[..at]);
    let mut parsed = if query.is_empty() {
        PhpArray::new()
    } else {
        wprs_php::functions::parse_str(query).unwrap_or_default()
    };
    let has_permalinks = wprs_options::get(ctx, "permalink_structure", None)?.to_bool();
    let api_root = if has_permalinks || ctx.hooks().observes_filter("rest_url") {
        Some(url::rest_url(ctx, b"")?)
    } else {
        None
    };
    let route = if has_permalinks
        && let Some(api_root) = api_root.as_deref()
        && href.starts_with(api_root)
    {
        // Pretty permalinks on, and URL is under the API root.
        let mut root = api_root;
        while let [rest @ .., b'/' | b'\\'] = root {
            root = rest;
        }
        let part = &href[root.len()..];
        // parse_url( $api_url_part, PHP_URL_PATH ) for a path-only string.
        if part.starts_with(b"//") || part.contains(&b':') {
            return unsupported("REST link path with an authority or colon");
        }
        let end = part
            .iter()
            .position(|c| *c == b'?' || *c == b'#')
            .unwrap_or(part.len());
        part[..end].to_vec()
    } else {
        // ?rest_route=... set directly.
        let key = Key::from_bytes(b"rest_route".to_vec());
        match parsed.get(&key) {
            Some(value) if value.to_bool() => {
                let Value::String(route) = value else {
                    return unsupported("non-string rest_route in a REST link");
                };
                let route = route.clone();
                parsed.remove(&key);
                route
            }
            _ => return Ok(None),
        }
    };
    if route.is_empty() || route == b"0" {
        return Ok(None);
    }
    require_unhooked(ctx, "rest_request_from_url")?;
    if parsed.is_empty() && anon_no_cap_hooks(ctx) {
        require_unhooked(ctx, "wp_client_side_media_processing_enabled")?;
        if let Some(hint) = anon_item_target_hints(ctx, &route)? {
            return Ok(Some(hint));
        }
    }
    let Some(matched) = match_route(ctx, &route, "GET")? else {
        return Ok(None);
    };
    // from_url keeps the other query arguments; invalid ones give no hints.
    let Ok(q) = params::validate(
        ctx,
        routes::ROUTES[matched.index].0,
        "GET",
        &parsed,
        &matched,
    )?
    else {
        return Ok(None);
    };
    let allowed = allowed_methods(ctx, &matched, &q, &PhpArray::new(), "GET")?;
    if allowed.is_empty() {
        return Ok(None);
    }
    Ok(Some(assoc(vec![(
        "allow",
        list(allowed.into_iter().map(|m| text(m.as_bytes())).collect()),
    )])))
}

/// WP_REST_Server::get_compact_response_links with the default `wp` curie.
pub(crate) fn compact_links<C: RestContext>(
    ctx: &mut C,
    links: &Links,
) -> Result<Value, RestError> {
    require_unhooked(ctx, "rest_response_link_curies")?;
    let mut data: IndexMap<String, Value> = IndexMap::new();
    for (rel, items) in links {
        let mut out = Vec::new();
        for (href, attributes) in items {
            let mut item: Vec<(&str, Value)> = attributes
                .iter()
                .map(|(k, v)| (k.as_str(), v.clone()))
                .collect();
            item.retain(|(k, _)| *k != "href");
            item.push(("href", text(href)));
            if rel == "self"
                && !attributes.iter().any(|(k, _)| k == "targetHints")
                && let Some(hints) = target_hints(ctx, href)?
            {
                item.push(("targetHints", hints));
            }
            out.push(assoc(item));
        }
        data.insert(rel.clone(), list(out));
    }
    let prefix = "https://api.w.org/";
    let mut used = false;
    let rels: Vec<String> = data.keys().cloned().collect();
    for rel in rels {
        if let Some(name) = rel.strip_prefix(prefix)
            && !name.is_empty()
        {
            let items = data.shift_remove(&rel).expect("present");
            data.insert(format!("wp:{name}"), items);
            used = true;
        }
    }
    if used {
        data.insert(
            "curies".into(),
            list(vec![assoc(vec![
                ("name", text(b"wp")),
                ("href", text(b"https://api.w.org/{rel}")),
                ("templated", Value::Bool(true)),
            ])]),
        );
    }
    let mut array = PhpArray::new();
    for (k, v) in data {
        array.insert(Key::from_bytes(k.into_bytes()), v);
    }
    Ok(Value::Array(array))
}

/// WP_REST_Controller::prepare_response_for_collection.
pub(crate) fn for_collection<C: RestContext>(
    ctx: &mut C,
    response: RestResponse,
) -> Result<Value, RestError> {
    let mut data = match response.data {
        Value::Array(a) => a,
        _ => return unsupported("non-array collection item"),
    };
    if !response.links.is_empty() {
        let links = compact_links(ctx, &response.links)?;
        data.insert(Key::from_bytes(b"_links".to_vec()), links);
    }
    Ok(Value::Array(data))
}

/// The prev/next Link headers every core collection adds:
/// add_query_arg(urlencode_deep($request->get_query_params()), $collection_url).
pub(crate) fn pagination_links<C: RestContext>(
    ctx: &mut C,
    response: &mut RestResponse,
    q: &params::Query,
    route: &[u8],
    page: i64,
    max_pages: i64,
) -> Result<(), RestError> {
    if page <= 1 && max_pages <= page {
        return Ok(());
    }
    let collection = url::rest_url(ctx, route)?;
    let mut encoded: Vec<(Vec<u8>, Value)> = url::urlencode_flat(&q.raw)?
        .iter()
        .map(|(k, v)| {
            let key = match k {
                Key::Int(n) => n.to_string().into_bytes(),
                Key::String(s) => s.clone(),
            };
            (key, v.clone())
        })
        .collect();
    if page > 1 {
        let prev = (page - 1).min(max_pages);
        encoded.push((b"page".to_vec(), Value::Int(prev)));
        let link = url::add_query_arg(ctx, &encoded, &collection)?;
        response.link_header("prev", &link, &[]);
    }
    if max_pages > page {
        encoded.push((b"page".to_vec(), Value::Int(page + 1)));
        let link = url::add_query_arg(ctx, &encoded, &collection)?;
        response.link_header("next", &link, &[]);
    }
    Ok(())
}

/// rest_filter_response_by_context for `context=embed`: keep the listed
/// top-level fields (and, when given, only the listed sub-fields).
pub(crate) fn embed_view(data: Value, keep: &[(&str, &[&str])]) -> Value {
    let Value::Array(array) = data else {
        return data;
    };
    let mut out = PhpArray::new();
    for (key, value) in array.iter() {
        let Key::String(name) = key else { continue };
        let Some((_, sub)) = keep.iter().find(|(k, _)| k.as_bytes() == name.as_slice()) else {
            continue;
        };
        let value = match value {
            Value::Array(inner) if !sub.is_empty() => {
                let mut kept = PhpArray::new();
                for (k, v) in inner.iter() {
                    if matches!(k, Key::String(n) if sub.iter().any(|s| s.as_bytes() == n.as_slice()))
                    {
                        kept.insert(k.clone(), v.clone());
                    }
                }
                Value::Array(kept)
            }
            other => other.clone(),
        };
        out.insert(key.clone(), value);
    }
    Value::Array(out)
}

/// Whether a request is an attachment upload (POST /wp/v2/media) or a
/// sideload (POST /wp/v2/media/{id}/sideload).
fn is_media_upload(route: &[u8], method: &str) -> bool {
    if method != "POST" {
        return false;
    }
    if route.eq_ignore_ascii_case(b"/wp/v2/media") {
        return true;
    }
    let lower = route.to_ascii_lowercase();
    lower
        .strip_prefix(b"/wp/v2/media/")
        .and_then(|rest| rest.strip_suffix(b"/sideload"))
        .is_some_and(|id| !id.is_empty() && id.iter().all(u8::is_ascii_digit))
}

/// Whether a request is a font library write (POST to the font families
/// collection, a font family or its font faces). PHP parses multipart
/// bodies into $_POST/$_FILES for POST requests only.
fn is_font_write(route: &[u8], method: &str) -> bool {
    if method != "POST" {
        return false;
    }
    let lower = route.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix(b"/wp/v2/font-families") else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(b"/").filter(|_| !rest.is_empty()) else {
        return rest.is_empty();
    };
    let id = rest.strip_suffix(b"/font-faces").unwrap_or(rest);
    !id.is_empty() && id.iter().all(u8::is_ascii_digit)
}

fn content_type_is(content_type: Option<&[u8]>, expected: &[u8]) -> bool {
    content_type.is_some_and(|value| {
        value
            .split(|byte| *byte == b';')
            .next()
            .is_some_and(|value| value.trim_ascii().eq_ignore_ascii_case(expected))
    })
}

/// WP_REST_Request::get_params: URL parameters overridden by a JSON body.
/// An upload's multipart fields are body parameters; a raw upload body is
/// not parsed.
fn request_arguments<C: RestContext>(
    ctx: &C,
    route: &[u8],
    method: &str,
    get: &PhpArray,
) -> Result<(PhpArray, Option<media_writes::Multipart>), RestError> {
    let mut arguments = get.clone();
    let (body, content_type) = ctx.request_body();
    if is_media_upload(route, method) && !content_type_is(content_type, b"application/json") {
        if content_type_is(content_type, b"multipart/form-data") {
            let parsed = media_writes::parse_multipart(body, content_type.unwrap_or_default())?;
            for (name, value) in &parsed.fields {
                match media_writes::split_indexed_field(name) {
                    (base, Some(index)) => {
                        let base = Key::from_bytes(base.to_vec());
                        if !matches!(arguments.get(&base), Some(Value::Array(_))) {
                            arguments.insert(base.clone(), Value::Array(PhpArray::new()));
                        }
                        if let Some(Value::Array(items)) = arguments.get_mut(&base) {
                            items.insert(Key::Int(index), Value::String(value.clone()));
                        }
                    }
                    (_, None) => {
                        arguments
                            .insert(Key::from_bytes(name.clone()), Value::String(value.clone()));
                    }
                }
            }
            return Ok((arguments, Some(parsed)));
        }
        if content_type_is(content_type, b"application/x-www-form-urlencoded") {
            return unsupported("form-encoded REST upload bodies");
        }
        return Ok((arguments, None));
    }
    if is_font_write(route, method) && content_type_is(content_type, b"multipart/form-data") {
        // The font library sends its settings (and font face files) as
        // multipart/form-data.
        let parsed =
            media_writes::parse_multipart_files(body, content_type.unwrap_or_default(), b"")?;
        for (name, value) in &parsed.fields {
            if media_writes::split_indexed_field(name).1.is_some() {
                return unsupported("indexed multipart fields on font routes");
            }
            arguments.insert(Key::from_bytes(name.clone()), Value::String(value.clone()));
        }
        return Ok((arguments, Some(parsed)));
    }
    // WP_REST_Request::get_parameter_order puts the JSON body first for
    // every method, GET included, whenever the content type is JSON (the
    // e2e request utils send `GET /wp/v2/navigation` with a JSON body).
    // A form-encoded GET body only fills the POST parameters, which GET
    // never reads; it stays unsupported here.
    if !body.is_empty() {
        if !content_type.is_some_and(|value| {
            value
                .split(|byte| *byte == b';')
                .next()
                .is_some_and(|value| value.trim_ascii().eq_ignore_ascii_case(b"application/json"))
        }) {
            return unsupported("REST bodies outside JSON write requests");
        }
        let body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| RestError::Unsupported("malformed REST JSON body".into()))?;
        if !body.is_object() {
            return unsupported("REST write bodies outside JSON objects");
        }
        let Value::Array(body) = Value::from_json(body) else {
            unreachable!()
        };
        for (key, value) in body.iter() {
            if matches!(key, Key::String(name) if name.starts_with(b"_")) {
                return unsupported("REST server-control arguments in JSON bodies");
            }
            arguments.insert(key.clone(), value.clone());
        }
    }
    Ok((arguments, None))
}

/// WP_REST_Server::dispatch and respond_to_request for ported handlers.
fn dispatch<C: RestContext + 'static>(
    ctx: &mut C,
    route: &[u8],
    method: &str,
    get: &PhpArray,
) -> Result<RestResponse, RestError> {
    let (arguments, multipart) = request_arguments(ctx, route, method, get)?;
    // A GET with a JSON body: get_query_params() (pagination links) still
    // holds the URL parameters alone.
    let query_params = (matches!(method, "GET" | "HEAD") && arguments != *get).then_some(get);
    dispatch_with_query(
        ctx,
        route,
        method,
        &arguments,
        query_params,
        multipart.as_ref(),
        false,
    )?
    .ok_or_else(|| RestError::Unsupported("REST dispatch without a response".into()))
}

/// WP_REST_Server::dispatch for a request whose parameters are already
/// merged. With `validate_only` (the first pass of serve_batch_request_v1),
/// a request that passes has_valid_params and sanitize_params returns None
/// before its permission check.
pub(crate) fn dispatch_request<C: RestContext + 'static>(
    ctx: &mut C,
    route: &[u8],
    method: &str,
    arguments: &PhpArray,
    multipart: Option<&media_writes::Multipart>,
    validate_only: bool,
) -> Result<Option<RestResponse>, RestError> {
    dispatch_with_query(
        ctx,
        route,
        method,
        arguments,
        None,
        multipart,
        validate_only,
    )
}

/// dispatch_request where `query_params` (the URL parameters, when they
/// differ from the merged `arguments`) feed the sanitized `$request`
/// query parameters that collection links read.
fn dispatch_with_query<C: RestContext + 'static>(
    ctx: &mut C,
    route: &[u8],
    method: &str,
    arguments: &PhpArray,
    query_params: Option<&PhpArray>,
    multipart: Option<&media_writes::Multipart>,
    validate_only: bool,
) -> Result<Option<RestResponse>, RestError> {
    let head = method == "HEAD";
    let method = if head { "GET" } else { method };
    let get = arguments;
    for name in [
        "rest_pre_dispatch",
        "rest_request_before_callbacks",
        "rest_dispatch_request",
        "rest_request_after_callbacks",
    ] {
        require_unhooked(ctx, name)?;
    }
    if method == "OPTIONS" {
        return options::handle(ctx, route).map(Some);
    }
    let Some(matched) = match_route(ctx, route, method)? else {
        return Ok(Some(
            RestErrorResponse {
                code: "rest_no_route",
                message: "No route was found matching the URL and request method.",
                status: 404,
            }
            .into_response_localized(ctx),
        ));
    };
    if wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) != 0
        && !handlers::logged_in_ported::<C>(routes::ROUTES[matched.index].0)
    {
        return unsupported(format!(
            "logged-in REST requests to {}",
            routes::ROUTES[matched.index].0
        ));
    }
    // has_valid_params and sanitize_params run before the permission check.
    let route_pattern = routes::ROUTES[matched.index].0;
    let mut query = if method == "GET" {
        match params::validate(ctx, route_pattern, method, get, &matched)? {
            Ok(query) => query,
            Err(mut response) => {
                response.matched_route = Some(matched.index);
                response.matched_state = Some(matched);
                return Ok(Some(response));
            }
        }
    } else {
        let mut validation_args = get.clone();
        if !plugins::is_route(route_pattern) {
            for name in handlers::handler_validated_args(route_pattern, method) {
                validation_args.remove(&Key::from_bytes(name.as_bytes().to_vec()));
            }
        }
        // User writes validate their editable arguments like users/me.
        let creating_user = method == "POST" && route_pattern == "/wp/v2/users";
        let updating_user = matches!(method, "POST" | "PUT" | "PATCH")
            && matches!(
                route_pattern,
                r"/wp/v2/users/(?P<id>[\d]+)" | "/wp/v2/users/me"
            );
        let validation_route = if creating_user || updating_user {
            validation_args.remove(&Key::from_bytes(b"context".to_vec()));
            "/wp/v2/users/me"
        } else {
            route_pattern
        };
        match params::validate(ctx, validation_route, method, &validation_args, &matched)? {
            Ok(query) => query,
            Err(mut response) => {
                response.matched_route = Some(matched.index);
                response.matched_state = Some(matched);
                return Ok(Some(response));
            }
        }
    };
    // sanitize_params sanitizes each parameter type on its own; links read
    // the GET type only.
    let mut url_validated: Option<params::Query> = None;
    if let Some(url) = query_params {
        match params::validate(ctx, routes::ROUTES[matched.index].0, method, url, &matched)? {
            Ok(url_query) => {
                query.raw = url_query.raw.clone();
                url_validated = Some(url_query);
            }
            Err(_) => return unsupported("invalid URL parameters under a GET JSON body"),
        }
    }
    // WP_REST_Request::has_valid_params: required arguments come first.
    if let missing @ [_, ..] = gated::required_args(route_pattern, method)
        && let missing = missing
            .iter()
            .copied()
            .filter(|name| {
                get.get(&Key::from_bytes(name.as_bytes().to_vec()))
                    .is_none()
            })
            .collect::<Vec<_>>()
        && !missing.is_empty()
    {
        let mut response = handlers::missing_params_response(&missing);
        response.matched_route = Some(matched.index);
        response.matched_state = Some(matched);
        return Ok(Some(response));
    }
    if matches!(method, "POST" | "PUT" | "PATCH")
        && matches!(
            route_pattern,
            "/wp/v2/comments" | r"/wp/v2/comments/(?P<id>[\d]+)"
        )
        && let Some(mut response) = comment_note_meta::validate_params(get)
    {
        response.matched_route = Some(matched.index);
        response.matched_state = Some(matched);
        return Ok(Some(response));
    }
    let files: &[(Vec<u8>, media_writes::UploadedFile)] =
        multipart.map_or(&[], |m| m.files.as_slice());
    if let Some(check) = handlers::find_validator::<C>(route_pattern, method) {
        let request = handlers::Validate {
            route: route_pattern,
            method,
            query: &query,
            args: get,
            files,
        };
        if let Some(mut response) = check(ctx, &request)? {
            response.matched_route = Some(matched.index);
            response.matched_state = Some(matched);
            if method == "GET" {
                response.matched_query = Some(url_validated.unwrap_or(query));
            }
            return Ok(Some(response));
        }
    }
    if validate_only {
        return Ok(None);
    }
    let upload_type = multipart
        .and_then(|m| m.file.as_ref())
        .map(|f| f.mime.clone());
    let allowed = permission(
        ctx,
        &matched,
        method,
        &query,
        get,
        upload_type.as_deref(),
        false,
    )?;
    let outcome: Outcome = match allowed {
        Err(error) => Ok(Err(error)),
        Ok(()) => {
            let route = routes::ROUTES[matched.index].0;
            if method != "GET"
                && route != block_renderer::ROUTE
                && let Some(name) = ctx.unported_write_constant()
            {
                return unsupported(format!("REST writes with {name} configured"));
            }
            match handlers::find::<C>(route, method) {
                Some(callback) => callback(
                    ctx,
                    &handlers::Call {
                        head,
                        route,
                        matched: &matched,
                        query: &query,
                        args: get,
                        multipart,
                        files,
                    },
                ),
                None => unsupported(format!("REST handler {method} {route}")),
            }
        }
    };
    let mut response = match outcome? {
        Ok(response) => response,
        Err(error) => error.into_response_localized(ctx),
    };
    response.matched_route = Some(matched.index);
    response.matched_state = Some(matched);
    if method == "GET" {
        response.matched_query = Some(url_validated.unwrap_or(query));
    }
    Ok(Some(response))
}

fn params_is_list(array: &PhpArray) -> bool {
    array
        .iter()
        .enumerate()
        .all(|(i, (k, _))| *k == Key::Int(i as i64))
}

/// rest_parse_embed_param: None embeds every relation.
fn parse_embed(value: &Value) -> Result<Option<Vec<Vec<u8>>>, RestError> {
    let Value::String(s) = value else {
        return unsupported("non-string _embed");
    };
    if s.is_empty() || s == b"0" || s == b"true" || s == b"1" {
        return Ok(None);
    }
    let rels: Vec<Vec<u8>> = s
        .split(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x0b | b','))
        .filter(|p| !p.is_empty())
        .map(<[u8]>::to_vec)
        .collect();
    Ok(if rels.is_empty() { None } else { Some(rels) })
}

/// WP_REST_Server::embed_links with a request-local embed cache.
fn embed_links<C: RestContext + 'static>(
    ctx: &mut C,
    data: Value,
    rels: Option<&[Vec<u8>]>,
    cache: &mut Vec<(Vec<u8>, Value)>,
) -> Result<Value, RestError> {
    let Value::Array(mut data) = data else {
        return Ok(data);
    };
    let links = match data.get(&Key::from_bytes(b"_links".to_vec())) {
        Some(Value::Array(links)) if !links.is_empty() => links.clone(),
        _ => return Ok(Value::Array(data)),
    };
    let mut embedded = PhpArray::new();
    for (rel, items) in links.iter() {
        let Key::String(rel) = rel else { continue };
        if rels.is_some_and(|r| !r.contains(rel)) {
            continue;
        }
        let Value::Array(items) = items else { continue };
        let mut embeds = Vec::new();
        for (_, item) in items.iter() {
            let Value::Array(item) = item else { continue };
            let embeddable = item
                .get(&Key::from_bytes(b"embeddable".to_vec()))
                .is_some_and(Value::to_bool);
            let href = match item.get(&Key::from_bytes(b"href".to_vec())) {
                Some(Value::String(h)) => h.clone(),
                _ => Vec::new(),
            };
            if !embeddable {
                embeds.push(Value::Array(PhpArray::new()));
                continue;
            }
            if let Some((_, cached)) = cache.iter().find(|(h, _)| *h == href) {
                embeds.push(cached.clone());
                continue;
            }
            let embedded_data = embed_request(ctx, &href)?;
            cache.push((href, embedded_data.clone()));
            embeds.push(embedded_data);
        }
        // count(array_filter($embeds)): empty arrays do not count.
        let has_links = embeds
            .iter()
            .any(|e| !matches!(e, Value::Array(a) if a.is_empty()));
        if has_links {
            embedded.insert(Key::String(rel.clone()), list(embeds));
        }
    }
    if !embedded.is_empty() {
        data.insert(
            Key::from_bytes(b"_embedded".to_vec()),
            Value::Array(embedded),
        );
    }
    Ok(Value::Array(data))
}

/// The internal request embed_links dispatches for one href.
fn embed_request<C: RestContext + 'static>(ctx: &mut C, href: &[u8]) -> Result<Value, RestError> {
    require_unhooked(ctx, "rest_request_from_url")?;
    let query = href
        .iter()
        .position(|c| *c == b'?')
        .map_or(&[][..], |at| &href[at + 1..]);
    let mut get = wprs_php::functions::parse_str(query).unwrap_or_default();
    let route = match get.remove(&Key::from_bytes(b"rest_route".to_vec())) {
        Some(Value::String(route)) if !route.is_empty() => route,
        _ => return Ok(Value::Array(PhpArray::new())),
    };
    let context = Key::from_bytes(b"context".to_vec());
    if !get.get(&context).is_some_and(Value::to_bool) {
        get.insert(context, text(b"embed"));
    }
    let per_page = Key::from_bytes(b"per_page".to_vec());
    if !get.get(&per_page).is_some_and(Value::to_bool)
        && let Some(matched) = match_route(ctx, &route, "GET")?
        && params::has_per_page(routes::ROUTES[matched.index].0)
    {
        get.insert(per_page, Value::Int(100));
    }
    let response = dispatch_request(ctx, &route, "GET", &get, None, false)?
        .ok_or_else(|| RestError::Unsupported("REST embed dispatch without a response".into()))?;
    require_unhooked(ctx, "rest_post_dispatch")?;
    // response_to_data($response, false).
    let mut data = response.data;
    if !response.links.is_empty() {
        let links = compact_links(ctx, &response.links)?;
        if let Value::Array(a) = &mut data {
            a.insert(Key::from_bytes(b"_links".to_vec()), links);
        }
    }
    Ok(data)
}

/// rest_send_allow_header for a dispatched request.
pub(crate) fn send_allow_header<C: RestContext + 'static>(
    ctx: &mut C,
    route: &[u8],
    method: &str,
    get: &PhpArray,
    arguments: Option<&PhpArray>,
    result: &mut RestResponse,
) -> Result<(), RestError> {
    if let Some(index) = result.matched_route {
        let matched = match result.matched_state.take().filter(|m| m.index == index) {
            Some(m) => m,
            None => match_route(ctx, route, if method == "OPTIONS" { "*" } else { method })?
                .filter(|m| m.index == index)
                .ok_or_else(|| RestError::Unsupported("rematching REST route".into()))?,
        };
        let route_pattern = routes::ROUTES[matched.index].0;
        let q = if matches!(method, "GET" | "OPTIONS")
            && arguments.is_none()
            && let Some(q) = result.matched_query.take()
        {
            q
        } else {
            // Successful post writes and term creates/updates set the request's
            // context to 'edit' before rest_send_allow_header runs.
            let mut allow_get = get.clone();
            let term_route = route_pattern.starts_with("/wp/v2/categories")
                || route_pattern.starts_with("/wp/v2/tags");
            // A comment create sets 'edit' only for moderators.
            let comment_view = route_pattern == "/wp/v2/comments"
                && method == "POST"
                && !can(ctx, b"moderate_comments", &[])?;
            if !matches!(method, "GET" | "OPTIONS")
                && result.status < 300
                && !(term_route && method == "DELETE")
                && !(method == "DELETE"
                    && matches!(
                        route_pattern,
                        r"/wp/v2/users/(?P<id>[\d]+)"
                            | "/wp/v2/users/me"
                            | r"/wp/v2/posts/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"
                            | r"/wp/v2/pages/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"
                    ))
            {
                allow_get.insert(
                    Key::from_bytes(b"context".to_vec()),
                    text(if comment_view { b"view" } else { b"edit" }),
                );
            }
            // User updates validate their editable arguments like users/me.
            let validate_route = if route_pattern == r"/wp/v2/users/(?P<id>[\d]+)"
                && matches!(method, "POST" | "PUT" | "PATCH")
            {
                "/wp/v2/users/me"
            } else {
                route_pattern
            };
            match params::validate(ctx, validate_route, method, &allow_get, &matched)? {
                Ok(q) => q,
                // Invalid parameters: permission callbacks still see the request.
                Err(_) => params::Query::defaults(&allow_get),
            }
        };
        // The permission callbacks see the request's own arguments; GET
        // requests keep the URL-parameter-only checks of the ported reads.
        let empty = PhpArray::new();
        let arguments = if matches!(method, "GET" | "OPTIONS") {
            empty
        } else if let Some(arguments) = arguments {
            arguments.clone()
        } else {
            request_arguments(ctx, route, method, get)?.0
        };
        let mut allowed = allowed_methods(ctx, &matched, &q, &arguments, method)?;
        // A comment POST request carries no GET defaults: without
        // edit_posts, get_items_permissions_check finds `status` and `type`
        // unset (not 'approve' / 'comment') and forbids GET.
        if route_pattern == "/wp/v2/comments" && method == "POST" && !can(ctx, b"edit_posts", &[])?
        {
            allowed.retain(|m| *m != "GET");
        }
        if !allowed.is_empty() {
            result.header("Allow", allowed.join(", "), true);
        }
    }
    Ok(())
}

/// rest_filter_response_fields, then WP_REST_Server::response_to_data with
/// `_embed` (links and embedded resources).
pub(crate) fn response_to_data<C: RestContext + 'static>(
    ctx: &mut C,
    get: &PhpArray,
    result: RestResponse,
) -> Result<Value, RestError> {
    let is_error = result.status >= 400;
    let mut data = if is_error {
        result.data
    } else {
        params::filter_fields(get, result.data)?
    };
    if !result.links.is_empty()
        && (is_error || result.links_checked || params::includes_links(get)?)
    {
        let links = compact_links(ctx, &result.links)?;
        match &mut data {
            Value::Array(a) => a.insert(Key::from_bytes(b"_links".to_vec()), links),
            _ => return unsupported("links on a non-array response"),
        }
    }
    if let Some(embed) = get.get(&Key::from_bytes(b"_embed".to_vec())) {
        let rels = parse_embed(embed)?;
        let mut cache: Vec<(Vec<u8>, Value)> = Vec::new();
        data = match data {
            Value::Array(items) if params_is_list(&items) => {
                let mut out = PhpArray::new();
                for (i, (_, item)) in items.iter().enumerate() {
                    out.insert(
                        Key::Int(i as i64),
                        embed_links(ctx, item.clone(), rels.as_deref(), &mut cache)?,
                    );
                }
                Value::Array(out)
            }
            other => embed_links(ctx, other, rels.as_deref(), &mut cache)?,
        };
    }
    Ok(data)
}

/// Server-level header() with PHP's default replace semantics.
fn send_header(headers: &mut Vec<(String, String)>, name: &str, value: String) {
    headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    headers.push((name.to_string(), value));
}

/// The request's authenticated user and logged-in session token.
struct Auth {
    user_id: u64,
    token: Vec<u8>,
}

/// wp_get_current_user over the request cookies (HTTP or HTTPS).
fn authenticate<C: RestContext>(ctx: &mut C) -> Result<Auth, RestError> {
    if !ctx.hooks().observes_filter("determine_current_user")
        && !ctx.hooks().observes_filter("auth_cookie_malformed")
        && !ctx
            .cookie_names()
            .iter()
            .any(|name| name.starts_with(b"wordpress_"))
    {
        return Ok(Auth {
            user_id: 0,
            token: Vec::new(),
        });
    }
    let siteurl = string_of(wprs_options::get(ctx, "siteurl", None)?, "siteurl")?;
    let names = wprs_auth::cookie::CookieNames::new(&siteurl);
    let is_https = ctx.is_ssl() || siteurl.starts_with(b"https://");
    let (auth_cookie, auth_scheme) = if is_https {
        if let Some(sec) = ctx.cookie(names.secure_auth.as_bytes()).map(<[u8]>::to_vec) {
            (Some(sec), "secure_auth")
        } else {
            (
                ctx.cookie(names.auth.as_bytes()).map(<[u8]>::to_vec),
                "auth",
            )
        }
    } else {
        (
            ctx.cookie(names.auth.as_bytes()).map(<[u8]>::to_vec),
            "auth",
        )
    };
    let logged_in = ctx.cookie(names.logged_in.as_bytes()).map(<[u8]>::to_vec);
    let (user_id, _) = wprs_auth::cookie::determine_current_user_grace_scheme(
        ctx,
        auth_cookie.as_deref(),
        auth_scheme,
        logged_in.as_deref(),
        false,
        false,
    )
    .map_err(|e| match e {
        wprs_auth::cookie::AuthError::Database => RestError::Database,
        other => RestError::Unsupported(other.to_string()),
    })?;
    Ok(Auth {
        user_id,
        token: wprs_auth::cookie::session_token(logged_in.as_deref()),
    })
}

/// rest_api_loaded + WP_REST_Server::serve_request.
pub fn serve<C: RestContext + 'static>(
    ctx: &mut C,
    rest_route: &Value,
    get: &PhpArray,
) -> Result<Response, RestError> {
    let Value::String(route) = rest_route else {
        return unsupported("non-string rest_route (wp_die)");
    };
    let mut route = route.clone();
    while matches!(route.last(), Some(b'/' | b'\\')) {
        route.pop();
    }
    if route.is_empty() || route == b"0" {
        route = b"/".to_vec();
    }
    if wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) != 0 {
        return unsupported("a current user set before REST authentication");
    }
    let jsonp_enabled = apply_filters(ctx, "rest_jsonp_enabled", Value::Bool(true), &[]).to_bool();
    // $_GET['_jsonp'] is a callback only when truthy.
    let jsonp_callback: Option<Value> = get
        .get(&Key::from_bytes(b"_jsonp".to_vec()))
        .filter(|callback| callback.to_bool())
        .cloned();
    // HTTP method override for clients that can't use PUT/PATCH/DELETE:
    // $_GET['_method'] first, then X-HTTP-Method-Override — ONLY on HTTP POST
    // requests so GET cannot masquerade as a write.
    let header_override = ctx.method_override();
    let (method, method_overridden) =
        resolve_rest_method(ctx.request_method(), get, header_override.as_deref())?;
    if !matches!(
        method.as_str(),
        "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS"
    ) {
        return unsupported(format!("REST {method} requests"));
    }
    // A HEAD request runs the route's GET handler (no core route registers
    // HEAD) and is served without a body.
    let head = method == "HEAD";
    let mut headers: Vec<(String, String)> = Vec::new();
    let charset = string_of(
        wprs_options::get(ctx, "blog_charset", None)?,
        "blog_charset",
    )?;
    let content_type = if jsonp_callback.is_some() && jsonp_enabled {
        "application/javascript"
    } else {
        "application/json"
    };
    send_header(
        &mut headers,
        "Content-Type",
        format!(
            "{content_type}; charset={}",
            String::from_utf8_lossy(&charset)
        ),
    );
    send_header(&mut headers, "X-Robots-Tag", "noindex".into());
    if let Some((name, value)) = wprs_feeds::links::rest_link_header(ctx)? {
        send_header(&mut headers, &name, value);
    }
    send_header(&mut headers, "X-Content-Type-Options", "nosniff".into());
    require_unhooked(ctx, "rest_enabled")?;
    if let Some(callback) = &jsonp_callback {
        // wp_check_jsonp_callback: a string of word characters and dots.
        let failure = if !jsonp_enabled {
            Some((
                "rest_callback_disabled",
                "JSONP support is disabled on this site.",
            ))
        } else if !matches!(callback, Value::String(c)
            if c.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.')))
        {
            Some(("rest_callback_invalid", "Invalid JSONP callback function."))
        } else {
            None
        };
        if let Some((code, message)) = failure {
            // json_error(): status 400 and an echoed {code, message}.
            let body = json::encode(&assoc(vec![
                ("code", text(code.as_bytes())),
                ("message", text(message.as_bytes())),
            ]))?;
            return Ok(Response {
                status: 400,
                headers,
                body,
            });
        }
    }
    let request = Value::Object {
        class: "WP_REST_Request".into(),
        properties: PhpArray::new(),
    };
    for (filter, header, defaults) in [
        (
            "rest_exposed_cors_headers",
            "Access-Control-Expose-Headers",
            &["X-WP-Total", "X-WP-TotalPages", "Link"][..],
        ),
        (
            "rest_allowed_cors_headers",
            "Access-Control-Allow-Headers",
            &[
                "Authorization",
                "X-WP-Nonce",
                "Content-Disposition",
                "Content-MD5",
                "Content-Type",
            ][..],
        ),
    ] {
        require_unhooked(ctx, filter)?;
        let _ = &request;
        send_header(&mut headers, header, defaults.join(", "));
    }
    // check_authentication: the rest_authentication_errors defaults
    // (application passwords at 90, rest_cookie_check_errors at 100).
    require_unhooked(ctx, "rest_authentication_errors")?;
    let auth = authenticate(ctx)?;
    // determine_current_user: wp_validate_logged_in_cookie runs before
    // wp_validate_application_password (both priority 20, added in that
    // order), so a cookie session takes precedence over Basic auth.
    let mut logged_in = auth.user_id != 0;
    let mut force_nocache = false;
    let mut auth_error = None;
    let mut authenticated_via_app_password = false;
    if ctx.has_authorization() && auth.user_id == 0 {
        match application_passwords::authenticate_basic_request(ctx)? {
            application_passwords::BasicAuthOutcome::None => {}
            application_passwords::BasicAuthOutcome::Authenticated { user_id } => {
                ctx.set_current_user(user_id);
                logged_in = true;
                authenticated_via_app_password = true;
            }
            application_passwords::BasicAuthOutcome::Failed(err) => {
                force_nocache = true;
                auth_error = Some(err);
            }
        }
    }
    // rest_application_password_check_errors (priority 90) runs before
    // rest_cookie_check_errors (priority 100); when an application password
    // authenticated (or failed), cookie nonce validation is skipped.
    if !authenticated_via_app_password && auth_error.is_none() {
        // rest_cookie_check_errors: $_REQUEST['_wpnonce'] before X-WP-Nonce.
        let nonce = match get.get(&Key::from_bytes(b"_wpnonce".to_vec())) {
            Some(Value::String(nonce)) => Some(nonce.clone()),
            Some(_) => return unsupported("non-string _wpnonce"),
            None => ctx.wp_nonce_header().map(<[u8]>::to_vec),
        };
        match nonce {
            None => logged_in = false,
            Some(nonce) => {
                let action = text(b"wp_rest");
                match wprs_auth::cookie::wp_verify_nonce(
                    ctx,
                    &nonce,
                    &action,
                    auth.user_id,
                    &auth.token,
                )
                .map_err(|e| RestError::Unsupported(e.to_string()))?
                {
                    None => {
                        force_nocache = true;
                        auth_error = Some(RestErrorResponse {
                            code: "rest_cookie_invalid_nonce",
                            message: "Cookie check failed",
                            status: 403,
                        });
                    }
                    Some(_) => {
                        if auth.user_id != 0 {
                            ctx.set_current_user(auth.user_id);
                        }
                        let fresh = wprs_auth::cookie::wp_create_nonce(
                            ctx,
                            &action,
                            auth.user_id,
                            &auth.token,
                        )
                        .map_err(|e| RestError::Unsupported(e.to_string()))?;
                        send_header(
                            &mut headers,
                            "X-WP-Nonce",
                            String::from_utf8_lossy(&fresh).into_owned(),
                        );
                    }
                }
            }
        }
    }
    let mut plugin_handled = false;
    let mut result = match auth_error {
        Some(error) => error.into_response_localized(ctx),
        None => {
            let handler_method = if head { "GET" } else { method.as_str() };
            match ctx.plugin_rest_dispatch(&route, handler_method, get)? {
                Some(plugin) => {
                    plugin_handled = true;
                    let mut response = RestResponse::new(plugin.data);
                    response.status = plugin.status;
                    for (name, value) in plugin.headers {
                        response.header(&name, value, true);
                    }
                    response.links_checked = true;
                    response
                }
                None => dispatch(ctx, &route, &method, get)?,
            }
        }
    };
    if let Some(raw_body) = result.raw_body.take() {
        for (name, value) in &result.headers {
            send_header(&mut headers, name, value.clone());
        }
        return Ok(Response {
            status: result.status,
            headers,
            body: if head { Vec::new() } else { raw_body },
        });
    }
    // rest_post_dispatch: rest_send_allow_header, then rest_filter_response_fields
    // (a no-op without `_fields`).
    require_unhooked(ctx, "rest_post_dispatch")?;
    let handler_method = if head { "GET" } else { &method };
    if !plugin_handled {
        send_allow_header(ctx, &route, handler_method, get, None, &mut result)?;
    }
    let enveloped = get.get(&Key::from_bytes(b"_envelope".to_vec())).is_some();
    if enveloped {
        if route == oembed::EMBED.as_bytes() {
            return unsupported("REST _envelope on the oEmbed route");
        }
        // envelope_response, then rest_ensure_response: a fresh 200
        // response whose data is the envelope and which has no headers.
        require_unhooked(ctx, "rest_envelope_response")?;
        let envelope_status = result.status;
        let mut envelope_headers = PhpArray::new();
        for (name, value) in &result.headers {
            // The collections pass (int) totals to WP_REST_Response::header.
            let value = match (name.as_str(), value.parse::<i64>()) {
                ("X-WP-Total" | "X-WP-TotalPages", Ok(n)) => Value::Int(n),
                _ => text(value.as_bytes()),
            };
            envelope_headers.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
        }
        let body = response_to_data(ctx, get, result)?;
        result = RestResponse::new(assoc(vec![
            ("body", body),
            ("status", Value::Int(i64::from(envelope_status))),
            ("headers", Value::Array(envelope_headers)),
        ]));
        result.links_checked = true;
    }
    for (name, value) in &result.headers {
        if name == "Set-Cookie" {
            // PHP's setcookie() queues one header per cookie: a handler joins
            // them with newlines, which no header value can contain.
            headers.extend(value.split('\n').map(|c| (name.clone(), c.to_string())));
        } else {
            send_header(&mut headers, name, value.clone());
        }
    }
    let nocache = apply_filters(
        ctx,
        "rest_send_nocache_headers",
        Value::Bool(logged_in),
        &[],
    )
    .to_bool();
    // No-cache headers also follow a method override that ended in a 4xx.
    let overridden_4xx = method_overridden && (400..500).contains(&result.status);
    if nocache || force_nocache || overridden_4xx {
        // wp_get_nocache_headers(); Last-Modified => false removes the header.
        require_unhooked(ctx, "nocache_headers")?;
        send_header(
            &mut headers,
            "Expires",
            "Wed, 11 Jan 1984 05:00:00 GMT".into(),
        );
        send_header(
            &mut headers,
            "Cache-Control",
            "no-cache, must-revalidate, max-age=0, no-store, private".into(),
        );
        headers.retain(|(name, _)| !name.eq_ignore_ascii_case("Last-Modified"));
    }
    // rest_pre_serve_request: rest_send_cors_headers, _oembed_rest_pre_serve_request.
    require_unhooked(ctx, "rest_pre_serve_request")?;
    // rest_send_cors_headers: get_http_origin() is the non-empty Origin
    // header through the http_origin filter.
    require_unhooked(ctx, "http_origin")?;
    match ctx.http_origin().filter(|origin| !origin.is_empty()) {
        Some(origin) => {
            // Requests from file:// and data: URLs send "Origin: null".
            let origin = if origin == b"null" {
                origin
            } else {
                match wprs_formatting::url::sanitize_url(ctx, Value::String(origin), Value::Null) {
                    Ok(Value::String(url)) => url,
                    Ok(_) => return unsupported("non-string sanitized REST origin"),
                    Err(error) => return unsupported(error.to_string()),
                }
            };
            send_header(
                &mut headers,
                "Access-Control-Allow-Origin",
                String::from_utf8_lossy(&origin).into_owned(),
            );
            let existing_methods = headers
                .iter()
                .rev()
                .find(|(k, _)| k.eq_ignore_ascii_case("Access-Control-Allow-Methods"))
                .map(|(_, v)| v.as_str());
            let mut allow_methods = existing_methods
                .map(parse_cors_methods_str)
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| {
                    vec![
                        "OPTIONS".to_string(),
                        "GET".to_string(),
                        "POST".to_string(),
                        "PUT".to_string(),
                        "PATCH".to_string(),
                        "DELETE".to_string(),
                    ]
                });
            let default_val = list(allow_methods.iter().map(|m| text(m.as_bytes())).collect());
            let filtered = apply_filters(ctx, "rest_allowed_cors_methods", default_val, &[]);
            match filtered {
                Value::Array(arr) => {
                    let joined: Vec<String> = arr
                        .iter()
                        .filter_map(|(_, v)| match v {
                            Value::String(s) => Some(String::from_utf8_lossy(s).into_owned()),
                            _ => None,
                        })
                        .collect();
                    allow_methods = parse_cors_methods_str(&joined.join(","));
                }
                Value::String(s) => {
                    allow_methods = parse_cors_methods_str(&String::from_utf8_lossy(&s));
                }
                _ => {}
            }
            if !allow_methods.is_empty() {
                send_header(
                    &mut headers,
                    "Access-Control-Allow-Methods",
                    allow_methods.join(", "),
                );
            } else {
                headers
                    .retain(|(name, _)| !name.eq_ignore_ascii_case("Access-Control-Allow-Methods"));
            }
            send_header(
                &mut headers,
                "Access-Control-Allow-Credentials",
                "true".into(),
            );
            headers.push(("Vary".into(), "Origin".into()));
        }
        None if !logged_in => headers.push(("Vary".into(), "Origin".into())),
        None => {}
    }
    let status = result.status;
    if head {
        // serve_request returns before response_to_data and the echo.
        return Ok(Response {
            status,
            headers,
            body: Vec::new(),
        });
    }
    let data = if enveloped {
        // The envelope has no links and `_fields` already applied.
        result.data
    } else {
        response_to_data(ctx, get, result)?
    };
    // _oembed_rest_pre_serve_request: the oEmbed route's XML format.
    if route == oembed::EMBED.as_bytes()
        && method == "GET"
        && matches!(get.get(&Key::from_bytes(b"format".to_vec())), Some(Value::String(f)) if f == b"xml")
    {
        let body = oembed::create_xml(ctx, &data)?;
        headers.retain(|(name, _)| !name.eq_ignore_ascii_case("Content-Type"));
        let charset = string_of(
            wprs_options::get(ctx, "blog_charset", None)?,
            "blog_charset",
        )?;
        send_header(
            &mut headers,
            "Content-Type",
            format!("text/xml; charset={}", String::from_utf8_lossy(&charset)),
        );
        return Ok(Response {
            status,
            headers,
            body,
        });
    }
    require_unhooked(ctx, "rest_pre_echo_response")?;
    let mut body = json::encode(&data)?;
    if let Some(Value::String(callback)) = &jsonp_callback {
        // Prepend '/**/' to mitigate possible JSONP Flash attacks.
        let mut wrapped = b"/**/".to_vec();
        wrapped.extend_from_slice(callback);
        wrapped.push(b'(');
        wrapped.append(&mut body);
        wrapped.push(b')');
        body = wrapped;
    }
    Ok(Response {
        status,
        headers,
        body,
    })
}

impl From<wprs_theme::ThemeError> for RestError {
    fn from(error: wprs_theme::ThemeError) -> Self {
        match error {
            wprs_theme::ThemeError::Query(wprs_query::QueryError::Database) => Self::Database,
            other => Self::Unsupported(other.to_string()),
        }
    }
}

/// rest_preload_api_request over block_editor_rest_api_preload's paths for
/// the current (already authenticated) user: each `(path, method)` is
/// dispatched internally (rest_do_request), passed through the
/// rest_post_dispatch defaults and WP_REST_Server::response_to_data, and
/// kept when its status is 200, keyed by path (OPTIONS ones under
/// `OPTIONS`). Returns the memo array.
pub fn preload<C: RestContext + 'static>(
    ctx: &mut C,
    paths: &[(String, &str)],
) -> Result<Value, RestError> {
    require_unhooked(ctx, "rest_post_dispatch")?;
    let mut memo = PhpArray::new();
    for (path, method) in paths {
        if path.is_empty() {
            continue;
        }
        let method = if matches!(*method, "GET" | "OPTIONS") {
            *method
        } else {
            "GET"
        };
        // untrailingslashit( $path ), then parse_url().
        let mut path = path.trim_end_matches(['/', '\\']).to_string();
        if path.is_empty() {
            path = "/".into();
        }
        if path.contains('#') || path.starts_with("//") || path.contains("://") {
            return unsupported("preload paths with fragments or authorities");
        }
        let (route, query) = match path.split_once('?') {
            Some((route, query)) => (route.to_string(), Some(query.to_string())),
            None => (path.clone(), None),
        };
        let route = if route != "/" {
            let trimmed = route.trim_end_matches(['/', '\\']).to_string();
            path = match &query {
                Some(query) => format!("{trimmed}?{query}"),
                None => trimmed.clone(),
            };
            trimmed
        } else {
            route
        };
        let get = match &query {
            Some(query) if !query.is_empty() => {
                wprs_php::functions::parse_str_arrays(query.as_bytes())
            }
            _ => PhpArray::new(),
        };
        let mut result = dispatch(ctx, route.as_bytes(), method, &get)?;
        if result.status != 200 {
            continue;
        }
        send_allow_header(ctx, route.as_bytes(), method, &get, None, &mut result)?;
        let mut headers = PhpArray::new();
        for (name, value) in &result.headers {
            // The collections pass (int) totals to WP_REST_Response::header.
            let value = if matches!(name.as_str(), "X-WP-Total" | "X-WP-TotalPages") {
                match value.parse::<i64>() {
                    Ok(n) => Value::Int(n),
                    Err(_) => text(value.as_bytes()),
                }
            } else {
                text(value.as_bytes())
            };
            headers.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
        }
        let data = match response_to_data(ctx, &get, result)? {
            // (array) $data.
            Value::Object { properties, .. } => Value::Array(properties),
            Value::Array(array) => Value::Array(array),
            _ => return unsupported("non-array preloaded REST data"),
        };
        let entry = assoc(vec![("body", data), ("headers", Value::Array(headers))]);
        let key = Key::from_bytes(path.into_bytes());
        if method == "OPTIONS" {
            let options = Key::from_bytes(b"OPTIONS".to_vec());
            let mut group = match memo.get(&options) {
                Some(Value::Array(group)) => group.clone(),
                _ => PhpArray::new(),
            };
            group.insert(key, entry);
            memo.insert(options, Value::Array(group));
        } else {
            memo.insert(key, entry);
        }
    }
    Ok(Value::Array(memo))
}

/// Parses a comma- or whitespace-separated list of HTTP method tokens
/// matching RFC 9110 §9.1 (`^[!#$%&'*+.^_`|~0-9A-Za-z-]+$`), preserving order
/// and dropping duplicates and invalid entries (`rest_send_cors_headers`, `@since 7.2.0`).
pub(crate) fn parse_cors_methods_str(raw: &str) -> Vec<String> {
    let is_token = |s: &str| {
        !s.is_empty()
            && s.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(
                        b,
                        b'!' | b'#'
                            | b'$'
                            | b'%'
                            | b'&'
                            | b'\''
                            | b'*'
                            | b'+'
                            | b'.'
                            | b'^'
                            | b'_'
                            | b'`'
                            | b'|'
                            | b'~'
                            | b'-'
                    )
            })
    };
    let mut out = Vec::new();
    for part in raw.split(|c: char| c == ',' || c.is_ascii_whitespace()) {
        if is_token(part) && !out.iter().any(|existing: &String| existing == part) {
            out.push(part.to_owned());
        }
    }
    out
}

/// Resolve the effective REST HTTP method and whether an override was applied.
///
/// `_method` and `X-HTTP-Method-Override` are ONLY honored on HTTP `POST`
/// requests (matching `resolve_plugin_rest_method` and preventing write-via-GET
/// or permission-callback desynchronization).
pub(crate) fn resolve_rest_method(
    raw_method: &str,
    get: &PhpArray,
    header_override: Option<&[u8]>,
) -> Result<(String, bool), RestError> {
    if !raw_method.eq_ignore_ascii_case("POST") {
        return Ok((raw_method.to_ascii_uppercase(), false));
    }
    match get.get(&Key::from_bytes(b"_method".to_vec())) {
        Some(Value::String(m)) if !m.is_empty() => {
            Ok((String::from_utf8_lossy(m).to_ascii_uppercase(), true))
        }
        Some(Value::String(_)) => match header_override.filter(|m| !m.is_empty()) {
            Some(m) => Ok((String::from_utf8_lossy(m).to_ascii_uppercase(), true)),
            None => Ok((raw_method.to_ascii_uppercase(), false)),
        },
        Some(_) => unsupported("non-string _method"),
        None => match header_override.filter(|m| !m.is_empty()) {
            Some(m) => Ok((String::from_utf8_lossy(m).to_ascii_uppercase(), true)),
            None => Ok((raw_method.to_ascii_uppercase(), false)),
        },
    }
}

#[cfg(test)]
mod cors_methods_tests {
    use super::parse_cors_methods_str;

    #[test]
    fn parses_valid_unique_http_method_tokens() {
        assert_eq!(
            parse_cors_methods_str("GET, POST, GET, PUT, invalid method, BAD/TOKEN, MKCOL"),
            vec!["GET", "POST", "PUT", "invalid", "method", "MKCOL"]
        );
        assert!(parse_cors_methods_str("  , /bad, (nope) ").is_empty());
    }

    #[test]
    fn anon_target_hints_route_parsing_and_readonly_classification() {
        use super::{
            allow_get_hint, is_anon_readonly_item_route, parse_positive_item_id,
            strip_ascii_prefix_ci,
        };
        assert_eq!(
            strip_ascii_prefix_ci(b"/wp/v2/posts/42", b"/wp/v2/posts/")
                .and_then(parse_positive_item_id),
            Some(42)
        );
        assert_eq!(
            strip_ascii_prefix_ci(b"/WP/V2/POSTS/7", b"/wp/v2/posts/")
                .and_then(parse_positive_item_id),
            Some(7)
        );
        assert_eq!(
            strip_ascii_prefix_ci(b"/wp/v2/posts/0", b"/wp/v2/posts/")
                .and_then(parse_positive_item_id),
            None
        );
        assert_eq!(
            strip_ascii_prefix_ci(b"/wp/v2/posts/42/revisions", b"/wp/v2/posts/")
                .and_then(parse_positive_item_id),
            None
        );
        assert!(is_anon_readonly_item_route(r"/wp/v2/posts/(?P<id>[\d]+)"));
        assert!(is_anon_readonly_item_route(
            r"/wp/v2/comments/(?P<id>[\d]+)"
        ));
        // Collection comment route allows anonymous POST when comments are open.
        assert!(!is_anon_readonly_item_route("/wp/v2/comments"));
        let hint = allow_get_hint();
        let super::Value::Array(map) = hint else {
            panic!("expected assoc array");
        };
        let Some(super::Value::Array(allow)) = map.get(&super::Key::from_bytes(b"allow".to_vec()))
        else {
            panic!("expected allow list");
        };
        assert_eq!(
            allow.get(&super::Key::Int(0)),
            Some(&super::Value::String(b"GET".to_vec()))
        );
    }

    #[test]
    fn method_override_only_applies_to_post_and_marks_overridden() {
        use super::{Key, PhpArray, Value, resolve_rest_method};

        let mut get_with_method = PhpArray::new();
        get_with_method.insert(
            Key::from_bytes(b"_method".to_vec()),
            Value::String(b"DELETE".to_vec()),
        );

        // HTTP GET must NEVER honor _method or X-HTTP-Method-Override.
        assert_eq!(
            resolve_rest_method("GET", &get_with_method, Some(b"POST")).unwrap(),
            ("GET".to_string(), false)
        );
        assert_eq!(
            resolve_rest_method("GET", &PhpArray::new(), Some(b"PUT")).unwrap(),
            ("GET".to_string(), false)
        );
        assert_eq!(
            resolve_rest_method("HEAD", &get_with_method, Some(b"POST")).unwrap(),
            ("HEAD".to_string(), false)
        );

        // HTTP POST honors $_GET['_method'] first and sets method_overridden = true.
        assert_eq!(
            resolve_rest_method("POST", &get_with_method, Some(b"PUT")).unwrap(),
            ("DELETE".to_string(), true)
        );

        // HTTP POST honors X-HTTP-Method-Override when $_GET['_method'] is absent.
        assert_eq!(
            resolve_rest_method("POST", &PhpArray::new(), Some(b"patch")).unwrap(),
            ("PATCH".to_string(), true)
        );

        // Plain POST without override stays POST with method_overridden = false.
        assert_eq!(
            resolve_rest_method("POST", &PhpArray::new(), None).unwrap(),
            ("POST".to_string(), false)
        );
    }
}
