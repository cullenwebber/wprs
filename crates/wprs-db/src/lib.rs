#![forbid(unsafe_code)]

pub mod date;
pub mod dialect;
pub mod helpers;
mod params;
#[cfg(feature = "postgres")]
mod postgres_backend;
#[path = "admin_includes/schema.rs"]
pub mod schema;
pub mod schema_dialect;
#[path = "wpdb/session.rs"]
pub mod session;
#[cfg(feature = "sqlite")]
mod sqlite_backend;
pub mod upgrade;

pub use dialect::DatabaseDriver;
#[cfg(feature = "mysql")]
use mysql::{OptsBuilder, Pool, PoolConstraints, PoolOpts, PooledConn, prelude::Queryable};
use params::{DbParam, QueryOutcome};
#[cfg(feature = "postgres")]
use postgres_backend::{PostgresPool, PostgresPooledConn, build_pg_config};
use serde::{Deserialize, Serialize};
#[cfg(feature = "sqlite")]
use sqlite_backend::{SqlitePool, SqlitePooledConn};
use std::{
    collections::HashMap,
    error::Error,
    fmt,
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
#[cfg(feature = "mysql")]
use url::Url;

/// Re-ping a clean pooled connection only after it has been idle this many seconds.
#[cfg(feature = "mysql")]
const IDLE_PING_SECS: u64 = 30;
/// Prepared statement cache capacity per pooled MySQL connection (mysql default is 32).
#[cfg(feature = "mysql")]
const STMT_CACHE_SIZE: usize = 256;

fn monotonic_secs() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs()
}

pub use date::WpDateTime;
pub type OptionRows = Vec<(Vec<u8>, Vec<u8>)>;
pub use session::{compatible_sql_modes, determine_charset};

/// Callback invoked whenever a mutating SQL statement executes through
/// [`Connection`], enabling process-wide caches to invalidate affected groups.
pub type WriteObserver = Arc<dyn Fn(&str) + Send + Sync>;

fn leading_sql_keyword(sql: &str) -> &str {
    let mut rest = sql.trim_start();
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

fn contains_ascii_icase(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn sql_may_write(sql: &str) -> bool {
    let kw = leading_sql_keyword(sql);
    !(kw.eq_ignore_ascii_case("SELECT")
        || kw.eq_ignore_ascii_case("SHOW")
        || kw.eq_ignore_ascii_case("DESCRIBE")
        || kw.eq_ignore_ascii_case("DESC")
        || kw.eq_ignore_ascii_case("EXPLAIN")
        || kw.eq_ignore_ascii_case("SET")
        || kw.eq_ignore_ascii_case("USE"))
}

fn sql_may_dirty_session(sql: &str) -> bool {
    let kw = leading_sql_keyword(sql);
    if kw.eq_ignore_ascii_case("SET")
        || kw.eq_ignore_ascii_case("USE")
        || kw.eq_ignore_ascii_case("START")
        || kw.eq_ignore_ascii_case("BEGIN")
        || kw.eq_ignore_ascii_case("COMMIT")
        || kw.eq_ignore_ascii_case("ROLLBACK")
        || kw.eq_ignore_ascii_case("LOCK")
        || kw.eq_ignore_ascii_case("UNLOCK")
        || kw.eq_ignore_ascii_case("PREPARE")
        || kw.eq_ignore_ascii_case("DEALLOCATE")
        || kw.eq_ignore_ascii_case("SAVEPOINT")
        || kw.eq_ignore_ascii_case("XA")
        || kw.eq_ignore_ascii_case("FLUSH")
        || kw.eq_ignore_ascii_case("RESET")
    {
        return true;
    }
    sql.contains(":=")
        || contains_ascii_icase(sql, "temporary")
        || contains_ascii_icase(sql, "get_lock")
        || contains_ascii_icase(sql, "release_lock")
}

/// A checked-out pooled MySQL connection with optional per-request SQL
/// counting and statement logging (zero-allocation when logging is off).
///
/// Connections obtained via [`Database::lazy_connection`] defer checking out a
/// pooled MySQL socket until the first actual SQL statement runs, so requests
/// served completely from shared memory caches incur zero database pool locks.
type ConfiguredConns = Arc<RwLock<HashMap<u32, Arc<AtomicU64>>>>;

#[derive(Clone)]
enum BackendPool {
    #[cfg(feature = "mysql")]
    MySql(Pool),
    #[cfg(feature = "sqlite")]
    Sqlite(SqlitePool),
    #[cfg(feature = "postgres")]
    Postgres(PostgresPool),
    #[cfg(not(any(feature = "mysql", feature = "sqlite", feature = "postgres")))]
    #[allow(dead_code)]
    None,
}

enum BackendConn {
    #[cfg(feature = "mysql")]
    MySql(PooledConn),
    #[cfg(feature = "sqlite")]
    Sqlite(SqlitePooledConn),
    #[cfg(feature = "postgres")]
    Postgres(Box<PostgresPooledConn>),
    #[cfg(not(any(feature = "mysql", feature = "sqlite", feature = "postgres")))]
    #[allow(dead_code)]
    None,
}

type RowsWithColumns = (Vec<String>, Vec<Vec<Option<Vec<u8>>>>);

pub struct Connection {
    driver: DatabaseDriver,
    inner: Option<BackendConn>,
    conn_id: u32,
    lazy_db: Option<Database>,
    #[allow(dead_code)]
    configured_connections: ConfiguredConns,
    last_active: Option<Arc<AtomicU64>>,
    write_observer: Option<WriteObserver>,
    dirty_session: bool,
    query_count: usize,
    record_queries: bool,
    queries: Vec<String>,
    last_found_rows: u64,
    last_insert_id_cache: u64,
    last_affected_rows: u64,
}

impl Drop for Connection {
    fn drop(&mut self) {
        if self.dirty_session {
            if let Some(inner) = self.inner.as_mut() {
                match inner {
                    #[cfg(feature = "mysql")]
                    BackendConn::MySql(conn) => {
                        conn.reset_connection(true);
                        if let Ok(mut map) = self.configured_connections.write() {
                            map.remove(&self.conn_id);
                        }
                    }
                    #[cfg(feature = "postgres")]
                    BackendConn::Postgres(conn) => conn.mark_dirty(),
                    #[cfg(feature = "sqlite")]
                    BackendConn::Sqlite(conn) => conn.mark_dirty(),
                    #[cfg(not(any(feature = "mysql", feature = "sqlite", feature = "postgres")))]
                    BackendConn::None => {}
                }
            }
        } else if let Some(last_active) = &self.last_active {
            last_active.store(monotonic_secs(), Ordering::Relaxed);
        }
    }
}

impl Connection {
    #[cfg(feature = "mysql")]
    fn new_mysql(
        inner: PooledConn,
        configured_connections: ConfiguredConns,
        last_active: Option<Arc<AtomicU64>>,
        write_observer: Option<WriteObserver>,
    ) -> Self {
        let conn_id = inner.as_ref().connection_id();
        Self {
            driver: DatabaseDriver::MySql,
            inner: Some(BackendConn::MySql(inner)),
            conn_id,
            lazy_db: None,
            configured_connections,
            last_active,
            write_observer,
            dirty_session: false,
            query_count: 0,
            record_queries: false,
            queries: Vec::new(),
            last_found_rows: 0,
            last_insert_id_cache: 0,
            last_affected_rows: 0,
        }
    }

    #[cfg(feature = "sqlite")]
    fn new_sqlite(inner: SqlitePooledConn, write_observer: Option<WriteObserver>) -> Self {
        Self {
            driver: DatabaseDriver::Sqlite,
            inner: Some(BackendConn::Sqlite(inner)),
            conn_id: 0,
            lazy_db: None,
            configured_connections: Arc::new(RwLock::new(HashMap::new())),
            last_active: None,
            write_observer,
            dirty_session: false,
            query_count: 0,
            record_queries: false,
            queries: Vec::new(),
            last_found_rows: 0,
            last_insert_id_cache: 0,
            last_affected_rows: 0,
        }
    }

    #[cfg(feature = "postgres")]
    fn new_postgres(inner: PostgresPooledConn, write_observer: Option<WriteObserver>) -> Self {
        Self {
            driver: DatabaseDriver::Postgres,
            inner: Some(BackendConn::Postgres(Box::new(inner))),
            conn_id: 0,
            lazy_db: None,
            configured_connections: Arc::new(RwLock::new(HashMap::new())),
            last_active: None,
            write_observer,
            dirty_session: false,
            query_count: 0,
            record_queries: false,
            queries: Vec::new(),
            last_found_rows: 0,
            last_insert_id_cache: 0,
            last_affected_rows: 0,
        }
    }

    fn lazy(db: Database) -> Self {
        let driver = db.driver;
        let configured_connections = Arc::clone(&db.configured_connections);
        let write_observer = db.write_observer.clone();
        Self {
            driver,
            inner: None,
            conn_id: 0,
            lazy_db: Some(db),
            configured_connections,
            last_active: None,
            write_observer,
            dirty_session: false,
            query_count: 0,
            record_queries: false,
            queries: Vec::new(),
            last_found_rows: 0,
            last_insert_id_cache: 0,
            last_affected_rows: 0,
        }
    }

    pub fn driver(&self) -> DatabaseDriver {
        self.driver
    }

    fn ensure_backend(&mut self) -> Result<&mut BackendConn, DbError> {
        if self.inner.is_none() {
            let db = self.lazy_db.clone().ok_or(DbError::Connection)?;
            let mut connected = db.connection()?;
            self.inner = connected.inner.take();
            self.conn_id = connected.conn_id;
            self.last_active = connected.last_active.take();
            self.dirty_session = connected.dirty_session;
        }
        Ok(self.inner.as_mut().expect("connection initialized"))
    }

    #[cfg(feature = "mysql")]
    fn ensure_mysql(&mut self) -> mysql::Result<&mut PooledConn> {
        let backend = self.ensure_backend().map_err(|_| {
            mysql::Error::IoError(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                "Could not check out pooled database connection",
            ))
        })?;
        match backend {
            BackendConn::MySql(conn) => Ok(conn),
            #[allow(unreachable_patterns)]
            _ => Err(mysql::Error::IoError(std::io::Error::other(
                "not a MySQL connection",
            ))),
        }
    }

    /// Execute a translated query on SQLite or PostgreSQL, updating cached
    /// `last_found_rows`, `last_insert_id_cache`, `last_affected_rows`, stats,
    /// and write observer.
    #[allow(unused_variables)]
    fn run_non_mysql(
        &mut self,
        sql: &str,
        params: &[DbParam],
    ) -> Result<QueryOutcome, (u16, String)> {
        self.record(sql);
        let last_found = self.last_found_rows;
        let last_id = self.last_insert_id_cache;
        let backend = self
            .ensure_backend()
            .map_err(|_| (2006u16, "Could not connect to database".to_owned()))?;
        let res: Result<QueryOutcome, (u16, String)> = match backend {
            #[cfg(feature = "sqlite")]
            BackendConn::Sqlite(sq) => sq.execute_translated(sql, params, last_found, last_id),
            #[cfg(feature = "postgres")]
            BackendConn::Postgres(pg) => pg.execute_translated(sql, params, last_found, last_id),
            #[cfg(feature = "mysql")]
            BackendConn::MySql(_) => Err((2006, "unexpected MySQL backend".into())),
            #[cfg(not(any(feature = "mysql", feature = "sqlite", feature = "postgres")))]
            BackendConn::None => Err((2006, "no database backend compiled in".into())),
        };
        match &res {
            Ok(out) => {
                if let Some(fr) = out.found_rows {
                    self.last_found_rows = fr;
                }
                if out.insert_id > 0 {
                    self.last_insert_id_cache = out.insert_id;
                }
                self.last_affected_rows = out.affected;
            }
            Err(_) => {
                self.dirty_session = true;
            }
        }
        if let Some(observer) = &self.write_observer
            && sql_may_write(sql)
        {
            observer(sql);
        }
        res
    }

    /// Execute a raw DDL statement (already translated for the target backend).
    fn exec_ddl_raw(&mut self, sql: &str) -> Result<(), DbError> {
        self.record(sql);
        let backend = self.ensure_backend()?;
        let res: Result<(), ()> = match backend {
            #[cfg(feature = "mysql")]
            BackendConn::MySql(conn) => conn.query_drop(sql).map_err(|_| ()),
            #[cfg(feature = "sqlite")]
            BackendConn::Sqlite(sq) => sq.exec_raw_ddl(sql).map_err(|_| ()),
            #[cfg(feature = "postgres")]
            BackendConn::Postgres(pg) => pg.exec_raw_ddl(sql).map_err(|_| ()),
            #[cfg(not(any(feature = "mysql", feature = "sqlite", feature = "postgres")))]
            BackendConn::None => Err(()),
        };
        if res.is_err() {
            self.dirty_session = true;
            return Err(DbError::Query("Could not execute DDL statement"));
        }
        if let Some(observer) = &self.write_observer
            && sql_may_write(sql)
        {
            observer(sql);
        }
        Ok(())
    }

    /// Returns true if this connection has executed session-mutating SQL
    /// (transactions, temporary tables, `SET`, locks, or errors).
    pub fn is_dirty_session(&self) -> bool {
        self.dirty_session
    }

    pub fn set_record_queries(&mut self, enabled: bool) {
        self.record_queries = enabled;
    }

    pub fn reset_query_stats(&mut self) {
        self.query_count = 0;
        self.queries.clear();
    }

    pub fn query_count(&self) -> usize {
        self.query_count
    }

    pub fn queries(&self) -> &[String] {
        &self.queries
    }

    fn record(&mut self, sql: &str) {
        self.query_count += 1;
        if self.record_queries {
            self.queries.push(sql.to_owned());
        }
        if !self.dirty_session && sql_may_dirty_session(sql) {
            self.dirty_session = true;
        }
    }

    #[cfg(feature = "mysql")]
    fn finish_sql<T>(&mut self, sql: &str, result: mysql::Result<T>) -> mysql::Result<T> {
        if result.is_err() {
            self.dirty_session = true;
        }
        if let Some(observer) = &self.write_observer
            && sql_may_write(sql)
        {
            observer(sql);
        }
        result
    }

    #[cfg(feature = "mysql")]
    fn mysql_query<T, Q>(&mut self, query: Q) -> mysql::Result<Vec<T>>
    where
        Q: AsRef<str>,
        T: mysql::prelude::FromRow,
    {
        let sql = query.as_ref();
        self.record(sql);
        let result = self.ensure_mysql().and_then(|conn| conn.query(sql));
        self.finish_sql(sql, result)
    }

    #[cfg(feature = "mysql")]
    fn mysql_query_first<T, Q>(&mut self, query: Q) -> mysql::Result<Option<T>>
    where
        Q: AsRef<str>,
        T: mysql::prelude::FromRow,
    {
        let sql = query.as_ref();
        self.record(sql);
        let result = self.ensure_mysql().and_then(|conn| conn.query_first(sql));
        self.finish_sql(sql, result)
    }

    #[cfg(feature = "mysql")]
    fn mysql_query_drop<Q>(&mut self, query: Q) -> mysql::Result<()>
    where
        Q: AsRef<str>,
    {
        let sql = query.as_ref();
        self.record(sql);
        let result = self.ensure_mysql().and_then(|conn| conn.query_drop(sql));
        self.finish_sql(sql, result)
    }

    #[cfg(feature = "mysql")]
    fn mysql_exec<T, Q, P>(&mut self, query: Q, params: P) -> mysql::Result<Vec<T>>
    where
        Q: AsRef<str>,
        P: Into<mysql::Params>,
        T: mysql::prelude::FromRow,
    {
        let sql = query.as_ref();
        self.record(sql);
        let result = self.ensure_mysql().and_then(|conn| conn.exec(sql, params));
        self.finish_sql(sql, result)
    }

    #[cfg(feature = "mysql")]
    fn mysql_exec_first<T, Q, P>(&mut self, query: Q, params: P) -> mysql::Result<Option<T>>
    where
        Q: AsRef<str>,
        P: Into<mysql::Params>,
        T: mysql::prelude::FromRow,
    {
        let sql = query.as_ref();
        self.record(sql);
        let result = self
            .ensure_mysql()
            .and_then(|conn| conn.exec_first(sql, params));
        self.finish_sql(sql, result)
    }

    #[cfg(feature = "mysql")]
    fn mysql_exec_drop<Q, P>(&mut self, query: Q, params: P) -> mysql::Result<()>
    where
        Q: AsRef<str>,
        P: Into<mysql::Params>,
    {
        let sql = query.as_ref();
        self.record(sql);
        let result = self
            .ensure_mysql()
            .and_then(|conn| conn.exec_drop(sql, params));
        self.finish_sql(sql, result)
    }

    #[cfg(feature = "mysql")]
    fn mysql_exec_batch<Q, P, I>(&mut self, query: Q, params: I) -> mysql::Result<()>
    where
        Q: AsRef<str>,
        P: Into<mysql::Params>,
        I: IntoIterator<Item = P>,
    {
        let sql = query.as_ref();
        self.record(sql);
        let result = self
            .ensure_mysql()
            .and_then(|conn| conn.exec_batch(sql, params));
        self.finish_sql(sql, result)
    }

    /// Execute a statement with no result set on any backend (MySQL, SQLite, PostgreSQL).
    fn exec_drop_any(&mut self, sql: &str, params: &[DbParam]) -> Result<(), DbError> {
        match self.driver {
            DatabaseDriver::MySql => {
                #[cfg(feature = "mysql")]
                {
                    if params.is_empty() {
                        self.mysql_query_drop(sql)
                            .map_err(|_| DbError::Query("Database statement failed"))
                    } else {
                        self.mysql_exec_drop(sql, db_params_to_mysql(params))
                            .map_err(|_| DbError::Query("Database statement failed"))
                    }
                }
                #[cfg(not(feature = "mysql"))]
                {
                    let _ = (sql, params);
                    Err(DbError::Configuration(
                        "MySQL support was not compiled into this binary (enable feature `mysql`)",
                    ))
                }
            }
            DatabaseDriver::Sqlite | DatabaseDriver::Postgres => self
                .run_non_mysql(sql, params)
                .map(|_| ())
                .map_err(|_| DbError::Query("Database statement failed")),
        }
    }

    /// Execute a query and return all rows as `Vec<Vec<Option<Vec<u8>>>>` on any backend.
    fn exec_rows_any(&mut self, sql: &str, params: &[DbParam]) -> Result<RowsWithColumns, DbError> {
        match self.driver {
            DatabaseDriver::MySql => {
                #[cfg(feature = "mysql")]
                {
                    let rows: Vec<mysql::Row> = if params.is_empty() {
                        self.mysql_query(sql)
                    } else {
                        self.mysql_exec(sql, db_params_to_mysql(params))
                    }
                    .map_err(|_| DbError::Query("Database query failed"))?;
                    let columns: Vec<String> = rows
                        .first()
                        .map(|r| {
                            r.columns_ref()
                                .iter()
                                .map(|c| c.name_str().into_owned())
                                .collect()
                        })
                        .unwrap_or_default();
                    let mut out_rows = Vec::with_capacity(rows.len());
                    for row in rows {
                        let vals = row
                            .unwrap()
                            .into_iter()
                            .map(text_value)
                            .collect::<Result<Vec<_>, _>>()?;
                        out_rows.push(vals);
                    }
                    Ok((columns, out_rows))
                }
                #[cfg(not(feature = "mysql"))]
                {
                    let _ = (sql, params);
                    Err(DbError::Configuration(
                        "MySQL support was not compiled into this binary (enable feature `mysql`)",
                    ))
                }
            }
            DatabaseDriver::Sqlite | DatabaseDriver::Postgres => {
                let out = self
                    .run_non_mysql(sql, params)
                    .map_err(|_| DbError::Query("Database query failed"))?;
                Ok((out.columns, out.rows))
            }
        }
    }

    /// Execute a query and return the first column of the first row as `Option<Vec<u8>>`.
    fn exec_first_bytes_any(
        &mut self,
        sql: &str,
        params: &[DbParam],
    ) -> Result<Option<Vec<u8>>, DbError> {
        match self.driver {
            DatabaseDriver::MySql => {
                #[cfg(feature = "mysql")]
                {
                    let row: Option<mysql::Row> = if params.is_empty() {
                        self.mysql_query_first(sql)
                    } else {
                        self.mysql_exec_first(sql, db_params_to_mysql(params))
                    }
                    .map_err(|_| DbError::Query("Database query failed"))?;
                    match row {
                        Some(mut r) => Ok(r
                            .take::<mysql::Value, _>(0)
                            .map(text_value)
                            .transpose()?
                            .flatten()),
                        None => Ok(None),
                    }
                }
                #[cfg(not(feature = "mysql"))]
                {
                    let _ = (sql, params);
                    Err(DbError::Configuration(
                        "MySQL support was not compiled into this binary (enable feature `mysql`)",
                    ))
                }
            }
            DatabaseDriver::Sqlite | DatabaseDriver::Postgres => {
                let out = self
                    .run_non_mysql(sql, params)
                    .map_err(|_| DbError::Query("Database query failed"))?;
                Ok(out
                    .rows
                    .into_iter()
                    .next()
                    .and_then(|mut r| if r.is_empty() { None } else { r.swap_remove(0) }))
            }
        }
    }

    pub fn last_insert_id(&self) -> u64 {
        match &self.inner {
            #[cfg(feature = "mysql")]
            Some(BackendConn::MySql(c)) => c.last_insert_id(),
            _ => self.last_insert_id_cache,
        }
    }

    fn affected_rows(&self) -> u64 {
        match &self.inner {
            #[cfg(feature = "mysql")]
            Some(BackendConn::MySql(c)) => c.affected_rows(),
            _ => self.last_affected_rows,
        }
    }
}

#[cfg(feature = "mysql")]
fn db_params_to_mysql(params: &[DbParam]) -> mysql::Params {
    mysql::Params::Positional(
        params
            .iter()
            .map(|p| match p {
                DbParam::Null => mysql::Value::NULL,
                DbParam::Int(n) => mysql::Value::Int(*n),
                DbParam::Bytes(b) => mysql::Value::Bytes(b.clone()),
                DbParam::Text(s) => mysql::Value::Bytes(s.as_bytes().to_vec()),
            })
            .collect(),
    )
}

/// Pinned wp-includes/version.php::$wp_db_version; no legacy schema upgrades.
pub const DB_VERSION: &str = "64486";
/// SPEC §5.1 marker for databases initialized for the Rust stored-value format.
pub const WPRS_DB_VERSION: &str = "1";

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatabaseConfig {
    /// Database engine: `mysql` (default), `sqlite`, or `postgres`.
    /// Auto-detected from `url` scheme or `path` when omitted.
    #[serde(default)]
    pub driver: Option<DatabaseDriver>,
    /// Connection URL (e.g. `postgresql://user:pass@ep-xxx.neon.tech/neondb?sslmode=require`,
    /// `sqlite:///var/lib/wprs/site.db`, or `mysql://user:pass@host:3306/db`).
    #[serde(default)]
    pub url: Option<String>,
    /// SQLite database file path or `:memory:` (implies `driver = "sqlite"` when set).
    #[serde(default)]
    pub path: Option<String>,
    /// PostgreSQL TLS mode (`disable`, `prefer`, `require`). Defaults to `require` for
    /// managed cloud hosts (Neon, Supabase, RDS) and `prefer` otherwise.
    #[serde(default)]
    pub ssl_mode: Option<String>,
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub socket: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_charset")]
    pub charset: String,
    #[serde(default)]
    pub collate: String,
    #[serde(default = "default_prefix")]
    pub prefix: String,
    #[serde(default = "default_pool_max")]
    pub pool_max: usize,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
}

fn default_host() -> String {
    "localhost".into()
}
fn default_port() -> u16 {
    3306
}
fn default_charset() -> String {
    "utf8mb4".into()
}
fn default_prefix() -> String {
    "wp_".into()
}
fn default_pool_max() -> usize {
    32
}
fn default_timeout() -> u64 {
    10
}

impl fmt::Debug for DatabaseConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DatabaseConfig")
            .field("driver", &self.resolved_driver().ok())
            .field("connection", &"[redacted]")
            .field("prefix", &self.prefix)
            .field("charset", &self.charset)
            .field("collate", &self.collate)
            .field("pool_max", &self.pool_max)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum DbError {
    Configuration(&'static str),
    Connection,
    Query(&'static str),
    UnsupportedServer,
    MissingMarker,
    MarkerVersion,
    SchemaVersion,
    NonemptyInstall,
    InstallBusy,
}

impl fmt::Display for DbError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Configuration(message) => message,
            Self::NonemptyInstall => "Fresh schema creation requires an empty database; existing tables or views will not be changed",
            Self::InstallBusy => "Another schema installer holds the database lock",
            Self::Connection => "Could not connect to the configured database",
            Self::Query(operation) => operation,
            Self::UnsupportedServer => "Requires MySQL 8.0+, MariaDB 10.6+, SQLite 3, or PostgreSQL 14+",
            Self::MissingMarker => "Database has no wprs_db_version marker. Databases made by PHP WordPress are not supported. Create a fresh WPRS database",
            Self::MarkerVersion => "Unsupported wprs_db_version; no migration is available",
            Self::SchemaVersion => "Database db_version does not match the pinned WordPress schema; legacy upgrades are not supported",
        })
    }
}
impl Error for DbError {}

