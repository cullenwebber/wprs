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

/// Metadata for a plugin-registered `wp-admin` top-level or submenu page.
///
/// With `parent_slug: None` the page is a top-level menu (`add_menu_page`); with
/// `parent_slug: Some(slug)` it is a submenu entry under that top-level page
/// (`add_submenu_page`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AdminPageMeta {
    /// Query slug in `/wp-admin/admin.php?page=<slug>`.
    pub slug: String,
    /// Optional parent top-level page slug (e.g. `Some("wprs-commerce")`) for submenus.
    pub parent_slug: Option<String>,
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
    /// Label of the first submenu item that repeats a top-level page with
    /// children (WordPress shows the parent's own title when `None`).
    pub submenu_title: Option<String>,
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
    /// Rich HTML page rendered inside the standard WordPress admin chrome with
    /// extra `<body>` classes, `<head>` tags (stylesheets, inline settings, scripts),
    /// and footer script tags.
    Page {
        body_classes: Vec<String>,
        head_html: String,
        content: String,
        footer_html: String,
    },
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

/// Callback rendering the inner HTML of a plugin Dashboard widget.
pub type DashboardWidgetRenderFn<C> = Arc<dyn Fn(&mut C) -> String + Send + Sync>;

/// Registration for a `wp-admin/index.php` Dashboard widget (`wp_add_dashboard_widget`).
pub struct DashboardWidgetRegistration<C> {
    /// Widget (meta box) ID, e.g. `"wp_mail_smtp_reports_widget_lite"`.
    pub id: String,
    /// Widget title shown in the postbox header.
    pub title: String,
    /// Capability required to see the widget.
    pub capability: String,
    pub render: DashboardWidgetRenderFn<C>,
}

impl<C> Clone for DashboardWidgetRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            title: self.title.clone(),
            capability: self.capability.clone(),
            render: Arc::clone(&self.render),
        }
    }
}

impl<C> fmt::Debug for DashboardWidgetRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DashboardWidgetRegistration")
            .field("id", &self.id)
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

/// Incoming request passed to a plugin REST route handler.
#[derive(Debug, Clone, Default)]
pub struct RestRouteRequest {
    /// Upper-case HTTP method (`GET`, `POST`, `DELETE`, ...).
    pub method: String,
    /// Full matched route (e.g. `/wp-mail-smtp/v1/logs/5`).
    pub route: String,
    /// Named path captures from the route pattern (e.g. `id => 5`).
    pub url_params: Vec<(String, String)>,
    /// Query string parameters (`$_GET`).
    pub query: PhpArray,
    /// Raw request body.
    pub body: Vec<u8>,
    /// Request `Content-Type` header, if any.
    pub content_type: Option<String>,
}

impl RestRouteRequest {
    /// A named URL capture (`(?P<id>\d+)`).
    pub fn url_param(&self, name: &str) -> Option<&str> {
        self.url_params
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// A query string parameter.
    pub fn query_str(&self, name: &str) -> Option<String> {
        php_array_str(&self.query, name)
    }

    /// The JSON body (or form-encoded body as a flat JSON object), else `Null`.
    pub fn json_body(&self) -> serde_json::Value {
        let ct = self
            .content_type
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if ct.starts_with("application/x-www-form-urlencoded") {
            let parsed = wprs_php::functions::parse_str_arrays(&self.body);
            let mut map = serde_json::Map::new();
            for (key, value) in parsed.iter() {
                let key = match key {
                    Key::String(k) => String::from_utf8_lossy(k).into_owned(),
                    Key::Int(n) => n.to_string(),
                };
                if let Value::String(v) = value {
                    map.insert(
                        key,
                        serde_json::Value::String(String::from_utf8_lossy(v).into_owned()),
                    );
                }
            }
            return serde_json::Value::Object(map);
        }
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }

    /// A parameter from the URL captures, JSON/form body, or query string (in that order).
    pub fn param(&self, name: &str) -> Option<serde_json::Value> {
        if let Some(v) = self.url_param(name) {
            return Some(serde_json::Value::String(v.to_owned()));
        }
        if let serde_json::Value::Object(map) = self.json_body()
            && let Some(v) = map.get(name)
        {
            return Some(v.clone());
        }
        self.query_str(name).map(serde_json::Value::String)
    }
}

/// Response returned by a plugin REST route handler.
#[derive(Debug, Clone, PartialEq)]
pub struct RestRouteResponse {
    pub status: u16,
    pub data: serde_json::Value,
    /// Extra response headers (e.g. `X-WP-Total`).
    pub headers: Vec<(String, String)>,
}

impl RestRouteResponse {
    /// `200 OK` with `data`.
    pub fn ok(data: serde_json::Value) -> Self {
        Self {
            status: 200,
            data,
            headers: Vec::new(),
        }
    }

    /// A `WP_Error`-shaped REST error (`{code, message, data: {status}}`).
    pub fn error(status: u16, code: &str, message: &str) -> Self {
        Self {
            status,
            data: serde_json::json!({
                "code": code,
                "message": message,
                "data": { "status": status },
            }),
            headers: Vec::new(),
        }
    }
}

/// Named path captures of a matched REST route (`(name, value)` pairs).
pub type RouteCaptures = Vec<(String, String)>;

/// Callback handling a pattern-matched plugin REST route.
pub type PatternRestRouteHandler<C> =
    Arc<dyn Fn(&mut C, &RestRouteRequest) -> RestRouteResponse + Send + Sync>;

/// Registration for a pattern-matched plugin REST route (`register_rest_pattern_route`).
pub struct PatternRestRouteRegistration<C> {
    /// Namespace without slashes (e.g. `"wp-mail-smtp/v1"`).
    pub namespace: String,
    /// Route pattern after the namespace, WordPress style
    /// (e.g. `"/logs/(?P<id>[\\d]+)"`). Each `(?P<name>...)` group captures
    /// exactly one path segment.
    pub route: String,
    /// Allowed methods (`GET`, `POST`, `PUT`, `PATCH`, `DELETE`).
    pub methods: Vec<String>,
    /// `permission_callback` as a capability check (`None` = public).
    pub capability: Option<String>,
    pub handler: PatternRestRouteHandler<C>,
}

impl<C> Clone for PatternRestRouteRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            namespace: self.namespace.clone(),
            route: self.route.clone(),
            methods: self.methods.clone(),
            capability: self.capability.clone(),
            handler: Arc::clone(&self.handler),
        }
    }
}

impl<C> fmt::Debug for PatternRestRouteRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatternRestRouteRegistration")
            .field("namespace", &self.namespace)
            .field("route", &self.route)
            .field("methods", &self.methods)
            .finish_non_exhaustive()
    }
}

impl<C> PatternRestRouteRegistration<C> {
    /// Full pattern `/<namespace><route>`.
    pub fn full_pattern(&self) -> String {
        format!(
            "/{}/{}",
            self.namespace.trim_matches('/'),
            self.route.trim_start_matches('/')
        )
        .trim_end_matches('/')
        .to_owned()
    }

    /// Zero-allocation iterator over normalized path segments of `/<namespace><route>`.
    fn pattern_segments(&self) -> impl Iterator<Item = &str> {
        let ns = self.namespace.trim_matches('/');
        let rt = self.route.trim_matches('/');
        let ns_iter = (!ns.is_empty())
            .then(|| ns.split('/'))
            .into_iter()
            .flatten();
        let rt_iter = (!rt.is_empty())
            .then(|| rt.split('/'))
            .into_iter()
            .flatten();
        let empty_fallback = (ns.is_empty() && rt.is_empty()).then_some("").into_iter();
        ns_iter.chain(rt_iter).chain(empty_fallback)
    }

    /// Allocation-free check for whether two registrations normalize to the same [`Self::full_pattern`].
    fn same_pattern(&self, other: &Self) -> bool {
        if self.namespace == other.namespace && self.route == other.route {
            return true;
        }
        self.namespace.trim_matches('/').is_empty() == other.namespace.trim_matches('/').is_empty()
            && self.pattern_segments().eq(other.pattern_segments())
    }

