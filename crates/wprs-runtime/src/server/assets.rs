//! Disk-backed public assets (SPEC §4.3) with a bounded, concurrent in-memory
//! zero-copy cache (`AssetCache`) for single assets and combined
//! `load-scripts.php` / `load-styles.php` bundles. Only public file types
//! within the shipped asset directories and uploads are eligible; sources stay
//! private.

use axum::{
    body::Body,
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::Response,
};
use bytes::Bytes;
use flate2::Compression;
use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wprs_cache::page_cache::{
    AcceptedEncodings, ContentEncoding, brotli_compress_bytes, compute_etag, gzip_compress_bytes,
    if_none_match_matches,
};

/// Fast Brotli quality for static assets and combined bundles (cached in memory).
const ASSET_BROTLI_QUALITY: u32 = 4;
/// Fast Gzip level for static assets and combined bundles (cached in memory).
const ASSET_GZIP_LEVEL: u32 = 4;

const ASSET_SHARDS: usize = 16;
const ASSET_SHARD_MASK: usize = ASSET_SHARDS - 1;
/// Maximum size of a single asset stored in memory (4 MiB). Larger files are
/// still served directly from disk without evicting cached hot assets.
const MAX_CACHED_FILE_BYTES: usize = 4 * 1024 * 1024;
/// Default maximum single-file entries in [`AssetCache`].
const DEFAULT_MAX_FILE_ENTRIES: usize = 2048;
/// Default maximum combined `load-scripts.php` / `load-styles.php` entries.
const DEFAULT_MAX_COMBINED_ENTRIES: usize = 512;
/// Default memory budget across cached single files + combined bundles (64 MiB).
const DEFAULT_MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
/// Re-verify bundled file `(mtime, len)` stamps on combined endpoints after 1s.
const COMBINED_REVALIDATE_INTERVAL: Duration = Duration::from_secs(1);

fn mime(extension: &str) -> Option<&'static str> {
    Some(match extension {
        "js" => "application/javascript",
        "css" => "text/css; charset=UTF-8",
        "json" | "map" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/vnd.microsoft.icon",
        "svg" => "image/svg+xml",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "webm" => "video/webm",
        "pdf" => "application/pdf",
        "txt" => "text/plain; charset=UTF-8",
        "vtt" => "text/vtt; charset=UTF-8",
        _ => return None,
    })
}

fn is_compressible_extension(extension: &str) -> bool {
    matches!(
        extension,
        "js" | "css" | "json" | "map" | "svg" | "txt" | "vtt"
    )
}

fn monotonic_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn decode_cow(path: &str) -> Option<Cow<'_, str>> {
    if !path.as_bytes().contains(&b'%') {
        return Some(Cow::Borrowed(path));
    }
    decode(path).map(Cow::Owned)
}

/// `/wp-content/plugins/<upstream-slug>/...` for a compiled-in plugin that
/// declares that upstream folder name, as the path of its own folder.
fn plugin_alias_path(path: &str) -> Option<String> {
    alias_path_with(path, crate::plugin_folder_for_alias)
}

fn alias_path_with(path: &str, folder_for: impl Fn(&str) -> Option<String>) -> Option<String> {
    let rest = path.strip_prefix("/wp-content/plugins/")?;
    let (segment, tail) = rest.split_once('/')?;
    let folder = folder_for(segment)?;
    Some(format!("/wp-content/plugins/{folder}/{tail}"))
}

