//! Strictly-coherent, sharded anonymous full-page HTTP response micro-cache
//! with single-flight anti-stampede coalescing, granular write-coherent
//! invalidation, and pre-compressed Brotli (`br`) + gzip variants.
//!
//! Opt-in (`[cache] page_cache = true`, default `false`). Only caches anonymous
//! `GET`/`HEAD` responses that carry no authentication/commenter/post-password
//! cookies, no `Set-Cookie`, and no `Cache-Control: private` / `no-store`.
//!
//! Every entry records a [`PageEpochStamp`] spanning its [`PageDepMask`]
//! buckets captured *before* request execution. Database writes (reported via
//! `Database::with_write_observer` or [`crate::SharedObjectCache`]) atomically
//! increment only the affected bucket epochs (with `Options` / `Other` / `flush`
//! bumping the global epoch), invalidating affected entries across all 64 shards
//! in O(1) without a global lock while preserving unrelated cached routes.

use crate::shared::{PageBucket, PageDepMask, PageEpochStamp, PageEpochs};
use bytes::Bytes;
use flate2::{Compression, write::GzEncoder};
use foldhash::fast::RandomState;
use hashbrown::{Equivalent, HashMap};
use std::{
    any::Any,
    fmt,
    hash::{Hash, Hasher},
    io::Write,
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::watch;

const NUM_SHARDS: usize = 64;
const SHARD_MASK: usize = NUM_SHARDS - 1;
/// Skip caching responses larger than 4 MiB to keep memory bounded.
const MAX_CACHEABLE_BODY_BYTES: usize = 4 * 1024 * 1024;
/// Minimum payload size eligible for gzip / Brotli compression.
pub const MIN_GZIP_BYTES: usize = 256;
/// Alias for [`MIN_GZIP_BYTES`].
pub const MIN_COMPRESS_BYTES: usize = MIN_GZIP_BYTES;
/// Fast Brotli quality for dynamic page-cache pre-compression (paid once on cache
/// fill, served zero-copy on subsequent hits).
pub const PAGE_CACHE_BROTLI_QUALITY: u32 = 5;
/// Ultra-fast Brotli quality for on-the-fly dynamic responses (wp-admin, REST,
/// search, uncached HTML): ~8-10x faster CPU than quality 5 while staying smaller
/// than gzip.
pub const DYNAMIC_BROTLI_QUALITY: u32 = 1;
/// Brotli LZ77 window size (`lgwin = 22`, 4 MiB standard HTTP window).
const BROTLI_LGWIN: u32 = 22;

/// Negotiated HTTP `Content-Encoding` representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentEncoding {
    Identity,
    Gzip,
    Brotli,
}

impl ContentEncoding {
    #[inline]
    pub const fn header_value(self) -> Option<&'static str> {
        match self {
            Self::Identity => None,
            Self::Gzip => Some("gzip"),
            Self::Brotli => Some("br"),
        }
    }
}

/// Parsed client `Accept-Encoding` preferences for `br` and `gzip` per RFC 9110 §12.5.3.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AcceptedEncodings {
    /// Positive q-value for `br` (`0.0` if absent or explicitly `q=0`).
    pub br_q: f32,
    /// Positive q-value for `gzip` / `x-gzip` (`0.0` if absent or explicitly `q=0`).
    pub gzip_q: f32,
}

impl AcceptedEncodings {
    pub const IDENTITY: Self = Self {
        br_q: 0.0,
        gzip_q: 0.0,
    };

    /// Parse an HTTP `Accept-Encoding` header per RFC 9110 §12.5.3.
    ///
    /// Strict parity invariant: absent header or `identity` returns
    /// [`Self::IDENTITY`], guaranteeing uncompressed raw bytes and unmodified
    /// headers.
    pub fn parse(header: Option<&[u8]>) -> Self {
        let Some(raw) = header else {
            return Self::IDENTITY;
        };
        let Ok(text) = std::str::from_utf8(raw) else {
            return Self::IDENTITY;
        };
        let mut br: Option<f32> = None;
        let mut gzip: Option<f32> = None;
        for part in text.split(',') {
            let mut segments = part.split(';');
            let coding = segments.next().unwrap_or("").trim();
            if coding.is_empty() {
                continue;
            }
            let is_br = coding.eq_ignore_ascii_case("br");
            let is_gzip =
                coding.eq_ignore_ascii_case("gzip") || coding.eq_ignore_ascii_case("x-gzip");
            if !is_br && !is_gzip {
                continue;
            }
            let mut q: f32 = 1.0;
            let mut valid = true;
            for param in segments {
                let param = param.trim();
                if let Some((name, val)) = param.split_once('=')
                    && name.trim().eq_ignore_ascii_case("q")
                {
                    match val.trim().parse::<f32>() {
                        Ok(parsed) if parsed.is_finite() && (0.0..=1.0).contains(&parsed) => {
                            q = parsed;
                        }
                        _ => {
                            valid = false;
                        }
                    }
                    break;
                }
            }
            if !valid {
                continue;
            }
            if is_br {
                br = Some(br.map_or(q, |prev| prev.max(q)));
            } else if is_gzip {
                gzip = Some(gzip.map_or(q, |prev| prev.max(q)));
            }
        }
        Self {
            br_q: br.unwrap_or(0.0),
            gzip_q: gzip.unwrap_or(0.0),
        }
    }

    #[inline]
    pub fn accepts_any(self) -> bool {
        self.br_q > 0.0 || self.gzip_q > 0.0
    }

    /// Select the highest-priority available encoding (`br` preferred over `gzip`
    /// on equal q-values).
    #[inline]
    pub fn choose(self, has_br: bool, has_gzip: bool) -> ContentEncoding {
        let br = if has_br { self.br_q } else { 0.0 };
        let gz = if has_gzip { self.gzip_q } else { 0.0 };
        if br <= 0.0 && gz <= 0.0 {
            ContentEncoding::Identity
        } else if br >= gz {
            ContentEncoding::Brotli
        } else {
            ContentEncoding::Gzip
        }
    }
}

/// Configuration for [`PageCache`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageCacheConfig {
    /// Maximum cached responses across all shards before eviction.
    pub max_entries: usize,
    /// Entry TTL in seconds (`0` disables TTL expiry; entries still invalidate
    /// immediately on any relevant database write epoch bump).
    pub ttl_secs: u64,
}

