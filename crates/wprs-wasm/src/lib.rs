//! WPRS Drop-In Extension Runtime (`wprs-wasm`).
//!
//! Combines three layers so any user can drop custom themes and plugins into
//! `wp-content/themes/<slug>/` or `wp-content/plugins/<slug>/` on the official
//! `wprs` binary without rebuilding WPRS:
//!
//! 1. **Declarative manifests** ([`manifest`]): `theme.toml` and `plugin.toml`
//!    for CPTs, taxonomies, menus, image sizes, enqueued assets, and permissions.
//! 2. **Native MiniJinja views** ([`views`]): Jinja2-style `.html`/`.jinja` templates
//!    compiled once in memory and rendered natively in Rust with WordPress
//!    template hierarchy resolution.
//! 3. **Sandboxed WASM host** ([`engine`], behind feature `wasm`): Wasmtime
//!    with AOT `.cwasm` caching, fuel & memory limits, explicit hook
//!    subscription, batched DB/SCF/Commerce host calls, and SSE streaming.

pub mod abi;
pub mod host;
pub mod manifest;
pub mod views;

#[cfg(feature = "wasm")]
pub mod engine;

#[cfg(feature = "wasm")]
mod wasi;

#[cfg(all(test, feature = "wasm"))]
mod sandbox_tests;

pub use abi::{
    ABI_VERSION, AdminPageSpec, AjaxSpec, BlockBindingSpec, CliCommandSpec, CronSpec,
    DispatchRequest, DispatchResponse, DynamicBlockSpec, ExtensionKind, FrontendRouteSpec,
    GuestManifest, HookSubscription, HostCall, HostResponse, MetaBoxSpec,
    PaymentGatewayRegistration, ProductTypeRegistration, RestPostFieldSpec, RestRouteSpec,
    ShippingProviderRegistration, ShortcodeSpec, SseChunk, TaxProviderRegistration,
    TemplateControllerSpec, TemplateRendererSpec,
};
pub use host::{CallScope, WasmHostBridge, check_http_host_allowed, dispatch_host_call};
pub use manifest::{
    AssetScope, AssetSpec, BuildSpec, DiscoveredDropInPlugin, DiscoveredDropInTheme,
    ExtensionPermissions, ImageSizeSpec, PluginManifest, PostTypeSpec, TaxonomySpec, ThemeManifest,
    discover_dropin_plugins, discover_dropin_themes, load_plugin_manifest, load_theme_manifest,
    safe_rel_path,
};
pub use views::{TemplateQuery, ViewEngine, hierarchy_candidates};

#[cfg(feature = "wasm")]
pub use engine::{DispatchOutput, LoadedWasmModule, WasmRuntime, is_wasm_component};
