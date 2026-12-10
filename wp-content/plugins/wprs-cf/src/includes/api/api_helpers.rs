//! includes/api/api-helpers.php (the parts the core paths use; the rest is
//! listed in docs/scf-parity.md).

use crate::wp::php::{self, Key, PhpArray, Value, s};
use crate::wp::{ScfContext, options, state};

/// The `acf()` instance's `$settings` and `$data` arrays.
#[derive(Debug, Default)]
pub struct AcfInstance {
    pub settings: PhpArray,
    pub data: PhpArray,
}

fn instance<C: ScfContext>(cx: &mut C) -> &mut AcfInstance {
    state::get::<C, AcfInstance>(cx)
}

/// `ACF::has_setting()`.
pub fn acf_has_setting<C: ScfContext>(cx: &mut C, name: &str) -> bool {
    instance(cx).settings.get_bytes(name.as_bytes()).is_some()
}

/// `acf_raw_setting()` / `ACF::get_setting()`.
pub fn acf_raw_setting<C: ScfContext>(cx: &mut C, name: &str) -> Value {
    instance(cx)
        .settings
        .get_bytes(name.as_bytes())
        .cloned()
        .unwrap_or(Value::Null)
}

/// `acf_validate_setting()`.
pub fn acf_validate_setting<C: ScfContext>(cx: &mut C, name: &str) -> String {
    php::str_of(&wprs_hooks::apply_filters(
        cx,
        "acf/validate_setting",
        s(name),
        &[],
    ))
}

/// `acf_get_allowed_db_settings()`: name => (sanitizer, autoload).
fn allowed_db_settings<C: ScfContext>(cx: &mut C) -> Value {
    let bool_setting = || {
        php::assoc([
            ("sanitize_callback", s("wp_validate_boolean")),
            ("autoload", Value::Bool(true)),
        ])
    };
    let mut db = PhpArray::new();
    for name in [
        "enable_post_types",
        "remove_wp_meta_box",
        "enable_options_pages_ui",
        "enable_shortcode",
        "rest_api_enabled",
    ] {
        db.insert(php::key(name), bool_setting());
    }
    db.insert(
        php::key("rest_api_format"),
        php::assoc([
            ("sanitize_callback", s("acf_sanitize_rest_api_format")),
            ("autoload", Value::Bool(true)),
        ]),
    );
    for name in [
        "preload_blocks",
        "enable_datastore",
        "enable_abilities",
        "enable_schema",
    ] {
        db.insert(php::key(name), bool_setting());
    }
    for name in ["google_api_key", "google_api_client"] {
        db.insert(
            php::key(name),
            php::assoc([
                ("sanitize_callback", s("sanitize_text_field")),
                ("autoload", Value::Bool(true)),
            ]),
        );
    }
    wprs_hooks::apply_filters(
        cx,
        "acf/settings/allowed_db_settings",
        Value::Array(db),
        &[],
    )
}

/// `acf_is_setting_set_in_code()`.
pub fn acf_is_setting_set_in_code<C: ScfContext>(cx: &mut C, name: &str) -> bool {
    let name = acf_validate_setting(cx, name);
    let set_in_code = acf_get_data(cx, "settings_set_in_code");
    !php::empty_at(&set_in_code, &name) && php::key_exists(&allowed_db_settings(cx), &name)
}

/// `acf_get_setting( $name, $value )`.
pub fn acf_get_setting<C: ScfContext>(cx: &mut C, name: &str, default: Value) -> Value {
    let name = acf_validate_setting(cx, name);
    let mut value = default;
    if acf_has_setting(cx, &name) {
        value = acf_raw_setting(cx, &name);
    }
    let allowed = allowed_db_settings(cx);
    if php::key_exists(&allowed, &name) && !acf_is_setting_set_in_code(cx, &name) {
        value = options::get_option(cx, &format!("acf_{name}"), value);
        let sanitizer = php::at_str(&php::at(&allowed, &name), "sanitize_callback");
        if !matches!(value, Value::Null) && sanitizer == "wp_validate_boolean" {
            value = Value::Bool(wprs_php::wp_validate_boolean(&value));
        }
    }
    wprs_hooks::apply_filters(cx, &format!("acf/settings/{name}"), value, &[])
}

