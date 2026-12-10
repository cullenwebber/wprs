//! Discount coupons engine: percentage, fixed cart, fixed product, free shipping,
//! minimum/maximum spend, expiry, per-coupon and per-user usage limits, and product rules.

use crate::money::{apply_bps, bps_to_percent_str, cents_to_decimal_str};
use crate::schema::{
    ensure_schema, insert_returning_id, now_utc_str, row_bool, row_i32, row_i64, row_str,
    row_str_ref, sql_str,
};
use crate::settings::CommerceSettings;
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use std::collections::HashMap;
use std::sync::RwLock;
use wprs_sdk::PluginHost;

const MAX_CACHED_COUPONS_PER_PREFIX: usize = 512;

/// Bounded per-site cache of valid coupons looked up by normalized code.
#[derive(Default)]
struct CouponCodeCache {
    by_prefix: RwLock<Vec<(String, HashMap<String, Coupon>)>>,
}

/// Invalidate cached coupon lookups for the current site's table prefix.
pub fn invalidate_coupon_cache<C: PluginHost>(cx: &C) {
    let cache = cx.host_shared_state().get_or_init(CouponCodeCache::default);
    let prefix = cx.host_table_prefix();
    let mut guard = cache.by_prefix.write().unwrap_or_else(|e| e.into_inner());
    guard.retain(|(p, _)| p != &prefix);
}