fn decode(path: &str) -> Option<String> {
    if !path.as_bytes().contains(&b'%') {
        return Some(path.to_owned());
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut input = path.as_bytes().iter().copied();
    while let Some(byte) = input.next() {
        if byte == b'%' {
            let high = (input.next()? as char).to_digit(16)?;
            let low = (input.next()? as char).to_digit(16)?;
            bytes.push((high * 16 + low) as u8);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

fn namespace(path: &str) -> bool {
    path.starts_with("/wp-includes/")
        || path.starts_with("/wp-content/")
        || ["/wp-admin/js/", "/wp-admin/css/", "/wp-admin/images/"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
}

/// Fast prefix check used on the Tokio async edge to decide whether a request
/// URI could be served by the static asset or `load-scripts`/`load-styles` layer.
#[inline]
pub fn is_asset_candidate(raw_path: &str) -> bool {
    raw_path.starts_with("/wp-includes/")
        || raw_path.starts_with("/wp-content/")
        || raw_path.starts_with("/wp-admin/js/")
        || raw_path.starts_with("/wp-admin/css/")
        || raw_path.starts_with("/wp-admin/images/")
        || raw_path == "/wp-admin/load-scripts.php"
        || raw_path == "/wp-admin/load-styles.php"
}

/// Allow public web assets for any theme or plugin under
/// `/wp-content/themes/<slug>/...` or `/wp-content/plugins/<slug>/...`, while
/// keeping Rust source code, manifests, PHP descriptors, theme/block JSON
/// configs, and local ACF/WPRS-CF JSON sync directories strictly private.
fn is_public_extension_asset(rest: &str) -> bool {
    let Some((slug, rel)) = rest.split_once('/') else {
        return false;
    };
    if slug.is_empty() || rel.is_empty() {
        return false;
    }
    let segments: Vec<&str> = rel.split('/').collect();
    let in_assets = segments.first().copied() == Some("assets");
    if segments.iter().any(|seg| {
        seg.is_empty()
            || seg.starts_with('.')
            || (!in_assets
                && matches!(
                    *seg,
                    "src"
                        | "target"
                        | "tests"
                        | "benches"
                        | "examples"
                        | "wprs-cf-json"
                        | "acf-json"
                        | "templates"
                        | "parts"
                        | "patterns"
                        | "styles"
                        | "views"
                ))
    }) {
        return false;
    }
    let filename = segments.last().copied().unwrap_or_default();
    let lower = filename.to_ascii_lowercase();
    // Never expose package/theme metadata or documentation files at the extension root.
    !(segments.len() == 1
        && matches!(
            lower.as_str(),
            "theme.json"
                | "block.json"
                | "package.json"
                | "package-lock.json"
                | "composer.json"
                | "composer.lock"
                | "readme.txt"
                | "license.txt"
        ))
}

fn public(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    if [
        ".sqlite",
        ".sqlite3",
        ".sqlite-wal",
        ".sqlite-shm",
        ".db",
        ".db-wal",
        ".db-shm",
        ".toml",
        ".env",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
    {
        return false;
    }
    if [
        "/wp-includes/js/",
        "/wp-includes/css/",
        "/wp-includes/images/",
        "/wp-includes/fonts/",
        "/wp-includes/blocks/",
        "/wp-includes/build/pages/",
        "/wp-includes/build/routes/",
        "/wp-admin/js/",
        "/wp-admin/css/",
        "/wp-admin/images/",
        "/wp-content/uploads/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
    {
        return true;
    }
    if let Some(rest) = path.strip_prefix("/wp-content/themes/") {
        return is_public_extension_asset(rest);
    }
    if let Some(rest) = path.strip_prefix("/wp-content/plugins/") {
        return is_public_extension_asset(rest);
    }
    false
}

fn empty(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
    response
}

fn cached_expires_header() -> HeaderValue {
    static CACHE: RwLock<(u64, Option<HeaderValue>)> = RwLock::new((0, None));
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if let Ok(guard) = CACHE.read()
        && guard.0 == now_secs
        && let Some(val) = &guard.1
    {
        return val.clone();
    }
    let expires = UNIX_EPOCH + Duration::from_secs(now_secs + 31_536_000);
    let formatted: HeaderValue = httpdate::fmt_http_date(expires).parse().unwrap();
    if let Ok(mut guard) = CACHE.write() {
        *guard = (now_secs, Some(formatted.clone()));
    }
    formatted
}

fn is_immutable_asset_extension(extension: &str) -> bool {
    matches!(
        extension,
        "js" | "css"
            | "woff"
            | "woff2"
            | "ttf"
            | "otf"
            | "svg"
            | "webp"
            | "avif"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "ico"
    )
}

fn is_immutable_asset_path(path: &str, ext_lower: &str) -> bool {
    is_immutable_asset_extension(ext_lower)
        && (path.starts_with("/wp-includes/")
            || path.contains("/assets/client/")
            || path.contains("/assets/fonts/"))
}

type EncodedVariant = Option<(Bytes, HeaderValue)>;

#[derive(Clone)]
struct CachedFileEntry {
    mtime: Option<SystemTime>,
    len: u64,
    content_type: HeaderValue,
    content_length: HeaderValue,
    body: Bytes,
    compressible: bool,
    immutable_path: bool,
    gzip: Arc<OnceLock<EncodedVariant>>,
    brotli: Arc<OnceLock<EncodedVariant>>,
    etag: Arc<str>,
    etag_header: HeaderValue,
    validated_at_ms: Arc<AtomicU64>,
    seq: u64,
    byte_size: Arc<AtomicUsize>,
}

impl CachedFileEntry {
    fn get_or_init_gzip(&self, cache: Option<&AssetCache>) -> Option<&(Bytes, HeaderValue)> {
        if !self.compressible {
            return None;
        }
        self.gzip
            .get_or_init(|| {
                let gz = gzip_compress_bytes(&self.body, Compression::new(ASSET_GZIP_LEVEL))?;
                let len = gz.len();
                self.byte_size.fetch_add(len, Ordering::Relaxed);
                if let Some(c) = cache {
                    c.total_bytes.fetch_add(len, Ordering::Relaxed);
                }
                Some((gz, len.into()))
            })
            .as_ref()
    }

    fn get_or_init_brotli(&self, cache: Option<&AssetCache>) -> Option<&(Bytes, HeaderValue)> {
        if !self.compressible {
            return None;
        }
        self.brotli
            .get_or_init(|| {
                let br = brotli_compress_bytes(&self.body, ASSET_BROTLI_QUALITY)?;
                let len = br.len();
                self.byte_size.fetch_add(len, Ordering::Relaxed);
                if let Some(c) = cache {
                    c.total_bytes.fetch_add(len, Ordering::Relaxed);
                }
                Some((br, len.into()))
            })
            .as_ref()
    }
}

type FileStamp = (PathBuf, Option<SystemTime>, u64);

#[derive(Clone)]
struct CachedCombinedEntry {
    etag: Arc<str>,
    etag_header: HeaderValue,
    content_type: HeaderValue,
    body: Bytes,
    content_length: HeaderValue,
    gzip: Option<Bytes>,
    gzip_length: Option<HeaderValue>,
    brotli: Option<Bytes>,
    brotli_length: Option<HeaderValue>,
    file_stamps: Arc<Vec<FileStamp>>,
    validated_at: Instant,
    seq: u64,
    byte_size: usize,
}

#[repr(align(64))]
struct FileShard {
    entries: RwLock<HashMap<PathBuf, CachedFileEntry>>,
}

impl Default for FileShard {
    fn default() -> Self {
        Self {
            entries: RwLock::new(HashMap::new()),
        }
    }
}

type CombinedKey = (PathBuf, bool, String);

/// Bounded, concurrent in-memory cache for public static files and combined
/// `load-scripts.php` / `load-styles.php` bundles.
pub struct AssetCache {
    content_root: PathBuf,
    static_root: PathBuf,
    storage: Option<Arc<wprs_media::storage::UploadStorage>>,
    file_shards: [FileShard; ASSET_SHARDS],
    combined: RwLock<HashMap<CombinedKey, CachedCombinedEntry>>,
    revalidation_ttl_ms: u64,
    max_file_entries: usize,
    max_combined_entries: usize,
    max_total_bytes: usize,
    file_count: AtomicUsize,
    combined_count: AtomicUsize,
    total_bytes: AtomicUsize,
    evict_cursor: AtomicUsize,
    seq: AtomicU64,
}

fn shard_for_path(path: &Path) -> usize {
    struct Fnv(u64);
    impl Hasher for Fnv {
        fn finish(&self) -> u64 {
            let mut x = self.0;
            x ^= x >> 33;
            x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
            x ^= x >> 33;
            x
        }
        fn write(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.0 ^= u64::from(b);
                self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    let mut h = Fnv(0xcbf2_9ce4_8422_2325);
    path.hash(&mut h);
    (h.finish() as usize) & ASSET_SHARD_MASK
}

impl AssetCache {
    #[cfg(test)]
    pub fn new(root: &Path) -> Self {
        Self::with_revalidation(root, Duration::ZERO)
    }

    /// Construct an asset cache that skips redundant `lstat` syscalls on warm
    /// static file hits within `revalidation_ttl`. Pass `Duration::ZERO` in
    /// differential/parity harnesses where tests mutate files on disk directly.
    pub fn with_revalidation(root: &Path, revalidation_ttl: Duration) -> Self {
        let content_root =
            if root.join("wp-content").is_dir() || !root.join("assets/wp-content").is_dir() {
                root.to_path_buf()
            } else {
                root.join("assets")
            };
        let static_root = if !root.join("wp-includes/js").is_dir()
            && root.join("assets/wp-includes/js").is_dir()
        {
            root.join("assets")
        } else {
            root.to_path_buf()
        };
        Self {
            content_root,
            static_root,
            storage: None,
            file_shards: std::array::from_fn(|_| FileShard::default()),
            combined: RwLock::new(HashMap::new()),
            revalidation_ttl_ms: revalidation_ttl.as_millis() as u64,
            max_file_entries: DEFAULT_MAX_FILE_ENTRIES,
            max_combined_entries: DEFAULT_MAX_COMBINED_ENTRIES,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            file_count: AtomicUsize::new(0),
            combined_count: AtomicUsize::new(0),
            total_bytes: AtomicUsize::new(0),
            evict_cursor: AtomicUsize::new(0),
            seq: AtomicU64::new(0),
        }
    }

    pub fn with_storage(mut self, storage: Arc<wprs_media::storage::UploadStorage>) -> Self {
        if storage.is_remote() {
            self.storage = Some(storage);
        }
        self
    }

    #[inline]
    fn resolve_root_for(&self, path: &str) -> &Path {
        if path.starts_with("/wp-content/") {
            &self.content_root
        } else {
            &self.static_root
        }
    }

    #[inline]
    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
    }

    fn sub_bytes(&self, amount: usize) {
        if amount == 0 {
            return;
        }
        let _ = self
            .total_bytes
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_sub(amount))
            });
    }

    fn evict_files_if_needed(&self, incoming_bytes: usize) {
        if self.file_count.load(Ordering::Relaxed) < self.max_file_entries
            && self.total_bytes.load(Ordering::Relaxed) + incoming_bytes <= self.max_total_bytes
        {
            return;
        }
        let start = self.evict_cursor.fetch_add(1, Ordering::Relaxed) & ASSET_SHARD_MASK;
        for step in 0..(ASSET_SHARDS * 4) {
            if self.file_count.load(Ordering::Relaxed) == 0
                || (self.file_count.load(Ordering::Relaxed) < self.max_file_entries
                    && self.total_bytes.load(Ordering::Relaxed) + incoming_bytes
                        <= self.max_total_bytes)
            {
                return;
            }
            let idx = (start + step) & ASSET_SHARD_MASK;
            let mut guard = self.file_shards[idx]
                .entries
                .write()
                .expect("asset shard lock");
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, e)| e.seq)
                .map(|(k, _)| k.clone())
                && let Some(removed) = guard.remove(&oldest_key)
            {
                self.file_count.fetch_sub(1, Ordering::Relaxed);
                self.sub_bytes(removed.byte_size.load(Ordering::Relaxed));
            }
        }
    }

    fn evict_combined_if_needed(&self, incoming_bytes: usize) {
        let mut guard = self.combined.write().expect("combined asset lock");
        while !guard.is_empty()
            && (guard.len() >= self.max_combined_entries
                || self.total_bytes.load(Ordering::Relaxed) + incoming_bytes > self.max_total_bytes)
        {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, e)| e.seq)
                .map(|(k, _)| k.clone())
                && let Some(removed) = guard.remove(&oldest_key)
            {
                self.combined_count.fetch_sub(1, Ordering::Relaxed);
                self.sub_bytes(removed.byte_size);
            } else {
                break;
            }
        }
    }

    fn put_file(&self, key: PathBuf, entry: CachedFileEntry) {
        let new_bytes = entry.byte_size.load(Ordering::Relaxed);
        if new_bytes > MAX_CACHED_FILE_BYTES {
            return;
        }
        self.evict_files_if_needed(new_bytes);
        let shard = &self.file_shards[shard_for_path(&key)];
        let mut guard = shard.entries.write().expect("asset shard lock");
        if let Some(prev) = guard.insert(key, entry) {
            self.sub_bytes(prev.byte_size.load(Ordering::Relaxed));
        } else {
            self.file_count.fetch_add(1, Ordering::Relaxed);
        }
        self.total_bytes.fetch_add(new_bytes, Ordering::Relaxed);
    }

    fn remove_file(&self, key: &Path) {
        let shard = &self.file_shards[shard_for_path(key)];
        let mut guard = shard.entries.write().expect("asset shard lock");
        if let Some(removed) = guard.remove(key) {
            self.file_count.fetch_sub(1, Ordering::Relaxed);
            self.sub_bytes(removed.byte_size.load(Ordering::Relaxed));
        }
    }

    fn put_combined(&self, key: CombinedKey, entry: CachedCombinedEntry) {
        if entry.byte_size > MAX_CACHED_FILE_BYTES {
            return;
        }
        self.evict_combined_if_needed(entry.byte_size);
        let mut guard = self.combined.write().expect("combined asset lock");
        let new_bytes = entry.byte_size;
        if let Some(prev) = guard.insert(key, entry) {
            self.sub_bytes(prev.byte_size);
        } else {
            self.combined_count.fetch_add(1, Ordering::Relaxed);
        }
        self.total_bytes.fetch_add(new_bytes, Ordering::Relaxed);
    }

    /// Tokio async-edge fast path: answers warm static asset and combined
    /// `load-scripts.php` / `load-styles.php` hits in memory without spawning
    /// onto Rayon or reading file bodies from disk. Returns `None` on a cache
    /// miss (or non-cached path) so the blocking worker handles disk I/O and
    /// security checks.
    pub fn try_serve_edge(
        &self,
        method: &str,
        raw_path: &str,
        query: &str,
        if_none_match: Option<&[u8]>,
        range: Option<&[u8]>,
        accepted: AcceptedEncodings,
    ) -> Option<Response> {
        if !is_asset_candidate(raw_path) {
            return None;
        }
        let path = decode_cow(raw_path)?;
        if matches!(
            path.as_ref(),
            "/wp-admin/load-scripts.php" | "/wp-admin/load-styles.php"
        ) {
            let styles = path.as_ref() == "/wp-admin/load-styles.php";
            return self.try_serve_combined_cached(
                &self.static_root,
                styles,
                method,
                query,
                if_none_match,
                accepted,
            );
        }
        if !public(&path)
            || path.contains(['\\', '\0', ':'])
            || path[1..]
                .split('/')
                .any(|part| part.is_empty() || part.starts_with('.'))
        {
            return None;
        }
        let relative = Path::new(&path[1..]);
        let ext = relative.extension().and_then(|e| e.to_str())?;
        mime(&ext.to_ascii_lowercase())?;

        let file = self.resolve_root_for(&path).join(relative);
        let shard = &self.file_shards[shard_for_path(&file)];
        let cached = {
            let guard = shard.entries.read().expect("asset shard lock");
            guard.get(&file).cloned()
        }?;

        // Validate against live filesystem (mtime, len) and ensure the entry
        // was not deleted or replaced by a symlink. Skip redundant lstat
        // syscalls inside the configured revalidation window so warm static
        // assets serve with 0 syscalls on the Tokio edge.
        let needs_stat = if self.revalidation_ttl_ms == 0 {
            true
        } else {
            let now = monotonic_ms();
            let last = cached.validated_at_ms.load(Ordering::Relaxed);
            now.saturating_sub(last) >= self.revalidation_ttl_ms
        };
        if needs_stat {
            match fs::symlink_metadata(&file) {
                Ok(meta)
                    if !meta.file_type().is_symlink()
                        && meta.is_file()
                        && meta.len() == cached.len
                        && meta.modified().ok() == cached.mtime =>
                {
                    if self.revalidation_ttl_ms > 0 {
                        cached
                            .validated_at_ms
                            .store(monotonic_ms(), Ordering::Relaxed);
                    }
                }
                _ => {
                    self.remove_file(&file);
                    return None;
                }
            }
        }

        if !matches!(method, "GET" | "HEAD") {
            let mut response = empty(StatusCode::METHOD_NOT_ALLOWED);
            response
                .headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
            return Some(response);
        }
        Some(build_file_response(
            &cached,
            Some(self),
            method,
            query,
            if_none_match,
            range,
            accepted,
        ))
    }

    fn try_serve_combined_cached(
        &self,
        asset_root: &Path,
        styles: bool,
        method: &str,
        query: &str,
        if_none_match: Option<&[u8]>,
        accepted: AcceptedEncodings,
    ) -> Option<Response> {
        let key = (asset_root.to_path_buf(), styles, query.to_owned());
        let entry = {
            let guard = self.combined.read().expect("combined asset lock");
            guard.get(&key).cloned()
        }?;
        if entry.validated_at.elapsed() >= COMBINED_REVALIDATE_INTERVAL {
            let still_valid = entry.file_stamps.iter().all(|(path, mtime, len)| {
                fs::symlink_metadata(path).is_ok_and(|m| {
                    !m.file_type().is_symlink()
                        && m.is_file()
                        && m.len() == *len
                        && m.modified().ok() == *mtime
                })
            });
            if !still_valid {
                let mut guard = self.combined.write().expect("combined asset lock");
                if let Some(removed) = guard.remove(&key) {
                    self.combined_count.fetch_sub(1, Ordering::Relaxed);
                    self.sub_bytes(removed.byte_size);
                }
                return None;
            }
            if let Ok(mut guard) = self.combined.write()
                && let Some(slot) = guard.get_mut(&key)
            {
                slot.validated_at = Instant::now();
            }
        }
        Some(build_combined_response(
            &entry,
            method,
            if_none_match,
            accepted,
        ))
    }
}

fn file_cache_control(immutable_path: bool, query: &str) -> HeaderValue {
    let has_ver = !query.is_empty()
        && query
            .split('&')
            .any(|pair| pair.strip_prefix("ver=").is_some_and(|v| !v.is_empty()));
    if has_ver || immutable_path {
        HeaderValue::from_static("public, max-age=31536000, immutable")
    } else {
        HeaderValue::from_static("public, max-age=86400")
    }
}

fn file_if_none_match_matches(if_none_match: &[u8], etag: &str) -> bool {
    if_none_match_matches(if_none_match, etag)
        || if_none_match_stripslashes_matches(if_none_match, etag)
}

fn is_svg_content_type(ct: &HeaderValue) -> bool {
    ct.to_str().ok().is_some_and(|s| {
        s.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("image/svg+xml")
    })
}

fn apply_security_headers(headers: &mut axum::http::HeaderMap, content_type: &HeaderValue) {
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    if is_svg_content_type(content_type) {
        headers.insert(
            HeaderName::from_static("content-security-policy"),
            HeaderValue::from_static("default-src 'none'; sandbox"),
        );
    }
}

fn safe_remote_content_type(remote_ct: Option<&str>, default_mime: &'static str) -> HeaderValue {
    let Some(remote) = remote_ct else {
        return HeaderValue::from_static(default_mime);
    };
    let remote_base = remote.split(';').next().unwrap_or("").trim();
    let default_base = default_mime.split(';').next().unwrap_or("").trim();
    if remote_base.eq_ignore_ascii_case(default_base) {
        return HeaderValue::from_static(default_mime);
    }
    let is_active_type = remote_base.eq_ignore_ascii_case("text/html")
        || remote_base.eq_ignore_ascii_case("application/xhtml+xml")
        || remote_base.eq_ignore_ascii_case("image/svg+xml")
        || remote_base.eq_ignore_ascii_case("text/javascript")
        || remote_base.eq_ignore_ascii_case("application/javascript")
        || remote_base.eq_ignore_ascii_case("application/x-javascript")
        || remote_base.eq_ignore_ascii_case("text/ecmascript")
        || remote_base.eq_ignore_ascii_case("application/ecmascript")
        || remote_base.eq_ignore_ascii_case("text/xml")
        || remote_base.eq_ignore_ascii_case("application/xml");
    if is_active_type {
        HeaderValue::from_static("application/octet-stream")
    } else {
        HeaderValue::from_static(default_mime)
    }
}

fn build_file_response(
    cached: &CachedFileEntry,
    cache: Option<&AssetCache>,
    method: &str,
    query: &str,
    if_none_match: Option<&[u8]>,
    range: Option<&[u8]>,
    accepted: AcceptedEncodings,
) -> Response {
    let cache_control = file_cache_control(cached.immutable_path, query);
    if range.is_none()
        && let Some(inm) = if_none_match
        && file_if_none_match_matches(inm, &cached.etag)
    {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        let headers = response.headers_mut();
        headers.insert(header::ETAG, cached.etag_header.clone());
        headers.insert(header::CACHE_CONTROL, cache_control);
        if cached.compressible && accepted.accepts_any() {
            headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        }
        return response;
    }
    let length = cached.body.len();
    if let Some(range_header) = range {
        match parse_byte_range(range_header, length) {
            ParsedRange::Satisfiable(start, end) => {
                let slice_len = end - start + 1;
                let mut response = Response::new(if method == "HEAD" {
                    Body::empty()
                } else {
                    Body::from(cached.body.slice(start..=end))
                });
                *response.status_mut() = StatusCode::PARTIAL_CONTENT;
                let headers = response.headers_mut();
                headers.insert(header::CONTENT_TYPE, cached.content_type.clone());
                headers.insert(header::CONTENT_LENGTH, slice_len.into());
                headers.insert(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{end}/{length}").parse().unwrap(),
                );
                headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                headers.insert(header::ETAG, cached.etag_header.clone());
                headers.insert(header::CACHE_CONTROL, cache_control);
                apply_security_headers(headers, &cached.content_type);
                return response;
            }
            ParsedRange::Unsatisfiable => {
                let mut response = empty(StatusCode::RANGE_NOT_SATISFIABLE);
                let headers = response.headers_mut();
                headers.insert(
                    header::CONTENT_RANGE,
                    format!("bytes */{length}").parse().unwrap(),
                );
                headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                return response;
            }
            ParsedRange::Ignore => {}
        }
    }
    let encoding = accepted.choose(cached.compressible, cached.compressible);
    let encoded_payload = match encoding {
        ContentEncoding::Brotli => cached
            .get_or_init_brotli(cache)
            .map(|(b, l)| (b, l, HeaderValue::from_static("br"))),
        ContentEncoding::Gzip => cached
            .get_or_init_gzip(cache)
            .map(|(b, l)| (b, l, HeaderValue::from_static("gzip"))),
        ContentEncoding::Identity => None,
    };
    if let Some((payload, payload_len, ce_header)) = encoded_payload {
        let mut response = Response::new(if method == "HEAD" {
            Body::empty()
        } else {
            Body::from(payload.clone())
        });
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, cached.content_type.clone());
        headers.insert(header::CONTENT_LENGTH, payload_len.clone());
        headers.insert(header::CONTENT_ENCODING, ce_header);
        headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        headers.insert(header::ETAG, cached.etag_header.clone());
        headers.insert(header::CACHE_CONTROL, cache_control);
        apply_security_headers(headers, &cached.content_type);
        return response;
    }
    let mut response = Response::new(if method == "HEAD" {
        Body::empty()
    } else {
        Body::from(cached.body.clone())
    });
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, cached.content_type.clone());
    headers.insert(header::CONTENT_LENGTH, cached.content_length.clone());
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::ETAG, cached.etag_header.clone());
    headers.insert(header::CACHE_CONTROL, cache_control);
    apply_security_headers(headers, &cached.content_type);
    response
}

