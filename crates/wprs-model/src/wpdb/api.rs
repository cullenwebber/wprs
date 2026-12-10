//! Core `wpdb` state, helpers and methods (`wp-includes/class-wpdb.php`).
//!
//! Companion to `wprs_db::helpers` and `crate::wpdb_prepare`. Implements the
//! object state and methods of `wpdb` faithfully to pinned WordPress 7.1.4.

use std::collections::BTreeMap;
use std::sync::Arc;
use wprs_db::helpers::weak_escape;
use wprs_hooks::{Callback, HookContext, apply_filters, deprecated_function};
use wprs_php::{
    Key, PhpArray, Value,
    functions_php::{
        BacktraceFrame, php_version_compare, wp_debug_backtrace_summary, wp_get_wp_version,
    },
    pcre::{preg_match, preg_replace},
};

/// `wpdb::$protected_members` inside `wpdb::__set()`.
pub const PROTECTED_MEMBERS: &[&str] = &[
    "col_meta",
    "table_charset",
    "check_current_query",
    "allow_unsafe_unquoted_parameters",
];

/// Default per-site WordPress tables (`wpdb::$tables`).
pub const DEFAULT_TABLES: &[&str] = &[
    "posts",
    "comments",
    "links",
    "options",
    "postmeta",
    "terms",
    "term_taxonomy",
    "term_relationships",
    "termmeta",
    "commentmeta",
];

/// Default deprecated tables (`wpdb::$old_tables`).
pub const DEFAULT_OLD_TABLES: &[&str] = &["categories", "post2cat", "link2cat"];

/// Default global tables (`wpdb::$global_tables`).
pub const DEFAULT_GLOBAL_TABLES: &[&str] = &["users", "usermeta"];

/// Default multisite global tables (`wpdb::$ms_global_tables`).
pub const DEFAULT_MS_GLOBAL_TABLES: &[&str] = &[
    "blogs",
    "blogmeta",
    "signups",
    "site",
    "sitemeta",
    "registration_log",
];

/// Default deprecated multisite global tables (`wpdb::$old_ms_global_tables`).
pub const DEFAULT_OLD_MS_GLOBAL_TABLES: &[&str] = &["sitecategories"];

/// Default incompatible SQL modes (`wpdb::$incompatible_modes`).
pub const DEFAULT_INCOMPATIBLE_MODES: &[&str] = &[
    "NO_ZERO_DATE",
    "ONLY_FULL_GROUP_BY",
    "STRICT_TRANS_TABLES",
    "STRICT_ALL_TABLES",
    "TRADITIONAL",
    "ANSI",
];

/// A WP_Error value returned by `wpdb` methods (`set_prefix`, `bail`,
/// `check_database_version`, `strip_invalid_text`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WpdbWpError {
    pub code: String,
    pub message: String,
}

impl WpdbWpError {
    /// PHP `WP_Error::get_error_code()` returns an integer key when the error
    /// code is a canonical decimal integer string (such as `'500'`).
    pub fn php_code_key(&self) -> Key {
        Key::from_bytes(self.code.as_bytes().to_vec())
    }
}

/// One entry recorded in `wpdb::$queries` by `wpdb::log_query()`.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryLogEntry {
    pub query: Vec<u8>,
    pub query_time: f64,
    pub query_callstack: Vec<u8>,
    pub query_start: f64,
    pub query_data: Value,
}

/// One entry recorded in global `$EZSQL_ERROR` by `wpdb::print_error()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EzSqlError {
    pub query: Option<Vec<u8>>,
    pub error_str: Vec<u8>,
}

/// `wpdb::print_error()` outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintErrorResult {
    /// `None` corresponds to PHP `null` (errors shown); `Some(false)` to PHP `false`.
    pub returned_false: bool,
    /// HTML printed to output when errors are shown.
    pub output: Vec<u8>,
}

/// `wpdb::bail()` outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BailResult {
    /// `$show_errors` was false: stored error on `$this->error` and returned `false`.
    ReturnedFalse,
    /// `$show_errors` was true: invoked `wp_die( $message )`.
    Died(Vec<u8>),
}

/// Length specification passed to `wpdb::strip_invalid_text()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldLength {
    pub kind: FieldLengthKind,
    pub length: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldLengthKind {
    Byte,
    Char,
}

/// Column metadata row returned by `SHOW FULL COLUMNS FROM <table>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColMeta {
    pub field: String,
    pub col_type: String,
    pub collation: Option<String>,
}

/// Column descriptor returned by `mysqli_fetch_field()` (`wpdb::load_col_info`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColInfo {
    pub name: String,
    pub table: String,
    pub def: String,
    pub max_length: i64,
    pub not_null: i64,
    pub primary_key: i64,
    pub multiple_key: i64,
    pub unique_key: i64,
    pub numeric: i64,
    pub blob: i64,
    pub col_type: String,
    pub unsigned: i64,
    pub zerofill: i64,
}

/// Cached table charset (`wpdb::$table_charset[table]`): either a charset name
/// or `NoCharset` (PHP `false`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableCharset {
    Named(Vec<u8>),
    NoCharset,
}

/// One field entry passed to `wpdb::strip_invalid_text()`.
#[derive(Debug, Clone, PartialEq)]
pub struct StripField {
    pub value: Value,
    /// `None` corresponds to PHP `false` (no charset).
    pub charset: Option<Vec<u8>>,
    /// `None` corresponds to PHP `false` (no length).
    pub length: Option<FieldLength>,
    /// `Some(bool)` when the optional `'ascii'` key is present in the array.
    pub ascii: Option<bool>,
}

