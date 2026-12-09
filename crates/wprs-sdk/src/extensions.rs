//! Reusable plugin extension points (`wprs-sdk`).
//!
//! Active compiled-in plugins register:
//! - Top-level `wp-admin` pages (`admin.php?page=<slug>`)
//! - Post-editor meta boxes (`post.php` / `post-new.php`) and `save_post` handlers
//! - Named Block Bindings sources (`register_block_bindings_source`)
//! - Shortcode callbacks (`add_shortcode`)
//! - Top-level REST post fields (`register_rest_field` for `/wp/v2/posts`, `/wp/v2/pages`, ...)
//!
//! Every registry starts empty on each request. When no active plugin registers
//! an entry, core request paths remain completely untouched.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use wprs_hooks::HookContext;
use wprs_options::{OptionsContext, OptionsWriteContext};
use wprs_php::{Key, PhpArray, Value};

/// Metadata for a plugin-registered top-level `wp-admin` menu page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminPageMeta {
    /// Query slug in `/wp-admin/admin.php?page=<slug>`.
    pub slug: String,
    /// Document `<title>` and heading title.
    pub page_title: String,
    /// Label displayed in the WordPress admin sidebar menu.
    pub menu_title: String,
    /// Required capability (e.g. `"manage_options"`).
    pub capability: String,
    /// Dashicons class (e.g. `"dashicons-welcome-widgets-menus"`).
    pub icon: String,
    /// Sidebar sort position (e.g. `80`).
    pub position: i64,
}

/// Incoming GET/POST request data passed to a plugin admin page handler.
#[derive(Debug, Clone, Default)]
pub struct AdminPageRequest {
    /// HTTP method (`"GET"` or `"POST"`).
    pub method: String,
    /// Parsed query string (`$_GET`).
    pub query: PhpArray,
    /// Parsed POST form body (`$_POST`).
    pub post: PhpArray,
    /// Raw query string without leading `?`.
    pub raw_query: String,
}

impl AdminPageRequest {
    /// Fetch a UTF-8 string parameter from `$_GET`.
    pub fn get_str(&self, name: &str) -> Option<String> {
        php_array_str(&self.query, name)
    }

    /// Fetch a UTF-8 string parameter from `$_POST`.
    pub fn post_str(&self, name: &str) -> Option<String> {
        php_array_str(&self.post, name)
    }

    /// Fetch a UTF-8 string parameter from `$_POST` first, falling back to `$_GET`.
    pub fn param_str(&self, name: &str) -> Option<String> {
        self.post_str(name).or_else(|| self.get_str(name))
    }

    /// True when the request method is `POST`.
    pub fn is_post(&self) -> bool {
        self.method.eq_ignore_ascii_case("POST")
    }
}

/// Response returned by a plugin admin page handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminPageResponse {
    /// HTML content rendered inside the standard WordPress admin chrome
    /// (`admin-header.php`, sidebar menu, and `admin-footer.php`).
    Html(String),
    /// HTTP 302 redirect (Post/Redirect/Get).
    Redirect(String),
    /// Direct file download (e.g. JSON export), bypassing admin HTML chrome.
    Download {
        content_type: String,
        filename: String,
        body: Vec<u8>,
    },
    /// Error / `wp_die()` page with HTTP status code and HTML message.
    Error { status: u16, message: String },
}

/// Callback type for rendering/handling a plugin admin page.
pub type AdminPageHandler<C> =
    Arc<dyn Fn(&mut C, &AdminPageRequest) -> AdminPageResponse + Send + Sync>;

/// Registration for a top-level `wp-admin` page (`/wp-admin/admin.php?page=<slug>`).
pub struct AdminPageRegistration<C> {
    pub meta: AdminPageMeta,
    pub handler: AdminPageHandler<C>,
}

impl<C> Clone for AdminPageRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            meta: self.meta.clone(),
            handler: Arc::clone(&self.handler),
        }
    }
}

