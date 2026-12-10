//! Plugin trait, metadata, registry, SDK version check, and panic isolation (SPEC §9.4–9.5).

use std::{
    any::Any,
    collections::HashMap,
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

/// Current `wprs-sdk` crate version, checked against plugin manifests and metadata.
pub const SDK_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Metadata describing a compiled-in Rust WordPress plugin.
///
/// Matches WordPress's `get_plugin_data()` header keys and `[package.metadata.wprs]`
/// in `wp-content/plugins/<slug>/Cargo.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMeta {
    /// Folder slug under `wp-content/plugins/<slug>` (e.g. `"reading-time"`).
    pub slug: String,
    /// WordPress plugin file identifier (e.g. `"reading-time/reading-time.php"` or `"reading-time/lib.rs"`).
    pub file: String,
    /// Human-readable plugin name (e.g. `"Reading Time"`).
    pub name: String,
    /// Plugin version string (e.g. `"1.0.0"`).
    pub version: String,
    /// Short description shown on `wp-admin/plugins.php` and `/wp/v2/plugins`.
    pub description: String,
    /// Plugin author name.
    pub author: String,
    /// Author homepage URL.
    pub author_uri: String,
    /// Plugin homepage URL.
    pub plugin_uri: String,
    /// i18n text domain (defaults to `slug`).
    pub text_domain: String,
    /// Minimum WordPress version required (e.g. `"6.5"`).
    pub requires_wp: String,
    /// Minimum PHP version metadata (kept for WordPress API compatibility).
    pub requires_php: String,
    /// `wprs-sdk` version this plugin was written against (SPEC §9.5).
    pub sdk_version: String,
    /// The folder name the plugin has upstream, for a port that keeps its own
    /// slug (`wprs-cf` ports `secure-custom-fields`). The runtime also serves
    /// the plugin's public files under `/wp-content/plugins/<upstream_slug>/`,
    /// so URLs the plugin builds match the upstream plugin's.
    pub upstream_slug: Option<String>,
}

impl PluginMeta {
    /// Construct minimal metadata for a plugin with conventional defaults.
    pub fn new(
        slug: impl Into<String>,
        name: impl Into<String>,
        version: impl Into<String>,
    ) -> Self {
        let slug = slug.into();
        let file = format!("{slug}/{slug}.php");
        let text_domain = slug.clone();
        Self {
            slug,
            file,
            name: name.into(),
            version: version.into(),
            description: String::new(),
            author: String::new(),
            author_uri: String::new(),
            plugin_uri: String::new(),
            text_domain,
            requires_wp: "7.1".into(),
            requires_php: String::new(),
            sdk_version: SDK_VERSION.into(),
            upstream_slug: None,
        }
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    pub fn with_author(mut self, author: impl Into<String>) -> Self {
        self.author = author.into();
        self
    }

    pub fn with_text_domain(mut self, text_domain: impl Into<String>) -> Self {
        self.text_domain = text_domain.into();
        self
    }

    pub fn with_file(mut self, file: impl Into<String>) -> Self {
        self.file = file.into();
        self
    }

    pub fn with_upstream_slug(mut self, upstream_slug: impl Into<String>) -> Self {
        self.upstream_slug = Some(upstream_slug.into());
        self
    }

    pub fn with_sdk_version(mut self, sdk_version: impl Into<String>) -> Self {
        self.sdk_version = sdk_version.into();
        self
    }
}

/// Trait implemented by every compiled-in WPRS plugin (SPEC §9.4).
///
/// `C` is the request context (`Ctx` in the `wprs` server, or a test context in
/// unit tests). Implementations must be `Send + Sync` because the registry is
/// shared across worker threads while `load` runs on each request's owned `C`.
pub trait Plugin<C>: Send + Sync {
    /// Static metadata surfaced in `wp-admin/plugins.php`, `/wp/v2/plugins`, and `wprs wp plugin`.
    fn meta(&self) -> PluginMeta;

