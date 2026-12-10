//! Complete Customer `/my-account` Self-Service Portal.
//!
//! Provides tabbed customer self-service (`dashboard`, `orders`, `downloads`,
//! `addresses`, `payment-methods`, `account`), single-order
//! detail view (`/my-account/view-order/<id>`), and CSRF-protected POST actions
//! for address editing, profile & password updates,
//! and revoking saved Stripe payment methods.

use crate::cart::{Address, add_to_cart, load_session, resolve_session_key, session_cookie_header};
use crate::customers::{
    CustomerProfile, create_customer, get_customer, get_customer_by_email, update_customer,
};
use crate::downloads::{list_downloads_for_customer, list_downloads_for_order};
use crate::orders::{Order, OrderFilter, get_order, list_order_notes, list_orders};
use crate::payments::find_gateway;
use crate::roles::can_manage_commerce;
use crate::schema::{ensure_schema, format_unix, row_i64, sql_str};
use crate::settings::CommerceSettings;
use crate::storefront::{esc, format_status_label, render_country_options};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::IpAddr;
use std::sync::Mutex;
use wprs_sdk::{HostUserInfo, PluginFrontendRequest, PluginFrontendResponse, PluginHost};

const LOST_PW_WINDOW_SECS: i64 = 600;
const LOST_PW_MAX_PER_IP: usize = 10;
const LOST_PW_MAX_PER_TARGET: usize = 3;
const LOST_PW_MAX_BUCKETS: usize = 2048;

#[derive(Default)]
struct LostPasswordRateState {
    by_ip: HashMap<String, Vec<i64>>,
    by_target: HashMap<String, Vec<i64>>,
}

#[derive(Default)]
struct LostPasswordRateLimiter {
    inner: Mutex<LostPasswordRateState>,
}

impl LostPasswordRateLimiter {
    fn check_and_record(
        map: &mut HashMap<String, Vec<i64>>,
        key: &str,
        now: i64,
        max_attempts: usize,
    ) -> bool {
        let cutoff = now - LOST_PW_WINDOW_SECS;
        if map.len() >= LOST_PW_MAX_BUCKETS && !map.contains_key(key) {
            map.retain(|_, ts| {
                ts.retain(|&t| t >= cutoff);
                !ts.is_empty()
            });
            if map.len() >= LOST_PW_MAX_BUCKETS
                && let Some(oldest_k) = map
                    .iter()
                    .min_by_key(|(_, ts)| ts.last().copied().unwrap_or(0))
                    .map(|(k, _)| k.clone())
            {
                map.remove(&oldest_k);
            }
        }
        let entry = map.entry(key.to_owned()).or_default();
        entry.retain(|&t| t >= cutoff);
        if entry.len() >= max_attempts {
            return false;
        }
        entry.push(now);
        true
    }

    fn allow_ip(&self, ip: &str, now: i64) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::check_and_record(&mut guard.by_ip, ip, now, LOST_PW_MAX_PER_IP)
    }

    fn allow_target(&self, target_email_lower: &str, now: i64) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::check_and_record(
            &mut guard.by_target,
            target_email_lower,
            now,
            LOST_PW_MAX_PER_TARGET,
        )
    }
}

fn extract_client_ip(req: &PluginFrontendRequest) -> String {
    let raw = req
        .header("cf-connecting-ip")
        .or_else(|| req.header("x-real-ip"))
        .or_else(|| {
            req.header("x-forwarded-for")
                .and_then(|v| v.split(',').next())
        })
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match raw {
        Some(s) => s
            .parse::<IpAddr>()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|_| s.chars().take(64).collect()),
        None => "unknown".into(),
    }
}

/// CSRF nonce action used by all `/my-account` POST forms.
pub const MY_ACCOUNT_NONCE_ACTION: &str = "wprs_commerce_my_account";

/// CSRF nonce action used by the `/my-account/lost-password/` form.
pub const LOST_PASSWORD_NONCE_ACTION: &str = "wprs_commerce_lost_password";

/// Handle `POST action=order_again` on `/my-account/view-order/<id>/` by re-adding
/// all line items from a completed order into the shopper's cart and redirecting
/// to `/cart/?added=1` with the session cookie.
pub fn try_handle_order_again_redirect<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    view_order_id: i64,
) -> Option<PluginFrontendResponse> {
    if !req.is_post() {
        return None;
    }
    let action = req
        .post_str("wpc_action")
        .or_else(|| req.post_str("action"))
        .unwrap_or_default();
    if action.trim() != "order_again" {
        return None;
    }
    let uid = cx.host_current_user_id();
    if uid == 0 {
        return None;
    }
    let nonce = req
        .post_str("wpc_account_nonce")
        .or_else(|| req.post_str("_wpnonce"))
        .or_else(|| req.post_str("nonce"))
        .unwrap_or_default();
    if !cx.host_verify_nonce(&nonce, MY_ACCOUNT_NONCE_ACTION) {
        return None;
    }
    let order_id = req
        .post_str("order_id")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&id| id > 0)
        .unwrap_or(view_order_id);
    let user = cx.host_user_info(uid);
    if let Ok((session_key, added, _)) =
        order_again_into_cart(cx, Some(req), uid, user.as_ref(), order_id)
        && added > 0
    {
        let is_https = cx.host_site_url().starts_with("https://");
        return Some(
            PluginFrontendResponse::redirect("/cart/?added=1".into())
                .with_cookie(session_cookie_header(&session_key, is_https)),
        );
    }
    None
}

/// Render the WooCommerce `/my-account/lost-password/` form and confirmation view
/// (`templates/myaccount/form-lost-password.php` & `lost-password-confirmation.php`).
pub fn render_lost_password_page<C: PluginHost>(
    cx: &mut C,
    req: Option<&PluginFrontendRequest>,
    settings: &CommerceSettings,
) -> String {
    if let Err(e) = ensure_schema(cx) {
        return format!(
            "<div class=\"woocommerce-error wpc-alert err\">Store error: {}</div>",
            esc(&e)
        );
    }

    let mut error_msg: Option<String> = None;
    let mut submitted_login = String::new();

    if let Some(r) = req
        && r.is_post()
    {
        let provided_nonce = r
            .post_str("woocommerce-lost-password-nonce")
            .or_else(|| r.post_str("_wpnonce"))
            .or_else(|| r.post_str("nonce"))
            .unwrap_or_default();
        if !cx.host_verify_nonce(&provided_nonce, LOST_PASSWORD_NONCE_ACTION) {
            error_msg =
                Some("Security check failed. Please refresh the page and try again.".into());
        } else {
            let raw_login = r.post_str("user_login").unwrap_or_default();
            let login_trimmed = raw_login.trim();
            submitted_login = login_trimmed.to_owned();
            if login_trimmed.is_empty() {
                error_msg = Some("Enter a username or email address.".into());
            } else {
                let now = cx.host_unix_time();
                let client_ip = extract_client_ip(r);
                let limiter = cx
                    .host_shared_state()
                    .get_or_init(LostPasswordRateLimiter::default);
                if limiter.allow_ip(&client_ip, now)
                    && let Some((email, username)) = resolve_lost_password_target(cx, login_trimmed)
                    && limiter.allow_target(&email.to_ascii_lowercase(), now)
                {
                    let token = crate::crypto::random_hex(16);
                    let base = cx.host_site_url().trim_end_matches('/').to_owned();
                    let reset_url = format!(
                        "{base}/my-account/lost-password/?key={token}&login={}",
                        encode_query_component(&username)
                    );
                    let _ = crate::emails::send_reset_password_email(
                        cx, &email, &username, &reset_url, settings,
                    );
                }
                return format!(
                    "<style>{MY_ACCOUNT_CSS}</style>\
                     <div class=\"wpc-card wpc-lost-password-card\">\
                       <h1 class=\"wpc-page-title\">Lost password</h1>\
                       <div class=\"woocommerce-message wpc-alert ok\" role=\"status\">Password reset email has been sent.</div>\
                       <p>A password reset email has been sent to the email address on file for your account, but may take several minutes to show up in your inbox. Please wait at least 10 minutes before attempting another reset.</p>\
                       <p style=\"margin-top:20px;margin-bottom:0\"><a class=\"wpc-btn wpc-btn-secondary\" href=\"/my-account/\">&larr; Back to My account</a></p>\
                     </div>"
                );
            }
        }
    }

    let nonce = cx.host_create_nonce(LOST_PASSWORD_NONCE_ACTION);
    let err_html = match error_msg {
        Some(msg) => format!(
            "<div class=\"woocommerce-error wpc-alert err\" role=\"alert\">{}</div>",
            esc(&msg)
        ),
        None => String::new(),
    };

    format!(
        "<style>{MY_ACCOUNT_CSS}</style>\
         <div class=\"wpc-card wpc-lost-password-card\">\
           <h1 class=\"wpc-page-title\">Lost password</h1>\
           {err_html}\
           <form method=\"post\" action=\"/my-account/lost-password/\" class=\"woocommerce-ResetPassword lost_reset_password\">\
             <p class=\"wpc-muted\" style=\"margin:0 0 18px\">Lost your password? Please enter your username or email address. You will receive a link to create a new password via email.</p>\
             <p class=\"woocommerce-form-row woocommerce-form-row--first form-row form-row-first\">\
               <label class=\"wpc-field\" for=\"user_login\">\
                 <span>Username or email <abbr class=\"required\" title=\"required\">*</abbr></span>\
                 <input class=\"woocommerce-Input woocommerce-Input--text input-text\" type=\"text\" name=\"user_login\" id=\"user_login\" value=\"{login}\" autocomplete=\"username\" required aria-required=\"true\">\
               </label>\
             </p>\
             <div class=\"clear\"></div>\
             <p class=\"woocommerce-form-row form-row\" style=\"margin-top:16px;margin-bottom:0\">\
               <input type=\"hidden\" name=\"wc_reset_password\" value=\"true\">\
               <input type=\"hidden\" name=\"woocommerce-lost-password-nonce\" value=\"{nonce}\">\
               <button type=\"submit\" class=\"woocommerce-Button button wpc-btn wpc-btn-lg\" value=\"Reset password\">Reset password</button>\
             </p>\
           </form>\
           <p style=\"margin:18px 0 0\"><a href=\"/my-account/\" class=\"wpc-inline-link\">&larr; Back to My account</a></p>\
         </div>",
        login = esc(&submitted_login),
        nonce = esc(&nonce),
    )
}

