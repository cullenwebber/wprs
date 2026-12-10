//! Pluggable remote object storage for `wp-content/uploads/`.
//!
//! Supports:
//! - `local` (default): local filesystem only (`wp-content/uploads/`).
//! - `s3`: AWS S3, Cloudflare R2, Backblaze B2, MinIO, Tigris, DigitalOcean Spaces
//!   via pure-Rust AWS Signature Version 4 over HTTP/HTTPS (`rustls`).
//! - `vercel_blob`: Vercel Blob REST API (`BLOB_READ_WRITE_TOKEN`).

use chrono::Utc;
use hmac::{Hmac, Mac};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use rustls_pki_types::ServerName;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    io::{Read, Write},
    net::TcpStream,
    sync::{Arc, OnceLock},
    time::Duration,
};
use url::Url;

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageDriver {
    #[default]
    Local,
    S3,
    VercelBlob,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageConfig {
    #[serde(default)]
    pub driver: StorageDriver,
    /// S3 / Cloudflare R2 bucket name.
    #[serde(default)]
    pub bucket: String,
    /// S3 region (`"auto"` for Cloudflare R2, or AWS region like `"us-east-1"`).
    #[serde(default = "default_region")]
    pub region: String,
    /// Custom S3 endpoint URL (required for Cloudflare R2, MinIO, Backblaze B2, etc.).
    #[serde(default)]
    pub endpoint: Option<String>,
    /// S3 / R2 access key ID (or set `R2_ACCESS_KEY_ID` / `S3_ACCESS_KEY_ID` / `AWS_ACCESS_KEY_ID`).
    #[serde(default)]
    pub access_key_id: String,
    /// S3 / R2 secret access key (or set `R2_SECRET_ACCESS_KEY` / `S3_SECRET_ACCESS_KEY` / `AWS_SECRET_ACCESS_KEY`).
    #[serde(default)]
    pub secret_access_key: String,
    /// Vercel Blob token (or set `BLOB_READ_WRITE_TOKEN`).
    #[serde(default)]
    pub token: String,
    /// Optional key prefix inside the bucket/store (e.g. `"uploads"`).
    #[serde(default)]
    pub prefix: String,
    /// Optional public CDN / R2 custom domain / Vercel Blob store URL.
    #[serde(default)]
    pub public_url: Option<String>,
    /// Use path-style S3 URLs (`https://endpoint/bucket/key`). Defaults to `true` when
    /// a custom `endpoint` is configured, `false` for AWS S3.
    #[serde(default)]
    pub path_style: Option<bool>,
    /// HTTP request timeout in seconds (default 30).
    #[serde(default = "default_storage_timeout")]
    pub timeout_seconds: u64,
}

fn default_region() -> String {
    "auto".into()
}

fn default_storage_timeout() -> u64 {
    30
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            driver: StorageDriver::Local,
            bucket: String::new(),
            region: default_region(),
            endpoint: None,
            access_key_id: String::new(),
            secret_access_key: String::new(),
            token: String::new(),
            prefix: String::new(),
            public_url: None,
            path_style: None,
            timeout_seconds: default_storage_timeout(),
        }
    }
}

impl fmt::Debug for StorageConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StorageConfig")
            .field("driver", &self.driver)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("endpoint", &self.endpoint)
            .field("prefix", &self.prefix)
            .field("public_url", &self.public_url)
            .field("credentials", &"[redacted]")
            .finish()
    }
}

impl StorageConfig {
    /// Populate unset credentials/endpoints from standard environment variables
    /// (`R2_*`, `S3_*`, `AWS_*`, `BLOB_READ_WRITE_TOKEN`, `WPRS_STORAGE_PUBLIC_URL`).
    pub fn with_env_defaults(self) -> Self {
        self.with_env_lookup(|names| {
            names.iter().find_map(|k| {
                std::env::var(k)
                    .ok()
                    .map(|v| v.trim().to_owned())
                    .filter(|v| !v.is_empty())
            })
        })
    }

