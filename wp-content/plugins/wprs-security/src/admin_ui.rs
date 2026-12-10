//! `wp-admin` Security settings and lockout dashboard (`/wp-admin/admin.php?page=wprs-security`).

use crate::WprsSecurityContext;
use crate::limiter::{LockoutEntry, SecurityEvent, SecurityLimiter};
use crate::settings::{SecuritySettings, load_settings, normalize_login_slug, save_settings};
use std::sync::Arc;
use wprs_sdk::{
    AdminPageMeta, AdminPageRegistration, AdminPageRequest, AdminPageResponse, register_admin_page,
};

/// Admin page query slug (`/wp-admin/admin.php?page=wprs-security`).
pub const ADMIN_PAGE_SLUG: &str = "wprs-security";

/// CSRF nonce action for Security settings and lockout actions.
pub const ADMIN_NONCE_ACTION: &str = "wprs_security_manage";

/// Register the top-level **Security** menu page in `wp-admin`.
pub fn register_security_admin_page<C: WprsSecurityContext + 'static>(cx: &mut C) {
    register_admin_page(
        cx,
        AdminPageRegistration {
            meta: AdminPageMeta {
                slug: ADMIN_PAGE_SLUG.to_owned(),
                parent_slug: None,
                page_title: "Security".to_owned(),
                menu_title: "Security".to_owned(),
                capability: "manage_options".to_owned(),
                icon: "dashicons-shield".to_owned(),
                position: 81,
                ..Default::default()
            },
            handler: Arc::new(handle_admin_page),
        },
    );
}

/// Dispatch GET and POST requests to `/wp-admin/admin.php?page=wprs-security`.
pub fn handle_admin_page<C: WprsSecurityContext>(
    cx: &mut C,
    req: &AdminPageRequest,
) -> AdminPageResponse {
    if !cx.security_current_user_can("manage_options") {
        return AdminPageResponse::Error {
            status: 403,
            message: "Sorry, you are not allowed to manage security settings.".into(),
        };
    }

    if req.is_post() {
        let sent_nonce = req.post_str("wprs_security_nonce").unwrap_or_default();
        if !cx.security_verify_nonce(&sent_nonce, ADMIN_NONCE_ACTION) {
            return AdminPageResponse::Error {
                status: 403,
                message: "Security check failed (invalid or expired nonce). Please go back and try again."
                    .into(),
            };
        }

        let action = req.post_str("wprs_security_action").unwrap_or_default();
        match action.as_str() {
            "save_settings" => {
                let raw_slug = req.post_str("custom_login_slug").unwrap_or_default();
                let slug = match normalize_login_slug(&raw_slug) {
                    Ok(Some(s)) => s,
                    Ok(None) => String::new(),
                    Err(msg) => {
                        let mut draft = load_settings(cx);
                        draft.custom_login_slug = raw_slug;
                        return AdminPageResponse::Html(render_page(cx, &draft, None, Some(&msg)));
                    }
                };
                let checkbox = |name: &str| {
                    req.post_str(name)
                        .is_some_and(|v| matches!(v.as_str(), "1" | "on" | "true"))
                };
                let parse_u32 = |name: &str, fallback: u32, min: u32, max: u32| {
                    req.post_str(name)
                        .and_then(|s| s.trim().parse::<u32>().ok())
                        .unwrap_or(fallback)
                        .clamp(min, max)
                };
                let updated = SecuritySettings {
                    custom_login_slug: slug,
                    disable_xmlrpc: checkbox("disable_xmlrpc"),
                    block_rest_user_enum: checkbox("block_rest_user_enum"),
                    block_author_enum: checkbox("block_author_enum"),
                    generic_login_errors: checkbox("generic_login_errors"),
                    disable_app_passwords: checkbox("disable_app_passwords"),
                    security_headers: checkbox("security_headers"),
                    rate_limit_enabled: checkbox("rate_limit_enabled"),
                    max_login_attempts: parse_u32("max_login_attempts", 5, 1, 100),
                    attempt_window_mins: parse_u32("attempt_window_mins", 15, 1, 1440),
                    lockout_duration_mins: parse_u32("lockout_duration_mins", 30, 1, 10080),
                };
                if let Err(err) = save_settings(cx, &updated) {
                    return AdminPageResponse::Html(render_page(cx, &updated, None, Some(&err)));
                }
                return AdminPageResponse::Redirect(
                    cx.security_admin_url("admin.php?page=wprs-security&notice=saved"),
                );
            }
            "unlock_ip" => {
                if let Some(ip) = req.post_str("ip") {
                    cx.security_limiter().unlock_ip(&ip);
                }
                return AdminPageResponse::Redirect(
                    cx.security_admin_url("admin.php?page=wprs-security&notice=unlocked"),
                );
            }
            "clear_lockouts" => {
                cx.security_limiter().clear_all_lockouts();
                return AdminPageResponse::Redirect(
                    cx.security_admin_url("admin.php?page=wprs-security&notice=cleared_lockouts"),
                );
            }
            "clear_events" => {
                cx.security_limiter().clear_events();
                return AdminPageResponse::Redirect(
                    cx.security_admin_url("admin.php?page=wprs-security&notice=cleared_events"),
                );
            }
            _ => {}
        }
    }

    let settings = load_settings(cx);
    let notice = req.get_str("notice");
    let notice_msg = match notice.as_deref() {
        Some("saved") => Some("Security settings saved."),
        Some("unlocked") => Some("IP address unlocked."),
        Some("cleared_lockouts") => Some("All active lockouts cleared."),
        Some("cleared_events") => Some("Security event log cleared."),
        _ => None,
    };
    AdminPageResponse::Html(render_page(cx, &settings, notice_msg, None))
}

