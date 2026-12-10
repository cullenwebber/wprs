//! Opt-in `wp-admin` JavaScript bundler (`[server] bundle_admin_scripts = true`).
//!
//! WordPress refuses to concatenate scripts that have attached inline `before`,
//! `after`, or `wp.i18n` translation snippets, leaving ~95 separate `<script>`
//! tags in `post.php` / `site-editor.php`. When enabled, this module folds each
//! contiguous run of local external JS files and static inline JS snippets in
//! the HTML `<body>` into a single content-addressed, pre-compressed Brotli/Gzip
//! bundle served zero-copy on the Tokio edge at `/__wprs/bundle/<hash>.js` with
//! `Cache-Control: public, max-age=31536000, immutable`.
//!
//! Disabled by default so strict WordPress 7.2 HTML parity tests see zero
//! byte differences.

use super::assets::{self, AssetCache};
use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::RwLock;
use wprs_cache::{AcceptedEncodings, ContentEncoding};

const MAX_BUNDLES: usize = 64;
const MAX_STATIC_INLINE_BYTES: usize = 256 * 1024;
const BUNDLE_PREFIX: &str = "/__wprs/bundle/";

#[derive(Clone)]
struct CachedJsBundle {
    body: Bytes,
    content_length: HeaderValue,
    gzip: Option<Bytes>,
    gzip_length: Option<HeaderValue>,
    brotli: Option<Bytes>,
    brotli_length: Option<HeaderValue>,
}

/// Process-wide cache of pre-compressed admin JS bundles served on the Tokio edge.
#[derive(Default)]
pub struct JsBundleCache {
    bundles: RwLock<HashMap<String, CachedJsBundle>>,
}

impl JsBundleCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Serve `GET`/`HEAD /__wprs/bundle/<hash>.js` directly from RAM on the
    /// Tokio async edge without checking out a DB connection or Rayon worker.
    pub fn serve_edge(
        &self,
        method: &str,
        raw_path: &str,
        accepted: AcceptedEncodings,
    ) -> Option<Response> {
        let rest = raw_path.strip_prefix(BUNDLE_PREFIX)?;
        let hash = rest.strip_suffix(".js")?;
        if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let entry = {
            let guard = self.bundles.read().expect("js bundle lock");
            guard.get(hash).cloned()
        }?;
        if !matches!(method, "GET" | "HEAD") {
            let mut resp = Response::new(Body::empty());
            *resp.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
            resp.headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
            return Some(resp);
        }
        let encoding = accepted.choose(entry.brotli.is_some(), entry.gzip.is_some());
        let encoded = match encoding {
            ContentEncoding::Brotli => entry
                .brotli
                .as_ref()
                .zip(entry.brotli_length.as_ref())
                .map(|(b, l)| (b, l, HeaderValue::from_static("br"))),
            ContentEncoding::Gzip => entry
                .gzip
                .as_ref()
                .zip(entry.gzip_length.as_ref())
                .map(|(b, l)| (b, l, HeaderValue::from_static("gzip"))),
            ContentEncoding::Identity => None,
        };
        let (body, content_length, ce_header) = if let Some((payload, len, ce)) = encoded {
            (
                if method == "HEAD" {
                    Body::empty()
                } else {
                    Body::from(payload.clone())
                },
                len.clone(),
                Some(ce),
            )
        } else {
            (
                if method == "HEAD" {
                    Body::empty()
                } else {
                    Body::from(entry.body.clone())
                },
                entry.content_length.clone(),
                None,
            )
        };
        let mut response = Response::new(body);
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript; charset=UTF-8"),
        );
        headers.insert(header::CONTENT_LENGTH, content_length);
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
        headers.insert(
            HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        );
        if let Some(ce) = ce_header {
            headers.insert(header::CONTENT_ENCODING, ce);
            headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        }
        Some(response)
    }

    fn contains(&self, hash: &str) -> bool {
        self.bundles
            .read()
            .expect("js bundle lock")
            .contains_key(hash)
    }

    fn insert(&self, hash: String, body: Bytes) {
        let content_length: HeaderValue = body.len().into();
        let (gzip, brotli) = assets::compress_js(&body);
        let gzip_length = gzip.as_ref().map(|g| g.len().into());
        let brotli_length = brotli.as_ref().map(|b| b.len().into());
        let entry = CachedJsBundle {
            body,
            content_length,
            gzip,
            gzip_length,
            brotli,
            brotli_length,
        };
        let mut guard = self.bundles.write().expect("js bundle lock");
        if guard.len() >= MAX_BUNDLES
            && !guard.contains_key(&hash)
            && let Some(evict_key) = guard.keys().next().cloned()
        {
            guard.remove(&evict_key);
        }
        guard.insert(hash, entry);
    }
}

