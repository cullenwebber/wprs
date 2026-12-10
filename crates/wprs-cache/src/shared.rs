//! Process-wide bounded, thread-safe, 64-shard object cache with lock-free
//! epoch-based write invalidation (SPEC §5.5).
//!
//! Designed as an opt-in L2 backing store behind the request-local
//! [`crate::ObjectCache`]. Request-only groups (arbitrary plugin keys,
//! suspension flags, per-request counts) stay strictly in the request-local
//! `ObjectCache` so user/auth/hook state can never leak across requests.
//!
//! All entity, query, and coherent SQL-read maps are partitioned across 64
//! cache-line-aligned shards (`#[repr(align(64))]`) so concurrent worker
//! threads scale linearly across CPU cores without global `RwLock` contention.
//!
//! Every entry carries the monotonic `EpochStamp` / `DepStamp` captured when it
//! was stored. Every write path (`clean_*_cache`, `flush`, or SQL writes
//! reported by `wprs-db`) atomically bumps the affected group's epoch (and
//! global `write_epoch`), immediately invalidating stale entries in O(1) before
//! reclaiming memory shard-by-shard. Read-through fills re-check the pre-query
//! epoch under the shard write lock so a slow read can never overwrite a newer
//! write.

use crate::{CachedRow, CommentQueryCacheEntry, MetaEntries, MetaGroup, WpQueryCacheEntry};
use foldhash::fast::RandomState;
use hashbrown::{Equivalent, HashMap};
use std::{
    any::Any,
    fmt,
    hash::{Hash, Hasher},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use wprs_php::Value;

type FastMap<K, V> = HashMap<K, V, RandomState>;

const NUM_SHARDS: usize = 64;
const SHARD_MASK: usize = NUM_SHARDS - 1;

/// Configuration for [`SharedObjectCache`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedCacheConfig {
    /// Maximum total cached entries across all shared groups before eviction.
    pub max_entries: usize,
    /// Entry time-to-live in seconds (`0` disables TTL expiry; entries expire
    /// only via explicit write invalidation or capacity eviction).
    pub ttl_secs: u64,
}

impl Default for SharedCacheConfig {
    fn default() -> Self {
        Self {
            max_entries: 10_000,
            ttl_secs: 60,
        }
    }
}

/// Core database-backed cache groups eligible for process-wide sharing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SharedGroup {
    Options = 0,
    Posts = 1,
    PostMeta = 2,
    Comments = 3,
    CommentMeta = 4,
    Terms = 5,
    TermMeta = 6,
    ObjectTerms = 7,
    Users = 8,
    UserMeta = 9,
    /// Catch-all bucket for unmapped/custom/plugin tables or table-less queries.
    /// Invalidated by any unclassified write, links write, or cache flush.
    Other = 10,
}

impl SharedGroup {
    pub const COUNT: usize = 11;

    pub const ALL: [Self; Self::COUNT] = [
        Self::Options,
        Self::Posts,
        Self::PostMeta,
        Self::Comments,
        Self::CommentMeta,
        Self::Terms,
        Self::TermMeta,
        Self::ObjectTerms,
        Self::Users,
        Self::UserMeta,
        Self::Other,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn bit(self) -> u16 {
        1u16 << (self as u16)
    }

    pub const fn from_meta_group(group: MetaGroup) -> Self {
        match group {
            MetaGroup::Post => Self::PostMeta,
            MetaGroup::Comment => Self::CommentMeta,
            MetaGroup::Term => Self::TermMeta,
            MetaGroup::User => Self::UserMeta,
        }
    }

    pub fn from_group_bytes(group: &[u8]) -> Option<Self> {
        match group {
            b"options" => Some(Self::Options),
            b"posts" | b"post-queries" => Some(Self::Posts),
            b"post_meta" => Some(Self::PostMeta),
            b"comment" | b"comment-queries" => Some(Self::Comments),
            b"comment_meta" => Some(Self::CommentMeta),
            b"terms" | b"term-queries" => Some(Self::Terms),
            b"term_meta" => Some(Self::TermMeta),
            b"users" | b"userlogins" | b"userslugs" | b"useremail" => Some(Self::Users),
            b"user_meta" => Some(Self::UserMeta),
            _ if group.ends_with(b"_relationships") => Some(Self::ObjectTerms),
            _ => None,
        }
    }
}

/// Bitmask of [`SharedGroup`] dependencies for multi-table query cache entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SqlDepMask(u16);

impl SqlDepMask {
    pub const EMPTY: Self = Self(0);
    pub const OTHER: Self = Self(SharedGroup::Other.bit());
    pub const ALL: Self = Self((1u16 << SharedGroup::COUNT) - 1);

    #[inline]
    pub const fn single(group: SharedGroup) -> Self {
        Self(group.bit())
    }

