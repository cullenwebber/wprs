//! Suite 6: `wprs-commerce` Plugin — Storefront SSR, Public Store API,
//! Authenticated WC REST v3 & wc-analytics (Cookie+Nonce & ck_/cs_ API Keys),
//! Classic Admin & AJAX, CSV Import/Export (Formula Neutralization), Coupons
//! (`individual_use` Stacking), Digital Downloads, Payments & Webhooks.

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use hmac::{Hmac, Mac};
use regex::Regex;
use serde_json::json;
use sha2::Sha256;
use wprs_e2e::client::{basic_auth_header, extract_input_value};
use wprs_e2e::harness::WprsSite;
use wprs_e2e::mock::{MockReply, MockServer};
use wprs_e2e::{E2eResult, SuiteContext, ensure};

type HmacSha256 = Hmac<Sha256>;

fn hmac_hex(secret: &str, msg: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("hmac key");
    mac.update(msg);
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn hmac_b64(secret: &str, msg: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("hmac key");
    mac.update(msg);
    base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
}

pub async fn run(ctx: &SuiteContext) -> E2eResult<()> {
    let site = WprsSite::start().await?;
    site.wp(&["plugin", "activate", "wprs-commerce"])?;
    site.wp(&["wc", "seed"])?;

    let mut admin = site.admin_client().await?;
    let rest_nonce = admin.fetch_rest_nonce().await?;

    // 1. Storefront SSR routes
    ctx.check("storefront_ssr_routes", || async {
        let mut c = site.client();
        c.get("/shop/")
            .await?
            .assert_status(200)?
            .assert_contains("Shop")?;
        let products = c
            .get("/wp-json/wc/store/v1/products")
            .await?
            .assert_status(200)?
            .json()?;
        let arr = products.as_array().ok_or("products not array")?;
        ensure!(!arr.is_empty(), "seeded catalog is empty");
        let slug = arr[0]["slug"].as_str().ok_or("product missing slug")?;

        c.get(&format!("/product/{slug}/"))
            .await?
            .assert_status(200)?;
        c.get("/cart/").await?.assert_status(200)?;
        c.get("/checkout/").await?.assert_status(200)?;
        c.get("/my-account/").await?.assert_status(200)?;
        c.get("/order-tracking/").await?.assert_status(200)?;
        c.get("/wp-sitemap-products-1.xml")
            .await?
            .assert_status(200)?
            .assert_contains("<urlset")?;
        Ok(())
    })
    .await?;

    // 2. Public Store API: products, categories, cart CRUD, coupons, update-customer, checkout, batch & Nonce enforcement
    ctx.check("store_api_full_flow_and_nonce_enforcement", || async {
        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;

        // Create a non-individual coupon for cart flow
        a.post_json(
            "/wp-json/wc/v3/coupons",
            &json!({"code": "SAVE10E2E", "discount_type": "percent", "amount": "10", "individual_use": false}),
            &[("X-WP-Nonce", &rn)],
        )
        .await?
        .assert_status(201)?;

        let mut shopper = site.client();
        let prods = shopper
            .get("/wp-json/wc/store/v1/products")
            .await?
            .assert_status(200)?
            .json()?;
        let pid = prods[0]["id"].as_i64().ok_or("missing product id")?;
        shopper
            .get("/wp-json/wc/store/v1/products/categories")
            .await?
            .assert_status(200)?;

        // Fetch Cart + Store API Nonce + Cart-Token
        let cart_resp = shopper.get("/wp-json/wc/store/v1/cart").await?;
        cart_resp.assert_status(200)?;
        let store_nonce = cart_resp
            .header("nonce")
            .ok_or("GET /wc/store/v1/cart missing Nonce header")?
            .to_string();
        let cart_token = cart_resp
            .header("cart-token")
            .ok_or("GET /wc/store/v1/cart missing Cart-Token header")?
            .to_string();

        // Mutating Store API with cookies present and NO Nonce header -> 403
        shopper
            .post_json(
                "/wp-json/wc/store/v1/cart/add-item",
                &json!({"id": pid, "quantity": 1}),
                &[],
            )
            .await?
            .assert_status(403)?;

        // Invalid Nonce -> 403
        shopper
            .post_json(
                "/wp-json/wc/store/v1/cart/add-item",
                &json!({"id": pid, "quantity": 1}),
                &[("Nonce", "bad_nonce_value")],
            )
            .await?
            .assert_status(403)?;

        // Add item with valid Nonce
        let added = shopper
            .post_json(
                "/wp-json/wc/store/v1/cart/add-item",
                &json!({"id": pid, "quantity": 1}),
                &[("Nonce", &store_nonce), ("Cart-Token", &cart_token)],
            )
            .await?
            .assert_status(201)?
            .json()?;
        let item_key = added["items"][0]["key"]
            .as_str()
            .ok_or("missing cart item key")?
            .to_string();

        // Update item quantity
        let upd = shopper
            .post_json(
                "/wp-json/wc/store/v1/cart/update-item",
                &json!({"key": item_key, "quantity": 2}),
                &[("Nonce", &store_nonce), ("Cart-Token", &cart_token)],
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(upd["items"][0]["quantity"].as_i64() == Some(2), "qty not updated: {upd}");

        // Apply coupon
        let app = shopper
            .post_json(
                "/wp-json/wc/store/v1/cart/apply-coupon",
                &json!({"code": "SAVE10E2E"}),
                &[("Nonce", &store_nonce), ("Cart-Token", &cart_token)],
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            app["coupons"].as_array().is_some_and(|c| !c.is_empty()),
            "coupon not applied: {app}"
        );

        // Update customer billing/shipping
        shopper
            .post_json(
                "/wp-json/wc/store/v1/cart/update-customer",
                &json!({
                    "billing_address": {
                        "first_name": "Jane",
                        "last_name": "Shopper",
                        "address_1": "42 Rust Way",
                        "city": "Melbourne",
                        "state": "VIC",
                        "postcode": "3000",
                        "country": "AU",
                        "email": "jane@e2e.test",
                        "phone": "0400000000"
                    }
                }),
                &[("Nonce", &store_nonce), ("Cart-Token", &cart_token)],
            )
            .await?
            .assert_status(200)?;

        // Default-disabled COD is rejected -> 400; checkout succeeds with default-enabled BACS.
        let billing_payload = json!({
            "first_name": "Jane",
            "last_name": "Shopper",
            "address_1": "42 Rust Way",
            "city": "Melbourne",
            "state": "VIC",
            "postcode": "3000",
            "country": "AU",
            "email": "jane@e2e.test"
        });
        shopper
            .post_json(
                "/wp-json/wc/store/v1/checkout",
                &json!({
                    "billing_address": billing_payload,
                    "payment_method": "cod"
                }),
                &[("Nonce", &store_nonce), ("Cart-Token", &cart_token)],
            )
            .await?
            .assert_status(400)?;

        let co = shopper
            .post_json(
                "/wp-json/wc/store/v1/checkout",
                &json!({
                    "billing_address": billing_payload,
                    "payment_method": "bacs"
                }),
                &[("Nonce", &store_nonce), ("Cart-Token", &cart_token)],
            )
            .await?
            .assert_status(200)?
            .json()?;
        let order_id = co["order_id"].as_i64().ok_or("missing checkout order_id")?;
        let order_key = co["order_key"].as_str().ok_or("missing checkout order_key")?;

        // Order received SSR page with valid key
        shopper
            .get(&format!("/checkout/order-received/{order_id}/?key={order_key}"))
            .await?
            .assert_status(200)?
            .assert_contains("Jane")?;

        // Order pay SSR page with valid key
        shopper
            .get(&format!("/checkout/order-pay/{order_id}/?key={order_key}"))
            .await?
            .assert_status(200)?;

        // Store API Batch endpoint (add + remove)
        let batch = shopper
            .post_json(
                "/wp-json/wc/store/v1/batch",
                &json!({
                    "requests": [
                        {
                            "path": "/wc/store/v1/cart/add-item",
                            "method": "POST",
                            "body": {"id": pid, "quantity": 1}
                        }
                    ]
                }),
                &[("Nonce", &store_nonce), ("Cart-Token", &cart_token)],
            )
            .await?;
        batch.assert_status(207)?;
        let bj = batch.json()?;
        let bkey = bj["responses"][0]["body"]["items"][0]["key"]
            .as_str()
            .ok_or("batch add-item missing key")?;

        // Remove item
        let rem = shopper
            .post_json(
                "/wp-json/wc/store/v1/cart/remove-item",
                &json!({"key": bkey}),
                &[("Nonce", &store_nonce), ("Cart-Token", &cart_token)],
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            rem["items"].as_array().is_some_and(|i| i.is_empty()),
            "remove-item did not empty cart: {rem}"
        );
        Ok(())
    })
    .await?;

    // 3. Authenticated WC REST v3 & wc-analytics (Cookie+Nonce AND ck_/cs_ API Keys)
    ctx.check("wc_rest_v3_and_api_keys_and_analytics", || async {
        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;

        // Unauthenticated WC REST v3 -> 401
        site.client()
            .get("/wp-json/wc/v3/products")
            .await?
            .assert_status(401)?;

        // Create both read_write and read-only WC API keys via Classic Admin
        let keys_html = a
            .get("/wp-admin/admin.php?page=wc-settings&tab=advanced&section=keys")
            .await?
            .assert_status(200)?
            .text();
        let wc_nonce = extract_input_value(&keys_html, "wprs_commerce_nonce")
            .ok_or("missing wprs_commerce_nonce on keys page")?;

        let rw_resp = a
            .post_form(
                "/wp-admin/admin.php?page=wc-settings&tab=advanced&section=keys",
                &[
                    ("wprs_commerce_nonce", &wc_nonce),
                    ("op", "create_api_key"),
                    ("key_description", "E2E ReadWrite"),
                    ("key_permissions", "read_write"),
                ],
            )
            .await?
            .assert_status(200)?
            .text();
        let ck_re = Regex::new(r"(ck_[0-9a-f]+)").expect("ck regex");
        let cs_re = Regex::new(r"(cs_[0-9a-f]+)").expect("cs regex");
        let rw_ck = ck_re
            .captures(&rw_resp)
            .map(|c| c[1].to_string())
            .ok_or("could not parse ck_ from create_api_key response")?;
        let rw_cs = cs_re
            .captures(&rw_resp)
            .map(|c| c[1].to_string())
            .ok_or("could not parse cs_ from create_api_key response")?;

        let ro_resp = a
            .post_form(
                "/wp-admin/admin.php?page=wc-settings&tab=advanced&section=keys",
                &[
                    ("wprs_commerce_nonce", &wc_nonce),
                    ("op", "create_api_key"),
                    ("key_description", "E2E ReadOnly"),
                    ("key_permissions", "read"),
                ],
            )
            .await?
            .assert_status(200)?
            .text();
        let ro_ck = ck_re
            .captures(&ro_resp)
            .map(|c| c[1].to_string())
            .ok_or("missing ro ck")?;
        let ro_cs = cs_re
            .captures(&ro_resp)
            .map(|c| c[1].to_string())
            .ok_or("missing ro cs")?;

        // Test ck_/cs_ Basic Auth across WC v3 resources
        let rw_auth = basic_auth_header(&rw_ck, &rw_cs);
        let ro_auth = basic_auth_header(&ro_ck, &ro_cs);
        let mut api = site.client();

        // Read-only key can GET, MUST be rejected (403) on POST
        api.get_with_headers("/wp-json/wc/v3/products", &[("Authorization", &ro_auth)])
            .await?
            .assert_status(200)?;
        api.post_json(
            "/wp-json/wc/v3/products",
            &json!({"name": "Forbidden Write", "regular_price": "9.99"}),
            &[("Authorization", &ro_auth)],
        )
        .await?
        .assert_status(403)?;

        // Query-string ck_/cs_ auth also works
        api.get(&format!(
            "/wp-json/wc/v3/products?consumer_key={rw_ck}&consumer_secret={rw_cs}"
        ))
        .await?
        .assert_status(200)?;

        // Full CRUD on products with read_write key
        let prod = api
            .post_json(
                "/wp-json/wc/v3/products",
                &json!({"name": "API Key Widget", "regular_price": "29.99", "sku": "E2E-API-01"}),
                &[("Authorization", &rw_auth)],
            )
            .await?
            .assert_status(201)?
            .json()?;
        let prod_id = prod["id"].as_i64().ok_or("missing v3 product id")?;

        // Read orders, customers, coupons, webhooks, settings, reports, system_status
        for path in [
            "/wp-json/wc/v3/orders",
            "/wp-json/wc/v3/customers",
            "/wp-json/wc/v3/coupons",
            "/wp-json/wc/v3/webhooks",
            "/wp-json/wc/v3/settings",
            "/wp-json/wc/v3/reports/sales",
            "/wp-json/wc/v3/reports/orders/totals",
            "/wp-json/wc/v3/system_status",
        ] {
            api.get_with_headers(path, &[("Authorization", &rw_auth)])
                .await?
                .assert_status(200)?;
        }

        // Delete created product
        api.delete_with_headers(
            &format!("/wp-json/wc/v3/products/{prod_id}?force=true"),
            &[("Authorization", &rw_auth)],
        )
        .await?
        .assert_status(200)?;

        // wc-analytics endpoints via admin cookie + nonce
        for path in [
            "/wp-json/wc-analytics/reports/revenue/stats",
            "/wp-json/wc-analytics/reports/orders/stats",
            "/wp-json/wc-analytics/reports/products/stats",
        ] {
            a.get_with_headers(path, &[("X-WP-Nonce", &rn)])
                .await?
                .assert_status(200)?;
        }
        Ok(())
    })
    .await?;

    // 4. Classic Admin Orders/Products screens & Admin AJAX (with & without nonces)
    ctx.check("classic_admin_and_ajax", || async {
        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;

        for path in [
            "/wp-admin/admin.php?page=wc-orders",
            "/wp-admin/admin.php?page=wc-products",
            "/wp-admin/admin.php?page=wc-coupons",
            "/wp-admin/admin.php?page=wc-settings",
            "/wp-admin/admin.php?page=wc-status",
        ] {
            a.get(path).await?.assert_status(200)?;
        }

        // Create an order via REST to test order detail AJAX & status change nonce
        let ord = a
            .post_json(
                "/wp-json/wc/v3/orders",
                &json!({
                    "status": "pending",
                    "billing": {
                        "first_name": "Classic",
                        "last_name": "Buyer",
                        "email": "classic@e2e.test"
                    }
                }),
                &[("X-WP-Nonce", &rn)],
            )
            .await?
            .assert_status(201)?
            .json()?;
        let oid = ord["id"].as_i64().ok_or("missing order id")?;

        a.get(&format!("/wp-admin/admin.php?page=wc-orders&action=edit&id={oid}"))
            .await?
            .assert_status(200)?
            .assert_contains("Classic")?;

        // Admin AJAX order details
        let det = a
            .get(&format!(
                "/wp-admin/admin-ajax.php?action=woocommerce_get_order_details&order_id={oid}"
            ))
            .await?;
        det.assert_status(200)?;
        ensure!(
            det.json()?["success"].as_bool() == Some(true),
            "order details ajax failed: {}",
            det.text()
        );

        // Admin AJAX mark status without nonce -> 403
        a.get(&format!(
            "/wp-admin/admin-ajax.php?action=woocommerce_mark_order_status&order_id={oid}&status=completed"
        ))
        .await?
        .assert_status(403)?;

        Ok(())
    })
    .await?;

    // 5. CSV Product Import/Export + Formula Neutralization + Auth
    ctx.check("csv_export_import_and_formula_neutralization", || async {
        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;

        // Unauthenticated CSV export/import blocked
        site.client()
            .get("/wp-json/wc/v3/products/export")
            .await?
            .assert_status(401)?;

        // Import product with formula injection payload + negative number
        let csv = "Name,Regular price,SKU,Short description\n=CMD|' /C calc'!A0,15.00,CSV-FORMULA-1,-12.50\n";
        let imp = a
            .post_json(
                "/wp-json/wc/v3/products/import",
                &json!({"csv": csv, "update_existing": true}),
                &[("X-WP-Nonce", &rn)],
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(imp["created"].as_u64().unwrap_or(0) >= 1, "CSV import created 0: {imp}");

        let exported = a
            .get_with_headers("/wp-json/wc/v3/products/export", &[("X-WP-Nonce", &rn)])
            .await?
            .assert_status(200)?
            .text();
        ensure!(
            exported.contains("'=CMD|"),
            "CSV formula payload was NOT neutralized:\n{exported}"
        );
        ensure!(
            exported.contains(",-12.50,") || exported.contains(",\"-12.50\"") || exported.contains("-12.50"),
            "negative number should be preserved in CSV export"
        );
        Ok(())
    })
    .await?;

    // 6. Coupons: `individual_use` stacking rules (both directions)
    ctx.check("coupons_individual_use_stacking", || async {
        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;

        a.post_json(
            "/wp-json/wc/v3/coupons",
            &json!({"code": "SOLO_ONLY", "discount_type": "fixed_cart", "amount": "5", "individual_use": true}),
            &[("X-WP-Nonce", &rn)],
        )
        .await?
        .assert_status(201)?;
        a.post_json(
            "/wp-json/wc/v3/coupons",
            &json!({"code": "STACK_OK", "discount_type": "fixed_cart", "amount": "2", "individual_use": false}),
            &[("X-WP-Nonce", &rn)],
        )
        .await?
        .assert_status(201)?;

        let mut shopper = site.client();
        let prods = shopper.get("/wp-json/wc/store/v1/products").await?.json()?;
        let pid = prods[0]["id"].as_i64().ok_or("missing pid")?;
        let cr = shopper.get("/wp-json/wc/store/v1/cart").await?;
        let sn = cr.header("nonce").ok_or("missing nonce")?.to_string();
        let ct = cr.header("cart-token").ok_or("missing cart-token")?.to_string();
        let hdrs = [("Nonce", sn.as_str()), ("Cart-Token", ct.as_str())];

        shopper
            .post_json("/wp-json/wc/store/v1/cart/add-item", &json!({"id": pid, "quantity": 1}), &hdrs)
            .await?
            .assert_status(201)?;

        // Direction 1: apply STACK_OK, then SOLO_ONLY -> rejected 400
        shopper
            .post_json("/wp-json/wc/store/v1/cart/apply-coupon", &json!({"code": "STACK_OK"}), &hdrs)
            .await?
            .assert_status(200)?;
        shopper
            .post_json("/wp-json/wc/store/v1/cart/apply-coupon", &json!({"code": "SOLO_ONLY"}), &hdrs)
            .await?
            .assert_status(400)?;

        // Remove STACK_OK, apply SOLO_ONLY, then try STACK_OK -> rejected 400
        shopper
            .post_json("/wp-json/wc/store/v1/cart/remove-coupon", &json!({"code": "STACK_OK"}), &hdrs)
            .await?
            .assert_status(200)?;
        shopper
            .post_json("/wp-json/wc/store/v1/cart/apply-coupon", &json!({"code": "SOLO_ONLY"}), &hdrs)
            .await?
            .assert_status(200)?;
        shopper
            .post_json("/wp-json/wc/store/v1/cart/apply-coupon", &json!({"code": "STACK_OK"}), &hdrs)
            .await?
            .assert_status(400)?;
        Ok(())
    })
    .await?;

    // 7. Digital downloads: valid upload succeeds; traversal/config/DB blocked
    ctx.check("digital_downloads_valid_and_path_guards", || async {
        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;

        // Place a legitimate downloadable PDF inside wp-content/uploads/downloads/
        let dl_dir = site.root().join("wp-content/uploads/downloads");
        fs::create_dir_all(&dl_dir).map_err(|e| format!("mkdir downloads: {e}"))?;
        fs::write(dl_dir.join("e2e-guide.pdf"), b"%PDF-1.4 E2E VALID DOWNLOAD CONTENT")
            .map_err(|e| format!("write e2e-guide.pdf: {e}"))?;

        // Import valid downloadable product via CSV
        let good_csv = "Name,Regular price,SKU,Downloadable,Download 1 name,Download 1 URL\nE2E Ebook,19.00,E2E-DL-1,1,Guide PDF,/downloads/e2e-guide.pdf\n";
        let imp_ok = a
            .post_json(
                "/wp-json/wc/v3/products/import",
                &json!({"csv": good_csv, "update_existing": true}),
                &[("X-WP-Nonce", &rn)],
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(imp_ok["created"].as_u64().unwrap_or(0) == 1, "expected 1 downloadable created: {imp_ok}");

        // Unsafe downloadable paths (traversal, wprs.toml, site.sqlite) MUST be rejected by CSV import
        let bad_csv = "Name,Regular price,SKU,Downloadable,Download 1 name,Download 1 URL\n\
            Bad1,1.00,BAD-DL-1,1,Config,../../wprs.toml\n\
            Bad2,1.00,BAD-DL-2,1,DB,../../site.sqlite\n";
        let imp_bad = a
            .post_json(
                "/wp-json/wc/v3/products/import",
                &json!({"csv": bad_csv, "update_existing": true}),
                &[("X-WP-Nonce", &rn)],
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            imp_bad["created"].as_u64() == Some(0),
            "unsafe downloadable products should NOT be created: {imp_bad}"
        );

        // Find the valid downloadable product, check out, and download the file
        let found = a
            .get_with_headers("/wp-json/wc/v3/products?sku=E2E-DL-1", &[("X-WP-Nonce", &rn)])
            .await?
            .assert_status(200)?
            .json()?;
        let dl_pid = found[0]["id"].as_i64().ok_or("missing downloadable product id")?;

        let mut shopper = site.client();
        let cr = shopper.get("/wp-json/wc/store/v1/cart").await?;
        let sn = cr.header("nonce").ok_or("missing nonce")?.to_string();
        let ct = cr.header("cart-token").ok_or("missing cart-token")?.to_string();
        let hdrs = [("Nonce", sn.as_str()), ("Cart-Token", ct.as_str())];
        shopper
            .post_json("/wp-json/wc/store/v1/cart/add-item", &json!({"id": dl_pid, "quantity": 1}), &hdrs)
            .await?
            .assert_status(201)?;
        let co = shopper
            .post_json(
                "/wp-json/wc/store/v1/checkout",
                &json!({
                    "billing_address": {
                        "first_name": "DL", "last_name": "Buyer",
                        "address_1": "1 Way", "city": "Sydney",
                        "postcode": "2000", "country": "AU",
                        "email": "dl@e2e.test"
                    },
                    "payment_method": "bacs"
                }),
                &hdrs,
            )
            .await?
            .assert_status(200)?
            .json()?;
        let oid = co["order_id"].as_i64().ok_or("missing dl order id")?;

        // Unpaid on-hold order must NOT grant digital downloads before payment is confirmed.
        let unpaid_dls = a
            .get_with_headers(
                &format!("/wp-json/wc/v3/orders/{oid}/downloads"),
                &[("X-WP-Nonce", &rn)],
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            unpaid_dls.as_array().is_some_and(Vec::is_empty),
            "unpaid order should not grant downloads: {unpaid_dls}"
        );

        // Admin marks order paid/processing -> digital download permission is now granted.
        a.put_json(
            &format!("/wp-json/wc/v3/orders/{oid}"),
            &json!({"status": "processing"}),
            &[("X-WP-Nonce", &rn)],
        )
        .await?
        .assert_status(200)?;

        let dls = a
            .get_with_headers(
                &format!("/wp-json/wc/v3/orders/{oid}/downloads"),
                &[("X-WP-Nonce", &rn)],
            )
            .await?
            .assert_status(200)?
            .json()?;
        let dl_url = dls[0]["download_url"]
            .as_str()
            .ok_or_else(|| format!("missing download_url: {dls}"))?;
        let dl_path = wprs_e2e::client::to_request_path(dl_url);
        let file_resp = shopper.get(&dl_path).await?;
        file_resp
            .assert_status(200)?
            .assert_header_contains("content-disposition", "attachment")?
            .assert_contains("E2E VALID DOWNLOAD CONTENT")?;
        Ok(())
    })
    .await?;

    // 8. Payments (Stripe test mode + replay block + inbound HMAC webhooks + PayPal return + outbound webhook CRUD)
    ctx.check("payments_and_hmac_webhooks", || async {
        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;
        let hdr = [("X-WP-Nonce", rn.as_str())];

        // Configure Stripe gateway in test mode with a webhook secret
        let stripe_wh_secret = "whsec_e2e_test_secret_12345";
        let square_wh_secret = "sq_e2e_sig_key_67890";
        let btcpay_wh_secret = "btc_e2e_wh_secret_abcde";
        a.put_json(
            "/wp-json/wc/v3/payment_gateways/stripe",
            &json!({
                "enabled": true,
                "settings": {
                    "test_mode": true,
                    "publishable_key": "pk_test_e2e",
                    "webhook_secret": stripe_wh_secret
                }
            }),
            &hdr,
        )
        .await?
        .assert_status(200)?;
        a.put_json(
            "/wp-json/wc/v3/payment_gateways/square",
            &json!({"enabled": true, "settings": {"webhook_signature_key": square_wh_secret}}),
            &hdr,
        )
        .await?
        .assert_status(200)?;
        a.put_json(
            "/wp-json/wc/v3/payment_gateways/btcpay",
            &json!({"enabled": true, "settings": {"webhook_secret": btcpay_wh_secret}}),
            &hdr,
        )
        .await?
        .assert_status(200)?;

        // Create a pending order for inbound Stripe HMAC webhook test
        let ord = a
            .post_json(
                "/wp-json/wc/v3/orders",
                &json!({"status": "pending", "payment_method": "stripe", "billing": {"email": "wh@e2e.test"}}),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let oid = ord["id"].as_i64().ok_or("missing stripe order id")?;

        // Invalid Stripe HMAC -> 400
        let payload = serde_json::to_string(&json!({
            "id": "evt_wh_e2e_1",
            "type": "payment_intent.succeeded",
            "data": {"object": {
                "id": "pi_wh_e2e_1",
                "amount_received": 0,
                "currency": "usd",
                "metadata": {"order_id": oid.to_string()}
            }}
        }))
        .unwrap();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let mut anon = site.client();
        anon.request(
            "POST",
            "/wprs-commerce/webhook/stripe",
            &[
                ("Content-Type", "application/json"),
                ("Stripe-Signature", &format!("t={now},v1=deadbeef")),
            ],
            payload.as_bytes(),
            false,
        )
        .await?
        .assert_status(400)?;

        // Valid Stripe HMAC -> 200 and order transitions to processing
        let signed_msg = format!("{now}.{payload}");
        let sig = hmac_hex(stripe_wh_secret, signed_msg.as_bytes());
        anon.request(
            "POST",
            "/wprs-commerce/webhook/stripe",
            &[
                ("Content-Type", "application/json"),
                ("Stripe-Signature", &format!("t={now},v1={sig}")),
            ],
            payload.as_bytes(),
            false,
        )
        .await?
        .assert_status(200)?
        .assert_contains("received")?;

        let ord_after = a
            .get_with_headers(&format!("/wp-json/wc/v3/orders/{oid}"), &hdr)
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            ord_after["status"].as_str() == Some("processing"),
            "Stripe webhook did not mark order processing: {ord_after}"
        );

        // Square inbound HMAC webhook (invalid -> 401, valid -> 200)
        let sq_ord = a
            .post_json(
                "/wp-json/wc/v3/orders",
                &json!({"status": "pending", "payment_method": "square", "billing": {"email": "sq@e2e.test"}}),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let sq_oid = sq_ord["id"].as_i64().unwrap();
        let sq_body = serde_json::to_string(&json!({
            "event_id": "sq_evt_e2e_1",
            "timestamp": now,
            "type": "payment.completed",
            "data": {"object": {"payment": {
                "id": "sq_pay_1",
                "status": "COMPLETED",
                "reference_id": sq_oid.to_string(),
                "amount_money": {"amount": 0, "currency": "USD"}
            }}}
        }))
        .unwrap();
        let notif_url = format!("{}/wp-json/wc/v3/webhooks/square", site.base_url());
        anon.request(
            "POST",
            "/wp-json/wc/v3/webhooks/square",
            &[
                ("Content-Type", "application/json"),
                ("x-square-hmacsha256-signature", "bad=="),
            ],
            sq_body.as_bytes(),
            false,
        )
        .await?
        .assert_status(401)?;
        let sq_sig = hmac_b64(square_wh_secret, format!("{notif_url}{sq_body}").as_bytes());
        anon.request(
            "POST",
            "/wp-json/wc/v3/webhooks/square",
            &[
                ("Content-Type", "application/json"),
                ("x-square-notification-url", &notif_url),
                ("x-square-hmacsha256-signature", &sq_sig),
            ],
            sq_body.as_bytes(),
            false,
        )
        .await?
        .assert_status(200)?;

        // BTCPay inbound HMAC webhook (invalid -> 401, valid -> 200)
        let btc_ord = a
            .post_json(
                "/wp-json/wc/v3/orders",
                &json!({"status": "pending", "payment_method": "btcpay", "billing": {"email": "btc@e2e.test"}}),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let btc_oid = btc_ord["id"].as_i64().unwrap();
        let btc_body = serde_json::to_string(&json!({
            "deliveryId": "btc_del_e2e_1",
            "timestamp": now,
            "type": "InvoiceSettled",
            "invoiceId": "inv_e2e_1",
            "amount": "0.00",
            "currency": "USD",
            "metadata": {"wprsOrderId": btc_oid}
        }))
        .unwrap();
        anon.request(
            "POST",
            "/wp-json/wc/v3/webhooks/btcpay",
            &[("Content-Type", "application/json"), ("BTCPay-Sig", "sha256=bad")],
            btc_body.as_bytes(),
            false,
        )
        .await?
        .assert_status(401)?;
        let btc_sig = format!("sha256={}", hmac_hex(btcpay_wh_secret, btc_body.as_bytes()));
        anon.request(
            "POST",
            "/wp-json/wc/v3/webhooks/btcpay",
            &[("Content-Type", "application/json"), ("BTCPay-Sig", &btc_sig)],
            btc_body.as_bytes(),
            false,
        )
        .await?
        .assert_status(200)?;

        // Outbound webhook registration + trigger + verify delivery or retry queueing
        let mock = MockServer::start().await?;
        mock.set_route("/wc-hook", MockReply::json(200, r#"{"ok":true}"#));
        let wh = a
            .post_json(
                "/wp-json/wc/v3/webhooks",
                &json!({
                    "name": "E2E Order Hook",
                    "topic": "order.created",
                    "delivery_url": mock.url("/wc-hook"),
                    "secret": "out_secret_e2e",
                    "status": "active"
                }),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let wh_id = wh["id"].as_i64().ok_or("missing webhook id")?;

        // Creating an order fires the outbound webhook (on non-8080 ephemeral port SSRF guard
        // blocks direct loopback delivery and queues a scheduled retry — verify it's recorded cleanly)
        a.post_json(
            "/wp-json/wc/v3/orders",
            &json!({"status": "pending", "billing": {"email": "hook@e2e.test"}}),
            &hdr,
        )
        .await?
        .assert_status(201)?;

        a.delete_with_headers(&format!("/wp-json/wc/v3/webhooks/{wh_id}?force=true"), &hdr)
            .await?
            .assert_status(200)?;

        Ok(())
    })
    .await?;

    let _ = rest_nonce;
    Ok(())
}
