//! includes/local-json.php: `ACF_Local_JSON`, `acf_get_local_json_files()`,
//! `acf_write_json_field_group()`, `acf_delete_json_field_group()`.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use super::acf_field_functions::acf_get_fields;
use super::acf_internal_post_type_functions::{
    acf_determine_internal_post_type, acf_prepare_internal_post_type_for_export,
};
use super::api::api_helpers::{
    acf_append_setting, acf_get_setting, acf_json_encode, acf_update_setting,
};
use super::local_fields::{acf_add_local_field_group, acf_add_local_internal_post_type};
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, options, state};

/// Per-request state for `ACF_Local_JSON`.
#[derive(Debug, Default)]
pub struct LocalJsonState {
    pub files: PhpArray,
    pub save_file_failure: bool,
}

fn lj_state<C: ScfContext>(cx: &mut C) -> &mut LocalJsonState {
    state::get::<C, LocalJsonState>(cx)
}

fn stylesheet_acf_json_dir<C: ScfContext>(cx: &mut C) -> Option<String> {
    let root = cx.host_install_root()?;
    let stylesheet = php::str_of(&options::get_option(cx, "stylesheet", s("")));
    if stylesheet.is_empty() {
        return None;
    }
    Some(format!(
        "{}/wp-content/themes/{stylesheet}/acf-json",
        root.display()
    ))
}

/// `ACF_Local_JSON::__construct()`: sets default `save_json` / `load_json` paths
/// and registers save/delete/include hooks.
pub fn register<C: ScfContext>(cx: &mut C) {
    if let Some(dir) = stylesheet_acf_json_dir(cx) {
        acf_update_setting(cx, "save_json", s(&dir));
        acf_append_setting(cx, "load_json", s(&dir));
    }

    for hook in ["acf/update_field_group", "acf/untrash_field_group"] {
        let cb = wprs_hooks::Callback {
            function: Arc::new(|cx: &mut C, args: &[Value]| {
                let group = args.first().cloned().unwrap_or(Value::Null);
                update_field_group(cx, group.clone());
                group
            }),
            accepted_args: 1,
        };
        cx.hooks()
            .add(hook, "ACF_Local_JSON::update_field_group", 10, cb);
    }

    for hook in ["acf/trash_field_group", "acf/delete_field_group"] {
        let cb = wprs_hooks::Callback {
            function: Arc::new(|cx: &mut C, args: &[Value]| {
                let group = args.first().cloned().unwrap_or(Value::Null);
                delete_field_group(cx, &group);
                group
            }),
            accepted_args: 1,
        };
        cx.hooks()
            .add(hook, "ACF_Local_JSON::delete_field_group", 10, cb);
    }

    for hook in [
        "acf/update_post_type",
        "acf/untrash_post_type",
        "acf/update_taxonomy",
        "acf/untrash_taxonomy",
    ] {
        let cb = wprs_hooks::Callback {
            function: Arc::new(|cx: &mut C, args: &[Value]| {
                let post = args.first().cloned().unwrap_or(Value::Null);
                update_internal_post_type(cx, post.clone());
                post
            }),
            accepted_args: 1,
        };
        cx.hooks()
            .add(hook, "ACF_Local_JSON::update_internal_post_type", 10, cb);
    }

    for hook in [
        "acf/trash_post_type",
        "acf/delete_post_type",
        "acf/trash_taxonomy",
        "acf/delete_taxonomy",
    ] {
        let cb = wprs_hooks::Callback {
            function: Arc::new(|cx: &mut C, args: &[Value]| {
                let post = args.first().cloned().unwrap_or(Value::Null);
                delete_internal_post_type(cx, &post);
                post
            }),
            accepted_args: 1,
        };
        cx.hooks()
            .add(hook, "ACF_Local_JSON::delete_internal_post_type", 10, cb);
    }

    let cb_inc_fields = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, _args: &[Value]| {
            include_fields(cx);
            Value::Null
        }),
        accepted_args: 0,
    };
    cx.hooks().add(
        "acf/include_fields",
        "ACF_Local_JSON::include_fields",
        10,
        cb_inc_fields,
    );

    let cb_inc_pt = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, _args: &[Value]| {
            include_post_types(cx);
            Value::Null
        }),
        accepted_args: 0,
    };
    cx.hooks().add(
        "acf/include_post_types",
        "ACF_Local_JSON::include_post_types",
        10,
        cb_inc_pt,
    );

    let cb_inc_tax = wprs_hooks::Callback {
        function: Arc::new(|cx: &mut C, _args: &[Value]| {
            include_taxonomies(cx);
            Value::Null
        }),
        accepted_args: 0,
    };
    cx.hooks().add(
        "acf/include_taxonomies",
        "ACF_Local_JSON::include_taxonomies",
        10,
        cb_inc_tax,
    );
}

