//! The replay loop: seed, run each step, compare results and the snapshot.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value as Json;
use wprs_php::{Key, PhpArray, Value};

use super::{ParityCtx, tables};

fn plugin_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn case_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            case_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "json") {
            out.push(p);
        }
    }
}

/// `"@name"` / `"@name.key"` references to earlier step results.
fn resolve(value: &Json, bound: &HashMap<String, Value>) -> Value {
    match value {
        Json::String(s) if s.len() > 1 && s.starts_with('@') && !s.starts_with("@@") => {
            let mut parts = s[1..].split('.');
            let name = parts.next().unwrap_or("");
            let mut cur = bound
                .get(name)
                .unwrap_or_else(|| panic!("unbound reference {s}"))
                .clone();
            for seg in parts {
                cur = match &cur {
                    Value::Array(a) => a.get_bytes(seg.as_bytes()).cloned(),
                    _ => None,
                }
                .unwrap_or_else(|| panic!("bad reference path {s}"));
            }
            cur
        }
        Json::String(s) if s.starts_with("@@") => Value::String(s.as_bytes()[1..].to_vec()),
        Json::Array(items) => {
            let mut a = PhpArray::new();
            for (i, v) in items.iter().enumerate() {
                a.insert(Key::Int(i as i64), resolve(v, bound));
            }
            Value::Array(a)
        }
        Json::Object(map) => {
            let mut a = PhpArray::new();
            for (k, v) in map {
                a.insert(Key::from_bytes(k.as_bytes().to_vec()), resolve(v, bound));
            }
            Value::Array(a)
        }
        other => Value::from_json(other.clone()),
    }
}

/// run-case.php's `scf_parity_plain()`: objects become arrays with a
/// `__class` key (a `WP_Post` keeps the snapshot columns, a `WP_Error` its
/// codes and messages), recursively.
fn plain(value: &Value) -> Value {
    let k = |name: &str| Key::from_bytes(name.as_bytes().to_vec());
    match value {
        Value::Object { class, properties } if class == "WP_Post" => {
            let mut out = PhpArray::new();
            out.insert(k("__class"), Value::String(b"WP_Post".to_vec()));
            for col in [
                "ID",
                "post_author",
                "post_title",
                "post_name",
                "post_excerpt",
                "post_content",
                "post_status",
                "post_type",
                "post_parent",
                "menu_order",
                "comment_status",
                "ping_status",
                "post_mime_type",
            ] {
                out.insert(
                    k(col),
                    properties.get(&k(col)).cloned().unwrap_or(Value::Null),
                );
            }
            Value::Array(out)
        }
        Value::Object { class, properties } if class == "WP_Error" => {
            let mut codes = PhpArray::new();
            let mut messages = PhpArray::new();
            if let Some(Value::Array(errors)) = properties.get(&k("errors")) {
                for (code, list) in errors.iter() {
                    let code = match code {
                        Key::Int(i) => Value::Int(*i),
                        Key::String(s) => Value::String(s.clone()),
                    };
                    codes.insert(Key::Int(codes.len() as i64), code);
                    if let Value::Array(list) = list {
                        for (_, message) in list.iter() {
                            messages.insert(Key::Int(messages.len() as i64), message.clone());
                        }
                    }
                }
            }
            let mut out = PhpArray::new();
            out.insert(k("__class"), Value::String(b"WP_Error".to_vec()));
            out.insert(k("codes"), Value::Array(codes));
            out.insert(k("messages"), Value::Array(messages));
            Value::Array(out)
        }
        Value::Object { class, properties } => {
            let mut out = PhpArray::new();
            out.insert(k("__class"), Value::String(class.as_bytes().to_vec()));
            for (key, v) in properties.iter() {
                out.insert(key.clone(), plain(v));
            }
            Value::Array(out)
        }
        Value::Array(list) => {
            let mut out = PhpArray::new();
            for (key, v) in list.iter() {
                out.insert(key.clone(), plain(v));
            }
            Value::Array(out)
        }
        other => other.clone(),
    }
}