impl Default for PageCacheConfig {
    fn default() -> Self {
        Self {
            max_entries: 1_000,
            ttl_secs: 60,
        }
    }
}

/// Snapshot of [`PageCache`] runtime counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageCacheStats {
    pub hits: u64,
    pub hits_304: u64,
    pub misses: u64,
    pub coalesced: u64,
    pub stores: u64,
    pub bypasses: u64,
    pub entries: usize,
    pub max_entries: usize,
    pub ttl_secs: u64,
    pub evictions: u64,
    pub write_epoch: u64,
}

#[inline]
fn hash_host_ci<H: Hasher>(host: &str, state: &mut H) {
    let bytes = host.as_bytes();
    if !bytes.iter().any(u8::is_ascii_uppercase) {
        bytes.hash(state);
        return;
    }
    let mut stack = [0u8; 256];
    if bytes.len() <= stack.len() {
        for (dst, &src) in stack.iter_mut().zip(bytes) {
            *dst = src.to_ascii_lowercase();
        }
        stack[..bytes.len()].hash(state);
    } else {
        let lower = host.to_ascii_lowercase();
        lower.as_bytes().hash(state);
    }
}

/// Canonical cache key for an anonymous `GET`/`HEAD` response.
#[derive(Clone, Debug, Eq)]
pub struct PageCacheKey {
    pub host: String,
    pub is_ssl: bool,
    pub path: String,
    pub query: String,
    pub mobile: bool,
    pub ie: Option<bool>,
    pub origin: Vec<u8>,
    pub accept: Vec<u8>,
}

impl PartialEq for PageCacheKey {
    fn eq(&self, other: &Self) -> bool {
        self.is_ssl == other.is_ssl
            && self.mobile == other.mobile
            && self.ie == other.ie
            && self.path == other.path
            && self.query == other.query
            && self.host.eq_ignore_ascii_case(&other.host)
            && self.origin == other.origin
            && self.accept == other.accept
    }
}

impl Hash for PageCacheKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_host_ci(&self.host, state);
        self.is_ssl.hash(state);
        self.path.hash(state);
        self.query.hash(state);
        self.mobile.hash(state);
        self.ie.hash(state);
        self.origin.as_slice().hash(state);
        self.accept.as_slice().hash(state);
    }
}

impl PageCacheKey {
    #[inline]
    pub fn as_ref(&self) -> PageCacheKeyRef<'_> {
        PageCacheKeyRef {
            host: &self.host,
            is_ssl: self.is_ssl,
            path: &self.path,
            query: &self.query,
            mobile: self.mobile,
            ie: self.ie,
            origin: &self.origin,
            accept: &self.accept,
        }
    }
}

/// Zero-allocation borrowed lookup view of [`PageCacheKey`].
#[derive(Clone, Copy, Debug)]
pub struct PageCacheKeyRef<'a> {
    pub host: &'a str,
    pub is_ssl: bool,
    pub path: &'a str,
    pub query: &'a str,
    pub mobile: bool,
    pub ie: Option<bool>,
    pub origin: &'a [u8],
    pub accept: &'a [u8],
}

impl PageCacheKeyRef<'_> {
    pub fn to_owned_key(self) -> PageCacheKey {
        PageCacheKey {
            host: self.host.to_ascii_lowercase(),
            is_ssl: self.is_ssl,
            path: self.path.to_owned(),
            query: self.query.to_owned(),
            mobile: self.mobile,
            ie: self.ie,
            origin: self.origin.to_vec(),
            accept: self.accept.to_vec(),
        }
    }
}

impl Hash for PageCacheKeyRef<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_host_ci(self.host, state);
        self.is_ssl.hash(state);
        self.path.hash(state);
        self.query.hash(state);
        self.mobile.hash(state);
        self.ie.hash(state);
        self.origin.hash(state);
        self.accept.hash(state);
    }
}

impl Equivalent<PageCacheKey> for PageCacheKeyRef<'_> {
    #[inline]
    fn equivalent(&self, key: &PageCacheKey) -> bool {
        self.is_ssl == key.is_ssl
            && self.mobile == key.mobile
            && self.ie == key.ie
            && self.path == key.path
            && self.query == key.query
            && self.host.eq_ignore_ascii_case(&key.host)
            && self.origin == key.origin.as_slice()
            && self.accept == key.accept.as_slice()
    }
}

/// Cached immutable HTTP response payload shared zero-copy across concurrent readers.
///
/// Gzip and Brotli representations are compressed lazily on first demand for
/// each encoding via per-variant [`OnceLock`]s, so cache fills, single-flight
/// leaders, and `identity` clients pay zero compression CPU.
#[derive(Clone)]
pub struct CachedHttpResponse {
    pub status: u16,
    pub headers: Arc<Vec<(String, String)>>,
    pub body: Bytes,
    compressible: bool,
    gzip: Arc<OnceLock<Option<Bytes>>>,
    brotli: Arc<OnceLock<Option<Bytes>>>,
    pub etag: Arc<str>,
    prebuilt: Arc<OnceLock<Arc<dyn Any + Send + Sync>>>,
}

impl fmt::Debug for CachedHttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CachedHttpResponse")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .field("body_len", &self.body.len())
            .field("compressible", &self.compressible)
            .field(
                "gzip_len",
                &self.gzip.get().and_then(Option::as_ref).map(Bytes::len),
            )
            .field(
                "brotli_len",
                &self.brotli.get().and_then(Option::as_ref).map(Bytes::len),
            )
            .field("etag", &self.etag)
            .finish()
    }
}

impl CachedHttpResponse {
    /// Returns true when the response headers and body size allow on-demand
    /// gzip / Brotli compression.
    #[inline]
    pub fn is_compressible(&self) -> bool {
        self.compressible
    }

    /// Returns the lazily-computed gzip representation of [`Self::body`],
    /// compressing at most once across all concurrent readers.
    pub fn get_or_init_gzip(&self) -> Option<&Bytes> {
        if !self.compressible {
            return None;
        }
        self.gzip
            .get_or_init(|| gzip_compress_bytes(&self.body, Compression::new(4)))
            .as_ref()
    }

