//! WooCommerce-compatible roles (`shop_manager`, `customer`) and capability checks.

use wprs_sdk::PluginHost;

/// Capability granting access to WPRS Commerce store administration.
pub const CAP_MANAGE_WOOCOMMERCE: &str = "manage_woocommerce";

/// WooCommerce-compatible Shop Manager role slug.
pub const ROLE_SHOP_MANAGER: &str = "shop_manager";

/// WooCommerce-compatible Customer role slug.
pub const ROLE_CUSTOMER: &str = "customer";

/// Default capability set assigned to the `shop_manager` role.
pub const SHOP_MANAGER_CAPS: &[&str] = &[
    "read",
    CAP_MANAGE_WOOCOMMERCE,
    "edit_posts",
    "upload_files",
    "view_woocommerce_reports",
    "edit_shop_orders",
    "edit_products",
];

/// Default capability set assigned to the `customer` role.
pub const CUSTOMER_CAPS: &[&str] = &["read"];

/// Ensure the `shop_manager` and `customer` WordPress roles exist with their capabilities,
/// and grant commerce management capabilities to `administrator`.
pub fn ensure_commerce_roles<C: PluginHost>(cx: &mut C) {
    let _ = cx.host_ensure_role(ROLE_SHOP_MANAGER, "Shop manager", SHOP_MANAGER_CAPS);
    let _ = cx.host_ensure_role(ROLE_CUSTOMER, "Customer", CUSTOMER_CAPS);
    let _ = cx.host_ensure_role(
        "administrator",
        "Administrator",
        &[
            CAP_MANAGE_WOOCOMMERCE,
            "view_woocommerce_reports",
            "edit_shop_orders",
            "edit_products",
        ],
    );
}

/// Returns `true` if the current user can administer the WPRS Commerce store.
pub fn can_manage_commerce<C: PluginHost>(cx: &mut C) -> bool {
    cx.host_current_user_can("manage_options") || cx.host_current_user_can(CAP_MANAGE_WOOCOMMERCE)
}

fn php_val_truthy(v: &wprs_php::Value) -> bool {
    match v {
        wprs_php::Value::Bool(b) => *b,
        wprs_php::Value::Int(i) => *i != 0,
        wprs_php::Value::String(b) => matches!(
            String::from_utf8_lossy(b)
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "1" | "true" | "yes"
        ),
        _ => false,
    }
}

fn extract_granted_caps_from_php(val: &wprs_php::Value) -> Vec<String> {
    match val {
        wprs_php::Value::Array(arr) => arr
            .iter()
            .filter_map(|(k, v)| {
                if !php_val_truthy(v) {
                    return None;
                }
                match k {
                    wprs_php::Key::String(b) => Some(String::from_utf8_lossy(b).into_owned()),
                    wprs_php::Key::Int(_) => None,
                }
            })
            .collect(),
        wprs_php::Value::String(bytes) => {
            let trimmed = String::from_utf8_lossy(bytes);
            if let Ok(serde_json::Value::Object(obj)) =
                serde_json::from_str::<serde_json::Value>(trimmed.trim())
            {
                return obj
                    .into_iter()
                    .filter_map(|(k, v)| {
                        let enabled = v.as_bool() == Some(true) || v.as_i64() == Some(1);
                        enabled.then_some(k)
                    })
                    .collect();
            }
            if let Ok(parsed) = wprs_php::storage::php_unserialize(bytes) {
                return extract_granted_caps_from_php(&parsed);
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

/// Verify that a specific WordPress user (`user_id`) still exists and holds
/// `manage_woocommerce` or `manage_options` (directly or via an assigned role).
pub fn user_can_manage_commerce<C: PluginHost>(cx: &mut C, user_id: u64) -> bool {
    if user_id == 0 {
        return false;
    }
    if cx.host_user_info(user_id).is_none() {
        return false;
    }

    let p = cx.host_table_prefix();
    let cap_key = format!("{p}capabilities");
    let mut granted = extract_granted_caps_from_php(&cx.host_get_metadata(
        "user",
        user_id as i64,
        &cap_key,
        true,
    ));

    if granted.is_empty() {
        let cap_sql = crate::schema::sql_str(cx, &cap_key);
        if let Ok(rows) = cx.host_db_query(&format!(
            "SELECT meta_value FROM {p}usermeta WHERE user_id = {user_id} AND meta_key = {cap_sql} LIMIT 1"
        )) && let Some(raw) = rows.first().and_then(|r| r.get("meta_value")).and_then(|v| v.as_deref())
        {
            granted = extract_granted_caps_from_php(&wprs_php::Value::String(
                raw.as_bytes().to_vec(),
            ));
        }
    }

    if granted.is_empty() {
        return false;
    }

    if granted
        .iter()
        .any(|k| k == "manage_options" || k == CAP_MANAGE_WOOCOMMERCE)
    {
        return true;
    }

    let roles_opt = wprs_sdk::options::get_option(cx, &format!("{p}user_roles"), None);
    if let Ok(wprs_php::Value::Array(roles_arr)) = roles_opt {
        for role_slug in &granted {
            if let Some(wprs_php::Value::Array(role_def)) =
                roles_arr.get(&wprs_php::Key::from_bytes(role_slug.as_bytes().to_vec()))
                && let Some(wprs_php::Value::Array(caps_arr)) =
                    role_def.get(&wprs_php::Key::from_bytes(b"capabilities".to_vec()))
            {
                let has_manage_opt = caps_arr
                    .get(&wprs_php::Key::from_bytes(b"manage_options".to_vec()))
                    .is_some_and(php_val_truthy);
                let has_manage_wc = caps_arr
                    .get(&wprs_php::Key::from_bytes(
                        CAP_MANAGE_WOOCOMMERCE.as_bytes().to_vec(),
                    ))
                    .is_some_and(php_val_truthy);
                if has_manage_opt || has_manage_wc {
                    return true;
                }
            }
        }
        return false;
    }

    // Fallback when `{p}user_roles` option is not populated in a minimal environment:
    // accept only built-in privileged WordPress/WooCommerce roles.
    granted
        .iter()
        .any(|r| r == "administrator" || r == ROLE_SHOP_MANAGER)
}