    /// Match `path` (e.g. `/wp-mail-smtp/v1/logs/5`) against this route,
    /// returning the named captures on success.
    pub fn match_path(&self, path: &str) -> Option<Vec<(String, String)>> {
        match_route_segments(self.pattern_segments(), path.trim_matches('/').split('/'))
    }
}

fn match_route_segments<'a>(
    mut pat: impl Iterator<Item = &'a str>,
    mut got: impl Iterator<Item = &'a str>,
) -> Option<Vec<(String, String)>> {
    let mut captures = Vec::new();
    loop {
        match (pat.next(), got.next()) {
            (Some(p), Some(g)) => {
                if let Some(rest) = p.strip_prefix("(?P<") {
                    let (name, regex) = rest.split_once('>')?;
                    if g.is_empty() {
                        return None;
                    }
                    if regex.contains("\\d") && !g.bytes().all(|b| b.is_ascii_digit()) {
                        return None;
                    }
                    captures.push((name.to_owned(), g.to_owned()));
                } else if p != g {
                    return None;
                }
            }
            (None, None) => return Some(captures),
            _ => return None,
        }
    }
}

/// Segment-wise WordPress route matcher: literal segments match exactly and a
/// `(?P<name>regex)` segment captures one non-empty segment. A `[\d]`/`\d`
/// regex restricts the capture to ASCII digits.
pub fn match_route_pattern(pattern: &str, path: &str) -> Option<Vec<(String, String)>> {
    match_route_segments(
        pattern.trim_matches('/').split('/'),
        path.trim_matches('/').split('/'),
    )
}

/// Output of a plugin WP-CLI command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliOutcome {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CliOutcome {
    /// Exit 0 with `stdout`.
    pub fn success(stdout: impl Into<String>) -> Self {
        Self {
            exit_code: 0,
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    /// Exit 1 with `Error: <message>` on stderr (WP_CLI::error).
    pub fn error(message: impl AsRef<str>) -> Self {
        Self {
            exit_code: 1,
            stdout: String::new(),
            stderr: format!("Error: {}\n", message.as_ref()),
        }
    }
}

/// Positional arguments and `--key[=value]` associative arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliArgs {
    pub positional: Vec<String>,
    /// `--key=value` pairs; bare flags carry `None`.
    pub assoc: Vec<(String, Option<String>)>,
}

impl CliArgs {
    /// Parse WP-CLI style argv (`a b --x=1 --flag`).
    pub fn parse(argv: &[String]) -> Self {
        let mut out = Self::default();
        for arg in argv {
            match arg.strip_prefix("--").filter(|r| !r.is_empty()) {
                Some(rest) => match rest.split_once('=') {
                    Some((k, v)) => out.assoc.push((k.to_owned(), Some(v.to_owned()))),
                    None => out.assoc.push((rest.to_owned(), None)),
                },
                None => out.positional.push(arg.clone()),
            }
        }
        out
    }

    /// `--name=value`.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.assoc
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.as_deref())
    }

    /// `--name` present (as a flag or with any value other than `0`/`false`).
    pub fn flag(&self, name: &str) -> bool {
        self.assoc
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .is_some_and(|(_, v)| !matches!(v.as_deref(), Some("0") | Some("false") | Some("no")))
    }
}

/// Callback running a structured plugin WP-CLI command (`wprs wp <name> ...`).
pub type StructuredCliCommandHandler<C> = Arc<dyn Fn(&mut C, &CliArgs) -> CliOutcome + Send + Sync>;

/// Registration for a structured top-level plugin WP-CLI command (`WP_CLI::add_command`).
pub struct StructuredCliCommandRegistration<C> {
    /// Top-level command name (e.g. `"smtp"` for `wprs wp smtp ...`).
    pub name: String,
    /// One-line description for `wp help`.
    pub description: String,
    pub handler: StructuredCliCommandHandler<C>,
}

impl<C> Clone for StructuredCliCommandRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            description: self.description.clone(),
            handler: Arc::clone(&self.handler),
        }
    }
}

impl<C> fmt::Debug for StructuredCliCommandRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StructuredCliCommandRegistration")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Callback replacing `wp_mail()`'s transport step (see [`wprs_mail::delivery`]).
pub type MailHandlerFn<C> =
    Arc<dyn Fn(&mut C, &wprs_mail::OutgoingMail) -> wprs_mail::DeliveryResult + Send + Sync>;

/// A value bound into a plugin `INSERT` ([`PluginHost::host_db_insert`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostDbField {
    Text(String),
    Int(i64),
}

/// One result row: `(column, value)` pairs; SQL `NULL` is `None`.
pub type HostDbRow = Vec<(String, Option<Vec<u8>>)>;

/// An outbound HTTP request made by a plugin ([`PluginHost::host_http_request`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostHttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Timeout in seconds.
    pub timeout: u64,
}

/// An HTTP response returned to a plugin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostHttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HostHttpResponse {
    /// Case-insensitive response header lookup.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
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

/// Compact user summary exposed to compiled plugins via [`PluginHost`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostUserInfo {
    pub id: u64,
    pub login: String,
    pub email: String,
    pub display_name: String,
}

/// Incoming REST API request passed to a plugin REST namespace handler.
#[derive(Debug, Clone, Default)]
pub struct PluginRestRequest {
    /// HTTP method (`GET`, `POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS`).
    pub method: String,
    /// Normalized REST route starting with `/` (e.g. `"/wc/v3/products/42"`).
    pub route: String,
    /// Parsed query string parameters (`$_GET`).
    pub query: PhpArray,
    /// Raw request body bytes.
    pub body: Vec<u8>,
    /// Request `Content-Type` header if present.
    pub content_type: Option<String>,
    /// Request headers (lowercase header names).
    pub headers: Vec<(String, String)>,
    /// Request cookies `(name, value)`.
    pub cookies: Vec<(String, String)>,
}

impl PluginRestRequest {
    pub fn query_str(&self, name: &str) -> Option<String> {
        php_array_str(&self.query, name)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// HTTP response returned by a plugin REST namespace handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRestResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl PluginRestResponse {
    pub fn json(status: u16, body: String) -> Self {
        Self {
            status,
            headers: vec![(
                "Content-Type".into(),
                "application/json; charset=UTF-8".into(),
            )],
            body: body.into_bytes(),
        }
    }
}

/// Callback type for handling requests under a plugin REST namespace prefix.
pub type RestRouteHandler<C> =
    Arc<dyn Fn(&mut C, &PluginRestRequest) -> Option<PluginRestResponse> + Send + Sync>;

/// Registration for a plugin REST API namespace prefix (e.g. `"/wc/v3"`).
pub struct RestRouteRegistration<C> {
    pub namespace: String,
    pub handler: RestRouteHandler<C>,
}

impl<C> Clone for RestRouteRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            namespace: self.namespace.clone(),
            handler: Arc::clone(&self.handler),
        }
    }
}

impl<C> fmt::Debug for RestRouteRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RestRouteRegistration")
            .field("namespace", &self.namespace)
            .finish_non_exhaustive()
    }
}

/// Incoming front-end HTTP request passed to a plugin route handler.
#[derive(Debug, Clone, Default)]
pub struct PluginFrontendRequest {
    pub method: String,
    pub path: String,
    pub raw_query: String,
    pub query: PhpArray,
    pub post: PhpArray,
    pub body: Vec<u8>,
    pub content_type: Option<String>,
    pub headers: Vec<(String, String)>,
    pub cookies: Vec<(String, String)>,
}

impl PluginFrontendRequest {
    pub fn get_str(&self, name: &str) -> Option<String> {
        php_array_str(&self.query, name)
    }

    pub fn post_str(&self, name: &str) -> Option<String> {
        php_array_str(&self.post, name)
    }

    pub fn param_str(&self, name: &str) -> Option<String> {
        self.post_str(name).or_else(|| self.get_str(name))
    }

