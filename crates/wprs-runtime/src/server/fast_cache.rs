//! Process-wide, per-`Boot` in-memory fast cache for hot runtime metadata,
//! autoloaded options, and rendered block-theme chrome (`host_theme_chrome()`).
//!
//! Coherency is maintained by two atomic generation counters driven directly by
//! `Database::with_write_observer`:
//! - `options_gen`: incremented immediately on any write touching `options`,
//!   `sitemeta`, or unrecognized/DDL statements.
//! - `theme_chrome_gen`: incremented immediately on any write touching
//!   `options`, `sitemeta`, `posts`, `postmeta`, `terms`, `term_taxonomy`,
//!   `term_relationships`, or unrecognized/DDL statements.
//!
//! Writes strictly targeting commerce/session/comment/user/action-scheduler
//! tables do not touch options or posts and therefore preserve warm cache hits
//! across interactive shopping flows (add-to-cart, cart updates, checkout).

use std::{
    collections::HashMap,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// Maximum distinct blogs retained per cache table (multisite bound).
const MAX_BLOG_ENTRIES: usize = 8;
/// Maximum individual non-autoloaded option lookups cached per blog generation.
const MAX_OPTION_VALUE_ENTRIES: usize = 512;
/// Maximum theme-chrome snapshots retained across blogs/themes.
const MAX_THEME_CHROME_ENTRIES: usize = 8;
/// Revalidation TTL for resolved active plugins (matches compiled/drop-in
/// filesystem install discovery window).
const RESOLVED_PLUGINS_TTL: Duration = Duration::from_secs(2);

/// Resolved and partitioned active plugins cached per `(blog_id, options_gen, discovery_gen)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedActivePlugins {
    pub all: Arc<Vec<String>>,
    pub compiled: Arc<Vec<String>>,
    pub dropin: Arc<Vec<String>>,
    pub has_uncompiled: bool,
}

#[derive(Clone)]
struct CachedResolvedActivePlugins {
    blog_id: i64,
    options_gen: u64,
    discovery_gen: u64,
    require_install_root: bool,
    checked_at: Instant,
    resolved: Arc<ResolvedActivePlugins>,
}

/// Cached REST fast-path eligibility metadata for a `(blog_id, options_gen)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RestFastRouteInfo {
    /// Whether WordPress pretty-permalink `/wp-json/...` rewrite is active.
    pub wp_json_enabled: bool,
    /// Whether `home` URL has an empty path component (root install).
    pub home_path_empty: bool,
    /// Whether the active theme is a compiled classic theme.
    pub is_classic_theme: bool,
}

#[derive(Clone)]
struct CachedAutoloadRows {
    blog_id: i64,
    options_gen: u64,
    /// `None` matches `autoload = None`; `Some(values)` matches exact autoload values.
    autoload: Option<Vec<Vec<u8>>>,
    rows: Arc<wprs_options::Rows>,
}

#[derive(Clone)]
struct CachedDecodedAlloptions {
    blog_id: i64,
    options_gen: u64,
    decoded: Arc<wprs_options::DecodedAllOptions>,
}

struct CachedOptionValues {
    blog_id: i64,
    options_gen: u64,
    values: HashMap<Vec<u8>, Option<Vec<u8>>>,
}

#[derive(Clone)]
struct CachedActivePlugins {
    blog_id: i64,
    options_gen: u64,
    plugins: Arc<Vec<String>>,
}

