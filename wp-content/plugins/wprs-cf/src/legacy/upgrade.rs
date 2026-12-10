//! One-off migration from wprs-cf 1.x storage to SCF storage.
//!
//! 1.x kept field groups as JSON in the `wprs_cf_field_groups` option and
//! options-page values under `wprs_cf_options_<name>` /
//! `wprs_cf_options__<name>`. Post meta already used SCF's layout (`<name>` +
//! `_<name>` = field key, group and repeater sub-field names, repeater row
//! counts), so it stays, except date values, which become SCF's `Ymd`.
//!
//! The migration creates `acf-field-group` / `acf-field` posts through the
//! SCF port (sub fields as child `acf-field` posts, as SCF's group and
//! repeater imports do), renames the option rows, and records
//! `wprs_cf_scf_migration`. It is idempotent: groups whose key already exists
//! as a post are skipped, renamed options are not overwritten, and the marker
//! stops later runs. The 1.x option is left in place (non-destructive).

use super::model::{FieldDef, FieldGroup, FieldType, ReturnFormat};
use super::storage::{OPTIONS_VALUE_PREFIX, load_db_field_groups};
use crate::includes::acf_field_functions::acf_update_field;
use crate::includes::acf_field_group_functions::{acf_get_field_group, acf_import_field_group};
use crate::includes::acf_wp_functions::acf_skip_internal_post_sanitization;
use crate::legacy::WprsCfContext;
use crate::wp::meta::{self, MetaType};
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, db, options};

use std::sync::atomic::{AtomicBool, Ordering};

/// The option recording that the migration ran (the SCF version it ran for).
pub const MARKER: &str = "wprs_cf_scf_migration";

#[derive(Default)]
struct MigrationChecked(AtomicBool);

/// Run the migration once (on the first request after the upgrade).
pub fn maybe_migrate<C: WprsCfContext + ScfContext>(cx: &mut C) {
    let flag = cx
        .host_shared_state()
        .get_or_init(MigrationChecked::default);
    if flag.0.load(Ordering::Relaxed) {
        return;
    }
    let done = options::get_option(cx, MARKER, Value::Bool(false));
    if done.to_bool() {
        flag.0.store(true, Ordering::Relaxed);
        return;
    }
    crate::secure_custom_fields::boot_full(cx);
    migrate(cx);
    options::update_option(
        cx,
        MARKER,
        s(crate::WprsCfPlugin::VERSION),
        Value::Bool(true),
    );
    flag.0.store(true, Ordering::Relaxed);
}

/// The migration itself (also callable from tests and tooling).
pub fn migrate<C: WprsCfContext + ScfContext>(cx: &mut C) {
    let groups = load_db_field_groups(cx);
    acf_skip_internal_post_sanitization(cx, |cx| {
        for group in &groups {
            migrate_group(cx, group);
        }
    });
    migrate_options(cx);
    migrate_dates(cx, &groups);
    super::storage::invalidate_legacy_field_groups_cache(cx);
    crate::secure_custom_fields::invalidate_boot_probe(cx);
}

fn migrate_group<C: ScfContext>(cx: &mut C, group: &FieldGroup) {
    let existing = acf_get_field_group(cx, &s(&group.key));
    if existing.to_bool() && php::at(&existing, "ID").to_int() > 0 {
        return;
    }
    let location = php::list(group.location.iter().map(|rules| {
        php::list(rules.iter().map(|r| {
            php::assoc([
                ("param", s(r.param.as_str())),
                ("operator", s(r.operator.as_str())),
                ("value", s(&r.value)),
            ])
        }))
    }));
    let settings = php::assoc([
        ("key", s(&group.key)),
        ("title", s(&group.title)),
        ("fields", php::empty_array()),
        ("location", location),
        ("menu_order", Value::Int(i64::from(group.menu_order))),
        ("active", Value::Bool(group.active)),
        ("description", s(&group.description)),
        ("show_in_rest", Value::Int(i64::from(group.show_in_rest))),
    ]);
    let imported = acf_import_field_group(cx, settings);
    let parent = php::at(&imported, "ID").to_int();
    if parent > 0 {
        add_fields(cx, &group.fields, parent);
    }
}

/// Create `fields` under `parent` (a group or a group/repeater field post).
fn add_fields<C: ScfContext>(cx: &mut C, fields: &[FieldDef], parent: i64) {
    for (i, def) in fields.iter().enumerate() {
        let field = field_settings(def, parent, i);
        let saved = acf_update_field(cx, field, &[]);
        let id = php::at(&saved, "ID").to_int();
        if id > 0 && !def.sub_fields.is_empty() {
            add_fields(cx, &def.sub_fields, id);
        }
    }
}