/// `acf_update_setting( $name, $value )` (the in-code path; DB saving is the
/// settings-page lane's).
pub fn acf_update_setting<C: ScfContext>(cx: &mut C, name: &str, value: Value) -> Value {
    let name = acf_validate_setting(cx, name);
    let mut set_in_code = php::to_array(acf_get_data(cx, "settings_set_in_code"));
    if set_in_code
        .get_bytes(name.as_bytes())
        .is_none_or(|v| !v.to_bool())
    {
        set_in_code.insert(php::key(&name), Value::Bool(true));
        acf_set_data(cx, "settings_set_in_code", Value::Array(set_in_code));
    }
    instance(cx).settings.insert(php::key(&name), value);
    Value::Bool(true)
}

/// `acf_append_setting( $name, $value )`.
pub fn acf_append_setting<C: ScfContext>(cx: &mut C, name: &str, value: Value) {
    let settings = &mut instance(cx).settings;
    let mut current = settings
        .get_bytes(name.as_bytes())
        .cloned()
        .unwrap_or(Value::Null);
    if !php::is_array(&current) {
        current = php::empty_array();
    }
    php::push_value(&mut current, value);
    settings.insert(php::key(name), current);
}

/// `acf_get_data( $name )`.
pub fn acf_get_data<C: ScfContext>(cx: &mut C, name: &str) -> Value {
    instance(cx)
        .data
        .get_bytes(name.as_bytes())
        .cloned()
        .unwrap_or(Value::Null)
}

/// `acf_set_data( $name, $value )`.
pub fn acf_set_data<C: ScfContext>(cx: &mut C, name: &str, value: Value) {
    instance(cx).data.insert(php::key(name), value);
}

/// `acf_append_data( $name, $data )`: array_merge onto the existing array.
pub fn acf_append_data<C: ScfContext>(cx: &mut C, name: &str, data: Value) {
    let prev = acf_get_data(cx, name);
    let merged = php::array_merge(&php::to_array(prev), &php::to_array(data));
    acf_set_data(cx, name, Value::Array(merged));
}

/// `acf_parse_type( $v )`.
pub fn acf_parse_type(v: Value) -> Value {
    if let Value::String(bytes) = &v {
        let t = php::trim(bytes);
        let as_value = Value::String(t.clone());
        if php::is_numeric(&as_value) && php::is_int_string(&t) {
            return Value::Int(as_value.to_int());
        }
        return as_value;
    }
    v
}

/// `acf_parse_types( $array )`.
pub fn acf_parse_types(array: &Value) -> Value {
    php::array_map(array, |v| acf_parse_type(v.clone()))
}

/// `acf_extract_var( &$array, $key, $default )`.
pub fn acf_extract_var(array: &mut Value, key: &str, default: Value) -> Value {
    if php::is_array(array) && php::key_exists(array, key) {
        return php::unset(array, key).unwrap_or(Value::Null);
    }
    default
}

/// `acf_extract_vars( &$array, $keys )`.
pub fn acf_extract_vars(array: &mut Value, keys: &[&str]) -> Value {
    let mut r = PhpArray::new();
    for k in keys {
        r.insert(php::key(k), acf_extract_var(array, k, Value::Null));
    }
    Value::Array(r)
}

/// `acf_get_sub_array( $array, $keys )`.
pub fn acf_get_sub_array(array: &Value, keys: &[String]) -> Value {
    let mut r = PhpArray::new();
    for k in keys {
        r.insert(php::key(k), php::at(array, k));
    }
    Value::Array(r)
}

/// `acf_idify( $str )`.
pub fn acf_idify(text: &str) -> String {
    text.to_lowercase()
        .replace("][", "-")
        .replace('[', "-")
        .replace(']', "")
}

/// `acf_maybe_get( $array, $key, $default )`.
pub fn acf_maybe_get(array: &Value, key: &str, default: Value) -> Value {
    if php::isset(array, key) {
        php::at(array, key)
    } else {
        default
    }
}

/// `acf_is_empty( $var )`.
pub fn acf_is_empty(v: &Value) -> bool {
    !v.to_bool() && !php::is_numeric(v)
}