    fn with_env_lookup(mut self, env_first: impl Fn(&[&str]) -> Option<String>) -> Self {
        if self.driver == StorageDriver::Local {
            if let Some(d) = env_first(&["WPRS_STORAGE_DRIVER"]) {
                match d.to_ascii_lowercase().as_str() {
                    "s3" | "r2" => self.driver = StorageDriver::S3,
                    "vercel_blob" | "vercel-blob" => self.driver = StorageDriver::VercelBlob,
                    _ => {}
                }
            } else if env_first(&["BLOB_READ_WRITE_TOKEN"]).is_some()
                && self.bucket.is_empty()
                && self.access_key_id.is_empty()
            {
                self.driver = StorageDriver::VercelBlob;
            }
        }

        if self.bucket.is_empty()
            && let Some(v) = env_first(&[
                "WPRS_STORAGE_BUCKET",
                "R2_BUCKET",
                "S3_BUCKET",
                "AWS_BUCKET",
            ])
        {
            self.bucket = v;
        }
        if (self.region.is_empty() || self.region == "auto")
            && let Some(v) = env_first(&[
                "WPRS_STORAGE_REGION",
                "R2_REGION",
                "S3_REGION",
                "AWS_REGION",
                "AWS_DEFAULT_REGION",
            ])
        {
            self.region = v;
        }
        if self.endpoint.as_deref().is_none_or(str::is_empty)
            && let Some(v) = env_first(&[
                "WPRS_STORAGE_ENDPOINT",
                "R2_ENDPOINT",
                "S3_ENDPOINT",
                "AWS_ENDPOINT",
            ])
        {
            self.endpoint = Some(v);
        }
        if self.path_style.is_none()
            && let Some(v) = env_first(&["WPRS_STORAGE_PATH_STYLE", "AWS_USE_PATH_STYLE_ENDPOINT"])
        {
            match v.to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" => self.path_style = Some(true),
                "0" | "false" | "no" => self.path_style = Some(false),
                _ => {}
            }
        }
        if self.access_key_id.is_empty()
            && let Some(v) = env_first(&[
                "WPRS_STORAGE_ACCESS_KEY_ID",
                "R2_ACCESS_KEY_ID",
                "S3_ACCESS_KEY_ID",
                "AWS_ACCESS_KEY_ID",
            ])
        {
            self.access_key_id = v;
        }
        if self.secret_access_key.is_empty()
            && let Some(v) = env_first(&[
                "WPRS_STORAGE_SECRET_ACCESS_KEY",
                "R2_SECRET_ACCESS_KEY",
                "S3_SECRET_ACCESS_KEY",
                "AWS_SECRET_ACCESS_KEY",
            ])
        {
            self.secret_access_key = v;
        }
        if self.token.is_empty()
            && let Some(v) = env_first(&["BLOB_READ_WRITE_TOKEN", "WPRS_VERCEL_BLOB_TOKEN"])
        {
            self.token = v;
        }
        if self.public_url.as_deref().is_none_or(str::is_empty)
            && let Some(v) = env_first(&[
                "WPRS_STORAGE_PUBLIC_URL",
                "R2_PUBLIC_URL",
                "S3_PUBLIC_URL",
                "AWS_URL",
            ])
        {
            self.public_url = Some(v);
        }
        // Vercel Blob public stores follow https://<storeId>.public.blob.vercel-storage.com
        // where <storeId> is the segment after `vercel_blob_rw_` in BLOB_READ_WRITE_TOKEN.
        if self.driver == StorageDriver::VercelBlob
            && self.public_url.as_deref().is_none_or(str::is_empty)
            && let Some(rest) = self.token.strip_prefix("vercel_blob_rw_")
            && let Some((store_id, _)) = rest.split_once('_')
            && !store_id.is_empty()
            && store_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            self.public_url = Some(format!(
                "https://{}.public.blob.vercel-storage.com",
                store_id.to_ascii_lowercase()
            ));
        }
        self
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(1..=300).contains(&self.timeout_seconds) {
            return Err("storage.timeout_seconds must be between 1 and 300".into());
        }
        if let Some(ref pub_url) = self.public_url
            && !pub_url.is_empty()
            && Url::parse(pub_url).is_err()
        {
            return Err("storage.public_url must be a valid http(s) URL".into());
        }
        match self.driver {
            StorageDriver::Local => Ok(()),
            StorageDriver::S3 => {
                if self.bucket.is_empty() {
                    return Err("storage.bucket is required for s3 storage".into());
                }
                if self.access_key_id.is_empty() || self.secret_access_key.is_empty() {
                    return Err(
                        "storage.access_key_id and storage.secret_access_key (or R2/S3/AWS env vars) are required for s3 storage"
                            .into(),
                    );
                }
                if let Some(ref ep) = self.endpoint
                    && !ep.is_empty()
                    && Url::parse(ep).is_err()
                {
                    return Err("storage.endpoint must be a valid http(s) URL".into());
                }
                Ok(())
            }
            StorageDriver::VercelBlob => {
                if self.token.is_empty() {
                    return Err(
                        "storage.token (or BLOB_READ_WRITE_TOKEN) is required for vercel_blob storage"
                            .into(),
                    );
                }
                Ok(())
            }
        }
    }
}

