//! Port of the 5 WordPress Recovery Mode classes:
//! - `wp-includes/class-wp-recovery-mode-cookie-service.php`
//! - `wp-includes/class-wp-recovery-mode-key-service.php`
//! - `wp-includes/class-wp-recovery-mode-link-service.php`
//! - `wp-includes/class-wp-recovery-mode-email-service.php`
//! - `wp-includes/class-wp-recovery-mode.php`

use base64::Engine as _;
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_options::{
    OptionError, OptionsWriteContext, delete as delete_opt, get as get_opt, update as update_opt,
};
use wprs_php::{Key, PhpArray, Value};

use crate::fast_hash::{wp_fast_hash, wp_verify_fast_hash};

pub const DAY_IN_SECONDS: i64 = 86_400;
pub const WEEK_IN_SECONDS: i64 = 7 * DAY_IN_SECONDS;

/// Lightweight error type matching WordPress `WP_Error` codes returned by Recovery Mode classes.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// Extension descriptor `{ type: "plugin"|"theme", slug: "..." }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryExtension {
    pub kind: String,
    pub slug: String,
}

/// Pure-Rust SHA-1 (RFC 3174) for PHP `sha1()` / `hash_hmac('sha1', ...)` parity.
pub fn sha1_bytes(input: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = input.to_vec();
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
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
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

pub fn sha1_hex(input: &[u8]) -> String {
    hex_lower(&sha1_bytes(input))
}

pub fn hmac_sha1_hex(key: &[u8], data: &[u8]) -> String {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha1_bytes(key);
        k_block[..20].copy_from_slice(&hashed);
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
    let inner_hash = sha1_bytes(&inner);

    let mut outer = Vec::with_capacity(64 + 20);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    hex_lower(&sha1_bytes(&outer))
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

fn random_alnum(len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    const LIMIT: u8 = 248;
    let mut out = String::with_capacity(len);
    let mut buf = [0u8; 32];
    while out.len() < len {
        getrandom::fill(&mut buf).expect("OS CSPRNG unavailable");
        for &b in &buf {
            if b < LIMIT {
                out.push(ALPHABET[(b as usize) % ALPHABET.len()] as char);
                if out.len() == len {
                    break;
                }
            }
        }
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn normalize_path(path: &str) -> String {
    let p = path.replace('\\', "/");
    let mut out = String::with_capacity(p.len());
    let mut prev_slash = false;
    for ch in p.chars() {
        if ch == '/' {
            if !prev_slash {
                out.push('/');
            }
            prev_slash = true;
        } else {
            out.push(ch);
            prev_slash = false;
        }
    }
    out
}

/// WordPress `WP_Recovery_Mode_Cookie_Service`.
#[derive(Debug, Clone, Default)]
pub struct WpRecoveryModeCookieService {
    pub cookie_value: Option<String>,
    pub auth_key: String,
    pub auth_salt: String,
    pub last_set_expire: Option<i64>,
    pub cleared: bool,
}

impl WpRecoveryModeCookieService {
    pub fn new(auth_key: impl Into<String>, auth_salt: impl Into<String>) -> Self {
        Self {
            cookie_value: None,
            auth_key: auth_key.into(),
            auth_salt: auth_salt.into(),
            last_set_expire: None,
            cleared: false,
        }
    }

    /// `WP_Recovery_Mode_Cookie_Service::is_cookie_set()`.
    pub fn is_cookie_set(&self) -> bool {
        self.cookie_value.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// `WP_Recovery_Mode_Cookie_Service::set_cookie()`.
    pub fn set_cookie<C: HookContext>(&mut self, ctx: &mut C, now: i64) -> String {
        let value = self.generate_cookie(now, &random_alnum(20));
        let length = apply_filters(
            ctx,
            "recovery_mode_cookie_length",
            Value::Int(WEEK_IN_SECONDS),
            &[],
        )
        .to_int();
        self.last_set_expire = Some(now + length);
        self.cookie_value = Some(value.clone());
        self.cleared = false;
        value
    }

    /// `WP_Recovery_Mode_Cookie_Service::clear_cookie()`.
    pub fn clear_cookie(&mut self) {
        self.cookie_value = None;
        self.cleared = true;
    }

    /// `WP_Recovery_Mode_Cookie_Service::validate_cookie( $cookie = '' )`.
    pub fn validate_cookie<C: HookContext>(
        &self,
        ctx: &mut C,
        cookie: Option<&str>,
        now: i64,
    ) -> Result<bool, RecoveryError> {
        let raw = match cookie.filter(|s| !s.is_empty()) {
            Some(c) => c,
            None => match self.cookie_value.as_deref().filter(|s| !s.is_empty()) {
                Some(c) => c,
                None => return Err(RecoveryError::new("no_cookie", "No cookie present.")),
            },
        };
        let parts = self.parse_cookie(raw)?;
        let created_at_str = &parts[1];
        if created_at_str.is_empty() || !created_at_str.bytes().all(|b| b.is_ascii_digit()) {
            return Err(RecoveryError::new(
                "invalid_created_at",
                "Invalid cookie format.",
            ));
        }
        let created_at: i64 = created_at_str.parse().unwrap_or(0);
        let length = apply_filters(
            ctx,
            "recovery_mode_cookie_length",
            Value::Int(WEEK_IN_SECONDS),
            &[],
        )
        .to_int();
        if now > created_at.saturating_add(length) {
            return Err(RecoveryError::new("expired", "Cookie expired."));
        }
        let to_sign = format!("recovery_mode|{}|{}", created_at_str, parts[2]);
        let hashed = self.recovery_mode_hash(&to_sign);
        if !constant_time_eq(parts[3].as_bytes(), hashed.as_bytes()) {
            return Err(RecoveryError::new("signature_mismatch", "Invalid cookie."));
        }
        Ok(true)
    }

    /// `WP_Recovery_Mode_Cookie_Service::get_session_id_from_cookie( $cookie = '' )`.
    pub fn get_session_id_from_cookie(
        &self,
        cookie: Option<&str>,
    ) -> Result<String, RecoveryError> {
        let raw = match cookie.filter(|s| !s.is_empty()) {
            Some(c) => c,
            None => match self.cookie_value.as_deref().filter(|s| !s.is_empty()) {
                Some(c) => c,
                None => return Err(RecoveryError::new("no_cookie", "No cookie present.")),
            },
        };
        let parts = self.parse_cookie(raw)?;
        Ok(sha1_hex(parts[2].as_bytes()))
    }

    /// `WP_Recovery_Mode_Cookie_Service::parse_cookie( $cookie )`.
    pub fn parse_cookie(&self, cookie: &str) -> Result<[String; 4], RecoveryError> {
        let decoded_bytes = base64::engine::general_purpose::STANDARD
            .decode(cookie)
            .unwrap_or_default();
        let decoded = String::from_utf8_lossy(&decoded_bytes);
        let parts: Vec<&str> = decoded.split('|').collect();
        if parts.len() != 4 {
            return Err(RecoveryError::new(
                "invalid_format",
                "Invalid cookie format.",
            ));
        }
        Ok([
            parts[0].to_string(),
            parts[1].to_string(),
            parts[2].to_string(),
            parts[3].to_string(),
        ])
    }

    /// `WP_Recovery_Mode_Cookie_Service::generate_cookie()`.
    pub fn generate_cookie(&self, created_at: i64, random: &str) -> String {
        let to_sign = format!("recovery_mode|{created_at}|{random}");
        let signed = self.recovery_mode_hash(&to_sign);
        let payload = format!("{to_sign}|{signed}");
        base64::engine::general_purpose::STANDARD.encode(payload.as_bytes())
    }

    /// `WP_Recovery_Mode_Cookie_Service::recovery_mode_hash( $data )`.
    pub fn recovery_mode_hash(&self, data: &str) -> String {
        let secret = format!("{}{}", self.auth_key, self.auth_salt);
        hmac_sha1_hex(secret.as_bytes(), data.as_bytes())
    }
}

/// WordPress `WP_Recovery_Mode_Key_Service`.
#[derive(Debug, Clone)]
pub struct WpRecoveryModeKeyService {
    option_name: String,
}

impl Default for WpRecoveryModeKeyService {
    fn default() -> Self {
        Self {
            option_name: "recovery_keys".to_string(),
        }
    }
}

impl WpRecoveryModeKeyService {
    pub fn new() -> Self {
        Self::default()
    }

    /// `WP_Recovery_Mode_Key_Service::generate_recovery_mode_token()`.
    pub fn generate_recovery_mode_token(&self) -> String {
        random_alnum(22)
    }

    /// `WP_Recovery_Mode_Key_Service::generate_and_store_recovery_mode_key( $token )`.
    pub fn generate_and_store_recovery_mode_key<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        token: &str,
        now: i64,
    ) -> Result<String, OptionError> {
        let key = random_alnum(22);
        let mut records = self.get_keys(ctx)?;
        let mut rec = PhpArray::new();
        rec.insert(
            Key::String(b"hashed_key".to_vec()),
            Value::String(wp_fast_hash(key.as_bytes())),
        );
        rec.insert(Key::String(b"created_at".to_vec()), Value::Int(now));
        records.insert(
            Key::from_bytes(token.as_bytes().to_vec()),
            Value::Array(rec),
        );
        self.update_keys(ctx, records)?;
        do_action(
            ctx,
            "generate_recovery_mode_key",
            &[text(token), text(&key)],
        );
        Ok(key)
    }

    /// `WP_Recovery_Mode_Key_Service::validate_recovery_mode_key( $token, $key, $ttl )`.
    pub fn validate_recovery_mode_key<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        token: &str,
        key: &str,
        ttl: i64,
        now: i64,
    ) -> Result<Result<bool, RecoveryError>, OptionError> {
        let records = self.get_keys(ctx)?;
        let Some(record) = records.get_bytes(token.as_bytes()).cloned() else {
            return Ok(Err(RecoveryError::new(
                "token_not_found",
                "Recovery Mode not initialized.",
            )));
        };
        self.remove_key(ctx, token)?;

        let Value::Array(rec) = record else {
            return Ok(Err(RecoveryError::new(
                "invalid_recovery_key_format",
                "Invalid recovery key format.",
            )));
        };
        let (Some(Value::String(hashed_key)), Some(created_at_val)) =
            (rec.get_bytes(b"hashed_key"), rec.get_bytes(b"created_at"))
        else {
            return Ok(Err(RecoveryError::new(
                "invalid_recovery_key_format",
                "Invalid recovery key format.",
            )));
        };
        let created_at = created_at_val.to_int();
        if wp_verify_fast_hash(key.as_bytes(), hashed_key) != Some(true) {
            return Ok(Err(RecoveryError::new(
                "hash_mismatch",
                "Invalid recovery key.",
            )));
        }
        if now > created_at.saturating_add(ttl) {
            return Ok(Err(RecoveryError::new(
                "key_expired",
                "Recovery key expired.",
            )));
        }
        Ok(Ok(true))
    }

    /// `WP_Recovery_Mode_Key_Service::clean_expired_keys( $ttl )`.
    pub fn clean_expired_keys<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        ttl: i64,
        now: i64,
    ) -> Result<bool, OptionError> {
        let records = self.get_keys(ctx)?;
        let mut kept = PhpArray::new();
        for (k, v) in records.iter() {
            let valid = match v {
                Value::Array(rec) => rec
                    .get_bytes(b"created_at")
                    .is_some_and(|c| now <= c.to_int().saturating_add(ttl)),
                _ => false,
            };
            if valid {
                kept.insert(k.clone(), v.clone());
            }
        }
        self.update_keys(ctx, kept)
    }

    /// `WP_Recovery_Mode_Key_Service::remove_key( $token )`.
    pub fn remove_key<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        token: &str,
    ) -> Result<(), OptionError> {
        let mut records = self.get_keys(ctx)?;
        let k = Key::from_bytes(token.as_bytes().to_vec());
        if records.get(&k).is_none() {
            return Ok(());
        }
        records.remove(&k);
        let _ = self.update_keys(ctx, records)?;
        Ok(())
    }

    /// `WP_Recovery_Mode_Key_Service::get_keys()`.
    pub fn get_keys<C: OptionsWriteContext>(&self, ctx: &mut C) -> Result<PhpArray, OptionError> {
        match get_opt(ctx, &self.option_name, Some(Value::Array(PhpArray::new())))? {
            Value::Array(a) => Ok(a),
            _ => Ok(PhpArray::new()),
        }
    }

    /// `WP_Recovery_Mode_Key_Service::update_keys( array $keys )`.
    pub fn update_keys<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        keys: PhpArray,
    ) -> Result<bool, OptionError> {
        update_opt(
            ctx,
            &self.option_name,
            Value::Array(keys),
            &Value::Bool(false),
        )
    }
}