/// Render the complete `/my-account` customer self-service portal HTML fragment.
pub fn render_my_account_portal<C: PluginHost>(
    cx: &mut C,
    req: Option<&PluginFrontendRequest>,
    view_order_id: Option<i64>,
    settings: &CommerceSettings,
) -> String {
    if let Err(e) = ensure_schema(cx) {
        return format!(
            "<div class=\"woocommerce-error wpc-alert err\">Store error: {}</div>",
            esc(&e)
        );
    }

    let uid = cx.host_current_user_id();
    if uid == 0 {
        return render_guest_prompt();
    }

    let mut user = cx.host_user_info(uid);
    let mut notice: Option<(bool, String)> = None;

    if let Some(r) = req
        && r.is_post()
    {
        notice = handle_account_post(cx, r, uid, user.as_ref(), settings, view_order_id);
        // Refresh user metadata after a successful profile/email update.
        user = cx.host_user_info(uid);
    }

    let active_tab = if view_order_id.is_some() {
        "orders"
    } else {
        resolve_active_tab(req)
    };

    let user_email = user
        .as_ref()
        .map(|u| u.email.trim())
        .filter(|e| !e.is_empty());
    let profile = load_customer_profile(cx, uid, user_email);
    let nonce = cx.host_create_nonce(MY_ACCOUNT_NONCE_ACTION);

    let mut out = format!(
        "<style>{MY_ACCOUNT_CSS}</style>\
         <h1 class=\"wpc-page-title\">My account</h1>\
         <div class=\"woocommerce-MyAccount-layout wpc-account-layout\">"
    );
    out.push_str(&render_account_nav(active_tab));
    out.push_str("<div class=\"woocommerce-MyAccount-content wpc-account-content\">");

    if let Some((is_err, msg)) = notice {
        let cls = if is_err {
            "woocommerce-error wpc-alert err"
        } else {
            "woocommerce-message wpc-alert ok"
        };
        let _ = write!(
            out,
            "<div class=\"{cls}\" role=\"alert\">{}</div>",
            esc(&msg)
        );
    }

    if let Some(oid) = view_order_id {
        out.push_str(&render_single_order_view(
            cx,
            uid,
            user.as_ref(),
            oid,
            settings,
            &nonce,
        ));
    } else {
        match active_tab {
            "orders" => out.push_str(&render_orders_tab(cx, uid, user_email, settings)),
            "downloads" => out.push_str(&render_downloads_tab(cx, uid, user_email)),
            "addresses" => {
                out.push_str(&render_addresses_tab(
                    profile.as_ref(),
                    user.as_ref(),
                    settings,
                    &nonce,
                ));
            }
            "payment-methods" => {
                out.push_str(&render_payment_methods_tab(profile.as_ref(), &nonce));
            }
            "account" => {
                out.push_str(&render_account_details_tab(
                    profile.as_ref(),
                    user.as_ref(),
                    &nonce,
                ));
            }
            _ => {
                out.push_str(&render_dashboard_tab(
                    cx,
                    uid,
                    user.as_ref(),
                    profile.as_ref(),
                    settings,
                ));
            }
        }
    }

    out.push_str("</div></div>");
    out
}

fn render_guest_prompt() -> String {
    format!(
        "<style>{MY_ACCOUNT_CSS}</style>\
         <div class=\"wpc-card wpc-account-guest\">\
           <h1 style=\"margin:0 0 10px;font-size:1.6rem\">My account</h1>\
           <p class=\"wpc-muted\">Sign in to track your orders, access digital downloads, update saved addresses, and review your payment methods.</p>\
           <div class=\"wpc-account-guest-actions\">\
             <a class=\"wpc-btn wpc-btn-lg\" href=\"/wp-login.php?redirect_to=/my-account/\">Log in</a>\
             <a class=\"wpc-btn wpc-btn-secondary wpc-btn-lg\" href=\"/wp-login.php?action=register\">Create account</a>\
           </div>\
           <p style=\"margin:16px 0 0\"><a class=\"wpc-inline-link\" href=\"/my-account/lost-password/\">Lost your password?</a></p>\
         </div>"
    )
}

fn resolve_active_tab(req: Option<&PluginFrontendRequest>) -> &'static str {
    let raw = req
        .and_then(|r| r.get_str("tab").or_else(|| r.post_str("tab")))
        .unwrap_or_default();
    match raw.trim().to_ascii_lowercase().as_str() {
        "orders" => "orders",
        "downloads" => "downloads",
        "addresses" => "addresses",
        "payment-methods" => "payment-methods",
        "account" => "account",
        _ => "dashboard",
    }
}

fn render_account_nav(active_tab: &str) -> String {
    let items: [(&str, &str, &str, &str); 6] = [
        (
            "dashboard",
            "Dashboard",
            "/my-account/?tab=dashboard",
            "<svg width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><rect x=\"3\" y=\"3\" width=\"7\" height=\"9\" rx=\"1\"/><rect x=\"14\" y=\"3\" width=\"7\" height=\"5\" rx=\"1\"/><rect x=\"14\" y=\"12\" width=\"7\" height=\"9\" rx=\"1\"/><rect x=\"3\" y=\"16\" width=\"7\" height=\"5\" rx=\"1\"/></svg>",
        ),
        (
            "orders",
            "Orders",
            "/my-account/?tab=orders",
            "<svg width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"M6 2 3 6v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V6l-3-4Z\"/><path d=\"M3 6h18\"/><path d=\"M16 10a4 4 0 0 1-8 0\"/></svg>",
        ),
        (
            "downloads",
            "Downloads",
            "/my-account/?tab=downloads",
            "<svg width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4\"/><polyline points=\"7 10 12 15 17 10\"/><line x1=\"12\" y1=\"15\" x2=\"12\" y2=\"3\"/></svg>",
        ),
        (
            "addresses",
            "Addresses",
            "/my-account/?tab=addresses",
            "<svg width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"M20 10c0 6-8 12-8 12s-8-6-8-12a8 8 0 0 1 16 0Z\"/><circle cx=\"12\" cy=\"10\" r=\"3\"/></svg>",
        ),
        (
            "payment-methods",
            "Payment Methods",
            "/my-account/?tab=payment-methods",
            "<svg width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><rect width=\"20\" height=\"14\" x=\"2\" y=\"5\" rx=\"2\"/><line x1=\"2\" y1=\"10\" x2=\"22\" y2=\"10\"/></svg>",
        ),
        (
            "account",
            "Account Details",
            "/my-account/?tab=account",
            "<svg width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2\"/><circle cx=\"12\" cy=\"7\" r=\"4\"/></svg>",
        ),
    ];

    let logout_svg = "<svg width=\"16\" height=\"16\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4\"/><polyline points=\"16 17 21 12 16 7\"/><line x1=\"21\" y1=\"12\" x2=\"9\" y2=\"12\"/></svg>";

    let mut out = String::from(
        "<nav class=\"woocommerce-MyAccount-navigation wpc-account-nav\" aria-label=\"Account Navigation\"><ul>",
    );
    for (slug, label, href, icon) in items {
        let is_active = active_tab == slug;
        let li_cls = if is_active {
            " class=\"is-active\""
        } else {
            ""
        };
        let link_attr = if is_active {
            " class=\"active\" aria-current=\"page\""
        } else {
            ""
        };
        let _ = write!(
            out,
            "<li{li_cls}><a href=\"{href}\"{link_attr}><span class=\"wpc-nav-item-inner\"><span class=\"wpc-nav-icon\">{icon}</span><span>{label}</span></span></a></li>"
        );
    }
    let _ = write!(
        out,
        "<li class=\"wpc-account-logout\"><a href=\"/wp-login.php?action=logout&amp;redirect_to=/my-account/\"><span class=\"wpc-nav-item-inner\"><span class=\"wpc-nav-icon\">{logout_svg}</span><span>Log out</span></span></a></li>\
         </ul></nav>"
    );
    out
}

