//! WordPress Error Protection & Recovery Mode API:
//! - `wp-includes/error-protection.php`
//! - `wp-includes/class-wp-paused-extensions-storage.php`
//! - `wp-includes/class-wp-recovery-mode-key-service.php`
//! - `wp-includes/class-wp-recovery-mode-cookie-service.php`
//! - `wp-includes/class-wp-recovery-mode-link-service.php`
//! - `wp-includes/class-wp-recovery-mode-email-service.php`
//! - `wp-includes/class-wp-recovery-mode.php`
//! - `wp-includes/class-wp-fatal-error-handler.php`

use crate::cookie::AuthContext;
use crate::fast_hash::{wp_fast_hash, wp_verify_fast_hash};
use base64::Engine as _;
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_options::OptionsWriteContext;
use wprs_php::{Key, PhpArray, Value};

pub const DAY_IN_SECONDS: i64 = 86_400;
pub const WEEK_IN_SECONDS: i64 = 7 * DAY_IN_SECONDS;
pub const YEAR_IN_SECONDS: i64 = 365 * DAY_IN_SECONDS;

pub const LOGIN_ACTION_ENTER: &str = "enter_recovery_mode";
pub const LOGIN_ACTION_ENTERED: &str = "entered_recovery_mode";
pub const EXIT_ACTION: &str = "exit_recovery_mode";
pub const RATE_LIMIT_OPTION: &str = "recovery_mode_email_last_sent";

/// PHP error constants used by `WP_Fatal_Error_Handler` and
/// `wp_get_extension_error_description()`.
pub const E_ERROR: i64 = 1;
pub const E_WARNING: i64 = 2;
pub const E_PARSE: i64 = 4;
pub const E_NOTICE: i64 = 8;
pub const E_CORE_ERROR: i64 = 16;
pub const E_CORE_WARNING: i64 = 32;
pub const E_COMPILE_ERROR: i64 = 64;
pub const E_COMPILE_WARNING: i64 = 128;
pub const E_USER_ERROR: i64 = 256;
pub const E_USER_WARNING: i64 = 512;
pub const E_USER_NOTICE: i64 = 1024;
pub const E_RECOVERABLE_ERROR: i64 = 4096;
pub const E_DEPRECATED: i64 = 8192;
pub const E_USER_DEPRECATED: i64 = 16384;

/// Context required by the Recovery Mode and Error Protection APIs.
pub trait RecoveryContext: OptionsWriteContext + HookContext + AuthContext {
    fn recovery_constant_bool(&self, name: &str) -> Option<bool>;
    fn recovery_constant_str(&self, name: &str) -> Option<String>;
    fn recovery_login_url(&mut self) -> String;
    fn recovery_home_url(&mut self, path: &str) -> String;
    fn recovery_plugin_dir(&self) -> String;
    fn recovery_theme_dirs(&self) -> Vec<String>;
    fn recovery_active_theme(&mut self) -> (String, String);
    fn recovery_theme_name(&mut self, slug: &str) -> Option<String>;
}

/// A PHP `error_get_last()` record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpErrorInfo {
    pub err_type: i64,
    pub message: String,
    pub file: String,
    pub line: i64,
}

impl PhpErrorInfo {
    pub fn to_php_array(&self) -> PhpArray {
        let mut a = PhpArray::new();
        a.insert(k("type"), Value::Int(self.err_type));
        a.insert(k("message"), sv(&self.message));
        a.insert(k("file"), sv(&self.file));
        a.insert(k("line"), Value::Int(self.line));
        a
    }
}

/// Extension descriptor returned by `WP_Recovery_Mode::get_extension_for_error()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionInfo {
    pub kind: String,
    pub slug: String,
}

/// Structured error equivalent to `WP_Error( $code, $message )`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryError {
    pub code: String,
    pub message: String,
}

impl RecoveryError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// Recorded `setcookie()` call from `WP_Recovery_Mode_Cookie_Service`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookieOp {
    pub value: String,
    pub expire: i64,
    pub cleared: bool,
}

/// Output of `WP_Recovery_Mode_Email_Service::send_recovery_mode_email()`.
#[derive(Clone, Debug, PartialEq)]
pub struct RecoveryEmailPayload {
    pub to: String,
    pub subject: String,
    pub message: String,
    pub url: String,
    pub debug: PhpArray,
}

/// Output of `WP_Fatal_Error_Handler::display_default_error_template()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FatalErrorTemplateOutput {
    pub message: String,
    pub response_code: i64,
    pub exit: bool,
}

