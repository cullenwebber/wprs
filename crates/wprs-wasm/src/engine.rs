//! Sandboxed Wasmtime host runtime for drop-in `.wasm` plugins and themes.
//!
//! Supports both:
//! - **Core WebAssembly modules** (bare `wasm32` and `wasi_snapshot_preview1` reactors:
//!   Rust, Go 1.24+, TinyGo, C/C++, Zig, AssemblyScript, `ruby.wasm`, etc.)
//! - **WebAssembly Component Model (WASI Preview 2)** implementing `wit/wprs.wit`
//!   (`wprs:extension@1.0.0`: `componentize-js` JS/TS, `componentize-py` Python,
//!   `cargo-component`, `wit-bindgen`, etc.)
//!
//! Features:
//! - SHA-256 + engine-version keyed HMAC-verified AOT `.cwasm` disk cache
//! - Warm pre-initialized instance pool per module (avoids re-running `_initialize`
//!   / VM boot on every hook call; re-entrancy-safe; automatically evicts trapped,
//!   exited, or unhealthy instances)
//! - Per-call fuel & linear memory limits + capability-sandboxed WASI 0.1 & 0.2

#![allow(unsafe_code)]

use crate::abi::{
    ABI_VERSION, DispatchRequest, DispatchResponse, GuestManifest, HostCall, HostResponse,
    SseChunk, pack_ptr_len, unpack_ptr_len,
};
use crate::host::{CallScope, WasmHostBridge, dispatch_host_call};
use crate::manifest::ExtensionPermissions;
use crate::views::ViewEngine;
use crate::wasi::{ScriptWorkerLink, WasiState, WorkerCmd, WorkerMsg};
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};
use wasmtime::component::{
    Component, InstancePre as ComponentInstancePre, Linker as ComponentLinker,
};
use wasmtime::{
    AsContextMut, Caller, Config, Engine, Instance, InstanceAllocationStrategy, InstancePre,
    Linker, Memory, Module, PoolingAllocationConfig, Store, StoreContextMut, StoreLimits,
    StoreLimitsBuilder, TypedFunc,
};
use wasmtime_wasi::p2::pipe::MemoryOutputPipe;
use wasmtime_wasi::{ResourceTable, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

type HmacSha256 = Hmac<Sha256>;
const AOT_ENVELOPE_MAGIC: &[u8; 8] = b"WPRSAOT1";
/// Fuel surcharge charged per guest->host call to bound hostcall loops.
const HOST_CALL_FUEL_COST: u64 = 10_000;
const HOST_IO_FUEL_COST: u64 = 50_000;
const MAX_HOST_CALLS_PER_DISPATCH: u32 = 2_000;
const MAX_GUEST_PAYLOAD_BYTES: u32 = 16 * 1024 * 1024;
const MAX_JSON_DEPTH: usize = 128;
const MAX_TABLE_ELEMENTS: usize = 65_536;
/// Memory limit (96 MiB) and fuel budget for reading a module's static manifest
/// (includes WASI `_initialize` / VM startup for Go, JS, Python, PHP, Ruby, etc.).
const MANIFEST_MEMORY_BYTES: usize = 96 * 1024 * 1024;
const MANIFEST_FUEL: u64 = 50_000_000;
/// Maximum warm pre-initialized instances retained per loaded module.
const MAX_WARM_INSTANCES_PER_MODULE: usize = 4;
/// Capacity of WASI 0.2 in-memory stdout/stderr capture pipes per component store.
const COMPONENT_STDIO_PIPE_CAPACITY: usize = 64 * 1024;
/// Evict a warm component once accumulated stdout/stderr exceeds half the pipe capacity.
const COMPONENT_STDIO_EVICT_THRESHOLD: usize = 32 * 1024;

/// Default per-call Wasmtime fuel budget (~25M instructions — plenty for heavy
/// controllers/pricing, while bounding runaway loops to a few milliseconds).
pub const DEFAULT_FUEL: u64 = 25_000_000;
/// Hard ceiling on extension fuel budget.
pub const MAX_FUEL: u64 = 250_000_000;
/// Default per-call linear memory limit (32 MiB).
pub const DEFAULT_MEMORY_MB: u32 = 32;
/// Hard ceiling on per-call linear memory limit (128 MiB).
pub const MAX_MEMORY_MB: u32 = 128;

struct WasiScriptArtifact {
    instance_pre: InstancePre<StoreState>,
    args: Vec<String>,
    env: Vec<String>,
    script_files: Arc<BTreeMap<String, Arc<[u8]>>>,
    allow_warm_worker: bool,
}

/// Conservatively check whether a WASI script extension is safe to keep warm
/// across dispatches in a pooled worker thread.
///
/// Native WPRS SDK extensions (without `wp-compat.php`) follow the same warm
/// instance pool model as Rust, Go, JS, and Python extensions. Legacy WordPress
/// `wp-compat.php` extensions are only pooled when their user PHP files do not
/// declare `static $` variables, static class properties (`::$`), `$GLOBALS`,
/// or non-`$post` `global $...` bindings that could leak state across requests.
fn script_allows_warm_worker(files: &BTreeMap<String, Arc<[u8]>>) -> bool {
    if !files.contains_key("wp-compat.php") {
        return true;
    }
    for (rel, bytes) in files {
        if !rel.ends_with(".php") {
            continue;
        }
        if matches!(
            rel.as_str(),
            "wprs.php" | "wp-compat.php" | "wp-compat-posts.php" | "wp-compat-rest.php"
        ) {
            continue;
        }
        let Ok(src) = std::str::from_utf8(bytes) else {
            return false;
        };
        if php_source_has_persistent_state(src) {
            return false;
        }
    }
    true
}

fn php_source_has_persistent_state(src: &str) -> bool {
    if src.contains("$GLOBALS") || src.contains("::$") {
        return true;
    }
    // Check for `static $` (function-local static or class static property)
    // and `global $...` for anything other than `global $post;`.
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let is_ident_start = bytes[i].is_ascii_alphabetic()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'));
        if is_ident_start {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let kw = &src[start..i];
            if kw.eq_ignore_ascii_case("static") {
                let rest = src[i..].trim_start();
                if rest.starts_with('$') {
                    return true;
                }
            } else if kw.eq_ignore_ascii_case("global") {
                let rest = src[i..].trim_start();
                if rest.starts_with('$') {
                    let stmt = rest.split(';').next().unwrap_or(rest).trim();
                    if stmt != "$post" {
                        return true;
                    }
                }
            }
            continue;
        }
        i += 1;
    }
    false
}

enum CompiledArtifact {
    Core(InstancePre<StoreState>),
    Component(ComponentInstancePre<ComponentStoreState>),
    WasiScript(WasiScriptArtifact),
}

struct WarmCoreInstance {
    store: Store<StoreState>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    dispatch: TypedFunc<(u32, u32), u64>,
    free: Option<TypedFunc<(u32, u32), ()>>,
    max_memory_bytes: usize,
}

struct WarmComponentInstance {
    store: Store<ComponentStoreState>,
    dispatch: wasmtime::component::TypedFunc<(String,), (String,)>,
    max_memory_bytes: usize,
}

struct WarmScriptWorker {
    cmd_tx: Option<std::sync::mpsc::Sender<WorkerCmd>>,
    msg_rx: std::sync::mpsc::Receiver<WorkerMsg>,
    join: Option<std::thread::JoinHandle<()>>,
    max_memory_bytes: usize,
}

impl Drop for WarmScriptWorker {
    fn drop(&mut self) {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(WorkerCmd::Shutdown);
            drop(tx);
        }
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

enum WarmInstance {
    Core(Box<WarmCoreInstance>),
    Component(Box<WarmComponentInstance>),
    Script(Box<WarmScriptWorker>),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DispatchStats {
    pub calls: u64,
    pub errors: u64,
    pub total: Duration,
    pub slowest: Duration,
}

/// A compiled and verified drop-in WASM module or component ready for fast dispatch.
pub struct LoadedWasmModule {
    pub slug: String,
    pub path: PathBuf,
    pub sha256: String,
    pub manifest: GuestManifest,
    /// True if the module imports from `wasi_snapshot_preview1` (core) or WASI 0.2 (component).
    pub uses_wasi: bool,
    /// True if a core module exports a WASI reactor `_initialize` entrypoint.
    pub is_reactor: bool,
    /// True if the binary is a WebAssembly Component Model (WASI Preview 2) artifact.
    pub is_component: bool,
    /// True if the module runs a WASI Command (`_start`) script interpreter (e.g. PHP-in-WASM).
    pub is_script: bool,
    artifact: CompiledArtifact,
    pool: Mutex<Vec<WarmInstance>>,
    pool_hits: AtomicU64,
    pool_misses: AtomicU64,
    stats: Mutex<DispatchStats>,
}

impl LoadedWasmModule {
    pub fn dispatch_stats(&self) -> DispatchStats {
        *self.stats.lock().unwrap_or_else(|err| err.into_inner())
    }

    /// Return `(warm_pool_hits, warm_pool_misses)` for diagnostics and testing.
    pub fn warm_pool_stats(&self) -> (u64, u64) {
        (
            self.pool_hits.load(Ordering::Relaxed),
            self.pool_misses.load(Ordering::Relaxed),
        )
    }

    /// Number of currently idle warm instances cached for this module.
    pub fn warm_pool_len(&self) -> usize {
        self.pool.lock().map(|p| p.len()).unwrap_or(0)
    }
}

impl std::fmt::Debug for LoadedWasmModule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedWasmModule")
            .field("slug", &self.slug)
            .field("path", &self.path)
            .field("sha256", &self.sha256)
            .field("uses_wasi", &self.uses_wasi)
            .field("is_reactor", &self.is_reactor)
            .field("is_component", &self.is_component)
            .field("is_script", &self.is_script)
            .field("manifest", &self.manifest)
            .finish()
    }
}

/// Output of a single guest dispatch call.
#[derive(Debug, Clone)]
pub struct DispatchOutput {
    pub data: Value,
    pub sse_chunks: Vec<SseChunk>,
}

const MODULE_STAT_TTL: Duration = Duration::from_secs(2);

struct CachedModule {
    sha256: String,
    file_len: u64,
    modified: Option<SystemTime>,
    checked_at: Instant,
    loaded: Arc<LoadedWasmModule>,
}

#[derive(Clone)]
struct CachedScriptModule {
    combined_sha256: String,
    wasm_path: PathBuf,
    wasm_len: u64,
    wasm_modified: Option<SystemTime>,
    checked_at: Instant,
    loaded: Arc<LoadedWasmModule>,
}

/// Maximum nested WASM -> Host -> WASM dispatch depth (prevents infinite hook loops).
pub const MAX_DISPATCH_DEPTH: usize = 16;

thread_local! {
    static DISPATCH_DEPTH: Cell<usize> = const { Cell::new(0) };
}

struct DispatchDepthGuard;

