//! Multi-currency exchange rate storage, active currency resolution, conversion, and formatting.

use crate::money::{CurrencyPosition, currency_info};
use crate::schema::{ensure_schema, insert_returning_id, row_bool, row_i64, row_str, sql_str};
use crate::settings::CommerceSettings;
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use wprs_sdk::PluginHost;

/// Process-wide cache of currency exchange rates keyed by table prefix inside `host_shared_state()`.
#[derive(Default)]
struct CurrenciesCache {
    by_prefix: RwLock<Vec<(String, Arc<Vec<CurrencyRate>>)>>,
}

/// Invalidate cached currency exchange rates for the current site's table prefix.
pub fn invalidate_currencies_cache<C: PluginHost>(cx: &C) {
    let cache = cx.host_shared_state().get_or_init(CurrenciesCache::default);
    let prefix = cx.host_table_prefix();
    let mut guard = cache.by_prefix.write().unwrap_or_else(|e| e.into_inner());
    guard.retain(|(p, _)| p != &prefix);
}

fn cached_currencies<C: PluginHost>(cx: &mut C) -> Result<Arc<Vec<CurrencyRate>>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let cache = cx.host_shared_state().get_or_init(CurrenciesCache::default);
    if let Ok(guard) = cache.by_prefix.read()
        && let Some((_, rates)) = guard.iter().find(|(pref, _)| pref == &p)
    {
        return Ok(Arc::clone(rates));
    }
    let rows = cx.host_db_query(&format!("SELECT * FROM {p}wc_currencies ORDER BY id ASC"))?;
    let rates = Arc::new(rows.iter().map(parse_currency_row).collect());
    {
        let mut guard = cache.by_prefix.write().unwrap_or_else(|e| e.into_inner());
        if let Some((_, slot)) = guard.iter_mut().find(|(pref, _)| pref == &p) {
            *slot = Arc::clone(&rates);
        } else {
            guard.push((p, Arc::clone(&rates)));
        }
    }
    Ok(rates)
}

/// Cookie storing the shopper's selected storefront currency code (e.g. `"EUR"`).
pub const CURRENCY_COOKIE: &str = "wprs_wc_currency";

const CURRENCY_COOKIE_TTL_SECS: u64 = 60 * 60 * 24 * 30;

/// Stored currency exchange rate entry in `{prefix}wc_currencies`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CurrencyRate {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub symbol: String,
    /// Exchange rate scaled by `10_000` relative to the store's base currency (`10_000` = `1.0000`).
    pub rate_x10000: i64,
    pub enabled: bool,
}

fn parse_currency_row(r: &HashMap<String, Option<String>>) -> CurrencyRate {
    CurrencyRate {
        id: row_i64(r, "id").unwrap_or(0),
        code: row_str(r, "code"),
        name: row_str(r, "name"),
        symbol: row_str(r, "symbol"),
        rate_x10000: row_i64(r, "rate_x10000").unwrap_or(10_000),
        enabled: row_bool(r, "enabled"),
    }
}

