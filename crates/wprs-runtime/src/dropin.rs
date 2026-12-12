//! Runtime integration for drop-in WPRS themes and plugins (`wprs-wasm`).
//!
//! Connects declarative `theme.toml` / `plugin.toml` manifests, native
//! MiniJinja `.html` views, and sandboxed `.wasm` modules directly into
//! `wprs-runtime`, `wprs-sdk`, `wprs-theme`, and `wprs-commerce`.

use crate::{Ctx, login};
use serde_json::{Map, Value as JsonValue, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};
use wprs_php::{Key, PhpArray, Value};
use wprs_sdk::{
    AdminPageMeta, AdminPageRegistration, AdminPageResponse, BlockBindingSource, ExternalCartFee,
    ExternalCartFeesRegistry, ExternalGatewayRegistry, ExternalGatewaySpec, MetaBoxRegistration,
    PluginFrontendResponse, PluginHost, PluginMeta, PluginRestResponse, RestPostFieldRegistration,
};
use wprs_wasm::{
    AssetScope, AssetSpec, DiscoveredDropInPlugin, DiscoveredDropInTheme, ExtensionPermissions,
    LoadedWasmModule, PostTypeSpec, SseChunk, TaxonomySpec, TemplateQuery, WasmHostBridge,
    WasmRuntime,
};

mod performance;
mod php_filter;

static WASM_RUNTIME: OnceLock<Arc<WasmRuntime>> = OnceLock::new();

/// Shared process-wide Wasmtime + MiniJinja runtime (with AOT `.cwasm` cache).
pub fn wasm_runtime() -> Result<Arc<WasmRuntime>, String> {
    if let Some(rt) = WASM_RUNTIME.get() {
        return Ok(Arc::clone(rt));
    }
    let cache_dir = login::INSTALL_ROOT
        .get()
        .map(|root| root.join("wp-content/upgrade/wprs/wasm-cache"));
    let rt = Arc::new(WasmRuntime::new(cache_dir)?);
    let _ = WASM_RUNTIME.set(Arc::clone(&rt));
    Ok(rt)
}

/// Active drop-in theme state attached to `Ctx::shared_state`.
#[derive(Clone)]
struct ActiveDropInThemeState {
    theme: DiscoveredDropInTheme,
    module: Option<Arc<LoadedWasmModule>>,
}

#[derive(Default)]
struct ActiveThemeSlot {
    inner: RwLock<Option<ActiveDropInThemeState>>,
}

/// Request-scoped enqueued styles, scripts, and head/footer HTML from drop-in themes/plugins.
#[derive(Default)]
pub(crate) struct DropInAssetQueue {
    styles: Vec<String>,
    head_scripts: Vec<String>,
    footer_scripts: Vec<String>,
    head_html: Vec<String>,
    footer_html: Vec<String>,
}

/// Declarative post types & taxonomies declared in active `theme.toml` / `plugin.toml`.
#[derive(Default)]
pub struct DeclarativeRegistry {
    pub post_types: RwLock<Vec<PostTypeSpec>>,
    pub taxonomies: RwLock<Vec<TaxonomySpec>>,
}

const DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(2);

struct TimedDiscovery<T> {
    root: PathBuf,
    fetched_at: Instant,
    items: Arc<Vec<T>>,
}

static PLUGINS_DISCOVERY_CACHE: OnceLock<RwLock<Option<TimedDiscovery<DiscoveredDropInPlugin>>>> =
    OnceLock::new();
static THEMES_DISCOVERY_CACHE: OnceLock<RwLock<Option<TimedDiscovery<DiscoveredDropInTheme>>>> =
    OnceLock::new();
static DISCOVERY_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Monotonic generation bumped whenever drop-in plugin/theme discovery is invalidated.
#[inline]
pub(crate) fn discovery_gen() -> u64 {
    DISCOVERY_GEN.load(std::sync::atomic::Ordering::Acquire)
}

/// Clear process-wide drop-in plugin/theme discovery caches and compiled WASM
/// module metadata cache (called immediately after ZIP install, delete, or DB sync).
pub fn invalidate_discovery_cache() {
    DISCOVERY_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    if let Some(lock) = PLUGINS_DISCOVERY_CACHE.get()
        && let Ok(mut guard) = lock.write()
    {
        *guard = None;
    }
    if let Some(lock) = THEMES_DISCOVERY_CACHE.get()
        && let Ok(mut guard) = lock.write()
    {
        *guard = None;
    }
    if let Some(rt) = WASM_RUNTIME.get() {
        rt.invalidate_cache();
    }
}

/// Pre-compile standalone modules only. Script interpreters load on activation or use.
pub fn prewarm_discovered_modules() {
    let plugins = discovered_plugins_cached();
    let themes = discovered_themes_cached();
    let mut targets = Vec::new();
    for p in plugins.iter() {
        if p.manifest.entry.is_none()
            && let Some(path) = &p.wasm_path
        {
            targets.push((p.slug.clone(), path.clone()));
        }
    }
    for t in themes.iter() {
        if t.manifest.entry.is_none()
            && let Some(path) = &t.wasm_path
        {
            targets.push((t.slug.clone(), path.clone()));
        }
    }
    if targets.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("wprs-wasm-prewarm".into())
        .spawn(move || {
            let Ok(rt) = wasm_runtime() else {
                return;
            };
            for (slug, path) in targets {
                if let Err(err) = rt.load_module(&slug, &path) {
                    tracing::warn!(%slug, %err, "Failed to pre-warm WASM module");
                }
            }
        });
}

fn discovered_plugins_cached() -> Arc<Vec<DiscoveredDropInPlugin>> {
    let Some(root) = login::INSTALL_ROOT.get() else {
        return Arc::new(Vec::new());
    };
    let lock = PLUGINS_DISCOVERY_CACHE.get_or_init(|| RwLock::new(None));
    let now = Instant::now();
    if let Ok(guard) = lock.read()
        && let Some(entry) = guard.as_ref()
        && entry.root == *root
        && now.duration_since(entry.fetched_at) < DISCOVERY_CACHE_TTL
    {
        return Arc::clone(&entry.items);
    }
    let items = Arc::new(wprs_wasm::discover_dropin_plugins(root));
    if let Ok(mut guard) = lock.write() {
        *guard = Some(TimedDiscovery {
            root: root.clone(),
            fetched_at: now,
            items: Arc::clone(&items),
        });
    }
    items
}

fn discovered_themes_cached() -> Arc<Vec<DiscoveredDropInTheme>> {
    let Some(root) = login::INSTALL_ROOT.get() else {
        return Arc::new(Vec::new());
    };
    let lock = THEMES_DISCOVERY_CACHE.get_or_init(|| RwLock::new(None));
    let now = Instant::now();
    if let Ok(guard) = lock.read()
        && let Some(entry) = guard.as_ref()
        && entry.root == *root
        && now.duration_since(entry.fetched_at) < DISCOVERY_CACHE_TTL
    {
        return Arc::clone(&entry.items);
    }
    let items = Arc::new(wprs_wasm::discover_dropin_themes(root));
    if let Ok(mut guard) = lock.write() {
        *guard = Some(TimedDiscovery {
            root: root.clone(),
            fetched_at: now,
            items: Arc::clone(&items),
        });
    }
    items
}

/// Discover all drop-in plugins in `<INSTALL_ROOT>/wp-content/plugins/`.
pub fn discovered_plugins() -> Vec<DiscoveredDropInPlugin> {
    (*discovered_plugins_cached()).clone()
}

/// Discover all drop-in themes in `<INSTALL_ROOT>/wp-content/themes/`.
pub fn discovered_themes() -> Vec<DiscoveredDropInTheme> {
    (*discovered_themes_cached()).clone()
}

/// Convert discovered drop-in plugins into `wprs_sdk::PluginMeta` for `wp-admin/plugins.php`.
pub fn installed_dropin_plugin_metas() -> Vec<PluginMeta> {
    discovered_plugins()
        .into_iter()
        .map(|p| {
            let mut meta = PluginMeta::new(p.slug, p.manifest.name, p.manifest.version);
            meta.file = p.file;
            meta.description = p.manifest.description;
            meta.author = p.manifest.author;
            meta.author_uri = p.manifest.author_uri;
            meta.plugin_uri = p.manifest.plugin_uri;
            meta.text_domain = p.manifest.text_domain;
            meta
        })
        .collect()
}

/// True if `file` matches a discovered drop-in plugin.
pub fn is_dropin_plugin(file: &str) -> bool {
    discovered_plugins_cached()
        .iter()
        .any(|p| p.file == file || p.slug == file)
}

/// Trigger `on_activate` for a drop-in plugin when activated in `wp-admin/plugins.php`.
pub fn activate_dropin_plugin(ctx: &mut Ctx, file: &str) -> Result<(), String> {
    let Some(plugin) = discovered_plugins()
        .into_iter()
        .find(|p| p.file == file || p.slug == file)
    else {
        return Ok(());
    };
    let Some(wasm_path) = plugin.wasm_path.as_deref() else {
        return Ok(());
    };
    let rt = wasm_runtime()?;
    let module = rt.load_extension(
        &plugin.slug,
        wasm_path,
        &plugin.root,
        plugin.manifest.entry.as_deref(),
    )?;
    if module.manifest.has_activate {
        let _ = rt.dispatch(
            &module,
            "activate",
            json!({ "slug": plugin.slug, "version": plugin.manifest.version }),
            &plugin.manifest.permissions,
            plugin.views_dir.as_deref(),
            ctx,
        )?;
    }
    Ok(())
}

/// Trigger `on_deactivate` for a drop-in plugin when deactivated in `wp-admin/plugins.php`.
pub fn deactivate_dropin_plugin(ctx: &mut Ctx, file: &str) -> Result<(), String> {
    let Some(plugin) = discovered_plugins()
        .into_iter()
        .find(|p| p.file == file || p.slug == file)
    else {
        return Ok(());
    };
    let Some(wasm_path) = plugin.wasm_path.as_deref() else {
        return Ok(());
    };
    let rt = wasm_runtime()?;
    let module = rt.load_extension(
        &plugin.slug,
        wasm_path,
        &plugin.root,
        plugin.manifest.entry.as_deref(),
    )?;
    if module.manifest.has_deactivate {
        let _ = rt.dispatch(
            &module,
            "deactivate",
            json!({ "slug": plugin.slug }),
            &plugin.manifest.permissions,
            plugin.views_dir.as_deref(),
            ctx,
        )?;
    }
    Ok(())
}

/// Boot all active drop-in plugins on the current request `Ctx`.
pub fn boot_active_plugins(ctx: &mut Ctx, active_files: &[String]) -> Result<(), String> {
    maybe_sync_persisted_packages(ctx);
    if active_files.is_empty() {
        return Ok(());
    }
    let all = discovered_plugins_cached();
    if all.is_empty() {
        return Ok(());
    }
    for file in active_files {
        let Some(plugin) = all.iter().find(|p| p.file == *file || p.slug == *file) else {
            continue;
        };

        register_declarative_types(
            ctx,
            &plugin.manifest.post_types,
            &plugin.manifest.taxonomies,
        );
        enqueue_declarative_assets(
            ctx,
            &format!("/wp-content/plugins/{}", plugin.slug),
            &plugin.manifest.styles,
            &plugin.manifest.scripts,
        );

        if let Some(wasm_path) = plugin.wasm_path.as_deref() {
            let rt = wasm_runtime()?;
            let module = rt.load_extension(
                &plugin.slug,
                wasm_path,
                &plugin.root,
                plugin.manifest.entry.as_deref(),
            )?;
            wire_wasm_module(
                ctx,
                wprs_wasm::ExtensionKind::Plugin,
                Arc::clone(&rt),
                module,
                plugin.manifest.permissions.clone(),
                plugin.views_dir.clone(),
            );
        }
    }
    Ok(())
}