/// `acf_get_array( $var, $delimiter )`.
pub fn acf_get_array(v: &Value, delimiter: &str) -> Value {
    if php::is_array(v) {
        return v.clone();
    }
    if acf_is_empty(v) {
        return php::empty_array();
    }
    if let (Value::String(b), false) = (v, delimiter.is_empty()) {
        let text = String::from_utf8_lossy(b);
        return php::list(text.split(delimiter).map(s));
    }
    Value::Array(php::to_array(v.clone()))
}

/// `acf_get_numeric( $value )`.
pub fn acf_get_numeric(value: &Value) -> Value {
    let is_array = php::is_array(value);
    let mut numbers = Vec::new();
    for v in php::to_array(value.clone()).iter().map(|(_, v)| v) {
        if php::is_numeric(v) {
            numbers.push(Value::Int(v.to_int()));
        }
    }
    if numbers.is_empty() {
        return Value::Bool(false);
    }
    if !is_array {
        return numbers.swap_remove(0);
    }
    php::list(numbers)
}

/// `acf_numval( $value )`.
pub fn acf_numval(value: &Value) -> Value {
    let i = value.to_int();
    let f = value.to_float();
    if (i as f64) == f {
        Value::Int(i)
    } else {
        Value::Float(f)
    }
}

/// `scf_numeric_to_int( $value )`.
pub fn scf_numeric_to_int(value: &Value) -> i64 {
    if let Value::Float(f) = value
        && (f.is_nan() || *f < i64::MIN as f64 || *f >= i64::MAX as f64)
    {
        return 0;
    }
    value.to_int()
}

/// `acf_current_user_can_admin()`.
pub fn acf_current_user_can_admin<C: ScfContext>(cx: &mut C) -> bool {
    let show = acf_get_setting(cx, "show_admin", Value::Null).to_bool();
    let cap = php::str_of(&acf_get_setting(cx, "capability", Value::Null));
    show && cx.host_current_user_can(&cap)
}

/// `acf_translate( $string )`.
pub fn acf_translate<C: ScfContext>(cx: &mut C, text: Value) -> Value {
    let l10n = acf_get_setting(cx, "l10n", Value::Null).to_bool();
    let domain = acf_get_setting(cx, "l10n_textdomain", Value::Null);
    if !l10n || !domain.to_bool() {
        return text;
    }
    if php::is_array(&text) {
        return php::array_map(&text, |v| v.clone());
    }
    // __() with a plugin text domain: translations are deferred to the i18n
    // lane, so the msgid is returned as an untranslated __() call returns it.
    text
}

/// `acf_get_valid_post_id( $post_id )`.
pub fn acf_get_valid_post_id<C: ScfContext>(cx: &mut C, post_id: Value) -> Value {
    let preload = wprs_hooks::apply_filters(
        cx,
        "acf/pre_load_post_id",
        Value::Null,
        std::slice::from_ref(&post_id),
    );
    if !matches!(preload, Value::Null) {
        return preload;
    }
    let original = post_id.clone();
    let mut post_id = post_id;
    if !post_id.to_bool() {
        // (int) get_the_ID(), then get_queried_object().
        let current = cx.host_current_post_id().unwrap_or(0);
        post_id = if current != 0 {
            Value::Int(current)
        } else {
            cx.host_get_queried_object()
        };
    }
    if let Value::Object { properties, .. } = &post_id {
        let o = Value::Array(properties.clone());
        post_id = if php::isset(&o, "post_type") && php::isset(&o, "ID") {
            php::at(&o, "ID")
        } else if php::isset(&o, "roles") && php::isset(&o, "ID") {
            s(&format!("user_{}", php::at_str(&o, "ID")))
        } else if php::isset(&o, "taxonomy") && php::isset(&o, "term_id") {
            s(&format!("term_{}", php::at_str(&o, "term_id")))
        } else if php::isset(&o, "comment_ID") {
            s(&format!("comment_{}", php::at_str(&o, "comment_ID")))
        } else {
            Value::Int(0)
        };
    }
    if matches!(&post_id, Value::String(b) if b == b"option") {
        post_id = s("options");
    }
    if post_id.loose_eq(&s("options")) {
        let dl = acf_get_setting(cx, "default_language", Value::Null);
        let cl = acf_get_setting(cx, "current_language", Value::Null);
        if cl.to_bool() && !php::identical(&cl, &dl) {
            post_id = s(&format!("{}_{}", php::str_of(&post_id), php::str_of(&cl)));
        }
    }
    wprs_hooks::apply_filters(cx, "acf/validate_post_id", post_id, &[original])
}