fn if_none_match_stripslashes_matches(if_none_match: &[u8], etag: &str) -> bool {
    // stripslashes() in load-*.php, including escaped ETag quotes.
    let mut header = if_none_match.iter().copied();
    let mut plain = Vec::with_capacity(if_none_match.len());
    while let Some(byte) = header.next() {
        if byte == b'\\' {
            if let Some(next) = header.next() {
                plain.push(if next == b'0' { 0 } else { next });
            }
        } else {
            plain.push(byte);
        }
    }
    plain == etag.as_bytes()
}

fn build_combined_response(
    entry: &CachedCombinedEntry,
    method: &str,
    if_none_match: Option<&[u8]>,
    accepted: AcceptedEncodings,
) -> Response {
    if let Some(header_val) = if_none_match
        && if_none_match_stripslashes_matches(header_val, &entry.etag)
    {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        return response;
    }
    let encoding = accepted.choose(entry.brotli.is_some(), entry.gzip.is_some());
    let encoded_payload = match encoding {
        ContentEncoding::Brotli => entry
            .brotli
            .as_ref()
            .zip(entry.brotli_length.as_ref())
            .map(|(b, l)| (b, l, HeaderValue::from_static("br"))),
        ContentEncoding::Gzip => entry
            .gzip
            .as_ref()
            .zip(entry.gzip_length.as_ref())
            .map(|(b, l)| (b, l, HeaderValue::from_static("gzip"))),
        ContentEncoding::Identity => None,
    };
    let body = if method == "HEAD" {
        Body::empty()
    } else if let Some((payload, _, _)) = encoded_payload {
        Body::from(payload.clone())
    } else {
        Body::from(entry.body.clone())
    };
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, entry.content_type.clone());
    headers.insert(header::ETAG, entry.etag_header.clone());
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000"),
    );
    headers.insert(header::EXPIRES, cached_expires_header());
    if let Some((_, payload_len, ce_header)) = encoded_payload {
        headers.insert(header::CONTENT_ENCODING, ce_header);
        headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        headers.insert(header::CONTENT_LENGTH, payload_len.clone());
    } else {
        headers.insert(header::CONTENT_LENGTH, entry.content_length.clone());
    }
    response
}