/// Boot the active drop-in theme (if the site's `stylesheet` matches a drop-in theme).
pub fn boot_active_theme(ctx: &mut Ctx) -> Result<bool, String> {
    let disc_gen = discovery_gen();
    let can_fast_theme = ctx.runtime_cache.options_cache_enabled()
        && !ctx.installing
        && !ctx.local_option_writes
        && !ctx.connection.is_dirty_session()
        && !ctx.hooks.observes_filter("pre_option")
        && !ctx.hooks.observes_filter("pre_option_stylesheet")
        && !ctx.hooks.observes_filter("option_stylesheet")
        && !ctx
            .hooks
            .observes_filter("pre_option_wprs_dropin_packages_rev")
        && !ctx.hooks.observes_filter("option_wprs_dropin_packages_rev");
    if can_fast_theme
        && ctx
            .runtime_cache
            .is_dropin_theme_noop(ctx.blog_id, disc_gen)
    {
        return Ok(false);
    }
    let epoch = ctx.runtime_cache.options_gen();
    maybe_sync_persisted_packages(ctx);
    let themes = discovered_themes_cached();
    if themes.is_empty() {
        if can_fast_theme
            && !ctx.connection.is_dirty_session()
            && let Ok(Value::String(bytes)) = wprs_options::get(ctx, "stylesheet", None)
            && let Ok(stylesheet) = std::str::from_utf8(&bytes)
            && wprs_theme::bundled::by_stylesheet(stylesheet).is_some()
        {
            ctx.runtime_cache
                .mark_dropin_theme_noop(ctx.blog_id, epoch, discovery_gen());
        }
        return Ok(false);
    }
    let stylesheet = match wprs_options::get(ctx, "stylesheet", None) {
        Ok(Value::String(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
        _ => return Ok(false),
    };
    if stylesheet.is_empty() {
        return Ok(false);
    }
    let Some(theme) = themes.iter().find(|t| t.slug == stylesheet).cloned() else {
        return Ok(false);
    };

    register_declarative_types(ctx, &theme.manifest.post_types, &theme.manifest.taxonomies);
    for feature in &theme.manifest.supports {
        let _ = wprs_theme::classic::supports::add_theme_support(ctx, feature, Vec::new());
    }
    enqueue_declarative_assets(
        ctx,
        &format!("/wp-content/themes/{}", theme.slug),
        &theme.manifest.styles,
        &theme.manifest.scripts,
    );

    let mut loaded_module = None;
    if let Some(wasm_path) = theme.wasm_path.as_deref() {
        let rt = wasm_runtime()?;
        let module = rt.load_extension(
            &theme.slug,
            wasm_path,
            &theme.root,
            theme.manifest.entry.as_deref(),
        )?;
        wire_wasm_module(
            ctx,
            wprs_wasm::ExtensionKind::Theme,
            Arc::clone(&rt),
            Arc::clone(&module),
            theme.manifest.permissions.clone(),
            theme.views_dir.clone(),
        );
        loaded_module = Some(module);
    }

    let interned_slug = intern_str(theme.slug.clone());
    ctx.theme.dropin_stylesheet = Some(interned_slug);

    let slot = ctx.shared_state.get_or_init(ActiveThemeSlot::default);
    if let Ok(mut guard) = slot.inner.write() {
        *guard = Some(ActiveDropInThemeState {
            theme,
            module: loaded_module,
        });
    }
    Ok(true)
}

/// Normalize a template slug for hierarchy comparison (strips `.html`/`.jinja`/`.j2`).
fn normalize_template_slug(name: &str) -> &str {
    name.strip_suffix(".html")
        .or_else(|| name.strip_suffix(".jinja"))
        .or_else(|| name.strip_suffix(".j2"))
        .unwrap_or(name)
}

/// Find the most specific matching WASM `template_renderer` for a WordPress template hierarchy.
fn resolve_wasm_template_renderer<'a>(
    renderers: &'a [wprs_wasm::TemplateRendererSpec],
    candidates: &[String],
) -> Option<(String, &'a str)> {
    if renderers.is_empty() {
        return None;
    }
    for cand in candidates {
        let cand_norm = normalize_template_slug(cand);
        if let Some(spec) = renderers
            .iter()
            .find(|r| normalize_template_slug(&r.template) == cand_norm)
        {
            return Some((cand_norm.to_owned(), spec.handler.as_str()));
        }
    }
    if let Some(wild) = renderers.iter().find(|r| r.template == "*") {
        let primary = candidates
            .first()
            .map(|c| normalize_template_slug(c).to_owned())
            .unwrap_or_else(|| "index".to_owned());
        return Some((primary, wild.handler.as_str()));
    }
    None
}

/// If the active theme is a drop-in theme (pure WASM in any language via
/// `template_renderers`, or MiniJinja `views/` with optional WASM `template_controllers`),
/// render the front-end page.
pub fn try_serve_dropin_theme(
    ctx: &mut Ctx,
    main: &wprs_query::wp_query::WpQuery,
) -> Result<Option<wprs_feeds::Response>, String> {
    let slot = ctx.shared_state.get_or_init(ActiveThemeSlot::default);
    let state = match slot.inner.read() {
        Ok(guard) => match guard.as_ref() {
            Some(s) => s.clone(),
            None => return Ok(None),
        },
        Err(_) => return Ok(None),
    };
    let views_dir = state.theme.views_dir.as_deref();
    let has_wasm_renderers = state
        .module
        .as_ref()
        .is_some_and(|m| !m.manifest.template_renderers.is_empty());
    if views_dir.is_none() && !has_wasm_renderers {
        return Ok(None);
    }
    let rt = wasm_runtime()?;

    let primary_post = main.posts.first();
    let post_type = primary_post
        .and_then(|p| wprs_query::wp_query::post_field(p, "post_type"))
        .map(|b| String::from_utf8_lossy(b).into_owned());
    let post_slug = primary_post
        .and_then(|p| wprs_query::wp_query::post_field(p, "post_name"))
        .map(|b| String::from_utf8_lossy(b).into_owned());
    let post_id = primary_post.map(wprs_query::wp_query::post_id);

    let custom_template = post_id
        .and_then(|id| ctx.host_get_post_meta(id, "_wp_page_template"))
        .and_then(|tpl| {
            state
                .theme
                .manifest
                .templates
                .get(&tpl)
                .cloned()
                .or_else(|| (!tpl.is_empty() && tpl != "default").then_some(tpl))
        });

    let tax_name = query_var_string(main, "taxonomy");
    let term_slug = query_var_string(main, "term")
        .or_else(|| query_var_string(main, "category_name"))
        .or_else(|| query_var_string(main, "tag"));
    let archive_pt = query_var_string(main, "post_type");

    let query = TemplateQuery {
        is_front_page: main.flags.is_home && !main.flags.is_singular,
        is_home: main.flags.is_home,
        is_404: main.flags.is_404,
        is_search: main.flags.is_search,
        is_singular: main.flags.is_singular,
        is_page: main.flags.is_page,
        is_archive: main.flags.is_archive || main.flags.is_post_type_archive || main.flags.is_tax,
        is_author: main.flags.is_author,
        post_type: post_type.as_deref().or(archive_pt.as_deref()),
        slug: post_slug.as_deref(),
        id: post_id,
        taxonomy: tax_name.as_deref(),
        term_slug: term_slug.as_deref(),
        custom_template: custom_template.as_deref(),
    };

    // 1. Direct WASM theme rendering (`template_renderers`): lets Rust, Go, JS/TS,
    //    Python, C, Zig, AssemblyScript, etc. render full theme HTML natively with
    //    no MiniJinja `views/` directory required.
    if let Some(module) = &state.module {
        let candidates = wprs_wasm::hierarchy_candidates(&query);
        if let Some((matched_template, renderer_handler)) =
            resolve_wasm_template_renderer(&module.manifest.template_renderers, &candidates)
        {
            let mut context = build_template_context(ctx, main, &state.theme, &matched_template);

            // Run matching template controllers first so hybrid controllers also enrich context.
            for ctrl in &module.manifest.template_controllers {
                let ctrl_norm = normalize_template_slug(&ctrl.template);
                if ctrl.template == "*" || ctrl_norm == matched_template {
                    let payload = json!({
                        "template": matched_template,
                        "context": context,
                    });
                    if let Ok(out) = rt.dispatch(
                        module,
                        &ctrl.handler,
                        payload,
                        &state.theme.manifest.permissions,
                        views_dir,
                        ctx,
                    ) && let (Some(dst), Some(src)) =
                        (context.as_object_mut(), out.data.as_object())
                    {
                        for (k, v) in src {
                            dst.insert(k.clone(), v.clone());
                        }
                    }
                }
            }

            if ctx.hooks.did_action("wp_enqueue_scripts") == 0 {
                wprs_hooks::do_action(ctx, "wp_enqueue_scripts", &[]);
            }
            if ctx.hooks.did_action("wp_head") == 0 {
                wprs_hooks::do_action(ctx, "wp_head", &[]);
            }
            if ctx.hooks.did_action("wp_footer") == 0 {
                wprs_hooks::do_action(ctx, "wp_footer", &[]);
            }
            let (wp_head, wp_footer) = render_enqueued_head_footer(ctx);
            if let Some(obj) = context.as_object_mut() {
                obj.insert("wp_head".into(), json!(wp_head));
                obj.insert("wp_footer".into(), json!(wp_footer));
            }

            let payload = json!({
                "template": matched_template,
                "candidates": candidates,
                "context": context,
            });
            let out = rt.dispatch(
                module,
                renderer_handler,
                payload,
                &state.theme.manifest.permissions,
                views_dir,
                ctx,
            )?;

            let default_status = if main.flags.is_404 { 404 } else { 200 };
            let (status, html, extra_headers) = match &out.data {
                JsonValue::String(s) => (default_status, s.clone(), Vec::new()),
                JsonValue::Object(obj) => {
                    let html = obj
                        .get("html")
                        .and_then(JsonValue::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let status = obj
                        .get("status")
                        .and_then(JsonValue::as_u64)
                        .and_then(|s| u16::try_from(s).ok())
                        .filter(|&s| (100..=599).contains(&s))
                        .unwrap_or(default_status);
                    let mut hdrs = Vec::new();
                    if let Some(hmap) = obj.get("headers").and_then(JsonValue::as_object) {
                        for (k, v) in hmap {
                            if let Some(vs) = v.as_str()
                                && !k.is_empty()
                                && !k.contains(['\r', '\n', ':'])
                                && !vs.contains(['\r', '\n'])
                            {
                                hdrs.push((k.clone(), vs.to_owned()));
                            }
                        }
                    }
                    (status, html, hdrs)
                }
                _ => {
                    return Err(format!(
                        "theme '{}' renderer '{renderer_handler}' must return HTML string or {{\"html\":\"...\"}}",
                        state.theme.slug
                    ));
                }
            };

            let mut headers = Vec::with_capacity(extra_headers.len() + 2);
            let has_ct = extra_headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
            if !has_ct {
                headers.push(("Content-Type".into(), "text/html; charset=UTF-8".into()));
            }
            headers.extend(extra_headers);
            headers.push(("X-WPRS-Theme-Engine".into(), "wasm".into()));
            return Ok(Some(wprs_feeds::Response {
                status,
                headers,
                body: html.into_bytes(),
            }));
        }
    }

    // 2. Fallback: native Rust MiniJinja template rendering (`views/`).
    let Some(views_dir) = views_dir else {
        return Ok(None);
    };
    let Some(template_name) = rt.views.resolve_template(views_dir, &query)? else {
        return Ok(None);
    };

    let mut context = build_template_context(ctx, main, &state.theme, &template_name);

    // Run matching `theme.wasm` template controllers (`"*"` then exact template name).
    if let Some(module) = &state.module {
        for ctrl in &module.manifest.template_controllers {
            if ctrl.template == "*" || ctrl.template == template_name {
                let payload = json!({
                    "template": template_name,
                    "context": context,
                });
                match rt.dispatch(
                    module,
                    &ctrl.handler,
                    payload,
                    &state.theme.manifest.permissions,
                    Some(views_dir),
                    ctx,
                ) {
                    Ok(out) => {
                        if let (Some(dst), Some(src)) =
                            (context.as_object_mut(), out.data.as_object())
                        {
                            for (k, v) in src {
                                dst.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    Err(err) => {
                        tracing::error!(
                            theme = %state.theme.slug,
                            handler = %ctrl.handler,
                            %err,
                            "drop-in theme template controller failed"
                        );
                    }
                }
            }
        }
    }

    if ctx.hooks.did_action("wp_enqueue_scripts") == 0 {
        wprs_hooks::do_action(ctx, "wp_enqueue_scripts", &[]);
    }
    if ctx.hooks.did_action("wp_head") == 0 {
        wprs_hooks::do_action(ctx, "wp_head", &[]);
    }
    if ctx.hooks.did_action("wp_footer") == 0 {
        wprs_hooks::do_action(ctx, "wp_footer", &[]);
    }
    let (wp_head, wp_footer) = render_enqueued_head_footer(ctx);
    if let Some(obj) = context.as_object_mut() {
        obj.insert("wp_head".into(), json!(wp_head));
        obj.insert("wp_footer".into(), json!(wp_footer));
    }

    let html = rt.views.render(views_dir, &template_name, &context)?;
    let status = if main.flags.is_404 { 404 } else { 200 };
    Ok(Some(wprs_feeds::Response {
        status,
        headers: vec![
            ("Content-Type".into(), "text/html; charset=UTF-8".into()),
            ("X-WPRS-Theme-Engine".into(), "minijinja".into()),
        ],
        body: html.into_bytes(),
    }))
}

/// Wire every declared hook, route, admin page, meta box, shortcode, cron task,
/// product type, and payment gateway from a `LoadedWasmModule` into `Ctx`.
fn wire_wasm_module(
    ctx: &mut Ctx,
    kind: wprs_wasm::ExtensionKind,
    rt: Arc<WasmRuntime>,
    module: Arc<LoadedWasmModule>,
    perms: ExtensionPermissions,
    views_dir: Option<PathBuf>,
) {
    let manifest = module.manifest.clone();

    // 1. Actions
    for sub in &manifest.actions {
        let rt = Arc::clone(&rt);
        let module = Arc::clone(&module);
        let perms = perms.clone();
        let views_dir = views_dir.clone();
        let handler = sub.handler.clone();
        let hook_name = sub.hook.clone();
        wprs_sdk::hooks::add_action_dynamic(
            ctx,
            &sub.hook,
            i64::from(sub.priority),
            8,
            move |cx: &mut Ctx, args: &[Value]| {
                let payload = json!({
                    "hook": hook_name,
                    "args": args.iter().map(php_to_json).collect::<Vec<_>>(),
                });
                match rt.dispatch(&module, &handler, payload, &perms, views_dir.as_deref(), cx) {
                    Ok(out) => {
                        if let Some(html) = out.data.as_str().filter(|s| !s.is_empty()) {
                            if hook_name == "admin_notices" || hook_name == "all_admin_notices" {
                                cx.admin_plugin_notices.push_str(html);
                                cx.admin_plugin_notices.push('\n');
                            } else if hook_name == "admin_head"
                                || hook_name.starts_with("admin_head-")
                            {
                                cx.admin_plugin_head.push_str(html);
                                cx.admin_plugin_head.push('\n');
                            }
                        }
                    }
                    Err(err) => {
                        tracing::error!(ext = %module.slug, %handler, %err, "WASM action failed");
                    }
                }
            },
        );
    }

    // 2. Filters
    for sub in &manifest.filters {
        let builtin = sub.php_builtin.as_deref().and_then(php_filter::resolve);
        let rt = Arc::clone(&rt);
        let module = Arc::clone(&module);
        let perms = perms.clone();
        let views_dir = views_dir.clone();
        let handler = sub.handler.clone();
        let hook_name = sub.hook.clone();
        wprs_sdk::hooks::add_filter_dynamic(
            ctx,
            &sub.hook,
            i64::from(sub.priority),
            8,
            move |cx: &mut Ctx, args: &[Value]| {
                if let Some(transform) = builtin
                    && let Some(input) = args.first()
                    && let Some(output) = transform(input)
                {
                    return output;
                }
                let value = args.first().cloned().unwrap_or(Value::Null);
                let extra = if args.len() > 1 { &args[1..] } else { &[] };
                let payload = json!({
                    "hook": hook_name,
                    "value": php_to_json(&value),
                    "args": extra.iter().map(php_to_json).collect::<Vec<_>>(),
                });
                match rt.dispatch(&module, &handler, payload, &perms, views_dir.as_deref(), cx) {
                    Ok(out) => json_to_php(&out.data),
                    Err(err) => {
                        tracing::error!(ext = %module.slug, %handler, %err, "WASM filter failed");
                        value
                    }
                }
            },
        );
    }

    let surface = ctx.request_surface;
    // 3. REST Routes (including SSE streaming)
    if surface.rest {
        for route in &manifest.rest_routes {
            let rt = Arc::clone(&rt);
            let module = Arc::clone(&module);
            let perms = perms.clone();
            let views_dir = views_dir.clone();
            let handler = route.handler.clone();
            let methods = route.methods.clone();
            let streaming = route.streaming;
            let full_route = format!(
                "/{}/{}",
                route.namespace.trim_matches('/'),
                route.route.trim_start_matches('/')
            );
            wprs_sdk::register_rest_route(
                ctx,
                full_route,
                Arc::new(move |cx: &mut Ctx, req: &wprs_sdk::PluginRestRequest| {
                    if !methods.is_empty()
                        && !methods.iter().any(|m| m.eq_ignore_ascii_case(&req.method))
                    {
                        return None;
                    }
                    let query_map = php_array_to_json_map(&req.query);
                    let body_str = String::from_utf8_lossy(&req.body).into_owned();
                    let is_form = req.content_type.as_deref().is_some_and(|ct| {
                        ct.to_ascii_lowercase()
                            .starts_with("application/x-www-form-urlencoded")
                    });
                    let form_map = if is_form {
                        let parsed = wprs_php::functions::parse_str_arrays(&req.body);
                        Some(php_array_to_json_map(&parsed))
                    } else {
                        None
                    };
                    let body_json = if let Some(ref fm) = form_map {
                        JsonValue::Object(fm.clone())
                    } else if check_json_depth(body_str.as_bytes(), MAX_REST_JSON_DEPTH).is_ok() {
                        serde_json::from_str::<JsonValue>(&body_str)
                            .unwrap_or_else(|_| JsonValue::String(body_str.clone()))
                    } else {
                        JsonValue::String(body_str.clone())
                    };
                    let headers_map: BTreeMap<String, String> =
                        req.headers.iter().cloned().collect();

                    let payload = json!({
                        "method": req.method,
                        "route": req.route,
                        "query": query_map,
                        "body": body_str,
                        "json": body_json,
                        "form": form_map.map(JsonValue::Object).unwrap_or(JsonValue::Null),
                        "content_type": req.content_type,
                        "headers": headers_map,
                    });

                    match rt.dispatch(&module, &handler, payload, &perms, views_dir.as_deref(), cx)
                    {
                        Ok(out) => Some(build_rest_response(out.data, out.sse_chunks, streaming)),
                        Err(err) => {
                            tracing::error!(ext = %module.slug, %handler, %err, "WASM REST route failed");
                            Some(PluginRestResponse::json(
                            500,
                            json!({ "code": "wprs_wasm_error", "message": "Internal extension error." })
                                .to_string(),
                        ))
                        }
                    }
                }),
            );
        }
    }

    // 4. AJAX Actions
    if surface.ajax || surface.admin {
        for ajax in &manifest.ajax_actions {
            let rt = Arc::clone(&rt);
            let module = Arc::clone(&module);
            let perms = perms.clone();
            let views_dir = views_dir.clone();
            let handler = ajax.handler.clone();
            wprs_sdk::register_ajax_action(
                ctx,
                ajax.action.clone(),
                ajax.nopriv,
                Arc::new(move |cx: &mut Ctx, req: &wprs_sdk::PluginAjaxRequest| {
                    let mut params = php_array_to_json_map(&req.query);
                    for (k, v) in php_array_to_json_map(&req.post) {
                        params.insert(k, v);
                    }
                    let payload = json!({
                        "action": req.action,
                        "method": req.method,
                        "params": params,
                        "user_id": req.user_id,
                        "is_authenticated": req.user_id > 0,
                    });
                    match rt.dispatch(&module, &handler, payload, &perms, views_dir.as_deref(), cx)
                    {
                        Ok(out) => build_rest_response(out.data, out.sse_chunks, false),
                        Err(err) => {
                            tracing::error!(ext = %module.slug, %handler, %err, "WASM AJAX action failed");
                            PluginRestResponse::json(
                            500,
                            json!({ "success": false, "data": { "message": "Internal extension error." } })
                                .to_string(),
                        )
                        }
                    }
                }),
            );
        }
    }

    // 5. WP-Admin Pages & Submenus
    if surface.admin {
        performance::register(ctx, kind, Arc::clone(&module));
        for page in &manifest.admin_pages {
            let rt = Arc::clone(&rt);
            let module = Arc::clone(&module);
            let perms = perms.clone();
            let views_dir = views_dir.clone();
            let handler = page.handler.clone();
            let slug = page.slug.clone();
            wprs_sdk::register_admin_page(
                ctx,
                AdminPageRegistration {
                    meta: AdminPageMeta {
                        slug: page.slug.clone(),
                        parent_slug: page.parent_slug.clone(),
                        page_title: page.page_title.clone(),
                        menu_title: page.menu_title.clone(),
                        capability: page.capability.clone(),
                        icon: page.icon.clone(),
                        position: i64::from(page.position.unwrap_or(80)),
                        ..Default::default()
                    },
                    handler: Arc::new(move |cx: &mut Ctx, req: &wprs_sdk::AdminPageRequest| {
                        let payload = json!({
                            "slug": slug,
                            "method": req.method,
                            "query": php_array_to_json_map(&req.query),
                            "post": php_array_to_json_map(&req.post),
                        });
                        match rt.dispatch(
                            &module,
                            &handler,
                            payload,
                            &perms,
                            views_dir.as_deref(),
                            cx,
                        ) {
                            Ok(out) => {
                                let kind = out
                                    .data
                                    .get("kind")
                                    .and_then(JsonValue::as_str)
                                    .unwrap_or("");
                                if kind == "download"
                                    || out
                                        .data
                                        .get("filename")
                                        .and_then(JsonValue::as_str)
                                        .is_some()
                                {
                                    let content_type = sanitize_header_val(
                                        out.data
                                            .get("content_type")
                                            .and_then(JsonValue::as_str)
                                            .unwrap_or("application/octet-stream"),
                                    );
                                    let filename = sanitize_download_filename(
                                        out.data
                                            .get("filename")
                                            .and_then(JsonValue::as_str)
                                            .unwrap_or("export.txt"),
                                    );
                                    let body = out
                                        .data
                                        .get("body")
                                        .and_then(JsonValue::as_str)
                                        .unwrap_or("")
                                        .as_bytes()
                                        .to_vec();
                                    return AdminPageResponse::Download {
                                        content_type,
                                        filename,
                                        body,
                                    };
                                }
                                if kind == "error"
                                    || (out
                                        .data
                                        .get("status")
                                        .and_then(JsonValue::as_u64)
                                        .is_some()
                                        && out
                                            .data
                                            .get("message")
                                            .and_then(JsonValue::as_str)
                                            .is_some())
                                {
                                    let status = out
                                        .data
                                        .get("status")
                                        .and_then(JsonValue::as_u64)
                                        .unwrap_or(500)
                                        as u16;
                                    let message = out
                                        .data
                                        .get("message")
                                        .and_then(JsonValue::as_str)
                                        .unwrap_or("Error")
                                        .to_owned();
                                    return AdminPageResponse::Error { status, message };
                                }
                                if let Some(redir) =
                                    out.data.get("redirect").and_then(JsonValue::as_str)
                                    && !redir.is_empty()
                                {
                                    return AdminPageResponse::Redirect(sanitize_header_val(redir));
                                }
                                if kind == "page"
                                    || out
                                        .data
                                        .get("head_html")
                                        .and_then(JsonValue::as_str)
                                        .is_some()
                                    || out
                                        .data
                                        .get("footer_html")
                                        .and_then(JsonValue::as_str)
                                        .is_some()
                                {
                                    let body_classes: Vec<String> = out
                                        .data
                                        .get("body_classes")
                                        .and_then(JsonValue::as_str)
                                        .unwrap_or("")
                                        .split_whitespace()
                                        .filter(|c| {
                                            perms.admin_html
                                                || c.bytes().all(|b| {
                                                    b.is_ascii_alphanumeric()
                                                        || b == b'-'
                                                        || b == b'_'
                                                })
                                        })
                                        .map(str::to_owned)
                                        .collect();
                                    let head_html = if perms.admin_html {
                                        out.data
                                            .get("head_html")
                                            .and_then(JsonValue::as_str)
                                            .unwrap_or("")
                                            .to_owned()
                                    } else {
                                        String::new()
                                    };
                                    let raw_content = out
                                        .data
                                        .get("body_html")
                                        .and_then(JsonValue::as_str)
                                        .unwrap_or("");
                                    let content = if perms.admin_html {
                                        raw_content.to_owned()
                                    } else {
                                        html_escape(raw_content)
                                    };
                                    let footer_html = if perms.admin_html {
                                        out.data
                                            .get("footer_html")
                                            .and_then(JsonValue::as_str)
                                            .unwrap_or("")
                                            .to_owned()
                                    } else {
                                        String::new()
                                    };
                                    return AdminPageResponse::Page {
                                        body_classes,
                                        head_html,
                                        content,
                                        footer_html,
                                    };
                                }
                                let body = out
                                    .data
                                    .get("body_html")
                                    .and_then(JsonValue::as_str)
                                    .or_else(|| out.data.as_str())
                                    .unwrap_or("");
                                let safe_body = if perms.admin_html {
                                    body.to_owned()
                                } else {
                                    html_escape(body)
                                };
                                AdminPageResponse::Html(safe_body)
                            }
                            Err(err) => AdminPageResponse::Html(format!(
                                "<div class=\"notice notice-error\"><p>{}</p></div>",
                                html_escape(&err)
                            )),
                        }
                    }),
                },
            );
        }

        // 6. Meta Boxes
        for mb in &manifest.meta_boxes {
            let rt_r = Arc::clone(&rt);
            let mod_r = Arc::clone(&module);
            let perms_r = perms.clone();
            let views_r = views_dir.clone();
            let render_handler = mb.render_handler.clone();

            let save_fn = mb.save_handler.clone().map(|save_handler| {
            let rt_s = Arc::clone(&rt);
            let mod_s = Arc::clone(&module);
            let perms_s = perms.clone();
            let views_s = views_dir.clone();
            Arc::new(move |cx: &mut Ctx, post_id: i64, post_data: &PhpArray| {
                let payload = json!({
                    "post_id": post_id,
                    "fields": php_array_to_json_map(post_data),
                });
                if let Err(err) = rt_s.dispatch(
                    &mod_s,
                    &save_handler,
                    payload,
                    &perms_s,
                    views_s.as_deref(),
                    cx,
                ) {
                    tracing::error!(ext = %mod_s.slug, %save_handler, %err, "WASM meta box save failed");
                }
            }) as wprs_sdk::MetaBoxSaveFn<Ctx>
        });

            wprs_sdk::register_meta_box(
                ctx,
                MetaBoxRegistration {
                    id: mb.id.clone(),
                    title: mb.title.clone(),
                    post_types: mb.post_types.clone(),
                    context: mb.context.clone(),
                    render: Arc::new(move |cx: &mut Ctx, post: &wprs_sdk::MetaBoxPost| {
                        let payload = json!({
                            "id": post.id,
                            "post_type": post.post_type,
                            "title": post.post_title,
                            "status": post.post_status,
                            "page_template": post.page_template,
                        });
                        match rt_r.dispatch(
                            &mod_r,
                            &render_handler,
                            payload,
                            &perms_r,
                            views_r.as_deref(),
                            cx,
                        ) {
                            Ok(out) => {
                                let raw = out.data.as_str().unwrap_or("");
                                if perms_r.admin_html {
                                    raw.to_owned()
                                } else {
                                    html_escape(raw)
                                }
                            }
                            Err(err) => format!("<p class=\"error\">{}</p>", html_escape(&err)),
                        }
                    }),
                    save_post: save_fn,
                },
            );
        }
    }

    // 7. Shortcodes
    for sc in &manifest.shortcodes {
        let rt = Arc::clone(&rt);
        let module = Arc::clone(&module);
        let perms = perms.clone();
        let views_dir = views_dir.clone();
        let handler = sc.handler.clone();
        wprs_sdk::register_shortcode(
            ctx,
            sc.tag.clone(),
            Arc::new(
                move |cx: &mut Ctx, attrs: &PhpArray, content: Option<&[u8]>, tag: &str| {
                    let payload = json!({
                        "tag": tag,
                        "attrs": php_array_to_json_map(attrs),
                        "content": content.map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default(),
                    });
                    match rt.dispatch(&module, &handler, payload, &perms, views_dir.as_deref(), cx)
                    {
                        Ok(out) => out.data.as_str().unwrap_or("").to_owned(),
                        Err(err) => {
                            tracing::error!(ext = %module.slug, %handler, %err, "WASM shortcode failed");
                            String::new()
                        }
                    }
                },
            ),
        );
    }

    // 8. Cron Tasks
    for cron in &manifest.cron_tasks {
        let rt = Arc::clone(&rt);
        let module = Arc::clone(&module);
        let perms = perms.clone();
        let views_dir = views_dir.clone();
        let handler = cron.handler.clone();
        wprs_sdk::register_cron_task(
            ctx,
            cron.hook.clone(),
            Arc::new(move |cx: &mut Ctx| {
                rt.dispatch(
                    &module,
                    &handler,
                    json!({}),
                    &perms,
                    views_dir.as_deref(),
                    cx,
                )
                .map(|_| ())
            }),
        );
    }

    // 9. Frontend Routes
    for fr in &manifest.frontend_routes {
        let rt = Arc::clone(&rt);
        let module = Arc::clone(&module);
        let perms = perms.clone();
        let views_dir = views_dir.clone();
        let handler = fr.handler.clone();
        let prefix = fr.prefix.clone();
        wprs_sdk::register_frontend_route(
            ctx,
            format!("{}:{}", manifest.slug, fr.prefix),
            Arc::new(move |cx: &mut Ctx, req: &wprs_sdk::PluginFrontendRequest| {
                if !req.path.starts_with(&prefix) {
                    return None;
                }
                let payload = json!({
                    "method": req.method,
                    "path": req.path,
                    "query": php_array_to_json_map(&req.query),
                    "body": String::from_utf8_lossy(&req.body),
                });
                match rt.dispatch(&module, &handler, payload, &perms, views_dir.as_deref(), cx) {
                    Ok(out) => {
                        if out.data.is_null() {
                            return None;
                        }
                        let status = out
                            .data
                            .get("status")
                            .and_then(JsonValue::as_u64)
                            .unwrap_or(200) as u16;
                        let content_type = sanitize_header_val(
                            out.data
                                .get("content_type")
                                .and_then(JsonValue::as_str)
                                .unwrap_or("text/html; charset=UTF-8"),
                        );
                        let body = out
                            .data
                            .get("body")
                            .and_then(JsonValue::as_str)
                            .or_else(|| out.data.as_str())
                            .unwrap_or("")
                            .as_bytes()
                            .to_vec();
                        let mut headers = vec![("Content-Type".into(), content_type)];
                        if let Some(hdrs) = out.data.get("headers").and_then(JsonValue::as_object) {
                            for (k, v) in hdrs {
                                if let Some(vs) = v.as_str()
                                    && !k.eq_ignore_ascii_case("content-type")
                                    && !k
                                        .bytes()
                                        .any(|b| b == b'\r' || b == b'\n' || b == 0 || b == b':')
                                {
                                    headers.push((k.clone(), sanitize_header_val(vs)));
                                }
                            }
                        }
                        Some(PluginFrontendResponse {
                            status,
                            headers,
                            body,
                        })
                    }
                    Err(err) => {
                        tracing::error!(ext = %module.slug, %handler, %err, "WASM frontend route failed");
                        Some(PluginFrontendResponse {
                            status: 500,
                            headers: vec![(
                                "Content-Type".into(),
                                "text/plain; charset=UTF-8".into(),
                            )],
                            body: b"Internal extension error.".to_vec(),
                        })
                    }
                }
            }),
        );
    }

    // 9b. Dynamic Gutenberg Blocks
    for blk in &manifest.dynamic_blocks {
        let rt = Arc::clone(&rt);
        let module = Arc::clone(&module);
        let perms = perms.clone();
        let views_dir = views_dir.clone();
        let handler = blk.handler.clone();
        let block_name = blk.name.clone();
        wprs_sdk::register_dynamic_block(
            ctx,
            blk.name.clone(),
            blk.title.clone(),
            Arc::new(move |cx: &mut Ctx, attrs: &PhpArray, content: &[u8]| {
                let attrs_map = php_array_to_json_map(attrs);
                let payload = json!({
                    "name": block_name,
                    "attrs": attrs_map,
                    "attributes": attrs_map,
                    "content": String::from_utf8_lossy(content),
                });
                match rt.dispatch(&module, &handler, payload, &perms, views_dir.as_deref(), cx) {
                    Ok(out) => out.data.as_str().unwrap_or("").to_owned(),
                    Err(err) => {
                        tracing::error!(ext = %module.slug, %handler, %err, "WASM dynamic block failed");
                        String::new()
                    }
                }
            }),
        );
    }

    // 9c. Gutenberg Block Bindings Sources
    for binding in &manifest.block_bindings {
        let rt = Arc::clone(&rt);
        let module = Arc::clone(&module);
        let perms = perms.clone();
        let views_dir = views_dir.clone();
        let handler = binding.handler.clone();
        let source_name = binding.name.clone();
        wprs_sdk::register_block_bindings_source(
            ctx,
            BlockBindingSource {
                name: binding.name.clone(),
                label: binding.label.clone(),
                get_value: Arc::new(
                    move |cx: &mut Ctx,
                          source_args: &PhpArray,
                          block_ctx: &PhpArray,
                          attr: &str| {
                        let payload = json!({
                            "source": source_name,
                            "args": php_array_to_json_map(source_args),
                            "context": php_array_to_json_map(block_ctx),
                            "attribute": attr,
                        });
                        match rt.dispatch(
                            &module,
                            &handler,
                            payload,
                            &perms,
                            views_dir.as_deref(),
                            cx,
                        ) {
                            Ok(out) if !out.data.is_null() => Some(json_to_php(&out.data)),
                            Ok(_) => None,
                            Err(err) => {
                                tracing::error!(ext = %module.slug, %handler, %err, "WASM block binding failed");
                                None
                            }
                        }
                    },
                ),
            },
        );
    }

    // 9d. REST Post Fields (`register_rest_field`)
    for field in &manifest.rest_post_fields {
        let rt_g = Arc::clone(&rt);
        let mod_g = Arc::clone(&module);
        let perms_g = perms.clone();
        let views_g = views_dir.clone();
        let get_handler = field.get_handler.clone();
        let fname_g = field.name.clone();

        let update_callback = field.update_handler.clone().map(|upd_handler| {
            let rt_u = Arc::clone(&rt);
            let mod_u = Arc::clone(&module);
            let perms_u = perms.clone();
            let views_u = views_dir.clone();
            let fname_u = field.name.clone();
            Arc::new(
                move |cx: &mut Ctx, post_id: i64, post_type: &str, value: &Value| {
                    let payload = json!({
                        "field": fname_u,
                        "post_id": post_id,
                        "post_type": post_type,
                        "value": php_to_json(value),
                    });
                    rt_u.dispatch(
                        &mod_u,
                        &upd_handler,
                        payload,
                        &perms_u,
                        views_u.as_deref(),
                        cx,
                    )
                    .map(|_| ())
                },
            ) as wprs_sdk::RestPostFieldUpdateFn<Ctx>
        });

        wprs_sdk::register_rest_post_field(
            ctx,
            RestPostFieldRegistration {
                field_name: field.name.clone(),
                post_types: field.post_types.clone(),
                get_callback: Arc::new(move |cx: &mut Ctx, post_id: i64, post_type: &str| {
                    let payload = json!({
                        "field": fname_g,
                        "post_id": post_id,
                        "post_type": post_type,
                    });
                    match rt_g.dispatch(
                        &mod_g,
                        &get_handler,
                        payload,
                        &perms_g,
                        views_g.as_deref(),
                        cx,
                    ) {
                        Ok(out) if !out.data.is_null() => Some(json_to_php(&out.data)),
                        _ => None,
                    }
                }),
                update_callback,
            },
        );
    }

    // 9e. WP-CLI Subcommands (`wprs wp <name>`)
    for cli in &manifest.cli_commands {
        let rt = Arc::clone(&rt);
        let module = Arc::clone(&module);
        let perms = perms.clone();
        let views_dir = views_dir.clone();
        let handler = cli.handler.clone();
        let cmd_name = cli.name.clone();
        wprs_sdk::register_cli_command(
            ctx,
            cli.name.clone(),
            cli.description.clone(),
            Arc::new(
                move |cx: &mut Ctx,
                      args: &[String],
                      flags: &std::collections::HashMap<String, String>| {
                    let payload = json!({
                        "command": cmd_name,
                        "args": args,
                        "flags": flags,
                    });
                    let out =
                        rt.dispatch(&module, &handler, payload, &perms, views_dir.as_deref(), cx)?;
                    Ok(match out.data {
                        JsonValue::String(s) => s,
                        JsonValue::Null => String::new(),
                        other => other.to_string(),
                    })
                },
            ),
        );
    }

    // 10. Custom Commerce Product Types (`product_type_selector` filter)
    if !manifest.product_types.is_empty() {
        let types = manifest.product_types.clone();
        wprs_sdk::hooks::add_filter_dynamic(
            ctx,
            "product_type_selector",
            10,
            1,
            move |_cx: &mut Ctx, args: &[Value]| {
                let mut arr = match args.first().cloned() {
                    Some(Value::Array(a)) => a,
                    _ => PhpArray::new(),
                };
                for pt in &types {
                    arr.insert(
                        Key::from_bytes(pt.slug.as_bytes().to_vec()),
                        Value::String(pt.label.as_bytes().to_vec()),
                    );
                }
                Value::Array(arr)
            },
        );
    }

    // 11. Custom Commerce Payment Gateways
    if !manifest.payment_gateways.is_empty() {
        let ext_reg = ctx
            .shared_state
            .get_or_init(ExternalGatewayRegistry::default);
        if let Ok(mut guard) = ext_reg.gateways.write() {
            for gw in &manifest.payment_gateways {
                let spec = ExternalGatewaySpec {
                    id: gw.id.clone(),
                    title: gw.title.clone(),
                    description: gw.description.clone(),
                    enabled: true,
                    supports: gw.supports.clone(),
                };
                if let Some(slot) = guard
                    .iter_mut()
                    .find(|existing| existing.id.eq_ignore_ascii_case(&spec.id))
                {
                    *slot = spec;
                } else {
                    guard.push(spec);
                }
            }
        }
    }

    for gw in &manifest.payment_gateways {
        let gw_id = gw.id.clone();
        wprs_sdk::hooks::add_filter_dynamic(
            ctx,
            "woocommerce_payment_gateways",
            10,
            1,
            move |_cx: &mut Ctx, args: &[Value]| {
                let mut arr = match args.first().cloned() {
                    Some(Value::Array(a)) => a,
                    _ => PhpArray::new(),
                };
                let already = arr.iter().any(|(_, v)| {
                    matches!(v, Value::String(b) if b.eq_ignore_ascii_case(gw_id.as_bytes()))
                });
                if !already {
                    let next_idx = arr.len() as i64;
                    arr.insert(Key::Int(next_idx), Value::String(gw_id.as_bytes().to_vec()));
                }
                Value::Array(arr)
            },
        );

        let rt_p = Arc::clone(&rt);
        let mod_p = Arc::clone(&module);
        let perms_p = perms.clone();
        let views_p = views_dir.clone();
        let proc_handler = gw.process_handler.clone();
        let hook_name = format!("wprs_commerce_process_gateway_{}", gw.id);
        wprs_sdk::hooks::add_filter_dynamic(
            ctx,
            &hook_name,
            10,
            2,
            move |cx: &mut Ctx, args: &[Value]| {
                let payload = args
                    .get(1)
                    .or_else(|| args.first())
                    .and_then(|v| match v {
                        Value::String(b) => serde_json::from_slice::<JsonValue>(b).ok(),
                        other => Some(php_to_json(other)),
                    })
                    .unwrap_or(JsonValue::Null);
                match rt_p.dispatch(
                    &mod_p,
                    &proc_handler,
                    payload,
                    &perms_p,
                    views_p.as_deref(),
                    cx,
                ) {
                    Ok(out) => Value::String(
                        serde_json::to_vec(&json!({ "ok": true, "result": out.data }))
                            .unwrap_or_default(),
                    ),
                    Err(err) => Value::String(
                        serde_json::to_vec(&json!({ "ok": false, "error": err }))
                            .unwrap_or_default(),
                    ),
                }
            },
        );

        if let Some(refund_handler) = gw.refund_handler.clone() {
            let rt_r = Arc::clone(&rt);
            let mod_r = Arc::clone(&module);
            let perms_r = perms.clone();
            let views_r = views_dir.clone();
            let refund_hook = format!("wprs_commerce_refund_gateway_{}", gw.id);
            wprs_sdk::hooks::add_filter_dynamic(
                ctx,
                &refund_hook,
                10,
                2,
                move |cx: &mut Ctx, args: &[Value]| {
                    let payload = args
                        .get(1)
                        .or_else(|| args.first())
                        .and_then(|v| match v {
                            Value::String(b) => serde_json::from_slice::<JsonValue>(b).ok(),
                            other => Some(php_to_json(other)),
                        })
                        .unwrap_or(JsonValue::Null);
                    match rt_r.dispatch(
                        &mod_r,
                        &refund_handler,
                        payload,
                        &perms_r,
                        views_r.as_deref(),
                        cx,
                    ) {
                        Ok(out) => Value::String(
                            serde_json::to_vec(&json!({ "ok": true, "result": out.data }))
                                .unwrap_or_default(),
                        ),
                        Err(err) => Value::String(
                            serde_json::to_vec(&json!({ "ok": false, "error": err }))
                                .unwrap_or_default(),
                        ),
                    }
                },
            );
        }
    }

    // 12. Custom Commerce Shipping Rate Providers
    for sp in &manifest.shipping_providers {
        let rt = Arc::clone(&rt);
        let module = Arc::clone(&module);
        let perms = perms.clone();
        let views_dir = views_dir.clone();
        let handler = sp.handler.clone();
        wprs_sdk::hooks::add_filter_dynamic(
            ctx,
            "wprs_commerce_shipping_rates",
            10,
            2,
            move |cx: &mut Ctx, args: &[Value]| {
                let mut current: Vec<JsonValue> = args
                    .first()
                    .and_then(|v| match v {
                        Value::String(b) => serde_json::from_slice::<Vec<JsonValue>>(b).ok(),
                        _ => None,
                    })
                    .unwrap_or_default();
                let payload = args
                    .get(1)
                    .and_then(|v| match v {
                        Value::String(b) => serde_json::from_slice::<JsonValue>(b).ok(),
                        other => Some(php_to_json(other)),
                    })
                    .unwrap_or(JsonValue::Null);
                match rt.dispatch(&module, &handler, payload, &perms, views_dir.as_deref(), cx) {
                    Ok(out) => {
                        if let Some(items) = out.data.as_array() {
                            current.extend(items.iter().cloned());
                        } else if out.data.is_object() {
                            current.push(out.data);
                        }
                    }
                    Err(err) => {
                        tracing::error!(ext = %module.slug, %handler, %err, "WASM shipping provider failed");
                    }
                }
                Value::String(serde_json::to_vec(&current).unwrap_or_else(|_| b"[]".to_vec()))
            },
        );
    }

    // 13. Custom Commerce Tax Providers
    for tp in &manifest.tax_providers {
        let rt = Arc::clone(&rt);
        let module = Arc::clone(&module);
        let perms = perms.clone();
        let views_dir = views_dir.clone();
        let handler = tp.handler.clone();
        wprs_sdk::hooks::add_filter_dynamic(
            ctx,
            "wprs_commerce_tax_lines",
            10,
            2,
            move |cx: &mut Ctx, args: &[Value]| {
                let mut current: Vec<JsonValue> = args
                    .first()
                    .and_then(|v| match v {
                        Value::String(b) => serde_json::from_slice::<Vec<JsonValue>>(b).ok(),
                        _ => None,
                    })
                    .unwrap_or_default();
                let payload = args
                    .get(1)
                    .and_then(|v| match v {
                        Value::String(b) => serde_json::from_slice::<JsonValue>(b).ok(),
                        other => Some(php_to_json(other)),
                    })
                    .unwrap_or(JsonValue::Null);
                match rt.dispatch(&module, &handler, payload, &perms, views_dir.as_deref(), cx) {
                    Ok(out) => {
                        if let Some(items) = out.data.as_array() {
                            current.extend(items.iter().cloned());
                        } else if out.data.is_object() {
                            current.push(out.data);
                        }
                    }
                    Err(err) => {
                        tracing::error!(ext = %module.slug, %handler, %err, "WASM tax provider failed");
                    }
                }
                Value::String(serde_json::to_vec(&current).unwrap_or_else(|_| b"[]".to_vec()))
            },
        );
    }
}

fn build_rest_response(
    data: JsonValue,
    sse_chunks: Vec<SseChunk>,
    streaming: bool,
) -> PluginRestResponse {
    let explicit_non_streaming = data.get("streaming").and_then(JsonValue::as_bool) == Some(false);
    let is_sse = !sse_chunks.is_empty()
        || data.get("streaming").and_then(JsonValue::as_bool) == Some(true)
        || (streaming && !explicit_non_streaming && data.get("status").is_none());
    if is_sse {
        let mut body = String::new();
        for chunk in sse_chunks {
            if let Some(ev) = chunk.event {
                body.push_str("event: ");
                body.push_str(&sanitize_header_val(&ev));
                body.push('\n');
            }
            for line in chunk.data.lines() {
                body.push_str("data: ");
                body.push_str(line);
                body.push('\n');
            }
            body.push('\n');
        }
        let mut headers = vec![
            (
                "Content-Type".into(),
                "text/event-stream; charset=UTF-8".into(),
            ),
            (
                "Cache-Control".into(),
                "no-cache, no-store, must-revalidate".into(),
            ),
            ("X-Accel-Buffering".into(), "no".into()),
        ];
        if let Some(hdrs) = data.get("headers").and_then(JsonValue::as_object) {
            for (k, v) in hdrs {
                if let Some(vs) = v.as_str()
                    && !k.eq_ignore_ascii_case("content-type")
                    && !k.eq_ignore_ascii_case("cache-control")
                    && !k.eq_ignore_ascii_case("x-accel-buffering")
                    && !k
                        .bytes()
                        .any(|b| b == b'\r' || b == b'\n' || b == 0 || b == b':')
                {
                    headers.push((k.clone(), sanitize_header_val(vs)));
                }
            }
        }
        return PluginRestResponse {
            status: 200,
            headers,
            body: body.into_bytes(),
        };
    }

    if let Some(obj) = data.as_object()
        && obj.contains_key("status")
        && obj.contains_key("body")
    {
        let status = obj.get("status").and_then(JsonValue::as_u64).unwrap_or(200) as u16;
        let content_type = sanitize_header_val(
            obj.get("content_type")
                .and_then(JsonValue::as_str)
                .unwrap_or("application/json; charset=UTF-8"),
        );
        let body = match obj.get("body") {
            Some(JsonValue::String(s)) => s.as_bytes().to_vec(),
            Some(JsonValue::Null) | None => Vec::new(),
            Some(other) => other.to_string().into_bytes(),
        };
        let mut headers = vec![("Content-Type".into(), content_type)];
        if let Some(hdrs) = obj.get("headers").and_then(JsonValue::as_object) {
            for (k, v) in hdrs {
                if let Some(vs) = v.as_str()
                    && !k.eq_ignore_ascii_case("content-type")
                    && !k
                        .bytes()
                        .any(|b| b == b'\r' || b == b'\n' || b == 0 || b == b':')
                {
                    headers.push((k.clone(), sanitize_header_val(vs)));
                }
            }
        }
        return PluginRestResponse {
            status,
            headers,
            body,
        };
    }

    PluginRestResponse::json(200, data.to_string())
}

fn register_declarative_types(
    ctx: &mut Ctx,
    post_types: &[PostTypeSpec],
    taxonomies: &[TaxonomySpec],
) {
    if post_types.is_empty() && taxonomies.is_empty() {
        return;
    }
    let reg = ctx.shared_state.get_or_init(DeclarativeRegistry::default);
    if !post_types.is_empty()
        && let Ok(mut guard) = reg.post_types.write()
    {
        for pt in post_types {
            if !pt.slug.is_empty() && !guard.iter().any(|existing| existing.slug == pt.slug) {
                guard.push(pt.clone());
            }
        }
    }
    if !taxonomies.is_empty()
        && let Ok(mut guard) = reg.taxonomies.write()
    {
        for tax in taxonomies {
            if !tax.slug.is_empty() && !guard.iter().any(|existing| existing.slug == tax.slug) {
                guard.push(tax.clone());
            }
        }
    }
}

fn enqueue_declarative_assets(
    ctx: &mut Ctx,
    base_url: &str,
    styles: &[AssetSpec],
    scripts: &[AssetSpec],
) {
    if styles.is_empty() && scripts.is_empty() {
        return;
    }
    for st in styles {
        if st.scope == AssetScope::Admin {
            continue;
        }
        let href = resolve_asset_url(base_url, &st.src, st.version.as_deref());
        ctx.dropin_assets.styles.push(format!(
            "<link rel=\"stylesheet\" id=\"{}-css\" href=\"{}\" media=\"{}\" />",
            html_escape(&st.handle),
            html_escape(&href),
            html_escape(&st.media)
        ));
    }
    for sc in scripts {
        if sc.scope == AssetScope::Admin {
            continue;
        }
        let src = resolve_asset_url(base_url, &sc.src, sc.version.as_deref());
        let mut attrs = String::new();
        if sc.module {
            attrs.push_str(" type=\"module\"");
        }
        if sc.defer {
            attrs.push_str(" defer");
        }
        let tag = format!(
            "<script id=\"{}-js\" src=\"{}\"{}></script>",
            html_escape(&sc.handle),
            html_escape(&src),
            attrs
        );
        if sc.in_footer {
            ctx.dropin_assets.footer_scripts.push(tag);
        } else {
            ctx.dropin_assets.head_scripts.push(tag);
        }
    }
}

fn render_enqueued_head_footer(ctx: &Ctx) -> (String, String) {
    let mut head = String::new();
    for s in &ctx.dropin_assets.styles {
        head.push_str(s);
        head.push('\n');
    }
    for s in &ctx.dropin_assets.head_scripts {
        head.push_str(s);
        head.push('\n');
    }
    for s in &ctx.dropin_assets.head_html {
        head.push_str(s);
        head.push('\n');
    }
    let mut footer = String::new();
    for s in &ctx.dropin_assets.footer_scripts {
        footer.push_str(s);
        footer.push('\n');
    }
    for s in &ctx.dropin_assets.footer_html {
        footer.push_str(s);
        footer.push('\n');
    }
    (head, footer)
}

/// Inject drop-in plugin `wp_head` / `wp_footer` HTML, enqueued styles, and scripts
/// into any rendered HTML response (including bundled block and classic themes).
pub fn inject_head_footer_html(ctx: &mut Ctx, html_bytes: &mut Vec<u8>) {
    if ctx.hooks.did_action("wp_enqueue_scripts") == 0 {
        wprs_hooks::do_action(ctx, "wp_enqueue_scripts", &[]);
    }
    if ctx.hooks.did_action("wp_head") == 0 {
        wprs_hooks::do_action(ctx, "wp_head", &[]);
    }
    if ctx.hooks.did_action("wp_footer") == 0 {
        wprs_hooks::do_action(ctx, "wp_footer", &[]);
    }
    let (head, footer) = render_enqueued_head_footer(ctx);
    if head.is_empty() && footer.is_empty() {
        return;
    }
    let mut html = String::from_utf8_lossy(html_bytes).into_owned();
    if !head.is_empty() {
        if let Some(pos) = html.to_ascii_lowercase().find("</head>") {
            html.insert_str(pos, &head);
        } else {
            html.insert_str(0, &head);
        }
    }
    if !footer.is_empty() {
        if let Some(pos) = html.to_ascii_lowercase().rfind("</body>") {
            html.insert_str(pos, &footer);
        } else {
            html.push_str(&footer);
        }
    }
    *html_bytes = html.into_bytes();
}

fn resolve_asset_url(base_url: &str, src: &str, version: Option<&str>) -> String {
    let url = if src.starts_with("http://") || src.starts_with("https://") || src.starts_with('/') {
        src.to_owned()
    } else {
        format!(
            "{}/{}",
            base_url.trim_end_matches('/'),
            src.trim_start_matches('/')
        )
    };
    if let Some(ver) = version
        && !ver.is_empty()
    {
        let sep = if url.contains('?') { '&' } else { '?' };
        format!("{url}{sep}ver={ver}")
    } else {
        url
    }
}

fn build_template_context(
    ctx: &mut Ctx,
    main: &wprs_query::wp_query::WpQuery,
    theme: &DiscoveredDropInTheme,
    template_name: &str,
) -> JsonValue {
    let site_url = ctx.host_site_url();
    let blogname = ctx.host_blogname();
    let tagline = ctx.get_option("blogdescription").unwrap_or_default();
    let posts: Vec<JsonValue> = main
        .posts
        .iter()
        .map(|row| post_row_to_json(ctx, row))
        .collect();
    let current_post = posts.first().cloned().unwrap_or(JsonValue::Null);

    let product = if current_post.get("post_type").and_then(JsonValue::as_str) == Some("product")
        && let Some(id) = current_post.get("id").and_then(JsonValue::as_i64)
    {
        ctx.commerce_get_product(id)
            .ok()
            .flatten()
            .unwrap_or(JsonValue::Null)
    } else {
        JsonValue::Null
    };

    let (wp_head, wp_footer) = render_enqueued_head_footer(ctx);
    let mut classes = vec![format!("theme-{}", theme.slug)];
    if main.flags.is_home {
        classes.push("home".into());
    }
    if main.flags.is_singular {
        classes.push("singular".into());
    }
    if main.flags.is_404 {
        classes.push("error404".into());
    }
    let classes_php = json_to_php(&json!(classes));
    let filtered_classes = wprs_hooks::apply_filters(ctx, "body_class", classes_php, &[]);
    let body_class = match php_to_json(&filtered_classes) {
        JsonValue::Array(arr) => arr
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect::<Vec<_>>()
            .join(" "),
        JsonValue::String(s) => s,
        _ => classes.join(" "),
    };

    let page_title = current_post
        .get("title")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&blogname);
    let title_parts = json_to_php(&json!({
        "title": page_title,
        "site": blogname,
        "tagline": tagline,
    }));
    let filtered_title = wprs_hooks::apply_filters(ctx, "document_title_parts", title_parts, &[]);
    let document_title = match php_to_json(&filtered_title) {
        JsonValue::Object(m) => {
            let t = m.get("title").and_then(JsonValue::as_str).unwrap_or("");
            let s = m.get("site").and_then(JsonValue::as_str).unwrap_or("");
            if !t.is_empty() && !s.is_empty() && t != s {
                format!("{t} – {s}")
            } else if !t.is_empty() {
                t.to_owned()
            } else {
                s.to_owned()
            }
        }
        JsonValue::String(s) => s,
        _ => blogname.clone(),
    };

    let theme_uri = format!(
        "{}/wp-content/themes/{}",
        site_url.trim_end_matches('/'),
        theme.slug
    );
    json!({
        "template": template_name,
        "document_title": document_title,
        "site": {
            "name": blogname,
            "description": tagline,
            "url": site_url,
            "language_attributes": "lang=\"en-US\"",
            "theme": {
                "slug": theme.slug,
                "name": theme.manifest.name,
                "link": theme_uri,
                "uri": theme_uri,
            },
        },
        "theme": {
            "slug": theme.slug,
            "name": theme.manifest.name,
            "version": theme.manifest.version,
            "link": theme_uri,
            "uri": theme_uri,
        },
        "query": {
            "is_home": main.flags.is_home,
            "is_singular": main.flags.is_singular,
            "is_page": main.flags.is_page,
            "is_archive": main.flags.is_archive,
            "is_search": main.flags.is_search,
            "is_404": main.flags.is_404,
            "found_posts": main.found_posts,
        },
        "post": current_post,
        "posts": posts,
        "product": product,
        "current_user": ctx.current_user(),
        "body_class": body_class,
        "wp_head": wp_head,
        "wp_footer": wp_footer,
    })
}

fn post_row_to_json(ctx: &mut Ctx, row: &Vec<(String, Option<Vec<u8>>)>) -> JsonValue {
    let id = wprs_query::wp_query::post_id(row);
    let field = |name: &str| {
        wprs_query::wp_query::post_field(row, name)
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .unwrap_or_default()
    };
    let raw_title = field("post_title");
    let title = match wprs_hooks::apply_filters(
        ctx,
        "the_title",
        Value::String(raw_title.as_bytes().to_vec()),
        &[Value::Int(id)],
    ) {
        Value::String(b) => String::from_utf8_lossy(&b).into_owned(),
        _ => raw_title,
    };
    let raw_content = field("post_content");
    let content = match wprs_hooks::apply_filters(
        ctx,
        "the_content",
        Value::String(raw_content.as_bytes().to_vec()),
        &[],
    ) {
        Value::String(b) => String::from_utf8_lossy(&b).into_owned(),
        _ => raw_content,
    };
    let fields = ctx
        .scf_get_fields(id)
        .unwrap_or(JsonValue::Object(Map::new()));
    let slug = field("post_name");
    let site_url = ctx.host_site_url();
    let permalink = if slug.is_empty() {
        format!("{}/?p={id}", site_url.trim_end_matches('/'))
    } else {
        format!("{}/{slug}/", site_url.trim_end_matches('/'))
    };
    json!({
        "id": id,
        "title": title,
        "slug": slug,
        "content": content,
        "excerpt": field("post_excerpt"),
        "status": field("post_status"),
        "post_type": field("post_type"),
        "date": field("post_date"),
        "author_id": field("post_author").parse::<i64>().unwrap_or(0),
        "permalink": permalink,
        "link": permalink,
        "fields": fields,
        "meta": fields,
    })
}

fn query_var_string(main: &wprs_query::wp_query::WpQuery, name: &str) -> Option<String> {
    match main.vars.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(b)) if !b.is_empty() => Some(String::from_utf8_lossy(b).into_owned()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// WasmHostBridge implementation for Ctx
// ---------------------------------------------------------------------------

impl WasmHostBridge for Ctx {
    fn site_url(&mut self) -> String {
        self.host_site_url()
    }

    fn admin_url(&mut self, path: &str) -> String {
        self.host_admin_url(path)
    }

    fn current_user(&mut self) -> JsonValue {
        let uid = self.host_current_user_id();
        if uid == 0 {
            return JsonValue::Null;
        }
        let roles = read_user_roles(self, uid);
        match self.host_user_info(uid) {
            Some(u) => json!({
                "id": u.id,
                "login": u.login,
                "email": u.email,
                "display_name": u.display_name,
                "roles": roles,
            }),
            None => JsonValue::Null,
        }
    }

    fn current_user_can(&mut self, capability: &str) -> bool {
        self.host_current_user_can(capability)
    }

    fn client_ip(&self) -> Option<String> {
        self.request_ip.clone()
    }

    fn create_nonce(&mut self, action: &str) -> String {
        self.host_create_nonce(action)
    }

    fn verify_nonce(&mut self, nonce: &str, action: &str) -> bool {
        self.host_verify_nonce(nonce, action)
    }

    fn get_option(&mut self, name: &str) -> Option<String> {
        match wprs_options::get(self, name, None).ok()? {
            Value::Bool(false) | Value::Null => None,
            Value::String(b) => Some(String::from_utf8_lossy(&b).into_owned()),
            other => Some(php_to_json(&other).to_string()),
        }
    }

    fn update_option(&mut self, name: &str, value: &str) -> Result<(), String> {
        wprs_options::update(
            self,
            name,
            Value::String(value.as_bytes().to_vec()),
            &Value::Null,
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    fn delete_option(&mut self, name: &str) -> Result<(), String> {
        wprs_options::delete(self, name)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn get_transient(&mut self, name: &str) -> Option<String> {
        match wprs_options::transients::get(self, name).ok()? {
            Value::Bool(false) | Value::Null => None,
            Value::String(b) => Some(String::from_utf8_lossy(&b).into_owned()),
            other => Some(php_to_json(&other).to_string()),
        }
    }

    fn set_transient(&mut self, name: &str, value: &str, ttl_secs: u64) -> Result<(), String> {
        wprs_options::transients::set(
            self,
            name,
            Value::String(value.as_bytes().to_vec()),
            &Value::Int(ttl_secs as i64),
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    fn delete_transient(&mut self, name: &str) -> Result<(), String> {
        wprs_options::transients::delete(self, name)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn db_query(&mut self, sql: &str, params: &[JsonValue]) -> Result<Vec<JsonValue>, String> {
        let prefix = self.host_table_prefix();
        let driver = self.database.driver();
        let bound = bind_sql(driver, &sql.replace("{prefix}", &prefix), params)?;
        let rows = self.host_db_query(&bound)?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let mut obj = Map::new();
                for (k, v) in row {
                    obj.insert(k, v.map(JsonValue::String).unwrap_or(JsonValue::Null));
                }
                JsonValue::Object(obj)
            })
            .collect())
    }

    fn db_execute(&mut self, sql: &str, params: &[JsonValue]) -> Result<JsonValue, String> {
        let prefix = self.host_table_prefix();
        let driver = self.database.driver();
        let bound = bind_sql(driver, &sql.replace("{prefix}", &prefix), params)?;
        let affected = self.host_db_execute(&bound)?;
        let last_id = wprs_db::Connection::last_insert_id(&self.connection);
        Ok(json!({ "affected_rows": affected, "last_insert_id": last_id }))
    }

    fn get_post(&mut self, id: i64) -> Result<Option<JsonValue>, String> {
        let p = self.host_table_prefix();
        let rows = self.host_db_query(&format!(
            "SELECT ID, post_title, post_name, post_content, post_excerpt, post_status, post_type, post_date, post_author \
             FROM {p}posts WHERE ID = {id} LIMIT 1"
        ))?;
        Ok(rows.into_iter().next().map(sql_row_to_post_json))
    }

    fn query_posts(&mut self, args: &JsonValue) -> Result<Vec<JsonValue>, String> {
        let p = self.host_table_prefix();
        let post_type = args
            .get("post_type")
            .and_then(JsonValue::as_str)
            .unwrap_or("post");
        let status = args
            .get("post_status")
            .and_then(JsonValue::as_str)
            .unwrap_or("publish");
        let limit = args
            .get("posts_per_page")
            .and_then(JsonValue::as_i64)
            .unwrap_or(20)
            .clamp(1, 200);
        let offset = args
            .get("offset")
            .and_then(JsonValue::as_i64)
            .unwrap_or(0)
            .max(0);
        let sql = format!(
            "SELECT ID, post_title, post_name, post_content, post_excerpt, post_status, post_type, post_date, post_author \
             FROM {p}posts WHERE post_type = '{}' AND post_status = '{}' ORDER BY post_date DESC LIMIT {limit} OFFSET {offset}",
            sql_escape_str_for(self.database.driver(), post_type),
            sql_escape_str_for(self.database.driver(), status)
        );
        let rows = self.host_db_query(&sql)?;
        Ok(rows.into_iter().map(sql_row_to_post_json).collect())
    }

    fn insert_post(&mut self, post: &JsonValue) -> Result<i64, String> {
        let title = post
            .get("post_title")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let content = post
            .get("post_content")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let post_type = post
            .get("post_type")
            .and_then(JsonValue::as_str)
            .unwrap_or("post");
        let status = post
            .get("post_status")
            .and_then(JsonValue::as_str)
            .unwrap_or("draft");
        let slug = post
            .get("post_name")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let p = self.host_table_prefix();
        let author = self.host_current_user_id().max(1);
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let sql = format!(
            "INSERT INTO {p}posts (post_author, post_date, post_date_gmt, post_content, post_title, post_excerpt, \
             post_status, comment_status, ping_status, post_password, post_name, to_ping, pinged, post_modified, \
             post_modified_gmt, post_content_filtered, post_parent, guid, menu_order, post_type, post_mime_type, comment_count) \
             VALUES ({author}, '{now}', '{now}', '{}', '{}', '', '{}', 'closed', 'closed', '', '{}', '', '', '{now}', '{now}', '', 0, '', 0, '{}', '', 0)",
            sql_escape_str_for(self.database.driver(), content),
            sql_escape_str_for(self.database.driver(), title),
            sql_escape_str_for(self.database.driver(), status),
            sql_escape_str_for(self.database.driver(), slug),
            sql_escape_str_for(self.database.driver(), post_type),
        );
        self.host_db_execute(&sql)?;
        let rows = self.host_db_query(&format!("SELECT MAX(ID) AS id FROM {p}posts"))?;
        Ok(rows
            .first()
            .map(|r| col(r, "id"))
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0))
    }

    fn update_post(&mut self, id: i64, post: &JsonValue) -> Result<(), String> {
        let p = self.host_table_prefix();
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let mut sets = vec![
            format!("post_modified = '{now}'"),
            format!("post_modified_gmt = '{now}'"),
        ];
        if let Some(title) = post.get("post_title").and_then(JsonValue::as_str) {
            sets.push(format!(
                "post_title = '{}'",
                sql_escape_str_for(self.database.driver(), title)
            ));
        }
        if let Some(content) = post.get("post_content").and_then(JsonValue::as_str) {
            sets.push(format!(
                "post_content = '{}'",
                sql_escape_str_for(self.database.driver(), content)
            ));
        }
        if let Some(excerpt) = post.get("post_excerpt").and_then(JsonValue::as_str) {
            sets.push(format!(
                "post_excerpt = '{}'",
                sql_escape_str_for(self.database.driver(), excerpt)
            ));
        }
        if let Some(status) = post.get("post_status").and_then(JsonValue::as_str) {
            sets.push(format!(
                "post_status = '{}'",
                sql_escape_str_for(self.database.driver(), status)
            ));
        }
        if let Some(slug) = post.get("post_name").and_then(JsonValue::as_str) {
            sets.push(format!(
                "post_name = '{}'",
                sql_escape_str_for(self.database.driver(), slug)
            ));
        }
        self.host_db_execute(&format!(
            "UPDATE {p}posts SET {} WHERE ID = {id}",
            sets.join(", ")
        ))?;
        Ok(())
    }

    fn delete_post(&mut self, id: i64, force: bool) -> Result<(), String> {
        let p = self.host_table_prefix();
        if force {
            let _ = self.host_db_execute(&format!("DELETE FROM {p}postmeta WHERE post_id = {id}"));
            self.host_db_execute(&format!("DELETE FROM {p}posts WHERE ID = {id}"))?;
        } else {
            self.host_db_execute(&format!(
                "UPDATE {p}posts SET post_status = 'trash' WHERE ID = {id}"
            ))?;
        }
        Ok(())
    }

    fn get_post_meta(&mut self, post_id: i64, key: &str) -> Option<String> {
        self.host_get_post_meta(post_id, key)
    }

    fn get_post_meta_batch(
        &mut self,
        post_ids: &[i64],
        keys: &[String],
    ) -> Result<JsonValue, String> {
        if post_ids.is_empty() {
            return Ok(json!({}));
        }
        let p = self.host_table_prefix();
        let ids_csv = post_ids
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let key_clause = if keys.is_empty() {
            String::new()
        } else {
            let quoted = keys
                .iter()
                .map(|k| format!("'{}'", sql_escape_str_for(self.database.driver(), k)))
                .collect::<Vec<_>>()
                .join(",");
            format!(" AND meta_key IN ({quoted})")
        };
        let rows = self.host_db_query(&format!(
            "SELECT post_id, meta_key, meta_value FROM {p}postmeta WHERE post_id IN ({ids_csv}){key_clause} ORDER BY meta_id ASC"
        ))?;
        let mut out = Map::new();
        for row in rows {
            let pid = col(&row, "post_id");
            let k = col(&row, "meta_key");
            let v = col(&row, "meta_value");
            let entry = out
                .entry(pid)
                .or_insert_with(|| JsonValue::Object(Map::new()));
            if let Some(map) = entry.as_object_mut() {
                map.insert(k, JsonValue::String(v));
            }
        }
        Ok(JsonValue::Object(out))
    }

    fn update_post_meta(&mut self, post_id: i64, key: &str, value: &str) -> Result<(), String> {
        self.host_update_post_meta(post_id, key, value)
    }

    fn delete_post_meta(&mut self, post_id: i64, key: &str) -> Result<(), String> {
        self.host_delete_post_meta(post_id, key)
    }

    fn get_terms(&mut self, taxonomy: &str, object_ids: &[i64]) -> Result<Vec<JsonValue>, String> {
        let p = self.host_table_prefix();
        let sql = if object_ids.is_empty() {
            format!(
                "SELECT t.term_id, t.name, t.slug, tt.taxonomy, tt.count \
                 FROM {p}terms t JOIN {p}term_taxonomy tt ON t.term_id = tt.term_id \
                 WHERE tt.taxonomy = '{}' ORDER BY t.name ASC",
                sql_escape_str_for(self.database.driver(), taxonomy)
            )
        } else {
            let ids = object_ids
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "SELECT tr.object_id, t.term_id, t.name, t.slug, tt.taxonomy \
                 FROM {p}term_relationships tr \
                 JOIN {p}term_taxonomy tt ON tr.term_taxonomy_id = tt.term_taxonomy_id \
                 JOIN {p}terms t ON tt.term_id = t.term_id \
                 WHERE tt.taxonomy = '{}' AND tr.object_id IN ({ids}) ORDER BY t.name ASC",
                sql_escape_str_for(self.database.driver(), taxonomy)
            )
        };
        let rows = self.host_db_query(&sql)?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let mut m = Map::new();
                for (k, v) in r {
                    m.insert(k, v.map(JsonValue::String).unwrap_or(JsonValue::Null));
                }
                JsonValue::Object(m)
            })
            .collect())
    }

    fn get_user(&mut self, id: u64) -> Result<Option<JsonValue>, String> {
        let roles = read_user_roles(self, id);
        Ok(self.host_user_info(id).map(|u| {
            json!({
                "id": u.id,
                "login": u.login,
                "email": u.email,
                "display_name": u.display_name,
                "roles": roles,
            })
        }))
    }

    fn query_users(&mut self, args: &JsonValue) -> Result<Vec<JsonValue>, String> {
        let limit = args
            .get("number")
            .or_else(|| args.get("per_page"))
            .and_then(JsonValue::as_u64)
            .unwrap_or(50)
            .clamp(1, 500) as usize;
        Ok(self
            .host_list_users(limit)
            .into_iter()
            .map(|u| {
                json!({
                    "id": u.id,
                    "login": u.login,
                    "email": u.email,
                    "display_name": u.display_name,
                })
            })
            .collect())
    }

    fn create_user(
        &mut self,
        login: &str,
        email: &str,
        password: &str,
        role: &str,
    ) -> Result<u64, String> {
        let effective_role = if role.trim().is_empty() {
            "subscriber"
        } else {
            role
        };
        self.host_create_user(login, email, password, effective_role)
    }

    fn update_user(
        &mut self,
        id: u64,
        email: Option<&str>,
        display_name: Option<&str>,
    ) -> Result<(), String> {
        self.host_update_user(id, email, display_name)
    }

    fn get_user_meta(&mut self, user_id: u64, key: &str) -> Option<String> {
        if is_sensitive_user_meta_key(key) {
            return None;
        }
        let p = self.host_table_prefix();
        let rows = self
            .host_db_query(&format!(
                "SELECT meta_value FROM {p}usermeta WHERE user_id = {user_id} AND meta_key = '{}' ORDER BY umeta_id DESC LIMIT 1",
                sql_escape_str_for(self.database.driver(), key)
            ))
            .ok()?;
        rows.first().map(|r| col(r, "meta_value"))
    }

    fn update_user_meta(&mut self, user_id: u64, key: &str, value: &str) -> Result<(), String> {
        if is_sensitive_user_meta_key(key) {
            return Err(format!(
                "modifying sensitive user meta key '{key}' is forbidden"
            ));
        }
        let p = self.host_table_prefix();
        let existing = self.host_db_query(&format!(
            "SELECT umeta_id FROM {p}usermeta WHERE user_id = {user_id} AND meta_key = '{}' LIMIT 1",
            sql_escape_str_for(self.database.driver(), key)
        ))?;
        if existing.is_empty() {
            self.host_db_execute(&format!(
                "INSERT INTO {p}usermeta (user_id, meta_key, meta_value) VALUES ({user_id}, '{}', '{}')",
                sql_escape_str_for(self.database.driver(), key),
                sql_escape_str_for(self.database.driver(), value),
            ))?;
        } else {
            self.host_db_execute(&format!(
                "UPDATE {p}usermeta SET meta_value = '{}' WHERE user_id = {user_id} AND meta_key = '{}'",
                sql_escape_str_for(self.database.driver(), value),
                sql_escape_str_for(self.database.driver(), key),
            ))?;
        }
        Ok(())
    }

    fn ensure_role(
        &mut self,
        slug: &str,
        display_name: &str,
        caps: &[String],
    ) -> Result<(), String> {
        let cap_refs: Vec<&str> = caps.iter().map(String::as_str).collect();
        self.host_ensure_role(slug, display_name, &cap_refs)
    }

    fn get_media(&mut self, id: i64) -> Result<Option<JsonValue>, String> {
        Ok(self.host_attachment_info(id).map(|m| {
            json!({
                "id": m.id,
                "url": m.url,
                "alt": m.alt,
                "title": m.title,
                "width": m.width,
                "height": m.height,
            })
        }))
    }

    fn list_media(&mut self, args: &JsonValue) -> Result<Vec<JsonValue>, String> {
        let limit = args
            .get("per_page")
            .and_then(JsonValue::as_u64)
            .unwrap_or(50)
            .clamp(1, 200) as usize;
        Ok(self
            .host_list_media(limit)
            .into_iter()
            .map(|m| {
                json!({
                    "id": m.id,
                    "url": m.url,
                    "alt": m.alt,
                    "title": m.title,
                    "width": m.width,
                    "height": m.height,
                })
            })
            .collect())
    }

    fn query_comments(&mut self, args: &JsonValue) -> Result<Vec<JsonValue>, String> {
        let p = self.host_table_prefix();
        let limit = args
            .get("number")
            .or_else(|| args.get("per_page"))
            .and_then(JsonValue::as_i64)
            .unwrap_or(50)
            .clamp(1, 200);
        let mut where_clauses = Vec::new();
        if let Some(post_id) = args.get("post_id").and_then(JsonValue::as_i64) {
            where_clauses.push(format!("comment_post_ID = {post_id}"));
        }
        if let Some(status) = args.get("status").and_then(JsonValue::as_str) {
            let mapped = match status {
                "approve" | "approved" => "1",
                "hold" | "pending" => "0",
                other => other,
            };
            where_clauses.push(format!(
                "comment_approved = '{}'",
                sql_escape_str_for(self.database.driver(), mapped)
            ));
        }
        let where_sql = if where_clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", where_clauses.join(" AND "))
        };
        let rows = self.host_db_query(&format!(
            "SELECT comment_ID, comment_post_ID, comment_author, comment_author_email, comment_author_url, \
             comment_author_IP, comment_date, comment_content, comment_approved, comment_type, user_id \
             FROM {p}comments{where_sql} ORDER BY comment_ID DESC LIMIT {limit}"
        ))?;
        Ok(rows
            .into_iter()
            .map(|r| {
                json!({
                    "id": col(&r, "comment_ID").parse::<i64>().unwrap_or(0),
                    "post_id": col(&r, "comment_post_ID").parse::<i64>().unwrap_or(0),
                    "author": col(&r, "comment_author"),
                    "author_email": col(&r, "comment_author_email"),
                    "author_url": col(&r, "comment_author_url"),
                    "author_ip": col(&r, "comment_author_IP"),
                    "date": col(&r, "comment_date"),
                    "content": col(&r, "comment_content"),
                    "status": col(&r, "comment_approved"),
                    "type": col(&r, "comment_type"),
                    "user_id": col(&r, "user_id").parse::<i64>().unwrap_or(0),
                })
            })
            .collect())
    }

    fn insert_comment(&mut self, comment: &JsonValue) -> Result<i64, String> {
        let p = self.host_table_prefix();
        let post_id = comment
            .get("post_id")
            .and_then(JsonValue::as_i64)
            .unwrap_or(0);
        let author = comment
            .get("author")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let email = comment
            .get("author_email")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let url = comment
            .get("author_url")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let ip = comment
            .get("author_ip")
            .and_then(JsonValue::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| self.request_ip.clone().unwrap_or_default());
        let content = comment
            .get("content")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let status = comment
            .get("status")
            .and_then(JsonValue::as_str)
            .unwrap_or("1");
        let ctype = comment
            .get("type")
            .and_then(JsonValue::as_str)
            .unwrap_or("comment");
        let user_id = comment
            .get("user_id")
            .and_then(JsonValue::as_u64)
            .unwrap_or_else(|| self.host_current_user_id());
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
        self.host_db_execute(&format!(
            "INSERT INTO {p}comments (comment_post_ID, comment_author, comment_author_email, comment_author_url, \
             comment_author_IP, comment_date, comment_date_gmt, comment_content, comment_karma, comment_approved, \
             comment_agent, comment_type, comment_parent, user_id) \
             VALUES ({post_id}, '{}', '{}', '{}', '{}', '{now}', '{now}', '{}', 0, '{}', 'WPRS', '{}', 0, {user_id})",
            sql_escape_str_for(self.database.driver(), author),
            sql_escape_str_for(self.database.driver(), email),
            sql_escape_str_for(self.database.driver(), url),
            sql_escape_str_for(self.database.driver(), &ip),
            sql_escape_str_for(self.database.driver(), content),
            sql_escape_str_for(self.database.driver(), status),
            sql_escape_str_for(self.database.driver(), ctype),
        ))?;
        let rows = self.host_db_query(&format!("SELECT MAX(comment_ID) AS id FROM {p}comments"))?;
        Ok(rows
            .first()
            .map(|r| col(r, "id"))
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0))
    }

    fn update_comment_status(&mut self, id: i64, status: &str) -> Result<(), String> {
        let p = self.host_table_prefix();
        let mapped = match status {
            "approve" | "approved" => "1",
            "hold" | "pending" => "0",
            other => other,
        };
        self.host_db_execute(&format!(
            "UPDATE {p}comments SET comment_approved = '{}' WHERE comment_ID = {id}",
            sql_escape_str_for(self.database.driver(), mapped)
        ))?;
        Ok(())
    }

    fn cache_get(&mut self, group: &str, key: &str) -> Option<String> {
        let lookup = self
            .cache
            .get(
                &Value::String(key.as_bytes().to_vec()),
                group.as_bytes(),
                false,
            )
            .ok()?;
        if !lookup.found {
            return None;
        }
        match lookup.value {
            Value::String(b) => Some(String::from_utf8_lossy(&b).into_owned()),
            other => Some(php_to_json(&other).to_string()),
        }
    }

    fn cache_set(&mut self, group: &str, key: &str, value: &str) {
        let _ = self.cache.set(
            &Value::String(key.as_bytes().to_vec()),
            Value::String(value.as_bytes().to_vec()),
            group.as_bytes(),
            0,
        );
    }

    fn cache_delete(&mut self, group: &str, key: &str) {
        let _ = self
            .cache
            .delete(&Value::String(key.as_bytes().to_vec()), group.as_bytes());
    }

    fn cache_flush_page_cache(&mut self) {
        let _ = self.cache.flush();
        self.runtime_cache.bump_options();
        self.runtime_cache.bump_theme_chrome();
    }

    fn scf_get_field(&mut self, post_id: i64, name: &str) -> Result<JsonValue, String> {
        let fields = self.scf_get_fields(post_id)?;
        Ok(fields.get(name).cloned().unwrap_or(JsonValue::Null))
    }

    fn scf_get_fields(&mut self, post_id: i64) -> Result<JsonValue, String> {
        let p = self.host_table_prefix();
        let rows = self.host_db_query(&format!(
            "SELECT meta_key, meta_value FROM {p}postmeta WHERE post_id = {post_id} ORDER BY meta_id ASC"
        ))?;
        let mut all_meta: BTreeMap<String, String> = BTreeMap::new();
        for row in rows {
            all_meta.insert(col(&row, "meta_key"), col(&row, "meta_value"));
        }
        Ok(JsonValue::Object(rehydrate_acf_meta(&all_meta)))
    }

    fn scf_update_field(
        &mut self,
        post_id: i64,
        name: &str,
        value: &JsonValue,
    ) -> Result<(), String> {
        let encoded = match value {
            JsonValue::String(s) => s.clone(),
            other => other.to_string(),
        };
        self.host_update_post_meta(post_id, name, &encoded)
    }

    fn scf_get_user_field(&mut self, user_id: u64, name: &str) -> Result<JsonValue, String> {
        if is_sensitive_user_meta_key(name) {
            return Err(format!(
                "access to sensitive user meta key '{name}' is forbidden"
            ));
        }
        match self.get_user_meta(user_id, name) {
            Some(raw) => Ok(serde_json::from_str(&raw).unwrap_or(JsonValue::String(raw))),
            None => Ok(JsonValue::Null),
        }
    }

    fn scf_get_term_field(&mut self, term_id: i64, name: &str) -> Result<JsonValue, String> {
        let p = self.host_table_prefix();
        let rows = self.host_db_query(&format!(
            "SELECT meta_value FROM {p}termmeta WHERE term_id = {term_id} AND meta_key = '{}' ORDER BY meta_id DESC LIMIT 1",
            sql_escape_str_for(self.database.driver(), name)
        ))?;
        match rows.first().map(|r| col(r, "meta_value")) {
            Some(raw) => Ok(serde_json::from_str(&raw).unwrap_or(JsonValue::String(raw))),
            None => Ok(JsonValue::Null),
        }
    }

    fn scf_get_option_field(&mut self, name: &str) -> Result<JsonValue, String> {
        let clean = name.strip_prefix("options_").unwrap_or(name);
        if clean.is_empty()
            || clean.starts_with('_')
            || clean.bytes().any(|b| b <= 0x20 || b == 0x7f)
        {
            return Err(format!("invalid SCF option field name '{name}'"));
        }
        let opt_key = format!("options_{clean}");
        match self.get_option(&opt_key) {
            Some(raw) => Ok(serde_json::from_str(&raw).unwrap_or(JsonValue::String(raw))),
            None => Ok(JsonValue::Null),
        }
    }

    fn commerce_get_product(&mut self, id: i64) -> Result<Option<JsonValue>, String> {
        let p = self.host_table_prefix();
        let rows = self.host_db_query(&format!(
            "SELECT id, slug, name, product_type, status, sku, regular_price_cents, sale_price_cents, \
             description, short_description, stock_status, stock_quantity, image_url \
             FROM {p}wc_products WHERE id = {id} LIMIT 1"
        ))?;
        Ok(rows.into_iter().next().map(wc_product_row_to_json))
    }

    fn commerce_list_products(&mut self, args: &JsonValue) -> Result<Vec<JsonValue>, String> {
        let p = self.host_table_prefix();
        let limit = args
            .get("per_page")
            .and_then(JsonValue::as_i64)
            .unwrap_or(20)
            .clamp(1, 200);
        let offset = args
            .get("offset")
            .and_then(JsonValue::as_i64)
            .unwrap_or(0)
            .max(0);
        let status = args
            .get("status")
            .and_then(JsonValue::as_str)
            .unwrap_or("publish");
        let type_clause = args
            .get("product_type")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .map(|t| {
                format!(
                    " AND product_type = '{}'",
                    sql_escape_str_for(self.database.driver(), t)
                )
            })
            .unwrap_or_default();
        let rows = self.host_db_query(&format!(
            "SELECT id, slug, name, product_type, status, sku, regular_price_cents, sale_price_cents, \
             description, short_description, stock_status, stock_quantity, image_url \
             FROM {p}wc_products WHERE status = '{}'{type_clause} ORDER BY id DESC LIMIT {limit} OFFSET {offset}",
            sql_escape_str_for(self.database.driver(), status)
        ))?;
        Ok(rows.into_iter().map(wc_product_row_to_json).collect())
    }

    fn commerce_create_product(&mut self, product: &JsonValue) -> Result<i64, String> {
        let p = self.host_table_prefix();
        let name = product
            .get("name")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let slug = product
            .get("slug")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                name.to_ascii_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                    .collect::<String>()
            });
        let product_type = product
            .get("product_type")
            .and_then(JsonValue::as_str)
            .unwrap_or("simple");
        let status = product
            .get("status")
            .and_then(JsonValue::as_str)
            .unwrap_or("publish");
        let sku = product.get("sku").and_then(JsonValue::as_str).unwrap_or("");
        let regular_cents = product
            .get("regular_price_cents")
            .and_then(JsonValue::as_i64)
            .or_else(|| {
                product
                    .get("regular_price")
                    .or_else(|| product.get("price"))
                    .and_then(JsonValue::as_str)
                    .map(parse_price_cents)
            })
            .unwrap_or(0);
        let desc = product
            .get("description")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let short_desc = product
            .get("short_description")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let stock_qty = product
            .get("stock_quantity")
            .and_then(JsonValue::as_i64)
            .unwrap_or(0);
        let manage_stock = if product.get("stock_quantity").is_some() {
            1
        } else {
            0
        };
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
        self.host_db_execute(&format!(
            "INSERT INTO {p}wc_products (slug, name, product_type, status, sku, regular_price_cents, \
             description, short_description, manage_stock, stock_quantity, created_at, updated_at) \
             VALUES ('{}', '{}', '{}', '{}', '{}', {regular_cents}, '{}', '{}', {manage_stock}, {stock_qty}, '{now}', '{now}')",
            sql_escape_str_for(self.database.driver(), &slug),
            sql_escape_str_for(self.database.driver(), name),
            sql_escape_str_for(self.database.driver(), product_type),
            sql_escape_str_for(self.database.driver(), status),
            sql_escape_str_for(self.database.driver(), sku),
            sql_escape_str_for(self.database.driver(), desc),
            sql_escape_str_for(self.database.driver(), short_desc),
        ))?;
        let rows = self.host_db_query(&format!("SELECT MAX(id) AS id FROM {p}wc_products"))?;
        Ok(rows
            .first()
            .map(|r| col(r, "id"))
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0))
    }

    fn commerce_update_product(&mut self, id: i64, product: &JsonValue) -> Result<(), String> {
        let p = self.host_table_prefix();
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let mut sets = vec![format!("updated_at = '{now}'")];
        if let Some(n) = product.get("name").and_then(JsonValue::as_str) {
            sets.push(format!(
                "name = '{}'",
                sql_escape_str_for(self.database.driver(), n)
            ));
        }
        if let Some(s) = product.get("slug").and_then(JsonValue::as_str) {
            sets.push(format!(
                "slug = '{}'",
                sql_escape_str_for(self.database.driver(), s)
            ));
        }
        if let Some(d) = product.get("description").and_then(JsonValue::as_str) {
            sets.push(format!(
                "description = '{}'",
                sql_escape_str_for(self.database.driver(), d)
            ));
        }
        if let Some(st) = product.get("status").and_then(JsonValue::as_str) {
            sets.push(format!(
                "status = '{}'",
                sql_escape_str_for(self.database.driver(), st)
            ));
        }
        if let Some(sku) = product.get("sku").and_then(JsonValue::as_str) {
            sets.push(format!(
                "sku = '{}'",
                sql_escape_str_for(self.database.driver(), sku)
            ));
        }
        if let Some(pt) = product.get("product_type").and_then(JsonValue::as_str) {
            sets.push(format!(
                "product_type = '{}'",
                sql_escape_str_for(self.database.driver(), pt)
            ));
        }
        if let Some(c) = product
            .get("regular_price_cents")
            .and_then(JsonValue::as_i64)
        {
            sets.push(format!("regular_price_cents = {c}"));
        } else if let Some(s) = product
            .get("regular_price")
            .or_else(|| product.get("price"))
            .and_then(JsonValue::as_str)
        {
            sets.push(format!("regular_price_cents = {}", parse_price_cents(s)));
        }
        if let Some(c) = product.get("sale_price_cents").and_then(JsonValue::as_i64) {
            sets.push(format!("sale_price_cents = {c}"));
        } else if let Some(s) = product.get("sale_price").and_then(JsonValue::as_str) {
            if s.is_empty() {
                sets.push("sale_price_cents = NULL".into());
            } else {
                sets.push(format!("sale_price_cents = {}", parse_price_cents(s)));
            }
        }
        if let Some(q) = product.get("stock_quantity").and_then(JsonValue::as_i64) {
            sets.push(format!("stock_quantity = {q}"));
        }
        if let Some(ss) = product.get("stock_status").and_then(JsonValue::as_str) {
            sets.push(format!(
                "stock_status = '{}'",
                sql_escape_str_for(self.database.driver(), ss)
            ));
        }
        self.host_db_execute(&format!(
            "UPDATE {p}wc_products SET {} WHERE id = {id}",
            sets.join(", ")
        ))?;
        Ok(())
    }

    fn commerce_get_order(&mut self, id: i64) -> Result<Option<JsonValue>, String> {
        let p = self.host_table_prefix();
        let rows = self.host_db_query(&format!(
            "SELECT id, order_number, status, currency, total_cents, customer_id, customer_email, \
             payment_method, transaction_id, created_at \
             FROM {p}wc_orders WHERE id = {id} LIMIT 1"
        ))?;
        let Some(row) = rows.into_iter().next() else {
            return Ok(None);
        };
        let items = self
            .host_db_query(&format!(
                "SELECT id, product_id, variation_id, name, sku, quantity, unit_price_cents, total_cents, meta_json \
                 FROM {p}wc_order_items WHERE order_id = {id}"
            ))
            .unwrap_or_default()
            .into_iter()
            .map(|r| {
                let meta: JsonValue =
                    serde_json::from_str(&col(&r, "meta_json")).unwrap_or(json!({}));
                json!({
                    "id": col(&r, "id").parse::<i64>().unwrap_or(0),
                    "product_id": col(&r, "product_id").parse::<i64>().unwrap_or(0),
                    "variation_id": col(&r, "variation_id").parse::<i64>().unwrap_or(0),
                    "name": col(&r, "name"),
                    "sku": col(&r, "sku"),
                    "quantity": col(&r, "quantity").parse::<i64>().unwrap_or(1),
                    "unit_price_cents": col(&r, "unit_price_cents").parse::<i64>().unwrap_or(0),
                    "total_cents": col(&r, "total_cents").parse::<i64>().unwrap_or(0),
                    "meta": meta,
                })
            })
            .collect::<Vec<_>>();
        let total_cents = col(&row, "total_cents").parse::<i64>().unwrap_or(0);
        Ok(Some(json!({
            "id": id,
            "order_number": col(&row, "order_number"),
            "status": col(&row, "status"),
            "currency": col(&row, "currency"),
            "total_cents": total_cents,
            "total": format_cents_decimal(total_cents),
            "customer_id": col(&row, "customer_id").parse::<i64>().unwrap_or(0),
            "billing_email": col(&row, "customer_email"),
            "payment_method": col(&row, "payment_method"),
            "transaction_id": col(&row, "transaction_id"),
            "date_created": col(&row, "created_at"),
            "items": items,
        })))
    }

    fn commerce_list_orders(&mut self, args: &JsonValue) -> Result<Vec<JsonValue>, String> {
        let p = self.host_table_prefix();
        let limit = args
            .get("per_page")
            .and_then(JsonValue::as_i64)
            .unwrap_or(20)
            .clamp(1, 200);
        let offset = args
            .get("offset")
            .and_then(JsonValue::as_i64)
            .unwrap_or(0)
            .max(0);
        let status_clause = args
            .get("status")
            .and_then(JsonValue::as_str)
            .map(|s| {
                let norm = s.strip_prefix("wc-").unwrap_or(s);
                format!(
                    " WHERE status = '{}'",
                    sql_escape_str_for(self.database.driver(), norm)
                )
            })
            .unwrap_or_default();
        let rows = self.host_db_query(&format!(
            "SELECT id, order_number, status, currency, total_cents, customer_id, customer_email, \
             payment_method, transaction_id, created_at \
             FROM {p}wc_orders{status_clause} ORDER BY id DESC LIMIT {limit} OFFSET {offset}"
        ))?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let total_cents = col(&row, "total_cents").parse::<i64>().unwrap_or(0);
                json!({
                    "id": col(&row, "id").parse::<i64>().unwrap_or(0),
                    "order_number": col(&row, "order_number"),
                    "status": col(&row, "status"),
                    "currency": col(&row, "currency"),
                    "total_cents": total_cents,
                    "total": format_cents_decimal(total_cents),
                    "customer_id": col(&row, "customer_id").parse::<i64>().unwrap_or(0),
                    "billing_email": col(&row, "customer_email"),
                    "payment_method": col(&row, "payment_method"),
                    "transaction_id": col(&row, "transaction_id"),
                    "date_created": col(&row, "created_at"),
                })
            })
            .collect())
    }

    fn commerce_list_coupons(&mut self, args: &JsonValue) -> Result<Vec<JsonValue>, String> {
        let p = self.host_table_prefix();
        let limit = args
            .get("per_page")
            .and_then(JsonValue::as_i64)
            .unwrap_or(50)
            .clamp(1, 200);
        let rows = self.host_db_query(&format!(
            "SELECT id, code, discount_type, amount, free_shipping, usage_count, usage_limit, status \
             FROM {p}wc_coupons ORDER BY id DESC LIMIT {limit}"
        ))?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let mut m = Map::new();
                for (k, v) in r {
                    m.insert(k, v.map(JsonValue::String).unwrap_or(JsonValue::Null));
                }
                JsonValue::Object(m)
            })
            .collect())
    }

    fn commerce_update_order_status(
        &mut self,
        id: i64,
        status: &str,
        note: Option<&str>,
    ) -> Result<(), String> {
        let p = self.host_table_prefix();
        let normalized = status.strip_prefix("wc-").unwrap_or(status);
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
        self.host_db_execute(&format!(
            "UPDATE {p}wc_orders SET status = '{}', updated_at = '{now}' WHERE id = {id}",
            sql_escape_str_for(self.database.driver(), normalized)
        ))?;
        if let Some(n) = note
            && !n.is_empty()
        {
            let _ = self.commerce_add_order_note(id, n, false);
        }
        Ok(())
    }

    fn commerce_add_order_note(
        &mut self,
        id: i64,
        note: &str,
        customer_note: bool,
    ) -> Result<i64, String> {
        let p = self.host_table_prefix();
        let now = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let flag = if customer_note { 1 } else { 0 };
        self.host_db_execute(&format!(
            "INSERT INTO {p}wc_order_notes (order_id, author, note, is_customer_note, created_at) \
             VALUES ({id}, 'Commerce', '{}', {flag}, '{now}')",
            sql_escape_str_for(self.database.driver(), note)
        ))?;
        let rows = self.host_db_query(&format!("SELECT MAX(id) AS id FROM {p}wc_order_notes"))?;
        Ok(rows
            .first()
            .map(|r| col(r, "id"))
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0))
    }

    fn commerce_get_cart(&mut self) -> Result<JsonValue, String> {
        let cookies = self.host_cookies();
        let session_key = cookies
            .iter()
            .find(|(k, _)| k == "wprs_commerce_session" || k == "wprs_wc_cart_key")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        if session_key.is_empty() {
            return Ok(json!({ "items": [], "coupons": [] }));
        }
        let p = self.host_table_prefix();
        let rows = self.host_db_query(&format!(
            "SELECT cart_json, applied_coupons_json, chosen_shipping_method \
             FROM {p}wc_sessions WHERE session_key = '{}' LIMIT 1",
            sql_escape_str_for(self.database.driver(), &session_key)
        ))?;
        let Some(row) = rows.first() else {
            return Ok(json!({ "items": [], "coupons": [] }));
        };
        let items: JsonValue =
            serde_json::from_str(&col(row, "cart_json")).unwrap_or_else(|_| json!([]));
        let coupons: JsonValue =
            serde_json::from_str(&col(row, "applied_coupons_json")).unwrap_or_else(|_| json!([]));
        Ok(json!({
            "items": items,
            "coupons": coupons,
            "chosen_shipping_method": col(row, "chosen_shipping_method"),
        }))
    }

    fn commerce_add_cart_fee(
        &mut self,
        name: &str,
        amount_cents: i64,
        taxable: bool,
    ) -> Result<(), String> {
        let fees = self
            .shared_state
            .get_or_init(ExternalCartFeesRegistry::default);
        fees.push_current(ExternalCartFee {
            name: name.to_owned(),
            amount_cents,
            taxable,
        });
        Ok(())
    }

    fn http_request(
        &mut self,
        method: &str,
        url: &str,
        headers: &BTreeMap<String, String>,
        body: Option<&str>,
        timeout_ms: Option<u64>,
    ) -> Result<JsonValue, String> {
        let mut clean_headers = Vec::with_capacity(headers.len());
        for (k, v) in headers {
            if k.bytes()
                .any(|b| b == b'\r' || b == b'\n' || b == 0 || b == b':')
                || v.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
            {
                return Err(format!("invalid HTTP header: {k}"));
            }
            clean_headers.push((k.clone(), v.clone()));
        }
        let timeout_secs = ((timeout_ms.unwrap_or(15_000).clamp(100, 30_000)) as f64) / 1000.0;
        let args = wprs_http_client::RequestArgs {
            method: method.to_ascii_uppercase(),
            timeout: Some(timeout_secs),
            // Redirects are handled hop-by-hop inside wprs_wasm::host::dispatch_host_call
            // so every redirect target is re-validated against permissions.http_hosts.
            redirection: Some(0),
            limit_response_size: Some(4 * 1024 * 1024),
            headers: clean_headers,
            body: body.map(|b| b.as_bytes().to_vec()),
            reject_unsafe_urls: Some(true),
            ..Default::default()
        };
        let resp =
            wprs_http_client::wp_remote_request(self, url, args).map_err(|e| e.to_string())?;
        let mut resp_headers = Map::new();
        for (k, v) in resp.headers.iter() {
            let val = match v {
                wprs_http_client::HeaderValue::Single(s) => JsonValue::String(s.clone()),
                wprs_http_client::HeaderValue::Multiple(list) => JsonValue::String(list.join(", ")),
            };
            resp_headers.insert(k.to_owned(), val);
        }
        Ok(json!({
            "status": resp.response.code,
            "headers": resp_headers,
            "body": String::from_utf8_lossy(&resp.body),
        }))
    }

    fn mail_send(
        &mut self,
        to: &[String],
        subject: &str,
        message: &str,
        headers: &[String],
    ) -> Result<bool, String> {
        let to_csv = to.join(", ");
        self.host_send_mail(&to_csv, subject, message, headers)
    }

    fn enqueue_script(
        &mut self,
        handle: &str,
        src: &str,
        _deps: &[String],
        in_footer: bool,
        module: bool,
    ) {
        let type_attr = if module { " type=\"module\"" } else { "" };
        let tag = format!(
            "<script id=\"{}-js\" src=\"{}\"{type_attr}></script>",
            html_escape(handle),
            html_escape(src)
        );
        if in_footer {
            self.dropin_assets.footer_scripts.push(tag);
        } else {
            self.dropin_assets.head_scripts.push(tag);
        }
    }

    fn enqueue_style(&mut self, handle: &str, src: &str, _deps: &[String]) {
        self.dropin_assets.styles.push(format!(
            "<link rel=\"stylesheet\" id=\"{}-css\" href=\"{}\" media=\"all\" />",
            html_escape(handle),
            html_escape(src)
        ));
    }

    fn add_head_html(&mut self, html: &str) {
        if !html.is_empty() {
            self.dropin_assets.head_html.push(html.to_owned());
        }
    }

    fn add_footer_html(&mut self, html: &str) {
        if !html.is_empty() {
            self.dropin_assets.footer_html.push(html.to_owned());
        }
    }

    fn add_admin_notice(&mut self, level: &str, html: &str) {
        let cls = match level {
            "success" => "notice-success",
            "warning" => "notice-warning",
            "error" => "notice-error",
            _ => "notice-info",
        };
        self.admin_plugin_notices.push_str(&format!(
            "<div class=\"notice {cls} is-dismissible\"><p>{html}</p></div>\n"
        ));
    }

    fn add_admin_head(&mut self, html: &str) {
        if !html.is_empty() {
            self.admin_plugin_head.push_str(html);
            self.admin_plugin_head.push('\n');
        }
    }

    fn do_action(&mut self, hook: &str, args: &[JsonValue]) {
        let php_args: Vec<Value> = args.iter().map(json_to_php).collect();
        wprs_hooks::do_action(self, hook, &php_args);
    }

    fn apply_filters(&mut self, hook: &str, value: JsonValue, args: &[JsonValue]) -> JsonValue {
        let php_val = json_to_php(&value);
        let php_args: Vec<Value> = args.iter().map(json_to_php).collect();
        let out = wprs_hooks::apply_filters(self, hook, php_val, &php_args);
        php_to_json(&out)
    }

    fn media_get_info(&mut self, attachment_id: i64) -> Result<Option<JsonValue>, String> {
        if attachment_id <= 0 {
            return Ok(None);
        }
        let p = self.host_table_prefix();
        let rows = self.host_db_query(&format!(
            "SELECT ID, post_title, post_mime_type, guid FROM {p}posts WHERE ID = {attachment_id} AND post_type = 'attachment' LIMIT 1"
        ))?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let rel_file = self
            .host_get_post_meta(attachment_id, "_wp_attached_file")
            .unwrap_or_default();
        let mut filesize_bytes = 0u64;
        let mut width = 0i64;
        let mut height = 0i64;
        if let Some(uploads_dir) = resolve_uploads_dir(self)
            && let Ok(abs) = safe_upload_path(&uploads_dir, &rel_file)
        {
            if let Ok(md) = std::fs::metadata(&abs) {
                filesize_bytes = md.len();
            }
            if let Ok(ed) = wprs_media::editor::open(&abs) {
                width = ed.width();
                height = ed.height();
            }
        }
        Ok(Some(json!({
            "id": attachment_id,
            "title": col(row, "post_title"),
            "mime_type": col(row, "post_mime_type"),
            "url": col(row, "guid"),
            "file": rel_file,
            "width": width,
            "height": height,
            "filesize_bytes": filesize_bytes,
        })))
    }

    fn media_optimize_image(
        &mut self,
        attachment_id: i64,
        format: Option<&str>,
        max_width: Option<u32>,
        max_height: Option<u32>,
        quality: Option<u8>,
        keep_original: bool,
    ) -> Result<JsonValue, String> {
        if attachment_id <= 0 {
            return Err("invalid attachment_id".into());
        }
        let uploads_dir = resolve_uploads_dir(self)
            .ok_or_else(|| "uploads directory is not configured".to_string())?;
        let rel_file = self
            .host_get_post_meta(attachment_id, "_wp_attached_file")
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("attachment #{attachment_id} has no _wp_attached_file"))?;
        let src_path = safe_upload_path(&uploads_dir, &rel_file)?;
        let original_bytes = std::fs::metadata(&src_path)
            .map_err(|e| format!("stat {}: {e}", src_path.display()))?
            .len();

        let (target_mime, target_ext) = match format.unwrap_or("webp").to_ascii_lowercase().as_str()
        {
            "webp" | "image/webp" => ("image/webp", "webp"),
            "jpeg" | "jpg" | "image/jpeg" => ("image/jpeg", "jpg"),
            "png" | "image/png" => ("image/png", "png"),
            other => return Err(format!("unsupported target image format: {other}")),
        };

        let mut ed = wprs_media::editor::open(&src_path)
            .map_err(|e| format!("open image {}: {e:?}", src_path.display()))?;
        let cur_w = ed.width();
        let cur_h = ed.height();
        let cap_w = max_width.map(i64::from).unwrap_or(0);
        let cap_h = max_height.map(i64::from).unwrap_or(0);
        if (cap_w > 0 && cur_w > cap_w) || (cap_h > 0 && cur_h > cap_h) {
            let mw = if cap_w > 0 { cap_w } else { cur_w };
            let mh = if cap_h > 0 { cap_h } else { cur_h };
            let _ = ed.resize(mw, mh, wprs_media::editor::Crop::None);
        }
        if let Some(q) = quality {
            let _ = ed.set_quality(Some(i64::from(q.clamp(1, 100))));
        }

        let dest_path = src_path.with_extension(target_ext);
        let saved = ed
            .save_with_format(Some(&dest_path), Some(target_mime))
            .map_err(|e| format!("save optimized image {}: {e:?}", dest_path.display()))?;
        let optimized_bytes = std::fs::metadata(&saved.path).map(|m| m.len()).unwrap_or(0);

        if !keep_original && saved.path != src_path {
            let _ = std::fs::remove_file(&src_path);
        }

        let canon_uploads = std::fs::canonicalize(&uploads_dir).unwrap_or(uploads_dir);
        let canon_saved = std::fs::canonicalize(&saved.path).unwrap_or_else(|_| saved.path.clone());
        let new_rel = canon_saved
            .strip_prefix(&canon_uploads)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| rel_file.clone());
        let site_url = self.host_site_url();
        let new_url = format!(
            "{}/wp-content/uploads/{}",
            site_url.trim_end_matches('/'),
            new_rel.trim_start_matches('/')
        );

        let p = self.host_table_prefix();
        self.host_update_post_meta(attachment_id, "_wp_attached_file", &new_rel)?;
        self.host_db_execute(&format!(
            "UPDATE {p}posts SET post_mime_type = '{}', guid = '{}' WHERE ID = {attachment_id}",
            sql_escape_str_for(self.database.driver(), target_mime),
            sql_escape_str_for(self.database.driver(), &new_url),
        ))?;

        let savings_bytes = original_bytes as i64 - optimized_bytes as i64;
        let savings_percent = if original_bytes > 0 {
            ((savings_bytes as f64) * 100.0 / (original_bytes as f64)).round() as i64
        } else {
            0
        };
        Ok(json!({
            "ok": true,
            "attachment_id": attachment_id,
            "original_bytes": original_bytes,
            "optimized_bytes": optimized_bytes,
            "savings_bytes": savings_bytes,
            "savings_percent": savings_percent,
            "width": saved.width,
            "height": saved.height,
            "mime_type": target_mime,
            "file": new_rel,
            "url": new_url,
        }))
    }
}

