//! Native MiniJinja view renderer (`views/*.html`, `views/*.jinja`, `views/*.j2`)
//! for drop-in WPRS themes and plugins.
//!
//! Compiles MiniJinja templates once in memory and renders them in pure Rust
//! with microsecond latency, automatic WordPress template hierarchy resolution,
//! WordPress/Commerce helper filters, and fuel metering.

use minijinja::{AutoEscape, Environment, State, Value};
use serde_json::Value as JsonValue;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

/// Default MiniJinja fuel budget per template render (prevents accidental infinite loops).
pub const DEFAULT_VIEW_FUEL: u64 = 500_000;

/// WordPress template hierarchy lookup parameters.
#[derive(Debug, Clone, Default)]
pub struct TemplateQuery<'a> {
    pub is_front_page: bool,
    pub is_home: bool,
    pub is_404: bool,
    pub is_search: bool,
    pub is_singular: bool,
    pub is_page: bool,
    pub is_archive: bool,
    pub is_author: bool,
    pub post_type: Option<&'a str>,
    pub slug: Option<&'a str>,
    pub id: Option<i64>,
    pub taxonomy: Option<&'a str>,
    pub term_slug: Option<&'a str>,
    pub custom_template: Option<&'a str>,
}

struct CachedEnv {
    env: Arc<Environment<'static>>,
    latest_mtime: SystemTime,
    template_names: Vec<String>,
}

/// Thread-safe, mtime-cached MiniJinja environment pool keyed by views root directory.
#[derive(Default)]
pub struct ViewEngine {
    cache: RwLock<HashMap<PathBuf, CachedEnv>>,
}

impl ViewEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Render a named template (e.g. `"single-product.html"` or `"woocommerce/cart/cart.html"`)
    /// from `views_dir` with the given JSON context.
    pub fn render(
        &self,
        views_dir: &Path,
        template_name: &str,
        context: &JsonValue,
    ) -> Result<String, String> {
        let normalized = normalize_template_name(template_name)?;
        let env = self.load_env(views_dir)?;
        let tmpl = env
            .get_template(&normalized)
            .map_err(|e| format!("template '{normalized}' not found: {e}"))?;
        let ctx_val = json_to_value(context);
        tmpl.render(ctx_val)
            .map_err(|e| format!("render '{normalized}': {e}"))
    }

    /// Resolve the first matching template in `views_dir` following the WordPress
    /// template hierarchy (`.html`, `.jinja`, `.j2` checked in order at each specificity level).
    pub fn resolve_template(
        &self,
        views_dir: &Path,
        query: &TemplateQuery<'_>,
    ) -> Result<Option<String>, String> {
        let names = self.list_templates(views_dir)?;
        let candidates = hierarchy_candidates(query);
        for base in candidates {
            let has_ext =
                base.ends_with(".html") || base.ends_with(".jinja") || base.ends_with(".j2");
            if has_ext {
                if names.binary_search(&base).is_ok() {
                    return Ok(Some(base));
                }
                continue;
            }
            for ext in ["html", "jinja", "j2"] {
                let candidate = format!("{base}.{ext}");
                if names.binary_search(&candidate).is_ok() {
                    return Ok(Some(candidate));
                }
            }
        }
        Ok(None)
    }

    /// Return all sorted relative template names in `views_dir` (and verify every
    /// template parses cleanly — used by `wprs ext check`).
    pub fn list_templates(&self, views_dir: &Path) -> Result<Vec<String>, String> {
        let _ = self.load_env(views_dir)?;
        let guard = self
            .cache
            .read()
            .map_err(|_| "view cache lock poisoned".to_string())?;
        Ok(guard
            .get(views_dir)
            .map(|c| c.template_names.clone())
            .unwrap_or_default())
    }

    /// Check whether a specific template exists in `views_dir`.
    pub fn has_template(&self, views_dir: &Path, template_name: &str) -> bool {
        let Ok(norm) = normalize_template_name(template_name) else {
            return false;
        };
        self.list_templates(views_dir)
            .map(|names| names.binary_search(&norm).is_ok())
            .unwrap_or(false)
    }

    fn load_env(&self, views_dir: &Path) -> Result<Arc<Environment<'static>>, String> {
        let latest = latest_tree_mtime(views_dir)?;
        if let Ok(guard) = self.cache.read()
            && let Some(cached) = guard.get(views_dir)
            && cached.latest_mtime == latest
        {
            return Ok(Arc::clone(&cached.env));
        }

        let (env, template_names) = build_env(views_dir)?;
        let arc_env = Arc::new(env);
        if let Ok(mut guard) = self.cache.write() {
            guard.insert(
                views_dir.to_path_buf(),
                CachedEnv {
                    env: Arc::clone(&arc_env),
                    latest_mtime: latest,
                    template_names,
                },
            );
        }
        Ok(arc_env)
    }
}