fn normalize_currency_code(code: &str) -> String {
    code.trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Build the store's base currency rate entry (`rate_x10000 = 10_000`).
pub fn base_currency_rate(settings: &CommerceSettings) -> CurrencyRate {
    let info = currency_info(&settings.currency);
    let norm = normalize_currency_code(&settings.currency);
    let code = if norm.is_empty() {
        info.code.to_owned()
    } else {
        norm
    };
    CurrencyRate {
        id: 0,
        code,
        name: info.name.to_owned(),
        symbol: info.symbol.to_owned(),
        rate_x10000: 10_000,
        enabled: true,
    }
}

/// List all configured currencies from `{p}wc_currencies` (cached in-process).
pub fn list_currencies<C: PluginHost>(cx: &mut C) -> Result<Vec<CurrencyRate>, String> {
    Ok((*cached_currencies(cx)?).clone())
}

/// Look up a single currency by ISO code (case-insensitive, served from in-process cache).
pub fn get_currency<C: PluginHost>(cx: &mut C, code: &str) -> Result<Option<CurrencyRate>, String> {
    let norm = normalize_currency_code(code);
    if norm.is_empty() {
        return Ok(None);
    }
    let rates = cached_currencies(cx)?;
    Ok(rates.iter().find(|r| r.code == norm).cloned())
}

/// Insert or update a currency entry keyed by its normalized ISO `code`.
pub fn upsert_currency<C: PluginHost>(
    cx: &mut C,
    mut currency: CurrencyRate,
) -> Result<CurrencyRate, String> {
    ensure_schema(cx)?;
    currency.code = normalize_currency_code(&currency.code);
    if currency.code.is_empty() {
        return Err("Currency code is required".into());
    }
    let info = currency_info(&currency.code);
    if currency.name.trim().is_empty() {
        currency.name = if info.code == currency.code {
            info.name.to_owned()
        } else {
            currency.code.clone()
        };
    } else {
        currency.name = currency.name.trim().to_owned();
    }
    if currency.symbol.trim().is_empty() {
        currency.symbol = if info.code == currency.code {
            info.symbol.to_owned()
        } else {
            currency.code.clone()
        };
    } else {
        currency.symbol = currency.symbol.trim().to_owned();
    }
    if currency.rate_x10000 <= 0 {
        currency.rate_x10000 = 10_000;
    }

    let p = cx.host_table_prefix();
    let table = format!("{p}wc_currencies");
    let existing = cx.host_db_query(&format!(
        "SELECT id FROM {table} WHERE code = {} LIMIT 1",
        sql_str(cx, &currency.code),
    ))?;
    if let Some(existing_id) = existing.first().and_then(|r| row_i64(r, "id")) {
        cx.host_db_execute(&format!(
            "UPDATE {table} SET name = {name}, symbol = {sym}, rate_x10000 = {rate}, enabled = {en} \
             WHERE id = {existing_id}",
            name = sql_str(cx, &currency.name),
            sym = sql_str(cx, &currency.symbol),
            rate = currency.rate_x10000,
            en = i32::from(currency.enabled),
        ))?;
        currency.id = existing_id;
    } else {
        let sql = format!(
            "INSERT INTO {table} (code, name, symbol, rate_x10000, enabled) \
             VALUES ({code}, {name}, {sym}, {rate}, {en})",
            code = sql_str(cx, &currency.code),
            name = sql_str(cx, &currency.name),
            sym = sql_str(cx, &currency.symbol),
            rate = currency.rate_x10000,
            en = i32::from(currency.enabled),
        );
        currency.id = insert_returning_id(cx, &sql, &table)?;
    }
    invalidate_currencies_cache(cx);
    Ok(currency)
}

/// Delete a currency by ISO code from `{p}wc_currencies`.
pub fn delete_currency<C: PluginHost>(cx: &mut C, code: &str) -> Result<bool, String> {
    ensure_schema(cx)?;
    let norm = normalize_currency_code(code);
    if norm.is_empty() {
        return Ok(false);
    }
    let p = cx.host_table_prefix();
    let n = cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_currencies WHERE code = {}",
        sql_str(cx, &norm),
    ))?;
    if n > 0 {
        invalidate_currencies_cache(cx);
    }
    Ok(n > 0)
}

/// Resolve the active storefront currency from `query_currency`, then `CURRENCY_COOKIE`,
/// falling back to the store base currency (`rate_x10000 = 10_000`).
pub fn resolve_active_currency<C: PluginHost>(
    cx: &mut C,
    cookies: &[(String, String)],
    query_currency: Option<&str>,
    settings: &CommerceSettings,
) -> CurrencyRate {
    let fallback = base_currency_rate(settings);
    if !settings.multi_currency_enabled {
        return fallback;
    }

    let cookie_code = cookies
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(CURRENCY_COOKIE))
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty());

    for candidate in [
        query_currency.map(str::trim).filter(|v| !v.is_empty()),
        cookie_code,
    ]
    .into_iter()
    .flatten()
    {
        if candidate.eq_ignore_ascii_case(&fallback.code) {
            return fallback;
        }
        if let Ok(Some(rate)) = get_currency(cx, candidate)
            && rate.enabled
            && rate.rate_x10000 > 0
        {
            return rate;
        }
    }

    fallback
}

/// Convert an integer minor-unit amount by `rate_x10000` using half-away-from-zero
/// `i128` rounding while preserving sign.
pub fn convert_cents(base_cents: i64, rate_x10000: i64) -> i64 {
    if base_cents == 0 || rate_x10000 == 0 {
        return 0;
    }
    if rate_x10000 == 10_000 {
        return base_cents;
    }
    let prod = i128::from(base_cents) * i128::from(rate_x10000);
    let rounded = if prod >= 0 {
        (prod + 5_000) / 10_000
    } else {
        (prod - 5_000) / 10_000
    };
    rounded as i64
}

