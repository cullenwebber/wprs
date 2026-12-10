//! WooCommerce-compatible Customer Profiles CRUD (`{prefix}wc_customer_profiles`).
//!
//! Stores saved billing/shipping addresses, WordPress user links, and saved
//! Stripe Customer / PaymentMethod identifiers for returning checkouts.

use crate::cart::Address;
use crate::schema::{ensure_schema, insert_returning_id, now_utc_str, row_i64, row_str, sql_str};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use std::collections::HashMap;
use wprs_sdk::PluginHost;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CustomerProfile {
    pub id: i64,
    pub user_id: u64,
    pub email: String,
    pub first_name: String,
    pub last_name: String,
    pub username: String,
    pub stripe_customer_id: String,
    pub stripe_payment_method_id: String,
    pub billing: Address,
    pub shipping: Address,
    pub created_at: String,
    pub updated_at: String,
}

fn parse_customer_row(r: &HashMap<String, Option<String>>) -> CustomerProfile {
    CustomerProfile {
        id: row_i64(r, "id").unwrap_or(0),
        user_id: row_i64(r, "user_id").unwrap_or(0).max(0) as u64,
        email: row_str(r, "email"),
        first_name: row_str(r, "first_name"),
        last_name: row_str(r, "last_name"),
        username: row_str(r, "username"),
        stripe_customer_id: row_str(r, "stripe_customer_id"),
        stripe_payment_method_id: row_str(r, "stripe_payment_method_id"),
        billing: serde_json::from_str(&row_str(r, "billing_json")).unwrap_or_default(),
        shipping: serde_json::from_str(&row_str(r, "shipping_json")).unwrap_or_default(),
        created_at: row_str(r, "created_at"),
        updated_at: row_str(r, "updated_at"),
    }
}

fn derive_username(email: &str) -> String {
    let local = email.split('@').next().unwrap_or(email);
    let cleaned: String = local
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .collect();
    if cleaned.is_empty() {
        "customer".into()
    } else {
        cleaned
    }
}

fn normalize_profile_fields(profile: &mut CustomerProfile) -> Result<(), String> {
    if profile.email.trim().is_empty() && !profile.billing.email.trim().is_empty() {
        profile.email = profile.billing.email.clone();
    }
    profile.email = profile.email.trim().to_ascii_lowercase();
    if profile.email.is_empty() || !profile.email.contains('@') {
        return Err("A valid customer email address is required".into());
    }

    profile.first_name = profile.first_name.trim().to_owned();
    profile.last_name = profile.last_name.trim().to_owned();
    if profile.first_name.is_empty() && !profile.billing.first_name.trim().is_empty() {
        profile.first_name = profile.billing.first_name.trim().to_owned();
    }
    if profile.last_name.is_empty() && !profile.billing.last_name.trim().is_empty() {
        profile.last_name = profile.billing.last_name.trim().to_owned();
    }
    if profile.billing.first_name.trim().is_empty() && !profile.first_name.is_empty() {
        profile.billing.first_name = profile.first_name.clone();
    }
    if profile.billing.last_name.trim().is_empty() && !profile.last_name.is_empty() {
        profile.billing.last_name = profile.last_name.clone();
    }
    if profile.billing.email.trim().is_empty() {
        profile.billing.email = profile.email.clone();
    }

    profile.username = profile.username.trim().to_owned();
    if profile.username.is_empty() {
        profile.username = derive_username(&profile.email);
    }

    Ok(())
}