/// Build WordPress template hierarchy candidates in specificity order.
pub fn hierarchy_candidates(q: &TemplateQuery<'_>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(custom) = q.custom_template
        && !custom.is_empty()
    {
        out.push(custom.to_owned());
    }
    if q.is_404 {
        out.push("404".into());
    } else if q.is_search {
        out.push("search".into());
    } else if q.is_front_page {
        out.push("front-page".into());
        if q.is_page {
            if let Some(slug) = q.slug {
                out.push(format!("page-{slug}"));
            }
            if let Some(id) = q.id {
                out.push(format!("page-{id}"));
            }
            out.push("page".into());
        } else {
            out.push("home".into());
        }
    } else if q.is_home {
        out.push("home".into());
    } else if q.is_singular {
        let pt = q.post_type.unwrap_or("post");
        if q.is_page || pt == "page" {
            if let Some(slug) = q.slug {
                out.push(format!("page-{slug}"));
            }
            if let Some(id) = q.id {
                out.push(format!("page-{id}"));
            }
            out.push("page".into());
        } else {
            if let Some(slug) = q.slug {
                out.push(format!("single-{pt}-{slug}"));
            }
            out.push(format!("single-{pt}"));
            out.push("single".into());
        }
        out.push("singular".into());
    } else if q.is_archive {
        if let Some(tax) = q.taxonomy {
            if let Some(term) = q.term_slug {
                if tax == "category" {
                    out.push(format!("category-{term}"));
                } else if tax == "post_tag" {
                    out.push(format!("tag-{term}"));
                }
                out.push(format!("taxonomy-{tax}-{term}"));
            }
            if tax == "category" {
                out.push("category".into());
            } else if tax == "post_tag" {
                out.push("tag".into());
            }
            out.push(format!("taxonomy-{tax}"));
            out.push("taxonomy".into());
        } else if q.is_author {
            if let Some(slug) = q.slug {
                out.push(format!("author-{slug}"));
            }
            out.push("author".into());
        } else if let Some(pt) = q.post_type {
            out.push(format!("archive-{pt}"));
        }
        out.push("archive".into());
    }
    out.push("index".into());
    out
}

fn normalize_template_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.is_empty() || trimmed.contains("..") || trimmed.contains('\\') {
        return Err(format!("invalid template name: {raw}"));
    }
    Ok(trimmed.to_owned())
}

