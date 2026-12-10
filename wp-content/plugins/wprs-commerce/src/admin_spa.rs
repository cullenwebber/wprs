//! WooCommerce 11.3.1 React Admin SPA (`admin.php?page=wc-admin`) host screen.
//!
//! Renders the exact DOM mount point (`<div class="wrap"><div id="root"></div></div>`)
//! and `<body>` classes from WooCommerce 11.3.1's `PageController::page_wrapper()`,
//! bootstrapping the real vendored `assets/client/admin/app/index.js` React application
//! for Home (`/`), Analytics (`/analytics/overview` and all `/analytics/*` reports),
//! Customers (`/customers`), and Marketing (`/marketing`).

use crate::settings::load_settings;
use crate::wc_settings_js::{admin_spa_head_and_footer, json_for_script};
use serde_json::Value as JsonValue;
use wprs_sdk::{AdminPageRequest, AdminPageResponse, PluginHost};

/// Canonical WooCommerce 11.3.1 Analytics sub-report paths.
pub const ANALYTICS_PATHS: &[&str] = &[
    "/analytics/overview",
    "/analytics/products",
    "/analytics/revenue",
    "/analytics/orders",
    "/analytics/variations",
    "/analytics/categories",
    "/analytics/coupons",
    "/analytics/taxes",
    "/analytics/downloads",
    "/analytics/stock",
    "/analytics/settings",
];

/// Rewrites `#footer-left` / `#footer-upgrade` to WooCommerce 11.3.1's admin footer.
const WC_ADMIN_FOOTER_SCRIPT: &str = "<script id=\"wprs-wc-admin-footer\">\n\
(function(){\n\
  function apply(){\n\
    var left = document.getElementById('footer-left');\n\
    if (left) { left.innerHTML = '<span id=\"footer-thankyou\">Powered by <strong>Commerce</strong>.</span>'; }\n\
    var right = document.getElementById('footer-upgrade');\n\
    if (right) { right.textContent = 'Version 11.3.1'; }\n\
  }\n\
  if (document.readyState === 'loading') { document.addEventListener('DOMContentLoaded', apply); } else { apply(); }\n\
})();\n\
</script>\n";

/// Exact WooCommerce 11.3.1 `<body>` classes emitted on `admin.php?page=wc-admin`.
pub fn wc_admin_body_classes() -> Vec<String> {
    vec![
        "woocommerce-admin-page".to_owned(),
        "woocommerce_page_wc-admin".to_owned(),
        "wc-wp-version-gte-53".to_owned(),
        "wc-wp-version-gte-55".to_owned(),
        "wc-wp-version-gte-70".to_owned(),
        "woocommerce-feature-enabled-activity-panels".to_owned(),
        "woocommerce-feature-enabled-analytics".to_owned(),
        "woocommerce-feature-enabled-coupons".to_owned(),
        "woocommerce-feature-enabled-homescreen".to_owned(),
        "woocommerce-feature-enabled-marketing".to_owned(),
        "woocommerce-feature-enabled-onboarding".to_owned(),
        "woocommerce-feature-enabled-onboarding-tasks".to_owned(),
        "woocommerce-feature-enabled-product-custom-fields".to_owned(),
        "woocommerce-feature-enabled-shipping-smart-defaults".to_owned(),
        "woocommerce-feature-enabled-store-alerts".to_owned(),
        "woocommerce-feature-enabled-transient-notices".to_owned(),
    ]
}

/// Normalize the `path` query parameter for `admin.php?page=wc-admin`.
///
/// - `None`, `""`, or `"/"` -> `"/"` (Home)
/// - `"/analytics"` or `"/analytics/"` -> `"/analytics/overview"`
/// - `"/analytics/<subreport>"` -> canonical `"/analytics/<subreport>"`
/// - `"/customers"` or `"/customers/"` -> `"/customers"`
/// - `"/marketing"` or `"/marketing/"` or `"/marketing/overview"` -> `"/marketing"`
/// - Any other valid `/...` route is cleaned of control characters and trailing slashes.
pub fn normalize_wc_admin_path(raw_path: Option<&str>) -> String {
    let trimmed = raw_path.unwrap_or_default().trim();
    if trimmed.is_empty() || trimmed == "/" {
        return "/".to_owned();
    }

    let cleaned: String = trimmed
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '"' | '\'' | '\\'))
        .collect();
    let without_trailing = cleaned.trim_end_matches('/');
    if without_trailing.is_empty() {
        return "/".to_owned();
    }

    let with_leading = if without_trailing.starts_with('/') {
        without_trailing.to_owned()
    } else {
        format!("/{without_trailing}")
    };

    if with_leading.contains("..") {
        return "/".to_owned();
    }

    match with_leading.as_str() {
        "/home" => "/".to_owned(),
        "/analytics" => "/analytics/overview".to_owned(),
        "/customers" => "/customers".to_owned(),
        "/marketing" | "/marketing/overview" => "/marketing".to_owned(),
        other if other.starts_with("/analytics/") => {
            if ANALYTICS_PATHS.contains(&other) {
                other.to_owned()
            } else {
                "/analytics/overview".to_owned()
            }
        }
        other => other.to_owned(),
    }
}

