//! Transient API port from pinned wp-includes/option.php. The default cache is
//! request-owned; a process-wide backend and expiry policy remain separate work.
use super::{
    OptionError, OptionsWriteContext, add, delete as delete_option, get as get_option, has_key,
    load_all_projected, prime, string, update,
};
use wprs_hooks::{apply_filters, do_action};
use wprs_php::Value;

pub trait TransientContext: OptionsWriteContext {
    fn unix_time(&self) -> Result<i64, OptionError>;
}
pub(super) fn invalid_key(_: wprs_cache::InvalidKey) -> OptionError {
    OptionError::Unsupported("invalid transient key diagnostic adapter")
}

/// PHP comparison used by option.php::get_transient for timeout < time().
/// String/number comparison follows PHP 8's numeric-string classification.
pub(super) fn expired(value: &Value, now: i64) -> Result<bool, OptionError> {
    Ok(match value {
        Value::Bool(value) => !value && now != 0,
        Value::Null => now != 0,
        Value::Int(value) => *value < now,
        Value::Float(value) => *value < now as f64,
        Value::String(bytes) => match value.numeric_value() {
            Some(Value::Int(value)) => value < now,
            Some(Value::Float(value)) => value < now as f64,
            _ => bytes.as_slice() < now.to_string().as_bytes(),
        },
        Value::Array(_) => false,
        Value::Object { .. } => {
            return Err(OptionError::Unsupported(
                "object timeout comparison diagnostic adapter",
            ));
        }
    })
}
pub(super) fn timeout<C: TransientContext>(
    ctx: &C,
    expiration: &Value,
) -> Result<Value, OptionError> {
    let now = ctx.unix_time()?;
    let number = match expiration {
        Value::Bool(value) => Value::Int(i64::from(*value)),
        Value::Null => Value::Int(0),
        value => value.numeric_value().ok_or(OptionError::Unsupported(
            "non-numeric expiration diagnostic adapter",
        ))?,
    };
    Ok(match number {
        Value::Int(value) => now
            .checked_add(value)
            .map(Value::Int)
            .unwrap_or(Value::Float(now as f64 + value as f64)),
        Value::Float(value) => Value::Float(now as f64 + value),
        _ => unreachable!("numeric expiration"),
    })
}

/// wp-includes/option.php::get_transient, including lazy deletion of both rows.
pub fn get<C: TransientContext>(ctx: &mut C, name: &str) -> Result<Value, OptionError> {
    let transient = string(name.as_bytes());
    let pre = apply_filters(
        ctx,
        &format!("pre_transient_{name}"),
        Value::Bool(false),
        std::slice::from_ref(&transient),
    );
    if pre != Value::Bool(false) {
        return Ok(pre);
    }
    let flags = ctx.option_flags();
    let value = if flags.installing || flags.external_cache {
        ctx.cache()
            .get(&transient, b"transient", false)
            .map_err(invalid_key)?
            .value
    } else {
        let option = format!("_transient_{name}");
        let in_all = load_all_projected(ctx, false, |all| has_key(&all, option.as_bytes()))?;
        let mut value = None;
        if !in_all {
            let timeout_name = format!("_transient_timeout_{name}");
            prime(ctx, &[&option, &timeout_name])?;
            let expires = get_option(ctx, &timeout_name, None)?;
            if expires != Value::Bool(false) && expired(&expires, ctx.unix_time()?)? {
                delete_option(ctx, &option)?;
                delete_option(ctx, &timeout_name)?;
                value = Some(Value::Bool(false));
            }
        }
        match value {
            Some(value) => value,
            None => get_option(ctx, &option, None)?,
        }
    };
    Ok(apply_filters(
        ctx,
        &format!("transient_{name}"),
        value,
        &[transient],
    ))
}

/// wp-includes/option.php::delete_transient. A missing value keeps its orphaned
/// timeout row, matching the source's conditional timeout deletion.
pub fn delete<C: TransientContext>(ctx: &mut C, name: &str) -> Result<bool, OptionError> {
    let transient = string(name.as_bytes());
    do_action(
        ctx,
        &format!("delete_transient_{name}"),
        std::slice::from_ref(&transient),
    );
    let flags = ctx.option_flags();
    let deleted = if flags.installing || flags.external_cache {
        ctx.cache()
            .delete(&transient, b"transient")
            .map_err(invalid_key)?
    } else {
        let deleted = delete_option(ctx, &format!("_transient_{name}"))?;
        if deleted {
            delete_option(ctx, &format!("_transient_timeout_{name}"))?;
        }
        deleted
    };
    if deleted {
        do_action(ctx, "deleted_transient", &[transient]);
    }
    Ok(deleted)
}