#[derive(Clone)]
struct CachedRestFastInfo {
    blog_id: i64,
    options_gen: u64,
    info: RestFastRouteInfo,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ThemeChromeKey {
    pub blog_id: i64,
    pub theme_chrome_gen: u64,
    pub stylesheet: String,
    pub template: String,
    pub siteurl: String,
    pub home: String,
    pub rtl: bool,
}

#[derive(Clone)]
struct CachedThemeChrome {
    key: ThemeChromeKey,
    stored_at: Instant,
    chrome: Option<Arc<(String, String, String)>>,
}

pub(crate) struct RuntimeFastCache {
    /// Whether cross-request option/metadata caching is enabled (SQLite or
    /// `[cache] shared = true`). Disabled on unshared MySQL/Postgres so
    /// external harness writes are never obscured.
    options_cache_enabled: bool,
    /// Safety TTL for `host_theme_chrome()` in addition to exact SQL write
    /// invalidation.
    theme_chrome_ttl: Duration,
    options_gen: AtomicU64,
    theme_chrome_gen: AtomicU64,
    autoload_rows: RwLock<Vec<CachedAutoloadRows>>,
    decoded_alloptions: RwLock<Vec<CachedDecodedAlloptions>>,
    option_values: RwLock<Vec<CachedOptionValues>>,
    active_plugins: RwLock<Vec<CachedActivePlugins>>,
    resolved_active_plugins: RwLock<Vec<CachedResolvedActivePlugins>>,
    widgets_init_verified: RwLock<Vec<(i64, u64)>>,
    theme_switched_clear: RwLock<Vec<(i64, u64)>>,
    styles_for_blocks_verified: RwLock<Vec<(i64, u64, String)>>,
    dropin_sync_checked: RwLock<Vec<(i64, u64)>>,
    dropin_theme_noop: RwLock<Vec<(i64, u64, u64)>>,
    rest_fast_info: RwLock<Vec<CachedRestFastInfo>>,
    theme_chrome: RwLock<Vec<CachedThemeChrome>>,
}

impl RuntimeFastCache {
    pub(crate) fn new(options_cache_enabled: bool, shared_cache_enabled: bool) -> Self {
        let theme_chrome_ttl = if shared_cache_enabled {
            Duration::from_secs(60)
        } else {
            Duration::from_secs(10)
        };
        Self {
            options_cache_enabled,
            theme_chrome_ttl,
            options_gen: AtomicU64::new(1),
            theme_chrome_gen: AtomicU64::new(1),
            autoload_rows: RwLock::new(Vec::new()),
            decoded_alloptions: RwLock::new(Vec::new()),
            option_values: RwLock::new(Vec::new()),
            active_plugins: RwLock::new(Vec::new()),
            resolved_active_plugins: RwLock::new(Vec::new()),
            widgets_init_verified: RwLock::new(Vec::new()),
            theme_switched_clear: RwLock::new(Vec::new()),
            styles_for_blocks_verified: RwLock::new(Vec::new()),
            dropin_sync_checked: RwLock::new(Vec::new()),
            dropin_theme_noop: RwLock::new(Vec::new()),
            rest_fast_info: RwLock::new(Vec::new()),
            theme_chrome: RwLock::new(Vec::new()),
        }
    }

    /// Inert instance used by `Ctx::new` (unit tests without a `Boot`).
    pub(crate) fn disabled() -> Self {
        Self::new(false, false)
    }

    #[inline]
    pub(crate) fn options_cache_enabled(&self) -> bool {
        self.options_cache_enabled
    }

    #[inline]
    pub(crate) fn options_gen(&self) -> u64 {
        self.options_gen.load(Ordering::Acquire)
    }

    #[inline]
    pub(crate) fn theme_chrome_gen(&self) -> u64 {
        self.theme_chrome_gen.load(Ordering::Acquire)
    }

    #[inline]
    pub(crate) fn bump_options(&self) {
        self.options_gen.fetch_add(1, Ordering::AcqRel);
        self.theme_chrome_gen.fetch_add(1, Ordering::AcqRel);
    }

    #[inline]
    pub(crate) fn bump_theme_chrome(&self) {
        self.theme_chrome_gen.fetch_add(1, Ordering::AcqRel);
    }

    /// Classify a write SQL statement and bump only the affected generation
    /// counters with zero heap allocations.
    pub(crate) fn on_sql_write(&self, sql: &str) {
        let bytes = sql.as_bytes();
        // Fast check for options / sitemeta writes.
        if contains_ascii_icase(bytes, b"options") || contains_ascii_icase(bytes, b"sitemeta") {
            self.bump_options();
            return;
        }
        // Check for content / taxonomy / menu / template writes affecting theme chrome.
        if contains_ascii_icase(bytes, b"posts")
            || contains_ascii_icase(bytes, b"postmeta")
            || contains_ascii_icase(bytes, b"terms")
            || contains_ascii_icase(bytes, b"term_taxonomy")
            || contains_ascii_icase(bytes, b"term_relationships")
        {
            self.bump_theme_chrome();
            return;
        }
        // DML exclusively targeting known non-options/non-content tables
        // (sessions, cart, orders, comments, users, action scheduler, links)
        // does not affect options or theme chrome.
        if is_dml_statement(bytes)
            && (contains_ascii_icase(bytes, b"wprs_commerce_")
                || contains_ascii_icase(bytes, b"woocommerce_")
                || contains_ascii_icase(bytes, b"wc_")
                || contains_ascii_icase(bytes, b"actionscheduler_")
                || contains_ascii_icase(bytes, b"comments")
                || contains_ascii_icase(bytes, b"commentmeta")
                || contains_ascii_icase(bytes, b"users")
                || contains_ascii_icase(bytes, b"usermeta")
                || contains_ascii_icase(bytes, b"links"))
        {
            return;
        }
        // Conservative fallback for DDL or unknown tables.
        self.bump_options();
    }