    /// Runs once when the plugin is activated (`register_activation_hook`).
    fn activate(&self, _cx: &mut C) {}

    /// Runs once when the plugin is deactivated (`register_deactivation_hook`).
    fn deactivate(&self, _cx: &mut C) {}

    /// Runs once when the plugin is uninstalled (`register_uninstall_hook`).
    fn uninstall(&self, _cx: &mut C) {}

    /// Runs on each request when the plugin is active to register hooks, blocks,
    /// shortcodes, REST routes, and admin screens.
    fn load(&self, cx: &mut C);
}

/// Errors produced by plugin registration, version validation, or isolated execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginError {
    DuplicateSlug(String),
    DuplicateFile(String),
    NotFound(String),
    IncompatibleSdk {
        slug: String,
        required: String,
        current: String,
    },
    Panicked {
        slug: String,
        phase: &'static str,
        message: String,
    },
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateSlug(slug) => write!(f, "duplicate plugin slug: {slug}"),
            Self::DuplicateFile(file) => write!(f, "duplicate plugin file: {file}"),
            Self::NotFound(id) => write!(f, "plugin not found: {id}"),
            Self::IncompatibleSdk {
                slug,
                required,
                current,
            } => write!(
                f,
                "plugin {slug:?} requires wprs-sdk {required}, but server uses {current}"
            ),
            Self::Panicked {
                slug,
                phase,
                message,
            } => write!(f, "plugin {slug:?} panicked during {phase}: {message}"),
        }
    }
}

impl std::error::Error for PluginError {}

/// Check semver compatibility between a plugin's required `wprs-sdk` version and `current`.
///
/// Follows Cargo's caret compatibility rule: for `0.y.z`, major and minor must match
/// and patch must be `>=` required; for `>= 1.0.0`, major must match and `(minor, patch)`
/// must be `>=` required.
pub fn is_sdk_compatible(required: &str, current: &str) -> bool {
    let parse = |s: &str| -> Option<(u64, u64, u64)> {
        let s = s.trim().trim_start_matches('^').trim_start_matches('=');
        let mut parts = s.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().unwrap_or("0").parse().ok()?;
        let patch = parts
            .next()
            .unwrap_or("0")
            .split(['-', '+'])
            .next()
            .unwrap_or("0")
            .parse()
            .ok()?;
        Some((major, minor, patch))
    };
    let (Some((req_maj, req_min, req_pat)), Some((cur_maj, cur_min, cur_pat))) =
        (parse(required), parse(current))
    else {
        return required.trim() == current.trim();
    };
    if req_maj == 0 {
        cur_maj == 0 && cur_min == req_min && cur_pat >= req_pat
    } else {
        cur_maj == req_maj && (cur_min, cur_pat) >= (req_min, req_pat)
    }
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

/// Run a plugin callback inside a panic boundary so a faulty plugin returns an
/// error rather than taking down the server process (SPEC §9.5).
pub fn run_isolated<R>(
    slug: &str,
    phase: &'static str,
    f: impl FnOnce() -> R,
) -> Result<R, PluginError> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|payload| PluginError::Panicked {
        slug: slug.to_owned(),
        phase,
        message: panic_message(payload),
    })
}

/// Immutable-at-serve registry of compiled-in plugins.
pub struct PluginRegistry<C> {
    plugins: Vec<(PluginMeta, Arc<dyn Plugin<C>>)>,
    by_slug: HashMap<String, usize>,
    by_file: HashMap<String, usize>,
}