fn parse_json_vec<T: serde::de::DeserializeOwned>(
    r: &HashMap<String, Option<String>>,
    col: &str,
) -> Vec<T> {
    match row_str_ref(r, col) {
        None | Some("") | Some("[]") => Vec::new(),
        Some(raw) => serde_json::from_str(raw).unwrap_or_default(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DiscountType {
    #[default]
    Percent,
    FixedCart,
    FixedProduct,
}

impl DiscountType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Percent => "percent",
            Self::FixedCart => "fixed_cart",
            Self::FixedProduct => "fixed_product",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fixed_cart" => Self::FixedCart,
            "fixed_product" => Self::FixedProduct,
            _ => Self::Percent,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coupon {
    pub id: i64,
    /// Normalized uppercase coupon code (e.g. `"WELCOME10"`).
    pub code: String,
    pub discount_type: DiscountType,
    /// Basis points when `Percent` (e.g. `1500` = `15.00%`), minor units (cents) otherwise.
    pub amount: i64,
    pub description: String,
    pub minimum_amount_cents: i64,
    pub maximum_amount_cents: i64,
    pub individual_use: bool,
    pub free_shipping: bool,
    pub usage_limit: i32,
    #[serde(default)]
    pub usage_limit_per_user: i32,
    pub usage_count: i32,
    /// Optional `YYYY-MM-DD` or `YYYY-MM-DD HH:MM:SS` UTC expiration timestamp.
    pub expires_at: String,
    #[serde(default)]
    pub email_restrictions: Vec<String>,
    #[serde(default)]
    pub exclude_sale_items: bool,
    #[serde(default)]
    pub product_ids: Vec<i64>,
    #[serde(default)]
    pub excluded_product_ids: Vec<i64>,
    #[serde(default)]
    pub category_ids: Vec<i64>,
    #[serde(default)]
    pub excluded_category_ids: Vec<i64>,
    pub status: String,
    pub created_at: String,
}

impl Default for Coupon {
    fn default() -> Self {
        Self {
            id: 0,
            code: String::new(),
            discount_type: DiscountType::Percent,
            amount: 0,
            description: String::new(),
            minimum_amount_cents: 0,
            maximum_amount_cents: 0,
            individual_use: false,
            free_shipping: false,
            usage_limit: 0,
            usage_limit_per_user: 0,
            usage_count: 0,
            expires_at: String::new(),
            email_restrictions: Vec::new(),
            exclude_sale_items: false,
            product_ids: Vec::new(),
            excluded_product_ids: Vec::new(),
            category_ids: Vec::new(),
            excluded_category_ids: Vec::new(),
            status: "publish".into(),
            created_at: String::new(),
        }
    }
}

/// Line summary passed to basic coupon discount calculators.
#[derive(Debug, Clone)]
pub struct DiscountableLine {
    pub product_id: i64,
    pub quantity: i32,
    pub line_subtotal_cents: i64,
}

/// Detailed cart line item passed to `validate_coupon_detailed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CouponLineItem {
    pub product_id: i64,
    pub category_ids: Vec<i64>,
    pub on_sale: bool,
    pub line_subtotal_cents: i64,
    pub quantity: i32,
}

fn parse_coupon_row(r: &HashMap<String, Option<String>>) -> Coupon {
    Coupon {
        id: row_i64(r, "id").unwrap_or(0),
        code: row_str(r, "code"),
        discount_type: DiscountType::parse(row_str_ref(r, "discount_type").unwrap_or("")),
        amount: row_i64(r, "amount").unwrap_or(0),
        description: row_str(r, "description"),
        minimum_amount_cents: row_i64(r, "minimum_amount_cents").unwrap_or(0),
        maximum_amount_cents: row_i64(r, "maximum_amount_cents").unwrap_or(0),
        individual_use: row_bool(r, "individual_use"),
        free_shipping: row_bool(r, "free_shipping"),
        usage_limit: row_i32(r, "usage_limit"),
        usage_limit_per_user: row_i32(r, "usage_limit_per_user"),
        usage_count: row_i32(r, "usage_count"),
        expires_at: row_str(r, "expires_at"),
        email_restrictions: parse_json_vec(r, "email_restrictions_json"),
        exclude_sale_items: row_bool(r, "exclude_sale_items"),
        product_ids: parse_json_vec(r, "product_ids_json"),
        excluded_product_ids: parse_json_vec(r, "excluded_product_ids_json"),
        category_ids: parse_json_vec(r, "category_ids_json"),
        excluded_category_ids: parse_json_vec(r, "excluded_category_ids_json"),
        status: row_str(r, "status"),
        created_at: row_str(r, "created_at"),
    }
}

pub fn normalize_code(code: &str) -> String {
    code.trim().to_ascii_uppercase()
}

pub fn create_coupon<C: PluginHost>(cx: &mut C, mut coupon: Coupon) -> Result<Coupon, String> {
    ensure_schema(cx)?;
    coupon.code = normalize_code(&coupon.code);
    if coupon.code.is_empty() {
        return Err("Coupon code is required".into());
    }
    if coupon.status.is_empty() {
        coupon.status = "publish".into();
    }
    coupon.created_at = now_utc_str(cx);
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_coupons");
    let pids = serde_json::to_string(&coupon.product_ids).unwrap_or_else(|_| "[]".into());
    let epids = serde_json::to_string(&coupon.excluded_product_ids).unwrap_or_else(|_| "[]".into());
    let cids = serde_json::to_string(&coupon.category_ids).unwrap_or_else(|_| "[]".into());
    let ecids =
        serde_json::to_string(&coupon.excluded_category_ids).unwrap_or_else(|_| "[]".into());
    let emails = serde_json::to_string(&coupon.email_restrictions).unwrap_or_else(|_| "[]".into());
    let sql = format!(
        "INSERT INTO {table} (
            code, discount_type, amount, description,
            minimum_amount_cents, maximum_amount_cents,
            individual_use, free_shipping, usage_limit, usage_limit_per_user, usage_count,
            expires_at, email_restrictions_json, exclude_sale_items,
            product_ids_json, excluded_product_ids_json, category_ids_json, excluded_category_ids_json,
            status, created_at
        ) VALUES (
            {code}, {dtype}, {amt}, {desc},
            {min_a}, {max_a},
            {ind}, {fs}, {ul}, {ulpu}, 0,
            {exp}, {emails}, {excl_sale},
            {pids}, {epids}, {cids}, {ecids},
            {st}, {cr}
        )",
        code = sql_str(cx, &coupon.code),
        dtype = sql_str(cx, coupon.discount_type.as_str()),
        amt = coupon.amount,
        desc = sql_str(cx, &coupon.description),
        min_a = coupon.minimum_amount_cents,
        max_a = coupon.maximum_amount_cents,
        ind = i32::from(coupon.individual_use),
        fs = i32::from(coupon.free_shipping),
        ul = coupon.usage_limit,
        ulpu = coupon.usage_limit_per_user,
        exp = sql_str(cx, &coupon.expires_at),
        emails = sql_str(cx, &emails),
        excl_sale = i32::from(coupon.exclude_sale_items),
        pids = sql_str(cx, &pids),
        epids = sql_str(cx, &epids),
        cids = sql_str(cx, &cids),
        ecids = sql_str(cx, &ecids),
        st = sql_str(cx, &coupon.status),
        cr = sql_str(cx, &coupon.created_at),
    );
    coupon.id = insert_returning_id(cx, &sql, &table)?;
    invalidate_coupon_cache(cx);
    Ok(coupon)
}

pub fn update_coupon<C: PluginHost>(cx: &mut C, mut coupon: Coupon) -> Result<Coupon, String> {
    ensure_schema(cx)?;
    if coupon.id <= 0 {
        return Err("Invalid coupon ID".into());
    }
    coupon.code = normalize_code(&coupon.code);
    let p = cx.host_table_prefix();
    let pids = serde_json::to_string(&coupon.product_ids).unwrap_or_else(|_| "[]".into());
    let epids = serde_json::to_string(&coupon.excluded_product_ids).unwrap_or_else(|_| "[]".into());
    let cids = serde_json::to_string(&coupon.category_ids).unwrap_or_else(|_| "[]".into());
    let ecids =
        serde_json::to_string(&coupon.excluded_category_ids).unwrap_or_else(|_| "[]".into());
    let emails = serde_json::to_string(&coupon.email_restrictions).unwrap_or_else(|_| "[]".into());
    cx.host_db_execute(&format!(
        "UPDATE {p}wc_coupons SET
            code = {code}, discount_type = {dtype}, amount = {amt}, description = {desc},
            minimum_amount_cents = {min_a}, maximum_amount_cents = {max_a},
            individual_use = {ind}, free_shipping = {fs},
            usage_limit = {ul}, usage_limit_per_user = {ulpu},
            expires_at = {exp}, email_restrictions_json = {emails}, exclude_sale_items = {excl_sale},
            product_ids_json = {pids}, excluded_product_ids_json = {epids},
            category_ids_json = {cids}, excluded_category_ids_json = {ecids},
            status = {st}
         WHERE id = {id}",
        id = coupon.id,
        code = sql_str(cx, &coupon.code),
        dtype = sql_str(cx, coupon.discount_type.as_str()),
        amt = coupon.amount,
        desc = sql_str(cx, &coupon.description),
        min_a = coupon.minimum_amount_cents,
        max_a = coupon.maximum_amount_cents,
        ind = i32::from(coupon.individual_use),
        fs = i32::from(coupon.free_shipping),
        ul = coupon.usage_limit,
        ulpu = coupon.usage_limit_per_user,
        exp = sql_str(cx, &coupon.expires_at),
        emails = sql_str(cx, &emails),
        excl_sale = i32::from(coupon.exclude_sale_items),
        pids = sql_str(cx, &pids),
        epids = sql_str(cx, &epids),
        cids = sql_str(cx, &cids),
        ecids = sql_str(cx, &ecids),
        st = sql_str(cx, &coupon.status),
    ))?;
    invalidate_coupon_cache(cx);
    Ok(coupon)
}

pub fn delete_coupon<C: PluginHost>(cx: &mut C, id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let n = cx.host_db_execute(&format!("DELETE FROM {p}wc_coupons WHERE id = {id}"))?;
    if n > 0 {
        invalidate_coupon_cache(cx);
    }
    Ok(n > 0)
}

pub fn get_coupon<C: PluginHost>(cx: &mut C, id: i64) -> Result<Option<Coupon>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_coupons WHERE id = {id} LIMIT 1"
    ))?;
    Ok(rows.first().map(parse_coupon_row))
}