    // --- Autoload option rows ---

    pub(crate) fn get_option_rows(
        &self,
        blog_id: i64,
        autoload: Option<&[Vec<u8>]>,
    ) -> Option<Arc<wprs_options::Rows>> {
        if !self.options_cache_enabled {
            return None;
        }
        let epoch = self.options_gen();
        let guard = self.autoload_rows.read().ok()?;
        guard
            .iter()
            .find(|e| {
                e.blog_id == blog_id
                    && e.options_gen == epoch
                    && match (&e.autoload, autoload) {
                        (None, None) => true,
                        (Some(a), Some(b)) => a.as_slice() == b,
                        _ => false,
                    }
            })
            .map(|e| Arc::clone(&e.rows))
    }

    pub(crate) fn set_option_rows(
        &self,
        blog_id: i64,
        options_gen: u64,
        autoload: Option<&[Vec<u8>]>,
        rows: wprs_options::Rows,
    ) {
        if !self.options_cache_enabled || self.options_gen() != options_gen {
            return;
        }
        let Ok(mut guard) = self.autoload_rows.write() else {
            return;
        };
        guard.retain(|e| e.options_gen == options_gen);
        if let Some(existing) = guard.iter_mut().find(|e| {
            e.blog_id == blog_id
                && match (&e.autoload, autoload) {
                    (None, None) => true,
                    (Some(a), Some(b)) => a.as_slice() == b,
                    _ => false,
                }
        }) {
            existing.rows = Arc::new(rows);
            return;
        }
        if guard.len() >= MAX_BLOG_ENTRIES {
            guard.remove(0);
        }
        guard.push(CachedAutoloadRows {
            blog_id,
            options_gen,
            autoload: autoload.map(<[Vec<u8>]>::to_vec),
            rows: Arc::new(rows),
        });
    }

    // --- Decoded alloptions ---

    pub(crate) fn get_decoded_alloptions(
        &self,
        blog_id: i64,
    ) -> Option<Arc<wprs_options::DecodedAllOptions>> {
        if !self.options_cache_enabled {
            return None;
        }
        let epoch = self.options_gen();
        let guard = self.decoded_alloptions.read().ok()?;
        guard
            .iter()
            .find(|e| e.blog_id == blog_id && e.options_gen == epoch)
            .map(|e| Arc::clone(&e.decoded))
    }

    pub(crate) fn set_decoded_alloptions(
        &self,
        blog_id: i64,
        options_gen: u64,
        decoded: Arc<wprs_options::DecodedAllOptions>,
    ) {
        if !self.options_cache_enabled || self.options_gen() != options_gen {
            return;
        }
        let Ok(mut guard) = self.decoded_alloptions.write() else {
            return;
        };
        guard.retain(|e| e.options_gen == options_gen);
        if let Some(existing) = guard.iter_mut().find(|e| e.blog_id == blog_id) {
            existing.decoded = decoded;
            return;
        }
        if guard.len() >= MAX_BLOG_ENTRIES {
            guard.remove(0);
        }
        guard.push(CachedDecodedAlloptions {
            blog_id,
            options_gen,
            decoded,
        });
    }

    // --- Individual non-autoloaded option values (including negative misses) ---

    pub(crate) fn get_option_value(&self, blog_id: i64, name: &[u8]) -> Option<Option<Vec<u8>>> {
        if !self.options_cache_enabled {
            return None;
        }
        let epoch = self.options_gen();
        let guard = self.option_values.read().ok()?;
        guard
            .iter()
            .find(|e| e.blog_id == blog_id && e.options_gen == epoch)
            .and_then(|e| e.values.get(name).cloned())
    }

    pub(crate) fn set_option_value(
        &self,
        blog_id: i64,
        options_gen: u64,
        name: &[u8],
        value: Option<Vec<u8>>,
    ) {
        if !self.options_cache_enabled || self.options_gen() != options_gen {
            return;
        }
        let Ok(mut guard) = self.option_values.write() else {
            return;
        };
        guard.retain(|e| e.options_gen == options_gen);
        if let Some(existing) = guard.iter_mut().find(|e| e.blog_id == blog_id) {
            if existing.values.len() >= MAX_OPTION_VALUE_ENTRIES
                && !existing.values.contains_key(name)
            {
                existing.values.clear();
            }
            existing.values.insert(name.to_vec(), value);
            return;
        }
        if guard.len() >= MAX_BLOG_ENTRIES {
            guard.remove(0);
        }
        let mut values = HashMap::with_capacity(32);
        values.insert(name.to_vec(), value);
        guard.push(CachedOptionValues {
            blog_id,
            options_gen,
            values,
        });
    }

