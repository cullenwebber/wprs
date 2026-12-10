//! Destination-based tax calculation and shipping zone/rate resolution.

use crate::money::{
    apply_bps, bps_to_percent_str, cents_to_decimal_str, extract_inclusive_tax_bps,
};
use crate::schema::{
    ensure_schema, insert_returning_id, row_bool, row_i32, row_i64, row_str, row_str_ref, sql_str,
};
use crate::settings::CommerceSettings;
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::sync::{Arc, RwLock};
use wprs_sdk::PluginHost;

/// Process-wide cache of tax rates, shipping zones, and shipping methods keyed by
/// table prefix inside `PluginHost::host_shared_state()`.
#[derive(Default)]
struct TaxShippingCache {
    tax_rates: RwLock<Vec<(String, Arc<Vec<TaxRate>>)>>,
    shipping_zones: RwLock<Vec<(String, Arc<Vec<ShippingZone>>)>>,
    shipping_methods: RwLock<Vec<(String, Arc<Vec<ShippingMethod>>)>>,
}

fn cache_get<T>(lock: &RwLock<Vec<(String, Arc<T>)>>, prefix: &str) -> Option<Arc<T>> {
    let guard = lock.read().ok()?;
    guard
        .iter()
        .find(|(p, _)| p == prefix)
        .map(|(_, v)| Arc::clone(v))
}

fn cache_set<T>(lock: &RwLock<Vec<(String, Arc<T>)>>, prefix: String, value: Arc<T>) {
    let mut guard = lock.write().unwrap_or_else(|e| e.into_inner());
    if let Some((_, slot)) = guard.iter_mut().find(|(p, _)| p == &prefix) {
        *slot = value;
    } else {
        guard.push((prefix, value));
    }
}

fn cache_invalidate<T>(lock: &RwLock<Vec<(String, Arc<T>)>>, prefix: &str) {
    let mut guard = lock.write().unwrap_or_else(|e| e.into_inner());
    guard.retain(|(p, _)| p != prefix);
}

/// Invalidate cached tax rates for the current site's table prefix.
pub fn invalidate_tax_cache<C: PluginHost>(cx: &C) {
    let cache = cx
        .host_shared_state()
        .get_or_init(TaxShippingCache::default);
    let prefix = cx.host_table_prefix();
    cache_invalidate(&cache.tax_rates, &prefix);
}

/// Invalidate cached shipping zones and methods for the current site's table prefix.
pub fn invalidate_shipping_cache<C: PluginHost>(cx: &C) {
    let cache = cx
        .host_shared_state()
        .get_or_init(TaxShippingCache::default);
    let prefix = cx.host_table_prefix();
    cache_invalidate(&cache.shipping_zones, &prefix);
    cache_invalidate(&cache.shipping_methods, &prefix);
}

fn invalidate_shipping_zones_cache<C: PluginHost>(cx: &C) {
    let cache = cx
        .host_shared_state()
        .get_or_init(TaxShippingCache::default);
    let prefix = cx.host_table_prefix();
    cache_invalidate(&cache.shipping_zones, &prefix);
}

fn invalidate_shipping_methods_cache<C: PluginHost>(cx: &C) {
    let cache = cx
        .host_shared_state()
        .get_or_init(TaxShippingCache::default);
    let prefix = cx.host_table_prefix();
    cache_invalidate(&cache.shipping_methods, &prefix);
}