// --- POST Action Handlers ---

fn handle_account_post<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    uid: u64,
    user: Option<&HostUserInfo>,
    settings: &CommerceSettings,
    view_order_id: Option<i64>,
) -> Option<(bool, String)> {
    let nonce = req
        .post_str("wpc_account_nonce")
        .or_else(|| req.post_str("_wpnonce"))
        .or_else(|| req.post_str("nonce"))
        .unwrap_or_default();

    if !cx.host_verify_nonce(&nonce, MY_ACCOUNT_NONCE_ACTION) {
        return Some((
            true,
            "Security check failed. Please refresh the page and try again.".into(),
        ));
    }

    let action = req
        .post_str("wpc_action")
        .or_else(|| req.post_str("action"))
        .unwrap_or_default();

    match action.trim() {
        "save_addresses" => Some(handle_save_addresses(cx, req, uid, user, settings)),
        "save_account" => Some(handle_save_account(cx, req, uid, user)),
        "remove_payment_method" => Some(handle_remove_payment_method(cx, uid, user)),
        "order_again" => Some(handle_order_again_post(cx, req, uid, user, view_order_id)),
        _ => None,
    }
}

fn handle_order_again_post<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    uid: u64,
    user: Option<&HostUserInfo>,
    view_order_id: Option<i64>,
) -> (bool, String) {
    let Some(order_id) = req
        .post_str("order_id")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&id| id > 0)
        .or(view_order_id)
    else {
        return (true, "Invalid order ID.".into());
    };
    match order_again_into_cart(cx, Some(req), uid, user, order_id) {
        Ok((_, added, order_number)) if added > 0 => (
            false,
            format!(
                "Added {added} item{} from order {order_number} to your cart.",
                if added == 1 { "" } else { "s" }
            ),
        ),
        Ok(_) => (
            true,
            "None of the items from that order could be added to your cart.".into(),
        ),
        Err(e) => (true, e),
    }
}

fn order_again_into_cart<C: PluginHost>(
    cx: &mut C,
    req: Option<&PluginFrontendRequest>,
    uid: u64,
    _user: Option<&HostUserInfo>,
    order_id: i64,
) -> Result<(String, usize, String), String> {
    let order = get_order(cx, order_id)?
        .filter(|o| (uid > 0 && o.customer_id == uid) || can_manage_commerce(cx))
        .ok_or_else(|| "Order not found on your account.".to_owned())?;

    if !order.status.eq_ignore_ascii_case("completed") {
        return Err("Only completed orders can be ordered again.".into());
    }
    if order.items.is_empty() {
        return Err("This order has no items to add to your cart.".into());
    }

    let cookies = match req {
        Some(r) => r.cookies.clone(),
        None => cx.host_cookies(),
    };
    let cart_token = req.and_then(|r| r.header("cart-token"));
    let (session_key, _) = resolve_session_key(cx, &cookies, cart_token);
    let mut session = load_session(cx, &session_key)?;

    let mut added = 0usize;
    let mut first_err: Option<String> = None;
    for item in &order.items {
        if item.product_id <= 0 || item.quantity <= 0 {
            continue;
        }
        match add_to_cart(
            cx,
            &mut session,
            item.product_id,
            item.variation_id,
            item.quantity,
        ) {
            Ok(()) => added += 1,
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
    }

    if added == 0
        && let Some(err) = first_err
    {
        return Err(err);
    }
    Ok((session.session_key, added, order.order_number))
}

fn handle_save_addresses<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    uid: u64,
    user: Option<&HostUserInfo>,
    settings: &CommerceSettings,
) -> (bool, String) {
    let user_email = user
        .map(|u| u.email.trim().to_owned())
        .filter(|s| !s.is_empty());

    let billing_email = req
        .post_str("billing_email")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| user_email.clone())
        .unwrap_or_default();

    let billing = Address {
        first_name: post_trimmed(req, "billing_first_name"),
        last_name: post_trimmed(req, "billing_last_name"),
        company: post_trimmed(req, "billing_company"),
        address_1: post_trimmed(req, "billing_address_1"),
        address_2: post_trimmed(req, "billing_address_2"),
        city: post_trimmed(req, "billing_city"),
        state: post_trimmed(req, "billing_state"),
        postcode: post_trimmed(req, "billing_postcode"),
        country: req
            .post_str("billing_country")
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| settings.store_country.clone()),
        email: billing_email.clone(),
        phone: post_trimmed(req, "billing_phone"),
    };

    let shipping = Address {
        first_name: post_trimmed(req, "shipping_first_name"),
        last_name: post_trimmed(req, "shipping_last_name"),
        company: post_trimmed(req, "shipping_company"),
        address_1: post_trimmed(req, "shipping_address_1"),
        address_2: post_trimmed(req, "shipping_address_2"),
        city: post_trimmed(req, "shipping_city"),
        state: post_trimmed(req, "shipping_state"),
        postcode: post_trimmed(req, "shipping_postcode"),
        country: req
            .post_str("shipping_country")
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| billing.country.clone()),
        email: String::new(),
        phone: post_trimmed(req, "shipping_phone"),
    };

    let existing = load_customer_profile(cx, uid, user_email.as_deref());
    let result = if let Some(mut profile) = existing {
        profile.user_id = uid;
        if profile.email.trim().is_empty() && !billing_email.is_empty() {
            profile.email = billing_email;
        }
        if profile.first_name.trim().is_empty() && !billing.first_name.is_empty() {
            profile.first_name = billing.first_name.clone();
        }
        if profile.last_name.trim().is_empty() && !billing.last_name.is_empty() {
            profile.last_name = billing.last_name.clone();
        }
        profile.billing = billing;
        profile.shipping = shipping;
        update_customer(cx, profile)
    } else {
        let email = user_email.unwrap_or(billing_email);
        let username = user.map(|u| u.login.clone()).unwrap_or_default();
        let profile = CustomerProfile {
            user_id: uid,
            email,
            first_name: billing.first_name.clone(),
            last_name: billing.last_name.clone(),
            username,
            billing,
            shipping,
            ..Default::default()
        };
        create_customer(cx, profile, None)
    };

    match result {
        Ok(_) => (
            false,
            "Your billing and shipping addresses have been saved.".into(),
        ),
        Err(e) => (true, e),
    }
}