impl DatabaseConfig {
    /// Resolve the active database driver from explicit `driver`, `url` scheme,
    /// `path`, or default (`MySql`).
    pub fn resolved_driver(&self) -> Result<DatabaseDriver, DbError> {
        if let Some(driver) = self.driver {
            return Ok(driver);
        }
        if let Some(url) = self.url.as_deref().filter(|u| !u.is_empty()) {
            let lower = url.to_ascii_lowercase();
            if lower.starts_with("postgres://") || lower.starts_with("postgresql://") {
                return Ok(DatabaseDriver::Postgres);
            }
            if lower.starts_with("sqlite://") || lower.starts_with("sqlite:") {
                return Ok(DatabaseDriver::Sqlite);
            }
            if lower.starts_with("mysql://") || lower.starts_with("mariadb://") {
                return Ok(DatabaseDriver::MySql);
            }
            return Err(DbError::Configuration(
                "Unrecognized database URL scheme; expected mysql://, postgres://, postgresql://, or sqlite://",
            ));
        }
        if self.path.as_deref().is_some_and(|p| !p.is_empty()) {
            return Ok(DatabaseDriver::Sqlite);
        }
        Ok(DatabaseDriver::MySql)
    }

    /// Resolve the SQLite database path (from `path` or `url`).
    pub fn sqlite_path(&self) -> Result<String, DbError> {
        if let Some(p) = self.path.as_deref().filter(|p| !p.is_empty()) {
            return Ok(p.to_owned());
        }
        if let Some(u) = self.url.as_deref().filter(|u| !u.is_empty()) {
            let stripped = u
                .strip_prefix("sqlite://")
                .or_else(|| u.strip_prefix("sqlite:"))
                .unwrap_or(u);
            if !stripped.is_empty() {
                return Ok(stripped.to_owned());
            }
        }
        Err(DbError::Configuration(
            "SQLite database path (or sqlite:// url) must be configured",
        ))
    }

    /// Build a minimal SQLite config (handy for tests and local dev).
    pub fn sqlite(path: impl Into<String>) -> Self {
        Self {
            driver: Some(DatabaseDriver::Sqlite),
            url: None,
            path: Some(path.into()),
            ssl_mode: None,
            host: default_host(),
            port: default_port(),
            socket: None,
            name: String::new(),
            user: String::new(),
            password: String::new(),
            charset: default_charset(),
            collate: String::new(),
            prefix: default_prefix(),
            pool_max: default_pool_max(),
            timeout_seconds: default_timeout(),
        }
    }

    /// Build a PostgreSQL config from a connection URL (such as Neon / Vercel Postgres).
    pub fn postgres_url(url: impl Into<String>) -> Self {
        Self {
            driver: Some(DatabaseDriver::Postgres),
            url: Some(url.into()),
            path: None,
            ssl_mode: None,
            host: default_host(),
            port: 5432,
            socket: None,
            name: String::new(),
            user: String::new(),
            password: String::new(),
            charset: default_charset(),
            collate: String::new(),
            prefix: default_prefix(),
            pool_max: default_pool_max(),
            timeout_seconds: default_timeout(),
        }
    }