impl<C> Default for PluginRegistry<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C> PluginRegistry<C> {
    pub fn new() -> Self {
        Self {
            plugins: Vec::new(),
            by_slug: HashMap::new(),
            by_file: HashMap::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    /// Register a compiled-in plugin, rejecting duplicate slugs/files and
    /// incompatible `wprs-sdk` version pins (SPEC §9.5).
    pub fn register(&mut self, plugin: Arc<dyn Plugin<C>>) -> Result<(), PluginError> {
        let meta = plugin.meta();
        if !is_sdk_compatible(&meta.sdk_version, SDK_VERSION) {
            return Err(PluginError::IncompatibleSdk {
                slug: meta.slug,
                required: meta.sdk_version,
                current: SDK_VERSION.to_owned(),
            });
        }
        if self.by_slug.contains_key(&meta.slug) {
            return Err(PluginError::DuplicateSlug(meta.slug));
        }
        if self.by_file.contains_key(&meta.file) {
            return Err(PluginError::DuplicateFile(meta.file));
        }
        let idx = self.plugins.len();
        self.by_slug.insert(meta.slug.clone(), idx);
        self.by_file.insert(meta.file.clone(), idx);
        self.plugins.push((meta, plugin));
        Ok(())
    }

    /// Return metadata for all registered plugins in registration order.
    pub fn list(&self) -> Vec<PluginMeta> {
        self.plugins.iter().map(|(meta, _)| meta.clone()).collect()
    }

    /// Look up a plugin by its WordPress plugin file (`"slug/slug.php"`) or slug (`"slug"`).
    pub fn get(&self, file_or_slug: &str) -> Option<&Arc<dyn Plugin<C>>> {
        let idx = self
            .by_file
            .get(file_or_slug)
            .or_else(|| self.by_slug.get(file_or_slug))?;
        Some(&self.plugins[*idx].1)
    }

    /// Look up plugin metadata by file or slug.
    pub fn meta(&self, file_or_slug: &str) -> Option<&PluginMeta> {
        let idx = self
            .by_file
            .get(file_or_slug)
            .or_else(|| self.by_slug.get(file_or_slug))?;
        Some(&self.plugins[*idx].0)
    }

    /// Invoke a plugin's activation hook inside a panic boundary.
    pub fn activate(&self, file_or_slug: &str, cx: &mut C) -> Result<(), PluginError> {
        let idx = self
            .by_file
            .get(file_or_slug)
            .or_else(|| self.by_slug.get(file_or_slug))
            .copied()
            .ok_or_else(|| PluginError::NotFound(file_or_slug.to_owned()))?;
        let (meta, plugin) = &self.plugins[idx];
        run_isolated(&meta.slug, "activate", || plugin.activate(cx))
    }

    /// Invoke a plugin's deactivation hook inside a panic boundary.
    pub fn deactivate(&self, file_or_slug: &str, cx: &mut C) -> Result<(), PluginError> {
        let idx = self
            .by_file
            .get(file_or_slug)
            .or_else(|| self.by_slug.get(file_or_slug))
            .copied()
            .ok_or_else(|| PluginError::NotFound(file_or_slug.to_owned()))?;
        let (meta, plugin) = &self.plugins[idx];
        run_isolated(&meta.slug, "deactivate", || plugin.deactivate(cx))
    }

    /// Invoke a plugin's uninstall hook inside a panic boundary.
    pub fn uninstall(&self, file_or_slug: &str, cx: &mut C) -> Result<(), PluginError> {
        let idx = self
            .by_file
            .get(file_or_slug)
            .or_else(|| self.by_slug.get(file_or_slug))
            .copied()
            .ok_or_else(|| PluginError::NotFound(file_or_slug.to_owned()))?;
        let (meta, plugin) = &self.plugins[idx];
        run_isolated(&meta.slug, "uninstall", || plugin.uninstall(cx))
    }

    /// Load all active plugins in `active_files` order. Any plugin panic is
    /// caught and returned in the error list without aborting subsequent plugins.
    pub fn load_active(&self, active_files: &[String], cx: &mut C) -> Vec<PluginError> {
        let mut errors = Vec::new();
        for file in active_files {
            let Some(&idx) = self.by_file.get(file).or_else(|| self.by_slug.get(file)) else {
                continue;
            };
            let (meta, plugin) = &self.plugins[idx];
            if let Err(err) = run_isolated(&meta.slug, "load", || plugin.load(cx)) {
                errors.push(err);
            }
        }
        errors
    }
}
