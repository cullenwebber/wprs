//! `wp-admin/includes/class-wp-privacy-policy-content.php`,
//! `wp-admin/includes/class-wp-community-events.php`,
//! `wp-admin/includes/credits.php`, and
//! `wp-admin/includes/translation-install.php`.
//!
//! Ported from pinned WordPress 7.2 (29 symbols total):
//! - `WP_Privacy_Policy_Content` (6): `__construct`, `add`,
//!   `add_suggested_content`, `_policy_page_updated`,
//!   `policy_text_changed_notice`, `notice`.
//! - `WP_Community_Events` (12): class + `__construct`,
//!   `get_unsafe_client_ip`, `coordinates_match`,
//!   `get_events_transient_key`, `get_request_args`, `cache_events`,
//!   `get_cached_events`, `trim_events`, `get_events`,
//!   `format_event_data_time`, `maybe_log_events_response`.
//! - `credits.php` (5): `_wp_credits_add_profile_link`,
//!   `_wp_credits_build_object_link`, `wp_credits_section_title`,
//!   `wp_credits_section_list`, `wp_credits`.
//! - `translation-install.php` (6): `translations_api`,
//!   `wp_get_available_translations`, `wp_install_language_form`,
//!   `wp_download_language_pack`, hooks `translations_api`,
//!   `translations_api_result`.