/// Fetched object payload and optional `Content-Type` header.
pub type StoredObject = (Vec<u8>, Option<String>);

/// Active uploads storage client. Cheap to share via `Arc<UploadStorage>`.
#[derive(Clone, Debug)]
pub struct UploadStorage {
    config: StorageConfig,
}

impl UploadStorage {
    pub fn new(config: StorageConfig) -> Result<Self, String> {
        config.validate()?;
        Ok(Self { config })
    }

    pub fn local() -> Self {
        Self {
            config: StorageConfig::default(),
        }
    }

    pub fn driver(&self) -> StorageDriver {
        self.config.driver
    }

    pub fn is_remote(&self) -> bool {
        self.config.driver != StorageDriver::Local
    }

    /// Normalize a relative upload path (e.g. `2026/12/photo.jpg`) and prepend optional `prefix`.
    pub fn object_key(&self, rel_path: &str) -> String {
        let clean = rel_path
            .replace(['\\', '\0'], "/")
            .split('/')
            .filter(|seg| !seg.is_empty() && *seg != "." && *seg != "..")
            .collect::<Vec<_>>()
            .join("/");
        let prefix = self.config.prefix.trim_matches('/');
        if prefix.is_empty() {
            clean
        } else {
            format!("{prefix}/{clean}")
        }
    }

    /// Public CDN / R2 / Vercel Blob URL for `rel_path`, if `public_url` is configured.
    pub fn public_url_for(&self, rel_path: &str) -> Option<String> {
        let base = self.config.public_url.as_deref()?.trim_end_matches('/');
        if base.is_empty() {
            return None;
        }
        let key = self.object_key(rel_path);
        Some(format!("{base}/{key}"))
    }

    /// Upload an object to remote storage. No-op when `driver == Local`.
    pub fn put(&self, rel_path: &str, data: &[u8], content_type: &str) -> Result<(), String> {
        match self.config.driver {
            StorageDriver::Local => Ok(()),
            StorageDriver::S3 => self.s3_put(rel_path, data, content_type),
            StorageDriver::VercelBlob => self.vercel_blob_put(rel_path, data, content_type),
        }
    }

    /// Fetch an object from remote storage. Returns `Ok(None)` if not found (404).
    pub fn get(&self, rel_path: &str) -> Result<Option<StoredObject>, String> {
        match self.config.driver {
            StorageDriver::Local => Ok(None),
            StorageDriver::S3 => self.s3_get(rel_path),
            StorageDriver::VercelBlob => self.vercel_blob_get(rel_path),
        }
    }

