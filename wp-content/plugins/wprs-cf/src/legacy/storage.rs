//! Field group storage (`wp_options` + theme ACF JSON discovery) and
//! field value persistence (`wp_postmeta` / `wp_options`), coercion, KSES
//! sanitization, and display formatting.

use crate::legacy::model::{
    AttachmentInfo, FieldDef, FieldGroup, FieldType, GroupSource, LocationParam, LocationTarget,
    PostSummary, ReturnFormat, parse_acf_json,
};
use serde_json::{Map, Value as JsonValue, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use wprs_formatting::escaping::EscapeContext;
use wprs_formatting::kses::{KsesContext, kses_post};
use wprs_formatting::url::UrlContext;
use wprs_options::{OptionsContext, OptionsWriteContext};
use wprs_php::Value as PhpValue;
use wprs_sdk::PluginHost;
use wprs_sdk::formatting::{esc_attr, esc_html, esc_url};

/// Option name storing user-created field groups as JSON in `wp_options`.
pub const OPTION_FIELD_GROUPS: &str = "wprs_cf_field_groups";

/// Option prefix storing options-page field values (`wprs_cf_options_<field_name>`).
pub const OPTIONS_VALUE_PREFIX: &str = "wprs_cf_options_";

/// Sentinel `post_id` representing site-wide Options Page custom fields.
pub const OPTIONS_POST_ID: i64 = 0;

/// Host context required by `WprsCfPlugin` and all public `wprs-cf` APIs.
/// Automatically implemented for any [`wprs_sdk::PluginHost`] that also
/// supports WordPress escaping/KSES formatting traits.
pub trait WprsCfContext:
    PluginHost + EscapeContext + UrlContext + KsesContext + wprs_formatting::OptionSanitizeContext
{
    /// Current post ID from the active loop (`global $post`), if any.
    fn cf_current_post_id(&mut self) -> Option<i64> {
        self.host_current_post_id()
    }

    /// Post type of `post_id` (e.g. `"post"`, `"page"`).
    fn cf_post_type(&mut self, post_id: i64) -> Option<String> {
        self.host_post_type(post_id)
    }

    /// Assigned page template (`_wp_page_template`) of `post_id`, or `""` for default.
    fn cf_page_template(&mut self, post_id: i64) -> String {
        self.host_get_post_meta(post_id, "_wp_page_template")
            .unwrap_or_default()
    }

    /// Read a single postmeta value (`get_post_meta($post_id, $key, true)`).
    fn cf_get_post_meta(&mut self, post_id: i64, key: &str) -> Option<String> {
        self.host_get_post_meta(post_id, key)
    }

    /// Write a single postmeta value (`update_post_meta($post_id, $key, $value)`).
    fn cf_update_post_meta(&mut self, post_id: i64, key: &str, value: &str) -> Result<(), String> {
        self.host_update_post_meta(post_id, key, value)
    }

    /// Delete a postmeta key (`delete_post_meta($post_id, $key)`).
    fn cf_delete_post_meta(&mut self, post_id: i64, key: &str) -> Result<(), String> {
        self.host_delete_post_meta(post_id, key)
    }

    /// Look up attachment info by attachment ID (for `Image` fields).
    fn cf_attachment_info(&mut self, attachment_id: i64) -> Option<AttachmentInfo> {
        self.host_attachment_info(attachment_id)
            .map(|a| AttachmentInfo {
                id: a.id,
                url: a.url,
                alt: a.alt,
                title: a.title,
                width: a.width,
                height: a.height,
            })
    }

    /// Look up basic post summary by ID (for `PostObject` fields).
    fn cf_post_summary(&mut self, post_id: i64) -> Option<PostSummary> {
        self.host_post_summary(post_id).map(|p| PostSummary {
            id: p.id,
            title: p.title,
            url: p.url,
            post_type: p.post_type,
            status: p.status,
        })
    }

    /// List recent posts/pages for `PostObject` dropdowns in wp-admin.
    fn cf_list_posts(&mut self, limit: usize) -> Vec<PostSummary> {
        self.host_list_posts(limit)
            .into_iter()
            .map(|p| PostSummary {
                id: p.id,
                title: p.title,
                url: p.url,
                post_type: p.post_type,
                status: p.status,
            })
            .collect()
    }

    /// Directories to scan for theme-bundled JSON field groups
    /// (`<theme>/wprs-cf-json` and `<theme>/acf-json`).
    fn cf_theme_json_dirs(&mut self) -> Vec<PathBuf> {
        self.host_theme_json_dirs()
    }

    /// Build a `wp-admin` URL (e.g. `admin_url("admin.php?page=wprs-cf")`).
    fn cf_admin_url(&mut self, path: &str) -> String {
        self.host_admin_url(path)
    }

    /// Check whether the current user has `cap` (`current_user_can`).
    fn cf_current_user_can(&mut self, cap: &str) -> bool {
        self.host_current_user_can(cap)
    }

    /// Check whether the current user is allowed to read custom fields on `post_id`
    /// from front-end integrations (shortcodes, block bindings).
    fn cf_can_read_post(&mut self, post_id: i64) -> bool {
        if post_id < 0 {
            return false;
        }
        if post_id == OPTIONS_POST_ID {
            return self.cf_current_user_can("manage_options");
        }
        if let Some(raw_post) = self.host_get_post(post_id)
            && let Some(post) = crate::wp::post::WpPost::from_value(&raw_post)
        {
            return self.cf_can_read_wp_post(&post, 0);
        }
        let Some(summary) = self.cf_post_summary(post_id) else {
            return false;
        };
        if summary.post_type == "revision" {
            return self.cf_current_user_can("edit_others_posts");
        }
        match summary.status.as_str() {
            "publish" => true,
            "private" => {
                let cap = if summary.post_type == "page" {
                    "read_private_pages"
                } else {
                    "read_private_posts"
                };
                self.cf_current_user_can(cap)
            }
            _ => {
                let cap = if summary.post_type == "page" {
                    "edit_others_pages"
                } else {
                    "edit_others_posts"
                };
                self.cf_current_user_can(cap)
            }
        }
    }

    /// Authorize reading a full `WpPost` (enforcing `post_password`, revisions,
    /// `inherit` parent visibility, and status capabilities).
    fn cf_can_read_wp_post(&mut self, post: &crate::wp::post::WpPost, depth: u8) -> bool {
        if depth > 4 {
            return false;
        }
        let is_page = post.post_type == "page";
        let current_uid = self.host_current_user_id();
        let is_author = current_uid > 0
            && post
                .post_author
                .trim()
                .parse::<u64>()
                .ok()
                .is_some_and(|aid| aid == current_uid);
        let can_edit_others = self.cf_current_user_can(if is_page {
            "edit_others_pages"
        } else {
            "edit_others_posts"
        });
        let can_edit_own = is_author
            && self.cf_current_user_can(if is_page { "edit_pages" } else { "edit_posts" });
        let can_edit = can_edit_others || can_edit_own;

        if post.post_type == "revision" {
            if post.post_parent > 0
                && let Some(raw_parent) = self.host_get_post(post.post_parent)
                && let Some(parent) = crate::wp::post::WpPost::from_value(&raw_parent)
            {
                let parent_is_page = parent.post_type == "page";
                let parent_author = current_uid > 0
                    && parent
                        .post_author
                        .trim()
                        .parse::<u64>()
                        .ok()
                        .is_some_and(|aid| aid == current_uid);
                return self.cf_current_user_can(if parent_is_page {
                    "edit_others_pages"
                } else {
                    "edit_others_posts"
                }) || (parent_author
                    && self.cf_current_user_can(if parent_is_page {
                        "edit_pages"
                    } else {
                        "edit_posts"
                    }));
            }
            return can_edit;
        }

        if !post.post_password.is_empty() && !can_edit {
            return false;
        }

        match post.post_status.as_str() {
            "publish" => true,
            "inherit" => {
                if post.post_type == "attachment" {
                    if post.post_parent > 0 {
                        self.host_get_post(post.post_parent)
                            .and_then(|raw| crate::wp::post::WpPost::from_value(&raw))
                            .is_some_and(|parent| self.cf_can_read_wp_post(&parent, depth + 1))
                    } else {
                        true
                    }
                } else if post.post_parent > 0 {
                    can_edit
                        && self
                            .host_get_post(post.post_parent)
                            .and_then(|raw| crate::wp::post::WpPost::from_value(&raw))
                            .is_some_and(|parent| self.cf_can_read_wp_post(&parent, depth + 1))
                } else {
                    can_edit
                }
            }
            "private" => {
                can_edit
                    || self.cf_current_user_can(if is_page {
                        "read_private_pages"
                    } else {
                        "read_private_posts"
                    })
            }
            _ => can_edit,
        }
    }

    /// Create a WordPress CSRF nonce (`wp_create_nonce`).
    fn cf_create_nonce(&mut self, action: &str) -> String {
        self.host_create_nonce(action)
    }

    /// Verify a WordPress CSRF nonce (`wp_verify_nonce`).
    fn cf_verify_nonce(&mut self, nonce: &str, action: &str) -> bool {
        self.host_verify_nonce(nonce, action)
    }
}

impl<C> WprsCfContext for C where
    C: PluginHost
        + EscapeContext
        + UrlContext
        + KsesContext
        + wprs_formatting::OptionSanitizeContext
{
}

/// Escape text safely for HTML body content using `wprs_sdk::formatting::esc_html`.
pub fn safe_esc_html<C: EscapeContext>(cx: &mut C, s: &str) -> String {
    esc_html(cx, s).unwrap_or_else(|_| fallback_escape(s))
}

/// Escape text safely for HTML attribute values using `wprs_sdk::formatting::esc_attr`.
pub fn safe_esc_attr<C: EscapeContext>(cx: &mut C, s: &str) -> String {
    esc_attr(cx, s).unwrap_or_else(|_| fallback_escape(s))
}

/// Escape a URL safely using `wprs_sdk::formatting::esc_url`.
pub fn safe_esc_url<C: UrlContext>(cx: &mut C, s: &str) -> String {
    esc_url(cx, s).unwrap_or_default()
}

/// Sanitize HTML content for `Wysiwyg` fields using WordPress KSES (`wp_kses_post`).
pub fn safe_kses_post<C: KsesContext>(cx: &mut C, s: &str) -> String {
    kses_post(cx, s.as_bytes())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_else(|_| fallback_escape(s))
}

fn fallback_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
}