/// Handle `wp-admin/admin.php?page=wc-admin` (and `&path=...` sub-routes) by
/// mounting WooCommerce 11.3.1's real client-side React Admin SPA.
pub fn handle_wc_admin_spa<C: PluginHost>(cx: &mut C, req: &AdminPageRequest) -> AdminPageResponse {
    let _ = crate::schema::ensure_schema(cx);
    let raw_path = req.get_str("path");
    let canonical_path = normalize_wc_admin_path(raw_path.as_deref());

    // The React SPA is the default. `?wc_ssr=1` opts into the experimental
    // server-rendered screens (admin_ssr.rs) for the routes they cover.
    if req.get_str("wc_ssr").as_deref() == Some("1")
        && crate::admin_ssr::ssr_supports(&canonical_path)
    {
        return crate::admin_ssr::handle_wc_admin_ssr(cx, req, &canonical_path);
    }

    let mut notice_banner = String::new();
    if req.is_post() && req.post_str("action").as_deref() == Some("seed_sample") {
        let nonce = req
            .post_str("wprs_commerce_nonce")
            .or_else(|| req.post_str("_wpnonce"))
            .unwrap_or_default();
        if cx.host_verify_nonce(&nonce, "wprs_commerce_admin")
            && let Ok(n) = crate::catalog::seed_sample_catalog(cx)
        {
            notice_banner = format!(
                "<div class=\"notice notice-success is-dismissible\"><p>Seeded {n} sample products.</p></div>\n"
            );
        }
    }
    let settings = load_settings(cx);
    let (head_html, mut footer_html) = admin_spa_head_and_footer(cx, &settings);

    // If a shorthand or unnormalized `path` was requested (e.g. `?path=/analytics`),
    // normalize the browser query string before `@woocommerce/navigation` reads it.
    let needs_path_sync = match raw_path.as_deref() {
        Some(raw) if !raw.is_empty() => raw != canonical_path,
        _ => false,
    };
    if needs_path_sync {
        let path_js = json_for_script(&JsonValue::String(canonical_path));
        let sync_script = format!(
            "<script id=\"wprs-wc-admin-path-sync\">\n\
            (function(){{\n\
                if (!window.history || !window.history.replaceState || !window.URL) {{ return; }}\n\
                try {{\n\
                    var u = new URL(window.location.href);\n\
                    var target = {path_js};\n\
                    if (target === '/') {{ u.searchParams.delete('path'); }} else {{ u.searchParams.set('path', target); }}\n\
                    window.history.replaceState(null, '', u.toString());\n\
                }} catch (_e) {{}}\n\
            }})();\n\
            </script>\n"
        );
        footer_html.insert_str(0, &sync_script);
    }

    let content = format!(
        "{notice_banner}<div class=\"woocommerce-layout__jitm\" id=\"jp-admin-notices\"></div>\n\
         <div class=\"woocommerce-layout__notice-list-hide\" id=\"wp__notice-list\">\
         <div class=\"wp-header-end\" id=\"woocommerce-layout__notice-catcher\"></div>\
         </div>\n\
         <div class=\"wrap\">\n\
         \t<div id=\"root\"></div>\n\
         </div>\n"
    );

    footer_html.insert_str(
        0,
        "<script id=\"wprs-wc-admin-menu-sync\">\n\
        (function(){\n\
          var syncing = false;\n\
          function syncAdminMenu(){\n\
            if (syncing) return;\n\
            var menu = document.getElementById('adminmenu');\n\
            if (!menu) return;\n\
            var u = new URL(window.location.href);\n\
            var page = u.searchParams.get('page') || '';\n\
            if (page !== 'wc-admin') return;\n\
            var path = u.searchParams.get('path') || '/';\n\
            var want = path === '/' || path === '' ? 'admin.php?page=wc-admin' : ('admin.php?page=wc-admin&path=' + encodeURIComponent(path));\n\
            var subLinks = menu.querySelectorAll('ul.wp-submenu a');\n\
            var match = null;\n\
            for (var i = 0; i < subLinks.length; i++) {\n\
              var href = subLinks[i].getAttribute('href') || '';\n\
              if (href === want || (path.indexOf('/analytics') === 0 && href === 'admin.php?page=wc-admin&path=%2Fanalytics%2Foverview' && !match)) {\n\
                match = subLinks[i];\n\
                if (href === want) break;\n\
              }\n\
            }\n\
            if (!match) return;\n\
            var topLi = match.closest('li.menu-top');\n\
            if (!topLi) return;\n\
            var alreadyOk = topLi.classList.contains('wp-has-current-submenu') && topLi.classList.contains('wp-menu-open') && !topLi.classList.contains('wp-not-current-submenu') && match.classList.contains('current');\n\
            if (alreadyOk) return;\n\
            syncing = true;\n\
            try {\n\
              menu.querySelectorAll('li.menu-top').forEach(function(li){\n\
                if (li === topLi) {\n\
                  li.classList.remove('wp-not-current-submenu', 'current');\n\
                  li.classList.add('wp-has-current-submenu', 'wp-menu-open');\n\
                  var topA = li.querySelector(':scope > a');\n\
                  if (topA) { topA.classList.remove('wp-not-current-submenu', 'current'); topA.classList.add('wp-has-current-submenu', 'wp-menu-open'); }\n\
                } else if (li.classList.contains('wp-has-current-submenu') || li.classList.contains('wp-menu-open') || li.classList.contains('current')) {\n\
                  li.classList.remove('wp-has-current-submenu', 'wp-menu-open', 'current');\n\
                  li.classList.add('wp-not-current-submenu');\n\
                  var otherA = li.querySelector(':scope > a');\n\
                  if (otherA) { otherA.classList.remove('wp-has-current-submenu', 'wp-menu-open', 'current'); otherA.classList.add('wp-not-current-submenu'); }\n\
                }\n\
              });\n\
              menu.querySelectorAll('ul.wp-submenu li.current, ul.wp-submenu a.current').forEach(function(el){\n\
                if (el !== match && el !== match.closest('li')) {\n\
                  el.classList.remove('current');\n\
                  el.removeAttribute('aria-current');\n\
                }\n\
              });\n\
              var subLi = match.closest('li');\n\
              if (subLi) subLi.classList.add('current');\n\
              match.classList.add('current');\n\
              match.setAttribute('aria-current', 'page');\n\
            } finally {\n\
              syncing = false;\n\
            }\n\
          }\n\
          syncAdminMenu();\n\
          var menuEl = document.getElementById('adminmenu');\n\
          if (menuEl && typeof MutationObserver === 'function') {\n\
            new MutationObserver(syncAdminMenu).observe(menuEl, { attributes: true, attributeFilter: ['class'], subtree: true });\n\
          }\n\
          window.addEventListener('popstate', syncAdminMenu);\n\
          var origPush = history.pushState;\n\
          if (origPush) { history.pushState = function(){ var r = origPush.apply(this, arguments); syncAdminMenu(); return r; }; }\n\
        })();\n\
        </script>\n",
    );

    // `WC_Admin::admin_footer_text()` / `WC_Admin::update_footer()` parity: WooCommerce screens
    // replace the core admin footer with the rating prompt and the WooCommerce version.
    footer_html.push_str(WC_ADMIN_FOOTER_SCRIPT);

    AdminPageResponse::Page {
        body_classes: wc_admin_body_classes(),
        head_html,
        content,
        footer_html,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_wc_admin_paths() {
        assert_eq!(normalize_wc_admin_path(None), "/");
        assert_eq!(normalize_wc_admin_path(Some("")), "/");
        assert_eq!(normalize_wc_admin_path(Some("/")), "/");
        assert_eq!(normalize_wc_admin_path(Some("/home")), "/");
        assert_eq!(
            normalize_wc_admin_path(Some("/analytics")),
            "/analytics/overview"
        );
        assert_eq!(
            normalize_wc_admin_path(Some("/analytics/")),
            "/analytics/overview"
        );
        assert_eq!(
            normalize_wc_admin_path(Some("/analytics/revenue")),
            "/analytics/revenue"
        );
        assert_eq!(
            normalize_wc_admin_path(Some("/analytics/products/")),
            "/analytics/products"
        );
        assert_eq!(
            normalize_wc_admin_path(Some("/analytics/unknown")),
            "/analytics/overview"
        );
        assert_eq!(normalize_wc_admin_path(Some("/customers")), "/customers");
        assert_eq!(normalize_wc_admin_path(Some("/customers/")), "/customers");
        assert_eq!(normalize_wc_admin_path(Some("/marketing")), "/marketing");
        assert_eq!(
            normalize_wc_admin_path(Some("/marketing/overview")),
            "/marketing"
        );
        assert_eq!(normalize_wc_admin_path(Some("/../evil")), "/");
    }

    #[test]
    fn body_classes_match_wc_admin_core_markers() {
        let classes = wc_admin_body_classes();
        assert!(classes.iter().any(|c| c == "woocommerce-admin-page"));
        assert!(classes.iter().any(|c| c == "woocommerce_page_wc-admin"));
        assert!(classes.iter().any(|c| c == "wc-wp-version-gte-70"));
        assert!(
            classes
                .iter()
                .any(|c| c == "woocommerce-feature-enabled-analytics")
        );
    }
}
