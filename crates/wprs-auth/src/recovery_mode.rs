//! Direct ports of `wp-includes/class-wp-recovery-mode-key-service.php`
//! and `wp-includes/class-wp-recovery-mode-link-service.php` (WordPress 7.1.4).

use crate::fast_hash::{wp_fast_hash, wp_verify_fast_hash};
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_options::{OptionError, OptionsContext, OptionsWriteContext};
use wprs_php::{Key, PhpArray, Value};

const ALPHANUM: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn wp_error(code: &str, message: &str) -> Value {
    let mut errors = PhpArray::new();
    let mut msgs = PhpArray::new();
    msgs.insert(Key::Int(0), text(message));
    errors.insert(key(code), Value::Array(msgs));
    let mut props = PhpArray::new();
    props.insert(key("errors"), Value::Array(errors));
    props.insert(key("error_data"), Value::Array(PhpArray::new()));
    Value::Object {
        class: "WP_Error".into(),
        properties: props,
    }
}

fn is_wp_error(v: &Value) -> bool {
    matches!(v, Value::Object { class, .. } if class == "WP_Error")
}

fn random_alnum(len: usize) -> String {
    const LIMIT: u8 = 248;
    let mut out = String::with_capacity(len);
    let mut buf = [0u8; 32];
    while out.len() < len {
        getrandom::fill(&mut buf).expect("OS CSPRNG unavailable");
        for &b in &buf {
            if b < LIMIT {
                out.push(ALPHANUM[(b as usize) % ALPHANUM.len()] as char);
                if out.len() == len {
                    break;
                }
            }
        }
    }
    out
}

/// `wp-includes/class-wp-recovery-mode-key-service.php::WP_Recovery_Mode_Key_Service`.
#[derive(Clone, Debug)]
pub struct WpRecoveryModeKeyService {
    option_name: String,
}

impl Default for WpRecoveryModeKeyService {
    fn default() -> Self {
        Self::new()
    }
}

impl WpRecoveryModeKeyService {
    pub fn new() -> Self {
        Self {
            option_name: "recovery_keys".to_string(),
        }
    }

    /// `WP_Recovery_Mode_Key_Service::generate_recovery_mode_token()`.
    pub fn generate_recovery_mode_token(&self) -> String {
        random_alnum(22)
    }

    /// `WP_Recovery_Mode_Key_Service::generate_and_store_recovery_mode_key( $token )`.
    pub fn generate_and_store_recovery_mode_key<C: OptionsWriteContext + HookContext>(
        &self,
        ctx: &mut C,
        token: &str,
        now: i64,
    ) -> Result<String, OptionError> {
        let plain_key = random_alnum(22);
        let mut records = self.get_keys(ctx)?;
        let mut rec = PhpArray::new();
        rec.insert(
            key("hashed_key"),
            Value::String(wp_fast_hash(plain_key.as_bytes())),
        );
        rec.insert(key("created_at"), Value::Int(now));
        records.insert(key(token), Value::Array(rec));
        self.update_keys(ctx, records)?;
        do_action(
            ctx,
            "generate_recovery_mode_key",
            &[text(token), text(&plain_key)],
        );
        Ok(plain_key)
    }

    /// `WP_Recovery_Mode_Key_Service::validate_recovery_mode_key( $token, $key, $ttl )`.
    pub fn validate_recovery_mode_key<C: OptionsWriteContext + HookContext>(
        &self,
        ctx: &mut C,
        token: &str,
        plain_key: &str,
        ttl: i64,
        now: i64,
    ) -> Result<Value, OptionError> {
        let records = self.get_keys(ctx)?;
        let Some(record) = records.get_bytes(token.as_bytes()).cloned() else {
            return Ok(wp_error(
                "token_not_found",
                "Recovery Mode not initialized.",
            ));
        };
        self.remove_key(ctx, token)?;

        let Value::Array(rec_arr) = record else {
            return Ok(wp_error(
                "invalid_recovery_key_format",
                "Invalid recovery key format.",
            ));
        };
        let (Some(hashed_val), Some(created_val)) = (
            rec_arr.get_bytes(b"hashed_key"),
            rec_arr.get_bytes(b"created_at"),
        ) else {
            return Ok(wp_error(
                "invalid_recovery_key_format",
                "Invalid recovery key format.",
            ));
        };
        let hashed_bytes = hashed_val.to_string_bytes();
        let created_at = created_val.to_int();

        if wp_verify_fast_hash(plain_key.as_bytes(), &hashed_bytes) != Some(true) {
            return Ok(wp_error("hash_mismatch", "Invalid recovery key."));
        }
        if now > created_at.saturating_add(ttl) {
            return Ok(wp_error("key_expired", "Recovery key expired."));
        }
        Ok(Value::Bool(true))
    }

    /// `WP_Recovery_Mode_Key_Service::clean_expired_keys( $ttl )`.
    pub fn clean_expired_keys<C: OptionsWriteContext + HookContext>(
        &self,
        ctx: &mut C,
        ttl: i64,
        now: i64,
    ) -> Result<(), OptionError> {
        let mut records = self.get_keys(ctx)?;
        let expired: Vec<Key> = records
            .iter()
            .filter_map(|(k, v)| {
                let keep = match v {
                    Value::Array(rec) => rec
                        .get_bytes(b"created_at")
                        .is_some_and(|c| now <= c.to_int() + ttl),
                    _ => false,
                };
                if keep { None } else { Some(k.clone()) }
            })
            .collect();
        for k in expired {
            records.remove(&k);
        }
        let _ = self.update_keys(ctx, records)?;
        Ok(())
    }