    pub fn is_post(&self) -> bool {
        self.method.eq_ignore_ascii_case("POST")
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// HTTP response returned by a plugin front-end route handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginFrontendResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl PluginFrontendResponse {
    pub fn html(status: u16, html: String) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "text/html; charset=UTF-8".into())],
            body: html.into_bytes(),
        }
    }

    pub fn redirect(location: String) -> Self {
        Self {
            status: 302,
            headers: vec![
                ("Location".into(), location),
                (
                    "Cache-Control".into(),
                    "no-cache, must-revalidate, max-age=0, no-store, private".into(),
                ),
            ],
            body: Vec::new(),
        }
    }

    pub fn with_cookie(mut self, set_cookie: String) -> Self {
        self.headers.push(("Set-Cookie".into(), set_cookie));
        self
    }
}

/// Callback type for handling front-end routes in a plugin.
pub type FrontendRouteHandler<C> =
    Arc<dyn Fn(&mut C, &PluginFrontendRequest) -> Option<PluginFrontendResponse> + Send + Sync>;

/// Pre-built immutable group of dynamic blocks that a plugin can attach to
/// [`ExtensionRegistry`] in O(1) via a single `Arc::clone` per request.
pub struct SharedDynamicBlockGroup<C> {
    /// Optional block-name prefixes (e.g. `&["woocommerce/", "wprs-commerce/"]`).
    /// When non-empty, lookups for names not starting with any prefix skip this
    /// group in O(1) without scanning `blocks`.
    pub prefixes: &'static [&'static str],
    pub blocks: Vec<DynamicBlockRegistration<C>>,
}

impl<C> fmt::Debug for SharedDynamicBlockGroup<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedDynamicBlockGroup")
            .field("prefixes", &self.prefixes)
            .field("blocks", &self.blocks.len())
            .finish()
    }
}

/// Pre-built immutable group of shortcodes that a plugin can attach to
/// [`ExtensionRegistry`] in O(1) via a single `Arc::clone` per request.
pub struct SharedShortcodeGroup<C> {
    pub tags: &'static [&'static str],
    pub shortcodes: Vec<ShortcodeRegistration<C>>,
}

impl<C> fmt::Debug for SharedShortcodeGroup<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedShortcodeGroup")
            .field("tags", &self.tags.len())
            .field("shortcodes", &self.shortcodes.len())
            .finish()
    }
}

/// Registration for a plugin front-end route handler.
pub struct FrontendRouteRegistration<C> {
    pub name: String,
    /// Optional zero-allocation `(path, raw_query) -> bool` prefilter checked
    /// before materializing [`PluginFrontendRequest`] headers/cookies/body.
    pub matches: Option<fn(&str, &str) -> bool>,
    pub handler: FrontendRouteHandler<C>,
}

impl<C> Clone for FrontendRouteRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            matches: self.matches,
            handler: Arc::clone(&self.handler),
        }
    }
}

impl<C> fmt::Debug for FrontendRouteRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrontendRouteRegistration")
            .field("name", &self.name)
            .field("has_matcher", &self.matches.is_some())
            .finish_non_exhaustive()
    }
}

/// Describes which WordPress request surface is currently executing so compiled
/// and drop-in plugins can skip registering irrelevant subsystems (e.g. skip
/// wp-admin screens on public storefront pages, or skip WP-CLI commands during
/// HTTP requests). Defaults to [`RequestSurface::ALL`] for unit tests and CLI
/// contexts where all hooks/registrations should be visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestSurface {
    pub admin: bool,
    pub ajax: bool,
    pub rest: bool,
    pub cli: bool,
    pub cron: bool,
    pub frontend: bool,
    pub search: bool,
}

impl RequestSurface {
    pub const ALL: Self = Self {
        admin: true,
        ajax: true,
        rest: true,
        cli: true,
        cron: true,
        frontend: true,
        search: true,
    };

    /// Classify an HTTP request from its normalized path and raw query string.
    pub fn from_http(path: &str, query: &str) -> Self {
        let is_ajax = path == "/wp-admin/admin-ajax.php";
        let is_admin = path.starts_with("/wp-admin/") || path == "/wp-admin";
        let is_rest = path.starts_with("/wp-json/")
            || path == "/wp-json"
            || query
                .split('&')
                .any(|kv| kv.starts_with("rest_route=") && kv.len() > "rest_route=".len());
        let is_cron = path == "/wp-cron.php";
        let is_frontend = !is_admin && !is_rest && !is_cron;
        let is_search = is_frontend
            && query
                .split('&')
                .any(|kv| kv.starts_with("s=") && kv.len() > "s=".len());
        Self {
            admin: is_admin,
            ajax: is_ajax,
            rest: is_rest,
            cli: false,
            cron: is_cron,
            frontend: is_frontend,
            search: is_search,
        }
    }
}

impl Default for RequestSurface {
    fn default() -> Self {
        Self::ALL
    }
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

    /// Request surface hint for lazy subsystem registration during `Plugin::load`.
    fn host_request_surface(&self) -> RequestSurface {
        RequestSurface::ALL
    }