#[derive(Debug)]
enum RunItem<'a> {
    External {
        path: String,
        query: String,
        original_tag: &'a [u8],
    },
    Inline {
        code: &'a [u8],
        original_tag: &'a [u8],
    },
}

/// Rewrite contiguous runs of local static `<script>` tags in the `<body>` of a
/// `wp-admin` HTML document into immutable cached `/__wprs/bundle/<hash>.js` tags.
pub fn bundle_admin_html(
    html: Vec<u8>,
    asset_cache: &AssetCache,
    bundle_cache: &JsBundleCache,
) -> Vec<u8> {
    let Some(body_start) = find_ascii_icase(&html, b"</head>") else {
        return html;
    };
    let head_end = body_start + b"</head>".len();
    let mut out = Vec::with_capacity(html.len());
    out.extend_from_slice(&html[..head_end]);

    let body = &html[head_end..];
    let mut cursor = 0usize;
    let mut run: Vec<RunItem<'_>> = Vec::new();
    let mut run_external_count = 0usize;
    let mut pending_ws: &[u8] = &[];

    while let Some(rel) = find_script_open(&body[cursor..]) {
        let tag_start = cursor + rel;
        let between = &body[cursor..tag_start];

        let Some(open_end_rel) = body[tag_start..].iter().position(|&b| b == b'>') else {
            break;
        };
        let open_end = tag_start + open_end_rel + 1;
        let Some(close_rel) = find_ascii_icase(&body[open_end..], b"</script>") else {
            break;
        };
        let close_start = open_end + close_rel;
        let tag_end = close_start + b"</script>".len();

        let open_tag = &body[tag_start..open_end];
        let inner = &body[open_end..close_start];
        let full_tag = &body[tag_start..tag_end];

        let only_ws_between = between.iter().all(u8::is_ascii_whitespace);
        if !only_ws_between && !run.is_empty() {
            flush_run(
                &mut out,
                &mut run,
                &mut run_external_count,
                asset_cache,
                bundle_cache,
            );
            out.extend_from_slice(pending_ws);
            pending_ws = &[];
        }
        if !run.is_empty() {
            pending_ws = between;
        } else {
            out.extend_from_slice(between);
        }

        if let Some(item) = classify_script(open_tag, inner, full_tag) {
            if matches!(item, RunItem::External { .. }) {
                run_external_count += 1;
            }
            run.push(item);
            pending_ws = &[];
        } else {
            if !run.is_empty() {
                flush_run(
                    &mut out,
                    &mut run,
                    &mut run_external_count,
                    asset_cache,
                    bundle_cache,
                );
                out.extend_from_slice(pending_ws);
                pending_ws = &[];
            }
            out.extend_from_slice(full_tag);
        }

        cursor = tag_end;
    }

    if !run.is_empty() {
        flush_run(
            &mut out,
            &mut run,
            &mut run_external_count,
            asset_cache,
            bundle_cache,
        );
        out.extend_from_slice(pending_ws);
    }
    out.extend_from_slice(&body[cursor..]);
    out
}

fn flush_run(
    out: &mut Vec<u8>,
    run: &mut Vec<RunItem<'_>>,
    external_count: &mut usize,
    asset_cache: &AssetCache,
    bundle_cache: &JsBundleCache,
) {
    // Only bundle when there is at least 1 external script and >= 2 total items
    // (or >= 2 external scripts). Otherwise emit original tags unchanged.
    if *external_count == 0 || run.len() < 2 {
        for item in run.drain(..) {
            match item {
                RunItem::External { original_tag, .. } | RunItem::Inline { original_tag, .. } => {
                    out.extend_from_slice(original_tag);
                    out.push(b'\n');
                }
            }
        }
        *external_count = 0;
        return;
    }

    let mut hasher = Sha256::new();
    hasher.update(b"wprs-js-bundle-v1\n");
    for item in run.iter() {
        match item {
            RunItem::External { path, query, .. } => {
                hasher.update(b"E:");
                hasher.update(path.as_bytes());
                hasher.update(b"?");
                hasher.update(query.as_bytes());
                hasher.update(b"\n");
            }
            RunItem::Inline { code, .. } => {
                hasher.update(b"I:");
                hasher.update((code.len() as u64).to_le_bytes());
                hasher.update(code);
                hasher.update(b"\n");
            }
        }
    }
    let digest = hasher.finalize();
    let hash = format!(
        "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7]
    );

    if !bundle_cache.contains(&hash) {
        let mut combined = Vec::with_capacity(256 * 1024);
        let mut ok = true;
        for item in run.iter() {
            match item {
                RunItem::External { path, query, .. } => {
                    let Some(bytes) = assets::read_script_bytes(asset_cache, path, query) else {
                        ok = false;
                        break;
                    };
                    combined.extend_from_slice(&bytes);
                    combined.extend_from_slice(b"\n;\n");
                }
                RunItem::Inline { code, .. } => {
                    combined.extend_from_slice(code);
                    combined.extend_from_slice(b"\n;\n");
                }
            }
        }
        if !ok {
            // Fall back to emitting original tags if any script file could not be read.
            for item in run.drain(..) {
                match item {
                    RunItem::External { original_tag, .. }
                    | RunItem::Inline { original_tag, .. } => {
                        out.extend_from_slice(original_tag);
                        out.push(b'\n');
                    }
                }
            }
            *external_count = 0;
            return;
        }
        bundle_cache.insert(hash.clone(), Bytes::from(combined));
    }

    out.extend_from_slice(b"<script src=\"");
    out.extend_from_slice(BUNDLE_PREFIX.as_bytes());
    out.extend_from_slice(hash.as_bytes());
    out.extend_from_slice(b".js\"></script>\n");
    run.clear();
    *external_count = 0;
}