/// Result of `wpdb::tables()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TablesResult {
    /// `$prefix = false`: unprefixed table names in order.
    List(Vec<String>),
    /// `$prefix = true`: ordered `(table_name, prefixed_name)` pairs.
    Map(Vec<(String, Vec<u8>)>),
}

/// `wpdb` object state (`wp-includes/class-wpdb.php`).
#[derive(Debug, Clone)]
pub struct Wpdb {
    pub show_errors: bool,
    pub suppress_errors: bool,
    pub last_error: Vec<u8>,
    pub num_queries: i64,
    pub num_rows: i64,
    pub rows_affected: i64,
    pub insert_id: i64,
    pub last_query: Option<Vec<u8>>,
    pub last_result: Vec<Value>,
    pub col_info: Option<Vec<Value>>,
    pub queries: Vec<QueryLogEntry>,
    pub prefix: Vec<u8>,
    pub base_prefix: Option<Vec<u8>>,
    pub ready: bool,
    pub blogid: i64,
    pub siteid: i64,
    pub tables: Vec<String>,
    pub old_tables: Vec<String>,
    pub global_tables: Vec<String>,
    pub ms_global_tables: Vec<String>,
    pub old_ms_global_tables: Vec<String>,
    pub table_props: BTreeMap<String, Vec<u8>>,
    pub field_types: BTreeMap<Vec<u8>, Vec<u8>>,
    pub charset: Option<Vec<u8>>,
    pub collate: Option<Vec<u8>>,
    pub time_start: Option<f64>,
    pub error: Option<WpdbWpError>,
    pub is_mysql: Option<bool>,
    pub incompatible_modes: Vec<String>,
    pub server_info: Vec<u8>,
    pub connected: bool,
    pub is_multisite: bool,
    pub multisite_constant: bool,
    pub custom_user_table: Option<Vec<u8>>,
    pub custom_user_meta_table: Option<Vec<u8>>,
    pub ezsql_error: Vec<EzSqlError>,
    pub placeholder_escape_str: Option<Vec<u8>>,
    pub props: BTreeMap<String, Value>,
    pub col_meta: BTreeMap<String, BTreeMap<String, ColMeta>>,
    pub table_charset: BTreeMap<String, TableCharset>,
    pub check_current_query: bool,
    pub checking_collation: bool,
    pub has_connected: bool,
    pub reconnect_retries: i64,
    pub dbuser: Vec<u8>,
    pub dbpassword: Vec<u8>,
    pub dbname: Vec<u8>,
    pub dbhost: Vec<u8>,
    pub func_call: Option<Vec<u8>>,
    pub last_rows: Vec<Vec<(String, Option<Vec<u8>>)>>,
    pub pending_col_info: Option<Vec<ColInfo>>,
    pub loaded_col_info: Option<Vec<ColInfo>>,
    pub last_result_bool: Option<bool>,
}

impl Default for Wpdb {
    fn default() -> Self {
        let mut props = BTreeMap::new();
        props.insert("col_meta".into(), Value::Array(PhpArray::new()));
        props.insert("table_charset".into(), Value::Array(PhpArray::new()));
        props.insert("check_current_query".into(), Value::Bool(true));
        props.insert("allow_unsafe_unquoted_parameters".into(), Value::Bool(true));
        props.insert("checking_collation".into(), Value::Bool(false));
        props.insert("col_info".into(), Value::Null);
        props.insert("result".into(), Value::Null);
        props.insert("reconnect_retries".into(), Value::Int(5));
        props.insert("use_mysqli".into(), Value::Bool(true));
        props.insert("has_connected".into(), Value::Bool(false));
        props.insert("dbuser".into(), Value::Null);
        props.insert("dbpassword".into(), Value::Null);
        props.insert("dbname".into(), Value::Null);
        props.insert("dbhost".into(), Value::Null);
        props.insert("dbh".into(), Value::Null);

        Self {
            show_errors: false,
            suppress_errors: false,
            last_error: Vec::new(),
            num_queries: 0,
            num_rows: 0,
            rows_affected: 0,
            insert_id: 0,
            last_query: None,
            last_result: Vec::new(),
            col_info: None,
            queries: Vec::new(),
            prefix: Vec::new(),
            base_prefix: None,
            ready: false,
            blogid: 0,
            siteid: 0,
            tables: DEFAULT_TABLES.iter().map(|s| (*s).to_string()).collect(),
            old_tables: DEFAULT_OLD_TABLES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            global_tables: DEFAULT_GLOBAL_TABLES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            ms_global_tables: DEFAULT_MS_GLOBAL_TABLES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            old_ms_global_tables: DEFAULT_OLD_MS_GLOBAL_TABLES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            table_props: BTreeMap::new(),
            field_types: BTreeMap::new(),
            charset: None,
            collate: None,
            time_start: None,
            error: None,
            is_mysql: None,
            incompatible_modes: DEFAULT_INCOMPATIBLE_MODES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            server_info: b"8.0.0".to_vec(),
            connected: false,
            is_multisite: false,
            multisite_constant: false,
            custom_user_table: None,
            custom_user_meta_table: None,
            ezsql_error: Vec::new(),
            placeholder_escape_str: None,
            props,
            col_meta: BTreeMap::new(),
            table_charset: BTreeMap::new(),
            check_current_query: true,
            checking_collation: false,
            has_connected: false,
            reconnect_retries: 5,
            dbuser: Vec::new(),
            dbpassword: Vec::new(),
            dbname: Vec::new(),
            dbhost: Vec::new(),
            func_call: None,
            last_rows: Vec::new(),
            pending_col_info: None,
            loaded_col_info: None,
            last_result_bool: None,
        }
    }
}