    fn host_current_post_id(&mut self) -> Option<i64> {
        None
    }
    fn host_post_type(&mut self, _post_id: i64) -> Option<String> {
        None
    }
    fn host_get_post_meta(&mut self, _post_id: i64, _key: &str) -> Option<String> {
        None
    }
    fn host_get_post_meta_batch(
        &mut self,
        _post_ids: &[i64],
        _keys: &[String],
    ) -> Result<serde_json::Value, String> {
        Err("batched post metadata unavailable".into())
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
    fn host_theme_json_dirs(&mut self) -> Vec<PathBuf> {
        Vec::new()
    }
    /// Root installation directory on disk (when serving from a filesystem root).
    fn host_install_root(&self) -> Option<PathBuf> {
        None
    }

    // --- Extended database, session, user, mail, and HTTP capabilities ---

    /// Active database driver name: `"sqlite"`, `"postgres"`, or `"mysql"`.
    fn host_db_driver(&self) -> &'static str {
        "sqlite"
    }
    /// Active WordPress table prefix (e.g. `"wp_"`).
    fn host_table_prefix(&self) -> String {
        "wp_".into()
    }
    /// SQL-escape a string value for inclusion inside single quotes.
    ///
    /// Escapes MySQL-style backslash sequences unconditionally because `wprs-db`'s
    /// dialect tokenizer parses backslash escapes across MySQL, SQLite, and Postgres.
    fn host_esc_sql(&self, value: &str) -> String {
        let mut out = String::with_capacity(value.len());
        for ch in value.chars() {
            match ch {
                '\0' => out.push_str("\\0"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\\' => out.push_str("\\\\"),
                '\'' => out.push_str("\\'"),
                '"' => out.push_str("\\\""),
                '\x1a' => out.push_str("\\Z"),
                other => out.push(other),
            }
        }
        out
    }
    /// Run a SELECT query and return rows as column-name -> optional UTF-8 string maps.
    fn host_db_query(
        &mut self,
        _sql: &str,
    ) -> Result<Vec<HashMap<String, Option<String>>>, String> {
        Err("database queries unavailable".into())
    }
    /// `$wpdb->get_results( $sql, ARRAY_A )` returning raw ordered `(column, bytes)` rows.
    fn host_db_query_raw(&mut self, _sql: &str) -> Result<Vec<HostDbRow>, String> {
        Err("database queries unavailable".into())
    }
    /// Execute a DDL/DML statement (CREATE TABLE, INSERT, UPDATE, DELETE).
    fn host_db_execute(&mut self, _sql: &str) -> Result<u64, String> {
        Err("database writes unavailable".into())
    }
    /// `$wpdb->insert( $prefix . $table, $fields )` with bound values; returns the insert ID.
    /// `table` is the unprefixed table name (e.g. `wpmailsmtp_emails_log`).
    fn host_db_insert(
        &mut self,
        _table: &str,
        _fields: &[(&str, HostDbField)],
    ) -> Result<u64, String> {
        Err("database inserts unavailable".into())
    }
    /// `wp_remote_request()` for plugin HTTP API calls.
    fn host_http_request(
        &mut self,
        _request: &HostHttpRequest,
    ) -> Result<HostHttpResponse, String> {
        Err("outbound HTTP unavailable".into())
    }
    /// `wp_mail( $to, $subject, $message, $headers, $attachments )`.
    fn host_wp_mail(
        &mut self,
        _to: &[String],
        _subject: &str,
        _message: &str,
        _headers: &[String],
        _attachments: &[String],
    ) -> Result<bool, String> {
        Err("wp_mail unavailable".into())
    }
    /// A `wp-config.php` constant from `[wordpress]` in wprs.toml (e.g. `WPMS_ON`).
    fn host_constant(&mut self, _name: &str) -> Option<String> {
        None
    }
    /// `wp_salt( $scheme )` (e.g. `"auth"`, `"nonce"`).
    fn host_salt(&mut self, _scheme: &str) -> String {
        String::new()
    }
    /// Current Unix time (`&mut self` variant for hosts with a controllable clock).
    fn host_now(&mut self) -> i64 {
        self.host_unix_time()
    }
    /// `get_bloginfo( 'name' )` via options.
    fn host_blog_name(&mut self) -> String {
        wprs_options::get(self, "blogname", None)
            .ok()
            .and_then(|v| match v {
                Value::String(b) => Some(String::from_utf8_lossy(&b).into_owned()),
                _ => None,
            })
            .unwrap_or_default()
    }
    /// Currently authenticated user ID (`0` when anonymous).
    fn host_current_user_id(&self) -> u64 {
        0
    }
    /// Look up basic metadata for a registered user ID.
    fn host_user_info(&mut self, _user_id: u64) -> Option<HostUserInfo> {
        None
    }
    /// Request cookies `(name, value)`.
    fn host_cookies(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    /// Look up a captured HTTP request header (case-insensitive).
    fn host_request_header(&self, _name: &str) -> Option<String> {
        None
    }
    /// Current Unix timestamp in seconds.
    fn host_unix_time(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }
    /// Site name (`blogname` option).
    fn host_blogname(&mut self) -> String {
        "WPRS".into()
    }
    /// Site administrator email (`admin_email` option).
    fn host_admin_email(&mut self) -> String {
        "admin@example.com".into()
    }
    /// Send a transactional email via the host's `wp_mail` transport.
    fn host_send_mail(
        &mut self,
        _to: &str,
        _subject: &str,
        _body: &str,
        _headers: &[String],
    ) -> Result<bool, String> {
        Ok(false)
    }
    /// Perform an outbound HTTP POST request (e.g. payment gateways or webhooks).
    fn host_http_post(
        &mut self,
        _url: &str,
        _headers: &[(String, String)],
        _body: &[u8],
    ) -> Result<(u16, Vec<u8>), String> {
        Err("outbound HTTP unavailable".into())
    }
    /// Perform an outbound HTTP GET request (e.g. payment verification).
    fn host_http_get(
        &mut self,
        _url: &str,
        _headers: &[(String, String)],
    ) -> Result<(u16, Vec<u8>), String> {
        Err("outbound HTTP unavailable".into())
    }
    /// Create a WordPress user account (for checkout registration & customer CRUD).
    fn host_create_user(
        &mut self,
        _login: &str,
        _email: &str,
        _password: &str,
        _role: &str,
    ) -> Result<u64, String> {
        Err("user creation unavailable".into())
    }
    /// Update a WordPress user's email and/or display name.
    fn host_update_user(
        &mut self,
        _user_id: u64,
        _email: Option<&str>,
        _display_name: Option<&str>,
    ) -> Result<(), String> {
        Err("user update unavailable".into())
    }
    /// List registered WordPress users.
    fn host_list_users(&mut self, _limit: usize) -> Vec<HostUserInfo> {
        Vec::new()
    }
    /// List uploaded media attachments (for Media Library pickers in admin UI).
    fn host_list_media(&mut self, _limit: usize) -> Vec<HostAttachmentInfo> {
        Vec::new()
    }
    /// Ensure a WordPress role exists with the given capability set (idempotent).
    fn host_ensure_role(
        &mut self,
        _slug: &str,
        _display_name: &str,
        _caps: &[&str],
    ) -> Result<(), String> {
        Ok(())
    }
    /// Update a WordPress user's password (for My Account self-service).
    fn host_update_user_password(
        &mut self,
        _user_id: u64,
        _new_password: &str,
    ) -> Result<(), String> {
        Err("password update unavailable".into())
    }
    /// Verify a plaintext password against a WordPress user's stored password hash.
    fn host_verify_user_password(&mut self, _user_id: u64, _password: &str) -> bool {
        false
    }
    /// Render the active WordPress theme's header & footer HTML fragments `(header_html, footer_html)`
    /// so plugin front-end routes can seamlessly match the active block theme.
    fn host_theme_header_footer(&mut self) -> Option<(String, String)> {
        None
    }
    /// Render the active WordPress block theme's `<head>` styles, `<header>`, and `<footer>`
    /// as `(head_styles_html, header_html, footer_html)` so plugin pages inherit full theme styling.
    fn host_theme_chrome(&mut self) -> Option<(String, String, String)> {
        self.host_theme_header_footer()
            .map(|(h, f)| (String::new(), h, f))
    }
    /// Render the logged-in WordPress front-end admin bar as
    /// `(head_styles_html, toolbar_html, footer_scripts_html)` when enabled for the current user.
    fn host_frontend_admin_bar(&mut self) -> Option<(String, String, String)> {
        None
    }

    // --- Core WordPress APIs ---
    //
    // Each method is the WordPress function it names, with PHP's arguments and
    // PHP's return value (`Value` holds what the function returns). The server
    // answers from its own core ports, so plugins never write core SQL. A host
    // without the API answers as WordPress does for a missing object.

    /// `get_post( $post_id )`: the `WP_Post` object (filter `raw`), or None.
    fn host_get_post(&mut self, _post_id: i64) -> Option<Value> {
        None
    }
    /// `get_posts( $args )` (a `WP_Query` with `suppress_filters` defaulting
    /// to true): `WP_Post` objects, or what `fields` asks for.
    fn host_get_posts(&mut self, _args: &Value) -> Value {
        Value::Array(PhpArray::new())
    }
    /// `wp_insert_post( $postarr, $wp_error, $fire_after_hooks )`: the post ID,
    /// or 0 / a `WP_Error` object on failure.
    fn host_wp_insert_post(
        &mut self,
        _postarr: &Value,
        _wp_error: bool,
        _fire_after_hooks: bool,
    ) -> Value {
        Value::Int(0)
    }
    /// `wp_update_post( $postarr, $wp_error, $fire_after_hooks )`.
    fn host_wp_update_post(
        &mut self,
        _postarr: &Value,
        _wp_error: bool,
        _fire_after_hooks: bool,
    ) -> Value {
        Value::Int(0)
    }
    /// `wp_delete_post( $post_id, $force_delete )`: the deleted `WP_Post`,
    /// false, or null.
    fn host_wp_delete_post(&mut self, _post_id: i64, _force_delete: bool) -> Value {
        Value::Null
    }
    /// `wp_trash_post( $post_id )`: the trashed `WP_Post`, false, or null.
    fn host_wp_trash_post(&mut self, _post_id: i64) -> Value {
        Value::Bool(false)
    }
    /// `wp_untrash_post( $post_id )`: the untrashed `WP_Post`, false, or null.
    fn host_wp_untrash_post(&mut self, _post_id: i64) -> Value {
        Value::Bool(false)
    }
    /// `register_post_type( $post_type, $args )`: the `WP_Post_Type` object or
    /// a `WP_Error` object.
    fn host_register_post_type(&mut self, _post_type: &str, _args: &Value) -> Value {
        Value::Bool(false)
    }
    /// `register_taxonomy( $taxonomy, $object_type, $args )`: the
    /// `WP_Taxonomy` object or a `WP_Error` object.
    fn host_register_taxonomy(
        &mut self,
        _taxonomy: &str,
        _object_type: &Value,
        _args: &Value,
    ) -> Value {
        Value::Bool(false)
    }
    /// `post_type_exists( $post_type )`.
    fn host_post_type_exists(&mut self, _post_type: &str) -> bool {
        false
    }
    /// `get_post_type_object( $post_type )`: the `WP_Post_Type` object.
    fn host_get_post_type_object(&mut self, _post_type: &str) -> Option<Value> {
        None
    }
    /// `get_post_types( $args, $output, $operator )`.
    fn host_get_post_types(&mut self, _args: &Value, _output: &str, _operator: &str) -> Value {
        Value::Array(PhpArray::new())
    }
    /// `taxonomy_exists( $taxonomy )`.
    fn host_taxonomy_exists(&mut self, _taxonomy: &str) -> bool {
        false
    }
    /// `get_taxonomy( $taxonomy )`: the `WP_Taxonomy` object.
    fn host_get_taxonomy(&mut self, _taxonomy: &str) -> Option<Value> {
        None
    }
    /// `get_taxonomies( $args, $output, $operator )`.
    fn host_get_taxonomies(&mut self, _args: &Value, _output: &str, _operator: &str) -> Value {
        Value::Array(PhpArray::new())
    }
    /// `get_queried_object()` for the current request's main query: a
    /// `WP_Post`, `WP_Term` or `WP_User` object, or null.
    fn host_get_queried_object(&mut self) -> Value {
        Value::Null
    }
    /// `get_queried_object_id()`.
    fn host_get_queried_object_id(&mut self) -> i64 {
        0
    }
    /// `register_post_status( $post_status, $args )`: the status object.
    fn host_register_post_status(&mut self, _post_status: &str, _args: &Value) -> Value {
        Value::Null
    }
    /// `get_metadata( $meta_type, $object_id, $meta_key, $single )`.
    fn host_get_metadata(
        &mut self,
        _meta_type: &str,
        _object_id: i64,
        _meta_key: &str,
        single: bool,
    ) -> Value {
        if single {
            Value::String(Vec::new())
        } else {
            Value::Array(PhpArray::new())
        }
    }
    /// `get_metadata_raw( $meta_type, $object_id, $meta_key, $single )`: null
    /// when the object has no such key.
    fn host_get_metadata_raw(
        &mut self,
        _meta_type: &str,
        _object_id: i64,
        _meta_key: &str,
        _single: bool,
    ) -> Value {
        Value::Null
    }
    /// `metadata_exists( $meta_type, $object_id, $meta_key )`.
    fn host_metadata_exists(&mut self, _meta_type: &str, _object_id: i64, _meta_key: &str) -> bool {
        false
    }
    /// `add_metadata( $meta_type, $object_id, $meta_key, $meta_value, $unique )`:
    /// the meta ID or false. `meta_key` and `meta_value` are slashed, as in PHP.
    fn host_add_metadata(
        &mut self,
        _meta_type: &str,
        _object_id: i64,
        _meta_key: &str,
        _meta_value: &Value,
        _unique: bool,
    ) -> Value {
        Value::Bool(false)
    }
    /// `update_metadata( $meta_type, $object_id, $meta_key, $meta_value,
    /// $prev_value )`: a new meta ID, true, or false. Slashed input.
    fn host_update_metadata(
        &mut self,
        _meta_type: &str,
        _object_id: i64,
        _meta_key: &str,
        _meta_value: &Value,
        _prev_value: &Value,
    ) -> Value {
        Value::Bool(false)
    }
    /// `delete_metadata( $meta_type, $object_id, $meta_key, $meta_value,
    /// $delete_all )`. Slashed input.
    fn host_delete_metadata(
        &mut self,
        _meta_type: &str,
        _object_id: i64,
        _meta_key: &str,
        _meta_value: &Value,
        _delete_all: bool,
    ) -> bool {
        false
    }
}

/// Callback for a plugin-registered WP-CLI command namespace (e.g. `wprs wp wc ...`).
///
/// Arguments: `(ctx, positional_args, named_flags)`.
/// Returns `Ok(stdout)` or `Err(stderr_message)`.
pub type CliCommandHandler<C> = Arc<
    dyn Fn(&mut C, &[String], &HashMap<String, String>) -> Result<String, String> + Send + Sync,
>;

/// Registration for a plugin WP-CLI command namespace.
pub struct CliCommandRegistration<C> {
    pub name: String,
    pub description: String,
    pub handler: CliCommandHandler<C>,
}

impl<C> Clone for CliCommandRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            description: self.description.clone(),
            handler: Arc::clone(&self.handler),
        }
    }
}