/// Read an option string from `wp_options`.
fn read_option_string<C: OptionsContext>(cx: &mut C, name: &str) -> Option<String> {
    match wprs_options::get(cx, name, None).ok()? {
        PhpValue::String(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        PhpValue::Int(n) => Some(n.to_string()),
        PhpValue::Float(f) => Some(f.to_string()),
        PhpValue::Bool(b) => Some(if b { "1" } else { "0" }.to_owned()),
        _ => None,
    }
}

/// Write an option string to `wp_options`.
fn write_option_string<C: OptionsWriteContext>(
    cx: &mut C,
    name: &str,
    val: &str,
) -> Result<(), String> {
    wprs_options::update(
        cx,
        name,
        PhpValue::String(val.as_bytes().to_vec()),
        &PhpValue::Null,
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Delete an option from `wp_options`.
fn delete_option_key<C: OptionsWriteContext>(cx: &mut C, name: &str) -> Result<(), String> {
    wprs_options::delete(cx, name)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Load only the DB-persisted field groups from `wp_options` (`wprs_cf_field_groups`).
pub fn load_db_field_groups<C: WprsCfContext>(cx: &mut C) -> Vec<FieldGroup> {
    let Some(raw) = read_option_string(cx, OPTION_FIELD_GROUPS) else {
        return Vec::new();
    };
    if raw.trim().is_empty() {
        return Vec::new();
    }
    let mut groups = parse_acf_json(&raw).unwrap_or_default();
    for g in &mut groups {
        g.source = GroupSource::Database;
    }
    groups
}

/// Save DB-persisted field groups into `wp_options` (`wprs_cf_field_groups`).
pub fn save_db_field_groups<C: WprsCfContext>(
    cx: &mut C,
    groups: &[FieldGroup],
) -> Result<(), String> {
    let db_only: Vec<&FieldGroup> = groups.iter().filter(|g| !g.source.is_read_only()).collect();
    let encoded = serde_json::to_string(&db_only).map_err(|e| e.to_string())?;
    let res = write_option_string(cx, OPTION_FIELD_GROUPS, &encoded);
    invalidate_legacy_field_groups_cache(cx);
    res
}

/// Insert or replace a DB field group by its `key`.
pub fn upsert_field_group<C: WprsCfContext>(
    cx: &mut C,
    mut group: FieldGroup,
) -> Result<FieldGroup, String> {
    group.normalize();
    group.source = GroupSource::Database;
    let mut groups = load_db_field_groups(cx);
    if let Some(existing) = groups.iter_mut().find(|g| g.key == group.key) {
        *existing = group.clone();
    } else {
        groups.push(group.clone());
    }
    save_db_field_groups(cx, &groups)?;
    Ok(group)
}

/// Delete a DB field group by `key`. Returns `true` if a group was deleted.
pub fn delete_field_group<C: WprsCfContext>(cx: &mut C, key: &str) -> Result<bool, String> {
    let mut groups = load_db_field_groups(cx);
    let before = groups.len();
    groups.retain(|g| g.key != key);
    if groups.len() == before {
        return Ok(false);
    }
    save_db_field_groups(cx, &groups)?;
    Ok(true)
}

/// Discover read-only JSON field groups from `<theme>/wprs-cf-json/*.json` and `<theme>/acf-json/*.json`.
pub fn load_theme_json_field_groups<C: WprsCfContext>(cx: &mut C) -> Vec<FieldGroup> {
    let dirs = cx.cf_theme_json_dirs();
    let mut discovered = Vec::new();
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            })
            .collect();
        files.sort();
        for path in files {
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(mut parsed) = parse_acf_json(&raw) else {
                continue;
            };
            let label = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "theme.json".to_owned());
            for g in &mut parsed {
                g.source = GroupSource::ThemeJson(label.clone());
            }
            discovered.extend(parsed);
        }
    }
    discovered
}