/// `str_replace( $search, $replace, $subject )` for byte strings.
fn bytes_replace(subject: &[u8], search: &[u8], replace: &[u8]) -> Vec<u8> {
    if search.is_empty() {
        return subject.to_vec();
    }
    let mut out = Vec::with_capacity(subject.len());
    let mut at = 0;
    while at < subject.len() {
        if subject[at..].starts_with(search) {
            out.extend_from_slice(replace);
            at += search.len();
        } else {
            out.push(subject[at]);
            at += 1;
        }
    }
    out
}

/// `mysqli_real_escape_string` for UTF-8 / ASCII connections.
fn real_escape_bytes(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    for &byte in value {
        match byte {
            0 => out.extend_from_slice(b"\\0"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\'' => out.extend_from_slice(b"\\'"),
            b'"' => out.extend_from_slice(b"\\\""),
            0x1a => out.extend_from_slice(b"\\Z"),
            byte => out.push(byte),
        }
    }
    out
}

/// PHP `htmlspecialchars( $s, ENT_QUOTES )` (`&`, `"`, `'`, `<`, `>`).
pub(crate) fn htmlspecialchars_ent_quotes(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    for &b in input {
        match b {
            b'&' => out.extend_from_slice(b"&amp;"),
            b'"' => out.extend_from_slice(b"&quot;"),
            b'\'' => out.extend_from_slice(b"&#039;"),
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            _ => out.push(b),
        }
    }
    out
}

pub(crate) fn php_empty_bytes(b: &[u8]) -> bool {
    b.is_empty() || b == b"0"
}

fn php_substr_0(bytes: &[u8], length: i64) -> Vec<u8> {
    if length >= 0 {
        let len = (length as usize).min(bytes.len());
        bytes[..len].to_vec()
    } else {
        let trim = length.unsigned_abs() as usize;
        if trim >= bytes.len() {
            Vec::new()
        } else {
            bytes[..bytes.len() - trim].to_vec()
        }
    }
}

fn php_mb_substr_0(s: &str, length: i64) -> String {
    let count = s.chars().count();
    if length >= 0 {
        let take = (length as usize).min(count);
        s.chars().take(take).collect()
    } else {
        let trim = length.unsigned_abs() as usize;
        if trim >= count {
            String::new()
        } else {
            s.chars().take(count - trim).collect()
        }
    }
}

impl Wpdb {
    /// `wpdb::__get( $name )`.
    pub fn magic_get(&self, name: &str) -> Value {
        self.props.get(name).cloned().unwrap_or(Value::Null)
    }

    /// `wpdb::__set( $name, $value )`.
    /// Silently ignores writes to `PROTECTED_MEMBERS`.
    pub fn magic_set(&mut self, name: &str, value: Value) {
        if PROTECTED_MEMBERS.contains(&name) {
            return;
        }
        self.props.insert(name.to_string(), value);
    }

    /// `wpdb::__isset( $name )`.
    pub fn magic_isset(&self, name: &str) -> bool {
        matches!(self.props.get(name), Some(v) if !matches!(v, Value::Null))
    }

    /// `wpdb::__unset( $name )`.
    pub fn magic_unset(&mut self, name: &str) {
        self.props.remove(name);
    }

    /// `wpdb::init_charset()` parameterized by `DB_CHARSET` and `DB_COLLATE`.
    pub fn init_charset(&mut self, db_charset: Option<&[u8]>, db_collate: Option<&[u8]>) {
        let mut charset = Vec::new();
        let mut collate = Vec::new();

        if self.is_multisite {
            charset = b"utf8".to_vec();
            if let Some(c) = db_collate
                && !php_empty_bytes(c)
            {
                collate = c.to_vec();
            } else {
                collate = b"utf8_general_ci".to_vec();
            }
        } else if let Some(c) = db_collate {
            collate = c.to_vec();
        }

        if let Some(cs) = db_charset {
            charset = cs.to_vec();
        }

        let (determined_charset, determined_collate) = self.determine_charset(&charset, &collate);
        self.charset = Some(determined_charset);
        self.collate = Some(determined_collate);
    }

    /// `wpdb::determine_charset( $charset, $collate )` on this instance.
    pub fn determine_charset(&self, charset: &[u8], collate: &[u8]) -> (Vec<u8>, Vec<u8>) {
        if !self.connected {
            return (charset.to_vec(), collate.to_vec());
        }
        let mut charset = charset.to_vec();
        let mut collate = collate.to_vec();
        if charset == b"utf8" {
            charset = b"utf8mb4".to_vec();
        }
        if charset == b"utf8mb4" {
            if php_empty_bytes(&collate) || collate == b"utf8_general_ci" {
                collate = b"utf8mb4_unicode_ci".to_vec();
            } else {
                collate = bytes_replace(&collate, b"utf8_", b"utf8mb4_");
            }
        }
        if self.has_cap(b"utf8mb4_520") && collate == b"utf8mb4_unicode_ci" {
            collate = b"utf8mb4_unicode_520_ci".to_vec();
        }
        (charset, collate)
    }

    /// `wpdb::get_charset_collate()`.
    pub fn get_charset_collate(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(charset) = &self.charset
            && !php_empty_bytes(charset)
        {
            out.extend_from_slice(b"DEFAULT CHARACTER SET ");
            out.extend_from_slice(charset);
        }
        if let Some(collate) = &self.collate
            && !php_empty_bytes(collate)
        {
            out.extend_from_slice(b" COLLATE ");
            out.extend_from_slice(collate);
        }
        out
    }

    /// `wpdb::get_blog_prefix( $blog_id = null )`.
    pub fn get_blog_prefix(&self, blog_id: Option<i64>) -> Vec<u8> {
        let base = self.base_prefix.as_deref().unwrap_or(b"");
        if self.is_multisite {
            let id = blog_id.unwrap_or(self.blogid);
            if self.multisite_constant && (id == 0 || id == 1) {
                base.to_vec()
            } else {
                let mut out = base.to_vec();
                out.extend_from_slice(id.to_string().as_bytes());
                out.push(b'_');
                out
            }
        } else {
            base.to_vec()
        }
    }

    /// `wpdb::tables( $scope = 'all', $prefix = true, $blog_id = 0 )`.
    pub fn tables(&self, scope: &str, prefix: bool, blog_id: i64) -> TablesResult {
        let mut tables: Vec<String> = match scope {
            "all" => {
                let mut t = self.global_tables.clone();
                t.extend(self.tables.iter().cloned());
                if self.is_multisite {
                    t.extend(self.ms_global_tables.iter().cloned());
                }
                t
            }
            "blog" => self.tables.clone(),
            "global" => {
                let mut t = self.global_tables.clone();
                if self.is_multisite {
                    t.extend(self.ms_global_tables.iter().cloned());
                }
                t
            }
            "ms_global" => self.ms_global_tables.clone(),
            "old" => {
                let mut t = self.old_tables.clone();
                if self.is_multisite {
                    t.extend(self.old_ms_global_tables.iter().cloned());
                }
                t
            }
            _ => return TablesResult::List(Vec::new()),
        };

        if !prefix {
            return TablesResult::List(tables);
        }

        let effective_blog_id = if blog_id == 0 { self.blogid } else { blog_id };
        let blog_prefix = self.get_blog_prefix(Some(effective_blog_id));
        let base_prefix = self.base_prefix.as_deref().unwrap_or(b"");

        let mut mapped: Vec<(String, Vec<u8>)> = Vec::with_capacity(tables.len());
        for table in tables.drain(..) {
            let is_global =
                self.global_tables.contains(&table) || self.ms_global_tables.contains(&table);
            let mut full = if is_global {
                base_prefix.to_vec()
            } else {
                blog_prefix.clone()
            };
            full.extend_from_slice(table.as_bytes());
            if table == "users"
                && let Some(custom) = &self.custom_user_table
            {
                full = custom.clone();
            } else if table == "usermeta"
                && let Some(custom) = &self.custom_user_meta_table
            {
                full = custom.clone();
            }
            if let Some(existing) = mapped.iter_mut().find(|(k, _)| k == &table) {
                existing.1 = full;
            } else {
                mapped.push((table, full));
            }
        }
        TablesResult::Map(mapped)
    }

    /// `wpdb::set_prefix( $prefix, $set_table_names = true )`.
    pub fn set_prefix(
        &mut self,
        prefix: &[u8],
        set_table_names: bool,
    ) -> Result<Vec<u8>, WpdbWpError> {
        if preg_match(b"|[^a-z0-9_]|i", prefix)
            .ok()
            .flatten()
            .is_some()
        {
            return Err(WpdbWpError {
                code: "invalid_db_prefix".into(),
                message: "Invalid database prefix".into(),
            });
        }

        let old_prefix = match &self.base_prefix {
            Some(existing) => existing.clone(),
            None => {
                if self.is_multisite {
                    Vec::new()
                } else {
                    prefix.to_vec()
                }
            }
        };

        self.base_prefix = Some(prefix.to_vec());

        if set_table_names {
            if let TablesResult::Map(globals) = self.tables("global", true, 0) {
                for (table, prefixed) in globals {
                    self.table_props.insert(table, prefixed);
                }
            }

            if self.is_multisite && self.blogid == 0 {
                return Ok(old_prefix);
            }

            self.prefix = self.get_blog_prefix(None);

            if let TablesResult::Map(blogs) = self.tables("blog", true, 0) {
                for (table, prefixed) in blogs {
                    self.table_props.insert(table, prefixed);
                }
            }

            if let TablesResult::Map(olds) = self.tables("old", true, 0) {
                for (table, prefixed) in olds {
                    self.table_props.insert(table, prefixed);
                }
            }
        }

        Ok(old_prefix)
    }

    /// `wpdb::set_blog_id( $blog_id, $network_id = 0 )`.
    pub fn set_blog_id(&mut self, blog_id: i64, network_id: i64) -> i64 {
        if network_id != 0 {
            self.siteid = network_id;
        }

        let old_blog_id = self.blogid;
        self.blogid = blog_id;

        self.prefix = self.get_blog_prefix(None);

        if let TablesResult::Map(blogs) = self.tables("blog", true, 0) {
            for (table, prefixed) in blogs {
                self.table_props.insert(table, prefixed);
            }
        }

        if let TablesResult::Map(olds) = self.tables("old", true, 0) {
            for (table, prefixed) in olds {
                self.table_props.insert(table, prefixed);
            }
        }

        old_blog_id
    }

    /// `wpdb::placeholder_escape()`.
    ///
    /// Lazily generates `{<64 lowercase hex>}` and ensures `remove_placeholder_escape`
    /// is registered on the `query` filter at priority `0`.
    pub fn placeholder_escape<C: HookContext>(&mut self, ctx: &mut C) -> Vec<u8> {
        let placeholder = self
            .placeholder_escape_str
            .get_or_insert_with(|| {
                // Per-instance CSPRNG 64-hex token wrapped in braces (CVE-2017-16510 mitigation).
                let mut raw = [0u8; 32];
                if getrandom::fill(&mut raw).is_err() {
                    // Fallback entropy from monotonic/wall clock + stack address if OS RNG fails.
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos())
                        .unwrap_or(0);
                    let addr = (&raw as *const [u8; 32] as usize) as u128;
                    let mut state = now ^ (addr.rotate_left(37)) ^ 0x9e37_79b9_7f4a_7c15_u128;
                    for chunk in raw.as_chunks_mut::<8>().0 {
                        state = state
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        chunk.copy_from_slice(&(state as u64).to_le_bytes());
                    }
                }
                const HEX: &[u8; 16] = b"0123456789abcdef";
                let mut out = Vec::with_capacity(66);
                out.push(b'{');
                for b in raw {
                    out.push(HEX[(b >> 4) as usize]);
                    out.push(HEX[(b & 0x0f) as usize]);
                }
                out.push(b'}');
                out
            })
            .clone();

        const CB_ID: &str = "wpdb::remove_placeholder_escape";
        if matches!(
            ctx.hooks().has("query", Some(CB_ID), None),
            Value::Bool(false)
        ) {
            let token = placeholder.clone();
            ctx.hooks().add(
                "query",
                CB_ID,
                0,
                Callback {
                    function: Arc::new(move |_, args| {
                        let q = args.first().map(Value::to_string_bytes).unwrap_or_default();
                        Value::String(bytes_replace(&q, &token, b"%"))
                    }),
                    accepted_args: 1,
                },
            );
        }

        placeholder
    }

    /// `wpdb::add_placeholder_escape( $query )`.
    pub fn add_placeholder_escape<C: HookContext>(&mut self, ctx: &mut C, query: &[u8]) -> Vec<u8> {
        let token = self.placeholder_escape(ctx);
        bytes_replace(query, b"%", &token)
    }

    /// `wpdb::remove_placeholder_escape( $query )`.
    pub fn remove_placeholder_escape<C: HookContext>(
        &mut self,
        ctx: &mut C,
        query: &[u8],
    ) -> Vec<u8> {
        let token = self.placeholder_escape(ctx);
        bytes_replace(query, &token, b"%")
    }

    /// `wpdb::_real_escape( $data )` (scalar -> escaped string with placeholder escape).
    pub fn real_escape<C: HookContext>(&mut self, ctx: &mut C, data: &Value) -> Vec<u8> {
        if !matches!(
            data,
            Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::String(_)
        ) {
            return Vec::new();
        }
        let raw = data.to_string_bytes();
        let escaped = if self.connected {
            real_escape_bytes(&raw)
        } else {
            weak_escape(&raw)
        };
        self.add_placeholder_escape(ctx, &escaped)
    }

    /// `wpdb::_escape( $data )`: recursive `_real_escape` over strings/scalars/arrays.
    pub fn escape_internal<C: HookContext>(&mut self, ctx: &mut C, data: &Value) -> Value {
        match data {
            Value::Array(arr) => {
                let mut out = PhpArray::new();
                for (k, v) in arr.iter() {
                    let escaped = match v {
                        Value::Array(_) => self.escape_internal(ctx, v),
                        _ => Value::String(self.real_escape(ctx, v)),
                    };
                    out.insert(k.clone(), escaped);
                }
                Value::Array(out)
            }
            other => Value::String(self.real_escape(ctx, other)),
        }
    }

    /// `wpdb::escape( $data )`: deprecated recursive `_weak_escape` (`addslashes`).
    pub fn escape<C: HookContext>(&mut self, ctx: &mut C, data: &Value) -> Value {
        deprecated_function(
            ctx,
            b"wpdb::escape",
            b"3.6.0",
            b"wpdb::prepare() or esc_sql()",
            false,
        );
        self.escape_recursive(data)
    }

    fn escape_recursive(&self, data: &Value) -> Value {
        match data {
            Value::Array(arr) => {
                let mut out = PhpArray::new();
                for (k, v) in arr.iter() {
                    let escaped = match v {
                        Value::Array(_) => self.escape_recursive(v),
                        _ => {
                            let bytes = if matches!(
                                v,
                                Value::Null
                                    | Value::Bool(_)
                                    | Value::Int(_)
                                    | Value::Float(_)
                                    | Value::String(_)
                            ) {
                                weak_escape(&v.to_string_bytes())
                            } else {
                                Vec::new()
                            };
                            Value::String(bytes)
                        }
                    };
                    out.insert(k.clone(), escaped);
                }
                Value::Array(out)
            }
            other => {
                let bytes = if matches!(
                    other,
                    Value::Null
                        | Value::Bool(_)
                        | Value::Int(_)
                        | Value::Float(_)
                        | Value::String(_)
                ) {
                    weak_escape(&other.to_string_bytes())
                } else {
                    Vec::new()
                };
                Value::String(bytes)
            }
        }
    }

    /// `wpdb::escape_by_ref( &$data )`: escapes in-place unless `is_float( $data )`.
    pub fn escape_by_ref<C: HookContext>(&mut self, ctx: &mut C, data: &mut Value) {
        if !matches!(data, Value::Float(_)) {
            let escaped = self.real_escape(ctx, data);
            *data = Value::String(escaped);
        }
    }

    /// `wpdb::show_errors( $show = true )`.
    pub fn show_errors(&mut self, show: bool) -> bool {
        let prev = self.show_errors;
        self.show_errors = show;
        prev
    }

    /// `wpdb::hide_errors()`.
    pub fn hide_errors(&mut self) -> bool {
        let prev = self.show_errors;
        self.show_errors = false;
        prev
    }

    /// `wpdb::suppress_errors( $suppress = true )`.
    pub fn suppress_errors(&mut self, suppress: bool) -> bool {
        let prev = self.suppress_errors;
        self.suppress_errors = suppress;
        prev
    }

    /// `wpdb::flush()`.
    pub fn flush(&mut self) {
        self.last_result.clear();
        self.last_rows.clear();
        self.col_info = None;
        self.loaded_col_info = None;
        self.pending_col_info = None;
        self.last_result_bool = None;
        self.last_query = None;
        self.rows_affected = 0;
        self.num_rows = 0;
        self.last_error.clear();
        self.props.insert("col_info".into(), Value::Null);
        self.props.insert("result".into(), Value::Null);
    }

    /// `wpdb::print_error( $str = '' )`.
    pub fn print_error(&mut self, error_str: &[u8]) -> PrintErrorResult {
        self.ezsql_error.push(EzSqlError {
            query: self.last_query.clone(),
            error_str: error_str.to_vec(),
        });

        if self.suppress_errors || !self.show_errors {
            return PrintErrorResult {
                returned_false: true,
                output: Vec::new(),
            };
        }

        let escaped_str = htmlspecialchars_ent_quotes(error_str);
        let escaped_query = htmlspecialchars_ent_quotes(self.last_query.as_deref().unwrap_or(b""));
        let mut out = Vec::new();
        out.extend_from_slice(
            b"<div id=\"error\"><p class=\"wpdberror\"><strong>WordPress database error:</strong> [",
        );
        out.extend_from_slice(&escaped_str);
        out.extend_from_slice(b"]<br /><code>");
        out.extend_from_slice(&escaped_query);
        out.extend_from_slice(b"</code></p></div>");

        PrintErrorResult {
            returned_false: false,
            output: out,
        }
    }

    /// `wpdb::bail( $message, $error_code = '500' )`.
    pub fn bail(&mut self, message: &[u8], error_code: &str, db_error: &[u8]) -> BailResult {
        if self.show_errors {
            let mut msg = Vec::new();
            if !db_error.is_empty() {
                msg.extend_from_slice(b"<p><code>");
                msg.extend_from_slice(db_error);
                msg.extend_from_slice(b"</code></p>\n");
            }
            msg.extend_from_slice(message);
            BailResult::Died(msg)
        } else {
            self.error = Some(WpdbWpError {
                code: error_code.to_string(),
                message: String::from_utf8_lossy(message).into_owned(),
            });
            BailResult::ReturnedFalse
        }
    }

    /// `wpdb::process_field_formats( $data, $format )`.
    pub fn process_field_formats(&self, data: &PhpArray, format: &Value) -> PhpArray {
        let format_empty = !format.to_bool();
        let original_formats: Vec<Value> = match format {
            Value::Null => Vec::new(),
            Value::Array(arr) => arr.iter().map(|(_, v)| v.clone()).collect(),
            other => vec![other.clone()],
        };
        let mut formats_iter = original_formats.iter();
        let first_format = original_formats
            .first()
            .cloned()
            .unwrap_or(Value::Bool(false));

        let mut out = PhpArray::new();
        for (field, val) in data.iter() {
            let field_bytes = match field {
                Key::Int(i) => i.to_string().into_bytes(),
                Key::String(s) => s.clone(),
            };
            let chosen_format = if !format_empty {
                match formats_iter.next() {
                    Some(v) if v.to_bool() => v.clone(),
                    _ => first_format.clone(),
                }
            } else if let Some(ft) = self.field_types.get(&field_bytes) {
                Value::String(ft.clone())
            } else {
                Value::String(b"%s".to_vec())
            };

            let mut entry = PhpArray::new();
            entry.insert(Key::String(b"value".to_vec()), val.clone());
            entry.insert(Key::String(b"format".to_vec()), chosen_format);
            out.insert(field.clone(), Value::Array(entry));
        }
        out
    }

    /// `wpdb::db_server_info()`.
    pub fn db_server_info(&self) -> &[u8] {
        &self.server_info
    }

    /// `wpdb::db_version()`.
    pub fn db_version(&self) -> Vec<u8> {
        preg_replace(b"/[^0-9.].*/", b"", self.db_server_info(), None)
            .map(|(out, _)| out)
            .unwrap_or_default()
    }

    /// `wpdb::has_cap( $db_cap )`.
    pub fn has_cap(&self, db_cap: &[u8]) -> bool {
        let db_version = self.db_version();
        let cap = db_cap.to_ascii_lowercase();
        match cap.as_slice() {
            b"collation" | b"group_concat" | b"subqueries" => {
                php_version_compare(&db_version, b"4.1") != std::cmp::Ordering::Less
            }
            b"set_charset" => {
                php_version_compare(&db_version, b"5.0.7") != std::cmp::Ordering::Less
            }
            b"utf8mb4" => true,
            b"utf8mb4_520" => php_version_compare(&db_version, b"5.6") != std::cmp::Ordering::Less,
            b"identifier_placeholders" => true,
            _ => false,
        }
    }

    /// `wpdb::supports_collation()`.
    pub fn supports_collation<C: HookContext>(&self, ctx: &mut C) -> bool {
        deprecated_function(
            ctx,
            b"supports_collation",
            b"3.5.0",
            b"wpdb::has_cap( 'collation' )",
            false,
        );
        self.has_cap(b"collation")
    }

    /// `wpdb::check_database_version()`.
    pub fn check_database_version(&self, required_mysql_version: &[u8]) -> Result<(), WpdbWpError> {
        let wp_version = wp_get_wp_version();
        let db_version = self.db_version();
        if php_version_compare(&db_version, required_mysql_version) == std::cmp::Ordering::Less {
            let req = String::from_utf8_lossy(required_mysql_version);
            return Err(WpdbWpError {
                code: "database_version".into(),
                message: format!(
                    "<strong>Error:</strong> WordPress {wp_version} requires MySQL {req} or higher"
                ),
            });
        }
        Ok(())
    }

    /// `wpdb::timer_start()` with caller-supplied timestamp (seconds since epoch).
    pub fn timer_start(&mut self, now: f64) -> bool {
        self.time_start = Some(now);
        true
    }

    /// `wpdb::timer_stop()` with caller-supplied timestamp (seconds since epoch).
    pub fn timer_stop(&self, now: f64) -> f64 {
        now - self.time_start.unwrap_or(0.0)
    }

    /// `wpdb::log_query( $query, $query_time, $query_callstack, $query_start, $query_data )`.
    /// Fires the `log_query_custom_data` filter.
    pub fn log_query<C: HookContext>(
        &mut self,
        ctx: &mut C,
        query: Vec<u8>,
        query_time: f64,
        query_callstack: Vec<u8>,
        query_start: f64,
        query_data: Value,
    ) {
        let filtered_data = apply_filters(
            ctx,
            "log_query_custom_data",
            query_data,
            &[
                Value::String(query.clone()),
                Value::Float(query_time),
                Value::String(query_callstack.clone()),
                Value::Float(query_start),
            ],
        );
        self.queries.push(QueryLogEntry {
            query,
            query_time,
            query_callstack,
            query_start,
            query_data: filtered_data,
        });
    }

    /// `wpdb::get_caller()`.
    pub fn get_caller(trace: &[BacktraceFrame], wp_content_dir: &[u8], abspath: &[u8]) -> Value {
        wp_debug_backtrace_summary(trace, Some(b"wpdb"), 0, true, wp_content_dir, abspath)
    }

    /// `wpdb::get_table_from_query( $query )`.
    pub fn get_table_from_query(query: &[u8]) -> Option<Vec<u8>> {
        // $query = rtrim( $query, ';/-#' );
        let mut end = query.len();
        while end > 0 && matches!(query[end - 1], b';' | b'/' | b'-' | b'#') {
            end -= 1;
        }
        let trimmed_right = &query[..end];

        // $query = ltrim( $query, "\r\n\t (" );
        let mut start = 0;
        while start < trimmed_right.len()
            && matches!(trimmed_right[start], b'\r' | b'\n' | b'\t' | b' ' | b'(')
        {
            start += 1;
        }
        let q = &trimmed_right[start..];

        // Strip everything between parentheses except nested selects.
        let q = preg_replace(br#"/\((?!\s*select)[^(]*?\)/is"#, b"()", q, None)
            .map(|(v, _)| v)
            .unwrap_or_else(|_| q.to_vec());

        // Strip any leading SET STATEMENT statements.
        let q = preg_replace(br#"/^SET STATEMENT.+?\sFOR\s+/is"#, b"", &q, None)
            .map(|(v, _)| v)
            .unwrap_or(q);

        // Quickly match most common queries.
        const FAST_RE: &[u8] = br#"/^\s*(?:SELECT.*?\s+FROM|INSERT(?:\s+LOW_PRIORITY|\s+DELAYED|\s+HIGH_PRIORITY)?(?:\s+IGNORE)?(?:\s+INTO)?|REPLACE(?:\s+LOW_PRIORITY|\s+DELAYED)?(?:\s+INTO)?|UPDATE(?:\s+LOW_PRIORITY)?(?:\s+IGNORE)?|DELETE(?:\s+LOW_PRIORITY|\s+QUICK|\s+IGNORE)*(?:.+?FROM)?)\s+((?:[0-9a-zA-Z$_.`-]|[\xC2-\xDF][\x80-\xBF])+)/is"#;
        if let Ok(Some(groups)) = preg_match(FAST_RE, &q)
            && let Some(Some((s, e))) = groups.get(1)
        {
            return Some(bytes_replace(&q[*s..*e], b"`", b""));
        }

        // SHOW TABLE STATUS and SHOW TABLES WHERE Name = 'wp_posts'
        const SHOW_EQ_RE: &[u8] = br#"/^\s*SHOW\s+(?:TABLE\s+STATUS|(?:FULL\s+)?TABLES).+WHERE\s+Name\s*=\s*("|')((?:[0-9a-zA-Z$_.-]|[\xC2-\xDF][\x80-\xBF])+)\1/is"#;
        if let Ok(Some(groups)) = preg_match(SHOW_EQ_RE, &q)
            && let Some(Some((s, e))) = groups.get(2)
        {
            return Some(q[*s..*e].to_vec());
        }

        // SHOW TABLE STATUS LIKE and SHOW TABLES LIKE 'wp\_123\_%'
        const SHOW_LIKE_RE: &[u8] = br#"/^\s*SHOW\s+(?:TABLE\s+STATUS|(?:FULL\s+)?TABLES)\s+(?:WHERE\s+Name\s+)?LIKE\s*("|')((?:[\\0-9a-zA-Z$_.-]|[\xC2-\xDF][\x80-\xBF])+)%?\1/is"#;
        if let Ok(Some(groups)) = preg_match(SHOW_LIKE_RE, &q)
            && let Some(Some((s, e))) = groups.get(2)
        {
            return Some(bytes_replace(&q[*s..*e], b"\\_", b"_"));
        }

        // Big pattern for the rest of the table-related queries.
        const BIG_RE: &[u8] = br#"/^\s*(?:(?:EXPLAIN\s+(?:EXTENDED\s+)?)?SELECT.*?\s+FROM|DESCRIBE|DESC|EXPLAIN|HANDLER|(?:LOCK|UNLOCK)\s+TABLE(?:S)?|(?:RENAME|OPTIMIZE|BACKUP|RESTORE|CHECK|CHECKSUM|ANALYZE|REPAIR).*\s+TABLE|TRUNCATE(?:\s+TABLE)?|CREATE(?:\s+TEMPORARY)?\s+TABLE(?:\s+IF\s+NOT\s+EXISTS)?|ALTER(?:\s+IGNORE)?\s+TABLE|DROP\s+TABLE(?:\s+IF\s+EXISTS)?|CREATE(?:\s+\w+)?\s+INDEX.*\s+ON|DROP\s+INDEX.*\s+ON|LOAD\s+DATA.*INFILE.*INTO\s+TABLE|(?:GRANT|REVOKE).*ON\s+TABLE|SHOW\s+(?:.*FROM|.*TABLE))\s+\(*\s*((?:[0-9a-zA-Z$_.`-]|[\xC2-\xDF][\x80-\xBF])+)\s*\)*/is"#;
        if let Ok(Some(groups)) = preg_match(BIG_RE, &q)
            && let Some(Some((s, e))) = groups.get(1)
        {
            return Some(bytes_replace(&q[*s..*e], b"`", b""));
        }

        None
    }

    /// `wpdb::strip_invalid_text( $data )` (local charset validation and truncation).
    pub fn strip_invalid_text(
        &self,
        mut data: Vec<(String, StripField)>,
    ) -> Result<Vec<(String, StripField)>, WpdbWpError> {
        const UTF8_RE: &[u8] = br#"/((?:[\x00-\x7F]|[\xC2-\xDF][\x80-\xBF]|\xE0[\xA0-\xBF][\x80-\xBF]|[\xE1-\xEC][\x80-\xBF]{2}|\xED[\x80-\x9F][\x80-\xBF]|[\xEE-\xEF][\x80-\xBF]{2}){1,40})|./"#;
        const UTF8MB4_RE: &[u8] = br#"/((?:[\x00-\x7F]|[\xC2-\xDF][\x80-\xBF]|\xE0[\xA0-\xBF][\x80-\xBF]|[\xE1-\xEC][\x80-\xBF]{2}|\xED[\x80-\x9F][\x80-\xBF]|[\xEE-\xEF][\x80-\xBF]{2}|\xF0[\x90-\xBF][\x80-\xBF]{2}|[\xF1-\xF3][\x80-\xBF]{3}|\xF4[\x80-\x8F][\x80-\xBF]{2}){1,40})|./"#;

        for (_, field) in &mut data {
            let Some(charset) = field.charset.as_deref() else {
                continue;
            };
            let Value::String(bytes) = &mut field.value else {
                continue;
            };

            let (length, mut truncate_by_byte_length) = match &field.length {
                Some(spec) => (Some(spec.length), spec.kind == FieldLengthKind::Byte),
                None => (None, false),
            };

            let mut needs_validation = true;
            if charset == b"latin1" || (field.ascii.is_none() && bytes.is_ascii()) {
                truncate_by_byte_length = true;
                needs_validation = false;
            }

            if truncate_by_byte_length {
                if let Some(limit) = length
                    && (bytes.len() as i64) > limit
                {
                    *bytes = php_substr_0(bytes, limit);
                }
                if !needs_validation {
                    continue;
                }
            }

            if matches!(charset, b"utf8" | b"utf8mb3" | b"utf8mb4") {
                let re = if charset == b"utf8mb4" {
                    UTF8MB4_RE
                } else {
                    UTF8_RE
                };
                if let Ok((cleaned, _)) = preg_replace(re, b"$1", bytes, None) {
                    *bytes = cleaned;
                }
                if let Some(limit) = length
                    && let Ok(text) = std::str::from_utf8(bytes)
                    && (text.chars().count() as i64) > limit
                {
                    *bytes = php_mb_substr_0(text, limit).into_bytes();
                }
                continue;
            }

            return Err(WpdbWpError {
                code: "wpdb_strip_invalid_text_failure".into(),
                message: "Could not strip invalid text.".into(),
            });
        }

        Ok(data)
    }
}