use crate::admin_extras::md5_hex;
use crate::upgrade_helpers::UpgradeDbContext;
use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use wprs_formatting::url::esc_url;
use wprs_hooks::apply_filters;
use wprs_model::ModelError;
use wprs_options::site_transients;
use wprs_php::{Key, PhpArray, Value};

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn str_val(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn val_str(v: &Value) -> String {
    String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
}

fn esc_html_basic(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
}

fn esc_url_str<C: UpgradeDbContext>(ctx: &mut C, url: &str) -> String {
    esc_url(ctx, str_val(url), Value::Null, str_val("display"))
        .map(|v| val_str(&v))
        .unwrap_or_else(|_| url.to_owned())
}

fn make_wp_error(code: &str, message: &str) -> Value {
    let mut errors = PhpArray::new();
    let mut msgs = PhpArray::new();
    msgs.insert(Key::Int(0), str_val(message));
    errors.insert(key(code), Value::Array(msgs));
    let mut props = PhpArray::new();
    props.insert(key("errors"), Value::Array(errors));
    props.insert(key("error_data"), Value::Array(PhpArray::new()));
    Value::Object {
        class: "WP_Error".into(),
        properties: props,
    }
}

fn wp_admin_notice_html(
    message: &str,
    notice_type: &str,
    extra_classes: &[&str],
    dismissible: bool,
) -> String {
    let mut classes = vec!["notice".to_owned()];
    if !notice_type.is_empty() {
        classes.push(format!("notice-{notice_type}"));
    }
    if dismissible {
        classes.push("is-dismissible".to_owned());
    }
    for &c in extra_classes {
        classes.push(c.to_owned());
    }
    format!(
        "<div class=\"{}\"><p>{message}</p></div>",
        classes.join(" ")
    )
}

// ---------------------------------------------------------------------------
// wp-admin/includes/class-wp-privacy-policy-content.php (6 remaining methods)
// ---------------------------------------------------------------------------

/// `WP_Privacy_Policy_Content` singleton state and methods.
#[derive(Clone, Debug, Default)]
pub struct WpPrivacyPolicyContent {
    policy_content: Vec<(String, String)>,
}

impl WpPrivacyPolicyContent {
    /// `WP_Privacy_Policy_Content::__construct()`.
    pub fn new() -> Self {
        Self::default()
    }

    /// `WP_Privacy_Policy_Content::add()`.
    pub fn add(&mut self, plugin_name: &str, policy_text: &str) {
        if plugin_name.is_empty() || policy_text.is_empty() {
            return;
        }
        let pair = (plugin_name.to_owned(), policy_text.to_owned());
        if !self.policy_content.contains(&pair) {
            self.policy_content.push(pair);
        }
    }

    /// `WP_Privacy_Policy_Content::add_suggested_content()`.
    pub fn add_suggested_content(&mut self, default_content: &str) {
        self.add("WPRS", default_content);
    }

    pub fn items(&self) -> &[(String, String)] {
        &self.policy_content
    }

    /// `WP_Privacy_Policy_Content::policy_text_changed_notice()`.
    pub fn policy_text_changed_notice<C: UpgradeDbContext>(
        ctx: &mut C,
        screen_id: &str,
        admin_base_url: &str,
    ) -> String {
        if screen_id != "privacy" {
            return String::new();
        }
        let base = admin_base_url.trim_end_matches('/');
        let guide_url = esc_url_str(
            ctx,
            &format!("{base}/privacy-policy-guide.php?tab=policyguide"),
        );
        let msg = format!(
            "The suggested privacy policy text has changed. Please <a href=\"{guide_url}\">review the guide</a> and update your privacy policy."
        );
        wp_admin_notice_html(&msg, "warning", &["policy-text-updated"], true)
    }

    /// `WP_Privacy_Policy_Content::_policy_page_updated()`.
    ///
    /// Takes the stored `_wp_suggested_privacy_policy_content` entries and returns
    /// `(updated_cache, new_entries)` when `post_id == policy_page_id`.
    pub fn policy_page_updated(
        policy_page_id: i64,
        post_id: i64,
        old_entries: &[PhpArray],
    ) -> (bool, Vec<PhpArray>) {
        if policy_page_id == 0 || policy_page_id != post_id {
            return (false, old_entries.to_vec());
        }
        let mut done = Vec::new();
        let mut update_cache = false;
        for old_data in old_entries {
            let is_removed = old_data.get(&key("removed")).is_some_and(Value::to_bool);
            if is_removed {
                update_cache = true;
                continue;
            }
            if let Some(updated_val) = old_data.get(&key("updated"))
                && updated_val.to_bool()
            {
                let mut next = PhpArray::new();
                if let Some(pn) = old_data.get(&key("plugin_name")) {
                    next.insert(key("plugin_name"), pn.clone());
                }
                if let Some(pt) = old_data.get(&key("policy_text")) {
                    next.insert(key("policy_text"), pt.clone());
                }
                next.insert(key("added"), updated_val.clone());
                done.push(next);
                update_cache = true;
            } else {
                done.push(old_data.clone());
            }
        }
        (update_cache, done)
    }

    /// `WP_Privacy_Policy_Content::notice()` (classic editor HTML path + deleted-page reset).
    pub fn notice<C: UpgradeDbContext>(
        ctx: &mut C,
        post_id: i64,
        screen_base: &str,
        is_block_editor: bool,
        can_manage_privacy: bool,
        admin_base_url: &str,
    ) -> Result<String, ModelError> {
        if post_id <= 0 || !can_manage_privacy {
            return Ok(String::new());
        }
        let policy_page_id = wprs_options::get(ctx, "wp_page_for_privacy_policy", None)?.to_int();
        if policy_page_id > 0 {
            let posts = ctx.upgrade_table("posts")?;
            let rows = ctx.upgrade_query_rows(&format!(
                "SELECT ID FROM {posts} WHERE ID = {policy_page_id} LIMIT 1"
            ))?;
            if rows.is_empty() {
                wprs_options::update(
                    ctx,
                    "wp_page_for_privacy_policy",
                    Value::Int(0),
                    &Value::Null,
                )?;
                return Ok(String::new());
            }
        }
        if screen_base != "post" || policy_page_id != post_id {
            return Ok(String::new());
        }
        let base = admin_base_url.trim_end_matches('/');
        let url = esc_url_str(ctx, &format!("{base}/options-privacy.php?tab=policyguide"));
        let message = "Need help putting together your new Privacy Policy page? Check out the guide for recommendations on what content to include, along with policies suggested by your plugins and theme.";
        let label = "View Privacy Policy Guide.";
        if is_block_editor {
            Ok(format!(
                "wp.data.dispatch( \"core/notices\" ).createWarningNotice( \"{message}\", {{ actions: [ {{\"url\":\"{url}\",\"label\":\"{label}\"}} ], isDismissible: false }} )"
            ))
        } else {
            let full = format!(
                "{message} <a href=\"{url}\" target=\"_blank\">{label} <span class=\"screen-reader-text\">(opens in a new tab)</span></a>"
            );
            Ok(wp_admin_notice_html(
                &full,
                "warning",
                &["inline", "wp-pp-notice"],
                false,
            ))
        }
    }
}

// ---------------------------------------------------------------------------
// wp-admin/includes/class-wp-community-events.php (class + 11 methods)
// ---------------------------------------------------------------------------

/// `WP_Community_Events`.
#[derive(Clone, Debug)]
pub struct WpCommunityEvents {
    pub user_id: i64,
    pub user_location: Option<PhpArray>,
}

fn anonymize_ip(ip_addr: &str) -> String {
    if ip_addr.is_empty() {
        return "0.0.0.0".to_owned();
    }
    let mut ip = ip_addr.to_owned();
    let mut ip_prefix = "";
    let mut is_ipv6 = ip.matches(':').count() > 1;
    let is_ipv4 = ip.matches('.').count() == 3;
    if is_ipv6 && is_ipv4 {
        ip_prefix = "::ffff:";
        if let Some(pos) = ip.rfind(':') {
            ip = ip[pos + 1..].replace(']', "");
        }
        is_ipv6 = false;
    }
    if is_ipv6 {
        if let (Some(l), Some(r)) = (ip.find('['), ip.find(']')) {
            ip = ip[l + 1..r].to_owned();
        } else if ip.contains('[') || ip.contains(']') {
            return "::".to_owned();
        }
        if let Some(pct) = ip.find('%') {
            ip.truncate(pct);
        }
        if !ip.chars().all(|c| c.is_ascii_hexdigit() || c == ':') {
            return "::".to_owned();
        }
        if let Ok(v6) = ip.parse::<Ipv6Addr>() {
            let seg = v6.segments();
            let masked = Ipv6Addr::new(seg[0], seg[1], seg[2], seg[3], 0, 0, 0, 0);
            return masked.to_string();
        }
        return "::".to_owned();
    }
    if is_ipv4 {
        let stripped = ip.split(':').next().unwrap_or(&ip);
        if let Ok(v4) = stripped.parse::<Ipv4Addr>() {
            let oct = v4.octets();
            return format!("{ip_prefix}{}.{}.{}.0", oct[0], oct[1], oct[2]);
        }
    }
    "0.0.0.0".to_owned()
}

fn decode_html_entities_basic(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&ndash;", "\u{2013}")
        .replace("&mdash;", "\u{2014}")
}

/// Format Unix timestamp (UTC) as `(year, month 1..=12, day 1..=31, weekday 0=Sun..6=Sat, hour, min)`.
fn utc_ymdw_hm(ts: i64) -> (i64, usize, i64, usize, i64, i64) {
    let days = ts.div_euclid(86400);
    let secs = ts.rem_euclid(86400);
    let hour = secs / 3600;
    let min = (secs % 3600) / 60;
    // 1970-01-01 was Thursday (4)
    let wday = ((days + 4).rem_euclid(7)) as usize;
    // Civil from days (Howard Hinnant algorithm)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as usize, d, wday, hour, min)
}

fn parse_iso_utc_ts(s: &str) -> Option<i64> {
    // Parse "YYYY-MM-DD HH:MM:SS" or "YYYY-MM-DD"
    let b = s.as_bytes();
    if b.len() < 10 {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: i64 = s[5..7].parse().ok()?;
    let d: i64 = s[8..10].parse().ok()?;
    let (hh, mm, ss): (i64, i64, i64) = if b.len() >= 19 {
        (
            s[11..13].parse().ok()?,
            s[14..16].parse().ok()?,
            s[17..19].parse().ok()?,
        )
    } else {
        (0, 0, 0)
    };
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + hh * 3600 + mm * 60 + ss)
}

fn format_time_simple(fmt: &str, hour: i64, min: i64) -> String {
    let mut out = String::new();
    let h12 = match hour % 12 {
        0 => 12,
        n => n,
    };
    let ampm = if hour < 12 { "am" } else { "pm" };
    let ampm_u = if hour < 12 { "AM" } else { "PM" };
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            'g' => out.push_str(&h12.to_string()),
            'G' => out.push_str(&hour.to_string()),
            'h' => out.push_str(&format!("{h12:02}")),
            'H' => out.push_str(&format!("{hour:02}")),
            'i' => out.push_str(&format!("{min:02}")),
            'a' => out.push_str(ampm),
            'A' => out.push_str(ampm_u),
            other => out.push(other),
        }
    }
    out
}

