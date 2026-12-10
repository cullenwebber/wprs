//! Declarative manifests (`theme.toml` and `plugin.toml`) and filesystem
//! discovery for drop-in WPRS themes and plugins.
//!
//! Simple and medium themes can run entirely from `theme.toml` + `views/*.html`
//! (or block templates) + `acf-json/` with zero WASM overhead. Heavy themes and
//! custom plugins add an optional `theme.wasm` or `plugin.wasm` binary in the
//! same directory.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Security and capability permissions granted to a drop-in extension.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtensionPermissions {
    /// Allow creating and querying custom SQL tables via `db.execute` / `db.query`.
    pub sql: bool,
    /// Allow outbound HTTPS requests only to these exact hostnames (e.g.
    /// `["api.ewaypayments.com", "ai-gateway.vercel.sh"]`).
    pub http_hosts: Vec<String>,
    /// Allow sending emails via `mail.send` (`wp_mail`).
    pub mail: bool,
    /// Allow calling Commerce APIs and registering product types / gateways.
    pub commerce: bool,
    /// Allow calling SCF (`get_field` / `update_field`) APIs.
    pub scf: bool,
    /// Allow optimizing / converting uploaded media images under `wp-content/uploads/`.
    pub media: bool,
    /// Allow reading/creating/updating users, user meta, and WordPress roles.
    pub users: bool,
    /// Allow reading/writing/deleting arbitrary WordPress options, transients,
    /// and object-cache groups (without this, extensions may only access keys
    /// prefixed with `<slug>_`).
    pub options: bool,
    /// Allow injecting raw HTML into wp-admin (`add_admin_head`,
    /// `add_admin_notice`, admin pages, and meta boxes).
    pub admin_html: bool,
    /// Optional per-call Wasmtime fuel budget override (capped by runtime max).
    pub max_fuel: Option<u64>,
    /// Optional linear memory limit in MiB (default 32 MiB, max 128 MiB).
    pub max_memory_mb: Option<u32>,
}

/// Declarative Custom Post Type registration (`[[post_types]]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PostTypeSpec {
    pub slug: String,
    pub label: String,
    pub singular_label: Option<String>,
    pub public: bool,
    pub show_in_rest: bool,
    pub has_archive: bool,
    pub hierarchical: bool,
    pub menu_icon: Option<String>,
    pub rewrite_slug: Option<String>,
    pub supports: Vec<String>,
    pub taxonomies: Vec<String>,
}

impl Default for PostTypeSpec {
    fn default() -> Self {
        Self {
            slug: String::new(),
            label: String::new(),
            singular_label: None,
            public: true,
            show_in_rest: true,
            has_archive: true,
            hierarchical: false,
            menu_icon: None,
            rewrite_slug: None,
            supports: vec!["title".into(), "editor".into(), "thumbnail".into()],
            taxonomies: Vec::new(),
        }
    }
}

/// Declarative Taxonomy registration (`[[taxonomies]]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaxonomySpec {
    pub slug: String,
    pub label: String,
    pub singular_label: Option<String>,
    pub object_types: Vec<String>,
    pub public: bool,
    pub hierarchical: bool,
    pub show_in_rest: bool,
    pub rewrite_slug: Option<String>,
}

impl Default for TaxonomySpec {
    fn default() -> Self {
        Self {
            slug: String::new(),
            label: String::new(),
            singular_label: None,
            object_types: vec!["post".into()],
            public: true,
            hierarchical: true,
            show_in_rest: true,
            rewrite_slug: None,
        }
    }
}

/// Declarative image size registration (`[[image_sizes]]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageSizeSpec {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub crop: bool,
}

/// Where a declarative script or stylesheet should be enqueued.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetScope {
    #[default]
    Frontend,
    Admin,
    Both,
}

/// Declarative script or style enqueue (`[[scripts]]` / `[[styles]]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AssetSpec {
    pub handle: String,
    /// Path relative to the theme or plugin directory (e.g. `"assets/app.js"`).
    pub src: String,
    pub deps: Vec<String>,
    pub version: Option<String>,
    pub in_footer: bool,
    pub defer: bool,
    pub module: bool,
    pub media: String,
    pub scope: AssetScope,
    /// Optional admin screen/page filter (e.g. `"motion-academy"`).
    pub admin_pages: Vec<String>,
}