impl DispatchDepthGuard {
    fn enter(slug: &str, handler: &str) -> Result<Self, String> {
        DISPATCH_DEPTH.with(|cell| {
            let cur = cell.get();
            if cur >= MAX_DISPATCH_DEPTH {
                return Err(format!(
                    "WASM hook recursion limit ({MAX_DISPATCH_DEPTH}) exceeded calling {slug}::{handler}"
                ));
            }
            cell.set(cur + 1);
            Ok(Self)
        })
    }
}

impl Drop for DispatchDepthGuard {
    fn drop(&mut self) {
        DISPATCH_DEPTH.with(|cell| cell.set(cell.get().saturating_sub(1)));
    }
}

/// Shared Wasmtime engine + AOT `.cwasm` cache + MiniJinja view engine.
pub struct WasmRuntime {
    engine: Engine,
    linker: Linker<StoreState>,
    component_linker: ComponentLinker<ComponentStoreState>,
    aot_cache_dir: Option<PathBuf>,
    aot_hmac_key: [u8; 32],
    modules: RwLock<HashMap<PathBuf, CachedModule>>,
    script_modules: RwLock<HashMap<(PathBuf, String), CachedScriptModule>>,
    script_compiled: RwLock<HashMap<String, InstancePre<StoreState>>>,
    pub views: Arc<ViewEngine>,
}

struct ActiveCall {
    slug: String,
    permissions: ExtensionPermissions,
    views_dir: Option<PathBuf>,
    view_engine: Arc<ViewEngine>,
    sse_chunks: Vec<SseChunk>,
    /// Erased pointer to the live `&mut dyn WasmHostBridge` on the `dispatch()` stack frame.
    /// Cleared before `dispatch()` returns (including on early error or unwind).
    bridge_ptr: *mut (dyn WasmHostBridge + 'static),
}

// Safety: `Store` is only ever touched synchronously on the thread currently
// executing `WasmRuntime::dispatch`.
unsafe impl Send for ActiveCall {}

pub(crate) struct StoreState {
    limits: StoreLimits,
    active: Option<ActiveCall>,
    pub(crate) in_host_call: bool,
    pub(crate) host_call_count: u32,
    pub(crate) wasi: WasiState,
}

struct ComponentStoreState {
    limits: StoreLimits,
    active: Option<ActiveCall>,
    in_host_call: bool,
    host_call_count: u32,
    wasi_ctx: WasiCtx,
    resource_table: ResourceTable,
    stdout_pipe: MemoryOutputPipe,
    stderr_pipe: MemoryOutputPipe,
    stdout_cursor: usize,
    stderr_cursor: usize,
}

impl WasiView for ComponentStoreState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi_ctx,
            table: &mut self.resource_table,
        }
    }
}

impl ComponentStoreState {
    fn new(limits: StoreLimits, active: Option<ActiveCall>) -> Self {
        let stdout_pipe = MemoryOutputPipe::new(COMPONENT_STDIO_PIPE_CAPACITY);
        let stderr_pipe = MemoryOutputPipe::new(COMPONENT_STDIO_PIPE_CAPACITY);
        // Sandboxed WASI 0.2: no preopened dirs, no host network, no host env/args.
        let wasi_ctx = WasiCtxBuilder::new()
            .stdout(stdout_pipe.clone())
            .stderr(stderr_pipe.clone())
            .build();
        Self {
            limits,
            active,
            in_host_call: false,
            host_call_count: 0,
            wasi_ctx,
            resource_table: ResourceTable::new(),
            stdout_pipe,
            stderr_pipe,
            stdout_cursor: 0,
            stderr_cursor: 0,
        }
    }

    fn drain_new_stdio(&mut self) -> (String, String, bool) {
        let out_bytes = self.stdout_pipe.contents();
        let err_bytes = self.stderr_pipe.contents();
        let new_out = out_bytes
            .get(self.stdout_cursor..)
            .map(|s| String::from_utf8_lossy(s).trim().to_owned())
            .unwrap_or_default();
        let new_err = err_bytes
            .get(self.stderr_cursor..)
            .map(|s| String::from_utf8_lossy(s).trim().to_owned())
            .unwrap_or_default();
        self.stdout_cursor = out_bytes.len();
        self.stderr_cursor = err_bytes.len();
        let needs_eviction = out_bytes.len() > COMPONENT_STDIO_EVICT_THRESHOLD
            || err_bytes.len() > COMPONENT_STDIO_EVICT_THRESHOLD;
        (new_out, new_err, needs_eviction)
    }
}

/// Detect whether raw `.wasm` bytes represent a WebAssembly Component Model binary
/// (`\x00asm` followed by layer `0x01 0x00`, e.g. `\x00asm\x0d\x00\x01\x00`).
pub fn is_wasm_component(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && &bytes[0..4] == b"\x00asm" && bytes[6] == 0x01 && bytes[7] == 0x00
}

impl WasmRuntime {
    /// Create a new Wasmtime runtime configured for fast, fuel-metered execution
    /// using Wasmtime's Pooling Instance Allocator (with OnDemand fallback on
    /// virtual-memory-constrained environments).
    pub fn new(aot_cache_dir: Option<PathBuf>) -> Result<Self, String> {
        let mut base_cfg = Config::new();
        base_cfg.consume_fuel(true);
        base_cfg.wasm_component_model(true);
        base_cfg.wasm_multi_memory(true);
        base_cfg.memory_init_cow(true);
        base_cfg.cranelift_opt_level(wasmtime::OptLevel::Speed);

        let mut pool_cfg = base_cfg.clone();
        let mut pooling = PoolingAllocationConfig::default();
        pooling.total_component_instances(32);
        pooling.total_core_instances(128);
        pooling.total_memories(64);
        pooling.max_memory_size((MAX_MEMORY_MB as usize) * 1024 * 1024);
        pooling.total_tables(256);
        pooling.table_elements(MAX_TABLE_ELEMENTS);
        pool_cfg.allocation_strategy(InstanceAllocationStrategy::Pooling(pooling));

        let engine = match Engine::new(&pool_cfg) {
            Ok(engine) => engine,
            Err(pool_err) => {
                tracing::debug!(
                    %pool_err,
                    "Wasmtime pooling allocator unavailable; falling back to on-demand allocator"
                );
                Engine::new(&base_cfg).map_err(|e| format!("init wasmtime engine: {e}"))?
            }
        };
        let linker = build_linker(&engine)?;
        let component_linker = build_component_linker(&engine)?;

        // Derive AOT cache MAC key from host-only env secret if set, otherwise generate
        // an ephemeral per-boot CSPRNG key so untrusted disk writes into `aot_cache_dir`
        // cannot forge `.cwasm` native code for `unsafe { Module/Component::deserialize }`.
        let aot_hmac_key = if let Ok(secret) = std::env::var("WPRS_AOT_HMAC_KEY")
            && !secret.is_empty()
        {
            let mut h = Sha256::new();
            h.update(b"wprs-aot-v1:");
            h.update(secret.as_bytes());
            let digest = h.finalize();
            let mut key = [0u8; 32];
            key.copy_from_slice(&digest);
            key
        } else {
            let mut key = [0u8; 32];
            getrandom::fill(&mut key).map_err(|e| format!("generate AOT HMAC key: {e}"))?;
            key
        };
        Ok(Self {
            engine,
            linker,
            component_linker,
            aot_cache_dir,
            aot_hmac_key,
            modules: RwLock::new(HashMap::new()),
            script_modules: RwLock::new(HashMap::new()),
            script_compiled: RwLock::new(HashMap::new()),
            views: Arc::new(ViewEngine::new()),
        })
    }

    /// Clear the in-memory module cache and all warm instance pools (called
    /// immediately after drop-in plugin/theme install, upgrade, or deletion).
    pub fn invalidate_cache(&self) {
        if let Ok(mut guard) = self.modules.write() {
            guard.clear();
        }
        if let Ok(mut guard) = self.script_modules.write() {
            guard.clear();
        }
        if let Ok(mut guard) = self.script_compiled.write() {
            guard.clear();
        }
    }

    /// Load (or retrieve from in-memory / AOT `.cwasm` cache) a `.wasm` module
    /// or Component Model binary and read its static [`GuestManifest`].
    pub fn load_module(
        &self,
        slug: &str,
        wasm_path: &Path,
    ) -> Result<Arc<LoadedWasmModule>, String> {
        let now = Instant::now();
        // Fast path: pure in-RAM read-lock hit (zero disk reads, zero SHA-256).
        let mut stale_meta: Option<(u64, Option<SystemTime>, String, Arc<LoadedWasmModule>)> = None;
        if let Ok(guard) = self.modules.read()
            && let Some(cached) = guard.get(wasm_path)
        {
            if now.duration_since(cached.checked_at) < MODULE_STAT_TTL {
                return Ok(Arc::clone(&cached.loaded));
            }
            stale_meta = Some((
                cached.file_len,
                cached.modified,
                cached.sha256.clone(),
                Arc::clone(&cached.loaded),
            ));
        }

        // Revalidate via cheap `stat()` before re-reading or re-hashing the `.wasm` bytes.
        let meta = fs::metadata(wasm_path)
            .map_err(|e| format!("stat wasm {}: {e}", wasm_path.display()))?;
        let file_len = meta.len();
        let modified = meta.modified().ok();
        if let Some((prev_len, prev_mod, _, loaded)) = stale_meta
            && prev_len == file_len
            && prev_mod == modified
        {
            if let Ok(mut guard) = self.modules.write()
                && let Some(entry) = guard.get_mut(wasm_path)
            {
                entry.checked_at = now;
            }
            return Ok(loaded);
        }

        let bytes =
            fs::read(wasm_path).map_err(|e| format!("read wasm {}: {e}", wasm_path.display()))?;
        let sha256 = hex_sha256(&bytes);

        if let Ok(guard) = self.modules.read()
            && let Some(cached) = guard.get(wasm_path)
            && cached.sha256 == sha256
        {
            return Ok(Arc::clone(&cached.loaded));
        }

        let loaded = if is_wasm_component(&bytes) {
            let component = self.compile_or_load_aot_component(&bytes, &sha256)?;
            let instance_pre = self
                .component_linker
                .instantiate_pre(&component)
                .map_err(|e| format!("pre-instantiate component '{slug}': {e}"))?;
            let manifest = self.read_component_manifest(&instance_pre, slug)?;
            if manifest.abi_version != ABI_VERSION {
                return Err(format!(
                    "extension '{slug}' ABI version {} is incompatible with host ABI {ABI_VERSION}",
                    manifest.abi_version
                ));
            }
            Arc::new(LoadedWasmModule {
                slug: slug.to_owned(),
                path: wasm_path.to_path_buf(),
                sha256: sha256.clone(),
                manifest,
                uses_wasi: true,
                is_reactor: false,
                is_component: true,
                is_script: false,
                artifact: CompiledArtifact::Component(instance_pre),
                pool: Mutex::new(Vec::new()),
                pool_hits: AtomicU64::new(0),
                pool_misses: AtomicU64::new(0),
                stats: Mutex::default(),
            })
        } else {
            let module = self.compile_or_load_aot(&bytes, &sha256)?;
            let uses_wasi = module
                .imports()
                .any(|imp| imp.module() == "wasi_snapshot_preview1");
            let is_reactor = module.get_export("_initialize").is_some();
            let manifest = self.read_manifest(&module, slug)?;
            if manifest.abi_version != ABI_VERSION {
                return Err(format!(
                    "extension '{slug}' ABI version {} is incompatible with host ABI {ABI_VERSION}",
                    manifest.abi_version
                ));
            }
            let instance_pre = self
                .linker
                .instantiate_pre(&module)
                .map_err(|e| format!("pre-instantiate '{slug}': {e}"))?;
            Arc::new(LoadedWasmModule {
                slug: slug.to_owned(),
                path: wasm_path.to_path_buf(),
                sha256: sha256.clone(),
                manifest,
                uses_wasi,
                is_reactor,
                is_component: false,
                is_script: false,
                artifact: CompiledArtifact::Core(instance_pre),
                pool: Mutex::new(Vec::new()),
                pool_hits: AtomicU64::new(0),
                pool_misses: AtomicU64::new(0),
                stats: Mutex::default(),
            })
        };

        if let Ok(mut guard) = self.modules.write() {
            guard.insert(
                wasm_path.to_path_buf(),
                CachedModule {
                    sha256,
                    file_len,
                    modified,
                    checked_at: now,
                    loaded: Arc::clone(&loaded),
                },
            );
        }
        Ok(loaded)
    }

