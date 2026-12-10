//! Process-wide cached `.mo` catalog and `WpLocale` loader.
//!
//! Each `.mo` file is parsed once per `(path, modified_time)` and shared across
//! worker threads via `Arc`, avoiding repeated disk I/O per request.

use crate::locale::WpLocale;
use crate::mo::MoCatalog;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::SystemTime;

/// Bundle of a parsed `.mo` catalog and its derived `WP_Locale` calendar/RTL data.
#[derive(Debug)]
pub struct LoadedLocale {
    pub locale: String,
    pub catalog: Arc<MoCatalog>,
    pub wp_locale: Arc<WpLocale>,
}

impl LoadedLocale {
    pub fn english() -> Arc<Self> {
        static EN: OnceLock<Arc<LoadedLocale>> = OnceLock::new();
        Arc::clone(EN.get_or_init(|| {
            let catalog = Arc::new(MoCatalog::default());
            let wp_locale = Arc::new(WpLocale::from_catalog(&catalog));
            Arc::new(LoadedLocale {
                locale: "en_US".to_owned(),
                catalog,
                wp_locale,
            })
        }))
    }
}

struct CachedEntry {
    mtime: Option<SystemTime>,
    loaded: Arc<LoadedLocale>,
}

struct AdminCachedEntry {
    default_mtime: Option<SystemTime>,
    admin_mtime: Option<SystemTime>,
    loaded: Arc<LoadedLocale>,
}

fn cache() -> &'static RwLock<HashMap<PathBuf, CachedEntry>> {
    static CACHE: OnceLock<RwLock<HashMap<PathBuf, CachedEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn admin_cache() -> &'static RwLock<HashMap<PathBuf, AdminCachedEntry>> {
    static ADMIN_CACHE: OnceLock<RwLock<HashMap<PathBuf, AdminCachedEntry>>> = OnceLock::new();
    ADMIN_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

const MAX_LOCALE_CACHE_ENTRIES: usize = 256;

fn is_valid_locale_code(locale: &str) -> bool {
    !locale.is_empty()
        && locale.len() <= 32
        && locale
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Load and cache the merged `wp-admin` textdomain (`{locale}.mo` + `admin-{locale}.mo`).
///
/// Matches WordPress `load_default_textdomain()` when `is_admin()` is true:
/// `{locale}.mo` is checked first and `admin-{locale}.mo` fills in all
/// admin-only translations. For empty locale or `"en_US"`, returns the static
/// English locale without disk I/O.
pub fn load_admin_locale(lang_dir: Option<&Path>, locale: &str) -> Arc<LoadedLocale> {
    let locale = locale.trim();
    if locale.is_empty() || locale == "en_US" || !is_valid_locale_code(locale) {
        return LoadedLocale::english();
    }
    let Some(dir) = lang_dir else {
        return fallback_locale(locale);
    };
    let default_path = dir.join(format!("{locale}.mo"));
    let admin_path = dir.join(format!("admin-{locale}.mo"));
    let default_mtime = std::fs::metadata(&default_path)
        .and_then(|m| m.modified())
        .ok();
    let admin_mtime = std::fs::metadata(&admin_path)
        .and_then(|m| m.modified())
        .ok();
    if default_mtime.is_none() && admin_mtime.is_none() {
        return fallback_locale(locale);
    }

    if let Ok(guard) = admin_cache().read()
        && let Some(entry) = guard.get(&admin_path)
        && entry.default_mtime == default_mtime
        && entry.admin_mtime == admin_mtime
    {
        return Arc::clone(&entry.loaded);
    }

    let mut catalog = MoCatalog::from_file(&default_path).unwrap_or_default();
    if let Ok(admin_cat) = MoCatalog::from_file(&admin_path) {
        catalog.merge_fallback(admin_cat);
    }
    let catalog = Arc::new(catalog);
    let wp_locale = Arc::new(WpLocale::from_catalog(&catalog));
    let loaded = Arc::new(LoadedLocale {
        locale: locale.to_owned(),
        catalog,
        wp_locale,
    });

    if let Ok(mut guard) = admin_cache().write() {
        if guard.len() >= MAX_LOCALE_CACHE_ENTRIES && !guard.contains_key(&admin_path) {
            guard.clear();
        }
        guard.insert(
            admin_path,
            AdminCachedEntry {
                default_mtime,
                admin_mtime,
                loaded: Arc::clone(&loaded),
            },
        );
    }
    loaded
}

/// Load and cache `{lang_dir}/{locale}.mo` for the default textdomain.
///
/// For empty locale or `"en_US"`, returns the static English locale without disk I/O.
/// If the `.mo` file does not exist or fails to parse, falls back to English catalog
/// strings while preserving the requested locale code.
pub fn load_default_locale(lang_dir: Option<&Path>, locale: &str) -> Arc<LoadedLocale> {
    let locale = locale.trim();
    if locale.is_empty() || locale == "en_US" || !is_valid_locale_code(locale) {
        return LoadedLocale::english();
    }
    let Some(dir) = lang_dir else {
        return fallback_locale(locale);
    };
    let path = dir.join(format!("{locale}.mo"));
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    if mtime.is_none() {
        return fallback_locale(locale);
    }

    if let Ok(guard) = cache().read()
        && let Some(entry) = guard.get(&path)
        && entry.mtime == mtime
    {
        return Arc::clone(&entry.loaded);
    }

    let loaded = match MoCatalog::from_file(&path) {
        Ok(catalog) => {
            let catalog = Arc::new(catalog);
            let wp_locale = Arc::new(WpLocale::from_catalog(&catalog));
            Arc::new(LoadedLocale {
                locale: locale.to_owned(),
                catalog,
                wp_locale,
            })
        }
        Err(_) => fallback_locale(locale),
    };

    if let Ok(mut guard) = cache().write() {
        if guard.len() >= MAX_LOCALE_CACHE_ENTRIES && !guard.contains_key(&path) {
            guard.clear();
        }
        guard.insert(
            path,
            CachedEntry {
                mtime,
                loaded: Arc::clone(&loaded),
            },
        );
    }
    loaded
}

fn fallback_locale(locale: &str) -> Arc<LoadedLocale> {
    let catalog = Arc::new(MoCatalog::default());
    let wp_locale = Arc::new(WpLocale::from_catalog(&catalog));
    Arc::new(LoadedLocale {
        locale: locale.to_owned(),
        catalog,
        wp_locale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_locale_names_are_rejected_and_not_cached() {
        let loaded = load_default_locale(Some(Path::new("/tmp")), "../../etc/passwd");
        assert_eq!(loaded.locale, "en_US");
        let missing = load_default_locale(Some(Path::new("/tmp")), "zz_ZZ_nonexistent");
        assert_eq!(missing.locale, "zz_ZZ_nonexistent");
        assert!(cache().read().map(|g| g.is_empty()).unwrap_or(true));
    }
}
