//! Plugin tables (`{prefix}wpmailsmtp_emails_log`, `{prefix}wpmailsmtp_debug_events`,
//! `{prefix}wpmailsmtp_tasks_meta`) and their queries. SQL is written in the
//! MySQL dialect WordPress uses; the host translates it for SQLite/PostgreSQL.

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::HashSet;
use std::sync::Mutex;
use wprs_sdk::{HostDbField, HostDbRow, PluginHost};

pub const LOGS_TABLE: &str = "wpmailsmtp_emails_log";
pub const DEBUG_TABLE: &str = "wpmailsmtp_debug_events";
pub const TASKS_TABLE: &str = "wpmailsmtp_tasks_meta";

/// Email log statuses (upstream `Email::STATUS_*`).
pub const STATUS_FAILED: i64 = 0;
pub const STATUS_SENT: i64 = 1;
pub const STATUS_WAITING: i64 = 2;
pub const STATUS_DELIVERED: i64 = 3;

/// Debug event types.
pub const EVENT_ERROR: i64 = 0;
pub const EVENT_DEBUG: i64 = 1;

/// Human label for a log status.
pub fn status_label(status: i64) -> &'static str {
    match status {
        STATUS_SENT => "Sent",
        STATUS_WAITING => "Waiting for confirmation",
        STATUS_DELIVERED => "Delivered",
        _ => "Failed",
    }
}

/// Process-wide record of prefixes whose tables were created.
#[derive(Default)]
struct TablesReady(Mutex<HashSet<String>>);

fn table<C: PluginHost>(cx: &C, name: &str) -> String {
    format!("{}{name}", cx.host_table_prefix())
}

/// MySQL string literal (`'...'`) for already-UTF-8 text.
pub fn quote(value: &str) -> String {
    format!(
        "'{}'",
        String::from_utf8_lossy(&wprs_db::esc_sql(value.as_bytes()))
    )
}

fn col(row: &HostDbRow, name: &str) -> String {
    row.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| v.as_ref())
        .map(|v| String::from_utf8_lossy(v).into_owned())
        .unwrap_or_default()
}

fn col_i64(row: &HostDbRow, name: &str) -> i64 {
    col(row, name).trim().parse().unwrap_or(0)
}

/// `Y-m-d H:i:s` (UTC) for a Unix timestamp.
pub fn mysql_date(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .unwrap_or_default()
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// Unix timestamp for a `Y-m-d H:i:s` (UTC) string.
pub fn parse_mysql_date(value: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(value.trim(), "%Y-%m-%d %H:%M:%S")
        .map(|d| d.and_utc().timestamp())
        .unwrap_or(0)
}

/// `CREATE TABLE` statements (MySQL dialect).
pub fn schema(prefix: &str) -> Vec<String> {
    let charset = "DEFAULT CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci";
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS {prefix}{LOGS_TABLE} (
  id bigint(20) unsigned NOT NULL AUTO_INCREMENT,
  message_id varchar(255) NOT NULL DEFAULT '',
  subject varchar(191) NOT NULL DEFAULT '',
  people text NOT NULL,
  headers text NOT NULL,
  error_text text NOT NULL,
  content_plain longtext NOT NULL,
  content_html longtext NOT NULL,
  status tinyint(1) unsigned NOT NULL DEFAULT 0,
  date_sent datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  mailer varchar(255) NOT NULL DEFAULT '',
  attachments tinyint(3) unsigned NOT NULL DEFAULT 0,
  attachments_meta text NOT NULL,
  initiator_name varchar(255) NOT NULL DEFAULT '',
  initiator_file text NOT NULL,
  parent_id bigint(20) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY  (id),
  KEY status (status),
  KEY date_sent (date_sent)
) {charset}"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {prefix}{DEBUG_TABLE} (
  id int(10) unsigned NOT NULL AUTO_INCREMENT,
  content text NOT NULL,
  initiator text NOT NULL,
  event_type tinyint(3) unsigned NOT NULL DEFAULT 0,
  created_at datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  PRIMARY KEY  (id),
  KEY event_type (event_type)
) {charset}"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {prefix}{TASKS_TABLE} (
  id bigint(20) unsigned NOT NULL AUTO_INCREMENT,
  action varchar(255) NOT NULL DEFAULT '',
  data longtext NOT NULL,
  date datetime NOT NULL DEFAULT '0000-00-00 00:00:00',
  PRIMARY KEY  (id),
  KEY action (action)
) {charset}"
        ),
    ]
}