impl WpCommunityEvents {
    /// `WP_Community_Events::__construct()`.
    pub fn new(user_id: i64, user_location: Option<PhpArray>) -> Self {
        Self {
            user_id: user_id.abs(),
            user_location,
        }
    }

    /// `WP_Community_Events::get_unsafe_client_ip()`.
    pub fn get_unsafe_client_ip(server: &HashMap<String, String>) -> Value {
        const HEADERS: &[&str] = &[
            "HTTP_CLIENT_IP",
            "HTTP_X_FORWARDED_FOR",
            "HTTP_X_FORWARDED",
            "HTTP_X_CLUSTER_CLIENT_IP",
            "HTTP_FORWARDED_FOR",
            "HTTP_FORWARDED",
            "REMOTE_ADDR",
        ];
        let mut client_ip: Option<String> = None;
        for &h in HEADERS {
            if let Some(v) = server.get(h) {
                let first = v.split(',').next().unwrap_or("").trim();
                client_ip = Some(first.to_owned());
                break;
            }
        }
        let Some(ip) = client_ip else {
            return Value::Bool(false);
        };
        if ip.is_empty() {
            return Value::Bool(false);
        }
        let anon = anonymize_ip(&ip);
        if anon == "0.0.0.0" || anon == "::" {
            Value::Bool(false)
        } else {
            str_val(&anon)
        }
    }