fn k(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn sv(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn s_from_v(v: &Value) -> String {
    String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
}

/// FIPS 180-4 SHA-1 digest (20 bytes).
pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, kval) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(kval)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn sha1_hex(data: &[u8]) -> String {
    hex_lower(&sha1_digest(data))
}

pub fn base64_encode(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// RFC 2104 HMAC-SHA1 hex string (`hash_hmac( 'sha1', $data, $key )`).
pub fn hmac_sha1_hex(data: &[u8], key: &[u8]) -> String {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let d = sha1_digest(key);
        k_block[..20].copy_from_slice(&d);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(data);
    let inner_hash = sha1_digest(&inner);

    let mut outer = Vec::with_capacity(64 + 20);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    hex_lower(&sha1_digest(&outer))
}

fn random_alnum(len: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    const LIMIT: u8 = 248;
    let mut out = String::with_capacity(len);
    let mut buf = [0u8; 32];
    while out.len() < len {
        getrandom::fill(&mut buf).expect("OS CSPRNG unavailable");
        for &b in &buf {
            if b < LIMIT {
                out.push(CHARS[(b as usize) % CHARS.len()] as char);
                if out.len() == len {
                    break;
                }
            }
        }
    }
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn normalize_path(path: &str) -> String {
    let mut s = path.replace('\\', "/");
    while s.contains("//") {
        s = s.replace("//", "/");
    }
    s
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn human_time_diff_secs(diff: i64) -> String {
    let diff = diff.abs();
    const MINUTE: i64 = 60;
    const HOUR: i64 = 3600;
    if diff < HOUR {
        let mins = (diff / MINUTE).max(1);
        if mins == 1 {
            "1 min".to_string()
        } else {
            format!("{mins} mins")
        }
    } else if diff < DAY_IN_SECONDS {
        let hours = ((diff as f64) / (HOUR as f64)).round().max(1.0) as i64;
        if hours == 1 {
            "1 hour".to_string()
        } else {
            format!("{hours} hours")
        }
    } else if diff < WEEK_IN_SECONDS {
        let days = ((diff as f64) / (DAY_IN_SECONDS as f64)).round().max(1.0) as i64;
        if days == 1 {
            "1 day".to_string()
        } else {
            format!("{days} days")
        }
    } else {
        let weeks = ((diff as f64) / (WEEK_IN_SECONDS as f64)).round().max(1.0) as i64;
        if weeks == 1 {
            "1 week".to_string()
        } else {
            format!("{weeks} weeks")
        }
    }
}

// =========================================================================
// 1. wp-includes/error-protection.php
// =========================================================================

/// `wp-includes/error-protection.php::wp_paused_plugins()`.
pub fn wp_paused_plugins() -> WpPausedExtensionsStorage {
    WpPausedExtensionsStorage::new("plugin")
}

/// `wp-includes/error-protection.php::wp_paused_themes()`.
pub fn wp_paused_themes() -> WpPausedExtensionsStorage {
    WpPausedExtensionsStorage::new("theme")
}

/// `wp-includes/error-protection.php::wp_get_extension_error_description()`.
pub fn wp_get_extension_error_description(error: &PhpErrorInfo) -> String {
    let err_type_str = match error.err_type {
        E_ERROR => "E_ERROR".to_string(),
        E_WARNING => "E_WARNING".to_string(),
        E_PARSE => "E_PARSE".to_string(),
        E_NOTICE => "E_NOTICE".to_string(),
        E_CORE_ERROR => "E_CORE_ERROR".to_string(),
        E_CORE_WARNING => "E_CORE_WARNING".to_string(),
        E_COMPILE_ERROR => "E_COMPILE_ERROR".to_string(),
        E_COMPILE_WARNING => "E_COMPILE_WARNING".to_string(),
        E_USER_ERROR => "E_USER_ERROR".to_string(),
        E_USER_WARNING => "E_USER_WARNING".to_string(),
        E_USER_NOTICE => "E_USER_NOTICE".to_string(),
        E_RECOVERABLE_ERROR => "E_RECOVERABLE_ERROR".to_string(),
        E_DEPRECATED => "E_DEPRECATED".to_string(),
        E_USER_DEPRECATED => "E_USER_DEPRECATED".to_string(),
        other => other.to_string(),
    };
    format!(
        "An error of type <code>{err_type_str}</code> was caused in line <code>{}</code> of the file <code>{}</code>. Error message: <code>{}</code>",
        error.line, error.file, error.message
    )
}

/// `wp-includes/error-protection.php::wp_is_fatal_error_handler_enabled()`.
/// Fires filter `wp_fatal_error_handler_enabled`.
pub fn wp_is_fatal_error_handler_enabled<C: RecoveryContext>(ctx: &mut C) -> bool {
    let enabled = !ctx
        .recovery_constant_bool("WP_DISABLE_FATAL_ERROR_HANDLER")
        .unwrap_or(false);
    apply_filters(
        ctx,
        "wp_fatal_error_handler_enabled",
        Value::Bool(enabled),
        &[],
    )
    .to_bool()
}

/// `wp-includes/error-protection.php::wp_register_fatal_error_handler()`.
/// Returns `Some(WpFatalErrorHandler)` when enabled, `None` when disabled.
pub fn wp_register_fatal_error_handler<C: RecoveryContext>(
    ctx: &mut C,
) -> Option<WpFatalErrorHandler> {
    if !wp_is_fatal_error_handler_enabled(ctx) {
        return None;
    }
    Some(WpFatalErrorHandler)
}

/// `wp-includes/error-protection.php::wp_recovery_mode()`.
pub fn wp_recovery_mode() -> WpRecoveryMode {
    WpRecoveryMode::new()
}

// =========================================================================
// 2. wp-includes/class-wp-paused-extensions-storage.php
// =========================================================================

/// `WP_Paused_Extensions_Storage`.
#[derive(Clone, Debug)]
pub struct WpPausedExtensionsStorage {
    ext_type: String,
    api_loaded: bool,
}

impl WpPausedExtensionsStorage {
    /// `WP_Paused_Extensions_Storage::__construct()`.
    pub fn new(extension_type: &str) -> Self {
        Self {
            ext_type: extension_type.to_string(),
            api_loaded: true,
        }
    }

    /// `WP_Paused_Extensions_Storage::is_api_loaded()`.
    pub fn is_api_loaded(&self) -> bool {
        self.api_loaded
    }

    /// `WP_Paused_Extensions_Storage::get_option_name()`.
    pub fn get_option_name(&self, mode: &WpRecoveryMode) -> String {
        if !mode.is_active() {
            return String::new();
        }
        let sid = mode.get_session_id();
        if sid.is_empty() {
            return String::new();
        }
        format!("{sid}_paused_extensions")
    }

    /// `WP_Paused_Extensions_Storage::set()`.
    pub fn set<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        mode: &WpRecoveryMode,
        extension: &str,
        error: &PhpErrorInfo,
    ) -> bool {
        if !self.is_api_loaded() {
            return false;
        }
        let option_name = self.get_option_name(mode);
        if option_name.is_empty() {
            return false;
        }
        let mut paused =
            match wprs_options::get(ctx, &option_name, Some(Value::Array(PhpArray::new()))) {
                Ok(Value::Array(a)) => a,
                _ => PhpArray::new(),
            };
        let err_val = Value::Array(error.to_php_array());
        let mut bucket = match paused.get(&k(&self.ext_type)) {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        if bucket.get(&k(extension)) == Some(&err_val) {
            return true;
        }
        bucket.insert(k(extension), err_val);
        paused.insert(k(&self.ext_type), Value::Array(bucket));
        wprs_options::update(ctx, &option_name, Value::Array(paused), &Value::Bool(false))
            .unwrap_or(false)
    }

    /// `WP_Paused_Extensions_Storage::delete()`.
    pub fn delete<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        mode: &WpRecoveryMode,
        extension: &str,
    ) -> bool {
        if !self.is_api_loaded() {
            return false;
        }
        let option_name = self.get_option_name(mode);
        if option_name.is_empty() {
            return false;
        }
        let mut paused =
            match wprs_options::get(ctx, &option_name, Some(Value::Array(PhpArray::new()))) {
                Ok(Value::Array(a)) => a,
                _ => PhpArray::new(),
            };
        let Some(Value::Array(mut bucket)) = paused.get(&k(&self.ext_type)).cloned() else {
            return true;
        };
        if bucket.get(&k(extension)).is_none() {
            return true;
        }
        bucket.remove(&k(extension));
        if bucket.iter().next().is_none() {
            paused.remove(&k(&self.ext_type));
        } else {
            paused.insert(k(&self.ext_type), Value::Array(bucket));
        }
        if paused.iter().next().is_none() {
            return wprs_options::delete(ctx, &option_name).unwrap_or(false);
        }
        wprs_options::update(ctx, &option_name, Value::Array(paused), &Value::Bool(false))
            .unwrap_or(false)
    }

    /// `WP_Paused_Extensions_Storage::get()`.
    pub fn get<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        mode: &WpRecoveryMode,
        extension: &str,
    ) -> Option<Value> {
        if !self.is_api_loaded() {
            return None;
        }
        let all = self.get_all(ctx, mode);
        all.get(&k(extension)).cloned()
    }

    /// `WP_Paused_Extensions_Storage::get_all()`.
    pub fn get_all<C: RecoveryContext>(&self, ctx: &mut C, mode: &WpRecoveryMode) -> PhpArray {
        if !self.is_api_loaded() {
            return PhpArray::new();
        }
        let option_name = self.get_option_name(mode);
        if option_name.is_empty() {
            return PhpArray::new();
        }
        let paused = match wprs_options::get(ctx, &option_name, Some(Value::Array(PhpArray::new())))
        {
            Ok(Value::Array(a)) => a,
            _ => PhpArray::new(),
        };
        match paused.get(&k(&self.ext_type)) {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        }
    }

    /// `WP_Paused_Extensions_Storage::delete_all()`.
    pub fn delete_all<C: RecoveryContext>(&self, ctx: &mut C, mode: &WpRecoveryMode) -> bool {
        if !self.is_api_loaded() {
            return false;
        }
        let option_name = self.get_option_name(mode);
        if option_name.is_empty() {
            return false;
        }
        let mut paused =
            match wprs_options::get(ctx, &option_name, Some(Value::Array(PhpArray::new()))) {
                Ok(Value::Array(a)) => a,
                _ => PhpArray::new(),
            };
        paused.remove(&k(&self.ext_type));
        if paused.iter().next().is_none() {
            return wprs_options::delete(ctx, &option_name).unwrap_or(false);
        }
        wprs_options::update(ctx, &option_name, Value::Array(paused), &Value::Bool(false))
            .unwrap_or(false)
    }
}

// =========================================================================
// 3. wp-includes/class-wp-recovery-mode-key-service.php
// =========================================================================

/// `WP_Recovery_Mode_Key_Service`.
#[derive(Clone, Debug, Default)]
pub struct WpRecoveryModeKeyService;

impl WpRecoveryModeKeyService {
    const OPTION_NAME: &'static str = "recovery_keys";

    /// `WP_Recovery_Mode_Key_Service::generate_recovery_mode_token()`.
    pub fn generate_recovery_mode_token(&self) -> String {
        random_alnum(22)
    }

    /// `WP_Recovery_Mode_Key_Service::generate_and_store_recovery_mode_key()`.
    /// Fires action `generate_recovery_mode_key`.
    pub fn generate_and_store_recovery_mode_key<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        token: &str,
    ) -> String {
        let key = random_alnum(22);
        let hashed = wp_fast_hash(key.as_bytes());
        let now = AuthContext::now(ctx);

        let mut records = self.get_keys(ctx);
        let mut entry = PhpArray::new();
        entry.insert(k("hashed_key"), Value::String(hashed));
        entry.insert(k("created_at"), Value::Int(now));
        records.insert(k(token), Value::Array(entry));
        self.update_keys(ctx, records);

        do_action(ctx, "generate_recovery_mode_key", &[sv(token), sv(&key)]);
        key
    }

    /// `WP_Recovery_Mode_Key_Service::validate_recovery_mode_key()`.
    pub fn validate_recovery_mode_key<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        token: &str,
        key: &str,
        ttl: i64,
    ) -> Result<(), RecoveryError> {
        let records = self.get_keys(ctx);
        let Some(record) = records.get(&k(token)).cloned() else {
            return Err(RecoveryError::new(
                "token_not_found",
                "Recovery Mode not initialized.",
            ));
        };
        self.remove_key(ctx, token);

        let Value::Array(rec_arr) = record else {
            return Err(RecoveryError::new(
                "invalid_recovery_key_format",
                "Invalid recovery key format.",
            ));
        };
        let (Some(hashed_val), Some(created_val)) =
            (rec_arr.get(&k("hashed_key")), rec_arr.get(&k("created_at")))
        else {
            return Err(RecoveryError::new(
                "invalid_recovery_key_format",
                "Invalid recovery key format.",
            ));
        };
        let hashed_bytes = hashed_val.to_string_bytes();
        let created_at = created_val.to_int();

        let ok = wp_verify_fast_hash(key.as_bytes(), &hashed_bytes).unwrap_or(false);
        if !ok {
            return Err(RecoveryError::new("hash_mismatch", "Invalid recovery key."));
        }

        if AuthContext::now(ctx) > created_at.saturating_add(ttl) {
            return Err(RecoveryError::new("key_expired", "Recovery key expired."));
        }
        Ok(())
    }

    /// `WP_Recovery_Mode_Key_Service::clean_expired_keys()`.
    pub fn clean_expired_keys<C: RecoveryContext>(&self, ctx: &mut C, ttl: i64) {
        let now = AuthContext::now(ctx);
        let records = self.get_keys(ctx);
        let mut kept = PhpArray::new();
        for (key, val) in records.iter() {
            let valid = match val {
                Value::Array(a) => a
                    .get(&k("created_at"))
                    .is_some_and(|c| now <= c.to_int().saturating_add(ttl)),
                _ => false,
            };
            if valid {
                kept.insert(key.clone(), val.clone());
            }
        }
        self.update_keys(ctx, kept);
    }

    /// `WP_Recovery_Mode_Key_Service::remove_key()`.
    pub fn remove_key<C: RecoveryContext>(&self, ctx: &mut C, token: &str) {
        let mut records = self.get_keys(ctx);
        if records.get(&k(token)).is_none() {
            return;
        }
        records.remove(&k(token));
        self.update_keys(ctx, records);
    }

    /// `WP_Recovery_Mode_Key_Service::get_keys()`.
    pub fn get_keys<C: RecoveryContext>(&self, ctx: &mut C) -> PhpArray {
        match wprs_options::get(ctx, Self::OPTION_NAME, Some(Value::Array(PhpArray::new()))) {
            Ok(Value::Array(a)) => a,
            _ => PhpArray::new(),
        }
    }

    /// `WP_Recovery_Mode_Key_Service::update_keys()`.
    pub fn update_keys<C: RecoveryContext>(&self, ctx: &mut C, keys: PhpArray) -> bool {
        wprs_options::update(
            ctx,
            Self::OPTION_NAME,
            Value::Array(keys),
            &Value::Bool(false),
        )
        .unwrap_or(false)
    }
}