impl<C> fmt::Debug for AdminPageRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AdminPageRegistration")
            .field("meta", &self.meta)
            .finish_non_exhaustive()
    }
}

/// Post metadata passed to a plugin meta box renderer on `post.php` / `post-new.php`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaBoxPost {
    pub id: i64,
    pub post_type: String,
    pub post_status: String,
    pub post_title: String,
    pub page_template: String,
}

/// Callback that renders the inner HTML of a post-editor meta box.
pub type MetaBoxRenderFn<C> = Arc<dyn Fn(&mut C, &MetaBoxPost) -> String + Send + Sync>;

/// Callback invoked when a post is saved (`post.php` POST or REST save).
pub type MetaBoxSaveFn<C> = Arc<dyn Fn(&mut C, i64, &PhpArray) + Send + Sync>;

/// Registration for a post-editor meta box (`add_meta_box` + `save_post`).
pub struct MetaBoxRegistration<C> {
    pub id: String,
    pub title: String,
    /// Post types this meta box applies to (empty matches all post types).
    pub post_types: Vec<String>,
    /// Meta box location: `"normal"` (default), `"side"`, or `"advanced"`.
    pub context: String,
    pub render: MetaBoxRenderFn<C>,
    pub save_post: Option<MetaBoxSaveFn<C>>,
}

impl<C> MetaBoxRegistration<C> {
    /// True if this meta box should appear for `post_type`.
    pub fn matches_post_type(&self, post_type: &str) -> bool {
        self.post_types.is_empty() || self.post_types.iter().any(|pt| pt == post_type)
    }
}

impl<C> Clone for MetaBoxRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            title: self.title.clone(),
            post_types: self.post_types.clone(),
            context: self.context.clone(),
            render: Arc::clone(&self.render),
            save_post: self.save_post.as_ref().map(Arc::clone),
        }
    }
}

impl<C> fmt::Debug for MetaBoxRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MetaBoxRegistration")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("post_types", &self.post_types)
            .field("context", &self.context)
            .finish_non_exhaustive()
    }
}

/// Callback for resolving a custom Block Bindings source value.
///
/// Arguments: `(ctx, source_args, block_context, attribute_name)`.
pub type BlockBindingValueFn<C> =
    Arc<dyn Fn(&mut C, &PhpArray, &PhpArray, &str) -> Option<Value> + Send + Sync>;

/// Registration for a custom Block Bindings source (`register_block_bindings_source`).
pub struct BlockBindingSource<C> {
    /// Namespaced source name (e.g. `"wprs-cf/field"`).
    pub name: String,
    /// Human-readable label (e.g. `"WPRS Custom Fields"`).
    pub label: String,
    /// Value resolution callback.
    pub get_value: BlockBindingValueFn<C>,
}

impl<C> Clone for BlockBindingSource<C> {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            label: self.label.clone(),
            get_value: Arc::clone(&self.get_value),
        }
    }
}

impl<C> fmt::Debug for BlockBindingSource<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BlockBindingSource")
            .field("name", &self.name)
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

/// Callback for a plugin shortcode (`add_shortcode`).
///
/// Arguments: `(ctx, atts, enclosed_content, tag_name)`.
pub type ShortcodeCallback<C> =
    Arc<dyn Fn(&mut C, &PhpArray, Option<&[u8]>, &str) -> String + Send + Sync>;

/// Registration for a plugin shortcode callback.
pub struct ShortcodeRegistration<C> {
    pub tag: String,
    pub callback: ShortcodeCallback<C>,
}

impl<C> Clone for ShortcodeRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            tag: self.tag.clone(),
            callback: Arc::clone(&self.callback),
        }
    }
}

impl<C> fmt::Debug for ShortcodeRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShortcodeRegistration")
            .field("tag", &self.tag)
            .finish_non_exhaustive()
    }
}