    #[inline]
    pub const fn with(self, group: SharedGroup) -> Self {
        Self(self.0 | group.bit())
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub const fn contains(self, group: SharedGroup) -> bool {
        (self.0 & group.bit()) != 0
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Analyze a pure read-only `SELECT` query (no `SQL_CALC_FOUND_ROWS`,
    /// no non-deterministic functions, no session state) and return its exact
    /// [`SharedGroup`] dependency mask, or `None` if not safely cacheable.
    ///
    /// Executes in a single pass over the SQL bytes. Any unknown/unmapped
    /// table or empty table set maps to [`SqlDepMask::OTHER`] so any
    /// unclassified write immediately invalidates it.
    pub fn from_readonly_select(sql: &str) -> Option<Self> {
        analyze_select_sql(sql, false)
    }

    /// Analyze a `WP_Query` SQL statement (which may include
    /// `SQL_CALC_FOUND_ROWS`, handled semantically by `WP_Query` caching both
    /// rows/IDs and `found_posts` together).
    pub fn from_wp_query_sql(sql: &str) -> Option<Self> {
        let mask = analyze_select_sql(sql, true)?;
        Some(mask.with(SharedGroup::Posts))
    }
}

#[inline]
fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// Classify a table identifier (stripped of backticks and database prefix)
/// into its [`SqlDepMask`]. Unknown/plugin tables map to [`SqlDepMask::OTHER`].
#[inline]
fn classify_table_ident(table: &[u8]) -> SqlDepMask {
    let len = table.len();
    if len >= 7 && table[len - 7..].eq_ignore_ascii_case(b"options") {
        SqlDepMask::single(SharedGroup::Options)
    } else if len >= 8 && table[len - 8..].eq_ignore_ascii_case(b"postmeta") {
        SqlDepMask::single(SharedGroup::PostMeta)
    } else if len >= 5 && table[len - 5..].eq_ignore_ascii_case(b"posts") {
        SqlDepMask::single(SharedGroup::Posts)
    } else if len >= 11 && table[len - 11..].eq_ignore_ascii_case(b"commentmeta") {
        SqlDepMask::single(SharedGroup::CommentMeta)
    } else if len >= 8 && table[len - 8..].eq_ignore_ascii_case(b"comments") {
        SqlDepMask::single(SharedGroup::Comments)
    } else if len >= 8 && table[len - 8..].eq_ignore_ascii_case(b"termmeta") {
        SqlDepMask::single(SharedGroup::TermMeta)
    } else if len >= 18 && table[len - 18..].eq_ignore_ascii_case(b"term_relationships") {
        SqlDepMask::single(SharedGroup::Terms).with(SharedGroup::ObjectTerms)
    } else if (len >= 13 && table[len - 13..].eq_ignore_ascii_case(b"term_taxonomy"))
        || (len >= 5 && table[len - 5..].eq_ignore_ascii_case(b"terms"))
    {
        SqlDepMask::single(SharedGroup::Terms)
    } else if len >= 8 && table[len - 8..].eq_ignore_ascii_case(b"usermeta") {
        SqlDepMask::single(SharedGroup::UserMeta)
    } else if len >= 5 && table[len - 5..].eq_ignore_ascii_case(b"users") {
        SqlDepMask::single(SharedGroup::Users)
    } else {
        SqlDepMask::OTHER
    }
}

#[inline]
fn is_forbidden_keyword(tok: &[u8], allow_calc_found_rows: bool) -> bool {
    match tok.len() {
        7 => tok.eq_ignore_ascii_case(b"outfile") || tok.eq_ignore_ascii_case(b"sysdate"),
        8 => {
            tok.eq_ignore_ascii_case(b"get_lock")
                || tok.eq_ignore_ascii_case(b"utc_date")
                || tok.eq_ignore_ascii_case(b"utc_time")
                || tok.eq_ignore_ascii_case(b"dumpfile")
        }
        9 => tok.eq_ignore_ascii_case(b"temporary"),
        10 => tok.eq_ignore_ascii_case(b"found_rows"),
        12 => {
            tok.eq_ignore_ascii_case(b"current_date")
                || tok.eq_ignore_ascii_case(b"current_time")
                || tok.eq_ignore_ascii_case(b"release_lock")
                || tok.eq_ignore_ascii_case(b"is_free_lock")
                || tok.eq_ignore_ascii_case(b"is_used_lock")
        }
        13 => {
            tok.eq_ignore_ascii_case(b"connection_id") || tok.eq_ignore_ascii_case(b"utc_timestamp")
        }
        14 => {
            tok.eq_ignore_ascii_case(b"last_insert_id")
                || tok.eq_ignore_ascii_case(b"unix_timestamp")
        }
        17 => tok.eq_ignore_ascii_case(b"current_timestamp"),
        18 => {
            tok.eq_ignore_ascii_case(b"information_schema")
                || tok.eq_ignore_ascii_case(b"performance_schema")
        }
        19 => !allow_calc_found_rows && tok.eq_ignore_ascii_case(b"sql_calc_found_rows"),
        _ => false,
    }
}

#[inline]
fn is_forbidden_call(tok: &[u8]) -> bool {
    match tok.len() {
        3 => tok.eq_ignore_ascii_case(b"now"),
        4 => {
            tok.eq_ignore_ascii_case(b"rand")
                || tok.eq_ignore_ascii_case(b"uuid")
                || tok.eq_ignore_ascii_case(b"user")
        }
        5 => tok.eq_ignore_ascii_case(b"sleep"),
        6 => tok.eq_ignore_ascii_case(b"schema"),
        7 => tok.eq_ignore_ascii_case(b"sysdate"),
        8 => tok.eq_ignore_ascii_case(b"database"),
        9 => tok.eq_ignore_ascii_case(b"benchmark"),
        11 => tok.eq_ignore_ascii_case(b"system_user"),
        12 => {
            tok.eq_ignore_ascii_case(b"current_user") || tok.eq_ignore_ascii_case(b"session_user")
        }
        _ => false,
    }
}

#[inline]
fn is_from_terminator(tok: &[u8]) -> bool {
    match tok.len() {
        2 => tok.eq_ignore_ascii_case(b"on"),
        3 => tok.eq_ignore_ascii_case(b"for") || tok.eq_ignore_ascii_case(b"set"),
        4 => tok.eq_ignore_ascii_case(b"into") || tok.eq_ignore_ascii_case(b"lock"),
        5 => {
            tok.eq_ignore_ascii_case(b"where")
                || tok.eq_ignore_ascii_case(b"group")
                || tok.eq_ignore_ascii_case(b"order")
                || tok.eq_ignore_ascii_case(b"limit")
                || tok.eq_ignore_ascii_case(b"union")
                || tok.eq_ignore_ascii_case(b"using")
        }
        6 => {
            tok.eq_ignore_ascii_case(b"having")
                || tok.eq_ignore_ascii_case(b"window")
                || tok.eq_ignore_ascii_case(b"select")
                || tok.eq_ignore_ascii_case(b"offset")
        }
        9 => tok.eq_ignore_ascii_case(b"intersect"),
        _ => false,
    }
}

/// Single-pass read-only `SELECT` classifier & safety checker.
fn analyze_select_sql(sql: &str, allow_calc_found_rows: bool) -> Option<SqlDepMask> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    // Skip leading whitespace and /* ... */ comments.
    loop {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            if i + 1 >= len {
                return None;
            }
            i += 2;
            continue;
        }
        break;
    }

    // Must start with `SELECT` followed by whitespace or `(` or `/*`.
    if i + 6 > len || !bytes[i..i + 6].eq_ignore_ascii_case(b"select") {
        return None;
    }
    if i + 6 < len && is_ident_byte(bytes[i + 6]) {
        return None;
    }
    i += 6;

    let mut mask = SqlDepMask::EMPTY;
    let mut in_from = false;
    let mut expect_table = false;
    let mut prev_for = false;
    let mut prev_lock = false;

    while i < len {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' => {
                i += 1;
            }
            // Skip single-quoted string literals ('...' with '' or \' escapes).
            b'\'' => {
                i += 1;
                while i < len {
                    let c = bytes[i];
                    if c == b'\\' {
                        i += 2;
                    } else if c == b'\'' {
                        i += 1;
                        if i < len && bytes[i] == b'\'' {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                prev_for = false;
                prev_lock = false;
            }
            // Skip double-quoted string literals.
            b'"' => {
                i += 1;
                while i < len {
                    let c = bytes[i];
                    if c == b'\\' {
                        i += 2;
                    } else if c == b'"' {
                        i += 1;
                        if i < len && bytes[i] == b'"' {
                            i += 1;
                        } else {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                prev_for = false;
                prev_lock = false;
            }
            // Reject MySQL session/system variables (`@@`) and user-variable assignment (`:=`).
            b'@' => {
                if i + 1 < len && bytes[i + 1] == b'@' {
                    return None;
                }
                i += 1;
                prev_for = false;
                prev_lock = false;
            }
            b':' => {
                if i + 1 < len && bytes[i + 1] == b'=' {
                    return None;
                }
                i += 1;
                prev_for = false;
                prev_lock = false;
            }
            // Skip /* ... */ block comments.
            b'/' if i + 1 < len && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                if i + 1 >= len {
                    return None;
                }
                i += 2;
            }
            // Skip -- line comments.
            b'-' if i + 1 < len && bytes[i + 1] == b'-' => {
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b',' => {
                if in_from {
                    expect_table = true;
                }
                i += 1;
                prev_for = false;
                prev_lock = false;
            }
            b'(' => {
                if expect_table {
                    // Derived table `FROM (SELECT ...)` vs parenthesized join `FROM (t1, t2)`.
                    let mut p = i + 1;
                    while p < len && bytes[p].is_ascii_whitespace() {
                        p += 1;
                    }
                    if p + 6 <= len
                        && bytes[p..p + 6].eq_ignore_ascii_case(b"select")
                        && (p + 6 == len || !is_ident_byte(bytes[p + 6]))
                    {
                        in_from = false;
                        expect_table = false;
                    }
                }
                i += 1;
                prev_for = false;
                prev_lock = false;
            }
            b')' => {
                in_from = false;
                expect_table = false;
                i += 1;
                prev_for = false;
                prev_lock = false;
            }
            b'`' => {
                let start = i + 1;
                i += 1;
                while i < len && bytes[i] != b'`' {
                    i += 1;
                }
                let tok = &bytes[start..i];
                if i < len {
                    i += 1;
                }
                // Check for `db`.`table` qualification.
                let mut next = i;
                while next < len && bytes[next].is_ascii_whitespace() {
                    next += 1;
                }
                if next < len && bytes[next] == b'.' {
                    if tok.eq_ignore_ascii_case(b"mysql")
                        || tok.eq_ignore_ascii_case(b"information_schema")
                        || tok.eq_ignore_ascii_case(b"performance_schema")
                    {
                        return None;
                    }
                    // Consume the dot; the table name follows next.
                    i = next + 1;
                    prev_for = false;
                    prev_lock = false;
                    continue;
                }
                if expect_table && !tok.is_empty() {
                    mask = mask.union(classify_table_ident(tok));
                    expect_table = false;
                }
                prev_for = false;
                prev_lock = false;
            }
            _ if is_ident_byte(b) => {
                let start = i;
                i += 1;
                while i < len && is_ident_byte(bytes[i]) {
                    i += 1;
                }
                let tok = &bytes[start..i];

                // Check multi-word locking clauses (`FOR UPDATE`, `FOR SHARE`, `LOCK IN SHARE MODE`).
                if prev_for
                    && (tok.eq_ignore_ascii_case(b"update") || tok.eq_ignore_ascii_case(b"share"))
                {
                    return None;
                }
                if prev_lock && tok.eq_ignore_ascii_case(b"in") {
                    return None;
                }

                // Check single-token forbidden keywords.
                if is_forbidden_keyword(tok, allow_calc_found_rows) {
                    return None;
                }

                // Peek next non-whitespace byte for `(` (function call) or `.` (schema/table qualifier).
                let mut next = i;
                while next < len && bytes[next].is_ascii_whitespace() {
                    next += 1;
                }
                if next < len && bytes[next] == b'(' && is_forbidden_call(tok) {
                    return None;
                }
                if next < len && bytes[next] == b'.' {
                    if tok.eq_ignore_ascii_case(b"mysql")
                        || tok.eq_ignore_ascii_case(b"information_schema")
                        || tok.eq_ignore_ascii_case(b"performance_schema")
                    {
                        return None;
                    }
                    if expect_table {
                        // Schema-qualified table `db.table`: advance past `.` and keep `expect_table = true`.
                        i = next + 1;
                        prev_for = false;
                        prev_lock = false;
                        continue;
                    }
                }

                if expect_table {
                    // Handle `FROM` followed by table identifier.
                    mask = mask.union(classify_table_ident(tok));
                    expect_table = false;
                } else if (tok.len() == 4
                    && (tok.eq_ignore_ascii_case(b"from") || tok.eq_ignore_ascii_case(b"join")))
                    || (tok.len() == 13 && tok.eq_ignore_ascii_case(b"straight_join"))
                {
                    in_from = true;
                    expect_table = true;
                } else if in_from && is_from_terminator(tok) {
                    in_from = false;
                }

                prev_for = tok.len() == 3 && tok.eq_ignore_ascii_case(b"for");
                prev_lock = tok.len() == 4 && tok.eq_ignore_ascii_case(b"lock");
            }
            _ => {
                i += 1;
                prev_for = false;
                prev_lock = false;
            }
        }
    }

    if mask.is_empty() {
        Some(SqlDepMask::OTHER)
    } else {
        Some(mask)
    }
}

/// Granular database dependency buckets used for write-coherent [`crate::PageCache`]
/// invalidation.
///
/// Mapped directly from [`SharedGroup`] / [`SqlDepMask`] plus `Links` and `Other`.
/// Any write to `Options` or `Other` also bumps the global page epoch so site-wide
/// changes (theme switch, permalink flush, blogname edit, DDL) immediately invalidate
/// every cached page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageBucket {
    Posts = 0,
    Comments = 1,
    Terms = 2,
    Users = 3,
    Options = 4,
    Links = 5,
    Other = 6,
}

impl PageBucket {
    pub const COUNT: usize = 7;

    pub const ALL: [Self; Self::COUNT] = [
        Self::Posts,
        Self::Comments,
        Self::Terms,
        Self::Users,
        Self::Options,
        Self::Links,
        Self::Other,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn bit(self) -> u8 {
        1u8 << (self as u8)
    }

    #[inline]
    pub const fn from_shared_group(group: SharedGroup) -> Self {
        match group {
            SharedGroup::Options => Self::Options,
            SharedGroup::Posts | SharedGroup::PostMeta => Self::Posts,
            SharedGroup::Comments | SharedGroup::CommentMeta => Self::Comments,
            SharedGroup::Terms | SharedGroup::TermMeta | SharedGroup::ObjectTerms => Self::Terms,
            SharedGroup::Users | SharedGroup::UserMeta => Self::Users,
            SharedGroup::Other => Self::Other,
        }
    }
}

/// Bitmask of [`PageBucket`] dependencies attached to each cached HTTP response.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PageDepMask(u8);

impl PageDepMask {
    pub const EMPTY: Self = Self(0);
    pub const POSTS: Self = Self(PageBucket::Posts.bit());
    pub const COMMENTS: Self = Self(PageBucket::Comments.bit());
    pub const TERMS: Self = Self(PageBucket::Terms.bit());
    pub const USERS: Self = Self(PageBucket::Users.bit());
    pub const OPTIONS: Self = Self(PageBucket::Options.bit());
    pub const LINKS: Self = Self(PageBucket::Links.bit());
    pub const OTHER: Self = Self(PageBucket::Other.bit());
    pub const ALL: Self = Self((1u8 << PageBucket::COUNT) - 1);

    #[inline]
    pub const fn single(bucket: PageBucket) -> Self {
        Self(bucket.bit())
    }

    #[inline]
    pub const fn with(self, bucket: PageBucket) -> Self {
        Self(self.0 | bucket.bit())
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub const fn contains(self, bucket: PageBucket) -> bool {
        (self.0 & bucket.bit()) != 0
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Map a [`SqlDepMask`] from the shared object cache into the corresponding
    /// [`PageDepMask`].
    pub const fn from_sql_dep_mask(mask: SqlDepMask) -> Self {
        let mut bits = 0u8;
        if mask.contains(SharedGroup::Posts) || mask.contains(SharedGroup::PostMeta) {
            bits |= Self::POSTS.0;
        }
        if mask.contains(SharedGroup::Comments) || mask.contains(SharedGroup::CommentMeta) {
            bits |= Self::COMMENTS.0;
        }
        if mask.contains(SharedGroup::Terms)
            || mask.contains(SharedGroup::TermMeta)
            || mask.contains(SharedGroup::ObjectTerms)
        {
            bits |= Self::TERMS.0;
        }
        if mask.contains(SharedGroup::Users) || mask.contains(SharedGroup::UserMeta) {
            bits |= Self::USERS.0;
        }
        if mask.contains(SharedGroup::Options) {
            bits |= Self::OPTIONS.0;
        }
        if mask.contains(SharedGroup::Other) {
            bits |= Self::OTHER.0;
        }
        Self(bits)
    }

    /// Classify the [`PageDepMask`] invalidated by an arbitrary SQL statement.
    /// Returns `None` for read-only statements and temporary-table probes.
    /// Unrecognized write/DDL statements conservatively return `Some(Self::OTHER)`
    /// (which bumps the global page epoch).
    pub fn from_write_sql(sql: &str) -> Option<Self> {
        let keyword = leading_sql_keyword(sql);
        if keyword.eq_ignore_ascii_case("SELECT")
            || keyword.eq_ignore_ascii_case("SHOW")
            || keyword.eq_ignore_ascii_case("DESCRIBE")
            || keyword.eq_ignore_ascii_case("DESC")
            || keyword.eq_ignore_ascii_case("EXPLAIN")
            || keyword.eq_ignore_ascii_case("SET")
            || keyword.eq_ignore_ascii_case("USE")
        {
            return None;
        }
        if is_temporary_table_ddl(sql) {
            return None;
        }
        let mut mask = Self::EMPTY;
        if contains_ascii_icase(sql, "options") {
            mask = mask.with(PageBucket::Options);
        }
        if contains_ascii_icase(sql, "commentmeta") || contains_ascii_icase(sql, "comments") {
            mask = mask.with(PageBucket::Comments);
        }
        if contains_ascii_icase(sql, "postmeta") || contains_ascii_icase(sql, "posts") {
            mask = mask.with(PageBucket::Posts);
        }
        if contains_ascii_icase(sql, "termmeta")
            || contains_ascii_icase(sql, "terms")
            || contains_ascii_icase(sql, "term_taxonomy")
            || contains_ascii_icase(sql, "term_relationships")
        {
            mask = mask.with(PageBucket::Terms);
        }
        if contains_ascii_icase(sql, "usermeta") || contains_ascii_icase(sql, "users") {
            mask = mask.with(PageBucket::Users);
        }
        if contains_ascii_icase(sql, "_links") {
            mask = mask.with(PageBucket::Links);
        }
        if mask.is_empty() {
            Some(Self::OTHER)
        } else {
            Some(mask)
        }
    }
}

impl std::ops::BitOr for PageDepMask {
    type Output = Self;

    #[inline]
    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl std::ops::BitOrAssign for PageDepMask {
    #[inline]
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Snapshot of global and per-bucket epochs captured before rendering a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageEpochStamp {
    pub global: u64,
    pub mask: PageDepMask,
    pub buckets: [u64; PageBucket::COUNT],
    pub external_epoch: u64,
}

impl Default for PageEpochStamp {
    fn default() -> Self {
        Self {
            global: 1,
            mask: PageDepMask::ALL,
            buckets: [1; PageBucket::COUNT],
            external_epoch: 0,
        }
    }
}

/// Cache-line-aligned atomic epoch table shared between [`SharedObjectCache`]
/// and [`crate::PageCache`].
///
/// The 8 `AtomicU64` values (`global` + 7 buckets) pack into a single 64-byte
/// cache line so `is_valid` performs an L1-resident lock-free check.
#[repr(align(64))]
#[derive(Debug)]
pub struct PageEpochs {
    global: AtomicU64,
    buckets: [AtomicU64; PageBucket::COUNT],
    write_epoch: Arc<AtomicU64>,
}

impl Default for PageEpochs {
    fn default() -> Self {
        Self::new()
    }
}

impl PageEpochs {
    pub fn new() -> Self {
        Self::with_write_epoch(Arc::new(AtomicU64::new(1)))
    }

    pub fn with_write_epoch(write_epoch: Arc<AtomicU64>) -> Self {
        Self {
            global: AtomicU64::new(1),
            buckets: std::array::from_fn(|_| AtomicU64::new(1)),
            write_epoch,
        }
    }

    #[inline]
    pub fn write_epoch(&self) -> u64 {
        self.write_epoch.load(Ordering::Acquire)
    }

    #[inline]
    pub fn write_epoch_arc(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.write_epoch)
    }

    #[inline]
    pub fn global_epoch(&self) -> u64 {
        self.global.load(Ordering::Acquire)
    }

    #[inline]
    pub fn bucket_epoch(&self, bucket: PageBucket) -> u64 {
        self.buckets[bucket.index()].load(Ordering::Acquire)
    }

    /// Snapshot the current global + masked bucket epochs before executing a read.
    #[inline]
    pub fn snapshot(&self, mask: PageDepMask) -> PageEpochStamp {
        let global = self.global.load(Ordering::Acquire);
        let mut buckets = [0u64; PageBucket::COUNT];
        let mut bits = mask.bits();
        while bits != 0 {
            let idx = bits.trailing_zeros() as usize;
            buckets[idx] = self.buckets[idx].load(Ordering::Acquire);
            bits &= bits - 1;
        }
        PageEpochStamp {
            global,
            mask,
            buckets,
            external_epoch: 0,
        }
    }

    /// Returns `true` iff neither the global epoch nor any bucket in `stamp.mask`
    /// has advanced since `stamp` was captured.
    #[inline]
    pub fn is_valid(&self, stamp: &PageEpochStamp) -> bool {
        if self.global.load(Ordering::Acquire) != stamp.global {
            return false;
        }
        let mut bits = stamp.mask.bits();
        while bits != 0 {
            let idx = bits.trailing_zeros() as usize;
            if self.buckets[idx].load(Ordering::Acquire) != stamp.buckets[idx] {
                return false;
            }
            bits &= bits - 1;
        }
        true
    }

    /// Advance a single bucket. `Options` and `Other` writes also advance `global`
    /// so site-wide settings/schema changes invalidate every cached page at once.
    #[inline]
    pub fn bump_bucket(&self, bucket: PageBucket) {
        self.buckets[bucket.index()].fetch_add(1, Ordering::AcqRel);
        if matches!(bucket, PageBucket::Options | PageBucket::Other) {
            self.global.fetch_add(1, Ordering::AcqRel);
        }
        self.write_epoch.fetch_add(1, Ordering::AcqRel);
    }

    /// Advance all buckets set in `mask`.
    #[inline]
    pub fn bump_mask(&self, mask: PageDepMask) {
        if mask.is_empty() {
            return;
        }
        let mut bits = mask.bits();
        while bits != 0 {
            let idx = bits.trailing_zeros() as usize;
            self.buckets[idx].fetch_add(1, Ordering::AcqRel);
            bits &= bits - 1;
        }
        if mask.contains(PageBucket::Options) || mask.contains(PageBucket::Other) {
            self.global.fetch_add(1, Ordering::AcqRel);
        }
        self.write_epoch.fetch_add(1, Ordering::AcqRel);
    }

    /// Advance the global epoch, invalidating every entry in O(1).
    #[inline]
    pub fn bump_all(&self) {
        self.buckets[PageBucket::Other.index()].fetch_add(1, Ordering::AcqRel);
        self.global.fetch_add(1, Ordering::AcqRel);
        self.write_epoch.fetch_add(1, Ordering::AcqRel);
    }
}

/// Monotonic invalidation token for a single [`SharedGroup`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EpochStamp {
    pub global: u64,
    pub group: u64,
}

/// Monotonic invalidation token spanning a [`SqlDepMask`] of [`SharedGroup`]s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DepStamp {
    pub global: u64,
    pub mask: SqlDepMask,
    pub groups: [u64; SharedGroup::COUNT],
}

/// Snapshot of runtime cache counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SharedCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub entries: usize,
    pub max_entries: usize,
    pub ttl_secs: u64,
    pub evictions: u64,
    pub invalidations: u64,
    pub write_epoch: u64,
}

/// Pluggable process-wide cache backend trait (SPEC §5.5).
pub trait PersistentCache: Send + Sync + fmt::Debug {
    fn epoch(&self, group: SharedGroup) -> EpochStamp;
    fn all_epochs(&self) -> [EpochStamp; SharedGroup::COUNT] {
        std::array::from_fn(|i| self.epoch(SharedGroup::ALL[i]))
    }

    fn dep_stamp(&self, mask: SqlDepMask) -> DepStamp {
        let mut groups = [0u64; SharedGroup::COUNT];
        let mut global = 0u64;
        for g in SharedGroup::ALL {
            let stamp = self.epoch(g);
            global = stamp.global;
            groups[g.index()] = stamp.group;
        }
        DepStamp {
            global,
            mask,
            groups,
        }
    }

    fn write_epoch_arc(&self) -> Option<Arc<AtomicU64>> {
        None
    }

    fn page_epochs_arc(&self) -> Option<Arc<PageEpochs>> {
        None
    }

    fn last_changed(&self, group: SharedGroup) -> u64;
    fn bump_last_changed(&self, group: SharedGroup) -> u64;

    fn get_alloptions(&self) -> Option<Arc<Value>>;
    fn put_alloptions(&self, value: Arc<Value>, expected: EpochStamp) -> bool;

    fn get_options_derived(&self, _key: &'static str) -> Option<Arc<dyn Any + Send + Sync>> {
        None
    }
    fn put_options_derived(
        &self,
        _key: &'static str,
        _value: Arc<dyn Any + Send + Sync>,
        _expected: EpochStamp,
    ) -> bool {
        false
    }

    fn get_option(&self, key: &[u8]) -> Option<Value>;
    fn put_option(&self, key: Vec<u8>, value: Value, expected: EpochStamp) -> bool;

    fn get_group_value(
        &self,
        _group: SharedGroup,
        _group_name: &[u8],
        _key: &[u8],
    ) -> Option<Value> {
        None
    }
    fn put_group_value(
        &self,
        _group: SharedGroup,
        _group_name: Vec<u8>,
        _key: Vec<u8>,
        _value: Value,
        _expected: EpochStamp,
    ) -> bool {
        false
    }

    fn get_post(&self, id: i64) -> Option<CachedRow>;
    fn contains_post(&self, id: i64) -> bool;
    fn put_post(&self, id: i64, row: CachedRow, expected: EpochStamp) -> bool;
    fn remove_post(&self, id: i64);

    fn get_post_query(&self, key: &str, with_terms: bool) -> Option<Vec<CachedRow>>;
    fn put_post_query(
        &self,
        key: String,
        with_terms: bool,
        rows: Vec<CachedRow>,
        expected_posts: EpochStamp,
        expected_terms: Option<EpochStamp>,
    ) -> bool;

    fn get_wp_query(&self, _key: &str, _mask: SqlDepMask) -> Option<WpQueryCacheEntry> {
        None
    }
    fn put_wp_query(&self, _key: String, _entry: WpQueryCacheEntry, _expected: DepStamp) -> bool {
        false
    }

    fn get_sql_rows(&self, _sql: &str, _mask: SqlDepMask) -> Option<Vec<CachedRow>> {
        None
    }
    fn put_sql_rows(&self, _sql: String, _rows: Vec<CachedRow>, _expected: DepStamp) -> bool {
        false
    }

    fn get_query_rows(
        &self,
        _prefix: &str,
        _sql: &str,
        _mask: SqlDepMask,
    ) -> Option<Arc<Vec<CachedRow>>> {
        None
    }
    fn put_query_rows(
        &self,
        _prefix: String,
        _sql: String,
        _rows: Arc<Vec<CachedRow>>,
        _expected: DepStamp,
    ) -> bool {
        false
    }

    fn get_dep_derived(&self, _key: &str, _mask: SqlDepMask) -> Option<Arc<dyn Any + Send + Sync>> {
        None
    }
    fn put_dep_derived(
        &self,
        _key: String,
        _value: Arc<dyn Any + Send + Sync>,
        _expected: DepStamp,
    ) -> bool {
        false
    }

    fn get_sql_column(&self, _sql: &str, _mask: SqlDepMask) -> Option<Vec<Vec<u8>>> {
        None
    }
    fn put_sql_column(&self, _sql: String, _col: Vec<Vec<u8>>, _expected: DepStamp) -> bool {
        false
    }

    fn get_comment(&self, id: i64) -> Option<CachedRow>;
    fn contains_comment(&self, id: i64) -> bool;
    fn put_comment(&self, id: i64, row: CachedRow, expected: EpochStamp) -> bool;
    fn remove_comment(&self, id: i64);

    fn get_comment_query(&self, key: &str) -> Option<CommentQueryCacheEntry>;
    fn put_comment_query(
        &self,
        key: String,
        entry: CommentQueryCacheEntry,
        expected: EpochStamp,
    ) -> bool;

    fn get_meta(&self, group: MetaGroup, object_id: i64) -> Option<MetaEntries>;
    fn contains_meta(&self, group: MetaGroup, object_id: i64) -> bool;
    fn put_meta(
        &self,
        group: MetaGroup,
        object_id: i64,
        entries: MetaEntries,
        expected: EpochStamp,
    ) -> bool;
    fn remove_meta(&self, group: MetaGroup, object_id: i64);

    fn get_term(&self, id: i64) -> Option<CachedRow>;
    fn contains_term(&self, id: i64) -> bool;
    fn put_term(&self, id: i64, row: CachedRow, expected: EpochStamp) -> bool;
    fn remove_term(&self, id: i64);

    fn get_term_query(&self, key: &str) -> Option<Vec<CachedRow>>;
    fn put_term_query(&self, key: String, rows: Vec<CachedRow>, expected: EpochStamp) -> bool;

    fn get_object_terms(&self, taxonomy: &str, object_id: i64) -> Option<Vec<i64>>;
    fn contains_object_terms(&self, taxonomy: &str, object_id: i64) -> bool;
    fn put_object_terms(
        &self,
        taxonomy: String,
        object_id: i64,
        term_ids: Vec<i64>,
        expected: EpochStamp,
    ) -> bool;
    fn remove_object_terms(&self, object_id: i64, taxonomy: Option<&str>);

    fn get_user(&self, id: i64) -> Option<CachedRow>;
    fn contains_user(&self, id: i64) -> bool;
    fn put_user(
        &self,
        id: i64,
        row: CachedRow,
        login: Option<Vec<u8>>,
        expected: EpochStamp,
    ) -> bool;
    fn get_user_id_by_login(&self, login: &[u8]) -> Option<i64>;
    fn get_user_id_by_slug(&self, _slug: &[u8]) -> Option<i64> {
        None
    }
    fn put_user_slug(&self, _slug: Vec<u8>, _id: i64, _expected: EpochStamp) -> bool {
        false
    }
    fn get_user_id_by_email(&self, _email: &[u8]) -> Option<i64> {
        None
    }
    fn put_user_email(&self, _email: Vec<u8>, _id: i64, _expected: EpochStamp) -> bool {
        false
    }
    fn remove_user(&self, id: i64);

    fn invalidate_group(&self, group: SharedGroup);
    fn invalidate_table(&self, table: &str);
    fn invalidate_sql(&self, sql: &str);
    fn flush(&self);
    fn stats(&self) -> SharedCacheStats;
}

#[derive(Clone, Debug)]
struct StampedEntry<T, S = EpochStamp> {
    value: T,
    stamp: S,
    inserted_at: Instant,
    seq: u64,
}

impl<T, S> StampedEntry<T, S> {
    #[inline]
    fn new(value: T, stamp: S, seq: u64) -> Self {
        Self {
            value,
            stamp,
            inserted_at: Instant::now(),
            seq,
        }
    }

    #[inline]
    fn is_expired(&self, ttl: Option<Duration>) -> bool {
        ttl.is_some_and(|limit| self.inserted_at.elapsed() >= limit)
    }
}

type PostQueryKey = (String, bool);
type GroupValueKey = (SharedGroup, Vec<u8>, Vec<u8>);

#[derive(Hash)]
struct GroupValueLookup<'a>(SharedGroup, &'a [u8], &'a [u8]);

impl Equivalent<GroupValueKey> for GroupValueLookup<'_> {
    #[inline]
    fn equivalent(&self, key: &GroupValueKey) -> bool {
        self.0 == key.0 && self.1 == key.1.as_slice() && self.2 == key.2.as_slice()
    }
}

#[derive(Hash)]
struct PostQueryLookup<'a>(&'a str, bool);

impl Equivalent<PostQueryKey> for PostQueryLookup<'_> {
    #[inline]
    fn equivalent(&self, key: &PostQueryKey) -> bool {
        self.1 == key.1 && self.0 == key.0.as_str()
    }
}

#[derive(Hash)]
struct ObjectTermsLookup<'a>(&'a str, i64);

impl Equivalent<(String, i64)> for ObjectTermsLookup<'_> {
    #[inline]
    fn equivalent(&self, key: &(String, i64)) -> bool {
        self.1 == key.1 && self.0 == key.0.as_str()
    }
}

type SqlQueryKey = (String, String);

#[derive(Hash)]
struct SqlQueryLookup<'a>(&'a str, &'a str);

impl Equivalent<SqlQueryKey> for SqlQueryLookup<'_> {
    #[inline]
    fn equivalent(&self, key: &SqlQueryKey) -> bool {
        self.0 == key.0.as_str() && self.1 == key.1.as_str()
    }
}