// =========================================================================
// 4. wp-includes/class-wp-recovery-mode-cookie-service.php
// =========================================================================

/// `WP_Recovery_Mode_Cookie_Service`.
#[derive(Clone, Debug, Default)]
pub struct WpRecoveryModeCookieService;

impl WpRecoveryModeCookieService {
    /// `WP_Recovery_Mode_Cookie_Service::is_cookie_set()`.
    pub fn is_cookie_set(&self, cookie_header: Option<&str>) -> bool {
        cookie_header.is_some_and(|c| !c.is_empty())
    }

    /// `WP_Recovery_Mode_Cookie_Service::set_cookie()`.
    /// Fires filter `recovery_mode_cookie_length`.
    pub fn set_cookie<C: RecoveryContext>(&self, ctx: &mut C) -> CookieOp {
        let value = self.generate_cookie(ctx);
        let length = apply_filters(
            ctx,
            "recovery_mode_cookie_length",
            Value::Int(WEEK_IN_SECONDS),
            &[],
        )
        .to_int();
        let expire = AuthContext::now(ctx) + length;
        CookieOp {
            value,
            expire,
            cleared: false,
        }
    }

    /// `WP_Recovery_Mode_Cookie_Service::clear_cookie()`.
    pub fn clear_cookie<C: RecoveryContext>(&self, ctx: &C) -> CookieOp {
        CookieOp {
            value: " ".to_string(),
            expire: AuthContext::now(ctx) - YEAR_IN_SECONDS,
            cleared: true,
        }
    }