/// Create the plugin tables once per process and prefix.
pub fn ensure_tables<C: PluginHost>(cx: &mut C) -> Result<(), String> {
    let prefix = cx.host_table_prefix();
    let ready = cx.host_shared_state().get_or_init(TablesReady::default);
    {
        let guard = ready.0.lock().unwrap_or_else(|e| e.into_inner());
        if guard.contains(&prefix) {
            return Ok(());
        }
    }
    for ddl in schema(&prefix) {
        cx.host_db_execute(&ddl)?;
    }
    ready
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(prefix);
    Ok(())
}

/// Drop every plugin table (uninstall).
pub fn drop_tables<C: PluginHost>(cx: &mut C) -> Result<(), String> {
    let prefix = cx.host_table_prefix();
    for name in [LOGS_TABLE, DEBUG_TABLE, TASKS_TABLE] {
        cx.host_db_execute(&format!("DROP TABLE IF EXISTS {prefix}{name}"))?;
    }
    let ready = cx.host_shared_state().get_or_init(TablesReady::default);
    ready
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&prefix);
    Ok(())
}

// ---------------------------------------------------------------------------
// Email log
// ---------------------------------------------------------------------------

/// Recipients and sender stored in the `people` JSON column.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct People {
    pub from: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub reply_to: Vec<String>,
}

/// Attachment metadata (path, name, size).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AttachmentMeta {
    pub path: String,
    pub filename: String,
    pub size: u64,
}

/// One email log row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogEntry {
    pub id: i64,
    pub message_id: String,
    pub subject: String,
    pub people: People,
    pub headers: Vec<(String, String)>,
    pub error_text: String,
    pub content_plain: String,
    pub content_html: String,
    pub status: i64,
    pub date_sent: String,
    pub mailer: String,
    pub attachments: i64,
    pub attachments_meta: Vec<AttachmentMeta>,
    pub initiator_name: String,
    pub initiator_file: String,
    pub parent_id: i64,
}

impl LogEntry {
    fn from_row(row: &HostDbRow) -> Self {
        let headers: Vec<(String, String)> = serde_json::from_str::<Json>(&col(row, "headers"))
            .ok()
            .and_then(|j| match j {
                Json::Object(map) => Some(
                    map.into_iter()
                        .map(|(k, v)| (k, v.as_str().unwrap_or_default().to_owned()))
                        .collect(),
                ),
                Json::Array(items) => Some(
                    items
                        .into_iter()
                        .filter_map(|item| {
                            let pair = item.as_array()?;
                            Some((
                                pair.first()?.as_str()?.to_owned(),
                                pair.get(1)?.as_str().unwrap_or_default().to_owned(),
                            ))
                        })
                        .collect(),
                ),
                _ => None,
            })
            .unwrap_or_default();
        Self {
            id: col_i64(row, "id"),
            message_id: col(row, "message_id"),
            subject: col(row, "subject"),
            people: serde_json::from_str(&col(row, "people")).unwrap_or_default(),
            headers,
            error_text: col(row, "error_text"),
            content_plain: col(row, "content_plain"),
            content_html: col(row, "content_html"),
            status: col_i64(row, "status"),
            date_sent: col(row, "date_sent"),
            mailer: col(row, "mailer"),
            attachments: col_i64(row, "attachments"),
            attachments_meta: serde_json::from_str(&col(row, "attachments_meta"))
                .unwrap_or_default(),
            initiator_name: col(row, "initiator_name"),
            initiator_file: col(row, "initiator_file"),
            parent_id: col_i64(row, "parent_id"),
        }
    }

    /// JSON for REST responses.
    pub fn to_json(&self) -> Json {
        json!({
            "id": self.id,
            "message_id": self.message_id,
            "subject": self.subject,
            "from": self.people.from,
            "to": self.people.to,
            "cc": self.people.cc,
            "bcc": self.people.bcc,
            "reply_to": self.people.reply_to,
            "headers": self.headers.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
            "error_text": self.error_text,
            "content_plain": self.content_plain,
            "content_html": self.content_html,
            "status": self.status,
            "status_label": status_label(self.status),
            "date_sent": self.date_sent,
            "mailer": self.mailer,
            "attachments": self.attachments,
            "attachments_meta": self.attachments_meta,
            "initiator_name": self.initiator_name,
            "initiator_file": self.initiator_file,
            "parent_id": self.parent_id,
        })
    }
}