fn build_env(views_dir: &Path) -> Result<(Environment<'static>, Vec<String>), String> {
    let mut env = Environment::new();
    env.set_fuel(Some(DEFAULT_VIEW_FUEL));
    env.set_auto_escape_callback(|name| {
        if name.ends_with(".html")
            || name.ends_with(".jinja")
            || name.ends_with(".j2")
            || name.ends_with(".xml")
        {
            AutoEscape::Html
        } else {
            AutoEscape::None
        }
    });

    // WordPress & Commerce helper filters for MiniJinja templates.
    env.add_filter("esc_html", filter_esc_html);
    env.add_filter("esc_attr", filter_esc_html);
    env.add_filter("esc_url", filter_esc_url);
    env.add_filter("money", filter_money);
    env.add_filter("slugify", filter_slugify);
    env.add_filter("truncate_words", filter_truncate_words);
    env.add_filter("truncate", filter_truncate_chars);
    env.add_filter("strip_tags", filter_strip_tags);
    env.add_filter("wpautop", filter_wpautop);
    env.add_filter("date_format", filter_date_format);
    env.add_filter("json_encode", filter_json_encode);
    env.add_filter("spaceless", filter_spaceless);
    env.add_filter("shortcodes", |v: Value| {
        if v.is_safe() {
            v
        } else {
            Value::from(v.to_string())
        }
    });
    env.add_filter("raw", |v: Value| Value::from_safe_string(v.to_string()));

    // WordPress i18n and post-field helper functions.
    env.add_function("_e", |text: String, _domain: Option<String>| text);
    env.add_function("__", |text: String, _domain: Option<String>| text);
    env.add_function("get_field", fn_get_field);
    env.add_function("get_image", fn_get_image);
    env.add_function("current_date", fn_current_date);

    let mut files = Vec::new();
    collect_template_files(views_dir, views_dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut names = Vec::with_capacity(files.len());
    for (rel, path) in files {
        let src = fs::read_to_string(&path)
            .map_err(|e| format!("read template {}: {e}", path.display()))?;
        env.add_template_owned(rel.clone(), src)
            .map_err(|e| format!("compile template {rel}: {e}"))?;
        names.push(rel);
    }
    Ok((env, names))
}

fn collect_template_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let name = entry.file_name();
        if name.to_str().is_some_and(|s| s.starts_with('.')) {
            continue;
        }
        // Never follow symlinks inside template directories (prevents reading files outside views_dir).
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            continue;
        }
        if path.is_dir() {
            collect_template_files(root, &path, out)?;
        } else if path.is_file() {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if matches!(ext, "html" | "jinja" | "j2" | "xml" | "txt")
                && let Ok(rel) = path.strip_prefix(root)
            {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                out.push((rel_str, path));
            }
        }
    }
    Ok(())
}

fn latest_tree_mtime(dir: &Path) -> Result<SystemTime, String> {
    latest_tree_mtime_inner(dir, 0)
}

fn latest_tree_mtime_inner(dir: &Path, depth: usize) -> Result<SystemTime, String> {
    const MAX_VIEWS_DEPTH: usize = 32;
    if depth > MAX_VIEWS_DEPTH {
        return Ok(SystemTime::UNIX_EPOCH);
    }
    let mut latest = fs::symlink_metadata(dir)
        .and_then(|m| m.modified())
        .map_err(|e| format!("stat {}: {e}", dir.display()))?;
    let entries = fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if entry
            .file_name()
            .to_str()
            .is_some_and(|s| s.starts_with('.'))
        {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let mtime = if meta.is_dir() {
            latest_tree_mtime_inner(&path, depth + 1)?
        } else {
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)
        };
        if mtime > latest {
            latest = mtime;
        }
    }
    Ok(latest)
}

fn fn_get_field(state: &State, name: String) -> Value {
    if let Some(post) = state.lookup("post")
        && let Ok(meta) = post.get_attr("meta")
        && let Ok(val) = meta.get_attr(&name)
        && !val.is_undefined()
    {
        return val;
    }
    Value::UNDEFINED
}

fn fn_current_date(format: Option<String>) -> String {
    let fmt = format.unwrap_or_else(|| "Y".to_owned());
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format_unix_date(secs, &fmt)
}

fn filter_date_format(input: Value, format: Option<String>) -> String {
    let raw = input.to_string();
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "now" {
        return fn_current_date(format);
    }
    let fmt = format.unwrap_or_else(|| "Y-m-d".to_owned());
    // Parse ISO/WordPress date prefix `YYYY-MM-DD` (and optional `HH:MM:SS`).
    if let (Some(y_str), Some(m_str), Some(d_str)) =
        (trimmed.get(0..4), trimmed.get(5..7), trimmed.get(8..10))
        && let (Ok(y), Ok(m), Ok(d)) = (
            y_str.parse::<i64>(),
            m_str.parse::<u32>(),
            d_str.parse::<u32>(),
        )
    {
        return format_ymd(y, m, d, &fmt);
    }
    raw
}

fn format_unix_date(secs: i64, fmt: &str) -> String {
    // Civil date from Unix days (Howard Hinnant's algorithm).
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = if m <= 2 { y + 1 } else { y };
    format_ymd(year, m, d, fmt)
}