    /// Look up a batch of option names under a single read lock for `options_gen`.
    /// Returns `(found_rows, missing_names)`. Known negative misses (`None`) are
    /// omitted from both vectors so callers skip DB queries for them.
    pub(crate) fn get_option_values_batch(
        &self,
        blog_id: i64,
        options_gen: u64,
        names: &[Vec<u8>],
    ) -> (wprs_options::Rows, Vec<Vec<u8>>) {
        if !self.options_cache_enabled || names.is_empty() {
            return (Vec::new(), names.to_vec());
        }
        let Ok(guard) = self.option_values.read() else {
            return (Vec::new(), names.to_vec());
        };
        let Some(entry) = guard
            .iter()
            .find(|e| e.blog_id == blog_id && e.options_gen == options_gen)
        else {
            return (Vec::new(), names.to_vec());
        };
        let mut found = Vec::new();
        let mut missing = Vec::new();
        for name in names {
            match entry.values.get(name.as_slice()) {
                Some(Some(val)) => found.push((name.clone(), val.clone())),
                Some(None) => {}
                None => missing.push(name.clone()),
            }
        }
        (found, missing)
    }

    /// Populate a batch of queried option names (recording absent keys as
    /// negative `None` entries) under a single write lock.
    pub(crate) fn set_option_values_batch(
        &self,
        blog_id: i64,
        options_gen: u64,
        requested: &[Vec<u8>],
        found: &[(Vec<u8>, Vec<u8>)],
    ) {
        if !self.options_cache_enabled || requested.is_empty() || self.options_gen() != options_gen
        {
            return;
        }
        let Ok(mut guard) = self.option_values.write() else {
            return;
        };
        guard.retain(|e| e.options_gen == options_gen);
        let entry = if let Some(existing) = guard.iter_mut().find(|e| e.blog_id == blog_id) {
            existing
        } else {
            if guard.len() >= MAX_BLOG_ENTRIES {
                guard.remove(0);
            }
            guard.push(CachedOptionValues {
                blog_id,
                options_gen,
                values: HashMap::with_capacity(32.max(requested.len())),
            });
            guard.last_mut().expect("just pushed")
        };
        if entry.values.len().saturating_add(requested.len()) > MAX_OPTION_VALUE_ENTRIES {
            entry.values.clear();
        }
        for name in requested {
            let val = found
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone());
            entry.values.insert(name.clone(), val);
        }
    }

    // --- Parsed active_plugins ---

    pub(crate) fn get_active_plugins(&self, blog_id: i64) -> Option<Arc<Vec<String>>> {
        if !self.options_cache_enabled {
            return None;
        }
        let epoch = self.options_gen();
        let guard = self.active_plugins.read().ok()?;
        guard
            .iter()
            .find(|e| e.blog_id == blog_id && e.options_gen == epoch)
            .map(|e| Arc::clone(&e.plugins))
    }

    pub(crate) fn set_active_plugins(
        &self,
        blog_id: i64,
        options_gen: u64,
        plugins: Vec<String>,
    ) -> Arc<Vec<String>> {
        let arc = Arc::new(plugins);
        if !self.options_cache_enabled || self.options_gen() != options_gen {
            return arc;
        }
        if let Ok(mut guard) = self.active_plugins.write() {
            guard.retain(|e| e.options_gen == options_gen);
            if let Some(existing) = guard.iter_mut().find(|e| e.blog_id == blog_id) {
                existing.plugins = Arc::clone(&arc);
            } else {
                if guard.len() >= MAX_BLOG_ENTRIES {
                    guard.remove(0);
                }
                guard.push(CachedActivePlugins {
                    blog_id,
                    options_gen,
                    plugins: Arc::clone(&arc),
                });
            }
        }
        arc
    }

    // --- Resolved active plugins (verified + partitioned) ---