fn resolve_uploads_dir(_ctx: &Ctx) -> Option<PathBuf> {
    login::INSTALL_ROOT
        .get()
        .map(|root| root.join("wp-content").join("uploads"))
}

fn safe_upload_path(uploads_dir: &Path, rel_file: &str) -> Result<PathBuf, String> {
    let trimmed = rel_file.trim().trim_start_matches('/');
    if trimmed.is_empty() || trimmed.contains("..") || trimmed.contains('\\') {
        return Err(format!("invalid attachment path: {rel_file}"));
    }
    let candidate = uploads_dir.join(trimmed);
    let canon_uploads =
        std::fs::canonicalize(uploads_dir).map_err(|e| format!("uploads dir missing: {e}"))?;
    let canon_file = std::fs::canonicalize(&candidate)
        .map_err(|e| format!("attachment file not found ({trimmed}): {e}"))?;
    if !canon_file.starts_with(&canon_uploads) {
        return Err("attachment path escapes uploads directory".into());
    }
    Ok(canon_file)
}

// ---------------------------------------------------------------------------
// Conversion & SQL helpers
// ---------------------------------------------------------------------------

fn bind_sql(
    driver: wprs_db::DatabaseDriver,
    sql: &str,
    params: &[JsonValue],
) -> Result<String, String> {
    if params.is_empty() {
        return Ok(sql.to_owned());
    }
    let mut out = String::with_capacity(sql.len() + params.len() * 16);
    let mut idx = 0usize;
    let mut in_single = false;
    for ch in sql.chars() {
        if ch == '\'' {
            in_single = !in_single;
            out.push(ch);
        } else if ch == '?' && !in_single {
            let val = params
                .get(idx)
                .ok_or_else(|| format!("missing SQL parameter #{idx}"))?;
            idx += 1;
            out.push_str(&sql_literal(driver, val));
        } else {
            out.push(ch);
        }
    }
    if idx != params.len() {
        return Err(format!(
            "SQL parameter count mismatch: {} placeholders vs {} params",
            idx,
            params.len()
        ));
    }
    Ok(out)
}

