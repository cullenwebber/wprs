//! `wp_mail_smtp` option model: grouped settings stored as a PHP array,
//! `WPMS_*` constant overrides and encrypted secrets.

use crate::crypto::{self, SecretKey};
use crate::mailers::defs::{
    FieldKind, MAILERS, is_valid_cloudflare_account_id, is_valid_mailgun_domain,
    is_valid_ses_region, mailer_def, normalize_group, normalize_slug,
};
use serde_json::{Map, Value as Json, json};
use wprs_php::{Key, PhpArray, Value};
use wprs_sdk::PluginHost;

/// Main settings option (same name as upstream for `wp option get` parity).
pub const OPTION_NAME: &str = "wp_mail_smtp";
/// Installed schema version option.
pub const OPTION_VERSION: &str = "wp_mail_smtp_version";
/// Database schema version for the plugin tables.
pub const DB_VERSION: &str = "1.0.0";

/// One Email Controls switch: `(key, label, description)`.
pub type ControlItem = (&'static str, &'static str, &'static str);
/// A titled group of Email Controls switches.
pub type ControlSection = (&'static str, &'static [ControlItem]);

/// Email control switches grouped by section.
pub const EMAIL_CONTROLS: &[ControlSection] = &[
    (
        "Comments",
        &[
            (
                "dis_comments_awaiting_moderation",
                "Awaiting Moderation",
                "Comment is awaiting moderation. Sent to the site admin and post author if they can edit comments.",
            ),
            (
                "dis_comments_published",
                "Published",
                "Comment has been published. Sent to the post author.",
            ),
        ],
    ),
    (
        "Change of Admin Email",
        &[
            (
                "dis_admin_email_attempt",
                "Site Admin Email Change Attempt",
                "Change of site admin email address was attempted. Sent to the proposed new email address.",
            ),
            (
                "dis_admin_email_changed",
                "Site Admin Email Changed",
                "Site admin email address was changed. Sent to the old site admin email address.",
            ),
        ],
    ),
    (
        "Change of User Email or Password",
        &[
            (
                "dis_user_details_changed",
                "User Password or Email Changed",
                "User changed their password or email address. Sent to the user.",
            ),
            (
                "dis_password_changed_admin",
                "Password Changed (Admin Notice)",
                "A user changed their password. Sent to the site admin.",
            ),
            (
                "dis_password_reset",
                "Password Reset Request",
                "User requested a password reset link. Sent to the user. Disabling locks users out of self-service resets.",
            ),
        ],
    ),
    (
        "Personal Data Requests",
        &[
            (
                "dis_personal_data_user_confirmed",
                "User Confirmed Export / Erasure Request",
                "User clicked a confirmation link in a personal data export or erasure request email. Sent to the site admin.",
            ),
            (
                "dis_personal_data_erased_data",
                "Admin Erased Data",
                "Site admin clicked Erase Personal Data. Sent to the user whose data was erased.",
            ),
        ],
    ),
    (
        "Automatic Updates",
        &[
            (
                "dis_auto_updates_plugin_status",
                "Plugin Status",
                "Completion or failure of a background automatic plugin update. Sent to the site admin.",
            ),
            (
                "dis_auto_updates_theme_status",
                "Theme Status",
                "Completion or failure of a background automatic theme update. Sent to the site admin.",
            ),
            (
                "dis_auto_updates_status",
                "Core Status",
                "Completion or failure of a background automatic core update. Sent to the site admin.",
            ),
        ],
    ),
    (
        "New User",
        &[
            (
                "dis_new_user_created_to_admin",
                "Created (Admin)",
                "A new user was created. Sent to the site admin.",
            ),
            (
                "dis_new_user_created_to_user",
                "Created (User)",
                "A new user was created. Sent to the new user.",
            ),
        ],
    ),
];

/// Non-mailer constants: `(constant, group, key)`.
const GENERAL_CONSTANTS: &[(&str, &str, &str)] = &[
    ("WPMS_MAIL_FROM", "mail", "from_email"),
    ("WPMS_MAIL_FROM_FORCE", "mail", "from_email_force"),
    ("WPMS_MAIL_FROM_NAME", "mail", "from_name"),
    ("WPMS_MAIL_FROM_NAME_FORCE", "mail", "from_name_force"),
    ("WPMS_MAILER", "mail", "mailer"),
    ("WPMS_SET_RETURN_PATH", "mail", "return_path"),
    ("WPMS_DO_NOT_SEND", "general", "do_not_send"),
    ("WPMS_LOGS_ENABLED", "logs", "enabled"),
    ("WPMS_LOGS_LOG_EMAIL_CONTENT", "logs", "log_email_content"),
    ("WPMS_LOGS_RETENTION_PERIOD", "logs", "retention_period"),
    (
        "WPMS_SUMMARY_REPORT_EMAIL_DISABLED",
        "general",
        "summary_report_email_disabled",
    ),
];

/// Boolean settings (normalized from PHP `"1"`, `"on"`, `true`, ...).
const BOOL_KEYS: &[(&str, &str)] = &[
    ("mail", "return_path"),
    ("mail", "from_email_force"),
    ("mail", "from_name_force"),
    ("general", "do_not_send"),
    ("general", "uninstall"),
    ("general", "summary_report_email_disabled"),
    ("logs", "enabled"),
    ("logs", "log_email_content"),
    ("debug_events", "email_debug"),
    ("smart_routing", "enabled"),
    ("smtp", "autotls"),
    ("smtp", "auth"),
];

/// Grouped plugin settings (`wp_mail_smtp[<group>][<key>]`).
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub data: Map<String, Json>,
}

