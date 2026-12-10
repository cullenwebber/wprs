//! Tokenized digital download permissions, expiry/limit enforcement, and secure delivery.

use crate::catalog::get_product;
use crate::crypto::{constant_time_eq, random_hex};
use crate::orders::{Order, get_order};
use crate::schema::{
    ensure_schema, insert_returning_id, now_utc_str, row_i32, row_i64, row_str, sql_str,
};
use crate::settings::load_settings_arc;
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use wprs_sdk::{PluginFrontendResponse, PluginHost};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadPermission {
    pub id: i64,
    pub download_token: String,
    pub order_id: i64,
    pub order_key: String,
    pub product_id: i64,
    pub download_id: String,
    pub file_name: String,
    pub file_path: String,
    pub customer_id: u64,
    pub customer_email: String,
    /// `-1` means unlimited downloads; `>= 0` decrements on each delivery.
    pub downloads_remaining: i32,
    pub download_count: i32,
    /// Unix timestamp in seconds (`0` means never expires).
    pub expires_at: i64,
    pub created_at: String,
}

impl DownloadPermission {
    pub fn download_url(&self, site_url: &str) -> String {
        let base = site_url.trim_end_matches('/');
        format!(
            "{base}/wprs-commerce/download/?token={}&order={}",
            self.download_token, self.order_key
        )
    }

    pub fn is_expired(&self, now_unix: i64) -> bool {
        self.expires_at > 0 && now_unix > self.expires_at
    }

    pub fn has_downloads_left(&self) -> bool {
        self.downloads_remaining != 0
    }
}

fn parse_perm_row(r: &HashMap<String, Option<String>>) -> DownloadPermission {
    DownloadPermission {
        id: row_i64(r, "id").unwrap_or(0),
        download_token: row_str(r, "download_token"),
        order_id: row_i64(r, "order_id").unwrap_or(0),
        order_key: row_str(r, "order_key"),
        product_id: row_i64(r, "product_id").unwrap_or(0),
        download_id: row_str(r, "download_id"),
        file_name: row_str(r, "file_name"),
        file_path: row_str(r, "file_path"),
        customer_id: row_i64(r, "customer_id").unwrap_or(0) as u64,
        customer_email: row_str(r, "customer_email"),
        downloads_remaining: row_i32(r, "downloads_remaining"),
        download_count: row_i32(r, "download_count"),
        expires_at: row_i64(r, "expires_at").unwrap_or(0),
        created_at: row_str(r, "created_at"),
    }
}

/// Grant tokenized download permissions for all downloadable products in `order`
/// (idempotent: skips files already granted for this order).
pub fn grant_downloads_for_order<C: PluginHost>(
    cx: &mut C,
    order: &Order,
) -> Result<Vec<DownloadPermission>, String> {
    ensure_schema(cx)?;
    if !matches!(order.status.as_str(), "processing" | "completed") {
        return Ok(Vec::new());
    }
    if order.total_cents > 0 && order.date_paid.trim().is_empty() {
        return Ok(Vec::new());
    }
    let existing = list_downloads_for_order(cx, order.id)?;
    let settings = load_settings_arc(cx);
    let now_unix = cx.host_unix_time();
    let expires_at = if settings.download_expiry_days > 0 {
        now_unix + i64::from(settings.download_expiry_days) * 86_400
    } else {
        0
    };
    let limit = settings.download_limit_default;
    let now_str = now_utc_str(cx);
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_download_permissions");

    let mut granted = Vec::new();
    for item in &order.items {
        let Some(prod) = get_product(cx, item.product_id)? else {
            continue;
        };
        if !prod.downloadable || prod.downloads.is_empty() {
            continue;
        }
        for dl in &prod.downloads {
            if existing
                .iter()
                .any(|e| e.product_id == prod.id && e.download_id == dl.id)
            {
                continue;
            }
            let token = format!("dl_{}", random_hex(20));
            let sql = format!(
                "INSERT INTO {table} (
                    download_token, order_id, order_key, product_id, download_id,
                    file_name, file_path, customer_id, customer_email,
                    downloads_remaining, download_count, expires_at, created_at
                ) VALUES (
                    {tok}, {oid}, {okey}, {pid}, {did},
                    {fname}, {fpath}, {cid}, {cemail},
                    {rem}, 0, {exp}, {now}
                )",
                tok = sql_str(cx, &token),
                oid = order.id,
                okey = sql_str(cx, &order.order_key),
                pid = prod.id,
                did = sql_str(cx, &dl.id),
                fname = sql_str(cx, &dl.name),
                fpath = sql_str(cx, &dl.file),
                cid = order.customer_id,
                cemail = sql_str(cx, &order.customer_email),
                rem = limit,
                exp = expires_at,
                now = sql_str(cx, &now_str),
            );
            let id = insert_returning_id(cx, &sql, &table)?;
            granted.push(DownloadPermission {
                id,
                download_token: token,
                order_id: order.id,
                order_key: order.order_key.clone(),
                product_id: prod.id,
                download_id: dl.id.clone(),
                file_name: dl.name.clone(),
                file_path: dl.file.clone(),
                customer_id: order.customer_id,
                customer_email: order.customer_email.clone(),
                downloads_remaining: limit,
                download_count: 0,
                expires_at,
                created_at: now_str.clone(),
            });
        }
    }
    Ok(granted)
}