impl Default for AssetSpec {
    fn default() -> Self {
        Self {
            handle: String::new(),
            src: String::new(),
            deps: Vec::new(),
            version: None,
            in_footer: true,
            defer: false,
            module: false,
            media: "all".into(),
            scope: AssetScope::Frontend,
            admin_pages: Vec::new(),
        }
    }
}

/// Optional build configuration for `wprs ext build` and `wprs ext watch`.
///
/// Enables any language toolchain (Rust, Go, TinyGo, C/C++, Zig, AssemblyScript,
/// TypeScript/JS, Python, Swift, etc.) to compile into `plugin.wasm` / `theme.wasm`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildSpec {
    /// Optional language identifier (`rust`, `go`, `tinygo`, `c`, `zig`, `assemblyscript`, ...).
    pub lang: Option<String>,
    /// Custom shell command executed in the extension directory to produce `plugin.wasm` / `theme.wasm`.
    pub command: Option<String>,
}

/// Declarative `theme.toml` manifest inside `wp-content/themes/<slug>/`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeManifest {
    pub name: String,
    pub slug: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub author_uri: String,
    pub theme_uri: String,
    pub text_domain: String,
    pub parent: Option<String>,
    pub requires_wprs: Option<String>,
    pub requires_plugins: Vec<String>,
    /// Directory containing MiniJinja `.html`/`.jinja` templates (default `"views"`).
    pub views_dir: Option<String>,
    /// Optional path to compiled WASM logic relative to theme root (default `"theme.wasm"`).
    pub wasm: Option<String>,
    /// Optional script entrypoint (e.g. `"theme.php"`) when `wasm` is a WASI Command
    /// interpreter such as `php-cgi-8.2.6-slim.wasm`.
    pub entry: Option<String>,
    /// Directory containing `acf-json` field groups (default `"acf-json"`).
    pub acf_json_dir: Option<String>,
    /// Theme feature supports (e.g. `["title-tag", "post-thumbnails", "woocommerce"]`).
    pub supports: Vec<String>,
    /// Navigation menu locations: `slug -> Display Name`.
    pub menus: BTreeMap<String, String>,
    /// Named page template mappings: `template-slug -> "views/template-foo.html"`.
    pub templates: BTreeMap<String, String>,
    pub post_types: Vec<PostTypeSpec>,
    pub taxonomies: Vec<TaxonomySpec>,
    pub image_sizes: Vec<ImageSizeSpec>,
    pub scripts: Vec<AssetSpec>,
    pub styles: Vec<AssetSpec>,
    pub permissions: ExtensionPermissions,
    pub build: Option<BuildSpec>,
}

/// Declarative `plugin.toml` manifest inside `wp-content/plugins/<slug>/`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginManifest {
    pub name: String,
    pub slug: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub author_uri: String,
    pub plugin_uri: String,
    pub text_domain: String,
    pub requires_wprs: Option<String>,
    pub requires_plugins: Vec<String>,
    /// Relative path to MiniJinja templates directory (default `"views"`).
    pub views_dir: Option<String>,
    /// Relative path to WASM module (default `"plugin.wasm"`).
    pub wasm: Option<String>,
    /// Optional script entrypoint (e.g. `"plugin.php"`) when `wasm` is a WASI Command
    /// interpreter such as `php-cgi-8.2.6-slim.wasm`.
    pub entry: Option<String>,
    /// Optional `acf-json` directory (default `"acf-json"`).
    pub acf_json_dir: Option<String>,
    pub post_types: Vec<PostTypeSpec>,
    pub taxonomies: Vec<TaxonomySpec>,
    pub scripts: Vec<AssetSpec>,
    pub styles: Vec<AssetSpec>,
    pub permissions: ExtensionPermissions,
    pub build: Option<BuildSpec>,
}