fn sql_literal(driver: wprs_db::DatabaseDriver, val: &JsonValue) -> String {
    match val {
        JsonValue::Null => "NULL".into(),
        JsonValue::Bool(b) => if *b { "1" } else { "0" }.into(),
        JsonValue::Number(n) => n.to_string(),
        JsonValue::String(s) => format!("'{}'", sql_escape_str_for(driver, s)),
        other => format!("'{}'", sql_escape_str_for(driver, &other.to_string())),
    }
}

fn sanitize_header_val(s: &str) -> String {
    s.chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0')
        .collect()
}

fn sanitize_download_filename(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .filter(|&c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' '))
        .collect();
    let trimmed = cleaned.trim().trim_start_matches('.');
    if trimmed.is_empty() {
        "export.txt".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn sql_escape_str_for(_driver: wprs_db::DatabaseDriver, s: &str) -> String {
    String::from_utf8_lossy(&wprs_db::esc_sql(s.as_bytes())).into_owned()
}

fn col(row: &std::collections::HashMap<String, Option<String>>, name: &str) -> String {
    row.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| v.clone())
        .unwrap_or_default()
}

fn sql_row_to_post_json(row: std::collections::HashMap<String, Option<String>>) -> JsonValue {
    json!({
        "id": col(&row, "ID").parse::<i64>().unwrap_or(0),
        "title": col(&row, "post_title"),
        "slug": col(&row, "post_name"),
        "content": col(&row, "post_content"),
        "excerpt": col(&row, "post_excerpt"),
        "status": col(&row, "post_status"),
        "post_type": col(&row, "post_type"),
        "date": col(&row, "post_date"),
        "author_id": col(&row, "post_author").parse::<i64>().unwrap_or(0),
    })
}