pub fn list_downloads_for_order<C: PluginHost>(
    cx: &mut C,
    order_id: i64,
) -> Result<Vec<DownloadPermission>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_download_permissions WHERE order_id = {order_id} ORDER BY id ASC"
    ))?;
    Ok(rows.iter().map(parse_perm_row).collect())
}

pub fn list_downloads_for_customer<C: PluginHost>(
    cx: &mut C,
    customer_id: u64,
    _email: Option<&str>,
) -> Result<Vec<DownloadPermission>, String> {
    ensure_schema(cx)?;
    if customer_id == 0 {
        return Ok(Vec::new());
    }
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_download_permissions WHERE customer_id = {customer_id} ORDER BY id DESC LIMIT 100"
    ))?;
    Ok(rows.iter().map(parse_perm_row).collect())
}

pub fn get_permission_by_token<C: PluginHost>(
    cx: &mut C,
    token: &str,
) -> Result<Option<DownloadPermission>, String> {
    ensure_schema(cx)?;
    if token.is_empty() || token.len() > 96 {
        return Ok(None);
    }
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_download_permissions WHERE download_token = {} LIMIT 1",
        sql_str(cx, token)
    ))?;
    Ok(rows.first().map(parse_perm_row))
}

/// Validate a download token + order key, enforce expiry & download limit, decrement counter,
/// and return an HTTP download response (file stream or redirect for external HTTPS URLs).
pub fn serve_tokenized_download<C: PluginHost>(
    cx: &mut C,
    token: &str,
    order_key: &str,
) -> PluginFrontendResponse {
    if token.is_empty() || order_key.is_empty() {
        return PluginFrontendResponse::html(
            400,
            "<h1>Invalid Download Link</h1><p>Missing download token or order key.</p>".into(),
        );
    }
    let perm = match get_permission_by_token(cx, token) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return PluginFrontendResponse::html(
                404,
                "<h1>Download Not Found</h1><p>This download link is invalid.</p>".into(),
            );
        }
        Err(e) => {
            return PluginFrontendResponse::html(500, format!("<p>Download error: {e}</p>"));
        }
    };

    if !constant_time_eq(perm.order_key.as_bytes(), order_key.as_bytes()) {
        return PluginFrontendResponse::html(
            403,
            "<h1>Access Denied</h1><p>Order key does not match this download permission.</p>"
                .into(),
        );
    }

    // Verify owning order is still in a paid/completed state.
    let order_ok = get_order(cx, perm.order_id)
        .ok()
        .flatten()
        .is_some_and(|o| {
            matches!(o.status.as_str(), "processing" | "completed")
                && (o.total_cents <= 0 || !o.date_paid.trim().is_empty())
        });
    if !order_ok {
        return PluginFrontendResponse::html(
            403,
            "<h1>Download Unavailable</h1><p>Your order must be paid or completed to download files.</p>".into(),
        );
    }

    let now = cx.host_unix_time();
    if perm.is_expired(now) {
        return PluginFrontendResponse::html(
            410,
            "<h1>Download Expired</h1><p>This download link has expired.</p>".into(),
        );
    }
    if !perm.has_downloads_left() {
        return PluginFrontendResponse::html(
            403,
            "<h1>Download Limit Reached</h1><p>You have used all remaining downloads for this file.</p>".into(),
        );
    }

    let p = cx.host_table_prefix();
    let consume_download = |cx: &mut C| -> Result<Option<i32>, String> {
        if perm.downloads_remaining > 0 {
            let affected = cx.host_db_execute(&format!(
                "UPDATE {p}wc_download_permissions \
                 SET download_count = download_count + 1, \
                     downloads_remaining = downloads_remaining - 1 \
                 WHERE id = {} AND downloads_remaining > 0",
                perm.id
            ))?;
            if affected == 0 {
                return Ok(None);
            }
            let updated_rem = cx
                .host_db_query(&format!(
                    "SELECT downloads_remaining FROM {p}wc_download_permissions WHERE id = {} LIMIT 1",
                    perm.id
                ))
                .ok()
                .and_then(|rows| rows.first().map(|r| row_i32(r, "downloads_remaining")))
                .unwrap_or_else(|| (perm.downloads_remaining - 1).max(0));
            Ok(Some(updated_rem))
        } else if perm.downloads_remaining == -1 {
            let affected = cx.host_db_execute(&format!(
                "UPDATE {p}wc_download_permissions \
                 SET download_count = download_count + 1 \
                 WHERE id = {} AND downloads_remaining = -1",
                perm.id
            ))?;
            if affected == 0 {
                return Ok(None);
            }
            Ok(Some(-1))
        } else {
            Ok(None)
        }
    };

    // External URLs (https://...) atomically record consumption and redirect cleanly.
    if perm.file_path.starts_with("https://") || perm.file_path.starts_with("http://") {
        match consume_download(cx) {
            Ok(Some(_)) => return PluginFrontendResponse::redirect(perm.file_path),
            Ok(None) => {
                return PluginFrontendResponse::html(
                    403,
                    "<h1>Download Limit Reached</h1><p>You have used all remaining downloads for this file.</p>".into(),
                );
            }
            Err(e) => {
                return PluginFrontendResponse::html(500, format!("<p>Download error: {e}</p>"));
            }
        }
    }

    let safe_filename = sanitize_download_filename(&perm.file_name, &perm.file_path);

    // Safe local file lookup under install root (blocking any path traversal).
    // Only record consumption once the file bytes are actually found on disk,
    // using an atomic conditional decrement to prevent concurrent quota bypass.
    if let Some(root) = cx.host_install_root()
        && let Some(resolved) = safe_resolve_local_file(&root, &perm.file_path)
        && let Ok(bytes) = std::fs::read(&resolved)
    {
        let next_remaining = match consume_download(cx) {
            Ok(Some(rem)) => rem,
            Ok(None) => {
                return PluginFrontendResponse::html(
                    403,
                    "<h1>Download Limit Reached</h1><p>You have used all remaining downloads for this file.</p>".into(),
                );
            }
            Err(e) => {
                return PluginFrontendResponse::html(500, format!("<p>Download error: {e}</p>"));
            }
        };
        let ct = guess_content_type(&safe_filename);
        return PluginFrontendResponse {
            status: 200,
            headers: vec![
                ("Content-Type".into(), ct.into()),
                (
                    "Content-Disposition".into(),
                    format!("attachment; filename=\"{safe_filename}\""),
                ),
                ("X-Content-Type-Options".into(), "nosniff".into()),
                (
                    "Cache-Control".into(),
                    "no-cache, no-store, must-revalidate, private".into(),
                ),
                (
                    "X-WPRS-Downloads-Remaining".into(),
                    next_remaining.to_string(),
                ),
            ],
            body: bytes,
        };
    }

    // If the file path is not yet uploaded on disk (e.g. demo digital product),
    // return a clear 404 without decrementing remaining downloads or leaking paths.
    PluginFrontendResponse::html(
        404,
        format!(
            "<h1>File Not Found</h1><p>The downloadable file '{}' is not present on the server.</p>",
            crate::storefront::esc(&safe_filename)
        ),
    )
}