fn handle_save_account<C: PluginHost>(
    cx: &mut C,
    req: &PluginFrontendRequest,
    uid: u64,
    user: Option<&HostUserInfo>,
) -> (bool, String) {
    let first_name = post_trimmed(req, "first_name");
    let last_name = post_trimmed(req, "last_name");
    let user_email = user
        .map(|u| u.email.trim().to_owned())
        .filter(|s| !s.is_empty());
    let email = {
        let submitted = post_trimmed(req, "email").to_ascii_lowercase();
        if submitted.is_empty() {
            user_email.clone().unwrap_or_default()
        } else {
            submitted
        }
    };

    if email.is_empty() || !email.contains('@') {
        return (true, "Please enter a valid email address.".into());
    }

    let pass_cur = req
        .post_str("password_current")
        .or_else(|| req.post_str("current_password"))
        .unwrap_or_default();
    let new_pw = req.post_str("new_password").unwrap_or_default();
    let confirm_pw = req.post_str("confirm_password").unwrap_or_default();
    let wants_password_change = !new_pw.is_empty() || !confirm_pw.is_empty();
    let email_changed = user_email
        .as_deref()
        .is_some_and(|old| !old.eq_ignore_ascii_case(&email));
    if wants_password_change || email_changed {
        if pass_cur.is_empty() {
            return (
                true,
                "Please enter your current password to change your email or password.".into(),
            );
        }
        if !cx.host_verify_user_password(uid, &pass_cur) {
            return (true, "Your current password is incorrect.".into());
        }
    }
    if wants_password_change {
        if new_pw != confirm_pw {
            return (true, "New password and confirmation do not match.".into());
        }
        if new_pw.len() < 8 {
            return (
                true,
                "New password must be at least 8 characters long.".into(),
            );
        }
    }

    let display_name = {
        let combined = format!("{first_name} {last_name}").trim().to_owned();
        if !combined.is_empty() {
            combined
        } else if let Some(u) = user
            && !u.display_name.trim().is_empty()
        {
            u.display_name.trim().to_owned()
        } else if let Some(u) = user
            && !u.login.trim().is_empty()
        {
            u.login.trim().to_owned()
        } else {
            email.clone()
        }
    };

    let existing = load_customer_profile(cx, uid, user_email.as_deref());
    let profile_res = if let Some(mut profile) = existing {
        let prev_email = profile.email.clone();
        profile.user_id = uid;
        profile.first_name = first_name;
        profile.last_name = last_name;
        profile.email = email.clone();
        if profile.billing.email.trim().is_empty()
            || profile.billing.email.eq_ignore_ascii_case(&prev_email)
        {
            profile.billing.email = email.clone();
        }
        update_customer(cx, profile)
    } else {
        let username = user.map(|u| u.login.clone()).unwrap_or_default();
        let profile = CustomerProfile {
            user_id: uid,
            email: email.clone(),
            first_name: first_name.clone(),
            last_name: last_name.clone(),
            username,
            billing: Address {
                first_name,
                last_name,
                email: email.clone(),
                ..Default::default()
            },
            ..Default::default()
        };
        create_customer(cx, profile, None)
    };

    if let Err(e) = profile_res {
        return (true, e);
    }

    // Explicitly sync WordPress user record.
    let _ = cx.host_update_user(uid, Some(&email), Some(&display_name));

    if wants_password_change {
        match cx.host_update_user_password(uid, &new_pw) {
            Ok(()) => (
                false,
                "Your account details and password have been updated.".into(),
            ),
            Err(e) => (
                true,
                format!("Account details saved, but password update failed: {e}"),
            ),
        }
    } else {
        (false, "Your account details have been saved.".into())
    }
}

fn handle_remove_payment_method<C: PluginHost>(
    cx: &mut C,
    uid: u64,
    user: Option<&HostUserInfo>,
) -> (bool, String) {
    let user_email = user.map(|u| u.email.trim()).filter(|s| !s.is_empty());

    let Some(mut profile) = load_customer_profile(cx, uid, user_email) else {
        return (
            true,
            "No saved payment method found on your account.".into(),
        );
    };

    if profile.stripe_payment_method_id.trim().is_empty() {
        return (true, "No saved payment method is currently on file.".into());
    }

    let profile_id = profile.id;
    profile.stripe_payment_method_id.clear();
    if update_customer(cx, profile).is_ok() {
        return (false, "Your saved payment method has been removed.".into());
    }

    // Fallback direct clear if profile had legacy invalid fields.
    let p = cx.host_table_prefix();
    match cx.host_db_execute(&format!(
        "UPDATE {p}wc_customer_profiles SET stripe_payment_method_id = '' WHERE id = {profile_id}"
    )) {
        Ok(_) => (false, "Your saved payment method has been removed.".into()),
        Err(e) => (true, e),
    }
}

// --- Tab Renderers ---

fn render_dashboard_tab<C: PluginHost>(
    cx: &mut C,
    uid: u64,
    user: Option<&HostUserInfo>,
    profile: Option<&CustomerProfile>,
    settings: &CommerceSettings,
) -> String {
    let user_email = user.map(|u| u.email.trim()).filter(|s| !s.is_empty());
    let orders = load_customer_orders(cx, uid, user_email);
    let downloads = list_downloads_for_customer(cx, uid, user_email).unwrap_or_default();

    let now = cx.host_unix_time();
    let available_downloads = downloads
        .iter()
        .filter(|d| !d.is_expired(now) && d.has_downloads_left())
        .count();

    let display_name = resolve_display_name(uid, user, profile);

    let mut out = format!(
        "<div class=\"wpc-card\">\
           <p class=\"wpc-account-greeting\">Hello <strong>{name}</strong> (not <strong>{name}</strong>? <a href=\"/wp-login.php?action=logout&amp;redirect_to=/my-account/\" class=\"wpc-inline-link\">Log out</a>)</p>\
           <p class=\"wpc-muted\" style=\"margin:0\">From your account dashboard you can view your \
             <a href=\"/my-account/?tab=orders\" class=\"wpc-inline-link\">recent orders</a>, \
             manage your <a href=\"/my-account/?tab=addresses\" class=\"wpc-inline-link\">shipping and billing addresses</a>, \
             and <a href=\"/my-account/?tab=account\" class=\"wpc-inline-link\">edit your password and account details</a>.</p>\
           <div class=\"wpc-stat-grid\">\
             <a class=\"wpc-stat-card\" href=\"/my-account/?tab=orders\">\
               <div class=\"wpc-stat-value\">{}</div>\
               <div class=\"wpc-stat-label\">Orders</div>\
             </a>\
             <a class=\"wpc-stat-card\" href=\"/my-account/?tab=downloads\">\
               <div class=\"wpc-stat-value\">{available_downloads}</div>\
               <div class=\"wpc-stat-label\">Available Downloads</div>\
             </a>\
           </div>\
         </div>",
        orders.len(),
        name = esc(&display_name),
    );

    if !orders.is_empty() {
        out.push_str(
            "<div class=\"wpc-card\" style=\"margin-top:20px\">\
               <div class=\"wpc-account-section-head\">\
                 <h2>Recent orders</h2>\
                 <a class=\"wpc-btn-sm\" href=\"/my-account/?tab=orders\">View all</a>\
               </div>\
               <div class=\"wpc-table-wrap\">\
                 <table class=\"woocommerce-orders-table shop_table my_account_orders wpc-table\"><thead><tr>\
                   <th>Order</th><th>Date</th><th>Status</th><th>Total</th><th style=\"text-align:right\">Actions</th>\
                 </tr></thead><tbody>",
        );
        for o in orders.iter().take(5) {
            let _ = write!(
                out,
                "<tr><td><a href=\"/my-account/view-order/{}/\" class=\"wpc-inline-link\"><strong>{}</strong></a></td>\
                 <td>{}</td>\
                 <td><span class=\"wpc-status st-{}\">{}</span></td>\
                 <td class=\"wpc-num\"><strong>{}</strong></td>\
                 <td style=\"text-align:right\"><a class=\"wpc-btn-sm\" href=\"/my-account/view-order/{}/\">View</a></td></tr>",
                o.id,
                esc(&o.order_number),
                esc(&o.created_at),
                esc(&o.status),
                esc(&format_status_label(&o.status)),
                esc(&settings.format_price(o.total_cents)),
                o.id,
            );
        }
        out.push_str("</tbody></table></div></div>");
    }

    out
}