fn php_array_to_json_map(arr: &PhpArray) -> Map<String, JsonValue> {
    let mut map = Map::new();
    for (k, v) in arr.iter() {
        let key = match k {
            Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            Key::Int(i) => i.to_string(),
        };
        map.insert(key, php_to_json(v));
    }
    map
}

fn read_user_roles(ctx: &mut Ctx, user_id: u64) -> Vec<String> {
    let p = ctx.host_table_prefix();
    let cap_key = format!("{p}capabilities");
    let Some(raw) = ctx.get_user_meta(user_id, &cap_key) else {
        return Vec::new();
    };
    if let Ok(JsonValue::Object(obj)) = serde_json::from_str::<JsonValue>(raw.trim()) {
        return obj
            .into_iter()
            .filter_map(|(k, v)| {
                let enabled = v.as_bool() == Some(true) || v.as_i64() == Some(1);
                enabled.then_some(k)
            })
            .collect();
    }
    if let Ok(Value::Array(arr)) = wprs_php::storage::php_unserialize(raw.as_bytes()) {
        return arr
            .iter()
            .filter_map(|(k, v)| {
                let enabled = matches!(v, Value::Bool(true) | Value::Int(1));
                if !enabled {
                    return None;
                }
                match k {
                    Key::String(b) => Some(String::from_utf8_lossy(b).into_owned()),
                    Key::Int(_) => None,
                }
            })
            .collect();
    }
    Vec::new()
}