impl<C> fmt::Debug for CliCommandRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CliCommandRegistration")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Callback invoked periodically by the WPRS background cron runner & `/wp-cron.php`.
pub type CronTaskHandler<C> = Arc<dyn Fn(&mut C) -> Result<(), String> + Send + Sync>;

/// Registration for a plugin background cron task.
pub struct CronTaskRegistration<C> {
    pub name: String,
    pub handler: CronTaskHandler<C>,
}

impl<C> Clone for CronTaskRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            handler: Arc::clone(&self.handler),
        }
    }
}

impl<C> fmt::Debug for CronTaskRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CronTaskRegistration")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Callback for rendering a plugin-registered dynamic Gutenberg block.
///
/// Arguments: `(ctx, block_attrs, inner_html)`.
pub type DynamicBlockRenderFn<C> = Arc<dyn Fn(&mut C, &PhpArray, &[u8]) -> String + Send + Sync>;

/// Registration for a plugin dynamic Gutenberg block (e.g. `"woocommerce/product-grid"`).
pub struct DynamicBlockRegistration<C> {
    pub name: String,
    pub title: String,
    pub render: DynamicBlockRenderFn<C>,
}

impl<C> Clone for DynamicBlockRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            title: self.title.clone(),
            render: Arc::clone(&self.render),
        }
    }
}

impl<C> fmt::Debug for DynamicBlockRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynamicBlockRegistration")
            .field("name", &self.name)
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

/// Incoming request passed to a plugin `admin-ajax.php` handler (`wp_ajax_*` / `wp_ajax_nopriv_*`).
#[derive(Debug, Clone, Default)]
pub struct PluginAjaxRequest {
    pub action: String,
    pub method: String,
    pub query: PhpArray,
    pub post: PhpArray,
    pub raw_query: String,
    pub cookies: Vec<(Vec<u8>, Vec<u8>)>,
    pub user_id: u64,
}

impl PluginAjaxRequest {
    pub fn get_str(&self, name: &str) -> Option<String> {
        php_array_str(&self.query, name)
    }

    pub fn post_str(&self, name: &str) -> Option<String> {
        php_array_str(&self.post, name)
    }

    pub fn param_str(&self, name: &str) -> Option<String> {
        self.post_str(name).or_else(|| self.get_str(name))
    }
}

/// Callback type for a plugin `admin-ajax.php` action handler.
pub type PluginAjaxHandler<C> =
    Arc<dyn Fn(&mut C, &PluginAjaxRequest) -> PluginRestResponse + Send + Sync>;

/// Registration for a plugin `wp_ajax_{action}` (and optional `wp_ajax_nopriv_{action}`) handler.
pub struct AjaxActionRegistration<C> {
    pub action: String,
    pub nopriv: bool,
    pub handler: PluginAjaxHandler<C>,
}

impl<C> Clone for AjaxActionRegistration<C> {
    fn clone(&self) -> Self {
        Self {
            action: self.action.clone(),
            nopriv: self.nopriv,
            handler: Arc::clone(&self.handler),
        }
    }
}

impl<C> fmt::Debug for AjaxActionRegistration<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AjaxActionRegistration")
            .field("action", &self.action)
            .field("nopriv", &self.nopriv)
            .finish_non_exhaustive()
    }
}