/// Insert a log row; returns its ID.
pub fn insert_log<C: PluginHost>(cx: &mut C, entry: &LogEntry) -> Result<i64, String> {
    ensure_tables(cx)?;
    let headers = serde_json::to_string(
        &entry
            .headers
            .iter()
            .map(|(k, v)| json!([k, v]))
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".into());
    let subject: String = entry.subject.chars().take(191).collect();
    let fields = [
        ("message_id", HostDbField::Text(entry.message_id.clone())),
        ("subject", HostDbField::Text(subject)),
        (
            "people",
            HostDbField::Text(serde_json::to_string(&entry.people).unwrap_or_default()),
        ),
        ("headers", HostDbField::Text(headers)),
        ("error_text", HostDbField::Text(entry.error_text.clone())),
        (
            "content_plain",
            HostDbField::Text(entry.content_plain.clone()),
        ),
        (
            "content_html",
            HostDbField::Text(entry.content_html.clone()),
        ),
        ("status", HostDbField::Int(entry.status)),
        ("date_sent", HostDbField::Text(entry.date_sent.clone())),
        ("mailer", HostDbField::Text(entry.mailer.clone())),
        ("attachments", HostDbField::Int(entry.attachments)),
        (
            "attachments_meta",
            HostDbField::Text(
                serde_json::to_string(&entry.attachments_meta).unwrap_or_else(|_| "[]".into()),
            ),
        ),
        (
            "initiator_name",
            HostDbField::Text(entry.initiator_name.clone()),
        ),
        (
            "initiator_file",
            HostDbField::Text(entry.initiator_file.clone()),
        ),
        ("parent_id", HostDbField::Int(entry.parent_id)),
    ];
    let id = cx.host_db_insert(LOGS_TABLE, &fields)?;
    if id > 0 {
        return Ok(id as i64);
    }
    // Drivers without a reliable insert ID: the newest row is ours.
    let t = table(cx, LOGS_TABLE);
    let rows = cx.host_db_query_raw(&format!("SELECT MAX(id) AS id FROM {t}"))?;
    Ok(rows.first().map(|r| col_i64(r, "id")).unwrap_or(0))
}

/// Update the outcome of a log row.
pub fn update_log_status<C: PluginHost>(
    cx: &mut C,
    id: i64,
    status: i64,
    error_text: &str,
    mailer: &str,
    message_id: &str,
) -> Result<(), String> {
    let t = table(cx, LOGS_TABLE);
    cx.host_db_execute(&format!(
        "UPDATE {t} SET status = {status}, error_text = {}, mailer = {}, message_id = {} WHERE id = {id}",
        quote(error_text),
        quote(mailer),
        quote(message_id)
    ))?;
    Ok(())
}

/// One log entry by ID.
pub fn get_log<C: PluginHost>(cx: &mut C, id: i64) -> Result<Option<LogEntry>, String> {
    ensure_tables(cx)?;
    let t = table(cx, LOGS_TABLE);
    let rows = cx.host_db_query_raw(&format!("SELECT * FROM {t} WHERE id = {id}"))?;
    Ok(rows.first().map(LogEntry::from_row))
}

/// Email log list filters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogFilter {
    pub search: String,
    pub status: Option<i64>,
    pub mailer: Option<String>,
    /// Inclusive `Y-m-d` bounds.
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub page: u64,
    pub per_page: u64,
}

fn valid_date(value: &str) -> bool {
    value.len() == 10
        && value.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

fn log_where(filter: &LogFilter) -> String {
    let mut clauses: Vec<String> = Vec::new();
    if let Some(status) = filter.status {
        clauses.push(format!("status = {status}"));
    }
    if let Some(mailer) = filter.mailer.as_deref().filter(|m| !m.is_empty()) {
        clauses.push(format!("mailer = {}", quote(mailer)));
    }
    if let Some(from) = filter.date_from.as_deref().filter(|d| valid_date(d)) {
        clauses.push(format!(
            "date_sent >= {}",
            quote(&format!("{from} 00:00:00"))
        ));
    }
    if let Some(to) = filter.date_to.as_deref().filter(|d| valid_date(d)) {
        clauses.push(format!("date_sent <= {}", quote(&format!("{to} 23:59:59"))));
    }
    let search = filter.search.trim();
    if !search.is_empty() {
        let like = quote(&format!("%{search}%"));
        clauses.push(format!(
            "(subject LIKE {like} OR people LIKE {like} OR content_plain LIKE {like} OR content_html LIKE {like} OR error_text LIKE {like})"
        ));
    }
    if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    }
}