fn return_format(def: &FieldDef) -> &'static str {
    match (def.field_type, def.return_format) {
        (FieldType::Image, ReturnFormat::Url) => "url",
        (FieldType::Image, ReturnFormat::Id) => "id",
        (FieldType::Image, _) => "array",
        (FieldType::Link, ReturnFormat::Url) => "url",
        (FieldType::Link, _) => "array",
        (FieldType::PostObject, ReturnFormat::Object) => "object",
        (FieldType::PostObject, _) => "id",
        (_, ReturnFormat::Label) => "label",
        (_, ReturnFormat::Array | ReturnFormat::Both) => "array",
        _ => "value",
    }
}

/// SCF settings for a 1.x field definition.
fn field_settings(def: &FieldDef, parent: i64, order: usize) -> Value {
    let ty = match def.field_type {
        FieldType::Date => "date_picker",
        FieldType::Color => "color_picker",
        other => other.as_str(),
    };
    let mut f = php::assoc([
        ("key", s(&def.key)),
        ("label", s(&def.label)),
        ("name", s(&def.name)),
        ("type", s(ty)),
        ("instructions", s(&def.instructions)),
        ("required", Value::Int(i64::from(def.required))),
        ("parent", Value::Int(parent)),
        ("menu_order", Value::Int(order as i64)),
    ]);
    let default = def.default_value.clone().map(Value::from_json);
    if let Some(d) = default {
        php::set(&mut f, "default_value", d);
    }
    match def.field_type {
        FieldType::Text
        | FieldType::Textarea
        | FieldType::Number
        | FieldType::Email
        | FieldType::Url => {
            php::set(&mut f, "placeholder", s(&def.placeholder));
        }
        FieldType::Select | FieldType::Checkbox | FieldType::Radio => {
            let mut choices = PhpArray::new();
            for (k, v) in &def.choices {
                choices.insert(php::key(k), s(v));
            }
            php::set(&mut f, "choices", Value::Array(choices));
            php::set(&mut f, "return_format", s(return_format(def)));
        }
        FieldType::Image | FieldType::Link | FieldType::PostObject => {
            php::set(&mut f, "return_format", s(return_format(def)));
        }
        FieldType::Date => {
            // 1.x returned the stored Y-m-d text; keep templates' output.
            php::set(&mut f, "display_format", s("Y-m-d"));
            php::set(&mut f, "return_format", s("Y-m-d"));
        }
        FieldType::Repeater => {
            php::set(&mut f, "layout", s("table"));
        }
        FieldType::Group => {
            php::set(&mut f, "layout", s("block"));
        }
        _ => {}
    }
    f
}

/// `wprs_cf_options_<x>` -> `options_<x>` and `wprs_cf_options__<x>` -> `_options_<x>`.
fn migrate_options<C: ScfContext>(cx: &mut C) {
    let like = format!("{}%", OPTIONS_VALUE_PREFIX.replace('_', "\\_"));
    let sql = format!(
        "SELECT option_name FROM {} WHERE option_name LIKE {} ORDER BY option_name",
        db::table(cx, "options"),
        db::quote(cx, &like)
    );
    let names: Vec<String> = db::rows(cx, &sql)
        .iter()
        .map(|r| db::col(r, "option_name"))
        .collect();
    for old in names {
        let rest = &old[OPTIONS_VALUE_PREFIX.len()..];
        let new = match rest.strip_prefix('_') {
            Some(name) => format!("_options_{name}"),
            None => format!("options_{rest}"),
        };
        if !matches!(options::get_option(cx, &new, Value::Null), Value::Null) {
            continue;
        }
        let value = options::get_option(cx, &old, Value::Null);
        options::update_option(cx, &new, value, Value::Bool(false));
    }
}

/// 1.x date fields stored `Y-m-d`; SCF's date picker stores `Ymd`.
fn migrate_dates<C: ScfContext>(cx: &mut C, groups: &[FieldGroup]) {
    let mut keys = Vec::new();
    fn collect(fields: &[FieldDef], out: &mut Vec<String>) {
        for f in fields {
            if f.field_type == FieldType::Date {
                out.push(f.key.clone());
            }
            collect(&f.sub_fields, out);
        }
    }
    for g in groups {
        collect(&g.fields, &mut keys);
    }
    for key in keys {
        // Every value whose reference row points at this date field.
        let sql = format!(
            "SELECT post_id, meta_key FROM {} WHERE meta_value = {} AND meta_key LIKE '\\_%'",
            db::table(cx, "postmeta"),
            db::quote(cx, &key)
        );
        let refs: Vec<(i64, String)> = db::rows(cx, &sql)
            .iter()
            .map(|r| (db::col_i64(r, "post_id"), db::col(r, "meta_key")))
            .collect();
        for (post_id, ref_key) in refs {
            let name = &ref_key[1..];
            let v = php::str_of(&meta::get_metadata(cx, MetaType::Post, post_id, name, true));
            if let Some(ymd) = ymd(&v) {
                meta::update_metadata(cx, MetaType::Post, post_id, name, s(&ymd), s(""));
            }
        }
        for prefix in ["options"] {
            let sql = format!(
                "SELECT option_name FROM {} WHERE option_value = {} AND option_name LIKE {}",
                db::table(cx, "options"),
                db::quote(cx, &key),
                db::quote(cx, &format!("\\_{prefix}\\_%"))
            );
            let refs: Vec<String> = db::rows(cx, &sql)
                .iter()
                .map(|r| db::col(r, "option_name"))
                .collect();
            for r in refs {
                let name = &r[1..];
                let v = php::str_of(&options::get_option(cx, name, Value::Null));
                if let Some(ymd) = ymd(&v) {
                    options::update_option(cx, name, s(&ymd), Value::Bool(false));
                }
            }
        }
    }
}