/// `serve` for a server without a front controller (setup-config mode,
/// where WordPress would redirect every other path): a path in the asset
/// namespace that is not a served file answers an empty 404, which is what
/// harness/assets_check.py expects.
pub fn serve_assets_only(
    root: &Path,
    method: &str,
    raw_path: &str,
    query: &str,
    etag: Option<&[u8]>,
) -> Option<Response> {
    match serve(root, method, raw_path, query, etag, None) {
        None if decode(raw_path).is_some_and(|path| namespace(&path)) => {
            Some(empty(StatusCode::NOT_FOUND))
        }
        other => other,
    }
}

enum ParsedRange {
    /// Satisfiable inclusive byte range `(start, end)`.
    Satisfiable(usize, usize),
    /// Syntactically valid range that does not overlap the representation.
    Unsatisfiable,
    /// Not a single byte range (ignore the Range header per RFC 9110 §14.2).
    Ignore,
}

/// Parses a single RFC 9110 byte-range header value (`bytes=start-end`,
/// `bytes=start-`, or `bytes=-suffix`).
fn parse_byte_range(header: &[u8], total: usize) -> ParsedRange {
    let Ok(text) = std::str::from_utf8(header) else {
        return ParsedRange::Ignore;
    };
    let trimmed = text.trim();
    if trimmed.len() < 6 || !trimmed[..6].eq_ignore_ascii_case("bytes=") {
        return ParsedRange::Ignore;
    }
    let spec = trimmed[6..].trim();
    // Multi-range requests fall back to the full 200 response.
    if spec.is_empty() || spec.contains(',') {
        return ParsedRange::Ignore;
    }
    let Some((start_str, end_str)) = spec.split_once('-') else {
        return ParsedRange::Ignore;
    };
    let start_str = start_str.trim();
    let end_str = end_str.trim();
    if start_str.is_empty() {
        let Ok(suffix) = end_str.parse::<usize>() else {
            return ParsedRange::Ignore;
        };
        if total == 0 || suffix == 0 {
            return ParsedRange::Unsatisfiable;
        }
        let start = total.saturating_sub(suffix);
        return ParsedRange::Satisfiable(start, total - 1);
    }
    let Ok(start) = start_str.parse::<usize>() else {
        return ParsedRange::Ignore;
    };
    if end_str.is_empty() {
        if start >= total {
            return ParsedRange::Unsatisfiable;
        }
        return ParsedRange::Satisfiable(start, total - 1);
    }
    let Ok(end) = end_str.parse::<usize>() else {
        return ParsedRange::Ignore;
    };
    if start > end {
        return ParsedRange::Ignore;
    }
    if start >= total {
        return ParsedRange::Unsatisfiable;
    }
    ParsedRange::Satisfiable(start, end.min(total - 1))
}

fn resolve_asset_root(root: &Path, path: &str) -> PathBuf {
    if path.starts_with("/wp-content/") {
        if root.join("wp-content").is_dir() || !root.join("assets/wp-content").is_dir() {
            return root.to_path_buf();
        }
        return root.join("assets");
    }
    if !root.join("wp-includes/js").is_dir() && root.join("assets/wp-includes/js").is_dir() {
        return root.join("assets");
    }
    root.to_path_buf()
}

/// Called on the blocking request pool before any database checkout. Query
/// strings (including WordPress's ver= cache keys) never enter filesystem paths.
pub fn serve(
    root: &Path,
    method: &str,
    raw_path: &str,
    query: &str,
    etag: Option<&[u8]>,
    range: Option<&[u8]>,
) -> Option<Response> {
    serve_with_cache(
        root,
        None,
        method,
        raw_path,
        query,
        etag,
        range,
        AcceptedEncodings::IDENTITY,
    )
}

/// Full blocking static asset + `load-scripts.php`/`load-styles.php` handler
/// that populates `cache` (when supplied) and supports negotiated Brotli / gzip
/// encoding per RFC 9110.
fn serve_remote_upload(
    storage: &wprs_media::storage::UploadStorage,
    method: &str,
    relative: &Path,
    rel: &str,
) -> Option<Response> {
    let ext_lower = relative.extension()?.to_str()?.to_ascii_lowercase();
    let default_mime = mime(&ext_lower)?;
    if !matches!(method, "GET" | "HEAD") {
        let mut response = empty(StatusCode::METHOD_NOT_ALLOWED);
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return Some(response);
    }
    if let Some(target) = storage.public_url_for(rel)
        && let Ok(loc) = HeaderValue::from_str(&target)
    {
        let mut response = empty(StatusCode::FOUND);
        let headers = response.headers_mut();
        headers.insert(header::LOCATION, loc);
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000"),
        );
        return Some(response);
    }
    let (bytes, ct) = storage.get(rel).ok()??;
    let content_type = safe_remote_content_type(ct.as_deref(), default_mime);
    let len = bytes.len();
    let mut response = Response::new(if method == "HEAD" {
        Body::empty()
    } else {
        Body::from(bytes)
    });
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, content_type.clone());
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&len.to_string()).unwrap(),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000"),
    );
    apply_security_headers(headers, &content_type);
    Some(response)
}

