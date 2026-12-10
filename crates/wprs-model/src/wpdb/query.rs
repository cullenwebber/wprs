//! Query execution, schema inspection, collation safety, CRUD and connection
//! lifecycle methods of `wpdb` (`wp-includes/class-wpdb.php`).

use crate::wpdb_api::{
    BailResult, ColInfo, ColMeta, FieldLength, FieldLengthKind, StripField, TableCharset, Wpdb,
    WpdbWpError, htmlspecialchars_ent_quotes, php_empty_bytes,
};
use crate::wpdb_prepare;
use std::collections::BTreeMap;
use wprs_hooks::{HookContext, apply_filters};
use wprs_php::{Key, PhpArray, Value, pcre::preg_match};

/// Outcome of a single SQL statement executed by a `WpdbTransport`.
#[derive(Debug, Clone)]
pub struct ExecOutcome {
    pub error: Option<Vec<u8>>,
    pub errno: u32,
    pub rows: Vec<Vec<(String, Option<Vec<u8>>)>>,
    pub col_info: Vec<ColInfo>,
    pub affected_rows: i64,
    pub insert_id: i64,
    pub ddl_ok: bool,
}

impl Default for ExecOutcome {
    fn default() -> Self {
        Self {
            error: None,
            errno: 0,
            rows: Vec::new(),
            col_info: Vec::new(),
            affected_rows: 0,
            insert_id: 0,
            ddl_ok: true,
        }
    }
}

/// Abstract MySQL connection backend used by `Wpdb` query/schema/lifecycle methods.
pub trait WpdbTransport {
    fn execute_sql(&mut self, sql: &[u8]) -> ExecOutcome;
    fn show_full_columns(&mut self, table: &str) -> Option<Vec<ColMeta>>;
    fn select_db(&mut self, db: &[u8]) -> bool;
    fn ping(&mut self) -> bool;
    fn connect(&mut self, host: &[u8], user: &[u8], password: &[u8]) -> bool;
    fn close_conn(&mut self) -> bool;
    fn set_charset_conn(&mut self, charset: &[u8], collate: Option<&[u8]>) -> bool;
    fn get_session_sql_modes(&mut self) -> Option<Vec<String>>;
    fn set_session_sql_mode(&mut self, modes: &str);
}

/// Result of `wpdb::query()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryResult {
    Bool(bool),
    Count(i64),
}

/// Result of `wpdb::get_table_charset()` or `wpdb::get_col_charset()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharsetResult {
    Charset(Vec<u8>),
    NoCharset,
    Error(WpdbWpError),
}

/// Result of `wpdb::get_col_length()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColLengthResult {
    Length(FieldLength),
    NoLength,
    Error(WpdbWpError),
}

/// Result of `wpdb::process_fields()`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessedField {
    pub value: Value,
    pub format: Vec<u8>,
    pub charset: Option<Vec<u8>>,
    pub length: Option<FieldLength>,
}

/// Result of `wpdb::get_col_info()`.
#[derive(Debug, Clone, PartialEq)]
pub enum ColInfoValue {
    Null,
    Single(Value),
    All(Vec<Value>),
}

const BINARY_TYPES: &[&str] = &[
    "BINARY",
    "VARBINARY",
    "TINYBLOB",
    "MEDIUMBLOB",
    "BLOB",
    "LONGBLOB",
];

const SAFE_COLLATIONS: &[&str] = &[
    "utf8_bin",
    "utf8_general_ci",
    "utf8mb3_bin",
    "utf8mb3_general_ci",
    "utf8mb4_bin",
    "utf8mb4_general_ci",
];

fn trim_leading_query_ws(query: &[u8]) -> &[u8] {
    let mut i = 0;
    while i < query.len() && matches!(query[i], b'\r' | b'\n' | b'\t' | b' ' | b'(') {
        i += 1;
    }
    &query[i..]
}

fn is_non_reading_ddl(query: &[u8]) -> bool {
    let trimmed = trim_leading_query_ws(query);
    preg_match(b"/^(?:SHOW|DESCRIBE|DESC|EXPLAIN|CREATE)\\s/i", trimmed)
        .ok()
        .flatten()
        .is_some()
}

fn php_leading_int(s: &str) -> i64 {
    let trimmed = s.trim_start();
    let mut digits = String::new();
    for ch in trimmed.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else {
            break;
        }
    }
    digits.parse::<i64>().unwrap_or(0)
}

fn row_to_php_array(row: &[(String, Option<Vec<u8>>)]) -> PhpArray {
    let mut arr = PhpArray::new();
    for (k, v) in row {
        let val = match v {
            Some(bytes) => Value::String(bytes.clone()),
            None => Value::Null,
        };
        arr.insert(Key::from_bytes(k.as_bytes().to_vec()), val);
    }
    arr
}

fn row_to_numeric_array(row: &[(String, Option<Vec<u8>>)]) -> PhpArray {
    let mut arr = PhpArray::new();
    for (idx, (_, v)) in row.iter().enumerate() {
        let val = match v {
            Some(bytes) => Value::String(bytes.clone()),
            None => Value::Null,
        };
        arr.insert(Key::Int(idx as i64), val);
    }
    arr
}

fn col_info_prop(col: &ColInfo, info_type: &str) -> Value {
    match info_type {
        "name" => Value::String(col.name.as_bytes().to_vec()),
        "table" => Value::String(col.table.as_bytes().to_vec()),
        "def" => Value::String(col.def.as_bytes().to_vec()),
        "max_length" => Value::Int(col.max_length),
        "not_null" => Value::Int(col.not_null),
        "primary_key" => Value::Int(col.primary_key),
        "multiple_key" => Value::Int(col.multiple_key),
        "unique_key" => Value::Int(col.unique_key),
        "numeric" => Value::Int(col.numeric),
        "blob" => Value::Int(col.blob),
        "type" => Value::String(col.col_type.as_bytes().to_vec()),
        "unsigned" => Value::Int(col.unsigned),
        "zerofill" => Value::Int(col.zerofill),
        _ => Value::Null,
    }
}