fn parse_json_str_vec(r: &HashMap<String, Option<String>>, col: &str) -> Vec<String> {
    match row_str_ref(r, col) {
        None | Some("") | Some("[]") => Vec::new(),
        Some(raw) => serde_json::from_str(raw).unwrap_or_default(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TaxRate {
    pub id: i64,
    pub country: String,
    pub state: String,
    pub postcode: String,
    pub city: String,
    /// Rate in basis points (`825` = `8.25%`).
    pub rate_bps: i64,
    pub name: String,
    pub priority: i32,
    pub compound: bool,
    pub shipping_taxable: bool,
    pub tax_class: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxLineBreakdown {
    pub rate_id: i64,
    pub name: String,
    pub rate_bps: i64,
    pub amount_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ShippingZone {
    pub id: i64,
    pub name: String,
    pub countries: Vec<String>,
    pub states: Vec<String>,
    pub postcodes: Vec<String>,
    pub sort_order: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ShippingMethod {
    pub id: i64,
    pub zone_id: i64,
    /// `"flat_rate"`, `"free_shipping"`, or `"local_pickup"`.
    pub method_type: String,
    pub title: String,
    pub cost_cents: i64,
    pub min_order_cents: i64,
    pub taxable: bool,
    pub enabled: bool,
    pub sort_order: i32,
    #[serde(default)]
    pub cost_formula: String,
    #[serde(default)]
    pub class_costs: HashMap<String, String>,
}

/// Computed shipping option selectable at cart/checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShippingRateOption {
    pub id: String,
    pub method_id: i64,
    pub method_type: String,
    pub label: String,
    pub cost_cents: i64,
    pub taxable: bool,
}

fn parse_tax_row(r: &HashMap<String, Option<String>>) -> TaxRate {
    TaxRate {
        id: row_i64(r, "id").unwrap_or(0),
        country: row_str(r, "country"),
        state: row_str(r, "state"),
        postcode: row_str(r, "postcode"),
        city: row_str(r, "city"),
        rate_bps: row_i64(r, "rate_bps").unwrap_or(0),
        name: row_str(r, "name"),
        priority: row_i32(r, "priority"),
        compound: row_bool(r, "compound"),
        shipping_taxable: row_bool(r, "shipping_taxable"),
        tax_class: row_str(r, "tax_class"),
    }
}

pub fn create_tax_rate<C: PluginHost>(cx: &mut C, mut rate: TaxRate) -> Result<TaxRate, String> {
    ensure_schema(cx)?;
    rate.country = rate.country.trim().to_ascii_uppercase();
    rate.state = rate.state.trim().to_ascii_uppercase();
    rate.postcode = rate.postcode.trim().to_ascii_uppercase();
    rate.city = rate.city.trim().to_owned();
    if rate.name.trim().is_empty() {
        rate.name = "Tax".into();
    }
    if rate.priority <= 0 {
        rate.priority = 1;
    }
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_tax_rates");
    let sql = format!(
        "INSERT INTO {table} (country, state, postcode, city, rate_bps, name, priority, compound, shipping_taxable, tax_class) \
         VALUES ({c}, {s}, {pc}, {ci}, {rb}, {n}, {pr}, {cmp}, {st}, {tc})",
        c = sql_str(cx, &rate.country),
        s = sql_str(cx, &rate.state),
        pc = sql_str(cx, &rate.postcode),
        ci = sql_str(cx, &rate.city),
        rb = rate.rate_bps,
        n = sql_str(cx, &rate.name),
        pr = rate.priority,
        cmp = i32::from(rate.compound),
        st = i32::from(rate.shipping_taxable),
        tc = sql_str(cx, &rate.tax_class),
    );
    rate.id = insert_returning_id(cx, &sql, &table)?;
    invalidate_tax_cache(cx);
    Ok(rate)
}

pub fn delete_tax_rate<C: PluginHost>(cx: &mut C, id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let n = cx.host_db_execute(&format!("DELETE FROM {p}wc_tax_rates WHERE id = {id}"))?;
    if n > 0 {
        invalidate_tax_cache(cx);
    }
    Ok(n > 0)
}

fn cached_tax_rates<C: PluginHost>(cx: &mut C) -> Result<Arc<Vec<TaxRate>>, String> {
    ensure_schema(cx)?;
    let cache = cx
        .host_shared_state()
        .get_or_init(TaxShippingCache::default);
    let p = cx.host_table_prefix();
    if let Some(rates) = cache_get(&cache.tax_rates, &p) {
        return Ok(rates);
    }
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_tax_rates ORDER BY priority ASC, id ASC"
    ))?;
    let rates = Arc::new(rows.iter().map(parse_tax_row).collect());
    cache_set(&cache.tax_rates, p, Arc::clone(&rates));
    Ok(rates)
}

pub fn list_tax_rates<C: PluginHost>(cx: &mut C) -> Result<Vec<TaxRate>, String> {
    Ok((*cached_tax_rates(cx)?).clone())
}

fn field_matches(pattern: &str, actual: &str) -> bool {
    let pat = pattern.trim();
    if pat.is_empty() || pat == "*" {
        return true;
    }
    if let Some(prefix) = pat.strip_suffix('*') {
        let a = actual.trim().as_bytes();
        let p = prefix.as_bytes();
        a.len() >= p.len() && a[..p.len()].eq_ignore_ascii_case(p)
    } else {
        pat.eq_ignore_ascii_case(actual.trim())
    }
}

fn tax_class_matches(raw: &str, normalized_target: &str) -> bool {
    let trimmed = raw.trim();
    if normalized_target.is_empty() {
        trimmed.is_empty() || trimmed.eq_ignore_ascii_case("standard")
    } else {
        trimmed.eq_ignore_ascii_case(normalized_target)
    }
}

fn normalize_tax_class(raw: &str) -> String {
    let norm = raw.trim().to_ascii_lowercase();
    if norm == "standard" {
        String::new()
    } else {
        norm
    }
}

fn slugify_tax_class(raw: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    slug.trim_end_matches('-').to_owned()
}

/// Return all configured tax classes as `(slug, label)` pairs, starting with `("", "Standard")`.
pub fn list_tax_classes(settings: &CommerceSettings) -> Vec<(String, String)> {
    let mut out = vec![(String::new(), "Standard".to_owned())];
    for raw in &settings.additional_tax_classes {
        let label = raw.trim();
        if label.is_empty() {
            continue;
        }
        let slug = slugify_tax_class(label);
        if slug.is_empty() || slug == "standard" {
            continue;
        }
        if !out.iter().any(|(existing_slug, _)| *existing_slug == slug) {
            out.push((slug, label.to_owned()));
        }
    }
    out
}

/// Resolve `(country, state, postcode, city)` for tax calculation according to
/// `settings.tax_based_on` (`"shipping"`, `"billing"`, or `"base"`).
pub fn resolve_tax_address(
    shipping: &crate::cart::Address,
    billing: &crate::cart::Address,
    settings: &CommerceSettings,
) -> (String, String, String, String) {
    let from_addr = |addr: &crate::cart::Address| {
        (
            addr.country.trim().to_ascii_uppercase(),
            addr.state.trim().to_ascii_uppercase(),
            addr.postcode.trim().to_ascii_uppercase(),
            addr.city.trim().to_owned(),
        )
    };
    let from_store = || {
        (
            settings.store_country.trim().to_ascii_uppercase(),
            settings.store_state.trim().to_ascii_uppercase(),
            settings.store_postcode.trim().to_ascii_uppercase(),
            settings.store_city.trim().to_owned(),
        )
    };

    match settings.tax_based_on.trim().to_ascii_lowercase().as_str() {
        "base" => from_store(),
        "billing" => {
            if !billing.country.trim().is_empty() {
                from_addr(billing)
            } else {
                from_store()
            }
        }
        _ => {
            if !shipping.country.trim().is_empty() {
                from_addr(shipping)
            } else if !billing.country.trim().is_empty() {
                from_addr(billing)
            } else {
                from_store()
            }
        }
    }
}

/// Determine the tax class used to tax shipping charges.
///
/// Honors explicit `settings.shipping_tax_class` (mapping `"standard"` -> `""`),
/// or WooCommerce's `"inherit"` rule when unset: standard `""` if any taxable item
/// uses the standard class, otherwise the first non-empty item tax class.
pub fn resolve_shipping_tax_class(
    settings: &CommerceSettings,
    item_tax_classes: &[String],
) -> String {
    let configured = settings.shipping_tax_class.trim().to_ascii_lowercase();
    if !configured.is_empty() && configured != "inherit" {
        return normalize_tax_class(&configured);
    }
    if item_tax_classes.is_empty() {
        return String::new();
    }
    let mut first_non_empty: Option<String> = None;
    for raw in item_tax_classes {
        let norm = normalize_tax_class(raw);
        if norm.is_empty() {
            return String::new();
        }
        if first_non_empty.is_none() {
            first_non_empty = Some(norm);
        }
    }
    first_non_empty.unwrap_or_default()
}

/// Compute the displayed price (in minor units) given `base_cents`, handling all 4
/// combinations of `prices_include_tax` (`true`/`false`) and
/// `tax_display_shop`/`tax_display_cart` (`"incl"`/`"excl"`) using the store's base rates.
pub fn calculate_display_price(
    base_cents: i64,
    tax_class: &str,
    settings: &CommerceSettings,
    rates: &[TaxRate],
    for_cart: bool,
) -> i64 {
    if !settings.taxes_enabled || base_cents <= 0 {
        return base_cents;
    }
    let display_mode = if for_cart {
        settings.tax_display_cart.trim()
    } else {
        settings.tax_display_shop.trim()
    };
    let want_incl = display_mode.eq_ignore_ascii_case("incl");
    if settings.prices_include_tax == want_incl {
        return base_cents;
    }
    let matching = find_matching_tax_rates(
        rates,
        &settings.store_country,
        &settings.store_state,
        &settings.store_postcode,
        &settings.store_city,
        tax_class,
    );
    if matching.is_empty() {
        return base_cents;
    }
    if want_incl {
        let (tax_cents, _) = calculate_taxes(&matching, base_cents, 0, false);
        base_cents.saturating_add(tax_cents)
    } else {
        let (tax_cents, _) = calculate_taxes(&matching, base_cents, 0, true);
        base_cents.saturating_sub(tax_cents).max(0)
    }
}

/// Match applicable tax rates for a destination address and tax class.
pub fn find_matching_tax_rates(
    rates: &[TaxRate],
    country: &str,
    state: &str,
    postcode: &str,
    city: &str,
    tax_class: &str,
) -> Vec<TaxRate> {
    if rates.is_empty() {
        return Vec::new();
    }
    let target_class = normalize_tax_class(tax_class);
    let mut matched: Vec<TaxRate> = rates
        .iter()
        .filter(|r| {
            tax_class_matches(&r.tax_class, &target_class)
                && field_matches(&r.country, country)
                && field_matches(&r.state, state)
                && field_matches(&r.postcode, postcode)
                && field_matches(&r.city, city)
        })
        .cloned()
        .collect();
    if matched.len() <= 1 {
        return matched;
    }
    // Pick the single most specific rate per priority level, matching WooCommerce behavior.
    matched.sort_by_key(|r| {
        let specificity = i32::from(!r.country.is_empty())
            + i32::from(!r.state.is_empty()) * 2
            + i32::from(!r.postcode.is_empty()) * 4
            + i32::from(!r.city.is_empty()) * 4;
        (r.priority, -specificity, r.id)
    });
    let mut per_priority: Vec<TaxRate> = Vec::with_capacity(matched.len());
    for rate in matched {
        if per_priority
            .last()
            .is_none_or(|prev| prev.priority != rate.priority)
        {
            per_priority.push(rate);
        }
    }
    per_priority
}

fn calculate_tax_for_amount(
    rates: &[TaxRate],
    amount_cents: i64,
    prices_include_tax: bool,
    shipping_only: bool,
) -> Vec<i64> {
    let mut out = vec![0i64; rates.len()];
    if amount_cents <= 0 || rates.is_empty() {
        return out;
    }

    let mut non_compound: Vec<usize> = Vec::new();
    let mut compound: Vec<usize> = Vec::new();
    for (idx, rate) in rates.iter().enumerate() {
        if shipping_only && !rate.shipping_taxable {
            continue;
        }
        if rate.compound {
            compound.push(idx);
        } else {
            non_compound.push(idx);
        }
    }

    if !prices_include_tax {
        let mut running_tax = 0i64;
        for &idx in &non_compound {
            let tax = apply_bps(amount_cents, rates[idx].rate_bps).max(0);
            out[idx] = tax;
            running_tax = running_tax.saturating_add(tax);
        }
        for &idx in &compound {
            let base = amount_cents.saturating_add(running_tax);
            let tax = apply_bps(base, rates[idx].rate_bps).max(0);
            out[idx] = tax;
            running_tax = running_tax.saturating_add(tax);
        }
    } else {
        // WooCommerce inclusive tax extraction:
        // Strip compound rates in reverse order first, then split remaining non-compound rates.
        let mut remaining = amount_cents;
        for &idx in compound.iter().rev() {
            let tax = extract_inclusive_tax_bps(remaining, rates[idx].rate_bps).max(0);
            out[idx] = tax;
            remaining = remaining.saturating_sub(tax).max(0);
        }
        if non_compound.len() == 1 {
            let idx = non_compound[0];
            out[idx] = extract_inclusive_tax_bps(remaining, rates[idx].rate_bps).max(0);
        } else if non_compound.len() > 1 && remaining > 0 {
            let total_nc_bps: i128 = non_compound
                .iter()
                .map(|&idx| i128::from(rates[idx].rate_bps.max(0)))
                .sum();
            if total_nc_bps > 0 {
                let denom = 10_000_i128 + total_nc_bps;
                for &idx in &non_compound {
                    let bps = i128::from(rates[idx].rate_bps.max(0));
                    let tax = ((i128::from(remaining) * bps + denom / 2) / denom) as i64;
                    out[idx] = tax.max(0);
                }
            }
        }
    }

    out
}

/// Compute total tax cents and per-rate breakdown for `taxable_subtotal_cents`
/// and `taxable_shipping_cents`.
///
/// Non-compound rates compute against the base taxable amount first; compound rates
/// (`rate.compound == true`) compute on top of `(base_taxable + non_compound_tax_so_far)`,
/// matching WooCommerce's compound tax math for both tax-exclusive and tax-inclusive pricing.
pub fn calculate_taxes(
    rates: &[TaxRate],
    taxable_subtotal_cents: i64,
    taxable_shipping_cents: i64,
    prices_include_tax: bool,
) -> (i64, Vec<TaxLineBreakdown>) {
    if rates.is_empty() || (taxable_subtotal_cents <= 0 && taxable_shipping_cents <= 0) {
        return (0, Vec::new());
    }
    let item_taxes = if taxable_subtotal_cents > 0 {
        Some(calculate_tax_for_amount(
            rates,
            taxable_subtotal_cents,
            prices_include_tax,
            false,
        ))
    } else {
        None
    };
    let ship_taxes = if taxable_shipping_cents > 0 {
        Some(calculate_tax_for_amount(
            rates,
            taxable_shipping_cents,
            prices_include_tax,
            true,
        ))
    } else {
        None
    };

    let mut breakdown = Vec::with_capacity(rates.len());
    let mut total_tax = 0i64;
    for (idx, rate) in rates.iter().enumerate() {
        let item_t = item_taxes.as_ref().map_or(0, |v| v[idx]);
        let ship_t = ship_taxes.as_ref().map_or(0, |v| v[idx]);
        let amt = item_t.saturating_add(ship_t).max(0);
        total_tax = total_tax.saturating_add(amt);
        breakdown.push(TaxLineBreakdown {
            rate_id: rate.id,
            name: rate.name.clone(),
            rate_bps: rate.rate_bps,
            amount_cents: amt,
        });
    }
    (total_tax, breakdown)
}

/// Compute taxes across multiple per-product tax classes (e.g. `""` standard,
/// `"reduced-rate"`, `"zero-rate"`), merging matching rate breakdowns cleanly
/// and applying standard-class shipping tax to `taxable_shipping_cents`.
#[allow(clippy::too_many_arguments)]
pub fn calculate_multi_class_taxes(
    all_rates: &[TaxRate],
    country: &str,
    state: &str,
    postcode: &str,
    city: &str,
    class_subtotals: &[(String, i64)],
    taxable_shipping_cents: i64,
    prices_include_tax: bool,
) -> (i64, Vec<TaxLineBreakdown>) {
    calculate_multi_class_taxes_with_shipping_class(
        all_rates,
        country,
        state,
        postcode,
        city,
        class_subtotals,
        taxable_shipping_cents,
        "",
        prices_include_tax,
    )
}

/// Compute taxes across multiple per-product tax classes with an explicit
/// `shipping_tax_class` (resolved via [`resolve_shipping_tax_class`]).
#[allow(clippy::too_many_arguments)]
pub fn calculate_multi_class_taxes_with_shipping_class(
    all_rates: &[TaxRate],
    country: &str,
    state: &str,
    postcode: &str,
    city: &str,
    class_subtotals: &[(String, i64)],
    taxable_shipping_cents: i64,
    shipping_tax_class: &str,
    prices_include_tax: bool,
) -> (i64, Vec<TaxLineBreakdown>) {
    if all_rates.is_empty() {
        return (0, Vec::new());
    }

    let ship_class = normalize_tax_class(shipping_tax_class);

    // Aggregate subtotals per normalized tax class while preserving deterministic order.
    let mut grouped: Vec<(String, i64)> = Vec::new();
    for (raw_class, subtotal) in class_subtotals {
        if *subtotal <= 0 {
            continue;
        }
        let norm = normalize_tax_class(raw_class);
        if let Some((_, existing)) = grouped.iter_mut().find(|(c, _)| *c == norm) {
            *existing = existing.saturating_add(*subtotal);
        } else {
            grouped.push((norm, *subtotal));
        }
    }

    let mut total_tax = 0i64;
    let mut merged: Vec<TaxLineBreakdown> = Vec::new();
    let mut merge_lines = |lines: Vec<TaxLineBreakdown>, skip_zero: bool| {
        for line in lines {
            if skip_zero && line.amount_cents == 0 {
                continue;
            }
            if let Some(existing) = merged.iter_mut().find(|b| b.rate_id == line.rate_id) {
                existing.amount_cents = existing.amount_cents.saturating_add(line.amount_cents);
            } else {
                merged.push(line);
            }
        }
    };

    let mut shipping_taxed = false;
    for (tax_class, class_subtotal) in &grouped {
        let matching =
            find_matching_tax_rates(all_rates, country, state, postcode, city, tax_class);
        let ship_for_class = if *tax_class == ship_class && !shipping_taxed {
            shipping_taxed = true;
            taxable_shipping_cents
        } else {
            0
        };
        let (tax_cents, breakdown) = calculate_taxes(
            &matching,
            *class_subtotal,
            ship_for_class,
            prices_include_tax,
        );
        total_tax = total_tax.saturating_add(tax_cents);
        merge_lines(breakdown, false);
    }

    if !shipping_taxed && taxable_shipping_cents > 0 {
        let ship_rates =
            find_matching_tax_rates(all_rates, country, state, postcode, city, &ship_class);
        let (ship_tax, ship_breakdown) =
            calculate_taxes(&ship_rates, 0, taxable_shipping_cents, prices_include_tax);
        total_tax = total_tax.saturating_add(ship_tax);
        merge_lines(ship_breakdown, true);
    }

    (total_tax, merged)
}

// --- Shipping Zones & Methods ---

pub fn create_shipping_zone<C: PluginHost>(
    cx: &mut C,
    mut zone: ShippingZone,
) -> Result<ShippingZone, String> {
    ensure_schema(cx)?;
    if zone.name.trim().is_empty() {
        return Err("Shipping zone name is required".into());
    }
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_shipping_zones");
    let countries = serde_json::to_string(&zone.countries).unwrap_or_else(|_| "[]".into());
    let states = serde_json::to_string(&zone.states).unwrap_or_else(|_| "[]".into());
    let postcodes = serde_json::to_string(&zone.postcodes).unwrap_or_else(|_| "[]".into());
    let sql = format!(
        "INSERT INTO {table} (name, countries_json, states_json, postcodes_json, sort_order) \
         VALUES ({name}, {c}, {s}, {pc}, {ord})",
        name = sql_str(cx, &zone.name),
        c = sql_str(cx, &countries),
        s = sql_str(cx, &states),
        pc = sql_str(cx, &postcodes),
        ord = zone.sort_order,
    );
    zone.id = insert_returning_id(cx, &sql, &table)?;
    invalidate_shipping_zones_cache(cx);
    Ok(zone)
}

pub fn delete_shipping_zone<C: PluginHost>(cx: &mut C, zone_id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_shipping_methods WHERE zone_id = {zone_id}"
    ))?;
    let n = cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_shipping_zones WHERE id = {zone_id}"
    ))?;
    invalidate_shipping_cache(cx);
    Ok(n > 0)
}