type CachedRows = Arc<Vec<CachedRow>>;
type CachedColumn = Arc<Vec<Vec<u8>>>;

#[derive(Default)]
struct ShardStore {
    options: FastMap<Vec<u8>, StampedEntry<Arc<Value>>>,
    group_values: FastMap<GroupValueKey, StampedEntry<Arc<Value>>>,
    posts: FastMap<i64, StampedEntry<CachedRow>>,
    post_queries: FastMap<PostQueryKey, StampedEntry<Vec<CachedRow>, DepStamp>>,
    wp_queries: FastMap<String, StampedEntry<WpQueryCacheEntry, DepStamp>>,
    sql_rows: FastMap<SqlQueryKey, StampedEntry<CachedRows, DepStamp>>,
    sql_column: FastMap<String, StampedEntry<CachedColumn, DepStamp>>,
    dep_derived: FastMap<String, StampedEntry<Arc<dyn Any + Send + Sync>, DepStamp>>,
    comments: FastMap<i64, StampedEntry<CachedRow>>,
    comment_queries: FastMap<String, StampedEntry<CommentQueryCacheEntry>>,
    meta: FastMap<(MetaGroup, i64), StampedEntry<MetaEntries>>,
    terms: FastMap<i64, StampedEntry<CachedRow>>,
    term_queries: FastMap<String, StampedEntry<Vec<CachedRow>>>,
    object_terms: FastMap<(String, i64), StampedEntry<Vec<i64>>>,
    users: FastMap<i64, StampedEntry<CachedRow>>,
    user_by_login: FastMap<Vec<u8>, StampedEntry<i64>>,
    user_by_slug: FastMap<Vec<u8>, StampedEntry<i64>>,
    user_by_email: FastMap<Vec<u8>, StampedEntry<i64>>,
}