/// `ACF_Local_JSON::is_enabled()`.
pub fn is_enabled<C: ScfContext>(cx: &mut C) -> bool {
    acf_get_setting(cx, "json", Value::Null).to_bool()
}

/// `ACF_Local_JSON::has_save_file_failure()`.
pub fn has_save_file_failure<C: ScfContext>(cx: &mut C) -> bool {
    lj_state(cx).save_file_failure
}

/// `ACF_Local_JSON::get_load_paths()`.
pub fn get_load_paths<C: ScfContext>(cx: &mut C) -> Value {
    let raw = acf_get_setting(cx, "load_json", php::empty_array());
    let paths = Value::Array(php::to_array(raw));
    let filtered = wprs_hooks::apply_filters(cx, "acf/json/load_paths", paths, &[]);
    Value::Array(php::to_array(filtered))
}

/// `ACF_Local_JSON::get_save_paths( $key = '', $post = array() )`.
pub fn get_save_paths<C: ScfContext>(cx: &mut C, key: &str, post: &Value) -> Value {
    let name = if !php::empty_at(post, "title") {
        php::at_str(post, "title")
    } else {
        String::new()
    };
    let post_type = acf_determine_internal_post_type(cx, &s(key)).unwrap_or("");
    let candidates = [
        acf_get_setting(cx, &format!("save_json/key={key}"), Value::Null),
        acf_get_setting(cx, &format!("save_json/name={name}"), Value::Null),
        acf_get_setting(cx, &format!("save_json/type={post_type}"), Value::Null),
        acf_get_setting(cx, "save_json", Value::Null),
    ];
    let filtered_candidates: Vec<Value> = candidates.into_iter().filter(Value::to_bool).collect();
    let paths = php::list(filtered_candidates);
    let filtered =
        wprs_hooks::apply_filters(cx, "acf/json/save_paths", paths, std::slice::from_ref(post));
    Value::Array(php::to_array(filtered))
}

/// `ACF_Local_JSON::update_field_group( $field_group )`.
pub fn update_field_group<C: ScfContext>(cx: &mut C, mut field_group: Value) -> bool {
    if !is_enabled(cx) {
        return false;
    }
    let fields = acf_get_fields(cx, &field_group);
    php::set(&mut field_group, "fields", fields);
    let key = php::at_str(&field_group, "key");
    save_file(cx, &key, field_group)
}

/// `ACF_Local_JSON::update_internal_post_type( $post )`.
pub fn update_internal_post_type<C: ScfContext>(cx: &mut C, post: Value) -> bool {
    if !is_enabled(cx) {
        return false;
    }
    let post = wprs_hooks::apply_filters(cx, "acf/pre_save_json_file", post, &[]);
    let key = php::at_str(&post, "key");
    save_file(cx, &key, post)
}

/// `ACF_Local_JSON::delete_field_group( $field_group )`.
pub fn delete_field_group<C: ScfContext>(cx: &mut C, field_group: &Value) -> bool {
    delete_internal_post_type(cx, field_group)
}

/// `ACF_Local_JSON::delete_internal_post_type( $post )`.
pub fn delete_internal_post_type<C: ScfContext>(cx: &mut C, post: &Value) -> bool {
    if !is_enabled(cx) {
        return false;
    }
    let key = php::at_str(post, "key").replace("__trashed", "");
    delete_file(cx, &key, post)
}

fn json_to_php_value(val: &serde_json::Value) -> Value {
    match val {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(f) = n.as_f64() {
                Value::Float(f)
            } else {
                s(&n.to_string())
            }
        }
        serde_json::Value::String(text) => s(text),
        serde_json::Value::Array(items) => php::list(items.iter().map(json_to_php_value)),
        serde_json::Value::Object(map) => {
            let mut arr = PhpArray::new();
            for (k, v) in map {
                arr.insert(php::key(k), json_to_php_value(v));
            }
            Value::Array(arr)
        }
    }
}