fn parse_shipping_zone_row(r: &HashMap<String, Option<String>>) -> ShippingZone {
    ShippingZone {
        id: row_i64(r, "id").unwrap_or(0),
        name: row_str(r, "name"),
        countries: parse_json_str_vec(r, "countries_json"),
        states: parse_json_str_vec(r, "states_json"),
        postcodes: parse_json_str_vec(r, "postcodes_json"),
        sort_order: row_i32(r, "sort_order"),
    }
}

pub fn get_shipping_zone<C: PluginHost>(
    cx: &mut C,
    zone_id: i64,
) -> Result<Option<ShippingZone>, String> {
    ensure_schema(cx)?;
    // Admin/REST callers may update zone locations directly after validating via `get_shipping_zone`;
    // invalidate cached zones so subsequent storefront lookups observe any direct updates.
    invalidate_shipping_zones_cache(cx);
    let p = cx.host_table_prefix();
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_shipping_zones WHERE id = {zone_id} LIMIT 1"
    ))?;
    Ok(rows.first().map(parse_shipping_zone_row))
}

fn cached_shipping_zones<C: PluginHost>(cx: &mut C) -> Result<Arc<Vec<ShippingZone>>, String> {
    ensure_schema(cx)?;
    let cache = cx
        .host_shared_state()
        .get_or_init(TaxShippingCache::default);
    let p = cx.host_table_prefix();
    if let Some(zones) = cache_get(&cache.shipping_zones, &p) {
        return Ok(zones);
    }
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_shipping_zones ORDER BY sort_order ASC, id ASC"
    ))?;
    let zones = Arc::new(rows.iter().map(parse_shipping_zone_row).collect());
    cache_set(&cache.shipping_zones, p, Arc::clone(&zones));
    Ok(zones)
}

