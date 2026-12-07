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
    future::Future,
    sync::{Arc, Condvar, Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};
use tokio::runtime::{Builder as RtBuilder, Handle, Runtime};
use tokio_postgres::{
    Client, Config as PgConfig, NoTls, Row as PgRow,
    types::{FromSql, ToSql, Type},
};
use tokio_postgres_rustls::MakeRustlsConnect;
use url::Url;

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

#[derive(Clone)]
pub struct PostgresPool {
    inner: Arc<PostgresPoolInner>,
}

struct PostgresPoolInner {
    pg_config: PgConfig,
    ssl_mode: PgSslMode,
    max_conns: usize,
    timeout: Duration,
    idle: Mutex<Vec<(Arc<Client>, Instant)>>,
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
    let cfg = cfg.clone();
    run_pg(async move {
        let client: Result<Arc<Client>, DbError> = match ssl_mode {
            PgSslMode::Disable => {
                let (client, conn) = cfg.connect(NoTls).await.map_err(|_| DbError::Connection)?;
                tokio::spawn(async move {
                    let _ = conn.await;
                });
                Ok(Arc::new(client))
            }
            PgSslMode::Require => {
                let tls = MakeRustlsConnect::new(shared_rustls_config());
                let (client, conn) = cfg.connect(tls).await.map_err(|_| DbError::Connection)?;
                tokio::spawn(async move {
                    let _ = conn.await;
                });
                Ok(Arc::new(client))
            }
            PgSslMode::Prefer => {
                let tls = MakeRustlsConnect::new(shared_rustls_config());
                match cfg.connect(tls).await {
                    Ok((client, conn)) => {
                        tokio::spawn(async move {
                            let _ = conn.await;
                        });
                        Ok(Arc::new(client))
                    }
                    Err(_) => {
                        let (client, conn) =
                            cfg.connect(NoTls).await.map_err(|_| DbError::Connection)?;
                        tokio::spawn(async move {
                            let _ = conn.await;
                        });
                        Ok(Arc::new(client))
                    }
                }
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
                idle: Mutex::new(vec![(initial, Instant::now())]),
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
            if let Some((client, last_used)) = popped {
                let stale = last_used.elapsed() >= Duration::from_secs(30);
                let healthy = if client.is_closed() {
                    false
                } else if stale {
                    let c = Arc::clone(&client);
                    run_pg(async move { c.simple_query("SELECT 1").await.is_ok() })
                } else {
                    true
                };
                if !healthy {
                    drop(client);
                    continue;
                }
                *checked_out += 1;
                return Ok(PostgresPooledConn {
                    client: Some(client),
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
                            client: Some(client),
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
    client: Option<Arc<Client>>,
    pool: Arc<PostgresPoolInner>,
    dirty: bool,
}

impl Drop for PostgresPooledConn {
    fn drop(&mut self) {
        if let Some(client) = self.client.take()
            && !client.is_closed()
        {
            if self.dirty {
                let c = Arc::clone(&client);
                run_pg(async move {
                    let _ = c.simple_query("ROLLBACK; DISCARD TEMP;").await;
                });
            }
            if !client.is_closed()
                && let Ok(mut idle) = self.pool.idle.lock()
            {
                idle.push((client, Instant::now()));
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
        let translated = translate(original_sql, DatabaseDriver::Postgres);
        match translated {
            TranslatedSql::FoundRows => Ok(QueryOutcome {
                columns: vec!["FOUND_ROWS()".to_owned()],
                rows: vec![vec![Some(last_found_rows.to_string().into_bytes())]],
                has_result_set: true,
                affected: 0,
                insert_id: last_insert_id,
                found_rows: None,
            }),
            TranslatedSql::LastInsertId { alias } => Ok(QueryOutcome {
                columns: vec![alias],
                rows: vec![vec![Some(last_insert_id.to_string().into_bytes())]],
                has_result_set: true,
                affected: 0,
                insert_id: last_insert_id,
                found_rows: None,
            }),
            TranslatedSql::Multi(stmts) => {
                let client = self
                    .client
                    .as_ref()
                    .map(Arc::clone)
                    .ok_or((2006, "Postgres closed".into()))?;
                run_pg(async move {
                    for stmt in stmts {
                        client.batch_execute(&stmt).await.map_err(map_pg_err)?;
                    }
                    Ok(QueryOutcome::default())
                })
            }
            TranslatedSql::Statement {
                sql,
                found_rows_sql,
                returning_pk,
            } => {
                let client = self
                    .client
                    .as_ref()
                    .map(Arc::clone)
                    .ok_or((2006, "Postgres closed".into()))?;
                let original = original_sql.to_owned();
                let owned_params = params.to_vec();
                run_pg(async move {
                    let mut outcome =
                        run_single_pg(&client, &original, &sql, &owned_params, returning_pk)
                            .await?;
                    if let Some(count_sql) = found_rows_sql {
                        let count_out =
                            run_single_pg(&client, &count_sql, &count_sql, &owned_params, None)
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
        let client = self
            .client
            .as_ref()
            .map(Arc::clone)
            .ok_or((2006, "Postgres closed".into()))?;
        let owned = sql.to_owned();
        run_pg(async move { client.batch_execute(&owned).await.map_err(map_pg_err) })
    }
}

async fn run_single_pg(
    client: &Client,
    original_sql: &str,
    sql: &str,
    params: &[DbParam],
    returning_pk: Option<&'static str>,
) -> Result<QueryOutcome, (u16, String)> {
    let trimmed = sql.trim();
    let upper = trimmed.to_ascii_uppercase();

    // Transaction control / DDL statements with no parameters
    if params.is_empty()
        && (upper == "BEGIN"
            || upper == "COMMIT"
            || upper == "ROLLBACK"
            || upper.starts_with("DROP ")
            || upper.starts_with("CREATE ")
            || upper.starts_with("ALTER ")
            || upper.starts_with("TRUNCATE "))
    {
        client.batch_execute(trimmed).await.map_err(map_pg_err)?;
        return Ok(QueryOutcome::default());
    }

    // If this is an INSERT into a WordPress table with an auto-increment PK and no RETURNING yet,
    // append `RETURNING <pk>` so we capture `last_insert_id`.
    if let Some(pk) = returning_pk
        && !upper.contains("RETURNING")
    {
        let base = trimmed.trim_end_matches(';').trim_end();
        let with_returning = format!("{base} RETURNING {pk}");
        if let Ok(stmt) = client.prepare(&with_returning).await {
            let boxed: Vec<PgBoxedParam> = params
                .iter()
                .zip(stmt.params().iter())
                .map(|(p, ty)| adapt_pg_param(p, ty))
                .collect();
            let refs: Vec<&(dyn ToSql + Sync)> =
                boxed.iter().map(PgBoxedParam::as_to_sql).collect();
            let rows = client.query(&stmt, &refs).await.map_err(map_pg_err)?;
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

    let stmt = client.prepare(trimmed).await.map_err(map_pg_err)?;
    let boxed: Vec<PgBoxedParam> = params
        .iter()
        .zip(stmt.params().iter())
        .map(|(p, ty)| adapt_pg_param(p, ty))
        .collect();
    let refs: Vec<&(dyn ToSql + Sync)> = boxed.iter().map(PgBoxedParam::as_to_sql).collect();

    if stmt.columns().is_empty() {
        let affected = client.execute(&stmt, &refs).await.map_err(map_pg_err)?;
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
    let pg_rows = client.query(&stmt, &refs).await.map_err(map_pg_err)?;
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
}