fn classify_script<'a>(
    open_tag: &'a [u8],
    inner: &'a [u8],
    full_tag: &'a [u8],
) -> Option<RunItem<'a>> {
    let attrs = std::str::from_utf8(open_tag).ok()?;
    let lower = attrs.to_ascii_lowercase();
    if lower.contains(" async") || lower.contains(" defer") || lower.contains(" nomodule") {
        return None;
    }
    if let Some(script_type) = extract_attr(attrs, "type") {
        let t = script_type.trim().to_ascii_lowercase();
        if !t.is_empty() && t != "text/javascript" && t != "application/javascript" {
            return None;
        }
    }
    if let Some(src_raw) = extract_attr(attrs, "src") {
        // Must have empty body for external scripts.
        if !inner.iter().all(u8::is_ascii_whitespace) {
            return None;
        }
        let src = decode_html_amp(&src_raw);
        let (path, query) = extract_local_script_path(&src)?;
        // Keep TinyMCE and emoji scripts unbundled because they inspect
        // `document.currentScript.src` to locate sibling theme/plugin files.
        if path.starts_with("/wp-includes/js/tinymce/") || path.contains("wp-emoji-release") {
            return None;
        }
        return Some(RunItem::External {
            path,
            query,
            original_tag: full_tag,
        });
    }

    // Inline script: only fold static, non-request-specific snippets.
    if inner.len() > MAX_STATIC_INLINE_BYTES {
        return None;
    }
    if is_dynamic_inline(attrs, inner) {
        return None;
    }
    Some(RunItem::Inline {
        code: inner,
        original_tag: full_tag,
    })
}

fn is_dynamic_inline(open_attrs: &str, code: &[u8]) -> bool {
    if let Some(id) = extract_attr(open_attrs, "id") {
        if matches!(
            id.as_str(),
            "heartbeat-js-extra"
                | "wp-api-request-js-extra"
                | "wp-api-fetch-js-after"
                | "wp-data-js-after"
                | "wp-preferences-js-after"
                | "wp-editor-js-before"
                | "wp-edit-post-js-after"
                | "wp-edit-site-js-after"
                | "wp-edit-widgets-js-after"
                | "wp-core-commands-js-after"
                | "autosave-js-extra"
                | "post-js-extra"
                | "updates-js-extra"
        ) {
            return true;
        }
    } else {
        // Keep anonymous inline scripts (no-js toggle, wpOnload, wp.editor shim, etc.) inline.
        return true;
    }
    const DYNAMIC_MARKERS: &[&[u8]] = &[
        b"nonce",
        b"_wpnonce",
        b"createnoncemiddleware",
        b"createpreloadingmiddleware",
        b"initializeeditor",
        b"initializecommandpalette",
        b"_wploadblockeditor",
        b"_wploadgutenbergeditor",
        b"wpapisettings",
        b"heartbeatsettings",
        b"_wpmetaboxurl",
        b"post.php",
        b"serverdata",
        b"userid",
        b"compressionnonce",
        b"apikey",
        b"api_key",
        b"secret",
        b"token",
        b"password",
        b"session",
        b"csrf",
        b"bearer",
    ];
    let lower = code.to_ascii_lowercase();
    DYNAMIC_MARKERS
        .iter()
        .any(|marker| wprs_php::contains_bytes(&lower, marker))
}