impl Default for Settings {
    fn default() -> Self {
        Self::defaults()
    }
}

/// Truthiness of a JSON setting value with PHP semantics.
pub fn json_truthy(value: &Json) -> bool {
    match value {
        Json::Bool(b) => *b,
        Json::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Json::String(s) => !s.is_empty() && s != "0" && s != "false" && s != "off",
        Json::Array(a) => !a.is_empty(),
        Json::Object(o) => !o.is_empty(),
        Json::Null => false,
    }
}

impl Settings {
    /// Factory defaults.
    pub fn defaults() -> Self {
        let mut data = Map::new();
        data.insert(
            "mail".into(),
            json!({
                "from_email": "",
                "from_name": "",
                "mailer": "mail",
                "return_path": false,
                "from_email_force": false,
                "from_name_force": false,
            }),
        );
        data.insert(
            "general".into(),
            json!({
                "do_not_send": false,
                "uninstall": false,
                "summary_report_email_disabled": false,
            }),
        );
        data.insert(
            "logs".into(),
            json!({
                "enabled": true,
                "log_email_content": false,
                "retention_period": 0,
            }),
        );
        data.insert(
            "debug_events".into(),
            json!({ "email_debug": false, "retention_period": 0 }),
        );
        data.insert("backup_connection".into(), json!({ "mailer": "" }));
        data.insert(
            "smart_routing".into(),
            json!({ "enabled": false, "routes": [] }),
        );
        let mut control = Map::new();
        for (_, items) in EMAIL_CONTROLS {
            for (key, _, _) in *items {
                control.insert((*key).into(), Json::Bool(false));
            }
        }
        data.insert("control".into(), Json::Object(control));
        for mailer in MAILERS {
            if mailer.fields.is_empty() {
                continue;
            }
            let mut group = Map::new();
            for f in mailer.fields {
                let value = match f.kind {
                    FieldKind::Checkbox => Json::Bool(f.default == "1"),
                    FieldKind::Number => f
                        .default
                        .parse::<i64>()
                        .map(Json::from)
                        .unwrap_or(Json::from(0)),
                    _ => Json::String(f.default.into()),
                };
                group.insert(f.key.into(), value);
            }
            data.insert(mailer.slug.into(), Json::Object(group));
        }
        Self { data }
    }