/// `acf_json_encode( $json )`: `json_encode( $json, JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE )`.
pub fn acf_json_encode(json: &Value) -> String {
    // JSON_PRETTY_PRINT (128) | JSON_UNESCAPED_UNICODE (256)
    wprs_php::functions_php::wp_json_encode(json, 128 | 256, 512)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// `acf_idval( $value )`: extract integer ID from an int, numeric string, array, or object.
pub fn acf_idval(value: &Value) -> i64 {
    match value {
        Value::Int(n) => *n,
        Value::Float(f) => *f as i64,
        Value::String(_) => value.to_int(),
        Value::Array(_) => php::get(value, "ID")
            .or_else(|| php::get(value, "id"))
            .or_else(|| php::get(value, "term_id"))
            .map(Value::to_int)
            .unwrap_or(0),
        Value::Object { properties, .. } => properties
            .get_bytes(b"ID")
            .or_else(|| properties.get_bytes(b"id"))
            .or_else(|| properties.get_bytes(b"term_id"))
            .map(Value::to_int)
            .unwrap_or(0),
        _ => 0,
    }
}

/// `acf_maybe_idval( $value )`: return int ID if numeric/object, else original value (e.g. archive URL).
pub fn acf_maybe_idval(value: &Value) -> Value {
    if php::is_numeric(value) || php::is_array(value) || matches!(value, Value::Object { .. }) {
        Value::Int(acf_idval(value))
    } else {
        value.clone()
    }
}

/// `acf_is_sequential_array( $array )`.
pub fn acf_is_sequential_array(value: &Value) -> bool {
    let Value::Array(arr) = value else {
        return false;
    };
    arr.iter()
        .enumerate()
        .all(|(i, (k, _))| *k == Key::Int(i as i64))
}

/// Parse common SCF date/time formats into a Unix timestamp (UTC/local wall clock).
fn parse_acf_timestamp(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Pure digits: 8 chars = YYYYMMDD; otherwise Unix timestamp.
    if s.bytes().all(|b| b.is_ascii_digit()) {
        if s.len() == 8 {
            let y: i64 = s[0..4].parse().ok()?;
            let m: i64 = s[4..6].parse().ok()?;
            let d: i64 = s[6..8].parse().ok()?;
            return Some(civil_to_unix(y, m, d, 0, 0, 0));
        }
        return s.parse::<i64>().ok();
    }
    // YYYY-MM-DD HH:MM:SS or YYYY-MM-DD
    if s.len() >= 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-' {
        let y: i64 = s[0..4].parse().ok()?;
        let m: i64 = s[5..7].parse().ok()?;
        let d: i64 = s[8..10].parse().ok()?;
        let (hh, mm, ss) = if s.len() >= 19 {
            (
                s[11..13].parse().unwrap_or(0),
                s[14..16].parse().unwrap_or(0),
                s[17..19].parse().unwrap_or(0),
            )
        } else {
            (0, 0, 0)
        };
        return Some(civil_to_unix(y, m, d, hh, mm, ss));
    }
    // HH:MM:SS or HH:MM (time_picker)
    let mut parts = s.split(':');
    if let (Some(h), Some(m)) = (parts.next(), parts.next())
        && let (Ok(hh), Ok(mm)) = (h.parse::<i64>(), m.parse::<i64>())
    {
        let ss = parts
            .next()
            .and_then(|x| x.parse::<i64>().ok())
            .unwrap_or(0);
        return Some(civil_to_unix(1970, 1, 1, hh, mm, ss));
    }
    None
}

fn civil_to_unix(y: i64, m: i64, d: i64, hh: i64, mm: i64, ss: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    days * 86400 + hh * 3600 + mm * 60 + ss
}