/// `2024-05-01` (optionally with a time) -> `20240501`.
fn ymd(v: &str) -> Option<String> {
    let b = v.as_bytes();
    if b.len() >= 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[..4]
            .iter()
            .chain(&b[5..7])
            .chain(&b[8..10])
            .all(u8::is_ascii_digit)
    {
        Some(format!("{}{}{}", &v[..4], &v[5..7], &v[8..10]))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::includes::acf_field_functions::acf_get_fields;
    use crate::includes::api::api_template::{get_field, get_field_object};

    #[test]
    fn migrates_groups_options_and_dates_idempotently() {
        let mut cx = crate::vectors::new_ctx("legacy-upgrade");
        crate::secure_custom_fields::boot(&mut cx);
        let legacy = serde_json::json!([{
            "key": "group_legacy", "title": "Legacy", "active": true, "menu_order": 2,
            "location": [[{"param": "post_type", "operator": "==", "value": "post"}]],
            "fields": [
                {"key": "field_l_text", "name": "l_text", "label": "Text", "type": "text"},
                {"key": "field_l_date", "name": "l_date", "label": "Date", "type": "date"},
                {"key": "field_l_cb", "name": "l_cb", "label": "Cb", "type": "checkbox",
                 "choices": {"a": "A", "b": "B"}},
                {"key": "field_l_rep", "name": "l_rep", "label": "Rep", "type": "repeater",
                 "sub_fields": [{"key": "field_l_rep_t", "name": "t", "label": "T", "type": "text"}]}
            ]
        }]);
        options::update_option(
            &mut cx,
            "wprs_cf_field_groups",
            s(&legacy.to_string()),
            Value::Null,
        );
        for (k, v) in [
            ("l_text", "hello"),
            ("_l_text", "field_l_text"),
            ("l_date", "2024-05-01"),
            ("_l_date", "field_l_date"),
            ("l_cb", "[\"a\",\"b\"]"),
            ("_l_cb", "field_l_cb"),
        ] {
            // 1.x wrote raw strings (host_update_post_meta), not the encoder.
            use wprs_sdk::PluginHost;
            cx.host_db_execute(&format!(
                "INSERT INTO wp_postmeta (post_id, meta_key, meta_value) VALUES (1, '{k}', '{v}')"
            ))
            .unwrap();
        }
        options::update_option(&mut cx, "wprs_cf_options_l_text", s("site"), Value::Null);
        options::update_option(
            &mut cx,
            "wprs_cf_options__l_text",
            s("field_l_text"),
            Value::Null,
        );

        maybe_migrate(&mut cx);
        maybe_migrate(&mut cx);
        migrate(&mut cx);

        let group = acf_get_field_group(&mut cx, &s("group_legacy"));
        assert_eq!(php::at_str(&group, "title"), "Legacy");
        let fields = acf_get_fields(&mut cx, &s("group_legacy"));
        assert_eq!(php::count(&fields), 4);
        let posts = crate::vectors::query(
            &mut cx,
            "SELECT COUNT(*) AS n FROM wp_posts WHERE post_type IN ('acf-field-group','acf-field')",
        );
        assert_eq!(
            posts[0]["n"].as_deref(),
            Some("6"),
            "group + 4 fields + 1 sub field, once"
        );
        assert_eq!(
            php::str_of(&get_field(
                &mut cx,
                &s("l_text"),
                Value::Int(1),
                true,
                false
            )),
            "hello"
        );
        assert_eq!(
            php::str_of(&get_field(
                &mut cx,
                &s("l_date"),
                Value::Int(1),
                false,
                false
            )),
            "20240501"
        );
        let cb = get_field(&mut cx, &s("l_cb"), Value::Int(1), true, false);
        assert_eq!(
            php::values(&cb).iter().map(php::str_of).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(
            php::str_of(&get_field(&mut cx, &s("l_text"), s("option"), true, false)),
            "site"
        );
        let obj = get_field_object(&mut cx, &s("l_text"), s("options"), true, true, false);
        assert_eq!(php::at_str(&obj, "key"), "field_l_text");
        let rep_id = php::at(&php::values(&fields)[3], "ID");
        let sub = crate::includes::acf_field_functions::acf_get_raw_fields(&mut cx, &rep_id);
        assert_eq!(php::at_str(&php::values(&sub)[0], "key"), "field_l_rep_t");
    }
}