fn extract_local_script_path(src: &str) -> Option<(String, String)> {
    let tail = if src.starts_with('/') {
        src
    } else {
        let rest = src
            .strip_prefix("http://")
            .or_else(|| src.strip_prefix("https://"))?;
        let slash = rest.find('/')?;
        &rest[slash..]
    };
    let (path, query) = match tail.find('?') {
        Some(q) => (&tail[..q], &tail[q + 1..]),
        None => (tail, ""),
    };
    let allowed = path == "/wp-admin/load-scripts.php"
        || (path.ends_with(".js")
            && (path.starts_with("/wp-includes/js/") || path.starts_with("/wp-admin/js/")));
    if !allowed {
        return None;
    }
    Some((path.to_owned(), query.to_owned()))
}

fn decode_html_amp(s: &str) -> String {
    s.replace("&#038;", "&").replace("&amp;", "&")
}

fn extract_attr(tag: &str, name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let needle = name.as_bytes();
    let mut i = 0;
    while i + needle.len() + 1 < bytes.len() {
        if bytes[i..i + needle.len()].eq_ignore_ascii_case(needle)
            && (i == 0 || bytes[i - 1].is_ascii_whitespace())
        {
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes.get(j) == Some(&b'=') {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let quote = *bytes.get(j)?;
                if quote == b'"' || quote == b'\'' {
                    let start = j + 1;
                    let end = bytes[start..].iter().position(|&b| b == quote)? + start;
                    return Some(tag[start..end].to_owned());
                }
            }
        }
        i += 1;
    }
    None
}

fn find_script_open(haystack: &[u8]) -> Option<usize> {
    let mut pos = 0;
    while let Some(rel) = find_ascii_icase(&haystack[pos..], b"<script") {
        let at = pos + rel;
        let next = haystack.get(at + 7).copied();
        if matches!(next, Some(b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/')) {
            return Some(at);
        }
        pos = at + 7;
    }
    None
}

fn find_ascii_icase(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn bundles_static_scripts_and_preserves_dynamic_inline_and_templates() {
        let dir = std::env::temp_dir().join(format!("wprs-js-bundle-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("wp-includes/js/dist")).unwrap();
        fs::create_dir_all(dir.join("wp-includes/js/tinymce")).unwrap();
        fs::write(dir.join("wp-includes/js/dist/a.min.js"), b"window.A=1;").unwrap();
        fs::write(dir.join("wp-includes/js/dist/b.min.js"), b"window.B=2;").unwrap();
        fs::write(
            dir.join("wp-includes/js/tinymce/tinymce.min.js"),
            b"window.TINY=1;",
        )
        .unwrap();

        let asset_cache = AssetCache::new(&dir);
        let bundle_cache = JsBundleCache::new();
        let html = concat!(
            "<html><head></head><body>",
            "<script type=\"text/html\" id=\"tmpl-x\"><div>keep</div></script>\n",
            "<script src=\"http://127.0.0.1:8080/wp-includes/js/dist/a.min.js?ver=1\" id=\"a-js\"></script>\n",
            "<script id=\"wp-i18n-js-after\">wp.i18n.setLocaleData({});</script>\n",
            "<script src=\"http://127.0.0.1:8080/wp-includes/js/dist/b.min.js?ver=1\" id=\"b-js\"></script>\n",
            "<script id=\"wp-api-fetch-js-after\">wp.apiFetch.use(wp.apiFetch.createNonceMiddleware(\"abc\"));</script>\n",
            "<script src=\"http://127.0.0.1:8080/wp-includes/js/tinymce/tinymce.min.js\" id=\"tiny-js\"></script>\n",
            "</body></html>"
        );

        let rewritten = String::from_utf8(bundle_admin_html(
            html.as_bytes().to_vec(),
            &asset_cache,
            &bundle_cache,
        ))
        .unwrap();
        assert!(rewritten.contains("tmpl-x"), "template must be preserved");
        assert!(
            rewritten.contains("/__wprs/bundle/"),
            "contiguous static scripts must collapse into a bundle: {rewritten}"
        );
        assert!(
            !rewritten.contains("a.min.js") && !rewritten.contains("b.min.js"),
            "bundled scripts must be replaced"
        );
        assert!(
            rewritten.contains("createNonceMiddleware"),
            "dynamic nonce script must stay inline"
        );
        assert!(
            rewritten.contains("tinymce.min.js"),
            "tinymce must remain unbundled"
        );

        // Extract bundle URL and verify edge serving with Brotli & Cache-Control.
        let start = rewritten.find("/__wprs/bundle/").unwrap();
        let end = rewritten[start..].find('"').unwrap() + start;
        let bundle_path = &rewritten[start..end];
        let resp = bundle_cache
            .serve_edge("GET", bundle_path, AcceptedEncodings::IDENTITY)
            .expect("bundle must be served from edge cache");
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=31536000, immutable"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