    /// `WP_Recovery_Mode_Cookie_Service::validate_cookie()`.
    /// Fires filter `recovery_mode_cookie_length`.
    pub fn validate_cookie<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        cookie: Option<&str>,
    ) -> Result<(), RecoveryError> {
        let Some(raw) = cookie.filter(|s| !s.is_empty()) else {
            return Err(RecoveryError::new("no_cookie", "No cookie present."));
        };
        let parts = self.parse_cookie(raw)?;
        let created_str = &parts[1];
        let random = &parts[2];
        let signature = &parts[3];

        if created_str.is_empty() || !created_str.bytes().all(|b| b.is_ascii_digit()) {
            return Err(RecoveryError::new(
                "invalid_created_at",
                "Invalid cookie format.",
            ));
        }
        let created_at = created_str.parse::<i64>().unwrap_or(0);
        let length = apply_filters(
            ctx,
            "recovery_mode_cookie_length",
            Value::Int(WEEK_IN_SECONDS),
            &[],
        )
        .to_int();
        if AuthContext::now(ctx) > created_at.saturating_add(length) {
            return Err(RecoveryError::new("expired", "Cookie expired."));
        }
        let to_sign = format!("recovery_mode|{created_str}|{random}");
        let hashed = self.recovery_mode_hash(ctx, &to_sign);
        if !ct_eq(signature.as_bytes(), hashed.as_bytes()) {
            return Err(RecoveryError::new("signature_mismatch", "Invalid cookie."));
        }
        Ok(())
    }

    /// `WP_Recovery_Mode_Cookie_Service::get_session_id_from_cookie()`.
    pub fn get_session_id_from_cookie(
        &self,
        cookie: Option<&str>,
    ) -> Result<String, RecoveryError> {
        let Some(raw) = cookie.filter(|s| !s.is_empty()) else {
            return Err(RecoveryError::new("no_cookie", "No cookie present."));
        };
        let parts = self.parse_cookie(raw)?;
        Ok(sha1_hex(parts[2].as_bytes()))
    }

    /// `WP_Recovery_Mode_Cookie_Service::parse_cookie()`.
    pub fn parse_cookie(&self, cookie: &str) -> Result<Vec<String>, RecoveryError> {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(cookie)
            .unwrap_or_default();
        let text = String::from_utf8_lossy(&decoded);
        let parts: Vec<String> = text.split('|').map(ToOwned::to_owned).collect();
        if parts.len() != 4 {
            return Err(RecoveryError::new(
                "invalid_format",
                "Invalid cookie format.",
            ));
        }
        Ok(parts)
    }

    /// `WP_Recovery_Mode_Cookie_Service::generate_cookie()`.
    pub fn generate_cookie<C: RecoveryContext>(&self, ctx: &mut C) -> String {
        let now = AuthContext::now(ctx);
        let to_sign = format!("recovery_mode|{now}|{}", random_alnum(20));
        let signed = self.recovery_mode_hash(ctx, &to_sign);
        base64::engine::general_purpose::STANDARD.encode(format!("{to_sign}|{signed}"))
    }

    /// Deterministic cookie helper using caller-supplied `(created_at, random)`.
    pub fn generate_cookie_deterministic<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        created_at: i64,
        random: &str,
    ) -> String {
        let to_sign = format!("recovery_mode|{created_at}|{random}");
        let signed = self.recovery_mode_hash(ctx, &to_sign);
        base64::engine::general_purpose::STANDARD.encode(format!("{to_sign}|{signed}"))
    }

    /// `WP_Recovery_Mode_Cookie_Service::recovery_mode_hash()`.
    pub fn recovery_mode_hash<C: RecoveryContext>(&self, ctx: &mut C, data: &str) -> String {
        let default_key = b"put your unique phrase here";
        let raw_auth_key = AuthContext::secrets(ctx)
            .get("AUTH_KEY")
            .unwrap_or_default()
            .to_vec();
        let auth_key = if !raw_auth_key.is_empty() && raw_auth_key.as_slice() != default_key {
            raw_auth_key
        } else {
            let existing =
                wprs_options::site::get(ctx, "recovery_mode_auth_key", Value::Bool(false))
                    .ok()
                    .and_then(|v| match v {
                        Value::String(s) if !s.is_empty() => Some(s),
                        _ => None,
                    });
            match existing {
                Some(v) => v,
                None => {
                    let generated = random_alnum(64).into_bytes();
                    let _ = wprs_options::site::update(
                        ctx,
                        "recovery_mode_auth_key",
                        Value::String(generated.clone()),
                    );
                    generated
                }
            }
        };

        let raw_auth_salt = AuthContext::secrets(ctx)
            .get("AUTH_SALT")
            .unwrap_or_default()
            .to_vec();
        let auth_salt = if !raw_auth_salt.is_empty()
            && raw_auth_salt.as_slice() != default_key
            && raw_auth_salt != auth_key
        {
            raw_auth_salt
        } else {
            let existing =
                wprs_options::site::get(ctx, "recovery_mode_auth_salt", Value::Bool(false))
                    .ok()
                    .and_then(|v| match v {
                        Value::String(s) if !s.is_empty() => Some(s),
                        _ => None,
                    });
            match existing {
                Some(v) => v,
                None => {
                    let generated = random_alnum(64).into_bytes();
                    let _ = wprs_options::site::update(
                        ctx,
                        "recovery_mode_auth_salt",
                        Value::String(generated.clone()),
                    );
                    generated
                }
            }
        };

        let mut secret = Vec::with_capacity(auth_key.len() + auth_salt.len());
        secret.extend_from_slice(&auth_key);
        secret.extend_from_slice(&auth_salt);
        hmac_sha1_hex(data.as_bytes(), &secret)
    }
}