pub fn get_coupon_by_code<C: PluginHost>(cx: &mut C, code: &str) -> Result<Option<Coupon>, String> {
    ensure_schema(cx)?;
    let norm = normalize_code(code);
    if norm.is_empty() {
        return Ok(None);
    }
    let cache = cx.host_shared_state().get_or_init(CouponCodeCache::default);
    let p = cx.host_table_prefix();
    if let Ok(guard) = cache.by_prefix.read()
        && let Some((_, map)) = guard.iter().find(|(pref, _)| pref == &p)
        && let Some(cached) = map.get(&norm)
    {
        return Ok(Some(cached.clone()));
    }
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_coupons WHERE code = {} LIMIT 1",
        sql_str(cx, &norm)
    ))?;
    let found = rows.first().map(parse_coupon_row);
    if let Some(ref coupon) = found {
        let mut guard = cache.by_prefix.write().unwrap_or_else(|e| e.into_inner());
        let map = if let Some((_, m)) = guard.iter_mut().find(|(pref, _)| pref == &p) {
            m
        } else {
            guard.push((p, HashMap::new()));
            &mut guard.last_mut().expect("just pushed").1
        };
        if map.len() >= MAX_CACHED_COUPONS_PER_PREFIX {
            map.clear();
        }
        map.insert(norm, coupon.clone());
    }
    Ok(found)
}

