//! Versioned `wprs_v1` wire protocol shared between the WPRS WASM host and
//! drop-in `.wasm` plugins and themes.
//!
//! Guest modules implement just 4 functions + linear memory:
//! - `wprs_alloc(len: u32) -> u32`
//! - `wprs_free(ptr: u32, len: u32)`
//! - `wprs_manifest() -> u64` (`(ptr << 32) | len` -> UTF-8 JSON [`GuestManifest`])
//! - `wprs_dispatch(ptr: u32, len: u32) -> u64` (`DispatchRequest` -> `DispatchResponse`)
//!
//! And call one host import:
//! - `wprs_v1::host_call(ptr: u32, len: u32) -> u64` (`HostCall` -> `HostResponse`)

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Current host/guest ABI version.
pub const ABI_VERSION: u32 = 1;

/// Whether a WASM module belongs to a plugin or a theme.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExtensionKind {
    #[default]
    Plugin,
    Theme,
}

/// Static registration manifest returned once by `wprs_manifest()`.
///
/// Only declared hooks, routes, and callbacks are wired into WPRS — hooks a
/// module does not subscribe to have zero runtime overhead.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuestManifest {
    pub abi_version: u32,
    pub kind: ExtensionKind,
    pub slug: String,
    pub name: String,
    pub version: String,
    pub has_activate: bool,
    pub has_deactivate: bool,
    pub actions: Vec<HookSubscription>,
    pub filters: Vec<HookSubscription>,
    pub rest_routes: Vec<RestRouteSpec>,
    pub ajax_actions: Vec<AjaxSpec>,
    pub admin_pages: Vec<AdminPageSpec>,
    pub meta_boxes: Vec<MetaBoxSpec>,
    pub shortcodes: Vec<ShortcodeSpec>,
    pub cron_tasks: Vec<CronSpec>,
    pub frontend_routes: Vec<FrontendRouteSpec>,
    pub dynamic_blocks: Vec<DynamicBlockSpec>,
    pub block_bindings: Vec<BlockBindingSpec>,
    pub rest_post_fields: Vec<RestPostFieldSpec>,
    pub cli_commands: Vec<CliCommandSpec>,
    pub template_controllers: Vec<TemplateControllerSpec>,
    /// Direct WASM theme template renderers (`"front-page"`, `"single"`, `"single-product"`,
    /// `"page"`, `"archive"`, `"404"`, `"index"`, or `"*"`). Lets any language render full
    /// theme HTML directly without requiring MiniJinja `views/`.
    pub template_renderers: Vec<TemplateRendererSpec>,
    pub product_types: Vec<ProductTypeRegistration>,
    pub payment_gateways: Vec<PaymentGatewayRegistration>,
    pub shipping_providers: Vec<ShippingProviderRegistration>,
    pub tax_providers: Vec<TaxProviderRegistration>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookSubscription {
    pub hook: String,
    #[serde(default = "default_priority")]
    pub priority: i32,
    pub handler: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub php_builtin: Option<String>,
}