fn render_page<C: WprsSecurityContext>(
    cx: &mut C,
    settings: &SecuritySettings,
    notice: Option<&str>,
    error: Option<&str>,
) -> String {
    let nonce = cx.security_create_nonce(ADMIN_NONCE_ACTION);
    let site_url = cx.security_site_url().trim_end_matches('/').to_owned();
    let lockouts = cx.security_limiter().active_lockouts();
    let events = cx.security_limiter().recent_events();
    let now = SecurityLimiter::now_secs();

    let active_login_path = if settings.custom_login_slug.is_empty() {
        "/wp-login.php".to_owned()
    } else {
        format!("/{}", settings.custom_login_slug)
    };
    let active_login_url = format!("{site_url}{active_login_path}");

    let mut out = String::with_capacity(12 * 1024);
    out.push_str(STYLE_BLOCK);
    out.push_str("<div class=\"wrap wprs-sec-wrap\">");

    // Header
    out.push_str(
        "<div class=\"wprs-sec-header\">\
           <div class=\"wprs-sec-title-row\">\
             <span class=\"dashicons dashicons-shield wprs-sec-icon\"></span>\
             <div>\
               <h1>WPRS Security</h1>\
               <p class=\"wprs-sec-subtitle\">Hide your login URL, disable XML-RPC, block brute-force attacks, and prevent username enumeration.</p>\
             </div>\
           </div>\
         </div>",
    );

    if let Some(msg) = notice {
        out.push_str(&format!(
            "<div class=\"notice notice-success is-dismissible\"><p>{}</p></div>",
            esc(msg)
        ));
    }
    if let Some(err) = error {
        out.push_str(&format!(
            "<div class=\"notice notice-error\"><p><strong>Error:</strong> {}</p></div>",
            esc(err)
        ));
    }

    // Status summary cards
    out.push_str("<div class=\"wprs-sec-stats\">");
    out.push_str(&stat_card(
        "Login URL",
        &active_login_path,
        if settings.custom_login_slug.is_empty() {
            "Default (/wp-login.php)"
        } else {
            "Custom slug active"
        },
        !settings.custom_login_slug.is_empty(),
    ));
    out.push_str(&stat_card(
        "XML-RPC",
        if settings.disable_xmlrpc {
            "Disabled"
        } else {
            "Enabled"
        },
        if settings.disable_xmlrpc {
            "/xmlrpc.php returns 403"
        } else {
            "Exposed at /xmlrpc.php"
        },
        settings.disable_xmlrpc,
    ));
    out.push_str(&stat_card(
        "Brute-Force Shield",
        if settings.rate_limit_enabled {
            "Active"
        } else {
            "Off"
        },
        &format!(
            "{} tries / {}m -> {}m lock",
            settings.max_login_attempts,
            settings.attempt_window_mins,
            settings.lockout_duration_mins
        ),
        settings.rate_limit_enabled,
    ));
    out.push_str(&stat_card(
        "Active Lockouts",
        &lockouts.len().to_string(),
        if lockouts.is_empty() {
            "No IPs currently blocked"
        } else {
            "Blocked IPs listed below"
        },
        lockouts.is_empty(),
    ));
    out.push_str("</div>");

    // Main settings form
    out.push_str(
        "<form method=\"post\" action=\"admin.php?page=wprs-security\" class=\"wprs-sec-form\">",
    );
    out.push_str(&format!(
        "<input type=\"hidden\" name=\"wprs_security_nonce\" value=\"{}\" />",
        esc(&nonce)
    ));
    out.push_str("<input type=\"hidden\" name=\"wprs_security_action\" value=\"save_settings\" />");

    // Card 1: Custom Login URL
    out.push_str("<div class=\"wprs-sec-card\">");
    out.push_str("<h2>Custom Login URL</h2>");
    out.push_str(
        "<p class=\"wprs-sec-desc\">Move the WordPress login page to a private slug. When set, direct requests to <code>/wp-login.php</code>, <code>/login</code>, and unauthenticated <code>/wp-admin</code> URLs return <strong>404 Not Found</strong> instead of redirecting.</p>",
    );
    out.push_str("<table class=\"form-table\" role=\"presentation\"><tbody>");
    out.push_str("<tr><th scope=\"row\"><label for=\"wprs_custom_login_slug\">Login URL Slug</label></th><td>");
    out.push_str(&format!(
        "<div class=\"wprs-sec-slug-row\">\
           <span class=\"wprs-sec-prefix\">{}/</span>\
           <input type=\"text\" id=\"wprs_custom_login_slug\" name=\"custom_login_slug\" value=\"{}\" placeholder=\"wp-login.php (default)\" class=\"regular-text code\" autocomplete=\"off\" spellcheck=\"false\" />\
         </div>",
        esc(&site_url),
        esc(&settings.custom_login_slug),
    ));
    out.push_str(&format!(
        "<p class=\"description\">Active login URL: <code id=\"wprs_login_preview\" data-site=\"{}\">{}</code></p>",
        esc(&site_url),
        esc(&active_login_url),
    ));
    out.push_str(
        "<p class=\"description\">Leave blank to restore <code>/wp-login.php</code>. Use lowercase letters, numbers, hyphens, or underscores (3-64 chars). Bookmark your new login URL before logging out. Recovery via CLI: <code>wprs wp option delete wprs_security_settings</code>.</p>",
    );
    out.push_str("</td></tr></tbody></table></div>");

    // Card 2: Brute-Force Protection
    out.push_str("<div class=\"wprs-sec-card\">");
    out.push_str("<h2>Brute-Force Protection</h2>");
    out.push_str("<table class=\"form-table\" role=\"presentation\"><tbody>");
    out.push_str(&checkbox_row(
        "rate_limit_enabled",
        "Login Rate Limiting",
        "Temporarily lock out IP addresses after repeated failed login attempts",
        "Tracks client IPs (including behind Cloudflare, Vercel, and reverse proxies) and blocks locked-out IPs before password hashing.",
        settings.rate_limit_enabled,
    ));
    out.push_str(&format!(
        "<tr><th scope=\"row\">Lockout Thresholds</th><td>\
           <div class=\"wprs-sec-num-grid\">\
             <label>Max failed attempts<br><input type=\"number\" name=\"max_login_attempts\" min=\"1\" max=\"100\" value=\"{}\" class=\"small-text\" /></label>\
             <label>Within window (minutes)<br><input type=\"number\" name=\"attempt_window_mins\" min=\"1\" max=\"1440\" value=\"{}\" class=\"small-text\" /></label>\
             <label>Lockout duration (minutes)<br><input type=\"number\" name=\"lockout_duration_mins\" min=\"1\" max=\"10080\" value=\"{}\" class=\"small-text\" /></label>\
           </div>\
         </td></tr>",
        settings.max_login_attempts, settings.attempt_window_mins, settings.lockout_duration_mins
    ));
    out.push_str(&checkbox_row(
        "generic_login_errors",
        "Hide Login Error Details",
        "Show a generic \"Invalid username or password.\" error on login failure",
        "Prevents attackers from confirming whether an admin username or email address exists on your site.",
        settings.generic_login_errors,
    ));
    out.push_str("</tbody></table></div>");

    // Card 3: Attack Surface Hardening
    out.push_str("<div class=\"wprs-sec-card\">");
    out.push_str("<h2>Attack Surface Hardening</h2>");
    out.push_str("<table class=\"form-table\" role=\"presentation\"><tbody>");
    out.push_str(&checkbox_row(
        "disable_xmlrpc",
        "Disable XML-RPC",
        "Block all requests to /xmlrpc.php (HTTP 403 Forbidden)",
        "Stops XML-RPC password brute-forcing (including system.multicall amplification) and pingback abuse.",
        settings.disable_xmlrpc,
    ));
    out.push_str(&checkbox_row(
        "block_rest_user_enum",
        "Block REST User Enumeration",
        "Require authentication for /wp-json/wp/v2/users",
        "Prevents anonymous bots from listing admin usernames via the REST API. Logged-in editors and Gutenberg keep working normally.",
        settings.block_rest_user_enum,
    ));
    out.push_str(&checkbox_row(
        "block_author_enum",
        "Block Author Archive Probes",
        "Block unauthenticated /?author=N enumeration requests (HTTP 404)",
        "Stops automated scanners from probing /?author=1 to discover admin login slugs.",
        settings.block_author_enum,
    ));
    out.push_str(&checkbox_row(
        "disable_app_passwords",
        "Disable Application Passwords",
        "Turn off REST API Application Passwords (HTTP Basic Auth)",
        "Recommended if you do not use external API clients with WordPress Application Passwords.",
        settings.disable_app_passwords,
    ));
    out.push_str(&checkbox_row(
        "security_headers",
        "HTTP Security Headers",
        "Send X-Content-Type-Options, X-Frame-Options, Referrer-Policy, and Permissions-Policy",
        "Adds clickjacking, MIME-sniffing, and referrer leakage protection headers to responses.",
        settings.security_headers,
    ));
    out.push_str("</tbody></table></div>");

    out.push_str(
        "<p class=\"submit\"><button type=\"submit\" class=\"button button-primary button-large\">Save Security Settings</button></p>",
    );
    out.push_str("</form>");

    // Card 4: Active Lockouts
    out.push_str(&render_lockouts_card(&lockouts, &nonce, now));

    // Card 5: Recent Security Events
    out.push_str(&render_events_card(&events, &nonce, now));

    out.push_str("</div>");
    out.push_str(PREVIEW_SCRIPT);
    out
}