pub fn list_shipping_zones<C: PluginHost>(cx: &mut C) -> Result<Vec<ShippingZone>, String> {
    Ok((*cached_shipping_zones(cx)?).clone())
}

fn parse_shipping_method_row(r: &HashMap<String, Option<String>>) -> ShippingMethod {
    let class_costs = match row_str_ref(r, "class_costs_json").map(str::trim) {
        None | Some("") | Some("{}") => HashMap::new(),
        Some(raw) => serde_json::from_str(raw).unwrap_or_default(),
    };
    ShippingMethod {
        id: row_i64(r, "id").unwrap_or(0),
        zone_id: row_i64(r, "zone_id").unwrap_or(0),
        method_type: row_str(r, "method_type"),
        title: row_str(r, "title"),
        cost_cents: row_i64(r, "cost_cents").unwrap_or(0),
        min_order_cents: row_i64(r, "min_order_cents").unwrap_or(0),
        taxable: row_bool(r, "taxable"),
        enabled: row_bool(r, "enabled"),
        sort_order: row_i32(r, "sort_order"),
        cost_formula: row_str(r, "cost_formula"),
        class_costs,
    }
}

pub fn create_shipping_method<C: PluginHost>(
    cx: &mut C,
    mut method: ShippingMethod,
) -> Result<ShippingMethod, String> {
    ensure_schema(cx)?;
    if method.title.trim().is_empty() {
        method.title = match method.method_type.as_str() {
            "free_shipping" => "Free Shipping".into(),
            "local_pickup" => "Local Pickup".into(),
            _ => "Flat Rate".into(),
        };
    }
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_shipping_methods");
    let class_costs_json =
        serde_json::to_string(&method.class_costs).unwrap_or_else(|_| "{}".into());
    let sql = format!(
        "INSERT INTO {table} (zone_id, method_type, title, cost_cents, min_order_cents, taxable, enabled, sort_order, cost_formula, class_costs_json) \
         VALUES ({zid}, {mt}, {t}, {cost}, {min}, {tax}, {en}, {ord}, {cf}, {cc})",
        zid = method.zone_id,
        mt = sql_str(cx, &method.method_type),
        t = sql_str(cx, &method.title),
        cost = method.cost_cents,
        min = method.min_order_cents,
        tax = i32::from(method.taxable),
        en = i32::from(method.enabled),
        ord = method.sort_order,
        cf = sql_str(cx, &method.cost_formula),
        cc = sql_str(cx, &class_costs_json),
    );
    method.id = insert_returning_id(cx, &sql, &table)?;
    invalidate_shipping_methods_cache(cx);
    Ok(method)
}