/// Callback that computes a top-level REST field value for a post.
///
/// Arguments: `(ctx, post_id, post_type)`. Returning `None` omits the field.
pub type RestPostFieldGetFn<C> = Arc<dyn Fn(&mut C, i64, &str) -> Option<Value> + Send + Sync>;

/// Callback that handles writes to a top-level REST field on `POST`/`PUT`/`PATCH`.
///
/// Arguments: `(ctx, post_id, post_type, incoming_value)`.
pub type RestPostFieldUpdateFn<C> =
    Arc<dyn Fn(&mut C, i64, &str, &Value) -> Result<(), String> + Send + Sync>;

/// Registration for an extra top-level JSON field on REST post endpoints
/// (`/wp/v2/posts`, `/wp/v2/pages`, etc.).
pub struct RestPostFieldRegistration<C> {
    pub field_name: String,
    /// Post types this field attaches to (empty means all supported post types).
    pub post_types: Vec<String>,
    pub get_callback: RestPostFieldGetFn<C>,
    pub update_callback: Option<RestPostFieldUpdateFn<C>>,
}

impl<C> RestPostFieldRegistration<C> {
    /// True if this REST field applies to `post_type`.
    pub fn matches_post_type(&self, post_type: &str) -> bool {
        self.post_types.is_empty() || self.post_types.iter().any(|pt| pt == post_type)
    }
}

impl<C> Clone for RestPostFieldRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            field_name: self.field_name.clone(),
            post_types: self.post_types.clone(),
            get_callback: Arc::clone(&self.get_callback),
            update_callback: self.update_callback.as_ref().map(Arc::clone),
        }
    }
}

impl<C> fmt::Debug for RestPostFieldRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RestPostFieldRegistration")
            .field("field_name", &self.field_name)
            .field("post_types", &self.post_types)
            .finish_non_exhaustive()
    }
}

/// Request-scoped security policy installed by an active security plugin
/// (such as `wprs-plugin-security`). When `None`, WordPress core defaults apply.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SecurityPolicy {
    /// Custom login URL slug (without leading/trailing slashes, e.g. `"secret-login"`).
    /// When `Some`, `/wp-login.php` and unauthenticated `/wp-admin` redirects return 404.
    pub custom_login_slug: Option<String>,
    /// Block all `/xmlrpc.php` requests with HTTP 403.
    pub disable_xmlrpc: bool,
    /// Block unauthenticated `/wp/v2/users` REST requests.
    pub block_rest_user_enum: bool,
    /// Block unauthenticated `/?author=N` author enumeration probes.
    pub block_author_enum: bool,
    /// Replace leaky login error messages with a uniform generic message.
    pub generic_login_errors: bool,
    /// Disable WordPress Application Passwords (REST Basic Auth).
    pub disable_app_passwords: bool,
    /// Attach standard HTTP security headers (`X-Content-Type-Options`, `X-Frame-Options`, etc.).
    pub security_headers: bool,
    /// Enforce login brute-force rate limiting and IP lockouts.
    pub rate_limit_enabled: bool,
    /// Maximum failed login attempts within `attempt_window_mins` before lockout.
    pub max_login_attempts: u32,
    /// Rolling observation window for failed login attempts, in minutes.
    pub attempt_window_mins: u32,
    /// Lockout duration once threshold is reached, in minutes.
    pub lockout_duration_mins: u32,
}

/// A Rust plugin or theme crate discovered under `wp-content/` at build time (SPEC §9.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscoveredExtension {
    pub slug: &'static str,
    pub crate_name: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub description: &'static str,
    pub author: &'static str,
    pub text_domain: &'static str,
    pub sdk_version: &'static str,
    pub manifest_rel: &'static str,
}

/// Outcome returned by [`SecurityGate::record_failure`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecurityFailureOutcome {
    Recorded { attempts: u32 },
    LockedOut { remaining_mins: u64 },
}