    /// `WP_Community_Events::coordinates_match()`.
    pub fn coordinates_match(a: &PhpArray, b: &PhpArray) -> bool {
        let (Some(ala), Some(alo), Some(bla), Some(blo)) = (
            a.get(&key("latitude")),
            a.get(&key("longitude")),
            b.get(&key("latitude")),
            b.get(&key("longitude")),
        ) else {
            return false;
        };
        ala == bla && alo == blo
    }

    /// `WP_Community_Events::get_events_transient_key()`.
    pub fn get_events_transient_key(location: &PhpArray) -> Value {
        if let Some(ip) = location.get(&key("ip"))
            && !matches!(ip, Value::Null)
        {
            return str_val(&format!(
                "community-events-{}",
                md5_hex(&ip.to_string_bytes())
            ));
        }
        if let (Some(lat), Some(lon)) = (
            location.get(&key("latitude")),
            location.get(&key("longitude")),
        ) && !matches!(lat, Value::Null)
            && !matches!(lon, Value::Null)
        {
            let mut joined = lat.to_string_bytes();
            joined.extend_from_slice(&lon.to_string_bytes());
            return str_val(&format!("community-events-{}", md5_hex(&joined)));
        }
        Value::Bool(false)
    }

    /// `WP_Community_Events::get_request_args()`.
    pub fn get_request_args(
        &self,
        search: &str,
        timezone: &str,
        client_ip: Value,
        user_locale: &str,
    ) -> PhpArray {
        let mut body = PhpArray::new();
        body.insert(key("number"), Value::Int(5));
        body.insert(key("ip"), client_ip);

        let has_coords = search.is_empty()
            && self.user_location.as_ref().is_some_and(|loc| {
                loc.get(&key("latitude")).is_some() && loc.get(&key("longitude")).is_some()
            });
        if has_coords {
            let loc = self.user_location.as_ref().unwrap();
            body.insert(
                key("latitude"),
                loc.get(&key("latitude")).cloned().unwrap_or(Value::Null),
            );
            body.insert(
                key("longitude"),
                loc.get(&key("longitude")).cloned().unwrap_or(Value::Null),
            );
        } else {
            body.insert(key("locale"), str_val(user_locale));
            if !timezone.is_empty() {
                body.insert(key("timezone"), str_val(timezone));
            }
            if !search.is_empty() {
                body.insert(key("location"), str_val(search));
            }
        }

        let mut outer = PhpArray::new();
        outer.insert(key("body"), Value::Array(body));
        outer
    }

