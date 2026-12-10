//! `$wpdb` over the plugin host's SQL bridge.

use std::collections::HashMap;
use wprs_sdk::PluginHost;

pub type Row = HashMap<String, Option<String>>;

/// `$wpdb->{table}` with the site prefix.
pub fn table<C: PluginHost>(cx: &C, name: &str) -> String {
    format!("{}{}", cx.host_table_prefix(), name)
}

/// A quoted SQL string literal (`'...'`), escaped for the active driver.
pub fn quote<C: PluginHost>(cx: &C, value: &str) -> String {
    format!("'{}'", cx.host_esc_sql(value))
}

/// `$wpdb->get_results( $sql, ARRAY_A )`. Errors read as no rows, as wpdb does.
pub fn rows<C: PluginHost>(cx: &mut C, sql: &str) -> Vec<Row> {
    cx.host_db_query(sql).unwrap_or_default()
}

/// `$wpdb->get_var( $sql )`.
pub fn var<C: PluginHost>(cx: &mut C, sql: &str) -> Option<String> {
    let rows = rows(cx, sql);
    let row = rows.into_iter().next()?;
    let mut cols: Vec<_> = row.into_iter().collect();
    cols.sort_by(|a, b| a.0.cmp(&b.0));
    cols.into_iter().next().and_then(|(_, v)| v)
}

/// `$wpdb->query( $sql )` for writes; returns affected rows.
pub fn exec<C: PluginHost>(cx: &mut C, sql: &str) -> Result<u64, String> {
    cx.host_db_execute(sql)
}

/// `$wpdb->insert_id` after an INSERT on the same connection.
pub fn insert_id<C: PluginHost>(cx: &mut C) -> i64 {
    let sql = match cx.host_db_driver() {
        "sqlite" => "SELECT last_insert_rowid() AS id",
        "postgres" => "SELECT lastval() AS id",
        _ => "SELECT LAST_INSERT_ID() AS id",
    };
    var(cx, sql).and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// A column of a row as a string ("" for NULL or missing).
pub fn col(row: &Row, name: &str) -> String {
    row.get(name).cloned().flatten().unwrap_or_default()
}

/// A column of a row as an integer (0 for NULL, missing or non-numeric).
pub fn col_i64(row: &Row, name: &str) -> i64 {
    col(row, name).trim().parse().unwrap_or(0)
}