// =========================================================================
// 5. wp-includes/class-wp-recovery-mode-link-service.php
// =========================================================================

/// `WP_Recovery_Mode_Link_Service`.
#[derive(Clone, Debug, Default)]
pub struct WpRecoveryModeLinkService {
    cookie_service: WpRecoveryModeCookieService,
    key_service: WpRecoveryModeKeyService,
}

impl WpRecoveryModeLinkService {
    /// `WP_Recovery_Mode_Link_Service::__construct()`.
    pub fn new(
        cookie_service: WpRecoveryModeCookieService,
        key_service: WpRecoveryModeKeyService,
    ) -> Self {
        Self {
            cookie_service,
            key_service,
        }
    }

    /// `WP_Recovery_Mode_Link_Service::generate_url()`.
    pub fn generate_url<C: RecoveryContext>(&self, ctx: &mut C) -> String {
        let token = self.key_service.generate_recovery_mode_token();
        let key = self
            .key_service
            .generate_and_store_recovery_mode_key(ctx, &token);
        self.get_recovery_mode_begin_url(ctx, &token, &key)
    }

    /// `WP_Recovery_Mode_Link_Service::get_recovery_mode_begin_url()`.
    /// Fires filter `recovery_mode_begin_url`.
    pub fn get_recovery_mode_begin_url<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        token: &str,
        key: &str,
    ) -> String {
        let base = ctx.recovery_login_url();
        let sep = if base.contains('?') { '&' } else { '?' };
        let url = format!("{base}{sep}action={LOGIN_ACTION_ENTER}&rm_token={token}&rm_key={key}");
        let filtered = apply_filters(
            ctx,
            "recovery_mode_begin_url",
            sv(&url),
            &[sv(token), sv(key)],
        );
        s_from_v(&filtered)
    }

    /// `WP_Recovery_Mode_Link_Service::handle_begin_link()`.
    /// Returns `Ok(Some((cookie_op, redirect_url)))` when entering recovery mode,
    /// `Ok(None)` when not a begin-link request, or `Err(RecoveryError)` on invalid token/key.
    pub fn handle_begin_link<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        pagenow: &str,
        action: Option<&str>,
        rm_token: Option<&str>,
        rm_key: Option<&str>,
        ttl: i64,
    ) -> Result<Option<(CookieOp, String)>, RecoveryError> {
        if pagenow != "wp-login.php" {
            return Ok(None);
        }
        let (Some(act), Some(tok), Some(key)) = (action, rm_token, rm_key) else {
            return Ok(None);
        };
        if act != LOGIN_ACTION_ENTER {
            return Ok(None);
        }
        self.key_service
            .validate_recovery_mode_key(ctx, tok, key, ttl)?;
        let cookie = self.cookie_service.set_cookie(ctx);
        let base = ctx.recovery_login_url();
        let sep = if base.contains('?') { '&' } else { '?' };
        let redirect = format!("{base}{sep}action={LOGIN_ACTION_ENTERED}");
        Ok(Some((cookie, redirect)))
    }
}

// =========================================================================
// 6. wp-includes/class-wp-recovery-mode-email-service.php
// =========================================================================

/// `WP_Recovery_Mode_Email_Service`.
#[derive(Clone, Debug, Default)]
pub struct WpRecoveryModeEmailService {
    link_service: WpRecoveryModeLinkService,
}

impl WpRecoveryModeEmailService {
    /// `WP_Recovery_Mode_Email_Service::__construct()`.
    pub fn new(link_service: WpRecoveryModeLinkService) -> Self {
        Self { link_service }
    }

    /// `WP_Recovery_Mode_Email_Service::clear_rate_limit()`.
    pub fn clear_rate_limit<C: RecoveryContext>(&self, ctx: &mut C) -> bool {
        wprs_options::delete(ctx, RATE_LIMIT_OPTION).unwrap_or(false)
    }

    /// `WP_Recovery_Mode_Email_Service::get_recovery_mode_email_address()`.
    pub fn get_recovery_mode_email_address<C: RecoveryContext>(&self, ctx: &mut C) -> String {
        if let Some(addr) = ctx.recovery_constant_str("RECOVERY_MODE_EMAIL")
            && addr.contains('@')
        {
            return addr;
        }
        wprs_options::get(ctx, "admin_email", Some(sv("")))
            .map(|v| s_from_v(&v))
            .unwrap_or_default()
    }

    /// `WP_Recovery_Mode_Email_Service::get_plugin()`.
    pub fn get_plugin(&self, _extension: &ExtensionInfo) -> Option<(String, String)> {
        // wprs runs no PHP plugins (SPEC §2.3, §7.4).
        None
    }

    /// `WP_Recovery_Mode_Email_Service::get_cause()`.
    pub fn get_cause<C: RecoveryContext>(&self, ctx: &mut C, extension: &ExtensionInfo) -> String {
        if extension.kind == "plugin" {
            let name = self
                .get_plugin(extension)
                .map(|(n, _)| n)
                .unwrap_or_else(|| extension.slug.clone());
            format!("In this case, WordPress caught an error with one of your plugins, {name}.")
        } else {
            let name = ctx
                .recovery_theme_name(&extension.slug)
                .unwrap_or_else(|| extension.slug.clone());
            format!("In this case, WordPress caught an error with your theme, {name}.")
        }
    }