    /// `WP_Community_Events::cache_events()`.
    pub fn cache_events<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        events: &PhpArray,
        expiration: Option<i64>,
    ) -> Result<bool, ModelError> {
        let loc = match events.get(&key("location")) {
            Some(Value::Array(a)) => a,
            _ => return Ok(false),
        };
        let tkey = Self::get_events_transient_key(loc);
        let Value::String(kb) = tkey else {
            return Ok(false);
        };
        let key_str = String::from_utf8_lossy(&kb).into_owned();
        let exp = match expiration {
            Some(e) if e != 0 => e.abs(),
            _ => 12 * 3600,
        };
        Ok(site_transients::set(
            ctx,
            &key_str,
            Value::Array(events.clone()),
            &Value::Int(exp),
        )?)
    }

    /// `WP_Community_Events::trim_events()`.
    pub fn trim_events(events: &PhpArray, now: i64) -> PhpArray {
        let mut future: Vec<PhpArray> = Vec::new();
        for (_, ev) in events.iter() {
            let Value::Array(mut e) = ev.clone() else {
                continue;
            };
            let end_time = e
                .get(&key("end_unix_timestamp"))
                .map(Value::to_int)
                .unwrap_or(0);
            if now < end_time {
                if let Some(t) = e.get(&key("title")) {
                    let decoded = decode_html_entities_basic(&val_str(t));
                    e.insert(key("title"), str_val(&decoded));
                }
                future.push(e);
            }
        }
        let first_wc = future
            .iter()
            .find(|e| e.get(&key("type")).map(val_str).as_deref() == Some("wordcamp"))
            .cloned();
        let mut trimmed: Vec<PhpArray> = future.into_iter().take(3).collect();
        let has_wc = trimmed
            .iter()
            .any(|e| e.get(&key("type")).map(val_str).as_deref() == Some("wordcamp"));
        if let Some(wc) = first_wc
            && !has_wc
            && !trimmed.is_empty()
        {
            trimmed.pop();
            trimmed.push(wc);
        }
        let mut out = PhpArray::new();
        for (i, e) in trimmed.into_iter().enumerate() {
            out.insert(Key::Int(i as i64), Value::Array(e));
        }
        out
    }

    /// `WP_Community_Events::get_cached_events()`.
    pub fn get_cached_events<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        now: i64,
    ) -> Result<Value, ModelError> {
        let Some(loc) = &self.user_location else {
            return Ok(Value::Bool(false));
        };
        let Value::String(kb) = Self::get_events_transient_key(loc) else {
            return Ok(Value::Bool(false));
        };
        let key_str = String::from_utf8_lossy(&kb).into_owned();
        let cached = site_transients::get(ctx, &key_str)?;
        let Value::Array(mut resp) = cached else {
            return Ok(cached);
        };
        if let Some(Value::Array(ev)) = resp.get(&key("events")).cloned() {
            resp.insert(key("events"), Value::Array(Self::trim_events(&ev, now)));
        }
        Ok(Value::Array(resp))
    }

    /// `WP_Community_Events::get_events()` (cached path + offline error path).
    pub fn get_events<C: UpgradeDbContext>(
        &self,
        ctx: &mut C,
        location_search: &str,
        now: i64,
    ) -> Result<Value, ModelError> {
        let cached = self.get_cached_events(ctx, now)?;
        if location_search.is_empty() && cached.to_bool() {
            return Ok(cached);
        }
        Ok(make_wp_error("offline", "offline"))
    }

    /// `WP_Community_Events::format_event_data_time()`.
    pub fn format_event_data_time(mut response_body: PhpArray, time_format: &str) -> PhpArray {
        const DAYS: [&str; 7] = [
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
        ];
        const MONTHS_SHORT: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        const MONTHS_FULL: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];

        let Some(Value::Array(events)) = response_body.get(&key("events")).cloned() else {
            return response_body;
        };
        let mut updated = PhpArray::new();
        for (k, ev) in events.iter() {
            let Value::Array(mut e) = ev.clone() else {
                updated.insert(k.clone(), ev.clone());
                continue;
            };
            let date_str = e.get(&key("date")).map(val_str).unwrap_or_default();
            if let Some(ts) = parse_iso_utc_ts(&date_str) {
                let (y, m, d, wd, hh, mm) = utc_ymdw_hm(ts);
                let mut formatted_date = format!("{}, {} {d}, {y}", DAYS[wd], MONTHS_SHORT[m - 1]);
                let formatted_time = format_time_simple(time_format, hh, mm);

                if let Some(end_v) = e.get(&key("end_date")) {
                    let end_str = val_str(end_v);
                    if let Some(ets) = parse_iso_utc_ts(&end_str) {
                        let (ey, em, ed, ewd, _, _) = utc_ymdw_hm(ets);
                        let formatted_end =
                            format!("{}, {} {ed}, {ey}", DAYS[ewd], MONTHS_SHORT[em - 1]);
                        let ev_type = e.get(&key("type")).map(val_str).unwrap_or_default();
                        if ev_type != "meetup" && formatted_end != formatted_date {
                            if m == em {
                                formatted_date =
                                    format!("{} {d}\u{2013}{ed}, {y}", MONTHS_FULL[m - 1]);
                            } else {
                                formatted_date = format!(
                                    "{} {d} \u{2013} {} {ed}, {y}",
                                    MONTHS_FULL[m - 1],
                                    MONTHS_FULL[em - 1]
                                );
                            }
                        }
                    }
                }
                e.insert(key("formatted_date"), str_val(&formatted_date));
                e.insert(key("formatted_time"), str_val(&formatted_time));
            }
            updated.insert(k.clone(), Value::Array(e));
        }
        response_body.insert(key("events"), Value::Array(updated));
        response_body
    }

    /// `WP_Community_Events::maybe_log_events_response()`.
    pub fn maybe_log_events_response(
        debug_log: bool,
        message: &str,
        details_json: &str,
    ) -> Option<String> {
        if !debug_log {
            return None;
        }
        Some(format!(
            "WP_Community_Events::maybe_log_events_response: {}. Details: {details_json}",
            message.trim_matches('.')
        ))
    }
}