    /// Returns the lazily-computed Brotli representation of [`Self::body`],
    /// compressing at most once across all concurrent readers.
    pub fn get_or_init_brotli(&self) -> Option<&Bytes> {
        if !self.compressible {
            return None;
        }
        self.brotli
            .get_or_init(|| brotli_compress_bytes(&self.body, PAGE_CACHE_BROTLI_QUALITY))
            .as_ref()
    }

    /// Returns true if the gzip variant has already been materialized.
    #[inline]
    pub fn is_gzip_cached(&self) -> bool {
        self.gzip.get().is_some()
    }

    /// Returns true if the Brotli variant has already been materialized.
    #[inline]
    pub fn is_brotli_cached(&self) -> bool {
        self.brotli.get().is_some()
    }

    /// Lazily attach and share a pre-parsed edge representation (e.g. pre-built
    /// `http::HeaderName` / `http::HeaderValue` lists) across all readers of
    /// this cached entry.
    pub fn get_or_init_prebuilt<T: Send + Sync + 'static>(
        &self,
        init: impl FnOnce() -> T,
    ) -> Option<Arc<T>> {
        let erased = self
            .prebuilt
            .get_or_init(|| Arc::new(init()) as Arc<dyn Any + Send + Sync>);
        Arc::downcast::<T>(Arc::clone(erased)).ok()
    }
}

/// Result of a [`PageCache::lookup`] call.
#[derive(Clone, Debug)]
pub enum PageCacheLookup {
    Hit(CachedHttpResponse),
    NotModified {
        etag: Arc<str>,
        headers: Arc<Vec<(String, String)>>,
    },
    Miss,
}

/// Outcome broadcast by a single-flight leader to all waiting followers.
#[derive(Clone, Debug)]
pub enum FlightOutcome {
    /// Leader rendered a cacheable response and stored it in [`PageCache`].
    Cached(CachedHttpResponse),
    /// Leader did not cache the response (non-cacheable headers/status, write
    /// invalidation raced during render, or leader panicked/cancelled).
    /// Followers fall through to execute normally.
    Bypass,
}

/// Result of [`PageCache::acquire_flight`] on a cache miss.
pub enum FlightSlot {
    /// Another leader finished just before we acquired the slot; serve the warm hit.
    Hit(CachedHttpResponse),
    /// Another leader finished and the caller's `If-None-Match` matches.
    NotModified {
        etag: Arc<str>,
        headers: Arc<Vec<(String, String)>>,
    },
    /// This caller is the single leader responsible for rendering and completing
    /// the flight. Dropping the guard without calling `finish_store` wakes all
    /// followers with [`FlightOutcome::Bypass`].
    Leader(FlightGuard),
    /// Another caller is already rendering this key; await the leader's result.
    Follower(FlightWaiter),
    /// Caching is disabled (`max_entries == 0`); proceed without coalescing.
    Disabled,
}

/// Async waiter held by coalesced followers of an in-flight miss.
pub struct FlightWaiter {
    rx: watch::Receiver<Option<FlightOutcome>>,
}

impl FlightWaiter {
    /// Wait asynchronously until the leader finishes (or drops/panics).
    pub async fn wait(mut self) -> FlightOutcome {
        loop {
            if let Some(outcome) = self.rx.borrow_and_update().clone() {
                return outcome;
            }
            if self.rx.changed().await.is_err() {
                return FlightOutcome::Bypass;
            }
        }
    }
}

/// RAII drop guard held by the single-flight leader.
///
/// Guarantees that panics, early returns, non-cacheable responses, and cancelled
/// futures ALWAYS remove the in-flight entry and wake all waiting followers so
/// no follower can ever deadlock.
pub struct FlightGuard {
    cache: Arc<PageCache>,
    shard_idx: usize,
    id: u64,
    key: Option<PageCacheKey>,
    expected_stamp: PageEpochStamp,
    tx: Option<watch::Sender<Option<FlightOutcome>>>,
    completed: bool,
}

impl FlightGuard {
    #[inline]
    pub fn expected_stamp(&self) -> PageEpochStamp {
        self.expected_stamp
    }

    #[inline]
    pub fn is_stamp_valid(&self) -> bool {
        self.cache.is_stamp_valid(&self.expected_stamp)
    }

    /// Store a cacheable response and wake all coalesced followers with it.
    /// If storing is skipped (e.g. a concurrent write bumped a relevant epoch or
    /// the response is uncacheable), wakes followers with [`FlightOutcome::Bypass`].
    pub fn finish_store(
        mut self,
        status: u16,
        headers: Vec<(String, String)>,
        body: impl Into<Bytes>,
    ) -> Option<CachedHttpResponse> {
        let Some(key) = self.key.clone() else {
            self.complete(FlightOutcome::Bypass);
            return None;
        };
        let stored = self
            .cache
            .store_with_stamp(key, status, headers, body, self.expected_stamp);
        match stored {
            Some(cached) => {
                self.complete(FlightOutcome::Cached(cached.clone()));
                Some(cached)
            }
            None => {
                self.complete(FlightOutcome::Bypass);
                None
            }
        }
    }

    /// Explicitly complete the flight without caching, waking all followers to
    /// fall through and render normally.
    pub fn finish_bypass(mut self) {
        self.complete(FlightOutcome::Bypass);
    }

    fn complete(&mut self, outcome: FlightOutcome) {
        if self.completed {
            return;
        }
        self.completed = true;
        if let Some(key) = self.key.take() {
            let shard = &self.cache.shards[self.shard_idx];
            let mut in_flight = shard
                .in_flight
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if in_flight.get(&key).is_some_and(|slot| slot.id == self.id) {
                in_flight.remove(&key);
            }
        }
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(outcome));
        }
    }
}

impl Drop for FlightGuard {
    fn drop(&mut self) {
        self.complete(FlightOutcome::Bypass);
    }
}

struct InFlightEntry {
    id: u64,
    tx: watch::Sender<Option<FlightOutcome>>,
}

struct PageEntry {
    response: CachedHttpResponse,
    stamp: PageEpochStamp,
    inserted_at: Instant,
    seq: u64,
}

impl PageEntry {
    #[inline]
    fn is_expired(&self, ttl: Option<Duration>) -> bool {
        ttl.is_some_and(|limit| self.inserted_at.elapsed() >= limit)
    }
}

#[repr(align(64))]
struct PageShard {
    entries: RwLock<HashMap<PageCacheKey, PageEntry, RandomState>>,
    in_flight: Mutex<HashMap<PageCacheKey, InFlightEntry, RandomState>>,
    hits: AtomicU64,
    hits_304: AtomicU64,
    misses: AtomicU64,
    coalesced: AtomicU64,
}