const SENSITIVE_DOWNLOAD_EXTS: &[&str] = &[
    "sqlite",
    "sqlite3",
    "sqlite-wal",
    "sqlite-shm",
    "db",
    "toml",
    "env",
    "php",
    "phtml",
    "phar",
    "pem",
    "key",
];

fn is_sensitive_download_path(path: &Path) -> bool {
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        let lower = ext.to_ascii_lowercase();
        if SENSITIVE_DOWNLOAD_EXTS.contains(&lower.as_str()) {
            return true;
        }
    }
    if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
        let lower = name.to_ascii_lowercase();
        if lower.starts_with('.') {
            return true;
        }
        for ext in SENSITIVE_DOWNLOAD_EXTS {
            if lower.ends_with(&format!(".{ext}")) {
                return true;
            }
        }
    }
    false
}

fn normalize_local_download_rel_path(rel_path: &str) -> Option<PathBuf> {
    let trimmed = rel_path.trim();
    if trimmed.is_empty()
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
        || trimmed.contains('\\')
        || trimmed.contains("://")
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http:")
        || lower.starts_with("https:")
        || lower.starts_with("file:")
        || lower.starts_with("javascript:")
        || lower.starts_with("data:")
    {
        return None;
    }
    let stripped = trimmed.trim_start_matches('/');
    let stripped = stripped
        .strip_prefix("wp-content/uploads/")
        .unwrap_or(stripped)
        .trim_start_matches('/');
    if stripped.is_empty() {
        return None;
    }
    let rel = Path::new(stripped);
    let mut clean = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(os) => {
                let s = os.to_str()?;
                if s.is_empty() || s.starts_with('.') {
                    return None;
                }
                clean.push(os);
            }
            _ => return None,
        }
    }
    if clean.as_os_str().is_empty() || is_sensitive_download_path(&clean) {
        return None;
    }
    Some(clean)
}