// ---------------------------------------------------------------------------
// wp-admin/includes/credits.php (5 functions)
// ---------------------------------------------------------------------------

/// `wp-admin/includes/credits.php::_wp_credits_add_profile_link()`.
pub fn wp_credits_add_profile_link<C: UpgradeDbContext>(
    ctx: &mut C,
    display_name: &str,
    username: &str,
    profiles: &str,
) -> String {
    let url = profiles.replacen("%s", username, 1);
    format!(
        "<a href=\"{}\">{}</a>",
        esc_url_str(ctx, &url),
        esc_html_basic(display_name)
    )
}

/// `wp-admin/includes/credits.php::_wp_credits_build_object_link()`.
pub fn wp_credits_build_object_link<C: UpgradeDbContext>(
    ctx: &mut C,
    name: &str,
    url: &str,
) -> String {
    format!(
        "<a href=\"{}\">{}</a>",
        esc_url_str(ctx, url),
        esc_html_basic(name)
    )
}

/// `wp-admin/includes/credits.php::wp_credits_section_title()`.
pub fn wp_credits_section_title(group_data: &PhpArray) -> String {
    if group_data.iter().count() == 0 {
        return String::new();
    }
    let name = group_data
        .get(&key("name"))
        .map(val_str)
        .unwrap_or_default();
    if name.is_empty() {
        return String::new();
    }
    let title = if name == "Translators" {
        "Translators".to_owned()
    } else if let Some(Value::Array(phs)) = group_data.get(&key("placeholders")) {
        let mut s = name.clone();
        for (_, pv) in phs.iter() {
            s = s.replacen("%s", &val_str(pv), 1);
        }
        s
    } else {
        name
    };
    format!(
        "<h2 class=\"wp-people-group-title\">{}</h2>\n",
        esc_html_basic(&title)
    )
}

fn wp_sprintf_l(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        2 => format!("{} and {}", items[0], items[1]),
        n => {
            let head = items[..n - 1].join(", ");
            format!("{head}, and {}", items[n - 1])
        }
    }
}

/// `wp-admin/includes/credits.php::wp_credits_section_list()`.
pub fn wp_credits_section_list<C: UpgradeDbContext>(
    ctx: &mut C,
    credits: &PhpArray,
    slug: &str,
) -> String {
    let group_data = match credits.get(&key("groups")) {
        Some(Value::Array(groups)) => match groups.get(&key(slug)) {
            Some(Value::Array(g)) => g,
            _ => return String::new(),
        },
        _ => return String::new(),
    };
    if group_data.iter().count() == 0 {
        return String::new();
    }
    let profiles = match credits.get(&key("data")) {
        Some(Value::Array(d)) => d.get(&key("profiles")).map(val_str).unwrap_or_default(),
        _ => String::new(),
    };
    let gtype = group_data
        .get(&key("type"))
        .map(val_str)
        .unwrap_or_default();
    let data_arr = match group_data.get(&key("data")) {
        Some(Value::Array(a)) => a,
        _ => return String::new(),
    };

    match gtype.as_str() {
        "list" => {
            let mut links = Vec::new();
            for (k, v) in data_arr.iter() {
                let username = match k {
                    Key::Int(i) => i.to_string(),
                    Key::String(b) => String::from_utf8_lossy(b).into_owned(),
                };
                links.push(wp_credits_add_profile_link(
                    ctx,
                    &val_str(v),
                    &username,
                    &profiles,
                ));
            }
            format!(
                "<p class=\"wp-credits-list\">{}.</p>\n\n",
                wp_sprintf_l(&links)
            )
        }
        "libraries" => {
            let mut links = Vec::new();
            for (_, v) in data_arr.iter() {
                if let Value::Array(pair) = v {
                    let name = pair.get(&Key::Int(0)).map(val_str).unwrap_or_default();
                    let url = pair.get(&Key::Int(1)).map(val_str).unwrap_or_default();
                    links.push(wp_credits_build_object_link(ctx, &name, &url));
                }
            }
            format!(
                "<p class=\"wp-credits-list\">{}.</p>\n\n",
                wp_sprintf_l(&links)
            )
        }
        _ => {
            let compact = gtype == "compact";
            let classes = format!("wp-people-group {}", if compact { "compact" } else { "" });
            let mut out = format!("<ul class=\"{classes}\" id=\"wp-people-group-{slug}\">\n");
            for (_, v) in data_arr.iter() {
                let Value::Array(person) = v else {
                    continue;
                };
                let display = person.get(&Key::Int(0)).map(val_str).unwrap_or_default();
                let hash = person.get(&Key::Int(1)).map(val_str).unwrap_or_default();
                let uname = person.get(&Key::Int(2)).map(val_str).unwrap_or_default();
                let title = person.get(&Key::Int(3)).map(val_str).unwrap_or_default();
                let size = if compact { 80 } else { 160 };
                let size2x = size * 2;
                let profile_url = esc_url_str(ctx, &profiles.replacen("%s", &uname, 1));
                let av_hash = hash; // already hash or passed through
                let av1 = format!(
                    "https://secure.gravatar.com/avatar/{av_hash}?s={size}&amp;d=mm&amp;r=g"
                );
                let av2 = format!(
                    "https://secure.gravatar.com/avatar/{av_hash}?s={size2x}&amp;d=mm&amp;r=g"
                );
                out.push_str(&format!(
                    "<li class=\"wp-person\" id=\"wp-person-{}\">\n\t<a href=\"{profile_url}\" class=\"web\"><span class=\"wp-person-avatar\"><img src=\"{av1}\" srcset=\"{av2} 2x\" class=\"gravatar\" alt=\"\" /></span>\n{}</a>\n\t",
                    esc_html_basic(&uname),
                    esc_html_basic(&display),
                ));
                if !compact && !title.is_empty() {
                    out.push_str(&format!("<span class=\"title\">{title}</span>\n"));
                }
                out.push_str("</li>\n");
            }
            out.push_str("</ul>\n");
            out
        }
    }
}