fn format_ymd(year: i64, month: u32, day: u32, fmt: &str) -> String {
    const MONTHS_FULL: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const MONTHS_SHORT: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mi = (month.clamp(1, 12) - 1) as usize;
    let mut out = String::with_capacity(fmt.len() + 8);
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(lit) = chars.next() {
                    out.push(lit);
                }
            }
            'Y' => out.push_str(&format!("{year:04}")),
            'y' => out.push_str(&format!("{:02}", year.rem_euclid(100))),
            'm' => out.push_str(&format!("{month:02}")),
            'n' => out.push_str(&month.to_string()),
            'F' => out.push_str(MONTHS_FULL[mi]),
            'M' => out.push_str(MONTHS_SHORT[mi]),
            'd' => out.push_str(&format!("{day:02}")),
            'j' => out.push_str(&day.to_string()),
            other => out.push(other),
        }
    }
    out
}

fn filter_truncate_chars(input: String, max_len: Option<usize>, suffix: Option<String>) -> String {
    let limit = max_len.unwrap_or(120);
    let chars: Vec<char> = input.chars().collect();
    if chars.len() <= limit {
        return input;
    }
    let end = suffix.unwrap_or_else(|| "…".to_owned());
    let mut out: String = chars.into_iter().take(limit).collect();
    out.push_str(&end);
    out
}

fn filter_spaceless(value: Value) -> Value {
    let was_safe = value.is_safe();
    let input = value.to_string();
    let mut out = String::with_capacity(input.len());
    let mut between_tags = false;
    for ch in input.chars() {
        if ch == '>' {
            between_tags = true;
            out.push(ch);
        } else if ch == '<' {
            between_tags = false;
            out.push(ch);
        } else if between_tags && ch.is_whitespace() {
            continue;
        } else {
            between_tags = false;
            out.push(ch);
        }
    }
    if was_safe {
        Value::from_safe_string(out)
    } else {
        Value::from(out)
    }
}

fn fn_get_image(input: Value) -> Value {
    if input.is_undefined() || input.is_none() {
        return Value::from(false);
    }
    if input.kind() == minijinja::value::ValueKind::Map {
        return input;
    }
    let s = input.to_string();
    if s.trim().is_empty() {
        return Value::from(false);
    }
    json_to_value(&serde_json::json!({
        "src": s,
        "url": s,
        "alt": "",
    }))
}

fn filter_esc_html(input: String) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

fn filter_esc_url(input: String) -> String {
    // Strip ASCII control/whitespace bytes that browsers ignore in URL schemes
    // (e.g. `\x01javascript:` or `java\tscript:`), then enforce a strict allowlist.
    let cleaned: String = input
        .trim()
        .chars()
        .filter(|&c| !matches!(c as u32, 0x00..=0x1f | 0x7f))
        .collect();
    let lower = cleaned.to_ascii_lowercase();
    let allowed = lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
        || lower.starts_with('/') && !lower.starts_with("//") && !lower.starts_with("/\\")
        || lower.starts_with('#')
        || lower.starts_with('?')
        || !lower
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .contains(':');
    if !allowed {
        return String::new();
    }
    filter_esc_html(cleaned)
}

/// Format minor currency units (cents) as a localized price string (e.g. `4995 | money("$") -> "$49.95"`).
fn filter_money(cents: i64, symbol: Option<String>) -> String {
    let sym = symbol.unwrap_or_else(|| "$".to_owned());
    let neg = cents < 0;
    let abs = cents.unsigned_abs();
    let whole = abs / 100;
    let frac = abs % 100;
    if neg {
        format!("-{sym}{whole}.{frac:02}")
    } else {
        format!("{sym}{whole}.{frac:02}")
    }
}

fn filter_slugify(input: String) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_dash = true;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_end_matches('-').to_owned()
}

fn filter_truncate_words(input: String, max_words: Option<usize>) -> String {
    let limit = max_words.unwrap_or(25);
    let words: Vec<&str> = input.split_whitespace().collect();
    if words.len() <= limit {
        input
    } else {
        format!("{}…", words[..limit].join(" "))
    }
}

fn filter_strip_tags(input: String) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn filter_wpautop(input: String) -> Value {
    let escaped = filter_esc_html(input);
    let html: String = escaped
        .split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| format!("<p>{}</p>", p.replace('\n', "<br />")))
        .collect::<Vec<_>>()
        .join("\n");
    Value::from_safe_string(html)
}