impl ShardStore {
    fn total_entries(&self) -> usize {
        self.options.len()
            + self.group_values.len()
            + self.posts.len()
            + self.post_queries.len()
            + self.wp_queries.len()
            + self.sql_rows.len()
            + self.sql_column.len()
            + self.dep_derived.len()
            + self.comments.len()
            + self.comment_queries.len()
            + self.meta.len()
            + self.terms.len()
            + self.term_queries.len()
            + self.object_terms.len()
            + self.users.len()
            + self.user_by_login.len()
            + self.user_by_slug.len()
            + self.user_by_email.len()
    }

    fn clear_all(&mut self) -> usize {
        let removed = self.total_entries();
        self.options.clear();
        self.group_values.clear();
        self.posts.clear();
        self.post_queries.clear();
        self.wp_queries.clear();
        self.sql_rows.clear();
        self.sql_column.clear();
        self.dep_derived.clear();
        self.comments.clear();
        self.comment_queries.clear();
        self.meta.clear();
        self.terms.clear();
        self.term_queries.clear();
        self.object_terms.clear();
        self.users.clear();
        self.user_by_login.clear();
        self.user_by_slug.clear();
        self.user_by_email.clear();
        removed
    }

    fn clear_group(&mut self, group: SharedGroup) -> usize {
        let before = self.total_entries();
        self.group_values.retain(|(g, _, _), _| *g != group);
        self.wp_queries.retain(|_, e| !e.stamp.mask.contains(group));
        self.sql_rows.retain(|_, e| !e.stamp.mask.contains(group));
        self.sql_column.retain(|_, e| !e.stamp.mask.contains(group));
        self.dep_derived
            .retain(|_, e| !e.stamp.mask.contains(group));
        match group {
            SharedGroup::Options => {
                self.options.clear();
            }
            SharedGroup::Posts => {
                self.posts.clear();
                self.post_queries.clear();
            }
            SharedGroup::PostMeta => self.meta.retain(|(g, _), _| *g != MetaGroup::Post),
            SharedGroup::Comments => {
                self.comments.clear();
                self.comment_queries.clear();
            }
            SharedGroup::CommentMeta => self.meta.retain(|(g, _), _| *g != MetaGroup::Comment),
            SharedGroup::Terms => {
                self.terms.clear();
                self.term_queries.clear();
                self.post_queries.retain(|(_, with_terms), _| !*with_terms);
            }
            SharedGroup::TermMeta => self.meta.retain(|(g, _), _| *g != MetaGroup::Term),
            SharedGroup::ObjectTerms => {
                self.object_terms.clear();
                self.post_queries.retain(|(_, with_terms), _| !*with_terms);
            }
            SharedGroup::Users => {
                self.users.clear();
                self.user_by_login.clear();
                self.user_by_slug.clear();
                self.user_by_email.clear();
            }
            SharedGroup::UserMeta => self.meta.retain(|(g, _), _| *g != MetaGroup::User),
            SharedGroup::Other => {}
        }
        before.saturating_sub(self.total_entries())
    }