fn stat_card(label: &str, value: &str, detail: &str, good: bool) -> String {
    let badge_cls = if good {
        "wprs-sec-dot-ok"
    } else {
        "wprs-sec-dot-warn"
    };
    format!(
        "<div class=\"wprs-sec-stat\">\
           <div class=\"wprs-sec-stat-label\"><span class=\"wprs-sec-dot {badge_cls}\"></span>{}</div>\
           <div class=\"wprs-sec-stat-val\">{}</div>\
           <div class=\"wprs-sec-stat-detail\">{}</div>\
         </div>",
        esc(label),
        esc(value),
        esc(detail)
    )
}

fn checkbox_row(
    name: &str,
    heading: &str,
    label: &str,
    description: &str,
    checked: bool,
) -> String {
    let chk = if checked { " checked" } else { "" };
    format!(
        "<tr><th scope=\"row\">{}</th><td>\
           <label><input type=\"checkbox\" name=\"{}\" value=\"1\"{chk} /> <strong>{}</strong></label>\
           <p class=\"description\">{}</p>\
         </td></tr>",
        esc(heading),
        esc(name),
        esc(label),
        esc(description),
    )
}

fn render_lockouts_card(lockouts: &[LockoutEntry], nonce: &str, now: u64) -> String {
    let mut out = String::new();
    out.push_str("<div class=\"wprs-sec-card\">");
    out.push_str("<div class=\"wprs-sec-card-head\"><h2>Active Lockouts</h2>");
    if !lockouts.is_empty() {
        out.push_str(&format!(
            "<form method=\"post\" action=\"admin.php?page=wprs-security\">\
               <input type=\"hidden\" name=\"wprs_security_nonce\" value=\"{}\" />\
               <input type=\"hidden\" name=\"wprs_security_action\" value=\"clear_lockouts\" />\
               <button type=\"submit\" class=\"button\">Clear All Lockouts</button>\
             </form>",
            esc(nonce)
        ));
    }
    out.push_str("</div>");

    if lockouts.is_empty() {
        out.push_str("<p class=\"description\">No IP addresses are currently locked out.</p>");
    } else {
        out.push_str(
            "<table class=\"widefat striped\"><thead><tr>\
               <th>IP Address</th><th>Last Username</th><th>Source</th><th>Attempts</th><th>Time Remaining</th><th>Action</th>\
             </tr></thead><tbody>",
        );
        for entry in lockouts {
            let mins = entry.remaining_mins(now);
            out.push_str(&format!(
                "<tr>\
                   <td><code>{}</code></td>\
                   <td>{}</td>\
                   <td>{}</td>\
                   <td>{}</td>\
                   <td>{} min</td>\
                   <td>\
                     <form method=\"post\" action=\"admin.php?page=wprs-security\" style=\"display:inline\">\
                       <input type=\"hidden\" name=\"wprs_security_nonce\" value=\"{}\" />\
                       <input type=\"hidden\" name=\"wprs_security_action\" value=\"unlock_ip\" />\
                       <input type=\"hidden\" name=\"ip\" value=\"{}\" />\
                       <button type=\"submit\" class=\"button button-small\">Unlock</button>\
                     </form>\
                   </td>\
                 </tr>",
                esc(&entry.ip),
                esc(if entry.username.is_empty() { "-" } else { &entry.username }),
                esc(&entry.source),
                entry.failed_attempts,
                mins,
                esc(nonce),
                esc(&entry.ip),
            ));
        }
        out.push_str("</tbody></table>");
    }
    out.push_str("</div>");
    out
}