#[derive(Clone)]
struct CachedLegacyFieldGroups {
    table_prefix: String,
    groups: Arc<Vec<FieldGroup>>,
    has_any: bool,
    has_rest_groups: bool,
    needs_page_template: bool,
    rest_needs_page_template: bool,
}

#[derive(Default)]
struct LegacyFieldGroupsCache(RwLock<Option<CachedLegacyFieldGroups>>);

/// Invalidate the cached legacy field groups (call after saving, deleting, or migrating).
pub fn invalidate_legacy_field_groups_cache<C: PluginHost>(cx: &C) {
    let cell = cx
        .host_shared_state()
        .get_or_init(LegacyFieldGroupsCache::default);
    if let Ok(mut guard) = cell.0.write() {
        *guard = None;
    }
}

fn group_uses_page_template(g: &FieldGroup) -> bool {
    g.location.iter().any(|and_group| {
        and_group
            .iter()
            .any(|r| r.param == LocationParam::PageTemplate)
    })
}

fn load_all_field_groups_uncached<C: WprsCfContext>(cx: &mut C) -> Vec<FieldGroup> {
    let db = load_db_field_groups(cx);
    let theme = load_theme_json_field_groups(cx);
    let mut by_key: HashMap<String, FieldGroup> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    for g in theme {
        if !by_key.contains_key(&g.key) {
            order.push(g.key.clone());
        }
        by_key.insert(g.key.clone(), g);
    }
    for g in db {
        if !by_key.contains_key(&g.key) {
            order.push(g.key.clone());
        }
        by_key.insert(g.key.clone(), g);
    }

    let mut merged: Vec<FieldGroup> = order
        .into_iter()
        .filter_map(|k| by_key.remove(&k))
        .collect();
    merged.sort_by(|a, b| {
        a.menu_order
            .cmp(&b.menu_order)
            .then_with(|| a.title.cmp(&b.title))
    });
    merged
}

fn load_cached_field_groups<C: WprsCfContext>(cx: &mut C) -> CachedLegacyFieldGroups {
    let prefix = cx.host_table_prefix();
    let cell = cx
        .host_shared_state()
        .get_or_init(LegacyFieldGroupsCache::default);
    if let Ok(guard) = cell.0.read()
        && let Some(cached) = guard.as_ref()
        && cached.table_prefix == prefix
    {
        return cached.clone();
    }
    let merged = load_all_field_groups_uncached(cx);
    let has_any = !merged.is_empty();
    let has_rest_groups = merged.iter().any(|g| g.active && g.show_in_rest);
    let needs_page_template = merged
        .iter()
        .any(|g| g.active && group_uses_page_template(g));
    let rest_needs_page_template = merged
        .iter()
        .any(|g| g.active && g.show_in_rest && group_uses_page_template(g));
    let entry = CachedLegacyFieldGroups {
        table_prefix: prefix,
        groups: Arc::new(merged),
        has_any,
        has_rest_groups,
        needs_page_template,
        rest_needs_page_template,
    };
    if let Ok(mut guard) = cell.0.write() {
        *guard = Some(entry.clone());
    }
    entry
}

/// Load and merge DB field groups with read-only theme JSON field groups.
///
/// DB groups take precedence when keys collide; results are sorted by `(menu_order, title)`.
pub fn load_all_field_groups<C: WprsCfContext>(cx: &mut C) -> Vec<FieldGroup> {
    let cached = load_cached_field_groups(cx);
    if !cached.has_any {
        return Vec::new();
    }
    (*cached.groups).clone()
}

/// Find all active field groups matching `target`.
pub fn matching_field_groups<C: WprsCfContext>(
    cx: &mut C,
    target: &LocationTarget,
) -> Vec<FieldGroup> {
    let cached = load_cached_field_groups(cx);
    if !cached.has_any {
        return Vec::new();
    }
    cached
        .groups
        .iter()
        .filter(|g| g.matches(target))
        .cloned()
        .collect()
}