fn render_orders_tab<C: PluginHost>(
    cx: &mut C,
    uid: u64,
    user_email: Option<&str>,
    settings: &CommerceSettings,
) -> String {
    let orders = load_customer_orders(cx, uid, user_email);
    let mut out = String::from("<div class=\"wpc-card\"><h2>Orders</h2>");
    if orders.is_empty() {
        out.push_str(
            "<div class=\"woocommerce-info wpc-alert info\" style=\"margin-bottom:0\">\
               No order has been made yet. <a class=\"wpc-inline-link\" href=\"/shop/\">Browse products</a>\
             </div>",
        );
    } else {
        out.push_str(
            "<div class=\"wpc-table-wrap\">\
               <table class=\"woocommerce-orders-table shop_table my_account_orders wpc-table\"><thead><tr>\
                 <th>Order</th><th>Date</th><th>Status</th><th>Items</th><th>Total</th><th style=\"text-align:right\">Actions</th>\
               </tr></thead><tbody>",
        );
        for o in &orders {
            let item_count: i32 = o.items.iter().map(|i| i.quantity).sum();
            let _ = write!(
                out,
                "<tr><td><a href=\"/my-account/view-order/{}/\" class=\"wpc-inline-link\"><strong>{}</strong></a></td>\
                 <td>{}</td>\
                 <td><span class=\"wpc-status st-{}\">{}</span></td>\
                 <td class=\"wpc-num\">{}</td>\
                 <td class=\"wpc-num\"><strong>{}</strong></td>\
                 <td style=\"text-align:right\"><a class=\"wpc-btn-sm\" href=\"/my-account/view-order/{}/\">View</a></td></tr>",
                o.id,
                esc(&o.order_number),
                esc(&o.created_at),
                esc(&o.status),
                esc(&format_status_label(&o.status)),
                item_count,
                esc(&settings.format_price(o.total_cents)),
                o.id,
            );
        }
        out.push_str("</tbody></table></div>");
    }
    out.push_str("</div>");
    out
}

fn render_single_order_view<C: PluginHost>(
    cx: &mut C,
    uid: u64,
    _user: Option<&HostUserInfo>,
    order_id: i64,
    settings: &CommerceSettings,
    nonce: &str,
) -> String {
    let order = get_order(cx, order_id)
        .ok()
        .flatten()
        .filter(|o| (uid > 0 && o.customer_id == uid) || can_manage_commerce(cx));

    let Some(order) = order else {
        return "<div class=\"wpc-empty\">\
                  <h2>Order Not Found</h2>\
                  <p class=\"wpc-muted\">We couldn't find that order on your account.</p>\
                  <p style=\"margin-top:16px\"><a class=\"wpc-btn wpc-btn-secondary\" href=\"/my-account/?tab=orders\">&larr; Back to Orders</a></p>\
                </div>"
            .into();
    };

    let mut out = String::from(
        "<p style=\"margin:0 0 14px\"><a href=\"/my-account/?tab=orders\" class=\"wpc-inline-link\">&larr; Back to Orders</a></p>",
    );

    let _ = write!(
        out,
        "<p class=\"wpc-order-intro\">Order <mark class=\"order-number\">{}</mark> was placed on <mark class=\"order-date\">{}</mark> and is currently <span class=\"wpc-status st-{}\">{}</span>.</p>\
         <ul class=\"woocommerce-order-overview order_details\">\
           <li><span>Order number:</span><strong>{}</strong></li>\
           <li><span>Date:</span><strong>{}</strong></li>\
           <li><span>Total:</span><strong class=\"wpc-num\">{}</strong></li>\
           <li><span>Payment method:</span><strong>{}</strong></li>\
         </ul>",
        esc(&order.order_number),
        esc(&order.created_at),
        esc(&order.status),
        esc(&format_status_label(&order.status)),
        esc(&order.order_number),
        esc(&order.created_at),
        esc(&settings.format_price(order.total_cents)),
        esc(&order.payment_method_title),
    );

    if let Some(gw) = find_gateway(settings, &order.payment_method)
        && !gw.instructions.is_empty()
        && matches!(order.status.as_str(), "on-hold" | "pending")
    {
        let _ = write!(
            out,
            "<div class=\"woocommerce-info wpc-alert info\"><strong>Payment instructions:</strong> {}</div>",
            esc(&gw.instructions)
        );
    }

    // Download links table for this order
    let downloads = list_downloads_for_order(cx, order.id).unwrap_or_default();
    if !downloads.is_empty() {
        let site_url = cx.host_site_url();
        let now = cx.host_unix_time();
        out.push_str(
            "<div class=\"wpc-card\" style=\"margin-bottom:20px\">\
               <h2>Downloads</h2>\
               <div class=\"wpc-table-wrap\">\
                 <table class=\"shop_table wpc-table\"><thead><tr>\
                   <th>Product</th><th>Downloads remaining</th><th>Expires</th><th style=\"text-align:right\">Download</th>\
                 </tr></thead><tbody>",
        );
        for dl in &downloads {
            let rem = if dl.downloads_remaining < 0 {
                "&infin;".to_string()
            } else {
                dl.downloads_remaining.to_string()
            };
            let exp = if dl.expires_at <= 0 {
                "Never".to_string()
            } else {
                esc(&format_unix(dl.expires_at))
            };
            let btn = if dl.is_expired(now) {
                "<span class=\"wpc-muted\">Expired</span>".to_string()
            } else if !dl.has_downloads_left() {
                "<span class=\"wpc-muted\">Limit reached</span>".to_string()
            } else {
                format!(
                    "<a class=\"wpc-btn wpc-btn-compact\" href=\"{}\">Download</a>",
                    esc(&dl.download_url(&site_url))
                )
            };
            let _ = write!(
                out,
                "<tr><td><strong>{}</strong></td><td>{rem}</td><td>{exp}</td><td style=\"text-align:right\">{btn}</td></tr>",
                esc(&dl.file_name),
            );
        }
        out.push_str("</tbody></table></div></div>");
    }

    // Line items card
    out.push_str(
        "<div class=\"wpc-card\">\
           <h2>Order details</h2>\
           <div class=\"wpc-table-wrap\">\
             <table class=\"shop_table order_details wpc-table\"><thead><tr>\
               <th>Product</th><th>SKU</th><th>Qty</th><th>Unit price</th><th style=\"text-align:right\">Total</th>\
             </tr></thead><tbody>",
    );
    for item in &order.items {
        let sku_label = if item.sku.trim().is_empty() {
            "—"
        } else {
            item.sku.trim()
        };
        let _ = write!(
            out,
            "<tr><td><strong>{}</strong></td><td class=\"wpc-muted\">{}</td><td>{}</td><td>{}</td><td style=\"text-align:right\">{}</td></tr>",
            esc(&item.name),
            esc(sku_label),
            item.quantity,
            esc(&settings.format_price(item.unit_price_cents)),
            esc(&settings.format_price(item.total_cents)),
        );
    }
    out.push_str("</tbody></table></div>");

    // Totals summary
    let _ = write!(
        out,
        "<div class=\"wpc-summary-totals\">\
           <div class=\"wpc-row\"><span>Subtotal</span><span>{}</span></div>",
        esc(&settings.format_price(order.subtotal_cents))
    );
    if order.discount_total_cents > 0 {
        let _ = write!(
            out,
            "<div class=\"wpc-row\"><span>Discount</span><span class=\"wpc-discount-amt\">&minus;{}</span></div>",
            esc(&settings.format_price(order.discount_total_cents))
        );
    }
    let ship_label = if order.shipping_method_title.is_empty() {
        "Shipping".to_string()
    } else {
        format!("Shipping ({})", order.shipping_method_title)
    };
    let _ = write!(
        out,
        "<div class=\"wpc-row\"><span>{}</span><span>{}</span></div>\
         <div class=\"wpc-row\"><span>Tax</span><span>{}</span></div>\
         <div class=\"wpc-row total\"><span>Total</span><strong>{}</strong></div>",
        esc(&ship_label),
        esc(&settings.format_price(order.shipping_total_cents)),
        esc(&settings.format_price(order.tax_total_cents)),
        esc(&settings.format_price(order.total_cents)),
    );
    if order.refunded_total_cents > 0 {
        let _ = write!(
            out,
            "<div class=\"wpc-row\"><span>Refunded</span><span>&minus;{}</span></div>",
            esc(&settings.format_price(order.refunded_total_cents))
        );
    }
    out.push_str("</div>");

    // Billing & Shipping Addresses
    out.push_str("<div class=\"wpc-grid-2\" style=\"margin-top:24px\">");
    out.push_str("<div class=\"wpc-addr-box\"><h3>Billing address</h3>");
    out.push_str(&render_address_html(&order.billing));
    out.push_str("</div><div class=\"wpc-addr-box\"><h3>Shipping address</h3>");
    if order.shipping.is_empty() {
        out.push_str(&render_address_html(&order.billing));
    } else {
        out.push_str(&render_address_html(&order.shipping));
    }
    out.push_str("</div></div>");

    // Order Notes (customer-provided note + customer-visible order notes)
    let notes: Vec<_> = list_order_notes(cx, order.id)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| n.is_customer_note)
        .collect();
    if !order.customer_note.trim().is_empty() || !notes.is_empty() {
        out.push_str(
            "<div class=\"wpc-notes-section\"><h3>Order notes</h3><ul class=\"wpc-notes-list\">",
        );
        if !order.customer_note.trim().is_empty() {
            let _ = write!(
                out,
                "<li><div class=\"wpc-muted\">Customer note</div><p>{}</p></li>",
                esc(&order.customer_note)
            );
        }
        for note in &notes {
            let _ = write!(
                out,
                "<li><div class=\"wpc-muted\">{} &middot; {}</div><p>{}</p></li>",
                esc(&note.author),
                esc(&note.created_at),
                esc(&note.note)
            );
        }
        out.push_str("</ul></div>");
    }

    // Order again button (templates/order/order-again.php) for completed orders
    if order.status.eq_ignore_ascii_case("completed") {
        let _ = write!(
            out,
            "<div class=\"order-again wpc-order-again\">\
               <form method=\"post\" action=\"/my-account/view-order/{}/\" class=\"wpc-order-again-form\">\
                 <input type=\"hidden\" name=\"wpc_account_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"action\" value=\"order_again\">\
                 <input type=\"hidden\" name=\"order_id\" value=\"{}\">\
                 <button type=\"submit\" class=\"button wpc-btn\">Order again</button>\
               </form>\
             </div>",
            order.id,
            esc(nonce),
            order.id,
        );
    }

    out.push_str("</div>");
    out
}