/// Request-scoped registry of all active-plugin extensions.
pub struct ExtensionRegistry<C> {
    pub admin_pages: Vec<AdminPageRegistration<C>>,
    pub meta_boxes: Vec<MetaBoxRegistration<C>>,
    pub block_binding_sources: Vec<BlockBindingSource<C>>,
    pub dynamic_blocks: Vec<DynamicBlockRegistration<C>>,
    pub shared_dynamic_blocks: Vec<Arc<SharedDynamicBlockGroup<C>>>,
    pub shortcodes: Vec<ShortcodeRegistration<C>>,
    pub shared_shortcodes: Vec<Arc<SharedShortcodeGroup<C>>>,
    pub rest_post_fields: Vec<RestPostFieldRegistration<C>>,
    pub rest_routes: Vec<RestRouteRegistration<C>>,
    pub rest_pattern_routes: Vec<PatternRestRouteRegistration<C>>,
    pub frontend_routes: Vec<FrontendRouteRegistration<C>>,
    pub cli_commands: Vec<CliCommandRegistration<C>>,
    pub structured_cli_commands: Vec<StructuredCliCommandRegistration<C>>,
    pub cron_tasks: Vec<CronTaskRegistration<C>>,
    pub ajax_actions: Vec<AjaxActionRegistration<C>>,
    pub security_policy: Option<SecurityPolicy>,
    pub security_gate: Option<Arc<dyn SecurityGate>>,
    pub dashboard_widgets: Vec<DashboardWidgetRegistration<C>>,
    pub mail_handler: Option<MailHandlerFn<C>>,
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
            .field("dynamic_blocks", &self.dynamic_blocks.len())
            .field("shared_dynamic_blocks", &self.shared_dynamic_blocks.len())
            .field("shortcodes", &self.shortcodes.len())
            .field("shared_shortcodes", &self.shared_shortcodes.len())
            .field("rest_post_fields", &self.rest_post_fields.len())
            .field("rest_routes", &self.rest_routes.len())
            .field("rest_pattern_routes", &self.rest_pattern_routes.len())
            .field("frontend_routes", &self.frontend_routes.len())
            .field("cli_commands", &self.cli_commands.len())
            .field(
                "structured_cli_commands",
                &self.structured_cli_commands.len(),
            )
            .field("cron_tasks", &self.cron_tasks.len())
            .field("ajax_actions", &self.ajax_actions.len())
            .field("dashboard_widgets", &self.dashboard_widgets.len())
            .field("mail_handler", &self.mail_handler.is_some())
            .finish()
    }
}