fn read_json_file(path: &str) -> Option<Value> {
    let raw = fs::read_to_string(path).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&raw).ok()?;
    if !parsed.is_object() {
        return None;
    }
    Some(json_to_php_value(&parsed))
}

/// Return the configured `load_json` directory paths without firing filters.
pub(crate) fn current_load_paths<C: ScfContext>(cx: &mut C) -> Vec<String> {
    let raw = acf_get_setting(cx, "load_json", php::empty_array());
    php::values(&Value::Array(php::to_array(raw)))
        .iter()
        .map(php::str_of)
        .collect()
}

/// True when any local-JSON file was discovered during this request.
pub(crate) fn has_any_files<C: ScfContext>(cx: &mut C) -> bool {
    !lj_state(cx).files.is_empty()
}

/// `ACF_Local_JSON::include_fields()`.
pub fn include_fields<C: ScfContext>(cx: &mut C) -> bool {
    if !is_enabled(cx) {
        return false;
    }
    if !cx.hooks().observes_filter("acf/json/load_paths") {
        let paths = current_load_paths(cx);
        if crate::secure_custom_fields::cached_local_json_empty(cx, &paths) {
            return true;
        }
    }
    let files = scan_files(cx, "acf-field-group");
    for (_, file_val) in php::as_array(&files).iter() {
        let file = php::str_of(file_val);
        if let Some(mut json) = read_json_file(&file) {
            php::set(&mut json, "local", s("json"));
            php::set(&mut json, "local_file", s(&file));
            acf_add_local_field_group(cx, &json);
        }
    }
    true
}

/// `ACF_Local_JSON::include_post_types()`.
pub fn include_post_types<C: ScfContext>(cx: &mut C) -> bool {
    if !is_enabled(cx) {
        return false;
    }
    let files = scan_files(cx, "acf-post-type");
    for (_, file_val) in php::as_array(&files).iter() {
        let file = php::str_of(file_val);
        if let Some(mut json) = read_json_file(&file) {
            php::set(&mut json, "local", s("json"));
            php::set(&mut json, "local_file", s(&file));
            acf_add_local_internal_post_type(cx, &json, "acf-post-type");
        }
    }
    true
}

/// `ACF_Local_JSON::include_taxonomies()`.
pub fn include_taxonomies<C: ScfContext>(cx: &mut C) -> bool {
    if !is_enabled(cx) {
        return false;
    }
    let files = scan_files(cx, "acf-taxonomy");
    for (_, file_val) in php::as_array(&files).iter() {
        let file = php::str_of(file_val);
        if let Some(mut json) = read_json_file(&file) {
            php::set(&mut json, "local", s("json"));
            php::set(&mut json, "local_file", s(&file));
            acf_add_local_internal_post_type(cx, &json, "acf-taxonomy");
        }
    }
    true
}

/// `ACF_Local_JSON::scan_field_groups()`.
pub fn scan_field_groups<C: ScfContext>(cx: &mut C) -> Value {
    scan_files(cx, "acf-field-group")
}

/// `ACF_Local_JSON::scan_files( $post_type = 'acf-field-group' )`.
pub fn scan_files<C: ScfContext>(cx: &mut C, post_type: &str) -> Value {
    let mut json_files = PhpArray::new();
    let load_paths = get_load_paths(cx);

    for path_val in php::values(&load_paths) {
        let path_str = php::str_of(&path_val);
        let dir = Path::new(&path_str);
        if !dir.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        let trimmed = path_str.trim_end_matches(['/', '\\']);
        for filename in names {
            if filename.starts_with('.') {
                continue;
            }
            let file = format!("{trimmed}/{filename}");
            let file_path = Path::new(&file);
            if file_path.is_dir() {
                continue;
            }
            if file_path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(json) = read_json_file(&file) else {
                continue;
            };
            if !php::isset(&json, "key") {
                continue;
            }
            let key = php::at_str(&json, "key");
            json_files.insert(php::key(&key), s(&file));
        }
    }

    lj_state(cx).files = json_files;
    get_files(cx, post_type)
}