impl Default for PageShard {
    fn default() -> Self {
        Self {
            entries: RwLock::new(HashMap::with_hasher(RandomState::default())),
            in_flight: Mutex::new(HashMap::with_hasher(RandomState::default())),
            hits: AtomicU64::new(0),
            hits_304: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            coalesced: AtomicU64::new(0),
        }
    }
}

#[repr(align(64))]
struct WriteCounters {
    entry_count: AtomicUsize,
    evict_cursor: AtomicUsize,
    seq: AtomicU64,
    flight_seq: AtomicU64,
    stores: AtomicU64,
    bypasses: AtomicU64,
    evictions: AtomicU64,
    disabled_misses: AtomicU64,
}

impl Default for WriteCounters {
    fn default() -> Self {
        Self {
            entry_count: AtomicUsize::new(0),
            evict_cursor: AtomicUsize::new(0),
            seq: AtomicU64::new(0),
            flight_seq: AtomicU64::new(0),
            stores: AtomicU64::new(0),
            bypasses: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
            disabled_misses: AtomicU64::new(0),
        }
    }
}

fn hash_key_ref(key: &PageCacheKeyRef<'_>) -> usize {
    struct FnvHasher(u64);
    impl Hasher for FnvHasher {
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
    let mut h = FnvHasher(0xcbf2_9ce4_8422_2325);
    key.hash(&mut h);
    (h.finish() as usize) & SHARD_MASK
}

/// Fast 128-bit content fingerprint formatted as an HTTP ETag (`"wprs-..."`).
pub fn compute_etag(status: u16, body: &[u8]) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325 ^ u64::from(status);
    let mut h2: u64 = 0x9e37_79b9_7f4a_7c15 ^ (body.len() as u64);
    let (chunks, remainder) = body.as_chunks::<8>();
    for chunk in chunks {
        let word = u64::from_le_bytes(*chunk);
        h1 ^= word;
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3).rotate_left(13);
        h2 = h2
            .wrapping_add(word.wrapping_mul(0xbf58_476d_1ce4_e5b9))
            .rotate_right(17);
    }
    for &b in remainder {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        h2 ^= u64::from(b).wrapping_mul(0x94d0_49bb_1331_11eb);
        h2 = h2.rotate_left(7);
    }
    h1 ^= h1 >> 30;
    h1 = h1.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h1 ^= h1 >> 27;
    h2 ^= h2 >> 30;
    h2 = h2.wrapping_mul(0x94d0_49bb_1331_11eb);
    h2 ^= h2 >> 31;
    format!("\"wprs-{:x}-{h1:016x}{h2:016x}\"", body.len())
}

/// Returns true if an `If-None-Match` header value matches `etag` using HTTP
/// weak comparison (RFC 9110 §13.1.2).
pub fn if_none_match_matches(if_none_match: &[u8], etag: &str) -> bool {
    let Ok(header) = std::str::from_utf8(if_none_match) else {
        return false;
    };
    fn normalize(tag: &str) -> &str {
        let t = tag.trim();
        t.strip_prefix("W/")
            .or_else(|| t.strip_prefix("w/"))
            .unwrap_or(t)
    }
    let target = normalize(etag);
    for part in header.split(',') {
        let trimmed = part.trim();
        if trimmed == "*" || (!trimmed.is_empty() && normalize(trimmed) == target) {
            return true;
        }
    }
    false
}