    /// Delete an object from remote storage. No-op when `driver == Local`.
    pub fn delete(&self, rel_path: &str) -> Result<(), String> {
        match self.config.driver {
            StorageDriver::Local => Ok(()),
            StorageDriver::S3 => self.s3_delete(rel_path),
            StorageDriver::VercelBlob => self.vercel_blob_delete(rel_path),
        }
    }

    fn s3_url(&self, rel_path: &str) -> Result<Url, String> {
        let key = uri_encode_path(&self.object_key(rel_path));
        let path_style = self.config.path_style.unwrap_or_else(|| {
            self.config
                .endpoint
                .as_deref()
                .is_some_and(|e| !e.is_empty())
        });
        let base = match self.config.endpoint.as_deref().filter(|e| !e.is_empty()) {
            Some(ep) => ep.trim_end_matches('/').to_owned(),
            None => {
                let region = if self.config.region.is_empty() || self.config.region == "auto" {
                    "us-east-1"
                } else {
                    &self.config.region
                };
                format!("https://s3.{region}.amazonaws.com")
            }
        };
        let full = if path_style {
            format!("{base}/{}/{}", self.config.bucket, key)
        } else {
            let parsed = Url::parse(&base).map_err(|e| format!("invalid S3 endpoint: {e}"))?;
            let scheme = parsed.scheme();
            let host = parsed.host_str().ok_or("S3 endpoint missing host")?;
            let port_part = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
            format!("{scheme}://{}.{host}{port_part}/{key}", self.config.bucket)
        };
        Url::parse(&full).map_err(|e| format!("invalid S3 object URL: {e}"))
    }

    fn s3_put(&self, rel_path: &str, data: &[u8], content_type: &str) -> Result<(), String> {
        let url = self.s3_url(rel_path)?;
        let extra = [("content-type", content_type)];
        let resp = self.s3_signed_request("PUT", &url, &extra, data)?;
        if (200..300).contains(&resp.status) {
            Ok(())
        } else {
            Err(format!("S3 PUT failed with HTTP {}", resp.status))
        }
    }

    fn s3_get(&self, rel_path: &str) -> Result<Option<StoredObject>, String> {
        let url = self.s3_url(rel_path)?;
        let resp = self.s3_signed_request("GET", &url, &[], &[])?;
        if resp.status == 404 {
            return Ok(None);
        }
        if (200..300).contains(&resp.status) {
            Ok(Some((resp.body, resp.content_type)))
        } else {
            Err(format!("S3 GET failed with HTTP {}", resp.status))
        }
    }

    fn s3_delete(&self, rel_path: &str) -> Result<(), String> {
        let url = self.s3_url(rel_path)?;
        let resp = self.s3_signed_request("DELETE", &url, &[], &[])?;
        if (200..300).contains(&resp.status) || resp.status == 404 {
            Ok(())
        } else {
            Err(format!("S3 DELETE failed with HTTP {}", resp.status))
        }
    }