/// A discovered drop-in theme under `wp-content/themes/<slug>/`.
#[derive(Debug, Clone)]
pub struct DiscoveredDropInTheme {
    pub slug: String,
    pub root: PathBuf,
    pub manifest: ThemeManifest,
    pub views_dir: Option<PathBuf>,
    pub wasm_path: Option<PathBuf>,
    pub acf_json_dir: Option<PathBuf>,
}

/// A discovered drop-in plugin under `wp-content/plugins/<slug>/`.
#[derive(Debug, Clone)]
pub struct DiscoveredDropInPlugin {
    pub slug: String,
    /// WordPress plugin file identifier (`<slug>/<slug>.php` or `<slug>/plugin.toml`).
    pub file: String,
    pub root: PathBuf,
    pub manifest: PluginManifest,
    pub views_dir: Option<PathBuf>,
    pub wasm_path: Option<PathBuf>,
    pub acf_json_dir: Option<PathBuf>,
}

/// Validate a slug or relative path inside an extension directory (rejecting traversal).
pub fn safe_rel_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    if rel.contains('\0') {
        return Err("null byte in path not allowed".to_owned());
    }
    let candidate = Path::new(rel);
    if candidate.is_absolute() {
        return Err(format!("absolute path not allowed: {rel}"));
    }
    for comp in candidate.components() {
        match comp {
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => {
                return Err(format!("path traversal not allowed: {rel}"));
            }
            _ => {}
        }
    }
    let joined = root.join(candidate);
    // Reject symlinks or canonical paths escaping the extension root.
    if let Ok(meta) = fs::symlink_metadata(&joined) {
        if meta.file_type().is_symlink() {
            return Err(format!("symlink path not allowed: {rel}"));
        }
        if let (Ok(canon_root), Ok(canon_target)) =
            (fs::canonicalize(root), fs::canonicalize(&joined))
            && !canon_target.starts_with(&canon_root)
        {
            return Err(format!("path escapes extension root: {rel}"));
        }
    }
    Ok(joined)
}

/// Parse a `theme.toml` file and fill sensible defaults from the directory name & `style.css`.
pub fn load_theme_manifest(
    dir: &Path,
    slug: &str,
) -> Result<Option<DiscoveredDropInTheme>, String> {
    let manifest_path = dir.join("theme.toml");
    let default_views = dir.join("views");
    let default_wasm = dir.join("theme.wasm");

    let mut manifest = if manifest_path.is_file() {
        let raw = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("read {}: {e}", manifest_path.display()))?;
        toml::from_str::<ThemeManifest>(&raw)
            .map_err(|e| format!("parse {}: {e}", manifest_path.display()))?
    } else if default_views.is_dir() || default_wasm.is_file() {
        ThemeManifest::default()
    } else {
        return Ok(None);
    };

    // Fill fallback metadata from `style.css` headers when omitted in `theme.toml`.
    if let Ok(css) = fs::read_to_string(dir.join("style.css")) {
        let headers = parse_style_css_headers(&css);
        if manifest.name.is_empty()
            && let Some(v) = headers.get("theme name")
        {
            manifest.name = v.clone();
        }
        if manifest.version.is_empty()
            && let Some(v) = headers.get("version")
        {
            manifest.version = v.clone();
        }
        if manifest.description.is_empty()
            && let Some(v) = headers.get("description")
        {
            manifest.description = v.clone();
        }
        if manifest.author.is_empty()
            && let Some(v) = headers.get("author")
        {
            manifest.author = v.clone();
        }
        if manifest.text_domain.is_empty()
            && let Some(v) = headers.get("text domain")
        {
            manifest.text_domain = v.clone();
        }
    }

    if manifest.slug.is_empty() {
        manifest.slug = slug.to_owned();
    }
    if manifest.name.is_empty() {
        manifest.name = slug.to_owned();
    }
    if manifest.version.is_empty() {
        manifest.version = "1.0.0".to_owned();
    }
    if manifest.text_domain.is_empty() {
        manifest.text_domain = manifest.slug.clone();
    }

    let views_rel = manifest.views_dir.as_deref().unwrap_or("views");
    let views_candidate = safe_rel_path(dir, views_rel)?;
    let views_dir = views_candidate.is_dir().then_some(views_candidate);

    let wasm_rel = manifest.wasm.as_deref().unwrap_or("theme.wasm");
    let wasm_candidate = safe_rel_path(dir, wasm_rel)?;
    let wasm_path = wasm_candidate.is_file().then_some(wasm_candidate);

    let acf_rel = manifest.acf_json_dir.as_deref().unwrap_or("acf-json");
    let acf_candidate = safe_rel_path(dir, acf_rel)?;
    let acf_json_dir = acf_candidate.is_dir().then_some(acf_candidate);

    Ok(Some(DiscoveredDropInTheme {
        slug: manifest.slug.clone(),
        root: dir.to_path_buf(),
        manifest,
        views_dir,
        wasm_path,
        acf_json_dir,
    }))
}