/// A page of log rows (newest first) and the total match count.
pub fn list_logs<C: PluginHost>(
    cx: &mut C,
    filter: &LogFilter,
) -> Result<(Vec<LogEntry>, u64), String> {
    ensure_tables(cx)?;
    let t = table(cx, LOGS_TABLE);
    let where_sql = log_where(filter);
    let count = cx.host_db_query_raw(&format!("SELECT COUNT(*) AS cnt FROM {t}{where_sql}"))?;
    let total = count.first().map(|r| col_i64(r, "cnt")).unwrap_or(0).max(0) as u64;
    let per_page = filter.per_page.clamp(1, 500);
    let page = filter.page.max(1);
    let offset = (page - 1) * per_page;
    let rows = cx.host_db_query_raw(&format!(
        "SELECT * FROM {t}{where_sql} ORDER BY id DESC LIMIT {per_page} OFFSET {offset}"
    ))?;
    Ok((rows.iter().map(LogEntry::from_row).collect(), total))
}

/// Delete specific log rows; returns the affected count.
pub fn delete_logs<C: PluginHost>(cx: &mut C, ids: &[i64]) -> Result<u64, String> {
    if ids.is_empty() {
        return Ok(0);
    }
    ensure_tables(cx)?;
    let t = table(cx, LOGS_TABLE);
    let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    cx.host_db_execute(&format!("DELETE FROM {t} WHERE id IN ({list})"))
}

/// Delete every log row.
pub fn clear_logs<C: PluginHost>(cx: &mut C) -> Result<u64, String> {
    ensure_tables(cx)?;
    let t = table(cx, LOGS_TABLE);
    cx.host_db_execute(&format!("DELETE FROM {t} WHERE id > 0"))
}

/// Delete log rows sent before `before` (`Y-m-d H:i:s`).
pub fn prune_logs<C: PluginHost>(cx: &mut C, before: &str) -> Result<u64, String> {
    ensure_tables(cx)?;
    let t = table(cx, LOGS_TABLE);
    cx.host_db_execute(&format!(
        "DELETE FROM {t} WHERE date_sent < {}",
        quote(before)
    ))
}

/// Lightweight rows for reports: `(date_sent, status, mailer, subject)`.
pub fn report_rows<C: PluginHost>(
    cx: &mut C,
    since: &str,
) -> Result<Vec<(String, i64, String, String)>, String> {
    ensure_tables(cx)?;
    let t = table(cx, LOGS_TABLE);
    let rows = cx.host_db_query_raw(&format!(
        "SELECT date_sent, status, mailer, subject FROM {t} WHERE date_sent >= {} ORDER BY date_sent ASC",
        quote(since)
    ))?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                col(r, "date_sent"),
                col_i64(r, "status"),
                col(r, "mailer"),
                col(r, "subject"),
            )
        })
        .collect())
}

// ---------------------------------------------------------------------------
// Debug events
// ---------------------------------------------------------------------------

/// One debug event row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugEvent {
    pub id: i64,
    pub content: String,
    pub initiator: String,
    pub event_type: i64,
    pub created_at: String,
}

impl DebugEvent {
    pub fn type_label(&self) -> &'static str {
        if self.event_type == EVENT_DEBUG {
            "Debug"
        } else {
            "Error"
        }
    }

    pub fn to_json(&self) -> Json {
        json!({
            "id": self.id,
            "content": self.content,
            "initiator": self.initiator,
            "event_type": self.event_type,
            "type": self.type_label(),
            "created_at": self.created_at,
        })
    }
}

/// Record a debug event.
pub fn add_debug_event<C: PluginHost>(
    cx: &mut C,
    content: &str,
    initiator: &str,
    event_type: i64,
) -> Result<i64, String> {
    ensure_tables(cx)?;
    let now = cx.host_now();
    let id = cx.host_db_insert(
        DEBUG_TABLE,
        &[
            ("content", HostDbField::Text(content.to_owned())),
            ("initiator", HostDbField::Text(initiator.to_owned())),
            ("event_type", HostDbField::Int(event_type)),
            ("created_at", HostDbField::Text(mysql_date(now))),
        ],
    )?;
    Ok(id as i64)
}

/// A page of debug events (newest first) and the total.
pub fn list_debug_events<C: PluginHost>(
    cx: &mut C,
    event_type: Option<i64>,
    search: &str,
    page: u64,
    per_page: u64,
) -> Result<(Vec<DebugEvent>, u64), String> {
    ensure_tables(cx)?;
    let t = table(cx, DEBUG_TABLE);
    let mut clauses = Vec::new();
    if let Some(kind) = event_type {
        clauses.push(format!("event_type = {kind}"));
    }
    if !search.trim().is_empty() {
        let like = quote(&format!("%{}%", search.trim()));
        clauses.push(format!("(content LIKE {like} OR initiator LIKE {like})"));
    }
    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };
    let count = cx.host_db_query_raw(&format!("SELECT COUNT(*) AS cnt FROM {t}{where_sql}"))?;
    let total = count.first().map(|r| col_i64(r, "cnt")).unwrap_or(0).max(0) as u64;
    let per_page = per_page.clamp(1, 500);
    let offset = (page.max(1) - 1) * per_page;
    let rows = cx.host_db_query_raw(&format!(
        "SELECT * FROM {t}{where_sql} ORDER BY id DESC LIMIT {per_page} OFFSET {offset}"
    ))?;
    Ok((
        rows.iter()
            .map(|r| DebugEvent {
                id: col_i64(r, "id"),
                content: col(r, "content"),
                initiator: col(r, "initiator"),
                event_type: col_i64(r, "event_type"),
                created_at: col(r, "created_at"),
            })
            .collect(),
        total,
    ))
}