/// WordPress `WP_Recovery_Mode_Link_Service`.
#[derive(Debug, Clone)]
pub struct WpRecoveryModeLinkService {
    pub cookie_service: WpRecoveryModeCookieService,
    pub key_service: WpRecoveryModeKeyService,
    pub login_url: String,
}

impl WpRecoveryModeLinkService {
    pub const LOGIN_ACTION_ENTER: &'static str = "enter_recovery_mode";
    pub const LOGIN_ACTION_ENTERED: &'static str = "entered_recovery_mode";

    /// `WP_Recovery_Mode_Link_Service::__construct( $cookie_service, $key_service )`.
    pub fn new(
        cookie_service: WpRecoveryModeCookieService,
        key_service: WpRecoveryModeKeyService,
        login_url: impl Into<String>,
    ) -> Self {
        Self {
            cookie_service,
            key_service,
            login_url: login_url.into(),
        }
    }

    /// `WP_Recovery_Mode_Link_Service::generate_url()`.
    pub fn generate_url<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        now: i64,
    ) -> Result<String, OptionError> {
        let token = self.key_service.generate_recovery_mode_token();
        let key = self
            .key_service
            .generate_and_store_recovery_mode_key(ctx, &token, now)?;
        Ok(self.get_recovery_mode_begin_url(ctx, &token, &key))
    }

    /// `WP_Recovery_Mode_Link_Service::handle_begin_link( $ttl )`.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_begin_link<C: OptionsWriteContext>(
        &mut self,
        ctx: &mut C,
        pagenow: &str,
        action: Option<&str>,
        rm_token: Option<&str>,
        rm_key: Option<&str>,
        ttl: i64,
        now: i64,
    ) -> Result<Option<Result<String, RecoveryError>>, OptionError> {
        if pagenow != "wp-login.php" {
            return Ok(None);
        }
        let (Some(act), Some(tok), Some(key)) = (action, rm_token, rm_key) else {
            return Ok(None);
        };
        if act != Self::LOGIN_ACTION_ENTER {
            return Ok(None);
        }
        match self
            .key_service
            .validate_recovery_mode_key(ctx, tok, key, ttl, now)?
        {
            Err(e) => Ok(Some(Err(e))),
            Ok(_) => {
                self.cookie_service.set_cookie(ctx, now);
                let sep = if self.login_url.contains('?') {
                    '&'
                } else {
                    '?'
                };
                Ok(Some(Ok(format!(
                    "{}{}action={}",
                    self.login_url,
                    sep,
                    Self::LOGIN_ACTION_ENTERED
                ))))
            }
        }
    }

    /// `WP_Recovery_Mode_Link_Service::get_recovery_mode_begin_url( $token, $key )`.
    pub fn get_recovery_mode_begin_url<C: HookContext>(
        &self,
        ctx: &mut C,
        token: &str,
        key: &str,
    ) -> String {
        let sep = if self.login_url.contains('?') {
            '&'
        } else {
            '?'
        };
        let url = format!(
            "{}{}action={}&rm_token={}&rm_key={}",
            self.login_url,
            sep,
            Self::LOGIN_ACTION_ENTER,
            token,
            key
        );
        let filtered = apply_filters(
            ctx,
            "recovery_mode_begin_url",
            text(&url),
            &[text(token), text(key)],
        );
        String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned()
    }
}