    fn evict_expired(&mut self, ttl: Option<Duration>) -> usize {
        let Some(limit) = ttl else {
            return 0;
        };
        let before = self.total_entries();
        self.options.retain(|_, e| !e.is_expired(Some(limit)));
        self.group_values.retain(|_, e| !e.is_expired(Some(limit)));
        self.posts.retain(|_, e| !e.is_expired(Some(limit)));
        self.post_queries.retain(|_, e| !e.is_expired(Some(limit)));
        self.wp_queries.retain(|_, e| !e.is_expired(Some(limit)));
        self.sql_rows.retain(|_, e| !e.is_expired(Some(limit)));
        self.sql_column.retain(|_, e| !e.is_expired(Some(limit)));
        self.dep_derived.retain(|_, e| !e.is_expired(Some(limit)));
        self.comments.retain(|_, e| !e.is_expired(Some(limit)));
        self.comment_queries
            .retain(|_, e| !e.is_expired(Some(limit)));
        self.meta.retain(|_, e| !e.is_expired(Some(limit)));
        self.terms.retain(|_, e| !e.is_expired(Some(limit)));
        self.term_queries.retain(|_, e| !e.is_expired(Some(limit)));
        self.object_terms.retain(|_, e| !e.is_expired(Some(limit)));
        self.users.retain(|_, e| !e.is_expired(Some(limit)));
        self.user_by_login.retain(|_, e| !e.is_expired(Some(limit)));
        self.user_by_slug.retain(|_, e| !e.is_expired(Some(limit)));
        self.user_by_email.retain(|_, e| !e.is_expired(Some(limit)));
        before.saturating_sub(self.total_entries())
    }

    /// Evict up to `target` oldest entries by sequence number from this shard.
    fn evict_oldest(&mut self, target: usize) -> usize {
        let before = self.total_entries();
        if before == 0 || target == 0 {
            return 0;
        }
        let mut seqs = Vec::with_capacity(before);
        seqs.extend(self.options.values().map(|e| e.seq));
        seqs.extend(self.group_values.values().map(|e| e.seq));
        seqs.extend(self.posts.values().map(|e| e.seq));
        seqs.extend(self.post_queries.values().map(|e| e.seq));
        seqs.extend(self.wp_queries.values().map(|e| e.seq));
        seqs.extend(self.sql_rows.values().map(|e| e.seq));
        seqs.extend(self.sql_column.values().map(|e| e.seq));
        seqs.extend(self.dep_derived.values().map(|e| e.seq));
        seqs.extend(self.comments.values().map(|e| e.seq));
        seqs.extend(self.comment_queries.values().map(|e| e.seq));
        seqs.extend(self.meta.values().map(|e| e.seq));
        seqs.extend(self.terms.values().map(|e| e.seq));
        seqs.extend(self.term_queries.values().map(|e| e.seq));
        seqs.extend(self.object_terms.values().map(|e| e.seq));
        seqs.extend(self.users.values().map(|e| e.seq));
        seqs.extend(self.user_by_login.values().map(|e| e.seq));
        seqs.extend(self.user_by_slug.values().map(|e| e.seq));
        seqs.extend(self.user_by_email.values().map(|e| e.seq));

        let nth = target.min(seqs.len()).saturating_sub(1);
        let (_, &mut cutoff, _) = seqs.select_nth_unstable(nth);

        self.options.retain(|_, e| e.seq > cutoff);
        self.group_values.retain(|_, e| e.seq > cutoff);
        self.posts.retain(|_, e| e.seq > cutoff);
        self.post_queries.retain(|_, e| e.seq > cutoff);
        self.wp_queries.retain(|_, e| e.seq > cutoff);
        self.sql_rows.retain(|_, e| e.seq > cutoff);
        self.sql_column.retain(|_, e| e.seq > cutoff);
        self.dep_derived.retain(|_, e| e.seq > cutoff);
        self.comments.retain(|_, e| e.seq > cutoff);
        self.comment_queries.retain(|_, e| e.seq > cutoff);
        self.meta.retain(|_, e| e.seq > cutoff);
        self.terms.retain(|_, e| e.seq > cutoff);
        self.term_queries.retain(|_, e| e.seq > cutoff);
        self.object_terms.retain(|_, e| e.seq > cutoff);
        self.users.retain(|_, e| e.seq > cutoff);
        self.user_by_login.retain(|_, e| e.seq > cutoff);
        self.user_by_slug.retain(|_, e| e.seq > cutoff);
        self.user_by_email.retain(|_, e| e.seq > cutoff);

        before.saturating_sub(self.total_entries())
    }
}

#[repr(align(64))]
struct CacheShard {
    store: RwLock<ShardStore>,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl Default for CacheShard {
    fn default() -> Self {
        Self {
            store: RwLock::new(ShardStore::default()),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }
}

impl CacheShard {
    #[inline]
    fn record_hit(&self) {
        self.hits.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    fn record_miss(&self) {
        self.misses.fetch_add(1, Ordering::Relaxed);
    }
}

#[repr(align(64))]
struct EpochState {
    global_epoch: AtomicU64,
    group_epochs: [AtomicU64; SharedGroup::COUNT],
    page_epochs: Arc<PageEpochs>,
}

#[repr(align(64))]
struct GlobalHitMiss {
    hits: AtomicU64,
    misses: AtomicU64,
}

#[repr(align(64))]
struct WriteCounters {
    entry_count: AtomicUsize,
    evict_cursor: AtomicUsize,
    seq: AtomicU64,
    evictions: AtomicU64,
    invalidations: AtomicU64,
}

#[inline]
fn shard_index_i64(id: i64) -> usize {
    let mut x = id as u64;
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    (x as usize) & SHARD_MASK
}

#[inline]
fn shard_index_bytes(bytes: &[u8]) -> usize {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    (h as usize) & SHARD_MASK
}

#[inline]
fn shard_index_hash<H: Hash>(value: &H) -> usize {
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
    let mut hasher = FnvHasher(0xcbf2_9ce4_8422_2325);
    value.hash(&mut hasher);
    (hasher.finish() as usize) & SHARD_MASK
}

/// Thread-safe, bounded, 64-shard epoch-validated in-process object cache.
pub struct SharedObjectCache {
    config: SharedCacheConfig,
    ttl: Option<Duration>,
    epochs: EpochState,
    alloptions: RwLock<Option<StampedEntry<Arc<Value>>>>,
    options_derived: RwLock<FastMap<&'static str, StampedEntry<Arc<dyn Any + Send + Sync>>>>,
    global_stats: GlobalHitMiss,
    shards: [CacheShard; NUM_SHARDS],
    counters: WriteCounters,
}

impl fmt::Debug for SharedObjectCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedObjectCache")
            .field("config", &self.config)
            .field("stats", &self.stats())
            .finish()
    }
}

impl SharedObjectCache {
    pub fn new(config: SharedCacheConfig) -> Self {
        let ttl = (config.ttl_secs > 0).then(|| Duration::from_secs(config.ttl_secs));
        Self {
            config,
            ttl,
            epochs: EpochState {
                global_epoch: AtomicU64::new(1),
                group_epochs: std::array::from_fn(|_| AtomicU64::new(1)),
                page_epochs: Arc::new(PageEpochs::new()),
            },
            alloptions: RwLock::new(None),
            options_derived: RwLock::new(FastMap::with_hasher(RandomState::default())),
            global_stats: GlobalHitMiss {
                hits: AtomicU64::new(0),
                misses: AtomicU64::new(0),
            },
            shards: std::array::from_fn(|_| CacheShard::default()),
            counters: WriteCounters {
                entry_count: AtomicUsize::new(0),
                evict_cursor: AtomicUsize::new(0),
                seq: AtomicU64::new(0),
                evictions: AtomicU64::new(0),
                invalidations: AtomicU64::new(0),
            },
        }
    }

    #[inline]
    fn next_seq(&self) -> u64 {
        self.counters
            .seq
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1)
    }