pub fn update_shipping_method<C: PluginHost>(
    cx: &mut C,
    mut method: ShippingMethod,
) -> Result<ShippingMethod, String> {
    ensure_schema(cx)?;
    if method.id <= 0 {
        return Err("Invalid shipping method ID".into());
    }
    if method.title.trim().is_empty() {
        method.title = match method.method_type.as_str() {
            "free_shipping" => "Free Shipping".into(),
            "local_pickup" => "Local Pickup".into(),
            _ => "Flat Rate".into(),
        };
    }
    let p = cx.host_table_prefix();
    let table = format!("{p}wc_shipping_methods");
    let existing = cx.host_db_query(&format!(
        "SELECT id FROM {table} WHERE id = {} LIMIT 1",
        method.id
    ))?;
    if existing.is_empty() {
        return Err(format!("Shipping method #{} not found", method.id));
    }
    let class_costs_json =
        serde_json::to_string(&method.class_costs).unwrap_or_else(|_| "{}".into());
    let sql = format!(
        "UPDATE {table} SET \
         zone_id = {zid}, method_type = {mt}, title = {t}, cost_cents = {cost}, \
         min_order_cents = {min}, taxable = {tax}, enabled = {en}, sort_order = {ord}, \
         cost_formula = {cf}, class_costs_json = {cc} \
         WHERE id = {id}",
        id = method.id,
        zid = method.zone_id,
        mt = sql_str(cx, &method.method_type),
        t = sql_str(cx, &method.title),
        cost = method.cost_cents,
        min = method.min_order_cents,
        tax = i32::from(method.taxable),
        en = i32::from(method.enabled),
        ord = method.sort_order,
        cf = sql_str(cx, &method.cost_formula),
        cc = sql_str(cx, &class_costs_json),
    );
    cx.host_db_execute(&sql)?;
    invalidate_shipping_methods_cache(cx);
    Ok(method)
}

pub fn delete_shipping_method<C: PluginHost>(cx: &mut C, method_id: i64) -> Result<bool, String> {
    ensure_schema(cx)?;
    let p = cx.host_table_prefix();
    let n = cx.host_db_execute(&format!(
        "DELETE FROM {p}wc_shipping_methods WHERE id = {method_id}"
    ))?;
    if n > 0 {
        invalidate_shipping_methods_cache(cx);
    }
    Ok(n > 0)
}

fn cached_shipping_methods<C: PluginHost>(cx: &mut C) -> Result<Arc<Vec<ShippingMethod>>, String> {
    ensure_schema(cx)?;
    let cache = cx
        .host_shared_state()
        .get_or_init(TaxShippingCache::default);
    let p = cx.host_table_prefix();
    if let Some(methods) = cache_get(&cache.shipping_methods, &p) {
        return Ok(methods);
    }
    let rows = cx.host_db_query(&format!(
        "SELECT * FROM {p}wc_shipping_methods ORDER BY sort_order ASC, id ASC"
    ))?;
    let methods = Arc::new(rows.iter().map(parse_shipping_method_row).collect());
    cache_set(&cache.shipping_methods, p, Arc::clone(&methods));
    Ok(methods)
}

pub fn list_shipping_methods<C: PluginHost>(
    cx: &mut C,
    zone_id: Option<i64>,
) -> Result<Vec<ShippingMethod>, String> {
    let all = cached_shipping_methods(cx)?;
    match zone_id {
        Some(zid) => Ok(all.iter().filter(|m| m.zone_id == zid).cloned().collect()),
        None => Ok((*all).clone()),
    }
}

// --- WooCommerce Flat-Rate Formula Evaluator ---

fn parse_fee_shortcode(attr_str: &str, cost_val: f64) -> Result<f64, String> {
    let mut percent: Option<f64> = None;
    let mut min_fee: Option<f64> = None;
    let mut max_fee: Option<f64> = None;

    let bytes = attr_str.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        let key = &attr_str[key_start..i];
        if key.is_empty() {
            return Err(format!(
                "Invalid attribute in [fee] shortcode: '{attr_str}'"
            ));
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            return Err(format!("Expected '=' after '{key}' in [fee] shortcode"));
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(format!("Missing value for '{key}' in [fee] shortcode"));
        }
        let val_str = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            if i >= bytes.len() {
                return Err(format!("Unclosed quote for '{key}' in [fee] shortcode"));
            }
            let s = &attr_str[val_start..i];
            i += 1;
            s
        } else {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            &attr_str[val_start..i]
        };

        let cleaned = val_str.trim().trim_end_matches('%');
        let parsed: f64 = cleaned
            .parse()
            .map_err(|_| format!("Invalid numeric value '{val_str}' for '{key}' in [fee]"))?;
        if !parsed.is_finite() {
            return Err(format!("Non-finite value for '{key}' in [fee]"));
        }
        match key.to_ascii_lowercase().as_str() {
            "percent" => percent = Some(parsed),
            "min_fee" => min_fee = Some(parsed),
            "max_fee" => max_fee = Some(parsed),
            _ => {}
        }
    }

    let pct = percent.unwrap_or(0.0);
    let mut fee = cost_val * (pct / 100.0);
    if let Some(min_f) = min_fee
        && fee < min_f
    {
        fee = min_f;
    }
    if let Some(max_f) = max_fee
        && fee > max_f
    {
        fee = max_f;
    }
    Ok(fee)
}