#[allow(clippy::too_many_arguments)]
pub fn serve_with_cache(
    root: &Path,
    cache: Option<&AssetCache>,
    method: &str,
    raw_path: &str,
    query: &str,
    etag: Option<&[u8]>,
    range: Option<&[u8]>,
    accepted: AcceptedEncodings,
) -> Option<Response> {
    if !raw_path.as_bytes().contains(&b'%') && !is_asset_candidate(raw_path) {
        return None;
    }
    let path = match decode_cow(raw_path) {
        Some(path) => match plugin_alias_path(&path) {
            Some(aliased) => Cow::Owned(aliased),
            None => path,
        },
        None if namespace(raw_path) => return Some(empty(StatusCode::NOT_FOUND)),
        None => return None,
    };
    if matches!(
        path.as_ref(),
        "/wp-admin/load-scripts.php" | "/wp-admin/load-styles.php"
    ) {
        let asset_root = match cache {
            Some(c) => c.static_root.clone(),
            None => resolve_asset_root(root, &path),
        };
        return Some(combined(
            &asset_root,
            cache,
            method,
            &path,
            query,
            etag,
            accepted,
        ));
    }
    if !namespace(&path) {
        return None;
    }
    let denied = || Some(empty(StatusCode::NOT_FOUND));
    if path.contains(['\\', '\0', ':']) || path[1..].split('/').any(str::is_empty) {
        return denied();
    }
    // A path that is not a file is not served by the web server: its rewrite
    // rules send it to index.php (harness/native-router.php), where WordPress
    // answers a canonical redirect or its 404 page. That covers a missing
    // file, a directory and a dot-segment path such as
    // /wp-content/../wprs.toml. A file that exists but is not public stays an
    // empty 404 here.
    let relative = Path::new(&path[1..]);
    if path[1..].split('/').any(|part| part.starts_with('.')) {
        return None;
    }
    let mut file = match cache {
        Some(c) => c.resolve_root_for(&path).to_path_buf(),
        None => resolve_asset_root(root, &path),
    };
    let mut final_meta: Option<fs::Metadata> = None;
    for component in relative.components() {
        if final_meta.as_ref().is_some_and(|m| !m.is_dir()) {
            return denied();
        }
        file.push(component);
        match fs::symlink_metadata(&file) {
            Ok(metadata) if !metadata.file_type().is_symlink() => final_meta = Some(metadata),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if let Some(rel) = path.strip_prefix("/wp-content/uploads/")
                    && let Some(storage) = cache.and_then(|c| c.storage.as_deref())
                    && storage.is_remote()
                {
                    return serve_remote_upload(storage, method, relative, rel);
                }
                return None;
            }
            _ => return denied(),
        }
    }
    let meta = final_meta?;
    if !meta.is_file() {
        return if meta.is_dir() { None } else { denied() };
    }
    if !public(&path) {
        return denied();
    }
    let ext_lower = match relative
        .extension()
        .and_then(|extension| extension.to_str())
    {
        Some(ext) => ext.to_ascii_lowercase(),
        None => return denied(),
    };
    let Some(content_type_str) = mime(&ext_lower) else {
        return denied();
    };
    if !matches!(method, "GET" | "HEAD") {
        let mut response = empty(StatusCode::METHOD_NOT_ALLOWED);
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return Some(response);
    }
    let mtime = meta.modified().ok();
    let len = meta.len();

    // Check cache before reading from disk in case another worker populated it.
    if let Some(asset_cache) = cache {
        let shard = &asset_cache.file_shards[shard_for_path(&file)];
        if let Some(cached) = shard
            .entries
            .read()
            .expect("asset shard lock")
            .get(&file)
            .filter(|e| e.len == len && e.mtime == mtime)
            .cloned()
        {
            return Some(build_file_response(
                &cached,
                Some(asset_cache),
                method,
                query,
                etag,
                range,
                accepted,
            ));
        }
    }

    let raw_bytes = match fs::read(&file) {
        Ok(bytes) => bytes,
        Err(_) => return denied(),
    };
    let body = Bytes::from(raw_bytes);
    let content_type: HeaderValue = content_type_str.parse().unwrap();
    let content_length: HeaderValue = body.len().into();
    let compressible = is_compressible_extension(&ext_lower);
    let immutable_path = is_immutable_asset_path(&path, &ext_lower);
    let etag_str = compute_etag(200, &body);
    let etag_header: HeaderValue = etag_str.parse().unwrap();
    let initial_bytes = body.len();
    let entry = CachedFileEntry {
        mtime,
        len,
        content_type,
        content_length,
        etag: Arc::from(etag_str),
        etag_header,
        validated_at_ms: Arc::new(AtomicU64::new(monotonic_ms())),
        body,
        compressible,
        immutable_path,
        gzip: Arc::new(OnceLock::new()),
        brotli: Arc::new(OnceLock::new()),
        seq: cache.map_or(0, AssetCache::next_seq),
        byte_size: Arc::new(AtomicUsize::new(initial_bytes)),
    };
    // Pass `None` for `cache` before `put_file` so any lazy encoding size is
    // folded into `entry.byte_size` and accounted once by `put_file`.
    let response = build_file_response(&entry, None, method, query, etag, range, accepted);
    if let Some(asset_cache) = cache {
        asset_cache.put_file(file, entry);
    }
    Some(response)
}

fn registry() -> &'static serde_json::Value {
    static REGISTRY: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| {
        serde_json::from_str(wprs_scripts::defaults::ASSET_REGISTRY_JSON)
            .expect("pinned asset registry")
    })
}

fn read_public_with_stamp(root: &Path, path: &str) -> (Vec<u8>, Option<FileStamp>) {
    if !public(path) || path.contains(['\\', '\0', ':']) {
        return (Vec::new(), None);
    }
    let mut file = root.to_path_buf();
    for part in path.trim_start_matches('/').split('/') {
        if part.is_empty() || part.starts_with('.') {
            return (Vec::new(), None);
        }
        file.push(part);
        if !fs::symlink_metadata(&file).is_ok_and(|m| !m.file_type().is_symlink()) {
            return (Vec::new(), None);
        }
    }
    let stamp = fs::symlink_metadata(&file)
        .ok()
        .filter(|m| !m.file_type().is_symlink() && m.is_file())
        .map(|m| (file.clone(), m.modified().ok(), m.len()));
    (fs::read(file).unwrap_or_default(), stamp)
}

fn replace_bytes(source: Vec<u8>, from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(source.len());
    let mut rest = source.as_slice();
    while let Some(at) = rest.windows(from.len()).position(|v| v == from) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(to);
        rest = &rest[at + from.len()..];
    }
    out.extend_from_slice(rest);
    out
}

// The concatenation URLs use load[chunk_0], unlike front-controller scalar
// query arguments. Keep this array parser scoped to the standalone endpoints.
fn loader_query(query: &str) -> (wprs_php::Value, bool) {
    use wprs_php::{Key, PhpArray, Value};
    let mut load = Value::Null;
    let mut rtl = false;
    for pair in query
        .as_bytes()
        .split(|b| *b == b'&')
        .filter(|v| !v.is_empty())
        .take(1000)
    {
        let at = pair.iter().position(|b| *b == b'=').unwrap_or(pair.len());
        let name = wprs_php::functions::urldecode(&pair[..at]);
        let name = name.split(|b| *b == 0).next().unwrap_or_default();
        let name = name.trim_ascii_start();
        let value = wprs_php::functions::urldecode(pair.get(at + 1..).unwrap_or_default());
        if name == b"load" {
            load = Value::String(value);
        } else if let Some(index) = name.strip_prefix(b"load[") {
            let Some(end) = index.iter().position(|b| *b == b']') else {
                continue;
            };
            if !matches!(load, Value::Array(_)) {
                load = Value::Array(PhpArray::new());
            }
            let Value::Array(array) = &mut load else {
                unreachable!()
            };
            let key = if end == 0 {
                let next = array
                    .iter()
                    .filter_map(|(k, _)| match k {
                        Key::Int(i) => Some(*i),
                        _ => None,
                    })
                    .max()
                    .unwrap_or(-1)
                    .saturating_add(1)
                    .max(0);
                Key::Int(next)
            } else {
                Key::from_bytes(index[..end].to_vec())
            };
            let value = if index.get(end + 1) == Some(&b'[') {
                Value::Array(PhpArray::new())
            } else {
                Value::String(value)
            };
            array.insert(key, value);
        } else if name == b"dir" {
            rtl = value == b"rtl";
        } else if name.starts_with(b"dir[") {
            rtl = false;
        }
    }
    (load, rtl)
}