/// WordPress `WP_Recovery_Mode_Email_Service`.
#[derive(Debug, Clone)]
pub struct WpRecoveryModeEmailService {
    pub link_service: WpRecoveryModeLinkService,
    pub wp_version: String,
    pub active_theme_name: String,
    pub active_theme_version: String,
    pub php_version: String,
}

impl WpRecoveryModeEmailService {
    pub const RATE_LIMIT_OPTION: &'static str = "recovery_mode_email_last_sent";

    /// `WP_Recovery_Mode_Email_Service::__construct( $link_service )`.
    pub fn new(link_service: WpRecoveryModeLinkService) -> Self {
        Self {
            link_service,
            wp_version: "7.2".into(),
            active_theme_name: "Twenty Twenty-One".into(),
            active_theme_version: "2.0".into(),
            php_version: "8.4.0".into(),
        }
    }

    /// `WP_Recovery_Mode_Email_Service::maybe_send_recovery_mode_email( $rate_limit, $error, $extension )`.
    pub fn maybe_send_recovery_mode_email<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        rate_limit: i64,
        extension: Option<&RecoveryExtension>,
        now: i64,
        send_ok: bool,
    ) -> Result<Result<bool, RecoveryError>, OptionError> {
        let last_sent = get_opt(ctx, Self::RATE_LIMIT_OPTION, Some(Value::Bool(false)))?;
        let last_ts = match last_sent {
            Value::Bool(false) | Value::Null => 0,
            other => other.to_int(),
        };
        if last_ts == 0 || now > last_ts.saturating_add(rate_limit) {
            update_opt(ctx, Self::RATE_LIMIT_OPTION, Value::Int(now), &Value::Null)?;
            let sent = self.send_recovery_mode_email(ctx, extension, now, send_ok)?;
            if sent {
                return Ok(Ok(true));
            }
            return Ok(Err(RecoveryError::new(
                "email_failed",
                "The email could not be sent.",
            )));
        }
        Ok(Err(RecoveryError::new(
            "email_sent_already",
            "A recovery link was already sent.",
        )))
    }

    /// `WP_Recovery_Mode_Email_Service::clear_rate_limit()`.
    pub fn clear_rate_limit<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
    ) -> Result<bool, OptionError> {
        delete_opt(ctx, Self::RATE_LIMIT_OPTION)
    }

    /// `WP_Recovery_Mode_Email_Service::send_recovery_mode_email( $rate_limit, $error, $extension )`.
    pub fn send_recovery_mode_email<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        extension: Option<&RecoveryExtension>,
        now: i64,
        send_ok: bool,
    ) -> Result<bool, OptionError> {
        let url = self.link_service.generate_url(ctx, now)?;
        let _cause = extension
            .map(|e| self.get_cause(e, &[]))
            .unwrap_or_default();
        let _support = apply_filters(
            ctx,
            "recovery_email_support_info",
            text("Please contact your host for assistance with investigating this issue further."),
            &[],
        );
        let debug = self.get_debug(extension, &[]);
        let _debug_filtered =
            apply_filters(ctx, "recovery_email_debug_info", Value::Array(debug), &[]);
        let to = self.get_recovery_mode_email_address(ctx, None)?;
        let mut email = PhpArray::new();
        email.insert(Key::String(b"to".to_vec()), text(&to));
        email.insert(
            Key::String(b"subject".to_vec()),
            text("[%s] Your Site is Experiencing a Technical Issue"),
        );
        email.insert(Key::String(b"message".to_vec()), text("Howdy!"));
        email.insert(Key::String(b"headers".to_vec()), text(""));
        email.insert(Key::String(b"attachments".to_vec()), text(""));
        let _email = apply_filters(
            ctx,
            "recovery_mode_email",
            Value::Array(email),
            &[text(&url)],
        );
        Ok(send_ok)
    }

    /// `WP_Recovery_Mode_Email_Service::get_recovery_mode_email_address()`.
    pub fn get_recovery_mode_email_address<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        override_email: Option<&str>,
    ) -> Result<String, OptionError> {
        if let Some(addr) = override_email.filter(|s| s.contains('@')) {
            return Ok(addr.to_string());
        }
        let v = get_opt(ctx, "admin_email", Some(text("")))?;
        Ok(String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
    }

    /// `WP_Recovery_Mode_Email_Service::get_cause( $extension )`.
    pub fn get_cause(
        &self,
        extension: &RecoveryExtension,
        plugins: &[(String, String, String)],
    ) -> String {
        if extension.kind == "plugin" {
            let name = self
                .get_plugin(extension, plugins)
                .map(|(n, _)| n)
                .unwrap_or_else(|| extension.slug.clone());
            format!("In this case, WordPress caught an error with one of your plugins, {name}.")
        } else {
            format!(
                "In this case, WordPress caught an error with your theme, {}.",
                extension.slug
            )
        }
    }

    /// `WP_Recovery_Mode_Email_Service::get_plugin( $extension )`.
    /// Each entry in `plugins` is `(file_path, name, version)`.
    pub fn get_plugin(
        &self,
        extension: &RecoveryExtension,
        plugins: &[(String, String, String)],
    ) -> Option<(String, String)> {
        let main_file = format!("{}/{}.php", extension.slug, extension.slug);
        if let Some((_, name, ver)) = plugins.iter().find(|(f, _, _)| f == &main_file) {
            return Some((name.clone(), ver.clone()));
        }
        let prefix = format!("{}/", extension.slug);
        plugins
            .iter()
            .find(|(f, _, _)| f.starts_with(&prefix) || f == &extension.slug)
            .map(|(_, name, ver)| (name.clone(), ver.clone()))
    }

    /// `WP_Recovery_Mode_Email_Service::get_debug( $extension )`.
    pub fn get_debug(
        &self,
        extension: Option<&RecoveryExtension>,
        plugins: &[(String, String, String)],
    ) -> PhpArray {
        let mut debug = PhpArray::new();
        debug.insert(
            Key::String(b"wp".to_vec()),
            text(&format!("WordPress version {}", self.wp_version)),
        );
        debug.insert(
            Key::String(b"theme".to_vec()),
            text(&format!(
                "Active theme: {} (version {})",
                self.active_theme_name, self.active_theme_version
            )),
        );
        if let Some(ext) = extension
            && let Some((name, ver)) = self.get_plugin(ext, plugins)
        {
            debug.insert(
                Key::String(b"plugin".to_vec()),
                text(&format!("Current plugin: {name} (version {ver})")),
            );
        }
        debug.insert(
            Key::String(b"php".to_vec()),
            text(&format!("PHP version {}", self.php_version)),
        );
        debug
    }
}