fn default_priority() -> i32 {
    10
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestRouteSpec {
    pub namespace: String,
    pub route: String,
    #[serde(default = "default_methods")]
    pub methods: Vec<String>,
    pub handler: String,
    /// When true, the route may emit SSE chunks via `HostCall::SseEmit`.
    #[serde(default)]
    pub streaming: bool,
}

fn default_methods() -> Vec<String> {
    vec!["GET".into()]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AjaxSpec {
    pub action: String,
    #[serde(default)]
    pub nopriv: bool,
    pub handler: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminPageSpec {
    pub slug: String,
    #[serde(default)]
    pub parent_slug: Option<String>,
    pub page_title: String,
    pub menu_title: String,
    #[serde(default = "default_capability")]
    pub capability: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub position: Option<i32>,
    pub handler: String,
}

fn default_capability() -> String {
    "manage_options".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaBoxSpec {
    pub id: String,
    pub title: String,
    pub post_types: Vec<String>,
    #[serde(default = "default_context")]
    pub context: String,
    #[serde(default = "default_box_priority")]
    pub priority: String,
    pub render_handler: String,
    #[serde(default)]
    pub save_handler: Option<String>,
}

fn default_context() -> String {
    "advanced".into()
}

fn default_box_priority() -> String {
    "default".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcodeSpec {
    pub tag: String,
    pub handler: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CronSpec {
    pub hook: String,
    pub interval_secs: u64,
    pub handler: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrontendRouteSpec {
    pub prefix: String,
    pub handler: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicBlockSpec {
    pub name: String,
    pub title: String,
    pub handler: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockBindingSpec {
    pub name: String,
    pub label: String,
    pub handler: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestPostFieldSpec {
    pub name: String,
    #[serde(default)]
    pub post_types: Vec<String>,
    pub get_handler: String,
    #[serde(default)]
    pub update_handler: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliCommandSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub handler: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShippingProviderRegistration {
    pub id: String,
    pub title: String,
    pub handler: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxProviderRegistration {
    pub id: String,
    pub title: String,
    pub handler: String,
}

/// Maps a theme template (e.g. `"single-product.html"` or `"*"`) to a WASM
/// controller handler that returns extra JSON fields merged into the MiniJinja context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateControllerSpec {
    pub template: String,
    pub handler: String,
}

/// Maps a WordPress template hierarchy slug (e.g. `"front-page"`, `"single-product"`,
/// `"single"`, `"page"`, `"archive"`, `"404"`, `"index"`, or `"*"`) to a WASM handler
/// that directly renders the HTML response in any guest language (no MiniJinja required).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateRendererSpec {
    pub template: String,
    pub handler: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductTypeRegistration {
    pub slug: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaymentGatewayRegistration {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_gateway_supports")]
    pub supports: Vec<String>,
    pub process_handler: String,
    #[serde(default)]
    pub refund_handler: Option<String>,
}

fn default_gateway_supports() -> Vec<String> {
    vec!["products".into()]
}

/// Request sent from WPRS host to guest `wprs_dispatch`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchRequest {
    pub handler: String,
    #[serde(default)]
    pub payload: Value,
}

/// Response returned from guest `wprs_dispatch`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchResponse {
    pub ok: bool,
    #[serde(default)]
    pub data: Value,
    #[serde(default)]
    pub error: Option<String>,
}

/// One Server-Sent Event emitted by a streaming REST handler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SseChunk {
    #[serde(default)]
    pub event: Option<String>,
    pub data: String,
}

/// Host call initiated by a guest module via `wprs_v1::host_call`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HostCall {
    Log {
        level: String,
        message: String,
    },
    SiteUrl,
    AdminUrl {
        path: String,
    },
    CurrentUser,
    CurrentUserCan {
        capability: String,
    },
    ClientIp,
    CreateNonce {
        action: String,
    },
    VerifyNonce {
        nonce: String,
        action: String,
    },
    GetOption {
        name: String,
    },
    UpdateOption {
        name: String,
        value: String,
    },
    DeleteOption {
        name: String,
    },
    GetTransient {
        name: String,
    },
    SetTransient {
        name: String,
        value: String,
        ttl_secs: u64,
    },
    DeleteTransient {
        name: String,
    },
    /// Parameterized SQL SELECT returning JSON rows (`{prefix}` replaced with table prefix).
    DbQuery {
        sql: String,
        #[serde(default)]
        params: Vec<Value>,
    },
    /// Parameterized SQL DDL/DML returning `{ affected_rows, last_insert_id }`.
    DbExecute {
        sql: String,
        #[serde(default)]
        params: Vec<Value>,
    },
    GetPost {
        id: i64,
    },
    QueryPosts {
        #[serde(default)]
        args: Value,
    },
    InsertPost {
        post: Value,
    },
    UpdatePost {
        id: i64,
        post: Value,
    },
    DeletePost {
        id: i64,
        #[serde(default)]
        force: bool,
    },
    GetPostMeta {
        post_id: i64,
        key: String,
    },
    /// Batched meta read to prevent N+1 host calls across product/post loops.
    GetPostMetaBatch {
        post_ids: Vec<i64>,
        #[serde(default)]
        keys: Vec<String>,
    },
    UpdatePostMeta {
        post_id: i64,
        key: String,
        value: String,
    },
    DeletePostMeta {
        post_id: i64,
        key: String,
    },
    GetTerms {
        taxonomy: String,
        #[serde(default)]
        object_ids: Vec<i64>,
    },
    GetUser {
        id: u64,
    },
    QueryUsers {
        #[serde(default)]
        args: Value,
    },
    CreateUser {
        login: String,
        email: String,
        password: String,
        #[serde(default)]
        role: String,
    },
    UpdateUser {
        id: u64,
        #[serde(default)]
        email: Option<String>,
        #[serde(default)]
        display_name: Option<String>,
    },
    GetUserMeta {
        user_id: u64,
        key: String,
    },
    UpdateUserMeta {
        user_id: u64,
        key: String,
        value: String,
    },
    EnsureRole {
        slug: String,
        display_name: String,
        #[serde(default)]
        caps: Vec<String>,
    },
    GetMedia {
        id: i64,
    },
    ListMedia {
        #[serde(default)]
        args: Value,
    },
    QueryComments {
        #[serde(default)]
        args: Value,
    },
    InsertComment {
        comment: Value,
    },
    UpdateCommentStatus {
        id: i64,
        status: String,
    },
    CacheGet {
        group: String,
        key: String,
    },
    CacheSet {
        group: String,
        key: String,
        value: String,
    },
    CacheDelete {
        group: String,
        key: String,
    },
    CacheFlushPageCache,
    /// SCF / ACF field read.
    ScfGetField {
        post_id: i64,
        name: String,
    },
    /// Batched SCF / ACF field read for a post/product/term/option.
    ScfGetFields {
        post_id: i64,
    },
    ScfUpdateField {
        post_id: i64,
        name: String,
        value: Value,
    },
    ScfGetUserField {
        user_id: u64,
        name: String,
    },
    ScfGetTermField {
        term_id: i64,
        name: String,
    },
    ScfGetOptionField {
        name: String,
    },
    /// Commerce product read.
    CommerceGetProduct {
        id: i64,
    },
    /// Batched Commerce product listing.
    CommerceListProducts {
        #[serde(default)]
        args: Value,
    },
    CommerceCreateProduct {
        product: Value,
    },
    CommerceUpdateProduct {
        id: i64,
        product: Value,
    },
    CommerceGetOrder {
        id: i64,
    },
    CommerceListOrders {
        #[serde(default)]
        args: Value,
    },
    CommerceListCoupons {
        #[serde(default)]
        args: Value,
    },
    CommerceUpdateOrderStatus {
        id: i64,
        status: String,
        #[serde(default)]
        note: Option<String>,
    },
    CommerceAddOrderNote {
        id: i64,
        note: String,
        #[serde(default)]
        customer_note: bool,
    },
    CommerceGetCart,
    CommerceAddCartFee {
        name: String,
        amount_cents: i64,
        #[serde(default = "default_true")]
        taxable: bool,
    },
    /// Outbound HTTPS request routed through `wprs-http-client` (permission-gated by host).
    HttpRequest {
        method: String,
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        timeout_ms: Option<u64>,
    },
    /// Send email via `wp_mail` (permission-gated).
    MailSend {
        to: Vec<String>,
        subject: String,
        message: String,
        #[serde(default)]
        headers: Vec<String>,
    },
    /// Render a MiniJinja `.html`/`.jinja` template from this extension's `views/` directory natively in Rust.
    RenderView {
        template: String,
        #[serde(default)]
        context: Value,
    },
    EnqueueScript {
        handle: String,
        src: String,
        #[serde(default)]
        deps: Vec<String>,
        #[serde(default = "default_true")]
        in_footer: bool,
        #[serde(default)]
        module: bool,
    },
    EnqueueStyle {
        handle: String,
        src: String,
        #[serde(default)]
        deps: Vec<String>,
    },
    /// Inject raw HTML into `<head>` (SEO meta tags, JSON-LD, analytics scripts).
    AddHeadHtml {
        html: String,
    },
    /// Inject raw HTML before `</body>` (chat widgets, tracking scripts, modals).
    AddFooterHtml {
        html: String,
    },
    /// Queue a WP-Admin notice (`info`, `success`, `warning`, `error`).
    AddAdminNotice {
        level: String,
        html: String,
    },
    /// Inject CSS/JS/meta tags into `wp-admin` `<head>`.
    AddAdminHead {
        html: String,
    },
    DoAction {
        hook: String,
        #[serde(default)]
        args: Vec<Value>,
    },
    ApplyFilters {
        hook: String,
        value: Value,
        #[serde(default)]
        args: Vec<Value>,
    },
    /// Append an SSE event chunk during a streaming REST request.
    SseEmit {
        #[serde(default)]
        event: Option<String>,
        data: String,
    },
    /// Read metadata & file size for an attachment under `wp-content/uploads/`.
    MediaGetInfo {
        attachment_id: i64,
    },
    /// Safely resize/convert an uploaded image attachment (e.g. JPEG/PNG -> WebP)
    /// strictly inside `wp-content/uploads/` and update attachment metadata.
    MediaOptimizeImage {
        attachment_id: i64,
        #[serde(default)]
        format: Option<String>,
        #[serde(default)]
        max_width: Option<u32>,
        #[serde(default)]
        max_height: Option<u32>,
        #[serde(default)]
        quality: Option<u8>,
        #[serde(default)]
        keep_original: bool,
    },
}

fn default_true() -> bool {
    true
}

/// Response returned from `wprs_v1::host_call`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostResponse {
    pub ok: bool,
    #[serde(default)]
    pub data: Value,
    #[serde(default)]
    pub error: Option<String>,
}

impl HostResponse {
    pub fn ok(data: Value) -> Self {
        Self {
            ok: true,
            data,
            error: None,
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            data: Value::Null,
            error: Some(msg.into()),
        }
    }
}

/// Pack `(ptr, len)` into a single `u64` WASM return value.
#[inline]
pub const fn pack_ptr_len(ptr: u32, len: u32) -> u64 {
    ((ptr as u64) << 32) | (len as u64)
}

/// Unpack a `(ptr, len)` pair from a `u64` WASM return value.
#[inline]
pub const fn unpack_ptr_len(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, (packed & 0xffff_ffff) as u32)
}