    /// Load a drop-in extension: if `entry` is set (e.g. `entry = "plugin.php"`,
    /// `"plugin.rb"`, or `"plugin.lua"`), loads it as a sandboxed WASI Command
    /// script extension; otherwise loads the `.wasm` file directly as a core module
    /// or Component Model artifact.
    pub fn load_extension(
        &self,
        slug: &str,
        wasm_path: &Path,
        ext_root: &Path,
        entry: Option<&str>,
    ) -> Result<Arc<LoadedWasmModule>, String> {
        if let Some(entry_rel) = entry.map(str::trim).filter(|s| !s.is_empty()) {
            self.load_script_extension(slug, wasm_path, ext_root, entry_rel)
        } else {
            self.load_module(slug, wasm_path)
        }
    }

    /// Load a WASI Command (`_start`) interpreter binary (such as stock PHP 8.x
    /// `php-cgi-8.2.6-slim.wasm` or `ruby.wasm`) paired with an in-memory virtual
    /// script bundle mounted strictly read-only under `/wprs/`.
    pub fn load_script_module(
        &self,
        slug: &str,
        wasm_path: &Path,
        script_files: BTreeMap<String, Vec<u8>>,
        args: Vec<String>,
        env: Vec<String>,
    ) -> Result<Arc<LoadedWasmModule>, String> {
        let bytes =
            fs::read(wasm_path).map_err(|e| format!("read wasm {}: {e}", wasm_path.display()))?;
        let sha256 = hex_sha256(&bytes);
        let instance_pre = if let Ok(guard) = self.script_compiled.read()
            && let Some(pre) = guard.get(&sha256)
        {
            pre.clone()
        } else {
            let module = self.compile_or_load_aot(&bytes, &sha256)?;
            let pre = self
                .linker
                .instantiate_pre(&module)
                .map_err(|e| format!("pre-instantiate script runtime '{slug}': {e}"))?;
            if let Ok(mut guard) = self.script_compiled.write() {
                guard.insert(sha256.clone(), pre.clone());
            }
            pre
        };

        let script_files: Arc<BTreeMap<String, Arc<[u8]>>> = Arc::new(
            script_files
                .into_iter()
                .map(|(path, bytes)| (path, bytes.into()))
                .collect(),
        );
        let allow_warm_worker = script_allows_warm_worker(&script_files);
        let artifact = WasiScriptArtifact {
            instance_pre,
            args,
            env,
            script_files,
            allow_warm_worker,
        };
        let manifest = self.read_script_manifest(&artifact, slug)?;
        if manifest.abi_version != ABI_VERSION {
            return Err(format!(
                "extension '{slug}' ABI version {} is incompatible with host ABI {ABI_VERSION}",
                manifest.abi_version
            ));
        }

        Ok(Arc::new(LoadedWasmModule {
            slug: slug.to_owned(),
            path: wasm_path.to_path_buf(),
            sha256,
            manifest,
            uses_wasi: true,
            is_reactor: false,
            is_component: false,
            is_script: true,
            artifact: CompiledArtifact::WasiScript(artifact),
            pool: Mutex::new(Vec::new()),
            pool_hits: AtomicU64::new(0),
            pool_misses: AtomicU64::new(0),
            stats: Mutex::default(),
        }))
    }

    pub fn recheck_script(&self, root: &Path, entry: &str) {
        if let Ok(mut modules) = self.script_modules.write() {
            modules.remove(&(root.to_owned(), entry.trim().to_owned()));
        }
    }

    /// Load a sandboxed WASI Command script extension (PHP `.php`, Ruby `.rb`,
    /// Lua `.lua`, or Python `.py`) paired with its WASI interpreter binary.
    /// Validates every file path against symlinks and path traversal, caches
    /// compiled modules and manifests in RAM, and caps total mounted script size
    /// to 4 MiB.
    pub fn load_script_extension(
        &self,
        slug: &str,
        wasm_path: &Path,
        ext_root: &Path,
        entry_rel: &str,
    ) -> Result<Arc<LoadedWasmModule>, String> {
        let now = Instant::now();
        let cache_key = (ext_root.to_path_buf(), entry_rel.to_owned());
        let mut stale: Option<CachedScriptModule> = None;
        if let Ok(guard) = self.script_modules.read()
            && let Some(cached) = guard.get(&cache_key)
        {
            if cached.wasm_path == wasm_path
                && now.duration_since(cached.checked_at) < MODULE_STAT_TTL
            {
                return Ok(Arc::clone(&cached.loaded));
            }
            stale = Some(cached.clone());
        }

        let entry_path = crate::manifest::safe_rel_path(ext_root, entry_rel)?;
        if !entry_path.is_file() {
            return Err(format!(
                "script extension '{slug}' entry script not found: {}",
                entry_path.display()
            ));
        }
        let script_ext = entry_path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !matches!(script_ext.as_str(), "php" | "rb" | "lua" | "py") {
            return Err(format!(
                "unsupported script entry '{entry_rel}' for '{slug}': expected .php, .rb, .lua, or .py"
            ));
        }

        let wasm_meta = fs::metadata(wasm_path)
            .map_err(|e| format!("stat wasm {}: {e}", wasm_path.display()))?;
        let wasm_len = wasm_meta.len();
        let wasm_modified = wasm_meta.modified().ok();

        const MAX_SCRIPT_FILES: usize = 64;
        const MAX_TOTAL_SCRIPT_BYTES: usize = 4 * 1024 * 1024;
        let mut files = BTreeMap::new();
        let mut total_bytes = 0usize;
        collect_script_files(
            ext_root,
            ext_root,
            &script_ext,
            &mut files,
            &mut total_bytes,
            MAX_SCRIPT_FILES,
            MAX_TOTAL_SCRIPT_BYTES,
        )?;

        let mut combined_hasher = Sha256::new();
        combined_hasher.update(wasm_path.to_string_lossy().as_bytes());
        combined_hasher.update(wasm_len.to_le_bytes());
        if let Some(m) = wasm_modified
            && let Ok(dur) = m.duration_since(SystemTime::UNIX_EPOCH)
        {
            combined_hasher.update(dur.as_nanos().to_le_bytes());
        }
        combined_hasher.update(entry_rel.as_bytes());
        for (rel, data) in &files {
            combined_hasher.update(b"\0");
            combined_hasher.update(rel.as_bytes());
            combined_hasher.update(b"\0");
            combined_hasher.update((data.len() as u64).to_le_bytes());
            combined_hasher.update(data);
        }
        let combined_sha256 = hex_sha256(&combined_hasher.finalize());

        if let Some(prev) = stale
            && prev.combined_sha256 == combined_sha256
            && prev.wasm_path == wasm_path
            && prev.wasm_len == wasm_len
            && prev.wasm_modified == wasm_modified
        {
            if let Ok(mut guard) = self.script_modules.write()
                && let Some(entry) = guard.get_mut(&cache_key)
            {
                entry.checked_at = now;
            }
            return Ok(prev.loaded);
        }

        let norm_entry = entry_rel
            .trim_start_matches("./")
            .trim_start_matches('/')
            .replace('\\', "/");
        let vfs_entry = format!("/wprs/{norm_entry}");
        let (args, env) = match script_ext.as_str() {
            "php" => (
                vec!["php-cgi".to_owned(), "-q".to_owned(), vfs_entry.clone()],
                vec![
                    format!("SCRIPT_FILENAME={vfs_entry}"),
                    "REDIRECT_STATUS=200".to_owned(),
                    "REQUEST_METHOD=GET".to_owned(),
                ],
            ),
            "rb" => (
                vec![
                    "ruby".to_owned(),
                    "--disable-gems".to_owned(),
                    "-I/wprs".to_owned(),
                    vfs_entry.clone(),
                ],
                vec!["RUBYLIB=/wprs".to_owned()],
            ),
            "lua" => (
                vec!["lua".to_owned(), vfs_entry.clone()],
                vec!["LUA_PATH=/wprs/?.lua;/wprs/?/init.lua".to_owned()],
            ),
            "py" => (
                vec!["python3".to_owned(), vfs_entry.clone()],
                vec!["PYTHONPATH=/wprs".to_owned()],
            ),
            _ => unreachable!(),
        };
        let loaded = self.load_script_module(slug, wasm_path, files, args, env)?;
        if let Ok(mut guard) = self.script_modules.write() {
            guard.insert(
                cache_key,
                CachedScriptModule {
                    combined_sha256,
                    wasm_path: wasm_path.to_path_buf(),
                    wasm_len,
                    wasm_modified,
                    checked_at: now,
                    loaded: Arc::clone(&loaded),
                },
            );
        }
        Ok(loaded)
    }

    /// Backwards-compatible alias for [`Self::load_script_extension`] for PHP extensions.
    pub fn load_php_extension(
        &self,
        slug: &str,
        wasm_path: &Path,
        ext_root: &Path,
        entry_rel: &str,
    ) -> Result<Arc<LoadedWasmModule>, String> {
        self.load_script_extension(slug, wasm_path, ext_root, entry_rel)
    }