fn expand_shipping_shortcodes(
    formula: &str,
    qty_val: f64,
    cost_val: f64,
) -> Result<String, String> {
    let mut out = String::with_capacity(formula.len() + 16);
    let mut rest = formula;
    while let Some(open_idx) = rest.find('[') {
        out.push_str(&rest[..open_idx]);
        let after_open = &rest[open_idx + 1..];
        let Some(close_idx) = after_open.find(']') else {
            return Err("Unclosed shortcode '[' in shipping formula".into());
        };
        let inner = after_open[..close_idx].trim();
        if inner.eq_ignore_ascii_case("qty") {
            let _ = write!(out, "{qty_val}");
        } else if inner.eq_ignore_ascii_case("cost") {
            let _ = write!(out, "{cost_val:.6}");
        } else if inner.len() >= 3
            && inner.as_bytes()[..3].eq_ignore_ascii_case(b"fee")
            && (inner.len() == 3 || inner.as_bytes()[3].is_ascii_whitespace())
        {
            let fee = parse_fee_shortcode(&inner[3..], cost_val)?;
            let _ = write!(out, "{fee:.6}");
        } else {
            return Err(format!("Unknown shipping formula shortcode '[{inner}]'"));
        }
        rest = &after_open[close_idx + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

struct FormulaParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> FormulaParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Result<f64, String> {
        let mut left = self.parse_term()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    left += self.parse_term()?;
                }
                Some(b'-') => {
                    self.pos += 1;
                    left -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_term(&mut self) -> Result<f64, String> {
        let mut left = self.parse_unary()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    left *= self.parse_unary()?;
                }
                Some(b'/') => {
                    self.pos += 1;
                    let right = self.parse_unary()?;
                    if right.abs() < f64::EPSILON {
                        return Err("Division by zero in shipping formula".into());
                    }
                    left /= right;
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            Some(b'-') => {
                self.pos += 1;
                Ok(-self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<f64, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'(') => {
                self.pos += 1;
                let val = self.parse_expr()?;
                self.skip_ws();
                if self.peek() != Some(b')') {
                    return Err("Missing closing ')' in shipping formula".into());
                }
                self.pos += 1;
                Ok(val)
            }
            Some(b) if b.is_ascii_digit() || b == b'.' => self.parse_number(),
            Some(b) => Err(format!(
                "Unexpected character '{}' in shipping formula",
                b as char
            )),
            None => Err("Unexpected end of shipping formula".into()),
        }
    }

    fn parse_number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        let mut seen_dot = false;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else if b == b'.' && !seen_dot {
                seen_dot = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "Invalid UTF-8 in shipping formula".to_owned())?;
        let val: f64 = slice
            .parse()
            .map_err(|_| format!("Invalid number '{slice}' in shipping formula"))?;
        if !val.is_finite() {
            return Err("Non-finite number in shipping formula".into());
        }
        Ok(val)
    }
}

/// Evaluate a WooCommerce flat-rate shipping formula into integer minor units.
///
/// Supports plain numbers (`"10"`, `"12.50"`), `[qty]`, `[cost]`,
/// `[fee percent="10" min_fee="5" max_fee="25"]`, and standard arithmetic
/// (`+`, `-`, `*`, `/`, parentheses).
pub fn evaluate_shipping_formula(
    formula: &str,
    qty: i32,
    subtotal_cents: i64,
    currency: &str,
) -> Result<i64, String> {
    let trimmed = formula.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let info = crate::money::currency_info(currency);
    let scale = 10_f64.powi(i32::from(info.minor_units));
    let cost_val = (subtotal_cents as f64) / scale;
    let qty_val = f64::from(qty.max(0));

    let expanded = expand_shipping_shortcodes(trimmed, qty_val, cost_val)?;
    let mut parser = FormulaParser::new(&expanded);
    let val = parser.parse_expr()?;
    parser.skip_ws();
    if parser.pos < parser.bytes.len() {
        return Err(format!(
            "Unexpected trailing expression in shipping formula: '{}'",
            String::from_utf8_lossy(&parser.bytes[parser.pos..])
        ));
    }
    if !val.is_finite() {
        return Err("Shipping formula evaluated to a non-finite value".into());
    }
    Ok(((val * scale).round() as i64).max(0))
}

fn find_class_cost_formula<'a>(
    class_costs: &'a HashMap<String, String>,
    slug: &str,
) -> Option<&'a str> {
    class_costs
        .iter()
        .find(|(k, _)| {
            let kn = k.trim();
            if slug == "no_class" {
                kn.is_empty() || kn.eq_ignore_ascii_case("no_class")
            } else {
                kn.eq_ignore_ascii_case(slug)
            }
        })
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
}

/// Resolve eligible shipping methods for the destination without per-class buckets.
pub fn resolve_shipping_options<C: PluginHost>(
    cx: &mut C,
    country: &str,
    state: &str,
    postcode: &str,
    subtotal_cents: i64,
    settings: &CommerceSettings,
) -> Result<Vec<ShippingRateOption>, String> {
    resolve_shipping_options_with_classes(
        cx,
        country,
        state,
        postcode,
        subtotal_cents,
        1,
        &HashMap::new(),
        settings,
    )
}