#[inline]
fn starts_with_ascii_icase(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

#[inline]
fn ends_with_ascii_icase(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len()
        && s.as_bytes()[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

#[inline]
fn contains_ascii_icase(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    !n.is_empty() && h.len() >= n.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// Returns true iff `Accept-Encoding` explicitly allows `gzip` (or `x-gzip`)
/// with a positive q-value (RFC 9110 §12.5.3). Absent header, `identity`, or
/// `gzip;q=0` returns `false`.
pub fn accepts_gzip(header: Option<&[u8]>) -> bool {
    AcceptedEncodings::parse(header).gzip_q > 0.0
}

/// Returns true iff `Accept-Encoding` explicitly allows `br` with a positive
/// q-value (RFC 9110 §12.5.3). Absent header, `identity`, or `br;q=0` returns `false`.
pub fn accepts_br(header: Option<&[u8]>) -> bool {
    AcceptedEncodings::parse(header).br_q > 0.0
}

/// Returns true when a `Content-Type` header names a text/JSON/XML/JS/CSS/SVG
/// payload that benefits from gzip / Brotli compression.
pub fn is_compressible_content_type(content_type: &str) -> bool {
    let mime = content_type.split(';').next().unwrap_or("").trim();
    if mime.is_empty() {
        return false;
    }
    starts_with_ascii_icase(mime, "text/")
        || mime.eq_ignore_ascii_case("application/json")
        || mime.eq_ignore_ascii_case("application/javascript")
        || mime.eq_ignore_ascii_case("application/x-javascript")
        || mime.eq_ignore_ascii_case("application/xml")
        || mime.eq_ignore_ascii_case("image/svg+xml")
        || ends_with_ascii_icase(mime, "+json")
        || ends_with_ascii_icase(mime, "+xml")
}

/// Compress `body` with gzip at `level` when `body.len() >= MIN_GZIP_BYTES`
/// and compression actually shrinks the payload.
pub fn gzip_compress_bytes(body: &[u8], level: Compression) -> Option<Bytes> {
    if body.len() < MIN_GZIP_BYTES {
        return None;
    }
    let mut encoder = GzEncoder::new(Vec::with_capacity(body.len() / 2), level);
    encoder.write_all(body).ok()?;
    let compressed = encoder.finish().ok()?;
    if compressed.len() < body.len() {
        Some(Bytes::from(compressed))
    } else {
        None
    }
}

/// Compress `body` with pure-Rust Brotli at `quality` when
/// `body.len() >= MIN_COMPRESS_BYTES` and compression actually shrinks the payload.
pub fn brotli_compress_bytes(body: &[u8], quality: u32) -> Option<Bytes> {
    if body.len() < MIN_COMPRESS_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() / 2);
    {
        let mut encoder = brotli::CompressorWriter::new(&mut out, 4096, quality, BROTLI_LGWIN);
        encoder.write_all(body).ok()?;
        encoder.flush().ok()?;
    }
    if out.len() < body.len() {
        Some(Bytes::from(out))
    } else {
        None
    }
}

/// Returns true when a cacheable HTTP response is eligible for on-demand
/// gzip / Brotli compression (uncompressed, transformable, compressible MIME,
/// and at least [`MIN_COMPRESS_BYTES`] bytes).
fn is_response_compressible(headers: &[(String, String)], body: &[u8]) -> bool {
    if body.len() < MIN_COMPRESS_BYTES {
        return false;
    }
    let mut compressible = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("content-encoding") {
            return false;
        }
        if name.eq_ignore_ascii_case("cache-control") && contains_ascii_icase(value, "no-transform")
        {
            return false;
        }
        if name.eq_ignore_ascii_case("content-type") && is_compressible_content_type(value) {
            compressible = true;
        }
    }
    compressible
}

fn decode_rest_route_param(raw: &str) -> String {
    if !raw.as_bytes().contains(&b'%') && !raw.as_bytes().contains(&b'+') {
        return raw.to_owned();
    }
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Classify the minimal safe [`PageDepMask`] for an anonymous cacheable request.
///
/// Strict safety rule: whenever a route could render arbitrary post content,
/// dynamic blocks, widgets, or `_embed` relations, fall back to [`PageDepMask::ALL`]
/// so no stale byte can ever be served.
pub fn classify_page_dep_mask(path: &str, query: &str) -> PageDepMask {
    let mut query_rest_route: Option<String> = None;
    let mut has_post_param = false;
    if !query.is_empty() {
        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (name, val) = pair.split_once('=').unwrap_or((pair, ""));
            if name == "_embed" {
                return PageDepMask::ALL;
            }
            if name == "post" {
                has_post_param = true;
            }
            if name == "rest_route" && !val.is_empty() {
                query_rest_route = Some(decode_rest_route_param(val));
            }
        }
    }

    let rest_route_owned: Option<String> = if path == "/wp-json" || path == "/wp-json/" {
        Some(String::from("/"))
    } else if let Some(rest) = path.strip_prefix("/wp-json/") {
        Some(format!("/{rest}"))
    } else {
        query_rest_route
    };

    if let Some(route_raw) = rest_route_owned.as_deref() {
        let route = route_raw.trim_end_matches('/');
        if route.is_empty() {
            // REST index reads site options + optional site_icon/site_logo attachment.
            return PageDepMask::OPTIONS | PageDepMask::POSTS;
        }
        if route == "/wp/v2/types"
            || route.starts_with("/wp/v2/types/")
            || route == "/wp/v2/taxonomies"
            || route.starts_with("/wp/v2/taxonomies/")
            || route == "/wp/v2/statuses"
            || route.starts_with("/wp/v2/statuses/")
        {
            return PageDepMask::OPTIONS;
        }
        if route == "/wp/v2/categories"
            || route.starts_with("/wp/v2/categories/")
            || route == "/wp/v2/tags"
            || route.starts_with("/wp/v2/tags/")
        {
            return if has_post_param {
                PageDepMask::TERMS | PageDepMask::POSTS | PageDepMask::OPTIONS
            } else {
                PageDepMask::TERMS | PageDepMask::OPTIONS
            };
        }
        if route == "/wp/v2/users" || route.starts_with("/wp/v2/users/") {
            // Anonymous /wp/v2/users filters by has_published_posts (wp_posts).
            return PageDepMask::USERS | PageDepMask::POSTS | PageDepMask::OPTIONS;
        }
        if route == "/wp/v2/media" || route.starts_with("/wp/v2/media/") {
            return PageDepMask::POSTS | PageDepMask::OPTIONS;
        }
        if route == "/wp/v2/comments" || route.starts_with("/wp/v2/comments/") {
            return PageDepMask::COMMENTS
                | PageDepMask::POSTS
                | PageDepMask::USERS
                | PageDepMask::OPTIONS;
        }
        if route == "/wp/v2/posts"
            || route.starts_with("/wp/v2/posts/")
            || route == "/wp/v2/pages"
            || route.starts_with("/wp/v2/pages/")
        {
            return PageDepMask::POSTS
                | PageDepMask::COMMENTS
                | PageDepMask::TERMS
                | PageDepMask::USERS
                | PageDepMask::OPTIONS;
        }
        return PageDepMask::ALL;
    }

    if path == "/robots.txt" {
        return PageDepMask::OPTIONS;
    }
    if path == "/wp-sitemap.xml" {
        return PageDepMask::POSTS | PageDepMask::TERMS | PageDepMask::USERS | PageDepMask::OPTIONS;
    }
    if path.starts_with("/wp-sitemap-users-") {
        return PageDepMask::USERS | PageDepMask::POSTS | PageDepMask::OPTIONS;
    }
    if path.starts_with("/wp-sitemap-taxonomies-") {
        return PageDepMask::TERMS | PageDepMask::OPTIONS;
    }
    if path.starts_with("/wp-sitemap-posts-") {
        return PageDepMask::POSTS | PageDepMask::OPTIONS;
    }

    PageDepMask::ALL
}

/// Returns true when a cookie name marks a session/commenter/post-password
/// request that must bypass anonymous full-page caching.
#[inline]
pub fn is_uncacheable_cookie_name(name: &[u8]) -> bool {
    (name.starts_with(b"wordpress_") && name != b"wordpress_test_cookie")
        || name.starts_with(b"comment_author_")
        || name.starts_with(b"wp-postpass_")
        || name.starts_with(b"wp-settings-")
        || name.starts_with(b"wordpressuser_")
        || name.starts_with(b"wordpresspass_")
        || name.starts_with(b"wprs_cart")
        || name.starts_with(b"wprs_commerce_")
        || name.starts_with(b"woocommerce_items_in_cart")
        || name.starts_with(b"woocommerce_cart_hash")
        || name.starts_with(b"wp_woocommerce_session_")
}

/// Allocation-free request eligibility check (caller supplies whether any
/// uncacheable WordPress auth/commenter/post-password cookie was seen).
pub fn is_request_cacheable_parts(
    method: &str,
    path: &str,
    query: &str,
    has_uncacheable_cookie: bool,
    authorization: bool,
    wp_nonce: bool,
    method_override: bool,
) -> bool {
    if method != "GET" && method != "HEAD" {
        return false;
    }
    if has_uncacheable_cookie || authorization || wp_nonce || method_override {
        return false;
    }
    // Reject uncacheable core entry points at root, with duplicate leading slashes,
    // or under subdirectory multisite prefixes (e.g. `/site2/wp-admin`, `/site2/wp-cron.php`).
    let mut segs = path.split('/').filter(|s| !s.is_empty());
    let first = segs.next();
    let second = segs.next();
    let is_uncacheable_seg = |seg: &str| {
        seg.eq_ignore_ascii_case("wp-admin")
            || seg.eq_ignore_ascii_case("__wprs")
            || seg.eq_ignore_ascii_case("wp-login.php")
            || seg.eq_ignore_ascii_case("wp-cron.php")
            || seg.eq_ignore_ascii_case("xmlrpc.php")
            || seg.eq_ignore_ascii_case("wp-comments-post.php")
            || seg.eq_ignore_ascii_case("wp-signup.php")
            || seg.eq_ignore_ascii_case("wp-activate.php")
            || seg.eq_ignore_ascii_case("wp-trackback.php")
            || seg.eq_ignore_ascii_case("cart")
            || seg.eq_ignore_ascii_case("checkout")
            || seg.eq_ignore_ascii_case("my-account")
    };
    if query
        .split('&')
        .any(|kv| kv.starts_with("add-to-cart=") || kv.starts_with("remove_item="))
    {
        return false;
    }
    if first.is_some_and(is_uncacheable_seg) || second.is_some_and(is_uncacheable_seg) {
        return false;
    }
    // Bypass preview, customizer, and nonce-bearing URLs.
    if !query.is_empty() {
        for pair in query.split('&') {
            let name = pair.split('=').next().unwrap_or(pair);
            if matches!(
                name,
                "preview"
                    | "preview_id"
                    | "preview_nonce"
                    | "customize_changeset_uuid"
                    | "customize_theme"
                    | "_wpnonce"
                    | "_method"
            ) {
                return false;
            }
        }
    }
    true
}

/// Returns true when a request is eligible for anonymous page caching.
#[allow(clippy::too_many_arguments)]
pub fn is_request_cacheable(
    method: &str,
    path: &str,
    query: &str,
    cookies: &[(Vec<u8>, Vec<u8>)],
    authorization: bool,
    wp_nonce: bool,
    method_override: bool,
) -> bool {
    let has_uncacheable_cookie = cookies
        .iter()
        .any(|(name, _)| is_uncacheable_cookie_name(name));
    is_request_cacheable_parts(
        method,
        path,
        query,
        has_uncacheable_cookie,
        authorization,
        wp_nonce,
        method_override,
    )
}

/// Returns true when a rendered response is safe to store in [`PageCache`].
pub fn is_response_cacheable(status: u16, headers: &[(String, String)], body_len: usize) -> bool {
    if !matches!(status, 200 | 301 | 404) {
        return false;
    }
    if body_len > MAX_CACHEABLE_BODY_BYTES {
        return false;
    }
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("set-cookie") {
            return false;
        }
        if name.eq_ignore_ascii_case("cache-control")
            && (contains_ascii_icase(value, "private")
                || contains_ascii_icase(value, "no-store")
                || contains_ascii_icase(value, "no-cache")
                || value.split(',').any(|dir| {
                    let d = dir.trim();
                    d.eq_ignore_ascii_case("max-age=0") || d.eq_ignore_ascii_case("s-maxage=0")
                }))
        {
            return false;
        }
    }
    true
}

/// 64-shard, granular-epoch-invalidated, single-flight anonymous HTTP response cache.
pub struct PageCache {
    config: PageCacheConfig,
    ttl: Option<Duration>,
    epochs: Arc<PageEpochs>,
    external_write_epoch: Option<Arc<AtomicU64>>,
    shards: [PageShard; NUM_SHARDS],
    counters: WriteCounters,
}

impl fmt::Debug for PageCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageCache")
            .field("config", &self.config)
            .field("stats", &self.stats())
            .finish()
    }
}