/// Parse a `plugin.toml` file (or bare `plugin.wasm`) inside `wp-content/plugins/<slug>/`.
pub fn load_plugin_manifest(
    dir: &Path,
    slug: &str,
) -> Result<Option<DiscoveredDropInPlugin>, String> {
    let manifest_path = dir.join("plugin.toml");
    let default_wasm = dir.join("plugin.wasm");

    let mut manifest = if manifest_path.is_file() {
        let raw = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("read {}: {e}", manifest_path.display()))?;
        toml::from_str::<PluginManifest>(&raw)
            .map_err(|e| format!("parse {}: {e}", manifest_path.display()))?
    } else if default_wasm.is_file() {
        PluginManifest::default()
    } else {
        return Ok(None);
    };

    if manifest.slug.is_empty() {
        manifest.slug = slug.to_owned();
    }
    if manifest.name.is_empty() {
        manifest.name = slug.to_owned();
    }
    if manifest.version.is_empty() {
        manifest.version = "1.0.0".to_owned();
    }
    if manifest.text_domain.is_empty() {
        manifest.text_domain = manifest.slug.clone();
    }

    let views_rel = manifest.views_dir.as_deref().unwrap_or("views");
    let views_candidate = safe_rel_path(dir, views_rel)?;
    let views_dir = views_candidate.is_dir().then_some(views_candidate);

    let wasm_rel = manifest.wasm.as_deref().unwrap_or("plugin.wasm");
    let wasm_candidate = safe_rel_path(dir, wasm_rel)?;
    let wasm_path = wasm_candidate.is_file().then_some(wasm_candidate);

    let acf_rel = manifest.acf_json_dir.as_deref().unwrap_or("acf-json");
    let acf_candidate = safe_rel_path(dir, acf_rel)?;
    let acf_json_dir = acf_candidate.is_dir().then_some(acf_candidate);

    let file = format!("{}/{}.php", manifest.slug, manifest.slug);

    Ok(Some(DiscoveredDropInPlugin {
        slug: manifest.slug.clone(),
        file,
        root: dir.to_path_buf(),
        manifest,
        views_dir,
        wasm_path,
        acf_json_dir,
    }))
}