/// Create a new customer profile, optionally provisioning a WordPress user account via
/// `PluginHost::host_create_user` when `password_opt` is given or `user_id == 0`.
pub fn create_customer<C: PluginHost>(
    cx: &mut C,
    mut profile: CustomerProfile,
    password_opt: Option<&str>,
) -> Result<CustomerProfile, String> {
    ensure_schema(cx)?;
    normalize_profile_fields(&mut profile)?;

    if get_customer_by_email(cx, &profile.email)?.is_some() {
        return Err(format!(
            "A customer with email '{}' already exists",
            profile.email
        ));
    }

    if profile.user_id == 0 {
        let pwd = password_opt
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| crate::crypto::random_hex(12));
        if let Ok(uid) = cx.host_create_user(&profile.username, &profile.email, &pwd, "customer") {
            profile.user_id = uid;
        }
    }

    let now = now_utc_str(cx);
    profile.created_at = now.clone();
    profile.updated_at = now;

    let p = cx.host_table_prefix();
    let table = format!("{p}wc_customer_profiles");
    let billing_json = serde_json::to_string(&profile.billing).unwrap_or_else(|_| "{}".into());
    let shipping_json = serde_json::to_string(&profile.shipping).unwrap_or_else(|_| "{}".into());

    let sql = format!(
        "INSERT INTO {table} (
            user_id, email, first_name, last_name, username,
            stripe_customer_id, stripe_payment_method_id,
            billing_json, shipping_json, created_at, updated_at
        ) VALUES (
            {uid}, {email}, {first}, {last}, {uname},
            {scid}, {spmid},
            {bjson}, {sjson}, {cr}, {upd}
        )",
        uid = profile.user_id,
        email = sql_str(cx, &profile.email),
        first = sql_str(cx, &profile.first_name),
        last = sql_str(cx, &profile.last_name),
        uname = sql_str(cx, &profile.username),
        scid = sql_str(cx, &profile.stripe_customer_id),
        spmid = sql_str(cx, &profile.stripe_payment_method_id),
        bjson = sql_str(cx, &billing_json),
        sjson = sql_str(cx, &shipping_json),
        cr = sql_str(cx, &profile.created_at),
        upd = sql_str(cx, &profile.updated_at),
    );
    profile.id = insert_returning_id(cx, &sql, &table)?;
    Ok(profile)
}

/// Fetch a customer profile by its primary key ID.
pub fn get_customer<C: PluginHost>(cx: &mut C, id: i64) -> Result<Option<CustomerProfile>, String> {
    ensure_schema(cx)?;
    if id <= 0 {
        return Ok(None);
    }
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_customer_profiles WHERE id = {id} LIMIT 1"
    ))?;
    Ok(rows.first().map(parse_customer_row))
}

/// Fetch a customer profile by email address (case-insensitive).
pub fn get_customer_by_email<C: PluginHost>(
    cx: &mut C,
    email: &str,
) -> Result<Option<CustomerProfile>, String> {
    ensure_schema(cx)?;
    let norm = email.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return Ok(None);
    }
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_customer_profiles WHERE LOWER(email) = {} LIMIT 1",
        sql_str(cx, &norm)
    ))?;
    Ok(rows.first().map(parse_customer_row))
}