impl PageCache {
    /// Construct a page cache driven by an optional legacy global `write_epoch`.
    /// Prefer [`Self::with_epochs`] to share granular per-bucket [`PageEpochs`]
    /// with [`crate::SharedObjectCache`].
    pub fn new(config: PageCacheConfig, write_epoch: Option<Arc<AtomicU64>>) -> Self {
        let ttl = (config.ttl_secs > 0).then(|| Duration::from_secs(config.ttl_secs));
        let (epochs, external_write_epoch) = match write_epoch {
            Some(arc) => (
                Arc::new(PageEpochs::with_write_epoch(Arc::clone(&arc))),
                Some(arc),
            ),
            None => (Arc::new(PageEpochs::new()), None),
        };
        Self {
            config,
            ttl,
            epochs,
            external_write_epoch,
            shards: std::array::from_fn(|_| PageShard::default()),
            counters: WriteCounters::default(),
        }
    }

    /// Construct a page cache sharing granular [`PageEpochs`] with
    /// [`crate::SharedObjectCache`].
    pub fn with_epochs(config: PageCacheConfig, epochs: Option<Arc<PageEpochs>>) -> Self {
        let ttl = (config.ttl_secs > 0).then(|| Duration::from_secs(config.ttl_secs));
        Self {
            config,
            ttl,
            epochs: epochs.unwrap_or_else(|| Arc::new(PageEpochs::new())),
            external_write_epoch: None,
            shards: std::array::from_fn(|_| PageShard::default()),
            counters: WriteCounters::default(),
        }
    }

    #[inline]
    pub fn current_epoch(&self) -> u64 {
        self.epochs.write_epoch()
    }

    #[inline]
    pub fn current_stamp(&self, mask: PageDepMask) -> PageEpochStamp {
        let mut stamp = self.epochs.snapshot(mask);
        if let Some(ext) = &self.external_write_epoch {
            stamp.external_epoch = ext.load(Ordering::Acquire);
        }
        stamp
    }

    #[inline]
    pub fn is_stamp_valid(&self, stamp: &PageEpochStamp) -> bool {
        if let Some(ext) = &self.external_write_epoch
            && ext.load(Ordering::Acquire) != stamp.external_epoch
        {
            return false;
        }
        self.epochs.is_valid(stamp)
    }