fn render_downloads_tab<C: PluginHost>(cx: &mut C, uid: u64, user_email: Option<&str>) -> String {
    let dls = list_downloads_for_customer(cx, uid, user_email).unwrap_or_default();
    let mut out = String::from("<div class=\"wpc-card\"><h2>Downloads</h2>");
    if dls.is_empty() {
        out.push_str(
            "<div class=\"woocommerce-info wpc-alert info\" style=\"margin-bottom:0\">\
               No downloads available yet. <a class=\"wpc-inline-link\" href=\"/shop/\">Browse products</a>\
             </div>",
        );
    } else {
        let site_url = cx.host_site_url();
        let now = cx.host_unix_time();
        out.push_str(
            "<div class=\"wpc-table-wrap\">\
               <table class=\"woocommerce-table shop_table wpc-table\"><thead><tr>\
                 <th>Product</th><th>Order</th><th>Downloads remaining</th><th>Expires</th><th style=\"text-align:right\">Download</th>\
               </tr></thead><tbody>",
        );
        for dl in &dls {
            let rem = if dl.downloads_remaining < 0 {
                "&infin;".to_string()
            } else {
                dl.downloads_remaining.to_string()
            };
            let exp = if dl.expires_at <= 0 {
                "Never".to_string()
            } else {
                esc(&format_unix(dl.expires_at))
            };
            let action_cell = if dl.is_expired(now) {
                "<span class=\"wpc-muted\">Expired</span>".to_string()
            } else if !dl.has_downloads_left() {
                "<span class=\"wpc-muted\">Limit reached</span>".to_string()
            } else {
                format!(
                    "<a class=\"woocommerce-MyAccount-downloads-file wpc-btn wpc-btn-compact\" href=\"{}\">\
                       <svg width=\"13\" height=\"13\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4\"/><polyline points=\"7 10 12 15 17 10\"/><line x1=\"12\" y1=\"15\" x2=\"12\" y2=\"3\"/></svg>\
                       <span>Download</span>\
                     </a>",
                    esc(&dl.download_url(&site_url))
                )
            };
            let _ = write!(
                out,
                "<tr><td><strong>{}</strong></td>\
                 <td><a href=\"/my-account/view-order/{}/\" class=\"wpc-inline-link\">#{}</a></td>\
                 <td>{rem}</td><td>{exp}</td><td style=\"text-align:right\">{action_cell}</td></tr>",
                esc(&dl.file_name),
                dl.order_id,
                dl.order_id,
            );
        }
        out.push_str("</tbody></table></div>");
    }
    out.push_str("</div>");
    out
}

fn render_addresses_tab(
    profile: Option<&CustomerProfile>,
    user: Option<&HostUserInfo>,
    settings: &CommerceSettings,
    nonce: &str,
) -> String {
    let default_addr = Address::default();
    let b = profile.map(|p| &p.billing).unwrap_or(&default_addr);
    let s = profile.map(|p| &p.shipping).unwrap_or(&default_addr);

    let billing_email = if !b.email.is_empty() {
        b.email.as_str()
    } else if let Some(p) = profile
        && !p.email.is_empty()
    {
        p.email.as_str()
    } else {
        user.map(|u| u.email.as_str()).unwrap_or("")
    };
    let billing_country = if !b.country.is_empty() {
        b.country.as_str()
    } else {
        settings.store_country.as_str()
    };
    let shipping_country = if !s.country.is_empty() {
        s.country.as_str()
    } else {
        billing_country
    };

    let b_country_opts = render_country_options(billing_country);
    let s_country_opts = render_country_options(shipping_country);

    format!(
        "<p class=\"wpc-muted\" style=\"margin:0 0 18px\">The following addresses will be used on the checkout page by default.</p>\
         <form method=\"post\" action=\"/my-account/?tab=addresses\">\
           <input type=\"hidden\" name=\"wpc_account_nonce\" value=\"{nonce}\">\
           <input type=\"hidden\" name=\"wpc_action\" value=\"save_addresses\">\
           <div class=\"wpc-grid-2\">\
             <div class=\"wpc-card\">\
               <h2>Billing address</h2>\
               <div class=\"wpc-grid-2\">\
                 <label class=\"wpc-field\"><span>First name</span><input type=\"text\" name=\"billing_first_name\" value=\"{b_first}\"></label>\
                 <label class=\"wpc-field\"><span>Last name</span><input type=\"text\" name=\"billing_last_name\" value=\"{b_last}\"></label>\
               </div>\
               <label class=\"wpc-field\"><span>Company name <span class=\"optional\">(optional)</span></span><input type=\"text\" name=\"billing_company\" value=\"{b_company}\"></label>\
               <label class=\"wpc-field\"><span>Country / Region</span><select name=\"billing_country\">{b_country_opts}</select></label>\
               <label class=\"wpc-field\"><span>Street address</span><input type=\"text\" name=\"billing_address_1\" value=\"{b_addr1}\"></label>\
               <label class=\"wpc-field\"><span>Apartment, suite, etc.</span><input type=\"text\" name=\"billing_address_2\" value=\"{b_addr2}\"></label>\
               <div class=\"wpc-grid-3\">\
                 <label class=\"wpc-field\"><span>Town / City</span><input type=\"text\" name=\"billing_city\" value=\"{b_city}\"></label>\
                 <label class=\"wpc-field\"><span>State / County</span><input type=\"text\" name=\"billing_state\" value=\"{b_state}\"></label>\
                 <label class=\"wpc-field\"><span>Postcode / ZIP</span><input type=\"text\" name=\"billing_postcode\" value=\"{b_post}\"></label>\
               </div>\
               <label class=\"wpc-field\"><span>Phone</span><input type=\"tel\" name=\"billing_phone\" value=\"{b_phone}\"></label>\
               <label class=\"wpc-field\"><span>Email address *</span><input type=\"email\" name=\"billing_email\" value=\"{b_email}\" required></label>\
             </div>\
             <div class=\"wpc-card\">\
               <h2>Shipping address</h2>\
               <div class=\"wpc-grid-2\">\
                 <label class=\"wpc-field\"><span>First name</span><input type=\"text\" name=\"shipping_first_name\" value=\"{s_first}\"></label>\
                 <label class=\"wpc-field\"><span>Last name</span><input type=\"text\" name=\"shipping_last_name\" value=\"{s_last}\"></label>\
               </div>\
               <label class=\"wpc-field\"><span>Company name <span class=\"optional\">(optional)</span></span><input type=\"text\" name=\"shipping_company\" value=\"{s_company}\"></label>\
               <label class=\"wpc-field\"><span>Country / Region</span><select name=\"shipping_country\">{s_country_opts}</select></label>\
               <label class=\"wpc-field\"><span>Street address</span><input type=\"text\" name=\"shipping_address_1\" value=\"{s_addr1}\"></label>\
               <label class=\"wpc-field\"><span>Apartment, suite, etc.</span><input type=\"text\" name=\"shipping_address_2\" value=\"{s_addr2}\"></label>\
               <div class=\"wpc-grid-3\">\
                 <label class=\"wpc-field\"><span>Town / City</span><input type=\"text\" name=\"shipping_city\" value=\"{s_city}\"></label>\
                 <label class=\"wpc-field\"><span>State / County</span><input type=\"text\" name=\"shipping_state\" value=\"{s_state}\"></label>\
                 <label class=\"wpc-field\"><span>Postcode / ZIP</span><input type=\"text\" name=\"shipping_postcode\" value=\"{s_post}\"></label>\
               </div>\
               <label class=\"wpc-field\"><span>Phone</span><input type=\"tel\" name=\"shipping_phone\" value=\"{s_phone}\"></label>\
             </div>\
           </div>\
           <p style=\"margin-top:20px\"><button type=\"submit\" class=\"wpc-btn wpc-btn-lg\">Save addresses</button></p>\
         </form>",
        nonce = esc(nonce),
        b_first = esc(&b.first_name),
        b_last = esc(&b.last_name),
        b_company = esc(&b.company),
        b_addr1 = esc(&b.address_1),
        b_addr2 = esc(&b.address_2),
        b_city = esc(&b.city),
        b_state = esc(&b.state),
        b_post = esc(&b.postcode),
        b_phone = esc(&b.phone),
        b_email = esc(billing_email),
        s_first = esc(&s.first_name),
        s_last = esc(&s.last_name),
        s_company = esc(&s.company),
        s_addr1 = esc(&s.address_1),
        s_addr2 = esc(&s.address_2),
        s_city = esc(&s.city),
        s_state = esc(&s.state),
        s_post = esc(&s.postcode),
        s_phone = esc(&s.phone),
    )
}