/// Resolve eligible shipping methods for a destination, evaluating `cost_formula`
/// and per-shipping-class `class_costs` (falling back to `wc_shipping_classes.extra_cost_cents`
/// when a class has no method-level override).
#[allow(clippy::too_many_arguments)]
pub fn resolve_shipping_options_with_classes<C: PluginHost>(
    cx: &mut C,
    country: &str,
    state: &str,
    postcode: &str,
    subtotal_cents: i64,
    total_qty: i32,
    class_buckets: &HashMap<String, (i32, i64)>,
    settings: &CommerceSettings,
) -> Result<Vec<ShippingRateOption>, String> {
    let zones = cached_shipping_zones(cx)?;
    let Some(matched_zone_id) = zones
        .iter()
        .find(|z| zone_matches(z, country, state, postcode))
        .map(|z| z.id)
    else {
        return Ok(Vec::new());
    };

    // Normalize class buckets deterministically (mapping "" -> "no_class").
    let mut normalized_buckets: BTreeMap<String, (i32, i64)> = BTreeMap::new();
    for (raw_key, &(b_qty, b_sub)) in class_buckets {
        let key = {
            let trimmed = raw_key.trim().to_ascii_lowercase();
            if trimmed.is_empty() {
                "no_class".to_owned()
            } else {
                trimmed
            }
        };
        let entry = normalized_buckets.entry(key).or_insert((0, 0));
        entry.0 = entry.0.saturating_add(b_qty);
        entry.1 = entry.1.saturating_add(b_sub);
    }

    let mut cached_classes: Option<Vec<crate::tags_attrs::ShippingClass>> = None;
    let all_methods = cached_shipping_methods(cx)?;
    let mut rates = Vec::new();
    for m in all_methods.iter().filter(|m| m.zone_id == matched_zone_id) {
        if !m.enabled {
            continue;
        }
        if m.method_type == "free_shipping"
            && m.min_order_cents > 0
            && subtotal_cents < m.min_order_cents
        {
            continue;
        }
        let cost = match m.method_type.as_str() {
            "free_shipping" => 0,
            "flat_rate" => {
                let mut total = if !m.cost_formula.trim().is_empty() {
                    evaluate_shipping_formula(
                        &m.cost_formula,
                        total_qty,
                        subtotal_cents,
                        &settings.currency,
                    )
                    .unwrap_or(m.cost_cents)
                } else {
                    m.cost_cents
                };
                for (slug, &(b_qty, b_sub)) in &normalized_buckets {
                    if let Some(class_formula) = find_class_cost_formula(&m.class_costs, slug) {
                        if let Ok(class_cost) = evaluate_shipping_formula(
                            class_formula,
                            b_qty,
                            b_sub,
                            &settings.currency,
                        ) {
                            total = total.saturating_add(class_cost);
                        }
                    } else if slug != "no_class" {
                        if cached_classes.is_none() {
                            cached_classes = Some(crate::tags_attrs::list_shipping_classes(cx)?);
                        }
                        if let Some(classes) = &cached_classes
                            && let Some(sc) = classes.iter().find(|c| {
                                c.slug.eq_ignore_ascii_case(slug)
                                    || c.name.eq_ignore_ascii_case(slug)
                            })
                        {
                            total = total.saturating_add(sc.extra_cost_cents.max(0));
                        }
                    }
                }
                total
            }
            _ => {
                if !m.cost_formula.trim().is_empty() {
                    evaluate_shipping_formula(
                        &m.cost_formula,
                        total_qty,
                        subtotal_cents,
                        &settings.currency,
                    )
                    .unwrap_or(m.cost_cents)
                } else {
                    m.cost_cents
                }
            }
        };
        rates.push(ShippingRateOption {
            id: format!("{}:{}", m.method_type, m.id),
            method_id: m.id,
            method_type: m.method_type.clone(),
            label: m.title.clone(),
            cost_cents: cost,
            taxable: m.taxable,
        });
    }
    Ok(rates)
}

fn zone_matches(zone: &ShippingZone, country: &str, state: &str, postcode: &str) -> bool {
    let country_ok =
        zone.countries.is_empty() || zone.countries.iter().any(|c| field_matches(c, country));
    let state_ok = zone.states.is_empty() || zone.states.iter().any(|s| field_matches(s, state));
    let pc_ok =
        zone.postcodes.is_empty() || zone.postcodes.iter().any(|pc| field_matches(pc, postcode));
    country_ok && state_ok && pc_ok
}

/// Resolve all eligible shipping methods for the destination and order subtotal.
pub fn available_shipping_rates<C: PluginHost>(
    cx: &mut C,
    country: &str,
    state: &str,
    postcode: &str,
    subtotal_after_discount_cents: i64,
    coupon_free_shipping: bool,
    needs_shipping: bool,
) -> Result<Vec<ShippingRateOption>, String> {
    available_shipping_rates_with_surcharge(
        cx,
        country,
        state,
        postcode,
        subtotal_after_discount_cents,
        coupon_free_shipping,
        needs_shipping,
        &[],
    )
}

/// Resolve all eligible shipping methods for the destination, order subtotal, and
/// per-shipping-class surcharges (added to `flat_rate` methods).
#[allow(clippy::too_many_arguments)]
pub fn available_shipping_rates_with_surcharge<C: PluginHost>(
    cx: &mut C,
    country: &str,
    state: &str,
    postcode: &str,
    subtotal_after_discount_cents: i64,
    coupon_free_shipping: bool,
    needs_shipping: bool,
    shipping_class_slugs: &[String],
) -> Result<Vec<ShippingRateOption>, String> {
    if !needs_shipping {
        return Ok(Vec::new());
    }
    let zones = cached_shipping_zones(cx)?;
    let Some(matched_zone_id) = zones
        .iter()
        .find(|z| zone_matches(z, country, state, postcode))
        .map(|z| z.id)
    else {
        return Ok(Vec::new());
    };
    let has_non_empty_class = shipping_class_slugs.iter().any(|s| !s.trim().is_empty());
    let surcharge_cents = if !has_non_empty_class {
        0
    } else {
        let classes = crate::tags_attrs::list_shipping_classes(cx)?;
        let mut seen: Vec<String> = Vec::new();
        let mut total = 0i64;
        for raw_slug in shipping_class_slugs {
            let slug = raw_slug.trim().to_ascii_lowercase();
            if slug.is_empty() || seen.contains(&slug) {
                continue;
            }
            seen.push(slug.clone());
            if let Some(sc) = classes
                .iter()
                .find(|c| c.slug.eq_ignore_ascii_case(&slug) || c.name.eq_ignore_ascii_case(&slug))
            {
                total = total.saturating_add(sc.extra_cost_cents.max(0));
            }
        }
        total
    };
    let all_methods = cached_shipping_methods(cx)?;
    let mut rates = Vec::new();
    for m in all_methods.iter().filter(|m| m.zone_id == matched_zone_id) {
        if !m.enabled {
            continue;
        }
        if m.method_type == "free_shipping"
            && !coupon_free_shipping
            && m.min_order_cents > 0
            && subtotal_after_discount_cents < m.min_order_cents
        {
            continue;
        }
        let cost = match m.method_type.as_str() {
            "free_shipping" => 0,
            "flat_rate" => m.cost_cents.saturating_add(surcharge_cents),
            _ => m.cost_cents,
        };
        rates.push(ShippingRateOption {
            id: format!("{}:{}", m.method_type, m.id),
            method_id: m.id,
            method_type: m.method_type.clone(),
            label: m.title.clone(),
            cost_cents: cost,
            taxable: m.taxable,
        });
    }
    if coupon_free_shipping && !rates.iter().any(|r| r.method_type == "free_shipping") {
        rates.insert(
            0,
            ShippingRateOption {
                id: "free_shipping:coupon".into(),
                method_id: 0,
                method_type: "free_shipping".into(),
                label: "Free Shipping (Coupon)".into(),
                cost_cents: 0,
                taxable: false,
            },
        );
    }
    Ok(rates)
}