/// Process-wide security gate implemented by an active security plugin
/// (such as `wprs-plugin-security`) so the core runtime enforces rate limits
/// and audit logging without compiling in plugin crates directly.
pub trait SecurityGate: Send + Sync {
    /// Returns remaining lockout minutes if `ip` is currently locked out.
    fn check_lockout(&self, ip: &str) -> Option<u64>;

    /// Record a failed authentication attempt for `ip`.
    fn record_failure(
        &self,
        ip: &str,
        username: &str,
        kind: &str,
        max_attempts: u32,
        window_mins: u32,
        lockout_mins: u32,
    ) -> SecurityFailureOutcome;

    /// Clear tracked failed attempts for `ip` after a successful login.
    fn clear_failures(&self, ip: &str);

    /// Record a blocked security event (e.g. XML-RPC 403, hidden login 404, author enum).
    fn record_block(&self, ip: &str, username: &str, kind: &str, detail: &str);
}

/// Process-wide typed state container shared across requests on the same server
/// instance. Compiled plugins store their in-memory caches, rate limiters, or
/// connection pools here without adding fields to the runtime's `Ctx`.
#[derive(Clone, Default)]
pub struct SharedStateMap {
    inner: Arc<RwLock<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>>,
}

impl fmt::Debug for SharedStateMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.inner.read().map(|m| m.len()).unwrap_or(0);
        f.debug_struct("SharedStateMap")
            .field("entries", &count)
            .finish()
    }
}

impl SharedStateMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the shared `Arc<T>` for `T`, initializing it once via `init` if absent.
    pub fn get_or_init<T: Send + Sync + 'static>(&self, init: impl FnOnce() -> T) -> Arc<T> {
        let key = TypeId::of::<T>();
        if let Ok(guard) = self.inner.read()
            && let Some(existing) = guard.get(&key)
            && let Ok(typed) = Arc::clone(existing).downcast::<T>()
        {
            return typed;
        }
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.get(&key)
            && let Ok(typed) = Arc::clone(existing).downcast::<T>()
        {
            return typed;
        }
        let value = Arc::new(init());
        guard.insert(key, Arc::clone(&value) as Arc<dyn Any + Send + Sync>);
        value
    }
}

/// Attachment metadata exposed to compiled plugins via [`PluginHost`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostAttachmentInfo {
    pub id: i64,
    pub url: String,
    pub alt: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
}

/// Compact post summary exposed to compiled plugins via [`PluginHost`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPostSummary {
    pub id: i64,
    pub title: String,
    pub url: String,
    pub post_type: String,
    pub status: String,
}

/// Standard host capability surface implemented by the WPRS runtime
/// (`wprs-runtime::Ctx`) and mock test contexts. Compiled plugins depend only
/// on `wprs-sdk::PluginHost` instead of wiring custom traits into `main.rs`.
pub trait PluginHost:
    ExtensionContext + HookContext + OptionsContext + OptionsWriteContext + Sized
{
    fn host_site_url(&mut self) -> String;
    fn host_admin_url(&mut self, path: &str) -> String;
    fn host_current_user_can(&mut self, cap: &str) -> bool;
    fn host_create_nonce(&mut self, action: &str) -> String;
    fn host_verify_nonce(&mut self, nonce: &str, action: &str) -> bool;
    fn host_shared_state(&self) -> &SharedStateMap;

    fn host_current_post_id(&mut self) -> Option<i64> {
        None
    }
    fn host_post_type(&mut self, _post_id: i64) -> Option<String> {
        None
    }
    fn host_get_post_meta(&mut self, _post_id: i64, _key: &str) -> Option<String> {
        None
    }
    fn host_update_post_meta(
        &mut self,
        _post_id: i64,
        _key: &str,
        _value: &str,
    ) -> Result<(), String> {
        Err("post meta writes unavailable".into())
    }
    fn host_delete_post_meta(&mut self, _post_id: i64, _key: &str) -> Result<(), String> {
        Ok(())
    }
    fn host_attachment_info(&mut self, _attachment_id: i64) -> Option<HostAttachmentInfo> {
        None
    }
    fn host_post_summary(&mut self, _post_id: i64) -> Option<HostPostSummary> {
        None
    }
    fn host_list_posts(&mut self, _limit: usize) -> Vec<HostPostSummary> {
        Vec::new()
    }

    /// Whether the main query is a single post or page. False on archives and the posts home.
    fn host_is_singular(&mut self) -> bool {
        false
    }

    /// `post_excerpt` for `post_id`, without HTML. `None` when the column is empty.
    fn host_post_excerpt(&mut self, _post_id: i64) -> Option<String> {
        None
    }

    /// `post_content` for `post_id`. `None` when the column is empty.
    fn host_post_content(&mut self, _post_id: i64) -> Option<String> {
        None
    }
    fn host_theme_json_dirs(&mut self) -> Vec<PathBuf> {
        Vec::new()
    }
}