impl<C> ExtensionRegistry<C> {
    pub fn new() -> Self {
        Self {
            admin_pages: Vec::new(),
            meta_boxes: Vec::new(),
            block_binding_sources: Vec::new(),
            dynamic_blocks: Vec::new(),
            shared_dynamic_blocks: Vec::new(),
            shortcodes: Vec::new(),
            shared_shortcodes: Vec::new(),
            rest_post_fields: Vec::new(),
            rest_routes: Vec::new(),
            rest_pattern_routes: Vec::new(),
            frontend_routes: Vec::new(),
            cli_commands: Vec::new(),
            structured_cli_commands: Vec::new(),
            cron_tasks: Vec::new(),
            ajax_actions: Vec::new(),
            security_policy: None,
            security_gate: None,
            dashboard_widgets: Vec::new(),
            mail_handler: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.admin_pages.is_empty()
            && self.meta_boxes.is_empty()
            && self.block_binding_sources.is_empty()
            && self.dynamic_blocks.is_empty()
            && self.shared_dynamic_blocks.is_empty()
            && self.shortcodes.is_empty()
            && self.shared_shortcodes.is_empty()
            && self.rest_post_fields.is_empty()
            && self.rest_routes.is_empty()
            && self.rest_pattern_routes.is_empty()
            && self.frontend_routes.is_empty()
            && self.cli_commands.is_empty()
            && self.structured_cli_commands.is_empty()
            && self.cron_tasks.is_empty()
            && self.ajax_actions.is_empty()
            && self.security_policy.is_none()
            && self.security_gate.is_none()
            && self.dashboard_widgets.is_empty()
            && self.mail_handler.is_none()
    }

    /// Top-level admin pages (no `parent_slug`).
    pub fn top_level_admin_pages(&self) -> Vec<AdminPageRegistration<C>> {
        self.admin_pages
            .iter()
            .filter(|p| p.meta.parent_slug.is_none())
            .cloned()
            .collect()
    }

    /// Submenu pages registered under the top-level page `parent`.
    pub fn admin_subpages(&self, parent: &str) -> Vec<AdminPageRegistration<C>> {
        self.admin_pages
            .iter()
            .filter(|p| p.meta.parent_slug.as_deref() == Some(parent))
            .cloned()
            .collect()
    }

    pub fn register_dashboard_widget(&mut self, reg: DashboardWidgetRegistration<C>) {
        if let Some(existing) = self.dashboard_widgets.iter_mut().find(|w| w.id == reg.id) {
            *existing = reg;
        } else {
            self.dashboard_widgets.push(reg);
        }
    }

    pub fn register_rest_pattern_route(&mut self, reg: PatternRestRouteRegistration<C>) {
        if let Some(existing) = self
            .rest_pattern_routes
            .iter_mut()
            .find(|r| r.same_pattern(&reg))
        {
            *existing = reg;
        } else {
            self.rest_pattern_routes.push(reg);
        }
    }

    /// Find the pattern-matched plugin REST route matching `path`, with its URL captures.
    pub fn find_rest_pattern_route(
        &self,
        path: &str,
    ) -> Option<(PatternRestRouteRegistration<C>, RouteCaptures)> {
        self.rest_pattern_routes
            .iter()
            .find_map(|r| r.match_path(path).map(|caps| (r.clone(), caps)))
    }

    pub fn register_structured_cli_command(&mut self, reg: StructuredCliCommandRegistration<C>) {
        if let Some(existing) = self
            .structured_cli_commands
            .iter_mut()
            .find(|c| c.name == reg.name)
        {
            *existing = reg;
        } else {
            self.structured_cli_commands.push(reg);
        }
    }

    pub fn find_structured_cli_command(
        &self,
        name: &str,
    ) -> Option<StructuredCliCommandRegistration<C>> {
        self.structured_cli_commands
            .iter()
            .find(|c| c.name == name)
            .cloned()
    }

    pub fn register_dynamic_block(&mut self, reg: DynamicBlockRegistration<C>) {
        if let Some(existing) = self.dynamic_blocks.iter_mut().find(|b| b.name == reg.name) {
            *existing = reg;
        } else {
            self.dynamic_blocks.push(reg);
        }
    }

    pub fn register_shared_dynamic_blocks(&mut self, group: Arc<SharedDynamicBlockGroup<C>>) {
        if !self
            .shared_dynamic_blocks
            .iter()
            .any(|g| Arc::ptr_eq(g, &group))
        {
            self.shared_dynamic_blocks.push(group);
        }
    }

    #[inline]
    pub fn has_dynamic_blocks(&self) -> bool {
        !self.dynamic_blocks.is_empty() || !self.shared_dynamic_blocks.is_empty()
    }

    pub fn has_dynamic_block(&self, name: &str) -> bool {
        if self.dynamic_blocks.iter().any(|b| b.name == name) {
            return true;
        }
        for group in &self.shared_dynamic_blocks {
            if !group.prefixes.is_empty() && !group.prefixes.iter().any(|p| name.starts_with(p)) {
                continue;
            }
            if group.blocks.iter().any(|b| b.name == name) {
                return true;
            }
        }
        false
    }

    pub fn find_dynamic_block(&self, name: &str) -> Option<DynamicBlockRegistration<C>> {
        if let Some(found) = self.dynamic_blocks.iter().find(|b| b.name == name) {
            return Some(found.clone());
        }
        for group in &self.shared_dynamic_blocks {
            if !group.prefixes.is_empty() && !group.prefixes.iter().any(|p| name.starts_with(p)) {
                continue;
            }
            if let Some(found) = group.blocks.iter().find(|b| b.name == name) {
                return Some(found.clone());
            }
        }
        None
    }

    pub fn iter_dynamic_blocks(&self) -> impl Iterator<Item = &DynamicBlockRegistration<C>> {
        self.dynamic_blocks.iter().chain(
            self.shared_dynamic_blocks
                .iter()
                .flat_map(|g| g.blocks.iter()),
        )
    }

    pub fn register_rest_route(&mut self, reg: RestRouteRegistration<C>) {
        if let Some(existing) = self
            .rest_routes
            .iter_mut()
            .find(|r| r.namespace == reg.namespace)
        {
            *existing = reg;
        } else {
            self.rest_routes.push(reg);
        }
    }

    pub fn find_rest_route(&self, route: &str) -> Option<RestRouteRegistration<C>> {
        self.rest_routes
            .iter()
            .filter(|r| {
                route == r.namespace
                    || route
                        .strip_prefix(&r.namespace)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
            .max_by_key(|r| r.namespace.len())
            .cloned()
    }

    pub fn register_frontend_route(&mut self, reg: FrontendRouteRegistration<C>) {
        if let Some(existing) = self.frontend_routes.iter_mut().find(|r| r.name == reg.name) {
            *existing = reg;
        } else {
            self.frontend_routes.push(reg);
        }
    }

    pub fn register_cli_command(&mut self, reg: CliCommandRegistration<C>) {
        if let Some(existing) = self.cli_commands.iter_mut().find(|c| c.name == reg.name) {
            *existing = reg;
        } else {
            self.cli_commands.push(reg);
        }
    }

    pub fn find_cli_command(&self, name: &str) -> Option<CliCommandRegistration<C>> {
        self.cli_commands.iter().find(|c| c.name == name).cloned()
    }

    pub fn register_cron_task(&mut self, reg: CronTaskRegistration<C>) {
        if let Some(existing) = self.cron_tasks.iter_mut().find(|t| t.name == reg.name) {
            *existing = reg;
        } else {
            self.cron_tasks.push(reg);
        }
    }

    pub fn register_ajax_action(&mut self, reg: AjaxActionRegistration<C>) {
        if let Some(existing) = self
            .ajax_actions
            .iter_mut()
            .find(|a| a.action == reg.action)
        {
            *existing = reg;
        } else {
            self.ajax_actions.push(reg);
        }
    }

    pub fn find_ajax_action(
        &self,
        action: &str,
        is_logged_in: bool,
    ) -> Option<AjaxActionRegistration<C>> {
        self.ajax_actions
            .iter()
            .find(|a| a.action == action && (is_logged_in || a.nopriv))
            .cloned()
    }

    pub fn register_admin_page(&mut self, reg: AdminPageRegistration<C>) {
        if let Some(existing) = self
            .admin_pages
            .iter_mut()
            .find(|p| p.meta.slug == reg.meta.slug && p.meta.parent_slug == reg.meta.parent_slug)
        {
            *existing = reg;
        } else {
            self.admin_pages.push(reg);
        }
    }

    pub fn find_admin_page(&self, slug: &str) -> Option<AdminPageRegistration<C>> {
        self.admin_pages
            .iter()
            .find(|p| p.meta.slug == slug && p.meta.parent_slug.is_some())
            .or_else(|| self.admin_pages.iter().find(|p| p.meta.slug == slug))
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

    pub fn register_shared_shortcodes(&mut self, group: Arc<SharedShortcodeGroup<C>>) {
        if !self
            .shared_shortcodes
            .iter()
            .any(|g| Arc::ptr_eq(g, &group))
        {
            self.shared_shortcodes.push(group);
        }
    }

    #[inline]
    pub fn has_shortcodes(&self) -> bool {
        !self.shortcodes.is_empty() || !self.shared_shortcodes.is_empty()
    }

    pub fn has_shortcode(&self, tag: &str) -> bool {
        if self.shortcodes.iter().any(|s| s.tag == tag) {
            return true;
        }
        self.shared_shortcodes
            .iter()
            .any(|g| g.shortcodes.iter().any(|s| s.tag == tag))
    }

    pub fn find_shortcode(&self, tag: &str) -> Option<ShortcodeRegistration<C>> {
        if let Some(found) = self.shortcodes.iter().find(|s| s.tag == tag) {
            return Some(found.clone());
        }
        for group in &self.shared_shortcodes {
            if let Some(found) = group.shortcodes.iter().find(|s| s.tag == tag) {
                return Some(found.clone());
            }
        }
        None
    }

    pub fn iter_shortcodes(&self) -> impl Iterator<Item = &ShortcodeRegistration<C>> {
        self.shortcodes.iter().chain(
            self.shared_shortcodes
                .iter()
                .flat_map(|g| g.shortcodes.iter()),
        )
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

    /// Bulk notification for a static slice of plugin shortcode tags.
    fn on_register_static_shortcodes(&mut self, tags: &'static [&'static str]) {
        for &tag in tags {
            self.on_register_shortcode(tag);
        }
    }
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

/// Register a plugin dynamic Gutenberg block callback (`register_block_type`).
pub fn register_dynamic_block<C: ExtensionContext>(
    cx: &mut C,
    name: impl Into<String>,
    title: impl Into<String>,
    render: DynamicBlockRenderFn<C>,
) {
    cx.extensions()
        .register_dynamic_block(DynamicBlockRegistration {
            name: name.into(),
            title: title.into(),
            render,
        });
}

/// Register a pre-built shared group of dynamic blocks in O(1).
pub fn register_shared_dynamic_blocks<C: ExtensionContext>(
    cx: &mut C,
    group: Arc<SharedDynamicBlockGroup<C>>,
) {
    cx.extensions().register_shared_dynamic_blocks(group);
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

/// Register a pre-built shared group of shortcodes in O(1).
pub fn register_shared_shortcodes<C: ExtensionContext>(
    cx: &mut C,
    group: Arc<SharedShortcodeGroup<C>>,
) {
    cx.on_register_static_shortcodes(group.tags);
    cx.extensions().register_shared_shortcodes(group);
}

/// Register a top-level REST post field (`/wp/v2/posts`, `/wp/v2/pages`, ...).
pub fn register_rest_post_field<C: ExtensionContext>(
    cx: &mut C,
    reg: RestPostFieldRegistration<C>,
) {
    cx.extensions().register_rest_post_field(reg);
}

/// Register a plugin REST API namespace handler (e.g. `"/wc/v3"`).
pub fn register_rest_route<C: ExtensionContext>(
    cx: &mut C,
    namespace: impl Into<String>,
    handler: RestRouteHandler<C>,
) {
    cx.extensions().register_rest_route(RestRouteRegistration {
        namespace: namespace.into(),
        handler,
    });
}

/// Register a plugin front-end route handler.
pub fn register_frontend_route<C: ExtensionContext>(
    cx: &mut C,
    name: impl Into<String>,
    handler: FrontendRouteHandler<C>,
) {
    cx.extensions()
        .register_frontend_route(FrontendRouteRegistration {
            name: name.into(),
            matches: None,
            handler,
        });
}

/// Register a plugin front-end route handler with a zero-allocation
/// `(path, raw_query) -> bool` prefilter.
pub fn register_frontend_route_matching<C: ExtensionContext>(
    cx: &mut C,
    name: impl Into<String>,
    matches: fn(&str, &str) -> bool,
    handler: FrontendRouteHandler<C>,
) {
    cx.extensions()
        .register_frontend_route(FrontendRouteRegistration {
            name: name.into(),
            matches: Some(matches),
            handler,
        });
}

/// Register a plugin WP-CLI command namespace (e.g. `"wc"` -> `wprs wp wc ...`).
pub fn register_cli_command<C: ExtensionContext>(
    cx: &mut C,
    name: impl Into<String>,
    description: impl Into<String>,
    handler: CliCommandHandler<C>,
) {
    cx.extensions()
        .register_cli_command(CliCommandRegistration {
            name: name.into(),
            description: description.into(),
            handler,
        });
}

/// Register a plugin background cron task executed on `/wp-cron.php` and the scheduler loop.
pub fn register_cron_task<C: ExtensionContext>(
    cx: &mut C,
    name: impl Into<String>,
    handler: CronTaskHandler<C>,
) {
    cx.extensions().register_cron_task(CronTaskRegistration {
        name: name.into(),
        handler,
    });
}

/// Register a plugin `admin-ajax.php` action handler (`wp_ajax_{action}` and optionally `wp_ajax_nopriv_{action}`).
pub fn register_ajax_action<C: ExtensionContext>(
    cx: &mut C,
    action: impl Into<String>,
    nopriv: bool,
    handler: PluginAjaxHandler<C>,
) {
    cx.extensions()
        .register_ajax_action(AjaxActionRegistration {
            action: action.into(),
            nopriv,
            handler,
        });
}

/// Install the active request-scoped [`SecurityPolicy`].
pub fn set_security_policy<C: ExtensionContext>(cx: &mut C, policy: SecurityPolicy) {
    cx.extensions().security_policy = Some(policy);
}

/// Metadata for a Commerce payment gateway registered by a drop-in WASM extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalGatewaySpec {
    pub id: String,
    pub title: String,
    pub description: String,
    pub enabled: bool,
    pub supports: Vec<String>,
}

/// Process/request-shared registry of external (WASM) payment gateway specs.
#[derive(Debug, Default)]
pub struct ExternalGatewayRegistry {
    pub gateways: RwLock<Vec<ExternalGatewaySpec>>,
}

/// A dynamic cart fee (positive surcharge or negative voucher/discount) pushed by
/// an extension during `woocommerce_cart_calculate_fees`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalCartFee {
    pub name: String,
    pub amount_cents: i64,
    pub taxable: bool,
}

/// Request-scoped registry of external cart fees pushed during cart calculation.
///
/// Keyed by thread ID so concurrent HTTP requests sharing one `HostSharedState`
/// cannot race on or leak fees into another shopper's cart.
#[derive(Debug, Default)]
pub struct ExternalCartFeesRegistry {
    fees_by_thread: RwLock<HashMap<std::thread::ThreadId, Vec<ExternalCartFee>>>,
}

impl ExternalCartFeesRegistry {
    const MAX_FEES_PER_REQUEST: usize = 64;

    /// Clear any fees recorded for the current request thread.
    pub fn clear_current(&self) {
        if let Ok(mut map) = self.fees_by_thread.write() {
            map.remove(&std::thread::current().id());
        }
    }

    /// Append a fee for the current request thread (bounded per request).
    pub fn push_current(&self, fee: ExternalCartFee) {
        if let Ok(mut map) = self.fees_by_thread.write() {
            let entry = map.entry(std::thread::current().id()).or_default();
            if entry.len() < Self::MAX_FEES_PER_REQUEST {
                entry.push(fee);
            }
        }
    }

    /// Take all fees recorded for the current request thread.
    pub fn drain_current(&self) -> Vec<ExternalCartFee> {
        if let Ok(mut map) = self.fees_by_thread.write() {
            map.remove(&std::thread::current().id()).unwrap_or_default()
        } else {
            Vec::new()
        }
    }
}

/// Register a Dashboard widget (`wp_add_dashboard_widget`).
pub fn register_dashboard_widget<C: ExtensionContext>(
    cx: &mut C,
    reg: DashboardWidgetRegistration<C>,
) {
    cx.extensions().register_dashboard_widget(reg);
}

/// Register a pattern-matched REST route (`register_rest_pattern_route`).
pub fn register_rest_pattern_route<C: ExtensionContext>(
    cx: &mut C,
    reg: PatternRestRouteRegistration<C>,
) {
    cx.extensions().register_rest_pattern_route(reg);
}

/// Register a structured top-level WP-CLI command (`WP_CLI::add_command`).
pub fn register_structured_cli_command<C: ExtensionContext>(
    cx: &mut C,
    reg: StructuredCliCommandRegistration<C>,
) {
    cx.extensions().register_structured_cli_command(reg);
}

/// Install the `wp_mail()` delivery handler (one per request; the last wins).
pub fn set_mail_handler<C: ExtensionContext>(cx: &mut C, handler: MailHandlerFn<C>) {
    cx.extensions().mail_handler = Some(handler);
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
    fn rest_route_patterns_capture_named_segments() {
        assert_eq!(
            match_route_pattern(
                "/wp-mail-smtp/v1/logs/(?P<id>[\\d]+)",
                "/wp-mail-smtp/v1/logs/42"
            ),
            Some(vec![("id".to_owned(), "42".to_owned())])
        );
        assert_eq!(
            match_route_pattern(
                "/wp-mail-smtp/v1/logs/(?P<id>[\\d]+)",
                "/wp-mail-smtp/v1/logs/x"
            ),
            None
        );
        assert_eq!(
            match_route_pattern("/wp-mail-smtp/v1/settings", "/wp-mail-smtp/v1/settings/"),
            Some(Vec::new())
        );
        assert_eq!(
            match_route_pattern("/wp-mail-smtp/v1/settings", "/wp-mail-smtp/v1/other"),
            None
        );

        let mut cx = DummyCtx::default();
        let h1: PatternRestRouteHandler<DummyCtx> =
            Arc::new(|_, _| RestRouteResponse::ok(serde_json::json!({ "v": 1 })));
        let h2: PatternRestRouteHandler<DummyCtx> =
            Arc::new(|_, _| RestRouteResponse::ok(serde_json::json!({ "v": 2 })));
        register_rest_pattern_route(
            &mut cx,
            PatternRestRouteRegistration {
                namespace: "wp-mail-smtp/v1".into(),
                route: "/logs/(?P<id>[\\d]+)".into(),
                methods: vec!["GET".into()],
                capability: None,
                handler: h1,
            },
        );
        // Same normalized pattern with extra slashes replaces existing registration.
        register_rest_pattern_route(
            &mut cx,
            PatternRestRouteRegistration {
                namespace: "/wp-mail-smtp/v1/".into(),
                route: "logs/(?P<id>[\\d]+)/".into(),
                methods: vec!["GET".into(), "DELETE".into()],
                capability: None,
                handler: h2,
            },
        );
        register_rest_pattern_route(
            &mut cx,
            PatternRestRouteRegistration {
                namespace: "wp-mail-smtp/v1".into(),
                route: "/".into(),
                methods: vec!["GET".into()],
                capability: None,
                handler: Arc::new(|_, _| {
                    RestRouteResponse::ok(serde_json::json!({ "root": true }))
                }),
            },
        );
        assert_eq!(cx.extensions_ref().rest_pattern_routes.len(), 2);
        let (reg, caps) = cx
            .extensions_ref()
            .find_rest_pattern_route("/wp-mail-smtp/v1/logs/99")
            .expect("matches replaced route");
        assert_eq!(caps, vec![("id".to_owned(), "99".to_owned())]);
        assert_eq!(
            (reg.handler)(&mut cx, &RestRouteRequest::default()).data,
            serde_json::json!({ "v": 2 })
        );
        assert!(
            cx.extensions_ref()
                .find_rest_pattern_route("/wp-mail-smtp/v1")
                .is_some()
        );
        assert!(
            cx.extensions_ref()
                .find_rest_pattern_route("/wp/v2/posts")
                .is_none()
        );
    }

    #[test]
    fn cli_args_parse_positional_and_assoc() {
        let args = CliArgs::parse(&[
            "logs".into(),
            "list".into(),
            "--to=a@example.com".into(),
            "--html".into(),
            "--no-color=0".into(),
        ]);
        assert_eq!(args.positional, vec!["logs".to_owned(), "list".to_owned()]);
        assert_eq!(args.get("to"), Some("a@example.com"));
        assert!(args.flag("html"));
        assert!(!args.flag("no-color"));
        assert!(!args.flag("missing"));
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
                    parent_slug: None,
                    page_title: "My Plugin".into(),
                    menu_title: "My Plugin".into(),
                    capability: "manage_options".into(),
                    icon: "dashicons-admin-generic".into(),
                    position: 80,
                    ..Default::default()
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

    #[test]
    fn external_cart_fees_are_isolated_per_thread_and_bounded() {
        let reg = Arc::new(ExternalCartFeesRegistry::default());
        reg.clear_current();
        for i in 0..80 {
            reg.push_current(ExternalCartFee {
                name: format!("fee-{i}"),
                amount_cents: 100,
                taxable: false,
            });
        }
        let other_reg = Arc::clone(&reg);
        let handle = std::thread::spawn(move || {
            other_reg.push_current(ExternalCartFee {
                name: "other-shopper".into(),
                amount_cents: 9999,
                taxable: false,
            });
            other_reg.drain_current()
        });
        let other_fees = handle.join().unwrap();
        assert_eq!(other_fees.len(), 1);
        assert_eq!(other_fees[0].amount_cents, 9999);

        let mine = reg.drain_current();
        assert_eq!(mine.len(), 64);
        assert!(mine.iter().all(|f| f.amount_cents == 100));
        assert!(reg.drain_current().is_empty());
    }
}