    pub(crate) fn get_resolved_active_plugins(
        &self,
        blog_id: i64,
        discovery_gen: u64,
        require_install_root: bool,
    ) -> Option<Arc<ResolvedActivePlugins>> {
        if !self.options_cache_enabled {
            return None;
        }
        let epoch = self.options_gen();
        let guard = self.resolved_active_plugins.read().ok()?;
        let now = Instant::now();
        guard
            .iter()
            .find(|e| {
                e.blog_id == blog_id
                    && e.options_gen == epoch
                    && e.discovery_gen == discovery_gen
                    && e.require_install_root == require_install_root
                    && now.duration_since(e.checked_at) < RESOLVED_PLUGINS_TTL
            })
            .map(|e| Arc::clone(&e.resolved))
    }

    pub(crate) fn set_resolved_active_plugins(
        &self,
        blog_id: i64,
        options_gen: u64,
        discovery_gen: u64,
        require_install_root: bool,
        resolved: Arc<ResolvedActivePlugins>,
    ) {
        if !self.options_cache_enabled || self.options_gen() != options_gen {
            return;
        }
        if let Ok(mut guard) = self.resolved_active_plugins.write() {
            guard.retain(|e| e.options_gen == options_gen && e.discovery_gen == discovery_gen);
            let now = Instant::now();
            if let Some(existing) = guard
                .iter_mut()
                .find(|e| e.blog_id == blog_id && e.require_install_root == require_install_root)
            {
                existing.checked_at = now;
                existing.resolved = resolved;
            } else {
                if guard.len() >= MAX_BLOG_ENTRIES {
                    guard.remove(0);
                }
                guard.push(CachedResolvedActivePlugins {
                    blog_id,
                    options_gen,
                    discovery_gen,
                    require_install_root,
                    checked_at: now,
                    resolved,
                });
            }
        }
    }

    // --- wp_styles_for_blocks transient verification cache ---

    pub(crate) fn is_styles_for_blocks_verified(&self, blog_id: i64, hash: &str) -> bool {
        if !self.options_cache_enabled {
            return false;
        }
        let epoch = self.options_gen();
        self.styles_for_blocks_verified
            .read()
            .ok()
            .is_some_and(|g| {
                g.iter()
                    .any(|(b, v, h)| *b == blog_id && *v == epoch && h == hash)
            })
    }

    pub(crate) fn mark_styles_for_blocks_verified(
        &self,
        blog_id: i64,
        options_gen: u64,
        hash: &str,
    ) {
        if !self.options_cache_enabled || self.options_gen() != options_gen {
            return;
        }
        if let Ok(mut guard) = self.styles_for_blocks_verified.write() {
            guard.retain(|(_, v, _)| *v == options_gen);
            if let Some(existing) = guard.iter_mut().find(|(b, _, _)| *b == blog_id) {
                if existing.2 != hash {
                    existing.2 = hash.to_owned();
                }
            } else {
                if guard.len() >= MAX_BLOG_ENTRIES {
                    guard.remove(0);
                }
                guard.push((blog_id, options_gen, hash.to_owned()));
            }
        }
    }

    // --- drop-in persisted package sync check ---

    pub(crate) fn is_dropin_sync_checked(&self, blog_id: i64) -> bool {
        if !self.options_cache_enabled {
            return false;
        }
        let epoch = self.options_gen();
        self.dropin_sync_checked
            .read()
            .ok()
            .is_some_and(|g| g.iter().any(|&(b, v)| b == blog_id && v == epoch))
    }

    pub(crate) fn mark_dropin_sync_checked(&self, blog_id: i64, options_gen: u64) {
        if !self.options_cache_enabled || self.options_gen() != options_gen {
            return;
        }
        if let Ok(mut guard) = self.dropin_sync_checked.write() {
            guard.retain(|&(_, v)| v == options_gen);
            if !guard.iter().any(|&(b, _)| b == blog_id) {
                if guard.len() >= MAX_BLOG_ENTRIES {
                    guard.remove(0);
                }
                guard.push((blog_id, options_gen));
            }
        }
    }

    // --- drop-in theme boot no-op check (bundled theme, no drop-in themes) ---

    pub(crate) fn is_dropin_theme_noop(&self, blog_id: i64, discovery_gen: u64) -> bool {
        if !self.options_cache_enabled {
            return false;
        }
        let epoch = self.options_gen();
        self.dropin_theme_noop.read().ok().is_some_and(|g| {
            g.iter()
                .any(|&(b, v, d)| b == blog_id && v == epoch && d == discovery_gen)
        })
    }