    fn s3_signed_request(
        &self,
        method: &str,
        url: &Url,
        extra_headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResp, String> {
        let now = Utc::now();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let date_stamp = now.format("%Y%m%d").to_string();
        let region = if self.config.region.is_empty() {
            "auto"
        } else {
            &self.config.region
        };
        let headers = sign_s3_v4(
            method,
            url,
            region,
            &self.config.access_key_id,
            &self.config.secret_access_key,
            &amz_date,
            &date_stamp,
            extra_headers,
            body,
        );
        send_http(
            method,
            url,
            &headers,
            body,
            Duration::from_secs(self.config.timeout_seconds),
        )
    }

    fn vercel_blob_base(&self) -> &str {
        self.config
            .endpoint
            .as_deref()
            .filter(|e| !e.is_empty())
            .unwrap_or("https://blob.vercel-storage.com")
            .trim_end_matches('/')
    }

    fn vercel_blob_put(
        &self,
        rel_path: &str,
        data: &[u8],
        content_type: &str,
    ) -> Result<(), String> {
        let key = uri_encode_path(&self.object_key(rel_path));
        let url = Url::parse(&format!("{}/{key}", self.vercel_blob_base()))
            .map_err(|e| format!("invalid Vercel Blob URL: {e}"))?;
        let auth = format!("Bearer {}", self.config.token);
        let headers = vec![
            ("Authorization".to_owned(), auth),
            ("x-api-version".to_owned(), "7".to_owned()),
            ("x-content-type".to_owned(), content_type.to_owned()),
            ("x-add-random-suffix".to_owned(), "0".to_owned()),
            ("Content-Type".to_owned(), content_type.to_owned()),
        ];
        let resp = send_http(
            "PUT",
            &url,
            &headers,
            data,
            Duration::from_secs(self.config.timeout_seconds),
        )?;
        if (200..300).contains(&resp.status) {
            Ok(())
        } else {
            Err(format!("Vercel Blob PUT failed with HTTP {}", resp.status))
        }
    }

    fn vercel_blob_get(&self, rel_path: &str) -> Result<Option<StoredObject>, String> {
        let Some(pub_url) = self.public_url_for(rel_path) else {
            return Ok(None);
        };
        let url =
            Url::parse(&pub_url).map_err(|e| format!("invalid Vercel Blob public URL: {e}"))?;
        let resp = send_http(
            "GET",
            &url,
            &[],
            &[],
            Duration::from_secs(self.config.timeout_seconds),
        )?;
        if resp.status == 404 {
            return Ok(None);
        }
        if (200..300).contains(&resp.status) {
            Ok(Some((resp.body, resp.content_type)))
        } else {
            Err(format!("Vercel Blob GET failed with HTTP {}", resp.status))
        }
    }

    fn vercel_blob_delete(&self, rel_path: &str) -> Result<(), String> {
        let Some(pub_url) = self.public_url_for(rel_path) else {
            return Ok(());
        };
        let url = Url::parse(&format!("{}/delete", self.vercel_blob_base()))
            .map_err(|e| format!("invalid Vercel Blob delete URL: {e}"))?;
        let payload = serde_json::json!({ "urls": [pub_url] }).to_string();
        let headers = vec![
            (
                "Authorization".to_owned(),
                format!("Bearer {}", self.config.token),
            ),
            ("x-api-version".to_owned(), "7".to_owned()),
            ("Content-Type".to_owned(), "application/json".to_owned()),
        ];
        let resp = send_http(
            "POST",
            &url,
            &headers,
            payload.as_bytes(),
            Duration::from_secs(self.config.timeout_seconds),
        )?;
        if (200..300).contains(&resp.status) || resp.status == 404 {
            Ok(())
        } else {
            Err(format!(
                "Vercel Blob DELETE failed with HTTP {}",
                resp.status
            ))
        }
    }
}

/// Compute AWS Signature Version 4 headers for an S3-compatible request.
#[allow(clippy::too_many_arguments)]
pub fn sign_s3_v4(
    method: &str,
    url: &Url,
    region: &str,
    access_key_id: &str,
    secret_access_key: &str,
    amz_date: &str,
    date_stamp: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> Vec<(String, String)> {
    let payload_hash = sha256_hex(body);
    let host_hdr = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or("")),
        None => url.host_str().unwrap_or("").to_owned(),
    };

    let mut canonical_headers: Vec<(String, String)> = vec![
        ("host".to_owned(), host_hdr),
        ("x-amz-content-sha256".to_owned(), payload_hash.clone()),
        ("x-amz-date".to_owned(), amz_date.to_owned()),
    ];
    for (k, v) in extra_headers {
        canonical_headers.push((k.to_ascii_lowercase(), v.trim().to_owned()));
    }
    canonical_headers.sort_by(|a, b| a.0.cmp(&b.0));