/// Find all active field groups matching `post_id` (or options pages when `post_id == OPTIONS_POST_ID`).
pub fn matching_field_groups_for_post<C: WprsCfContext>(
    cx: &mut C,
    post_id: i64,
) -> Vec<FieldGroup> {
    let cached = load_cached_field_groups(cx);
    if !cached.has_any {
        return Vec::new();
    }
    if post_id == OPTIONS_POST_ID {
        return cached
            .groups
            .iter()
            .filter(|g| {
                g.active
                    && g.location.iter().any(|and_group| {
                        and_group
                            .iter()
                            .any(|r| r.param == LocationParam::OptionsPage)
                    })
            })
            .cloned()
            .collect();
    }
    let Some(post_type) = cx.cf_post_type(post_id) else {
        return Vec::new();
    };
    let page_template = if cached.needs_page_template {
        cx.cf_page_template(post_id)
    } else {
        String::new()
    };
    let target = LocationTarget::for_post(post_type, page_template);
    cached
        .groups
        .iter()
        .filter(|g| g.matches(&target))
        .cloned()
        .collect()
}

/// Look up a field definition by name across matching groups first, falling back
/// to all registered groups.
pub fn find_field_def<C: WprsCfContext>(
    cx: &mut C,
    name_or_key: &str,
    post_id: i64,
) -> Option<FieldDef> {
    let cached = load_cached_field_groups(cx);
    if !cached.has_any {
        return None;
    }
    for group in matching_field_groups_for_post(cx, post_id) {
        if let Some(def) = group.find_field(name_or_key) {
            return Some(def.clone());
        }
    }
    for group in cached.groups.iter() {
        if let Some(def) = group.find_field(name_or_key) {
            return Some(def.clone());
        }
    }
    None
}

/// Read a raw stored value from `wp_postmeta` (or `wp_options` for `OPTIONS_POST_ID`).
fn read_raw_meta<C: WprsCfContext>(cx: &mut C, post_id: i64, key: &str) -> Option<String> {
    if post_id == OPTIONS_POST_ID {
        read_option_string(cx, &format!("{OPTIONS_VALUE_PREFIX}{key}"))
    } else {
        cx.cf_get_post_meta(post_id, key)
    }
}

/// Write a raw value to `wp_postmeta` (or `wp_options` for `OPTIONS_POST_ID`).
fn write_raw_meta<C: WprsCfContext>(
    cx: &mut C,
    post_id: i64,
    key: &str,
    value: &str,
) -> Result<(), String> {
    if post_id == OPTIONS_POST_ID {
        write_option_string(cx, &format!("{OPTIONS_VALUE_PREFIX}{key}"), value)
    } else {
        cx.cf_update_post_meta(post_id, key, value)
    }
}

/// Delete a raw key from `wp_postmeta` (or `wp_options` for `OPTIONS_POST_ID`).
fn delete_raw_meta<C: WprsCfContext>(cx: &mut C, post_id: i64, key: &str) -> Result<(), String> {
    if post_id == OPTIONS_POST_ID {
        delete_option_key(cx, &format!("{OPTIONS_VALUE_PREFIX}{key}"))
    } else {
        cx.cf_delete_post_meta(post_id, key)
    }
}

/// Resolve a field definition along a dot-path (`"hero.title"` or `"slides.0.caption"`).
pub fn resolve_field_def_by_path(root: &FieldDef, rest: &[&str]) -> Option<FieldDef> {
    let mut current = root;
    let mut idx = 0;
    while idx < rest.len() {
        let seg = rest[idx];
        match current.field_type {
            FieldType::Group => {
                current = current
                    .sub_fields
                    .iter()
                    .find(|sf| sf.name == seg || sf.key == seg)?;
                idx += 1;
            }
            FieldType::Repeater => {
                // Skip optional numeric row index segment.
                if seg.chars().all(|c| c.is_ascii_digit()) {
                    idx += 1;
                    if idx >= rest.len() {
                        return Some(current.clone());
                    }
                }
                let sub_name = rest[idx];
                current = current
                    .sub_fields
                    .iter()
                    .find(|sf| sf.name == sub_name || sf.key == sub_name)?;
                idx += 1;
            }
            _ => return None,
        }
    }
    Some(current.clone())
}

/// Read a single field value from `post_id` (or `OPTIONS_POST_ID`).
///
/// Supports direct field names (`"subtitle"`), Group dot-paths (`"hero.title"`),
/// and Repeater indexed dot-paths (`"slides.0.caption"`).
pub fn get_field<C: WprsCfContext>(
    cx: &mut C,
    name_or_path: &str,
    post_id: i64,
) -> Option<JsonValue> {
    let trimmed = name_or_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    let root_name = parts[0];

    if let Some(def) = find_field_def(cx, root_name, post_id) {
        let root_val = read_typed_field(cx, &def, &def.name, post_id);
        if parts.len() == 1 {
            return root_val;
        }
        return traverse_json_path(root_val?, &parts[1..]);
    }
    None
}

fn traverse_json_path(mut current: JsonValue, segments: &[&str]) -> Option<JsonValue> {
    for seg in segments {
        current = match current {
            JsonValue::Object(mut map) => map.remove(*seg)?,
            JsonValue::Array(mut arr) => {
                let idx: usize = seg.parse().ok()?;
                if idx < arr.len() {
                    arr.swap_remove(idx)
                } else {
                    return None;
                }
            }
            _ => return None,
        };
    }
    Some(current)
}

/// Read all custom fields from all active matching field groups for `post_id`.
pub fn get_fields<C: WprsCfContext>(cx: &mut C, post_id: i64) -> Map<String, JsonValue> {
    let mut out = Map::new();
    for group in matching_field_groups_for_post(cx, post_id) {
        for field in &group.fields {
            let val = read_typed_field(cx, field, &field.name, post_id).unwrap_or(JsonValue::Null);
            out.insert(field.name.clone(), val);
        }
    }
    out
}