/// `wp-admin/includes/credits.php::wp_credits()` (cached & offline fallback).
pub fn wp_credits<C: UpgradeDbContext>(
    ctx: &mut C,
    version: &str,
    locale: &str,
) -> Result<Value, ModelError> {
    let ver = if version.is_empty() { "7.2" } else { version };
    let loc = if locale.is_empty() { "en_US" } else { locale };
    let results = site_transients::get(ctx, &format!("wordpress_credits_{loc}"))?;
    if let Value::Array(arr) = &results
        && !ver.contains('-')
    {
        let cached_ver = match arr.get(&key("data")) {
            Some(Value::Array(d)) => d.get(&key("version")).map(val_str),
            _ => None,
        };
        if cached_ver.as_deref().is_none_or(|cv| ver.starts_with(cv)) {
            return Ok(results);
        }
    }
    Ok(Value::Bool(false))
}

// ---------------------------------------------------------------------------
// wp-admin/includes/translation-install.php (4 functions + 2 hooks)
// ---------------------------------------------------------------------------

/// `wp-admin/includes/translation-install.php::translations_api()`.
///
/// Dispatches `translations_api` and `translations_api_result` filters.
pub fn translations_api<C: UpgradeDbContext>(ctx: &mut C, kind: &str, args: &Value) -> Value {
    if !matches!(kind, "plugins" | "themes" | "core") {
        return make_wp_error("invalid_type", "Invalid translation type.");
    }
    let mut res = apply_filters(
        ctx,
        "translations_api",
        Value::Bool(false),
        &[str_val(kind), args.clone()],
    );
    if matches!(res, Value::Bool(false)) {
        res = make_wp_error(
            "translations_api_failed",
            "An unexpected error occurred. Something may be wrong with the remote directory or this server&#8217;s configuration.",
        );
    }
    apply_filters(
        ctx,
        "translations_api_result",
        res,
        &[str_val(kind), args.clone()],
    )
}

/// `wp-admin/includes/translation-install.php::wp_get_available_translations()`.
pub fn wp_get_available_translations<C: UpgradeDbContext>(
    ctx: &mut C,
    wp_version: &str,
    installing: bool,
) -> Result<PhpArray, ModelError> {
    if !installing {
        let cached = site_transients::get(ctx, "available_translations")?;
        if let Value::Array(a) = cached {
            return Ok(a);
        }
    }
    let mut args = PhpArray::new();
    args.insert(key("version"), str_val(wp_version));
    let api = translations_api(ctx, "core", &Value::Array(args));
    let Value::Array(api_arr) = api else {
        return Ok(PhpArray::new());
    };
    let Some(Value::Array(list)) = api_arr.get(&key("translations")) else {
        return Ok(PhpArray::new());
    };
    if list.iter().count() == 0 {
        return Ok(PhpArray::new());
    }
    let mut translations = PhpArray::new();
    for (_, item) in list.iter() {
        if let Value::Array(t) = item {
            let lang = t.get(&key("language")).map(val_str).unwrap_or_default();
            translations.insert(key(&lang), Value::Array(t.clone()));
        }
    }
    if !installing {
        let _ = site_transients::set(
            ctx,
            "available_translations",
            Value::Array(translations.clone()),
            &Value::Int(3 * 3600),
        )?;
    }
    Ok(translations)
}