    /// `WP_Recovery_Mode_Email_Service::get_debug()`.
    pub fn get_debug<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        extension: Option<&ExtensionInfo>,
        php_version: &str,
    ) -> PhpArray {
        let (theme_name, theme_ver) = ctx.recovery_active_theme();
        let mut debug = PhpArray::new();
        debug.insert(k("wp"), sv("WordPress version 7.2"));
        debug.insert(
            k("theme"),
            sv(&format!("Active theme: {theme_name} (version {theme_ver})")),
        );
        if let Some(ext) = extension
            && let Some((pname, pver)) = self.get_plugin(ext)
        {
            debug.insert(
                k("plugin"),
                sv(&format!("Current plugin: {pname} (version {pver})")),
            );
        }
        debug.insert(k("php"), sv(&format!("PHP version {php_version}")));
        debug
    }

    /// `WP_Recovery_Mode_Email_Service::send_recovery_mode_email()`.
    /// Fires filters `recovery_email_support_info`, `recovery_email_debug_info`, `recovery_mode_email`.
    pub fn send_recovery_mode_email<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        rate_limit: i64,
        error: &PhpErrorInfo,
        extension: Option<&ExtensionInfo>,
        request_uri: &str,
        php_version: &str,
    ) -> RecoveryEmailPayload {
        let url = self.link_service.generate_url(ctx);
        let blogname = wprs_options::get(ctx, "blogname", Some(sv("")))
            .map(|v| s_from_v(&v))
            .unwrap_or_default();

        let (cause, details) = if let Some(ext) = extension {
            let c = self.get_cause(ctx, ext);
            let raw_det = strip_tags(&wp_get_extension_error_description(error));
            let det = if raw_det.is_empty() {
                String::new()
            } else {
                let header = "Error Details";
                let bar = "=".repeat(header.len());
                format!("\n\n{header}\n{bar}\n{raw_det}")
            };
            (c, det)
        } else {
            (String::new(), String::new())
        };

        let support = s_from_v(&apply_filters(
            ctx,
            "recovery_email_support_info",
            sv("Please contact your host for assistance with investigating this issue further."),
            &[],
        ));

        let raw_debug = self.get_debug(ctx, extension, php_version);
        let debug = match apply_filters(
            ctx,
            "recovery_email_debug_info",
            Value::Array(raw_debug),
            &[],
        ) {
            Value::Array(a) => a,
            _ => PhpArray::new(),
        };
        let debug_lines: Vec<String> = debug.iter().map(|(_, v)| s_from_v(v)).collect();

        let site_url = ctx.recovery_home_url("/");
        let page_url = ctx.recovery_home_url(request_uri);
        let expires = human_time_diff_secs(rate_limit);
        let cause_block = if cause.is_empty() {
            "\n".to_string()
        } else {
            format!("\n{cause}\n")
        };

        let message = "Howdy!\n\nWordPress has a built-in feature that detects when a plugin or theme causes a fatal error on your site, and notifies you with this automated email.\n###CAUSE###\nFirst, visit your website (###SITEURL###) and check for any visible issues. Next, visit the page where the error was caught (###PAGEURL###) and check for any visible issues.\n\n###SUPPORT###\n\nIf your site appears broken and you can't access your dashboard normally, WordPress now has a special \"recovery mode\". This lets you safely login to your dashboard and investigate further.\n\n###LINK###\n\nTo keep your site safe, this link will expire in ###EXPIRES###. Don't worry about that, though: a new link will be emailed to you if the error occurs again after it expires.\n\nWhen seeking help with this issue, you may be asked for some of the following information:\n###DEBUG###\n\n###DETAILS###"
            .replace("###LINK###", &url)
            .replace("###EXPIRES###", &expires)
            .replace("###CAUSE###", &cause_block)
            .replace("###DETAILS###", &details)
            .replace("###SITEURL###", &site_url)
            .replace("###PAGEURL###", &page_url)
            .replace("###SUPPORT###", &support)
            .replace("###DEBUG###", &debug_lines.join("\r\n"));

        let to = self.get_recovery_mode_email_address(ctx);
        let mut email_arr = PhpArray::new();
        email_arr.insert(k("to"), sv(&to));
        email_arr.insert(
            k("subject"),
            sv("[%s] Your Site is Experiencing a Technical Issue"),
        );
        email_arr.insert(k("message"), sv(&message));
        email_arr.insert(k("headers"), sv(""));
        email_arr.insert(k("attachments"), sv(""));

        let filtered = apply_filters(
            ctx,
            "recovery_mode_email",
            Value::Array(email_arr),
            &[sv(&url)],
        );
        let (final_to, subj_tpl, final_msg) = match filtered {
            Value::Array(a) => (
                a.get(&k("to")).map(s_from_v).unwrap_or(to),
                a.get(&k("subject"))
                    .map(s_from_v)
                    .unwrap_or_else(|| "[%s] Your Site is Experiencing a Technical Issue".into()),
                a.get(&k("message")).map(s_from_v).unwrap_or(message),
            ),
            _ => (
                to,
                "[%s] Your Site is Experiencing a Technical Issue".into(),
                message,
            ),
        };
        let subject = subj_tpl.replacen("%s", &blogname, 1);

        RecoveryEmailPayload {
            to: final_to,
            subject,
            message: final_msg,
            url,
            debug,
        }
    }

    /// `WP_Recovery_Mode_Email_Service::maybe_send_recovery_mode_email()`.
    pub fn maybe_send_recovery_mode_email<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        rate_limit: i64,
        error: &PhpErrorInfo,
        extension: Option<&ExtensionInfo>,
        request_uri: &str,
        php_version: &str,
    ) -> Result<RecoveryEmailPayload, RecoveryError> {
        let now = AuthContext::now(ctx);
        let last_sent = wprs_options::get(ctx, RATE_LIMIT_OPTION, Some(Value::Bool(false)))
            .ok()
            .and_then(|v| match v {
                Value::Bool(false) | Value::Null => None,
                other => {
                    let n = other.to_int();
                    (n > 0).then_some(n)
                }
            });

        if last_sent.is_none_or(|ls| now > ls + rate_limit) {
            let _ = wprs_options::update(ctx, RATE_LIMIT_OPTION, Value::Int(now), &Value::Null);
            return Ok(self.send_recovery_mode_email(
                ctx,
                rate_limit,
                error,
                extension,
                request_uri,
                php_version,
            ));
        }

        let ls = last_sent.unwrap_or(now);
        let msg = format!(
            "A recovery link was already sent {} ago. Please wait another {} before requesting a new email.",
            human_time_diff_secs(now - ls),
            human_time_diff_secs(ls + rate_limit - now)
        );
        Err(RecoveryError::new("email_sent_already", msg))
    }
}

// =========================================================================
// 7. wp-includes/class-wp-recovery-mode.php
// =========================================================================

/// `WP_Recovery_Mode`.
#[derive(Clone, Debug, Default)]
pub struct WpRecoveryMode {
    pub cookie_service: WpRecoveryModeCookieService,
    pub key_service: WpRecoveryModeKeyService,
    pub link_service: WpRecoveryModeLinkService,
    pub email_service: WpRecoveryModeEmailService,
    is_initialized: bool,
    is_active: bool,
    session_id: String,
}

impl WpRecoveryMode {
    /// `WP_Recovery_Mode::__construct()`.
    pub fn new() -> Self {
        let cookie_service = WpRecoveryModeCookieService;
        let key_service = WpRecoveryModeKeyService;
        let link_service =
            WpRecoveryModeLinkService::new(cookie_service.clone(), key_service.clone());
        let email_service = WpRecoveryModeEmailService::new(link_service.clone());
        Self {
            cookie_service,
            key_service,
            link_service,
            email_service,
            is_initialized: false,
            is_active: false,
            session_id: String::new(),
        }
    }