/// Read all REST-visible (`show_in_rest == true`) custom fields for `post_id`.
pub fn get_rest_fields<C: WprsCfContext>(
    cx: &mut C,
    post_id: i64,
) -> Option<Map<String, JsonValue>> {
    let cached = load_cached_field_groups(cx);
    if !cached.has_any || !cached.has_rest_groups {
        return None;
    }
    let post_type = cx.cf_post_type(post_id)?;
    get_rest_fields_with_cached(cx, &cached, post_id, &post_type)
}

/// Read all REST-visible (`show_in_rest == true`) custom fields for `post_id`
/// using an already-known `post_type` (avoiding redundant `cf_post_type` queries).
pub fn get_rest_fields_for_post_type<C: WprsCfContext>(
    cx: &mut C,
    post_id: i64,
    post_type: &str,
) -> Option<Map<String, JsonValue>> {
    let cached = load_cached_field_groups(cx);
    if !cached.has_any || !cached.has_rest_groups {
        return None;
    }
    get_rest_fields_with_cached(cx, &cached, post_id, post_type)
}

fn get_rest_fields_with_cached<C: WprsCfContext>(
    cx: &mut C,
    cached: &CachedLegacyFieldGroups,
    post_id: i64,
    post_type: &str,
) -> Option<Map<String, JsonValue>> {
    let page_template = if cached.rest_needs_page_template {
        cx.cf_page_template(post_id)
    } else {
        String::new()
    };
    let target = LocationTarget::for_post(post_type.to_owned(), page_template);
    let mut matched = false;
    let mut out = Map::new();
    for group in cached.groups.iter() {
        if !group.show_in_rest || !group.matches(&target) {
            continue;
        }
        matched = true;
        for field in &group.fields {
            let val = read_typed_field(cx, field, &field.name, post_id).unwrap_or(JsonValue::Null);
            out.insert(field.name.clone(), val);
        }
    }
    matched.then_some(out)
}

/// Recursively read a typed field from meta using ACF/SCF key conventions.
pub fn read_typed_field<C: WprsCfContext>(
    cx: &mut C,
    field: &FieldDef,
    meta_prefix: &str,
    post_id: i64,
) -> Option<JsonValue> {
    match field.field_type {
        FieldType::Group => {
            let mut obj = Map::new();
            let mut any_present = false;
            // Support JSON fallback if stored directly on the group meta key.
            let json_fallback = read_raw_meta(cx, post_id, meta_prefix)
                .and_then(|s| serde_json::from_str::<Map<String, JsonValue>>(&s).ok());
            for sub in &field.sub_fields {
                let sub_meta = format!("{meta_prefix}_{}", sub.name);
                if let Some(val) = read_typed_field(cx, sub, &sub_meta, post_id) {
                    any_present = true;
                    obj.insert(sub.name.clone(), val);
                } else if let Some(ref fb) = json_fallback
                    && let Some(val) = fb.get(&sub.name)
                {
                    any_present = true;
                    obj.insert(sub.name.clone(), val.clone());
                } else {
                    obj.insert(
                        sub.name.clone(),
                        sub.default_value.clone().unwrap_or(JsonValue::Null),
                    );
                }
            }
            if any_present || !field.sub_fields.is_empty() {
                Some(JsonValue::Object(obj))
            } else {
                field.default_value.clone()
            }
        }
        FieldType::Repeater => {
            let count_raw = read_raw_meta(cx, post_id, meta_prefix)?;
            // Support JSON array fallback if stored directly.
            if count_raw.trim_start().starts_with('[')
                && let Ok(JsonValue::Array(arr)) = serde_json::from_str::<JsonValue>(&count_raw)
            {
                return Some(JsonValue::Array(arr));
            }
            let count: usize = count_raw.trim().parse().unwrap_or(0);
            let mut rows = Vec::with_capacity(count);
            for i in 0..count {
                let mut row = Map::new();
                for sub in &field.sub_fields {
                    let sub_meta = format!("{meta_prefix}_{i}_{}", sub.name);
                    let val = read_typed_field(cx, sub, &sub_meta, post_id)
                        .or_else(|| sub.default_value.clone())
                        .unwrap_or(JsonValue::Null);
                    row.insert(sub.name.clone(), val);
                }
                rows.push(JsonValue::Object(row));
            }
            Some(JsonValue::Array(rows))
        }
        FieldType::Text
        | FieldType::Textarea
        | FieldType::Email
        | FieldType::Url
        | FieldType::Date
        | FieldType::Color => match read_raw_meta(cx, post_id, meta_prefix) {
            Some(s) => Some(JsonValue::String(s)),
            None => field.default_value.clone(),
        },
        FieldType::Wysiwyg => match read_raw_meta(cx, post_id, meta_prefix) {
            Some(s) => Some(JsonValue::String(safe_kses_post(cx, &s))),
            None => field.default_value.clone(),
        },
        FieldType::Number => match read_raw_meta(cx, post_id, meta_prefix) {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    field.default_value.clone()
                } else if let Ok(i) = trimmed.parse::<i64>() {
                    Some(JsonValue::from(i))
                } else if let Ok(f) = trimmed.parse::<f64>() {
                    serde_json::Number::from_f64(f).map(JsonValue::Number)
                } else {
                    Some(JsonValue::String(raw))
                }
            }
            None => field.default_value.clone(),
        },
        FieldType::TrueFalse => match read_raw_meta(cx, post_id, meta_prefix) {
            Some(raw) => Some(JsonValue::Bool(parse_bool_str(&raw))),
            None => field
                .default_value
                .clone()
                .map(|v| JsonValue::Bool(json_to_bool(&v))),
        },
        FieldType::Select | FieldType::Radio => match read_raw_meta(cx, post_id, meta_prefix) {
            Some(raw) => Some(format_choice_value(field, &raw)),
            None => field.default_value.clone(),
        },
        FieldType::Checkbox => match read_raw_meta(cx, post_id, meta_prefix) {
            Some(raw) => {
                let items: Vec<String> =
                    serde_json::from_str::<Vec<String>>(&raw).unwrap_or_else(|_| {
                        if raw.trim().is_empty() {
                            Vec::new()
                        } else {
                            raw.split(',').map(|s| s.trim().to_owned()).collect()
                        }
                    });
                Some(JsonValue::Array(
                    items
                        .into_iter()
                        .map(|item| format_choice_value(field, &item))
                        .collect(),
                ))
            }
            None => field.default_value.clone(),
        },
        FieldType::Image => {
            let raw = read_raw_meta(cx, post_id, meta_prefix)?;
            let id: i64 = raw.trim().parse().unwrap_or(0);
            if id <= 0 {
                return None;
            }
            match field.return_format {
                ReturnFormat::Id => Some(JsonValue::from(id)),
                ReturnFormat::Url => cx
                    .cf_attachment_info(id)
                    .map(|info| JsonValue::String(info.url)),
                _ => {
                    if let Some(info) = cx.cf_attachment_info(id) {
                        Some(json!({
                            "id": info.id,
                            "url": info.url,
                            "alt": info.alt,
                            "title": info.title,
                            "width": info.width,
                            "height": info.height,
                        }))
                    } else {
                        Some(json!({
                            "id": id,
                            "url": "",
                            "alt": "",
                            "title": "",
                            "width": 0,
                            "height": 0,
                        }))
                    }
                }
            }
        }
        FieldType::Link => {
            let raw = read_raw_meta(cx, post_id, meta_prefix)?;
            if raw.trim().is_empty() {
                return None;
            }
            let parsed: JsonValue = serde_json::from_str(&raw).unwrap_or_else(|_| {
                json!({
                    "title": "",
                    "url": raw,
                    "target": ""
                })
            });
            match field.return_format {
                ReturnFormat::Url => parsed
                    .get("url")
                    .and_then(JsonValue::as_str)
                    .map(|u| JsonValue::String(u.to_owned())),
                _ => {
                    let title = parsed
                        .get("title")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("");
                    let url = parsed.get("url").and_then(JsonValue::as_str).unwrap_or("");
                    let target = parsed
                        .get("target")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("");
                    if url.is_empty() && title.is_empty() {
                        None
                    } else {
                        Some(json!({
                            "title": title,
                            "url": url,
                            "target": target,
                        }))
                    }
                }
            }
        }
        FieldType::PostObject => {
            let raw = read_raw_meta(cx, post_id, meta_prefix)?;
            let id: i64 = raw.trim().parse().unwrap_or(0);
            if id <= 0 {
                return None;
            }
            match field.return_format {
                ReturnFormat::Object | ReturnFormat::Array => {
                    if let Some(post) = cx.cf_post_summary(id) {
                        Some(json!({
                            "id": post.id,
                            "title": post.title,
                            "url": post.url,
                            "post_type": post.post_type,
                            "status": post.status,
                        }))
                    } else {
                        Some(json!({ "id": id }))
                    }
                }
                _ => Some(JsonValue::from(id)),
            }
        }
    }
}

