#![forbid(unsafe_code)]
//! Request-local reference object cache. A process-wide persistent backend and
//! its invalidation policy are a separate layer, not implicit in this cache.

pub mod cache_compat;
pub mod page_cache;
pub mod shared;

pub use page_cache::{
    AcceptedEncodings, CachedHttpResponse, ContentEncoding, FlightGuard, FlightOutcome, FlightSlot,
    FlightWaiter, PageCache, PageCacheConfig, PageCacheKey, PageCacheKeyRef, PageCacheLookup,
    PageCacheStats,
};
pub use shared::{
    DepStamp, EpochStamp, PageBucket, PageDepMask, PageEpochStamp, PageEpochs, PersistentCache,
    SharedCacheConfig, SharedCacheStats, SharedGroup, SharedObjectCache, SqlDepMask,
};

use foldhash::fast::RandomState as FastHasher;
use std::{
    any::Any,
    collections::{HashMap as StdHashMap, HashSet as StdHashSet},
    error::Error,
    fmt,
    sync::{Arc, LazyLock},
};
use wprs_php::{Key, PhpArray, Value};

type HashMap<K, V> = StdHashMap<K, V, FastHasher>;
type HashSet<K> = StdHashSet<K, FastHasher>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidKey;
impl fmt::Display for InvalidKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .write_str("Cache key must be an integer or a nonempty, non-whitespace byte string")
    }
}
impl Error for InvalidKey {}

#[derive(Clone, Debug, PartialEq)]
pub struct Lookup {
    pub value: Value,
    pub found: bool,
}

pub type CachedRow = Vec<(String, Option<Vec<u8>>)>;
pub type MetaEntry = (Vec<u8>, Vec<u8>);
pub type MetaEntries = Vec<MetaEntry>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MetaGroup {
    Post,
    Comment,
    Term,
    User,
}