/// WordPress `WP_Recovery_Mode`.
#[derive(Debug, Clone)]
pub struct WpRecoveryMode {
    pub cookie_service: WpRecoveryModeCookieService,
    pub key_service: WpRecoveryModeKeyService,
    pub link_service: WpRecoveryModeLinkService,
    pub email_service: WpRecoveryModeEmailService,
    is_initialized: bool,
    is_active: bool,
    session_id: String,
    pub wp_plugin_dir: String,
    pub wp_theme_directories: Vec<String>,
    pub is_multisite: bool,
    pub is_protected_endpoint: bool,
}

impl WpRecoveryMode {
    pub const EXIT_ACTION: &'static str = "exit_recovery_mode";

    /// `WP_Recovery_Mode::__construct()`.
    pub fn new(
        auth_key: impl Into<String>,
        auth_salt: impl Into<String>,
        login_url: impl Into<String>,
    ) -> Self {
        let cookie_service = WpRecoveryModeCookieService::new(auth_key, auth_salt);
        let key_service = WpRecoveryModeKeyService::new();
        let link_service =
            WpRecoveryModeLinkService::new(cookie_service.clone(), key_service.clone(), login_url);
        let email_service = WpRecoveryModeEmailService::new(link_service.clone());
        Self {
            cookie_service,
            key_service,
            link_service,
            email_service,
            is_initialized: false,
            is_active: false,
            session_id: String::new(),
            wp_plugin_dir: String::new(),
            wp_theme_directories: Vec::new(),
            is_multisite: false,
            is_protected_endpoint: false,
        }
    }