    pub(crate) fn mark_dropin_theme_noop(
        &self,
        blog_id: i64,
        options_gen: u64,
        discovery_gen: u64,
    ) {
        if !self.options_cache_enabled || self.options_gen() != options_gen {
            return;
        }
        if let Ok(mut guard) = self.dropin_theme_noop.write() {
            guard.retain(|&(_, v, d)| v == options_gen && d == discovery_gen);
            if !guard.iter().any(|&(b, _, _)| b == blog_id) {
                if guard.len() >= MAX_BLOG_ENTRIES {
                    guard.remove(0);
                }
                guard.push((blog_id, options_gen, discovery_gen));
            }
        }
    }

    // --- wp_widgets_init verified flag ---

    pub(crate) fn is_widgets_init_verified(&self, blog_id: i64) -> bool {
        if !self.options_cache_enabled {
            return false;
        }
        let epoch = self.options_gen();
        self.widgets_init_verified
            .read()
            .ok()
            .is_some_and(|g| g.iter().any(|&(b, v)| b == blog_id && v == epoch))
    }

    pub(crate) fn mark_widgets_init_verified(&self, blog_id: i64, options_gen: u64) {
        if !self.options_cache_enabled || self.options_gen() != options_gen {
            return;
        }
        if let Ok(mut guard) = self.widgets_init_verified.write() {
            guard.retain(|&(_, v)| v == options_gen);
            if !guard.iter().any(|&(b, _)| b == blog_id) {
                if guard.len() >= MAX_BLOG_ENTRIES {
                    guard.remove(0);
                }
                guard.push((blog_id, options_gen));
            }
        }
    }

    // --- check_theme_switched clear flag ---

    pub(crate) fn is_theme_switched_clear(&self, blog_id: i64) -> bool {
        if !self.options_cache_enabled {
            return false;
        }
        let epoch = self.options_gen();
        self.theme_switched_clear
            .read()
            .ok()
            .is_some_and(|g| g.iter().any(|&(b, v)| b == blog_id && v == epoch))
    }

    pub(crate) fn mark_theme_switched_clear(&self, blog_id: i64, options_gen: u64) {
        if !self.options_cache_enabled || self.options_gen() != options_gen {
            return;
        }
        if let Ok(mut guard) = self.theme_switched_clear.write() {
            guard.retain(|&(_, v)| v == options_gen);
            if !guard.iter().any(|&(b, _)| b == blog_id) {
                if guard.len() >= MAX_BLOG_ENTRIES {
                    guard.remove(0);
                }
                guard.push((blog_id, options_gen));
            }
        }
    }

    // --- REST `/wp-json/` fast-route metadata ---

    pub(crate) fn get_rest_fast_info(&self, blog_id: i64) -> Option<RestFastRouteInfo> {
        if !self.options_cache_enabled {
            return None;
        }
        let epoch = self.options_gen();
        let guard = self.rest_fast_info.read().ok()?;
        guard
            .iter()
            .find(|e| e.blog_id == blog_id && e.options_gen == epoch)
            .map(|e| e.info)
    }

    pub(crate) fn set_rest_fast_info(
        &self,
        blog_id: i64,
        options_gen: u64,
        info: RestFastRouteInfo,
    ) {
        if !self.options_cache_enabled || self.options_gen() != options_gen {
            return;
        }
        if let Ok(mut guard) = self.rest_fast_info.write() {
            guard.retain(|e| e.options_gen == options_gen);
            if let Some(existing) = guard.iter_mut().find(|e| e.blog_id == blog_id) {
                existing.info = info;
            } else {
                if guard.len() >= MAX_BLOG_ENTRIES {
                    guard.remove(0);
                }
                guard.push(CachedRestFastInfo {
                    blog_id,
                    options_gen,
                    info,
                });
            }
        }
    }

    // --- host_theme_chrome() cache ---

    pub(crate) fn get_theme_chrome(
        &self,
        key: &ThemeChromeKey,
    ) -> Option<Option<Arc<(String, String, String)>>> {
        let guard = self.theme_chrome.read().ok()?;
        let now = Instant::now();
        guard
            .iter()
            .find(|e| e.key == *key && now.duration_since(e.stored_at) < self.theme_chrome_ttl)
            .map(|e| e.chrome.clone())
    }

    pub(crate) fn set_theme_chrome(
        &self,
        key: ThemeChromeKey,
        chrome: Option<Arc<(String, String, String)>>,
    ) {
        if self.theme_chrome_gen() != key.theme_chrome_gen {
            return;
        }
        if let Ok(mut guard) = self.theme_chrome.write() {
            let epoch = key.theme_chrome_gen;
            guard.retain(|e| e.key.theme_chrome_gen == epoch);
            let now = Instant::now();
            if let Some(existing) = guard.iter_mut().find(|e| e.key == key) {
                existing.stored_at = now;
                existing.chrome = chrome;
            } else {
                if guard.len() >= MAX_THEME_CHROME_ENTRIES {
                    guard.remove(0);
                }
                guard.push(CachedThemeChrome {
                    key,
                    stored_at: now,
                    chrome,
                });
            }
        }
    }
}