/// `wp-admin/includes/translation-install.php::wp_install_language_form()`.
pub fn wp_install_language_form(
    languages: &PhpArray,
    installed_languages: &[&str],
    wp_local_package: Option<&str>,
) -> String {
    let mut out = String::new();
    out.push_str("<label for='language'>Select a default language</label>\n");
    out.push_str("<select size='14' name='language' id='language'>\n");
    out.push_str("<option value=\"\" lang=\"en\" selected=\"selected\" data-continue=\"Continue\" data-installed=\"1\">English (United States)</option>\n");

    let format_option = |lang_arr: &PhpArray| -> String {
        let code = lang_arr
            .get(&key("language"))
            .map(val_str)
            .unwrap_or_default();
        let iso = match lang_arr.get(&key("iso")) {
            Some(Value::Array(a)) => a.iter().next().map(|(_, v)| val_str(v)).unwrap_or_default(),
            _ => String::new(),
        };
        let cont = match lang_arr.get(&key("strings")) {
            Some(Value::Array(s)) => {
                let c = s.get(&key("continue")).map(val_str).unwrap_or_default();
                if c.is_empty() {
                    "Continue".to_owned()
                } else {
                    c
                }
            }
            _ => "Continue".to_owned(),
        };
        let installed = if installed_languages.contains(&code.as_str()) {
            " data-installed=\"1\""
        } else {
            ""
        };
        let native = lang_arr
            .get(&key("native_name"))
            .map(val_str)
            .unwrap_or_default();
        format!(
            "<option value=\"{}\" lang=\"{}\" data-continue=\"{}\"{installed}>{}</option>\n",
            esc_html_basic(&code),
            esc_html_basic(&iso),
            esc_html_basic(&cont),
            esc_html_basic(&native),
        )
    };

    let mut skipped_local: Option<String> = None;
    if let Some(local) = wp_local_package
        && !local.is_empty()
        && let Some(Value::Array(lang_arr)) = languages.get(&key(local))
    {
        out.push_str(&format_option(lang_arr));
        skipped_local = Some(local.to_owned());
    }

    for (k, v) in languages.iter() {
        let ks = match k {
            Key::Int(i) => i.to_string(),
            Key::String(b) => String::from_utf8_lossy(b).into_owned(),
        };
        if skipped_local.as_deref() == Some(ks.as_str()) {
            continue;
        }
        if let Value::Array(lang_arr) = v {
            out.push_str(&format_option(lang_arr));
        }
    }

    out.push_str("</select>\n");
    out.push_str("<p class=\"step\"><span class=\"spinner\"></span><input id=\"language-continue\" type=\"submit\" class=\"button button-primary button-large\" value=\"Continue\" /></p>");
    out
}

/// `wp-admin/includes/translation-install.php::wp_download_language_pack()`.
pub fn wp_download_language_pack<C: UpgradeDbContext>(
    ctx: &mut C,
    download: &str,
    installed_languages: &[&str],
    file_mod_allowed: bool,
    wp_version: &str,
) -> Result<Value, ModelError> {
    if installed_languages.contains(&download) {
        return Ok(str_val(download));
    }
    if !file_mod_allowed {
        return Ok(Value::Bool(false));
    }
    let translations = wp_get_available_translations(ctx, wp_version, false)?;
    if translations.iter().count() == 0 {
        return Ok(Value::Bool(false));
    }
    let found = translations.iter().any(|(_, v)| match v {
        Value::Array(a) => a.get(&key("language")).map(val_str).as_deref() == Some(download),
        _ => false,
    });
    if !found {
        return Ok(Value::Bool(false));
    }
    Ok(Value::Bool(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anonymize_ip_v4_and_v6() {
        assert_eq!(anonymize_ip("192.168.1.42"), "192.168.1.0");
        assert_eq!(
            anonymize_ip("2001:db8:85a3::8a2e:370:7334"),
            "2001:db8:85a3::"
        );
        assert_eq!(anonymize_ip("invalid"), "0.0.0.0");
    }

    #[test]
    fn wp_sprintf_l_formats_lists() {
        assert_eq!(wp_sprintf_l(&["A".into()]), "A");
        assert_eq!(wp_sprintf_l(&["A".into(), "B".into()]), "A and B");
        assert_eq!(
            wp_sprintf_l(&["A".into(), "B".into(), "C".into()]),
            "A, B, and C"
        );
    }
}