pub fn list_coupons<C: PluginHost>(cx: &mut C) -> Result<Vec<Coupon>, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!("SELECT * FROM {p}wc_coupons ORDER BY id DESC"))?;
    Ok(rows.iter().map(parse_coupon_row).collect())
}

pub fn increment_coupon_usage<C: PluginHost>(cx: &mut C, code: &str) -> Result<(), String> {
    claim_coupon_usage_atomic(cx, code)
}

/// Atomically claim one usage of coupon `code`, enforcing `usage_limit` in SQL
/// so concurrent checkouts cannot exceed the configured limit.
pub fn claim_coupon_usage_atomic<C: PluginHost>(cx: &mut C, code: &str) -> Result<(), String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let norm = normalize_code(code);
    let affected = cx.host_db_execute(&format!(
        "UPDATE {p}wc_coupons \
         SET usage_count = usage_count + 1 \
         WHERE code = {} AND (usage_limit = 0 OR usage_count < usage_limit)",
        sql_str(cx, &norm)
    ))?;
    invalidate_coupon_cache(cx);
    if affected == 0 {
        return Err(format!("Coupon '{norm}' usage limit has been reached"));
    }
    Ok(())
}

/// Roll back a previously claimed coupon usage (e.g. when payment processing fails).
pub fn release_coupon_usage<C: PluginHost>(
    cx: &mut C,
    code: &str,
    order_id: i64,
) -> Result<(), String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let norm = normalize_code(code);
    let _ = cx.host_db_execute(&format!(
        "UPDATE {p}wc_coupons \
         SET usage_count = CASE WHEN usage_count > 0 THEN usage_count - 1 ELSE 0 END \
         WHERE code = {}",
        sql_str(cx, &norm)
    ));
    if order_id > 0 {
        let _ = cx.host_db_execute(&format!(
            "DELETE FROM {p}wc_coupon_usage WHERE coupon_code = {} AND order_id = {order_id}",
            sql_str(cx, &norm)
        ));
    }
    invalidate_coupon_cache(cx);
    Ok(())
}

/// Count how many times `email` has redeemed coupon `code` in `{p}wc_coupon_usage`.
pub fn count_coupon_usage_by_email<C: PluginHost>(
    cx: &mut C,
    code: &str,
    email: &str,
) -> Result<i64, String> {
    ensure_schema(cx)?;
    let norm_code = normalize_code(code);
    let norm_email = email.trim().to_ascii_lowercase();
    if norm_code.is_empty() || norm_email.is_empty() {
        return Ok(0);
    }
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT COUNT(*) AS cnt FROM {p}wc_coupon_usage \
         WHERE coupon_code = {code} AND customer_email = {email}",
        code = sql_str(cx, &norm_code),
        email = sql_str(cx, &norm_email),
    ))?;
    Ok(rows.first().and_then(|r| row_i64(r, "cnt")).unwrap_or(0))
}