#[inline]
fn contains_ascii_icase(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

#[inline]
fn is_dml_statement(sql: &[u8]) -> bool {
    let trimmed = sql.trim_ascii_start();
    trimmed.get(..6).is_some_and(|p| {
        p.eq_ignore_ascii_case(b"INSERT")
            || p.eq_ignore_ascii_case(b"UPDATE")
            || p.eq_ignore_ascii_case(b"DELETE")
    }) || trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"REPLACE"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_observer_classifies_tables_precisely() {
        let cache = RuntimeFastCache::new(true, false);
        let opt0 = cache.options_gen();
        let chr0 = cache.theme_chrome_gen();

        // Commerce cart/session writes preserve BOTH options and theme chrome caches.
        cache.on_sql_write(
            "INSERT INTO wp_wprs_commerce_sessions (session_key, session_value) VALUES (?, ?)",
        );
        cache.on_sql_write("UPDATE wp_woocommerce_sessions SET session_value = ? WHERE id = ?");
        cache.on_sql_write("DELETE FROM wp_wc_order_stats WHERE order_id = 1");
        assert_eq!(cache.options_gen(), opt0);
        assert_eq!(cache.theme_chrome_gen(), chr0);

        // Post/menu/term writes invalidate theme chrome without invalidating options.
        cache.on_sql_write("UPDATE wp_posts SET post_title = 'Shop' WHERE ID = 5");
        assert_eq!(cache.options_gen(), opt0);
        assert_eq!(cache.theme_chrome_gen(), chr0 + 1);

        // Option writes invalidate both options and theme chrome.
        cache.on_sql_write(
            "UPDATE wp_options SET option_value = 'x' WHERE option_name = 'blogname'",
        );
        assert_eq!(cache.options_gen(), opt0 + 1);
        assert_eq!(cache.theme_chrome_gen(), chr0 + 2);

        // DDL conservatively invalidates both.
        cache.on_sql_write("DROP TABLE wp_wprs_commerce_sessions");
        assert_eq!(cache.options_gen(), opt0 + 2);
        assert_eq!(cache.theme_chrome_gen(), chr0 + 3);
    }

    #[test]
    fn theme_chrome_cache_hits_and_invalidates_on_write() {
        let cache = RuntimeFastCache::new(true, true);
        let key = ThemeChromeKey {
            blog_id: 1,
            theme_chrome_gen: cache.theme_chrome_gen(),
            stylesheet: "twentytwentyfive".into(),
            template: "twentytwentyfive".into(),
            siteurl: "http://localhost:8090".into(),
            home: "http://localhost:8090".into(),
            rtl: false,
        };
        assert!(cache.get_theme_chrome(&key).is_none());
        let val = Arc::new((
            "<style>body{}</style>".into(),
            "<header>Shop</header>".into(),
            "<footer>©</footer>".into(),
        ));
        cache.set_theme_chrome(key.clone(), Some(Arc::clone(&val)));
        let hit = cache
            .get_theme_chrome(&key)
            .expect("cache hit")
            .expect("some");
        assert_eq!(hit.1, "<header>Shop</header>");

        // Cart write keeps chrome hot.
        cache
            .on_sql_write("UPDATE wp_wprs_commerce_sessions SET session_value = '{}' WHERE id = 1");
        let key_after_cart = ThemeChromeKey {
            theme_chrome_gen: cache.theme_chrome_gen(),
            ..key.clone()
        };
        assert!(cache.get_theme_chrome(&key_after_cart).is_some());

        // Page edit invalidates chrome immediately.
        cache.on_sql_write("UPDATE wp_posts SET post_status = 'publish' WHERE ID = 12");
        let key_after_post = ThemeChromeKey {
            theme_chrome_gen: cache.theme_chrome_gen(),
            ..key
        };
        assert!(cache.get_theme_chrome(&key_after_post).is_none());
    }

    #[test]
    fn options_and_metadata_caches_invalidate_on_option_write() {
        let cache = RuntimeFastCache::new(true, false);
        let g = cache.options_gen();
        cache.set_active_plugins(1, g, vec!["wprs-commerce/wprs-commerce.php".into()]);
        cache.mark_widgets_init_verified(1, g);
        cache.mark_theme_switched_clear(1, g);
        cache.set_option_value(1, g, b"theme_switched", None);
        cache.set_rest_fast_info(
            1,
            g,
            RestFastRouteInfo {
                wp_json_enabled: true,
                home_path_empty: true,
                is_classic_theme: false,
            },
        );

        assert_eq!(
            cache.get_active_plugins(1).unwrap().as_slice(),
            &["wprs-commerce/wprs-commerce.php".to_string()]
        );
        assert!(cache.is_widgets_init_verified(1));
        assert!(cache.is_theme_switched_clear(1));
        assert_eq!(cache.get_option_value(1, b"theme_switched"), Some(None));
        assert!(cache.get_rest_fast_info(1).unwrap().wp_json_enabled);

        // Cart write leaves everything warm.
        cache.on_sql_write("INSERT INTO wp_wprs_commerce_sessions VALUES (1, 'a')");
        assert!(cache.is_widgets_init_verified(1));
        assert!(cache.get_active_plugins(1).is_some());

        // Option write invalidates everything immediately.
        cache.on_sql_write(
            "UPDATE wp_options SET option_value = '' WHERE option_name = 'active_plugins'",
        );
        assert!(cache.get_active_plugins(1).is_none());
        assert!(!cache.is_widgets_init_verified(1));
        assert!(!cache.is_theme_switched_clear(1));
        assert!(cache.get_option_value(1, b"theme_switched").is_none());
        assert!(cache.get_rest_fast_info(1).is_none());
    }

    #[test]
    fn batch_option_values_and_new_epoch_caches_work_and_invalidate() {
        let cache = RuntimeFastCache::new(true, false);
        let g = cache.options_gen();

        // Batch lookup misses initially.
        let req = vec![
            b"opt_a".to_vec(),
            b"opt_b".to_vec(),
            b"opt_missing".to_vec(),
        ];
        let (found, missing) = cache.get_option_values_batch(1, g, &req);
        assert!(found.is_empty());
        assert_eq!(missing, req);

        // Populate batch (opt_a present, opt_missing negative, opt_b not requested yet).
        cache.set_option_values_batch(
            1,
            g,
            &[b"opt_a".to_vec(), b"opt_missing".to_vec()],
            &[(b"opt_a".to_vec(), b"val_a".to_vec())],
        );
        let (found2, missing2) = cache.get_option_values_batch(1, g, &req);
        assert_eq!(found2, vec![(b"opt_a".to_vec(), b"val_a".to_vec())]);
        assert_eq!(missing2, vec![b"opt_b".to_vec()]);

        // Styles-for-blocks verification, drop-in sync, drop-in theme noop, and resolved plugins.
        cache.mark_styles_for_blocks_verified(1, g, "hash-1");
        assert!(cache.is_styles_for_blocks_verified(1, "hash-1"));
        assert!(!cache.is_styles_for_blocks_verified(1, "hash-2"));

        cache.mark_dropin_sync_checked(1, g);
        assert!(cache.is_dropin_sync_checked(1));

        cache.mark_dropin_theme_noop(1, g, 7);
        assert!(cache.is_dropin_theme_noop(1, 7));
        assert!(!cache.is_dropin_theme_noop(1, 8));

        let resolved = Arc::new(ResolvedActivePlugins {
            all: Arc::new(vec!["p/p.php".into()]),
            compiled: Arc::new(vec!["p/p.php".into()]),
            dropin: Arc::new(Vec::new()),
            has_uncompiled: false,
        });
        cache.set_resolved_active_plugins(1, g, 7, true, Arc::clone(&resolved));
        assert_eq!(
            cache.get_resolved_active_plugins(1, 7, true).as_deref(),
            Some(resolved.as_ref())
        );
        assert!(cache.get_resolved_active_plugins(1, 8, true).is_none());

        // Options write invalidates all of them.
        cache.on_sql_write("UPDATE wp_options SET option_value = 'x' WHERE option_name = 'k'");
        let g2 = cache.options_gen();
        let (found3, missing3) = cache.get_option_values_batch(1, g2, &req);
        assert!(found3.is_empty());
        assert_eq!(missing3, req);
        assert!(!cache.is_styles_for_blocks_verified(1, "hash-1"));
        assert!(!cache.is_dropin_sync_checked(1));
        assert!(!cache.is_dropin_theme_noop(1, 7));
        assert!(cache.get_resolved_active_plugins(1, 7, true).is_none());
    }
}