/// The database snapshot run-case.php takes, from the Rust side.
fn snapshot(cx: &mut ParityCtx, base: &HashMap<&str, i64>, option_prefixes: &[String]) -> Json {
    let mut snap = serde_json::Map::new();
    let rows = |cx: &mut ParityCtx, sql: &str, cols: &[&str]| -> Json {
        Json::Array(
            super::ctx::query(cx, sql)
                .into_iter()
                .map(|r| {
                    let mut o = serde_json::Map::new();
                    for c in cols {
                        let v = r.get(*c).cloned().flatten();
                        o.insert((*c).into(), v.map_or(Json::Null, Json::String));
                    }
                    Json::Object(o)
                })
                .collect(),
        )
    };
    let post_cols = [
        "ID",
        "post_author",
        "post_title",
        "post_name",
        "post_excerpt",
        "post_content",
        "post_status",
        "post_type",
        "post_parent",
        "menu_order",
        "comment_status",
        "ping_status",
        "post_mime_type",
    ];
    let sql = format!(
        "SELECT {} FROM wp_posts WHERE ID > {} ORDER BY ID",
        post_cols.join(", "),
        base["posts"]
    );
    snap.insert("posts".into(), rows(cx, &sql, &post_cols));
    let changed_cols = [
        "ID",
        "post_title",
        "post_name",
        "post_content_md5",
        "post_status",
        "post_type",
        "post_parent",
        "menu_order",
    ];
    let sql = format!(
        "SELECT ID, post_title, post_name, MD5(post_content) AS post_content_md5, post_status, post_type, post_parent, menu_order FROM wp_posts WHERE ID <= {} ORDER BY ID",
        base["posts"]
    );
    snap.insert("changed_posts".into(), rows(cx, &sql, &changed_cols));
    for (table, id, obj) in [
        ("postmeta", "meta_id", "post_id"),
        ("termmeta", "meta_id", "term_id"),
        ("usermeta", "umeta_id", "user_id"),
        ("commentmeta", "meta_id", "comment_id"),
    ] {
        let sql = format!(
            "SELECT {obj} AS object_id, meta_key, meta_value FROM wp_{table} WHERE {id} > {} ORDER BY {id}",
            base[table]
        );
        snap.insert(
            table.into(),
            rows(cx, &sql, &["object_id", "meta_key", "meta_value"]),
        );
    }
    let sql = format!(
        "SELECT t.term_id, t.name, t.slug, tt.taxonomy, tt.parent FROM wp_terms t JOIN wp_term_taxonomy tt ON tt.term_id = t.term_id WHERE t.term_id > {} ORDER BY t.term_id",
        base["terms"]
    );
    snap.insert(
        "terms".into(),
        rows(cx, &sql, &["term_id", "name", "slug", "taxonomy", "parent"]),
    );
    let mut opts = Vec::new();
    for prefix in option_prefixes {
        let like = prefix
            .replace('\\', "\\\\")
            .replace('_', "\\_")
            .replace('%', "\\%");
        let sql = format!(
            "SELECT option_name, option_value, autoload FROM wp_options WHERE option_name LIKE '{}%' ORDER BY option_name",
            like.replace('\'', "''")
        );
        if let Json::Array(r) = rows(cx, &sql, &["option_name", "option_value", "autoload"]) {
            opts.extend(r);
        }
    }
    snap.insert("options".into(), sort_options(opts));
    Json::Object(snap)
}

/// Option rows sorted and de-duplicated by name: row order there is the
/// database collation's, not SCF behaviour (docs/scf-plan.md, "Harness").
fn sort_options(mut opts: Vec<Json>) -> Json {
    opts.sort_by(|a, b| a["option_name"].as_str().cmp(&b["option_name"].as_str()));
    opts.dedup_by(|a, b| a["option_name"] == b["option_name"]);
    Json::Array(opts)
}

/// SPEC §5.3: wprs stores structured option and meta values as JSON where
/// WordPress stores PHP serialization. A PHP-serialized string and a wprs
/// stored string are equal when they decode to the same value; everything
/// else compares exactly (wp-content/plugins/wprs-cf/parity/README.md).
fn stored_equal(php: &[u8], rust: &[u8]) -> bool {
    if php == rust {
        return true;
    }
    if !wprs_php::storage::is_serialized(php, true) {
        return false;
    }
    let Ok(decoded) = wprs_php::storage::php_unserialize(php) else {
        return false;
    };
    matches!(decoded, Value::Array(_) | Value::Object { .. })
        && equivalent(&decoded, &wprs_php::storage::decode_stored(rust))
}

