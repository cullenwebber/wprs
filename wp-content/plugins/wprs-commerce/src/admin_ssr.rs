//! Pure Rust Server-Side Rendered (SSR) Commerce Admin Dashboard.
//!
//! Renders Home (`/`), Customers (`/customers`), all 11 Analytics views (`/analytics/*`),
//! and Marketing (`/marketing`) directly into crisp, single-paint HTML + inline SVG charts
//! with zero React hydration, zero shimmer skeletons, and zero layout shift (`CLS = 0.000`).
//!
//! Opt-in only: `?wc_ssr=1` on a covered `wc-admin` URL. The React SPA is the default.

use crate::analytics::{
    AnalyticsDashboard, compute_analytics, compute_tax_analytics, export_daily_revenue_csv,
    export_orders_report_csv, export_products_analytics_csv, render_orders_chart_svg,
    render_revenue_chart_svg,
};
use crate::catalog::{ProductFilter, list_categories, list_products, list_variations};
use crate::coupons::{DiscountType, list_coupons};
use crate::csv_io::format_csv_row;
use crate::customers::list_customer_profiles;
use crate::money::cents_to_decimal_str;
use crate::orders::{Order, OrderFilter, list_orders};
use crate::schema::{ensure_schema, now_utc_str, row_i64, row_str};
use crate::settings::{CommerceSettings, load_settings};
use chrono::{Datelike, Duration, Utc};
use serde_json::{Value as JsonValue, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use wprs_php::{Key, Value as PhpValue};
use wprs_sdk::{AdminPageRequest, AdminPageResponse, PluginHost, options as wp_options};

fn opt_str<C: PluginHost>(cx: &mut C, name: &str) -> Option<String> {
    wp_options::get_option_as::<_, String>(cx, name)
}

fn post_str_list(req: &AdminPageRequest, name: &str) -> Vec<String> {
    match req.post.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(PhpValue::Array(arr)) => arr
            .iter()
            .filter_map(|(_, v)| match v {
                PhpValue::String(b) => Some(String::from_utf8_lossy(b).trim().to_owned()),
                PhpValue::Int(n) => Some(n.to_string()),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect(),
        Some(PhpValue::String(b)) => {
            let s = String::from_utf8_lossy(b).trim().to_owned();
            if s.is_empty() { Vec::new() } else { vec![s] }
        }
        _ => Vec::new(),
    }
}

const ADMIN_NONCE_ACTION: &str = "wprs_commerce_admin";
const OPTION_ADMIN_NOTES: &str = "wprs_wc_admin_notes";
const OPTION_ANALYTICS_LAST_IMPORT: &str = "wprs_wc_analytics_last_import";
const OPTION_EXCLUDED_STATUSES: &str = "woocommerce_excluded_report_order_statuses";
const OPTION_ACTIONABLE_STATUSES: &str = "woocommerce_actionable_order_statuses";
const OPTION_DEFAULT_DATE_RANGE: &str = "woocommerce_default_date_range";
const OPTION_DATE_TYPE: &str = "woocommerce_date_type";
const OPTION_SSR_DISMISSED_TASKS: &str = "wprs_commerce_dismissed_tasks";

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

fn url_enc(s: &str) -> String {
    crate::wc_settings_js::percent_encode_uri_component(s)
}

fn short_date(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 10 {
        trimmed[..10].to_owned()
    } else if trimmed.is_empty() {
        "—".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn short_datetime(raw: &str) -> String {
    let trimmed = raw.trim().replace('T', " ");
    if trimmed.len() >= 16 {
        trimmed[..16].to_owned()
    } else if trimmed.is_empty() {
        "—".to_owned()
    } else {
        trimmed
    }
}

fn status_badge(status: &str) -> String {
    let (cls, label) = match status {
        "completed" => ("st-completed", "Completed"),
        "processing" => ("st-processing", "Processing"),
        "on-hold" => ("st-on-hold", "On hold"),
        "pending" => ("st-pending", "Pending payment"),
        "cancelled" => ("st-cancelled", "Cancelled"),
        "refunded" => ("st-refunded", "Refunded"),
        "failed" => ("st-failed", "Failed"),
        "draft" | "checkout-draft" | "auto-draft" => ("st-draft", "Draft"),
        "instock" => ("st-completed", "In stock"),
        "outofstock" => ("st-failed", "Out of stock"),
        "onbackorder" => ("st-on-hold", "On backorder"),
        "lowstock" => ("st-on-hold", "Low stock"),
        other => ("st-draft", other),
    };
    format!(r##"<span class="wprs-pill {cls}">{}</span>"##, esc(label))
}

/// Resolved date window from `?range=...&after=...&before=...`.
#[derive(Debug, Clone)]
struct DateRange {
    preset: String,
    date_min: Option<String>,
    date_max: Option<String>,
    label: String,
}

fn resolve_ssr_date_range(req: &AdminPageRequest) -> DateRange {
    let custom_after = req
        .get_str("after")
        .map(|s| s.trim().to_owned())
        .filter(|s| s.len() >= 10)
        .map(|s| s[..10].to_owned());
    let custom_before = req
        .get_str("before")
        .map(|s| s.trim().to_owned())
        .filter(|s| s.len() >= 10)
        .map(|s| s[..10].to_owned());

    let preset = req
        .get_str("range")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if custom_after.is_some() || custom_before.is_some() {
                "custom".into()
            } else {
                "all".into()
            }
        });

    let today = Utc::now().date_naive();
    let today_s = today.format("%Y-%m-%d").to_string();

    match preset.as_str() {
        "today" => DateRange {
            preset,
            date_min: Some(today_s.clone()),
            date_max: Some(today_s),
            label: "Today".into(),
        },
        "7d" => {
            let start = (today - Duration::days(6)).format("%Y-%m-%d").to_string();
            DateRange {
                preset,
                date_min: Some(start),
                date_max: Some(today_s),
                label: "Last 7 days".into(),
            }
        }
        "30d" => {
            let start = (today - Duration::days(29)).format("%Y-%m-%d").to_string();
            DateRange {
                preset,
                date_min: Some(start),
                date_max: Some(today_s),
                label: "Last 30 days".into(),
            }
        }
        "90d" => {
            let start = (today - Duration::days(89)).format("%Y-%m-%d").to_string();
            DateRange {
                preset,
                date_min: Some(start),
                date_max: Some(today_s),
                label: "Last 90 days".into(),
            }
        }
        "mtd" => {
            let start = format!("{:04}-{:02}-01", today.year(), today.month());
            DateRange {
                preset,
                date_min: Some(start),
                date_max: Some(today_s),
                label: "Month to date".into(),
            }
        }
        "ytd" => {
            let start = format!("{:04}-01-01", today.year());
            DateRange {
                preset,
                date_min: Some(start),
                date_max: Some(today_s),
                label: "Year to date".into(),
            }
        }
        "custom" => {
            let lbl = match (&custom_after, &custom_before) {
                (Some(a), Some(b)) => format!("{a} to {b}"),
                (Some(a), None) => format!("From {a}"),
                (None, Some(b)) => format!("Through {b}"),
                (None, None) => "All time".into(),
            };
            DateRange {
                preset,
                date_min: custom_after,
                date_max: custom_before,
                label: lbl,
            }
        }
        _ => DateRange {
            preset: "all".into(),
            date_min: None,
            date_max: None,
            label: "All time".into(),
        },
    }
}

/// Complete inline stylesheet for Pure Rust SSR Commerce Admin screens.
/// Embedded in `<head>` so first paint is 100% styled with 0 layout shift.
const SSR_ADMIN_CSS: &str = r##"<style id="wprs-commerce-ssr-css">
.woocommerce-admin-page #wpbody-content{padding-bottom:48px;}
.woocommerce-admin-page #wpcontent{padding-left:0;}
.wprs-ssr-admin{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Oxygen-Sans,Ubuntu,Cantarell,"Helvetica Neue",sans-serif;color:#1d2327;font-size:13px;line-height:1.5;}
.wprs-ssr-header{position:sticky;top:32px;z-index:20;display:flex;align-items:center;justify-content:space-between;height:60px;padding:0 24px;background:#fff;border-bottom:1px solid #dcdcde;box-sizing:border-box;gap:12px;}
.wprs-ssr-header-left{display:flex;align-items:center;gap:8px;min-width:0;}
.wprs-ssr-header h1{margin:0;padding:0;font-size:16px;font-weight:600;color:#1d2327;line-height:1.3;white-space:nowrap;}
.wprs-ssr-crumb{color:#646970;font-size:13px;text-decoration:none;}
.wprs-ssr-crumb:hover{color:#2271b1;}
.wprs-ssr-crumb-sep{color:#a7aaad;font-size:13px;}
.wprs-ssr-header-actions{display:flex;align-items:center;gap:8px;flex-shrink:0;}
.wprs-ssr-main{max-width:1360px;margin:20px auto 0;padding:0 24px;box-sizing:border-box;}
.wprs-ssr-main--narrow{max-width:960px;}
.wprs-ssr-notice{margin:0 0 16px;padding:10px 14px;border-left:4px solid #00a32a;background:#fff;box-shadow:0 1px 1px rgba(0,0,0,.04);font-size:13px;}
.wprs-ssr-notice--err{border-left-color:#d63638;}

/* Sub-nav pills for Analytics */
.wprs-ssr-subnav{display:flex;flex-wrap:wrap;gap:4px;margin:0 0 16px;padding:4px;background:#fff;border:1px solid #dcdcde;border-radius:4px;}
.wprs-ssr-subnav a{padding:6px 11px;border-radius:3px;text-decoration:none;color:#3c434a;font-size:12.5px;font-weight:500;transition:background .1s,color .1s;}
.wprs-ssr-subnav a:hover{background:#f0f0f1;color:#1d2327;}
.wprs-ssr-subnav a.active{background:#720eec;color:#fff;}

/* Toolbar / Filters */
.wprs-ssr-toolbar{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:10px;padding:12px 16px;margin-bottom:16px;background:#fff;border:1px solid #dcdcde;border-radius:4px;}
.wprs-ssr-toolbar-group{display:flex;flex-wrap:wrap;align-items:center;gap:8px;}
.wprs-ssr-toolbar label{font-size:12px;color:#646970;font-weight:500;}
.wprs-ssr-toolbar select,.wprs-ssr-toolbar input[type=text],.wprs-ssr-toolbar input[type=search],.wprs-ssr-toolbar input[type=date]{height:32px;padding:0 8px;border:1px solid #8c8f94;border-radius:3px;font-size:13px;background:#fff;color:#1d2327;}
.wprs-ssr-toolbar input[type=search]{min-width:220px;}

/* Cards & Grids */
.wprs-card{background:#fff;border:1px solid #dcdcde;border-radius:4px;margin-bottom:16px;box-shadow:0 1px 1px rgba(0,0,0,.03);}
.wprs-card-hd{display:flex;align-items:center;justify-content:space-between;padding:14px 18px;border-bottom:1px solid #f0f0f1;gap:12px;}
.wprs-card-hd h2{margin:0;font-size:15px;font-weight:600;color:#1d2327;}
.wprs-card-bd{padding:16px 18px;}
.wprs-card-bd--flush{padding:0;}
.wprs-kpi-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));gap:12px;margin-bottom:16px;}
.wprs-kpi{display:block;background:#fff;border:1px solid #dcdcde;border-radius:4px;padding:14px 16px;text-decoration:none;color:inherit;transition:border-color .12s,box-shadow .12s;}
a.wprs-kpi:hover{border-color:#720eec;box-shadow:0 1px 4px rgba(114,14,236,.12);}
.wprs-kpi-label{font-size:12px;color:#646970;margin-bottom:6px;font-weight:500;}
.wprs-kpi-val{font-size:22px;font-weight:600;color:#1d2327;line-height:1.2;letter-spacing:-.01em;}
.wprs-kpi-sub{font-size:11.5px;color:#646970;margin-top:4px;}

.wprs-grid-2{display:grid;grid-template-columns:minmax(0,2fr) minmax(0,1fr);gap:16px;align-items:start;}
.wprs-grid-even{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:16px;align-items:start;}
@media (max-width:960px){.wprs-grid-2,.wprs-grid-even{grid-template-columns:1fr;}}

/* Tables */
.wprs-tbl-wrap{overflow-x:auto;}
.wprs-tbl{width:100%;border-collapse:collapse;font-size:13px;}
.wprs-tbl th,.wprs-tbl td{padding:10px 14px;text-align:left;border-bottom:1px solid #f0f0f1;vertical-align:middle;}
.wprs-tbl thead th{background:#f6f7f7;font-weight:600;color:#2c3338;font-size:12px;white-space:nowrap;border-bottom:1px solid #dcdcde;}
.wprs-tbl thead th a{color:inherit;text-decoration:none;display:inline-flex;align-items:center;gap:4px;}
.wprs-tbl thead th a:hover{color:#2271b1;}
.wprs-tbl tbody tr:hover{background:#f9f9fa;}
.wprs-tbl tbody tr:last-child td{border-bottom:0;}
.wprs-num{text-align:right !important;font-variant-numeric:tabular-nums;white-space:nowrap;}
.wprs-muted{color:#646970;}
.wprs-empty{padding:28px 18px;text-align:center;color:#646970;}

/* Summary footer strip inside table card */
.wprs-summary-bar{display:flex;flex-wrap:wrap;gap:20px;padding:12px 16px;background:#f6f7f7;border-top:1px solid #dcdcde;font-size:12.5px;color:#3c434a;}
.wprs-summary-bar strong{color:#1d2327;font-weight:600;}

/* Status pills */
.wprs-pill{display:inline-block;padding:2px 8px;border-radius:3px;font-size:11.5px;font-weight:500;line-height:1.5;white-space:nowrap;}
.st-completed{background:#c8d7e1;color:#2e4453;}
.st-processing{background:#c6e1c6;color:#5b841b;}
.st-on-hold{background:#f8dda7;color:#94660c;}
.st-pending,.st-draft{background:#e5e5e5;color:#50575e;}
.st-cancelled,.st-refunded{background:#e5e5e5;color:#777;}
.st-failed{background:#eba3a3;color:#761919;}

/* Checklist / Notes / Links */
.wprs-task-list{list-style:none;margin:0;padding:0;}
.wprs-task-item{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:12px 18px;border-bottom:1px solid #f0f0f1;}
.wprs-task-item:last-child{border-bottom:0;}
.wprs-task-main{display:flex;align-items:center;gap:12px;min-width:0;}
.wprs-task-check{width:20px;height:20px;border-radius:50%;display:inline-flex;align-items:center;justify-content:center;font-size:12px;flex-shrink:0;border:1.5px solid #c3c4c7;color:#fff;}
.wprs-task-check.done{background:#00a32a;border-color:#00a32a;}
.wprs-task-title{font-weight:600;color:#1d2327;text-decoration:none;}
.wprs-task-title:hover{color:#2271b1;}
.wprs-task-desc{font-size:12px;color:#646970;margin-top:2px;}

.wprs-quick-links{display:grid;grid-template-columns:1fr;gap:4px;}
.wprs-quick-link{display:flex;align-items:center;justify-content:space-between;padding:9px 12px;border-radius:3px;text-decoration:none;color:#1d2327;font-weight:500;}
.wprs-quick-link:hover{background:#f6f7f7;color:#2271b1;}

.wprs-note{padding:14px 18px;border-bottom:1px solid #f0f0f1;}
.wprs-note:last-child{border-bottom:0;}
.wprs-note-title{font-weight:600;margin:0 0 4px;font-size:13.5px;}
.wprs-note-body{margin:0 0 10px;color:#50575e;font-size:13px;}
.wprs-note-actions{display:flex;align-items:center;gap:8px;}

/* Filter pills */
.wprs-pills{display:flex;flex-wrap:wrap;gap:6px;}
.wprs-pills a{padding:5px 10px;border-radius:14px;border:1px solid #dcdcde;background:#fff;color:#3c434a;text-decoration:none;font-size:12px;font-weight:500;}
.wprs-pills a:hover{border-color:#8c8f94;color:#1d2327;}
.wprs-pills a.active{background:#1d2327;border-color:#1d2327;color:#fff;}

/* Data status bar */
.wprs-data-status{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px;padding:12px 16px;background:#fff;border:1px solid #dcdcde;border-radius:4px;margin-top:16px;font-size:12.5px;color:#50575e;}
.wprs-data-status-meta{display:flex;flex-wrap:wrap;align-items:center;gap:14px;}
.wprs-dot-ok{display:inline-block;width:8px;height:8px;border-radius:50%;background:#00a32a;margin-right:6px;}

/* Pagination */
.wprs-pager{display:flex;align-items:center;justify-content:space-between;padding:10px 16px;border-top:1px solid #f0f0f1;font-size:12.5px;color:#646970;}
.wprs-pager-links{display:flex;gap:6px;align-items:center;}

/* Chart container */
.wprs-chart-box{padding:12px 16px;overflow-x:auto;}
.wprs-chart-box svg{max-width:100%;height:auto;display:block;}
.wprs-btn-primary{background:#720eec !important;border-color:#720eec !important;color:#fff !important;}
.wprs-btn-primary:hover{background:#5d0bc2 !important;border-color:#5d0bc2 !important;}
</style>"##;

const SSR_FOOTER_JS: &str = r##"<script id="wprs-ssr-admin-footer">
(function(){
  function apply(){
    var left = document.getElementById('footer-left');
    if (left) { left.innerHTML = '<span id="footer-thankyou">Powered by <strong>Commerce</strong>.</span>'; }
    var right = document.getElementById('footer-upgrade');
    if (right) { right.textContent = 'Version 11.3.1'; }
  }
  if (document.readyState === 'loading') { document.addEventListener('DOMContentLoaded', apply); } else { apply(); }
})();
</script>"##;

const SSR_MENU_SYNC_JS: &str = r##"<script id="wprs-wc-admin-menu-sync">
(function(){
  var menu = document.getElementById('adminmenu');
  if (!menu) return;
  var u = new URL(window.location.href);
  var page = u.searchParams.get('page') || '';
  if (page !== 'wc-admin') return;
  var path = u.searchParams.get('path') || '/';
  var want = path === '/' || path === '' ? 'admin.php?page=wc-admin' : ('admin.php?page=wc-admin&path=' + encodeURIComponent(path));
  var subLinks = menu.querySelectorAll('ul.wp-submenu a');
  var match = null;
  for (var i = 0; i < subLinks.length; i++) {
    var href = subLinks[i].getAttribute('href') || '';
    if (href === want || (path.indexOf('/analytics') === 0 && href === 'admin.php?page=wc-admin&path=%2Fanalytics%2Foverview' && !match)) {
      match = subLinks[i];
      if (href === want) break;
    }
  }
  if (!match) return;
  var topLi = match.closest('li.menu-top');
  if (!topLi) return;
  menu.querySelectorAll('li.menu-top').forEach(function(li){
    if (li === topLi) {
      li.classList.remove('wp-not-current-submenu', 'current');
      li.classList.add('wp-has-current-submenu', 'wp-menu-open');
      var topA = li.querySelector(':scope > a');
      if (topA) { topA.classList.remove('wp-not-current-submenu', 'current'); topA.classList.add('wp-has-current-submenu', 'wp-menu-open'); }
    } else if (li.classList.contains('wp-has-current-submenu') || li.classList.contains('wp-menu-open') || li.classList.contains('current')) {
      li.classList.remove('wp-has-current-submenu', 'wp-menu-open', 'current');
      li.classList.add('wp-not-current-submenu');
      var otherA = li.querySelector(':scope > a');
      if (otherA) { otherA.classList.remove('wp-has-current-submenu', 'wp-menu-open', 'current'); otherA.classList.add('wp-not-current-submenu'); }
    }
  });
  menu.querySelectorAll('ul.wp-submenu li.current, ul.wp-submenu a.current').forEach(function(el){
    el.classList.remove('current');
    el.removeAttribute('aria-current');
  });
  var subLi = match.closest('li');
  if (subLi) subLi.classList.add('current');
  match.classList.add('current');
  match.setAttribute('aria-current', 'page');
})();
</script>"##;

fn render_header(breadcrumb: Option<(&str, &str)>, title: &str, actions_html: &str) -> String {
    let crumb_html = if let Some((label, href)) = breadcrumb {
        format!(
            r##"<a class="wprs-ssr-crumb" href="{href}">{}</a><span class="wprs-ssr-crumb-sep">&rsaquo;</span>"##,
            esc(label)
        )
    } else {
        String::new()
    };
    format!(
        r##"<header class="wprs-ssr-header">
<div class="wprs-ssr-header-left">{crumb_html}<h1>{}</h1></div>
<div class="wprs-ssr-header-actions">{actions_html}</div>
</header>"##,
        esc(title)
    )
}

fn render_analytics_subnav(active_path: &str, range: &DateRange) -> String {
    let suffix = if range.preset == "all" {
        String::new()
    } else if range.preset == "custom" {
        format!(
            "&amp;range=custom{}{}",
            range
                .date_min
                .as_deref()
                .map(|a| format!("&amp;after={}", esc(a)))
                .unwrap_or_default(),
            range
                .date_max
                .as_deref()
                .map(|b| format!("&amp;before={}", esc(b)))
                .unwrap_or_default()
        )
    } else {
        format!("&amp;range={}", esc(&range.preset))
    };

    let tabs = [
        ("/analytics/overview", "Overview"),
        ("/analytics/products", "Products"),
        ("/analytics/revenue", "Revenue"),
        ("/analytics/orders", "Orders"),
        ("/analytics/variations", "Variations"),
        ("/analytics/categories", "Categories"),
        ("/analytics/coupons", "Coupons"),
        ("/analytics/taxes", "Taxes"),
        ("/analytics/downloads", "Downloads"),
        ("/analytics/stock", "Stock"),
        ("/analytics/settings", "Settings"),
    ];
    let mut out =
        String::from(r##"<nav class="wprs-ssr-subnav" aria-label="Analytics sections">"##);
    for (p, lbl) in tabs {
        let cls = if active_path == p {
            r##" class="active""##
        } else {
            ""
        };
        let _ = write!(
            out,
            r##"<a href="/wp-admin/admin.php?page=wc-admin&amp;path={}{suffix}"{cls}>{lbl}</a>"##,
            url_enc(p)
        );
    }
    out.push_str("</nav>");
    out
}

fn render_date_toolbar(
    path: &str,
    range: &DateRange,
    extra_hidden: &[(&str, &str)],
    csv_href: Option<&str>,
) -> String {
    let presets = [
        ("all", "All time"),
        ("today", "Today"),
        ("7d", "Last 7 days"),
        ("30d", "Last 30 days"),
        ("90d", "Last 90 days"),
        ("mtd", "Month to date"),
        ("ytd", "Year to date"),
        ("custom", "Custom range"),
    ];
    let mut opts = String::new();
    for (val, lbl) in presets {
        let sel = if range.preset == val {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(opts, r##"<option value="{val}"{sel}>{lbl}</option>"##);
    }
    let mut hidden_html = String::new();
    for (k, v) in extra_hidden {
        let _ = write!(
            hidden_html,
            r##"<input type="hidden" name="{}" value="{}" />"##,
            esc(k),
            esc(v)
        );
    }
    let after_v = range.date_min.as_deref().unwrap_or("");
    let before_v = range.date_max.as_deref().unwrap_or("");
    let csv_btn = if let Some(href) = csv_href {
        format!(r##"<a class="button" href="{href}">Download CSV</a>"##)
    } else {
        String::new()
    };

    format!(
        r##"<form method="get" action="/wp-admin/admin.php" class="wprs-ssr-toolbar">
<input type="hidden" name="page" value="wc-admin" />
<input type="hidden" name="path" value="{p}" />
{hidden_html}
<div class="wprs-ssr-toolbar-group">
<label for="wprs-range-sel">Date range:</label>
<select id="wprs-range-sel" name="range" onchange="if(this.value!=='custom'){{this.form.submit();}}">{opts}</select>
<input type="date" name="after" value="{after}" aria-label="Start date" />
<span class="wprs-muted">to</span>
<input type="date" name="before" value="{before}" aria-label="End date" />
<button type="submit" class="button">Apply</button>
</div>
<div class="wprs-ssr-toolbar-group">{csv_btn}</div>
</form>"##,
        p = esc(path),
        after = esc(after_v),
        before = esc(before_v),
    )
}

fn render_data_status_bar<C: PluginHost>(cx: &mut C, current_path: &str, nonce: &str) -> String {
    let last_import = opt_str(cx, OPTION_ANALYTICS_LAST_IMPORT)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            // Fall back to newest order date or current UTC
            let p = cx.host_table_prefix();
            cx.host_db_query(&format!("SELECT MAX(created_at) AS ts FROM {p}wc_orders"))
                .ok()
                .and_then(|rows| rows.first().map(|r| row_str(r, "ts")))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| now_utc_str(cx))
        });
    let action_url = format!(
        "/wp-admin/admin.php?page=wc-admin&amp;path={}",
        url_enc(current_path)
    );
    format!(
        r##"<div class="wprs-data-status">
<div class="wprs-data-status-meta">
<span><span class="wprs-dot-ok"></span><strong>Data status:</strong> Up to date (live SQLite)</span>
<span><strong>Last updated:</strong> {}</span>
<span><strong>Next update:</strong> Real-time</span>
</div>
<form method="post" action="{action_url}" style="margin:0;">
<input type="hidden" name="_wpnonce" value="{n}" />
<input type="hidden" name="wprs_commerce_nonce" value="{n}" />
<input type="hidden" name="ssr_op" value="update_analytics_now" />
<button type="submit" class="button">Update now</button>
</form>
</div>"##,
        esc(&short_datetime(&last_import)),
        n = esc(nonce),
    )
}

#[derive(Debug, Clone)]
struct SsrCustomerRow {
    id: i64,
    user_id: u64,
    name: String,
    username: String,
    email: String,
    country: String,
    city: String,
    state: String,
    postcode: String,
    date_registered: String,
    date_last_active: String,
    orders_count: i64,
    total_spend_cents: i64,
    avg_order_value_cents: i64,
}

fn load_ssr_customer_rows<C: PluginHost>(cx: &mut C) -> Vec<SsrCustomerRow> {
    let orders = list_orders(
        cx,
        &OrderFilter {
            page: 1,
            per_page: 5000,
            ..Default::default()
        },
    )
    .map(|pg| pg.orders)
    .unwrap_or_default();
    let profiles = list_customer_profiles(cx, None, 1, 2000)
        .map(|(v, _)| v)
        .unwrap_or_default();
    let p = cx.host_table_prefix();
    let wp_users = cx
        .host_db_query(&format!(
            "SELECT ID, user_login, user_email, display_name, user_registered FROM {p}users"
        ))
        .unwrap_or_default();

    struct WpUserInfo {
        login: String,
        email: String,
        display_name: String,
        registered: String,
    }
    let mut wp_by_id: HashMap<u64, WpUserInfo> = HashMap::new();
    let mut wp_by_email: HashMap<String, u64> = HashMap::new();
    for r in wp_users {
        let id = row_i64(&r, "ID").unwrap_or(0).max(0) as u64;
        if id == 0 {
            continue;
        }
        let email = row_str(&r, "user_email").trim().to_ascii_lowercase();
        let info = WpUserInfo {
            login: row_str(&r, "user_login"),
            email: email.clone(),
            display_name: row_str(&r, "display_name"),
            registered: row_str(&r, "user_registered"),
        };
        if !email.is_empty() {
            wp_by_email.insert(email, id);
        }
        wp_by_id.insert(id, info);
    }

    struct Agg {
        email: String,
        user_id: u64,
        name: String,
        country: String,
        city: String,
        state: String,
        postcode: String,
        orders_count: i64,
        total_spend_cents: i64,
        first_order: String,
        last_order: String,
    }
    let mut by_email: BTreeMap<String, Agg> = BTreeMap::new();
    for o in &orders {
        let email_raw = o.billing.email.trim();
        if email_raw.is_empty() {
            continue;
        }
        let key = email_raw.to_ascii_lowercase();
        let entry = by_email.entry(key).or_insert_with(|| Agg {
            email: email_raw.to_owned(),
            user_id: o.customer_id,
            name: o.billing.full_name(),
            country: o.billing.country.clone(),
            city: o.billing.city.clone(),
            state: o.billing.state.clone(),
            postcode: o.billing.postcode.clone(),
            orders_count: 0,
            total_spend_cents: 0,
            first_order: o.created_at.clone(),
            last_order: o.created_at.clone(),
        });
        if entry.user_id == 0 && o.customer_id > 0 {
            entry.user_id = o.customer_id;
        }
        if entry.name.is_empty() {
            entry.name = o.billing.full_name();
        }
        if entry.country.is_empty() {
            entry.country = o.billing.country.clone();
        }
        if entry.city.is_empty() {
            entry.city = o.billing.city.clone();
        }
        if entry.state.is_empty() {
            entry.state = o.billing.state.clone();
        }
        if entry.postcode.is_empty() {
            entry.postcode = o.billing.postcode.clone();
        }
        if !matches!(o.status.as_str(), "cancelled" | "failed" | "trash") {
            entry.orders_count += 1;
            entry.total_spend_cents += (o.total_cents - o.refunded_total_cents).max(0);
        }
        if !o.created_at.is_empty() && o.created_at < entry.first_order {
            entry.first_order = o.created_at.clone();
        }
        if o.created_at > entry.last_order {
            entry.last_order = o.created_at.clone();
        }
    }

    let mut rows: Vec<SsrCustomerRow> = Vec::new();
    let mut seen_emails: HashSet<String> = HashSet::new();
    let mut seen_users: HashSet<u64> = HashSet::new();
    let mut next_id: i64 = 1;

    for (email_key, agg) in by_email {
        seen_emails.insert(email_key.clone());
        let profile = profiles
            .iter()
            .find(|pr| pr.email.eq_ignore_ascii_case(&email_key));
        let wp_uid = if agg.user_id > 0 {
            agg.user_id
        } else if let Some(pr) = profile
            && pr.user_id > 0
        {
            pr.user_id
        } else {
            wp_by_email.get(&email_key).copied().unwrap_or(0)
        };
        let wp_user = if wp_uid > 0 {
            seen_users.insert(wp_uid);
            wp_by_id.get(&wp_uid)
        } else {
            None
        };
        let username = wp_user
            .map(|u| u.login.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_default();
        let name = if !agg.name.is_empty() {
            agg.name
        } else if let Some(u) = wp_user
            && !u.display_name.is_empty()
        {
            u.display_name.clone()
        } else {
            agg.email.clone()
        };
        let date_reg = wp_user
            .map(|u| u.registered.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| agg.first_order.clone());
        let avg = if agg.orders_count > 0 {
            agg.total_spend_cents / agg.orders_count
        } else {
            0
        };
        let id = profile.map_or(next_id, |pr| pr.id);
        next_id = next_id.max(id + 1);
        rows.push(SsrCustomerRow {
            id,
            user_id: wp_uid,
            name,
            username,
            email: agg.email,
            country: agg.country,
            city: agg.city,
            state: agg.state,
            postcode: agg.postcode,
            date_registered: date_reg,
            date_last_active: agg.last_order,
            orders_count: agg.orders_count,
            total_spend_cents: agg.total_spend_cents,
            avg_order_value_cents: avg,
        });
    }

    for pr in profiles {
        let key = pr.email.trim().to_ascii_lowercase();
        if key.is_empty() || seen_emails.contains(&key) {
            continue;
        }
        seen_emails.insert(key.clone());
        let wp_uid = if pr.user_id > 0 {
            pr.user_id
        } else {
            wp_by_email.get(&key).copied().unwrap_or(0)
        };
        if wp_uid > 0 {
            seen_users.insert(wp_uid);
        }
        let wp_user = wp_by_id.get(&wp_uid);
        let full = format!("{} {}", pr.first_name, pr.last_name)
            .trim()
            .to_owned();
        let name = if !full.is_empty() {
            full
        } else if let Some(u) = wp_user
            && !u.display_name.is_empty()
        {
            u.display_name.clone()
        } else {
            pr.email.clone()
        };
        rows.push(SsrCustomerRow {
            id: pr.id,
            user_id: wp_uid,
            name,
            username: wp_user.map(|u| u.login.clone()).unwrap_or(pr.username),
            email: pr.email,
            country: pr.billing.country,
            city: pr.billing.city,
            state: pr.billing.state,
            postcode: pr.billing.postcode,
            date_registered: wp_user
                .map(|u| u.registered.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or(pr.created_at.clone()),
            date_last_active: pr.updated_at,
            orders_count: 0,
            total_spend_cents: 0,
            avg_order_value_cents: 0,
        });
    }

    for (uid, u) in wp_by_id {
        if seen_users.contains(&uid) || (!u.email.is_empty() && seen_emails.contains(&u.email)) {
            continue;
        }
        let id = next_id;
        next_id += 1;
        rows.push(SsrCustomerRow {
            id,
            user_id: uid,
            name: if !u.display_name.is_empty() {
                u.display_name
            } else {
                u.login.clone()
            },
            username: u.login,
            email: u.email,
            country: String::new(),
            city: String::new(),
            state: String::new(),
            postcode: String::new(),
            date_registered: u.registered.clone(),
            date_last_active: u.registered,
            orders_count: 0,
            total_spend_cents: 0,
            avg_order_value_cents: 0,
        });
    }

    rows
}

fn render_home<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> String {
    let dash = compute_analytics(cx, None, None).unwrap_or_default();
    let products_page = list_products(
        cx,
        &ProductFilter {
            page: 1,
            per_page: 200,
            ..Default::default()
        },
    )
    .ok();
    let products_count = products_page.as_ref().map_or(0, |p| p.total);
    let recent_orders = list_orders(
        cx,
        &OrderFilter {
            page: 1,
            per_page: 8,
            ..Default::default()
        },
    )
    .map(|p| p.orders)
    .unwrap_or_default();
    let coupons_count = list_coupons(cx).map_or(0, |v| v.len());
    let has_payment = settings.bacs_enabled
        || settings.cheque_enabled
        || settings.cod_enabled
        || settings.stripe_enabled
        || settings.paypal_enabled;
    let has_address = !settings.store_address.trim().is_empty()
        || !settings.store_city.trim().is_empty()
        || !settings.store_country.trim().is_empty();

    let dismissed_tasks: Vec<String> = opt_str(cx, OPTION_SSR_DISMISSED_TASKS)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let tasks = [
        (
            "products",
            "Add your products",
            "Create physical, digital, or variable products in your catalog.",
            "/wp-admin/admin.php?page=wc-product-new",
            products_count > 0,
        ),
        (
            "payments",
            "Set up payments",
            "Configure direct bank transfer, cash on delivery, Stripe, PayPal, and more.",
            "/wp-admin/admin.php?page=wc-settings&amp;tab=checkout",
            has_payment,
        ),
        (
            "shipping",
            "Set up shipping",
            "Define shipping zones, flat rates, free shipping, and local pickup.",
            "/wp-admin/admin.php?page=wc-settings&amp;tab=shipping",
            true,
        ),
        (
            "tax",
            "Configure tax rates",
            "Review tax calculation options and standard/reduced tax rate tables.",
            "/wp-admin/admin.php?page=wc-settings&amp;tab=tax",
            settings.taxes_enabled,
        ),
        (
            "store_details",
            "Review store details",
            "Confirm store address, currency, and transactional email settings.",
            "/wp-admin/admin.php?page=wc-settings&amp;tab=general",
            has_address,
        ),
    ];
    let done_count = tasks
        .iter()
        .filter(|(id, _, _, _, done)| *done || dismissed_tasks.iter().any(|d| d == id))
        .count();

    let mut task_rows = String::new();
    for (id, title, desc, href, done) in tasks {
        let is_done = done || dismissed_tasks.iter().any(|d| d == id);
        let chk_cls = if is_done {
            "wprs-task-check done"
        } else {
            "wprs-task-check"
        };
        let chk_sym = if is_done { "&#10003;" } else { "" };
        let _ = write!(
            task_rows,
            r##"<li class="wprs-task-item">
<div class="wprs-task-main">
<span class="{chk_cls}">{chk_sym}</span>
<div>
<a class="wprs-task-title" href="{href}">{title}</a>
<div class="wprs-task-desc">{desc}</div>
</div>
</div>
<a class="button" href="{href}">{}</a>
</li>"##,
            if is_done { "Manage" } else { "Start" }
        );
    }

    // Load inbox notes from WP options (sanitizing any legacy WooCommerce string)
    let raw_notes: Vec<JsonValue> = opt_str(cx, OPTION_ADMIN_NOTES)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let visible_notes: Vec<&JsonValue> = raw_notes
        .iter()
        .filter(|n| !n["is_deleted"].as_bool().unwrap_or(false))
        .collect();

    let mut notes_html = String::new();
    if visible_notes.is_empty() {
        notes_html.push_str(
            r##"<div class="wprs-note">
<div class="wprs-note-title">Welcome to Commerce!</div>
<p class="wprs-note-body">Manage products, orders, shipping, taxes, and analytics directly from your Commerce dashboard.</p>
<div class="wprs-note-actions"><a class="button" href="/wp-admin/admin.php?page=wc-settings">Store settings</a></div>
</div>"##,
        );
    } else {
        for n in visible_notes {
            let nid = n["id"].as_i64().unwrap_or(0);
            let title = n["title"]
                .as_str()
                .unwrap_or("Store notice")
                .replace("WooCommerce", "Commerce");
            let body = n["content"]
                .as_str()
                .unwrap_or("")
                .replace("WooCommerce", "Commerce");
            let mut action_btns = String::new();
            if let Some(acts) = n["actions"].as_array() {
                for a in acts {
                    let lbl = a["label"].as_str().unwrap_or("Open");
                    let url = a["url"]
                        .as_str()
                        .or_else(|| a["query"].as_str())
                        .unwrap_or("/wp-admin/admin.php?page=wc-settings");
                    let _ = write!(
                        action_btns,
                        r##"<a class="button" href="{}">{}</a>"##,
                        esc(url),
                        esc(lbl)
                    );
                }
            }
            let _ = write!(
                notes_html,
                r##"<div class="wprs-note">
<div class="wprs-note-title">{t}</div>
<p class="wprs-note-body">{b}</p>
<div class="wprs-note-actions">
{action_btns}
<form method="post" action="/wp-admin/admin.php?page=wc-admin" style="margin:0;">
<input type="hidden" name="_wpnonce" value="{nonce}" />
<input type="hidden" name="wprs_commerce_nonce" value="{nonce}" />
<input type="hidden" name="ssr_op" value="dismiss_note" />
<input type="hidden" name="note_id" value="{nid}" />
<button type="submit" class="button-link">Dismiss</button>
</form>
</div>
</div>"##,
                t = esc(&title),
                b = esc(&body),
                nonce = esc(nonce),
            );
        }
    }

    let mut recent_rows = String::new();
    if recent_orders.is_empty() {
        recent_rows
            .push_str(r##"<tr><td colspan="5" class="wprs-empty">No orders yet.</td></tr>"##);
    } else {
        for o in &recent_orders {
            let buyer = {
                let n = o.billing.full_name();
                if n.is_empty() {
                    o.billing.email.clone()
                } else {
                    n
                }
            };
            let _ = write!(
                recent_rows,
                r##"<tr>
<td><a href="/wp-admin/admin.php?page=wc-orders&amp;action=edit&amp;id={id}"><strong>#{num}</strong></a></td>
<td>{buyer}</td>
<td>{st}</td>
<td class="wprs-muted">{dt}</td>
<td class="wprs-num"><strong>{tot}</strong></td>
</tr>"##,
                id = o.id,
                num = esc(&o.order_number),
                buyer = esc(if buyer.is_empty() { "Guest" } else { &buyer }),
                st = status_badge(&o.status),
                dt = esc(&short_date(&o.created_at)),
                tot = esc(&settings.format_price(o.total_cents)),
            );
        }
    }

    let notice_html = render_notice(notice.as_ref());
    let header = render_header(
        None,
        "Home",
        r##"<a class="button" href="/shop/" target="_blank">View store</a>
<a class="button wprs-btn-primary" href="/wp-admin/admin.php?page=wc-product-new">Add product</a>"##,
    );

    format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
<div class="wprs-kpi-grid">
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Frevenue">
    <div class="wprs-kpi-label">Total sales</div>
    <div class="wprs-kpi-val">{gross}</div>
    <div class="wprs-kpi-sub">All time gross sales</div>
  </a>
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Frevenue">
    <div class="wprs-kpi-label">Net sales</div>
    <div class="wprs-kpi-val">{net}</div>
    <div class="wprs-kpi-sub">After discounts, refunds &amp; tax</div>
  </a>
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-orders">
    <div class="wprs-kpi-label">Orders</div>
    <div class="wprs-kpi-val">{orders}</div>
    <div class="wprs-kpi-sub">Avg. order {aov}</div>
  </a>
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fproducts">
    <div class="wprs-kpi-label">Products sold</div>
    <div class="wprs-kpi-val">{items}</div>
    <div class="wprs-kpi-sub">{products_count} products in catalog</div>
  </a>
</div>

<div class="wprs-grid-2">
  <div>
    <div class="wprs-card">
      <div class="wprs-card-hd">
        <h2>Store setup</h2>
        <span class="wprs-muted">{done_count} of 5 completed</span>
      </div>
      <div class="wprs-card-bd wprs-card-bd--flush">
        <ul class="wprs-task-list">{task_rows}</ul>
      </div>
    </div>

    <div class="wprs-card">
      <div class="wprs-card-hd">
        <h2>Recent orders</h2>
        <a href="/wp-admin/admin.php?page=wc-orders">View all orders</a>
      </div>
      <div class="wprs-card-bd wprs-card-bd--flush">
        <div class="wprs-tbl-wrap">
          <table class="wprs-tbl">
            <thead><tr><th>Order</th><th>Customer</th><th>Status</th><th>Date</th><th class="wprs-num">Total</th></tr></thead>
            <tbody>{recent_rows}</tbody>
          </table>
        </div>
      </div>
    </div>
  </div>

  <div>
    <div class="wprs-card">
      <div class="wprs-card-hd"><h2>Inbox</h2></div>
      <div class="wprs-card-bd wprs-card-bd--flush">{notes_html}</div>
    </div>

    <div class="wprs-card">
      <div class="wprs-card-hd"><h2>Store management</h2></div>
      <div class="wprs-card-bd">
        <div class="wprs-quick-links">
          <a class="wprs-quick-link" href="/wp-admin/admin.php?page=wc-products"><span>Products</span><span class="wprs-muted">{products_count} &rsaquo;</span></a>
          <a class="wprs-quick-link" href="/wp-admin/admin.php?page=wc-orders"><span>Orders</span><span class="wprs-muted">{orders} &rsaquo;</span></a>
          <a class="wprs-quick-link" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fcustomers"><span>Customers</span><span class="wprs-muted">&rsaquo;</span></a>
          <a class="wprs-quick-link" href="/wp-admin/admin.php?page=wc-coupons"><span>Coupons</span><span class="wprs-muted">{coupons_count} &rsaquo;</span></a>
          <a class="wprs-quick-link" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview"><span>Analytics</span><span class="wprs-muted">&rsaquo;</span></a>
          <a class="wprs-quick-link" href="/wp-admin/admin.php?page=wc-settings"><span>Settings</span><span class="wprs-muted">&rsaquo;</span></a>
          <a class="wprs-quick-link" href="/wp-admin/admin.php?page=wc-status"><span>Status &amp; Tools</span><span class="wprs-muted">&rsaquo;</span></a>
        </div>
      </div>
    </div>
  </div>
</div>
</div>"##,
        gross = esc(&settings.format_price(dash.gross_sales_cents)),
        net = esc(&settings.format_price(dash.net_sales_cents)),
        orders = dash.total_orders,
        aov = esc(&settings.format_price(dash.avg_order_value_cents)),
        items = dash.total_items,
    )
}

fn render_customers<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    settings: &CommerceSettings,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> Result<String, AdminPageResponse> {
    let mut rows = load_ssr_customer_rows(cx);

    let search = req
        .get_str("s")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let country_filter = req
        .get_str("country")
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty());
    let type_filter = req
        .get_str("ctype")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let orderby = req
        .get_str("orderby")
        .unwrap_or_else(|| "date_last_active".into());
    let order = req
        .get_str("order")
        .unwrap_or_else(|| "desc".into())
        .to_ascii_lowercase();
    let page = req
        .get_str("paged")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let per_page = 25usize;

    let countries: Vec<String> = {
        let mut set: Vec<String> = rows
            .iter()
            .map(|r| r.country.trim().to_ascii_uppercase())
            .filter(|c| !c.is_empty())
            .collect();
        set.sort();
        set.dedup();
        set
    };

    if let Some(ref q) = search {
        let ql = q.to_ascii_lowercase();
        rows.retain(|r| {
            r.name.to_ascii_lowercase().contains(&ql)
                || r.email.to_ascii_lowercase().contains(&ql)
                || r.username.to_ascii_lowercase().contains(&ql)
                || r.city.to_ascii_lowercase().contains(&ql)
        });
    }
    if let Some(ref cf) = country_filter {
        rows.retain(|r| r.country.eq_ignore_ascii_case(cf));
    }
    if let Some(ref tf) = type_filter {
        match tf.as_str() {
            "registered" => rows.retain(|r| r.user_id > 0),
            "guest" => rows.retain(|r| r.user_id == 0),
            _ => {}
        }
    }

    let asc = order == "asc";
    rows.sort_by(|a, b| {
        let cmp = match orderby.as_str() {
            "name" => a
                .name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase()),
            "username" => a
                .username
                .to_ascii_lowercase()
                .cmp(&b.username.to_ascii_lowercase()),
            "email" => a
                .email
                .to_ascii_lowercase()
                .cmp(&b.email.to_ascii_lowercase()),
            "orders_count" => a.orders_count.cmp(&b.orders_count),
            "total_spend" => a.total_spend_cents.cmp(&b.total_spend_cents),
            "avg_order_value" => a.avg_order_value_cents.cmp(&b.avg_order_value_cents),
            "date_registered" => a.date_registered.cmp(&b.date_registered),
            "country" => a.country.cmp(&b.country),
            _ => a.date_last_active.cmp(&b.date_last_active),
        };
        if asc { cmp } else { cmp.reverse() }
    });

    // CSV Download
    if req.get_str("export").as_deref() == Some("csv") {
        let mut csv = format_csv_row(&[
            "Name",
            "Username",
            "Last active",
            "Date registered",
            "Email",
            "Orders",
            "Total spend",
            "AOV",
            "Country / Region",
            "City",
            "Region",
            "Postal code",
        ]);
        for r in &rows {
            csv.push_str(&format_csv_row(&[
                &r.name,
                &r.username,
                &r.date_last_active,
                &r.date_registered,
                &r.email,
                &r.orders_count.to_string(),
                &cents_to_decimal_str(r.total_spend_cents, &settings.currency),
                &cents_to_decimal_str(r.avg_order_value_cents, &settings.currency),
                &r.country,
                &r.city,
                &r.state,
                &r.postcode,
            ]));
        }
        return Err(AdminPageResponse::Download {
            content_type: "text/csv; charset=utf-8".into(),
            filename: "customers.csv".into(),
            body: csv.into_bytes(),
        });
    }

    let total_customers = rows.len() as i64;
    let total_orders_sum: i64 = rows.iter().map(|r| r.orders_count).sum();
    let total_spend_sum: i64 = rows.iter().map(|r| r.total_spend_cents).sum();
    let avg_orders = if total_customers > 0 {
        (total_orders_sum as f64) / (total_customers as f64)
    } else {
        0.0
    };
    let avg_lifetime_spend = if total_customers > 0 {
        total_spend_sum / total_customers
    } else {
        0
    };
    let avg_aov = if total_orders_sum > 0 {
        total_spend_sum / total_orders_sum
    } else {
        0
    };

    let total_pages = (rows.len().max(1)).div_ceil(per_page);
    let page = page.min(total_pages);
    let start = (page - 1) * per_page;
    let slice = &rows[start.min(rows.len())..(start + per_page).min(rows.len())];

    let sort_link = |col: &str, label: &str| -> String {
        let next_dir = if orderby == col && !asc {
            "asc"
        } else {
            "desc"
        };
        let arrow = if orderby == col {
            if asc { " &#9650;" } else { " &#9660;" }
        } else {
            ""
        };
        let mut qs = format!(
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fcustomers&amp;orderby={col}&amp;order={next_dir}"
        );
        if let Some(ref q) = search {
            let _ = write!(qs, "&amp;s={}", url_enc(q));
        }
        if let Some(ref c) = country_filter {
            let _ = write!(qs, "&amp;country={}", url_enc(c));
        }
        if let Some(ref t) = type_filter {
            let _ = write!(qs, "&amp;ctype={}", url_enc(t));
        }
        format!(r##"<a href="{qs}">{label}{arrow}</a>"##)
    };

    let mut tbody = String::new();
    if slice.is_empty() {
        tbody.push_str(
            r##"<tr><td colspan="12" class="wprs-empty">No customers matched your search or filter.</td></tr>"##,
        );
    } else {
        for r in slice {
            let name_html = if r.user_id > 0 {
                format!(
                    r##"<a href="/wp-admin/user-edit.php?user_id={}"><strong>{}</strong></a>"##,
                    r.user_id,
                    esc(&r.name)
                )
            } else {
                format!("<strong>{}</strong>", esc(&r.name))
            };
            let orders_html = if r.orders_count > 0 {
                format!(
                    r##"<a href="/wp-admin/admin.php?page=wc-orders&amp;s={}&amp;search-filter=customer_email">{}</a>"##,
                    url_enc(&r.email),
                    r.orders_count
                )
            } else {
                "0".to_owned()
            };
            let _ = write!(
                tbody,
                r##"<tr data-customer-id="{id}">
<td>{name_html}</td>
<td>{uname}</td>
<td class="wprs-muted">{last_act}</td>
<td class="wprs-muted">{reg}</td>
<td><a href="mailto:{email_attr}">{email}</a></td>
<td class="wprs-num">{orders_html}</td>
<td class="wprs-num">{spend}</td>
<td class="wprs-num">{aov}</td>
<td>{country}</td>
<td>{city}</td>
<td>{state}</td>
<td>{zip}</td>
</tr>"##,
                id = r.id,
                uname = esc(&r.username),
                last_act = esc(&short_date(&r.date_last_active)),
                reg = esc(&short_date(&r.date_registered)),
                email_attr = esc(&r.email),
                email = esc(&r.email),
                spend = esc(&settings.format_price(r.total_spend_cents)),
                aov = esc(&settings.format_price(r.avg_order_value_cents)),
                country = esc(&r.country),
                city = esc(&r.city),
                state = esc(&r.state),
                zip = esc(&r.postcode),
            );
        }
    }

    let mut country_opts = String::from(r##"<option value="">All countries</option>"##);
    for c in &countries {
        let sel = if country_filter.as_deref() == Some(c.as_str()) {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(
            country_opts,
            r##"<option value="{c}"{sel}>{c}</option>"##,
            c = esc(c)
        );
    }
    let mut csv_qs =
        String::from("/wp-admin/admin.php?page=wc-admin&amp;path=%2Fcustomers&amp;export=csv");
    if let Some(ref q) = search {
        let _ = write!(csv_qs, "&amp;s={}", url_enc(q));
    }
    if let Some(ref c) = country_filter {
        let _ = write!(csv_qs, "&amp;country={}", url_enc(c));
    }
    if let Some(ref t) = type_filter {
        let _ = write!(csv_qs, "&amp;ctype={}", url_enc(t));
    }

    let pager = render_pager("/customers", page, total_pages, rows.len());
    let data_status = render_data_status_bar(cx, "/customers", nonce);
    let notice_html = render_notice(notice.as_ref());
    let header = render_header(
        Some(("Commerce", "/wp-admin/admin.php?page=wc-admin")),
        "Customers",
        &format!(r##"<a class="button" href="{csv_qs}">Download CSV</a>"##),
    );

    Ok(format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
<form method="get" action="/wp-admin/admin.php" class="wprs-ssr-toolbar">
  <input type="hidden" name="page" value="wc-admin" />
  <input type="hidden" name="path" value="/customers" />
  <div class="wprs-ssr-toolbar-group">
    <input type="search" name="s" value="{sq}" placeholder="Search name, email, username..." />
    <select name="ctype">
      <option value="">All customers</option>
      <option value="registered"{t_reg}>Registered users</option>
      <option value="guest"{t_gst}>Guest shoppers</option>
    </select>
    <select name="country">{country_opts}</select>
    <button type="submit" class="button">Filter</button>
    {reset_link}
  </div>
  <div class="wprs-ssr-toolbar-group wprs-muted">{total_customers} customer(s)</div>
</form>

<div class="wprs-card">
  <div class="wprs-card-bd wprs-card-bd--flush">
    <div class="wprs-tbl-wrap">
      <table class="wprs-tbl">
        <thead>
          <tr>
            <th>{th_name}</th>
            <th>{th_user}</th>
            <th>{th_last}</th>
            <th>{th_reg}</th>
            <th>{th_email}</th>
            <th class="wprs-num">{th_orders}</th>
            <th class="wprs-num">{th_spend}</th>
            <th class="wprs-num">{th_aov}</th>
            <th>{th_country}</th>
            <th>City</th>
            <th>Region</th>
            <th>Postal code</th>
          </tr>
        </thead>
        <tbody>{tbody}</tbody>
      </table>
    </div>
    <div class="wprs-summary-bar">
      <span><strong>{total_customers}</strong> Customers</span>
      <span><strong>{avg_orders:.2}</strong> Average orders</span>
      <span><strong>{avg_spend}</strong> Average lifetime spend</span>
      <span><strong>{avg_aov}</strong> Average order value</span>
    </div>
    {pager}
  </div>
</div>
{data_status}
</div>"##,
        sq = esc(search.as_deref().unwrap_or("")),
        t_reg = if type_filter.as_deref() == Some("registered") {
            r##" selected="selected""##
        } else {
            ""
        },
        t_gst = if type_filter.as_deref() == Some("guest") {
            r##" selected="selected""##
        } else {
            ""
        },
        reset_link = if search.is_some() || country_filter.is_some() || type_filter.is_some() {
            r##"<a class="button-link" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fcustomers">Reset</a>"##
        } else {
            ""
        },
        th_name = sort_link("name", "Name"),
        th_user = sort_link("username", "Username"),
        th_last = sort_link("date_last_active", "Last active"),
        th_reg = sort_link("date_registered", "Date registered"),
        th_email = sort_link("email", "Email"),
        th_orders = sort_link("orders_count", "Orders"),
        th_spend = sort_link("total_spend", "Total spend"),
        th_aov = sort_link("avg_order_value", "AOV"),
        th_country = sort_link("country", "Country / Region"),
        avg_spend = esc(&settings.format_price(avg_lifetime_spend)),
        avg_aov = esc(&settings.format_price(avg_aov)),
    ))
}

fn render_analytics_overview<C: PluginHost>(
    cx: &mut C,
    range: &DateRange,
    settings: &CommerceSettings,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> String {
    let dash = compute_analytics(cx, range.date_min.as_deref(), range.date_max.as_deref())
        .unwrap_or_default();
    let customers = load_ssr_customer_rows(cx);

    let rev_svg = render_revenue_chart_svg(&dash.daily, settings);
    let ord_svg = render_orders_chart_svg(&dash.daily);

    let mut top_prods = String::new();
    if dash.top_products.is_empty() {
        top_prods.push_str(
            r##"<tr><td colspan="3" class="wprs-empty">No product sales in this range.</td></tr>"##,
        );
    } else {
        for p in dash.top_products.iter().take(5) {
            let _ = write!(
                top_prods,
                r##"<tr><td><a href="/wp-admin/admin.php?page=wc-products&amp;action=edit&amp;id={id}">{name}</a></td><td class="wprs-num">{qty}</td><td class="wprs-num">{rev}</td></tr>"##,
                id = p.product_id,
                name = esc(&p.name),
                qty = p.items_sold,
                rev = esc(&settings.format_price(p.net_revenue_cents)),
            );
        }
    }

    let mut top_cats = String::new();
    if dash.categories.is_empty() {
        top_cats.push_str(r##"<tr><td colspan="3" class="wprs-empty">No category sales in this range.</td></tr>"##);
    } else {
        for c in dash.categories.iter().take(5) {
            let _ = write!(
                top_cats,
                r##"<tr><td>{name}</td><td class="wprs-num">{qty}</td><td class="wprs-num">{rev}</td></tr>"##,
                name = esc(&c.name),
                qty = c.items_sold,
                rev = esc(&settings.format_price(c.net_revenue_cents)),
            );
        }
    }

    let mut top_custs_vec = customers;
    top_custs_vec.sort_by_key(|a| std::cmp::Reverse(a.total_spend_cents));
    let mut top_custs = String::new();
    let active_custs: Vec<&SsrCustomerRow> = top_custs_vec
        .iter()
        .filter(|c| c.orders_count > 0)
        .take(5)
        .collect();
    if active_custs.is_empty() {
        top_custs.push_str(
            r##"<tr><td colspan="3" class="wprs-empty">No customer orders yet.</td></tr>"##,
        );
    } else {
        for c in active_custs {
            let _ = write!(
                top_custs,
                r##"<tr><td>{name}</td><td class="wprs-num">{ord}</td><td class="wprs-num">{spend}</td></tr>"##,
                name = esc(&c.name),
                ord = c.orders_count,
                spend = esc(&settings.format_price(c.total_spend_cents)),
            );
        }
    }

    let mut top_coups = String::new();
    if dash.coupons.is_empty() {
        top_coups.push_str(
            r##"<tr><td colspan="3" class="wprs-empty">No coupons used in this range.</td></tr>"##,
        );
    } else {
        for c in dash.coupons.iter().take(5) {
            let _ = write!(
                top_coups,
                r##"<tr><td><code>{code}</code></td><td class="wprs-num">{ord}</td><td class="wprs-num">{disc}</td></tr>"##,
                code = esc(&c.code),
                ord = c.orders_count,
                disc = esc(&settings.format_price(c.total_discount_cents)),
            );
        }
    }

    let header = render_header(
        Some((
            "Analytics",
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview",
        )),
        "Overview",
        "",
    );
    let subnav = render_analytics_subnav("/analytics/overview", range);
    let toolbar = render_date_toolbar("/analytics/overview", range, &[], None);
    let data_status = render_data_status_bar(cx, "/analytics/overview", nonce);
    let notice_html = render_notice(notice.as_ref());

    format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
{subnav}
{toolbar}
<div class="wprs-kpi-grid">
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Frevenue">
    <div class="wprs-kpi-label">Total sales</div>
    <div class="wprs-kpi-val">{gross}</div>
  </a>
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Frevenue">
    <div class="wprs-kpi-label">Net sales</div>
    <div class="wprs-kpi-val">{net}</div>
  </a>
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Forders">
    <div class="wprs-kpi-label">Orders</div>
    <div class="wprs-kpi-val">{orders}</div>
  </a>
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Forders">
    <div class="wprs-kpi-label">Average order value</div>
    <div class="wprs-kpi-val">{aov}</div>
  </a>
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fproducts">
    <div class="wprs-kpi-label">Items sold</div>
    <div class="wprs-kpi-val">{items}</div>
  </a>
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fcoupons">
    <div class="wprs-kpi-label">Discounts</div>
    <div class="wprs-kpi-val">{disc}</div>
  </a>
</div>

<div class="wprs-grid-even">
  <div class="wprs-card">
    <div class="wprs-card-hd"><h2>Net sales</h2><span class="wprs-muted">{range_lbl}</span></div>
    <div class="wprs-chart-box">{rev_svg}</div>
  </div>
  <div class="wprs-card">
    <div class="wprs-card-hd"><h2>Orders</h2><span class="wprs-muted">{range_lbl}</span></div>
    <div class="wprs-chart-box">{ord_svg}</div>
  </div>
</div>

<div class="wprs-grid-even">
  <div class="wprs-card">
    <div class="wprs-card-hd"><h2>Top products</h2><a href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fproducts">View report</a></div>
    <div class="wprs-card-bd wprs-card-bd--flush">
      <table class="wprs-tbl"><thead><tr><th>Product</th><th class="wprs-num">Items sold</th><th class="wprs-num">Net sales</th></tr></thead><tbody>{top_prods}</tbody></table>
    </div>
  </div>
  <div class="wprs-card">
    <div class="wprs-card-hd"><h2>Top categories</h2><a href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fcategories">View report</a></div>
    <div class="wprs-card-bd wprs-card-bd--flush">
      <table class="wprs-tbl"><thead><tr><th>Category</th><th class="wprs-num">Items sold</th><th class="wprs-num">Net sales</th></tr></thead><tbody>{top_cats}</tbody></table>
    </div>
  </div>
  <div class="wprs-card">
    <div class="wprs-card-hd"><h2>Top customers</h2><a href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fcustomers">View customers</a></div>
    <div class="wprs-card-bd wprs-card-bd--flush">
      <table class="wprs-tbl"><thead><tr><th>Customer</th><th class="wprs-num">Orders</th><th class="wprs-num">Total spend</th></tr></thead><tbody>{top_custs}</tbody></table>
    </div>
  </div>
  <div class="wprs-card">
    <div class="wprs-card-hd"><h2>Top coupons</h2><a href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fcoupons">View report</a></div>
    <div class="wprs-card-bd wprs-card-bd--flush">
      <table class="wprs-tbl"><thead><tr><th>Coupon code</th><th class="wprs-num">Orders</th><th class="wprs-num">Amount discounted</th></tr></thead><tbody>{top_coups}</tbody></table>
    </div>
  </div>
</div>
{data_status}
</div>"##,
        gross = esc(&settings.format_price(dash.gross_sales_cents)),
        net = esc(&settings.format_price(dash.net_sales_cents)),
        orders = dash.total_orders,
        aov = esc(&settings.format_price(dash.avg_order_value_cents)),
        items = dash.total_items,
        disc = esc(&settings.format_price(dash.total_discount_cents)),
        range_lbl = esc(&range.label),
    )
}

fn render_analytics_revenue<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    range: &DateRange,
    settings: &CommerceSettings,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> Result<String, AdminPageResponse> {
    if req.get_str("export").as_deref() == Some("csv") {
        let csv =
            export_daily_revenue_csv(cx, range.date_min.as_deref(), range.date_max.as_deref())
                .unwrap_or_default();
        return Err(AdminPageResponse::Download {
            content_type: "text/csv; charset=utf-8".into(),
            filename: "revenue-report.csv".into(),
            body: csv,
        });
    }
    let dash = compute_analytics(cx, range.date_min.as_deref(), range.date_max.as_deref())
        .unwrap_or_default();
    let rev_svg = render_revenue_chart_svg(&dash.daily, settings);

    let mut tbody = String::new();
    if dash.daily.is_empty() {
        tbody.push_str(r##"<tr><td colspan="7" class="wprs-empty">No revenue recorded in this date range.</td></tr>"##);
    } else {
        for d in dash.daily.iter().rev() {
            let _ = write!(
                tbody,
                r##"<tr>
<td><strong>{dt}</strong></td>
<td class="wprs-num">{ord}</td>
<td class="wprs-num">{gross}</td>
<td class="wprs-num">{refd}</td>
<td class="wprs-num">{net}</td>
<td class="wprs-num">{tax}</td>
<td class="wprs-num">{ship}</td>
</tr>"##,
                dt = esc(&d.date),
                ord = d.orders_count,
                gross = esc(&settings.format_price(d.gross_sales_cents)),
                refd = esc(&settings.format_price(d.refunds_cents)),
                net = esc(&settings.format_price(d.net_sales_cents)),
                tax = esc(&settings.format_price(d.tax_cents)),
                ship = esc(&settings.format_price(d.shipping_cents)),
            );
        }
    }

    let csv_href = analytics_csv_href("/analytics/revenue", range);
    let header = render_header(
        Some((
            "Analytics",
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview",
        )),
        "Revenue",
        "",
    );
    let subnav = render_analytics_subnav("/analytics/revenue", range);
    let toolbar = render_date_toolbar("/analytics/revenue", range, &[], Some(&csv_href));
    let data_status = render_data_status_bar(cx, "/analytics/revenue", nonce);
    let notice_html = render_notice(notice.as_ref());

    Ok(format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
{subnav}
{toolbar}
<div class="wprs-kpi-grid">
  <div class="wprs-kpi"><div class="wprs-kpi-label">Gross sales</div><div class="wprs-kpi-val">{gross}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Returns</div><div class="wprs-kpi-val">{refd}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Coupons</div><div class="wprs-kpi-val">{disc}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Net sales</div><div class="wprs-kpi-val">{net}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Taxes</div><div class="wprs-kpi-val">{tax}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Shipping</div><div class="wprs-kpi-val">{ship}</div></div>
</div>
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Revenue chart</h2><span class="wprs-muted">{range_lbl}</span></div>
  <div class="wprs-chart-box">{rev_svg}</div>
</div>
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Daily revenue breakdown</h2></div>
  <div class="wprs-card-bd wprs-card-bd--flush">
    <div class="wprs-tbl-wrap">
      <table class="wprs-tbl">
        <thead><tr><th>Date</th><th class="wprs-num">Orders</th><th class="wprs-num">Gross sales</th><th class="wprs-num">Returns</th><th class="wprs-num">Net sales</th><th class="wprs-num">Taxes</th><th class="wprs-num">Shipping</th></tr></thead>
        <tbody>{tbody}</tbody>
      </table>
    </div>
  </div>
</div>
{data_status}
</div>"##,
        gross = esc(&settings.format_price(dash.gross_sales_cents)),
        refd = esc(&settings.format_price(dash.total_refunds_cents)),
        disc = esc(&settings.format_price(dash.total_discount_cents)),
        net = esc(&settings.format_price(dash.net_sales_cents)),
        tax = esc(&settings.format_price(dash.total_tax_cents)),
        ship = esc(&settings.format_price(dash.total_shipping_cents)),
        range_lbl = esc(&range.label),
    ))
}

fn render_analytics_products<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    range: &DateRange,
    settings: &CommerceSettings,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> Result<String, AdminPageResponse> {
    if req.get_str("export").as_deref() == Some("csv") {
        let csv =
            export_products_analytics_csv(cx, range.date_min.as_deref(), range.date_max.as_deref())
                .unwrap_or_default();
        return Err(AdminPageResponse::Download {
            content_type: "text/csv; charset=utf-8".into(),
            filename: "products-report.csv".into(),
            body: csv,
        });
    }
    let dash = compute_analytics(cx, range.date_min.as_deref(), range.date_max.as_deref())
        .unwrap_or_default();
    let all_prods = list_products(
        cx,
        &ProductFilter {
            page: 1,
            per_page: 1000,
            ..Default::default()
        },
    )
    .map(|p| p.products)
    .unwrap_or_default();
    let prod_map: HashMap<i64, &_> = all_prods.iter().map(|p| (p.id, p)).collect();

    let mut tbody = String::new();
    if dash.top_products.is_empty() {
        tbody.push_str(r##"<tr><td colspan="6" class="wprs-empty">No product sales in this date range.</td></tr>"##);
    } else {
        for r in &dash.top_products {
            let (st_html, stock_str) = if let Some(p) = prod_map.get(&r.product_id) {
                (
                    status_badge(&p.stock_status),
                    if p.manage_stock {
                        p.stock_quantity.to_string()
                    } else {
                        "N/A".to_owned()
                    },
                )
            } else {
                (status_badge("instock"), "N/A".to_owned())
            };
            let _ = write!(
                tbody,
                r##"<tr>
<td><a href="/wp-admin/admin.php?page=wc-products&amp;action=edit&amp;id={id}"><strong>{name}</strong></a></td>
<td class="wprs-muted">{sku}</td>
<td class="wprs-num">{qty}</td>
<td class="wprs-num">{rev}</td>
<td class="wprs-num">{ord}</td>
<td>{st_html} <span class="wprs-muted">({stock_str})</span></td>
</tr>"##,
                id = r.product_id,
                name = esc(&r.name),
                sku = esc(if r.sku.is_empty() { "—" } else { &r.sku }),
                qty = r.items_sold,
                rev = esc(&settings.format_price(r.net_revenue_cents)),
                ord = r.orders_count,
            );
        }
    }

    let rev_svg = render_revenue_chart_svg(&dash.daily, settings);
    let csv_href = analytics_csv_href("/analytics/products", range);
    let header = render_header(
        Some((
            "Analytics",
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview",
        )),
        "Products",
        "",
    );
    let subnav = render_analytics_subnav("/analytics/products", range);
    let toolbar = render_date_toolbar("/analytics/products", range, &[], Some(&csv_href));
    let data_status = render_data_status_bar(cx, "/analytics/products", nonce);
    let notice_html = render_notice(notice.as_ref());

    Ok(format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
{subnav}
{toolbar}
<div class="wprs-kpi-grid">
  <div class="wprs-kpi"><div class="wprs-kpi-label">Items sold</div><div class="wprs-kpi-val">{items}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Net sales</div><div class="wprs-kpi-val">{net}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Orders</div><div class="wprs-kpi-val">{ord}</div></div>
</div>
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Product sales trend</h2><span class="wprs-muted">{range_lbl}</span></div>
  <div class="wprs-chart-box">{rev_svg}</div>
</div>
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Products</h2></div>
  <div class="wprs-card-bd wprs-card-bd--flush">
    <div class="wprs-tbl-wrap">
      <table class="wprs-tbl">
        <thead><tr><th>Product title</th><th>SKU</th><th class="wprs-num">Items sold</th><th class="wprs-num">Net sales</th><th class="wprs-num">Orders</th><th>Status</th></tr></thead>
        <tbody>{tbody}</tbody>
      </table>
    </div>
  </div>
</div>
{data_status}
</div>"##,
        items = dash.total_items,
        net = esc(&settings.format_price(dash.net_sales_cents)),
        ord = dash.total_orders,
        range_lbl = esc(&range.label),
    ))
}

fn render_analytics_orders<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    range: &DateRange,
    settings: &CommerceSettings,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> Result<String, AdminPageResponse> {
    if req.get_str("export").as_deref() == Some("csv") {
        let csv =
            export_orders_report_csv(cx, range.date_min.as_deref(), range.date_max.as_deref())
                .unwrap_or_default();
        return Err(AdminPageResponse::Download {
            content_type: "text/csv; charset=utf-8".into(),
            filename: "orders-report.csv".into(),
            body: csv,
        });
    }
    let dash = compute_analytics(cx, range.date_min.as_deref(), range.date_max.as_deref())
        .unwrap_or_default();
    let status_q = req
        .get_str("status")
        .filter(|s| !s.is_empty() && s != "all");
    let mut orders: Vec<Order> = list_orders(
        cx,
        &OrderFilter {
            status: status_q.clone(),
            page: 1,
            per_page: 200,
            ..Default::default()
        },
    )
    .map(|p| p.orders)
    .unwrap_or_default();
    if let Some(ref min) = range.date_min {
        orders.retain(|o| o.created_at.as_str() >= min.as_str());
    }
    if let Some(ref max) = range.date_max {
        let max_bound = format!("{max} 23:59:59");
        orders.retain(|o| o.created_at.as_str() <= max_bound.as_str());
    }

    let mut tbody = String::new();
    if orders.is_empty() {
        tbody.push_str(
            r##"<tr><td colspan="7" class="wprs-empty">No orders in this date range.</td></tr>"##,
        );
    } else {
        for o in &orders {
            let buyer = {
                let n = o.billing.full_name();
                if n.is_empty() {
                    o.billing.email.clone()
                } else {
                    n
                }
            };
            let qty: i32 = o.items.iter().map(|i| i.quantity).sum();
            let coup = if o.coupons.is_empty() {
                "—".to_owned()
            } else {
                o.coupons.join(", ")
            };
            let net = (o.total_cents
                - o.refunded_total_cents
                - o.tax_total_cents
                - o.shipping_total_cents)
                .max(0);
            let _ = write!(
                tbody,
                r##"<tr>
<td class="wprs-muted">{dt}</td>
<td><a href="/wp-admin/admin.php?page=wc-orders&amp;action=edit&amp;id={id}"><strong>#{num}</strong></a></td>
<td>{st}</td>
<td>{buyer}</td>
<td class="wprs-num">{qty}</td>
<td>{coup}</td>
<td class="wprs-num"><strong>{net}</strong></td>
</tr>"##,
                dt = esc(&short_datetime(&o.created_at)),
                id = o.id,
                num = esc(&o.order_number),
                st = status_badge(&o.status),
                buyer = esc(if buyer.is_empty() { "Guest" } else { &buyer }),
                coup = esc(&coup),
                net = esc(&settings.format_price(net)),
            );
        }
    }

    let avg_items = if dash.total_orders > 0 {
        (dash.total_items as f64) / (dash.total_orders as f64)
    } else {
        0.0
    };
    let ord_svg = render_orders_chart_svg(&dash.daily);
    let csv_href = analytics_csv_href("/analytics/orders", range);
    let header = render_header(
        Some((
            "Analytics",
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview",
        )),
        "Orders",
        "",
    );
    let subnav = render_analytics_subnav("/analytics/orders", range);
    let toolbar = render_date_toolbar("/analytics/orders", range, &[], Some(&csv_href));
    let data_status = render_data_status_bar(cx, "/analytics/orders", nonce);
    let notice_html = render_notice(notice.as_ref());

    Ok(format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
{subnav}
{toolbar}
<div class="wprs-kpi-grid">
  <div class="wprs-kpi"><div class="wprs-kpi-label">Orders</div><div class="wprs-kpi-val">{tot_ord}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Net sales</div><div class="wprs-kpi-val">{net}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Average order value</div><div class="wprs-kpi-val">{aov}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Average items per order</div><div class="wprs-kpi-val">{avg_items:.2}</div></div>
</div>
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Orders chart</h2><span class="wprs-muted">{range_lbl}</span></div>
  <div class="wprs-chart-box">{ord_svg}</div>
</div>
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Orders ({cnt})</h2></div>
  <div class="wprs-card-bd wprs-card-bd--flush">
    <div class="wprs-tbl-wrap">
      <table class="wprs-tbl">
        <thead><tr><th>Date</th><th>Order #</th><th>Status</th><th>Customer</th><th class="wprs-num">Items sold</th><th>Coupon(s)</th><th class="wprs-num">Net sales</th></tr></thead>
        <tbody>{tbody}</tbody>
      </table>
    </div>
  </div>
</div>
{data_status}
</div>"##,
        tot_ord = dash.total_orders,
        net = esc(&settings.format_price(dash.net_sales_cents)),
        aov = esc(&settings.format_price(dash.avg_order_value_cents)),
        cnt = orders.len(),
        range_lbl = esc(&range.label),
    ))
}

fn render_analytics_variations<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    range: &DateRange,
    settings: &CommerceSettings,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> Result<String, AdminPageResponse> {
    let prods = list_products(
        cx,
        &ProductFilter {
            page: 1,
            per_page: 500,
            ..Default::default()
        },
    )
    .map(|p| p.products)
    .unwrap_or_default();

    let orders = list_orders(
        cx,
        &OrderFilter {
            page: 1,
            per_page: 2000,
            ..Default::default()
        },
    )
    .map(|p| p.orders)
    .unwrap_or_default();
    let mut var_sales: HashMap<i64, (i64, i64, i64)> = HashMap::new();
    for o in &orders {
        if matches!(o.status.as_str(), "cancelled" | "failed" | "trash") {
            continue;
        }
        if let Some(ref min) = range.date_min
            && o.created_at.as_str() < min.as_str()
        {
            continue;
        }
        if let Some(ref max) = range.date_max {
            let mb = format!("{max} 23:59:59");
            if o.created_at.as_str() > mb.as_str() {
                continue;
            }
        }
        for item in &o.items {
            if item.variation_id > 0 {
                let e = var_sales.entry(item.variation_id).or_insert((0, 0, 0));
                e.0 += i64::from(item.quantity);
                e.1 += item.total_cents;
                e.2 += 1;
            }
        }
    }

    struct VRow {
        product_id: i64,
        title: String,
        sku: String,
        items_sold: i64,
        net_cents: i64,
        orders: i64,
        stock_status: String,
        stock_qty: String,
    }
    let mut vrows: Vec<VRow> = Vec::new();
    for p in &prods {
        for v in list_variations(cx, p.id).unwrap_or_default() {
            let attr_str: String = v
                .attributes
                .iter()
                .map(|(k, val)| format!("{k}: {val}"))
                .collect::<Vec<_>>()
                .join(", ");
            let (qty, net, ords) = var_sales.get(&v.id).copied().unwrap_or((0, 0, 0));
            vrows.push(VRow {
                product_id: p.id,
                title: if attr_str.is_empty() {
                    format!("{} (#{})", p.name, v.id)
                } else {
                    format!("{} - {attr_str}", p.name)
                },
                sku: v.sku,
                items_sold: qty,
                net_cents: net,
                orders: ords,
                stock_status: v.stock_status,
                stock_qty: if v.manage_stock {
                    v.stock_quantity.to_string()
                } else {
                    "N/A".into()
                },
            });
        }
    }
    vrows.sort_by(|a, b| {
        b.net_cents
            .cmp(&a.net_cents)
            .then(b.items_sold.cmp(&a.items_sold))
    });

    if req.get_str("export").as_deref() == Some("csv") {
        let mut csv = format_csv_row(&[
            "Variation",
            "SKU",
            "Items sold",
            "Net sales",
            "Orders",
            "Stock",
        ]);
        for r in &vrows {
            csv.push_str(&format_csv_row(&[
                &r.title,
                &r.sku,
                &r.items_sold.to_string(),
                &cents_to_decimal_str(r.net_cents, &settings.currency),
                &r.orders.to_string(),
                &r.stock_qty,
            ]));
        }
        return Err(AdminPageResponse::Download {
            content_type: "text/csv; charset=utf-8".into(),
            filename: "variations-report.csv".into(),
            body: csv.into_bytes(),
        });
    }

    let tot_items: i64 = vrows.iter().map(|r| r.items_sold).sum();
    let tot_net: i64 = vrows.iter().map(|r| r.net_cents).sum();
    let tot_ords: i64 = vrows.iter().map(|r| r.orders).sum();

    let mut tbody = String::new();
    if vrows.is_empty() {
        tbody.push_str(r##"<tr><td colspan="6" class="wprs-empty">No product variations configured yet.</td></tr>"##);
    } else {
        for r in &vrows {
            let _ = write!(
                tbody,
                r##"<tr>
<td><a href="/wp-admin/admin.php?page=wc-products&amp;action=edit&amp;id={pid}"><strong>{t}</strong></a></td>
<td class="wprs-muted">{sku}</td>
<td class="wprs-num">{qty}</td>
<td class="wprs-num">{net}</td>
<td class="wprs-num">{ord}</td>
<td>{st} <span class="wprs-muted">({sq})</span></td>
</tr>"##,
                pid = r.product_id,
                t = esc(&r.title),
                sku = esc(if r.sku.is_empty() { "—" } else { &r.sku }),
                qty = r.items_sold,
                net = esc(&settings.format_price(r.net_cents)),
                ord = r.orders,
                st = status_badge(&r.stock_status),
                sq = esc(&r.stock_qty),
            );
        }
    }

    let csv_href = analytics_csv_href("/analytics/variations", range);
    let header = render_header(
        Some((
            "Analytics",
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview",
        )),
        "Variations",
        "",
    );
    let subnav = render_analytics_subnav("/analytics/variations", range);
    let toolbar = render_date_toolbar("/analytics/variations", range, &[], Some(&csv_href));
    let data_status = render_data_status_bar(cx, "/analytics/variations", nonce);
    let notice_html = render_notice(notice.as_ref());

    Ok(format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
{subnav}
{toolbar}
<div class="wprs-kpi-grid">
  <div class="wprs-kpi"><div class="wprs-kpi-label">Variations sold</div><div class="wprs-kpi-val">{tot_items}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Net sales</div><div class="wprs-kpi-val">{net}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Orders</div><div class="wprs-kpi-val">{tot_ords}</div></div>
</div>
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Variations ({cnt})</h2></div>
  <div class="wprs-card-bd wprs-card-bd--flush">
    <div class="wprs-tbl-wrap">
      <table class="wprs-tbl">
        <thead><tr><th>Product / Variation</th><th>SKU</th><th class="wprs-num">Items sold</th><th class="wprs-num">Net sales</th><th class="wprs-num">Orders</th><th>Status</th></tr></thead>
        <tbody>{tbody}</tbody>
      </table>
    </div>
  </div>
</div>
{data_status}
</div>"##,
        net = esc(&settings.format_price(tot_net)),
        cnt = vrows.len(),
    ))
}

fn render_analytics_categories<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    range: &DateRange,
    settings: &CommerceSettings,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> Result<String, AdminPageResponse> {
    let dash = compute_analytics(cx, range.date_min.as_deref(), range.date_max.as_deref())
        .unwrap_or_default();
    let all_cats = list_categories(cx).unwrap_or_default();
    let count_map: HashMap<i64, i64> = all_cats.iter().map(|c| (c.id, c.count)).collect();

    if req.get_str("export").as_deref() == Some("csv") {
        let mut csv = format_csv_row(&["Category", "Items sold", "Net sales", "Products"]);
        for c in &dash.categories {
            csv.push_str(&format_csv_row(&[
                &c.name,
                &c.items_sold.to_string(),
                &cents_to_decimal_str(c.net_revenue_cents, &settings.currency),
                &count_map
                    .get(&c.category_id)
                    .copied()
                    .unwrap_or(0)
                    .to_string(),
            ]));
        }
        return Err(AdminPageResponse::Download {
            content_type: "text/csv; charset=utf-8".into(),
            filename: "categories-report.csv".into(),
            body: csv.into_bytes(),
        });
    }

    let mut tbody = String::new();
    if dash.categories.is_empty() {
        tbody.push_str(r##"<tr><td colspan="4" class="wprs-empty">No category sales in this date range.</td></tr>"##);
    } else {
        for c in &dash.categories {
            let pcount = count_map.get(&c.category_id).copied().unwrap_or(0);
            let _ = write!(
                tbody,
                r##"<tr>
<td><strong>{name}</strong></td>
<td class="wprs-num">{qty}</td>
<td class="wprs-num">{rev}</td>
<td class="wprs-num">{pcount}</td>
</tr>"##,
                name = esc(&c.name),
                qty = c.items_sold,
                rev = esc(&settings.format_price(c.net_revenue_cents)),
            );
        }
    }

    let csv_href = analytics_csv_href("/analytics/categories", range);
    let header = render_header(
        Some((
            "Analytics",
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview",
        )),
        "Categories",
        "",
    );
    let subnav = render_analytics_subnav("/analytics/categories", range);
    let toolbar = render_date_toolbar("/analytics/categories", range, &[], Some(&csv_href));
    let data_status = render_data_status_bar(cx, "/analytics/categories", nonce);
    let notice_html = render_notice(notice.as_ref());

    Ok(format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
{subnav}
{toolbar}
<div class="wprs-kpi-grid">
  <div class="wprs-kpi"><div class="wprs-kpi-label">Items sold</div><div class="wprs-kpi-val">{items}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Net sales</div><div class="wprs-kpi-val">{net}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Categories</div><div class="wprs-kpi-val">{cc}</div></div>
</div>
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Categories</h2><a href="/wp-admin/admin.php?page=wc-categories">Manage categories</a></div>
  <div class="wprs-card-bd wprs-card-bd--flush">
    <table class="wprs-tbl">
      <thead><tr><th>Category</th><th class="wprs-num">Items sold</th><th class="wprs-num">Net sales</th><th class="wprs-num">Products</th></tr></thead>
      <tbody>{tbody}</tbody>
    </table>
  </div>
</div>
{data_status}
</div>"##,
        items = dash.total_items,
        net = esc(&settings.format_price(dash.net_sales_cents)),
        cc = all_cats.len(),
    ))
}

fn render_analytics_coupons<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    range: &DateRange,
    settings: &CommerceSettings,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> Result<String, AdminPageResponse> {
    let dash = compute_analytics(cx, range.date_min.as_deref(), range.date_max.as_deref())
        .unwrap_or_default();
    let all_coupons = list_coupons(cx).unwrap_or_default();

    if req.get_str("export").as_deref() == Some("csv") {
        let mut csv = format_csv_row(&["Coupon code", "Orders", "Amount discounted"]);
        for c in &dash.coupons {
            csv.push_str(&format_csv_row(&[
                &c.code,
                &c.orders_count.to_string(),
                &cents_to_decimal_str(c.total_discount_cents, &settings.currency),
            ]));
        }
        return Err(AdminPageResponse::Download {
            content_type: "text/csv; charset=utf-8".into(),
            filename: "coupons-report.csv".into(),
            body: csv.into_bytes(),
        });
    }

    let disc_orders: i64 = dash.coupons.iter().map(|c| c.orders_count).sum();
    let disc_total: i64 = dash.coupons.iter().map(|c| c.total_discount_cents).sum();

    let mut tbody = String::new();
    if dash.coupons.is_empty() {
        tbody.push_str(r##"<tr><td colspan="5" class="wprs-empty">No coupon redemptions in this date range.</td></tr>"##);
    } else {
        for r in &dash.coupons {
            let meta = all_coupons
                .iter()
                .find(|c| c.code.eq_ignore_ascii_case(&r.code));
            let (dtype, exp) = if let Some(m) = meta {
                (
                    match m.discount_type {
                        DiscountType::Percent => "Percentage",
                        DiscountType::FixedCart => "Fixed cart",
                        DiscountType::FixedProduct => "Fixed product",
                    },
                    if m.expires_at.is_empty() {
                        "N/A".to_owned()
                    } else {
                        short_date(&m.expires_at)
                    },
                )
            } else {
                ("—", "N/A".to_owned())
            };
            let _ = write!(
                tbody,
                r##"<tr>
<td><code>{code}</code></td>
<td class="wprs-num">{ord}</td>
<td class="wprs-num">{amt}</td>
<td>{dtype}</td>
<td class="wprs-muted">{exp}</td>
</tr>"##,
                code = esc(&r.code),
                ord = r.orders_count,
                amt = esc(&settings.format_price(r.total_discount_cents)),
                exp = esc(&exp),
            );
        }
    }

    let csv_href = analytics_csv_href("/analytics/coupons", range);
    let header = render_header(
        Some((
            "Analytics",
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview",
        )),
        "Coupons",
        "",
    );
    let subnav = render_analytics_subnav("/analytics/coupons", range);
    let toolbar = render_date_toolbar("/analytics/coupons", range, &[], Some(&csv_href));
    let data_status = render_data_status_bar(cx, "/analytics/coupons", nonce);
    let notice_html = render_notice(notice.as_ref());

    Ok(format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
{subnav}
{toolbar}
<div class="wprs-kpi-grid">
  <div class="wprs-kpi"><div class="wprs-kpi-label">Discounted orders</div><div class="wprs-kpi-val">{disc_orders}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Amount discounted</div><div class="wprs-kpi-val">{disc_fmt}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Active coupons</div><div class="wprs-kpi-val">{ac}</div></div>
</div>
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Coupons</h2><a href="/wp-admin/admin.php?page=wc-coupons">Manage coupons</a></div>
  <div class="wprs-card-bd wprs-card-bd--flush">
    <table class="wprs-tbl">
      <thead><tr><th>Coupon code</th><th class="wprs-num">Orders</th><th class="wprs-num">Amount discounted</th><th>Type</th><th>Expires</th></tr></thead>
      <tbody>{tbody}</tbody>
    </table>
  </div>
</div>
{data_status}
</div>"##,
        disc_fmt = esc(&settings.format_price(disc_total)),
        ac = all_coupons.len(),
    ))
}

fn render_analytics_taxes<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    range: &DateRange,
    settings: &CommerceSettings,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> Result<String, AdminPageResponse> {
    let rows = compute_tax_analytics(cx, range.date_min.as_deref(), range.date_max.as_deref())
        .unwrap_or_default();

    if req.get_str("export").as_deref() == Some("csv") {
        let mut csv = format_csv_row(&["Tax code", "Orders", "Total tax"]);
        for r in &rows {
            csv.push_str(&format_csv_row(&[
                &r.tax_label,
                &r.orders_count.to_string(),
                &cents_to_decimal_str(r.total_tax_cents, &settings.currency),
            ]));
        }
        return Err(AdminPageResponse::Download {
            content_type: "text/csv; charset=utf-8".into(),
            filename: "taxes-report.csv".into(),
            body: csv.into_bytes(),
        });
    }

    let total_tax: i64 = rows.iter().map(|r| r.total_tax_cents).sum();
    let total_orders: i64 = rows.iter().map(|r| r.orders_count).sum();

    let mut tbody = String::new();
    if rows.is_empty() {
        tbody.push_str(r##"<tr><td colspan="3" class="wprs-empty">No tax collected in this date range.</td></tr>"##);
    } else {
        for r in &rows {
            let _ = write!(
                tbody,
                r##"<tr><td><strong>{lbl}</strong></td><td class="wprs-num">{ord}</td><td class="wprs-num">{tax}</td></tr>"##,
                lbl = esc(&r.tax_label),
                ord = r.orders_count,
                tax = esc(&settings.format_price(r.total_tax_cents)),
            );
        }
    }

    let csv_href = analytics_csv_href("/analytics/taxes", range);
    let header = render_header(
        Some((
            "Analytics",
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview",
        )),
        "Taxes",
        "",
    );
    let subnav = render_analytics_subnav("/analytics/taxes", range);
    let toolbar = render_date_toolbar("/analytics/taxes", range, &[], Some(&csv_href));
    let data_status = render_data_status_bar(cx, "/analytics/taxes", nonce);
    let notice_html = render_notice(notice.as_ref());

    Ok(format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
{subnav}
{toolbar}
<div class="wprs-kpi-grid">
  <div class="wprs-kpi"><div class="wprs-kpi-label">Total tax</div><div class="wprs-kpi-val">{tax}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Taxed orders</div><div class="wprs-kpi-val">{total_orders}</div></div>
</div>
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Taxes</h2><a href="/wp-admin/admin.php?page=wc-settings&amp;tab=tax">Configure tax rates</a></div>
  <div class="wprs-card-bd wprs-card-bd--flush">
    <table class="wprs-tbl">
      <thead><tr><th>Tax code</th><th class="wprs-num">Orders</th><th class="wprs-num">Total tax</th></tr></thead>
      <tbody>{tbody}</tbody>
    </table>
  </div>
</div>
{data_status}
</div>"##,
        tax = esc(&settings.format_price(total_tax)),
    ))
}

fn render_analytics_downloads<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    range: &DateRange,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> Result<String, AdminPageResponse> {
    let p = cx.host_table_prefix();
    let db_rows = cx
        .host_db_query(&format!(
            "SELECT id, product_id, file_name, order_id, customer_email, download_count, created_at \
             FROM {p}wc_download_permissions ORDER BY id DESC"
        ))
        .unwrap_or_default();
    let prod_names: HashMap<i64, String> = list_products(
        cx,
        &ProductFilter {
            page: 1,
            per_page: 500,
            ..Default::default()
        },
    )
    .map(|pg| pg.products.into_iter().map(|pr| (pr.id, pr.name)).collect())
    .unwrap_or_default();

    struct DlRow {
        created: String,
        product_id: i64,
        product_name: String,
        file_name: String,
        order_id: i64,
        email: String,
        count: i64,
    }
    let mut dl_rows: Vec<DlRow> = db_rows
        .iter()
        .filter_map(|r| {
            let created = row_str(r, "created_at");
            if let Some(ref min) = range.date_min
                && created.as_str() < min.as_str()
            {
                return None;
            }
            if let Some(ref max) = range.date_max {
                let mb = format!("{max} 23:59:59");
                if created.as_str() > mb.as_str() {
                    return None;
                }
            }
            let pid = row_i64(r, "product_id").unwrap_or(0);
            let fname = row_str(r, "file_name");
            let pname = prod_names
                .get(&pid)
                .cloned()
                .unwrap_or_else(|| format!("Product #{pid}"));
            Some(DlRow {
                created,
                product_id: pid,
                product_name: pname,
                file_name: fname,
                order_id: row_i64(r, "order_id").unwrap_or(0),
                email: row_str(r, "customer_email"),
                count: row_i64(r, "download_count").unwrap_or(0),
            })
        })
        .collect();

    if req.get_str("export").as_deref() == Some("csv") {
        let mut csv = format_csv_row(&[
            "Date",
            "Product",
            "File name",
            "Order #",
            "Customer",
            "Downloads",
        ]);
        for r in &dl_rows {
            csv.push_str(&format_csv_row(&[
                &r.created,
                &r.product_name,
                &r.file_name,
                &r.order_id.to_string(),
                &r.email,
                &r.count.to_string(),
            ]));
        }
        return Err(AdminPageResponse::Download {
            content_type: "text/csv; charset=utf-8".into(),
            filename: "downloads-report.csv".into(),
            body: csv.into_bytes(),
        });
    }

    let total_dl_grants = dl_rows.len();
    let total_dl_clicks: i64 = dl_rows.iter().map(|r| r.count).sum();
    let mut tbody = String::new();
    if dl_rows.is_empty() {
        tbody.push_str(r##"<tr><td colspan="6" class="wprs-empty">No downloads in this date range.</td></tr>"##);
    } else {
        for r in dl_rows.drain(..) {
            let _ = write!(
                tbody,
                r##"<tr>
<td class="wprs-muted">{dt}</td>
<td><a href="/wp-admin/admin.php?page=wc-products&amp;action=edit&amp;id={pid}"><strong>{pname}</strong></a></td>
<td>{fname}</td>
<td><a href="/wp-admin/admin.php?page=wc-orders&amp;action=edit&amp;id={oid}">#{oid}</a></td>
<td>{email}</td>
<td class="wprs-num">{cnt}</td>
</tr>"##,
                dt = esc(&short_datetime(&r.created)),
                pid = r.product_id,
                pname = esc(&r.product_name),
                fname = esc(&r.file_name),
                oid = r.order_id,
                email = esc(&r.email),
                cnt = r.count,
            );
        }
    }

    let csv_href = analytics_csv_href("/analytics/downloads", range);
    let header = render_header(
        Some((
            "Analytics",
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview",
        )),
        "Downloads",
        "",
    );
    let subnav = render_analytics_subnav("/analytics/downloads", range);
    let toolbar = render_date_toolbar("/analytics/downloads", range, &[], Some(&csv_href));
    let data_status = render_data_status_bar(cx, "/analytics/downloads", nonce);
    let notice_html = render_notice(notice.as_ref());

    Ok(format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
{subnav}
{toolbar}
<div class="wprs-kpi-grid">
  <div class="wprs-kpi"><div class="wprs-kpi-label">Download permissions</div><div class="wprs-kpi-val">{total_dl_grants}</div></div>
  <div class="wprs-kpi"><div class="wprs-kpi-label">Total downloads</div><div class="wprs-kpi-val">{total_dl_clicks}</div></div>
</div>
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Downloads</h2></div>
  <div class="wprs-card-bd wprs-card-bd--flush">
    <div class="wprs-tbl-wrap">
      <table class="wprs-tbl">
        <thead><tr><th>Date</th><th>Product</th><th>File name</th><th>Order #</th><th>Customer</th><th class="wprs-num">Downloads</th></tr></thead>
        <tbody>{tbody}</tbody>
      </table>
    </div>
  </div>
</div>
{data_status}
</div>"##,
    ))
}

fn render_analytics_stock<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    range: &DateRange,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> Result<String, AdminPageResponse> {
    let mut products = list_products(
        cx,
        &ProductFilter {
            page: 1,
            per_page: 1000,
            ..Default::default()
        },
    )
    .map(|p| p.products)
    .unwrap_or_default();

    let st_filter = req
        .get_str("stock_filter")
        .unwrap_or_else(|| "all".into())
        .to_ascii_lowercase();
    let search = req
        .get_str("s")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let cnt_all = products.len();
    let cnt_out = products
        .iter()
        .filter(|p| p.stock_status == "outofstock" || (p.manage_stock && p.stock_quantity <= 0))
        .count();
    let cnt_low = products
        .iter()
        .filter(|p| p.manage_stock && p.stock_quantity > 0 && p.stock_quantity <= 5)
        .count();
    let cnt_bo = products
        .iter()
        .filter(|p| p.stock_status == "onbackorder")
        .count();
    let cnt_in = cnt_all.saturating_sub(cnt_out);

    match st_filter.as_str() {
        "outofstock" => products.retain(|p| {
            p.stock_status == "outofstock" || (p.manage_stock && p.stock_quantity <= 0)
        }),
        "lowstock" => {
            products.retain(|p| p.manage_stock && p.stock_quantity > 0 && p.stock_quantity <= 5)
        }
        "onbackorder" => products.retain(|p| p.stock_status == "onbackorder"),
        "instock" => products
            .retain(|p| p.stock_status == "instock" && (!p.manage_stock || p.stock_quantity > 0)),
        _ => {}
    }
    if let Some(ref q) = search {
        let ql = q.to_ascii_lowercase();
        products.retain(|p| {
            p.name.to_ascii_lowercase().contains(&ql) || p.sku.to_ascii_lowercase().contains(&ql)
        });
    }

    if req.get_str("export").as_deref() == Some("csv") {
        let mut csv = format_csv_row(&["Product", "SKU", "Status", "Stock"]);
        for p in &products {
            csv.push_str(&format_csv_row(&[
                &p.name,
                &p.sku,
                &p.stock_status,
                &if p.manage_stock {
                    p.stock_quantity.to_string()
                } else {
                    "N/A".into()
                },
            ]));
        }
        return Err(AdminPageResponse::Download {
            content_type: "text/csv; charset=utf-8".into(),
            filename: "stock-report.csv".into(),
            body: csv.into_bytes(),
        });
    }

    let mut tbody = String::new();
    if products.is_empty() {
        tbody.push_str(r##"<tr><td colspan="4" class="wprs-empty">No products match this stock filter.</td></tr>"##);
    } else {
        for p in &products {
            let eff_status = if p.manage_stock && p.stock_quantity <= 0 {
                "outofstock"
            } else if p.manage_stock && p.stock_quantity <= 5 {
                "lowstock"
            } else {
                p.stock_status.as_str()
            };
            let qty_str = if p.manage_stock {
                p.stock_quantity.to_string()
            } else {
                "N/A".to_owned()
            };
            let _ = write!(
                tbody,
                r##"<tr>
<td><a href="/wp-admin/admin.php?page=wc-products&amp;action=edit&amp;id={id}"><strong>{name}</strong></a></td>
<td class="wprs-muted">{sku}</td>
<td>{st}</td>
<td class="wprs-num">{qty_str}</td>
</tr>"##,
                id = p.id,
                name = esc(&p.name),
                sku = esc(if p.sku.is_empty() { "—" } else { &p.sku }),
                st = status_badge(eff_status),
            );
        }
    }

    let pill = |val: &str, lbl: &str, cnt: usize| -> String {
        let cls = if st_filter == val {
            r##" class="active""##
        } else {
            ""
        };
        format!(
            r##"<a href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fstock&amp;stock_filter={val}"{cls}>{lbl} ({cnt})</a>"##
        )
    };
    let pills_html = format!(
        "{}{}{}{}{}",
        pill("all", "All products", cnt_all),
        pill("instock", "In stock", cnt_in),
        pill("lowstock", "Low stock", cnt_low),
        pill("outofstock", "Out of stock", cnt_out),
        pill("onbackorder", "On backorder", cnt_bo),
    );
    let header = render_header(
        Some((
            "Analytics",
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview",
        )),
        "Stock",
        r##"<a class="button" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fstock&amp;export=csv">Download CSV</a>"##,
    );
    let subnav = render_analytics_subnav("/analytics/stock", range);
    let data_status = render_data_status_bar(cx, "/analytics/stock", nonce);
    let notice_html = render_notice(notice.as_ref());

    Ok(format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
{subnav}
<form method="get" action="/wp-admin/admin.php" class="wprs-ssr-toolbar">
  <input type="hidden" name="page" value="wc-admin" />
  <input type="hidden" name="path" value="/analytics/stock" />
  <input type="hidden" name="stock_filter" value="{sf}" />
  <div class="wprs-pills">{pills_html}</div>
  <div class="wprs-ssr-toolbar-group">
    <input type="search" name="s" value="{sq}" placeholder="Search product or SKU..." />
    <button type="submit" class="button">Search</button>
  </div>
</form>
<div class="wprs-card">
  <div class="wprs-card-bd wprs-card-bd--flush">
    <table class="wprs-tbl">
      <thead><tr><th>Product / Variation</th><th>SKU</th><th>Status</th><th class="wprs-num">Stock</th></tr></thead>
      <tbody>{tbody}</tbody>
    </table>
  </div>
</div>
{data_status}
</div>"##,
        sf = esc(&st_filter),
        sq = esc(search.as_deref().unwrap_or("")),
    ))
}

fn render_analytics_settings<C: PluginHost>(
    cx: &mut C,
    range: &DateRange,
    nonce: &str,
    notice: Option<(bool, String)>,
) -> String {
    let excluded: Vec<String> = opt_str(cx, OPTION_EXCLUDED_STATUSES)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| vec!["pending".into(), "cancelled".into(), "failed".into()]);
    let actionable: Vec<String> = opt_str(cx, OPTION_ACTIONABLE_STATUSES)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| vec!["processing".into(), "on-hold".into()]);
    let default_range = opt_str(cx, OPTION_DEFAULT_DATE_RANGE)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "period=month&compare=previous_year".into());
    let date_type = opt_str(cx, OPTION_DATE_TYPE)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "date_paid".into());

    let all_statuses = [
        ("pending", "Pending payment"),
        ("processing", "Processing"),
        ("on-hold", "On hold"),
        ("completed", "Completed"),
        ("cancelled", "Cancelled"),
        ("refunded", "Refunded"),
        ("failed", "Failed"),
    ];
    let mut excl_boxes = String::new();
    let mut act_boxes = String::new();
    for (st, lbl) in all_statuses {
        let e_chk = if excluded.iter().any(|x| x == st) {
            r##" checked="checked""##
        } else {
            ""
        };
        let a_chk = if actionable.iter().any(|x| x == st) {
            r##" checked="checked""##
        } else {
            ""
        };
        let _ = write!(
            excl_boxes,
            r##"<label style="display:block;margin:4px 0;"><input type="checkbox" name="excluded_statuses[]" value="{st}"{e_chk} /> {lbl}</label>"##
        );
        let _ = write!(
            act_boxes,
            r##"<label style="display:block;margin:4px 0;"><input type="checkbox" name="actionable_statuses[]" value="{st}"{a_chk} /> {lbl}</label>"##
        );
    }

    let range_opts = [
        ("period=today&compare=previous_period", "Today"),
        ("period=week&compare=previous_period", "Week to date"),
        (
            "period=month&compare=previous_year",
            "Month to date (vs previous year)",
        ),
        ("period=quarter&compare=previous_year", "Quarter to date"),
        ("period=year&compare=previous_year", "Year to date"),
    ];
    let mut range_sel = String::new();
    for (val, lbl) in range_opts {
        let sel = if default_range == val {
            r##" selected="selected""##
        } else {
            ""
        };
        let _ = write!(range_sel, r##"<option value="{val}"{sel}>{lbl}</option>"##);
    }

    let header = render_header(
        Some((
            "Analytics",
            "/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Foverview",
        )),
        "Settings",
        "",
    );
    let subnav = render_analytics_subnav("/analytics/settings", range);
    let data_status = render_data_status_bar(cx, "/analytics/settings", nonce);
    let notice_html = render_notice(notice.as_ref());

    format!(
        r##"{header}
<div class="wprs-ssr-main wprs-ssr-main--narrow">
{notice_html}
{subnav}
<div class="wprs-card">
  <div class="wprs-card-hd"><h2>Analytics settings</h2></div>
  <div class="wprs-card-bd">
    <form method="post" action="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fsettings">
      <input type="hidden" name="_wpnonce" value="{n}" />
      <input type="hidden" name="wprs_commerce_nonce" value="{n}" />
      <input type="hidden" name="ssr_op" value="save_analytics_settings" />
      <table class="form-table">
        <tr>
          <th scope="row">Excluded statuses</th>
          <td>{excl_boxes}<p class="description">Orders with these statuses are excluded from totals in your reports.</p></td>
        </tr>
        <tr>
          <th scope="row">Actionable statuses</th>
          <td>{act_boxes}<p class="description">Orders with these statuses require action on behalf of the store admin.</p></td>
        </tr>
        <tr>
          <th scope="row"><label for="wprs_default_range">Default date range</label></th>
          <td><select id="wprs_default_range" name="default_date_range">{range_sel}</select></td>
        </tr>
        <tr>
          <th scope="row"><label for="wprs_date_type">Date type</label></th>
          <td>
            <select id="wprs_date_type" name="date_type">
              <option value="date_created"{dt_c}>Date created</option>
              <option value="date_paid"{dt_p}>Date paid</option>
              <option value="date_completed"{dt_d}>Date completed</option>
            </select>
          </td>
        </tr>
      </table>
      <p class="submit"><button type="submit" class="button wprs-btn-primary">Save settings</button></p>
    </form>
  </div>
</div>
{data_status}
</div>"##,
        n = esc(nonce),
        dt_c = if date_type == "date_created" {
            r##" selected="selected""##
        } else {
            ""
        },
        dt_p = if date_type == "date_paid" {
            r##" selected="selected""##
        } else {
            ""
        },
        dt_d = if date_type == "date_completed" {
            r##" selected="selected""##
        } else {
            ""
        },
    )
}

fn render_marketing<C: PluginHost>(
    cx: &mut C,
    settings: &CommerceSettings,
    notice: Option<(bool, String)>,
) -> String {
    let coupons = list_coupons(cx).unwrap_or_default();
    let dash: AnalyticsDashboard = compute_analytics(cx, None, None).unwrap_or_default();
    let total_redemptions: i64 = coupons.iter().map(|c| i64::from(c.usage_count)).sum();

    let mut tbody = String::new();
    if coupons.is_empty() {
        tbody.push_str(
            r##"<tr><td colspan="5" class="wprs-empty">No coupons created yet. <a href="/wp-admin/admin.php?page=wc-coupons&amp;action=new">Create your first coupon</a>.</td></tr>"##,
        );
    } else {
        for c in coupons.iter().take(15) {
            let dtype = match c.discount_type {
                DiscountType::Percent => "Percentage discount",
                DiscountType::FixedCart => "Fixed cart discount",
                DiscountType::FixedProduct => "Fixed product discount",
            };
            let amt = match c.discount_type {
                DiscountType::Percent => format!("{}%", c.amount / 100),
                _ => settings.format_price(c.amount),
            };
            let _ = write!(
                tbody,
                r##"<tr>
<td><a href="/wp-admin/admin.php?page=wc-coupons&amp;action=edit&amp;id={id}"><strong><code>{code}</code></strong></a></td>
<td>{dtype}</td>
<td class="wprs-num">{amt}</td>
<td class="wprs-num">{used}</td>
<td class="wprs-muted">{exp}</td>
</tr>"##,
                id = c.id,
                code = esc(&c.code),
                amt = esc(&amt),
                used = c.usage_count,
                exp = esc(if c.expires_at.is_empty() {
                    "Never"
                } else {
                    &c.expires_at
                }),
            );
        }
    }

    let notice_html = render_notice(notice.as_ref());
    let header = render_header(
        None,
        "Marketing",
        r##"<a class="button wprs-btn-primary" href="/wp-admin/admin.php?page=wc-coupons&amp;action=new">Create a coupon</a>"##,
    );

    format!(
        r##"{header}
<div class="wprs-ssr-main">
{notice_html}
<div class="wprs-kpi-grid">
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-coupons">
    <div class="wprs-kpi-label">Active coupons</div>
    <div class="wprs-kpi-val">{cc}</div>
  </a>
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fcoupons">
    <div class="wprs-kpi-label">Coupon redemptions</div>
    <div class="wprs-kpi-val">{total_redemptions}</div>
  </a>
  <a class="wprs-kpi" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fcoupons">
    <div class="wprs-kpi-label">Total discount granted</div>
    <div class="wprs-kpi-val">{disc}</div>
  </a>
</div>

<div class="wprs-grid-2">
  <div class="wprs-card">
    <div class="wprs-card-hd">
      <h2>Coupons &amp; promotions</h2>
      <a href="/wp-admin/admin.php?page=wc-coupons">Manage all coupons</a>
    </div>
    <div class="wprs-card-bd wprs-card-bd--flush">
      <div class="wprs-tbl-wrap">
        <table class="wprs-tbl">
          <thead><tr><th>Code</th><th>Type</th><th class="wprs-num">Amount</th><th class="wprs-num">Usage</th><th>Expires</th></tr></thead>
          <tbody>{tbody}</tbody>
        </table>
      </div>
    </div>
  </div>

  <div class="wprs-card">
    <div class="wprs-card-hd"><h2>Store growth channels</h2></div>
    <div class="wprs-card-bd">
      <div class="wprs-quick-links">
        <a class="wprs-quick-link" href="/wp-admin/admin.php?page=wc-coupons"><span>Coupons &amp; discount rules</span><span class="wprs-muted">&rsaquo;</span></a>
        <a class="wprs-quick-link" href="/wp-admin/admin.php?page=wc-settings&amp;tab=email"><span>Transactional email branding</span><span class="wprs-muted">&rsaquo;</span></a>
        <a class="wprs-quick-link" href="/wp-admin/admin.php?page=wc-admin&amp;path=%2Fanalytics%2Fcoupons"><span>Coupon performance analytics</span><span class="wprs-muted">&rsaquo;</span></a>
        <a class="wprs-quick-link" href="/product-sitemap.xml" target="_blank"><span>Product XML sitemap</span><span class="wprs-muted">&rsaquo;</span></a>
      </div>
    </div>
  </div>
</div>
</div>"##,
        cc = coupons.len(),
        disc = esc(&settings.format_price(dash.total_discount_cents)),
    )
}

fn analytics_csv_href(path: &str, range: &DateRange) -> String {
    let mut s = format!(
        "/wp-admin/admin.php?page=wc-admin&amp;path={}&amp;range={}&amp;export=csv",
        url_enc(path),
        esc(&range.preset)
    );
    if let Some(ref a) = range.date_min {
        let _ = write!(s, "&amp;after={}", esc(a));
    }
    if let Some(ref b) = range.date_max {
        let _ = write!(s, "&amp;before={}", esc(b));
    }
    s
}

fn render_pager(path: &str, page: usize, total_pages: usize, total_items: usize) -> String {
    if total_pages <= 1 {
        return format!(
            r##"<div class="wprs-pager"><span>{total_items} item(s)</span><span>Page 1 of 1</span></div>"##
        );
    }
    let prev = if page > 1 {
        format!(
            r##"<a class="button" href="/wp-admin/admin.php?page=wc-admin&amp;path={}&amp;paged={}">&laquo; Previous</a>"##,
            url_enc(path),
            page - 1
        )
    } else {
        r##"<span class="button disabled">&laquo; Previous</span>"##.to_owned()
    };
    let next = if page < total_pages {
        format!(
            r##"<a class="button" href="/wp-admin/admin.php?page=wc-admin&amp;path={}&amp;paged={}">Next &raquo;</a>"##,
            url_enc(path),
            page + 1
        )
    } else {
        r##"<span class="button disabled">Next &raquo;</span>"##.to_owned()
    };
    format!(
        r##"<div class="wprs-pager"><span>{total_items} item(s)</span><div class="wprs-pager-links">{prev}<span>Page {page} of {total_pages}</span>{next}</div></div>"##
    )
}

fn render_notice(notice: Option<&(bool, String)>) -> String {
    match notice {
        Some((true, msg)) => format!(r##"<div class="wprs-ssr-notice">{}</div>"##, esc(msg)),
        Some((false, msg)) => format!(
            r##"<div class="wprs-ssr-notice wprs-ssr-notice--err">{}</div>"##,
            esc(msg)
        ),
        None => String::new(),
    }
}

/// Entry point for Pure Rust SSR rendering of all `wc-admin` routes
/// (Home, Customers, all 11 Analytics screens, and Marketing).
/// Paths `handle_wc_admin_ssr` renders. Everything else stays on the React SPA.
pub fn ssr_supports(canonical_path: &str) -> bool {
    matches!(
        canonical_path,
        "/" | "/customers" | "/marketing" | "/analytics/settings"
    ) || crate::admin_spa::ANALYTICS_PATHS.contains(&canonical_path)
}

pub fn handle_wc_admin_ssr<C: PluginHost>(
    cx: &mut C,
    req: &AdminPageRequest,
    canonical_path: &str,
) -> AdminPageResponse {
    if !crate::roles::can_manage_commerce(cx) {
        return AdminPageResponse::Error {
            status: 403,
            message: "Sorry, you are not allowed to manage Commerce.".into(),
        };
    }
    if let Err(e) = ensure_schema(cx) {
        return AdminPageResponse::Error {
            status: 500,
            message: format!("Commerce database error: {e}"),
        };
    }

    let mut notice: Option<(bool, String)> = None;
    if req.get_str("updated").as_deref() == Some("1") {
        notice = Some((true, "Analytics data refreshed.".into()));
    } else if req.get_str("saved").as_deref() == Some("1") {
        notice = Some((true, "Analytics settings saved.".into()));
    } else if req.get_str("dismissed").as_deref() == Some("1") {
        notice = Some((true, "Inbox note dismissed.".into()));
    }

    if req.is_post() {
        let sent = req
            .post_str("wprs_commerce_nonce")
            .or_else(|| req.post_str("_wpnonce"))
            .unwrap_or_default();
        if !cx.host_verify_nonce(&sent, ADMIN_NONCE_ACTION) {
            return AdminPageResponse::Error {
                status: 403,
                message: "Security check failed (invalid nonce). Please refresh and try again."
                    .into(),
            };
        }
        let op = req.post_str("ssr_op").unwrap_or_default();
        match op.as_str() {
            "update_analytics_now" => {
                let now = now_utc_str(cx);
                let _ = wp_options::update_option(cx, OPTION_ANALYTICS_LAST_IMPORT, now);
                return AdminPageResponse::Redirect(format!(
                    "/wp-admin/admin.php?page=wc-admin&path={}&updated=1",
                    url_enc(canonical_path)
                ));
            }
            "dismiss_note" => {
                if let Some(nid) = req.post_str("note_id").and_then(|s| s.parse::<i64>().ok())
                    && let Some(raw) = opt_str(cx, OPTION_ADMIN_NOTES)
                    && let Ok(mut arr) = serde_json::from_str::<Vec<JsonValue>>(&raw)
                {
                    for item in &mut arr {
                        if item["id"].as_i64() == Some(nid)
                            && let Some(obj) = item.as_object_mut()
                        {
                            obj.insert("is_deleted".into(), json!(true));
                        }
                    }
                    if let Ok(s) = serde_json::to_string(&arr) {
                        let _ = wp_options::update_option(cx, OPTION_ADMIN_NOTES, s);
                    }
                }
                return AdminPageResponse::Redirect(
                    "/wp-admin/admin.php?page=wc-admin&dismissed=1".into(),
                );
            }
            "save_analytics_settings" => {
                let excluded = post_str_list(req, "excluded_statuses");
                let actionable = post_str_list(req, "actionable_statuses");
                if let Ok(s) = serde_json::to_string(&excluded) {
                    let _ = wp_options::update_option(cx, OPTION_EXCLUDED_STATUSES, s);
                }
                if let Ok(s) = serde_json::to_string(&actionable) {
                    let _ = wp_options::update_option(cx, OPTION_ACTIONABLE_STATUSES, s);
                }
                if let Some(dr) = req.post_str("default_date_range").filter(|s| !s.is_empty()) {
                    let _ = wp_options::update_option(cx, OPTION_DEFAULT_DATE_RANGE, dr);
                }
                if let Some(dt) = req.post_str("date_type").filter(|s| !s.is_empty()) {
                    let _ = wp_options::update_option(cx, OPTION_DATE_TYPE, dt);
                }
                return AdminPageResponse::Redirect(
                    "/wp-admin/admin.php?page=wc-admin&path=%2Fanalytics%2Fsettings&saved=1".into(),
                );
            }
            _ => {
                if req.post_str("action").as_deref() == Some("seed_sample")
                    && let Ok(n) = crate::catalog::seed_sample_catalog(cx)
                {
                    notice = Some((true, format!("Seeded {n} sample products.")));
                }
            }
        }
    }

    let settings = load_settings(cx);
    let nonce = cx.host_create_nonce(ADMIN_NONCE_ACTION);
    let range = resolve_ssr_date_range(req);

    let body_inner = match canonical_path {
        "/" => render_home(cx, &settings, &nonce, notice),
        "/customers" => match render_customers(cx, req, &settings, &nonce, notice) {
            Ok(h) => h,
            Err(download) => return download,
        },
        "/marketing" => render_marketing(cx, &settings, notice),
        "/analytics/products" => {
            match render_analytics_products(cx, req, &range, &settings, &nonce, notice) {
                Ok(h) => h,
                Err(download) => return download,
            }
        }
        "/analytics/revenue" => {
            match render_analytics_revenue(cx, req, &range, &settings, &nonce, notice) {
                Ok(h) => h,
                Err(download) => return download,
            }
        }
        "/analytics/orders" => {
            match render_analytics_orders(cx, req, &range, &settings, &nonce, notice) {
                Ok(h) => h,
                Err(download) => return download,
            }
        }
        "/analytics/variations" => {
            match render_analytics_variations(cx, req, &range, &settings, &nonce, notice) {
                Ok(h) => h,
                Err(download) => return download,
            }
        }
        "/analytics/categories" => {
            match render_analytics_categories(cx, req, &range, &settings, &nonce, notice) {
                Ok(h) => h,
                Err(download) => return download,
            }
        }
        "/analytics/coupons" => {
            match render_analytics_coupons(cx, req, &range, &settings, &nonce, notice) {
                Ok(h) => h,
                Err(download) => return download,
            }
        }
        "/analytics/taxes" => {
            match render_analytics_taxes(cx, req, &range, &settings, &nonce, notice) {
                Ok(h) => h,
                Err(download) => return download,
            }
        }
        "/analytics/downloads" => match render_analytics_downloads(cx, req, &range, &nonce, notice)
        {
            Ok(h) => h,
            Err(download) => return download,
        },
        "/analytics/stock" => match render_analytics_stock(cx, req, &range, &nonce, notice) {
            Ok(h) => h,
            Err(download) => return download,
        },
        "/analytics/settings" => render_analytics_settings(cx, &range, &nonce, notice),
        "/analytics/overview" => render_analytics_overview(cx, &range, &settings, &nonce, notice),
        other => {
            return AdminPageResponse::Error {
                status: 404,
                message: format!("No server-rendered Commerce screen for {}", esc(other)),
            };
        }
    };

    let content = format!(r##"<div id="root" class="wprs-ssr-admin">{body_inner}</div>"##);
    let mut footer_html = String::with_capacity(SSR_MENU_SYNC_JS.len() + SSR_FOOTER_JS.len() + 8);
    footer_html.push_str(SSR_MENU_SYNC_JS);
    footer_html.push_str(SSR_FOOTER_JS);

    AdminPageResponse::Page {
        body_classes: crate::admin_spa::wc_admin_body_classes(),
        head_html: SSR_ADMIN_CSS.to_owned(),
        content,
        footer_html,
    }
}