fn render_events_card(events: &[SecurityEvent], nonce: &str, now: u64) -> String {
    let mut out = String::new();
    out.push_str("<div class=\"wprs-sec-card\">");
    out.push_str("<div class=\"wprs-sec-card-head\"><h2>Recent Security Events</h2>");
    if !events.is_empty() {
        out.push_str(&format!(
            "<form method=\"post\" action=\"admin.php?page=wprs-security\">\
               <input type=\"hidden\" name=\"wprs_security_nonce\" value=\"{}\" />\
               <input type=\"hidden\" name=\"wprs_security_action\" value=\"clear_events\" />\
               <button type=\"submit\" class=\"button\">Clear Log</button>\
             </form>",
            esc(nonce)
        ));
    }
    out.push_str("</div>");

    if events.is_empty() {
        out.push_str("<p class=\"description\">No failed login attempts or blocked probes recorded since server start.</p>");
    } else {
        out.push_str(
            "<table class=\"widefat striped\"><thead><tr>\
               <th>When</th><th>IP Address</th><th>Username</th><th>Source</th><th>Event</th>\
             </tr></thead><tbody>",
        );
        for ev in events {
            out.push_str(&format!(
                "<tr>\
                   <td>{}</td>\
                   <td><code>{}</code></td>\
                   <td>{}</td>\
                   <td>{}</td>\
                   <td>{}</td>\
                 </tr>",
                esc(&format_age(now, ev.timestamp)),
                esc(&ev.ip),
                esc(if ev.username.is_empty() {
                    "-"
                } else {
                    &ev.username
                }),
                esc(&ev.source),
                esc(&ev.action),
            ));
        }
        out.push_str("</tbody></table>");
    }
    out.push_str("</div>");
    out
}