    /// Invoke a named handler via a warm (or freshly instantiated) fuel- and
    /// memory-bounded Wasmtime store.
    pub fn dispatch(
        &self,
        loaded: &LoadedWasmModule,
        handler: &str,
        payload: Value,
        permissions: &ExtensionPermissions,
        views_dir: Option<&Path>,
        bridge: &mut dyn WasmHostBridge,
    ) -> Result<DispatchOutput, String> {
        let started = Instant::now();
        let result = self.dispatch_inner(loaded, handler, payload, permissions, views_dir, bridge);
        let elapsed = started.elapsed();
        let mut stats = loaded.stats.lock().unwrap_or_else(|err| err.into_inner());
        stats.calls = stats.calls.saturating_add(1);
        stats.errors = stats.errors.saturating_add(u64::from(result.is_err()));
        stats.total = stats.total.saturating_add(elapsed);
        stats.slowest = stats.slowest.max(elapsed);
        result
    }

    fn dispatch_inner(
        &self,
        loaded: &LoadedWasmModule,
        handler: &str,
        payload: Value,
        permissions: &ExtensionPermissions,
        views_dir: Option<&Path>,
        bridge: &mut dyn WasmHostBridge,
    ) -> Result<DispatchOutput, String> {
        let _depth_guard = DispatchDepthGuard::enter(&loaded.slug, handler)?;
        let fuel = permissions.max_fuel.unwrap_or(DEFAULT_FUEL).min(MAX_FUEL);
        let mem_bytes = (permissions
            .max_memory_mb
            .unwrap_or(DEFAULT_MEMORY_MB)
            .min(MAX_MEMORY_MB) as usize)
            * 1024
            * 1024;

        // Safety: `bridge` outlives the dispatch call and `active` is unconditionally
        // taken/cleared before `dispatch` returns.
        let raw_bridge: *mut dyn WasmHostBridge = bridge;
        let static_bridge: *mut (dyn WasmHostBridge + 'static) =
            unsafe { std::mem::transmute(raw_bridge) };

        let active = ActiveCall {
            slug: loaded.slug.clone(),
            permissions: permissions.clone(),
            views_dir: views_dir.map(Path::to_path_buf),
            view_engine: Arc::clone(&self.views),
            sse_chunks: Vec::new(),
            bridge_ptr: static_bridge,
        };

        match &loaded.artifact {
            CompiledArtifact::Core(instance_pre) => self.dispatch_core(
                loaded,
                instance_pre,
                handler,
                payload,
                fuel,
                mem_bytes,
                active,
            ),
            CompiledArtifact::Component(instance_pre) => self.dispatch_component(
                loaded,
                instance_pre,
                handler,
                payload,
                fuel,
                mem_bytes,
                active,
            ),
            CompiledArtifact::WasiScript(script) => {
                self.dispatch_wasi_script(loaded, script, handler, payload, fuel, mem_bytes, active)
            }
        }
    }

    fn spawn_script_worker(
        &self,
        slug: &str,
        script: &WasiScriptArtifact,
        first_req_bytes: Vec<u8>,
        fuel: u64,
        mem_bytes: usize,
    ) -> Result<Box<WarmScriptWorker>, String> {
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<WorkerCmd>();
        let (msg_tx, msg_rx) = std::sync::mpsc::channel::<WorkerMsg>();

        let engine = self.engine.clone();
        let instance_pre = script.instance_pre.clone();
        let args = script.args.clone();
        let mut env = script.env.clone();
        env.push("WPRS_MODE=worker".to_owned());
        let script_files = Arc::clone(&script.script_files);
        let slug_owned = slug.to_owned();

        let join = std::thread::Builder::new()
            .name(format!("wprs-wasm-{}", slug))
            .spawn(move || {
                let limits = StoreLimitsBuilder::new()
                    .memory_size(mem_bytes)
                    .memories(1)
                    .instances(4)
                    .tables(8)
                    .table_elements(MAX_TABLE_ELEMENTS)
                    .build();
                let worker_link = ScriptWorkerLink {
                    cmd_rx,
                    msg_tx: msg_tx.clone(),
                    sent_response: false,
                    max_memory_bytes: mem_bytes,
                };
                let state = StoreState {
                    limits,
                    active: None,
                    in_host_call: false,
                    host_call_count: 0,
                    wasi: WasiState::for_command_worker(
                        args,
                        env,
                        script_files,
                        first_req_bytes,
                        worker_link,
                    ),
                };
                let mut store = Store::new(&engine, state);
                store.limiter(|s| &mut s.limits);
                if let Err(e) = store.set_fuel(fuel) {
                    let _ = msg_tx.send(WorkerMsg::Exited {
                        exit_code: None,
                        response_buf: Vec::new(),
                        stdout_log: String::new(),
                        stderr_log: String::new(),
                        trap_err: Some(format!("set fuel: {e}")),
                    });
                    return;
                }
                let instance = match instance_pre.instantiate(&mut store) {
                    Ok(inst) => inst,
                    Err(e) => {
                        let _ = msg_tx.send(WorkerMsg::Exited {
                            exit_code: None,
                            response_buf: Vec::new(),
                            stdout_log: String::new(),
                            stderr_log: String::new(),
                            trap_err: Some(format!("instantiate script '{slug_owned}': {e}")),
                        });
                        return;
                    }
                };
                let start = match instance.get_typed_func::<(), ()>(&mut store, "_start") {
                    Ok(f) => f,
                    Err(e) => {
                        let _ = msg_tx.send(WorkerMsg::Exited {
                            exit_code: None,
                            response_buf: Vec::new(),
                            stdout_log: String::new(),
                            stderr_log: String::new(),
                            trap_err: Some(format!("script '{slug_owned}' missing '_start': {e}")),
                        });
                        return;
                    }
                };

                let call_res = start.call(&mut store, ());
                let sent_response = store
                    .data()
                    .wasi
                    .vfs
                    .as_ref()
                    .and_then(|v| v.worker.as_ref())
                    .is_some_and(|w| w.sent_response);
                if !sent_response {
                    let exit_code = store.data().wasi.exit_code();
                    let stdout_log = store.data().wasi.stdout_text();
                    let stderr_log = store.data().wasi.stderr_text();
                    let response_buf = store
                        .data()
                        .wasi
                        .vfs
                        .as_ref()
                        .map(|v| v.response_buf.clone())
                        .unwrap_or_default();
                    let trap_err = call_res.err().map(|e| format!("{e:#}"));
                    let _ = msg_tx.send(WorkerMsg::Exited {
                        exit_code,
                        response_buf,
                        stdout_log,
                        stderr_log,
                        trap_err,
                    });
                }
            })
            .map_err(|e| format!("spawn script worker for '{slug}': {e}"))?;

        Ok(Box::new(WarmScriptWorker {
            cmd_tx: Some(cmd_tx),
            msg_rx,
            join: Some(join),
            max_memory_bytes: mem_bytes,
        }))
    }

    fn take_warm_script_worker(
        loaded: &LoadedWasmModule,
        mem_bytes: usize,
    ) -> Option<Box<WarmScriptWorker>> {
        let mut guard = loaded.pool.lock().ok()?;
        let pos = guard.iter().position(
            |item| matches!(item, WarmInstance::Script(w) if w.max_memory_bytes == mem_bytes),
        )?;
        match guard.swap_remove(pos) {
            WarmInstance::Script(w) => Some(w),
            other => {
                guard.push(other);
                None
            }
        }
    }

    fn return_warm_script_worker(loaded: &LoadedWasmModule, worker: Box<WarmScriptWorker>) {
        if let Ok(mut guard) = loaded.pool.lock()
            && guard.len() < MAX_WARM_INSTANCES_PER_MODULE
        {
            guard.push(WarmInstance::Script(worker));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_wasi_script_oneshot(
        &self,
        loaded: &LoadedWasmModule,
        script: &WasiScriptArtifact,
        handler: &str,
        req_bytes: Vec<u8>,
        fuel: u64,
        mem_bytes: usize,
        active: ActiveCall,
    ) -> Result<DispatchOutput, String> {
        let mut env = script.env.clone();
        env.push("WPRS_MODE=dispatch".to_owned());

        let limits = StoreLimitsBuilder::new()
            .memory_size(mem_bytes)
            .memories(1)
            .instances(4)
            .tables(8)
            .table_elements(MAX_TABLE_ELEMENTS)
            .build();
        let state = StoreState {
            limits,
            active: Some(active),
            in_host_call: false,
            host_call_count: 0,
            wasi: WasiState::for_command(
                script.args.clone(),
                env,
                Arc::clone(&script.script_files),
                req_bytes,
            ),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|s| &mut s.limits);
        store.set_fuel(fuel).map_err(|e| format!("set fuel: {e}"))?;

        let instance = script
            .instance_pre
            .instantiate(&mut store)
            .map_err(|e| format!("instantiate script '{}': {e}", loaded.slug))?;
        let start = instance
            .get_typed_func::<(), ()>(&mut store, "_start")
            .map_err(|e| format!("script '{}' missing '_start': {e}", loaded.slug))?;

        let call_res = start.call(&mut store, ());
        let active_call = store.data_mut().active.take();
        let sse_chunks = active_call.map(|a| a.sse_chunks).unwrap_or_default();

        let exit_code = store.data().wasi.exit_code();
        let stdout_log = store.data().wasi.stdout_text();
        let stderr_log = store.data().wasi.stderr_text();
        if !stdout_log.is_empty() {
            tracing::debug!(ext = %loaded.slug, %handler, stdout = %stdout_log, "WASM script stdout");
        }
        if !stderr_log.is_empty() {
            tracing::warn!(ext = %loaded.slug, %handler, stderr = %stderr_log, "WASM script stderr");
        }

        if let Err(e) = call_res
            && exit_code != Some(0)
        {
            let exit_note = exit_code
                .map(|c| format!(" (exit_code={c})"))
                .unwrap_or_default();
            let diag = if !stderr_log.is_empty() {
                format!(" | stderr: {stderr_log}")
            } else if !stdout_log.is_empty() {
                format!(" | stdout: {stdout_log}")
            } else {
                String::new()
            };
            return Err(format!(
                "extension '{}' handler '{handler}' trapped{exit_note}: {e:#}{diag}",
                loaded.slug
            ));
        }

        let resp_bytes = store
            .data()
            .wasi
            .vfs
            .as_ref()
            .map(|v| v.response_buf.clone())
            .unwrap_or_default();
        if resp_bytes.is_empty() {
            let diag = if !stderr_log.is_empty() {
                stderr_log
            } else {
                stdout_log
            };
            return Err(format!(
                "extension '{}' handler '{handler}' wrote no /wprs/response (output: {diag})",
                loaded.slug
            ));
        }

        check_json_depth(&resp_bytes, MAX_JSON_DEPTH)
            .map_err(|e| format!("decode script response from '{}': {e}", loaded.slug))?;
        let resp: DispatchResponse = serde_json::from_slice(&resp_bytes)
            .map_err(|e| format!("decode script response from '{}': {e}", loaded.slug))?;

        if !resp.ok {
            return Err(resp.error.unwrap_or_else(|| {
                format!("extension '{}' handler '{handler}' failed", loaded.slug)
            }));
        }

        Ok(DispatchOutput {
            data: resp.data,
            sse_chunks,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_wasi_script(
        &self,
        loaded: &LoadedWasmModule,
        script: &WasiScriptArtifact,
        handler: &str,
        payload: Value,
        fuel: u64,
        mem_bytes: usize,
        mut active: ActiveCall,
    ) -> Result<DispatchOutput, String> {
        let req_bytes = serde_json::to_vec(&DispatchRequest {
            handler: handler.to_owned(),
            payload,
        })
        .map_err(|e| format!("encode dispatch request: {e}"))?;

        if !script.allow_warm_worker {
            return self.dispatch_wasi_script_oneshot(
                loaded, script, handler, req_bytes, fuel, mem_bytes, active,
            );
        }

        let mut retried_dead_pool = false;
        loop {
            let (worker, from_pool) =
                if let Some(w) = Self::take_warm_script_worker(loaded, mem_bytes) {
                    if let Some(tx) = w.cmd_tx.as_ref()
                        && tx
                            .send(WorkerCmd::Dispatch {
                                req_bytes: req_bytes.clone(),
                                fuel,
                            })
                            .is_ok()
                    {
                        loaded.pool_hits.fetch_add(1, Ordering::Relaxed);
                        (w, true)
                    } else {
                        // Pooled worker exited while idle; spawn a fresh one.
                        drop(w);
                        loaded.pool_misses.fetch_add(1, Ordering::Relaxed);
                        (
                            self.spawn_script_worker(
                                &loaded.slug,
                                script,
                                req_bytes.clone(),
                                fuel,
                                mem_bytes,
                            )?,
                            false,
                        )
                    }
                } else {
                    loaded.pool_misses.fetch_add(1, Ordering::Relaxed);
                    (
                        self.spawn_script_worker(
                            &loaded.slug,
                            script,
                            req_bytes.clone(),
                            fuel,
                            mem_bytes,
                        )?,
                        false,
                    )
                };

            let mut had_host_call = false;
            let mut retry_fresh = false;
            let resp_bytes = loop {
                match worker.msg_rx.recv() {
                    Ok(WorkerMsg::HostCall { call, reply }) => {
                        had_host_call = true;
                        let mut scope = CallScope {
                            slug: &active.slug,
                            permissions: &active.permissions,
                            views_dir: active.views_dir.as_deref(),
                            view_engine: &active.view_engine,
                            sse_chunks: std::mem::take(&mut active.sse_chunks),
                        };
                        // Safety: `bridge_ptr` points to the live `WasmHostBridge`
                        // on this caller's `dispatch()` stack frame.
                        let bridge = unsafe { &mut *active.bridge_ptr };
                        let resp = dispatch_host_call(call, &mut scope, bridge);
                        active.sse_chunks = scope.sse_chunks;
                        let _ = reply.send(resp);
                    }
                    Ok(WorkerMsg::Response(bytes)) => {
                        Self::return_warm_script_worker(loaded, worker);
                        break bytes;
                    }
                    Ok(WorkerMsg::Exited {
                        exit_code,
                        response_buf,
                        stdout_log,
                        stderr_log,
                        trap_err,
                    }) => {
                        if !stdout_log.is_empty() {
                            tracing::debug!(ext = %loaded.slug, %handler, stdout = %stdout_log, "WASM script stdout");
                        }
                        if !stderr_log.is_empty() {
                            tracing::warn!(ext = %loaded.slug, %handler, stderr = %stderr_log, "WASM script stderr");
                        }
                        if let Some(err) = trap_err
                            && exit_code != Some(0)
                        {
                            let exit_note = exit_code
                                .map(|c| format!(" (exit_code={c})"))
                                .unwrap_or_default();
                            let diag = if !stderr_log.is_empty() {
                                format!(" | stderr: {stderr_log}")
                            } else if !stdout_log.is_empty() {
                                format!(" | stdout: {stdout_log}")
                            } else {
                                String::new()
                            };
                            return Err(format!(
                                "extension '{}' handler '{handler}' trapped{exit_note}: {err}{diag}",
                                loaded.slug
                            ));
                        }
                        if response_buf.is_empty() {
                            let diag = if !stderr_log.is_empty() {
                                stderr_log
                            } else {
                                stdout_log
                            };
                            return Err(format!(
                                "extension '{}' handler '{handler}' wrote no /wprs/response (output: {diag})",
                                loaded.slug
                            ));
                        }
                        break response_buf;
                    }
                    Err(_) => {
                        if from_pool && !had_host_call && !retried_dead_pool {
                            retried_dead_pool = true;
                            retry_fresh = true;
                            break Vec::new();
                        }
                        return Err(format!(
                            "extension '{}' handler '{handler}' worker exited unexpectedly",
                            loaded.slug
                        ));
                    }
                }
            };

            if retry_fresh {
                continue;
            }

            if resp_bytes.is_empty() {
                return Err(format!(
                    "extension '{}' handler '{handler}' wrote empty /wprs/response",
                    loaded.slug
                ));
            }

            check_json_depth(&resp_bytes, MAX_JSON_DEPTH)
                .map_err(|e| format!("decode script response from '{}': {e}", loaded.slug))?;
            let resp: DispatchResponse = serde_json::from_slice(&resp_bytes)
                .map_err(|e| format!("decode script response from '{}': {e}", loaded.slug))?;

            if !resp.ok {
                return Err(resp.error.unwrap_or_else(|| {
                    format!("extension '{}' handler '{handler}' failed", loaded.slug)
                }));
            }

            return Ok(DispatchOutput {
                data: resp.data,
                sse_chunks: active.sse_chunks,
            });
        }
    }

    fn read_script_manifest(
        &self,
        script: &WasiScriptArtifact,
        slug: &str,
    ) -> Result<GuestManifest, String> {
        let mut env = script.env.clone();
        env.push("WPRS_MODE=manifest".to_owned());

        let limits = StoreLimitsBuilder::new()
            .memory_size(MANIFEST_MEMORY_BYTES)
            .memories(1)
            .instances(4)
            .tables(8)
            .table_elements(MAX_TABLE_ELEMENTS)
            .build();
        let mut store = Store::new(
            &self.engine,
            StoreState {
                limits,
                active: None,
                in_host_call: false,
                host_call_count: 0,
                wasi: WasiState::for_command(
                    script.args.clone(),
                    env,
                    Arc::clone(&script.script_files),
                    br#"{"mode":"manifest"}"#.to_vec(),
                ),
            },
        );
        store.limiter(|s| &mut s.limits);
        store
            .set_fuel(MAX_FUEL)
            .map_err(|e| format!("set script manifest fuel: {e}"))?;

        let instance = script
            .instance_pre
            .instantiate(&mut store)
            .map_err(|e| format!("instantiate script '{slug}' for manifest: {e}"))?;
        let start = instance
            .get_typed_func::<(), ()>(&mut store, "_start")
            .map_err(|e| format!("script '{slug}' missing '_start': {e}"))?;

        let res = start.call(&mut store, ());
        let exit_code = store.data().wasi.exit_code();
        let stdout_log = store.data().wasi.stdout_text();
        let stderr_log = store.data().wasi.stderr_text();
        if let Err(e) = res
            && exit_code != Some(0)
        {
            let diag = if !stderr_log.is_empty() {
                format!(" | stderr: {stderr_log}")
            } else if !stdout_log.is_empty() {
                format!(" | stdout: {stdout_log}")
            } else {
                String::new()
            };
            return Err(format!("script '{slug}' manifest trapped: {e:#}{diag}"));
        }

        let resp_bytes = store
            .data()
            .wasi
            .vfs
            .as_ref()
            .map(|v| v.response_buf.clone())
            .unwrap_or_default();
        if resp_bytes.is_empty() {
            let diag = if !stderr_log.is_empty() {
                stderr_log
            } else {
                stdout_log
            };
            return Err(format!(
                "script '{slug}' wrote empty /wprs/response during manifest (output: {diag})"
            ));
        }

        check_json_depth(&resp_bytes, MAX_JSON_DEPTH)
            .map_err(|e| format!("decode script manifest from '{slug}': {e}"))?;
        serde_json::from_slice(&resp_bytes)
            .map_err(|e| format!("decode script manifest from '{slug}': {e}"))
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_core(
        &self,
        loaded: &LoadedWasmModule,
        instance_pre: &InstancePre<StoreState>,
        handler: &str,
        payload: Value,
        fuel: u64,
        mem_bytes: usize,
        active: ActiveCall,
    ) -> Result<DispatchOutput, String> {
        let mut warm = checkout_warm_core(loaded, mem_bytes);
        let mut inst = match warm.take() {
            Some(existing) => existing,
            None => self.create_warm_core(instance_pre, &loaded.slug, fuel, mem_bytes)?,
        };

        {
            let data = inst.store.data_mut();
            data.active = Some(active);
            data.in_host_call = false;
            data.host_call_count = 0;
            data.wasi.reset_for_reuse();
        }
        inst.store
            .set_fuel(fuel)
            .map_err(|e| format!("set fuel: {e}"))?;

        let req_bytes = serde_json::to_vec(&DispatchRequest {
            handler: handler.to_owned(),
            payload,
        })
        .map_err(|e| format!("encode dispatch request: {e}"))?;

        let req_ptr =
            match write_guest_bytes(&mut inst.store, &inst.memory, &inst.alloc, &req_bytes) {
                Ok(ptr) => ptr,
                Err(e) => {
                    let _ = inst.store.data_mut().active.take();
                    return Err(e);
                }
            };

        let packed_res = inst
            .dispatch
            .call(&mut inst.store, (req_ptr, req_bytes.len() as u32));

        let active_call = inst.store.data_mut().active.take();
        let sse_chunks = active_call.map(|a| a.sse_chunks).unwrap_or_default();

        let stdout_log = inst.store.data().wasi.stdout_text();
        let stderr_log = inst.store.data().wasi.stderr_text();
        if !stdout_log.is_empty() {
            tracing::debug!(ext = %loaded.slug, %handler, stdout = %stdout_log, "WASM stdout");
        }
        if !stderr_log.is_empty() {
            tracing::warn!(ext = %loaded.slug, %handler, stderr = %stderr_log, "WASM stderr");
        }

        // On trap or proc_exit, `inst` is dropped (never returned to the warm pool).
        let packed = packed_res.map_err(|e| {
            let exit_note = inst
                .store
                .data()
                .wasi
                .exit_code()
                .map(|c| format!(" (exit_code={c})"))
                .unwrap_or_default();
            if stderr_log.is_empty() {
                format!(
                    "extension '{}' handler '{handler}' trapped{exit_note}: {e:#}",
                    loaded.slug
                )
            } else {
                format!(
                    "extension '{}' handler '{handler}' trapped{exit_note}: {e:#} | stderr: {stderr_log}",
                    loaded.slug
                )
            }
        })?;

        if let Some(free_fn) = &inst.free {
            let _ = free_fn.call(&mut inst.store, (req_ptr, req_bytes.len() as u32));
        }

        let (resp_ptr, resp_len) = unpack_ptr_len(packed);
        let resp_bytes = read_guest_bytes(&inst.store, &inst.memory, resp_ptr, resp_len)?;
        if let Some(free_fn) = &inst.free {
            let _ = free_fn.call(&mut inst.store, (resp_ptr, resp_len));
        }

        check_json_depth(&resp_bytes, MAX_JSON_DEPTH)
            .map_err(|e| format!("decode dispatch response from '{}': {e}", loaded.slug))?;
        let resp: DispatchResponse = serde_json::from_slice(&resp_bytes)
            .map_err(|e| format!("decode dispatch response from '{}': {e}", loaded.slug))?;

        // Clean execution completed: return the warm instance to the pool if healthy.
        let healthy = inst.store.data().wasi.exit_code().is_none()
            && inst.memory.data_size(&inst.store) <= mem_bytes;
        if healthy {
            return_warm_instance(loaded, WarmInstance::Core(inst));
        }

        if !resp.ok {
            return Err(resp.error.unwrap_or_else(|| {
                format!("extension '{}' handler '{handler}' failed", loaded.slug)
            }));
        }

        Ok(DispatchOutput {
            data: resp.data,
            sse_chunks,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_component(
        &self,
        loaded: &LoadedWasmModule,
        instance_pre: &ComponentInstancePre<ComponentStoreState>,
        handler: &str,
        payload: Value,
        fuel: u64,
        mem_bytes: usize,
        active: ActiveCall,
    ) -> Result<DispatchOutput, String> {
        let mut warm = checkout_warm_component(loaded, mem_bytes);
        let mut inst = match warm.take() {
            Some(existing) => existing,
            None => self.create_warm_component(instance_pre, &loaded.slug, fuel, mem_bytes)?,
        };

        {
            let data = inst.store.data_mut();
            data.active = Some(active);
            data.in_host_call = false;
            data.host_call_count = 0;
        }
        inst.store
            .set_fuel(fuel)
            .map_err(|e| format!("set fuel: {e}"))?;

        let req_json = serde_json::to_string(&DispatchRequest {
            handler: handler.to_owned(),
            payload,
        })
        .map_err(|e| format!("encode dispatch request: {e}"))?;

        let call_res = inst.dispatch.call(&mut inst.store, (req_json,));

        let active_call = inst.store.data_mut().active.take();
        let sse_chunks = active_call.map(|a| a.sse_chunks).unwrap_or_default();

        let (stdout_log, stderr_log, stdio_evict) = inst.store.data_mut().drain_new_stdio();
        if !stdout_log.is_empty() {
            tracing::debug!(ext = %loaded.slug, %handler, stdout = %stdout_log, "WASM component stdout");
        }
        if !stderr_log.is_empty() {
            tracing::warn!(ext = %loaded.slug, %handler, stderr = %stderr_log, "WASM component stderr");
        }

        // On trap, `inst` is dropped (never returned to the warm pool).
        let (resp_json,) = call_res.map_err(|e| {
            if stderr_log.is_empty() {
                format!(
                    "extension '{}' handler '{handler}' trapped: {e:#}",
                    loaded.slug
                )
            } else {
                format!(
                    "extension '{}' handler '{handler}' trapped: {e:#} | stderr: {stderr_log}",
                    loaded.slug
                )
            }
        })?;

        check_json_depth(resp_json.as_bytes(), MAX_JSON_DEPTH)
            .map_err(|e| format!("decode dispatch response from '{}': {e}", loaded.slug))?;
        let resp: DispatchResponse = serde_json::from_str(&resp_json)
            .map_err(|e| format!("decode dispatch response from '{}': {e}", loaded.slug))?;

        if !stdio_evict {
            return_warm_instance(loaded, WarmInstance::Component(inst));
        }

        if !resp.ok {
            return Err(resp.error.unwrap_or_else(|| {
                format!("extension '{}' handler '{handler}' failed", loaded.slug)
            }));
        }

        Ok(DispatchOutput {
            data: resp.data,
            sse_chunks,
        })
    }

    fn create_warm_core(
        &self,
        instance_pre: &InstancePre<StoreState>,
        slug: &str,
        init_fuel: u64,
        mem_bytes: usize,
    ) -> Result<Box<WarmCoreInstance>, String> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(mem_bytes)
            .memories(1)
            .instances(4)
            .tables(8)
            .table_elements(MAX_TABLE_ELEMENTS)
            .build();
        let state = StoreState {
            limits,
            active: None,
            in_host_call: false,
            host_call_count: 0,
            wasi: WasiState::default(),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|s| &mut s.limits);
        store
            .set_fuel(init_fuel.max(MANIFEST_FUEL))
            .map_err(|e| format!("set init fuel: {e}"))?;

        let instance = instance_pre
            .instantiate(&mut store)
            .map_err(|e| format!("instantiate '{slug}': {e}"))?;
        initialize_reactor(&mut store, &instance, slug)?;

        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| format!("extension '{slug}' missing 'memory' export"))?;
        let alloc = instance
            .get_typed_func::<u32, u32>(&mut store, "wprs_alloc")
            .map_err(|e| format!("extension '{slug}' missing 'wprs_alloc': {e}"))?;
        let dispatch = instance
            .get_typed_func::<(u32, u32), u64>(&mut store, "wprs_dispatch")
            .map_err(|e| format!("extension '{slug}' missing 'wprs_dispatch': {e}"))?;
        let free = instance
            .get_typed_func::<(u32, u32), ()>(&mut store, "wprs_free")
            .ok();

        Ok(Box::new(WarmCoreInstance {
            store,
            memory,
            alloc,
            dispatch,
            free,
            max_memory_bytes: mem_bytes,
        }))
    }

    fn create_warm_component(
        &self,
        instance_pre: &ComponentInstancePre<ComponentStoreState>,
        slug: &str,
        init_fuel: u64,
        mem_bytes: usize,
    ) -> Result<Box<WarmComponentInstance>, String> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(mem_bytes)
            .memories(4)
            .instances(16)
            .tables(16)
            .table_elements(MAX_TABLE_ELEMENTS)
            .build();
        let mut store = Store::new(&self.engine, ComponentStoreState::new(limits, None));
        store.limiter(|s| &mut s.limits);
        store
            .set_fuel(init_fuel.max(MANIFEST_FUEL))
            .map_err(|e| format!("set component init fuel: {e}"))?;

        let instance = instance_pre
            .instantiate(&mut store)
            .map_err(|e| format!("instantiate component '{slug}': {e}"))?;
        let dispatch = instance
            .get_typed_func::<(String,), (String,)>(&mut store, "dispatch")
            .map_err(|e| format!("component '{slug}' missing 'dispatch' export: {e}"))?;

        Ok(Box::new(WarmComponentInstance {
            store,
            dispatch,
            max_memory_bytes: mem_bytes,
        }))
    }

    fn read_manifest(&self, module: &Module, slug: &str) -> Result<GuestManifest, String> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MANIFEST_MEMORY_BYTES)
            .memories(1)
            .instances(4)
            .tables(8)
            .table_elements(MAX_TABLE_ELEMENTS)
            .build();
        let mut store = Store::new(
            &self.engine,
            StoreState {
                limits,
                active: None,
                in_host_call: false,
                host_call_count: 0,
                wasi: WasiState::default(),
            },
        );
        store.limiter(|s| &mut s.limits);
        store
            .set_fuel(MANIFEST_FUEL)
            .map_err(|e| format!("set manifest fuel: {e}"))?;

        let instance = self
            .linker
            .instantiate(&mut store, module)
            .map_err(|e| format!("instantiate '{slug}' for manifest: {e}"))?;
        initialize_reactor(&mut store, &instance, slug)?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| format!("extension '{slug}' missing 'memory' export"))?;
        let manifest_fn = instance
            .get_typed_func::<(), u64>(&mut store, "wprs_manifest")
            .map_err(|e| format!("extension '{slug}' missing 'wprs_manifest': {e}"))?;

        let packed = manifest_fn.call(&mut store, ()).map_err(|e| {
            let stderr = store.data().wasi.stderr_text();
            if stderr.is_empty() {
                format!("extension '{slug}' wprs_manifest trapped: {e}")
            } else {
                format!("extension '{slug}' wprs_manifest trapped: {e} | stderr: {stderr}")
            }
        })?;
        let (ptr, len) = unpack_ptr_len(packed);
        let bytes = read_guest_bytes(&store, &memory, ptr, len)?;
        if let Ok(free_fn) = instance.get_typed_func::<(u32, u32), ()>(&mut store, "wprs_free") {
            let _ = free_fn.call(&mut store, (ptr, len));
        }

        check_json_depth(&bytes, MAX_JSON_DEPTH)
            .map_err(|e| format!("decode manifest from '{slug}': {e}"))?;
        serde_json::from_slice(&bytes).map_err(|e| format!("decode manifest from '{slug}': {e}"))
    }

    fn read_component_manifest(
        &self,
        instance_pre: &ComponentInstancePre<ComponentStoreState>,
        slug: &str,
    ) -> Result<GuestManifest, String> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MANIFEST_MEMORY_BYTES)
            .memories(4)
            .instances(16)
            .tables(16)
            .table_elements(MAX_TABLE_ELEMENTS)
            .build();
        let mut store = Store::new(&self.engine, ComponentStoreState::new(limits, None));
        store.limiter(|s| &mut s.limits);
        store
            .set_fuel(MANIFEST_FUEL)
            .map_err(|e| format!("set component manifest fuel: {e}"))?;

        let instance = instance_pre
            .instantiate(&mut store)
            .map_err(|e| format!("instantiate component '{slug}' for manifest: {e}"))?;
        let manifest_fn = instance
            .get_typed_func::<(), (String,)>(&mut store, "manifest")
            .map_err(|e| format!("component '{slug}' missing 'manifest' export: {e}"))?;

        let (json,) = manifest_fn.call(&mut store, ()).map_err(|e| {
            let (_, stderr, _) = store.data_mut().drain_new_stdio();
            if stderr.is_empty() {
                format!("component '{slug}' manifest trapped: {e}")
            } else {
                format!("component '{slug}' manifest trapped: {e} | stderr: {stderr}")
            }
        })?;

        check_json_depth(json.as_bytes(), MAX_JSON_DEPTH)
            .map_err(|e| format!("decode component manifest from '{slug}': {e}"))?;
        serde_json::from_str(&json)
            .map_err(|e| format!("decode component manifest from '{slug}': {e}"))
    }

    fn compile_or_load_aot(&self, wasm_bytes: &[u8], sha256: &str) -> Result<Module, String> {
        if let Some(cache_dir) = &self.aot_cache_dir {
            let key = format!(
                "{}-{}-{}-{}.cwasm",
                sha256,
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH
            );
            let aot_path = cache_dir.join(&key);
            if aot_path.is_file()
                && !fs::symlink_metadata(&aot_path).is_ok_and(|m| m.file_type().is_symlink())
                && let Ok(envelope) = fs::read(&aot_path)
                && let Some(aot_bytes) = self.verify_aot_envelope(&key, &envelope)
            {
                // Safety: `aot_bytes` passed HMAC-SHA256 verification under our
                // host-only `aot_hmac_key` bound to this exact engine version/OS/arch.
                if let Ok(module) = unsafe { Module::deserialize(&self.engine, aot_bytes) } {
                    return Ok(module);
                }
            }

            let module = Module::new(&self.engine, wasm_bytes)
                .map_err(|e| format!("compile wasm module: {e:#}"))?;
            if let Ok(serialized) = module.serialize() {
                self.write_aot_atomic(cache_dir, &key, &aot_path, &serialized);
            }
            return Ok(module);
        }

        Module::new(&self.engine, wasm_bytes).map_err(|e| format!("compile wasm module: {e:#}"))
    }

    fn compile_or_load_aot_component(
        &self,
        wasm_bytes: &[u8],
        sha256: &str,
    ) -> Result<Component, String> {
        if let Some(cache_dir) = &self.aot_cache_dir {
            let key = format!(
                "{}-{}-{}-{}-comp.cwasm",
                sha256,
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH
            );
            let aot_path = cache_dir.join(&key);
            if aot_path.is_file()
                && !fs::symlink_metadata(&aot_path).is_ok_and(|m| m.file_type().is_symlink())
                && let Ok(envelope) = fs::read(&aot_path)
                && let Some(aot_bytes) = self.verify_aot_envelope(&key, &envelope)
            {
                // Safety: `aot_bytes` passed HMAC-SHA256 verification under our
                // host-only `aot_hmac_key` bound to this exact engine version/OS/arch.
                if let Ok(comp) = unsafe { Component::deserialize(&self.engine, aot_bytes) } {
                    return Ok(comp);
                }
            }

            let comp = Component::new(&self.engine, wasm_bytes)
                .map_err(|e| format!("compile wasm component: {e}"))?;
            if let Ok(serialized) = comp.serialize() {
                self.write_aot_atomic(cache_dir, &key, &aot_path, &serialized);
            }
            return Ok(comp);
        }

        Component::new(&self.engine, wasm_bytes).map_err(|e| format!("compile wasm component: {e}"))
    }

    fn write_aot_atomic(&self, cache_dir: &Path, key: &str, aot_path: &Path, serialized: &[u8]) {
        let _ = fs::create_dir_all(cache_dir);
        let envelope = self.sign_aot_envelope(key, serialized);
        let mut nonce = [0u8; 8];
        let _ = getrandom::fill(&mut nonce);
        let nonce_hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
        let tmp = cache_dir.join(format!(".{key}.{nonce_hex}.tmp"));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut file) = opts.open(&tmp) {
            use std::io::Write;
            if file.write_all(&envelope).is_ok() && file.sync_all().is_ok() {
                drop(file);
                if fs::rename(&tmp, aot_path).is_err() {
                    let _ = fs::remove_file(&tmp);
                }
            } else {
                drop(file);
                let _ = fs::remove_file(&tmp);
            }
        }
    }

    fn sign_aot_envelope(&self, key_name: &str, payload: &[u8]) -> Vec<u8> {
        let mut mac = HmacSha256::new_from_slice(&self.aot_hmac_key).expect("HMAC key is 32 bytes");
        mac.update(AOT_ENVELOPE_MAGIC);
        mac.update(key_name.as_bytes());
        mac.update(&[0u8]);
        mac.update(payload);
        let tag = mac.finalize().into_bytes();
        let mut out = Vec::with_capacity(AOT_ENVELOPE_MAGIC.len() + tag.len() + payload.len());
        out.extend_from_slice(AOT_ENVELOPE_MAGIC);
        out.extend_from_slice(&tag);
        out.extend_from_slice(payload);
        out
    }

    fn verify_aot_envelope<'a>(&self, key_name: &str, envelope: &'a [u8]) -> Option<&'a [u8]> {
        let header_len = AOT_ENVELOPE_MAGIC.len() + 32;
        if envelope.len() <= header_len || &envelope[..8] != AOT_ENVELOPE_MAGIC {
            return None;
        }
        let tag = &envelope[8..header_len];
        let payload = &envelope[header_len..];
        let mut mac = HmacSha256::new_from_slice(&self.aot_hmac_key).expect("HMAC key is 32 bytes");
        mac.update(AOT_ENVELOPE_MAGIC);
        mac.update(key_name.as_bytes());
        mac.update(&[0u8]);
        mac.update(payload);
        mac.verify_slice(tag).ok()?;
        Some(payload)
    }
}