/// Record a coupon redemption for `email` and `order_id` in `{p}wc_coupon_usage`.
pub fn record_coupon_usage_for_email<C: PluginHost>(
    cx: &mut C,
    code: &str,
    email: &str,
    order_id: i64,
) -> Result<(), String> {
    ensure_schema(cx)?;
    let norm_code = normalize_code(code);
    let norm_email = email.trim().to_ascii_lowercase();
    if norm_code.is_empty() || norm_email.is_empty() {
        return Ok(());
    }
    let p = cx.host_table_prefix();
    let now = now_utc_str(cx);
    cx.host_db_execute(&format!(
        "INSERT INTO {p}wc_coupon_usage (coupon_code, customer_email, order_id, used_at) \
         VALUES ({code}, {email}, {order_id}, {used_at})",
        code = sql_str(cx, &norm_code),
        email = sql_str(cx, &norm_email),
        used_at = sql_str(cx, &now),
    ))?;
    Ok(())
}

fn email_matches_restriction(email_lower: &str, pattern: &str) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() {
        return false;
    }
    if pat == "*" {
        return true;
    }
    if let Some(suffix) = pat.strip_prefix('*') {
        let e = email_lower.as_bytes();
        let s = suffix.as_bytes();
        e.len() >= s.len() && e[e.len() - s.len()..].eq_ignore_ascii_case(s)
    } else if let Some(prefix) = pat.strip_suffix('*') {
        let e = email_lower.as_bytes();
        let p = prefix.as_bytes();
        e.len() >= p.len() && e[..p.len()].eq_ignore_ascii_case(p)
    } else {
        email_lower.eq_ignore_ascii_case(pat)
    }
}