/// `ACF_Local_JSON::get_files( $post_type = 'acf-field-group' )`.
pub fn get_files<C: ScfContext>(cx: &mut C, post_type: &str) -> Value {
    let entries: Vec<(String, String)> = lj_state(cx)
        .files
        .iter()
        .map(|(k, v)| {
            let ks = match k {
                php::Key::Int(n) => n.to_string(),
                php::Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            };
            (ks, php::str_of(v))
        })
        .collect();
    let mut files = PhpArray::new();
    for (key, path) in entries {
        let ipt = acf_determine_internal_post_type(cx, &s(&key)).unwrap_or("");
        if ipt == post_type {
            files.insert(php::key(&key), s(&path));
        } else if post_type == "acf-field-group"
            && let Some(json) = read_json_file(&path)
            && php::isset(&json, "fields")
        {
            files.insert(php::key(&key), s(&path));
        }
    }
    Value::Array(files)
}

fn sanitize_file_name(name: &str) -> String {
    let sanitized: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    sanitized.trim_matches('.').to_string()
}

/// `ACF_Local_JSON::get_filename( $key, $post )`.
pub fn get_filename<C: ScfContext>(cx: &mut C, key: &str, post: &Value) -> Value {
    let load_path = lj_state(cx)
        .files
        .get_bytes(key.as_bytes())
        .map(php::str_of)
        .unwrap_or_default();
    let filename = wprs_hooks::apply_filters(
        cx,
        "acf/json/save_file_name",
        s(&format!("{key}.json")),
        &[post.clone(), s(&load_path)],
    );
    if !php::is_string(&filename) {
        return Value::Bool(false);
    }
    let sanitized = sanitize_file_name(&php::str_of(&filename));
    if sanitized.is_empty() {
        return Value::Bool(false);
    }
    s(&sanitized)
}

fn is_dir_writable(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    match fs::metadata(path) {
        Ok(meta) => !meta.permissions().readonly(),
        Err(_) => false,
    }
}

/// `ACF_Local_JSON::save_file( $key, $post )`.
pub fn save_file<C: ScfContext>(cx: &mut C, key: &str, mut post: Value) -> bool {
    let paths = get_save_paths(cx, key, &post);
    let filename_val = get_filename(cx, key, &post);
    if !filename_val.to_bool() {
        return false;
    }
    let filename = php::str_of(&filename_val);

    let mut file: Option<String> = None;
    let mut first_writable: Option<String> = None;
    let mut has_existing_file = lj_state(cx).files.get_bytes(key.as_bytes()).is_some();

    for path_val in php::values(&paths) {
        if !php::is_string(&path_val) {
            continue;
        }
        let path_str = php::str_of(&path_val);
        if path_str.is_empty() {
            continue;
        }
        let trimmed = path_str.trim_end_matches(['/', '\\']);
        let file_to_check = format!("{trimmed}/{filename}");
        let check_path = Path::new(&file_to_check);
        if check_path.is_file() {
            has_existing_file = true;
        }
        if !is_dir_writable(Path::new(&path_str)) {
            continue;
        }
        if first_writable.is_none() {
            first_writable = Some(trimmed.to_string());
        }
        if check_path.is_file() {
            file = Some(file_to_check);
        }
    }

    let target_file = match file {
        Some(f) => f,
        None => match first_writable {
            Some(dir) => format!("{dir}/{filename}"),
            None => {
                if has_existing_file {
                    lj_state(cx).save_file_failure = true;
                }
                return false;
            }
        },
    };

    let Some(post_type) = acf_determine_internal_post_type(cx, &s(key)) else {
        return false;
    };

    let modified = if !php::empty_at(&post, "ID") {
        let id = php::at(&post, "ID").to_int();
        if let Some(p) = crate::wp::post::get_post(cx, id) {
            parse_mysql_gmt_timestamp(&p.post_modified_gmt).unwrap_or_else(unix_now)
        } else {
            unix_now()
        }
    } else {
        unix_now()
    };
    php::set(&mut post, "modified", Value::Int(modified));

    let prepared = acf_prepare_internal_post_type_for_export(cx, post, post_type);
    let encoded = acf_json_encode(&prepared);
    let eof = php::str_of(&wprs_hooks::apply_filters(
        cx,
        "acf/json/eof_newline",
        s("\n"),
        &[],
    ));
    let content = format!("{encoded}{eof}");

    match fs::write(&target_file, content.as_bytes()) {
        Ok(()) => {
            crate::secure_custom_fields::invalidate_boot_probe(cx);
            true
        }
        Err(_) => {
            if has_existing_file {
                lj_state(cx).save_file_failure = true;
            }
            false
        }
    }
}