fn checkout_warm_core(
    loaded: &LoadedWasmModule,
    mem_bytes: usize,
) -> Option<Box<WarmCoreInstance>> {
    let mut guard = loaded.pool.lock().ok()?;
    if let Some(pos) = guard
        .iter()
        .position(|w| matches!(w, WarmInstance::Core(c) if c.max_memory_bytes == mem_bytes))
    {
        loaded.pool_hits.fetch_add(1, Ordering::Relaxed);
        if let WarmInstance::Core(c) = guard.swap_remove(pos) {
            return Some(c);
        }
    }
    loaded.pool_misses.fetch_add(1, Ordering::Relaxed);
    None
}

fn checkout_warm_component(
    loaded: &LoadedWasmModule,
    mem_bytes: usize,
) -> Option<Box<WarmComponentInstance>> {
    let mut guard = loaded.pool.lock().ok()?;
    if let Some(pos) = guard
        .iter()
        .position(|w| matches!(w, WarmInstance::Component(c) if c.max_memory_bytes == mem_bytes))
    {
        loaded.pool_hits.fetch_add(1, Ordering::Relaxed);
        if let WarmInstance::Component(c) = guard.swap_remove(pos) {
            return Some(c);
        }
    }
    loaded.pool_misses.fetch_add(1, Ordering::Relaxed);
    None
}