    /// `WP_Recovery_Mode::initialize()`.
    pub fn initialize<C: HookContext>(
        &mut self,
        ctx: &mut C,
        forced_session_id: Option<&str>,
        now: i64,
    ) -> Result<(), RecoveryError> {
        self.is_initialized = true;
        if let Some(sid) = forced_session_id {
            self.is_active = true;
            self.session_id = sid.to_string();
            return Ok(());
        }
        if self.cookie_service.is_cookie_set() {
            return self.handle_cookie(ctx, now);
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

    /// `WP_Recovery_Mode::handle_error( array $error )`.
    pub fn handle_error<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        error_file: Option<&str>,
        network_plugins: &[String],
        now: i64,
        headers_sent: bool,
    ) -> Result<Result<bool, RecoveryError>, OptionError> {
        let Some(ext) = self.get_extension_for_error(error_file) else {
            return Ok(Err(RecoveryError::new(
                "invalid_source",
                "Error not caused by a plugin or theme.",
            )));
        };
        if self.is_network_plugin(&ext, network_plugins) {
            return Ok(Err(RecoveryError::new(
                "invalid_source",
                "Error not caused by a plugin or theme.",
            )));
        }
        if !self.is_active() {
            if !self.is_protected_endpoint {
                return Ok(Err(RecoveryError::new(
                    "non_protected_endpoint",
                    "Error occurred on a non-protected endpoint.",
                )));
            }
            let rate = self.get_email_rate_limit(ctx);
            return self.email_service.maybe_send_recovery_mode_email(
                ctx,
                rate,
                Some(&ext),
                now,
                true,
            );
        }
        if !self.store_error(ctx, error_file, Value::Array(PhpArray::new()))? {
            return Ok(Err(RecoveryError::new(
                "storage_error",
                "Failed to store the error.",
            )));
        }
        if headers_sent {
            return Ok(Ok(true));
        }
        let _redirect = self.redirect_protected(false, "example.com", "/wp-admin/");
        Ok(Ok(true))
    }

    /// `WP_Recovery_Mode::exit_recovery_mode()`.
    pub fn exit_recovery_mode<C: OptionsWriteContext>(
        &mut self,
        ctx: &mut C,
    ) -> Result<bool, OptionError> {
        if !self.is_active() {
            return Ok(false);
        }
        let _ = self.email_service.clear_rate_limit(ctx)?;
        self.cookie_service.clear_cookie();
        let plugins =
            wprs_options::class_wp_paused_extensions_storage::WpPausedExtensionsStorage::new(
                "plugin",
            )
            .with_recovery_session(true, &self.session_id);
        let themes =
            wprs_options::class_wp_paused_extensions_storage::WpPausedExtensionsStorage::new(
                "theme",
            )
            .with_recovery_session(true, &self.session_id);
        let _ = plugins.delete_all(ctx)?;
        let _ = themes.delete_all(ctx)?;
        Ok(true)
    }

    /// `WP_Recovery_Mode::handle_exit_recovery_mode()`.
    pub fn handle_exit_recovery_mode<C: OptionsWriteContext>(
        &mut self,
        ctx: &mut C,
        action: Option<&str>,
        nonce_valid: bool,
        redirect_to: &str,
    ) -> Result<Result<Option<String>, RecoveryError>, OptionError> {
        if !self.is_active() {
            return Ok(Ok(Some(redirect_to.to_string())));
        }
        if action != Some(Self::EXIT_ACTION) {
            return Ok(Ok(None));
        }
        if !nonce_valid {
            return Ok(Err(RecoveryError::new(
                "expired_nonce",
                "Exit recovery mode link expired.",
            )));
        }
        self.exit_recovery_mode(ctx)?;
        Ok(Ok(Some(redirect_to.to_string())))
    }

    /// `WP_Recovery_Mode::clean_expired_keys()`.
    pub fn clean_expired_keys<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        now: i64,
    ) -> Result<bool, OptionError> {
        let ttl = self.get_link_ttl(ctx);
        self.key_service.clean_expired_keys(ctx, ttl, now)
    }