/// `ACF_Local_JSON::delete_file( $key, $post = array() )`.
pub fn delete_file<C: ScfContext>(cx: &mut C, key: &str, post: &Value) -> bool {
    let paths = get_save_paths(cx, key, post);
    let filename_val = get_filename(cx, key, post);
    if !filename_val.to_bool() {
        return false;
    }
    let filename = php::str_of(&filename_val);

    for path_val in php::values(&paths) {
        if !php::is_string(&path_val) {
            continue;
        }
        let path_str = php::str_of(&path_val);
        if path_str.is_empty() {
            continue;
        }
        let trimmed = path_str.trim_end_matches(['/', '\\']);
        let file = format!("{trimmed}/{filename}");
        let path = Path::new(&file);
        if path.is_file() {
            let _ = fs::remove_file(path);
        }
    }
    crate::secure_custom_fields::invalidate_boot_probe(cx);
    true
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn parse_mysql_gmt_timestamp(gmt: &str) -> Option<i64> {
    if gmt.is_empty() || gmt == "0000-00-00 00:00:00" {
        return None;
    }
    let mut parts = gmt.split(' ');
    let date = parts.next()?;
    let time = parts.next()?;
    let mut dp = date.split('-');
    let y: i64 = dp.next()?.parse().ok()?;
    let m: i64 = dp.next()?.parse().ok()?;
    let d: i64 = dp.next()?.parse().ok()?;
    let mut tp = time.split(':');
    let hh: i64 = tp.next()?.parse().ok()?;
    let mm: i64 = tp.next()?.parse().ok()?;
    let ss: i64 = tp.next()?.parse().ok()?;
    // Howard Hinnant's civil_from_days inverse (days since 1970-01-01).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + hh * 3600 + mm * 60 + ss)
}

/// `acf_get_local_json_files( $post_type = 'acf-field-group' )`.
pub fn acf_get_local_json_files<C: ScfContext>(cx: &mut C, post_type: &str) -> Value {
    get_files(cx, post_type)
}

/// `acf_write_json_field_group( $field_group )`.
pub fn acf_write_json_field_group<C: ScfContext>(cx: &mut C, field_group: Value) -> bool {
    let key = php::at_str(&field_group, "key");
    save_file(cx, &key, field_group)
}

/// `acf_delete_json_field_group( $key )`.
pub fn acf_delete_json_field_group<C: ScfContext>(cx: &mut C, key: &str) -> bool {
    delete_file(cx, key, &php::empty_array())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::includes::acf_field_group_functions::acf_get_field_group;
    use crate::includes::api::api_helpers::acf_update_setting;

    #[test]
    fn local_json_save_scan_include_and_delete_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "wprs-cf-local-json-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let dir_str = dir.to_string_lossy().into_owned();

        let mut cx = crate::vectors::new_ctx("local-json-rt");
        crate::secure_custom_fields::boot(&mut cx);
        acf_update_setting(&mut cx, "save_json", s(&dir_str));
        acf_update_setting(&mut cx, "load_json", php::list([s(&dir_str)]));

        let group = php::assoc([
            ("key", s("group_lj_rt")),
            ("title", s("Local JSON Roundtrip")),
            ("fields", php::empty_array()),
            ("location", php::empty_array()),
            ("active", Value::Bool(true)),
        ]);
        assert!(acf_write_json_field_group(&mut cx, group));
        let expected_file = dir.join("group_lj_rt.json");
        assert!(expected_file.is_file());

        let scanned = scan_field_groups(&mut cx);
        assert_eq!(
            Path::new(&php::at_str(&scanned, "group_lj_rt")),
            expected_file.as_path()
        );

        assert!(include_fields(&mut cx));
        let loaded = acf_get_field_group(&mut cx, &s("group_lj_rt"));
        assert_eq!(php::at_str(&loaded, "title"), "Local JSON Roundtrip");
        assert_eq!(php::at_str(&loaded, "local"), "json");

        assert!(acf_delete_json_field_group(&mut cx, "group_lj_rt"));
        assert!(!expected_file.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
