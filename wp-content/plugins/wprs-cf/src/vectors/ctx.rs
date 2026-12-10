//! The parity replay's host: the wprs runtime's own request context
//! (`wprs_runtime::Ctx`) over a real WordPress schema in SQLite, seeded with
//! the base fixture exported from the PHP reference site. SCF's host calls
//! therefore run the runtime's core ports, as they do in the server.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use wprs_db::{Database, DatabaseConfig};
use wprs_sdk::PluginHost;

/// The replay host.
pub type ParityCtx = wprs_runtime::Ctx;

fn plugin_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn sql_quote(v: &str) -> String {
    format!("'{}'", v.replace('\0', "").replace('\'', "''"))
}

/// SPEC §5.3: wprs stores structured option and meta values as JSON. The
/// fixture is a PHP export, so its PHP-serialized option and meta values are
/// converted on seeding, as the WXR importer converts them.
fn stored_form(table: &str, column: &str, value: &str) -> String {
    let structured = matches!(
        (table, column),
        ("options", "option_value") | (_, "meta_value")
    );
    if !structured || !wprs_php::storage::is_serialized(value.as_bytes(), true) {
        return value.to_string();
    }
    let decoded = wprs_php::storage::maybe_unserialize_php(value.as_bytes());
    match wprs_php::encode_stored(&decoded) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => value.to_string(),
    }
}

/// A seeded template database, built once per test process.
fn template() -> &'static Path {
    static TEMPLATE: OnceLock<PathBuf> = OnceLock::new();
    TEMPLATE.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("wprs-scf-parity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("template.db");
        let config = DatabaseConfig::sqlite(path.to_string_lossy().into_owned());
        let base: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(plugin_dir().join("parity/fixtures/base.json"))
                .expect("parity/fixtures/base.json"),
        )
        .expect("base.json");
        // Seed inside the installer stage, then add wprs-db's own marker
        // (`connect()` requires it; it is never snapshotted).
        Database::initialize_fresh(&config, |db, mut conn| {
            for (table, rows) in base.as_object().expect("tables") {
                for row in rows.as_array().expect("rows") {
                    let row = row.as_object().expect("row");
                    let cols: Vec<&str> = row.keys().map(String::as_str).collect();
                    let vals: Vec<String> = row
                        .values()
                        .zip(row.keys())
                        .map(|(v, col)| match v {
                            serde_json::Value::Null => "NULL".to_string(),
                            serde_json::Value::String(s) => sql_quote(&stored_form(table, col, s)),
                            other => sql_quote(&other.to_string()),
                        })
                        .collect();
                    let sql = format!(
                        "INSERT INTO wp_{table} ({}) VALUES ({})",
                        cols.join(", "),
                        vals.join(", ")
                    );
                    if let Err(e) = db.execute(&mut conn, &sql) {
                        return (conn, Err(e));
                    }
                }
            }
            let r = db
                .insert_option_row(
                    &mut conn,
                    b"wprs_db_version",
                    wprs_db::WPRS_DB_VERSION.as_bytes(),
                    b"on",
                )
                .and_then(|_| {
                    db.update_option_row(
                        &mut conn,
                        b"db_version",
                        wprs_db::DB_VERSION.as_bytes(),
                        None,
                    )
                })
                .map(|_| ());
            (conn, r)
        })
        .expect("seed template");
        let db = Database::connect(&config).expect("connect");
        let conn = db.connection().expect("connection");
        drop(conn);
        path
    })
}

/// A fresh copy of the seeded database, as the runtime context of one case.
pub fn new_ctx(case: &str) -> ParityCtx {
    let tpl = template();
    let dir = tpl.parent().expect("dir").to_path_buf();
    let safe: String = case
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path = dir.join(format!("{safe}.db"));
    std::fs::copy(tpl, &path).expect("copy template");
    let config = DatabaseConfig::sqlite(path.to_string_lossy().into_owned());
    let db = Arc::new(Database::connect(&config).expect("connect"));
    let conn = db.connection().expect("connection");
    ParityCtx::embedded(db, conn)
}

/// `$wpdb->get_results( $sql, ARRAY_A )` on the case database.
pub fn query(cx: &mut ParityCtx, sql: &str) -> Vec<HashMap<String, Option<String>>> {
    cx.host_db_query(sql)
        .unwrap_or_else(|e| panic!("{e}: {sql}"))
}