/// Detailed coupon validation and discount calculation supporting per-user usage limits,
/// email restrictions (exact or `*@domain.com` wildcard), sale-item exclusions, and
/// product/category inclusion & exclusion rules.
pub fn validate_coupon_detailed<C: PluginHost>(
    cx: &mut C,
    coupon: &Coupon,
    customer_email: &str,
    lines: &[CouponLineItem],
    subtotal_cents: i64,
    now_utc: &str,
) -> Result<i64, String> {
    if coupon.status != "publish" {
        return Err(format!("Coupon '{}' is not active", coupon.code));
    }
    if !coupon.expires_at.trim().is_empty() && now_utc > coupon.expires_at.trim() {
        return Err(format!("Coupon '{}' has expired", coupon.code));
    }
    if coupon.usage_limit > 0 && coupon.usage_count >= coupon.usage_limit {
        return Err(format!(
            "Coupon '{}' usage limit has been reached",
            coupon.code
        ));
    }
    if coupon.minimum_amount_cents > 0 && subtotal_cents < coupon.minimum_amount_cents {
        return Err(format!(
            "Minimum spend for coupon '{}' not met",
            coupon.code
        ));
    }
    if coupon.maximum_amount_cents > 0 && subtotal_cents > coupon.maximum_amount_cents {
        return Err(format!(
            "Maximum spend for coupon '{}' exceeded",
            coupon.code
        ));
    }

    let norm_email = customer_email.trim().to_ascii_lowercase();
    if coupon.usage_limit_per_user > 0 && !norm_email.is_empty() {
        let used = count_coupon_usage_by_email(cx, &coupon.code, &norm_email)?;
        if used >= i64::from(coupon.usage_limit_per_user) {
            return Err(format!(
                "Coupon '{}' per-user usage limit has been reached",
                coupon.code
            ));
        }
    }
    if !norm_email.is_empty()
        && coupon
            .email_restrictions
            .iter()
            .any(|p| !p.trim().is_empty())
        && !coupon
            .email_restrictions
            .iter()
            .any(|pat| email_matches_restriction(&norm_email, pat))
    {
        return Err(format!(
            "Coupon '{}' is not valid for your email address",
            coupon.code
        ));
    }

    let has_inclusions = !coupon.product_ids.is_empty() || !coupon.category_ids.is_empty();
    let mut any_eligible = false;
    let mut eligible_subtotal = 0i64;
    let mut fixed_product_total = 0i64;
    for line in lines {
        if coupon.exclude_sale_items && line.on_sale {
            continue;
        }
        if coupon.excluded_product_ids.contains(&line.product_id) {
            continue;
        }
        if !coupon.excluded_category_ids.is_empty()
            && line
                .category_ids
                .iter()
                .any(|cid| coupon.excluded_category_ids.contains(cid))
        {
            continue;
        }
        if has_inclusions {
            let prod_match = coupon.product_ids.contains(&line.product_id);
            let cat_match = !prod_match
                && !coupon.category_ids.is_empty()
                && line
                    .category_ids
                    .iter()
                    .any(|cid| coupon.category_ids.contains(cid));
            if !prod_match && !cat_match {
                continue;
            }
        }
        any_eligible = true;
        eligible_subtotal = eligible_subtotal.saturating_add(line.line_subtotal_cents);
        if matches!(coupon.discount_type, DiscountType::FixedProduct) {
            let qty = i64::from(line.quantity.max(0));
            let d = coupon
                .amount
                .saturating_mul(qty)
                .min(line.line_subtotal_cents);
            fixed_product_total = fixed_product_total.saturating_add(d.max(0));
        }
    }

    if !any_eligible {
        return Err(format!(
            "Coupon '{}' does not apply to any items in your cart",
            coupon.code
        ));
    }

    if eligible_subtotal <= 0 {
        return Ok(0);
    }

    let discount = match coupon.discount_type {
        DiscountType::Percent => apply_bps(eligible_subtotal, coupon.amount).min(eligible_subtotal),
        DiscountType::FixedCart => coupon.amount.min(eligible_subtotal).max(0),
        DiscountType::FixedProduct => fixed_product_total.min(eligible_subtotal),
    };
    Ok(discount.max(0))
}

/// Validate whether `coupon` can be applied given the current cart state.
pub fn validate_coupon(
    coupon: &Coupon,
    subtotal_cents: i64,
    lines: &[DiscountableLine],
    already_applied: &[String],
    now_utc: &str,
) -> Result<(), String> {
    if coupon.status != "publish" {
        return Err(format!("Coupon '{}' is not active", coupon.code));
    }
    if !coupon.expires_at.trim().is_empty() && now_utc > coupon.expires_at.trim() {
        return Err(format!("Coupon '{}' has expired", coupon.code));
    }
    if coupon.usage_limit > 0 && coupon.usage_count >= coupon.usage_limit {
        return Err(format!(
            "Coupon '{}' usage limit has been reached",
            coupon.code
        ));
    }
    if coupon.minimum_amount_cents > 0 && subtotal_cents < coupon.minimum_amount_cents {
        return Err(format!(
            "Minimum spend for coupon '{}' not met",
            coupon.code
        ));
    }
    if coupon.maximum_amount_cents > 0 && subtotal_cents > coupon.maximum_amount_cents {
        return Err(format!(
            "Maximum spend for coupon '{}' exceeded",
            coupon.code
        ));
    }
    if coupon.individual_use
        && already_applied
            .iter()
            .any(|c| !c.eq_ignore_ascii_case(&coupon.code))
    {
        return Err(format!(
            "Coupon '{}' cannot be combined with other coupons",
            coupon.code
        ));
    }
    if !coupon.product_ids.is_empty()
        && !lines
            .iter()
            .any(|l| coupon.product_ids.contains(&l.product_id))
    {
        return Err(format!(
            "Coupon '{}' does not apply to any items in your cart",
            coupon.code
        ));
    }
    Ok(())
}