fn format_choice_value(field: &FieldDef, raw: &str) -> JsonValue {
    match field.return_format {
        ReturnFormat::Label => {
            let label = field
                .choices
                .get(raw)
                .cloned()
                .unwrap_or_else(|| raw.to_owned());
            JsonValue::String(label)
        }
        ReturnFormat::Both | ReturnFormat::Array => {
            let label = field
                .choices
                .get(raw)
                .cloned()
                .unwrap_or_else(|| raw.to_owned());
            json!({ "value": raw, "label": label })
        }
        _ => JsonValue::String(raw.to_owned()),
    }
}

/// Update a single custom field value for `post_id` (or `OPTIONS_POST_ID`).
///
/// Writes ACF/SCF-compatible `<name>` and `_<name> => <field_key>` postmeta rows.
pub fn update_field<C: WprsCfContext>(
    cx: &mut C,
    name_or_key: &str,
    value: &JsonValue,
    post_id: i64,
) -> Result<(), String> {
    let trimmed = name_or_key.trim();
    if trimmed.is_empty() {
        return Err("Field name cannot be empty.".into());
    }
    if let Some(def) = find_field_def(cx, trimmed, post_id) {
        write_typed_field(cx, &def, &def.name, value, post_id)
    } else if trimmed.starts_with('_') {
        Err(format!(
            "Cannot modify protected meta key '{trimmed}' via custom fields."
        ))
    } else {
        let s = json_to_scalar_string(value);
        write_raw_meta(cx, post_id, trimmed, &s)
    }
}