/// Request-scoped registry of all active-plugin extensions.
pub struct ExtensionRegistry<C> {
    pub admin_pages: Vec<AdminPageRegistration<C>>,
    pub meta_boxes: Vec<MetaBoxRegistration<C>>,
    pub block_binding_sources: Vec<BlockBindingSource<C>>,
    pub shortcodes: Vec<ShortcodeRegistration<C>>,
    pub rest_post_fields: Vec<RestPostFieldRegistration<C>>,
    pub security_policy: Option<SecurityPolicy>,
    pub security_gate: Option<Arc<dyn SecurityGate>>,
}

impl<C> Default for ExtensionRegistry<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C> fmt::Debug for ExtensionRegistry<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtensionRegistry")
            .field("admin_pages", &self.admin_pages.len())
            .field("meta_boxes", &self.meta_boxes.len())
            .field("block_binding_sources", &self.block_binding_sources.len())
            .field("shortcodes", &self.shortcodes.len())
            .field("rest_post_fields", &self.rest_post_fields.len())
            .finish()
    }
}

impl<C> ExtensionRegistry<C> {
    pub fn new() -> Self {
        Self {
            admin_pages: Vec::new(),
            meta_boxes: Vec::new(),
            block_binding_sources: Vec::new(),
            shortcodes: Vec::new(),
            rest_post_fields: Vec::new(),
            security_policy: None,
            security_gate: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.admin_pages.is_empty()
            && self.meta_boxes.is_empty()
            && self.block_binding_sources.is_empty()
            && self.shortcodes.is_empty()
            && self.rest_post_fields.is_empty()
            && self.security_policy.is_none()
            && self.security_gate.is_none()
    }

    pub fn register_admin_page(&mut self, reg: AdminPageRegistration<C>) {
        if let Some(existing) = self
            .admin_pages
            .iter_mut()
            .find(|p| p.meta.slug == reg.meta.slug)
        {
            *existing = reg;
        } else {
            self.admin_pages.push(reg);
        }
    }

    pub fn find_admin_page(&self, slug: &str) -> Option<AdminPageRegistration<C>> {
        self.admin_pages
            .iter()
            .find(|p| p.meta.slug == slug)
            .cloned()
    }

    pub fn register_meta_box(&mut self, reg: MetaBoxRegistration<C>) {
        if let Some(existing) = self.meta_boxes.iter_mut().find(|m| m.id == reg.id) {
            *existing = reg;
        } else {
            self.meta_boxes.push(reg);
        }
    }

    pub fn meta_boxes_for(&self, post_type: &str) -> Vec<MetaBoxRegistration<C>> {
        self.meta_boxes
            .iter()
            .filter(|m| m.matches_post_type(post_type))
            .cloned()
            .collect()
    }

    pub fn register_block_binding_source(&mut self, source: BlockBindingSource<C>) {
        if let Some(existing) = self
            .block_binding_sources
            .iter_mut()
            .find(|s| s.name == source.name)
        {
            *existing = source;
        } else {
            self.block_binding_sources.push(source);
        }
    }

    pub fn find_block_binding_source(&self, name: &str) -> Option<BlockBindingSource<C>> {
        self.block_binding_sources
            .iter()
            .find(|s| s.name == name)
            .cloned()
    }

    pub fn register_shortcode(&mut self, reg: ShortcodeRegistration<C>) {
        if let Some(existing) = self.shortcodes.iter_mut().find(|s| s.tag == reg.tag) {
            *existing = reg;
        } else {
            self.shortcodes.push(reg);
        }
    }

    pub fn find_shortcode(&self, tag: &str) -> Option<ShortcodeRegistration<C>> {
        self.shortcodes.iter().find(|s| s.tag == tag).cloned()
    }

    pub fn register_rest_post_field(&mut self, reg: RestPostFieldRegistration<C>) {
        if let Some(existing) = self
            .rest_post_fields
            .iter_mut()
            .find(|f| f.field_name == reg.field_name)
        {
            *existing = reg;
        } else {
            self.rest_post_fields.push(reg);
        }
    }

    pub fn rest_post_fields_for(&self, post_type: &str) -> Vec<RestPostFieldRegistration<C>> {
        self.rest_post_fields
            .iter()
            .filter(|f| f.matches_post_type(post_type))
            .cloned()
            .collect()
    }
}

/// Context capability implemented by hosts that support `wprs-sdk` plugin extensions.
pub trait ExtensionContext: Sized {
    fn extensions(&mut self) -> &mut ExtensionRegistry<Self>;
    fn extensions_ref(&self) -> &ExtensionRegistry<Self>;