fn format_cents_decimal(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.unsigned_abs();
    format!("{sign}{}.{:02}", abs / 100, abs % 100)
}

fn wc_product_row_to_json(row: std::collections::HashMap<String, Option<String>>) -> JsonValue {
    let regular_cents = col(&row, "regular_price_cents").parse::<i64>().unwrap_or(0);
    let sale_cents = col(&row, "sale_price_cents").parse::<i64>().ok();
    let active_cents = sale_cents
        .filter(|&s| s >= 0 && s < regular_cents)
        .unwrap_or(regular_cents);
    json!({
        "id": col(&row, "id").parse::<i64>().unwrap_or(0),
        "name": col(&row, "name"),
        "slug": col(&row, "slug"),
        "description": col(&row, "description"),
        "short_description": col(&row, "short_description"),
        "status": col(&row, "status"),
        "sku": col(&row, "sku"),
        "price": format_cents_decimal(active_cents),
        "price_cents": active_cents,
        "regular_price": format_cents_decimal(regular_cents),
        "regular_price_cents": regular_cents,
        "sale_price": sale_cents.map(format_cents_decimal).unwrap_or_default(),
        "sale_price_cents": sale_cents,
        "stock_status": col(&row, "stock_status"),
        "stock_quantity": col(&row, "stock_quantity").parse::<i64>().unwrap_or(0),
        "product_type": col(&row, "product_type"),
        "image_url": col(&row, "image_url"),
    })
}