    /// `WP_Recovery_Mode::handle_cookie()`.
    pub fn handle_cookie<C: HookContext>(
        &mut self,
        ctx: &mut C,
        now: i64,
    ) -> Result<(), RecoveryError> {
        if let Err(e) = self.cookie_service.validate_cookie(ctx, None, now) {
            self.cookie_service.clear_cookie();
            return Err(e);
        }
        match self.cookie_service.get_session_id_from_cookie(None) {
            Err(e) => {
                self.cookie_service.clear_cookie();
                Err(e)
            }
            Ok(sid) => {
                self.is_active = true;
                self.session_id = sid;
                Ok(())
            }
        }
    }

    /// `WP_Recovery_Mode::get_email_rate_limit()`.
    pub fn get_email_rate_limit<C: HookContext>(&self, ctx: &mut C) -> i64 {
        apply_filters(
            ctx,
            "recovery_mode_email_rate_limit",
            Value::Int(DAY_IN_SECONDS),
            &[],
        )
        .to_int()
    }

    /// `WP_Recovery_Mode::get_link_ttl()`.
    pub fn get_link_ttl<C: HookContext>(&self, ctx: &mut C) -> i64 {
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

    /// `WP_Recovery_Mode::get_extension_for_error( $error )`.
    pub fn get_extension_for_error(&self, error_file: Option<&str>) -> Option<RecoveryExtension> {
        let raw_file = error_file?;
        if self.wp_plugin_dir.is_empty() {
            return None;
        }
        let error_file = normalize_path(raw_file);
        let plugin_dir = normalize_path(&self.wp_plugin_dir);
        if error_file.starts_with(&plugin_dir) {
            let stripped = error_file.replace(&format!("{plugin_dir}/"), "");
            let slug = stripped.split('/').next().unwrap_or("").to_string();
            return Some(RecoveryExtension {
                kind: "plugin".into(),
                slug,
            });
        }
        for dir in &self.wp_theme_directories {
            let norm = normalize_path(dir);
            if error_file.starts_with(&norm) {
                let stripped = error_file.replace(&format!("{norm}/"), "");
                let slug = stripped.split('/').next().unwrap_or("").to_string();
                return Some(RecoveryExtension {
                    kind: "theme".into(),
                    slug,
                });
            }
        }
        None
    }

    /// `WP_Recovery_Mode::is_network_plugin( $extension )`.
    pub fn is_network_plugin(
        &self,
        extension: &RecoveryExtension,
        network_plugins: &[String],
    ) -> bool {
        if extension.kind != "plugin" || !self.is_multisite {
            return false;
        }
        let prefix = format!("{}/", extension.slug);
        network_plugins.iter().any(|p| p.starts_with(&prefix))
    }

    /// `WP_Recovery_Mode::store_error( $error )`.
    pub fn store_error<C: OptionsWriteContext>(
        &self,
        ctx: &mut C,
        error_file: Option<&str>,
        error: Value,
    ) -> Result<bool, OptionError> {
        let Some(ext) = self.get_extension_for_error(error_file) else {
            return Ok(false);
        };
        if !matches!(ext.kind.as_str(), "plugin" | "theme") {
            return Ok(false);
        }
        let storage =
            wprs_options::class_wp_paused_extensions_storage::WpPausedExtensionsStorage::new(
                &ext.kind,
            )
            .with_recovery_session(self.is_active, &self.session_id);
        storage.set(ctx, &ext.slug, error)
    }

    /// `WP_Recovery_Mode::redirect_protected()`.
    pub fn redirect_protected(&self, is_ssl: bool, http_host: &str, request_uri: &str) -> String {
        let scheme = if is_ssl { "https://" } else { "http://" };
        format!("{scheme}{http_host}{request_uri}")
    }
}