    /// `WP_Recovery_Mode::initialize()`.
    pub fn initialize<C: RecoveryContext>(
        &mut self,
        ctx: &mut C,
        cookie: Option<&str>,
    ) -> Result<(), RecoveryError> {
        self.is_initialized = true;
        if let Some(sid) = ctx.recovery_constant_str("WP_RECOVERY_MODE_SESSION_ID") {
            self.is_active = true;
            self.session_id = sid;
            return Ok(());
        }
        if self.cookie_service.is_cookie_set(cookie) {
            return self.handle_cookie(ctx, cookie);
        }
        Ok(())
    }

    /// `WP_Recovery_Mode::is_active()`.
    pub fn is_active(&self) -> bool {
        self.is_active
    }

    /// `WP_Recovery_Mode::get_session_id()`.
    pub fn get_session_id(&self) -> &str {
        &self.session_id
    }

    /// `WP_Recovery_Mode::is_initialized()`.
    pub fn is_initialized(&self) -> bool {
        self.is_initialized
    }

    /// `WP_Recovery_Mode::handle_cookie()`.
    pub fn handle_cookie<C: RecoveryContext>(
        &mut self,
        ctx: &mut C,
        cookie: Option<&str>,
    ) -> Result<(), RecoveryError> {
        if let Err(e) = self.cookie_service.validate_cookie(ctx, cookie) {
            let _ = self.cookie_service.clear_cookie(ctx);
            return Err(e);
        }
        let sid = match self.cookie_service.get_session_id_from_cookie(cookie) {
            Ok(s) => s,
            Err(e) => {
                let _ = self.cookie_service.clear_cookie(ctx);
                return Err(e);
            }
        };
        self.is_active = true;
        self.session_id = sid;
        Ok(())
    }

    /// `WP_Recovery_Mode::get_email_rate_limit()`.
    /// Fires filter `recovery_mode_email_rate_limit`.
    pub fn get_email_rate_limit<C: RecoveryContext>(&self, ctx: &mut C) -> i64 {
        apply_filters(
            ctx,
            "recovery_mode_email_rate_limit",
            Value::Int(DAY_IN_SECONDS),
            &[],
        )
        .to_int()
    }

    /// `WP_Recovery_Mode::get_link_ttl()`.
    /// Fires filter `recovery_mode_email_link_ttl`.
    pub fn get_link_ttl<C: RecoveryContext>(&self, ctx: &mut C) -> i64 {
        let rate_limit = self.get_email_rate_limit(ctx);
        let valid_for = apply_filters(
            ctx,
            "recovery_mode_email_link_ttl",
            Value::Int(rate_limit),
            &[],
        )
        .to_int();
        valid_for.max(rate_limit)
    }

    /// `WP_Recovery_Mode::get_extension_for_error()`.
    pub fn get_extension_for_error<C: RecoveryContext>(
        &self,
        ctx: &C,
        error: &PhpErrorInfo,
    ) -> Option<ExtensionInfo> {
        if error.file.is_empty() {
            return None;
        }
        let err_file = normalize_path(&error.file);
        let plugin_dir = normalize_path(&ctx.recovery_plugin_dir());
        if !plugin_dir.is_empty() && err_file.starts_with(&plugin_dir) {
            let stripped = err_file
                .strip_prefix(&format!("{plugin_dir}/"))
                .unwrap_or(&err_file[plugin_dir.len()..]);
            let slug = stripped.split('/').next().unwrap_or("").to_string();
            return Some(ExtensionInfo {
                kind: "plugin".to_string(),
                slug,
            });
        }
        for td in ctx.recovery_theme_dirs() {
            let td_norm = normalize_path(&td);
            if !td_norm.is_empty() && err_file.starts_with(&td_norm) {
                let stripped = err_file
                    .strip_prefix(&format!("{td_norm}/"))
                    .unwrap_or(&err_file[td_norm.len()..]);
                let slug = stripped.split('/').next().unwrap_or("").to_string();
                return Some(ExtensionInfo {
                    kind: "theme".to_string(),
                    slug,
                });
            }
        }
        None
    }

    /// `WP_Recovery_Mode::is_network_plugin()` (always false on single site).
    pub fn is_network_plugin(&self, _extension: &ExtensionInfo) -> bool {
        false
    }

    /// `WP_Recovery_Mode::store_error()`.
    pub fn store_error<C: RecoveryContext>(&self, ctx: &mut C, error: &PhpErrorInfo) -> bool {
        let Some(ext) = self.get_extension_for_error(ctx, error) else {
            return false;
        };
        match ext.kind.as_str() {
            "plugin" => wp_paused_plugins().set(ctx, self, &ext.slug, error),
            "theme" => wp_paused_themes().set(ctx, self, &ext.slug, error),
            _ => false,
        }
    }

    /// `WP_Recovery_Mode::handle_error()`.
    pub fn handle_error<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        error: &PhpErrorInfo,
        is_protected_endpoint: bool,
        headers_sent: bool,
        request_uri: &str,
        php_version: &str,
    ) -> Result<bool, RecoveryError> {
        let Some(ext) = self.get_extension_for_error(ctx, error) else {
            return Err(RecoveryError::new(
                "invalid_source",
                "Error not caused by a plugin or theme.",
            ));
        };
        if self.is_network_plugin(&ext) {
            return Err(RecoveryError::new(
                "invalid_source",
                "Error not caused by a plugin or theme.",
            ));
        }
        if !self.is_active() {
            if !is_protected_endpoint {
                return Err(RecoveryError::new(
                    "non_protected_endpoint",
                    "Error occurred on a non-protected endpoint.",
                ));
            }
            let rl = self.get_email_rate_limit(ctx);
            self.email_service.maybe_send_recovery_mode_email(
                ctx,
                rl,
                error,
                Some(&ext),
                request_uri,
                php_version,
            )?;
            return Ok(true);
        }
        if !self.store_error(ctx, error) {
            return Err(RecoveryError::new(
                "storage_error",
                "Failed to store the error.",
            ));
        }
        if headers_sent {
            return Ok(true);
        }
        Ok(true)
    }

    /// `WP_Recovery_Mode::exit_recovery_mode()`.
    pub fn exit_recovery_mode<C: RecoveryContext>(&mut self, ctx: &mut C) -> bool {
        if !self.is_active() {
            return false;
        }
        let _ = self.email_service.clear_rate_limit(ctx);
        let _ = self.cookie_service.clear_cookie(ctx);
        let _ = wp_paused_plugins().delete_all(ctx, self);
        let _ = wp_paused_themes().delete_all(ctx, self);
        true
    }

    /// `WP_Recovery_Mode::handle_exit_recovery_mode()`.
    pub fn handle_exit_recovery_mode<C: RecoveryContext>(
        &mut self,
        ctx: &mut C,
        action: Option<&str>,
        nonce_valid: bool,
        referer: Option<&str>,
    ) -> Result<Option<String>, RecoveryError> {
        let redirect_to = referer
            .filter(|r| !r.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| ctx.recovery_home_url(""));
        if !self.is_active() {
            return Ok(Some(redirect_to));
        }
        if action != Some(EXIT_ACTION) {
            return Ok(None);
        }
        if !nonce_valid {
            return Err(RecoveryError::new(
                "invalid_nonce",
                "Exit recovery mode link expired.",
            ));
        }
        if !self.exit_recovery_mode(ctx) {
            return Err(RecoveryError::new(
                "exit_failed",
                "Failed to exit recovery mode. Please try again later.",
            ));
        }
        Ok(Some(redirect_to))
    }

    /// `WP_Recovery_Mode::clean_expired_keys()`.
    pub fn clean_expired_keys<C: RecoveryContext>(&self, ctx: &mut C) {
        let ttl = self.get_link_ttl(ctx);
        self.key_service.clean_expired_keys(ctx, ttl);
    }

    /// `WP_Recovery_Mode::redirect_protected()`.
    pub fn redirect_protected(&self, is_ssl: bool, http_host: &str, request_uri: &str) -> String {
        let scheme = if is_ssl { "https://" } else { "http://" };
        format!("{scheme}{http_host}{request_uri}")
    }
}