pub fn tax_rate_to_wc_json(r: &TaxRate) -> JsonValue {
    json!({
        "id": r.id,
        "country": r.country,
        "state": r.state,
        "postcode": r.postcode,
        "city": r.city,
        "rate": bps_to_percent_str(r.rate_bps),
        "name": r.name,
        "priority": r.priority,
        "compound": r.compound,
        "shipping": r.shipping_taxable,
        "class": r.tax_class,
    })
}

pub fn shipping_zone_to_wc_json(
    z: &ShippingZone,
    methods: &[ShippingMethod],
    settings: &CommerceSettings,
) -> JsonValue {
    let m_json: Vec<JsonValue> = methods
        .iter()
        .filter(|m| m.zone_id == z.id)
        .map(|m| {
            json!({
                "id": m.id,
                "method_id": m.method_type,
                "title": m.title,
                "cost": cents_to_decimal_str(m.cost_cents, &settings.currency),
                "cost_formula": m.cost_formula,
                "class_costs": m.class_costs,
                "min_amount": cents_to_decimal_str(m.min_order_cents, &settings.currency),
                "enabled": m.enabled,
                "order": m.sort_order,
            })
        })
        .collect();
    json!({
        "id": z.id,
        "name": z.name,
        "order": z.sort_order,
        "countries": z.countries,
        "states": z.states,
        "postcodes": z.postcodes,
        "methods": m_json,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cart::Address;

    #[test]
    fn shipping_formula_evaluation_supports_math_and_shortcodes() {
        assert_eq!(
            evaluate_shipping_formula("10", 1, 5000, "USD").unwrap(),
            1000
        );
        assert_eq!(
            evaluate_shipping_formula("12.50", 1, 5000, "USD").unwrap(),
            1250
        );
        assert_eq!(
            evaluate_shipping_formula("10 + 2 * [qty]", 3, 5000, "USD").unwrap(),
            1600
        );
        assert_eq!(
            evaluate_shipping_formula("(5 + [qty]) * 2.5", 3, 5000, "USD").unwrap(),
            2000
        );
        assert_eq!(
            evaluate_shipping_formula("[cost] * 0.10", 2, 2800, "USD").unwrap(),
            280
        );
        // [fee] with min_fee and max_fee clamping
        assert_eq!(
            evaluate_shipping_formula(
                r#"[fee percent="10" min_fee="5" max_fee="25"]"#,
                1,
                2800,
                "USD"
            )
            .unwrap(),
            500
        );
        assert_eq!(
            evaluate_shipping_formula(
                r#"[fee percent="10" min_fee="5" max_fee="25"]"#,
                1,
                10_000,
                "USD"
            )
            .unwrap(),
            1000
        );
        assert_eq!(
            evaluate_shipping_formula(
                r#"[fee percent="10" min_fee="5" max_fee="25"]"#,
                1,
                50_000,
                "USD"
            )
            .unwrap(),
            2500
        );
        assert_eq!(
            evaluate_shipping_formula(r#"10 + [fee percent="10" min_fee="4"]"#, 2, 10_000, "USD")
                .unwrap(),
            2000
        );
        // Zero-decimal currency (JPY)
        assert_eq!(
            evaluate_shipping_formula("500 + [qty] * 100", 3, 2000, "JPY").unwrap(),
            800
        );
        // Invalid formulas return Err
        assert!(evaluate_shipping_formula("10 / 0", 1, 1000, "USD").is_err());
        assert!(evaluate_shipping_formula("10 + [unknown]", 1, 1000, "USD").is_err());
    }

    #[test]
    fn tax_helpers_cover_classes_address_shipping_and_display_price() {
        let mut settings = CommerceSettings {
            store_country: "US".into(),
            store_state: "OR".into(),
            store_postcode: "97201".into(),
            store_city: "Portland".into(),
            taxes_enabled: true,
            ..Default::default()
        };

        let classes = list_tax_classes(&settings);
        assert_eq!(classes[0], (String::new(), "Standard".to_owned()));
        assert_eq!(
            classes[1],
            ("reduced-rate".to_owned(), "Reduced rate".to_owned())
        );
        assert_eq!(classes[2], ("zero-rate".to_owned(), "Zero rate".to_owned()));

        let shipping = Address {
            country: "US".into(),
            state: "CA".into(),
            postcode: "94107".into(),
            city: "San Francisco".into(),
            ..Default::default()
        };
        let billing = Address {
            country: "US".into(),
            state: "NY".into(),
            postcode: "10001".into(),
            city: "New York".into(),
            ..Default::default()
        };

        settings.tax_based_on = "shipping".into();
        assert_eq!(
            resolve_tax_address(&shipping, &billing, &settings),
            (
                "US".into(),
                "CA".into(),
                "94107".into(),
                "San Francisco".into()
            )
        );
        settings.tax_based_on = "billing".into();
        assert_eq!(
            resolve_tax_address(&shipping, &billing, &settings),
            ("US".into(), "NY".into(), "10001".into(), "New York".into())
        );
        settings.tax_based_on = "base".into();
        assert_eq!(
            resolve_tax_address(&shipping, &billing, &settings),
            ("US".into(), "OR".into(), "97201".into(), "Portland".into())
        );

        // Shipping tax class resolution
        settings.shipping_tax_class = String::new();
        assert_eq!(
            resolve_shipping_tax_class(&settings, &["reduced-rate".into(), "".into()]),
            ""
        );
        assert_eq!(
            resolve_shipping_tax_class(&settings, &["reduced-rate".into()]),
            "reduced-rate"
        );
        settings.shipping_tax_class = "standard".into();
        assert_eq!(
            resolve_shipping_tax_class(&settings, &["reduced-rate".into()]),
            ""
        );
        settings.shipping_tax_class = "zero-rate".into();
        assert_eq!(
            resolve_shipping_tax_class(&settings, &["".into()]),
            "zero-rate"
        );

        // Display price across all 4 combinations of prices_include_tax x display mode
        let rates = vec![TaxRate {
            id: 1,
            country: "US".into(),
            state: "OR".into(),
            rate_bps: 1000, // 10%
            name: "Tax".into(),
            priority: 1,
            ..Default::default()
        }];

        // Excl entered -> Excl display = unchanged
        settings.prices_include_tax = false;
        settings.tax_display_shop = "excl".into();
        assert_eq!(
            calculate_display_price(1000, "", &settings, &rates, false),
            1000
        );
        // Excl entered -> Incl display = +10%
        settings.tax_display_shop = "incl".into();
        assert_eq!(
            calculate_display_price(1000, "", &settings, &rates, false),
            1100
        );
        // Incl entered -> Incl display = unchanged
        settings.prices_include_tax = true;
        settings.tax_display_cart = "incl".into();
        assert_eq!(
            calculate_display_price(1100, "", &settings, &rates, true),
            1100
        );
        // Incl entered -> Excl display = tax extracted
        settings.tax_display_cart = "excl".into();
        assert_eq!(
            calculate_display_price(1100, "", &settings, &rates, true),
            1000
        );
    }
}