/// wp-includes/option.php::set_transient. Recreate an unexpired value when adding
/// its first timeout, preserve existing timeouts when expiration is omitted,
/// and keep typed immediate cache values through the option API.
pub fn set<C: TransientContext>(
    ctx: &mut C,
    name: &str,
    value: Value,
    expiration: &Value,
) -> Result<bool, OptionError> {
    if ctx.hooks().has("setted_transient", None, None).to_bool() {
        return Err(OptionError::Unsupported(
            "deprecated transient hook diagnostic adapter",
        ));
    }
    let transient = string(name.as_bytes());
    let expiration = Value::Int(expiration.to_int());
    let value = apply_filters(
        ctx,
        &format!("pre_set_transient_{name}"),
        value,
        &[expiration.clone(), transient.clone()],
    );
    let expiration = apply_filters(
        ctx,
        &format!("expiration_of_transient_{name}"),
        expiration,
        &[value.clone(), transient.clone()],
    );
    let flags = ctx.option_flags();
    let result = if flags.installing || flags.external_cache {
        ctx.cache()
            .set(&transient, value.clone(), b"transient", expiration.to_int())
            .map_err(invalid_key)?
    } else {
        let option = format!("_transient_{name}");
        let timeout_name = format!("_transient_timeout_{name}");
        prime(ctx, &[&option, &timeout_name])?;
        if get_option(ctx, &option, None)? == Value::Bool(false) {
            if expiration.to_bool() {
                let expires = timeout(ctx, &expiration)?;
                add(ctx, &timeout_name, expires, &Value::Bool(false))?;
            }
            add(
                ctx,
                &option,
                value.clone(),
                &Value::Bool(!expiration.to_bool()),
            )?
        } else if expiration.to_bool()
            && get_option(ctx, &timeout_name, None)? == Value::Bool(false)
        {
            delete_option(ctx, &option)?;
            let expires = timeout(ctx, &expiration)?;
            add(ctx, &timeout_name, expires, &Value::Bool(false))?;
            add(ctx, &option, value.clone(), &Value::Bool(false))?
        } else {
            if expiration.to_bool() {
                let expires = timeout(ctx, &expiration)?;
                update(ctx, &timeout_name, expires, &Value::Null)?;
            }
            update(ctx, &option, value.clone(), &Value::Null)?
        }
    };
    if result {
        do_action(
            ctx,
            &format!("set_transient_{name}"),
            &[value.clone(), expiration.clone(), transient.clone()],
        );
        do_action(ctx, "set_transient", &[transient, value, expiration]);
    }
    Ok(result)
}

/// Bulk cleanup uses SQL joins rather than get/delete APIs and deliberately does
/// not invalidate option/object caches or fire per-transient hooks.
pub trait TransientCleanupContext: TransientContext {
    fn delete_expired_rows(&mut self, site: bool, before: i64) -> Result<(), OptionError>;
    /// Multisite cleanup of expired `_site_transient_*` rows in `{base_prefix}sitemeta`.
    fn delete_expired_sitemeta_rows(&mut self, _before: i64) -> Result<(), OptionError> {
        Ok(())
    }
}

/// option.php::delete_expired_transients. External-cache bypass precedes
/// clock/SQL access. Both source SQL statements are attempted; a database
/// failure is reported after the second statement, without rollback.
pub fn delete_expired<C: TransientCleanupContext>(
    ctx: &mut C,
    force_db: bool,
) -> Result<(), OptionError> {
    let flags = ctx.option_flags();
    if !force_db && flags.external_cache {
        return Ok(());
    }
    let before = ctx.unix_time()?;
    let ordinary = ctx.delete_expired_rows(false, before);
    let before = ctx.unix_time()?;
    let site = if flags.multisite {
        ctx.delete_expired_sitemeta_rows(before)
    } else {
        ctx.delete_expired_rows(true, before)
    };
    ordinary.and(site)
}