/// Strict value equality, except string leaves use [`stored_equal`].
fn equivalent(php: &Value, rust: &Value) -> bool {
    match (php, rust) {
        (Value::String(a), Value::String(b)) => stored_equal(a, b),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|((ka, va), (kb, vb))| ka == kb && equivalent(va, vb))
        }
        (
            Value::Object {
                class: ca,
                properties: pa,
            },
            Value::Object {
                class: cb,
                properties: pb,
            },
        ) => ca == cb && equivalent(&Value::Array(pa.clone()), &Value::Array(pb.clone())),
        _ => crate::wp::php::identical(php, rust),
    }
}

/// Snapshot rows: exact, except `meta_value` / `option_value` via [`stored_equal`].
fn rows_equal(php: &Json, rust: &Json) -> bool {
    let (Some(p), Some(r)) = (php.as_array(), rust.as_array()) else {
        return php == rust;
    };
    p.len() == r.len()
        && p.iter().zip(r).all(|(pr, rr)| {
            let (Some(po), Some(ro)) = (pr.as_object(), rr.as_object()) else {
                return pr == rr;
            };
            po.len() == ro.len()
                && po.iter().all(|(k, pv)| {
                    let Some(rv) = ro.get(k) else { return false };
                    if matches!(k.as_str(), "meta_value" | "option_value")
                        && let (Some(ps), Some(rs)) = (pv.as_str(), rv.as_str())
                    {
                        return stored_equal(ps.as_bytes(), rs.as_bytes());
                    }
                    pv == rv
                })
        })
}

fn base_max_ids(cx: &mut ParityCtx) -> HashMap<&'static str, i64> {
    let mut m = HashMap::new();
    for (table, pk) in [
        ("posts", "ID"),
        ("postmeta", "meta_id"),
        ("terms", "term_id"),
        ("termmeta", "meta_id"),
        ("usermeta", "umeta_id"),
        ("commentmeta", "meta_id"),
    ] {
        let rows = super::ctx::query(
            cx,
            &format!("SELECT COALESCE(MAX({pk}),0) AS m FROM wp_{table}"),
        );
        let n = rows
            .first()
            .and_then(|r| r.get("m").cloned().flatten())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        m.insert(table, n);
    }
    m
}

fn run_case(path: &Path, failures: &mut Vec<String>) {
    let case: Json = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let id = case["id"].as_str().unwrap().to_string();
    let rel = path
        .strip_prefix(plugin_dir().join("parity/cases"))
        .unwrap();
    let golden_path = plugin_dir().join("parity/golden").join(rel);
    let Ok(golden_text) = std::fs::read_to_string(&golden_path) else {
        failures.push(format!(
            "{id}: no golden; run python3 parity/tools/record.py {id}"
        ));
        return;
    };
    let golden: Json = serde_json::from_str(&golden_text).unwrap();
    let table: HashMap<&str, super::CallFn> = tables().into_iter().collect();

    let mut cx = super::ctx::new_ctx(&id);
    cx.current_user = case.get("user").and_then(Json::as_u64).unwrap_or(1);
    crate::secure_custom_fields::boot(&mut cx);
    let base = base_max_ids(&mut cx);

    let mut bound: HashMap<String, Value> = HashMap::new();
    let mut results = Vec::new();
    for (i, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        let call = step["call"].as_str().unwrap();
        let args: Vec<Value> = match resolve(&step["args"], &bound) {
            Value::Array(a) => a.iter().map(|(_, v)| v.clone()).collect(),
            Value::Null => Vec::new(),
            other => vec![other],
        };
        let Some(f) = table.get(call) else {
            failures.push(format!(
                "{id}: step {i}: no Rust call `{call}` in src/vectors"
            ));
            return;
        };
        crate::wp::output::ob_start(&mut cx);
        let ret = f(&mut cx, &args);
        let out = crate::wp::output::ob_get_clean(&mut cx);
        if let Some(name) = step.get("as").and_then(Json::as_str) {
            bound.insert(name.into(), ret.clone());
        }
        if step.get("record").and_then(Json::as_bool) != Some(false) {
            results.push((i, call.to_string(), ret, out));
        }
    }

    let expected = golden["results"].as_array().unwrap();
    if expected.len() != results.len() {
        failures.push(format!(
            "{id}: {} results, golden has {}",
            results.len(),
            expected.len()
        ));
        return;
    }
    for ((i, call, ret, out), exp) in results.iter().zip(expected) {
        let ret = &plain(ret);
        let got = String::from_utf8_lossy(&crate::wp::php::serialize(ret)).into_owned();
        let want = exp["ret"].as_str().unwrap_or("");
        let same = got == want
            || wprs_php::storage::php_unserialize(want.as_bytes())
                .is_ok_and(|w| equivalent(&w, ret));
        if !same {
            failures.push(format!(
                "{id}: step {i} `{call}` returned\n    rust: {got}\n    php:  {want}"
            ));
        }
        if exp["out"].as_str().unwrap_or("") != out {
            failures.push(format!(
                "{id}: step {i} `{call}` output\n    rust: {out:?}\n    php:  {:?}",
                exp["out"].as_str().unwrap_or("")
            ));
        }
    }

    let mut prefixes = vec!["options_".to_string(), "_options_".to_string()];
    if let Some(extra) = case.get("snapshot_options").and_then(Json::as_array) {
        prefixes.extend(extra.iter().filter_map(|v| v.as_str().map(String::from)));
    }
    for error in cx.host_errors() {
        failures.push(format!("{id}: unported core behaviour: {error}"));
    }
    let got = snapshot(&mut cx, &base, &prefixes);
    let mut want = golden["snapshot"].clone();
    if let Some(opts) = want.get_mut("options") {
        *opts = sort_options(opts.as_array().cloned().unwrap_or_default());
    }
    for key in [
        "posts",
        "changed_posts",
        "postmeta",
        "termmeta",
        "usermeta",
        "commentmeta",
        "terms",
        "options",
    ] {
        if !rows_equal(&want[key], &got[key]) {
            failures.push(format!(
                "{id}: snapshot `{key}` differs\n    rust: {}\n    php:  {}",
                got[key], want[key]
            ));
        }
    }
}