fn return_warm_instance(loaded: &LoadedWasmModule, inst: WarmInstance) {
    if let Ok(mut guard) = loaded.pool.lock()
        && guard.len() < MAX_WARM_INSTANCES_PER_MODULE
    {
        guard.push(inst);
    }
}

fn initialize_reactor(
    store: &mut Store<StoreState>,
    instance: &Instance,
    slug: &str,
) -> Result<(), String> {
    if let Ok(init_fn) = instance.get_typed_func::<(), ()>(&mut *store, "_initialize") {
        init_fn.call(&mut *store, ()).map_err(|e| {
            let stderr = store.data().wasi.stderr_text();
            if stderr.is_empty() {
                format!("extension '{slug}' WASI _initialize trapped: {e}")
            } else {
                format!("extension '{slug}' WASI _initialize trapped: {e} | stderr: {stderr}")
            }
        })?;
    }
    Ok(())
}

fn build_linker(engine: &Engine) -> Result<Linker<StoreState>, String> {
    let mut linker: Linker<StoreState> = Linker::new(engine);
    linker
        .func_wrap(
            "wprs_v1",
            "host_call",
            |mut caller: Caller<'_, StoreState>, req_ptr: u32, req_len: u32| -> u64 {
                if caller.data().in_host_call {
                    return 0;
                }
                caller.data_mut().in_host_call = true;
                let out = handle_host_call(&mut caller, req_ptr, req_len);
                caller.data_mut().in_host_call = false;
                out
            },
        )
        .map_err(|e| format!("link wprs_v1::host_call: {e}"))?;
    linker
        .func_wrap(
            "env",
            "abort",
            |_caller: Caller<'_, StoreState>,
             _msg: i32,
             _file: i32,
             line: i32,
             col: i32|
             -> Result<(), wasmtime::Error> {
                Err(wasmtime::Error::msg(format!(
                    "guest env::abort at {line}:{col}"
                )))
            },
        )
        .map_err(|e| format!("link env::abort: {e}"))?;
    crate::wasi::link_wasi_preview1(&mut linker)?;
    Ok(linker)
}