fn combined(
    root: &Path,
    cache: Option<&AssetCache>,
    method: &str,
    path: &str,
    query: &str,
    if_none_match: Option<&[u8]>,
    accepted: AcceptedEncodings,
) -> Response {
    use wprs_php::{Key, Value};
    let styles = path == "/wp-admin/load-styles.php";
    if let Some(asset_cache) = cache
        && let Some(hit) = asset_cache.try_serve_combined_cached(
            root,
            styles,
            method,
            query,
            if_none_match,
            accepted,
        )
    {
        return hit;
    }

    let (load, rtl) = loader_query(query);
    let value = |value: &Value| match value {
        Value::String(text) => text.clone(),
        Value::Array(_) => b"Array".to_vec(),
        _ => Vec::new(),
    };
    let mut load = match &load {
        Value::Array(values) => {
            let key = |key: &Key| match key {
                Key::Int(v) => v.to_string().into_bytes(),
                Key::String(v) => v.clone(),
            };
            let mut values: Vec<_> = values.iter().collect();
            values.sort_by(|(a, _), (b, _)| {
                let (a, b) = (key(a), key(b));
                let numeric = |v: &[u8]| {
                    std::str::from_utf8(v)
                        .ok()
                        .and_then(|v| v.trim().parse::<f64>().ok())
                };
                match (numeric(&a), numeric(&b)) {
                    (Some(a), Some(b)) => a.total_cmp(&b),
                    _ => a.cmp(&b),
                }
            });
            values
                .into_iter()
                .flat_map(|(_, v)| value(v))
                .collect::<Vec<u8>>()
        }
        load => value(load),
    };
    load.retain(|v| v.is_ascii_alphanumeric() || b",_-".contains(v));
    let load = String::from_utf8(load).expect("ASCII handles");
    let mut handles = Vec::new();
    for handle in load.split(',') {
        if !handles.contains(&handle) {
            handles.push(handle);
        }
    }
    let data = registry();
    let registered = &data[if styles { "styles" } else { "scripts" }];
    let version = data["version"].as_str().unwrap();
    let mut seed = format!("WP:{version};");
    for handle in &handles {
        if let Some(dependency) = registered.get(*handle) {
            let ver = match &dependency["ver"] {
                serde_json::Value::String(ver) => ver.as_str(),
                serde_json::Value::Null => version,
                _ => "",
            };
            seed.push_str(&format!("{handle}:{ver};"));
        }
    }
    let etag = format!("W/\"{}\"", wprs_php::functions::md5_hex(seed.as_bytes()));
    if let Some(header_val) = if_none_match
        && if_none_match_stripslashes_matches(header_val, &etag)
    {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        return response;
    }
    let mut out = Vec::new();
    let mut file_stamps = Vec::new();
    for handle in handles {
        let Some(dependency) = registered.get(handle) else {
            continue;
        };
        let src = match &dependency["src"] {
            serde_json::Value::String(src) => src.clone(),
            serde_json::Value::Bool(true) => "1".into(),
            _ => String::new(),
        };
        if styles && src.is_empty() {
            continue;
        }
        let filename = if styles
            && rtl
            && dependency["extra"]
                .get("rtl")
                .is_some_and(|v| v != false && !v.is_null())
        {
            src.replace(".min.css", "-rtl.min.css")
        } else {
            src.to_owned()
        };
        let (mut content, stamp) = read_public_with_stamp(root, &filename);
        if let Some(s) = stamp {
            file_stamps.push(s);
        }
        content.push(b'\n');
        if styles {
            if src.starts_with("/wp-includes/css/") {
                content = replace_bytes(content, b"../images/", b"../wp-includes/images/");
                content = replace_bytes(content, b"../js/tinymce/", b"../wp-includes/js/tinymce/");
                content = replace_bytes(content, b"../fonts/", b"../wp-includes/fonts/");
            } else {
                content = replace_bytes(content, b"../images/", b"images/");
            }
        }
        out.extend(content);
    }
    let body = Bytes::from(out);
    let content_length: HeaderValue = body.len().into();
    let gzip = gzip_compress_bytes(&body, Compression::new(ASSET_GZIP_LEVEL));
    let gzip_length = gzip.as_ref().map(|g| g.len().into());
    let brotli = brotli_compress_bytes(&body, ASSET_BROTLI_QUALITY);
    let brotli_length = brotli.as_ref().map(|b| b.len().into());
    let byte_size =
        body.len() + gzip.as_ref().map_or(0, Bytes::len) + brotli.as_ref().map_or(0, Bytes::len);
    let content_type = if styles {
        HeaderValue::from_static("text/css; charset=UTF-8")
    } else {
        HeaderValue::from_static("application/javascript; charset=UTF-8")
    };
    let etag_header: HeaderValue = etag.parse().unwrap();
    let entry = CachedCombinedEntry {
        etag: Arc::from(etag),
        etag_header,
        content_type,
        body,
        content_length,
        gzip,
        gzip_length,
        brotli,
        brotli_length,
        file_stamps: Arc::new(file_stamps),
        validated_at: Instant::now(),
        seq: cache.map_or(0, AssetCache::next_seq),
        byte_size,
    };
    let response = build_combined_response(&entry, method, None, accepted);
    if let Some(asset_cache) = cache {
        asset_cache.put_combined((root.to_path_buf(), styles, query.to_owned()), entry);
    }
    response
}

/// Compress a JavaScript bundle using the same Gzip/Brotli levels as static
/// assets (`crates/wprs/src/server/js_bundle.rs`).
pub(crate) fn compress_js(body: &Bytes) -> (Option<Bytes>, Option<Bytes>) {
    (
        gzip_compress_bytes(body, Compression::new(ASSET_GZIP_LEVEL)),
        brotli_compress_bytes(body, ASSET_BROTLI_QUALITY),
    )
}

/// Read the raw JavaScript bytes for a local script URL (either a static file
/// under `/wp-includes/` / `/wp-admin/` or a `/wp-admin/load-scripts.php?...`
/// concatenation) using `AssetCache` when warm.
pub(crate) fn read_script_bytes(cache: &AssetCache, path: &str, query: &str) -> Option<Bytes> {
    use wprs_php::{Key, Value};

    let decoded = decode(path)?;
    let decoded = plugin_alias_path(&decoded).unwrap_or(decoded);
    if decoded == "/wp-admin/load-scripts.php" {
        let key = (cache.static_root.clone(), false, query.to_owned());
        if let Some(entry) = cache
            .combined
            .read()
            .expect("combined asset lock")
            .get(&key)
            .cloned()
        {
            return Some(entry.body);
        }
        let (load, _) = loader_query(query);
        let value = |v: &Value| match v {
            Value::String(text) => text.clone(),
            Value::Array(_) => b"Array".to_vec(),
            _ => Vec::new(),
        };
        let mut load = match &load {
            Value::Array(values) => {
                let key_bytes = |k: &Key| match k {
                    Key::Int(v) => v.to_string().into_bytes(),
                    Key::String(v) => v.clone(),
                };
                let mut values: Vec<_> = values.iter().collect();
                values.sort_by(|(a, _), (b, _)| {
                    let (a, b) = (key_bytes(a), key_bytes(b));
                    let numeric = |v: &[u8]| {
                        std::str::from_utf8(v)
                            .ok()
                            .and_then(|v| v.trim().parse::<f64>().ok())
                    };
                    match (numeric(&a), numeric(&b)) {
                        (Some(a), Some(b)) => a.total_cmp(&b),
                        _ => a.cmp(&b),
                    }
                });
                values
                    .into_iter()
                    .flat_map(|(_, v)| value(v))
                    .collect::<Vec<u8>>()
            }
            other => value(other),
        };
        load.retain(|v| v.is_ascii_alphanumeric() || b",_-".contains(v));
        let load = String::from_utf8(load).ok()?;
        let mut handles = Vec::new();
        for handle in load.split(',') {
            if !handles.contains(&handle) {
                handles.push(handle);
            }
        }
        let registered = &registry()["scripts"];
        let mut out = Vec::new();
        for handle in handles {
            let Some(dependency) = registered.get(handle) else {
                continue;
            };
            let src = match &dependency["src"] {
                serde_json::Value::String(src) => src.as_str(),
                _ => continue,
            };
            let (content, stamp) = read_public_with_stamp(&cache.static_root, src);
            if stamp.is_none() {
                continue;
            }
            out.extend_from_slice(&content);
            out.push(b'\n');
        }
        return Some(Bytes::from(out));
    }

    if !public(&decoded)
        || decoded.contains(['\\', '\0', ':'])
        || decoded[1..]
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.'))
    {
        return None;
    }
    let root = cache.resolve_root_for(&decoded);
    let mut file = root.to_path_buf();
    for part in decoded.trim_start_matches('/').split('/') {
        file.push(part);
    }
    let meta = fs::symlink_metadata(&file).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let mtime = meta.modified().ok();
    let len = meta.len();
    let shard = &cache.file_shards[shard_for_path(&file)];
    if let Some(cached) = shard
        .entries
        .read()
        .expect("asset shard lock")
        .get(&file)
        .filter(|e| e.len == len && e.mtime == mtime)
        .cloned()
    {
        return Some(cached.body);
    }
    let (bytes, stamp) = read_public_with_stamp(root, &decoded);
    stamp?;
    Some(Bytes::from(bytes))
}

#[cfg(test)]
mod tests {

    #[test]
    fn upstream_plugin_folder_aliases_the_plugin_folder() {
        let folder_for =
            |segment: &str| (segment == "secure-custom-fields").then(|| "wprs-cf".to_string());
        assert_eq!(
            alias_path_with(
                "/wp-content/plugins/secure-custom-fields/assets/build/js/acf.min.js",
                folder_for
            )
            .as_deref(),
            Some("/wp-content/plugins/wprs-cf/assets/build/js/acf.min.js")
        );
        assert_eq!(
            alias_path_with("/wp-content/plugins/wprs-cf/assets/x.js", folder_for),
            None
        );
        assert_eq!(
            alias_path_with("/wp-content/themes/secure-custom-fields/x.js", folder_for),
            None
        );
        assert_eq!(
            alias_path_with("/wp-content/plugins/secure-custom-fields", folder_for),
            None
        );
    }