impl MetaGroup {
    pub fn cache_group(self) -> &'static [u8] {
        match self {
            Self::Post => b"post_meta",
            Self::Comment => b"comment_meta",
            Self::Term => b"term_meta",
            Self::User => b"user_meta",
        }
    }

    pub fn from_group(group: &[u8]) -> Option<Self> {
        match group {
            b"post_meta" => Some(Self::Post),
            b"comment_meta" => Some(Self::Comment),
            b"term_meta" => Some(Self::Term),
            b"user_meta" => Some(Self::User),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum CommentQueryCacheEntry {
    Count(i64),
    Rows(Vec<CachedRow>),
}

/// Cached result of a `WP_Query` SQL execution (`post-queries` group).
#[derive(Clone, Debug)]
pub enum WpQueryCacheEntry {
    /// `fields = ids` or split-query ID list plus raw `found_posts`.
    Ids { ids: Vec<i64>, found_posts: i64 },
    /// Full post rows or `id=>parent` rows plus raw `found_posts`.
    Rows {
        rows: Vec<CachedRow>,
        found_posts: i64,
    },
}

#[derive(Clone, Debug)]
pub struct ObjectTermCacheEntry {
    pub term_ids: Vec<i64>,
}

#[derive(Default)]
pub struct ObjectCache {
    groups: HashMap<Key, HashMap<Key, Value>>,
    global_groups: HashSet<Key>,
    numeric_global_count: i64,
    multisite: bool,
    blog_id: i64,
    suspended_additions: bool,
    last_changed: HashMap<Key, u64>,
    last_changed_seq: u64,
    comments: HashMap<i64, CachedRow>,
    comment_queries: HashMap<String, (u64, CommentQueryCacheEntry)>,
    posts: HashMap<i64, CachedRow>,
    post_queries: HashMap<String, (Vec<u64>, Vec<CachedRow>)>,
    meta: HashMap<(MetaGroup, i64), MetaEntries>,
    terms: HashMap<i64, CachedRow>,
    term_queries: HashMap<String, (u64, Vec<CachedRow>)>,
    object_terms: HashMap<(String, i64), ObjectTermCacheEntry>,
    users: HashMap<i64, CachedRow>,
    user_by_login: HashMap<Vec<u8>, i64>,
    pub hits: u64,
    pub misses: u64,
    options_version: u64,
    shared: Option<Arc<dyn PersistentCache>>,
    shared_epochs: [EpochStamp; SharedGroup::COUNT],
    shared_alloptions: Option<Arc<Value>>,
    shared_options_derived: Vec<(&'static str, Arc<dyn Any + Send + Sync>)>,
}

fn raw_group(group: &[u8]) -> Key {
    Key::from_bytes(group.to_vec())
}
fn normalized_group(group: &[u8]) -> Key {
    raw_group(if group.is_empty() || group == b"0" {
        b"default"
    } else {
        group
    })
}
fn key_value(key: &Key) -> Value {
    match key {
        Key::Int(key) => Value::Int(*key),
        Key::String(key) => Value::String(key.clone()),
    }
}
fn key_bytes(key: &Key) -> Vec<u8> {
    match key {
        Key::Int(key) => key.to_string().into_bytes(),
        Key::String(bytes) => bytes.clone(),
    }
}

impl ObjectCache {
    /// wp-includes/class-wp-object-cache.php::__construct.
    pub fn new(multisite: bool, blog_id: i64) -> Self {
        Self {
            multisite,
            blog_id,
            ..Self::default()
        }
    }

    /// Construct a request-local cache backed by a process-wide
    /// [`PersistentCache`] for single-site DB-backed groups.
    pub fn with_shared(
        multisite: bool,
        blog_id: i64,
        shared: Option<Arc<dyn PersistentCache>>,
    ) -> Self {
        let shared_epochs = shared
            .as_ref()
            .map(|cache| cache.all_epochs())
            .unwrap_or_default();
        Self {
            multisite,
            blog_id,
            shared,
            shared_epochs,
            ..Self::default()
        }
    }

    #[inline]
    fn active_shared(&self) -> Option<&Arc<dyn PersistentCache>> {
        if self.multisite {
            None
        } else {
            self.shared.as_ref()
        }
    }

    /// Returns true when a single-site process-wide shared L2 cache is active.
    #[inline]
    pub fn shared_active(&self) -> bool {
        self.active_shared().is_some()
    }

    /// Snapshot the current [`DepStamp`] for a [`SqlDepMask`] before running a
    /// read-only query.
    #[inline]
    pub fn dep_stamp(&self, mask: SqlDepMask) -> Option<DepStamp> {
        self.active_shared().map(|shared| shared.dep_stamp(mask))
    }

    /// Read a derived options-epoch-bound artifact (e.g. decoded `alloptions`
    /// map or compiled `WP_Rewrite`) from L1 or the shared L2 cache.
    pub fn get_options_derived<T: Send + Sync + 'static>(
        &mut self,
        key: &'static str,
    ) -> Option<Arc<T>> {
        if let Some((_, existing)) = self.shared_options_derived.iter().find(|(k, _)| *k == key) {
            return Arc::downcast::<T>(Arc::clone(existing)).ok();
        }
        let shared = self.active_shared()?;
        let found = shared.get_options_derived(key)?;
        self.shared_options_derived.push((key, Arc::clone(&found)));
        Arc::downcast::<T>(found).ok()
    }

    /// Borrow a derived options-epoch-bound artifact without bumping its `Arc`
    /// reference count on L1 hits.
    #[inline]
    pub fn get_options_derived_ref<T: Send + Sync + 'static>(
        &mut self,
        key: &'static str,
    ) -> Option<&T> {
        if let Some(idx) = self
            .shared_options_derived
            .iter()
            .position(|(k, _)| *k == key)
        {
            return self.shared_options_derived[idx].1.downcast_ref::<T>();
        }
        let shared = self.active_shared()?;
        let found = shared.get_options_derived(key)?;
        self.shared_options_derived.push((key, found));
        self.shared_options_derived
            .last()
            .and_then(|(_, arc)| arc.downcast_ref::<T>())
    }

    /// Store a derived options-epoch-bound artifact into L1 and the shared L2 cache.
    pub fn set_options_derived<T: Send + Sync + 'static>(
        &mut self,
        key: &'static str,
        value: Arc<T>,
    ) {
        if self.suspended_additions {
            return;
        }
        let erased: Arc<dyn Any + Send + Sync> = value;
        if let Some(shared) = self.active_shared() {
            let expected = self.shared_epochs[SharedGroup::Options.index()];
            if shared.put_options_derived(key, Arc::clone(&erased), expected) {
                if let Some(slot) = self
                    .shared_options_derived
                    .iter_mut()
                    .find(|(k, _)| *k == key)
                {
                    slot.1 = erased;
                } else {
                    self.shared_options_derived.push((key, erased));
                }
            }
        }
    }

    /// Read a cached `WP_Query` result (IDs/rows + raw `found_posts`) from L2.
    pub fn get_wp_query(&mut self, key: &str, mask: SqlDepMask) -> Option<WpQueryCacheEntry> {
        let shared = self.active_shared().cloned()?;
        if let Some(entry) = shared.get_wp_query(key, mask) {
            self.hits += 1;
            return Some(entry);
        }
        self.misses += 1;
        None
    }

    /// Store a `WP_Query` result in L2 validated by `expected`.
    pub fn set_wp_query(&mut self, key: String, entry: WpQueryCacheEntry, expected: DepStamp) {
        if self.suspended_additions {
            return;
        }
        if let Some(shared) = self.active_shared() {
            shared.put_wp_query(key, entry, expected);
        }
    }

    /// Read a cached coherent read-only SQL row result from L2.
    pub fn get_sql_rows(&mut self, sql: &str, mask: SqlDepMask) -> Option<Vec<CachedRow>> {
        let shared = self.active_shared().cloned()?;
        if let Some(rows) = shared.get_sql_rows(sql, mask) {
            self.hits += 1;
            return Some(rows);
        }
        self.misses += 1;
        None
    }

    /// Store a coherent read-only SQL row result in L2 validated by `expected`.
    pub fn set_sql_rows(&mut self, sql: String, rows: Vec<CachedRow>, expected: DepStamp) {
        if self.suspended_additions {
            return;
        }
        if let Some(shared) = self.active_shared() {
            shared.put_sql_rows(sql, rows, expected);
        }
    }

    /// Read a cached coherent read-only SQL row result from L2 (table-prefix scoped, zero-copy `Arc`).
    pub fn get_query_rows(
        &mut self,
        prefix: &str,
        sql: &str,
        mask: SqlDepMask,
    ) -> Option<Arc<Vec<CachedRow>>> {
        let shared = self.active_shared().cloned()?;
        if let Some(rows) = shared.get_query_rows(prefix, sql, mask) {
            self.hits += 1;
            return Some(rows);
        }
        self.misses += 1;
        None
    }

    /// Store a coherent read-only SQL row result in L2 (table-prefix scoped) validated by `expected`.
    pub fn set_query_rows(
        &mut self,
        prefix: String,
        sql: String,
        rows: Arc<Vec<CachedRow>>,
        expected: DepStamp,
    ) {
        if self.suspended_additions {
            return;
        }
        if let Some(shared) = self.active_shared() {
            shared.put_query_rows(prefix, sql, rows, expected);
        }
    }

    /// Read a write-coherent derived artifact from L2 validated against `mask`.
    pub fn get_dep_derived<T: Send + Sync + 'static>(
        &self,
        key: &str,
        mask: SqlDepMask,
    ) -> Option<Arc<T>> {
        let shared = self.active_shared()?;
        shared.get_dep_derived(key, mask)?.downcast::<T>().ok()
    }

    /// Store a write-coherent derived artifact in L2 validated by `expected`.
    pub fn set_dep_derived<T: Send + Sync + 'static>(
        &self,
        key: String,
        value: Arc<T>,
        expected: DepStamp,
    ) {
        if self.suspended_additions {
            return;
        }
        if let Some(shared) = self.active_shared() {
            shared.put_dep_derived(key, value, expected);
        }
    }

    /// Read a cached coherent read-only SQL single-column result from L2.
    pub fn get_sql_column(&mut self, sql: &str, mask: SqlDepMask) -> Option<Vec<Vec<u8>>> {
        let shared = self.active_shared().cloned()?;
        if let Some(col) = shared.get_sql_column(sql, mask) {
            self.hits += 1;
            return Some(col);
        }
        self.misses += 1;
        None
    }

    /// Store a coherent read-only SQL single-column result in L2 validated by `expected`.
    pub fn set_sql_column(&mut self, sql: String, col: Vec<Vec<u8>>, expected: DepStamp) {
        if self.suspended_additions {
            return;
        }
        if let Some(shared) = self.active_shared() {
            shared.put_sql_column(sql, col, expected);
        }
    }

    #[inline]
    fn refresh_shared_epoch(&mut self, group: SharedGroup) {
        if !self.multisite
            && let Some(shared) = &self.shared
        {
            self.shared_epochs[group.index()] = shared.epoch(group);
        }
    }

    /// Explicitly invalidate the shared `options` group (called by option write
    /// paths in addition to the database write observer).
    pub fn invalidate_shared_options(&mut self) {
        self.shared_alloptions = None;
        self.shared_options_derived.clear();
        if let Some(shared) = self.active_shared() {
            shared.invalidate_group(SharedGroup::Options);
        }
    }

    /// Populate `alloptions` from a database read. When `shareable` is true
    /// (i.e. no `pre_cache_alloptions` filter mutated the array), stores the
    /// `Arc<Value>` in the shared L2 cache with epoch validation and reuses it
    /// in L1 without cloning.
    pub fn add_alloptions(&mut self, value: Value, shareable: bool) -> bool {
        if self.suspended_additions {
            return false;
        }
        static OPTIONS_GROUP: LazyLock<Key> = LazyLock::new(|| Key::String(b"options".to_vec()));
        static ALLOPTIONS_KEY: LazyLock<Key> =
            LazyLock::new(|| Key::String(b"alloptions".to_vec()));
        if !self.multisite
            && shareable
            && let Some(shared) = &self.shared
        {
            let already = self.shared_alloptions.is_some()
                || self
                    .groups
                    .get(&OPTIONS_GROUP)
                    .is_some_and(|g| g.contains_key(&ALLOPTIONS_KEY));
            if already {
                return false;
            }
            let arc = Arc::new(value);
            shared.put_alloptions(
                Arc::clone(&arc),
                self.shared_epochs[SharedGroup::Options.index()],
            );
            self.shared_alloptions = Some(arc);
            self.options_version = self.options_version.wrapping_add(1);
            return true;
        }
        if self.multisite {
            return self
                .add(&Value::String(b"alloptions".to_vec()), value, b"options", 0)
                .unwrap_or(false);
        }
        let already = self.shared_alloptions.is_some()
            || self
                .groups
                .get(&OPTIONS_GROUP)
                .is_some_and(|g| g.contains_key(&ALLOPTIONS_KEY));
        if already {
            return false;
        }
        self.groups
            .entry(OPTIONS_GROUP.clone())
            .or_default()
            .insert(ALLOPTIONS_KEY.clone(), value);
        self.options_version = self.options_version.wrapping_add(1);
        true
    }
    /// wp-includes/class-wp-object-cache.php::is_valid_key. Invalid inputs return
    /// an explicit error for the eventual wp_cache_* wrapper's diagnostic hook.
    fn key(&self, value: &Value, group: &Key) -> Result<Key, InvalidKey> {
        let key = match value {
            Value::Int(value) => Key::Int(*value),
            Value::String(bytes) if bytes.iter().any(|b| !b" \t\n\r\x0b\0".contains(b)) => {
                Key::from_bytes(bytes.clone())
            }
            _ => return Err(InvalidKey),
        };
        if self.multisite && !self.global_groups.contains(group) {
            let mut prefix = format!("{}:", self.blog_id).into_bytes();
            match key {
                Key::Int(key) => prefix.extend_from_slice(key.to_string().as_bytes()),
                Key::String(bytes) => prefix.extend_from_slice(&bytes),
            }
            Ok(Key::String(prefix))
        } else {
            Ok(key)
        }
    }

    /// wp-includes/class-wp-object-cache.php::set. expire is intentionally unused
    /// by the reference's request-local cache; all data ends with its Ctx.
    pub fn set(
        &mut self,
        key: &Value,
        data: Value,
        group: &[u8],
        _expire: i64,
    ) -> Result<bool, InvalidKey> {
        let is_options = group == b"options";
        let group_key = normalized_group(group);
        let id = self.key(key, &group_key)?;
        if !self.multisite
            && let Some(shared) = &self.shared
        {
            if is_options {
                if matches!(&id, Key::String(b) if b.as_slice() == b"alloptions") {
                    self.shared_alloptions = None;
                }
                if matches!(&id, Key::String(b) if b.as_slice() == b"notoptions") {
                    shared.put_option(
                        b"notoptions".to_vec(),
                        data.clone(),
                        self.shared_epochs[SharedGroup::Options.index()],
                    );
                } else {
                    self.shared_options_derived.clear();
                    shared.invalidate_group(SharedGroup::Options);
                }
            } else if group == b"userslugs"
                && let Value::Int(uid) = data
            {
                shared.put_user_slug(
                    key_bytes(&id),
                    uid,
                    self.shared_epochs[SharedGroup::Users.index()],
                );
            } else if group == b"useremail"
                && let Value::Int(uid) = data
            {
                shared.put_user_email(
                    key_bytes(&id),
                    uid,
                    self.shared_epochs[SharedGroup::Users.index()],
                );
            } else if (group == b"terms" || group.ends_with(b"_relationships"))
                && let Some(sg) = SharedGroup::from_group_bytes(group)
            {
                shared.put_group_value(
                    sg,
                    group.to_vec(),
                    key_bytes(&id),
                    data.clone(),
                    self.shared_epochs[sg.index()],
                );
            }
        }
        self.groups.entry(group_key).or_default().insert(id, data);
        if is_options {
            self.options_version = self.options_version.wrapping_add(1);
        }
        Ok(true)
    }
    /// wp-includes/class-wp-object-cache.php::add.
    pub fn add(
        &mut self,
        key: &Value,
        data: Value,
        group: &[u8],
        expire: i64,
    ) -> Result<bool, InvalidKey> {
        if self.suspended_additions {
            return Ok(false);
        }
        let is_options = group == b"options";
        let normalized = normalized_group(group);
        let id = self.key(key, &normalized)?;
        let is_alloptions =
            is_options && matches!(&id, Key::String(b) if b.as_slice() == b"alloptions");
        if (is_alloptions && self.shared_alloptions.is_some())
            || self
                .groups
                .get(&normalized)
                .is_some_and(|values| values.contains_key(&id))
        {
            return Ok(false);
        }
        if is_options
            && !self.multisite
            && let Some(shared) = &self.shared
            && let Key::String(bytes) = &id
        {
            let expected = self.shared_epochs[SharedGroup::Options.index()];
            if bytes.as_slice() == b"alloptions" {
                let arc = Arc::new(data);
                shared.put_alloptions(Arc::clone(&arc), expected);
                self.shared_alloptions = Some(arc);
                self.options_version = self.options_version.wrapping_add(1);
                return Ok(true);
            }
            shared.put_option(bytes.clone(), data.clone(), expected);
            self.groups.entry(normalized).or_default().insert(id, data);
            self.options_version = self.options_version.wrapping_add(1);
            return Ok(true);
        }
        self.set(key, data, group, expire)
    }
    /// wp-includes/class-wp-object-cache.php::replace.
    pub fn replace(
        &mut self,
        key: &Value,
        data: Value,
        group: &[u8],
        expire: i64,
    ) -> Result<bool, InvalidKey> {
        let normalized = normalized_group(group);
        let id = self.key(key, &normalized)?;
        let is_alloptions =
            group == b"options" && matches!(&id, Key::String(b) if b.as_slice() == b"alloptions");
        if !(is_alloptions && self.shared_alloptions.is_some())
            && !self
                .groups
                .get(&normalized)
                .is_some_and(|values| values.contains_key(&id))
        {
            return Ok(false);
        }
        self.set(key, data, group, expire)
    }
    /// wp-includes/class-wp-object-cache.php::get. force is ignored by the local
    /// reference implementation. Null and false are valid, found cache entries.
    pub fn get(&mut self, key: &Value, group: &[u8], force: bool) -> Result<Lookup, InvalidKey> {
        Ok(match self.get_ref(key, group, force)? {
            Some(value) => Lookup {
                value: value.clone(),
                found: true,
            },
            None => Lookup {
                value: Value::Bool(false),
                found: false,
            },
        })
    }

    /// Borrow a cached value with the same hit/miss accounting as `get`.
    pub fn get_ref(
        &mut self,
        key: &Value,
        group: &[u8],
        force: bool,
    ) -> Result<Option<&Value>, InvalidKey> {
        let is_options = group == b"options";
        let group_key = normalized_group(group);
        let id = self.key(key, &group_key)?;
        if !self.multisite {
            if is_options {
                if matches!(&id, Key::String(b) if b.as_slice() == b"alloptions") {
                    return Ok(self.get_alloptions_ref(force));
                }
                if !self
                    .groups
                    .get(&group_key)
                    .is_some_and(|map| map.contains_key(&id))
                    && !force
                    && let Key::String(bytes) = &id
                    && let Some(shared) = &self.shared
                {
                    if let Some(value) = shared.get_option(bytes) {
                        self.groups
                            .entry(group_key.clone())
                            .or_default()
                            .insert(id.clone(), value);
                    } else {
                        self.shared_epochs[SharedGroup::Options.index()] =
                            shared.epoch(SharedGroup::Options);
                    }
                }
            } else if !force
                && !self
                    .groups
                    .get(&group_key)
                    .is_some_and(|map| map.contains_key(&id))
                && let Some(shared) = self.shared.clone()
            {
                if group == b"userslugs" {
                    if let Some(uid) = shared.get_user_id_by_slug(&key_bytes(&id)) {
                        self.groups
                            .entry(group_key.clone())
                            .or_default()
                            .insert(id.clone(), Value::Int(uid));
                    } else {
                        self.shared_epochs[SharedGroup::Users.index()] =
                            shared.epoch(SharedGroup::Users);
                    }
                } else if group == b"useremail" {
                    if let Some(uid) = shared.get_user_id_by_email(&key_bytes(&id)) {
                        self.groups
                            .entry(group_key.clone())
                            .or_default()
                            .insert(id.clone(), Value::Int(uid));
                    } else {
                        self.shared_epochs[SharedGroup::Users.index()] =
                            shared.epoch(SharedGroup::Users);
                    }
                } else if (group == b"terms" || group.ends_with(b"_relationships"))
                    && let Some(sg) = SharedGroup::from_group_bytes(group)
                {
                    if let Some(val) = shared.get_group_value(sg, group, &key_bytes(&id)) {
                        self.groups
                            .entry(group_key.clone())
                            .or_default()
                            .insert(id.clone(), val);
                    } else {
                        self.shared_epochs[sg.index()] = shared.epoch(sg);
                    }
                }
            }
        }
        let value = self.groups.get(&group_key).and_then(|group| group.get(&id));
        if value.is_some() {
            self.hits += 1;
        } else {
            self.misses += 1;
        }
        Ok(value)
    }
    /// Monotonic counter incremented whenever the `options` cache group may change.
    pub fn options_version(&self) -> u64 {
        self.options_version
    }

    /// Borrow cached `alloptions` from the `options` group without allocating keys.
    pub fn get_alloptions_ref(&mut self, force: bool) -> Option<&Value> {
        static OPTIONS_GROUP: LazyLock<Key> = LazyLock::new(|| Key::String(b"options".to_vec()));
        static ALLOPTIONS_KEY: LazyLock<Key> =
            LazyLock::new(|| Key::String(b"alloptions".to_vec()));
        if self.multisite && !self.global_groups.contains(&OPTIONS_GROUP) {
            return self
                .get_ref(&Value::String(b"alloptions".to_vec()), b"options", force)
                .ok()
                .flatten();
        }
        if self
            .groups
            .get(&OPTIONS_GROUP)
            .is_some_and(|group| group.contains_key(&ALLOPTIONS_KEY))
        {
            self.hits += 1;
            return self
                .groups
                .get(&OPTIONS_GROUP)
                .and_then(|group| group.get(&ALLOPTIONS_KEY));
        }
        if self.shared_alloptions.is_some() {
            self.hits += 1;
            return self.shared_alloptions.as_deref();
        }
        if !force
            && !self.multisite
            && let Some(shared) = &self.shared
        {
            if let Some(arc) = shared.get_alloptions() {
                self.shared_alloptions = Some(arc);
                self.hits += 1;
                return self.shared_alloptions.as_deref();
            }
            self.shared_epochs[SharedGroup::Options.index()] = shared.epoch(SharedGroup::Options);
        }
        self.misses += 1;
        None
    }

    /// wp-includes/class-wp-object-cache.php::delete.
    pub fn delete(&mut self, key: &Value, group: &[u8]) -> Result<bool, InvalidKey> {
        let is_options = group == b"options";
        let normalized = normalized_group(group);
        let id = self.key(key, &normalized)?;
        let mut removed_shared_alloptions = false;
        if !self.multisite
            && let Some(shared) = &self.shared
        {
            if is_options {
                if matches!(&id, Key::String(b) if b.as_slice() == b"alloptions") {
                    removed_shared_alloptions = self.shared_alloptions.take().is_some();
                }
                self.shared_options_derived.clear();
                shared.invalidate_group(SharedGroup::Options);
            } else if group == b"userslugs" || group == b"useremail" {
                shared.invalidate_group(SharedGroup::Users);
            } else if group.ends_with(b"_relationships") {
                if let Key::Int(numeric_id) = id {
                    let tax = group
                        .strip_suffix(b"_relationships")
                        .and_then(|t| std::str::from_utf8(t).ok());
                    shared.remove_object_terms(numeric_id, tax);
                } else {
                    shared.invalidate_group(SharedGroup::ObjectTerms);
                }
            }
        }
        if let Key::Int(numeric_id) = id {
            match group {
                b"comment" => {
                    self.comments.remove(&numeric_id);
                    if let Some(shared) = self.active_shared() {
                        shared.remove_comment(numeric_id);
                    }
                }
                b"posts" => {
                    self.posts.remove(&numeric_id);
                    if let Some(shared) = self.active_shared() {
                        shared.remove_post(numeric_id);
                    }
                }
                b"terms" => {
                    self.terms.remove(&numeric_id);
                    if let Some(shared) = self.active_shared() {
                        shared.remove_term(numeric_id);
                    }
                }
                b"users" => {
                    self.users.remove(&numeric_id);
                    if let Some(shared) = self.active_shared() {
                        shared.remove_user(numeric_id);
                    }
                }
                _ => {
                    if let Some(meta_group) = MetaGroup::from_group(group) {
                        self.meta.remove(&(meta_group, numeric_id));
                        if let Some(shared) = self.active_shared() {
                            shared.remove_meta(meta_group, numeric_id);
                        }
                    }
                }
            }
        }
        let removed = removed_shared_alloptions
            || self
                .groups
                .get_mut(&normalized)
                .and_then(|group| group.remove(&id))
                .is_some();
        if removed && is_options {
            self.options_version = self.options_version.wrapping_add(1);
        }
        Ok(removed)
    }
    /// wp-includes/class-wp-object-cache.php::incr and decr, including PHP
    /// numeric-string arithmetic, integer overflow promotion and zero clamping.
    pub fn adjust(
        &mut self,
        key: &Value,
        offset: &Value,
        group: &[u8],
        subtract: bool,
    ) -> Result<Value, InvalidKey> {
        if group == b"options" {
            self.options_version = self.options_version.wrapping_add(1);
            self.invalidate_shared_options();
        }
        let group = normalized_group(group);
        let key = self.key(key, &group)?;
        let Some(value) = self
            .groups
            .get_mut(&group)
            .and_then(|group| group.get_mut(&key))
        else {
            return Ok(Value::Bool(false));
        };
        let number = value.numeric_value().unwrap_or(Value::Int(0));
        let offset = offset.to_int();
        let result = match number {
            Value::Int(value) => {
                let integer = if subtract {
                    value.checked_sub(offset)
                } else {
                    value.checked_add(offset)
                };
                integer.map(Value::Int).unwrap_or_else(|| {
                    Value::Float(if subtract {
                        value as f64 - offset as f64
                    } else {
                        value as f64 + offset as f64
                    })
                })
            }
            Value::Float(value) => Value::Float(if subtract {
                value - offset as f64
            } else {
                value + offset as f64
            }),
            _ => unreachable!("numeric_value returns only numbers"),
        };
        *value = match result {
            Value::Int(number) if number < 0 => Value::Int(0),
            Value::Float(number) if number < 0.0 => Value::Int(0),
            result => result,
        };
        Ok(value.clone())
    }
    /// wp-includes/class-wp-object-cache.php::set_multiple / add_multiple.
    pub fn write_multiple(
        &mut self,
        data: &PhpArray,
        group: &[u8],
        expire: i64,
        add_only: bool,
    ) -> Result<PhpArray, InvalidKey> {
        let mut results = PhpArray::new();
        for (key, value) in data.iter() {
            let success = if add_only {
                self.add(&key_value(key), value.clone(), group, expire)?
            } else {
                self.set(&key_value(key), value.clone(), group, expire)?
            };
            results.insert(key.clone(), Value::Bool(success));
        }
        Ok(results)
    }
    /// wp-includes/class-wp-object-cache.php::get_multiple / delete_multiple.
    pub fn read_multiple(
        &mut self,
        keys: &[Value],
        group: &[u8],
        delete: bool,
    ) -> Result<PhpArray, InvalidKey> {
        let mut results = PhpArray::new();
        for key in keys {
            let result = if delete {
                Value::Bool(self.delete(key, group)?)
            } else {
                self.get(key, group, false)?.value
            };
            let key = match key {
                Value::Int(key) => Key::Int(*key),
                Value::String(bytes) => Key::from_bytes(bytes.clone()),
                _ => return Err(InvalidKey),
            };
            results.insert(key, result);
        }
        Ok(results)
    }
    /// wp-includes/class-wp-object-cache.php::flush; cache.php::wp_cache_flush_runtime.
    pub fn flush(&mut self) -> bool {
        self.options_version = self.options_version.wrapping_add(1);
        self.shared_alloptions = None;
        self.shared_options_derived.clear();
        self.groups.clear();
        self.last_changed.clear();
        self.comments.clear();
        self.comment_queries.clear();
        self.posts.clear();
        self.post_queries.clear();
        self.meta.clear();
        self.terms.clear();
        self.term_queries.clear();
        self.object_terms.clear();
        self.users.clear();
        self.user_by_login.clear();
        if let Some(shared) = self.active_shared() {
            shared.flush();
        }
        true
    }
    /// wp-includes/class-wp-object-cache.php::flush_group. Unlike get/set, this
    /// operation deliberately does not normalize an empty group to 'default'.
    pub fn flush_group(&mut self, group: &[u8]) -> bool {
        if group == b"options" {
            self.options_version = self.options_version.wrapping_add(1);
            self.shared_alloptions = None;
            self.shared_options_derived.clear();
        }
        let raw = raw_group(group);
        self.groups.remove(&raw);
        self.last_changed.remove(&raw);
        match group {
            b"comment" => self.comments.clear(),
            b"comment-queries" => self.comment_queries.clear(),
            b"posts" => self.posts.clear(),
            b"post-queries" => self.post_queries.clear(),
            b"terms" => self.terms.clear(),
            b"term-queries" => self.term_queries.clear(),
            b"users" => {
                self.users.clear();
                self.user_by_login.clear();
            }
            _ => {
                if let Some(meta_group) = MetaGroup::from_group(group) {
                    self.meta.retain(|(g, _), _| *g != meta_group);
                } else if let Some(tax) = group.strip_suffix(b"_relationships")
                    && let Ok(tax) = std::str::from_utf8(tax)
                {
                    self.object_terms.retain(|(t, _), _| t != tax);
                }
            }
        }
        if let Some(shared) = self.active_shared()
            && let Some(sg) = SharedGroup::from_group_bytes(group)
        {
            shared.invalidate_group(sg);
        }
        true
    }
    /// wp-includes/class-wp-object-cache.php::add_global_groups, preserving PHP
    /// array_merge's numeric-key renumbering rather than treating all names alike.
    pub fn add_global_groups(&mut self, groups: &[Vec<u8>]) {
        let groups: HashSet<Key> = groups.iter().map(|group| raw_group(group)).collect();
        for group in groups {
            match group {
                Key::Int(_) => {
                    self.global_groups
                        .insert(Key::Int(self.numeric_global_count));
                    self.numeric_global_count += 1;
                }
                group => {
                    self.global_groups.insert(group);
                }
            }
        }
    }
    /// wp-includes/class-wp-object-cache.php::switch_to_blog.
    pub fn switch_to_blog(&mut self, blog_id: i64) {
        self.options_version = self.options_version.wrapping_add(1);
        if self.blog_id != blog_id {
            self.blog_id = blog_id;
            self.shared_alloptions = None;
            // Clear blog-scoped fast-path maps so posts/terms/comments from one
            // blog never leak into another after switch_to_blog().
            self.posts.clear();
            self.post_queries.clear();
            self.comments.clear();
            self.comment_queries.clear();
            self.terms.clear();
            self.term_queries.clear();
            self.object_terms.clear();
            self.meta.retain(|(group, _), _| *group == MetaGroup::User);
        }
    }
    /// wp-includes/functions.php::wp_suspend_cache_addition. Only bool values
    /// update the setting; all others query the current request-owned flag.
    pub fn suspend_additions(&mut self, value: &Value) -> bool {
        if let Value::Bool(value) = value {
            self.suspended_additions = *value;
        }
        self.suspended_additions
    }
    /// wp-includes/cache.php::wp_cache_supports for this local backend.
    pub fn supports(feature: &str) -> bool {
        matches!(
            feature,
            "add_multiple"
                | "set_multiple"
                | "get_multiple"
                | "delete_multiple"
                | "flush_runtime"
                | "flush_group"
        )
    }

    /// wp-includes/functions.php::wp_cache_get_last_changed.
    /// Uses a monotonic sequence token so two changes within the same
    /// microsecond always yield distinct salts.
    pub fn get_last_changed(&mut self, group: &[u8]) -> u64 {
        if let Some(shared) = self.active_shared()
            && let Some(sg) = SharedGroup::from_group_bytes(group)
        {
            return shared.last_changed(sg);
        }
        let key = normalized_group(group);
        if let Some(&token) = self.last_changed.get(&key) {
            return token;
        }
        self.set_last_changed(group)
    }

    /// wp-includes/functions.php::wp_cache_set_last_changed.
    pub fn set_last_changed(&mut self, group: &[u8]) -> u64 {
        if let Some(shared) = self.active_shared()
            && let Some(sg) = SharedGroup::from_group_bytes(group)
        {
            let token = shared.bump_last_changed(sg);
            let normalized = normalized_group(group);
            self.last_changed.insert(normalized, token);
            return token;
        }
        self.last_changed_seq = self.last_changed_seq.saturating_add(1);
        let token = self.last_changed_seq;
        let normalized = normalized_group(group);
        self.last_changed.insert(normalized, token);
        let _ = self.set(
            &Value::String(b"last_changed".to_vec()),
            Value::String(format!("0.{token:08} {token}").into_bytes()),
            group,
            0,
        );
        token
    }

    /// wp-includes/cache.php::wp_cache_get_salted.
    pub fn get_salted(
        &mut self,
        key: &Value,
        group: &[u8],
        salt: &[u64],
    ) -> Result<Option<Value>, InvalidKey> {
        let lookup = self.get(key, group, false)?;
        let expected: Vec<u8> = salt
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(":")
            .into_bytes();
        let value = if lookup.found {
            lookup.value
        } else if let Some(shared) = self.active_shared().cloned()
            && let Some(sg) = SharedGroup::from_group_bytes(group)
            && matches!(
                group,
                b"term-queries" | b"post-queries" | b"comment-queries"
            )
        {
            let group_key = normalized_group(group);
            let id = self.key(key, &group_key)?;
            if let Some(val) = shared.get_group_value(sg, group, &key_bytes(&id)) {
                self.groups
                    .entry(group_key)
                    .or_default()
                    .insert(id, val.clone());
                val
            } else {
                self.refresh_shared_epoch(sg);
                return Ok(None);
            }
        } else {
            return Ok(None);
        };
        if let Value::Array(arr) = value
            && let Some(Value::String(stored_salt)) = arr.get(&Key::from_bytes(b"salt".to_vec()))
            && stored_salt == &expected
            && let Some(data) = arr.get(&Key::from_bytes(b"data".to_vec()))
        {
            return Ok(Some(data.clone()));
        }
        Ok(None)
    }

    /// wp-includes/cache.php::wp_cache_set_salted.
    pub fn set_salted(
        &mut self,
        key: &Value,
        data: Value,
        group: &[u8],
        salt: &[u64],
        expire: i64,
    ) -> Result<bool, InvalidKey> {
        let salt_str: Vec<u8> = salt
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(":")
            .into_bytes();
        let mut arr = PhpArray::new();
        arr.insert(Key::from_bytes(b"salt".to_vec()), Value::String(salt_str));
        arr.insert(Key::from_bytes(b"data".to_vec()), data);
        let value = Value::Array(arr);
        if !self.suspended_additions
            && let Some(shared) = self.active_shared().cloned()
            && let Some(sg) = SharedGroup::from_group_bytes(group)
            && matches!(
                group,
                b"term-queries" | b"post-queries" | b"comment-queries"
            )
        {
            let group_key = normalized_group(group);
            let id = self.key(key, &group_key)?;
            shared.put_group_value(
                sg,
                group.to_vec(),
                key_bytes(&id),
                value.clone(),
                self.shared_epochs[sg.index()],
            );
        }
        self.set(key, value, group, expire)
    }

    // --- Typed request-local core entity caches (mirrors WP object cache groups) ---

    pub fn get_comment(&mut self, id: i64) -> Option<CachedRow> {
        if let Some(row) = self.comments.get(&id) {
            self.hits += 1;
            return Some(row.clone());
        }
        if let Some(shared) = self.active_shared().cloned() {
            if let Some(row) = shared.get_comment(id) {
                self.comments.insert(id, row.clone());
                self.hits += 1;
                return Some(row);
            }
            self.refresh_shared_epoch(SharedGroup::Comments);
        }
        self.misses += 1;
        None
    }

    pub fn has_comment(&self, id: i64) -> bool {
        self.comments.contains_key(&id)
            || self
                .active_shared()
                .is_some_and(|shared| shared.contains_comment(id))
    }

    pub fn add_comment(&mut self, id: i64, row: CachedRow) {
        if self.suspended_additions {
            return;
        }
        if let Some(shared) = self.active_shared() {
            shared.put_comment(
                id,
                row.clone(),
                self.shared_epochs[SharedGroup::Comments.index()],
            );
        }
        self.comments.entry(id).or_insert(row);
    }

    pub fn get_comment_query(&mut self, key: &str) -> Option<CommentQueryCacheEntry> {
        let salt = self.get_last_changed(b"comment");
        if let Some((stored_salt, entry)) = self.comment_queries.get(key)
            && *stored_salt == salt
        {
            self.hits += 1;
            return Some(entry.clone());
        }
        if let Some(shared) = self.active_shared().cloned() {
            if let Some(entry) = shared.get_comment_query(key) {
                self.comment_queries
                    .insert(key.to_owned(), (salt, entry.clone()));
                self.hits += 1;
                return Some(entry);
            }
            self.refresh_shared_epoch(SharedGroup::Comments);
        }
        self.misses += 1;
        None
    }

    pub fn set_comment_query(&mut self, key: String, entry: CommentQueryCacheEntry) {
        let salt = self.get_last_changed(b"comment");
        if let Some(shared) = self.active_shared() {
            shared.put_comment_query(
                key.clone(),
                entry.clone(),
                self.shared_epochs[SharedGroup::Comments.index()],
            );
        }
        self.comment_queries.insert(key, (salt, entry));
    }

    /// wp-includes/comment.php::clean_comment_cache.
    pub fn clean_comment_cache(&mut self, ids: &[i64]) {
        for id in ids {
            self.comments.remove(id);
            if let Some(shared) = self.active_shared() {
                shared.remove_comment(*id);
            }
        }
        self.set_last_changed(b"comment");
    }

    pub fn invalidate_all_comments(&mut self) {
        self.comments.clear();
        if let Some(shared) = self.active_shared() {
            shared.invalidate_group(SharedGroup::Comments);
        }
        self.set_last_changed(b"comment");
    }

    pub fn get_post(&mut self, id: i64) -> Option<CachedRow> {
        if let Some(row) = self.posts.get(&id) {
            self.hits += 1;
            return Some(row.clone());
        }
        if let Some(shared) = self.active_shared().cloned() {
            if let Some(row) = shared.get_post(id) {
                self.posts.insert(id, row.clone());
                self.hits += 1;
                return Some(row);
            }
            self.refresh_shared_epoch(SharedGroup::Posts);
        }
        self.misses += 1;
        None
    }

    pub fn has_post(&self, id: i64) -> bool {
        self.posts.contains_key(&id)
            || self
                .active_shared()
                .is_some_and(|shared| shared.contains_post(id))
    }

    pub fn add_post(&mut self, id: i64, row: CachedRow) {
        if self.suspended_additions {
            return;
        }
        if self.posts.contains_key(&id) {
            return;
        }
        if let Some(shared) = self.active_shared()
            && !shared.contains_post(id)
        {
            shared.put_post(
                id,
                row.clone(),
                self.shared_epochs[SharedGroup::Posts.index()],
            );
        }
        self.posts.insert(id, row);
    }

    pub fn get_post_query(&mut self, key: &str, with_terms: bool) -> Option<Vec<CachedRow>> {
        let salt = if with_terms {
            vec![
                self.get_last_changed(b"posts"),
                self.get_last_changed(b"terms"),
            ]
        } else {
            vec![self.get_last_changed(b"posts")]
        };
        if let Some((stored_salt, rows)) = self.post_queries.get(key)
            && *stored_salt == salt
        {
            self.hits += 1;
            return Some(rows.clone());
        }
        if let Some(shared) = self.active_shared().cloned() {
            if let Some(rows) = shared.get_post_query(key, with_terms) {
                self.post_queries
                    .insert(key.to_owned(), (salt, rows.clone()));
                self.hits += 1;
                return Some(rows);
            }
            self.refresh_shared_epoch(SharedGroup::Posts);
            if with_terms {
                self.refresh_shared_epoch(SharedGroup::Terms);
            }
        }
        self.misses += 1;
        None
    }

    pub fn set_post_query(&mut self, key: String, with_terms: bool, rows: Vec<CachedRow>) {
        let salt = if with_terms {
            vec![
                self.get_last_changed(b"posts"),
                self.get_last_changed(b"terms"),
            ]
        } else {
            vec![self.get_last_changed(b"posts")]
        };
        if let Some(shared) = self.active_shared() {
            shared.put_post_query(
                key.clone(),
                with_terms,
                rows.clone(),
                self.shared_epochs[SharedGroup::Posts.index()],
                with_terms.then_some(self.shared_epochs[SharedGroup::Terms.index()]),
            );
        }
        self.post_queries.insert(key, (salt, rows));
    }

    /// wp-includes/post.php::clean_post_cache.
    pub fn clean_post_cache(&mut self, ids: &[i64]) {
        for id in ids {
            self.posts.remove(id);
            self.meta.remove(&(MetaGroup::Post, *id));
            if let Some(shared) = self.active_shared() {
                shared.remove_post(*id);
            }
        }
        self.set_last_changed(b"posts");
    }

    pub fn invalidate_all_posts(&mut self) {
        self.posts.clear();
        if let Some(shared) = self.active_shared() {
            shared.invalidate_group(SharedGroup::Posts);
        }
        self.set_last_changed(b"posts");
    }

    pub fn get_meta(&mut self, group: MetaGroup, object_id: i64) -> Option<&[MetaEntry]> {
        if self.meta.contains_key(&(group, object_id)) {
            self.hits += 1;
            return self.meta.get(&(group, object_id)).map(Vec::as_slice);
        }
        if let Some(shared) = self.active_shared().cloned() {
            if let Some(entries) = shared.get_meta(group, object_id) {
                self.meta.insert((group, object_id), entries);
                self.hits += 1;
                return self.meta.get(&(group, object_id)).map(Vec::as_slice);
            }
            self.refresh_shared_epoch(SharedGroup::from_meta_group(group));
        }
        self.misses += 1;
        None
    }

    pub fn has_meta(&self, group: MetaGroup, object_id: i64) -> bool {
        self.meta.contains_key(&(group, object_id))
            || self
                .active_shared()
                .is_some_and(|shared| shared.contains_meta(group, object_id))
    }

    pub fn set_meta(&mut self, group: MetaGroup, object_id: i64, entries: MetaEntries) {
        if let Some(shared) = self.active_shared() {
            let sg = SharedGroup::from_meta_group(group);
            shared.put_meta(
                group,
                object_id,
                entries.clone(),
                self.shared_epochs[sg.index()],
            );
        }
        self.meta.insert((group, object_id), entries);
    }

    pub fn clean_meta_cache(&mut self, group: MetaGroup, object_id: i64) {
        self.meta.remove(&(group, object_id));
        if let Some(shared) = self.active_shared() {
            shared.remove_meta(group, object_id);
        }
    }

    pub fn invalidate_all_meta(&mut self, group: MetaGroup) {
        self.meta.retain(|(g, _), _| *g != group);
        if let Some(shared) = self.active_shared() {
            shared.invalidate_group(SharedGroup::from_meta_group(group));
        }
    }

    pub fn get_term(&mut self, id: i64) -> Option<CachedRow> {
        if let Some(row) = self.terms.get(&id) {
            self.hits += 1;
            return Some(row.clone());
        }
        if let Some(shared) = self.active_shared().cloned() {
            if let Some(row) = shared.get_term(id) {
                self.terms.insert(id, row.clone());
                self.hits += 1;
                return Some(row);
            }
            self.refresh_shared_epoch(SharedGroup::Terms);
        }
        self.misses += 1;
        None
    }

    pub fn has_term(&self, id: i64) -> bool {
        self.terms.contains_key(&id)
            || self
                .active_shared()
                .is_some_and(|shared| shared.contains_term(id))
    }

    pub fn add_term(&mut self, id: i64, row: CachedRow) {
        if self.suspended_additions {
            return;
        }
        if let Some(shared) = self.active_shared() {
            shared.put_term(
                id,
                row.clone(),
                self.shared_epochs[SharedGroup::Terms.index()],
            );
        }
        self.terms.entry(id).or_insert(row);
    }

    pub fn get_term_query(&mut self, key: &str) -> Option<Vec<CachedRow>> {
        let salt = self.get_last_changed(b"terms");
        if let Some((stored_salt, rows)) = self.term_queries.get(key)
            && *stored_salt == salt
        {
            self.hits += 1;
            return Some(rows.clone());
        }
        if let Some(shared) = self.active_shared().cloned() {
            if let Some(rows) = shared.get_term_query(key) {
                self.term_queries
                    .insert(key.to_owned(), (salt, rows.clone()));
                self.hits += 1;
                return Some(rows);
            }
            self.refresh_shared_epoch(SharedGroup::Terms);
        }
        self.misses += 1;
        None
    }

    pub fn set_term_query(&mut self, key: String, rows: Vec<CachedRow>) {
        let salt = self.get_last_changed(b"terms");
        if let Some(shared) = self.active_shared() {
            shared.put_term_query(
                key.clone(),
                rows.clone(),
                self.shared_epochs[SharedGroup::Terms.index()],
            );
        }
        self.term_queries.insert(key, (salt, rows));
    }

    pub fn get_object_terms(&mut self, taxonomy: &str, object_id: i64) -> Option<Vec<i64>> {
        if let Some(entry) = self.object_terms.get(&(taxonomy.to_owned(), object_id)) {
            self.hits += 1;
            return Some(entry.term_ids.clone());
        }
        if let Some(shared) = self.active_shared().cloned() {
            if let Some(term_ids) = shared.get_object_terms(taxonomy, object_id) {
                self.object_terms.insert(
                    (taxonomy.to_owned(), object_id),
                    ObjectTermCacheEntry {
                        term_ids: term_ids.clone(),
                    },
                );
                self.hits += 1;
                return Some(term_ids);
            }
            self.refresh_shared_epoch(SharedGroup::ObjectTerms);
        }
        self.misses += 1;
        None
    }

    pub fn has_object_terms(&self, taxonomy: &str, object_id: i64) -> bool {
        self.object_terms
            .contains_key(&(taxonomy.to_owned(), object_id))
            || self
                .active_shared()
                .is_some_and(|shared| shared.contains_object_terms(taxonomy, object_id))
    }

    pub fn set_object_terms(&mut self, taxonomy: &str, object_id: i64, term_ids: Vec<i64>) {
        if let Some(shared) = self.active_shared() {
            shared.put_object_terms(
                taxonomy.to_owned(),
                object_id,
                term_ids.clone(),
                self.shared_epochs[SharedGroup::ObjectTerms.index()],
            );
        }
        self.object_terms.insert(
            (taxonomy.to_owned(), object_id),
            ObjectTermCacheEntry { term_ids },
        );
    }

    pub fn clean_term_cache(&mut self, ids: &[i64]) {
        for id in ids {
            self.terms.remove(id);
            self.meta.remove(&(MetaGroup::Term, *id));
            if let Some(shared) = self.active_shared() {
                shared.remove_term(*id);
            }
        }
        self.set_last_changed(b"terms");
    }

    pub fn clean_object_term_cache(&mut self, object_ids: &[i64], taxonomy: Option<&str>) {
        match taxonomy {
            Some(tax) => {
                for id in object_ids {
                    self.object_terms.remove(&(tax.to_owned(), *id));
                    if let Some(shared) = self.active_shared() {
                        shared.remove_object_terms(*id, Some(tax));
                    }
                }
            }
            None => {
                for id in object_ids {
                    self.object_terms.retain(|(_, oid), _| oid != id);
                    if let Some(shared) = self.active_shared() {
                        shared.remove_object_terms(*id, None);
                    }
                }
            }
        }
        self.set_last_changed(b"terms");
    }

    pub fn invalidate_all_terms(&mut self) {
        self.terms.clear();
        self.object_terms.clear();
        if let Some(shared) = self.active_shared() {
            shared.invalidate_group(SharedGroup::Terms);
            shared.invalidate_group(SharedGroup::ObjectTerms);
        }
        self.set_last_changed(b"terms");
    }

    pub fn get_user(&mut self, id: i64) -> Option<CachedRow> {
        if let Some(row) = self.users.get(&id) {
            self.hits += 1;
            return Some(row.clone());
        }
        if let Some(shared) = self.active_shared().cloned() {
            if let Some(row) = shared.get_user(id) {
                self.users.insert(id, row.clone());
                self.hits += 1;
                return Some(row);
            }
            self.refresh_shared_epoch(SharedGroup::Users);
        }
        self.misses += 1;
        None
    }

    pub fn has_user(&self, id: i64) -> bool {
        self.users.contains_key(&id)
            || self
                .active_shared()
                .is_some_and(|shared| shared.contains_user(id))
    }

    pub fn add_user(&mut self, id: i64, row: CachedRow, login: Option<Vec<u8>>) {
        if self.suspended_additions {
            return;
        }
        if let Some(shared) = self.active_shared() {
            shared.put_user(
                id,
                row.clone(),
                login.clone(),
                self.shared_epochs[SharedGroup::Users.index()],
            );
        }
        if let Some(login) = login {
            self.user_by_login.entry(login).or_insert(id);
        }
        self.users.entry(id).or_insert(row);
    }

    pub fn get_user_id_by_login(&mut self, login: &[u8]) -> Option<i64> {
        if let Some(&id) = self.user_by_login.get(login) {
            self.hits += 1;
            return Some(id);
        }
        if let Some(shared) = self.active_shared().cloned() {
            if let Some(id) = shared.get_user_id_by_login(login) {
                self.user_by_login.insert(login.to_vec(), id);
                self.hits += 1;
                return Some(id);
            }
            self.refresh_shared_epoch(SharedGroup::Users);
        }
        self.misses += 1;
        None
    }

    pub fn clean_user_cache(&mut self, ids: &[i64]) {
        for id in ids {
            self.users.remove(id);
            self.meta.remove(&(MetaGroup::User, *id));
            if let Some(shared) = self.active_shared() {
                shared.remove_user(*id);
            }
        }
        self.user_by_login.retain(|_, uid| !ids.contains(uid));
        self.set_last_changed(b"users");
    }

    pub fn invalidate_all_users(&mut self) {
        self.users.clear();
        self.user_by_login.clear();
        if let Some(shared) = self.active_shared() {
            shared.invalidate_group(SharedGroup::Users);
        }
        self.set_last_changed(b"users");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_changed_and_salted_invalidation() {
        let mut cache = ObjectCache::new(false, 1);
        let t1 = cache.get_last_changed(b"comment");
        assert_eq!(t1, cache.get_last_changed(b"comment"));
        cache.set_comment_query("q1".into(), CommentQueryCacheEntry::Count(42));
        assert!(matches!(
            cache.get_comment_query("q1"),
            Some(CommentQueryCacheEntry::Count(42))
        ));

        let t2 = cache.set_last_changed(b"comment");
        assert!(t2 > t1);
        assert!(cache.get_comment_query("q1").is_none());

        cache
            .set_salted(&Value::String(b"k".to_vec()), Value::Int(7), b"g", &[t2], 0)
            .unwrap();
        assert_eq!(
            cache
                .get_salted(&Value::String(b"k".to_vec()), b"g", &[t2])
                .unwrap(),
            Some(Value::Int(7))
        );
        assert_eq!(
            cache
                .get_salted(&Value::String(b"k".to_vec()), b"g", &[t2 + 1])
                .unwrap(),
            None
        );
    }

    #[test]
    fn clean_comment_cache_and_flush() {
        let mut cache = ObjectCache::new(false, 1);
        let row = vec![("comment_ID".to_string(), Some(b"5".to_vec()))];
        cache.add_comment(5, row.clone());
        assert_eq!(cache.get_comment(5), Some(row.clone()));
        cache.set_comment_query("c".into(), CommentQueryCacheEntry::Count(3));
        cache.clean_comment_cache(&[5]);
        assert_eq!(cache.get_comment(5), None);
        assert!(cache.get_comment_query("c").is_none());

        cache.add_comment(5, row.clone());
        cache.flush_group(b"comment");
        assert_eq!(cache.get_comment(5), None);

        cache.suspend_additions(&Value::Bool(true));
        cache.add_comment(5, row);
        assert_eq!(cache.get_comment(5), None);
    }
}