fn build_component_linker(engine: &Engine) -> Result<ComponentLinker<ComponentStoreState>, String> {
    let mut linker: ComponentLinker<ComponentStoreState> = ComponentLinker::new(engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)
        .map_err(|e| format!("link WASI Preview 2: {e}"))?;

    let mut host_inst = linker
        .instance("wprs:extension/host@1.0.0")
        .map_err(|e| format!("define component host instance: {e}"))?;
    host_inst
        .func_wrap(
            "host-call",
            |mut store: StoreContextMut<'_, ComponentStoreState>,
             (req_json,): (String,)|
             -> wasmtime::Result<(String,)> {
                if store.data().in_host_call {
                    return Ok((
                        r#"{"ok":false,"data":null,"error":"re-entrant host-call denied"}"#
                            .to_owned(),
                    ));
                }
                store.data_mut().in_host_call = true;
                let resp = handle_component_host_call(&mut store, &req_json);
                store.data_mut().in_host_call = false;
                let json = serde_json::to_string(&resp).unwrap_or_else(|_| {
                    r#"{"ok":false,"data":null,"error":"serialize host response"}"#.to_owned()
                });
                Ok((json,))
            },
        )
        .map_err(|e| format!("link wprs:extension/host@1.0.0::host-call: {e}"))?;
    Ok(linker)
}

fn consume_fuel_ctx<T: 'static>(store: &mut impl AsContextMut<Data = T>, cost: u64) -> bool {
    let mut ctx = store.as_context_mut();
    match ctx.get_fuel() {
        Ok(rem) if rem >= cost => ctx.set_fuel(rem - cost).is_ok(),
        Ok(_) => {
            let _ = ctx.set_fuel(0);
            false
        }
        Err(_) => true,
    }
}

pub(crate) fn consume_fuel(caller: &mut Caller<'_, StoreState>, cost: u64) -> bool {
    consume_fuel_ctx(caller, cost)
}

fn io_extra_fuel(call: &HostCall) -> u64 {
    match call {
        HostCall::HttpRequest { .. }
        | HostCall::DbQuery { .. }
        | HostCall::DbExecute { .. }
        | HostCall::RenderView { .. }
        | HostCall::MailSend { .. }
        | HostCall::MediaOptimizeImage { .. } => {
            HOST_IO_FUEL_COST.saturating_sub(HOST_CALL_FUEL_COST)
        }
        _ => 0,
    }
}