// =========================================================================
// 8. wp-includes/class-wp-fatal-error-handler.php
// =========================================================================

/// `WP_Fatal_Error_Handler`.
#[derive(Clone, Debug, Default)]
pub struct WpFatalErrorHandler;

impl WpFatalErrorHandler {
    /// `WP_Fatal_Error_Handler::should_handle_error()`.
    /// Fires filter `wp_should_handle_php_error` when not a built-in fatal type.
    pub fn should_handle_error<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        error: &PhpErrorInfo,
    ) -> bool {
        if matches!(
            error.err_type,
            E_ERROR | E_PARSE | E_USER_ERROR | E_COMPILE_ERROR | E_RECOVERABLE_ERROR
        ) {
            return true;
        }
        apply_filters(
            ctx,
            "wp_should_handle_php_error",
            Value::Bool(false),
            &[Value::Array(error.to_php_array())],
        )
        .to_bool()
    }

    /// `WP_Fatal_Error_Handler::detect_error()`.
    pub fn detect_error<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        last_error: Option<&PhpErrorInfo>,
    ) -> Option<PhpErrorInfo> {
        let err = last_error?;
        if !self.should_handle_error(ctx, err) {
            return None;
        }
        Some(err.clone())
    }

    /// `WP_Fatal_Error_Handler::display_default_error_template()`.
    /// Fires filters `wp_php_error_message` and `wp_php_error_args`.
    pub fn display_default_error_template<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        error: &PhpErrorInfo,
        handled_ok: bool,
        in_recovery_mode: bool,
        is_protected: bool,
        recovery_initialized: bool,
    ) -> FatalErrorTemplateOutput {
        let base_msg = if handled_ok && in_recovery_mode {
            "There has been a critical error on this website, putting it in recovery mode. Please check the Themes and Plugins screens for more details. If you just installed or updated a theme or plugin, check the relevant page for that first.".to_string()
        } else if is_protected && recovery_initialized {
            "There has been a critical error on this website. Please check your site admin email inbox for instructions. If you continue to have problems, please try the <a href=\"https://wordpress.org/support/forums/\">support forums</a>.".to_string()
        } else {
            "There has been a critical error on this website.".to_string()
        };

        let message = format!(
            "<p>{base_msg}</p><p><a href=\"https://wordpress.org/documentation/article/faq-troubleshooting/\">Learn more about troubleshooting WordPress.</a></p>"
        );
        let err_arr = Value::Array(error.to_php_array());
        let message = s_from_v(&apply_filters(
            ctx,
            "wp_php_error_message",
            sv(&message),
            std::slice::from_ref(&err_arr),
        ));

        let mut args = PhpArray::new();
        args.insert(k("response"), Value::Int(500));
        args.insert(k("exit"), Value::Bool(false));
        let args_val = apply_filters(ctx, "wp_php_error_args", Value::Array(args), &[err_arr]);
        let (response_code, exit) = match args_val {
            Value::Array(a) => (
                a.get(&k("response")).map(Value::to_int).unwrap_or(500),
                a.get(&k("exit")).is_some_and(Value::to_bool),
            ),
            _ => (500, false),
        };
        FatalErrorTemplateOutput {
            message,
            response_code,
            exit,
        }
    }

    /// `WP_Fatal_Error_Handler::display_error_template()`.
    pub fn display_error_template<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        error: &PhpErrorInfo,
        handled_ok: bool,
        in_recovery_mode: bool,
        is_protected: bool,
        recovery_initialized: bool,
    ) -> FatalErrorTemplateOutput {
        self.display_default_error_template(
            ctx,
            error,
            handled_ok,
            in_recovery_mode,
            is_protected,
            recovery_initialized,
        )
    }

    /// `WP_Fatal_Error_Handler::handle()`.
    #[allow(clippy::too_many_arguments)]
    pub fn handle<C: RecoveryContext>(
        &self,
        ctx: &mut C,
        mode: &WpRecoveryMode,
        last_error: Option<&PhpErrorInfo>,
        is_maintenance: bool,
        is_admin: bool,
        headers_sent: bool,
        request_uri: &str,
        php_version: &str,
    ) -> Option<FatalErrorTemplateOutput> {
        if ctx
            .recovery_constant_bool("WP_SANDBOX_SCRAPING")
            .unwrap_or(false)
            || is_maintenance
        {
            return None;
        }
        let error = self.detect_error(ctx, last_error)?;
        let handled_ok = if mode.is_initialized() {
            mode.handle_error(
                ctx,
                &error,
                is_admin,
                headers_sent,
                request_uri,
                php_version,
            )
            .is_ok()
        } else {
            false
        };
        if is_admin || !headers_sent {
            Some(self.display_error_template(
                ctx,
                &error,
                handled_ok,
                mode.is_active(),
                is_admin,
                mode.is_initialized(),
            ))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_and_hmac_sha1_match_rfc_vectors() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            hmac_sha1_hex(b"The quick brown fox jumps over the lazy dog", b"key"),
            "de7c9b85b8b78aa6bc8a7a36f70a90701c9db4d9"
        );
    }

    #[test]
    fn extension_error_description_formats_e_error() {
        let err = PhpErrorInfo {
            err_type: E_ERROR,
            message: "Boom".into(),
            file: "/app/wp-content/plugins/bad/bad.php".into(),
            line: 42,
        };
        assert_eq!(
            wp_get_extension_error_description(&err),
            "An error of type <code>E_ERROR</code> was caused in line <code>42</code> of the file <code>/app/wp-content/plugins/bad/bad.php</code>. Error message: <code>Boom</code>"
        );
    }
}