    /// Overlay `other` onto the defaults (unknown groups/keys are kept).
    pub fn from_json(other: &Json) -> Self {
        let mut settings = Self::defaults();
        if let Json::Object(groups) = other {
            for (group, values) in groups {
                let group_name = if group == "sendinblue" {
                    "brevo"
                } else {
                    group.as_str()
                };
                match values {
                    Json::Object(values) => {
                        let target = settings
                            .data
                            .entry(group_name.to_owned())
                            .or_insert_with(|| Json::Object(Map::new()));
                        if let Json::Object(target) = target {
                            for (k, v) in values {
                                target.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    other => {
                        settings.data.insert(group_name.to_owned(), other.clone());
                    }
                }
            }
        }
        settings.normalize();
        settings
    }

    /// Coerce known booleans, legacy group aliases (`sendinblue` -> `brevo`), and the mailer slug.
    pub fn normalize(&mut self) {
        if let Some(legacy) = self.data.remove("sendinblue")
            && let Json::Object(legacy_map) = legacy
        {
            let target = self
                .data
                .entry("brevo".to_owned())
                .or_insert_with(|| Json::Object(Map::new()));
            if !target.is_object() {
                *target = Json::Object(Map::new());
            }
            if let Json::Object(target_map) = target {
                for (k, v) in legacy_map {
                    let target_empty = target_map
                        .get(&k)
                        .is_none_or(|existing| existing.as_str() == Some(""));
                    if target_empty || v.as_str() != Some("") {
                        target_map.insert(k, v);
                    }
                }
            }
        }
        for (group, key) in BOOL_KEYS {
            if let Some(v) = self.get(group, key) {
                let b = json_truthy(v);
                self.set(group, key, Json::Bool(b));
            }
        }
        for (_, items) in EMAIL_CONTROLS {
            for (key, _, _) in *items {
                let b = self.get("control", key).is_some_and(json_truthy);
                self.set("control", key, Json::Bool(b));
            }
        }
        let mailer = normalize_slug(&self.str("mail", "mailer")).to_owned();
        let mailer = if mailer_def(&mailer).is_some() {
            mailer
        } else {
            "mail".to_owned()
        };
        self.set("mail", "mailer", Json::String(mailer));
        let backup = self.str("backup_connection", "mailer");
        if !backup.is_empty() {
            let backup = normalize_slug(&backup).to_owned();
            self.set("backup_connection", "mailer", Json::String(backup));
        }
    }

    pub fn get(&self, group: &str, key: &str) -> Option<&Json> {
        self.data.get(group).and_then(|g| g.get(key))
    }

    /// String value (numbers and booleans stringified PHP-style).
    pub fn str(&self, group: &str, key: &str) -> String {
        match self.get(group, key) {
            Some(Json::String(s)) => s.clone(),
            Some(Json::Number(n)) => n.to_string(),
            Some(Json::Bool(true)) => "1".into(),
            _ => String::new(),
        }
    }

    pub fn bool(&self, group: &str, key: &str) -> bool {
        self.get(group, key).is_some_and(json_truthy)
    }

    pub fn int(&self, group: &str, key: &str) -> i64 {
        match self.get(group, key) {
            Some(Json::Number(n)) => n
                .as_i64()
                .or_else(|| n.as_f64().map(|f| f as i64))
                .unwrap_or(0),
            Some(Json::String(s)) => s.trim().parse().unwrap_or(0),
            Some(Json::Bool(b)) => i64::from(*b),
            _ => 0,
        }
    }

    pub fn set(&mut self, group: &str, key: &str, value: Json) {
        let group = normalize_group(group);
        let entry = self
            .data
            .entry(group.to_owned())
            .or_insert_with(|| Json::Object(Map::new()));
        if !entry.is_object() {
            *entry = Json::Object(Map::new());
        }
        if let Json::Object(map) = entry {
            map.insert(key.to_owned(), value);
        }
    }

    /// Primary mailer slug.
    pub fn mailer(&self) -> String {
        normalize_slug(&self.str("mail", "mailer")).to_owned()
    }

    pub fn to_json(&self) -> Json {
        Json::Object(self.data.clone())
    }

    /// Copy with every secret field blanked and replaced by `"<key>_set": bool`
    /// (safe for REST responses and settings export).
    pub fn redacted(&self) -> Json {
        let mut copy = self.clone();
        copy.normalize();
        for mailer in MAILERS {
            for f in mailer.fields.iter().filter(|f| f.secret) {
                let present = !copy.str(mailer.slug, f.key).is_empty();
                copy.set(mailer.slug, f.key, Json::String(String::new()));
                copy.set(mailer.slug, &format!("{}_set", f.key), Json::Bool(present));
            }
        }
        copy.to_json()
    }
}

/// JSON to a PHP value for option storage.
pub fn json_to_php(value: &Json) -> Value {
    Value::from_json(value.clone())
}

/// PHP value to JSON (lists become arrays, other arrays objects).
pub fn php_to_json(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Int(n) => Json::from(*n),
        Value::Float(f) => serde_json::Number::from_f64(*f)
            .map(Json::Number)
            .unwrap_or(Json::Null),
        Value::String(s) => Json::String(String::from_utf8_lossy(s).into_owned()),
        Value::Array(arr) => {
            let is_list = arr
                .iter()
                .enumerate()
                .all(|(i, (k, _))| matches!(k, Key::Int(n) if *n == i as i64));
            if is_list {
                Json::Array(arr.iter().map(|(_, v)| php_to_json(v)).collect())
            } else {
                let mut map = Map::new();
                for (k, v) in arr.iter() {
                    let key = match k {
                        Key::Int(n) => n.to_string(),
                        Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                    };
                    map.insert(key, php_to_json(v));
                }
                Json::Object(map)
            }
        }
        Value::Object { properties, .. } => php_to_json(&Value::Array(properties.clone())),
    }
}

/// Stored settings without constant overrides (secrets still encrypted).
pub fn load_stored<C: PluginHost>(cx: &mut C) -> Settings {
    match wprs_options::get(cx, OPTION_NAME, None) {
        Ok(Value::Array(arr)) => Settings::from_json(&php_to_json(&Value::Array(arr))),
        Ok(Value::String(s)) => serde_json::from_slice::<Json>(&s)
            .map(|j| Settings::from_json(&j))
            .unwrap_or_default(),
        _ => Settings::defaults(),
    }
}

/// True when `WPMS_ON` enables constant overrides.
pub fn constants_enabled<C: PluginHost>(cx: &mut C) -> bool {
    cx.host_constant("WPMS_ON")
        .is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"))
}

/// The `WPMS_*` constant controlling `group.key`, if any.
pub fn constant_name(group: &str, key: &str) -> Option<&'static str> {
    if let Some((c, _, _)) = GENERAL_CONSTANTS
        .iter()
        .find(|(_, g, k)| *g == group && *k == key)
    {
        return Some(c);
    }
    let def = mailer_def(group)?;
    def.fields.iter().find(|f| f.key == key)?.constant
}

/// True when `group.key` is currently pinned by a defined constant.
pub fn is_constant_defined<C: PluginHost>(cx: &mut C, group: &str, key: &str) -> bool {
    if !constants_enabled(cx) {
        return false;
    }
    constant_name(group, key).is_some_and(|c| cx.host_constant(c).is_some())
}

fn constant_json(group: &str, key: &str, raw: &str) -> Json {
    if BOOL_KEYS.contains(&(group, key)) {
        return Json::Bool(json_truthy(&Json::String(raw.to_owned())));
    }
    if (group, key) == ("smtp", "encryption") {
        // WPMS_SSL: '' | 'ssl' | 'tls'.
        let v = raw.trim().to_ascii_lowercase();
        return Json::String(if v.is_empty() { "none".into() } else { v });
    }
    if (group, key) == ("logs", "retention_period") || (group, key) == ("smtp", "port") {
        return Json::from(raw.trim().parse::<i64>().unwrap_or(0));
    }
    Json::String(raw.to_owned())
}

/// Effective settings: stored values with `WPMS_*` constants applied.
pub fn load<C: PluginHost>(cx: &mut C) -> Settings {
    let mut settings = load_stored(cx);
    if !constants_enabled(cx) {
        return settings;
    }
    for (constant, group, key) in GENERAL_CONSTANTS {
        if let Some(raw) = cx.host_constant(constant) {
            settings.set(group, key, constant_json(group, key, &raw));
        }
    }
    for mailer in MAILERS {
        for f in mailer.fields {
            if let Some(constant) = f.constant
                && let Some(raw) = cx.host_constant(constant)
            {
                settings.set(mailer.slug, f.key, constant_json(mailer.slug, f.key, &raw));
            }
        }
    }
    settings.normalize();
    settings
}

/// Validate endpoint-interpolated mailer fields (`amazonses.region`,
/// `mailgun.domain`, and `cloudflare.account_id`) on REST, import, and admin save.
pub fn validate_mailer_endpoints(settings: &Settings) -> Result<(), String> {
    validate_ses_and_mailgun(settings)?;
    let account_id = settings.str("cloudflare", "account_id");
    let account_id = account_id.trim();
    if !account_id.is_empty() && !is_valid_cloudflare_account_id(account_id) {
        return Err("Cloudflare Email Account ID contains invalid characters.".into());
    }
    Ok(())
}

/// Validate `amazonses.region` and `mailgun.domain` before persisting settings.
fn validate_ses_and_mailgun(settings: &Settings) -> Result<(), String> {
    let ses_region = settings.str("amazonses", "region");
    if !ses_region.is_empty() && !is_valid_ses_region(&ses_region) {
        return Err(
            "Amazon SES Region must be a valid AWS region identifier (e.g. us-east-1).".into(),
        );
    }
    let mg_domain = settings.str("mailgun", "domain");
    if !mg_domain.is_empty() && !is_valid_mailgun_domain(&mg_domain) {
        return Err("Mailgun Domain Name must be a valid DNS hostname.".into());
    }
    Ok(())
}

/// A decrypted secret field (`smtp.pass`, `sendgrid.api_key`, ...).
pub fn secret<C: PluginHost>(cx: &mut C, settings: &Settings, group: &str, key: &str) -> String {
    let group = normalize_group(group);
    let stored = settings.str(group, key);
    if stored.is_empty() || !crypto::is_encrypted(&stored) {
        return stored;
    }
    let Ok(key) = SecretKey::for_site_existing(cx) else {
        return String::new();
    };
    crypto::decrypt(&key, &stored).unwrap_or_default()
}

/// Encrypt any plaintext secret fields in place.
pub fn encrypt_secrets<C: PluginHost>(cx: &mut C, settings: &mut Settings) -> Result<(), String> {
    settings.normalize();
    let has_plaintext = MAILERS.iter().any(|mailer| {
        mailer.fields.iter().filter(|f| f.secret).any(|f| {
            let value = settings.str(mailer.slug, f.key);
            !value.is_empty() && !crypto::is_encrypted(&value)
        })
    });
    if !has_plaintext {
        return Ok(());
    }
    let key = SecretKey::for_site(cx)?;
    for mailer in MAILERS {
        for f in mailer.fields.iter().filter(|f| f.secret) {
            let value = settings.str(mailer.slug, f.key);
            if !value.is_empty() && !crypto::is_encrypted(&value) {
                let sealed = crypto::encrypt(&key, &value)?;
                settings.set(mailer.slug, f.key, Json::String(sealed));
            }
        }
    }
    Ok(())
}

/// Persist settings (secrets encrypted) into `wp_options`.
pub fn save<C: PluginHost>(cx: &mut C, settings: &Settings) -> Result<(), String> {
    let mut copy = settings.clone();
    copy.normalize();
    validate_ses_and_mailgun(&copy)?;
    encrypt_secrets(cx, &mut copy)?;
    wprs_options::update(
        cx,
        OPTION_NAME,
        json_to_php(&copy.to_json()),
        &Value::Bool(false),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Stored array as a PHP value (for `wp option get wp_mail_smtp` style output).
pub fn stored_php<C: PluginHost>(cx: &mut C) -> Value {
    wprs_options::get(cx, OPTION_NAME, Some(Value::Array(PhpArray::new())))
        .unwrap_or(Value::Array(PhpArray::new()))
}

/// True when every required field of `slug` has a value.
pub fn mailer_configured<C: PluginHost>(cx: &mut C, settings: &Settings, slug: &str) -> bool {
    let Some(def) = mailer_def(slug) else {
        return false;
    };
    for f in def.fields.iter().filter(|f| f.required) {
        let value = if f.secret {
            secret(cx, settings, def.slug, f.key)
        } else {
            settings.str(def.slug, f.key)
        };
        if value.trim().is_empty() {
            return false;
        }
    }
    !(def.oauth && settings.str(def.slug, "refresh_token").is_empty())
}