    /// Increment the global epoch, invalidating all cached pages immediately.
    #[inline]
    pub fn invalidate_all(&self) {
        self.epochs.bump_all();
    }

    /// Increment a single dependency bucket (`Options` / `Other` also bump the
    /// global epoch).
    #[inline]
    pub fn invalidate_bucket(&self, bucket: PageBucket) {
        self.epochs.bump_bucket(bucket);
    }

    /// Increment every dependency bucket set in `mask`.
    #[inline]
    pub fn invalidate_mask(&self, mask: PageDepMask) {
        self.epochs.bump_mask(mask);
    }

    /// Granularly invalidate only the buckets affected by `sql` (called when
    /// `PageCache` is active without a `SharedObjectCache`).
    #[inline]
    pub fn invalidate_sql(&self, sql: &str) {
        if let Some(mask) = PageDepMask::from_write_sql(sql) {
            self.epochs.bump_mask(mask);
        }
    }

    #[inline]
    pub fn record_bypass(&self) {
        self.counters.bypasses.fetch_add(1, Ordering::Relaxed);
    }

    /// Zero-allocation lookup using a borrowed [`PageCacheKeyRef`]. If
    /// `if_none_match` matches the cached entry's ETag (and status is 200),
    /// returns [`PageCacheLookup::NotModified`].
    pub fn lookup_ref(
        &self,
        key: &PageCacheKeyRef<'_>,
        if_none_match: Option<&[u8]>,
    ) -> PageCacheLookup {
        if self.config.max_entries == 0 {
            self.counters
                .disabled_misses
                .fetch_add(1, Ordering::Relaxed);
            return PageCacheLookup::Miss;
        }
        let shard = &self.shards[hash_key_ref(key)];
        let guard = shard.entries.read().expect("page cache lock");
        if let Some(entry) = guard.get(key)
            && self.is_stamp_valid(&entry.stamp)
            && !entry.is_expired(self.ttl)
        {
            if entry.response.status == 200
                && let Some(inm) = if_none_match
                && if_none_match_matches(inm, &entry.response.etag)
            {
                shard.hits.fetch_add(1, Ordering::Relaxed);
                shard.hits_304.fetch_add(1, Ordering::Relaxed);
                return PageCacheLookup::NotModified {
                    etag: Arc::clone(&entry.response.etag),
                    headers: Arc::clone(&entry.response.headers),
                };
            }
            shard.hits.fetch_add(1, Ordering::Relaxed);
            return PageCacheLookup::Hit(entry.response.clone());
        }
        shard.misses.fetch_add(1, Ordering::Relaxed);
        PageCacheLookup::Miss
    }

    /// Look up a cached response for `key`. If `if_none_match` matches the
    /// cached entry's ETag (and status is 200), returns
    /// [`PageCacheLookup::NotModified`].
    #[inline]
    pub fn lookup(&self, key: &PageCacheKey, if_none_match: Option<&[u8]>) -> PageCacheLookup {
        self.lookup_ref(&key.as_ref(), if_none_match)
    }

    /// Acquire a single-flight slot on a cache miss so at most ONE leader renders
    /// `key` concurrently while all other callers await the leader's result.
    ///
    /// Re-checks the shard cache under the in-flight mutex to avoid a miss/store
    /// TOCTOU window if a previous leader just populated the entry.
    pub fn acquire_flight(
        self: &Arc<Self>,
        key: PageCacheKey,
        mask: PageDepMask,
        if_none_match: Option<&[u8]>,
    ) -> FlightSlot {
        if self.config.max_entries == 0 {
            return FlightSlot::Disabled;
        }
        let shard_idx = hash_key_ref(&key.as_ref());
        let shard = &self.shards[shard_idx];
        let mut in_flight = shard
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = in_flight.get(&key) {
            let rx = existing.tx.subscribe();
            shard.coalesced.fetch_add(1, Ordering::Relaxed);
            return FlightSlot::Follower(FlightWaiter { rx });
        }
        // Double-check cache before becoming leader in case a previous leader just finished.
        {
            let guard = shard.entries.read().expect("page cache lock");
            if let Some(entry) = guard.get(&key)
                && self.is_stamp_valid(&entry.stamp)
                && !entry.is_expired(self.ttl)
            {
                if entry.response.status == 200
                    && let Some(inm) = if_none_match
                    && if_none_match_matches(inm, &entry.response.etag)
                {
                    shard.hits.fetch_add(1, Ordering::Relaxed);
                    shard.hits_304.fetch_add(1, Ordering::Relaxed);
                    return FlightSlot::NotModified {
                        etag: Arc::clone(&entry.response.etag),
                        headers: Arc::clone(&entry.response.headers),
                    };
                }
                shard.hits.fetch_add(1, Ordering::Relaxed);
                return FlightSlot::Hit(entry.response.clone());
            }
        }
        let expected_stamp = self.current_stamp(mask);
        let id = self
            .counters
            .flight_seq
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        let (tx, _rx) = watch::channel(None);
        in_flight.insert(key.clone(), InFlightEntry { id, tx: tx.clone() });
        drop(in_flight);
        FlightSlot::Leader(FlightGuard {
            cache: Arc::clone(self),
            shard_idx,
            id,
            key: Some(key),
            expected_stamp,
            tx: Some(tx),
            completed: false,
        })
    }

    /// Store a cacheable response using a granular [`PageEpochStamp`]. Attaches an
    /// `ETag` header when one is not already present, pre-compresses compressible
    /// bodies into both `gzip` and `brotli`, and returns the stored
    /// [`CachedHttpResponse`] (or `None` if skipped).
    pub fn store_with_stamp(
        &self,
        key: PageCacheKey,
        status: u16,
        mut headers: Vec<(String, String)>,
        body: impl Into<Bytes>,
        expected_stamp: PageEpochStamp,
    ) -> Option<CachedHttpResponse> {
        let body: Bytes = body.into();
        if self.config.max_entries == 0 || !is_response_cacheable(status, &headers, body.len()) {
            return None;
        }
        if !self.is_stamp_valid(&expected_stamp) {
            return None;
        }
        let existing_etag = headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("etag"))
            .map(|(_, v)| v.clone());
        let etag_str = match existing_etag {
            Some(tag) => tag,
            None => {
                let tag = compute_etag(status, &body);
                headers.push(("ETag".to_owned(), tag.clone()));
                tag
            }
        };
        let compressible = is_response_compressible(&headers, &body);
        let response = CachedHttpResponse {
            status,
            headers: Arc::new(headers),
            body,
            compressible,
            gzip: Arc::new(OnceLock::new()),
            brotli: Arc::new(OnceLock::new()),
            etag: Arc::from(etag_str),
            prebuilt: Arc::new(OnceLock::new()),
        };