/// Scan `<install_root>/wp-content/themes/` for drop-in themes (`theme.toml`, `views/`, or `theme.wasm`).
pub fn discover_dropin_themes(install_root: &Path) -> Vec<DiscoveredDropInTheme> {
    let themes_dir = install_root.join("wp-content").join("themes");
    let Ok(entries) = fs::read_dir(&themes_dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let p = e.path();
            if !p.is_dir() {
                return None;
            }
            let slug = e.file_name().to_str()?.to_owned();
            if slug.starts_with('.') {
                return None;
            }
            Some((slug, p))
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = Vec::new();
    for (slug, dir) in dirs {
        match load_theme_manifest(&dir, &slug) {
            Ok(Some(theme)) => out.push(theme),
            Ok(None) => {}
            Err(err) => tracing::warn!(theme = %slug, %err, "skipping invalid drop-in theme"),
        }
    }
    out
}

/// Scan `<install_root>/wp-content/plugins/` for drop-in plugins (`plugin.toml` or `plugin.wasm`).
pub fn discover_dropin_plugins(install_root: &Path) -> Vec<DiscoveredDropInPlugin> {
    let plugins_dir = install_root.join("wp-content").join("plugins");
    let Ok(entries) = fs::read_dir(&plugins_dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let p = e.path();
            if !p.is_dir() {
                return None;
            }
            let slug = e.file_name().to_str()?.to_owned();
            if slug.starts_with('.') {
                return None;
            }
            Some((slug, p))
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = Vec::new();
    for (slug, dir) in dirs {
        match load_plugin_manifest(&dir, &slug) {
            Ok(Some(plugin)) => out.push(plugin),
            Ok(None) => {}
            Err(err) => tracing::warn!(plugin = %slug, %err, "skipping invalid drop-in plugin"),
        }
    }
    out
}

fn parse_style_css_headers(text: &str) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    let end = text.floor_char_boundary(text.len().min(8192));
    for line in text[..end].lines() {
        let trimmed = line
            .trim()
            .trim_start_matches("/*")
            .trim_start_matches('*')
            .trim();
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().trim_end_matches("*/").trim().to_owned();
            if matches!(
                key.as_str(),
                "theme name" | "version" | "description" | "author" | "text domain"
            ) {
                headers.insert(key, val);
            }
        }
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wfac_style_theme_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let theme_dir = dir.path().join("wp-content/themes/startdigital");
        fs::create_dir_all(theme_dir.join("views")).unwrap();
        fs::create_dir_all(theme_dir.join("acf-json")).unwrap();
        fs::write(
            theme_dir.join("theme.toml"),
            r#"
name = "WFAC StartDigital"
version = "2.4.0"
supports = ["title-tag", "post-thumbnails", "woocommerce"]

[menus]
primary = "Primary Navigation"
footer = "Footer Links"

[[post_types]]
slug = "tutor"
label = "Tutors"
has_archive = true

[[taxonomies]]
slug = "tutor_category"
label = "Tutor Categories"
object_types = ["tutor", "product"]

[[styles]]
handle = "wfac-main"
src = "css/main.css"

[[scripts]]
handle = "wfac-checkout"
src = "js/checkout.js"
defer = true

[permissions]
commerce = true
scf = true
mail = true
http_hosts = ["api.ewaypayments.com"]
"#,
        )
        .unwrap();

        let themes = discover_dropin_themes(dir.path());
        assert_eq!(themes.len(), 1);
        let t = &themes[0];
        assert_eq!(t.slug, "startdigital");
        assert_eq!(t.manifest.name, "WFAC StartDigital");
        assert_eq!(t.manifest.post_types.len(), 1);
        assert_eq!(t.manifest.taxonomies[0].slug, "tutor_category");
        assert_eq!(
            t.manifest.permissions.http_hosts,
            vec!["api.ewaypayments.com"]
        );
        assert!(t.views_dir.is_some());
        assert!(t.acf_json_dir.is_some());
    }

    #[test]
    fn parses_motion_chat_plugin_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("wp-content/plugins/motion-chat");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(plugin_dir.join("plugin.wasm"), b"\0asm\x01\0\0\0").unwrap();
        fs::write(
            plugin_dir.join("plugin.toml"),
            r#"
name = "Motion Assistant"
version = "1.2.0"
description = "AI chat plugin"
requires_plugins = ["motion-academy", "wprs-commerce"]

[[post_types]]
slug = "motion_faq"
label = "FAQs"
public = false
show_in_rest = true

[permissions]
sql = true
commerce = true
http_hosts = ["ai-gateway.vercel.sh"]
"#,
        )
        .unwrap();

        let plugins = discover_dropin_plugins(dir.path());
        assert_eq!(plugins.len(), 1);
        let p = &plugins[0];
        assert_eq!(p.slug, "motion-chat");
        assert_eq!(p.file, "motion-chat/motion-chat.php");
        assert!(p.wasm_path.is_some());
        assert!(p.manifest.permissions.sql);
    }

    #[test]
    fn rejects_path_traversal() {
        let root = Path::new("/tmp/theme");
        assert!(safe_rel_path(root, "../etc/passwd").is_err());
        assert!(safe_rel_path(root, "/etc/passwd").is_err());
        assert!(safe_rel_path(root, "views/single.html").is_ok());
    }
}