/// Delete every debug event.
pub fn clear_debug_events<C: PluginHost>(cx: &mut C) -> Result<u64, String> {
    ensure_tables(cx)?;
    let t = table(cx, DEBUG_TABLE);
    cx.host_db_execute(&format!("DELETE FROM {t} WHERE id > 0"))
}

/// Delete debug events created before `before`.
pub fn prune_debug_events<C: PluginHost>(cx: &mut C, before: &str) -> Result<u64, String> {
    ensure_tables(cx)?;
    let t = table(cx, DEBUG_TABLE);
    cx.host_db_execute(&format!(
        "DELETE FROM {t} WHERE created_at < {}",
        quote(before)
    ))
}

// ---------------------------------------------------------------------------
// Scheduled tasks
// ---------------------------------------------------------------------------

/// State kept in the `data` JSON column of a task row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskData {
    /// `pending`, `complete` or `failed`.
    pub status: String,
    /// Recurrence interval in seconds (0 = single run).
    pub interval: i64,
    pub last_run: String,
    pub last_message: String,
    pub runs: i64,
}

/// One scheduled action.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Task {
    pub id: i64,
    pub action: String,
    pub data: TaskData,
    /// Next run (`Y-m-d H:i:s`, UTC).
    pub date: String,
}

impl Task {
    pub fn to_json(&self) -> Json {
        json!({
            "id": self.id,
            "action": self.action,
            "status": self.data.status,
            "scheduled": self.date,
            "interval": self.data.interval,
            "last_run": self.data.last_run,
            "last_message": self.data.last_message,
            "runs": self.data.runs,
        })
    }
}

fn task_from_row(row: &HostDbRow) -> Task {
    Task {
        id: col_i64(row, "id"),
        action: col(row, "action"),
        data: serde_json::from_str(&col(row, "data")).unwrap_or_default(),
        date: col(row, "date"),
    }
}

/// Every task row (newest scheduled first).
pub fn list_tasks<C: PluginHost>(cx: &mut C) -> Result<Vec<Task>, String> {
    ensure_tables(cx)?;
    let t = table(cx, TASKS_TABLE);
    let rows = cx.host_db_query_raw(&format!("SELECT * FROM {t} ORDER BY date DESC, id DESC"))?;
    Ok(rows.iter().map(task_from_row).collect())
}

/// Schedule `action` at `at` unless a pending row for it already exists.
pub fn schedule_task<C: PluginHost>(
    cx: &mut C,
    action: &str,
    at: i64,
    interval: i64,
) -> Result<bool, String> {
    if list_tasks(cx)?
        .iter()
        .any(|t| t.action == action && t.data.status == "pending")
    {
        return Ok(false);
    }
    let data = TaskData {
        status: "pending".into(),
        interval,
        ..Default::default()
    };
    cx.host_db_insert(
        TASKS_TABLE,
        &[
            ("action", HostDbField::Text(action.to_owned())),
            (
                "data",
                HostDbField::Text(serde_json::to_string(&data).unwrap_or_default()),
            ),
            ("date", HostDbField::Text(mysql_date(at))),
        ],
    )?;
    Ok(true)
}

/// Persist a task's state.
pub fn update_task<C: PluginHost>(cx: &mut C, task: &Task) -> Result<(), String> {
    let t = table(cx, TASKS_TABLE);
    cx.host_db_execute(&format!(
        "UPDATE {t} SET data = {}, date = {} WHERE id = {}",
        quote(&serde_json::to_string(&task.data).unwrap_or_default()),
        quote(&task.date),
        task.id
    ))?;
    Ok(())
}

/// Delete completed/failed task rows older than `before`.
pub fn prune_tasks<C: PluginHost>(cx: &mut C, before: &str) -> Result<u64, String> {
    let t = table(cx, TASKS_TABLE);
    cx.host_db_execute(&format!(
        "DELETE FROM {t} WHERE date < {} AND data NOT LIKE '%\"status\":\"pending\"%'",
        quote(before)
    ))
}