    use super::*;
    fn serve(root: &Path, method: &str, path: &str) -> Option<Response> {
        super::serve(root, method, path, "", None, None)
    }
    struct Site(PathBuf);
    impl Site {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let count = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wprs-assets-{}-{nonce}-{count}",
                std::process::id()
            ));
            fs::create_dir_all(path.join("wp-includes/js")).unwrap();
            fs::write(
                path.join("wp-includes/js/example.js"),
                b"window.example = true;\n",
            )
            .unwrap();
            fs::write(path.join("wp-includes/js/private.php"), b"secret").unwrap();
            fs::create_dir_all(path.join("wp-includes/secret")).unwrap();
            fs::write(path.join("wp-includes/secret/Cargo.toml"), b"secret").unwrap();
            Self(path)
        }
    }
    impl Drop for Site {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn public_get_and_head_have_identical_metadata() {
        let site = Site::new();
        let response = serve(&site.0, "GET", "/wp-includes/js/example.js").unwrap();
        let head = serve(&site.0, "HEAD", "/wp-includes/js/example.js").unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers(), head.headers());
        assert_eq!(response.headers()["content-type"], "application/javascript");
        assert_eq!(response.headers()["accept-ranges"], "bytes");
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap(),
            b"window.example = true;\n"[..]
        );
        assert!(
            axum::body::to_bytes(head.into_body(), 1024)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn traversal_sources_and_missing_files_are_never_public() {
        let site = Site::new();
        for path in [
            "/wp-includes/js/private.php",
            "/wp-includes/js/example.js%00",
            "/wp-includes/js/example.js/extra",
            "/wp-includes/js/%GG.js",
            "/wp-includes/secret/Cargo.toml",
        ] {
            assert_eq!(
                serve(&site.0, "GET", path).unwrap().status(),
                StatusCode::NOT_FOUND,
                "{path}"
            );
        }
        // Not files, or dot-segment paths: the web server hands these to
        // index.php, which answers WordPress's 404 page or a redirect.
        for path in [
            "/wp-includes/js/../js/example.js",
            "/wp-includes/js/%2e%2e/js/example.js",
            "/wp-includes/js/.hidden.js",
            "/wp-includes/js/missing.js",
            "/wp-includes/js/%252e%252e/private.php",
            "/wp-content/plugins/unknown/main.js",
            "/wp-content/../wprs.toml",
            "/wp-content/uploads/none.png",
            "/wp-content/uploads/2026/none.png",
        ] {
            assert!(serve(&site.0, "GET", path).is_none(), "{path}");
        }
        assert!(serve(&site.0, "GET", "/").is_none());
        assert!(serve(&site.0, "GET", "/wp-admin/index.php").is_none());
        assert_eq!(
            serve(&site.0, "POST", "/wp-includes/js/example.js")
                .unwrap()
                .status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }

    #[cfg(unix)]
    #[test]
    fn public_alias_cannot_expose_private_files() {
        assert!(!public("/wp-content/uploads/site.sqlite"));
        assert!(!public("/wp-content/uploads/site.sqlite-wal"));
        assert!(!public("/wp-content/uploads/wprs.toml"));
        assert!(!public("/wp-content/database/site.sqlite"));
        assert!(public("/wp-content/uploads/2026/12/photo.png"));
        let site = Site::new();
        fs::write(site.0.join("wprs.toml"), b"secret").unwrap();
        std::os::unix::fs::symlink(
            site.0.join("wprs.toml"),
            site.0.join("wp-includes/js/alias.css"),
        )
        .unwrap();
        assert_eq!(
            serve(&site.0, "GET", "/wp-includes/js/alias.css")
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn byte_range_requests_return_206_and_416() {
        let site = Site::new();
        // "window.example = true;\n" -> 23 bytes
        let partial = super::serve(
            &site.0,
            "GET",
            "/wp-includes/js/example.js",
            "",
            None,
            Some(b"bytes=7-13"),
        )
        .unwrap();
        assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(partial.headers()["content-range"], "bytes 7-13/23");
        assert_eq!(partial.headers()["content-length"], "7");
        assert_eq!(partial.headers()["accept-ranges"], "bytes");
        assert_eq!(
            axum::body::to_bytes(partial.into_body(), 1024)
                .await
                .unwrap()
                .as_ref(),
            b"example"
        );

        let suffix = super::serve(
            &site.0,
            "GET",
            "/wp-includes/js/example.js",
            "",
            None,
            Some(b"bytes=-6"),
        )
        .unwrap();
        assert_eq!(suffix.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(suffix.headers()["content-range"], "bytes 17-22/23");
        assert_eq!(
            axum::body::to_bytes(suffix.into_body(), 1024)
                .await
                .unwrap()
                .as_ref(),
            b"true;\n"
        );

        let oob = super::serve(
            &site.0,
            "GET",
            "/wp-includes/js/example.js",
            "",
            None,
            Some(b"bytes=100-200"),
        )
        .unwrap();
        assert_eq!(oob.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(oob.headers()["content-range"], "bytes */23");
    }

    #[tokio::test]
    async fn asset_cache_edge_hits_gzip_brotli_and_mtime_invalidation() {
        use flate2::read::GzDecoder;
        use std::io::Read;

        let site = Site::new();
        let big_js = "function hello() { return 'wprs'; }\n".repeat(30);
        fs::write(site.0.join("wp-includes/js/big.js"), big_js.as_bytes()).unwrap();

        let cache = AssetCache::new(&site.0);
        let identity = AcceptedEncodings::IDENTITY;
        let gzip_only = AcceptedEncodings::parse(Some(b"gzip"));
        let br_and_gzip = AcceptedEncodings::parse(Some(b"gzip, deflate, br"));
        let gzip_preferred = AcceptedEncodings::parse(Some(b"gzip;q=1.0, br;q=0.5"));

        // Cold edge check misses before first load.
        assert!(
            cache
                .try_serve_edge("GET", "/wp-includes/js/big.js", "", None, None, identity)
                .is_none()
        );
        // First blocking serve populates the cache.
        let first = serve_with_cache(
            &site.0,
            Some(&cache),
            "GET",
            "/wp-includes/js/big.js",
            "",
            None,
            None,
            identity,
        )
        .unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        assert!(first.headers().get(header::CONTENT_ENCODING).is_none());
        assert!(first.headers().get(header::VARY).is_none());
        assert_eq!(
            axum::body::to_bytes(first.into_body(), 65536)
                .await
                .unwrap()
                .as_ref(),
            big_js.as_bytes()
        );

        // Warm edge hit without Accept-Encoding returns exact raw bytes & headers.
        let edge_raw = cache
            .try_serve_edge("GET", "/wp-includes/js/big.js", "", None, None, identity)
            .expect("warm edge hit");
        assert!(edge_raw.headers().get(header::CONTENT_ENCODING).is_none());
        assert!(edge_raw.headers().get(header::VARY).is_none());
        assert_eq!(
            axum::body::to_bytes(edge_raw.into_body(), 65536)
                .await
                .unwrap()
                .as_ref(),
            big_js.as_bytes()
        );

        // Warm edge hit WITH gzip returns valid pre-compressed gzip payload.
        let edge_gz = cache
            .try_serve_edge("GET", "/wp-includes/js/big.js", "", None, None, gzip_only)
            .expect("warm gzip edge hit");
        assert_eq!(edge_gz.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(edge_gz.headers()[header::VARY], "Accept-Encoding");
        let gz_bytes = axum::body::to_bytes(edge_gz.into_body(), 65536)
            .await
            .unwrap();
        assert!(gz_bytes.len() < big_js.len());
        let mut decoder = GzDecoder::new(gz_bytes.as_ref());
        let mut decoded = Vec::new();
        decoder.read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded, big_js.as_bytes());

        // Warm edge hit WITH `gzip, deflate, br` prefers Brotli and round-trips identically.
        let edge_br = cache
            .try_serve_edge("GET", "/wp-includes/js/big.js", "", None, None, br_and_gzip)
            .expect("warm brotli edge hit");
        assert_eq!(edge_br.headers()[header::CONTENT_ENCODING], "br");
        assert_eq!(edge_br.headers()[header::VARY], "Accept-Encoding");
        let br_bytes = axum::body::to_bytes(edge_br.into_body(), 65536)
            .await
            .unwrap();
        assert!(br_bytes.len() < big_js.len());
        let mut br_decoder = brotli::Decompressor::new(br_bytes.as_ref(), 4096);
        let mut br_decoded = Vec::new();
        br_decoder.read_to_end(&mut br_decoded).unwrap();
        assert_eq!(br_decoded, big_js.as_bytes());

        // Q-value preference (`gzip;q=1.0, br;q=0.5`) picks gzip over br.
        let edge_q = cache
            .try_serve_edge(
                "GET",
                "/wp-includes/js/big.js",
                "",
                None,
                None,
                gzip_preferred,
            )
            .expect("warm q-value edge hit");
        assert_eq!(edge_q.headers()[header::CONTENT_ENCODING], "gzip");

        // Range request with br/gzip still serves uncompressed 206 Partial Content.
        let partial = cache
            .try_serve_edge(
                "GET",
                "/wp-includes/js/big.js",
                "",
                None,
                Some(b"bytes=0-15"),
                br_and_gzip,
            )
            .expect("warm range hit");
        assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
        assert!(partial.headers().get(header::CONTENT_ENCODING).is_none());
        assert_eq!(
            axum::body::to_bytes(partial.into_body(), 64)
                .await
                .unwrap()
                .as_ref(),
            &big_js.as_bytes()[..16]
        );

        // Modifying the file on disk invalidates the cached entry via (mtime, len).
        fs::write(
            site.0.join("wp-includes/js/big.js"),
            b"/* updated content with different length */\n",
        )
        .unwrap();
        assert!(
            cache
                .try_serve_edge("GET", "/wp-includes/js/big.js", "", None, None, identity)
                .is_none()
        );
        let reloaded = serve_with_cache(
            &site.0,
            Some(&cache),
            "GET",
            "/wp-includes/js/big.js",
            "",
            None,
            None,
            identity,
        )
        .unwrap();
        assert_eq!(
            axum::body::to_bytes(reloaded.into_body(), 1024)
                .await
                .unwrap()
                .as_ref(),
            b"/* updated content with different length */\n"
        );
    }

    #[test]
    fn custom_theme_and_plugin_assets_are_public_while_sources_stay_private() {
        assert!(public("/wp-content/themes/my-brand/style.css"));
        assert!(public("/wp-content/themes/my-brand/screenshot.png"));
        assert!(public("/wp-content/themes/my-brand/assets/css/app.css"));
        assert!(public("/wp-content/themes/my-brand/assets/js/site.js"));
        assert!(public("/wp-content/plugins/my-plugin/assets/widget.js"));
        assert!(!public("/wp-content/themes/my-brand/theme.json"));
        assert!(!public("/wp-content/themes/my-brand/readme.txt"));
        assert!(!public("/wp-content/themes/my-brand/src/lib.rs"));
        assert!(!public("/wp-content/themes/my-brand/templates/index.html"));
        assert!(!public(
            "/wp-content/themes/my-brand/wprs-cf-json/group.json"
        ));
        assert!(!public("/wp-content/themes/my-brand/acf-json/group.json"));
        assert!(!public("/wp-content/plugins/my-plugin/src/lib.rs"));
        assert!(!public("/wp-content/plugins/my-plugin/target/debug/out.js"));
    }

    #[tokio::test]
    async fn static_files_emit_strong_etag_and_304_on_if_none_match() {
        let site = Site::new();
        let cache = AssetCache::new(&site.0);
        let br_gzip = AcceptedEncodings::parse(Some(b"gzip, br"));

        // Cold load populates cache and emits strong ETag.
        let first = serve_with_cache(
            &site.0,
            Some(&cache),
            "GET",
            "/wp-includes/js/example.js",
            "",
            None,
            None,
            br_gzip,
        )
        .unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let etag = first
            .headers()
            .get(header::ETAG)
            .expect("ETag header present")
            .to_str()
            .unwrap()
            .to_owned();
        assert!(etag.starts_with("\"wprs-") && etag.ends_with('"'));
        // /wp-includes/ JS asset gets immutable Cache-Control even without ?ver=.
        assert_eq!(
            first.headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );

        // Warm edge hit with matching ETag returns 304 Not Modified with empty body.
        for inm in [
            etag.as_str(),
            &format!("W/{etag}"),
            &format!("\"other\", {etag}"),
            "*",
        ] {
            let not_mod = cache
                .try_serve_edge(
                    "GET",
                    "/wp-includes/js/example.js",
                    "",
                    Some(inm.as_bytes()),
                    None,
                    br_gzip,
                )
                .expect("warm 304 edge hit");
            assert_eq!(not_mod.status(), StatusCode::NOT_MODIFIED, "inm={inm}");
            assert_eq!(not_mod.headers()[header::ETAG], etag.as_str());
            assert_eq!(
                not_mod.headers()[header::CACHE_CONTROL],
                "public, max-age=31536000, immutable"
            );
            assert!(
                axum::body::to_bytes(not_mod.into_body(), 1024)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }

        // Non-matching ETag returns full 200 OK.
        let mismatch = cache
            .try_serve_edge(
                "GET",
                "/wp-includes/js/example.js",
                "",
                Some(b"\"stale-etag\""),
                None,
                br_gzip,
            )
            .expect("warm 200 mismatch");
        assert_eq!(mismatch.status(), StatusCode::OK);

        // Unversioned theme CSS gets 24h Cache-Control; ?ver= or /assets/client/ gets immutable.
        assert_eq!(
            file_cache_control(
                is_immutable_asset_path("/wp-content/themes/my-theme/style.css", "css"),
                ""
            ),
            "public, max-age=86400"
        );
        assert_eq!(
            file_cache_control(
                is_immutable_asset_path("/wp-content/themes/my-theme/style.css", "css"),
                "ver=1.2.3"
            ),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            file_cache_control(
                is_immutable_asset_path(
                    "/wp-content/plugins/wprs-commerce/assets/client/blocks/cart.js",
                    "js"
                ),
                ""
            ),
            "public, max-age=31536000, immutable"
        );
    }

    #[tokio::test]
    async fn asset_cache_lazy_compression_only_encodes_requested_variant() {
        let site = Site::new();
        let big_js = "function lazyCompress() { return 'fast'; }\n".repeat(40);
        fs::write(site.0.join("wp-includes/js/lazy.js"), big_js.as_bytes()).unwrap();
        let cache = AssetCache::new(&site.0);

        // Identity load does not populate gzip or brotli variants.
        let _ = serve_with_cache(
            &site.0,
            Some(&cache),
            "GET",
            "/wp-includes/js/lazy.js",
            "",
            None,
            None,
            AcceptedEncodings::IDENTITY,
        )
        .unwrap();
        let file = site.0.join("wp-includes/js/lazy.js");
        let entry = cache.file_shards[shard_for_path(&file)]
            .entries
            .read()
            .unwrap()
            .get(&file)
            .cloned()
            .unwrap();
        assert!(entry.gzip.get().is_none());
        assert!(entry.brotli.get().is_none());

        // Brotli request initializes only brotli, leaving gzip unallocated.
        let br_resp = cache
            .try_serve_edge(
                "GET",
                "/wp-includes/js/lazy.js",
                "",
                None,
                None,
                AcceptedEncodings::parse(Some(b"gzip, br")),
            )
            .unwrap();
        assert_eq!(br_resp.headers()[header::CONTENT_ENCODING], "br");
        assert!(entry.brotli.get().is_some());
        assert!(entry.gzip.get().is_none());

        // Subsequent gzip-only request lazily initializes gzip.
        let gz_resp = cache
            .try_serve_edge(
                "GET",
                "/wp-includes/js/lazy.js",
                "",
                None,
                None,
                AcceptedEncodings::parse(Some(b"gzip")),
            )
            .unwrap();
        assert_eq!(gz_resp.headers()[header::CONTENT_ENCODING], "gzip");
        assert!(entry.gzip.get().is_some());
    }

    #[test]
    fn svg_responses_include_sandbox_csp_and_views_dir_is_blocked() {
        let site = Site::new();
        let uploads = site.0.join("wp-content/uploads/2026");
        fs::create_dir_all(&uploads).unwrap();
        let svg_body =
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>".repeat(10);
        fs::write(uploads.join("logo.svg"), svg_body.as_bytes()).unwrap();

        // Identity response
        let resp = super::serve(
            &site.0,
            "GET",
            "/wp-content/uploads/2026/logo.svg",
            "",
            None,
            None,
        )
        .expect("svg served");
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/svg+xml");
        assert_eq!(resp.headers()["x-content-type-options"], "nosniff");
        assert_eq!(
            resp.headers()["content-security-policy"],
            "default-src 'none'; sandbox"
        );

        // Compressed response
        let gz_resp = serve_with_cache(
            &site.0,
            None,
            "GET",
            "/wp-content/uploads/2026/logo.svg",
            "",
            None,
            None,
            AcceptedEncodings::parse(Some(b"gzip")),
        )
        .expect("gzipped svg served");
        assert_eq!(
            gz_resp.headers()["content-security-policy"],
            "default-src 'none'; sandbox"
        );

        // Range response
        let range_resp = super::serve(
            &site.0,
            "GET",
            "/wp-content/uploads/2026/logo.svg",
            "",
            None,
            Some(b"bytes=0-15"),
        )
        .expect("ranged svg served");
        assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            range_resp.headers()["content-security-policy"],
            "default-src 'none'; sandbox"
        );

        // Non-SVG image does not receive sandbox CSP
        fs::write(uploads.join("pic.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        let png_resp = super::serve(
            &site.0,
            "GET",
            "/wp-content/uploads/2026/pic.png",
            "",
            None,
            None,
        )
        .expect("png served");
        assert!(png_resp.headers().get("content-security-policy").is_none());

        // Remote upload Content-Type cannot override extension with active types
        assert_eq!(
            safe_remote_content_type(Some("text/html; charset=utf-8"), "image/png"),
            "application/octet-stream"
        );
        assert_eq!(
            safe_remote_content_type(Some("image/svg+xml"), "image/png"),
            "application/octet-stream"
        );
        assert_eq!(
            safe_remote_content_type(Some("application/javascript"), "image/jpeg"),
            "application/octet-stream"
        );
        assert_eq!(
            safe_remote_content_type(Some("image/png"), "image/png"),
            "image/png"
        );
        assert_eq!(
            safe_remote_content_type(Some("binary/octet-stream"), "image/png"),
            "image/png"
        );

        // Extension `views/` directories are private
        assert!(!public("/wp-content/themes/mytheme/views/index.txt"));
        assert!(!public("/wp-content/plugins/myplugin/views/template.json"));
        assert!(public("/wp-content/themes/mytheme/assets/views/icon.svg"));
    }
}
