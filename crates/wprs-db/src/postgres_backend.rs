//! PostgreSQL backend for `wprs-db` using `tokio-postgres` + pure-Rust `rustls` TLS.
//!
//! Runs async I/O on a dedicated internal Tokio runtime so synchronous `wprs-db`
//! calls work safely from any thread — including inside `#[tokio::main]` (`wprs install`,
//! `wprs serve` boot, `wprs wp`), Rayon worker threads, and unit tests.
//!
//! Ready out-of-the-box for Neon (Vercel Postgres), Supabase, AWS RDS, Cloud SQL,
//! and self-hosted PostgreSQL 14+.

use crate::DbError;
use crate::dialect::{
    DatabaseDriver, TranslatedSql, canonical_pg_column_name, pg_explicit_pk_insert_table, translate,
};
use crate::params::{DbParam, QueryOutcome};
use rustls::{ClientConfig as RustlsConfig, RootCertStore};
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Condvar, Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};
use tokio::runtime::{Builder as RtBuilder, Handle, Runtime};
use tokio_postgres::{
    Client, Config as PgConfig, NoTls, Row as PgRow, Statement,
    config::SslMode as TokioSslMode,
    types::{FromSql, ToSql, Type},
};
use tokio_postgres_rustls::MakeRustlsConnect;
use url::Url;

/// Maximum prepared statements cached per pooled PostgreSQL connection.
const PG_STMT_CACHE_CAPACITY: usize = 256;
/// Maximum cached MySQL->PostgreSQL SQL translations per pooled connection.
const MAX_TRANSLATE_CACHE_ENTRIES: usize = 512;
/// Skip caching translations and prepared statements for very large literal bulk SQL.
const MAX_TRANSLATE_CACHE_SQL_LEN: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PgSslMode {
    Disable,
    Prefer,
    Require,
}

fn pg_runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        RtBuilder::new_multi_thread()
            .worker_threads(2)
            .thread_name("wprs-pg-io")
            .enable_all()
            .build()
            .expect("failed to start wprs postgres IO runtime")
    })
}

/// Drive a PostgreSQL future synchronously without ever panicking when called
/// from inside an outer Tokio runtime (e.g. `#[tokio::main]` during boot/install).
fn run_pg<F, T>(fut: F) -> T
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    if Handle::try_current().is_err() {
        pg_runtime().block_on(fut)
    } else {
        let (tx, rx) = mpsc::sync_channel(1);
        pg_runtime().spawn(async move {
            let _ = tx.send(fut.await);
        });
        rx.recv().expect("wprs postgres IO task dropped")
    }
}

struct PooledRawPostgres {
    client: Arc<Client>,
    translate_cache: HashMap<String, Arc<TranslatedSql>>,
    stmt_cache: Arc<Mutex<HashMap<String, Statement>>>,
    last_used: Instant,
}

impl PooledRawPostgres {
    fn new(client: Arc<Client>) -> Self {
        Self {
            client,
            translate_cache: HashMap::with_capacity(64),
            stmt_cache: Arc::new(Mutex::new(HashMap::with_capacity(64))),
            last_used: Instant::now(),
        }
    }

    fn translate_cached(&mut self, original_sql: &str) -> Arc<TranslatedSql> {
        translate_cached_in_map(&mut self.translate_cache, original_sql)
    }
}

fn translate_cached_in_map(
    cache: &mut HashMap<String, Arc<TranslatedSql>>,
    original_sql: &str,
) -> Arc<TranslatedSql> {
    if original_sql.len() <= MAX_TRANSLATE_CACHE_SQL_LEN {
        if let Some(hit) = cache.get(original_sql) {
            return Arc::clone(hit);
        }
        let translated = Arc::new(translate(original_sql, DatabaseDriver::Postgres));
        if cache.len() >= MAX_TRANSLATE_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(original_sql.to_owned(), Arc::clone(&translated));
        return translated;
    }
    Arc::new(translate(original_sql, DatabaseDriver::Postgres))
}

fn insert_bounded_stmt<V>(cache: &mut HashMap<String, V>, sql: &str, value: V) {
    if sql.len() > MAX_TRANSLATE_CACHE_SQL_LEN {
        return;
    }
    if cache.len() >= PG_STMT_CACHE_CAPACITY && !cache.contains_key(sql) {
        cache.clear();
    }
    cache.insert(sql.to_owned(), value);
}

#[inline]
fn clear_stmt_cache(stmt_cache: &Mutex<HashMap<String, Statement>>) {
    if let Ok(mut guard) = stmt_cache.lock() {
        guard.clear();
    }
}

async fn prepare_cached(
    client: &Client,
    stmt_cache: &Mutex<HashMap<String, Statement>>,
    sql: &str,
) -> Result<Statement, tokio_postgres::Error> {
    if sql.len() <= MAX_TRANSLATE_CACHE_SQL_LEN
        && let Ok(guard) = stmt_cache.lock()
        && let Some(stmt) = guard.get(sql)
    {
        return Ok(stmt.clone());
    }
    let stmt = match client.prepare(sql).await {
        Ok(stmt) => stmt,
        Err(err) => {
            clear_stmt_cache(stmt_cache);
            return Err(err);
        }
    };
    if sql.len() <= MAX_TRANSLATE_CACHE_SQL_LEN
        && let Ok(mut guard) = stmt_cache.lock()
    {
        insert_bounded_stmt(&mut guard, sql, stmt.clone());
    }
    Ok(stmt)
}