/// Recursively write a typed field and its `_<meta_key> => <field_key>` reference.
pub fn write_typed_field<C: WprsCfContext>(
    cx: &mut C,
    field: &FieldDef,
    meta_prefix: &str,
    value: &JsonValue,
    post_id: i64,
) -> Result<(), String> {
    let ref_key = format!("_{meta_prefix}");
    match field.field_type {
        FieldType::Group => {
            write_raw_meta(cx, post_id, meta_prefix, "")?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)?;
            if let JsonValue::Object(obj) = value {
                for sub in &field.sub_fields {
                    let sub_meta = format!("{meta_prefix}_{}", sub.name);
                    if let Some(sub_val) = obj.get(&sub.name) {
                        write_typed_field(cx, sub, &sub_meta, sub_val, post_id)?;
                    }
                }
            }
            Ok(())
        }
        FieldType::Repeater => {
            let old_count: usize = read_raw_meta(cx, post_id, meta_prefix)
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            let rows = match value {
                JsonValue::Array(arr) => arr.as_slice(),
                _ => &[],
            };
            write_raw_meta(cx, post_id, meta_prefix, &rows.len().to_string())?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)?;
            for (i, row_val) in rows.iter().enumerate() {
                if let JsonValue::Object(row_obj) = row_val {
                    for sub in &field.sub_fields {
                        let sub_meta = format!("{meta_prefix}_{i}_{}", sub.name);
                        let sub_val = row_obj.get(&sub.name).unwrap_or(&JsonValue::Null);
                        write_typed_field(cx, sub, &sub_meta, sub_val, post_id)?;
                    }
                }
            }
            // Clean up any stale rows when the repeater shrinks.
            for i in rows.len()..old_count {
                for sub in &field.sub_fields {
                    let sub_meta = format!("{meta_prefix}_{i}_{}", sub.name);
                    delete_typed_field(cx, sub, &sub_meta, post_id)?;
                }
            }
            Ok(())
        }
        FieldType::Wysiwyg => {
            let raw = json_to_scalar_string(value);
            let clean = safe_kses_post(cx, &raw);
            write_raw_meta(cx, post_id, meta_prefix, &clean)?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)
        }
        FieldType::TrueFalse => {
            let stored = if json_to_bool(value) { "1" } else { "0" };
            write_raw_meta(cx, post_id, meta_prefix, stored)?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)
        }
        FieldType::Number => {
            let stored = match value {
                JsonValue::Number(n) => n.to_string(),
                JsonValue::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        String::new()
                    } else if let Ok(i) = t.parse::<i64>() {
                        i.to_string()
                    } else if let Ok(f) = t.parse::<f64>() {
                        f.to_string()
                    } else {
                        String::new()
                    }
                }
                _ => String::new(),
            };
            write_raw_meta(cx, post_id, meta_prefix, &stored)?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)
        }
        FieldType::Email => {
            let raw = json_to_scalar_string(value);
            let clean: String = raw
                .trim()
                .chars()
                .filter(|c| !c.is_control() && !c.is_whitespace())
                .collect();
            write_raw_meta(cx, post_id, meta_prefix, &clean)?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)
        }
        FieldType::Url => {
            let raw = json_to_scalar_string(value);
            let clean = if raw.trim().is_empty() {
                String::new()
            } else {
                safe_esc_url(cx, raw.trim())
            };
            write_raw_meta(cx, post_id, meta_prefix, &clean)?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)
        }
        FieldType::Color => {
            let raw = json_to_scalar_string(value);
            let clean = sanitize_hex_color(raw.trim());
            write_raw_meta(cx, post_id, meta_prefix, &clean)?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)
        }
        FieldType::Date => {
            let raw = json_to_scalar_string(value);
            let clean: String = raw
                .trim()
                .chars()
                .filter(|c| c.is_ascii_digit() || matches!(c, '-' | '/' | ':' | ' ' | 'T'))
                .collect();
            write_raw_meta(cx, post_id, meta_prefix, &clean)?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)
        }
        FieldType::Checkbox => {
            let items: Vec<String> = match value {
                JsonValue::Array(arr) => arr
                    .iter()
                    .map(json_to_scalar_string)
                    .filter(|s| !s.is_empty())
                    .collect(),
                JsonValue::String(s) if !s.trim().is_empty() => {
                    vec![s.trim().to_owned()]
                }
                _ => Vec::new(),
            };
            let encoded = serde_json::to_string(&items).map_err(|e| e.to_string())?;
            write_raw_meta(cx, post_id, meta_prefix, &encoded)?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)
        }
        FieldType::Image | FieldType::PostObject => {
            let id = match value {
                JsonValue::Number(n) => n.as_i64().unwrap_or(0),
                JsonValue::String(s) => s.trim().parse::<i64>().unwrap_or(0),
                JsonValue::Object(map) => map
                    .get("id")
                    .or_else(|| map.get("ID"))
                    .and_then(|v| match v {
                        JsonValue::Number(n) => n.as_i64(),
                        JsonValue::String(s) => s.trim().parse().ok(),
                        _ => None,
                    })
                    .unwrap_or(0),
                _ => 0,
            };
            let stored = if id > 0 {
                id.to_string()
            } else {
                String::new()
            };
            write_raw_meta(cx, post_id, meta_prefix, &stored)?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)
        }
        FieldType::Link => {
            let (title, url, target) = match value {
                JsonValue::Object(obj) => {
                    let t = obj
                        .get("title")
                        .map(json_to_scalar_string)
                        .unwrap_or_default();
                    let u = obj
                        .get("url")
                        .map(json_to_scalar_string)
                        .unwrap_or_default();
                    let tgt = obj
                        .get("target")
                        .map(json_to_scalar_string)
                        .unwrap_or_default();
                    (t, u, tgt)
                }
                JsonValue::String(s) => (String::new(), s.clone(), String::new()),
                _ => (String::new(), String::new(), String::new()),
            };
            let clean_url = if url.trim().is_empty() {
                String::new()
            } else {
                safe_esc_url(cx, url.trim())
            };
            let clean_target = if target == "_blank" { "_blank" } else { "" };
            let encoded = json!({
                "title": title.trim(),
                "url": clean_url,
                "target": clean_target,
            })
            .to_string();
            write_raw_meta(cx, post_id, meta_prefix, &encoded)?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)
        }
        FieldType::Text | FieldType::Textarea | FieldType::Select | FieldType::Radio => {
            let raw = json_to_scalar_string(value);
            write_raw_meta(cx, post_id, meta_prefix, &raw)?;
            write_raw_meta(cx, post_id, &ref_key, &field.key)
        }
    }
}

/// Delete a custom field and its `_<name>` reference (plus nested sub-fields for `Group` / `Repeater`).
pub fn delete_field<C: WprsCfContext>(
    cx: &mut C,
    name_or_key: &str,
    post_id: i64,
) -> Result<(), String> {
    let trimmed = name_or_key.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if let Some(def) = find_field_def(cx, trimmed, post_id) {
        delete_typed_field(cx, &def, &def.name, post_id)
    } else if trimmed.starts_with('_') {
        Err(format!(
            "Cannot delete protected meta key '{trimmed}' via custom fields."
        ))
    } else {
        delete_raw_meta(cx, post_id, trimmed)?;
        delete_raw_meta(cx, post_id, &format!("_{trimmed}"))
    }
}