    /// Validation follows wp-includes/class-wpdb.php::set_prefix. Charset names
    /// are SQL identifiers, and SPEC §5.2 requires utf8mb4 throughout.
    #[allow(unreachable_code)]
    pub fn validate(&self) -> Result<(), DbError> {
        if !self
            .prefix
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err(DbError::Configuration(
                "Table prefix may contain only ASCII letters, digits and underscores",
            ));
        }
        if !matches!(self.charset.as_str(), "utf8" | "utf8mb4") {
            return Err(DbError::Configuration(
                "Database charset must be utf8mb4 (legacy utf8 is upgraded)",
            ));
        }
        if !self
            .collate
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err(DbError::Configuration(
                "Invalid database collation identifier",
            ));
        }
        if !(1..=256).contains(&self.pool_max) || !(1..=300).contains(&self.timeout_seconds) {
            return Err(DbError::Configuration(
                "Database pool_max must be 1..256 and timeout_seconds 1..300",
            ));
        }
        match self.resolved_driver()? {
            DatabaseDriver::Sqlite => {
                #[cfg(not(feature = "sqlite"))]
                return Err(DbError::Configuration(
                    "SQLite support was not compiled into this binary (enable feature `sqlite`)",
                ));
                #[cfg(feature = "sqlite")]
                {
                    let _ = self.sqlite_path()?;
                }
            }
            DatabaseDriver::Postgres => {
                #[cfg(feature = "postgres")]
                {
                    let _ = build_pg_config(
                        self.url.as_deref(),
                        &self.host,
                        if self.port == 3306 { 5432 } else { self.port },
                        &self.name,
                        &self.user,
                        &self.password,
                        self.ssl_mode.as_deref(),
                        Duration::from_secs(self.timeout_seconds),
                    )?;
                }
                #[cfg(not(feature = "postgres"))]
                return Err(DbError::Configuration(
                    "PostgreSQL support was not compiled into this binary (enable feature `postgres`)",
                ));
            }
            DatabaseDriver::MySql => {
                #[cfg(not(feature = "mysql"))]
                return Err(DbError::Configuration(
                    "MySQL support was not compiled into this binary (enable feature `mysql`)",
                ));
                #[cfg(feature = "mysql")]
                if let Some(raw_url) = self.url.as_deref().filter(|u| !u.is_empty()) {
                    let parsed = Url::parse(raw_url)
                        .map_err(|_| DbError::Configuration("Invalid MySQL connection URL"))?;
                    if parsed.host_str().is_none()
                        || parsed.path().trim_start_matches('/').is_empty()
                    {
                        return Err(DbError::Configuration(
                            "MySQL connection URL must include host and database name",
                        ));
                    }
                } else if self.name.is_empty()
                    || self.user.is_empty()
                    || self.host.is_empty()
                    || self.port == 0
                {
                    return Err(DbError::Configuration(
                        "Database name, user, host and port must be configured",
                    ));
                }
            }
        }
        Ok(())
    }

    #[cfg(feature = "mysql")]
    fn resolve_mysql_fields(&self) -> Result<(String, u16, String, String, String), DbError> {
        if let Some(raw_url) = self.url.as_deref().filter(|u| !u.is_empty()) {
            let parsed = Url::parse(raw_url)
                .map_err(|_| DbError::Configuration("Invalid MySQL connection URL"))?;
            let host = parsed
                .host_str()
                .ok_or(DbError::Configuration("MySQL URL missing host"))?
                .to_owned();
            let port = parsed.port().unwrap_or(3306);
            let name = parsed.path().trim_start_matches('/').to_owned();
            let user = parsed.username().to_owned();
            let password = parsed.password().unwrap_or("").to_owned();
            return Ok((host, port, name, user, password));
        }
        Ok((
            self.host.clone(),
            self.port,
            self.name.clone(),
            self.user.clone(),
            self.password.clone(),
        ))
    }
}

/// Outcome of [`Database::setup_probe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupProbe {
    ConnectFailed,
    SelectFailed,
    /// `SELECT $prefix` succeeded: the prefix is a value, not an identifier.
    PrefixParses,
    Ready,
}

/// Blocking pool shared by immutable boot state. Connections belong to individual
/// requests and never hold user/request globals between checkouts.
#[derive(Clone)]
pub struct Database {
    driver: DatabaseDriver,
    pool: BackendPool,
    base_prefix: String,
    prefix: String,
    charset: String,
    collate: String,
    #[allow(dead_code)]
    timeout: Duration,
    #[allow(dead_code)]
    configured_connections: ConfiguredConns,
    #[allow(dead_code)]
    cached_sql_mode: Arc<OnceLock<String>>,
    write_observer: Option<WriteObserver>,
}

#[derive(Debug, Serialize)]
pub struct SessionInfo {
    pub charset: String,
    pub connection_charset: String,
    pub results_charset: String,
    pub collate: String,
    pub sql_modes: Vec<String>,
    pub server_version: String,
}

#[derive(Debug, Serialize)]
pub struct PoolProbe {
    pub initial: SessionInfo,
    pub reused: SessionInfo,
    pub same_connection: bool,
    pub request_variable_cleared: bool,
    pub zero_date_roundtrip: bool,
}

impl Database {
    /// Active database engine (`MySql`, `Sqlite`, or `Postgres`).
    pub fn driver(&self) -> DatabaseDriver {
        self.driver
    }

    /// Boot adaptation of wp-includes/class-wpdb.php::db_connect and SPEC §5.1.
    /// This is read-only: never create, migrate or mark an existing database.
    pub fn connect(config: &DatabaseConfig) -> Result<Self, DbError> {
        let database = Self::open(config)?;
        let mut connection = database.connection()?;
        database.verify_schema(&mut connection)?;
        drop(connection);
        Ok(database)
    }

    /// setup-config.php's checks of submitted settings, as wpdb::db_connect()
    /// and wpdb::select() report them, then `SELECT $prefix`, which must not
    /// parse as a value. Uses one unpooled connection.
    pub fn setup_probe(config: &DatabaseConfig) -> SetupProbe {
        let Ok(driver) = config.resolved_driver() else {
            return SetupProbe::ConnectFailed;
        };
        if driver != DatabaseDriver::MySql {
            if !config
                .prefix
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
            {
                return SetupProbe::PrefixParses;
            }
            return match Self::open(config) {
                Ok(db) => match db.connection() {
                    Ok(mut conn) => {
                        match conn.exec_drop_any(&format!("SELECT {}", config.prefix), &[]) {
                            Ok(()) => SetupProbe::PrefixParses,
                            Err(_) => SetupProbe::Ready,
                        }
                    }
                    Err(_) => SetupProbe::ConnectFailed,
                },
                Err(_) => SetupProbe::ConnectFailed,
            };
        }
        #[cfg(not(feature = "mysql"))]
        {
            SetupProbe::ConnectFailed
        }
        #[cfg(feature = "mysql")]
        {
            let Ok((host, port, name, user, password)) = config.resolve_mysql_fields() else {
                return SetupProbe::ConnectFailed;
            };
            let timeout = Duration::from_secs(config.timeout_seconds);
            let options = OptsBuilder::new()
                .ip_or_hostname(Some(host))
                .tcp_port(port)
                .socket(config.socket.clone())
                .prefer_socket(config.socket.is_some())
                .user(Some(user))
                .pass(Some(password))
                .tcp_connect_timeout(Some(timeout))
                .read_timeout(Some(timeout))
                .write_timeout(Some(timeout));
            let Ok(mut connection) = mysql::Conn::new(options) else {
                return SetupProbe::ConnectFailed;
            };
            if name.is_empty()
                || connection
                    .query_drop(format!("USE `{}`", name.replace('`', "``")))
                    .is_err()
            {
                return SetupProbe::SelectFailed;
            }
            if !config
                .prefix
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
            {
                return SetupProbe::PrefixParses;
            }
            match connection.query_drop(format!("SELECT {}", config.prefix)) {
                Ok(()) => SetupProbe::PrefixParses,
                Err(_) => SetupProbe::Ready,
            }
        }
    }

    /// wp-admin/install.php setup mode: a connection to a database with no
    /// tables or views at all. Returns None for any other database, which
    /// startup keeps refusing through `connect` (SPEC §5.1).
    pub fn open_empty(config: &DatabaseConfig) -> Result<Option<Self>, DbError> {
        let database = Self::open(config)?;
        let mut connection = database.connection()?;
        let (_, tables) = connection
            .exec_rows_any("SHOW FULL TABLES", &[])
            .map_err(|_| DbError::Query("Could not inspect the database for setup"))?;
        drop(connection);
        Ok(tables.is_empty().then_some(database))
    }

    /// Installer-only connection. Normal runtime startup must use connect and
    /// its ownership/version gate; this function is deliberately private.
    #[allow(unreachable_code, unused_variables)]
    fn open(config: &DatabaseConfig) -> Result<Self, DbError> {
        config.validate()?;
        let driver = config.resolved_driver()?;
        let timeout = Duration::from_secs(config.timeout_seconds);
        let (charset, collate) = determine_charset(&config.charset, &config.collate);

        let pool = match driver {
            DatabaseDriver::MySql => {
                #[cfg(feature = "mysql")]
                {
                    let (host, port, name, user, password) = config.resolve_mysql_fields()?;
                    let constraints = PoolConstraints::new(0, config.pool_max)
                        .ok_or(DbError::Configuration("Invalid database pool bounds"))?;
                    let options = OptsBuilder::new()
                        .ip_or_hostname(Some(host))
                        .tcp_port(port)
                        .socket(config.socket.clone())
                        .prefer_socket(config.socket.is_some())
                        .db_name(Some(name))
                        .user(Some(user))
                        .pass(Some(password))
                        .tcp_connect_timeout(Some(timeout))
                        .read_timeout(Some(timeout))
                        .write_timeout(Some(timeout))
                        .tcp_nodelay(true)
                        .tcp_keepalive_time_ms(Some(60_000))
                        .stmt_cache_size(Some(STMT_CACHE_SIZE))
                        .pool_opts(
                            PoolOpts::default()
                                .with_constraints(constraints)
                                .with_reset_connection(false)
                                .with_check_health(false),
                        );
                    BackendPool::MySql(Pool::new(options).map_err(|_| DbError::Connection)?)
                }
                #[cfg(not(feature = "mysql"))]
                {
                    return Err(DbError::Configuration(
                        "MySQL support was not compiled into this binary (enable feature `mysql`)",
                    ));
                }
            }
            DatabaseDriver::Sqlite => {
                #[cfg(feature = "sqlite")]
                {
                    let path = config.sqlite_path()?;
                    BackendPool::Sqlite(SqlitePool::new(&path, config.pool_max, timeout)?)
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    return Err(DbError::Configuration(
                        "SQLite support was not compiled into this binary (enable feature `sqlite`)",
                    ));
                }
            }
            DatabaseDriver::Postgres => {
                #[cfg(feature = "postgres")]
                {
                    let (pg_cfg, ssl_mode) = build_pg_config(
                        config.url.as_deref(),
                        &config.host,
                        if config.port == 3306 {
                            5432
                        } else {
                            config.port
                        },
                        &config.name,
                        &config.user,
                        &config.password,
                        config.ssl_mode.as_deref(),
                        timeout,
                    )?;
                    BackendPool::Postgres(PostgresPool::new(
                        pg_cfg,
                        ssl_mode,
                        config.pool_max,
                        timeout,
                    )?)
                }
                #[cfg(not(feature = "postgres"))]
                {
                    return Err(DbError::Configuration(
                        "PostgreSQL support was not compiled into this binary (enable feature `postgres`)",
                    ));
                }
            }
        };

        let database = Self {
            driver,
            pool,
            base_prefix: config.prefix.clone(),
            prefix: config.prefix.clone(),
            charset,
            collate,
            timeout,
            configured_connections: Arc::new(RwLock::new(HashMap::new())),
            cached_sql_mode: Arc::new(OnceLock::new()),
            write_observer: None,
        };

        #[cfg(feature = "mysql")]
        if driver == DatabaseDriver::MySql {
            let mut connection = database.connection()?;
            let version: String = connection
                .mysql_query_first("SELECT VERSION()")
                .map_err(|_| DbError::Query("Could not read database server version"))?
                .ok_or(DbError::UnsupportedServer)?;
            if !supported_server(&version) {
                return Err(DbError::UnsupportedServer);
            }
            drop(connection);
        }
        Ok(database)
    }

    /// Fresh-install schema stage of wp-admin/includes/upgrade.php::make_db_current_silent.
    /// Creates only the pinned single-site DDL in an empty database. Default
    /// options, roles and content are a later stage: no marker is written here.
    pub fn create_fresh_schema(config: &DatabaseConfig) -> Result<usize, DbError> {
        Self::initialize_fresh(config, |_, connection| (connection, Ok(())))
    }