#[test]
fn parity_cases_match_php_goldens() {
    let mut files = Vec::new();
    case_files(&plugin_dir().join("parity/cases"), &mut files);
    let filter = std::env::var("SCF_CASE").unwrap_or_default();
    let mut failures = Vec::new();
    let mut ran = 0;
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        if !filter.is_empty()
            && !text.contains(&format!("\"id\": \"{filter}"))
            && !text.contains(&format!("\"id\":\"{filter}"))
        {
            continue;
        }
        ran += 1;
        run_case(f, &mut failures);
    }
    assert!(ran > 0 || !filter.is_empty(), "no parity cases found");
    assert!(
        failures.is_empty(),
        "{} parity failure(s) in {ran} case(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The e2e seeder (docs/scf-e2e.md): runs `SCF_E2E_SEED` (a seed spec in the
/// case format) through the same call tables against the wprs site database
/// `SCF_E2E_DB` (SQLite) and keeps the writes.
/// `SCF_E2E_DB=<site.sqlite> SCF_E2E_SEED=parity/e2e/seed.json cargo test -p wprs-plugin-cf e2e_seed -- --ignored`
#[test]
#[ignore]
fn e2e_seed() {
    let db_path = std::env::var("SCF_E2E_DB").expect("SCF_E2E_DB");
    let seed_path = std::env::var("SCF_E2E_SEED").expect("SCF_E2E_SEED");
    let seed: Json = serde_json::from_str(&std::fs::read_to_string(&seed_path).unwrap()).unwrap();
    let config = wprs_db::DatabaseConfig::sqlite(db_path);
    let db = std::sync::Arc::new(wprs_db::Database::connect(&config).expect("connect"));
    let conn = db.connection().expect("connection");
    let mut cx = ParityCtx::embedded(db, conn);
    cx.current_user = 1;
    crate::secure_custom_fields::boot(&mut cx);
    let table: HashMap<&str, super::CallFn> = tables().into_iter().collect();
    let mut bound: HashMap<String, Value> = HashMap::new();
    for (i, step) in seed["steps"].as_array().unwrap().iter().enumerate() {
        let call = step["call"].as_str().unwrap();
        let args: Vec<Value> = match resolve(&step["args"], &bound) {
            Value::Array(a) => a.iter().map(|(_, v)| v.clone()).collect(),
            Value::Null => Vec::new(),
            other => vec![other],
        };
        let f = table
            .get(call)
            .unwrap_or_else(|| panic!("no Rust call `{call}`"));
        let ret = f(&mut cx, &args);
        println!(
            "{i} {call} => {}",
            String::from_utf8_lossy(&crate::wp::php::serialize(&ret))
                .chars()
                .take(60)
                .collect::<String>()
        );
        if let Some(name) = step.get("as").and_then(Json::as_str) {
            bound.insert(name.into(), ret);
        }
    }
    let errors = cx.host_errors();
    assert!(errors.is_empty(), "unported core behaviour: {errors:?}");
}