impl Wpdb {
    /// `wpdb::__construct( $dbuser, $dbpassword, $dbname, $dbhost )`.
    #[allow(clippy::too_many_arguments)]
    pub fn construct<C: HookContext>(
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        dbuser: Vec<u8>,
        dbpassword: Vec<u8>,
        dbname: Vec<u8>,
        dbhost: Vec<u8>,
        wp_debug: bool,
        wp_debug_display: bool,
        wp_setup_config: bool,
        db_charset: Option<&[u8]>,
        db_collate: Option<&[u8]>,
    ) -> Self {
        let mut db = Self::default();
        if wp_debug && wp_debug_display {
            db.show_errors(true);
        }
        db.dbuser = dbuser;
        db.dbpassword = dbpassword;
        db.dbname = dbname;
        db.dbhost = dbhost;
        if wp_setup_config {
            return db;
        }
        db.db_connect(ctx, transport, true, db_charset, db_collate);
        db
    }

    /// `wpdb::set_charset( $dbh, $charset = null, $collate = null )`.
    pub fn set_charset<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        charset: Option<&[u8]>,
        collate: Option<&[u8]>,
    ) -> Option<Vec<u8>> {
        let cs = charset
            .map(|b| b.to_vec())
            .or_else(|| self.charset.clone())
            .unwrap_or_default();
        let co = collate
            .map(|b| b.to_vec())
            .or_else(|| self.collate.clone())
            .unwrap_or_default();

        if self.has_cap(b"collation") && !php_empty_bytes(&cs) {
            let mut ok = true;
            if self.has_cap(b"set_charset") {
                ok = transport.set_charset_conn(
                    &cs,
                    if php_empty_bytes(&co) {
                        None
                    } else {
                        Some(&co)
                    },
                );
            }
            if ok {
                let ph = self.placeholder_escape(ctx);
                let mut sql = wpdb_prepare::prepare(
                    ctx,
                    Some(b"SET NAMES %s"),
                    &[Value::String(cs.clone())],
                    &ph,
                )
                .ok()
                .flatten()
                .unwrap_or_default();
                if !php_empty_bytes(&co)
                    && let Ok(Some(part)) = wpdb_prepare::prepare(
                        ctx,
                        Some(b" COLLATE %s"),
                        &[Value::String(co.clone())],
                        &ph,
                    )
                {
                    sql.extend_from_slice(&part);
                }
                let final_sql = self.remove_placeholder_escape(ctx, &sql);
                transport.execute_sql(&final_sql);
                return Some(final_sql);
            }
        }
        None
    }

    /// `wpdb::set_sql_mode( $modes = array() )`.
    /// Fires the `incompatible_sql_modes` filter.
    pub fn set_sql_mode<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        modes: Vec<String>,
    ) -> Option<String> {
        let mut effective = if modes.is_empty() {
            match transport.get_session_sql_modes() {
                Some(m) if !m.is_empty() => m,
                _ => return None,
            }
        } else {
            modes
        };

        let mut incompat_arr = PhpArray::new();
        for (i, m) in self.incompatible_modes.iter().enumerate() {
            incompat_arr.insert(Key::Int(i as i64), Value::String(m.as_bytes().to_vec()));
        }
        let filtered = apply_filters(
            ctx,
            "incompatible_sql_modes",
            Value::Array(incompat_arr),
            &[],
        );
        let incompatible: Vec<Vec<u8>> = match filtered {
            Value::Array(arr) => arr.iter().map(|(_, v)| v.to_string_bytes()).collect(),
            other => vec![other.to_string_bytes()],
        };

        effective.retain(|m| {
            !incompatible
                .iter()
                .any(|bad| bad.as_slice() == m.as_bytes())
        });
        let modes_str = effective.join(",");
        transport.set_session_sql_mode(&modes_str);
        Some(modes_str)
    }

    /// `wpdb::select( $db, $dbh = null )`.
    pub fn select<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        db: &[u8],
    ) -> Option<BailResult> {
        if transport.select_db(db) {
            return None;
        }
        self.ready = false;
        if ctx.hooks().did_action("template_redirect") == 0 {
            let db_esc = String::from_utf8_lossy(&htmlspecialchars_ent_quotes(db)).into_owned();
            let user_esc =
                String::from_utf8_lossy(&htmlspecialchars_ent_quotes(&self.dbuser)).into_owned();
            let message = format!(
                "<h1>Cannot select database</h1>\n\
<p>The database server could be connected to (which means your username and password is okay) but the <code>{db_esc}</code> database could not be selected.</p>\n\
<ul>\n\
<li>Are you sure it exists?</li>\n\
<li>Does the user <code>{user_esc}</code> have permission to use the <code>{db_esc}</code> database?</li>\n\
<li>On some systems the name of your database is prefixed with your username, so it would be like <code>username_{db_esc}</code>. Could that be the problem?</li>\n\
</ul>\n\
<p>If you do not know how to set up a database you should <strong>contact your host</strong>. If all else fails you may find help at the <a href=\"https://wordpress.org/support/forums/\">WordPress support forums</a>.</p>\n"
            );
            return Some(self.bail(message.as_bytes(), "db_select_fail", b""));
        }
        None
    }

    /// `wpdb::db_connect( $allow_bail = true )`.
    pub fn db_connect<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        allow_bail: bool,
        db_charset: Option<&[u8]>,
        db_collate: Option<&[u8]>,
    ) -> bool {
        self.is_mysql = Some(true);
        let parsed = wprs_db::helpers::parse_db_host(&self.dbhost);
        let host = parsed
            .as_ref()
            .map(|h| h.host.as_slice())
            .unwrap_or(&self.dbhost);

        let ok = transport.connect(host, &self.dbuser, &self.dbpassword);
        self.connected = ok;

        if !self.connected && allow_bail {
            let host_esc =
                String::from_utf8_lossy(&htmlspecialchars_ent_quotes(&self.dbhost)).into_owned();
            let message = format!(
                "<h1>Error establishing a database connection</h1>\n\
<p>This either means that the username and password information in your <code>wp-config.php</code> file is incorrect or that contact with the database server at <code>{host_esc}</code> could not be established. This could mean your host&#8217;s database server is down.</p>\n\
<ul>\n\
<li>Are you sure you have the correct username and password?</li>\n\
<li>Are you sure you have typed the correct hostname?</li>\n\
<li>Are you sure the database server is running?</li>\n\
</ul>\n\
<p>If you are unsure what these terms mean you should probably contact your host. If you still need help you can always visit the <a href=\"https://wordpress.org/support/forums/\">WordPress support forums</a>.</p>\n"
            );
            let _ = self.bail(message.as_bytes(), "db_connect_fail", b"");
            return false;
        } else if self.connected {
            if !self.has_connected {
                self.init_charset(db_charset, db_collate);
            }
            self.has_connected = true;
            self.set_charset(ctx, transport, None, None);
            self.ready = true;
            self.set_sql_mode(ctx, transport, Vec::new());
            let dbname = self.dbname.clone();
            self.select(ctx, transport, &dbname);
            return true;
        }

        false
    }

    /// `wpdb::check_connection( $allow_bail = true )`.
    pub fn check_connection<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        allow_bail: bool,
        db_charset: Option<&[u8]>,
        db_collate: Option<&[u8]>,
    ) -> bool {
        if self.connected && transport.ping() {
            return true;
        }

        for _ in 1..=self.reconnect_retries {
            if self.db_connect(ctx, transport, false, db_charset, db_collate) {
                return true;
            }
        }

        if ctx.hooks().did_action("template_redirect") > 0 {
            return false;
        }
        if !allow_bail {
            return false;
        }

        let host_esc =
            String::from_utf8_lossy(&htmlspecialchars_ent_quotes(&self.dbhost)).into_owned();
        let message = format!(
            "<h1>Error reconnecting to the database</h1>\n\
<p>This means that the contact with the database server at <code>{host_esc}</code> was lost. This could mean your host&#8217;s database server is down.</p>\n\
<ul>\n\
<li>Are you sure the database server is running?</li>\n\
<li>Are you sure the database server is not under particularly heavy load?</li>\n\
</ul>\n\
<p>If you are unsure what these terms mean you should probably contact your host. If you still need help you can always visit the <a href=\"https://wordpress.org/support/forums/\">WordPress support forums</a>.</p>\n"
        );
        let _ = self.bail(message.as_bytes(), "db_connect_fail", b"");
        false
    }

    /// `wpdb::close()`.
    pub fn close(&mut self, transport: &mut dyn WpdbTransport) -> bool {
        if !self.connected {
            return false;
        }
        let closed = transport.close_conn();
        if closed {
            self.connected = false;
            self.ready = false;
            self.has_connected = false;
        }
        closed
    }

    /// `wpdb::_do_query( $query )`.
    pub fn do_query<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        query: &[u8],
        savequeries: bool,
    ) -> ExecOutcome {
        if savequeries {
            self.timer_start(1_700_000_000.0);
        }
        let outcome = if self.connected {
            transport.execute_sql(query)
        } else {
            ExecOutcome {
                error: None,
                errno: 2006,
                ..ExecOutcome::default()
            }
        };
        self.num_queries += 1;
        if savequeries {
            self.log_query(
                ctx,
                query.to_vec(),
                0.0,
                b"wpdb".to_vec(),
                self.time_start.unwrap_or(0.0),
                Value::Array(PhpArray::new()),
            );
        }
        outcome
    }

    /// `wpdb::query( $query )`.
    /// Fires the `query` filter.
    pub fn query<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        query: &[u8],
    ) -> QueryResult {
        if !self.ready {
            self.check_current_query = true;
            return QueryResult::Bool(false);
        }

        let filtered = apply_filters(ctx, "query", Value::String(query.to_vec()), &[]);
        let query_bytes = filtered.to_string_bytes();
        if php_empty_bytes(&query_bytes) {
            self.insert_id = 0;
            return QueryResult::Bool(false);
        }

        self.flush();
        let mut fc = b"$db->query(\"".to_vec();
        fc.extend_from_slice(&query_bytes);
        fc.extend_from_slice(b"\")");
        self.func_call = Some(fc);

        if self.check_current_query && !query_bytes.is_ascii() {
            let stripped = self.strip_invalid_text_from_query(ctx, transport, &query_bytes);
            self.flush();
            let same = matches!(&stripped, Ok(s) if s.as_slice() == query_bytes.as_slice());
            if !same {
                self.insert_id = 0;
                self.last_query = Some(query_bytes);
                self.last_error = b"WordPress database error: Could not perform query because it contains invalid data.".to_vec();
                return QueryResult::Bool(false);
            }
        }

        self.check_current_query = true;
        self.last_query = Some(query_bytes.clone());

        let mut outcome = self.do_query(ctx, transport, &query_bytes, false);
        let errno = if self.connected { outcome.errno } else { 2006 };
        if !self.connected || errno == 2006 {
            if self.check_connection(ctx, transport, false, None, None) {
                outcome = self.do_query(ctx, transport, &query_bytes, false);
            } else {
                self.insert_id = 0;
                return QueryResult::Bool(false);
            }
        }

        if self.connected {
            self.last_error = outcome.error.clone().unwrap_or_default();
        } else {
            self.last_error =
                b"Unable to retrieve the error message from the database server".to_vec();
        }

        if !self.last_error.is_empty() {
            if self.insert_id != 0
                && preg_match(b"/^\\s*(insert|replace)\\s/i", &query_bytes)
                    .ok()
                    .flatten()
                    .is_some()
            {
                self.insert_id = 0;
            }
            let err = self.last_error.clone();
            self.print_error(&err);
            return QueryResult::Bool(false);
        }

        if preg_match(b"/^\\s*(create|alter|truncate|drop)\\s/i", &query_bytes)
            .ok()
            .flatten()
            .is_some()
        {
            self.last_result_bool = Some(outcome.ddl_ok);
            QueryResult::Bool(outcome.ddl_ok)
        } else if preg_match(b"/^\\s*(insert|delete|update|replace)\\s/i", &query_bytes)
            .ok()
            .flatten()
            .is_some()
        {
            self.rows_affected = outcome.affected_rows;
            if preg_match(b"/^\\s*(insert|replace)\\s/i", &query_bytes)
                .ok()
                .flatten()
                .is_some()
            {
                self.insert_id = outcome.insert_id;
            }
            QueryResult::Count(self.rows_affected)
        } else {
            let num_rows = outcome.rows.len() as i64;
            self.last_rows = outcome.rows;
            self.pending_col_info = Some(outcome.col_info);
            self.num_rows = num_rows;
            QueryResult::Count(num_rows)
        }
    }

    /// `wpdb::get_table_charset( $table )`.
    /// Fires the `pre_get_table_charset` filter.
    pub fn get_table_charset<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        table: &str,
    ) -> CharsetResult {
        let tablekey = table.to_ascii_lowercase();

        let pre = apply_filters(
            ctx,
            "pre_get_table_charset",
            Value::Null,
            &[Value::String(table.as_bytes().to_vec())],
        );
        match pre {
            Value::Null => {}
            Value::Bool(false) => return CharsetResult::NoCharset,
            Value::String(s) => return CharsetResult::Charset(s),
            other => return CharsetResult::Charset(other.to_string_bytes()),
        }

        if let Some(cached) = self.table_charset.get(&tablekey) {
            return match cached {
                TableCharset::Named(s) => CharsetResult::Charset(s.clone()),
                TableCharset::NoCharset => CharsetResult::NoCharset,
            };
        }

        let Some(results) = transport.show_full_columns(table) else {
            return CharsetResult::Error(WpdbWpError {
                code: "wpdb_get_table_charset_failure".into(),
                message: "Could not retrieve table charset.".into(),
            });
        };
        if results.is_empty() {
            return CharsetResult::Error(WpdbWpError {
                code: "wpdb_get_table_charset_failure".into(),
                message: "Could not retrieve table charset.".into(),
            });
        }

        let mut columns = BTreeMap::new();
        for col in results {
            columns.insert(col.field.to_ascii_lowercase(), col);
        }
        self.col_meta.insert(tablekey.clone(), columns.clone());

        let mut charsets = BTreeMap::<String, bool>::new();
        for col in columns.values() {
            if let Some(collation) = &col.collation
                && !collation.is_empty()
            {
                let cs = collation.split('_').next().unwrap_or("");
                charsets.insert(cs.to_ascii_lowercase(), true);
            }
            let col_type = col.col_type.split('(').next().unwrap_or("");
            if BINARY_TYPES.contains(&col_type.to_ascii_uppercase().as_str()) {
                self.table_charset
                    .insert(tablekey, TableCharset::Named(b"binary".to_vec()));
                return CharsetResult::Charset(b"binary".to_vec());
            }
        }

        if charsets.remove("utf8mb3").is_some() {
            charsets.insert("utf8".into(), true);
        }

        let result = match charsets.len() {
            0 => TableCharset::NoCharset,
            1 => {
                let only = charsets.keys().next().unwrap().as_bytes().to_vec();
                TableCharset::Named(only)
            }
            _ => {
                charsets.remove("latin1");
                if charsets.len() == 1 {
                    let only = charsets.keys().next().unwrap().as_bytes().to_vec();
                    TableCharset::Named(only)
                } else if charsets.len() == 2
                    && charsets.contains_key("utf8")
                    && charsets.contains_key("utf8mb4")
                {
                    TableCharset::Named(b"utf8".to_vec())
                } else {
                    TableCharset::Named(b"ascii".to_vec())
                }
            }
        };

        self.table_charset.insert(tablekey, result.clone());
        match result {
            TableCharset::Named(s) => CharsetResult::Charset(s),
            TableCharset::NoCharset => CharsetResult::NoCharset,
        }
    }

    /// `wpdb::get_col_charset( $table, $column )`.
    /// Fires the `pre_get_col_charset` filter.
    pub fn get_col_charset<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        table: &str,
        column: &str,
    ) -> CharsetResult {
        let tablekey = table.to_ascii_lowercase();
        let columnkey = column.to_ascii_lowercase();

        let pre = apply_filters(
            ctx,
            "pre_get_col_charset",
            Value::Null,
            &[
                Value::String(table.as_bytes().to_vec()),
                Value::String(column.as_bytes().to_vec()),
            ],
        );
        match pre {
            Value::Null => {}
            Value::Bool(false) => return CharsetResult::NoCharset,
            Value::String(s) => return CharsetResult::Charset(s),
            other => return CharsetResult::Charset(other.to_string_bytes()),
        }

        if self.is_mysql != Some(true) {
            return CharsetResult::NoCharset;
        }

        let needs_prime = match self.table_charset.get(&tablekey) {
            None | Some(TableCharset::NoCharset) => true,
            Some(TableCharset::Named(s)) => php_empty_bytes(s),
        };
        if needs_prime {
            let tc = self.get_table_charset(ctx, transport, table);
            if let CharsetResult::Error(e) = tc {
                return CharsetResult::Error(e);
            }
        }

        let fallback = match self.table_charset.get(&tablekey) {
            Some(TableCharset::Named(s)) => CharsetResult::Charset(s.clone()),
            _ => CharsetResult::NoCharset,
        };

        let Some(cols) = self.col_meta.get(&tablekey) else {
            return fallback;
        };
        if cols.is_empty() {
            return fallback;
        }
        let Some(col) = cols.get(&columnkey) else {
            return fallback;
        };
        let Some(collation) = &col.collation else {
            return CharsetResult::NoCharset;
        };
        if collation.is_empty() {
            return CharsetResult::NoCharset;
        }
        let cs = collation.split('_').next().unwrap_or("");
        CharsetResult::Charset(cs.as_bytes().to_vec())
    }

    /// `wpdb::get_col_length( $table, $column )`.
    pub fn get_col_length<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        table: &str,
        column: &str,
    ) -> ColLengthResult {
        let tablekey = table.to_ascii_lowercase();
        let columnkey = column.to_ascii_lowercase();

        if self.is_mysql != Some(true) {
            return ColLengthResult::NoLength;
        }

        let empty_meta = self
            .col_meta
            .get(&tablekey)
            .is_none_or(|cols| cols.is_empty());
        if empty_meta && let CharsetResult::Error(e) = self.get_table_charset(ctx, transport, table)
        {
            return ColLengthResult::Error(e);
        }

        let Some(col) = self
            .col_meta
            .get(&tablekey)
            .and_then(|cols| cols.get(&columnkey))
        else {
            return ColLengthResult::NoLength;
        };

        let mut parts = col.col_type.split('(');
        let base_type = parts.next().unwrap_or("").to_ascii_lowercase();
        let length_part = parts
            .next()
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_matches(')'));

        match base_type.as_str() {
            "char" | "varchar" => ColLengthResult::Length(FieldLength {
                kind: FieldLengthKind::Char,
                length: length_part.map(php_leading_int).unwrap_or(0),
            }),
            "binary" | "varbinary" => ColLengthResult::Length(FieldLength {
                kind: FieldLengthKind::Byte,
                length: length_part.map(php_leading_int).unwrap_or(0),
            }),
            "tinyblob" | "tinytext" => ColLengthResult::Length(FieldLength {
                kind: FieldLengthKind::Byte,
                length: 255,
            }),
            "blob" | "text" => ColLengthResult::Length(FieldLength {
                kind: FieldLengthKind::Byte,
                length: 65_535,
            }),
            "mediumblob" | "mediumtext" => ColLengthResult::Length(FieldLength {
                kind: FieldLengthKind::Byte,
                length: 16_777_215,
            }),
            "longblob" | "longtext" => ColLengthResult::Length(FieldLength {
                kind: FieldLengthKind::Byte,
                length: 4_294_967_295,
            }),
            _ => ColLengthResult::NoLength,
        }
    }

    /// `wpdb::process_field_charsets( $data, $table )`.
    pub fn process_field_charsets<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        data: &PhpArray,
        table: &str,
    ) -> Option<PhpArray> {
        let mut out = PhpArray::new();
        for (field_key, entry) in data.iter() {
            let Value::Array(mut entry_arr) = entry.clone() else {
                return None;
            };
            let fmt = entry_arr
                .get(&Key::String(b"format".to_vec()))
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            let field_name = match field_key {
                Key::Int(i) => i.to_string(),
                Key::String(s) => String::from_utf8_lossy(s).into_owned(),
            };
            let cs_val = if fmt == b"%d" || fmt == b"%f" {
                Value::Bool(false)
            } else {
                match self.get_col_charset(ctx, transport, table, &field_name) {
                    CharsetResult::Charset(cs) => Value::String(cs),
                    CharsetResult::NoCharset => Value::Bool(false),
                    CharsetResult::Error(_) => return None,
                }
            };
            entry_arr.insert(Key::String(b"charset".to_vec()), cs_val);
            out.insert(field_key.clone(), Value::Array(entry_arr));
        }
        Some(out)
    }

    /// `wpdb::process_field_lengths( $data, $table )`.
    pub fn process_field_lengths<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        data: &PhpArray,
        table: &str,
    ) -> Option<PhpArray> {
        let mut out = PhpArray::new();
        for (field_key, entry) in data.iter() {
            let Value::Array(mut entry_arr) = entry.clone() else {
                return None;
            };
            let fmt = entry_arr
                .get(&Key::String(b"format".to_vec()))
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            let field_name = match field_key {
                Key::Int(i) => i.to_string(),
                Key::String(s) => String::from_utf8_lossy(s).into_owned(),
            };
            let len_val = if fmt == b"%d" || fmt == b"%f" {
                Value::Bool(false)
            } else {
                match self.get_col_length(ctx, transport, table, &field_name) {
                    ColLengthResult::Length(spec) => {
                        let mut larr = PhpArray::new();
                        larr.insert(
                            Key::String(b"type".to_vec()),
                            Value::String(match spec.kind {
                                FieldLengthKind::Byte => b"byte".to_vec(),
                                FieldLengthKind::Char => b"char".to_vec(),
                            }),
                        );
                        larr.insert(Key::String(b"length".to_vec()), Value::Int(spec.length));
                        Value::Array(larr)
                    }
                    ColLengthResult::NoLength => Value::Bool(false),
                    ColLengthResult::Error(_) => return None,
                }
            };
            entry_arr.insert(Key::String(b"length".to_vec()), len_val);
            out.insert(field_key.clone(), Value::Array(entry_arr));
        }
        Some(out)
    }

    /// `wpdb::process_fields( $table, $data, $format )`.
    pub fn process_fields<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        table: &str,
        data: &PhpArray,
        format: &Value,
    ) -> Option<Vec<(String, ProcessedField)>> {
        let formatted = self.process_field_formats(data, format);
        let with_charsets = self.process_field_charsets(ctx, transport, &formatted, table)?;
        let with_lengths = self.process_field_lengths(ctx, transport, &with_charsets, table)?;

        let mut fields = Vec::new();
        let mut strip_input = Vec::new();
        for (k, entry) in with_lengths.iter() {
            let Value::Array(arr) = entry else {
                return None;
            };
            let name = match k {
                Key::Int(i) => i.to_string(),
                Key::String(s) => String::from_utf8_lossy(s).into_owned(),
            };
            let value = arr
                .get(&Key::String(b"value".to_vec()))
                .cloned()
                .unwrap_or(Value::Null);
            let fmt = arr
                .get(&Key::String(b"format".to_vec()))
                .map(Value::to_string_bytes)
                .unwrap_or_else(|| b"%s".to_vec());
            let charset = match arr.get(&Key::String(b"charset".to_vec())) {
                Some(Value::String(s)) => Some(s.clone()),
                _ => None,
            };
            let length = match arr.get(&Key::String(b"length".to_vec())) {
                Some(Value::Array(larr)) => {
                    let kind = match larr
                        .get(&Key::String(b"type".to_vec()))
                        .map(Value::to_string_bytes)
                        .as_deref()
                    {
                        Some(b"byte") => FieldLengthKind::Byte,
                        _ => FieldLengthKind::Char,
                    };
                    let len = larr
                        .get(&Key::String(b"length".to_vec()))
                        .map(Value::to_int)
                        .unwrap_or(0);
                    Some(FieldLength { kind, length: len })
                }
                _ => None,
            };
            strip_input.push((
                name.clone(),
                StripField {
                    value: value.clone(),
                    charset: charset.clone(),
                    length: length.clone(),
                    ascii: None,
                },
            ));
            fields.push((
                name,
                ProcessedField {
                    value,
                    format: fmt,
                    charset,
                    length,
                },
            ));
        }

        let converted = match self.strip_invalid_text(strip_input.clone()) {
            Ok(c) => c,
            Err(_) => return None,
        };

        let mut problem_fields = Vec::new();
        for ((name, orig), (_, conv)) in strip_input.iter().zip(converted.iter()) {
            if orig.value != conv.value {
                problem_fields.push(name.clone());
            }
        }
        if !problem_fields.is_empty() {
            if problem_fields.len() == 1 {
                self.last_error = format!(
                    "WordPress database error: Processing the value for the following field failed: {}. The supplied value may be too long or contains invalid data.",
                    problem_fields[0]
                )
                .into_bytes();
            } else {
                self.last_error = format!(
                    "WordPress database error: Processing the values for the following fields failed: {}. The supplied values may be too long or contain invalid data.",
                    problem_fields.join(", ")
                )
                .into_bytes();
            }
            return None;
        }

        Some(fields)
    }

    /// `wpdb::check_safe_collation( $query )`.
    pub fn check_safe_collation<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        query: &[u8],
    ) -> bool {
        if self.checking_collation {
            return true;
        }
        if is_non_reading_ddl(query) {
            return true;
        }
        if query.is_ascii() {
            return true;
        }
        let Some(table_bytes) = Self::get_table_from_query(query) else {
            return false;
        };
        let table = String::from_utf8_lossy(&table_bytes).into_owned();
        self.checking_collation = true;
        let collation = self.get_table_charset(ctx, transport, &table);
        self.checking_collation = false;

        match collation {
            CharsetResult::NoCharset => return true,
            CharsetResult::Charset(cs) if cs == b"latin1" => return true,
            CharsetResult::Error(_) => return false,
            CharsetResult::Charset(_) => {}
        }

        let tablekey = table.to_ascii_lowercase();
        let Some(cols) = self.col_meta.get(&tablekey) else {
            return false;
        };
        if cols.is_empty() {
            return false;
        }
        for col in cols.values() {
            let Some(coll) = &col.collation else {
                continue;
            };
            if coll.is_empty() {
                continue;
            }
            if !SAFE_COLLATIONS.contains(&coll.as_str()) {
                return false;
            }
        }
        true
    }

    /// `wpdb::strip_invalid_text_from_query( $query )`.
    pub fn strip_invalid_text_from_query<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        query: &[u8],
    ) -> Result<Vec<u8>, WpdbWpError> {
        if is_non_reading_ddl(query) {
            return Ok(query.to_vec());
        }
        let charset = if let Some(table_bytes) = Self::get_table_from_query(query) {
            let table = String::from_utf8_lossy(&table_bytes).into_owned();
            match self.get_table_charset(ctx, transport, &table) {
                CharsetResult::Error(e) => return Err(e),
                CharsetResult::Charset(cs) if cs == b"binary" => return Ok(query.to_vec()),
                CharsetResult::Charset(cs) => Some(cs),
                CharsetResult::NoCharset => None,
            }
        } else {
            self.charset.clone()
        };

        let fields = vec![(
            "0".to_string(),
            StripField {
                value: Value::String(query.to_vec()),
                charset,
                length: None,
                ascii: Some(false),
            },
        )];
        let stripped = self.strip_invalid_text(fields)?;
        Ok(stripped[0].1.value.to_string_bytes())
    }

    /// `wpdb::strip_invalid_text_for_column( $table, $column, $value )`.
    pub fn strip_invalid_text_for_column<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        table: &str,
        column: &str,
        value: Value,
    ) -> Result<Value, WpdbWpError> {
        if !matches!(value, Value::String(_)) {
            return Ok(value);
        }
        let charset = match self.get_col_charset(ctx, transport, table, column) {
            CharsetResult::NoCharset => return Ok(value),
            CharsetResult::Error(e) => return Err(e),
            CharsetResult::Charset(cs) if php_empty_bytes(&cs) => return Ok(value),
            CharsetResult::Charset(cs) => cs,
        };
        let length = match self.get_col_length(ctx, transport, table, column) {
            ColLengthResult::Length(l) => Some(l),
            ColLengthResult::NoLength => None,
            ColLengthResult::Error(_) => None,
        };
        let fields = vec![(
            column.to_string(),
            StripField {
                value,
                charset: Some(charset),
                length,
                ascii: None,
            },
        )];
        let stripped = self.strip_invalid_text(fields)?;
        Ok(stripped[0].1.value.clone())
    }

    /// `wpdb::get_var( $query = null, $x = 0, $y = 0 )`.
    pub fn get_var<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        query: Option<&[u8]>,
        x: usize,
        y: usize,
    ) -> Option<Vec<u8>> {
        let q_str = query.unwrap_or(b"");
        let mut fc = b"$db->get_var(\"".to_vec();
        fc.extend_from_slice(q_str);
        fc.extend_from_slice(format!("\", {x}, {y})").as_bytes());
        self.func_call = Some(fc);

        if let Some(q) = query
            && !php_empty_bytes(q)
        {
            if self.check_current_query && self.check_safe_collation(ctx, transport, q) {
                self.check_current_query = false;
            }
            self.query(ctx, transport, q);
        }

        let row = self.last_rows.get(y)?;
        let (_, val) = row.get(x)?;
        match val {
            Some(bytes) if !bytes.is_empty() => Some(bytes.clone()),
            _ => None,
        }
    }

    /// `wpdb::get_row( $query = null, $output = OBJECT, $y = 0 )`.
    pub fn get_row<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        query: Option<&[u8]>,
        output: &str,
        y: usize,
    ) -> Option<Value> {
        let q_str = query.unwrap_or(b"");
        let mut fc = b"$db->get_row(\"".to_vec();
        fc.extend_from_slice(q_str);
        fc.extend_from_slice(format!("\",{output},{y})").as_bytes());
        self.func_call = Some(fc);

        let q = query.filter(|b| !php_empty_bytes(b))?;
        if self.check_current_query && self.check_safe_collation(ctx, transport, q) {
            self.check_current_query = false;
        }
        self.query(ctx, transport, q);

        let row = self.last_rows.get(y)?;
        if output.eq_ignore_ascii_case("OBJECT") || output == "ARRAY_A" {
            Some(Value::Array(row_to_php_array(row)))
        } else if output == "ARRAY_N" {
            Some(Value::Array(row_to_numeric_array(row)))
        } else {
            self.print_error(b" $db->get_row(string query, output type, int offset) -- Output type must be one of: OBJECT, ARRAY_A, ARRAY_N");
            None
        }
    }

    /// `wpdb::get_col( $query = null, $x = 0 )`.
    pub fn get_col<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        query: Option<&[u8]>,
        x: usize,
    ) -> Vec<Option<Vec<u8>>> {
        if let Some(q) = query
            && !php_empty_bytes(q)
        {
            if self.check_current_query && self.check_safe_collation(ctx, transport, q) {
                self.check_current_query = false;
            }
            self.query(ctx, transport, q);
        }

        let mut out = Vec::with_capacity(self.last_rows.len());
        for i in 0..self.last_rows.len() {
            out.push(self.get_var(ctx, transport, None, x, i));
        }
        out
    }

    /// `wpdb::get_results( $query = null, $output = OBJECT )`.
    pub fn get_results<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        query: Option<&[u8]>,
        output: &str,
    ) -> Option<Value> {
        let q_str = query.unwrap_or(b"");
        let mut fc = b"$db->get_results(\"".to_vec();
        fc.extend_from_slice(q_str);
        fc.extend_from_slice(format!("\", {output})").as_bytes());
        self.func_call = Some(fc);

        let q = query.filter(|b| !php_empty_bytes(b))?;
        if self.check_current_query && self.check_safe_collation(ctx, transport, q) {
            self.check_current_query = false;
        }
        self.query(ctx, transport, q);

        if output == "OBJECT" || output.eq_ignore_ascii_case("OBJECT") {
            let mut out = PhpArray::new();
            for (i, row) in self.last_rows.iter().enumerate() {
                out.insert(Key::Int(i as i64), Value::Array(row_to_php_array(row)));
            }
            Some(Value::Array(out))
        } else if output == "OBJECT_K" {
            let mut out = PhpArray::new();
            for row in &self.last_rows {
                let key_bytes = row.first().and_then(|(_, v)| v.clone()).unwrap_or_default();
                let key = Key::from_bytes(key_bytes);
                if out.get(&key).is_none() {
                    out.insert(key, Value::Array(row_to_php_array(row)));
                }
            }
            Some(Value::Array(out))
        } else if output == "ARRAY_A" {
            let mut out = PhpArray::new();
            for (i, row) in self.last_rows.iter().enumerate() {
                out.insert(Key::Int(i as i64), Value::Array(row_to_php_array(row)));
            }
            Some(Value::Array(out))
        } else if output == "ARRAY_N" {
            let mut out = PhpArray::new();
            for (i, row) in self.last_rows.iter().enumerate() {
                out.insert(Key::Int(i as i64), Value::Array(row_to_numeric_array(row)));
            }
            Some(Value::Array(out))
        } else {
            None
        }
    }

    /// `wpdb::insert( $table, $data, $format = null )`.
    pub fn insert<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        table: &str,
        data: &Value,
        format: &Value,
    ) -> QueryResult {
        self.insert_replace_helper(ctx, transport, table, data, format, "INSERT")
    }

    /// `wpdb::replace( $table, $data, $format = null )`.
    pub fn replace<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        table: &str,
        data: &Value,
        format: &Value,
    ) -> QueryResult {
        self.insert_replace_helper(ctx, transport, table, data, format, "REPLACE")
    }

    /// `wpdb::_insert_replace_helper( $table, $data, $format = null, $type = 'INSERT' )`.
    pub fn insert_replace_helper<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        table: &str,
        data: &Value,
        format: &Value,
        kind: &str,
    ) -> QueryResult {
        self.insert_id = 0;
        let upper = kind.to_ascii_uppercase();
        if upper != "INSERT" && upper != "REPLACE" {
            return QueryResult::Bool(false);
        }
        let Value::Array(data_arr) = data else {
            return QueryResult::Bool(false);
        };
        let Some(processed) = self.process_fields(ctx, transport, table, data_arr, format) else {
            return QueryResult::Bool(false);
        };

        let table_esc = escape_sql_ident(table);
        let mut field_names = Vec::with_capacity(processed.len());
        let mut formats = Vec::with_capacity(processed.len());
        let mut values = PhpArray::new();
        let mut vi = 0i64;
        for (field, pf) in &processed {
            field_names.push(escape_sql_ident(field));
            if matches!(pf.value, Value::Null) {
                formats.push(b"NULL".to_vec());
            } else {
                formats.push(sanitize_wpdb_format(&pf.format).to_vec());
                values.insert(Key::Int(vi), pf.value.clone());
                vi += 1;
            }
        }

        let fields_sql = format!("`{}`", field_names.join("`, `"));
        let mut fmts_sql = Vec::new();
        for (idx, f) in formats.iter().enumerate() {
            if idx > 0 {
                fmts_sql.extend_from_slice(b", ");
            }
            fmts_sql.extend_from_slice(f);
        }

        let mut sql = format!("{kind} INTO `{table_esc}` ({fields_sql}) VALUES (").into_bytes();
        sql.extend_from_slice(&fmts_sql);
        sql.push(b')');

        self.check_current_query = false;
        let ph = self.placeholder_escape(ctx);
        let prepared = wpdb_prepare::prepare(ctx, Some(&sql), &[Value::Array(values)], &ph)
            .ok()
            .flatten()
            .unwrap_or_default();
        self.query(ctx, transport, &prepared)
    }

    /// `wpdb::update( $table, $data, $where, $format = null, $where_format = null )`.
    #[allow(clippy::too_many_arguments)]
    pub fn update<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        table: &str,
        data: &Value,
        where_clause: &Value,
        format: &Value,
        where_format: &Value,
    ) -> QueryResult {
        let (Value::Array(data_arr), Value::Array(where_arr)) = (data, where_clause) else {
            return QueryResult::Bool(false);
        };
        let Some(data_proc) = self.process_fields(ctx, transport, table, data_arr, format) else {
            return QueryResult::Bool(false);
        };
        let Some(where_proc) = self.process_fields(ctx, transport, table, where_arr, where_format)
        else {
            return QueryResult::Bool(false);
        };

        let table_esc = escape_sql_ident(table);
        let mut fields_parts: Vec<Vec<u8>> = Vec::with_capacity(data_proc.len());
        let mut cond_parts: Vec<Vec<u8>> = Vec::with_capacity(where_proc.len());
        let mut values = PhpArray::new();
        let mut vi = 0i64;

        for (field, pf) in &data_proc {
            let field_esc = escape_sql_ident(field);
            if matches!(pf.value, Value::Null) {
                fields_parts.push(format!("`{field_esc}` = NULL").into_bytes());
            } else {
                let mut part = format!("`{field_esc}` = ").into_bytes();
                part.extend_from_slice(sanitize_wpdb_format(&pf.format));
                fields_parts.push(part);
                values.insert(Key::Int(vi), pf.value.clone());
                vi += 1;
            }
        }
        for (field, pf) in &where_proc {
            let field_esc = escape_sql_ident(field);
            if matches!(pf.value, Value::Null) {
                cond_parts.push(format!("`{field_esc}` IS NULL").into_bytes());
            } else {
                let mut part = format!("`{field_esc}` = ").into_bytes();
                part.extend_from_slice(sanitize_wpdb_format(&pf.format));
                cond_parts.push(part);
                values.insert(Key::Int(vi), pf.value.clone());
                vi += 1;
            }
        }

        let mut sql = format!("UPDATE `{table_esc}` SET ").into_bytes();
        for (i, p) in fields_parts.iter().enumerate() {
            if i > 0 {
                sql.extend_from_slice(b", ");
            }
            sql.extend_from_slice(p);
        }
        sql.extend_from_slice(b" WHERE ");
        for (i, p) in cond_parts.iter().enumerate() {
            if i > 0 {
                sql.extend_from_slice(b" AND ");
            }
            sql.extend_from_slice(p);
        }

        self.check_current_query = false;
        let ph = self.placeholder_escape(ctx);
        let prepared = wpdb_prepare::prepare(ctx, Some(&sql), &[Value::Array(values)], &ph)
            .ok()
            .flatten()
            .unwrap_or_default();
        self.query(ctx, transport, &prepared)
    }

    /// `wpdb::delete( $table, $where, $where_format = null )`.
    pub fn delete<C: HookContext>(
        &mut self,
        ctx: &mut C,
        transport: &mut dyn WpdbTransport,
        table: &str,
        where_clause: &Value,
        where_format: &Value,
    ) -> QueryResult {
        let Value::Array(where_arr) = where_clause else {
            return QueryResult::Bool(false);
        };
        let Some(where_proc) = self.process_fields(ctx, transport, table, where_arr, where_format)
        else {
            return QueryResult::Bool(false);
        };

        let table_esc = escape_sql_ident(table);
        let mut cond_parts: Vec<Vec<u8>> = Vec::with_capacity(where_proc.len());
        let mut values = PhpArray::new();
        let mut vi = 0i64;
        for (field, pf) in &where_proc {
            let field_esc = escape_sql_ident(field);
            if matches!(pf.value, Value::Null) {
                cond_parts.push(format!("`{field_esc}` IS NULL").into_bytes());
            } else {
                let mut part = format!("`{field_esc}` = ").into_bytes();
                part.extend_from_slice(sanitize_wpdb_format(&pf.format));
                cond_parts.push(part);
                values.insert(Key::Int(vi), pf.value.clone());
                vi += 1;
            }
        }

        let mut sql = format!("DELETE FROM `{table_esc}` WHERE ").into_bytes();
        for (i, p) in cond_parts.iter().enumerate() {
            if i > 0 {
                sql.extend_from_slice(b" AND ");
            }
            sql.extend_from_slice(p);
        }

        self.check_current_query = false;
        let ph = self.placeholder_escape(ctx);
        let prepared = wpdb_prepare::prepare(ctx, Some(&sql), &[Value::Array(values)], &ph)
            .ok()
            .flatten()
            .unwrap_or_default();
        self.query(ctx, transport, &prepared)
    }

    /// `wpdb::load_col_info()`.
    pub fn load_col_info(&mut self) {
        if self.loaded_col_info.is_some() {
            return;
        }
        if let Some(pending) = &self.pending_col_info {
            self.loaded_col_info = Some(pending.clone());
        }
    }

    /// `wpdb::get_col_info( $info_type = 'name', $col_offset = -1 )`.
    pub fn get_col_info(&mut self, info_type: &str, col_offset: i64) -> ColInfoValue {
        self.load_col_info();
        let Some(cols) = &self.loaded_col_info else {
            return ColInfoValue::Null;
        };
        if cols.is_empty() {
            return ColInfoValue::Null;
        }
        if col_offset == -1 {
            let items = cols.iter().map(|c| col_info_prop(c, info_type)).collect();
            ColInfoValue::All(items)
        } else if col_offset >= 0 && (col_offset as usize) < cols.len() {
            ColInfoValue::Single(col_info_prop(&cols[col_offset as usize], info_type))
        } else {
            ColInfoValue::Null
        }
    }
}

fn escape_sql_ident(ident: &str) -> String {
    ident.replace('`', "``")
}

fn sanitize_wpdb_format(fmt: &[u8]) -> &'static [u8] {
    match fmt {
        b"%d" => b"%d",
        b"%f" => b"%f",
        _ => b"%s",
    }
}