#[derive(Clone)]
pub struct PostgresPool {
    inner: Arc<PostgresPoolInner>,
}

struct PostgresPoolInner {
    pg_config: PgConfig,
    ssl_mode: PgSslMode,
    max_conns: usize,
    timeout: Duration,
    idle: Mutex<Vec<PooledRawPostgres>>,
    checked_out: Mutex<usize>,
    available: Condvar,
}

fn shared_rustls_config() -> RustlsConfig {
    static TLS: OnceLock<RustlsConfig> = OnceLock::new();
    TLS.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        RustlsConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth()
    })
    .clone()
}

fn host_implies_tls(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h.ends_with(".neon.tech")
        || h.ends_with(".supabase.co")
        || h.ends_with(".supabase.com")
        || h.ends_with(".rds.amazonaws.com")
        || h.ends_with(".cockroachlabs.cloud")
        || h.ends_with(".aivencloud.com")
        || h.ends_with(".render.com")
        || h.ends_with(".railway.app")
}

/// Build a `tokio_postgres::Config` + `PgSslMode` from either a connection URL or discrete fields.
#[allow(clippy::too_many_arguments)]
pub fn build_pg_config(
    url: Option<&str>,
    host: &str,
    port: u16,
    name: &str,
    user: &str,
    password: &str,
    ssl_mode_override: Option<&str>,
    timeout: Duration,
) -> Result<(PgConfig, PgSslMode), DbError> {
    let mut cfg = PgConfig::new();
    cfg.connect_timeout(timeout);
    cfg.application_name("wprs");

    let mut ssl_mode = match ssl_mode_override.map(str::to_ascii_lowercase).as_deref() {
        Some("disable") => Some(PgSslMode::Disable),
        Some("prefer") => Some(PgSslMode::Prefer),
        Some("require" | "verify-ca" | "verify-full") => Some(PgSslMode::Require),
        Some(_) => {
            return Err(DbError::Configuration(
                "Invalid database ssl_mode; use disable, prefer, or require",
            ));
        }
        None => None,
    };

    if let Some(raw_url) = url.filter(|u| !u.is_empty()) {
        let parsed = Url::parse(raw_url)
            .map_err(|_| DbError::Configuration("Invalid PostgreSQL connection URL"))?;
        if let Some(h) = parsed.host_str() {
            cfg.host(h);
            if ssl_mode.is_none() && host_implies_tls(h) {
                ssl_mode = Some(PgSslMode::Require);
            }
        } else {
            return Err(DbError::Configuration("PostgreSQL URL is missing a host"));
        }
        cfg.port(parsed.port().unwrap_or(5432));
        let u = percent_decode(parsed.username());
        if !u.is_empty() {
            cfg.user(&u);
        }
        if let Some(pw) = parsed.password() {
            cfg.password(percent_decode(pw));
        }
        let db = parsed.path().trim_start_matches('/');
        if !db.is_empty() {
            cfg.dbname(percent_decode(db));
        }
        for (k, v) in parsed.query_pairs() {
            match k.as_ref() {
                "sslmode" => match v.to_ascii_lowercase().as_str() {
                    "disable" => ssl_mode = Some(PgSslMode::Disable),
                    "prefer" | "allow" => ssl_mode = Some(PgSslMode::Prefer),
                    "require" | "verify-ca" | "verify-full" => ssl_mode = Some(PgSslMode::Require),
                    _ => {}
                },
                "options" => {
                    cfg.options(v.as_ref());
                }
                "application_name" => {
                    cfg.application_name(v.as_ref());
                }
                _ => {}
            }
        }
    } else {
        if host.is_empty() || name.is_empty() || user.is_empty() {
            return Err(DbError::Configuration(
                "PostgreSQL host, name, and user (or url) must be configured",
            ));
        }
        cfg.host(host);
        cfg.port(if port == 0 { 5432 } else { port });
        cfg.dbname(name);
        cfg.user(user);
        if !password.is_empty() {
            cfg.password(password);
        }
        if ssl_mode.is_none() && host_implies_tls(host) {
            ssl_mode = Some(PgSslMode::Require);
        }
    }

    let final_ssl = ssl_mode.unwrap_or(PgSslMode::Prefer);
    Ok((cfg, final_ssl))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn connect_pg_client(cfg: &PgConfig, ssl_mode: PgSslMode) -> Result<Arc<Client>, DbError> {
    let mut cfg = cfg.clone();
    run_pg(async move {
        let client: Result<Arc<Client>, DbError> = match ssl_mode {
            PgSslMode::Disable => {
                cfg.ssl_mode(TokioSslMode::Disable);
                let (client, conn) = cfg.connect(NoTls).await.map_err(|_| DbError::Connection)?;
                tokio::spawn(async move {
                    let _ = conn.await;
                });
                Ok(Arc::new(client))
            }
            PgSslMode::Require => {
                cfg.ssl_mode(TokioSslMode::Require);
                let tls = MakeRustlsConnect::new(shared_rustls_config());
                let (client, conn) = cfg.connect(tls).await.map_err(|_| DbError::Connection)?;
                tokio::spawn(async move {
                    let _ = conn.await;
                });
                Ok(Arc::new(client))
            }
            PgSslMode::Prefer => {
                // Delegate Prefer negotiation to tokio-postgres's native SslMode::Prefer:
                // it falls back to plaintext ONLY when the PostgreSQL server explicitly
                // declines SSL negotiation ('N' reply to SSLRequest), and NEVER silently
                // downgrades on TLS handshake or certificate verification failures.
                cfg.ssl_mode(TokioSslMode::Prefer);
                let tls = MakeRustlsConnect::new(shared_rustls_config());
                let (client, conn) = cfg.connect(tls).await.map_err(|_| DbError::Connection)?;
                tokio::spawn(async move {
                    let _ = conn.await;
                });
                Ok(Arc::new(client))
            }
        };
        let client = client?;
        // Translated statements quote literals as '...' with only '' doubled
        // and backslashes left as data, which is only correct with standard
        // conforming strings. That is the server default, but a database or
        // role can turn it off.
        client
            .batch_execute("SET standard_conforming_strings = on")
            .await
            .map_err(|_| DbError::Connection)?;
        Ok(client)
    })
}

impl PostgresPool {
    pub fn new(
        pg_config: PgConfig,
        ssl_mode: PgSslMode,
        max_conns: usize,
        timeout: Duration,
    ) -> Result<Self, DbError> {
        let initial = connect_pg_client(&pg_config, ssl_mode)?;
        Ok(Self {
            inner: Arc::new(PostgresPoolInner {
                pg_config,
                ssl_mode,
                max_conns: max_conns.max(1),
                timeout,
                idle: Mutex::new(vec![PooledRawPostgres::new(initial)]),
                checked_out: Mutex::new(0),
                available: Condvar::new(),
            }),
        })
    }

    pub fn get(&self) -> Result<PostgresPooledConn, DbError> {
        let deadline = Instant::now() + self.inner.timeout;
        let mut checked_out = self
            .inner
            .checked_out
            .lock()
            .map_err(|_| DbError::Connection)?;
        loop {
            let popped = self.inner.idle.lock().ok().and_then(|mut idle| idle.pop());
            if let Some(pooled) = popped {
                let stale = pooled.last_used.elapsed() >= Duration::from_secs(30);
                let healthy = if pooled.client.is_closed() {
                    false
                } else if stale {
                    let c = Arc::clone(&pooled.client);
                    run_pg(async move { c.simple_query("SELECT 1").await.is_ok() })
                } else {
                    true
                };
                if !healthy {
                    drop(pooled);
                    continue;
                }
                *checked_out += 1;
                return Ok(PostgresPooledConn {
                    conn: Some(pooled),
                    pool: Arc::clone(&self.inner),
                    dirty: false,
                });
            }
            if *checked_out < self.inner.max_conns {
                *checked_out += 1;
                drop(checked_out);
                match connect_pg_client(&self.inner.pg_config, self.inner.ssl_mode) {
                    Ok(client) => {
                        return Ok(PostgresPooledConn {
                            conn: Some(PooledRawPostgres::new(client)),
                            pool: Arc::clone(&self.inner),
                            dirty: false,
                        });
                    }
                    Err(e) => {
                        if let Ok(mut co) = self.inner.checked_out.lock() {
                            *co = co.saturating_sub(1);
                            self.inner.available.notify_one();
                        }
                        return Err(e);
                    }
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(DbError::Connection);
            }
            let (guard, wait_res) = self
                .inner
                .available
                .wait_timeout(checked_out, deadline - now)
                .map_err(|_| DbError::Connection)?;
            checked_out = guard;
            if wait_res.timed_out() {
                return Err(DbError::Connection);
            }
        }
    }
}

pub struct PostgresPooledConn {
    conn: Option<PooledRawPostgres>,
    pool: Arc<PostgresPoolInner>,
    dirty: bool,
}

impl Drop for PostgresPooledConn {
    fn drop(&mut self) {
        if let Some(mut pooled) = self.conn.take()
            && !pooled.client.is_closed()
        {
            if self.dirty {
                // `DISCARD ALL` deallocates server-side prepared statements, so
                // clear the per-connection prepared statement cache too.
                clear_stmt_cache(&pooled.stmt_cache);
                let c = Arc::clone(&pooled.client);
                let ok =
                    run_pg(async move { c.simple_query("ROLLBACK; DISCARD ALL;").await.is_ok() });
                if !ok {
                    // Drop the dirty connection rather than returning un-reset session state.
                    drop(pooled);
                    if let Ok(mut co) = self.pool.checked_out.lock() {
                        *co = co.saturating_sub(1);
                        self.pool.available.notify_one();
                    }
                    return;
                }
            }
            if !pooled.client.is_closed()
                && let Ok(mut idle) = self.pool.idle.lock()
            {
                pooled.last_used = Instant::now();
                idle.push(pooled);
            }
        }
        if let Ok(mut co) = self.pool.checked_out.lock() {
            *co = co.saturating_sub(1);
            self.pool.available.notify_one();
        }
    }
}

/// Owned typed parameter ready to pass as `&(dyn ToSql + Sync)`.
enum PgBoxedParam {
    Null,
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
}

impl PgBoxedParam {
    fn as_to_sql(&self) -> &(dyn ToSql + Sync) {
        match self {
            Self::Null => &None::<String>,
            Self::I16(v) => v,
            Self::I32(v) => v,
            Self::I64(v) => v,
            Self::F32(v) => v,
            Self::F64(v) => v,
            Self::Bool(v) => v,
            Self::Text(v) => v,
            Self::Bytes(v) => v,
        }
    }
}

fn adapt_pg_param(param: &DbParam, expected: &Type) -> PgBoxedParam {
    let as_str = |p: &DbParam| -> Option<String> {
        match p {
            DbParam::Null => None,
            DbParam::Int(n) => Some(n.to_string()),
            DbParam::Text(s) => Some(s.replace('\0', "")),
            DbParam::Bytes(b) => Some(String::from_utf8_lossy(b).replace('\0', "")),
        }
    };
    let as_i64 = |p: &DbParam| -> Option<i64> {
        match p {
            DbParam::Null => None,
            DbParam::Int(n) => Some(*n),
            DbParam::Text(s) => s.trim().parse::<i64>().ok().or(Some(0)),
            DbParam::Bytes(b) => std::str::from_utf8(b)
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok())
                .or(Some(0)),
        }
    };

    if matches!(param, DbParam::Null) {
        return PgBoxedParam::Null;
    }

    match *expected {
        Type::INT2 => PgBoxedParam::I16(as_i64(param).unwrap_or(0) as i16),
        Type::INT4 => PgBoxedParam::I32(as_i64(param).unwrap_or(0) as i32),
        Type::INT8 => PgBoxedParam::I64(as_i64(param).unwrap_or(0)),
        Type::FLOAT4 => {
            let v = as_str(param)
                .and_then(|s| s.trim().parse::<f32>().ok())
                .unwrap_or(0.0);
            PgBoxedParam::F32(v)
        }
        Type::FLOAT8 => {
            let v = as_str(param)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .unwrap_or(0.0);
            PgBoxedParam::F64(v)
        }
        Type::BOOL => {
            let b = match param {
                DbParam::Int(n) => *n != 0,
                _ => {
                    let s = as_str(param).unwrap_or_default();
                    !s.is_empty() && s != "0" && !s.eq_ignore_ascii_case("false")
                }
            };
            PgBoxedParam::Bool(b)
        }
        Type::BYTEA => match param {
            DbParam::Bytes(b) => PgBoxedParam::Bytes(b.clone()),
            DbParam::Text(s) => PgBoxedParam::Bytes(s.as_bytes().to_vec()),
            DbParam::Int(n) => PgBoxedParam::Bytes(n.to_string().into_bytes()),
            DbParam::Null => PgBoxedParam::Null,
        },
        _ => PgBoxedParam::Text(as_str(param).unwrap_or_default()),
    }
}

/// Minimal zero-dependency decoder for PostgreSQL binary `NUMERIC` wire format
/// (used for `SUM(bigint)`, `AVG(...)`, and `DECIMAL`/`NUMERIC` columns).
struct PgNumeric(String);

impl<'a> FromSql<'a> for PgNumeric {
    fn from_sql(
        _ty: &Type,
        raw: &'a [u8],
    ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        decode_pg_numeric(raw)
            .map(PgNumeric)
            .ok_or_else(|| "invalid PostgreSQL numeric wire payload".into())
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::NUMERIC
    }
}

fn decode_pg_numeric(raw: &[u8]) -> Option<String> {
    if raw.len() < 8 {
        return None;
    }
    let ndigits = u16::from_be_bytes([raw[0], raw[1]]) as usize;
    let weight = i16::from_be_bytes([raw[2], raw[3]]) as i32;
    let sign = u16::from_be_bytes([raw[4], raw[5]]);
    let dscale = u16::from_be_bytes([raw[6], raw[7]]) as usize;

    match sign {
        0xC000 => return Some("NaN".to_owned()),
        0xD000 => return Some("Infinity".to_owned()),
        0xF000 => return Some("-Infinity".to_owned()),
        0x0000 | 0x4000 => {}
        _ => return None,
    }
    if raw.len() < 8 + ndigits * 2 {
        return None;
    }
    let mut digits = Vec::with_capacity(ndigits);
    for i in 0..ndigits {
        let off = 8 + i * 2;
        digits.push(u16::from_be_bytes([raw[off], raw[off + 1]]));
    }

    let digit_at_place = |place: i32| -> u16 {
        let k = weight - place;
        if k >= 0 && (k as usize) < digits.len() {
            digits[k as usize]
        } else {
            0
        }
    };

    let mut out = String::new();
    if sign == 0x4000 && (!digits.is_empty() || dscale > 0) {
        out.push('-');
    }

    if ndigits == 0 || weight < 0 {
        out.push('0');
    } else {
        for p in (0..=weight).rev() {
            let d = digit_at_place(p);
            if p == weight {
                out.push_str(&d.to_string());
            } else {
                out.push_str(&format!("{d:04}"));
            }
        }
    }

    if dscale > 0 {
        out.push('.');
        let frac_groups = dscale.div_ceil(4) as i32;
        let mut frac = String::with_capacity((frac_groups as usize) * 4);
        for g in 1..=frac_groups {
            let d = digit_at_place(-g);
            frac.push_str(&format!("{d:04}"));
        }
        out.push_str(&frac[..dscale]);
    }
    Some(out)
}

fn pg_cell_to_bytes(row: &PgRow, idx: usize) -> Option<Vec<u8>> {
    let ty = row.columns()[idx].type_();
    match *ty {
        Type::INT2 => row
            .try_get::<_, Option<i16>>(idx)
            .ok()
            .flatten()
            .map(|v| v.to_string().into_bytes()),
        Type::INT4 => row
            .try_get::<_, Option<i32>>(idx)
            .ok()
            .flatten()
            .map(|v| v.to_string().into_bytes()),
        Type::INT8 => row
            .try_get::<_, Option<i64>>(idx)
            .ok()
            .flatten()
            .map(|v| v.to_string().into_bytes()),
        Type::FLOAT4 => row
            .try_get::<_, Option<f32>>(idx)
            .ok()
            .flatten()
            .map(|v| v.to_string().into_bytes()),
        Type::FLOAT8 => row
            .try_get::<_, Option<f64>>(idx)
            .ok()
            .flatten()
            .map(|v| v.to_string().into_bytes()),
        Type::NUMERIC => row
            .try_get::<_, Option<PgNumeric>>(idx)
            .ok()
            .flatten()
            .map(|v| v.0.into_bytes()),
        Type::BOOL => row
            .try_get::<_, Option<bool>>(idx)
            .ok()
            .flatten()
            .map(|v| if v { b"1".to_vec() } else { b"0".to_vec() }),
        Type::BYTEA => row.try_get::<_, Option<Vec<u8>>>(idx).ok().flatten(),
        Type::OID => row
            .try_get::<_, Option<u32>>(idx)
            .ok()
            .flatten()
            .map(|v| v.to_string().into_bytes()),
        _ => row
            .try_get::<_, Option<String>>(idx)
            .ok()
            .flatten()
            .map(String::into_bytes),
    }
}

fn map_pg_err(e: tokio_postgres::Error) -> (u16, String) {
    let code = if let Some(db) = e.as_db_error() {
        match db.code().code() {
            "23505" => 1062, // unique_violation -> MySQL ER_DUP_ENTRY
            "42P01" => 1146, // undefined_table -> MySQL ER_NO_SUCH_TABLE
            "42703" => 1054, // undefined_column -> MySQL ER_BAD_FIELD_ERROR
            _ => 1064,
        }
    } else {
        2006
    };
    (code, e.to_string())
}

impl PostgresPooledConn {
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn execute_translated(
        &mut self,
        original_sql: &str,
        params: &[DbParam],
        last_found_rows: u64,
        last_insert_id: u64,
    ) -> Result<QueryOutcome, (u16, String)> {
        let pooled = self.conn.as_mut().ok_or((2006, "Postgres closed".into()))?;
        let translated = pooled.translate_cached(original_sql);
        match translated.as_ref() {
            TranslatedSql::FoundRows => Ok(QueryOutcome {
                columns: vec!["FOUND_ROWS()".to_owned()],
                rows: vec![vec![Some(last_found_rows.to_string().into_bytes())]],
                has_result_set: true,
                affected: 0,
                insert_id: last_insert_id,
                found_rows: None,
            }),
            TranslatedSql::LastInsertId { alias } => Ok(QueryOutcome {
                columns: vec![alias.clone()],
                rows: vec![vec![Some(last_insert_id.to_string().into_bytes())]],
                has_result_set: true,
                affected: 0,
                insert_id: last_insert_id,
                found_rows: None,
            }),
            TranslatedSql::Multi(_) => {
                clear_stmt_cache(&pooled.stmt_cache);
                let client = Arc::clone(&pooled.client);
                let stmt_cache = Arc::clone(&pooled.stmt_cache);
                let translated = Arc::clone(&translated);
                run_pg(async move {
                    let TranslatedSql::Multi(stmts) = translated.as_ref() else {
                        unreachable!();
                    };
                    for stmt in stmts {
                        if let Err(err) = client.batch_execute(stmt).await {
                            clear_stmt_cache(&stmt_cache);
                            return Err(map_pg_err(err));
                        }
                    }
                    Ok(QueryOutcome::default())
                })
            }
            TranslatedSql::Statement { .. } => {
                let client = Arc::clone(&pooled.client);
                let stmt_cache = Arc::clone(&pooled.stmt_cache);
                let translated = Arc::clone(&translated);
                let original = original_sql.to_owned();
                let owned_params = params.to_vec();
                run_pg(async move {
                    let TranslatedSql::Statement {
                        sql,
                        found_rows_sql,
                        returning_pk,
                    } = translated.as_ref()
                    else {
                        unreachable!();
                    };
                    let mut outcome = run_single_pg(
                        &client,
                        &stmt_cache,
                        &original,
                        sql,
                        &owned_params,
                        *returning_pk,
                    )
                    .await?;
                    if let Some(count_sql) = found_rows_sql {
                        let count_out = run_single_pg(
                            &client,
                            &stmt_cache,
                            count_sql,
                            count_sql,
                            &owned_params,
                            None,
                        )
                        .await?;
                        let cnt = count_out
                            .rows
                            .first()
                            .and_then(|r| r.first())
                            .and_then(|v| v.as_deref())
                            .and_then(|b| std::str::from_utf8(b).ok())
                            .and_then(|s| s.parse::<u64>().ok())
                            .unwrap_or(0);
                        outcome.found_rows = Some(cnt);
                    }
                    Ok(outcome)
                })
            }
        }
    }

    pub fn exec_raw_ddl(&mut self, sql: &str) -> Result<(), (u16, String)> {
        let pooled = self.conn.as_mut().ok_or((2006, "Postgres closed".into()))?;
        clear_stmt_cache(&pooled.stmt_cache);
        let client = Arc::clone(&pooled.client);
        let stmt_cache = Arc::clone(&pooled.stmt_cache);
        let owned = sql.to_owned();
        run_pg(async move {
            let res = client.batch_execute(&owned).await.map_err(map_pg_err);
            clear_stmt_cache(&stmt_cache);
            res
        })
    }
}

async fn run_single_pg(
    client: &Client,
    stmt_cache: &Mutex<HashMap<String, Statement>>,
    original_sql: &str,
    sql: &str,
    params: &[DbParam],
    returning_pk: Option<&'static str>,
) -> Result<QueryOutcome, (u16, String)> {
    let trimmed = sql.trim();
    let upper = trimmed.to_ascii_uppercase();

    // Transaction control / DDL statements with no parameters — use single-statement
    // `execute` rather than `batch_execute` so no stacked statement can run.
    let is_ddl = upper.starts_with("DROP ")
        || upper.starts_with("CREATE ")
        || upper.starts_with("ALTER ")
        || upper.starts_with("TRUNCATE ")
        || upper.starts_with("DISCARD ")
        || upper.starts_with("DEALLOCATE ");
    if params.is_empty() && (upper == "BEGIN" || upper == "COMMIT" || upper == "ROLLBACK" || is_ddl)
    {
        if is_ddl {
            clear_stmt_cache(stmt_cache);
        }
        client.execute(trimmed, &[]).await.map_err(|e| {
            clear_stmt_cache(stmt_cache);
            map_pg_err(e)
        })?;
        return Ok(QueryOutcome::default());
    }

    // If this is an INSERT into a WordPress table with an auto-increment PK and no RETURNING yet,
    // append `RETURNING <pk>` so we capture `last_insert_id`.
    if let Some(pk) = returning_pk
        && !upper.contains("RETURNING")
    {
        let base = trimmed.trim_end_matches(';').trim_end();
        let with_returning = format!("{base} RETURNING {pk}");
        if let Ok(stmt) = prepare_cached(client, stmt_cache, &with_returning).await {
            let boxed: Vec<PgBoxedParam> = params
                .iter()
                .zip(stmt.params().iter())
                .map(|(p, ty)| adapt_pg_param(p, ty))
                .collect();
            let refs: Vec<&(dyn ToSql + Sync)> =
                boxed.iter().map(PgBoxedParam::as_to_sql).collect();
            let rows = client.query(&stmt, &refs).await.map_err(|e| {
                clear_stmt_cache(stmt_cache);
                map_pg_err(e)
            })?;
            let affected = rows.len() as u64;
            let insert_id = rows
                .last()
                .and_then(|r| pg_cell_to_bytes(r, 0))
                .and_then(|b| {
                    std::str::from_utf8(&b)
                        .ok()
                        .and_then(|s| s.parse::<u64>().ok())
                })
                .unwrap_or(0);
            // MySQL/SQLite advance AUTO_INCREMENT when rows are inserted with an explicit
            // primary key (e.g. WordPress installer seeding `term_id = 1` or `ID = 1`);
            // PostgreSQL BIGSERIAL sequences do not advance automatically on explicit PKs.
            if affected > 0
                && let Some(tbl) = pg_explicit_pk_insert_table(base, pk)
            {
                let safe_tbl = tbl.replace('"', "\"\"");
                let safe_tbl_lit = safe_tbl.replace('\'', "''");
                let sync_sql = format!(
                    "SELECT setval(pg_get_serial_sequence('\"{safe_tbl_lit}\"', '{pk}'), COALESCE((SELECT MAX(\"{pk}\") FROM \"{safe_tbl}\"), 1), true)"
                );
                let _ = client.simple_query(&sync_sql).await;
            }
            return Ok(QueryOutcome {
                columns: Vec::new(),
                rows: Vec::new(),
                has_result_set: false,
                affected,
                insert_id,
                found_rows: None,
            });
        }
    }

    let stmt = prepare_cached(client, stmt_cache, trimmed)
        .await
        .map_err(map_pg_err)?;
    let boxed: Vec<PgBoxedParam> = params
        .iter()
        .zip(stmt.params().iter())
        .map(|(p, ty)| adapt_pg_param(p, ty))
        .collect();
    let refs: Vec<&(dyn ToSql + Sync)> = boxed.iter().map(PgBoxedParam::as_to_sql).collect();

    if stmt.columns().is_empty() {
        let affected = client.execute(&stmt, &refs).await.map_err(|e| {
            clear_stmt_cache(stmt_cache);
            map_pg_err(e)
        })?;
        return Ok(QueryOutcome {
            columns: Vec::new(),
            rows: Vec::new(),
            has_result_set: false,
            affected,
            insert_id: 0,
            found_rows: None,
        });
    }

    let mut visible_indices = Vec::with_capacity(stmt.columns().len());
    let mut columns = Vec::with_capacity(stmt.columns().len());
    for (idx, col) in stmt.columns().iter().enumerate() {
        if col.name().starts_with("_wprs_ord_") {
            continue;
        }
        visible_indices.push(idx);
        columns.push(canonical_pg_column_name(original_sql, col.name()).into_owned());
    }
    let pg_rows = client.query(&stmt, &refs).await.map_err(|e| {
        clear_stmt_cache(stmt_cache);
        map_pg_err(e)
    })?;
    let mut rows = Vec::with_capacity(pg_rows.len());
    for row in &pg_rows {
        let mut vals = Vec::with_capacity(visible_indices.len());
        for &i in &visible_indices {
            vals.push(pg_cell_to_bytes(row, i));
        }
        rows.push(vals);
    }
    Ok(QueryOutcome {
        columns,
        rows,
        has_result_set: true,
        affected: 0,
        insert_id: 0,
        found_rows: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_neon_postgres_url_with_tls_and_endpoint_options() {
        let url = "postgresql://neondb_owner:secret%21pass@ep-cool-river-123456.us-east-2.aws.neon.tech/neondb?sslmode=require&options=endpoint%3Dep-cool-river-123456";
        let (cfg, ssl) = build_pg_config(
            Some(url),
            "",
            5432,
            "",
            "",
            "",
            None,
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(ssl, PgSslMode::Require);
        assert_eq!(cfg.get_dbname(), Some("neondb"));
        assert_eq!(cfg.get_user(), Some("neondb_owner"));
        assert_eq!(cfg.get_password(), Some(b"secret!pass".as_slice()));
        assert_eq!(cfg.get_options(), Some("endpoint=ep-cool-river-123456"));
    }

    #[test]
    fn host_implies_tls_for_managed_providers() {
        assert!(host_implies_tls("ep-123.us-east-1.aws.neon.tech"));
        assert!(host_implies_tls("db.abc.supabase.co"));
        assert!(!host_implies_tls("127.0.0.1"));
        assert!(!host_implies_tls("localhost"));
    }

    #[test]
    fn run_pg_works_both_outside_and_inside_outer_tokio_runtime() {
        let outside = run_pg(async { 40 + 2 });
        assert_eq!(outside, 42);

        let outer = RtBuilder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let inside = outer.block_on(async { run_pg(async { 20 + 22 }) });
        assert_eq!(inside, 42);
    }

    #[test]
    fn decodes_pg_numeric_wire_format() {
        let mk = |weight: i16, sign: u16, dscale: u16, digits: &[u16]| -> Vec<u8> {
            let mut buf = Vec::new();
            buf.extend_from_slice(&(digits.len() as u16).to_be_bytes());
            buf.extend_from_slice(&weight.to_be_bytes());
            buf.extend_from_slice(&sign.to_be_bytes());
            buf.extend_from_slice(&dscale.to_be_bytes());
            for &d in digits {
                buf.extend_from_slice(&d.to_be_bytes());
            }
            buf
        };

        assert_eq!(decode_pg_numeric(&mk(0, 0, 0, &[])).as_deref(), Some("0"));
        assert_eq!(
            decode_pg_numeric(&mk(0, 0, 2, &[])).as_deref(),
            Some("0.00")
        );
        assert_eq!(
            decode_pg_numeric(&mk(0, 0, 0, &[42])).as_deref(),
            Some("42")
        );
        assert_eq!(
            decode_pg_numeric(&mk(1, 0, 0, &[1])).as_deref(),
            Some("10000")
        );
        assert_eq!(
            decode_pg_numeric(&mk(0, 0, 2, &[12, 3400])).as_deref(),
            Some("12.34")
        );
        assert_eq!(
            decode_pg_numeric(&mk(-1, 0, 3, &[50])).as_deref(),
            Some("0.005")
        );
        assert_eq!(
            decode_pg_numeric(&mk(-2, 0, 5, &[5000])).as_deref(),
            Some("0.00005")
        );
        assert_eq!(
            decode_pg_numeric(&mk(-2, 0, 6, &[500])).as_deref(),
            Some("0.000005")
        );
        assert_eq!(
            decode_pg_numeric(&mk(2, 0x4000, 0, &[12, 3456, 7890])).as_deref(),
            Some("-1234567890")
        );
        assert_eq!(
            decode_pg_numeric(&mk(0, 0xC000, 0, &[])).as_deref(),
            Some("NaN")
        );
    }

    #[test]
    fn translate_cache_reuses_entries_skips_oversized_and_bounds_size() {
        let mut cache: HashMap<String, Arc<TranslatedSql>> = HashMap::new();
        let sql = "SELECT option_name, option_value FROM wp_options WHERE autoload = 'yes'";
        let first = translate_cached_in_map(&mut cache, sql);
        let second = translate_cached_in_map(&mut cache, sql);
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(cache.len(), 1);

        // Oversized SQL (> 4 KiB) is translated on demand without polluting the cache.
        let huge = format!("SELECT '{}'", "x".repeat(MAX_TRANSLATE_CACHE_SQL_LEN + 10));
        let _ = translate_cached_in_map(&mut cache, &huge);
        assert_eq!(cache.len(), 1);

        // Exceeding MAX_TRANSLATE_CACHE_ENTRIES resets cleanly instead of growing unbounded.
        for i in 0..MAX_TRANSLATE_CACHE_ENTRIES {
            let q = format!("SELECT {i}");
            let _ = translate_cached_in_map(&mut cache, &q);
        }
        assert!(cache.len() <= MAX_TRANSLATE_CACHE_ENTRIES);
    }

    #[test]
    fn stmt_cache_bounds_capacity_and_skips_oversized_sql() {
        let mut cache: HashMap<String, usize> = HashMap::new();
        let huge = "x".repeat(MAX_TRANSLATE_CACHE_SQL_LEN + 1);
        insert_bounded_stmt(&mut cache, &huge, 999);
        assert!(cache.is_empty());

        for i in 0..PG_STMT_CACHE_CAPACITY {
            insert_bounded_stmt(&mut cache, &format!("SELECT $1 + {i}"), i);
        }
        assert_eq!(cache.len(), PG_STMT_CACHE_CAPACITY);

        // Updating an existing key does not clear the cache.
        insert_bounded_stmt(&mut cache, "SELECT $1 + 0", 42);
        assert_eq!(cache.len(), PG_STMT_CACHE_CAPACITY);

        // Inserting a new key past capacity clears and retains the fresh entry.
        insert_bounded_stmt(&mut cache, "SELECT $1 + 9999", 9999);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get("SELECT $1 + 9999"), Some(&9999));
    }

    #[test]
    fn prefer_ssl_mode_does_not_downgrade_on_tls_handshake_failure() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock pg");
        let port = listener.local_addr().expect("local addr").port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let accepted_bg = Arc::clone(&accepted);

        let handle = std::thread::spawn(move || {
            let _ = listener.set_nonblocking(false);
            if let Ok((mut stream, _)) = listener.accept() {
                accepted_bg.fetch_add(1, Ordering::SeqCst);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                // Read 8-byte PostgreSQL SSLRequest header.
                let mut ssl_req = [0u8; 8];
                if stream.read_exact(&mut ssl_req).is_ok() {
                    // Advertise TLS support ('S'), then send invalid TLS record bytes
                    // to simulate a TLS handshake / certificate verification failure.
                    let _ = stream.write_all(b"S");
                    let _ = stream.write_all(b"\x15\x03\x03\x00\x02\x02\x28");
                    let _ = stream.flush();
                }
            }
        });

        let (cfg, ssl_mode) = build_pg_config(
            None,
            "127.0.0.1",
            port,
            "testdb",
            "testuser",
            "secret",
            Some("prefer"),
            Duration::from_secs(2),
        )
        .expect("build_pg_config");
        assert_eq!(ssl_mode, PgSslMode::Prefer);
        let res = connect_pg_client(&cfg, ssl_mode);
        let _ = handle.join();
        assert!(
            matches!(res, Err(DbError::Connection)),
            "Prefer must fail rather than downgrade on TLS handshake failure"
        );
        assert_eq!(
            accepted.load(Ordering::SeqCst),
            1,
            "Prefer must not retry with a second plaintext NoTls connection"
        );
    }

    #[test]
    fn prefer_allows_explicit_ssl_decline_while_require_rejects_it() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        fn spawn_decline_server() -> (u16, std::thread::JoinHandle<()>) {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock pg");
            let port = listener.local_addr().expect("local addr").port();
            let handle = std::thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut ssl_req = [0u8; 8];
                    if stream.read_exact(&mut ssl_req).is_ok() {
                        // Explicitly decline SSL ('N').
                        let _ = stream.write_all(b"N");
                        let _ = stream.flush();
                        // If client proceeds with plaintext StartupMessage, complete
                        // minimal PG v3 handshake (AuthenticationOk + ReadyForQuery).
                        let mut len_buf = [0u8; 4];
                        if stream.read_exact(&mut len_buf).is_ok() {
                            let len = u32::from_be_bytes(len_buf) as usize;
                            if (4..=4096).contains(&len) {
                                let mut body = vec![0u8; len - 4];
                                if stream.read_exact(&mut body).is_ok() {
                                    // AuthenticationOk: 'R', len=8, status=0
                                    let _ = stream.write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 0]);
                                    // ReadyForQuery: 'Z', len=5, 'I'
                                    let _ = stream.write_all(&[b'Z', 0, 0, 0, 5, b'I']);
                                    let _ = stream.flush();
                                    // Answer the post-connect `SET standard_conforming_strings = on`
                                    // simple query (`Q`) with CommandComplete + ReadyForQuery.
                                    let mut q_hdr = [0u8; 5];
                                    if stream.read_exact(&mut q_hdr).is_ok() && q_hdr[0] == b'Q' {
                                        let q_len = u32::from_be_bytes([
                                            q_hdr[1], q_hdr[2], q_hdr[3], q_hdr[4],
                                        ])
                                            as usize;
                                        if (4..=4096).contains(&q_len) {
                                            let mut q_body = vec![0u8; q_len - 4];
                                            if stream.read_exact(&mut q_body).is_ok() {
                                                assert!(
                                                    String::from_utf8_lossy(&q_body).contains(
                                                        "standard_conforming_strings = on"
                                                    )
                                                );
                                                let _ = stream.write_all(&[
                                                    b'C', 0, 0, 0, 8, b'S', b'E', b'T', 0,
                                                ]);
                                                let _ = stream.write_all(&[b'Z', 0, 0, 0, 5, b'I']);
                                                let _ = stream.flush();
                                            }
                                        }
                                    }
                                    // Keep connection open briefly until client drops.
                                    let mut drain = [0u8; 16];
                                    let _ = stream.read(&mut drain);
                                }
                            }
                        }
                    }
                }
            });
            (port, handle)
        }

        // Prefer mode succeeds when server explicitly declines SSL ('N').
        let (port_prefer, h1) = spawn_decline_server();
        let (cfg_prefer, _) = build_pg_config(
            None,
            "127.0.0.1",
            port_prefer,
            "testdb",
            "testuser",
            "",
            Some("prefer"),
            Duration::from_secs(2),
        )
        .expect("cfg prefer");
        let client = connect_pg_client(&cfg_prefer, PgSslMode::Prefer)
            .expect("Prefer should succeed when server explicitly declines SSL");
        drop(client);
        let _ = h1.join();

        // Require mode rejects when server declines SSL ('N').
        let (port_req, h2) = spawn_decline_server();
        let (cfg_req, _) = build_pg_config(
            None,
            "127.0.0.1",
            port_req,
            "testdb",
            "testuser",
            "",
            Some("require"),
            Duration::from_secs(2),
        )
        .expect("cfg require");
        let res = connect_pg_client(&cfg_req, PgSslMode::Require);
        let _ = h2.join();
        assert!(
            matches!(res, Err(DbError::Connection)),
            "Require must reject server SSL decline"
        );
    }
}