fn render_payment_methods_tab(profile: Option<&CustomerProfile>, nonce: &str) -> String {
    let mut out = String::from("<div class=\"wpc-card\"><h2>Payment methods</h2>");
    let pm_id = profile
        .map(|p| p.stripe_payment_method_id.trim())
        .filter(|s| !s.is_empty());

    if let Some(pm) = pm_id {
        let masked = mask_payment_method_id(pm);
        let customer_line = profile
            .map(|p| p.stripe_customer_id.trim())
            .filter(|s| !s.is_empty())
            .map(|cid| {
                format!(
                    "<div class=\"wpc-muted\">Stripe Customer: <code>{}</code></div>",
                    esc(cid)
                )
            })
            .unwrap_or_default();

        let _ = write!(
            out,
            "<p class=\"wpc-muted\">Your saved Stripe payment method is used for faster returning checkout.</p>\
             <div class=\"wpc-pm-card\">\
               <div>\
                 <strong>Saved Stripe Card</strong>\
                 <div class=\"wpc-muted\">Payment Method: <code>{}</code></div>\
                 {customer_line}\
               </div>\
               <form method=\"post\" action=\"/my-account/?tab=payment-methods\">\
                 <input type=\"hidden\" name=\"wpc_account_nonce\" value=\"{}\">\
                 <input type=\"hidden\" name=\"wpc_action\" value=\"remove_payment_method\">\
                 <button type=\"submit\" class=\"wpc-btn wpc-btn-secondary\">Remove Saved Payment Method</button>\
               </form>\
             </div>",
            esc(&masked),
            esc(nonce),
        );
    } else {
        out.push_str(
            "<div class=\"woocommerce-info wpc-alert info\" style=\"margin-bottom:0\">\
               No saved payment methods found. Payment methods saved during Stripe checkout will appear here.\
             </div>",
        );
    }

    out.push_str("</div>");
    out
}

fn render_account_details_tab(
    profile: Option<&CustomerProfile>,
    user: Option<&HostUserInfo>,
    nonce: &str,
) -> String {
    let (fallback_first, fallback_last) = user
        .map(|u| split_display_name(&u.display_name))
        .unwrap_or_default();

    let first_name = profile
        .map(|p| p.first_name.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback_first.as_str());
    let last_name = profile
        .map(|p| p.last_name.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback_last.as_str());
    let email = profile
        .map(|p| p.email.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| user.map(|u| u.email.as_str()))
        .unwrap_or("");

    format!(
        "<div class=\"wpc-card\">\
           <h2>Account details</h2>\
           <form method=\"post\" action=\"/my-account/?tab=account\">\
             <input type=\"hidden\" name=\"wpc_account_nonce\" value=\"{nonce}\">\
             <input type=\"hidden\" name=\"wpc_action\" value=\"save_account\">\
             <div class=\"wpc-grid-2\">\
               <label class=\"wpc-field\"><span>First name</span><input type=\"text\" name=\"first_name\" value=\"{first}\" autocomplete=\"given-name\"></label>\
               <label class=\"wpc-field\"><span>Last name</span><input type=\"text\" name=\"last_name\" value=\"{last}\" autocomplete=\"family-name\"></label>\
             </div>\
             <label class=\"wpc-field\"><span>Email address <abbr class=\"required\" title=\"required\">*</abbr></span><input type=\"email\" name=\"email\" value=\"{email}\" autocomplete=\"email\" required></label>\
             <fieldset class=\"wpc-password-fieldset\">\
               <legend>Password change</legend>\
               <p class=\"wpc-muted\" style=\"margin:0 0 14px\">Enter your current password to change your email or password. New passwords must be at least 8 characters.</p>\
               <label class=\"wpc-field\"><span>Current password</span><input type=\"password\" name=\"password_current\" autocomplete=\"current-password\"></label>\
               <div class=\"wpc-grid-2\">\
                 <label class=\"wpc-field\"><span>New password</span><input type=\"password\" name=\"new_password\" autocomplete=\"new-password\" minlength=\"8\"></label>\
                 <label class=\"wpc-field\"><span>Confirm new password</span><input type=\"password\" name=\"confirm_password\" autocomplete=\"new-password\" minlength=\"8\"></label>\
               </div>\
             </fieldset>\
             <p style=\"margin-top:20px;margin-bottom:0\"><button type=\"submit\" class=\"wpc-btn wpc-btn-lg\">Save changes</button></p>\
           </form>\
         </div>",
        nonce = esc(nonce),
        first = esc(first_name),
        last = esc(last_name),
        email = esc(email),
    )
}

// --- Data & Formatting Helpers ---

fn load_customer_profile<C: PluginHost>(
    cx: &mut C,
    uid: u64,
    _email: Option<&str>,
) -> Option<CustomerProfile> {
    if uid > 0 {
        let p = cx.host_table_prefix();
        if let Ok(rows) = cx.host_db_query(&format!(
            "SELECT id FROM {p}wc_customer_profiles WHERE user_id = {uid} ORDER BY id DESC LIMIT 1"
        )) && let Some(id) = rows.first().and_then(|r| row_i64(r, "id"))
            && let Ok(Some(profile)) = get_customer(cx, id)
        {
            return Some(profile);
        }
    }
    None
}

fn load_customer_orders<C: PluginHost>(
    cx: &mut C,
    uid: u64,
    _user_email: Option<&str>,
) -> Vec<Order> {
    if uid == 0 {
        return Vec::new();
    }
    list_orders(
        cx,
        &OrderFilter {
            customer_id: Some(uid),
            per_page: 50,
            ..Default::default()
        },
    )
    .map(|p| p.orders)
    .unwrap_or_default()
}