    /// Hold the installer lock across schema creation and data initialization.
    /// DDL stays unmarked on failure; data writes are transactional. Returning
    /// the same connection lets this boundary commit/roll back and release the
    /// lock even when the initializer fails. Only a full installer may add the
    /// ownership marker; the defaults stage deliberately does not.
    pub fn initialize_fresh<F>(config: &DatabaseConfig, initialize: F) -> Result<usize, DbError>
    where
        F: FnOnce(Self, Connection) -> (Connection, Result<(), DbError>),
    {
        config.validate()?;
        let driver = config.resolved_driver()?;
        let (charset, collate) = determine_charset(&config.charset, &config.collate);
        let statements = schema::single_site(&config.prefix, &charset, &collate)?;
        let database = Self::open(config)?;
        let mut connection = database.connection()?;

        match driver {
            DatabaseDriver::MySql => {
                #[cfg(not(feature = "mysql"))]
                {
                    let _ = (initialize, &mut connection, &statements);
                    Err(DbError::Configuration(
                        "MySQL support was not compiled into this binary (enable feature `mysql`)",
                    ))
                }
                #[cfg(feature = "mysql")]
                {
                    // Lock the entire database, since even an unrelated table disqualifies
                    // it as empty. SHA2 produces a bounded, credential-free lock name.
                    let locked: Option<u8> = connection
                        .mysql_query_first(
                            "SELECT GET_LOCK(SHA2(CONCAT('wprs-install:', DATABASE()), 256), 0)",
                        )
                        .map_err(|_| DbError::Query("Could not acquire fresh installer lock"))?;
                    if locked != Some(1) {
                        return Err(DbError::InstallBusy);
                    }
                    let result = (|| {
                        let tables: Vec<mysql::Row> =
                            connection.mysql_query("SHOW FULL TABLES").map_err(|_| {
                                DbError::Query("Could not inspect fresh installer database")
                            })?;
                        if !tables.is_empty() {
                            return Err(DbError::NonemptyInstall);
                        }
                        for statement in &statements {
                            connection.mysql_query_drop(statement).map_err(|_| {
                                DbError::Query(
                                    "Could not create fresh schema; partial tables may remain and no ownership marker was written",
                                )
                            })?;
                        }
                        Ok(statements.len())
                    })();
                    let result = match result {
                        Ok(count) => match connection.mysql_query_drop("START TRANSACTION") {
                            Ok(()) => {
                                let (returned, initialized) =
                                    initialize(database.clone(), connection);
                                connection = returned;
                                match initialized {
                                    Ok(()) => connection
                                        .mysql_query_drop("COMMIT")
                                        .map(|()| count)
                                        .map_err(|_| {
                                            let _ = connection.mysql_query_drop("ROLLBACK");
                                            DbError::Query(
                                                "Could not commit installer data; no ownership marker was written",
                                            )
                                        }),
                                    Err(error) => {
                                        let _ = connection.mysql_query_drop("ROLLBACK");
                                        Err(error)
                                    }
                                }
                            }
                            Err(_) => {
                                Err(DbError::Query("Could not begin installer data transaction"))
                            }
                        },
                        Err(error) => Err(error),
                    };
                    let release: Result<Option<u8>, _> = connection.mysql_query_first(
                        "SELECT RELEASE_LOCK(SHA2(CONCAT('wprs-install:', DATABASE()), 256))",
                    );
                    if result.is_ok() && !matches!(release, Ok(Some(1))) {
                        return Err(DbError::Query(
                            "Fresh schema was created but installer lock release failed",
                        ));
                    }
                    result
                }
            }
            DatabaseDriver::Sqlite => {
                connection
                    .exec_drop_any("START TRANSACTION", &[])
                    .map_err(|_| DbError::InstallBusy)?;
                let (_, tables) =
                    connection
                        .exec_rows_any("SHOW FULL TABLES", &[])
                        .map_err(|_| {
                            let _ = connection.exec_drop_any("ROLLBACK", &[]);
                            DbError::Query("Could not inspect fresh installer database")
                        })?;
                if !tables.is_empty() {
                    let _ = connection.exec_drop_any("ROLLBACK", &[]);
                    return Err(DbError::NonemptyInstall);
                }
                for statement in &statements {
                    for ddl in schema_dialect::translate_create_table(statement, driver) {
                        if connection.exec_ddl_raw(&ddl).is_err() {
                            let _ = connection.exec_drop_any("ROLLBACK", &[]);
                            return Err(DbError::Query(
                                "Could not create fresh SQLite schema; transaction rolled back",
                            ));
                        }
                    }
                }
                let (returned, initialized) = initialize(database.clone(), connection);
                connection = returned;
                match initialized {
                    Ok(()) => connection
                        .exec_drop_any("COMMIT", &[])
                        .map(|()| statements.len())
                        .map_err(|_| {
                            let _ = connection.exec_drop_any("ROLLBACK", &[]);
                            DbError::Query("Could not commit SQLite installer data")
                        }),
                    Err(error) => {
                        let _ = connection.exec_drop_any("ROLLBACK", &[]);
                        Err(error)
                    }
                }
            }
            DatabaseDriver::Postgres => {
                let locked = connection
                    .exec_first_bytes_any(
                        "SELECT pg_try_advisory_lock(hashtext('wprs-install:' || current_database()))",
                        &[],
                    )
                    .map_err(|_| DbError::Query("Could not acquire PostgreSQL installer lock"))?;
                if locked.as_deref() != Some(b"1") {
                    return Err(DbError::InstallBusy);
                }
                let (_, tables) = match connection.exec_rows_any("SHOW FULL TABLES", &[]) {
                    Ok(t) => t,
                    Err(_) => {
                        let _ = connection.exec_first_bytes_any(
                            "SELECT pg_advisory_unlock(hashtext('wprs-install:' || current_database()))",
                            &[],
                        );
                        return Err(DbError::Query("Could not inspect PostgreSQL database"));
                    }
                };
                if !tables.is_empty() {
                    let _ = connection.exec_first_bytes_any(
                        "SELECT pg_advisory_unlock(hashtext('wprs-install:' || current_database()))",
                        &[],
                    );
                    return Err(DbError::NonemptyInstall);
                }
                if connection.exec_drop_any("START TRANSACTION", &[]).is_err() {
                    let _ = connection.exec_first_bytes_any(
                        "SELECT pg_advisory_unlock(hashtext('wprs-install:' || current_database()))",
                        &[],
                    );
                    return Err(DbError::Query(
                        "Could not begin PostgreSQL installer transaction",
                    ));
                }
                let mut schema_ok = true;
                'ddl: for statement in &statements {
                    for ddl in schema_dialect::translate_create_table(statement, driver) {
                        if connection.exec_ddl_raw(&ddl).is_err() {
                            schema_ok = false;
                            break 'ddl;
                        }
                    }
                }
                let outcome = if !schema_ok {
                    let _ = connection.exec_drop_any("ROLLBACK", &[]);
                    Err(DbError::Query(
                        "Could not create fresh PostgreSQL schema; transaction rolled back",
                    ))
                } else {
                    let (returned, initialized) = initialize(database.clone(), connection);
                    connection = returned;
                    match initialized {
                        Ok(()) => connection
                            .exec_drop_any("COMMIT", &[])
                            .map(|()| statements.len())
                            .map_err(|_| {
                                let _ = connection.exec_drop_any("ROLLBACK", &[]);
                                DbError::Query("Could not commit PostgreSQL installer data")
                            }),
                        Err(error) => {
                            let _ = connection.exec_drop_any("ROLLBACK", &[]);
                            Err(error)
                        }
                    }
                };
                let _ = connection.exec_first_bytes_any(
                    "SELECT pg_advisory_unlock(hashtext('wprs-install:' || current_database()))",
                    &[],
                );
                outcome
            }
        }
    }

    /// Attach a SQL write observer invoked after every non-read SQL statement
    /// executed through connections checked out from this handle.
    pub fn with_write_observer(&self, observer: WriteObserver) -> Self {
        let mut cloned = self.clone();
        cloned.write_observer = Some(observer);
        cloned
    }

    /// Lightweight readiness check against the connection pool (`SELECT 1`).
    pub fn ping(&self) -> Result<(), DbError> {
        let mut conn = self.connection()?;
        let _ = conn
            .exec_first_bytes_any("SELECT 1", &[])
            .map_err(|_| DbError::Connection)?;
        Ok(())
    }

    /// Create a lazy connection handle that defers pool checkout until the
    /// first SQL statement executes.
    pub fn lazy_connection(&self) -> Connection {
        Connection::lazy(self.clone())
    }

    /// Check out a pooled database connection configured for WordPress queries.
    pub fn connection(&self) -> Result<Connection, DbError> {
        match &self.pool {
            #[cfg(feature = "sqlite")]
            BackendPool::Sqlite(pool) => {
                let conn = pool.get()?;
                Ok(Connection::new_sqlite(conn, self.write_observer.clone()))
            }
            #[cfg(feature = "postgres")]
            BackendPool::Postgres(pool) => {
                let conn = pool.get()?;
                Ok(Connection::new_postgres(conn, self.write_observer.clone()))
            }
            #[cfg(feature = "mysql")]
            BackendPool::MySql(pool) => {
                let now = monotonic_secs();
                let mut last_active: Option<Arc<AtomicU64>> = None;
                let mut pooled = None;
                for attempt in 0..2 {
                    let mut raw = pool
                        .try_get_conn(self.timeout)
                        .map_err(|_| DbError::Connection)?;
                    let conn_id = raw.as_ref().connection_id();
                    let existing = self
                        .configured_connections
                        .read()
                        .ok()
                        .and_then(|map| map.get(&conn_id).cloned());
                    if let Some(ts) = existing {
                        let idle = now.saturating_sub(ts.load(Ordering::Relaxed));
                        if idle >= IDLE_PING_SECS && raw.as_mut().ping().is_err() {
                            raw.reset_connection(true);
                            if let Ok(mut map) = self.configured_connections.write() {
                                map.remove(&conn_id);
                            }
                            drop(raw);
                            if attempt == 0 {
                                continue;
                            }
                            return Err(DbError::Connection);
                        }
                        last_active = Some(ts);
                    }
                    pooled = Some(raw);
                    break;
                }
                let raw = pooled.ok_or(DbError::Connection)?;
                let already_configured = last_active.is_some();
                let mut connection = Connection::new_mysql(
                    raw,
                    Arc::clone(&self.configured_connections),
                    last_active,
                    self.write_observer.clone(),
                );
                if !already_configured {
                    connection
                        .mysql_query_drop(format!(
                            "SET NAMES '{}' COLLATE '{}'",
                            self.charset, self.collate
                        ))
                        .map_err(|_| DbError::Query("Could not set database charset/collation"))?;
                    let modes = if let Some(cached) = self.cached_sql_mode.get() {
                        cached.clone()
                    } else {
                        let raw: String = connection
                            .mysql_query_first("SELECT @@SESSION.sql_mode")
                            .map_err(|_| DbError::Query("Could not read database SQL modes"))?
                            .unwrap_or_default();
                        let computed = compatible_sql_modes(&raw).join(",");
                        let _ = self.cached_sql_mode.set(computed.clone());
                        computed
                    };
                    if modes
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b',')
                    {
                        connection
                            .mysql_query_drop(format!("SET SESSION sql_mode = '{modes}'"))
                            .map_err(|_| {
                                DbError::Query("Could not set compatible database SQL modes")
                            })?;
                    } else {
                        connection
                            .mysql_exec_drop("SET SESSION sql_mode = ?", (modes,))
                            .map_err(|_| {
                                DbError::Query("Could not set compatible database SQL modes")
                            })?;
                    }
                    connection.dirty_session = false;
                    let ts = Arc::new(AtomicU64::new(monotonic_secs()));
                    connection.last_active = Some(Arc::clone(&ts));
                    if let Ok(mut map) = self.configured_connections.write() {
                        map.insert(connection.conn_id, ts);
                    }
                }
                connection.reset_query_stats();
                Ok(connection)
            }
            #[cfg(not(any(feature = "mysql", feature = "sqlite", feature = "postgres")))]
            BackendPool::None => Err(DbError::Configuration(
                "No database driver was compiled into this binary",
            )),
        }
    }

    /// SPEC §5.1, deliberately stricter than PHP's upgrade-capable bootstrap.
    fn verify_schema(&self, connection: &mut Connection) -> Result<(), DbError> {
        let table = self.table("options")?;
        let option = |connection: &mut Connection, name: &str| -> Result<Option<String>, DbError> {
            let bytes = connection
                .exec_first_bytes_any(
                    &format!("SELECT option_value FROM {table} WHERE option_name = ? LIMIT 1"),
                    &[DbParam::from(name)],
                )
                .map_err(|_| {
                    DbError::Query("Could not read options table; run the fresh installer")
                })?;
            Ok(bytes.map(|b| String::from_utf8_lossy(&b).into_owned()))
        };
        let marker = option(connection, "wprs_db_version")?.ok_or(DbError::MissingMarker)?;
        if marker != WPRS_DB_VERSION {
            return Err(DbError::MarkerVersion);
        }
        if option(connection, "db_version")?.as_deref() != Some(DB_VERSION) {
            return Err(DbError::SchemaVersion);
        }
        Ok(())
    }

    /// Active blog table prefix (`$wpdb->prefix`): `wp_` on single-site and
    /// blog 1, `wp_{blog_id}_` on multisite sub-sites.
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Network base table prefix (`$wpdb->base_prefix`), always used for
    /// shared global tables (`users`, `usermeta`, `blogs`, `blogmeta`, `site`,
    /// `sitemeta`, `signups`, `registration_log`).
    pub fn base_prefix(&self) -> &str {
        &self.base_prefix
    }

    /// `$wpdb->get_blog_prefix( $blog_id )`: `base_prefix` for blog <= 1,
    /// `{base_prefix}{blog_id}_` for sub-sites.
    pub fn blog_prefix(&self, blog_id: i64) -> String {
        if blog_id <= 1 {
            self.base_prefix.clone()
        } else {
            format!("{}{blog_id}_", self.base_prefix)
        }
    }

    /// Return a lightweight handle targeting `blog_id` while sharing the same
    /// connection pool, session state cache and write observer.
    pub fn for_blog(&self, blog_id: i64) -> Self {
        let mut cloned = self.clone();
        cloned.prefix = self.blog_prefix(blog_id);
        cloned
    }

    pub fn charset(&self) -> &str {
        &self.charset
    }

    pub fn collate(&self) -> &str {
        &self.collate
    }

    /// wp-includes/class-wpdb.php::tables table naming, validated identifiers only.
    /// Global tables (`users`, `usermeta`, `blogs`, `blogmeta`, `site`, `sitemeta`,
    /// `signups`, `registration_log`) always use `base_prefix`; per-blog tables use
    /// the active blog `prefix`.
    pub fn table(&self, name: &str) -> Result<String, DbError> {
        if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return Err(DbError::Configuration("Invalid table identifier"));
        }
        let prefix = if schema::is_global_table(name) {
            &self.base_prefix
        } else {
            &self.prefix
        };
        Ok(format!("`{prefix}{name}`"))
    }

    /// Check whether the core multisite global tables (`site`, `blogs`, `sitemeta`) exist.
    pub fn has_multisite_tables(&self, connection: &mut Connection) -> Result<bool, DbError> {
        for name in ["site", "blogs", "sitemeta"] {
            let table_name = format!("{}{name}", self.base_prefix);
            let found = match self.driver {
                DatabaseDriver::MySql => connection
                    .exec_first_bytes_any(
                        "SELECT TABLE_NAME FROM information_schema.TABLES \
                         WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? LIMIT 1",
                        &[DbParam::from(table_name)],
                    )
                    .map_err(|_| DbError::Query("Could not inspect multisite tables"))?,
                DatabaseDriver::Sqlite => connection
                    .exec_first_bytes_any(
                        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ? LIMIT 1",
                        &[DbParam::from(table_name)],
                    )
                    .map_err(|_| DbError::Query("Could not inspect multisite tables"))?,
                DatabaseDriver::Postgres => connection
                    .exec_first_bytes_any(
                        "SELECT table_name FROM information_schema.tables \
                         WHERE table_schema = current_schema() AND table_name = ? LIMIT 1",
                        &[DbParam::from(table_name.to_ascii_lowercase())],
                    )
                    .map_err(|_| DbError::Query("Could not inspect multisite tables"))?,
            };
            if found.is_none() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Create any missing multisite global tables (`blogs`, `blogmeta`,
    /// `registration_log`, `site`, `sitemeta`, `signups`) under `base_prefix`.
    pub fn create_multisite_tables(&self, connection: &mut Connection) -> Result<usize, DbError> {
        let statements =
            schema::multisite_global_tables(&self.base_prefix, &self.charset, &self.collate)?;
        for statement in &statements {
            let if_not_exists =
                statement.replacen("CREATE TABLE ", "CREATE TABLE IF NOT EXISTS ", 1);
            for ddl in schema_dialect::translate_create_table(&if_not_exists, self.driver) {
                connection
                    .exec_ddl_raw(&ddl)
                    .map_err(|_| DbError::Query("Could not create multisite global tables"))?;
            }
        }
        Ok(statements.len())
    }

    /// Create the 10 per-blog tables for a multisite sub-site (`wp_{blog_id}_*`).
    pub fn create_blog_tables(
        &self,
        connection: &mut Connection,
        blog_id: i64,
    ) -> Result<usize, DbError> {
        if blog_id <= 0 {
            return Err(DbError::Configuration("Invalid blog_id for blog tables"));
        }
        let blog_prefix = self.blog_prefix(blog_id);
        let statements = schema::blog_tables(&blog_prefix, &self.charset, &self.collate)?;
        for statement in &statements {
            let if_not_exists =
                statement.replacen("CREATE TABLE ", "CREATE TABLE IF NOT EXISTS ", 1);
            for ddl in schema_dialect::translate_create_table(&if_not_exists, self.driver) {
                connection
                    .exec_ddl_raw(&ddl)
                    .map_err(|_| DbError::Query("Could not create sub-site blog tables"))?;
            }
        }
        Ok(statements.len())
    }

    /// Drop the 10 per-blog tables for a multisite sub-site (`blog_id > 1`).
    pub fn drop_blog_tables(
        &self,
        connection: &mut Connection,
        blog_id: i64,
    ) -> Result<(), DbError> {
        if blog_id <= 1 {
            return Err(DbError::Configuration(
                "Refusing to drop main site blog tables",
            ));
        }
        let blog_prefix = self.blog_prefix(blog_id);
        for table in schema::BLOG_TABLES {
            connection
                .exec_drop_any(&format!("DROP TABLE IF EXISTS `{blog_prefix}{table}`"), &[])
                .map_err(|_| DbError::Query("Could not drop sub-site blog table"))?;
        }
        Ok(())
    }

    /// class-wpdb.php::insert with bound values. Column identifiers are
    /// validated, never escaped; the result is the source's `insert_id`.
    pub fn insert_row(
        &self,
        connection: &mut Connection,
        table: &str,
        fields: &[(&str, Field)],
    ) -> Result<u64, DbError> {
        let table = self.table(table)?;
        let columns = identifiers(fields)?;
        let marks = vec!["?"; fields.len()].join(",");
        connection
            .exec_drop_any(
                &format!("INSERT INTO {table} ({columns}) VALUES ({marks})"),
                &db_params(fields),
            )
            .map_err(|_| DbError::Query("Could not insert row"))?;
        Ok(connection.last_insert_id())
    }

    /// class-wpdb.php::update with bound values and AND-joined equality
    /// conditions. Returns MySQL's changed-row count, as wpdb::update does.
    pub fn update_rows(
        &self,
        connection: &mut Connection,
        table: &str,
        set: &[(&str, Field)],
        conditions: &[(&str, Field)],
    ) -> Result<u64, DbError> {
        if set.is_empty() || conditions.is_empty() {
            return Err(DbError::Query("Refusing an unconditional or empty update"));
        }
        let table = self.table(table)?;
        let assignments = assignments(set, ",")?;
        let filter = assignments_where(conditions)?;
        let mut values = db_params(set);
        values.extend(db_params(conditions));
        connection
            .exec_drop_any(
                &format!("UPDATE {table} SET {assignments} WHERE {filter}"),
                &values,
            )
            .map_err(|_| DbError::Query("Could not update rows"))?;
        Ok(connection.affected_rows())
    }

    /// class-wpdb.php::delete with bound AND-joined equality conditions.
    /// Returns MySQL's affected-row count.
    pub fn delete_rows(
        &self,
        connection: &mut Connection,
        table: &str,
        conditions: &[(&str, Field)],
    ) -> Result<u64, DbError> {
        if conditions.is_empty() {
            return Err(DbError::Query("Refusing an unconditional delete"));
        }
        let table = self.table(table)?;
        let filter = assignments_where(conditions)?;
        connection
            .exec_drop_any(
                &format!("DELETE FROM {table} WHERE {filter}"),
                &db_params(conditions),
            )
            .map_err(|_| DbError::Query("Could not delete rows"))?;
        Ok(connection.affected_rows())
    }

    /// wpdb::get_col for one validated column with AND-joined equality
    /// conditions, ordered by a validated column (ascending).
    pub fn select_column(
        &self,
        connection: &mut Connection,
        table: &str,
        column: &str,
        conditions: &[(&str, Field)],
        order_by: &str,
    ) -> Result<Vec<Vec<u8>>, DbError> {
        let table = self.table(table)?;
        let column = identifier(column)?;
        let order_by = identifier(order_by)?;
        let filter = if conditions.is_empty() {
            "1=1".to_string()
        } else {
            assignments_where(conditions)?
        };
        let (_, rows) = connection
            .exec_rows_any(
                &format!("SELECT {column} FROM {table} WHERE {filter} ORDER BY {order_by}"),
                &db_params(conditions),
            )
            .map_err(|_| DbError::Query("Could not select rows"))?;
        Ok(rows
            .into_iter()
            .map(|mut r| {
                if r.is_empty() {
                    Vec::new()
                } else {
                    r.swap_remove(0).unwrap_or_default()
                }
            })
            .collect())
    }

    /// schema.php::populate_options bulk INSERT. Bind values and names; no
    /// interpolation of option contents, including custom override keys.
    pub fn insert_initial_options(
        &self,
        connection: &mut Connection,
        rows: &[(Vec<u8>, Vec<u8>, &'static str)],
    ) -> Result<(), DbError> {
        if rows.is_empty() {
            return Ok(());
        }
        let values: Vec<DbParam> = rows
            .iter()
            .flat_map(|(name, value, autoload)| {
                [
                    DbParam::Bytes(name.clone()),
                    DbParam::Bytes(value.clone()),
                    DbParam::Bytes(autoload.as_bytes().to_vec()),
                ]
            })
            .collect();
        connection
            .exec_drop_any(
                &format!(
                    "INSERT INTO {} (option_name, option_value, autoload) VALUES {}",
                    self.table("options")?,
                    vec!["(?,?,?)"; rows.len()].join(",")
                ),
                &values,
            )
            .map_err(|_| DbError::Query("Could not insert initial options"))
    }
    /// schema.php::populate_options obsolete Magpie RSS cleanup.
    pub fn delete_obsolete_rss_options(&self, connection: &mut Connection) -> Result<(), DbError> {
        connection
            .exec_drop_any(
                &format!(
                    "DELETE FROM {} WHERE option_name REGEXP '^rss_[0-9a-f]{{32}}(_ts)?$'",
                    self.table("options")?
                ),
                &[],
            )
            .map_err(|_| DbError::Query("Could not remove obsolete RSS options"))
    }
    /// wp-includes/option.php::get_option SQL, using bound name bytes and
    /// get_row semantics: an empty value remains an existing row.
    pub fn option_value(
        &self,
        connection: &mut Connection,
        name: &[u8],
    ) -> Result<Option<Vec<u8>>, DbError> {
        connection
            .exec_first_bytes_any(
                &format!(
                    "SELECT option_value FROM {} WHERE option_name = ? LIMIT 1",
                    self.table("options")?
                ),
                &[DbParam::from(name)],
            )
            .map_err(|_| DbError::Query("Could not read option row"))
    }

    /// wp-includes/option.php::wp_load_alloptions SQL. An empty autoload list
    /// becomes IN ('') in the reference, so it selects the empty autoload value.
    pub fn option_rows(
        &self,
        connection: &mut Connection,
        autoload: Option<&[Vec<u8>]>,
    ) -> Result<OptionRows, DbError> {
        let mut query = format!(
            "SELECT option_name, option_value FROM {}",
            self.table("options")?
        );
        let mut parameters = Vec::new();
        if let Some(values) = autoload {
            let count = values.len().max(1);
            query.push_str(" WHERE autoload IN (");
            query.push_str(&vec!["?"; count].join(","));
            query.push(')');
            parameters = if values.is_empty() {
                vec![DbParam::Bytes(Vec::new())]
            } else {
                values.iter().cloned().map(DbParam::Bytes).collect()
            };
        }
        let (_, rows) = connection
            .exec_rows_any(&query, &parameters)
            .map_err(|_| DbError::Query("Could not read autoload option rows"))?;
        Ok(rows
            .into_iter()
            .map(|mut r| {
                let val = if r.len() > 1 {
                    r.swap_remove(1).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let key = if !r.is_empty() {
                    r.swap_remove(0).unwrap_or_default()
                } else {
                    Vec::new()
                };
                (key, val)
            })
            .collect())
    }

    /// wp-includes/option.php::wp_prime_option_caches batch read. Empty requests
    /// perform no SQL; every name is bound rather than interpolated.
    pub fn option_rows_named(
        &self,
        connection: &mut Connection,
        names: &[Vec<u8>],
    ) -> Result<OptionRows, DbError> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let query = format!(
            "SELECT option_name, option_value FROM {} WHERE option_name IN ({})",
            self.table("options")?,
            vec!["?"; names.len()].join(",")
        );
        let params: Vec<DbParam> = names.iter().cloned().map(DbParam::Bytes).collect();
        let (_, rows) = connection
            .exec_rows_any(&query, &params)
            .map_err(|_| DbError::Query("Could not prime option rows"))?;
        Ok(rows
            .into_iter()
            .map(|mut r| {
                let val = if r.len() > 1 {
                    r.swap_remove(1).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let key = if !r.is_empty() {
                    r.swap_remove(0).unwrap_or_default()
                } else {
                    Vec::new()
                };
                (key, val)
            })
            .collect())
    }

    /// wp-includes/option.php::wp_set_option_autoload_values candidate selection.
    pub fn autoload_candidates(
        &self,
        connection: &mut Connection,
        on: &[Vec<u8>],
        off: &[Vec<u8>],
    ) -> Result<Vec<Vec<u8>>, DbError> {
        autoload_candidates_sql(connection, &self.table("options")?, on, off)
    }
    /// wp-includes/option.php::wp_set_option_autoload_values grouped UPDATE.
    pub fn set_autoload_rows(
        &self,
        connection: &mut Connection,
        names: &[Vec<u8>],
        mode: &[u8],
    ) -> Result<bool, DbError> {
        set_autoload_sql(connection, &self.table("options")?, names, mode)
    }

    /// wp-includes/option.php::update_option / wpdb::update. Preserve unchanged
    /// row counts and only write autoload when requested by the owning layer.
    pub fn update_option_row(
        &self,
        connection: &mut Connection,
        name: &[u8],
        value: &[u8],
        autoload: Option<&[u8]>,
    ) -> Result<bool, DbError> {
        update_option_sql(connection, &self.table("options")?, name, value, autoload)
    }

    /// wp-includes/option.php::add_option upsert, with bound stored bytes and
    /// MySQL affected-row semantics for an unchanged duplicate.
    pub fn insert_option_row(
        &self,
        connection: &mut Connection,
        name: &[u8],
        value: &[u8],
        autoload: &[u8],
    ) -> Result<bool, DbError> {
        insert_option_sql(connection, &self.table("options")?, name, value, autoload)
    }

    /// wp-includes/option.php::delete_option's metadata read; empty autoload
    /// text still represents an existing row rather than a get_var-style miss.
    pub fn option_autoload(
        &self,
        connection: &mut Connection,
        name: &[u8],
    ) -> Result<Option<Vec<u8>>, DbError> {
        option_autoload_sql(connection, &self.table("options")?, name)
    }

    /// wp-includes/option.php::delete_option / wpdb::delete affected-row result.
    pub fn delete_option_row(
        &self,
        connection: &mut Connection,
        name: &[u8],
    ) -> Result<bool, DbError> {
        delete_option_sql(connection, &self.table("options")?, name)
    }

    /// Multisite `wp-includes/option.php::get_network_option` read from `sitemeta`.
    pub fn sitemeta_value(
        &self,
        connection: &mut Connection,
        site_id: i64,
        name: &[u8],
    ) -> Result<Option<Vec<u8>>, DbError> {
        connection
            .exec_first_bytes_any(
                &format!(
                    "SELECT meta_value FROM {} WHERE meta_key = ? AND site_id = ? LIMIT 1",
                    self.table("sitemeta")?
                ),
                &[DbParam::from(name), DbParam::Int(site_id)],
            )
            .map_err(|_| DbError::Query("Could not read sitemeta row"))
    }

    /// Multisite `wp_prime_network_option_caches` batch read from `sitemeta`.
    pub fn sitemeta_rows_named(
        &self,
        connection: &mut Connection,
        site_id: i64,
        names: &[Vec<u8>],
    ) -> Result<OptionRows, DbError> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let query = format!(
            "SELECT meta_key, meta_value FROM {} WHERE site_id = ? AND meta_key IN ({})",
            self.table("sitemeta")?,
            vec!["?"; names.len()].join(",")
        );
        let mut params = Vec::with_capacity(names.len() + 1);
        params.push(DbParam::Int(site_id));
        params.extend(names.iter().cloned().map(DbParam::Bytes));
        let (_, rows) = connection
            .exec_rows_any(&query, &params)
            .map_err(|_| DbError::Query("Could not prime sitemeta rows"))?;
        Ok(rows
            .into_iter()
            .map(|mut r| {
                let val = if r.len() > 1 {
                    r.swap_remove(1).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let key = if !r.is_empty() {
                    r.swap_remove(0).unwrap_or_default()
                } else {
                    Vec::new()
                };
                (key, val)
            })
            .collect())
    }

    /// Multisite `add_network_option` insert into `sitemeta`.
    pub fn insert_sitemeta_row(
        &self,
        connection: &mut Connection,
        site_id: i64,
        name: &[u8],
        value: &[u8],
    ) -> Result<bool, DbError> {
        connection
            .exec_drop_any(
                &format!(
                    "INSERT INTO {} (site_id, meta_key, meta_value) VALUES (?, ?, ?)",
                    self.table("sitemeta")?
                ),
                &[
                    DbParam::Int(site_id),
                    DbParam::from(name),
                    DbParam::from(value),
                ],
            )
            .map_err(|_| DbError::Query("Could not insert sitemeta row"))?;
        Ok(connection.affected_rows() > 0)
    }

    /// Multisite `update_network_option` update on `sitemeta`.
    pub fn update_sitemeta_row(
        &self,
        connection: &mut Connection,
        site_id: i64,
        name: &[u8],
        value: &[u8],
    ) -> Result<bool, DbError> {
        let sql = match connection.driver {
            DatabaseDriver::MySql => format!(
                "UPDATE {} SET meta_value = ? WHERE site_id = ? AND meta_key = ?",
                self.table("sitemeta")?
            ),
            _ => format!(
                "UPDATE {} SET meta_value = ? WHERE site_id = ? AND meta_key = ? AND meta_value != ?",
                self.table("sitemeta")?
            ),
        };
        let params = match connection.driver {
            DatabaseDriver::MySql => vec![
                DbParam::from(value),
                DbParam::Int(site_id),
                DbParam::from(name),
            ],
            _ => vec![
                DbParam::from(value),
                DbParam::Int(site_id),
                DbParam::from(name),
                DbParam::from(value),
            ],
        };
        connection
            .exec_drop_any(&sql, &params)
            .map_err(|_| DbError::Query("Could not update sitemeta row"))?;
        Ok(connection.affected_rows() > 0)
    }

    /// Multisite `delete_network_option` delete from `sitemeta`.
    pub fn delete_sitemeta_row(
        &self,
        connection: &mut Connection,
        site_id: i64,
        name: &[u8],
    ) -> Result<bool, DbError> {
        connection
            .exec_drop_any(
                &format!(
                    "DELETE FROM {} WHERE meta_key = ? AND site_id = ?",
                    self.table("sitemeta")?
                ),
                &[DbParam::from(name), DbParam::Int(site_id)],
            )
            .map_err(|_| DbError::Query("Could not delete sitemeta row"))?;
        Ok(connection.affected_rows() > 0)
    }

    /// option.php::delete_expired_transients SQL, preserving server numeric and
    /// collation semantics. Caller chooses the ordinary or single-site namespace.
    pub fn delete_expired_transient_rows(
        &self,
        connection: &mut Connection,
        site: bool,
        before: i64,
    ) -> Result<(), DbError> {
        delete_expired_transient_sql(connection, &self.table("options")?, site, before)
    }

    /// Multisite `delete_expired_transients`: clean expired `_site_transient_*`
    /// rows from `{base_prefix}sitemeta` for `site_id`.
    pub fn delete_expired_sitemeta_transients(
        &self,
        connection: &mut Connection,
        site_id: i64,
        before: i64,
    ) -> Result<(), DbError> {
        let table = self.table("sitemeta")?;
        #[cfg(feature = "mysql")]
        if connection.driver == DatabaseDriver::MySql {
            return connection
                .mysql_exec_drop(
                    format!(
                        "DELETE a, b FROM {table} a, {table} b \
                         WHERE a.site_id = ? AND b.site_id = ? \
                         AND a.meta_key LIKE ? AND a.meta_key NOT LIKE ? \
                         AND b.meta_key = CONCAT(?, SUBSTRING(a.meta_key, 17)) \
                         AND b.meta_value < ?"
                    ),
                    (
                        site_id,
                        site_id,
                        r"\_site\_transient\_%",
                        r"\_site\_transient\_timeout\_%",
                        "_site_transient_timeout_",
                        before,
                    ),
                )
                .map_err(|_| DbError::Query("Could not clean expired sitemeta transient rows"));
        }
        let (_, rows) = connection
            .exec_rows_any(
                &format!(
                    "SELECT a.meta_key, b.meta_key, b.meta_value FROM {table} a, {table} b \
                     WHERE a.site_id = ? AND b.site_id = ? \
                     AND a.meta_key LIKE ? AND a.meta_key NOT LIKE ? \
                     AND b.meta_key = CONCAT(?, SUBSTRING(a.meta_key, 17))"
                ),
                &[
                    DbParam::Int(site_id),
                    DbParam::Int(site_id),
                    DbParam::from(r"\_site\_transient\_%"),
                    DbParam::from(r"\_site\_transient\_timeout\_%"),
                    DbParam::from("_site_transient_timeout_"),
                ],
            )
            .map_err(|_| DbError::Query("Could not inspect expired sitemeta transient rows"))?;
        let mut to_delete = Vec::new();
        for row in rows {
            let val_bytes = row.get(2).and_then(|v| v.as_deref()).unwrap_or(b"");
            if mysql_leading_i64(val_bytes) < before {
                if let Some(Some(k1)) = row.first() {
                    to_delete.push(DbParam::Bytes(k1.clone()));
                }
                if let Some(Some(k2)) = row.get(1) {
                    to_delete.push(DbParam::Bytes(k2.clone()));
                }
            }
        }
        if !to_delete.is_empty() {
            let marks = vec!["?"; to_delete.len()].join(",");
            let mut params = vec![DbParam::Int(site_id)];
            params.extend(to_delete);
            connection
                .exec_drop_any(
                    &format!("DELETE FROM {table} WHERE site_id = ? AND meta_key IN ({marks})"),
                    &params,
                )
                .map_err(|_| DbError::Query("Could not clean expired sitemeta transient rows"))?;
        }
        Ok(())
    }

    /// Development-only SQL evidence on a fresh, uniquely named derived table.
    pub fn probe_expired_transient_cleanup(
        &self,
        connection: &mut Connection,
        now: i64,
    ) -> Result<Vec<(String, String, String)>, DbError> {
        let past = now
            .checked_sub(1000)
            .ok_or(DbError::Configuration("Cleanup probe time is out of range"))?;
        let future = now
            .checked_add(1000)
            .ok_or(DbError::Configuration("Cleanup probe time is out of range"))?;
        let id_bytes = connection
            .exec_first_bytes_any("SELECT REPLACE(UUID(),'-','')", &[])
            .map_err(|_| DbError::Query("Could not name transient cleanup probe"))?
            .ok_or(DbError::Query("Missing cleanup probe identifier"))?;
        let id = String::from_utf8_lossy(&id_bytes).into_owned();
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(DbError::Query("Invalid cleanup probe identifier"));
        }
        let table = format!("`wprs_cleanup_probe_{id}`");
        connection
            .exec_drop_any(
                &format!("CREATE TABLE {table} LIKE {}", self.table("options")?),
                &[],
            )
            .map_err(|_| DbError::Query("Could not create cleanup probe"))?;
        let result = (|| {
            let mut rows = vec![("anchor".to_owned(), "stable".to_owned(), "on".to_owned())];
            for prefix in ["_transient_", "_site_transient_"] {
                for (name, timeout) in [
                    ("expired", past.to_string()),
                    ("equal", now.to_string()),
                    ("future", future.to_string()),
                    ("zero", "0".into()),
                    ("junk", "not-a-number".into()),
                    ("numeric_prefix", "10junk".into()),
                    ("", past.to_string()),
                    ("q'%_é", past.to_string()),
                    ("update_core", past.to_string()),
                ] {
                    rows.push((format!("{prefix}{name}"), "value".into(), "on".into()));
                    rows.push((format!("{prefix}timeout_{name}"), timeout, "off".into()));
                }
                rows.push((format!("{prefix}orphan_value"), "keep".into(), "off".into()));
                rows.push((format!("{prefix}timeout_orphan"), "0".into(), "off".into()));
            }
            rows.push(("xtransient_decoy".into(), "keep".into(), "off".into()));
            rows.push(("_transient_timeout_decoy".into(), "0".into(), "off".into()));
            #[cfg(feature = "mysql")]
            if connection.driver == DatabaseDriver::MySql {
                connection
                    .mysql_exec_batch(
                        format!(
                            "INSERT INTO {table} (option_name,option_value,autoload) VALUES (?,?,?)"
                        ),
                        rows,
                    )
                    .map_err(|_| DbError::Query("Could not seed cleanup probe"))?;
            } else {
                for (n, v, a) in rows {
                    connection
                        .exec_drop_any(
                            &format!(
                                "INSERT INTO {table} (option_name,option_value,autoload) VALUES (?,?,?)"
                            ),
                            &[DbParam::Text(n), DbParam::Text(v), DbParam::Text(a)],
                        )
                        .map_err(|_| DbError::Query("Could not seed cleanup probe"))?;
                }
            }
            #[cfg(not(feature = "mysql"))]
            for (n, v, a) in rows {
                connection
                    .exec_drop_any(
                        &format!(
                            "INSERT INTO {table} (option_name,option_value,autoload) VALUES (?,?,?)"
                        ),
                        &[DbParam::Text(n), DbParam::Text(v), DbParam::Text(a)],
                    )
                    .map_err(|_| DbError::Query("Could not seed cleanup probe"))?;
            }
            delete_expired_transient_sql(connection, &table, false, now)?;
            delete_expired_transient_sql(connection, &table, true, now)?;
            let (_, out_rows) = connection
                .exec_rows_any(
                    &format!("SELECT option_name,option_value,autoload FROM {table} ORDER BY BINARY option_name"),
                    &[],
                )
                .map_err(|_| DbError::Query("Could not inspect cleanup probe"))?;
            Ok(out_rows
                .into_iter()
                .map(|r| {
                    let s = |idx: usize| {
                        r.get(idx)
                            .and_then(|v| v.as_deref())
                            .map(|b| String::from_utf8_lossy(b).into_owned())
                            .unwrap_or_default()
                    };
                    (s(0), s(1), s(2))
                })
                .collect())
        })();
        let cleanup = connection
            .exec_drop_any(&format!("DROP TABLE {table}"), &[])
            .map_err(|_| DbError::Query("Could not drop owned cleanup probe"));
        let rows = result?;
        cleanup?;
        Ok(rows)
    }

    /// Development-only derived store on a connection-local temporary table.
    pub fn temporary_options_database(&self, connection: &mut Connection) -> Result<Self, DbError> {
        let mut probe = self.clone();
        probe.prefix = "wprs_transient_probe_".into();
        connection
            .exec_drop_any(
                &format!(
                    "CREATE TEMPORARY TABLE {} LIKE {}",
                    probe.table("options")?,
                    self.table("options")?
                ),
                &[],
            )
            .map_err(|_| DbError::Query("Could not create temporary options database"))?;
        Ok(probe)
    }
    /// Cleanup for the development-only temporary store.
    pub fn drop_temporary_options(&self, connection: &mut Connection) -> Result<(), DbError> {
        if self.prefix != "wprs_transient_probe_" {
            return Err(DbError::Configuration("Expected a temporary options probe"));
        }
        connection
            .exec_drop_any(
                &format!("DROP TEMPORARY TABLE {}", self.table("options")?),
                &[],
            )
            .map_err(|_| DbError::Query("Could not drop temporary options database"))
    }

    /// Development-only SQL adapter probe on a connection-local temporary table.
    pub fn probe_option_writes(&self, connection: &mut Connection) -> Result<bool, DbError> {
        const TABLE: &str = "`wprs_option_delete_probe`";
        connection
            .exec_drop_any(
                &format!(
                    "CREATE TEMPORARY TABLE {TABLE} LIKE {}",
                    self.table("options")?
                ),
                &[],
            )
            .map_err(|_| DbError::Query("Could not create temporary option probe"))?;
        let observation = (|| {
            for name in ["keep", "drop"] {
                connection
                    .exec_drop_any(
                        &format!(
                            "INSERT INTO {TABLE} (option_name,option_value,autoload) VALUES (?,?,?)"
                        ),
                        &[
                            DbParam::from(name),
                            DbParam::from("probe-value"),
                            DbParam::from("off"),
                        ],
                    )
                    .map_err(|_| DbError::Query("Could not seed temporary option probe"))?;
            }
            let value = "probe\0'\\é".as_bytes();
            let inserted = insert_option_sql(connection, TABLE, b"new", value, b"on")?;
            let unchanged = !insert_option_sql(connection, TABLE, b"new", value, b"on")?;
            let updated = insert_option_sql(connection, TABLE, b"new", value, b"off")?;
            let actual = connection
                .exec_first_bytes_any(
                    &format!("SELECT option_value FROM {TABLE} WHERE option_name=?"),
                    &[DbParam::from("new")],
                )
                .map_err(|_| DbError::Query("Could not inspect temporary option insert"))?;
            let initial_mode = option_autoload_sql(connection, TABLE, b"new")?;
            let no_change = !update_option_sql(connection, TABLE, b"new", value, None)?;
            let missing_update =
                !update_option_sql(connection, TABLE, b"new' OR 1=1 --", value, Some(b"on"))?;
            let mode_change = update_option_sql(connection, TABLE, b"new", value, Some(b"on"))?;
            let changed_bytes = "updated\0'\\é".as_bytes();
            let value_change = update_option_sql(connection, TABLE, b"new", changed_bytes, None)?;
            let repeated = !update_option_sql(connection, TABLE, b"new", changed_bytes, None)?;
            let readback = connection
                .exec_first_bytes_any(
                    &format!("SELECT option_value FROM {TABLE} WHERE option_name=?"),
                    &[DbParam::from("new")],
                )
                .map_err(|_| DbError::Query("Could not inspect temporary option update"))?;
            let mut candidates = autoload_candidates_sql(
                connection,
                TABLE,
                &[b"KEEP".to_vec(), b"missing' OR 1=1 --".to_vec()],
                &[b"new".to_vec()],
            )?;
            candidates.sort();
            let candidates_match = candidates == vec![b"keep".to_vec(), b"new".to_vec()];
            let group_on = set_autoload_sql(connection, TABLE, &[b"keep".to_vec()], b"on")?;
            let group_unchanged = !set_autoload_sql(connection, TABLE, &[b"keep".to_vec()], b"on")?;
            let group_off = set_autoload_sql(connection, TABLE, &[b"new".to_vec()], b"off")?;
            let (_, group_rows) = connection
                .exec_rows_any(
                    &format!(
                        "SELECT option_id,option_value,autoload FROM {TABLE} WHERE option_name=?"
                    ),
                    &[DbParam::from("new")],
                )
                .map_err(|_| DbError::Query("Could not inspect temporary autoload updates"))?;
            let after_groups = group_rows.into_iter().next().map(|r| {
                let id = r
                    .first()
                    .and_then(|v| v.as_deref())
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                let val = r.get(1).and_then(|v| v.clone()).unwrap_or_default();
                let auto = r.get(2).and_then(|v| v.clone()).unwrap_or_default();
                (id, val, auto)
            });
            let group_rows_match =
                after_groups == Some((3, changed_bytes.to_vec(), b"off".to_vec()));
            Ok(inserted
                && candidates_match
                && group_on
                && group_unchanged
                && group_off
                && group_rows_match
                && initial_mode.as_deref() == Some(b"off")
                && no_change
                && missing_update
                && mode_change
                && value_change
                && repeated
                && readback.as_deref() == Some(changed_bytes)
                && unchanged
                && updated
                && actual.as_deref() == Some(value)
                && option_autoload_sql(connection, TABLE, b"new")? == Some(b"off".to_vec())
                && option_autoload_sql(connection, TABLE, b"drop")? == Some(b"off".to_vec())
                && option_autoload_sql(connection, TABLE, b"missing")?.is_none()
                && !delete_option_sql(connection, TABLE, b"drop' OR 1=1 --")?
                && delete_option_sql(connection, TABLE, b"drop")?
                && !delete_option_sql(connection, TABLE, b"drop")?
                && option_autoload_sql(connection, TABLE, b"drop")?.is_none()
                && option_autoload_sql(connection, TABLE, b"keep")? == Some(b"on".to_vec()))
        })();
        let cleanup = connection
            .exec_drop_any(&format!("DROP TEMPORARY TABLE {TABLE}"), &[])
            .map_err(|_| DbError::Query("Could not drop temporary option probe"));
        let result = observation?;
        cleanup?;
        Ok(result)
    }

    pub fn session_info(connection: &mut Connection) -> Result<SessionInfo, DbError> {
        match connection.driver {
            DatabaseDriver::MySql => {
                #[cfg(feature = "mysql")]
                {
                    let (charset, connection_charset, results_charset, collate, modes, server_version):
                        (String, String, String, String, String, String) = connection.mysql_query_first(
                            "SELECT @@character_set_client, @@character_set_connection, @@character_set_results, @@collation_connection, @@SESSION.sql_mode, VERSION()")
                        .map_err(|_| DbError::Query("Could not inspect database session"))?
                        .ok_or(DbError::Query("Database session inspection returned no row"))?;
                    let mut sql_modes: Vec<_> = modes
                        .split(',')
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    sql_modes.sort();
                    Ok(SessionInfo {
                        charset,
                        connection_charset,
                        results_charset,
                        collate,
                        sql_modes,
                        server_version,
                    })
                }
                #[cfg(not(feature = "mysql"))]
                Err(DbError::Configuration(
                    "MySQL support was not compiled into this binary (enable feature `mysql`)",
                ))
            }
            DatabaseDriver::Sqlite => {
                let ver = connection
                    .exec_first_bytes_any("SELECT VERSION()", &[])?
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_else(|| "SQLite".to_owned());
                Ok(SessionInfo {
                    charset: "utf8mb4".into(),
                    connection_charset: "utf8mb4".into(),
                    results_charset: "utf8mb4".into(),
                    collate: "NOCASE".into(),
                    sql_modes: Vec::new(),
                    server_version: ver,
                })
            }
            DatabaseDriver::Postgres => {
                let ver = connection
                    .exec_first_bytes_any("SELECT version()", &[])?
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_else(|| "PostgreSQL".to_owned());
                Ok(SessionInfo {
                    charset: "utf8mb4".into(),
                    connection_charset: "utf8mb4".into(),
                    results_charset: "utf8mb4".into(),
                    collate: "C".into(),
                    sql_modes: Vec::new(),
                    server_version: ver,
                })
            }
        }
    }

    /// Development probe for connection reuse. Only session state is changed;
    /// persistent user tables and schema remain untouched.
    pub fn probe_pool(&self) -> Result<PoolProbe, DbError> {
        let mut first = self.connection()?;
        let initial = Self::session_info(&mut first)?;
        let zero_date_roundtrip = Self::zero_date_roundtrip(&mut first)?;
        if self.driver != DatabaseDriver::MySql {
            drop(first);
            let mut next = self.connection()?;
            let reused = Self::session_info(&mut next)?;
            return Ok(PoolProbe {
                initial,
                reused,
                same_connection: true,
                request_variable_cleared: true,
                zero_date_roundtrip,
            });
        }
        #[cfg(feature = "mysql")]
        {
            let first_id: Option<u64> = first
                .mysql_query_first("SELECT CONNECTION_ID()")
                .map_err(|_| DbError::Query("Could not inspect pooled connection"))?;
            first
                .mysql_query_drop("SET @wprs_request_probe = 1")
                .and_then(|()| {
                    first
                        .mysql_query_drop("SET SESSION sql_mode = 'STRICT_ALL_TABLES,NO_ZERO_DATE'")
                })
                .and_then(|()| first.mysql_query_drop("SET NAMES latin1"))
                .map_err(|_| DbError::Query("Could not set disposable session probe state"))?;
            drop(first);
            let mut next = self.connection()?;
            let reused = Self::session_info(&mut next)?;
            let next_id: Option<u64> = next
                .mysql_query_first("SELECT CONNECTION_ID()")
                .map_err(|_| DbError::Query("Could not inspect reused connection"))?;
            let cleared: Option<bool> = next
                .mysql_query_first("SELECT @wprs_request_probe IS NULL")
                .map_err(|_| DbError::Query("Could not inspect request session isolation"))?;
            Ok(PoolProbe {
                initial,
                reused,
                same_connection: first_id == next_id,
                request_variable_cleared: cleared == Some(true),
                zero_date_roundtrip,
            })
        }
        #[cfg(not(feature = "mysql"))]
        Err(DbError::Configuration(
            "MySQL support was not compiled into this binary (enable feature `mysql`)",
        ))
    }

    /// Development probe for zero DATETIME reads/writes using bound parameters.
    /// Does not write persistent tables.
    pub fn zero_date_roundtrip(connection: &mut Connection) -> Result<bool, DbError> {
        let value = WpDateTime::ZERO;
        #[cfg(feature = "mysql")]
        if connection.driver == DatabaseDriver::MySql {
            let actual: Option<mysql::Value> = connection
                .mysql_exec_first("SELECT CAST(? AS DATETIME)", (value.to_mysql(),))
                .map_err(|_| DbError::Query("Could not round-trip a zero DATETIME"))?;
            return Ok(actual.as_ref().and_then(WpDateTime::from_mysql) == Some(value));
        }
        let actual = connection
            .exec_first_bytes_any(
                "SELECT CAST(? AS DATETIME)",
                &[DbParam::from(value.to_string())],
            )
            .map_err(|_| DbError::Query("Could not round-trip a zero DATETIME"))?;
        Ok(actual.as_deref().and_then(WpDateTime::from_bytes) == Some(value))
    }
}

fn autoload_candidates_sql(
    connection: &mut Connection,
    table: &str,
    on: &[Vec<u8>],
    off: &[Vec<u8>],
) -> Result<Vec<Vec<u8>>, DbError> {
    let mut clauses = Vec::new();
    let mut values = Vec::new();
    for (mode, names) in [(b"on".as_slice(), on), (b"off".as_slice(), off)] {
        if names.is_empty() {
            continue;
        }
        clauses.push(format!(
            "(autoload != ? AND option_name IN ({}))",
            vec!["?"; names.len()].join(",")
        ));
        values.push(DbParam::Bytes(mode.to_vec()));
        values.extend(names.iter().cloned().map(DbParam::Bytes));
    }
    if clauses.is_empty() {
        return Ok(Vec::new());
    }
    let (_, rows) = connection
        .exec_rows_any(
            &format!(
                "SELECT option_name FROM {table} WHERE {}",
                clauses.join(" OR ")
            ),
            &values,
        )
        .map_err(|_| DbError::Query("Could not select autoload updates"))?;
    Ok(rows
        .into_iter()
        .map(|mut r| {
            if r.is_empty() {
                Vec::new()
            } else {
                r.swap_remove(0).unwrap_or_default()
            }
        })
        .collect())
}
fn set_autoload_sql(
    connection: &mut Connection,
    table: &str,
    names: &[Vec<u8>],
    mode: &[u8],
) -> Result<bool, DbError> {
    if names.is_empty() {
        return Ok(false);
    }
    let mut values = vec![DbParam::Bytes(mode.to_vec())];
    values.extend(names.iter().cloned().map(DbParam::Bytes));
    let query = match connection.driver {
        DatabaseDriver::MySql => format!(
            "UPDATE {table} SET autoload=? WHERE option_name IN ({})",
            vec!["?"; names.len()].join(",")
        ),
        _ => {
            values.push(DbParam::Bytes(mode.to_vec()));
            format!(
                "UPDATE {table} SET autoload=? WHERE option_name IN ({}) AND autoload != ?",
                vec!["?"; names.len()].join(",")
            )
        }
    };
    connection
        .exec_drop_any(&query, &values)
        .map_err(|_| DbError::Query("Could not set autoload values"))?;
    Ok(connection.affected_rows() > 0)
}

fn update_option_sql(
    connection: &mut Connection,
    table: &str,
    name: &[u8],
    value: &[u8],
    autoload: Option<&[u8]>,
) -> Result<bool, DbError> {
    let mut values = vec![DbParam::Bytes(value.to_vec())];
    if let Some(mode) = autoload {
        values.push(DbParam::Bytes(mode.to_vec()));
    }
    values.push(DbParam::Bytes(name.to_vec()));
    let query = match (connection.driver, autoload) {
        (DatabaseDriver::MySql, Some(_)) => {
            format!("UPDATE {table} SET option_value=?,autoload=? WHERE option_name=?")
        }
        (DatabaseDriver::MySql, None) => {
            format!("UPDATE {table} SET option_value=? WHERE option_name=?")
        }
        (_, Some(mode)) => {
            values.push(DbParam::Bytes(value.to_vec()));
            values.push(DbParam::Bytes(mode.to_vec()));
            format!(
                "UPDATE {table} SET option_value=?,autoload=? WHERE option_name=? AND (option_value != ? OR autoload != ?)"
            )
        }
        (_, None) => {
            values.push(DbParam::Bytes(value.to_vec()));
            format!("UPDATE {table} SET option_value=? WHERE option_name=? AND option_value != ?")
        }
    };
    connection
        .exec_drop_any(&query, &values)
        .map_err(|_| DbError::Query("Could not update option row"))?;
    Ok(connection.affected_rows() > 0)
}

fn insert_option_sql(
    connection: &mut Connection,
    table: &str,
    name: &[u8],
    value: &[u8],
    autoload: &[u8],
) -> Result<bool, DbError> {
    match connection.driver {
        DatabaseDriver::MySql => {
            #[cfg(feature = "mysql")]
            connection
                .mysql_exec_drop(
                    format!(
                        "INSERT INTO {table} (option_name,option_value,autoload) VALUES (?,?,?) \
                         ON DUPLICATE KEY UPDATE option_name=VALUES(option_name),option_value=VALUES(option_value),autoload=VALUES(autoload)"
                    ),
                    (name, value, autoload),
                )
                .map_err(|_| DbError::Query("Could not add option row"))?;
            #[cfg(not(feature = "mysql"))]
            return Err(DbError::Configuration(
                "MySQL support was not compiled into this binary (enable feature `mysql`)",
            ));
        }
        DatabaseDriver::Sqlite | DatabaseDriver::Postgres => {
            connection
                .exec_drop_any(
                    &format!(
                        "INSERT INTO {table} (option_name,option_value,autoload) VALUES (?,?,?) \
                         ON CONFLICT (option_name) DO UPDATE SET option_value=EXCLUDED.option_value,autoload=EXCLUDED.autoload \
                         WHERE {table}.option_value != EXCLUDED.option_value OR {table}.autoload != EXCLUDED.autoload"
                    ),
                    &[
                        DbParam::from(name),
                        DbParam::from(value),
                        DbParam::from(autoload),
                    ],
                )
                .map_err(|_| DbError::Query("Could not add option row"))?;
        }
    }
    Ok(connection.affected_rows() > 0)
}

fn option_autoload_sql(
    connection: &mut Connection,
    table: &str,
    name: &[u8],
) -> Result<Option<Vec<u8>>, DbError> {
    connection
        .exec_first_bytes_any(
            &format!("SELECT autoload FROM {table} WHERE option_name = ?"),
            &[DbParam::from(name)],
        )
        .map_err(|_| DbError::Query("Could not read option autoload metadata"))
}
fn delete_option_sql(
    connection: &mut Connection,
    table: &str,
    name: &[u8],
) -> Result<bool, DbError> {
    connection
        .exec_drop_any(
            &format!("DELETE FROM {table} WHERE option_name = ?"),
            &[DbParam::from(name)],
        )
        .map_err(|_| DbError::Query("Could not delete option row"))?;
    Ok(connection.affected_rows() > 0)
}

#[cfg(any(test, feature = "mysql"))]
fn supported_server(version: &str) -> bool {
    let mariadb = version.contains("MariaDB");
    let version = version.strip_prefix("5.5.5-").unwrap_or(version);
    let mut parts = version.split('.');
    let major = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let minor = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    if mariadb {
        (major, minor) >= (10, 6)
    } else {
        major >= 8
    }
}

/// Parse a leading signed integer from a byte slice the way MySQL evaluates
/// `varchar_col < integer` (e.g. `"not-a-number"` -> 0, `"10junk"` -> 10).
fn mysql_leading_i64(bytes: &[u8]) -> i64 {
    let s = std::str::from_utf8(bytes).unwrap_or("").trim_start();
    let mut end = 0;
    for (idx, b) in s.bytes().enumerate() {
        if (idx == 0 && (b == b'-' || b == b'+')) || b.is_ascii_digit() {
            end = idx + 1;
        } else {
            break;
        }
    }
    s[..end].parse::<i64>().unwrap_or(0)
}

// LIKE prefixes use bound escaped underscores, matching wpdb::esc_like. Keep the
// two-table delete: orphaned value/timeout rows must survive, as in WordPress.
fn delete_expired_transient_sql(
    connection: &mut Connection,
    table: &str,
    site: bool,
    before: i64,
) -> Result<(), DbError> {
    let (like, not_like, timeout, substring) = if site {
        (
            r"\_site\_transient\_%",
            r"\_site\_transient\_timeout\_%",
            "_site_transient_timeout_",
            17,
        )
    } else {
        (
            r"\_transient\_%",
            r"\_transient\_timeout\_%",
            "_transient_timeout_",
            12,
        )
    };
    #[cfg(feature = "mysql")]
    if connection.driver == DatabaseDriver::MySql {
        return connection
            .mysql_exec_drop(
                format!(
                    "DELETE a, b FROM {table} a, {table} b WHERE a.option_name LIKE ? AND a.option_name NOT LIKE ? AND b.option_name = CONCAT(?, SUBSTRING(a.option_name, {substring})) AND b.option_value < ?"
                ),
                (like, not_like, timeout, before),
            )
            .map_err(|_| DbError::Query("Could not clean expired transient rows"));
    }
    let (_, rows) = connection
        .exec_rows_any(
            &format!(
                "SELECT a.option_name, b.option_name, b.option_value FROM {table} a, {table} b \
                 WHERE a.option_name LIKE ? AND a.option_name NOT LIKE ? \
                 AND b.option_name = CONCAT(?, SUBSTRING(a.option_name, {substring}))"
            ),
            &[
                DbParam::from(like),
                DbParam::from(not_like),
                DbParam::from(timeout),
            ],
        )
        .map_err(|_| DbError::Query("Could not inspect expired transient rows"))?;
    let mut to_delete = Vec::new();
    for row in rows {
        let val_bytes = row.get(2).and_then(|v| v.as_deref()).unwrap_or(b"");
        if mysql_leading_i64(val_bytes) < before {
            if let Some(Some(k1)) = row.first() {
                to_delete.push(DbParam::Bytes(k1.clone()));
            }
            if let Some(Some(k2)) = row.get(1) {
                to_delete.push(DbParam::Bytes(k2.clone()));
            }
        }
    }
    if !to_delete.is_empty() {
        let marks = vec!["?"; to_delete.len()].join(",");
        connection
            .exec_drop_any(
                &format!("DELETE FROM {table} WHERE option_name IN ({marks})"),
                &to_delete,
            )
            .map_err(|_| DbError::Query("Could not clean expired transient rows"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_db_version_matches_reference() {
        assert_eq!(DB_VERSION, "64486");
    }
    #[test]
    fn server_floor_handles_mariadb_compatibility_prefix() {
        for version in ["8.0.40", "9.3.0", "10.6.1-MariaDB", "5.5.5-10.11.0-MariaDB"] {
            assert!(supported_server(version));
        }
        for version in ["5.7.44", "10.5.27-MariaDB", "garbage"] {
            assert!(!supported_server(version));
        }
    }

    #[test]
    fn sql_write_and_dirty_session_classification() {
        assert!(!sql_may_write("SELECT * FROM wp_posts WHERE ID = 1"));
        assert!(!sql_may_write("  /* comment */ SELECT 1"));
        assert!(!sql_may_write("SHOW FULL TABLES"));
        assert!(!sql_may_write("SET NAMES 'utf8mb4'"));
        assert!(sql_may_write(
            "INSERT INTO wp_posts (post_title) VALUES ('hi')"
        ));
        assert!(sql_may_write("UPDATE wp_options SET option_value = 'x'"));
        assert!(sql_may_write(
            "DELETE FROM wp_comments WHERE comment_ID = 5"
        ));
        assert!(sql_may_write(
            "REPLACE INTO wp_options VALUES (1, 'a', 'b', 'on')"
        ));
        assert!(sql_may_write("TRUNCATE TABLE wp_posts"));

        assert!(!sql_may_dirty_session(
            "SELECT * FROM wp_users WHERE user_email = 'alice@example.test'"
        ));
        assert!(!sql_may_dirty_session(
            "UPDATE wp_posts SET post_title = 'ok' WHERE ID = 1"
        ));
        assert!(sql_may_dirty_session("SET @wprs_request_probe = 1"));
        assert!(sql_may_dirty_session("SET NAMES latin1"));
        assert!(sql_may_dirty_session(
            "SET SESSION sql_mode = 'STRICT_ALL_TABLES'"
        ));
        assert!(sql_may_dirty_session(
            "CREATE TEMPORARY TABLE `t` LIKE `wp_options`"
        ));
        assert!(sql_may_dirty_session("SELECT @x := 1"));
        assert!(sql_may_dirty_session("SELECT GET_LOCK('a', 0)"));
        assert!(sql_may_dirty_session("START TRANSACTION"));
    }

    #[test]
    fn rewrite_global_tables_isolates_subsite_and_preserves_literals() {
        let q1 = "SELECT * FROM wp_users WHERE ID = 1";
        assert_eq!(rewrite_global_tables(q1, "wp_", "wp_").as_ref(), q1);

        let q2 = "SELECT u.ID, m.meta_value FROM wp_2_users u \
                  JOIN `wp_2_usermeta` m ON u.ID = m.user_id \
                  WHERE m.meta_key = 'wp_2_capabilities' AND u.display_name = 'wp_2_users ü عربى'";
        let expected = "SELECT u.ID, m.meta_value FROM wp_users u \
                        JOIN `wp_usermeta` m ON u.ID = m.user_id \
                        WHERE m.meta_key = 'wp_2_capabilities' AND u.display_name = 'wp_2_users ü عربى'";
        assert_eq!(rewrite_global_tables(q2, "wp_2_", "wp_").as_ref(), expected);

        let q3 = "SELECT * FROM wp_2_posts p JOIN wp_2_blogs b ON b.blog_id = 2";
        assert_eq!(
            rewrite_global_tables(q3, "wp_2_", "wp_").as_ref(),
            "SELECT * FROM wp_2_posts p JOIN wp_blogs b ON b.blog_id = 2"
        );

        let q4 = "SELECT * FROM wp_2_sitemeta WHERE meta_key = 'site_admins'";
        assert_eq!(
            rewrite_global_tables(q4, "wp_2_", "wp_").as_ref(),
            "SELECT * FROM wp_sitemeta WHERE meta_key = 'site_admins'"
        );
    }

    #[test]
    fn multisite_and_blog_schema_generators_match_counts() {
        let blog = schema::blog_tables("wp_2_", "utf8mb4", "utf8mb4_unicode_ci").unwrap();
        assert_eq!(blog.len(), 10);
        assert!(
            blog.iter()
                .any(|s| s.starts_with("CREATE TABLE `wp_2_posts`"))
        );
        assert!(
            blog.iter()
                .any(|s| s.starts_with("CREATE TABLE `wp_2_options`"))
        );
        assert!(!blog.iter().any(|s| s.contains("`wp_2_users`")));
        assert!(!blog.iter().any(|s| s.contains("`wp_2_usermeta`")));

        let ms = schema::multisite_global_tables("wp_", "utf8mb4", "utf8mb4_unicode_ci").unwrap();
        assert_eq!(ms.len(), 6);
        for tbl in schema::MS_GLOBAL_TABLES {
            assert!(
                ms.iter()
                    .any(|s| s.starts_with(&format!("CREATE TABLE `wp_{tbl}`"))),
                "missing table {tbl}"
            );
        }
    }
}

/// A bound wpdb field value: `%s` bytes or `%d` integer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    Text(Vec<u8>),
    Int(i64),
}
impl Field {
    pub fn text(value: impl AsRef<[u8]>) -> Self {
        Self::Text(value.as_ref().to_vec())
    }
}
fn identifier(name: &str) -> Result<String, DbError> {
    if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        return Err(DbError::Configuration("Invalid column identifier"));
    }
    Ok(format!("`{name}`"))
}
fn identifiers(fields: &[(&str, Field)]) -> Result<String, DbError> {
    if fields.is_empty() {
        return Err(DbError::Query("Refusing an empty insert"));
    }
    Ok(fields
        .iter()
        .map(|(name, _)| identifier(name))
        .collect::<Result<Vec<_>, _>>()?
        .join(","))
}
fn assignments(fields: &[(&str, Field)], separator: &str) -> Result<String, DbError> {
    Ok(fields
        .iter()
        .map(|(name, _)| identifier(name).map(|name| format!("{name} = ?")))
        .collect::<Result<Vec<_>, _>>()?
        .join(separator))
}
fn assignments_where(fields: &[(&str, Field)]) -> Result<String, DbError> {
    assignments(fields, " AND ")
}
fn db_params(fields: &[(&str, Field)]) -> Vec<DbParam> {
    fields
        .iter()
        .map(|(_, value)| match value {
            Field::Text(bytes) => DbParam::Bytes(bytes.clone()),
            Field::Int(value) => DbParam::Int(*value),
        })
        .collect()
}

/// class-wpdb.php::_real_escape with mysqli_real_escape_string semantics for
/// the utf8mb4/utf8 connection charsets: NUL, LF, CR, backslash, quotes and
/// Ctrl-Z are backslash-escaped. Callers quote the result themselves.
pub fn esc_sql(value: &[u8]) -> Vec<u8> {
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

#[cfg(feature = "mysql")]
fn text_value(value: mysql::Value) -> Result<Option<Vec<u8>>, DbError> {
    match value {
        mysql::Value::Bytes(bytes) => Ok(Some(bytes)),
        mysql::Value::Int(value) => Ok(Some(value.to_string().into_bytes())),
        mysql::Value::UInt(value) => Ok(Some(value.to_string().into_bytes())),
        mysql::Value::NULL => Ok(None),
        _ => Err(DbError::Query("Unsupported result column type")),
    }
}

/// When executing on a multisite sub-site (`prefix != base_prefix`, e.g. `wp_2_`
/// vs `wp_`), rewrite unquoted table references to the 8 WordPress global tables
/// (`wp_2_users` -> `wp_users`, `wp_2_usermeta` -> `wp_usermeta`, etc.) while
/// leaving string literals (like `'wp_2_capabilities'`) and blog tables untouched.
pub fn rewrite_global_tables<'a>(
    sql: &'a str,
    prefix: &str,
    base_prefix: &str,
) -> std::borrow::Cow<'a, str> {
    if prefix == base_prefix || prefix.is_empty() || !sql.contains(prefix) {
        return std::borrow::Cow::Borrowed(sql);
    }
    let bytes = sql.as_bytes();
    let pbytes = prefix.as_bytes();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out = String::with_capacity(sql.len());
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut changed = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\\' && i + 1 < bytes.len() {
                out.push('\\');
                i += 1;
                let ch = sql[i..].chars().next().expect("valid utf8 boundary");
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
            if b == b'\'' {
                out.push('\'');
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    out.push('\'');
                    i += 2;
                } else {
                    in_single = false;
                    i += 1;
                }
                continue;
            }
            let ch = sql[i..].chars().next().expect("valid utf8 boundary");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if in_double {
            if b == b'\\' && i + 1 < bytes.len() {
                out.push('\\');
                i += 1;
                let ch = sql[i..].chars().next().expect("valid utf8 boundary");
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
            if b == b'"' {
                out.push('"');
                in_double = false;
                i += 1;
                continue;
            }
            let ch = sql[i..].chars().next().expect("valid utf8 boundary");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b == b'\'' {
            in_single = true;
            out.push('\'');
            i += 1;
            continue;
        }
        if b == b'"' {
            in_double = true;
            out.push('"');
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(pbytes) && (i == 0 || !is_ident(bytes[i - 1])) {
            let after_prefix = i + pbytes.len();
            let mut matched = None;
            for &table in schema::GLOBAL_TABLES {
                let tbytes = table.as_bytes();
                if bytes[after_prefix..].starts_with(tbytes) {
                    let end = after_prefix + tbytes.len();
                    if end == bytes.len() || !is_ident(bytes[end]) {
                        matched = Some((table, end));
                        break;
                    }
                }
            }
            if let Some((table, end)) = matched {
                out.push_str(base_prefix);
                out.push_str(table);
                i = end;
                changed = true;
                continue;
            }
        }
        // Copy UTF-8 char intact.
        let ch = sql[i..].chars().next().expect("valid utf8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    if changed {
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(sql)
    }
}

impl Database {
    /// wpdb::get_col for SQL built by core query classes (WP_Query and
    /// friends) with every value already escaped or integer-cast, as wpdb does.
    pub fn query_column(
        &self,
        connection: &mut Connection,
        sql: &str,
    ) -> Result<Vec<Vec<u8>>, DbError> {
        if sql.contains('\0') {
            // wpdb::query() fails on invalid UTF-8; see wprs_query::sql_text.
            return Ok(Vec::new());
        }
        let sql = rewrite_global_tables(sql, &self.prefix, &self.base_prefix);
        let (_, rows) = connection
            .exec_rows_any(sql.as_ref(), &[])
            .map_err(|_| DbError::Query("Could not run core query"))?;
        Ok(rows
            .into_iter()
            .map(|mut row| {
                if row.is_empty() {
                    Vec::new()
                } else {
                    row.swap_remove(0).unwrap_or_default()
                }
            })
            .collect())
    }

    /// wpdb::query() for a write statement built from core SQL; returns
    /// affected-row count.
    pub fn execute(&self, connection: &mut Connection, sql: &str) -> Result<u64, DbError> {
        if sql.contains('\0') {
            return Err(DbError::Query("Refusing SQL with a NUL byte"));
        }
        let sql = rewrite_global_tables(sql, &self.prefix, &self.base_prefix);
        connection
            .exec_drop_any(sql.as_ref(), &[])
            .map_err(|_| DbError::Query("Could not run core statement"))?;
        Ok(connection.affected_rows())
    }

    /// wpdb::get_results(ARRAY_A) for core query SQL. NULL columns are None.
    #[allow(clippy::type_complexity)]
    pub fn query_rows(
        &self,
        connection: &mut Connection,
        sql: &str,
    ) -> Result<Vec<Vec<(String, Option<Vec<u8>>)>>, DbError> {
        if sql.contains('\0') {
            // wpdb::query() fails on invalid UTF-8; see wprs_query::sql_text.
            return Ok(Vec::new());
        }
        let sql = rewrite_global_tables(sql, &self.prefix, &self.base_prefix);
        let (names, rows) = connection
            .exec_rows_any(sql.as_ref(), &[])
            .map_err(|_| DbError::Query("Could not run core query"))?;
        Ok(rows
            .into_iter()
            .map(|row| names.iter().cloned().zip(row).collect())
            .collect())
    }
}

/// One statement's outcome, as mysqli reports it to wpdb::query().
#[derive(Debug, Clone, Default)]
pub struct RawOutcome {
    /// Column names of the result set (empty for statements without one).
    pub columns: Vec<String>,
    /// Rows of text values; NULL is None.
    pub rows: Vec<Vec<Option<Vec<u8>>>>,
    /// Whether the statement produced a result set.
    pub has_result_set: bool,
    /// mysqli_affected_rows()
    pub affected: u64,
    /// mysqli_insert_id()
    pub insert_id: u64,
}

/// A server error: mysqli_errno() and mysqli_error().
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerError {
    pub code: u16,
    pub message: String,
}

impl Database {
    /// Runs one statement as mysqli_query() would for wpdb::_do_query().
    pub fn raw_query(
        &self,
        connection: &mut Connection,
        sql: &[u8],
    ) -> Result<RawOutcome, ServerError> {
        if connection.driver != DatabaseDriver::MySql {
            let text = String::from_utf8_lossy(sql);
            let rewritten = rewrite_global_tables(text.as_ref(), &self.prefix, &self.base_prefix);
            return connection
                .run_non_mysql(rewritten.as_ref(), &[])
                .map(|o| RawOutcome {
                    columns: o.columns,
                    rows: o.rows,
                    has_result_set: o.has_result_set,
                    affected: o.affected,
                    insert_id: o.insert_id,
                })
                .map_err(|(code, message)| ServerError { code, message });
        }
        #[cfg(not(feature = "mysql"))]
        {
            Err(ServerError {
                code: 2006,
                message: "MySQL support was not compiled into this binary (enable feature `mysql`)"
                    .to_owned(),
            })
        }
        #[cfg(feature = "mysql")]
        {
            let server = |e: mysql::Error| match e {
                mysql::Error::MySqlError(e) => ServerError {
                    code: e.code,
                    message: e.message,
                },
                other => ServerError {
                    code: 2006,
                    message: other.to_string(),
                },
            };
            match std::str::from_utf8(sql) {
                Ok(text) => {
                    connection.record(text);
                    let outcome = match connection
                        .ensure_mysql()
                        .and_then(|conn| conn.query_iter(text))
                    {
                        Ok(res) => collect_outcome(res).map_err(server),
                        Err(e) => Err(server(e)),
                    };
                    if outcome.is_err() {
                        connection.dirty_session = true;
                    }
                    if let Some(observer) = &connection.write_observer
                        && sql_may_write(text)
                    {
                        observer(text);
                    }
                    outcome
                }
                Err(_) => {
                    let (text, _) = split_invalid_literals(sql);
                    connection.record(&text);
                    let outcome = match connection
                        .ensure_mysql()
                        .and_then(|conn| conn.query_iter(&text))
                    {
                        Ok(res) => collect_outcome(res).map_err(server),
                        Err(e) => Err(server(e)),
                    };
                    if outcome.is_err() {
                        connection.dirty_session = true;
                    }
                    if let Some(observer) = &connection.write_observer
                        && sql_may_write(&text)
                    {
                        observer(&text);
                    }
                    outcome
                }
            }
        }
    }
}

/// Reads one statement's result as mysqli does: affected rows and insert id
/// of the statement, then the text of every row.
#[cfg(feature = "mysql")]
fn collect_outcome<P: mysql::prelude::Protocol>(
    mut result: mysql::QueryResult<'_, '_, '_, P>,
) -> Result<RawOutcome, mysql::Error> {
    let mut outcome = RawOutcome {
        affected: result.affected_rows(),
        insert_id: result.last_insert_id().unwrap_or(0),
        ..RawOutcome::default()
    };
    if let Some(set) = result.iter() {
        let columns: Vec<String> = set
            .columns()
            .as_ref()
            .iter()
            .map(|c| c.name_str().into_owned())
            .collect();
        outcome.has_result_set = !columns.is_empty();
        outcome.columns = columns;
        for row in set {
            let values = row?
                .unwrap()
                .into_iter()
                .map(|value| match value {
                    mysql::Value::NULL => None,
                    mysql::Value::Bytes(b) => Some(b),
                    mysql::Value::Int(n) => Some(n.to_string().into_bytes()),
                    mysql::Value::UInt(n) => Some(n.to_string().into_bytes()),
                    other => Some(other.as_sql(true).trim_matches('\'').as_bytes().to_vec()),
                })
                .collect();
            outcome.rows.push(values);
        }
    }
    drop(result);
    Ok(outcome)
}

/// Splits `sql` into UTF-8 text with a `?` for each quoted literal that is
/// not UTF-8, and the unescaped bytes of those literals. Bytes outside a
/// literal that are not UTF-8 are replaced, as no statement can carry them.
#[cfg(feature = "mysql")]
fn split_invalid_literals(sql: &[u8]) -> (String, Vec<Vec<u8>>) {
    let mut text: Vec<u8> = Vec::with_capacity(sql.len());
    let mut params = Vec::new();
    let mut at = 0;
    while at < sql.len() {
        let quote = sql[at];
        if quote != b'\'' && quote != b'"' {
            text.push(quote);
            at += 1;
            continue;
        }
        let start = at;
        let mut value = Vec::new();
        at += 1;
        let mut closed = false;
        while at < sql.len() {
            let b = sql[at];
            if b == b'\\' && at + 1 < sql.len() {
                let next = sql[at + 1];
                match next {
                    b'0' => value.push(0),
                    b'b' => value.push(8),
                    b'n' => value.push(b'\n'),
                    b'r' => value.push(b'\r'),
                    b't' => value.push(b'\t'),
                    b'Z' => value.push(26),
                    b'%' | b'_' => value.extend_from_slice(&[b'\\', next]),
                    other => value.push(other),
                }
                at += 2;
            } else if b == quote && sql.get(at + 1) == Some(&quote) {
                value.push(quote);
                at += 2;
            } else if b == quote {
                at += 1;
                closed = true;
                break;
            } else {
                value.push(b);
                at += 1;
            }
        }
        if closed && std::str::from_utf8(&value).is_err() {
            text.extend_from_slice(b"_binary X'");
            for b in &value {
                text.extend_from_slice(format!("{b:02X}").as_bytes());
            }
            text.push(b'\'');
            params.push(value);
        } else {
            text.extend_from_slice(&sql[start..at]);
        }
    }
    (String::from_utf8_lossy(&text).into_owned(), params)
}