fn format_with_thousands(value: u64, sep: &str) -> String {
    let digits = value.to_string();
    if sep.is_empty() || digits.len() <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    let rem = digits.len() % 3;
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (idx == rem || (idx > rem && (idx - rem).is_multiple_of(3))) {
            out.push_str(sep);
        }
        out.push(ch);
    }
    out
}

/// Convert `base_cents` (in the store's base currency) into `active` and format
/// according to `settings` (symbol position, thousand/decimal separators, minor units).
pub fn format_in_currency(
    base_cents: i64,
    active: &CurrencyRate,
    settings: &CommerceSettings,
) -> String {
    let base_info = currency_info(&settings.currency);
    let target_info = currency_info(&active.code);
    let target_decimals = if target_info.code.eq_ignore_ascii_case(&active.code) {
        usize::from(target_info.minor_units)
    } else {
        2
    };
    let base_decimals = usize::from(base_info.minor_units);

    let converted = match target_decimals.cmp(&base_decimals) {
        std::cmp::Ordering::Equal => convert_cents(base_cents, active.rate_x10000),
        std::cmp::Ordering::Less => {
            let scale = 10_i128.pow((base_decimals - target_decimals) as u32);
            let denom = 10_000_i128 * scale;
            let half = denom / 2;
            let prod = i128::from(base_cents) * i128::from(active.rate_x10000);
            let rounded = if prod >= 0 {
                (prod + half) / denom
            } else {
                (prod - half) / denom
            };
            rounded as i64
        }
        std::cmp::Ordering::Greater => {
            let scale = 10_i128.pow((target_decimals - base_decimals) as u32);
            let prod = i128::from(base_cents) * i128::from(active.rate_x10000) * scale;
            let rounded = if prod >= 0 {
                (prod + 5_000) / 10_000
            } else {
                (prod - 5_000) / 10_000
            };
            rounded as i64
        }
    };

    let neg = converted < 0;
    let abs = converted.unsigned_abs();
    let number = if target_decimals == 0 {
        format_with_thousands(abs, &settings.thousand_sep)
    } else {
        let scale = 10_u64.pow(target_decimals as u32);
        let whole = abs / scale;
        let frac = abs % scale;
        format!(
            "{}{}{frac:0target_decimals$}",
            format_with_thousands(whole, &settings.thousand_sep),
            settings.decimal_sep,
        )
    };

    let sym = if active.symbol.trim().is_empty() {
        target_info.symbol
    } else {
        active.symbol.as_str()
    };
    let sign = if neg { "-" } else { "" };
    match settings.currency_position {
        CurrencyPosition::Left => format!("{sign}{sym}{number}"),
        CurrencyPosition::Right => format!("{sign}{number}{sym}"),
        CurrencyPosition::LeftSpace => format!("{sign}{sym} {number}"),
        CurrencyPosition::RightSpace => format!("{sign}{number} {sym}"),
    }
}

/// Build the `Set-Cookie` header value persisting the chosen storefront currency.
pub fn currency_cookie_header(code: &str, is_https: bool) -> String {
    let clean = normalize_currency_code(code);
    let sec = if is_https { "; Secure" } else { "" };
    format!(
        "{CURRENCY_COOKIE}={clean}; Path=/; Max-Age={CURRENCY_COOKIE_TTL_SECS}; SameSite=Lax{sec}"
    )
}

fn rate_x10000_str(rate_x10000: i64) -> String {
    let neg = rate_x10000 < 0;
    let abs = rate_x10000.unsigned_abs();
    let whole = abs / 10_000;
    let frac = abs % 10_000;
    let sign = if neg { "-" } else { "" };
    format!("{sign}{whole}.{frac:04}")
}

/// Serialize a `CurrencyRate` to JSON for WooCommerce-style REST API responses.
pub fn currency_to_wc_json(c: &CurrencyRate) -> JsonValue {
    json!({
        "id": c.id,
        "code": c.code,
        "name": c.name,
        "symbol": c.symbol,
        "rate_x10000": c.rate_x10000,
        "rate": rate_x10000_str(c.rate_x10000),
        "enabled": c.enabled,
    })
}