    let canonical_headers_str: String = canonical_headers
        .iter()
        .map(|(k, v)| format!("{k}:{v}\n"))
        .collect();
    let signed_headers: String = canonical_headers
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");

    let canonical_uri = if url.path().is_empty() {
        "/"
    } else {
        url.path()
    };
    let canonical_query = url.query().unwrap_or("");
    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers_str}\n{signed_headers}\n{payload_hash}"
    );

    let credential_scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );

    let k_date = hmac_sha256(
        format!("AWS4{secret_access_key}").as_bytes(),
        date_stamp.as_bytes(),
    );
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );

    let mut out = vec![
        ("Authorization".to_owned(), authorization),
        ("x-amz-date".to_owned(), amz_date.to_owned()),
        ("x-amz-content-sha256".to_owned(), payload_hash),
    ];
    for (k, v) in extra_headers {
        out.push(((*k).to_owned(), (*v).to_owned()));
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    hex_lower(&Sha256::digest(data))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC key");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn uri_encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

struct HttpResp {
    status: u16,
    content_type: Option<String>,
    body: Vec<u8>,
}

fn shared_tls_config() -> Arc<ClientConfig> {
    static CFG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    Arc::clone(CFG.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Arc::new(
            ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    }))
}

fn send_http(
    method: &str,
    url: &Url,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
) -> Result<HttpResp, String> {
    let host = url.host_str().ok_or("URL missing host")?;
    let is_https = url.scheme() == "https";
    let port = url.port().unwrap_or(if is_https { 443 } else { 80 });
    let addr = format!("{host}:{port}");
    let tcp = TcpStream::connect(&addr).map_err(|e| format!("storage connect error: {e}"))?;
    let _ = tcp.set_read_timeout(Some(timeout));
    let _ = tcp.set_write_timeout(Some(timeout));

    let path_and_query = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    let host_hdr = match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_owned(),
    };

    let has_ctl = |s: &str| s.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0));
    if has_ctl(method) || has_ctl(&path_and_query) || has_ctl(&host_hdr) {
        return Err("invalid control character in HTTP request line/host".to_owned());
    }
    let mut req = format!(
        "{method} {path_and_query} HTTP/1.1\r\nHost: {host_hdr}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        if has_ctl(k) || k.contains(':') || has_ctl(v) {
            return Err("invalid control character in HTTP header".to_owned());
        }
        if !k.eq_ignore_ascii_case("host") && !k.eq_ignore_ascii_case("content-length") {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    req.push_str("\r\n");

    let mut wire = Vec::with_capacity(req.len() + body.len());
    wire.extend_from_slice(req.as_bytes());
    wire.extend_from_slice(body);

    const MAX_STORAGE_RESP_BYTES: u64 = 32 * 1024 * 1024;
    let raw = if is_https {
        let server_name = ServerName::try_from(host.to_owned())
            .map_err(|_| "invalid TLS server name".to_owned())?;
        let conn = ClientConnection::new(shared_tls_config(), server_name)
            .map_err(|e| format!("TLS init error: {e}"))?;
        let mut tls = StreamOwned::new(conn, tcp);
        tls.write_all(&wire)
            .and_then(|()| tls.flush())
            .map_err(|e| format!("TLS write error: {e}"))?;
        let mut buf = Vec::new();
        let mut limited = tls.take(MAX_STORAGE_RESP_BYTES + 1);
        match limited.read_to_end(&mut buf) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof && !buf.is_empty() => {}
            Err(e) => return Err(format!("TLS read error: {e}")),
        }
        if buf.len() as u64 > MAX_STORAGE_RESP_BYTES {
            return Err("HTTP response from storage exceeded size limit".to_owned());
        }
        buf
    } else {
        let mut s = tcp;
        s.write_all(&wire)
            .and_then(|()| s.flush())
            .map_err(|e| format!("HTTP write error: {e}"))?;
        let mut buf = Vec::new();
        s.take(MAX_STORAGE_RESP_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("HTTP read error: {e}"))?;
        if buf.len() as u64 > MAX_STORAGE_RESP_BYTES {
            return Err("HTTP response from storage exceeded size limit".to_owned());
        }
        buf
    };

    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> Result<HttpResp, String> {
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("malformed HTTP response from storage")?;
    let head = std::str::from_utf8(&raw[..sep]).map_err(|_| "non-UTF8 HTTP response headers")?;
    let mut lines = head.lines();
    let status_line = lines.next().ok_or("missing HTTP status line")?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("invalid HTTP status code")?;
    let mut content_type = None;
    let mut chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let vl = v.trim();
            if kl == "content-type" {
                content_type = Some(vl.to_owned());
            } else if kl == "transfer-encoding" && vl.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            }
        }
    }
    let body_raw = &raw[sep + 4..];
    let body = if chunked {
        decode_chunked(body_raw)
    } else {
        body_raw.to_vec()
    };
    Ok(HttpResp {
        status,
        content_type,
        body,
    })
}

fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(crlf) = data.windows(2).position(|w| w == b"\r\n") {
        let size_str = std::str::from_utf8(&data[..crlf]).unwrap_or("").trim();
        let size_hex = size_str.split(';').next().unwrap_or("");
        let Ok(size) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        data = &data[crlf + 2..];
        if size == 0 || data.len() < size {
            break;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Mutex;
    use std::thread;

    #[test]
    fn s3_sigv4_signature_is_deterministic_and_well_formed() {
        let url = Url::parse("https://acct.r2.cloudflarestorage.com/my-bucket/2026/12/photo.png")
            .unwrap();
        let hdrs = sign_s3_v4(
            "PUT",
            &url,
            "auto",
            "AKIAEXAMPLE",
            "SECRETEXAMPLE",
            "20261203T080000Z",
            "20261203",
            &[("content-type", "image/png")],
            b"png-bytes",
        );
        let auth = hdrs
            .iter()
            .find(|(k, _)| k == "Authorization")
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert!(auth.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIAEXAMPLE/20261203/auto/s3/aws4_request, SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date, Signature="
        ));
        let sig = auth.rsplit("Signature=").next().unwrap();
        assert_eq!(sig.len(), 64);
    }

    #[test]
    fn s3_and_vercel_blob_roundtrip_against_mock_http_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let store: Arc<Mutex<std::collections::HashMap<String, Vec<u8>>>> =
            Arc::new(Mutex::new(std::collections::HashMap::new()));
        let store_srv = Arc::clone(&store);

        let handle = thread::spawn(move || {
            for stream in listener.incoming().take(5).flatten() {
                let mut s = stream;
                let mut buf = vec![0u8; 65536];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = &buf[..n];
                let sep = req.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(n);
                let head = String::from_utf8_lossy(&req[..sep]);
                let mut first = head.lines().next().unwrap_or("").split_whitespace();
                let method = first.next().unwrap_or("GET");
                let path = first.next().unwrap_or("/").to_owned();
                let body = if sep + 4 <= n {
                    req[sep + 4..].to_vec()
                } else {
                    Vec::new()
                };

                let mut map = store_srv.lock().unwrap();
                match method {
                    "PUT" => {
                        map.insert(path, body);
                        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
                    }
                    "GET" => {
                        if let Some(data) = map.get(&path) {
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\n\r\n",
                                data.len()
                            );
                            let _ = s.write_all(resp.as_bytes());
                            let _ = s.write_all(data);
                        } else {
                            let _ =
                                s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                        }
                    }
                    "DELETE" => {
                        map.remove(&path);
                        let _ =
                            s.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
                    }
                    "POST" => {
                        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
                    }
                    _ => {
                        let _ = s.write_all(
                            b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n",
                        );
                    }
                }
            }
        });

        // 1. Test S3 / R2 put -> get -> delete -> get(404)
        let s3_cfg = StorageConfig {
            driver: StorageDriver::S3,
            bucket: "wp-uploads".into(),
            region: "auto".into(),
            endpoint: Some(format!("http://127.0.0.1:{port}")),
            access_key_id: "test-key".into(),
            secret_access_key: "test-secret".into(),
            prefix: "media".into(),
            public_url: Some("https://cdn.example.test".into()),
            ..StorageConfig::default()
        };
        let s3 = UploadStorage::new(s3_cfg).unwrap();
        assert_eq!(
            s3.public_url_for("2026/12/hero.png").as_deref(),
            Some("https://cdn.example.test/media/2026/12/hero.png")
        );
        s3.put("2026/12/hero.png", b"hello-r2", "image/png")
            .unwrap();
        let (bytes, ct) = s3.get("2026/12/hero.png").unwrap().unwrap();
        assert_eq!(bytes, b"hello-r2");
        assert_eq!(ct.as_deref(), Some("image/png"));
        s3.delete("2026/12/hero.png").unwrap();
        assert!(s3.get("2026/12/hero.png").unwrap().is_none());

        // 2. Test Vercel Blob put
        let vb_cfg = StorageConfig {
            driver: StorageDriver::VercelBlob,
            endpoint: Some(format!("http://127.0.0.1:{port}")),
            token: "vercel_blob_rw_test".into(),
            public_url: Some("https://abc.public.blob.vercel-storage.com".into()),
            ..StorageConfig::default()
        };
        let vb = UploadStorage::new(vb_cfg).unwrap();
        vb.put("2026/12/banner.png", b"hello-vercel", "image/png")
            .unwrap();

        handle.join().unwrap();
    }

    #[test]
    fn object_key_strips_path_traversal_and_nul() {
        let cfg = StorageConfig {
            driver: StorageDriver::S3,
            bucket: "wp-uploads".into(),
            region: "auto".into(),
            endpoint: Some("https://s3.example.test".into()),
            access_key_id: "k".into(),
            secret_access_key: "s".into(),
            prefix: "media".into(),
            ..StorageConfig::default()
        };
        let s3 = UploadStorage::new(cfg).unwrap();
        let key = s3.object_key("../../etc/passwd\0.png");
        assert!(!key.contains(".."));
        assert!(!key.contains('\0'));
        assert!(key.starts_with("media/"));
    }

    #[test]
    fn env_defaults_support_laravel_cloud_aws_object_storage_vars() {
        let vars = [
            ("AWS_BUCKET", "lc-media-bucket"),
            ("AWS_DEFAULT_REGION", "us-east-1"),
            ("AWS_ENDPOINT", "https://objects.laravel.cloud"),
            ("AWS_URL", "https://cdn.example.test"),
            ("AWS_ACCESS_KEY_ID", "lc-key"),
            ("AWS_SECRET_ACCESS_KEY", "lc-secret"),
            ("AWS_USE_PATH_STYLE_ENDPOINT", "true"),
        ];
        let cfg = StorageConfig {
            driver: StorageDriver::S3,
            ..StorageConfig::default()
        }
        .with_env_lookup(|names| {
            names.iter().find_map(|k| {
                vars.iter()
                    .find(|(ek, _)| ek == k)
                    .map(|(_, v)| (*v).to_owned())
            })
        });
        assert_eq!(cfg.bucket, "lc-media-bucket");
        assert_eq!(cfg.region, "us-east-1");
        assert_eq!(
            cfg.endpoint.as_deref(),
            Some("https://objects.laravel.cloud")
        );
        assert_eq!(cfg.public_url.as_deref(), Some("https://cdn.example.test"));
        assert_eq!(cfg.access_key_id, "lc-key");
        assert_eq!(cfg.secret_access_key, "lc-secret");
        assert_eq!(cfg.path_style, Some(true));
        assert!(cfg.validate().is_ok());
    }
}