/// `acf_format_date( $value, $format )`.
pub fn acf_format_date<C: ScfContext>(cx: &mut C, value: &Value, format: &str) -> Value {
    if !value.to_bool() || (!php::is_string(value) && !matches!(value, Value::Int(_))) {
        return value.clone();
    }
    let raw = php::str_of(value);
    let Some(ts) = parse_acf_timestamp(&raw) else {
        return value.clone();
    };
    let site_zone =
        wprs_formatting::time::SiteZone::from_wp_options("", 0.0).expect("UTC offset zone");
    wprs_formatting::time::date_i18n(
        cx,
        format.as_bytes(),
        &Value::Int(ts),
        true,
        site_zone,
        0.0,
        || ts,
    )
}

/// `wp_get_attachment_url( $attachment_id )` helper for media fields.
pub fn wp_get_attachment_url<C: ScfContext>(cx: &mut C, attachment_id: i64) -> Value {
    if attachment_id <= 0 {
        return Value::Bool(false);
    }
    if let Some(info) = cx.host_attachment_info(attachment_id)
        && !info.url.is_empty()
    {
        return s(&info.url);
    }
    let file = php::str_of(&crate::wp::meta::get_metadata(
        cx,
        crate::wp::meta::MetaType::Post,
        attachment_id,
        "_wp_attached_file",
        true,
    ));
    if !file.is_empty() {
        let base = cx.host_site_url();
        return s(&format!(
            "{}/wp-content/uploads/{}",
            base.trim_end_matches('/'),
            file.trim_start_matches('/')
        ));
    }
    if let Some(p) = crate::wp::post::get_post(cx, attachment_id)
        && p.post_type == "attachment"
        && !p.guid.is_empty()
    {
        return s(&p.guid);
    }
    Value::Bool(false)
}

/// `acf_get_attachment( $attachment )`.
pub fn acf_get_attachment<C: ScfContext>(cx: &mut C, attachment_id: i64) -> Value {
    let Some(p) = crate::wp::post::get_post(cx, attachment_id) else {
        return Value::Bool(false);
    };
    if p.post_type != "attachment" {
        return Value::Bool(false);
    }
    let url = php::str_of(&wp_get_attachment_url(cx, attachment_id));
    let alt = php::str_of(&crate::wp::meta::get_metadata(
        cx,
        crate::wp::meta::MetaType::Post,
        attachment_id,
        "_wp_attachment_image_alt",
        true,
    ));
    let filename = url.rsplit('/').next().unwrap_or("").to_string();
    let mut mime_parts = p.post_mime_type.splitn(2, '/');
    let mtype = mime_parts.next().unwrap_or("").to_string();
    let msub = mime_parts.next().unwrap_or("").to_string();
    let mut out = php::assoc([
        ("ID", Value::Int(p.id)),
        ("id", Value::Int(p.id)),
        ("title", s(&p.post_title)),
        ("filename", s(&filename)),
        ("filesize", Value::Int(0)),
        ("url", s(&url)),
        (
            "link",
            s(&format!(
                "{}/?attachment_id={}",
                cx.host_site_url().trim_end_matches('/'),
                p.id
            )),
        ),
        ("alt", s(&alt)),
        ("author", s(&p.post_author.to_string())),
        ("description", s(&p.post_content)),
        ("caption", s(&p.post_excerpt)),
        ("name", s(&p.post_name)),
        ("status", s(&p.post_status)),
        ("uploaded_to", Value::Int(p.post_parent)),
        ("date", s(&p.post_date)),
        ("modified", s(&p.post_modified)),
        ("menu_order", Value::Int(p.menu_order)),
        ("mime_type", s(&p.post_mime_type)),
        ("type", s(&mtype)),
        ("subtype", s(&msub)),
        ("icon", s("")),
    ]);
    if mtype == "image" {
        let meta = crate::wp::meta::get_metadata(
            cx,
            crate::wp::meta::MetaType::Post,
            attachment_id,
            "_wp_attachment_metadata",
            true,
        );
        php::set(
            &mut out,
            "width",
            Value::Int(php::at(&meta, "width").to_int()),
        );
        php::set(
            &mut out,
            "height",
            Value::Int(php::at(&meta, "height").to_int()),
        );
        php::set(&mut out, "sizes", php::empty_array());
    }
    wprs_hooks::apply_filters(cx, "acf/load_attachment", out, &[Value::Int(attachment_id)])
}

/// Key helper for callers holding a `&str`.
pub fn k(name: &str) -> Key {
    php::key(name)
}