    /// `WP_Recovery_Mode_Key_Service::remove_key( $token )`.
    pub fn remove_key<C: OptionsWriteContext + HookContext>(
        &self,
        ctx: &mut C,
        token: &str,
    ) -> Result<(), OptionError> {
        let mut records = self.get_keys(ctx)?;
        if records.get_bytes(token.as_bytes()).is_none() {
            return Ok(());
        }
        records.remove(&key(token));
        let _ = self.update_keys(ctx, records)?;
        Ok(())
    }

    /// `WP_Recovery_Mode_Key_Service::get_keys()`.
    pub fn get_keys<C: OptionsContext + HookContext>(
        &self,
        ctx: &mut C,
    ) -> Result<PhpArray, OptionError> {
        match wprs_options::get(ctx, &self.option_name, Some(Value::Array(PhpArray::new())))? {
            Value::Array(a) => Ok(a),
            _ => Ok(PhpArray::new()),
        }
    }

    /// `WP_Recovery_Mode_Key_Service::update_keys( $keys )`.
    pub fn update_keys<C: OptionsWriteContext + HookContext>(
        &self,
        ctx: &mut C,
        keys: PhpArray,
    ) -> Result<bool, OptionError> {
        wprs_options::update(
            ctx,
            &self.option_name,
            Value::Array(keys),
            &Value::Bool(false),
        )
    }
}

/// Outcome of `WP_Recovery_Mode_Link_Service::handle_begin_link()`.
#[derive(Clone, Debug, PartialEq)]
pub enum HandleBeginOutcome {
    Ignored,
    Die(Value),
    Redirect(String),
}

/// `wp-includes/class-wp-recovery-mode-link-service.php::WP_Recovery_Mode_Link_Service`.
#[derive(Clone, Debug)]
pub struct WpRecoveryModeLinkService {
    pub key_service: WpRecoveryModeKeyService,
}

impl WpRecoveryModeLinkService {
    pub const LOGIN_ACTION_ENTER: &'static str = "enter_recovery_mode";
    pub const LOGIN_ACTION_ENTERED: &'static str = "entered_recovery_mode";

    /// `WP_Recovery_Mode_Link_Service::__construct( $cookie_service, $key_service )`.
    pub fn new(key_service: WpRecoveryModeKeyService) -> Self {
        Self { key_service }
    }

    /// `WP_Recovery_Mode_Link_Service::generate_url()`.
    pub fn generate_url<C: OptionsWriteContext + HookContext>(
        &self,
        ctx: &mut C,
        login_url: &str,
        now: i64,
    ) -> Result<String, OptionError> {
        let token = self.key_service.generate_recovery_mode_token();
        let plain_key = self
            .key_service
            .generate_and_store_recovery_mode_key(ctx, &token, now)?;
        Ok(self.get_recovery_mode_begin_url(ctx, login_url, &token, &plain_key))
    }

    /// `WP_Recovery_Mode_Link_Service::get_recovery_mode_begin_url( $token, $key )`.
    pub fn get_recovery_mode_begin_url<C: HookContext>(
        &self,
        ctx: &mut C,
        login_url: &str,
        token: &str,
        plain_key: &str,
    ) -> String {
        let sep = if login_url.contains('?') { '&' } else { '?' };
        let url = format!(
            "{login_url}{sep}action={}&rm_token={token}&rm_key={plain_key}",
            Self::LOGIN_ACTION_ENTER
        );
        let filtered = apply_filters(
            ctx,
            "recovery_mode_begin_url",
            text(&url),
            &[text(token), text(plain_key)],
        );
        String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned()
    }

    /// `WP_Recovery_Mode_Link_Service::handle_begin_link( $ttl )`.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_begin_link<C: OptionsWriteContext + HookContext>(
        &self,
        ctx: &mut C,
        pagenow: &str,
        action: Option<&str>,
        rm_token: Option<&str>,
        rm_key: Option<&str>,
        ttl: i64,
        now: i64,
        login_url: &str,
    ) -> Result<HandleBeginOutcome, OptionError> {
        if pagenow != "wp-login.php" {
            return Ok(HandleBeginOutcome::Ignored);
        }
        let (Some(act), Some(tok), Some(k)) = (action, rm_token, rm_key) else {
            return Ok(HandleBeginOutcome::Ignored);
        };
        if act != Self::LOGIN_ACTION_ENTER {
            return Ok(HandleBeginOutcome::Ignored);
        }
        let validated = self
            .key_service
            .validate_recovery_mode_key(ctx, tok, k, ttl, now)?;
        if is_wp_error(&validated) {
            return Ok(HandleBeginOutcome::Die(validated));
        }
        let sep = if login_url.contains('?') { '&' } else { '?' };
        let redirect = format!("{login_url}{sep}action={}", Self::LOGIN_ACTION_ENTERED);
        Ok(HandleBeginOutcome::Redirect(redirect))
    }
}