fn format_age(now: u64, ts: u64) -> String {
    let diff = now.saturating_sub(ts);
    if diff < 60 {
        format!("{diff}s ago")
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else {
        format!("{}d ago", diff / 86400)
    }
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

const STYLE_BLOCK: &str = r#"<style>
.wprs-sec-wrap { max-width: 980px; }
.wprs-sec-header { margin: 12px 0 20px; }
.wprs-sec-title-row { display: flex; align-items: center; gap: 12px; }
.wprs-sec-icon { font-size: 32px; width: 32px; height: 32px; color: #2271b1; }
.wprs-sec-title-row h1 { margin: 0; padding: 0; line-height: 1.2; }
.wprs-sec-subtitle { margin: 4px 0 0; color: #50575e; }
.wprs-sec-stats { display: grid; grid-template-columns: repeat(auto-fit, minmax(195px, 1fr)); gap: 12px; margin-bottom: 18px; }
.wprs-sec-stat { background: #fff; border: 1px solid #dcdcde; border-radius: 6px; padding: 14px 16px; }
.wprs-sec-stat-label { font-size: 12px; font-weight: 600; color: #50575e; display: flex; align-items: center; gap: 6px; text-transform: uppercase; letter-spacing: .03em; }
.wprs-sec-stat-val { font-size: 18px; font-weight: 600; color: #1d2327; margin-top: 6px; word-break: break-all; }
.wprs-sec-stat-detail { font-size: 12px; color: #646970; margin-top: 3px; }
.wprs-sec-dot { width: 8px; height: 8px; border-radius: 50%; display: inline-block; }
.wprs-sec-dot-ok { background: #00a32a; }
.wprs-sec-dot-warn { background: #dba617; }
.wprs-sec-card { background: #fff; border: 1px solid #dcdcde; border-radius: 6px; padding: 18px 22px; margin-bottom: 16px; }
.wprs-sec-card h2 { margin: 0 0 8px; font-size: 16px; }
.wprs-sec-card-head { display: flex; align-items: center; justify-content: space-between; margin-bottom: 12px; }
.wprs-sec-card-head h2 { margin: 0; }
.wprs-sec-desc { margin: 0 0 8px; color: #50575e; }
.wprs-sec-slug-row { display: flex; align-items: center; flex-wrap: wrap; gap: 4px; }
.wprs-sec-prefix { color: #646970; font-family: monospace; }
.wprs-sec-num-grid { display: flex; flex-wrap: wrap; gap: 18px; }
.wprs-sec-num-grid label { font-size: 13px; color: #1d2327; }
.wprs-sec-num-grid input { margin-top: 4px; }
@media screen and (max-width: 782px) {
  .wprs-sec-wrap { max-width: 100%; }
  .wprs-sec-title-row { flex-wrap: wrap; }
  .wprs-sec-card { padding: 14px; overflow-x: auto; }
  .wprs-sec-card-head { flex-wrap: wrap; gap: 8px; }
  .wprs-sec-slug-row input,
  .wprs-sec-wrap .form-table input.regular-text,
  .wprs-sec-wrap .form-table select,
  .wprs-sec-wrap .form-table textarea { max-width: 100%; width: 100%; box-sizing: border-box; }
}
@media screen and (max-width: 480px) {
  .wprs-sec-stats { grid-template-columns: 1fr; }
}
</style>"#;

const PREVIEW_SCRIPT: &str = r#"<script>
(function(){
  var inp = document.getElementById('wprs_custom_login_slug');
  var prev = document.getElementById('wprs_login_preview');
  if (!inp || !prev) return;
  var site = prev.getAttribute('data-site') || '';
  inp.addEventListener('input', function(){
    var slug = inp.value.trim().replace(/^\/+|\/+$/g, '').toLowerCase();
    prev.textContent = site + '/' + (slug || 'wp-login.php');
  });
})();
</script>"#;