fn delete_typed_field<C: WprsCfContext>(
    cx: &mut C,
    field: &FieldDef,
    meta_prefix: &str,
    post_id: i64,
) -> Result<(), String> {
    match field.field_type {
        FieldType::Group => {
            for sub in &field.sub_fields {
                let sub_meta = format!("{meta_prefix}_{}", sub.name);
                delete_typed_field(cx, sub, &sub_meta, post_id)?;
            }
        }
        FieldType::Repeater => {
            let count: usize = read_raw_meta(cx, post_id, meta_prefix)
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            for i in 0..count {
                for sub in &field.sub_fields {
                    let sub_meta = format!("{meta_prefix}_{i}_{}", sub.name);
                    delete_typed_field(cx, sub, &sub_meta, post_id)?;
                }
            }
        }
        _ => {}
    }
    delete_raw_meta(cx, post_id, meta_prefix)?;
    delete_raw_meta(cx, post_id, &format!("_{meta_prefix}"))
}

/// Format a custom field value safely for front-end HTML output (shortcodes, templates).
///
/// Every non-WYSIWYG value is XSS-escaped with `esc_html` / `esc_attr` / `esc_url`.
/// `Wysiwyg` fields are sanitized through WordPress KSES (`wp_kses_post`).
pub fn format_field_for_display<C: WprsCfContext>(
    cx: &mut C,
    field: Option<&FieldDef>,
    value: &JsonValue,
) -> String {
    if matches!(value, JsonValue::Null) {
        return String::new();
    }
    if let Some(def) = field {
        match def.field_type {
            FieldType::Wysiwyg => {
                let raw = json_to_scalar_string(value);
                return safe_kses_post(cx, &raw);
            }
            FieldType::TrueFalse => {
                return if json_to_bool(value) { "Yes" } else { "No" }.to_owned();
            }
            FieldType::Link => {
                if let JsonValue::Object(obj) = value {
                    let url = obj.get("url").and_then(JsonValue::as_str).unwrap_or("");
                    if url.is_empty() {
                        return String::new();
                    }
                    let title = obj
                        .get("title")
                        .and_then(JsonValue::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(url);
                    let target = obj.get("target").and_then(JsonValue::as_str).unwrap_or("");
                    let esc_u = safe_esc_url(cx, url);
                    let esc_t = safe_esc_html(cx, title);
                    return if target == "_blank" {
                        format!(
                            "<a href=\"{esc_u}\" target=\"_blank\" rel=\"noopener noreferrer\">{esc_t}</a>"
                        )
                    } else {
                        format!("<a href=\"{esc_u}\">{esc_t}</a>")
                    };
                }
            }
            FieldType::Image => {
                if let JsonValue::Object(obj) = value {
                    let url = obj.get("url").and_then(JsonValue::as_str).unwrap_or("");
                    if url.is_empty() {
                        return String::new();
                    }
                    let alt = obj.get("alt").and_then(JsonValue::as_str).unwrap_or("");
                    let esc_u = safe_esc_url(cx, url);
                    let esc_a = safe_esc_attr(cx, alt);
                    return format!("<img src=\"{esc_u}\" alt=\"{esc_a}\" />");
                }
            }
            FieldType::PostObject => {
                if let JsonValue::Object(obj) = value {
                    let title = obj.get("title").and_then(JsonValue::as_str).unwrap_or("");
                    let url = obj.get("url").and_then(JsonValue::as_str).unwrap_or("");
                    if !url.is_empty() && !title.is_empty() {
                        let esc_u = safe_esc_url(cx, url);
                        let esc_t = safe_esc_html(cx, title);
                        return format!("<a href=\"{esc_u}\">{esc_t}</a>");
                    }
                    return safe_esc_html(cx, title);
                }
            }
            FieldType::Checkbox => {
                if let JsonValue::Array(arr) = value {
                    let parts: Vec<String> = arr
                        .iter()
                        .map(|v| {
                            let s = match v {
                                JsonValue::Object(m) => m
                                    .get("label")
                                    .or_else(|| m.get("value"))
                                    .map(json_to_scalar_string)
                                    .unwrap_or_default(),
                                other => json_to_scalar_string(other),
                            };
                            safe_esc_html(cx, &s)
                        })
                        .filter(|s| !s.is_empty())
                        .collect();
                    return parts.join(", ");
                }
            }
            _ => {}
        }
    }

    match value {
        JsonValue::Null => String::new(),
        JsonValue::Bool(b) => if *b { "Yes" } else { "No" }.to_owned(),
        JsonValue::Number(n) => safe_esc_html(cx, &n.to_string()),
        JsonValue::String(s) => safe_esc_html(cx, s),
        JsonValue::Array(arr) => {
            let parts: Vec<String> = arr
                .iter()
                .map(|item| format_field_for_display(cx, None, item))
                .filter(|s| !s.is_empty())
                .collect();
            parts.join(", ")
        }
        JsonValue::Object(obj) => {
            if let Some(url) = obj.get("url").and_then(JsonValue::as_str) {
                return safe_esc_url(cx, url);
            }
            if let Some(label) = obj.get("label").and_then(JsonValue::as_str) {
                return safe_esc_html(cx, label);
            }
            if let Some(val) = obj.get("value").and_then(JsonValue::as_str) {
                return safe_esc_html(cx, val);
            }
            safe_esc_html(cx, &JsonValue::Object(obj.clone()).to_string())
        }
    }
}

pub fn parse_bool_str(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

pub fn json_to_bool(v: &JsonValue) -> bool {
    match v {
        JsonValue::Bool(b) => *b,
        JsonValue::Number(n) => n.as_i64().unwrap_or(0) != 0,
        JsonValue::String(s) => parse_bool_str(s),
        _ => false,
    }
}

pub fn json_to_scalar_string(v: &JsonValue) -> String {
    match v {
        JsonValue::Null => String::new(),
        JsonValue::Bool(b) => if *b { "1" } else { "0" }.to_owned(),
        JsonValue::Number(n) => n.to_string(),
        JsonValue::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn sanitize_hex_color(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let hex = raw.strip_prefix('#').unwrap_or(raw);
    if matches!(hex.len(), 3 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("#{hex}")
    } else {
        String::new()
    }
}