/// Reject stacking when either `new_coupon` OR any already-applied coupon has `individual_use`.
pub fn check_individual_use_conflict(
    new_coupon: &Coupon,
    existing_coupons: &[Coupon],
) -> Result<(), String> {
    if new_coupon.individual_use
        && existing_coupons
            .iter()
            .any(|c| !c.code.eq_ignore_ascii_case(&new_coupon.code))
    {
        return Err(format!(
            "Coupon '{}' cannot be combined with other coupons",
            new_coupon.code
        ));
    }
    if let Some(existing_indiv) = existing_coupons
        .iter()
        .find(|c| c.individual_use && !c.code.eq_ignore_ascii_case(&new_coupon.code))
    {
        return Err(format!(
            "Coupon '{}' is for individual use only and cannot be combined with '{}'",
            existing_indiv.code, new_coupon.code
        ));
    }
    Ok(())
}

/// Calculate discount in minor units for one validated coupon over `lines`.
pub fn calculate_discount_cents(coupon: &Coupon, lines: &[DiscountableLine]) -> i64 {
    let mut eligible_subtotal = 0i64;
    let mut fixed_product_total = 0i64;
    for l in lines {
        let included = coupon.product_ids.is_empty() || coupon.product_ids.contains(&l.product_id);
        let excluded = !coupon.excluded_product_ids.is_empty()
            && coupon.excluded_product_ids.contains(&l.product_id);
        if !included || excluded {
            continue;
        }
        eligible_subtotal = eligible_subtotal.saturating_add(l.line_subtotal_cents);
        if matches!(coupon.discount_type, DiscountType::FixedProduct) {
            let d = (coupon.amount * i64::from(l.quantity)).min(l.line_subtotal_cents);
            fixed_product_total = fixed_product_total.saturating_add(d.max(0));
        }
    }

    if eligible_subtotal <= 0 {
        return 0;
    }

    match coupon.discount_type {
        DiscountType::Percent => apply_bps(eligible_subtotal, coupon.amount).min(eligible_subtotal),
        DiscountType::FixedCart => coupon.amount.min(eligible_subtotal).max(0),
        DiscountType::FixedProduct => fixed_product_total.min(eligible_subtotal),
    }
}

pub fn coupon_to_wc_json(c: &Coupon, settings: &CommerceSettings) -> JsonValue {
    let amount_str = match c.discount_type {
        DiscountType::Percent => bps_to_percent_str(c.amount),
        _ => cents_to_decimal_str(c.amount, &settings.currency),
    };
    json!({
        "id": c.id,
        "code": c.code,
        "amount": amount_str,
        "status": c.status,
        "date_created": c.created_at,
        "date_created_gmt": c.created_at,
        "date_modified": c.created_at,
        "date_modified_gmt": c.created_at,
        "discount_type": c.discount_type.as_str(),
        "description": c.description,
        "date_expires": if c.expires_at.is_empty() { JsonValue::Null } else { json!(c.expires_at) },
        "date_expires_gmt": if c.expires_at.is_empty() { JsonValue::Null } else { json!(c.expires_at) },
        "usage_count": c.usage_count,
        "individual_use": c.individual_use,
        "product_ids": c.product_ids,
        "excluded_product_ids": c.excluded_product_ids,
        "usage_limit": if c.usage_limit > 0 { json!(c.usage_limit) } else { JsonValue::Null },
        "usage_limit_per_user": if c.usage_limit_per_user > 0 { json!(c.usage_limit_per_user) } else { JsonValue::Null },
        "limit_usage_to_x_items": JsonValue::Null,
        "free_shipping": c.free_shipping,
        "product_categories": c.category_ids,
        "excluded_product_categories": c.excluded_category_ids,
        "exclude_sale_items": c.exclude_sale_items,
        "minimum_amount": cents_to_decimal_str(c.minimum_amount_cents, &settings.currency),
        "maximum_amount": cents_to_decimal_str(c.maximum_amount_cents, &settings.currency),
        "email_restrictions": c.email_restrictions,
        "used_by": [],
        "meta_data": [],
    })
}