fn render_address_html(addr: &Address) -> String {
    if addr.is_empty() {
        return "<p class=\"wpc-muted\">Not provided.</p>".into();
    }
    let mut lines: Vec<String> = Vec::new();
    let full = addr.full_name();
    if !full.is_empty() {
        lines.push(format!("<strong>{}</strong>", esc(&full)));
    }
    if !addr.company.trim().is_empty() {
        lines.push(esc(addr.company.trim()));
    }
    if !addr.address_1.trim().is_empty() {
        lines.push(esc(addr.address_1.trim()));
    }
    if !addr.address_2.trim().is_empty() {
        lines.push(esc(addr.address_2.trim()));
    }
    let city_state_zip = [addr.city.trim(), addr.state.trim(), addr.postcode.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if !city_state_zip.is_empty() {
        lines.push(esc(&city_state_zip));
    }
    if !addr.country.trim().is_empty() {
        lines.push(esc(addr.country.trim()));
    }
    if !addr.email.trim().is_empty() {
        lines.push(esc(addr.email.trim()));
    }
    if !addr.phone.trim().is_empty() {
        lines.push(esc(addr.phone.trim()));
    }
    format!(
        "<address class=\"wpc-address\">{}</address>",
        lines.join("<br>")
    )
}

fn resolve_display_name(
    uid: u64,
    user: Option<&HostUserInfo>,
    profile: Option<&CustomerProfile>,
) -> String {
    if let Some(p) = profile {
        let full = format!("{} {}", p.first_name.trim(), p.last_name.trim())
            .trim()
            .to_owned();
        if !full.is_empty() {
            return full;
        }
    }
    if let Some(u) = user {
        if !u.display_name.trim().is_empty() {
            return u.display_name.trim().to_owned();
        }
        if !u.login.trim().is_empty() {
            return u.login.trim().to_owned();
        }
    }
    format!("Customer #{uid}")
}

fn split_display_name(display_name: &str) -> (String, String) {
    let trimmed = display_name.trim();
    if trimmed.is_empty() {
        return (String::new(), String::new());
    }
    match trimmed.split_once(char::is_whitespace) {
        Some((first, rest)) => (first.trim().to_owned(), rest.trim().to_owned()),
        None => (trimmed.to_owned(), String::new()),
    }
}

fn mask_payment_method_id(pm_id: &str) -> String {
    let trimmed = pm_id.trim();
    let char_count = trimmed.chars().count();
    if char_count <= 8 {
        return trimmed.to_owned();
    }
    let suffix: String = trimmed.chars().skip(char_count.saturating_sub(4)).collect();
    if trimmed.starts_with("pm_") {
        format!("pm_••••{suffix}")
    } else {
        format!("••••{suffix}")
    }
}

fn post_trimmed(req: &PluginFrontendRequest, key: &str) -> String {
    req.post_str(key)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

fn resolve_lost_password_target<C: PluginHost>(
    cx: &mut C,
    login_or_email: &str,
) -> Option<(String, String)> {
    let needle = login_or_email.trim();
    if needle.is_empty() {
        return None;
    }
    for u in cx.host_list_users(500) {
        if u.login.eq_ignore_ascii_case(needle) || u.email.eq_ignore_ascii_case(needle) {
            let email = u.email.trim().to_owned();
            if !email.is_empty() {
                let username = if u.login.trim().is_empty() {
                    email.clone()
                } else {
                    u.login.trim().to_owned()
                };
                return Some((email, username));
            }
        }
    }
    if let Ok(Some(profile)) = get_customer_by_email(cx, needle)
        && profile.user_id > 0
        && let Some(u) = cx.host_user_info(profile.user_id)
        && !u.email.trim().is_empty()
    {
        let email = u.email.trim().to_owned();
        let username = if u.login.trim().is_empty() {
            email.clone()
        } else {
            u.login.trim().to_owned()
        };
        return Some((email, username));
    }
    let p = cx.host_table_prefix();
    let lower = needle.to_ascii_lowercase();
    if let Ok(rows) = cx.host_db_query(&format!(
        "SELECT id FROM {p}wc_customer_profiles WHERE LOWER(username) = {} LIMIT 1",
        sql_str(cx, &lower)
    )) && let Some(id) = rows.first().and_then(|r| row_i64(r, "id"))
        && let Ok(Some(profile)) = get_customer(cx, id)
        && profile.user_id > 0
        && let Some(u) = cx.host_user_info(profile.user_id)
        && !u.email.trim().is_empty()
    {
        let email = u.email.trim().to_owned();
        let username = if u.login.trim().is_empty() {
            email.clone()
        } else {
            u.login.trim().to_owned()
        };
        return Some((email, username));
    }
    None
}

fn encode_query_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

const MY_ACCOUNT_CSS: &str = r#"
.wpc-account-guest{max-width:500px;margin:28px auto;text-align:center;padding:38px 28px}
.wpc-account-guest-actions{display:flex;gap:12px;justify-content:center;flex-wrap:wrap;margin-top:22px}
.woocommerce-MyAccount-layout,.wpc-account-layout{display:grid;grid-template-columns:236px 1fr;gap:36px;align-items:start}
.woocommerce-MyAccount-navigation,.wpc-account-nav{background:var(--wpc-card,#fff);border:1px solid var(--wpc-line,#e5e5e5);border-radius:6px;overflow:hidden}
.wpc-account-nav ul{list-style:none;margin:0;padding:6px 0}
.wpc-account-nav li{margin:0;border-bottom:1px solid #f2f2f2}
.wpc-account-nav li:last-child{border-bottom:none}
.wpc-account-nav a{display:flex;align-items:center;justify-content:space-between;padding:11px 16px;font-size:.9rem;font-weight:500;color:var(--wpc-ink-soft,#3c434a);text-decoration:none;border-left:2.5px solid transparent;transition:background .15s,color .15s,border-color .15s}
.wpc-nav-item-inner{display:inline-flex;align-items:center;gap:10px}
.wpc-nav-icon{display:inline-flex;align-items:center;color:var(--wpc-muted,#646970);flex-shrink:0}
.wpc-account-nav a:hover{background:#fafafa;color:var(--wpc-ink,#111)}
.wpc-account-nav a:hover .wpc-nav-icon{color:var(--wpc-ink,#111)}
.wpc-account-nav a.active{background:#f7f7f7;color:var(--wpc-ink,#111);border-left-color:var(--wpc-ink,#111);font-weight:600}
.wpc-account-nav a.active .wpc-nav-icon{color:var(--wpc-ink,#111)}
.wpc-account-logout{margin-top:4px;border-top:1px solid var(--wpc-line,#e5e5e5)!important}
.wpc-account-logout a{color:#9b1c1c}
.wpc-account-logout a .wpc-nav-icon{color:#9b1c1c}
.wpc-account-logout a:hover{background:#fef4f4;color:#7f1d1d}
.wpc-account-content{min-width:0}
.wpc-account-greeting{margin:0 0 10px;font-size:1.02rem;color:var(--wpc-ink,#111)}
.wpc-inline-link{color:var(--wpc-ink,#111)!important;text-decoration:underline!important;text-underline-offset:2px;font-weight:500}
.wpc-inline-link:hover{opacity:.75}
.wpc-account-section-head{display:flex;justify-content:space-between;align-items:center;margin-bottom:16px}
.wpc-account-section-head h2{margin:0}
.wpc-stat-grid{display:grid;grid-template-columns:repeat(3,1fr);gap:14px;margin-top:20px}
.wpc-stat-card{display:block;padding:18px 20px;border:1px solid var(--wpc-line,#e5e5e5);border-radius:6px;background:var(--wpc-surface,#f9f9f8);text-decoration:none;color:inherit;transition:border-color .15s,background .15s}
.wpc-stat-card:hover{border-color:var(--wpc-ink,#111);background:#fff}
.wpc-stat-value{font-size:1.7rem;font-weight:700;line-height:1.2;color:var(--wpc-ink,#111);font-variant-numeric:tabular-nums}
.wpc-stat-label{font-size:.82rem;color:var(--wpc-muted,#646970);margin-top:4px}
.wpc-order-intro{margin:0 0 18px;font-size:.94rem;color:var(--wpc-ink-soft,#3c434a);line-height:1.6}
.wpc-order-intro mark{background:#f4f4f5;color:var(--wpc-ink,#111);padding:2px 6px;border-radius:4px;font-weight:600}
.wpc-addr-box{padding:18px 20px;border:1px solid var(--wpc-line,#e5e5e5);border-radius:6px;background:var(--wpc-surface,#f9f9f8)}
.wpc-addr-box h3{margin:0 0 10px;font-size:.96rem;font-weight:600;color:var(--wpc-ink,#111)}
.wpc-notes-section{margin-top:24px;padding-top:18px;border-top:1px solid var(--wpc-line,#e5e5e5)}
.wpc-notes-list{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:10px}
.wpc-notes-list li{padding:12px 16px;border:1px solid var(--wpc-line,#e5e5e5);border-radius:6px;background:var(--wpc-surface,#f9f9f8)}
.wpc-notes-list p{margin:4px 0 0}
.wpc-pm-card{display:flex;justify-content:space-between;align-items:center;gap:16px;flex-wrap:wrap;padding:18px 20px;border:1px solid var(--wpc-line,#e5e5e5);border-radius:6px;background:var(--wpc-surface,#f9f9f8);margin-top:14px}
.wpc-password-fieldset{border:1px solid var(--wpc-line,#e5e5e5);border-radius:6px;padding:18px 20px;margin:20px 0 0;background:var(--wpc-surface,#f9f9f8)}
.wpc-password-fieldset legend{font-weight:600;font-size:.93rem;padding:0 8px;color:var(--wpc-ink,#111)}
.wpc-order-again{margin:24px 0 0}
.wpc-order-again-form{margin:0}
.wpc-lost-password-card{max-width:520px;margin:24px auto}
@media(max-width:860px){.woocommerce-MyAccount-layout,.wpc-account-layout,.wpc-stat-grid{grid-template-columns:1fr}}
"#;