    #[inline]
    fn record_hit(&self) {
        self.global_stats.hits.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    fn record_miss(&self) {
        self.global_stats.misses.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    fn current_epoch(&self, group: SharedGroup) -> EpochStamp {
        EpochStamp {
            global: self.epochs.global_epoch.load(Ordering::Acquire),
            group: self.epochs.group_epochs[group.index()].load(Ordering::Acquire),
        }
    }

    #[inline]
    fn current_dep_stamp(&self, mask: SqlDepMask) -> DepStamp {
        let global = self.epochs.global_epoch.load(Ordering::Acquire);
        let mut groups = [0u64; SharedGroup::COUNT];
        let mut bits = mask.bits();
        while bits != 0 {
            let idx = bits.trailing_zeros() as usize;
            groups[idx] = self.epochs.group_epochs[idx].load(Ordering::Acquire);
            bits &= bits - 1;
        }
        DepStamp {
            global,
            mask,
            groups,
        }
    }

    #[inline]
    fn is_dep_stamp_valid(&self, stamp: &DepStamp) -> bool {
        if self.epochs.global_epoch.load(Ordering::Acquire) != stamp.global {
            return false;
        }
        let mut bits = stamp.mask.bits();
        while bits != 0 {
            let idx = bits.trailing_zeros() as usize;
            if self.epochs.group_epochs[idx].load(Ordering::Acquire) != stamp.groups[idx] {
                return false;
            }
            bits &= bits - 1;
        }
        true
    }

    fn dec_entries(&self, count: usize) {
        if count == 0 {
            return;
        }
        let _ = self
            .counters
            .entry_count
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_sub(count))
            });
    }

    /// Ensure total entry count is below `max_entries` before inserting a new
    /// key. On the steady-state fast path (`entry_count < max_entries`), this
    /// is a single relaxed atomic load.
    fn make_room_if_needed(&self) {
        let max = self.config.max_entries;
        if max == 0 || self.counters.entry_count.load(Ordering::Relaxed) < max {
            return;
        }
        let start = self.counters.evict_cursor.fetch_add(1, Ordering::Relaxed) & SHARD_MASK;
        // Pass 1: drop TTL-expired entries across shards.
        if self.ttl.is_some() {
            for step in 0..NUM_SHARDS {
                if self.counters.entry_count.load(Ordering::Relaxed) < max {
                    return;
                }
                let idx = (start + step) & SHARD_MASK;
                let mut store = self.shards[idx].store.write().expect("shared cache lock");
                let removed = store.evict_expired(self.ttl);
                if removed > 0 {
                    self.dec_entries(removed);
                    self.counters
                        .evictions
                        .fetch_add(removed as u64, Ordering::Relaxed);
                }
            }
        }
        // Pass 2: evict oldest entries from populated shards (one shard lock at a time).
        let target_total = (self
            .counters
            .entry_count
            .load(Ordering::Relaxed)
            .saturating_sub(max)
            + 1)
        .max((max / 10).max(1));
        let mut evicted_total = 0usize;
        for step in 0..NUM_SHARDS {
            if evicted_total >= target_total
                && self.counters.entry_count.load(Ordering::Relaxed) < max
            {
                return;
            }
            let idx = (start + step) & SHARD_MASK;
            let mut store = self.shards[idx].store.write().expect("shared cache lock");
            let shard_len = store.total_entries();
            if shard_len == 0 {
                continue;
            }
            let want = (target_total.saturating_sub(evicted_total))
                .max(1)
                .min(shard_len);
            let removed = store.evict_oldest(want);
            if removed > 0 {
                evicted_total += removed;
                self.dec_entries(removed);
                self.counters
                    .evictions
                    .fetch_add(removed as u64, Ordering::Relaxed);
            }
        }
        // If max == 1 and only alloptions remains, clear alloptions.
        if max == 1 && self.counters.entry_count.load(Ordering::Relaxed) >= max {
            let mut all = self.alloptions.write().expect("shared cache lock");
            if all.take().is_some() {
                self.dec_entries(1);
                self.counters.evictions.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

fn contains_ascii_icase(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn leading_sql_keyword(sql: &str) -> &str {
    let mut rest = sql.trim_start();
    // Skip leading /* ... */ comments if any.
    while let Some(after) = rest.strip_prefix("/*") {
        let Some(end) = after.find("*/") else {
            break;
        };
        rest = after[end + 2..].trim_start();
    }
    rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next()
        .unwrap_or("")
}

/// Returns true only for `CREATE TEMPORARY ...` or `DROP TEMPORARY ...` DDL
/// statements (checked strictly on the leading SQL tokens outside comments and
/// string literals, never by substring search across literal values).
fn is_temporary_table_ddl(sql: &str) -> bool {
    fn skip_ws_and_comments(mut s: &str) -> &str {
        loop {
            s = s.trim_start();
            if let Some(after) = s.strip_prefix("/*") {
                if let Some(end) = after.find("*/") {
                    s = &after[end + 2..];
                    continue;
                }
                return "";
            }
            if let Some(after) = s.strip_prefix("--") {
                if let Some(nl) = after.find('\n') {
                    s = &after[nl + 1..];
                    continue;
                }
                return "";
            }
            break;
        }
        s
    }
    let rest = skip_ws_and_comments(sql);
    let first_end = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(rest.len());
    let first = &rest[..first_end];
    if !first.eq_ignore_ascii_case("CREATE") && !first.eq_ignore_ascii_case("DROP") {
        return false;
    }
    let after_first = skip_ws_and_comments(&rest[first_end..]);
    let second_end = after_first
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(after_first.len());
    after_first[..second_end].eq_ignore_ascii_case("TEMPORARY")
}

impl PersistentCache for SharedObjectCache {
    fn epoch(&self, group: SharedGroup) -> EpochStamp {
        self.current_epoch(group)
    }

    fn dep_stamp(&self, mask: SqlDepMask) -> DepStamp {
        self.current_dep_stamp(mask)
    }

    fn write_epoch_arc(&self) -> Option<Arc<AtomicU64>> {
        Some(self.epochs.page_epochs.write_epoch_arc())
    }

    fn page_epochs_arc(&self) -> Option<Arc<PageEpochs>> {
        Some(Arc::clone(&self.epochs.page_epochs))
    }

    fn last_changed(&self, group: SharedGroup) -> u64 {
        let stamp = self.current_epoch(group);
        // Combine global and group epochs into a single monotonic salt.
        (stamp.global << 32) ^ stamp.group
    }

    fn bump_last_changed(&self, group: SharedGroup) -> u64 {
        self.epochs.group_epochs[group.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs
            .page_epochs
            .bump_bucket(PageBucket::from_shared_group(group));
        self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
        self.last_changed(group)
    }

    fn get_alloptions(&self) -> Option<Arc<Value>> {
        let expected = self.current_epoch(SharedGroup::Options);
        let guard = self.alloptions.read().expect("shared cache lock");
        match &*guard {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                self.record_hit();
                Some(Arc::clone(&entry.value))
            }
            _ => {
                self.record_miss();
                None
            }
        }
    }

    fn put_alloptions(&self, value: Arc<Value>, expected: EpochStamp) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let mut guard = self.alloptions.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::Options) != expected {
            return false;
        }
        let was_none = guard.is_none();
        *guard = Some(StampedEntry::new(value, expected, self.next_seq()));
        if was_none {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn get_options_derived(&self, key: &'static str) -> Option<Arc<dyn Any + Send + Sync>> {
        let expected = self.current_epoch(SharedGroup::Options);
        let guard = self.options_derived.read().expect("shared cache lock");
        match guard.get(key) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                self.record_hit();
                Some(Arc::clone(&entry.value))
            }
            _ => None,
        }
    }

    fn put_options_derived(
        &self,
        key: &'static str,
        value: Arc<dyn Any + Send + Sync>,
        expected: EpochStamp,
    ) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        let mut guard = self.options_derived.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::Options) != expected {
            return false;
        }
        guard.insert(key, StampedEntry::new(value, expected, self.next_seq()));
        true
    }

    fn get_option(&self, key: &[u8]) -> Option<Value> {
        let expected = self.current_epoch(SharedGroup::Options);
        let shard = &self.shards[shard_index_bytes(key)];
        let store = shard.store.read().expect("shared cache lock");
        match store.options.get(key) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some((*entry.value).clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn put_option(&self, key: Vec<u8>, value: Value, expected: EpochStamp) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let shard = &self.shards[shard_index_bytes(&key)];
        let mut store = shard.store.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::Options) != expected {
            return false;
        }
        let existed = store
            .options
            .insert(
                key,
                StampedEntry::new(Arc::new(value), expected, self.next_seq()),
            )
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn get_group_value(&self, group: SharedGroup, group_name: &[u8], key: &[u8]) -> Option<Value> {
        let expected = self.current_epoch(group);
        let lookup = GroupValueLookup(group, group_name, key);
        let shard = &self.shards[shard_index_hash(&lookup)];
        let store = shard.store.read().expect("shared cache lock");
        match store.group_values.get(&lookup) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some((*entry.value).clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn put_group_value(
        &self,
        group: SharedGroup,
        group_name: Vec<u8>,
        key: Vec<u8>,
        value: Value,
        expected: EpochStamp,
    ) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let idx = shard_index_hash(&GroupValueLookup(
            group,
            group_name.as_slice(),
            key.as_slice(),
        ));
        let mut store = self.shards[idx].store.write().expect("shared cache lock");
        if self.current_epoch(group) != expected {
            return false;
        }
        let existed = store
            .group_values
            .insert(
                (group, group_name, key),
                StampedEntry::new(Arc::new(value), expected, self.next_seq()),
            )
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn get_post(&self, id: i64) -> Option<CachedRow> {
        let expected = self.current_epoch(SharedGroup::Posts);
        let shard = &self.shards[shard_index_i64(id)];
        let store = shard.store.read().expect("shared cache lock");
        match store.posts.get(&id) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some(entry.value.clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn contains_post(&self, id: i64) -> bool {
        let expected = self.current_epoch(SharedGroup::Posts);
        let shard = &self.shards[shard_index_i64(id)];
        let store = shard.store.read().expect("shared cache lock");
        store
            .posts
            .get(&id)
            .is_some_and(|entry| entry.stamp == expected && !entry.is_expired(self.ttl))
    }

    fn put_post(&self, id: i64, row: CachedRow, expected: EpochStamp) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let shard = &self.shards[shard_index_i64(id)];
        let mut store = shard.store.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::Posts) != expected {
            return false;
        }
        let existed = store
            .posts
            .insert(id, StampedEntry::new(row, expected, self.next_seq()))
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn remove_post(&self, id: i64) {
        self.epochs.group_epochs[SharedGroup::Posts.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs.group_epochs[SharedGroup::PostMeta.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs.page_epochs.bump_bucket(PageBucket::Posts);
        self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
        let shard = &self.shards[shard_index_i64(id)];
        {
            let mut store = shard.store.write().expect("shared cache lock");
            if store.posts.remove(&id).is_some() {
                self.dec_entries(1);
            }
        }
        let meta_shard = &self.shards[shard_index_hash(&(MetaGroup::Post, id))];
        {
            let mut store = meta_shard.store.write().expect("shared cache lock");
            if store.meta.remove(&(MetaGroup::Post, id)).is_some() {
                self.dec_entries(1);
            }
        }
    }

    fn get_post_query(&self, key: &str, with_terms: bool) -> Option<Vec<CachedRow>> {
        let lookup = PostQueryLookup(key, with_terms);
        let shard = &self.shards[shard_index_hash(&lookup)];
        let store = shard.store.read().expect("shared cache lock");
        match store.post_queries.get(&lookup) {
            Some(entry) if !entry.is_expired(self.ttl) && self.is_dep_stamp_valid(&entry.stamp) => {
                shard.record_hit();
                Some(entry.value.clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn put_post_query(
        &self,
        key: String,
        with_terms: bool,
        rows: Vec<CachedRow>,
        expected_posts: EpochStamp,
        expected_terms: Option<EpochStamp>,
    ) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let mut mask = SqlDepMask::single(SharedGroup::Posts);
        if with_terms {
            mask = mask.with(SharedGroup::Terms).with(SharedGroup::ObjectTerms);
        }
        let idx = shard_index_hash(&PostQueryLookup(key.as_str(), with_terms));
        let mut store = self.shards[idx].store.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::Posts) != expected_posts {
            return false;
        }
        if let Some(expected_t) = expected_terms
            && self.current_epoch(SharedGroup::Terms) != expected_t
        {
            return false;
        }
        let stamp = self.current_dep_stamp(mask);
        let existed = store
            .post_queries
            .insert(
                (key, with_terms),
                StampedEntry::new(rows, stamp, self.next_seq()),
            )
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn get_wp_query(&self, key: &str, mask: SqlDepMask) -> Option<WpQueryCacheEntry> {
        let shard = &self.shards[shard_index_bytes(key.as_bytes())];
        let store = shard.store.read().expect("shared cache lock");
        match store.wp_queries.get(key) {
            Some(entry)
                if entry.stamp.mask == mask
                    && !entry.is_expired(self.ttl)
                    && self.is_dep_stamp_valid(&entry.stamp) =>
            {
                shard.record_hit();
                Some(entry.value.clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn put_wp_query(&self, key: String, entry: WpQueryCacheEntry, expected: DepStamp) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let idx = shard_index_bytes(key.as_bytes());
        let mut store = self.shards[idx].store.write().expect("shared cache lock");
        if !self.is_dep_stamp_valid(&expected) {
            return false;
        }
        let existed = store
            .wp_queries
            .insert(key, StampedEntry::new(entry, expected, self.next_seq()))
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn get_sql_rows(&self, sql: &str, mask: SqlDepMask) -> Option<Vec<CachedRow>> {
        self.get_query_rows("", sql, mask)
            .map(|rows| (*rows).clone())
    }

    fn put_sql_rows(&self, sql: String, rows: Vec<CachedRow>, expected: DepStamp) -> bool {
        self.put_query_rows(String::new(), sql, Arc::new(rows), expected)
    }

    fn get_query_rows(
        &self,
        prefix: &str,
        sql: &str,
        mask: SqlDepMask,
    ) -> Option<Arc<Vec<CachedRow>>> {
        let lookup = SqlQueryLookup(prefix, sql);
        let shard = &self.shards[shard_index_hash(&lookup)];
        let store = shard.store.read().expect("shared cache lock");
        match store.sql_rows.get(&lookup) {
            Some(entry)
                if entry.stamp.mask == mask
                    && !entry.is_expired(self.ttl)
                    && self.is_dep_stamp_valid(&entry.stamp) =>
            {
                shard.record_hit();
                Some(Arc::clone(&entry.value))
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn put_query_rows(
        &self,
        prefix: String,
        sql: String,
        rows: Arc<Vec<CachedRow>>,
        expected: DepStamp,
    ) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let idx = shard_index_hash(&SqlQueryLookup(prefix.as_str(), sql.as_str()));
        let mut store = self.shards[idx].store.write().expect("shared cache lock");
        if !self.is_dep_stamp_valid(&expected) {
            return false;
        }
        let existed = store
            .sql_rows
            .insert(
                (prefix, sql),
                StampedEntry::new(rows, expected, self.next_seq()),
            )
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn get_dep_derived(&self, key: &str, mask: SqlDepMask) -> Option<Arc<dyn Any + Send + Sync>> {
        let shard = &self.shards[shard_index_bytes(key.as_bytes())];
        let store = shard.store.read().expect("shared cache lock");
        match store.dep_derived.get(key) {
            Some(entry)
                if entry.stamp.mask == mask
                    && !entry.is_expired(self.ttl)
                    && self.is_dep_stamp_valid(&entry.stamp) =>
            {
                shard.record_hit();
                Some(Arc::clone(&entry.value))
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn put_dep_derived(
        &self,
        key: String,
        value: Arc<dyn Any + Send + Sync>,
        expected: DepStamp,
    ) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let idx = shard_index_bytes(key.as_bytes());
        let mut store = self.shards[idx].store.write().expect("shared cache lock");
        if !self.is_dep_stamp_valid(&expected) {
            return false;
        }
        let existed = store
            .dep_derived
            .insert(key, StampedEntry::new(value, expected, self.next_seq()))
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn get_sql_column(&self, sql: &str, mask: SqlDepMask) -> Option<Vec<Vec<u8>>> {
        let shard = &self.shards[shard_index_bytes(sql.as_bytes())];
        let store = shard.store.read().expect("shared cache lock");
        match store.sql_column.get(sql) {
            Some(entry)
                if entry.stamp.mask == mask
                    && !entry.is_expired(self.ttl)
                    && self.is_dep_stamp_valid(&entry.stamp) =>
            {
                shard.record_hit();
                Some((*entry.value).clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn put_sql_column(&self, sql: String, col: Vec<Vec<u8>>, expected: DepStamp) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let idx = shard_index_bytes(sql.as_bytes());
        let mut store = self.shards[idx].store.write().expect("shared cache lock");
        if !self.is_dep_stamp_valid(&expected) {
            return false;
        }
        let existed = store
            .sql_column
            .insert(
                sql,
                StampedEntry::new(Arc::new(col), expected, self.next_seq()),
            )
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn get_comment(&self, id: i64) -> Option<CachedRow> {
        let expected = self.current_epoch(SharedGroup::Comments);
        let shard = &self.shards[shard_index_i64(id)];
        let store = shard.store.read().expect("shared cache lock");
        match store.comments.get(&id) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some(entry.value.clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn contains_comment(&self, id: i64) -> bool {
        let expected = self.current_epoch(SharedGroup::Comments);
        let shard = &self.shards[shard_index_i64(id)];
        let store = shard.store.read().expect("shared cache lock");
        store
            .comments
            .get(&id)
            .is_some_and(|entry| entry.stamp == expected && !entry.is_expired(self.ttl))
    }

    fn put_comment(&self, id: i64, row: CachedRow, expected: EpochStamp) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let shard = &self.shards[shard_index_i64(id)];
        let mut store = shard.store.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::Comments) != expected {
            return false;
        }
        let existed = store
            .comments
            .insert(id, StampedEntry::new(row, expected, self.next_seq()))
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn remove_comment(&self, id: i64) {
        self.epochs.group_epochs[SharedGroup::Comments.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs.page_epochs.bump_bucket(PageBucket::Comments);
        self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
        let shard = &self.shards[shard_index_i64(id)];
        let mut store = shard.store.write().expect("shared cache lock");
        if store.comments.remove(&id).is_some() {
            self.dec_entries(1);
        }
    }

    fn get_comment_query(&self, key: &str) -> Option<CommentQueryCacheEntry> {
        let expected = self.current_epoch(SharedGroup::Comments);
        let shard = &self.shards[shard_index_bytes(key.as_bytes())];
        let store = shard.store.read().expect("shared cache lock");
        match store.comment_queries.get(key) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some(entry.value.clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn put_comment_query(
        &self,
        key: String,
        entry: CommentQueryCacheEntry,
        expected: EpochStamp,
    ) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let shard = &self.shards[shard_index_bytes(key.as_bytes())];
        let mut store = shard.store.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::Comments) != expected {
            return false;
        }
        let existed = store
            .comment_queries
            .insert(key, StampedEntry::new(entry, expected, self.next_seq()))
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn get_meta(&self, group: MetaGroup, object_id: i64) -> Option<MetaEntries> {
        let shared_group = SharedGroup::from_meta_group(group);
        let expected = self.current_epoch(shared_group);
        let shard = &self.shards[shard_index_hash(&(group, object_id))];
        let store = shard.store.read().expect("shared cache lock");
        match store.meta.get(&(group, object_id)) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some(entry.value.clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn contains_meta(&self, group: MetaGroup, object_id: i64) -> bool {
        let shared_group = SharedGroup::from_meta_group(group);
        let expected = self.current_epoch(shared_group);
        let shard = &self.shards[shard_index_hash(&(group, object_id))];
        let store = shard.store.read().expect("shared cache lock");
        store
            .meta
            .get(&(group, object_id))
            .is_some_and(|entry| entry.stamp == expected && !entry.is_expired(self.ttl))
    }

    fn put_meta(
        &self,
        group: MetaGroup,
        object_id: i64,
        entries: MetaEntries,
        expected: EpochStamp,
    ) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let shared_group = SharedGroup::from_meta_group(group);
        let shard = &self.shards[shard_index_hash(&(group, object_id))];
        let mut store = shard.store.write().expect("shared cache lock");
        if self.current_epoch(shared_group) != expected {
            return false;
        }
        let existed = store
            .meta
            .insert(
                (group, object_id),
                StampedEntry::new(entries, expected, self.next_seq()),
            )
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn remove_meta(&self, group: MetaGroup, object_id: i64) {
        let shared_group = SharedGroup::from_meta_group(group);
        self.epochs.group_epochs[shared_group.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs
            .page_epochs
            .bump_bucket(PageBucket::from_shared_group(shared_group));
        self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
        let shard = &self.shards[shard_index_hash(&(group, object_id))];
        let mut store = shard.store.write().expect("shared cache lock");
        if store.meta.remove(&(group, object_id)).is_some() {
            self.dec_entries(1);
        }
    }

    fn get_term(&self, id: i64) -> Option<CachedRow> {
        let expected = self.current_epoch(SharedGroup::Terms);
        let shard = &self.shards[shard_index_i64(id)];
        let store = shard.store.read().expect("shared cache lock");
        match store.terms.get(&id) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some(entry.value.clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn contains_term(&self, id: i64) -> bool {
        let expected = self.current_epoch(SharedGroup::Terms);
        let shard = &self.shards[shard_index_i64(id)];
        let store = shard.store.read().expect("shared cache lock");
        store
            .terms
            .get(&id)
            .is_some_and(|entry| entry.stamp == expected && !entry.is_expired(self.ttl))
    }

    fn put_term(&self, id: i64, row: CachedRow, expected: EpochStamp) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let shard = &self.shards[shard_index_i64(id)];
        let mut store = shard.store.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::Terms) != expected {
            return false;
        }
        let existed = store
            .terms
            .insert(id, StampedEntry::new(row, expected, self.next_seq()))
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn remove_term(&self, id: i64) {
        self.epochs.group_epochs[SharedGroup::Terms.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs.group_epochs[SharedGroup::TermMeta.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs.page_epochs.bump_bucket(PageBucket::Terms);
        self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
        let shard = &self.shards[shard_index_i64(id)];
        {
            let mut store = shard.store.write().expect("shared cache lock");
            if store.terms.remove(&id).is_some() {
                self.dec_entries(1);
            }
        }
        let meta_shard = &self.shards[shard_index_hash(&(MetaGroup::Term, id))];
        {
            let mut store = meta_shard.store.write().expect("shared cache lock");
            if store.meta.remove(&(MetaGroup::Term, id)).is_some() {
                self.dec_entries(1);
            }
        }
    }

    fn get_term_query(&self, key: &str) -> Option<Vec<CachedRow>> {
        let expected = self.current_epoch(SharedGroup::Terms);
        let shard = &self.shards[shard_index_bytes(key.as_bytes())];
        let store = shard.store.read().expect("shared cache lock");
        match store.term_queries.get(key) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some(entry.value.clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn put_term_query(&self, key: String, rows: Vec<CachedRow>, expected: EpochStamp) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let shard = &self.shards[shard_index_bytes(key.as_bytes())];
        let mut store = shard.store.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::Terms) != expected {
            return false;
        }
        let existed = store
            .term_queries
            .insert(key, StampedEntry::new(rows, expected, self.next_seq()))
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn get_object_terms(&self, taxonomy: &str, object_id: i64) -> Option<Vec<i64>> {
        let expected = self.current_epoch(SharedGroup::ObjectTerms);
        let lookup = ObjectTermsLookup(taxonomy, object_id);
        let shard = &self.shards[shard_index_hash(&lookup)];
        let store = shard.store.read().expect("shared cache lock");
        match store.object_terms.get(&lookup) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some(entry.value.clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn contains_object_terms(&self, taxonomy: &str, object_id: i64) -> bool {
        let expected = self.current_epoch(SharedGroup::ObjectTerms);
        let lookup = ObjectTermsLookup(taxonomy, object_id);
        let shard = &self.shards[shard_index_hash(&lookup)];
        let store = shard.store.read().expect("shared cache lock");
        store
            .object_terms
            .get(&lookup)
            .is_some_and(|entry| entry.stamp == expected && !entry.is_expired(self.ttl))
    }

    fn put_object_terms(
        &self,
        taxonomy: String,
        object_id: i64,
        term_ids: Vec<i64>,
        expected: EpochStamp,
    ) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let shard =
            &self.shards[shard_index_hash(&ObjectTermsLookup(taxonomy.as_str(), object_id))];
        let mut store = shard.store.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::ObjectTerms) != expected {
            return false;
        }
        let existed = store
            .object_terms
            .insert(
                (taxonomy, object_id),
                StampedEntry::new(term_ids, expected, self.next_seq()),
            )
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn remove_object_terms(&self, object_id: i64, taxonomy: Option<&str>) {
        self.epochs.group_epochs[SharedGroup::ObjectTerms.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs.group_epochs[SharedGroup::Terms.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs.page_epochs.bump_bucket(PageBucket::Terms);
        self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
        if let Some(tax) = taxonomy {
            let lookup = ObjectTermsLookup(tax, object_id);
            let shard = &self.shards[shard_index_hash(&lookup)];
            let mut store = shard.store.write().expect("shared cache lock");
            if store.object_terms.remove(&lookup).is_some() {
                self.dec_entries(1);
            }
        }
    }

    fn get_user(&self, id: i64) -> Option<CachedRow> {
        let expected = self.current_epoch(SharedGroup::Users);
        let shard = &self.shards[shard_index_i64(id)];
        let store = shard.store.read().expect("shared cache lock");
        match store.users.get(&id) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some(entry.value.clone())
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn contains_user(&self, id: i64) -> bool {
        let expected = self.current_epoch(SharedGroup::Users);
        let shard = &self.shards[shard_index_i64(id)];
        let store = shard.store.read().expect("shared cache lock");
        store
            .users
            .get(&id)
            .is_some_and(|entry| entry.stamp == expected && !entry.is_expired(self.ttl))
    }

    fn put_user(
        &self,
        id: i64,
        row: CachedRow,
        login: Option<Vec<u8>>,
        expected: EpochStamp,
    ) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        {
            let shard = &self.shards[shard_index_i64(id)];
            let mut store = shard.store.write().expect("shared cache lock");
            if self.current_epoch(SharedGroup::Users) != expected {
                return false;
            }
            let existed = store
                .users
                .insert(id, StampedEntry::new(row, expected, self.next_seq()))
                .is_some();
            if !existed {
                self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
            }
        }
        if let Some(login) = login {
            self.make_room_if_needed();
            let login_shard = &self.shards[shard_index_bytes(&login)];
            let mut store = login_shard.store.write().expect("shared cache lock");
            if self.current_epoch(SharedGroup::Users) == expected {
                let existed = store
                    .user_by_login
                    .insert(login, StampedEntry::new(id, expected, self.next_seq()))
                    .is_some();
                if !existed {
                    self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        true
    }

    fn get_user_id_by_login(&self, login: &[u8]) -> Option<i64> {
        let expected = self.current_epoch(SharedGroup::Users);
        let shard = &self.shards[shard_index_bytes(login)];
        let store = shard.store.read().expect("shared cache lock");
        match store.user_by_login.get(login) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some(entry.value)
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn get_user_id_by_slug(&self, slug: &[u8]) -> Option<i64> {
        let expected = self.current_epoch(SharedGroup::Users);
        let shard = &self.shards[shard_index_bytes(slug)];
        let store = shard.store.read().expect("shared cache lock");
        match store.user_by_slug.get(slug) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some(entry.value)
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn put_user_slug(&self, slug: Vec<u8>, id: i64, expected: EpochStamp) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let shard = &self.shards[shard_index_bytes(&slug)];
        let mut store = shard.store.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::Users) != expected {
            return false;
        }
        let existed = store
            .user_by_slug
            .insert(slug, StampedEntry::new(id, expected, self.next_seq()))
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn get_user_id_by_email(&self, email: &[u8]) -> Option<i64> {
        let expected = self.current_epoch(SharedGroup::Users);
        let shard = &self.shards[shard_index_bytes(email)];
        let store = shard.store.read().expect("shared cache lock");
        match store.user_by_email.get(email) {
            Some(entry) if entry.stamp == expected && !entry.is_expired(self.ttl) => {
                shard.record_hit();
                Some(entry.value)
            }
            _ => {
                shard.record_miss();
                None
            }
        }
    }

    fn put_user_email(&self, email: Vec<u8>, id: i64, expected: EpochStamp) -> bool {
        if self.config.max_entries == 0 {
            return false;
        }
        self.make_room_if_needed();
        let shard = &self.shards[shard_index_bytes(&email)];
        let mut store = shard.store.write().expect("shared cache lock");
        if self.current_epoch(SharedGroup::Users) != expected {
            return false;
        }
        let existed = store
            .user_by_email
            .insert(email, StampedEntry::new(id, expected, self.next_seq()))
            .is_some();
        if !existed {
            self.counters.entry_count.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    fn remove_user(&self, id: i64) {
        self.epochs.group_epochs[SharedGroup::Users.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs.group_epochs[SharedGroup::UserMeta.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs.page_epochs.bump_bucket(PageBucket::Users);
        self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
        let shard = &self.shards[shard_index_i64(id)];
        {
            let mut store = shard.store.write().expect("shared cache lock");
            if store.users.remove(&id).is_some() {
                self.dec_entries(1);
            }
        }
        let meta_shard = &self.shards[shard_index_hash(&(MetaGroup::User, id))];
        {
            let mut store = meta_shard.store.write().expect("shared cache lock");
            if store.meta.remove(&(MetaGroup::User, id)).is_some() {
                self.dec_entries(1);
            }
        }
    }

    fn invalidate_group(&self, group: SharedGroup) {
        // Bump epoch FIRST for O(1) lock-free invalidation across all readers.
        self.epochs.group_epochs[group.index()].fetch_add(1, Ordering::AcqRel);
        self.epochs
            .page_epochs
            .bump_bucket(PageBucket::from_shared_group(group));
        self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
        if group == SharedGroup::Options {
            {
                let mut all = self.alloptions.write().expect("shared cache lock");
                if all.take().is_some() {
                    self.dec_entries(1);
                }
            }
            self.options_derived
                .write()
                .expect("shared cache lock")
                .clear();
        }
        for shard in &self.shards {
            let mut store = shard.store.write().expect("shared cache lock");
            let removed = store.clear_group(group);
            self.dec_entries(removed);
        }
    }

    fn invalidate_table(&self, table: &str) {
        match table {
            "options" => self.invalidate_group(SharedGroup::Options),
            "comments" => self.invalidate_group(SharedGroup::Comments),
            "commentmeta" => self.invalidate_group(SharedGroup::CommentMeta),
            "posts" => self.invalidate_group(SharedGroup::Posts),
            "postmeta" => self.invalidate_group(SharedGroup::PostMeta),
            "terms" | "term_taxonomy" | "term_relationships" => {
                self.invalidate_group(SharedGroup::Terms);
                self.invalidate_group(SharedGroup::ObjectTerms);
            }
            "termmeta" => self.invalidate_group(SharedGroup::TermMeta),
            "users" => self.invalidate_group(SharedGroup::Users),
            "usermeta" => self.invalidate_group(SharedGroup::UserMeta),
            "links" => {
                self.epochs.group_epochs[SharedGroup::Other.index()].fetch_add(1, Ordering::AcqRel);
                self.epochs.page_epochs.bump_bucket(PageBucket::Links);
                self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
                for shard in &self.shards {
                    let mut store = shard.store.write().expect("shared cache lock");
                    let removed = store.clear_group(SharedGroup::Other);
                    self.dec_entries(removed);
                }
            }
            _ => self.flush(),
        }
    }

    fn invalidate_sql(&self, sql: &str) {
        let keyword = leading_sql_keyword(sql);
        if keyword.eq_ignore_ascii_case("SELECT")
            || keyword.eq_ignore_ascii_case("SHOW")
            || keyword.eq_ignore_ascii_case("DESCRIBE")
            || keyword.eq_ignore_ascii_case("DESC")
            || keyword.eq_ignore_ascii_case("EXPLAIN")
            || keyword.eq_ignore_ascii_case("SET")
            || keyword.eq_ignore_ascii_case("USE")
        {
            return;
        }
        // Scratch temporary-table probes do not modify persistent WordPress tables.
        if is_temporary_table_ddl(sql) {
            return;
        }
        let mut matched = false;
        if contains_ascii_icase(sql, "options") {
            self.invalidate_group(SharedGroup::Options);
            matched = true;
        }
        if contains_ascii_icase(sql, "commentmeta") {
            self.invalidate_group(SharedGroup::CommentMeta);
            matched = true;
        }
        if contains_ascii_icase(sql, "comments") {
            self.invalidate_group(SharedGroup::Comments);
            matched = true;
        }
        if contains_ascii_icase(sql, "postmeta") {
            self.invalidate_group(SharedGroup::PostMeta);
            matched = true;
        }
        if contains_ascii_icase(sql, "posts") {
            self.invalidate_group(SharedGroup::Posts);
            matched = true;
        }
        if contains_ascii_icase(sql, "termmeta") {
            self.invalidate_group(SharedGroup::TermMeta);
            matched = true;
        }
        if contains_ascii_icase(sql, "terms")
            || contains_ascii_icase(sql, "term_taxonomy")
            || contains_ascii_icase(sql, "term_relationships")
        {
            self.invalidate_group(SharedGroup::Terms);
            self.invalidate_group(SharedGroup::ObjectTerms);
            matched = true;
        }
        if contains_ascii_icase(sql, "usermeta") {
            self.invalidate_group(SharedGroup::UserMeta);
            matched = true;
        }
        if contains_ascii_icase(sql, "users") {
            self.invalidate_group(SharedGroup::Users);
            matched = true;
        }
        if contains_ascii_icase(sql, "_links") {
            self.epochs.group_epochs[SharedGroup::Other.index()].fetch_add(1, Ordering::AcqRel);
            self.epochs.page_epochs.bump_bucket(PageBucket::Links);
            self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
            for shard in &self.shards {
                let mut store = shard.store.write().expect("shared cache lock");
                let removed = store.clear_group(SharedGroup::Other);
                self.dec_entries(removed);
            }
            matched = true;
        }
        if !matched {
            // Conservative fallback for TRUNCATE, DDL, or unrecognized table writes.
            self.flush();
        }
    }

    fn flush(&self) {
        self.epochs.global_epoch.fetch_add(1, Ordering::AcqRel);
        self.epochs.page_epochs.bump_all();
        self.counters.invalidations.fetch_add(1, Ordering::Relaxed);
        {
            let mut all = self.alloptions.write().expect("shared cache lock");
            if all.take().is_some() {
                self.dec_entries(1);
            }
        }
        self.options_derived
            .write()
            .expect("shared cache lock")
            .clear();
        for shard in &self.shards {
            let mut store = shard.store.write().expect("shared cache lock");
            let removed = store.clear_all();
            self.dec_entries(removed);
        }
        self.counters.entry_count.store(0, Ordering::Relaxed);
    }

    fn stats(&self) -> SharedCacheStats {
        let mut entries = usize::from(self.alloptions.read().expect("shared cache lock").is_some());
        let mut hits = self.global_stats.hits.load(Ordering::Relaxed);
        let mut misses = self.global_stats.misses.load(Ordering::Relaxed);
        for shard in &self.shards {
            hits += shard.hits.load(Ordering::Relaxed);
            misses += shard.misses.load(Ordering::Relaxed);
            entries += shard
                .store
                .read()
                .expect("shared cache lock")
                .total_entries();
        }
        SharedCacheStats {
            hits,
            misses,
            entries,
            max_entries: self.config.max_entries,
            ttl_secs: self.config.ttl_secs,
            evictions: self.counters.evictions.load(Ordering::Relaxed),
            invalidations: self.counters.invalidations.load(Ordering::Relaxed),
            write_epoch: self.epochs.page_epochs.write_epoch(),
        }
    }
}