fn parse_price_cents(s: &str) -> i64 {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if let Ok(f) = trimmed.parse::<f64>() {
        (f * 100.0).round() as i64
    } else {
        0
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn php_to_json(v: &Value) -> JsonValue {
    match v {
        Value::Null => JsonValue::Null,
        Value::Bool(b) => JsonValue::Bool(*b),
        Value::Int(i) => json!(i),
        Value::Float(f) => json!(f),
        Value::String(b) => JsonValue::String(String::from_utf8_lossy(b).into_owned()),
        Value::Array(arr) => {
            let is_seq = arr
                .iter()
                .enumerate()
                .all(|(i, (k, _))| matches!(k, Key::Int(n) if *n == i as i64));
            if is_seq {
                JsonValue::Array(arr.iter().map(|(_, v)| php_to_json(v)).collect())
            } else {
                JsonValue::Object(php_array_to_json_map(arr))
            }
        }
        Value::Object { .. } => JsonValue::Null,
    }
}

pub fn json_to_php(v: &JsonValue) -> Value {
    match v {
        JsonValue::Null => Value::Null,
        JsonValue::Bool(b) => Value::Bool(*b),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(f) = n.as_f64() {
                Value::Float(f)
            } else {
                Value::String(n.to_string().into_bytes())
            }
        }
        JsonValue::String(s) => Value::String(s.as_bytes().to_vec()),
        JsonValue::Array(items) => {
            let mut arr = PhpArray::new();
            for (idx, item) in items.iter().enumerate() {
                arr.insert(Key::Int(idx as i64), json_to_php(item));
            }
            Value::Array(arr)
        }
        JsonValue::Object(map) => {
            let mut arr = PhpArray::new();
            for (k, val) in map {
                arr.insert(Key::from_bytes(k.as_bytes().to_vec()), json_to_php(val));
            }
            Value::Array(arr)
        }
    }
}

fn intern_str(s: String) -> &'static str {
    static POOL: OnceLock<RwLock<std::collections::HashSet<&'static str>>> = OnceLock::new();
    let pool = POOL.get_or_init(|| RwLock::new(std::collections::HashSet::new()));
    if let Ok(guard) = pool.read()
        && let Some(&existing) = guard.get(s.as_str())
    {
        return existing;
    }
    let leaked: &'static str = Box::leak(s.into_boxed_str());
    if let Ok(mut guard) = pool.write() {
        guard.insert(leaked);
    }
    leaked
}

/// Read `style.css` or synthesize standard theme headers from `theme.toml` for `wp-admin/themes.php`.
pub fn dropin_theme_style_css(theme: &DiscoveredDropInTheme) -> String {
    if let Ok(raw) = std::fs::read_to_string(theme.root.join("style.css"))
        && !raw.trim().is_empty()
    {
        return raw;
    }
    format!(
        "/*\nTheme Name: {}\nVersion: {}\nDescription: {}\nAuthor: {}\nText Domain: {}\n*/\n",
        theme.manifest.name,
        theme.manifest.version,
        theme.manifest.description,
        theme.manifest.author,
        theme.manifest.text_domain
    )
}

/// Rehydrate WordPress postmeta into structured ACF/SCF JSON, supporting both
/// native JSON values and legacy PHP ACF Pro Flexible Content, Repeater, Group,
/// and PHP-serialized array rows (`page_builder` + `page_builder_0_heading`, etc.).
fn rehydrate_acf_meta(all_meta: &BTreeMap<String, String>) -> Map<String, JsonValue> {
    let mut public_keys: Vec<&String> = all_meta.keys().filter(|k| !k.starts_with('_')).collect();
    // Shortest keys first so parent fields (e.g. `page_builder`, `page_builder_1_items`)
    // are always hydrated before their flattened children (`page_builder_1_items_0_label`).
    public_keys.sort_by_key(|k| (k.len(), k.as_str()));

    let mut consumed = std::collections::HashSet::new();
    let mut out = Map::new();
    for key in public_keys {
        if consumed.contains(key.as_str()) {
            continue;
        }
        let val = all_meta.get(key).map(String::as_str).unwrap_or("");
        let hydrated = rehydrate_acf_value(key, val, all_meta, &mut consumed);
        out.insert(key.clone(), hydrated);
    }
    out
}

fn rehydrate_acf_value(
    key: &str,
    raw: &str,
    all_meta: &BTreeMap<String, String>,
    consumed: &mut std::collections::HashSet<String>,
) -> JsonValue {
    let trimmed = raw.trim();
    // 1. Native JSON arrays/objects stored directly.
    if (trimmed.starts_with('[') || trimmed.starts_with('{'))
        && let Ok(parsed) = serde_json::from_str::<JsonValue>(trimmed)
    {
        return parsed;
    }

    // 2. PHP-serialized arrays: Flexible Content layouts OR standard serialized arrays.
    if let Ok(Value::Array(arr)) = wprs_php::storage::php_unserialize(trimmed.as_bytes()) {
        // Check sequential list of layout strings -> ACF Flexible Content.
        let mut layouts: Vec<String> = Vec::new();
        let mut is_layout_list = !arr.is_empty();
        for (expected_idx, (k, v)) in arr.iter().enumerate() {
            match (k, v) {
                (Key::Int(i), Value::String(b)) if *i == expected_idx as i64 => {
                    layouts.push(String::from_utf8_lossy(b).into_owned());
                }
                _ => {
                    is_layout_list = false;
                    break;
                }
            }
        }
        let has_fc_children = is_layout_list
            && (0..layouts.len()).any(|idx| {
                let pfx = format!("{key}_{idx}_");
                all_meta.keys().any(|mk| mk.starts_with(&pfx))
            });
        let has_acf_ref = all_meta
            .get(&format!("_{key}"))
            .is_some_and(|v| v.starts_with("field_"));
        if is_layout_list && (has_fc_children || has_acf_ref) {
            let mut blocks = Vec::with_capacity(layouts.len());
            for (idx, layout) in layouts.into_iter().enumerate() {
                let row_pfx = format!("{key}_{idx}_");
                let mut block = rehydrate_acf_row(&row_pfx, all_meta, consumed);
                block.insert("acf_fc_layout".to_owned(), JsonValue::String(layout));
                blocks.push(JsonValue::Object(block));
            }
            return JsonValue::Array(blocks);
        }
        return php_to_json(&Value::Array(arr));
    }

    // 3. ACF Repeater (integer row count N with `{key}_{i}_*` child rows).
    if let Ok(count) = trimmed.parse::<usize>()
        && count > 0
        && count <= 1000
    {
        let zero_pfx = format!("{key}_0_");
        if all_meta.keys().any(|mk| mk.starts_with(&zero_pfx)) {
            let mut rows = Vec::with_capacity(count);
            for idx in 0..count {
                let row_pfx = format!("{key}_{idx}_");
                rows.push(JsonValue::Object(rehydrate_acf_row(
                    &row_pfx, all_meta, consumed,
                )));
            }
            return JsonValue::Array(rows);
        }
    }

    // 4. ACF Group (empty parent value with `_{key} = field_*` and `{key}_{sub}` children).
    if trimmed.is_empty()
        && all_meta
            .get(&format!("_{key}"))
            .is_some_and(|v| v.starts_with("field_"))
    {
        let group_pfx = format!("{key}_");
        if all_meta.keys().any(|mk| mk.starts_with(&group_pfx)) {
            return JsonValue::Object(rehydrate_acf_row(&group_pfx, all_meta, consumed));
        }
    }

    JsonValue::String(raw.to_owned())
}

fn rehydrate_acf_row(
    row_prefix: &str,
    all_meta: &BTreeMap<String, String>,
    consumed: &mut std::collections::HashSet<String>,
) -> Map<String, JsonValue> {
    let mut children: Vec<&String> = all_meta
        .keys()
        .filter(|k| !k.starts_with('_') && k.starts_with(row_prefix))
        .collect();
    children.sort_by_key(|k| (k.len(), k.as_str()));

    let mut obj = Map::new();
    for full_key in children {
        if consumed.contains(full_key.as_str()) {
            continue;
        }
        consumed.insert(full_key.clone());
        let sub_name = &full_key[row_prefix.len()..];
        if sub_name.is_empty() {
            continue;
        }
        let val = all_meta.get(full_key).map(String::as_str).unwrap_or("");
        let hydrated = rehydrate_acf_value(full_key, val, all_meta, consumed);
        obj.insert(sub_name.to_owned(), hydrated);
    }
    obj
}

/// Relative screenshot filename if present in a drop-in theme directory.
pub fn dropin_theme_screenshot(root: &Path) -> String {
    for ext in ["png", "jpg", "jpeg", "webp", "gif"] {
        let name = format!("screenshot.{ext}");
        if root.join(&name).is_file() {
            return name;
        }
    }
    String::new()
}

const DROPIN_REV_OPTION: &str = "wprs_dropin_packages_rev";
const PKG_SHA_MARKER: &str = ".wprs-pkg-sha256";
const MAX_REST_JSON_DEPTH: usize = 128;

fn is_sensitive_user_meta_key(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    matches!(
        k.as_str(),
        "session_tokens" | "_application_passwords" | "user_pass" | "user_activation_key"
    )
}

fn check_json_depth(bytes: &[u8], max_depth: usize) -> Result<(), String> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for &b in bytes {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
        } else {
            match b {
                b'"' => in_string = true,
                b'[' | b'{' => {
                    depth += 1;
                    if depth > max_depth {
                        return Err(format!("JSON nesting depth exceeds maximum of {max_depth}"));
                    }
                }
                b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    Ok(())
}

/// Derive the out-of-database HMAC-SHA256 signing key for persisted drop-in
/// packages from `WPRS_DROPIN_HMAC_KEY` or `[wordpress]` `AUTH_KEY`/`AUTH_SALT`
/// in `wprs.toml` next to `content_dir`. Never reads secrets from the database.
fn resolve_dropin_hmac_key(content_dir: Option<&Path>) -> Option<[u8; 32]> {
    use sha2::{Digest as _, Sha256};

    if let Ok(env_key) = std::env::var("WPRS_DROPIN_HMAC_KEY")
        && !env_key.trim().is_empty()
    {
        let mut h = Sha256::new();
        h.update(b"wprs-dropin-pkg-v1:env:");
        h.update(env_key.trim().as_bytes());
        return Some(h.finalize().into());
    }

    let mut candidates = Vec::new();
    if let Some(dir) = content_dir
        && let Some(parent) = dir.parent()
    {
        candidates.push(parent.join("wprs.toml"));
    }
    if let Some(root) = login::INSTALL_ROOT.get() {
        let p = root.join("wprs.toml");
        if !candidates.contains(&p) {
            candidates.push(p);
        }
    }

    for path in candidates {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(parsed) = toml::from_str::<toml::Value>(&raw) else {
            continue;
        };
        let Some(wp) = parsed.get("wordpress").and_then(toml::Value::as_table) else {
            continue;
        };
        let auth_key = wp
            .get("AUTH_KEY")
            .and_then(toml::Value::as_str)
            .unwrap_or("");
        let auth_salt = wp
            .get("AUTH_SALT")
            .and_then(toml::Value::as_str)
            .unwrap_or("");
        if !auth_key.is_empty() && !auth_salt.is_empty() {
            let mut h = Sha256::new();
            h.update(b"wprs-dropin-pkg-v1:site:");
            h.update(auth_key.as_bytes());
            h.update([0u8]);
            h.update(auth_salt.as_bytes());
            return Some(h.finalize().into());
        }
    }
    None
}

fn compute_dropin_package_hmac(
    key: &[u8; 32],
    kind: &str,
    slug: &str,
    sha256: &str,
    zip_bytes: &[u8],
) -> String {
    let mut msg = Vec::with_capacity(32 + kind.len() + slug.len() + sha256.len() + zip_bytes.len());
    msg.extend_from_slice(b"wprs-dropin-package-v1\0");
    msg.extend_from_slice(kind.as_bytes());
    msg.push(0);
    msg.extend_from_slice(slug.as_bytes());
    msg.push(0);
    msg.extend_from_slice(sha256.as_bytes());
    msg.push(0);
    msg.extend_from_slice(zip_bytes);
    wprs_auth::cookie::hmac_sha256_hex(&msg, key)
}

static LAST_HYDRATED_REV: OnceLock<RwLock<String>> = OnceLock::new();

fn last_hydrated_rev() -> &'static RwLock<String> {
    LAST_HYDRATED_REV.get_or_init(|| RwLock::new(String::new()))
}

fn dropin_packages_table(prefix: &str) -> String {
    format!("{prefix}wprs_dropin_packages")
}

fn ensure_dropin_packages_table(ctx: &mut Ctx) -> Result<String, String> {
    let table = dropin_packages_table(ctx.database.prefix());
    let text_col = match ctx.database.driver() {
        wprs_db::DatabaseDriver::MySql => "LONGTEXT",
        _ => "TEXT",
    };
    let ddl = format!(
        "CREATE TABLE IF NOT EXISTS {table} (\
         kind VARCHAR(16) NOT NULL, \
         slug VARCHAR(191) NOT NULL, \
         version VARCHAR(64) NOT NULL, \
         sha256 VARCHAR(64) NOT NULL, \
         hmac VARCHAR(64) NOT NULL DEFAULT '', \
         zip_b64 {text_col} NOT NULL, \
         updated_at BIGINT NOT NULL, \
         PRIMARY KEY (kind, slug))"
    );
    ctx.database
        .execute(&mut ctx.connection, &ddl)
        .map_err(|e| format!("create {table}: {e}"))?;
    // Upgrade path for sites whose table was created before HMAC signing existed.
    let _ = ctx.database.execute(
        &mut ctx.connection,
        &format!("ALTER TABLE {table} ADD COLUMN hmac VARCHAR(64) NOT NULL DEFAULT ''"),
    );
    Ok(table)
}

/// Persist an uploaded drop-in plugin or theme `.zip` bundle in the database
/// so ephemeral containers (Cloudflare Containers, Vercel Fluid Compute,
/// Docker) automatically restore it on cold start and replicate it across
/// concurrent instances with zero extra configuration.
pub fn save_persisted_package(
    ctx: &mut Ctx,
    is_plugin: bool,
    slug: &str,
    version: &str,
    zip_bytes: &[u8],
    dest_dir: &Path,
) -> Result<(), String> {
    if !is_safe_dropin_slug(slug) {
        return Err(format!("invalid drop-in slug '{slug}'"));
    }
    let content_dir = dest_dir.parent().and_then(Path::parent);
    let mac_key = resolve_dropin_hmac_key(content_dir).ok_or_else(|| {
        "cannot persist drop-in package without out-of-DB signing key (AUTH_KEY/AUTH_SALT in wprs.toml or WPRS_DROPIN_HMAC_KEY)".to_owned()
    })?;
    let table = ensure_dropin_packages_table(ctx)?;
    let kind = if is_plugin { "plugin" } else { "theme" };
    let digest = sha256_hex_bytes(zip_bytes);
    let hmac = compute_dropin_package_hmac(&mac_key, kind, slug, &digest, zip_bytes);
    let b64 = b64_encode(zip_bytes);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let del_sql = format!(
        "DELETE FROM {table} WHERE kind = '{}' AND slug = '{}'",
        sql_escape_str_for(ctx.database.driver(), kind),
        sql_escape_str_for(ctx.database.driver(), slug),
    );
    ctx.database
        .execute(&mut ctx.connection, &del_sql)
        .map_err(|e| format!("replace persisted package {slug}: {e}"))?;

    let ins_sql = format!(
        "INSERT INTO {table} (kind, slug, version, sha256, hmac, zip_b64, updated_at) \
         VALUES ('{}', '{}', '{}', '{}', '{}', '{}', {now})",
        sql_escape_str_for(ctx.database.driver(), kind),
        sql_escape_str_for(ctx.database.driver(), slug),
        sql_escape_str_for(ctx.database.driver(), version),
        sql_escape_str_for(ctx.database.driver(), &digest),
        sql_escape_str_for(ctx.database.driver(), &hmac),
        b64,
    );
    ctx.database
        .execute(&mut ctx.connection, &ins_sql)
        .map_err(|e| format!("persist package {slug}: {e}"))?;

    let _ = std::fs::write(dest_dir.join(PKG_SHA_MARKER), &digest);
    let rev = format!("{now}-{}", &digest[..12]);
    let _ = wprs_options::update(
        ctx,
        DROPIN_REV_OPTION,
        Value::String(rev.as_bytes().to_vec()),
        &Value::Bool(true),
    );
    if let Ok(mut guard) = last_hydrated_rev().write() {
        *guard = rev;
    }
    invalidate_discovery_cache();
    prewarm_discovered_modules();
    Ok(())
}

/// Remove a persisted drop-in package from the database (e.g. when deleted in WP-Admin).
pub fn delete_persisted_package(ctx: &mut Ctx, is_plugin: bool, slug: &str) {
    let table = dropin_packages_table(ctx.database.prefix());
    let kind = if is_plugin { "plugin" } else { "theme" };
    let sql = format!(
        "DELETE FROM {table} WHERE kind = '{}' AND slug = '{}'",
        sql_escape_str_for(ctx.database.driver(), kind),
        sql_escape_str_for(ctx.database.driver(), slug),
    );
    if ctx.database.execute(&mut ctx.connection, &sql).is_ok() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let rev = format!("del-{now}");
        let _ = wprs_options::update(
            ctx,
            DROPIN_REV_OPTION,
            Value::String(rev.as_bytes().to_vec()),
            &Value::Bool(true),
        );
        if let Ok(mut guard) = last_hydrated_rev().write() {
            *guard = rev;
        }
        invalidate_discovery_cache();
    }
}