/// Update an existing customer profile by `profile.id`.
pub fn update_customer<C: PluginHost>(
    cx: &mut C,
    mut profile: CustomerProfile,
) -> Result<CustomerProfile, String> {
    ensure_schema(cx)?;
    if profile.id <= 0 {
        return Err("Invalid customer ID".into());
    }
    let existing = get_customer(cx, profile.id)?
        .ok_or_else(|| format!("Customer #{} not found", profile.id))?;
    normalize_profile_fields(&mut profile)?;

    if !existing.email.eq_ignore_ascii_case(&profile.email)
        && get_customer_by_email(cx, &profile.email)?.is_some_and(|other| other.id != profile.id)
    {
        return Err(format!(
            "A customer with email '{}' already exists",
            profile.email
        ));
    }

    if profile.created_at.is_empty() {
        profile.created_at = existing.created_at;
    }
    profile.updated_at = now_utc_str(cx);

    if profile.user_id > 0 {
        let display = format!("{} {}", profile.first_name, profile.last_name)
            .trim()
            .to_owned();
        let disp_opt = (!display.is_empty()).then_some(display.as_str());
        let _ = cx.host_update_user(profile.user_id, Some(&profile.email), disp_opt);
    }

    let p = cx.host_table_prefix();
    let billing_json = serde_json::to_string(&profile.billing).unwrap_or_else(|_| "{}".into());
    let shipping_json = serde_json::to_string(&profile.shipping).unwrap_or_else(|_| "{}".into());

    cx.host_db_execute(&format!(
        "UPDATE {p}wc_customer_profiles SET
            user_id = {uid},
            email = {email},
            first_name = {first},
            last_name = {last},
            username = {uname},
            stripe_customer_id = {scid},
            stripe_payment_method_id = {spmid},
            billing_json = {bjson},
            shipping_json = {sjson},
            updated_at = {upd}
         WHERE id = {id}",
        id = profile.id,
        uid = profile.user_id,
        email = sql_str(cx, &profile.email),
        first = sql_str(cx, &profile.first_name),
        last = sql_str(cx, &profile.last_name),
        uname = sql_str(cx, &profile.username),
        scid = sql_str(cx, &profile.stripe_customer_id),
        spmid = sql_str(cx, &profile.stripe_payment_method_id),
        bjson = sql_str(cx, &billing_json),
        sjson = sql_str(cx, &shipping_json),
        upd = sql_str(cx, &profile.updated_at),
    ))?;
    Ok(profile)
}

/// Permanently delete a customer profile by ID.
pub fn delete_customer<C: PluginHost>(cx: &mut C, id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    if id <= 0 {
        return Ok(false);
    }
    let p = cx.host_table_prefix();
    let n = cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_customer_profiles WHERE id = {id}"
    ))?;
    Ok(n > 0)
}

/// Paginated list of customer profiles with optional free-text search.
/// Returns `(profiles, total_matching_count)`.
pub fn list_customer_profiles<C: PluginHost>(
    cx: &mut C,
    search: Option<&str>,
    page: usize,
    per_page: usize,
) -> Result<(Vec<CustomerProfile>, i64), String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let wc = match search.map(str::trim).filter(|s| !s.is_empty()) {
        Some(q) => {
            let like = sql_str(cx, &format!("%{}%", crate::schema::esc_like(q)));
            let esc = sql_str(cx, "\\");
            format!(
                " WHERE (email LIKE {like} ESCAPE {esc} OR first_name LIKE {like} ESCAPE {esc} OR last_name LIKE {like} ESCAPE {esc} OR username LIKE {like} ESCAPE {esc} OR billing_json LIKE {like} ESCAPE {esc})"
            )
        }
        None => String::new(),
    };

    let page = page.max(1);
    let per_page = if per_page == 0 { 20 } else { per_page.min(100) };
    let offset = (page - 1) * per_page;

    let count_rows = cx.host_db_query(&format!(
        "SELECT COUNT(*) AS cnt FROM {p}wc_customer_profiles{wc}"
    ))?;
    let total = count_rows
        .first()
        .and_then(|r| row_i64(r, "cnt"))
        .unwrap_or(0);

    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_customer_profiles{wc} ORDER BY id DESC LIMIT {per_page} OFFSET {offset}"
    ))?;
    let profiles = rows.iter().map(parse_customer_row).collect();
    Ok((profiles, total))
}

/// Serialize a `CustomerProfile` into WooCommerce `/wc/v3/customers` JSON format.
pub fn customer_to_wc_json(c: &CustomerProfile) -> JsonValue {
    json!({
        "id": c.id,
        "user_id": c.user_id,
        "date_created": c.created_at,
        "date_modified": c.updated_at,
        "email": c.email,
        "first_name": c.first_name,
        "last_name": c.last_name,
        "role": "customer",
        "username": c.username,
        "billing": c.billing,
        "shipping": c.shipping,
        "is_paying_customer": false,
        "stripe_customer_id": c.stripe_customer_id,
        "stripe_payment_method_id": c.stripe_payment_method_id,
    })
}