    /// Notify the host shortcode registry when a plugin registers a shortcode tag
    /// so `shortcode_tags()`, `wptexturize()`, `shortcode_unautop()`, and
    /// `do_shortcode()` recognize it.
    fn on_register_shortcode(&mut self, _tag: &str) {}
}

/// Register a top-level `wp-admin` page (`/wp-admin/admin.php?page=<slug>`).
pub fn register_admin_page<C: ExtensionContext>(cx: &mut C, reg: AdminPageRegistration<C>) {
    cx.extensions().register_admin_page(reg);
}

/// Register a post-editor meta box (`post.php` / `post-new.php`) and optional `save_post` callback.
pub fn register_meta_box<C: ExtensionContext>(cx: &mut C, reg: MetaBoxRegistration<C>) {
    cx.extensions().register_meta_box(reg);
}

/// Register a named Block Bindings source (`register_block_bindings_source`).
pub fn register_block_bindings_source<C: ExtensionContext>(
    cx: &mut C,
    source: BlockBindingSource<C>,
) {
    cx.extensions().register_block_binding_source(source);
}

/// Register a plugin shortcode callback (`add_shortcode`).
pub fn register_shortcode<C: ExtensionContext>(
    cx: &mut C,
    tag: impl Into<String>,
    callback: ShortcodeCallback<C>,
) {
    let tag = tag.into();
    cx.on_register_shortcode(&tag);
    cx.extensions()
        .register_shortcode(ShortcodeRegistration { tag, callback });
}

/// Register a top-level REST post field (`/wp/v2/posts`, `/wp/v2/pages`, ...).
pub fn register_rest_post_field<C: ExtensionContext>(
    cx: &mut C,
    reg: RestPostFieldRegistration<C>,
) {
    cx.extensions().register_rest_post_field(reg);
}

/// Install the active request-scoped [`SecurityPolicy`].
pub fn set_security_policy<C: ExtensionContext>(cx: &mut C, policy: SecurityPolicy) {
    cx.extensions().security_policy = Some(policy);
}

/// Install the active process-wide [`SecurityGate`] handler.
pub fn set_security_gate<C: ExtensionContext>(cx: &mut C, gate: Arc<dyn SecurityGate>) {
    cx.extensions().security_gate = Some(gate);
}

fn php_array_str(arr: &PhpArray, name: &str) -> Option<String> {
    match arr.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(bytes)) => Some(String::from_utf8_lossy(bytes).into_owned()),
        Some(Value::Int(n)) => Some(n.to_string()),
        Some(Value::Float(f)) => Some(f.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct DummyCtx {
        ext: ExtensionRegistry<Self>,
        shortcode_tags: Vec<String>,
    }

    impl ExtensionContext for DummyCtx {
        fn extensions(&mut self) -> &mut ExtensionRegistry<Self> {
            &mut self.ext
        }
        fn extensions_ref(&self) -> &ExtensionRegistry<Self> {
            &self.ext
        }
        fn on_register_shortcode(&mut self, tag: &str) {
            self.shortcode_tags.push(tag.to_owned());
        }
    }

    #[test]
    fn extension_registry_registers_and_invokes_all_four_points() {
        let mut cx = DummyCtx::default();
        assert!(cx.extensions_ref().is_empty());

        register_admin_page(
            &mut cx,
            AdminPageRegistration {
                meta: AdminPageMeta {
                    slug: "my-plugin".into(),
                    page_title: "My Plugin".into(),
                    menu_title: "My Plugin".into(),
                    capability: "manage_options".into(),
                    icon: "dashicons-admin-generic".into(),
                    position: 80,
                },
                handler: Arc::new(|_cx, req| {
                    AdminPageResponse::Html(format!("<p>method={}</p>", req.method))
                }),
            },
        );
        let page = cx.extensions_ref().find_admin_page("my-plugin").unwrap();
        let resp = (page.handler)(
            &mut cx,
            &AdminPageRequest {
                method: "GET".into(),
                ..Default::default()
            },
        );
        assert_eq!(resp, AdminPageResponse::Html("<p>method=GET</p>".into()));

        register_meta_box(
            &mut cx,
            MetaBoxRegistration {
                id: "my-box".into(),
                title: "My Box".into(),
                post_types: vec!["post".into()],
                context: "normal".into(),
                render: Arc::new(|_cx, post| format!("<div>post={}</div>", post.id)),
                save_post: None,
            },
        );
        assert_eq!(cx.extensions_ref().meta_boxes_for("post").len(), 1);
        assert_eq!(cx.extensions_ref().meta_boxes_for("page").len(), 0);

        register_block_bindings_source(
            &mut cx,
            BlockBindingSource {
                name: "demo/field".into(),
                label: "Demo".into(),
                get_value: Arc::new(|_cx, _args, _ctx, attr| {
                    Some(Value::String(format!("bound:{attr}").into_bytes()))
                }),
            },
        );
        let src = cx
            .extensions_ref()
            .find_block_binding_source("demo/field")
            .unwrap();
        assert_eq!(
            (src.get_value)(&mut cx, &PhpArray::new(), &PhpArray::new(), "content"),
            Some(Value::String(b"bound:content".to_vec()))
        );

        register_shortcode(
            &mut cx,
            "demo_sc",
            Arc::new(|_cx, _atts, _content, tag| format!("ran:{tag}")),
        );
        assert_eq!(cx.shortcode_tags, vec!["demo_sc".to_owned()]);
        let sc = cx.extensions_ref().find_shortcode("demo_sc").unwrap();
        assert_eq!(
            (sc.callback)(&mut cx, &PhpArray::new(), None, "demo_sc"),
            "ran:demo_sc"
        );

        register_rest_post_field(
            &mut cx,
            RestPostFieldRegistration {
                field_name: "demo_meta".into(),
                post_types: vec!["post".into(), "page".into()],
                get_callback: Arc::new(|_cx, id, pt| {
                    Some(Value::String(format!("{pt}:{id}").into_bytes()))
                }),
                update_callback: None,
            },
        );
        let fields = cx.extensions_ref().rest_post_fields_for("post");
        assert_eq!(fields.len(), 1);
        assert_eq!(
            (fields[0].get_callback)(&mut cx, 7, "post"),
            Some(Value::String(b"post:7".to_vec()))
        );
    }
}