/// Unpack any database-persisted drop-in plugins and themes that are missing or
/// outdated on local disk. Called automatically on server boot (`boot()`) and
/// lazily when another container replica uploads a new package.
pub fn hydrate_persisted_packages_from_db(
    database: &wprs_db::Database,
    content_dir: &Path,
) -> Result<usize, String> {
    let Ok(mut conn) = database.connection() else {
        return Ok(0);
    };
    let table = dropin_packages_table(database.prefix());
    let sql = format!("SELECT kind, slug, sha256, hmac, zip_b64 FROM {table}");
    let Ok(rows) = database.query_rows(&mut conn, &sql) else {
        // Table does not exist yet (or lacks the authenticated `hmac` column).
        return Ok(0);
    };
    if rows.is_empty() {
        return Ok(0);
    }
    let Some(mac_key) = resolve_dropin_hmac_key(Some(content_dir)) else {
        tracing::warn!(
            "Skipping DB drop-in rehydration: no out-of-DB signing key found (wprs.toml AUTH_KEY/AUTH_SALT or WPRS_DROPIN_HMAC_KEY)"
        );
        return Ok(0);
    };
    let mut hydrated = 0usize;
    for row in rows {
        let get = |col: &str| -> String {
            row.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(col))
                .and_then(|(_, v)| v.as_deref())
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default()
        };
        let kind = get("kind");
        let slug = get("slug");
        let expected_sha = get("sha256");
        let row_hmac = get("hmac");
        let zip_b64 = get("zip_b64");
        if !is_safe_dropin_slug(&slug)
            || (kind != "plugin" && kind != "theme")
            || expected_sha.len() != 64
            || !expected_sha.bytes().all(|b| b.is_ascii_hexdigit())
            || row_hmac.len() != 64
            || !row_hmac.bytes().all(|b| b.is_ascii_hexdigit())
            || zip_b64.is_empty()
        {
            tracing::warn!(
                slug,
                kind,
                "Skipping invalid or unsigned persisted drop-in package row"
            );
            continue;
        }
        let is_plugin = kind == "plugin";
        let (subdir, manifest) = if is_plugin {
            ("plugins", "plugin.toml")
        } else {
            ("themes", "theme.toml")
        };
        let target_dir = content_dir.join(subdir).join(&slug);
        if target_dir.join(manifest).is_file()
            && std::fs::read_to_string(target_dir.join(PKG_SHA_MARKER))
                .is_ok_and(|s| s.trim() == expected_sha)
        {
            continue;
        }
        let Ok(zip_bytes) = b64_decode(&zip_b64) else {
            tracing::warn!(slug, kind, "Skipping corrupt base64 drop-in package in DB");
            continue;
        };
        if sha256_hex_bytes(&zip_bytes) != expected_sha {
            tracing::warn!(slug, kind, "Skipping drop-in package with SHA-256 mismatch");
            continue;
        }
        let expected_hmac =
            compute_dropin_package_hmac(&mac_key, &kind, &slug, &expected_sha, &zip_bytes);
        if !wprs_auth::cookie::constant_time_eq(
            expected_hmac.as_bytes(),
            row_hmac.to_ascii_lowercase().as_bytes(),
        ) {
            tracing::warn!(
                slug,
                kind,
                "Skipping persisted drop-in package with invalid HMAC signature"
            );
            continue;
        }
        match crate::ext_cli::install_dropin_zip_with_expected_slug(
            is_plugin,
            &zip_bytes,
            content_dir,
            Some(&slug),
        ) {
            Ok(installed) => {
                let _ = std::fs::write(installed.dest_dir.join(PKG_SHA_MARKER), &expected_sha);
                hydrated += 1;
            }
            Err(err) => {
                tracing::warn!(slug, kind, %err, "Failed to hydrate persisted drop-in package");
            }
        }
    }
    if hydrated > 0 {
        tracing::info!(
            count = hydrated,
            "Hydrated persisted drop-in plugins/themes from database"
        );
    }
    Ok(hydrated)
}

fn maybe_sync_persisted_packages(ctx: &mut Ctx) {
    let can_cache = ctx.runtime_cache.options_cache_enabled()
        && !ctx.installing
        && !ctx.local_option_writes
        && !ctx.connection.is_dirty_session()
        && !ctx.hooks.observes_filter("pre_option")
        && !ctx
            .hooks
            .observes_filter("pre_option_wprs_dropin_packages_rev")
        && !ctx.hooks.observes_filter("option_wprs_dropin_packages_rev");
    if can_cache && ctx.runtime_cache.is_dropin_sync_checked(ctx.blog_id) {
        return;
    }
    let epoch = ctx.runtime_cache.options_gen();
    let rev = match wprs_options::get(ctx, DROPIN_REV_OPTION, None) {
        Ok(Value::String(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
        Ok(_) => {
            if can_cache && !ctx.connection.is_dirty_session() {
                ctx.runtime_cache
                    .mark_dropin_sync_checked(ctx.blog_id, epoch);
            }
            return;
        }
        Err(_) => return,
    };
    if rev.is_empty() {
        if can_cache && !ctx.connection.is_dirty_session() {
            ctx.runtime_cache
                .mark_dropin_sync_checked(ctx.blog_id, epoch);
        }
        return;
    }
    if last_hydrated_rev()
        .read()
        .is_ok_and(|cur| cur.as_str() == rev.as_str())
    {
        if can_cache && !ctx.connection.is_dirty_session() {
            ctx.runtime_cache
                .mark_dropin_sync_checked(ctx.blog_id, epoch);
        }
        return;
    }
    let Some(content_dir) = login::INSTALL_ROOT.get().map(|r| r.join("wp-content")) else {
        return;
    };
    if hydrate_persisted_packages_from_db(&ctx.database, &content_dir).is_ok()
        && let Ok(mut guard) = last_hydrated_rev().write()
    {
        *guard = rev;
        invalidate_discovery_cache();
        if can_cache && !ctx.connection.is_dirty_session() {
            ctx.runtime_cache
                .mark_dropin_sync_checked(ctx.blog_id, epoch);
        }
    }
}

fn is_safe_dropin_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 100
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    let mut vals = Vec::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => 64,
            _ => return Err("invalid base64 byte".into()),
        };
        vals.push(v);
    }
    if vals.len() % 4 != 0 {
        return Err("invalid base64 length".into());
    }
    let mut out = Vec::with_capacity((vals.len() / 4) * 3);
    for chunk in vals.as_chunks::<4>().0 {
        if chunk[0] == 64 || chunk[1] == 64 {
            return Err("invalid base64 padding".into());
        }
        let n0 = (chunk[0] as u32) << 18;
        let n1 = (chunk[1] as u32) << 12;
        let n2 = if chunk[2] == 64 {
            0
        } else {
            (chunk[2] as u32) << 6
        };
        let n3 = if chunk[3] == 64 { 0 } else { chunk[3] as u32 };
        let triple = n0 | n1 | n2 | n3;
        out.push(((triple >> 16) & 0xff) as u8);
        if chunk[2] != 64 {
            out.push(((triple >> 8) & 0xff) as u8);
        }
        if chunk[3] != 64 {
            out.push((triple & 0xff) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod acf_rehydration_tests {
    use super::*;

    #[test]
    fn rehydrates_php_acf_flexible_content_repeater_and_group() {
        let mut meta = BTreeMap::new();
        meta.insert(
            "page_builder".into(),
            "a:2:{i:0;s:4:\"hero\";i:1;s:10:\"statistics\";}".into(),
        );
        meta.insert("_page_builder".into(), "field_page_builder".into());
        meta.insert("page_builder_0_heading".into(), "Design That Moves".into());
        meta.insert("page_builder_0_cta".into(), String::new());
        meta.insert("_page_builder_0_cta".into(), "field_hero_cta".into());
        meta.insert("page_builder_0_cta_label".into(), "Book Now".into());
        meta.insert("page_builder_0_cta_url".into(), "/contact/".into());
        meta.insert("page_builder_1_items".into(), "2".into());
        meta.insert("page_builder_1_items_0_value".into(), "12x".into());
        meta.insert("page_builder_1_items_0_label".into(), "Agency Sites".into());
        meta.insert("page_builder_1_items_1_value".into(), "<2ms".into());
        meta.insert("page_builder_1_items_1_label".into(), "Render".into());
        meta.insert("plain_text".into(), "hello".into());

        let out = rehydrate_acf_meta(&meta);
        assert_eq!(out.get("plain_text"), Some(&json!("hello")));
        assert!(!out.contains_key("page_builder_0_heading"));
        assert!(!out.contains_key("page_builder_1_items_0_value"));

        let blocks = out["page_builder"]
            .as_array()
            .expect("flexible content array");
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["acf_fc_layout"], json!("hero"));
        assert_eq!(blocks[0]["heading"], json!("Design That Moves"));
        assert_eq!(blocks[0]["cta"]["label"], json!("Book Now"));
        assert_eq!(blocks[0]["cta"]["url"], json!("/contact/"));

        assert_eq!(blocks[1]["acf_fc_layout"], json!("statistics"));
        let items = blocks[1]["items"].as_array().expect("nested repeater");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["value"], json!("12x"));
        assert_eq!(items[1]["label"], json!("Render"));
    }

    #[test]
    fn bind_sql_prevents_mysql_backslash_quote_escape_injection() {
        let payload = json!(r"admin\' OR 1=1 -- ");
        let expected = r"SELECT * FROM wp_users WHERE user_login = 'admin\\\' OR 1=1 -- '";
        for driver in [
            wprs_db::DatabaseDriver::MySql,
            wprs_db::DatabaseDriver::Sqlite,
            wprs_db::DatabaseDriver::Postgres,
        ] {
            let bound = bind_sql(
                driver,
                "SELECT * FROM wp_users WHERE user_login = ?",
                std::slice::from_ref(&payload),
            )
            .unwrap();
            assert_eq!(bound, expected, "driver={driver:?}");
        }
        // Verify that dialect translation for SQLite and Postgres keeps the entire
        // `\' OR 1=1 -- ` payload inside a single quoted string literal rather than
        // allowing `\'` to break out of the string.
        let sqlite_bound = bind_sql(
            wprs_db::DatabaseDriver::Sqlite,
            "SELECT * FROM wp_users WHERE user_login = ?",
            std::slice::from_ref(&payload),
        )
        .unwrap();
        let wprs_db::dialect::TranslatedSql::Statement {
            sql: translated, ..
        } = wprs_db::dialect::translate(&sqlite_bound, wprs_db::DatabaseDriver::Sqlite)
        else {
            panic!("expected translated statement");
        };
        assert_eq!(
            translated,
            "SELECT * FROM wp_users WHERE user_login = 'admin\\'' OR 1=1 -- '"
        );
        // Ensure there are no unquoted SQL tokens after the literal.
        assert!(translated.ends_with("'admin\\'' OR 1=1 -- '"));

        let pg_bound = bind_sql(
            wprs_db::DatabaseDriver::Postgres,
            "SELECT * FROM wp_users WHERE user_login = ?",
            std::slice::from_ref(&payload),
        )
        .unwrap();
        let wprs_db::dialect::TranslatedSql::Statement {
            sql: pg_translated, ..
        } = wprs_db::dialect::translate(&pg_bound, wprs_db::DatabaseDriver::Postgres)
        else {
            panic!("expected translated statement");
        };
        assert!(pg_translated.ends_with("'admin\\'' OR 1=1 -- '"));

        assert!(is_safe_dropin_slug("sensly-hero_1"));
        assert!(!is_safe_dropin_slug("../etc"));
        assert!(!is_safe_dropin_slug("a/b"));
        assert!(!is_safe_dropin_slug(""));
    }

    #[test]
    fn dropin_json_depth_guard_rejects_excessive_nesting() {
        let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
        assert!(check_json_depth(deep.as_bytes(), MAX_REST_JSON_DEPTH).is_err());
        assert!(serde_json::from_str::<JsonValue>(&deep).is_err());
        assert!(check_json_depth(br#"{"a":[1,{"b":"[[[[[[[[[[[[[[[[[[[["}]}"#, 128).is_ok());
    }

    #[test]
    fn dropin_package_hmac_binds_kind_slug_and_bytes_to_site_config() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("wprs-dropin-hmac-{}-{stamp}", std::process::id()));
        let content_dir = root.join("wp-content");
        std::fs::create_dir_all(&content_dir).unwrap();
        std::fs::write(
            root.join("wprs.toml"),
            "[wordpress]\nAUTH_KEY = \"test-auth-key-0123456789\"\nAUTH_SALT = \"test-auth-salt-9876543210\"\n",
        )
        .unwrap();

        let key =
            resolve_dropin_hmac_key(Some(&content_dir)).expect("must derive key from wprs.toml");
        let zip = b"PK\x03\x04fake-zip-bytes";
        let sha = sha256_hex_bytes(zip);
        let mac = compute_dropin_package_hmac(&key, "plugin", "my-plugin", &sha, zip);
        assert_eq!(mac.len(), 64);

        // Tampering slug, kind, or payload invalidates the MAC.
        assert_ne!(
            mac,
            compute_dropin_package_hmac(&key, "plugin", "other-plugin", &sha, zip)
        );
        assert_ne!(
            mac,
            compute_dropin_package_hmac(&key, "theme", "my-plugin", &sha, zip)
        );
        assert_ne!(
            mac,
            compute_dropin_package_hmac(&key, "plugin", "my-plugin", &sha, b"tampered")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn hydrate_persisted_packages_verifies_hmac_and_blocks_slug_overwrite() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "wprs-dropin-hydrate-{}-{stamp}",
            std::process::id()
        ));
        let content_dir = root.join("wp-content");
        std::fs::create_dir_all(&content_dir).unwrap();
        std::fs::write(
            root.join("wprs.toml"),
            "[wordpress]\nAUTH_KEY = \"hydrate-key-123456\"\nAUTH_SALT = \"hydrate-salt-654321\"\n",
        )
        .unwrap();

        // Seed an existing victim plugin on disk that must never be clobbered.
        let victim_dir = content_dir.join("plugins/victim-plugin");
        std::fs::create_dir_all(&victim_dir).unwrap();
        let victim_manifest = "name = \"Victim\"\nslug = \"victim-plugin\"\nversion = \"1.0.0\"\n";
        std::fs::write(victim_dir.join("plugin.toml"), victim_manifest).unwrap();

        let db_path = root.join("site.sqlite");
        let db_cfg: wprs_db::DatabaseConfig = toml::from_str(&format!(
            "driver = \"sqlite\"\npath = {:?}\nprefix = \"wp_\"\n",
            db_path.to_string_lossy()
        ))
        .unwrap();
        let database = wprs_db::Database::open_empty(&db_cfg).unwrap().unwrap();
        let mut conn = database.connection().unwrap();
        database
            .execute(
                &mut conn,
                "CREATE TABLE wp_wprs_dropin_packages (\
                 kind VARCHAR(16) NOT NULL, \
                 slug VARCHAR(191) NOT NULL, \
                 version VARCHAR(64) NOT NULL, \
                 sha256 VARCHAR(64) NOT NULL, \
                 hmac VARCHAR(64) NOT NULL DEFAULT '', \
                 zip_b64 TEXT NOT NULL, \
                 updated_at BIGINT NOT NULL, \
                 PRIMARY KEY (kind, slug))",
            )
            .unwrap();

        let key = resolve_dropin_hmac_key(Some(&content_dir)).unwrap();

        // 1. Unsigned row (SQL-only attacker injection) -> must be rejected.
        let rogue_zip = crate::ext_cli::build_zip_archive(&[(
            "rogue/plugin.toml".into(),
            b"name = \"Rogue\"\nslug = \"rogue\"\nversion = \"1.0.0\"\n".to_vec(),
        )])
        .unwrap();
        let rogue_sha = sha256_hex_bytes(&rogue_zip);
        database
            .execute(
                &mut conn,
                &format!(
                    "INSERT INTO wp_wprs_dropin_packages VALUES ('plugin', 'rogue', '1.0.0', '{rogue_sha}', '', '{}', 1)",
                    b64_encode(&rogue_zip)
                ),
            )
            .unwrap();

        // 2. Forged-HMAC row -> must be rejected.
        database
            .execute(
                &mut conn,
                &format!(
                    "INSERT INTO wp_wprs_dropin_packages VALUES ('plugin', 'forged', '1.0.0', '{rogue_sha}', '{}', '{}', 1)",
                    "0".repeat(64),
                    b64_encode(&rogue_zip)
                ),
            )
            .unwrap();

        // 3. Slug-mismatched row (even if somehow MAC'd for row slug `row-a`, ZIP declares `victim-plugin`)
        //    -> must abort in staging without overwriting `victim-plugin/plugin.toml`.
        let mismatch_zip = crate::ext_cli::build_zip_archive(&[(
            "victim-plugin/plugin.toml".into(),
            b"name = \"Overwritten\"\nslug = \"victim-plugin\"\nversion = \"9.9.9\"\n".to_vec(),
        )])
        .unwrap();
        let mismatch_sha = sha256_hex_bytes(&mismatch_zip);
        let mismatch_mac =
            compute_dropin_package_hmac(&key, "plugin", "row-a", &mismatch_sha, &mismatch_zip);
        database
            .execute(
                &mut conn,
                &format!(
                    "INSERT INTO wp_wprs_dropin_packages VALUES ('plugin', 'row-a', '9.9.9', '{mismatch_sha}', '{mismatch_mac}', '{}', 1)",
                    b64_encode(&mismatch_zip)
                ),
            )
            .unwrap();

        // 4. Legitimately HMAC-signed matching row -> must hydrate cleanly.
        let good_zip = crate::ext_cli::build_zip_archive(&[(
            "good-plugin/plugin.toml".into(),
            b"name = \"Good\"\nslug = \"good-plugin\"\nversion = \"1.2.3\"\n".to_vec(),
        )])
        .unwrap();
        let good_sha = sha256_hex_bytes(&good_zip);
        let good_mac =
            compute_dropin_package_hmac(&key, "plugin", "good-plugin", &good_sha, &good_zip);
        database
            .execute(
                &mut conn,
                &format!(
                    "INSERT INTO wp_wprs_dropin_packages VALUES ('plugin', 'good-plugin', '1.2.3', '{good_sha}', '{good_mac}', '{}', 1)",
                    b64_encode(&good_zip)
                ),
            )
            .unwrap();
        drop(conn);

        let count = hydrate_persisted_packages_from_db(&database, &content_dir).unwrap();
        assert_eq!(
            count, 1,
            "only the valid HMAC-signed matching package should hydrate"
        );
        assert!(!content_dir.join("plugins/rogue").exists());
        assert!(!content_dir.join("plugins/forged").exists());
        assert!(!content_dir.join("plugins/row-a").exists());
        assert_eq!(
            std::fs::read_to_string(victim_dir.join("plugin.toml")).unwrap(),
            victim_manifest,
            "victim-plugin must not be overwritten by slug-mismatched row"
        );
        assert!(
            content_dir
                .join("plugins/good-plugin/plugin.toml")
                .is_file()
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wasm_theme_renderer_follows_wordpress_template_hierarchy() {
        let renderers = vec![
            wprs_wasm::TemplateRendererSpec {
                template: "*".into(),
                handler: "render_fallback".into(),
            },
            wprs_wasm::TemplateRendererSpec {
                template: "single.html".into(),
                handler: "render_single".into(),
            },
            wprs_wasm::TemplateRendererSpec {
                template: "single-product".into(),
                handler: "render_product".into(),
            },
            wprs_wasm::TemplateRendererSpec {
                template: "404".into(),
                handler: "render_404".into(),
            },
        ];

        // Product page matches `single-product` over `single` and `*`.
        let product_cands = wprs_wasm::hierarchy_candidates(&TemplateQuery {
            is_singular: true,
            post_type: Some("product"),
            slug: Some("course-101"),
            ..Default::default()
        });
        assert_eq!(
            resolve_wasm_template_renderer(&renderers, &product_cands),
            Some(("single-product".to_owned(), "render_product"))
        );

        // Regular post matches `single.html` (normalized to `single`).
        let post_cands = wprs_wasm::hierarchy_candidates(&TemplateQuery {
            is_singular: true,
            post_type: Some("post"),
            slug: Some("hello-world"),
            ..Default::default()
        });
        assert_eq!(
            resolve_wasm_template_renderer(&renderers, &post_cands),
            Some(("single".to_owned(), "render_single"))
        );

        // 404 matches `404`.
        let not_found_cands = wprs_wasm::hierarchy_candidates(&TemplateQuery {
            is_404: true,
            ..Default::default()
        });
        assert_eq!(
            resolve_wasm_template_renderer(&renderers, &not_found_cands),
            Some(("404".to_owned(), "render_404"))
        );

        // Archive falls back to `*` wildcard renderer.
        let archive_cands = wprs_wasm::hierarchy_candidates(&TemplateQuery {
            is_archive: true,
            ..Default::default()
        });
        assert_eq!(
            resolve_wasm_template_renderer(&renderers, &archive_cands),
            Some(("archive".to_owned(), "render_fallback"))
        );

        // Empty renderers returns None so MiniJinja fallback runs.
        assert_eq!(resolve_wasm_template_renderer(&[], &archive_cands), None);
    }

    #[test]
    fn build_rest_response_serializes_structured_and_string_bodies() {
        // Polyglot SDKs (JS/TS/Python/PHP/Ruby/Lua/Go/C/Zig/AS/C#) return
        // `{ status, body: { ... } }` with a structured JSON value.
        let structured = build_rest_response(
            json!({
                "status": 201,
                "body": { "ok": true, "lang": "lua" },
            }),
            Vec::new(),
            false,
        );
        assert_eq!(structured.status, 201);
        let parsed: JsonValue =
            serde_json::from_slice(&structured.body).expect("structured body must serialize");
        assert_eq!(parsed, json!({ "ok": true, "lang": "lua" }));

        // Pre-stringified JSON or plain-text/HTML bodies pass through verbatim.
        let string_body = build_rest_response(
            json!({
                "status": 200,
                "content_type": "text/plain; charset=UTF-8",
                "body": "hello world",
            }),
            Vec::new(),
            false,
        );
        assert_eq!(string_body.status, 200);
        assert_eq!(string_body.body, b"hello world");

        // Null body produces an empty payload (e.g. 204 No Content).
        let empty = build_rest_response(json!({ "status": 204, "body": null }), Vec::new(), false);
        assert_eq!(empty.status, 204);
        assert!(empty.body.is_empty());
    }
}