/// Validate a downloadable product file path or external HTTP(S) URL before saving/importing.
pub fn validate_download_file_path(raw_path: &str) -> Result<(), String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("Download file path cannot be empty".into());
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("Download file path contains invalid control characters".into());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Ok(());
    }
    if normalize_local_download_rel_path(trimmed).is_some() {
        Ok(())
    } else {
        Err(format!(
            "Unsafe download file path '{}': local downloads must stay within wp-content/uploads without traversal, dotfiles, or restricted extensions",
            trimmed
        ))
    }
}

pub(crate) fn safe_resolve_local_file(root: &Path, rel_path: &str) -> Option<PathBuf> {
    let rel = normalize_local_download_rel_path(rel_path)?;
    let uploads_dir = root.join("wp-content").join("uploads");
    let canonical_uploads = uploads_dir.canonicalize().ok()?;
    let cand = uploads_dir.join(&rel);
    if !cand.is_file() {
        return None;
    }
    let canon = cand.canonicalize().ok()?;
    if !canon.starts_with(&canonical_uploads) {
        return None;
    }
    // Re-check canonicalized relative components and extension (blocks symlinks inside uploads
    // targeting dotfiles or sensitive file extensions).
    let canon_rel = canon.strip_prefix(&canonical_uploads).ok()?;
    for comp in canon_rel.components() {
        match comp {
            Component::Normal(os) => {
                let s = os.to_str()?;
                if s.is_empty() || s.starts_with('.') {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if is_sensitive_download_path(&canon) {
        return None;
    }
    Some(canon)
}

fn sanitize_download_filename(name: &str, path: &str) -> String {
    let base = Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(name);
    let cleaned: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
        .collect();
    if cleaned.trim().is_empty() {
        "download.bin".into()
    } else {
        cleaned.trim().to_owned()
    }
}

fn guess_content_type(filename: &str) -> &'static str {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".pdf") {
        "application/pdf"
    } else if lower.ends_with(".zip") {
        "application/zip"
    } else if lower.ends_with(".epub") {
        "application/epub+zip"
    } else if lower.ends_with(".txt") {
        "text/plain; charset=UTF-8"
    } else if lower.ends_with(".json") {
        "application/json"
    } else if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else {
        "application/octet-stream"
    }
}

pub fn permission_to_wc_json(perm: &DownloadPermission, site_url: &str) -> JsonValue {
    let expires_str = if perm.expires_at > 0 {
        chrono::DateTime::from_timestamp(perm.expires_at, 0)
            .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default()
    } else {
        "never".into()
    };
    json!({
        "id": perm.id,
        "download_id": perm.download_id,
        "download_url": perm.download_url(site_url),
        "product_id": perm.product_id,
        "order_id": perm.order_id,
        "file_name": perm.file_name,
        "downloads_remaining": if perm.downloads_remaining < 0 { json!("unlimited") } else { json!(perm.downloads_remaining) },
        "download_count": perm.download_count,
        "access_expires": expires_str,
    })
}