        let shard_idx = hash_key_ref(&key.as_ref());
        let max_entries = self.config.max_entries;
        if self.counters.entry_count.load(Ordering::Relaxed) >= max_entries {
            self.evict_until_below(max_entries);
        }

        let shard = &self.shards[shard_idx];
        let mut guard = shard.entries.write().expect("page cache lock");
        if !self.is_stamp_valid(&expected_stamp) {
            return None;
        }
        // Clean stale/expired entries inside this shard before inserting.
        let before = guard.len();
        guard.retain(|_, e| self.is_stamp_valid(&e.stamp) && !e.is_expired(self.ttl));
        let cleaned = before - guard.len();
        if cleaned > 0 {
            self.counters
                .entry_count
                .fetch_sub(cleaned, Ordering::Relaxed);
            self.counters
                .evictions
                .fetch_add(cleaned as u64, Ordering::Relaxed);
        }
        let seq = self
            .counters
            .seq
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        let existed = guard
            .insert(
                key,
                PageEntry {
                    response: response.clone(),
                    stamp: expected_stamp,
                    inserted_at: Instant::now(),
                    seq,
                },
            )
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        self.counters.stores.fetch_add(1, Ordering::Relaxed);
        Some(response)
    }

    /// Backwards-compatible store validated against a global `expected_epoch`
    /// with [`PageDepMask::ALL`]. Prefer [`Self::store_with_stamp`] for granular
    /// dependency tracking.
    pub fn store(
        &self,
        key: PageCacheKey,
        status: u16,
        headers: Vec<(String, String)>,
        body: impl Into<Bytes>,
        expected_epoch: u64,
    ) -> Option<CachedHttpResponse> {
        if self.current_epoch() != expected_epoch {
            return None;
        }
        let mut stamp = self.current_stamp(PageDepMask::ALL);
        if self.external_write_epoch.is_some() {
            stamp.external_epoch = expected_epoch;
        }
        if self.current_epoch() != expected_epoch {
            return None;
        }
        self.store_with_stamp(key, status, headers, body, stamp)
    }

    fn evict_until_below(&self, max_entries: usize) {
        let start = self.counters.evict_cursor.fetch_add(1, Ordering::Relaxed) & SHARD_MASK;
        // Pass 1: drop stale-epoch or TTL-expired entries across shards.
        for step in 0..NUM_SHARDS {
            if self.counters.entry_count.load(Ordering::Relaxed) < max_entries {
                return;
            }
            let idx = (start + step) & SHARD_MASK;
            let mut guard = self.shards[idx].entries.write().expect("page cache lock");
            if guard.is_empty() {
                continue;
            }
            let before = guard.len();
            guard.retain(|_, e| self.is_stamp_valid(&e.stamp) && !e.is_expired(self.ttl));
            let removed = before - guard.len();
            if removed > 0 {
                self.counters
                    .entry_count
                    .fetch_sub(removed, Ordering::Relaxed);
                self.counters
                    .evictions
                    .fetch_add(removed as u64, Ordering::Relaxed);
            }
        }
        // Pass 2: evict oldest entries from populated shards.
        for step in 0..NUM_SHARDS {
            if self.counters.entry_count.load(Ordering::Relaxed) < max_entries {
                return;
            }
            let idx = (start + step) & SHARD_MASK;
            let mut guard = self.shards[idx].entries.write().expect("page cache lock");
            if guard.is_empty() {
                continue;
            }
            let oldest_key = guard
                .iter()
                .min_by_key(|(_, e)| e.seq)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest_key
                && guard.remove(&k).is_some()
            {
                self.counters.entry_count.fetch_sub(1, Ordering::Relaxed);
                self.counters.evictions.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn stats(&self) -> PageCacheStats {
        let mut live = 0usize;
        let mut hits = 0u64;
        let mut hits_304 = 0u64;
        let mut misses = self.counters.disabled_misses.load(Ordering::Relaxed);
        let mut coalesced = 0u64;
        for shard in &self.shards {
            hits += shard.hits.load(Ordering::Relaxed);
            hits_304 += shard.hits_304.load(Ordering::Relaxed);
            misses += shard.misses.load(Ordering::Relaxed);
            coalesced += shard.coalesced.load(Ordering::Relaxed);
            let guard = shard.entries.read().expect("page cache lock");
            live += guard
                .values()
                .filter(|e| self.is_stamp_valid(&e.stamp) && !e.is_expired(self.ttl))
                .count();
        }
        PageCacheStats {
            hits,
            hits_304,
            misses,
            coalesced,
            stores: self.counters.stores.load(Ordering::Relaxed),
            bypasses: self.counters.bypasses.load(Ordering::Relaxed),
            entries: live,
            max_entries: self.config.max_entries,
            ttl_secs: self.config.ttl_secs,
            evictions: self.counters.evictions.load(Ordering::Relaxed),
            write_epoch: self.current_epoch(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncacheable_cookie_names_cover_wordpress_auth_prefixes_except_test_cookie() {
        assert!(is_uncacheable_cookie_name(
            b"wordpress_0123456789abcdef0123456789abcdef"
        ));
        assert!(is_uncacheable_cookie_name(b"wordpress_sec_abcdef"));
        assert!(is_uncacheable_cookie_name(b"wordpress_logged_in_abcdef"));
        assert!(!is_uncacheable_cookie_name(b"wordpress_test_cookie"));
        assert!(!is_uncacheable_cookie_name(b"unrelated_cookie"));
    }

    #[test]
    fn request_cacheability_bypasses_method_override_query_param() {
        assert!(!is_request_cacheable_parts(
            "GET",
            "/wp-json/wp/v2/posts",
            "_method=POST",
            false,
            false,
            false,
            false
        ));
        assert!(is_request_cacheable_parts(
            "GET",
            "/wp-json/wp/v2/posts",
            "per_page=10",
            false,
            false,
            false,
            false
        ));
    }
}