fn json_to_value(v: &JsonValue) -> Value {
    match v {
        JsonValue::Null => Value::from(()),
        JsonValue::Bool(b) => Value::from(*b),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::from(i)
            } else if let Some(u) = n.as_u64() {
                Value::from(u)
            } else if let Some(f) = n.as_f64() {
                Value::from(f)
            } else {
                Value::from(n.to_string())
            }
        }
        JsonValue::String(s) => Value::from(s.as_str()),
        JsonValue::Array(arr) => arr.iter().map(json_to_value).collect(),
        JsonValue::Object(map) => {
            Value::from_pairs(map.iter().map(|(k, val)| (k.as_str(), json_to_value(val))))
        }
    }
}

fn filter_json_encode(val: Value) -> Result<String, minijinja::Error> {
    serde_json::to_string(&val).map_err(|e| {
        minijinja::Error::new(
            minijinja::ErrorKind::InvalidOperation,
            format!("json_encode failed: {e}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_minijinja_layout_inheritance_and_commerce_filters() {
        let dir = tempfile::tempdir().unwrap();
        let views = dir.path();
        fs::create_dir_all(views.join("layouts")).unwrap();
        fs::write(
            views.join("layouts/base.html"),
            "<!doctype html><html><head><title>{{ site.name }}</title>{{ wp_head|safe }}</head><body>{% block content %}{% endblock %}{{ wp_footer|safe }}</body></html>",
        )
        .unwrap();
        fs::write(
            views.join("single-product.html"),
            "{% extends 'layouts/base.html' %}{% block content %}<article><h1>{{ product.name }}</h1><p class='price'>{{ product.price_cents | money('$') }}</p><span>{{ product.slug | slugify }}</span></article>{% endblock %}",
        )
        .unwrap();

        let engine = ViewEngine::new();
        let resolved = engine
            .resolve_template(
                views,
                &TemplateQuery {
                    is_singular: true,
                    post_type: Some("product"),
                    slug: Some("pottery-101"),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(resolved.as_deref(), Some("single-product.html"));

        let html = engine
            .render(
                views,
                "single-product.html",
                &json!({
                    "site": { "name": "WFAC" },
                    "wp_head": "<meta charset='utf-8'>",
                    "wp_footer": "<script src='/app.js'></script>",
                    "product": { "name": "Pottery 101 <Spring>", "price_cents": 19500, "slug": "Pottery 101!" }
                }),
            )
            .unwrap();

        assert!(html.contains("<title>WFAC</title>"));
        assert!(html.contains("<h1>Pottery 101 &lt;Spring&gt;</h1>"));
        assert!(html.contains("<p class='price'>$195.00</p>"));
        assert!(html.contains("<span>pottery-101</span>"));
        assert!(html.contains("<meta charset='utf-8'>"));
    }

    #[test]
    fn template_hierarchy_prefers_specific_over_generic() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("index.html"), "index").unwrap();
        fs::write(dir.path().join("archive.html"), "archive").unwrap();
        fs::write(dir.path().join("taxonomy-tutor_category.html"), "tutor_tax").unwrap();

        let engine = ViewEngine::new();
        let found = engine
            .resolve_template(
                dir.path(),
                &TemplateQuery {
                    is_archive: true,
                    taxonomy: Some("tutor_category"),
                    term_slug: Some("ceramics"),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(found.as_deref(), Some("taxonomy-tutor_category.html"));
    }

    #[cfg(unix)]
    #[test]
    fn views_reject_symlinks_outside_views_dir() {
        let dir = tempfile::tempdir().unwrap();
        let views = dir.path().join("views");
        fs::create_dir_all(&views).unwrap();
        let secret = dir.path().join("secret.html");
        fs::write(&secret, "TOP_SECRET_KEY").unwrap();
        std::os::unix::fs::symlink(&secret, views.join("leak.html")).unwrap();
        fs::write(views.join("safe.html"), "hello").unwrap();

        let engine = ViewEngine::new();
        let names = engine.list_templates(&views).unwrap();
        assert_eq!(names, vec!["safe.html".to_string()]);
        assert!(engine.render(&views, "leak.html", &json!({})).is_err());
    }
}