fn handle_component_host_call(
    store: &mut StoreContextMut<'_, ComponentStoreState>,
    req_json: &str,
) -> HostResponse {
    if !consume_fuel_ctx(store, HOST_CALL_FUEL_COST) {
        return HostResponse::err("host_call fuel budget exhausted");
    }
    let next_count = store.data().host_call_count.saturating_add(1);
    store.data_mut().host_call_count = next_count;
    if next_count > MAX_HOST_CALLS_PER_DISPATCH {
        let _ = store.set_fuel(0);
        return HostResponse::err("host_call count limit exceeded");
    }
    if req_json.len() > MAX_GUEST_PAYLOAD_BYTES as usize {
        return HostResponse::err("host_call payload too large");
    }
    let parsed_call: Result<HostCall, String> =
        match check_json_depth(req_json.as_bytes(), MAX_JSON_DEPTH) {
            Ok(()) => serde_json::from_str::<HostCall>(req_json).map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
    match parsed_call {
        Ok(call) => {
            let extra = io_extra_fuel(&call);
            if extra > 0 && !consume_fuel_ctx(store, extra) {
                return HostResponse::err("host_call fuel budget exhausted");
            }
            if let Some(mut active) = store.data_mut().active.take() {
                let mut scope = CallScope {
                    slug: &active.slug,
                    permissions: &active.permissions,
                    views_dir: active.views_dir.as_deref(),
                    view_engine: &active.view_engine,
                    sse_chunks: std::mem::take(&mut active.sse_chunks),
                };
                // Safety: `bridge_ptr` points to the live `WasmHostBridge`
                // on the active `dispatch()` stack frame.
                let bridge = unsafe { &mut *active.bridge_ptr };
                let resp = dispatch_host_call(call, &mut scope, bridge);
                active.sse_chunks = scope.sse_chunks;
                store.data_mut().active = Some(active);
                resp
            } else {
                HostResponse::err("host-call is not available during manifest")
            }
        }
        Err(e) => HostResponse::err(format!("invalid host_call payload: {e}")),
    }
}

pub(crate) fn execute_host_call_slice(
    caller: &mut Caller<'_, StoreState>,
    req_bytes: &[u8],
) -> Vec<u8> {
    if caller.data().in_host_call {
        return br#"{"ok":false,"data":null,"error":"re-entrant host_call denied"}"#.to_vec();
    }
    caller.data_mut().in_host_call = true;
    let resp = execute_host_call_inner(caller, req_bytes);
    caller.data_mut().in_host_call = false;
    serde_json::to_vec(&resp).unwrap_or_else(|_| {
        br#"{"ok":false,"data":null,"error":"serialize host response"}"#.to_vec()
    })
}

fn execute_host_call_inner(caller: &mut Caller<'_, StoreState>, req_bytes: &[u8]) -> HostResponse {
    if !consume_fuel(caller, HOST_CALL_FUEL_COST) {
        return HostResponse::err("host_call fuel budget exhausted");
    }
    let next_count = caller.data().host_call_count.saturating_add(1);
    caller.data_mut().host_call_count = next_count;
    if next_count > MAX_HOST_CALLS_PER_DISPATCH {
        let _ = caller.set_fuel(0);
        return HostResponse::err("host_call count limit exceeded");
    }
    if req_bytes.len() > MAX_GUEST_PAYLOAD_BYTES as usize {
        return HostResponse::err("host_call payload too large");
    }
    let parsed_call: Result<HostCall, String> = match check_json_depth(req_bytes, MAX_JSON_DEPTH) {
        Ok(()) => serde_json::from_slice::<HostCall>(req_bytes).map_err(|e| e.to_string()),
        Err(e) => Err(e),
    };
    match parsed_call {
        Ok(call) => {
            let extra_fuel = io_extra_fuel(&call);
            if extra_fuel > 0 && !consume_fuel(caller, extra_fuel) {
                return HostResponse::err("host_call fuel budget exhausted");
            }
            if let Some(msg_tx) = caller
                .data()
                .wasi
                .vfs
                .as_ref()
                .and_then(|v| v.worker.as_ref())
                .map(|w| w.msg_tx.clone())
            {
                let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
                if msg_tx
                    .send(WorkerMsg::HostCall {
                        call,
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    return HostResponse::err("host_call channel closed");
                }
                return reply_rx
                    .recv()
                    .unwrap_or_else(|_| HostResponse::err("host_call reply dropped"));
            }
            if let Some(mut active) = caller.data_mut().active.take() {
                let mut scope = CallScope {
                    slug: &active.slug,
                    permissions: &active.permissions,
                    views_dir: active.views_dir.as_deref(),
                    view_engine: &active.view_engine,
                    sse_chunks: std::mem::take(&mut active.sse_chunks),
                };
                // Safety: `bridge_ptr` points to the live `WasmHostBridge`
                // on the active `dispatch()` stack frame.
                let bridge = unsafe { &mut *active.bridge_ptr };
                let resp = dispatch_host_call(call, &mut scope, bridge);
                active.sse_chunks = scope.sse_chunks;
                caller.data_mut().active = Some(active);
                resp
            } else {
                HostResponse::err("host_call is not available during wprs_manifest")
            }
        }
        Err(e) => HostResponse::err(format!("invalid host_call payload: {e}")),
    }
}

fn handle_host_call(caller: &mut Caller<'_, StoreState>, req_ptr: u32, req_len: u32) -> u64 {
    // Charge base fuel and call-count budget BEFORE reading guest memory or
    // deserializing JSON so malformed/OOB/oversized calls cannot bypass limits.
    if !consume_fuel(caller, HOST_CALL_FUEL_COST) {
        return 0;
    }
    let next_count = caller.data().host_call_count.saturating_add(1);
    caller.data_mut().host_call_count = next_count;
    if next_count > MAX_HOST_CALLS_PER_DISPATCH {
        let _ = caller.set_fuel(0);
        return 0;
    }
    if req_len > MAX_GUEST_PAYLOAD_BYTES {
        return 0;
    }
    let Some(wasmtime::Extern::Memory(memory)) = caller.get_export("memory") else {
        return 0;
    };
    let start = req_ptr as usize;
    let Some(end) = start.checked_add(req_len as usize) else {
        return 0;
    };
    let parsed_call: Result<HostCall, String> = {
        let Some(slice) = memory.data(&*caller).get(start..end) else {
            return 0;
        };
        match check_json_depth(slice, MAX_JSON_DEPTH) {
            Ok(()) => serde_json::from_slice::<HostCall>(slice).map_err(|e| e.to_string()),
            Err(e) => Err(e),
        }
    };

    let response = match parsed_call {
        Ok(call) => {
            let extra_fuel = io_extra_fuel(&call);
            let fuel_ok = extra_fuel == 0 || consume_fuel(caller, extra_fuel);
            if !fuel_ok {
                HostResponse::err("host_call fuel budget exhausted")
            } else if let Some(mut active) = caller.data_mut().active.take() {
                let mut scope = CallScope {
                    slug: &active.slug,
                    permissions: &active.permissions,
                    views_dir: active.views_dir.as_deref(),
                    view_engine: &active.view_engine,
                    sse_chunks: std::mem::take(&mut active.sse_chunks),
                };
                // Safety: `bridge_ptr` points to the live `WasmHostBridge`
                // on the active `dispatch()` stack frame.
                let bridge = unsafe { &mut *active.bridge_ptr };
                let resp = dispatch_host_call(call, &mut scope, bridge);
                active.sse_chunks = scope.sse_chunks;
                caller.data_mut().active = Some(active);
                resp
            } else {
                HostResponse::err("host_call is not available during wprs_manifest")
            }
        }
        Err(e) => HostResponse::err(format!("invalid host_call payload: {e}")),
    };

    let resp_bytes = serde_json::to_vec(&response).unwrap_or_else(|_| {
        br#"{"ok":false,"data":null,"error":"serialize host response"}"#.to_vec()
    });
    let Some(wasmtime::Extern::Func(alloc_func)) = caller.get_export("wprs_alloc") else {
        return 0;
    };
    let Ok(alloc) = alloc_func.typed::<u32, u32>(&*caller) else {
        return 0;
    };
    let Ok(resp_ptr) = write_guest_bytes(caller, &memory, &alloc, &resp_bytes) else {
        return 0;
    };
    pack_ptr_len(resp_ptr, resp_bytes.len() as u32)
}

pub(crate) fn check_json_depth(bytes: &[u8], max_depth: usize) -> Result<(), String> {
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

fn write_guest_bytes<T>(
    store: &mut impl AsContextMut<Data = T>,
    memory: &Memory,
    alloc: &TypedFunc<u32, u32>,
    bytes: &[u8],
) -> Result<u32, String> {
    let ptr = alloc
        .call(&mut *store, bytes.len() as u32)
        .map_err(|e| format!("guest wprs_alloc({}) failed: {e}", bytes.len()))?;
    memory
        .write(&mut *store, ptr as usize, bytes)
        .map_err(|e| format!("write guest memory at {ptr}: {e}"))?;
    Ok(ptr)
}

fn read_guest_bytes<T: 'static>(
    store: &impl wasmtime::AsContext<Data = T>,
    memory: &Memory,
    ptr: u32,
    len: u32,
) -> Result<Vec<u8>, String> {
    if len > MAX_GUEST_PAYLOAD_BYTES {
        return Err(format!("guest response too large: {len} bytes"));
    }
    let start = ptr as usize;
    let end = start
        .checked_add(len as usize)
        .ok_or_else(|| format!("guest memory range overflow: {ptr}+{len}"))?;
    let slice = memory
        .data(store)
        .get(start..end)
        .ok_or_else(|| format!("read guest memory out of bounds at {ptr}+{len}"))?;
    Ok(slice.to_vec())
}

fn collect_script_files(
    root: &Path,
    cur: &Path,
    script_ext: &str,
    out: &mut BTreeMap<String, Vec<u8>>,
    total_bytes: &mut usize,
    max_files: usize,
    max_total_bytes: usize,
) -> Result<(), String> {
    let rd = fs::read_dir(cur).map_err(|e| format!("read {}: {e}", cur.display()))?;
    for entry in rd.filter_map(Result::ok) {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        // Never follow symlinks inside extension directories.
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            continue;
        }
        if path.is_dir() {
            if matches!(
                name_str.as_ref(),
                "target" | "node_modules" | "views" | "assets"
            ) {
                continue;
            }
            collect_script_files(
                root,
                &path,
                script_ext,
                out,
                total_bytes,
                max_files,
                max_total_bytes,
            )?;
        } else if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(script_ext))
        {
            if out.len() >= max_files {
                return Err(format!(
                    "script extension exceeds max {max_files} .{script_ext} files"
                ));
            }
            let data = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
            if total_bytes.saturating_add(data.len()) > max_total_bytes {
                return Err(format!(
                    "script extension .{script_ext} files exceed max {max_total_bytes} bytes"
                ));
            }
            *total_bytes += data.len();
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("strip prefix: {e}"))?
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(rel, data);
        }
    }
    Ok(())
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
