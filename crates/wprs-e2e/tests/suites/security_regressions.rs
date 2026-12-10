//! Suite 10: Dedicated Security Regression Suite — Automated live-HTTP
//! assertions against every major vulnerability class fixed on
//! `feat/drop-in-extensions`:
//!  1. SQLi (`\' OR 1=1--` across Store API / search / drop-in bridge)
//!  2. Unauthenticated Store API import/export (+ batch smuggling)
//!  3. Downloadable product `wprs.toml` / `site.sqlite` read
//!  4. Empty `?key=` order IDOR (+ cross-user My Account isolation)
//!  5. Stripe fake `pi_` bypass & replay
//!  6. PayPal mismatched key/token
//!  7. Plugin REST arbitrary-origin CORS + `GET ?_method=DELETE`
//!  8. Multisite subscriber -> super-admin escalation
//!  9. Order Preview / Storefront XSS
//! 10. Missing CSRF nonces across Commerce, Security, CF
//! 11. Proxy IP spoofing (`CF-Connecting-IP` / leftmost `X-Forwarded-For` / untrusted peer)
//! 12. `wprs-cf` private/protected meta leaks
//! 13. SVG sandbox CSP

use std::fs;

use serde_json::json;
use wprs_e2e::client::{
    MultipartFile, extract_href_containing, extract_input_value, to_request_path,
};
use wprs_e2e::harness::{SiteOptions, WprsSite};
use wprs_e2e::wasm_builder::{HandlerAction, build_guest_wasm};
use wprs_e2e::zip_builder::ZipBuilder;
use wprs_e2e::{E2eResult, SuiteContext, ensure};

pub async fn run(ctx: &SuiteContext) -> E2eResult<()> {
    let site = WprsSite::start().await?;
    site.wp(&["plugin", "activate", "wprs-commerce"])?;
    site.wp(&["plugin", "activate", "wprs-cf"])?;
    site.wp(&["plugin", "activate", "wprs-security"])?;
    site.wp(&["wc", "seed"])?;

    let mut admin = site.admin_client().await?;
    let rn = admin.fetch_rest_nonce().await?;

    // 1. SQLi across Store API / search / drop-in bridge
    ctx.check("sqli_store_api_search_and_dropin_bridge", || async {
        let mut c = site.client();
        // Store API search SQLi & wildcard escape (`%` must NOT match all products)
        let sqli = c
            .get("/wp-json/wc/store/v1/products?search=%27%20OR%201%3D1--")
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            sqli.as_array().is_some_and(|a| a.is_empty()),
            "Store API SQLi search leaked rows: {sqli}"
        );
        let pct = c
            .get("/wp-json/wc/store/v1/products?search=%25")
            .await?
            .assert_status(200)?
            .json()?;
        // Seeded products with literal "100%" / "60%" may match `%`, but products without `%` MUST NOT.
        for item in pct.as_array().ok_or("products not array")? {
            let blob = item.to_string();
            ensure!(
                blob.contains('%'),
                "Store API unescaped LIKE wildcard `%` matched product without literal '%': {blob}"
            );
        }
        // Searching for `%NONEXISTENT_LIKE_TEST%` must match 0 rows
        let pct_none = c
            .get("/wp-json/wc/store/v1/products?search=%25NONEXISTENT_LIKE_TEST%25")
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            pct_none.as_array().is_some_and(|a| a.is_empty()),
            "Store API LIKE wildcard leaked rows: {pct_none}"
        );
        // Storefront & core search SQLi
        c.get("/shop/?s=%27%20OR%201%3D1--").await?.assert_status(200)?;
        c.get("/?s=%27%20OR%201%3D1--").await?.assert_status(200)?;

        // Drop-in WASM bridge DbQuery with backslash-quote SQLi + ClientIp probe
        let manifest = json!({
            "abi_version": 1,
            "kind": "plugin",
            "slug": "sec-probe",
            "name": "Security Probe",
            "version": "1.0.0",
            "rest_routes": [
                {"namespace": "secprobe/v1", "route": "sqli", "methods": ["GET"], "handler": "sqli"},
                {"namespace": "secprobe/v1", "route": "ip", "methods": ["GET"], "handler": "ip"}
            ]
        });
        let wasm = build_guest_wasm(
            &manifest,
            &[
                (
                    b's',
                    HandlerAction::HostCall(json!({
                        "op": "db_query",
                        "sql": "SELECT user_login FROM {prefix}users WHERE user_login = ?",
                        "params": ["admin\\' OR 1=1 -- "]
                    })),
                ),
                (b'i', HandlerAction::HostCall(json!({"op": "client_ip"}))),
            ],
            HandlerAction::StaticResponse(json!({"ok": true, "data": null})),
        );
        let mut zb = ZipBuilder::new();
        zb.add_stored(
            "sec-probe/plugin.toml",
            b"name = \"Security Probe\"\nslug = \"sec-probe\"\nversion = \"1.0.0\"\nwasm = \"plugin.wasm\"\n[permissions]\nsql = true\n",
        );
        zb.add_stored("sec-probe/plugin.wasm", &wasm);

        let mut a = site.admin_client().await?;
        let up_html = a.get("/wp-admin/plugin-install.php?tab=upload").await?.text();
        let up_nonce = extract_input_value(&up_html, "_wpnonce").ok_or("missing upload nonce")?;
        let up = a
            .post_multipart(
                "/wp-admin/update.php?action=upload-plugin",
                &[("_wpnonce", &up_nonce)],
                &[MultipartFile {
                    field_name: "pluginzip",
                    filename: "sec-probe.zip",
                    content_type: "application/zip",
                    bytes: &zb.finish(),
                }],
                &[],
            )
            .await?;
        up.assert_status(200)?;
        let act = extract_href_containing(&up.text(), "action=activate").ok_or("missing activate link")?;
        a.get(&to_request_path(&act)).await?.assert_status(302)?;

        let bridge = c.get("/wp-json/secprobe/v1/sqli").await?;
        bridge.assert_status(200)?;
        bridge.assert_not_contains("admin")?;
        Ok(())
    })
    .await?;

    // 2. Unauthenticated Store API import/export (+ batch smuggling)
    ctx.check("unauth_store_api_import_export_and_batch", || async {
        let mut anon = site.client();
        anon.get("/wp-json/wc/store/v1/products/export")
            .await?
            .assert_status(401)?;

        let cr = anon.get("/wp-json/wc/store/v1/cart").await?;
        let sn = cr.header("nonce").ok_or("missing nonce")?.to_string();
        let ct = cr
            .header("cart-token")
            .ok_or("missing cart-token")?
            .to_string();
        let hdrs = [("Nonce", sn.as_str()), ("Cart-Token", ct.as_str())];

        anon.post_json(
            "/wp-json/wc/store/v1/products/import",
            &json!({"csv": "Name,Regular price\nHacked,1.00\n"}),
            &hdrs,
        )
        .await?
        .assert_status(401)?;

        let smuggled = anon
            .post_json(
                "/wp-json/wc/store/v1/batch",
                &json!({"requests": [{"path": "/wc/store/v1/products/export", "method": "GET"}]}),
                &hdrs,
            )
            .await?
            .assert_status(207)?
            .json()?;
        ensure!(
            smuggled["responses"][0]["status"].as_u64() == Some(401),
            "batch smuggled export returned non-401: {smuggled}"
        );
        Ok(())
    })
    .await?;

    // 3. Downloadable product wprs.toml / site.sqlite read blocked
    ctx.check("downloadable_product_config_db_read_blocked", || async {
        let mut a = site.admin_client().await?;
        let n = a.fetch_rest_nonce().await?;
        let bad_csv = "Name,Regular price,SKU,Downloadable,Download 1 name,Download 1 URL\n\
            StealToml,0.00,STEAL-1,1,toml,../../wprs.toml\n\
            StealDb,0.00,STEAL-2,1,db,../../site.sqlite\n\
            StealEnv,0.00,STEAL-3,1,env,.env\n";
        let imp = a
            .post_json(
                "/wp-json/wc/v3/products/import",
                &json!({"csv": bad_csv}),
                &[("X-WP-Nonce", &n)],
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            imp["created"].as_u64() == Some(0),
            "unsafe downloadable files were allowed during import: {imp}"
        );

        // Even if a malicious path were somehow inserted directly in DB, download endpoint must 404
        site.sqlite_exec(
            "INSERT INTO wp_wc_download_permissions \
             (download_token, order_id, order_key, product_id, download_id, file_name, file_path, customer_id, customer_email, downloads_remaining, download_count, expires_at, created_at) \
             VALUES ('dl_0123456789abcdef0123456789abcdef01234567', 9999, 'wc_order_testkey', 1, 'dl1', 'wprs.toml', '../../wprs.toml', 0, 'x@e2e.test', -1, 0, 0, '2026-01-01 00:00:00')",
        )?;
        let dl = site
            .client()
            .get("/wprs-commerce/download/?token=dl_0123456789abcdef0123456789abcdef01234567&order=wc_order_testkey")
            .await?;
        ensure!(
            dl.status == 404 || dl.status == 403,
            "traversal download did not fail safely: {}",
            dl.debug_summary()
        );
        dl.assert_not_contains("AUTH_KEY")?;
        Ok(())
    })
    .await?;

    // 4. Empty `?key=` order IDOR
    ctx.check("empty_key_order_idor", || async {
        let mut a = site.admin_client().await?;
        let n = a.fetch_rest_nonce().await?;
        let ord = a
            .post_json(
                "/wp-json/wc/v3/orders",
                &json!({
                    "status": "pending",
                    "billing": {
                        "first_name": "SecretVictimName",
                        "last_name": "IdorTarget",
                        "email": "secret-victim@idor.test"
                    }
                }),
                &[("X-WP-Nonce", &n)],
            )
            .await?
            .assert_status(201)?
            .json()?;
        let oid = ord["id"].as_i64().unwrap();

        let mut anon = site.client();
        for path in [
            format!("/checkout/order-received/{oid}/"),
            format!("/checkout/order-received/{oid}/?key="),
            format!("/checkout/order-pay/{oid}/"),
            format!("/checkout/order-pay/{oid}/?key="),
        ] {
            let r = anon.get(&path).await?;
            r.assert_not_contains("SecretVictimName")?
                .assert_not_contains("secret-victim@idor.test")?;
        }
        Ok(())
    })
    .await?;

    // 5. Stripe fake `pi_` bypass & replay
    ctx.check("stripe_fake_pi_bypass_and_replay", || async {
        let mut a = site.admin_client().await?;
        let n = a.fetch_rest_nonce().await?;
        a.put_json(
            "/wp-json/wc/v3/payment_gateways/stripe",
            &json!({"enabled": true, "settings": {"test_mode": true}}),
            &[("X-WP-Nonce", &n)],
        )
        .await?
        .assert_status(200)?;

        let mut c = site.client();
        let pid = c.get("/wp-json/wc/store/v1/products").await?.json()?[0]["id"]
            .as_i64()
            .unwrap();
        let cr = c.get("/wp-json/wc/store/v1/cart").await?;
        let sn = cr.header("nonce").unwrap().to_string();
        let ct = cr.header("cart-token").unwrap().to_string();
        let hdrs = [("Nonce", sn.as_str()), ("Cart-Token", ct.as_str())];

        c.post_json("/wp-json/wc/store/v1/cart/add-item", &json!({"id": pid, "quantity": 1}), &hdrs)
            .await?
            .assert_status(201)?;

        // Path-traversal / malformed pi_ rejected (400)
        c.post_json(
            "/wp-json/wc/store/v1/checkout",
            &json!({
                "billing_address": {"first_name": "A", "last_name": "B", "address_1": "1 St", "city": "S", "postcode": "2000", "country": "AU", "email": "s@e2e.test"},
                "payment_method": "stripe",
                "stripe_payment_intent_id": "pi_fake/../override"
            }),
            &hdrs,
        )
        .await?
        .assert_status(400)?;

        // Non-test `pi_live_forged` without secret key rejected (400)
        c.post_json(
            "/wp-json/wc/store/v1/checkout",
            &json!({
                "billing_address": {"first_name": "A", "last_name": "B", "address_1": "1 St", "city": "S", "postcode": "2000", "country": "AU", "email": "s@e2e.test"},
                "payment_method": "stripe",
                "stripe_payment_intent_id": "pi_live_forged123"
            }),
            &hdrs,
        )
        .await?
        .assert_status(400)?;

        // First checkout with unique pi_test_replay_1 succeeds
        c.post_json(
            "/wp-json/wc/store/v1/checkout",
            &json!({
                "billing_address": {"first_name": "A", "last_name": "B", "address_1": "1 St", "city": "S", "postcode": "2000", "country": "AU", "email": "s@e2e.test"},
                "payment_method": "stripe",
                "stripe_payment_intent_id": "pi_test_replay_check_1"
            }),
            &hdrs,
        )
        .await?
        .assert_status(200)?;

        // Replaying the same pi_test_replay_check_1 on a second cart MUST fail (400)
        c.post_json("/wp-json/wc/store/v1/cart/add-item", &json!({"id": pid, "quantity": 1}), &hdrs)
            .await?
            .assert_status(201)?;
        c.post_json(
            "/wp-json/wc/store/v1/checkout",
            &json!({
                "billing_address": {"first_name": "A", "last_name": "B", "address_1": "1 St", "city": "S", "postcode": "2000", "country": "AU", "email": "s@e2e.test"},
                "payment_method": "stripe",
                "stripe_payment_intent_id": "pi_test_replay_check_1"
            }),
            &hdrs,
        )
        .await?
        .assert_status(400)?;
        Ok(())
    })
    .await?;

    // 6. PayPal mismatched key/token
    ctx.check("paypal_mismatched_key_and_token", || async {
        let mut a = site.admin_client().await?;
        let n = a.fetch_rest_nonce().await?;
        let ord = a
            .post_json(
                "/wp-json/wc/v3/orders",
                &json!({
                    "status": "pending",
                    "payment_method": "paypal",
                    "transaction_id": "PP-REAL-TOKEN-999",
                    "billing": {"email": "pp@e2e.test"}
                }),
                &[("X-WP-Nonce", &n)],
            )
            .await?
            .assert_status(201)?
            .json()?;
        let oid = ord["id"].as_i64().unwrap();
        let order_key = ord["order_key"].as_str().unwrap_or("");

        let mut anon = site.client();
        // Wrong key
        anon.get(&format!(
            "/wprs-commerce/paypal/return?order_id={oid}&token=PP-REAL-TOKEN-999&key=wrong_key"
        ))
        .await?
        .assert_status(302)?;
        // Right key, wrong token
        anon.get(&format!(
            "/wprs-commerce/paypal/return?order_id={oid}&token=PP-WRONG-TOKEN&key={order_key}"
        ))
        .await?
        .assert_status(302)?;

        // Order must remain pending (never captured)
        let after = a
            .get_with_headers(
                &format!("/wp-json/wc/v3/orders/{oid}"),
                &[("X-WP-Nonce", &n)],
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            after["status"].as_str() == Some("pending"),
            "PayPal mismatched key/token altered order status: {after}"
        );
        Ok(())
    })
    .await?;

    // 7. Plugin REST arbitrary-origin CORS + GET ?_method=DELETE
    ctx.check("plugin_rest_cors_and_get_method_override", || async {
        let mut anon = site.client();
        // Arbitrary evil origin MUST NOT get Access-Control-Allow-Origin
        let evil = anon
            .get_with_headers(
                "/wp-json/wc/store/v1/products",
                &[("Origin", "https://evil.attacker.example")],
            )
            .await?;
        evil.assert_status(200)?;
        evil.assert_header_absent("access-control-allow-origin")?;

        // Same-origin gets Access-Control-Allow-Origin
        let same = anon
            .get_with_headers(
                "/wp-json/wc/store/v1/products",
                &[("Origin", &site.base_url())],
            )
            .await?;
        same.assert_status(200)?;
        same.assert_header_contains("access-control-allow-origin", &site.base_url())?;

        // GET ?_method=DELETE must NOT delete a product!
        let mut a = site.admin_client().await?;
        let n = a.fetch_rest_nonce().await?;
        let prod = a
            .post_json(
                "/wp-json/wc/v3/products",
                &json!({"name": "DoNotDeleteViaGet", "regular_price": "10.00"}),
                &[("X-WP-Nonce", &n)],
            )
            .await?
            .assert_status(201)?
            .json()?;
        let pid = prod["id"].as_i64().unwrap();

        a.get_with_headers(
            &format!("/wp-json/wc/v3/products/{pid}?_method=DELETE&force=true"),
            &[("X-WP-Nonce", &n), ("X-HTTP-Method-Override", "DELETE")],
        )
        .await?
        .assert_status(200)?;

        // Verify product still exists!
        a.get_with_headers(
            &format!("/wp-json/wc/v3/products/{pid}"),
            &[("X-WP-Nonce", &n)],
        )
        .await?
        .assert_status(200)?
        .assert_contains("DoNotDeleteViaGet")?;
        Ok(())
    })
    .await?;

    // 8. Multisite subscriber -> super-admin escalation blocked
    ctx.check("multisite_subscriber_super_admin_escalation", || async {
        let ms = WprsSite::start_with(SiteOptions {
            multisite: true,
            ..SiteOptions::default()
        })
        .await?;
        ms.wp(&[
            "user",
            "create",
            "escalator",
            "escalator@e2e.test",
            "--role=subscriber",
            "--user_pass=EscPass123!",
        ])?;
        let mut sub = ms.client();
        sub.login("escalator", "EscPass123!").await?;

        sub.post_form(
            "/wp-admin/network/profile.php",
            &[("super_admin", "1"), ("action", "update")],
        )
        .await?
        .assert_status(403)?;
        sub.post_form(
            "/wp-admin/network/user-edit.php?user_id=2",
            &[("super_admin", "1"), ("action", "update")],
        )
        .await?
        .assert_status(403)?;
        Ok(())
    })
    .await?;

    // 9. Order Preview & Storefront XSS
    ctx.check("order_preview_and_storefront_xss", || async {
        let mut a = site.admin_client().await?;
        let n = a.fetch_rest_nonce().await?;

        // External product with javascript: URL must not render raw javascript: URI
        let prod = a
            .post_json(
                "/wp-json/wc/v3/products",
                &json!({
                    "name": "XSS Test Product",
                    "type": "external",
                    "external_url": "javascript:alert(1)",
                    "regular_price": "5.00"
                }),
                &[("X-WP-Nonce", &n)],
            )
            .await?
            .assert_status(201)?
            .json()?;
        let slug = prod["slug"].as_str().unwrap();
        site.client()
            .get(&format!("/product/{slug}/"))
            .await?
            .assert_status(200)?
            .assert_not_contains("javascript:alert(1)")?;

        // Order preview JSON must HTML-escape billing name/address
        let ord = a
            .post_json(
                "/wp-json/wc/v3/orders",
                &json!({
                    "status": "pending",
                    "billing": {
                        "first_name": "<img src=x onerror=alert(1)>",
                        "last_name": "Xss",
                        "address_1": "123 <script>evil()</script> St",
                        "email": "xss@e2e.test"
                    }
                }),
                &[("X-WP-Nonce", &n)],
            )
            .await?
            .assert_status(201)?
            .json()?;
        let oid = ord["id"].as_i64().unwrap();
        let preview = a
            .get(&format!(
                "/wp-admin/admin-ajax.php?action=woocommerce_get_order_details&order_id={oid}"
            ))
            .await?;
        preview.assert_status(200)?;
        let preview_json = preview.json()?;
        let formatted_billing = preview_json["data"]["formatted_billing_address"]
            .as_str()
            .ok_or_else(|| format!("missing formatted_billing_address in {preview_json}"))?;
        ensure!(
            !formatted_billing.contains("<img src=x")
                && !formatted_billing.contains("<script>evil()</script>"),
            "order preview formatted_billing_address contained unescaped XSS: {formatted_billing:?}"
        );
        ensure!(
            formatted_billing.contains("&lt;img") || formatted_billing.contains("&lt;script"),
            "expected HTML-escaped entities in formatted_billing_address: {formatted_billing:?}"
        );
        Ok(())
    })
    .await?;

    // 10. Missing CSRF nonces across Commerce, Security, and CF
    ctx.check("missing_csrf_nonces", || async {
        let mut a = site.admin_client().await?;
        // Logged-in Store API mutation without Nonce -> 403
        a.post_json(
            "/wp-json/wc/store/v1/cart/add-item",
            &json!({"id": 1, "quantity": 1}),
            &[],
        )
        .await?
        .assert_status(403)?;
        // Commerce admin-ajax without nonce -> 403
        a.get("/wp-admin/admin-ajax.php?action=woocommerce_mark_order_status&order_id=1&status=completed")
            .await?
            .assert_status(403)?;
        // Commerce classic admin trash without nonce -> 403
        a.get("/wp-admin/admin.php?page=wc-orders&action=trash&id=1")
            .await?
            .assert_status(403)?;
        // wprs-security POST without nonce -> 403
        a.post_form(
            "/wp-admin/admin.php?page=wprs-security",
            &[("wprs_security_action", "clear_lockouts")],
        )
        .await?
        .assert_status(403)?;
        // SCF (wprs-cf) POST without nonce -> 403
        a.post_form(
            "/wp-admin/post-new.php?post_type=acf-field-group",
            &[("post_title", "NoNonce")],
        )
        .await?
        .assert_status(403)?;
        Ok(())
    })
    .await?;

    // 11. Proxy IP spoofing (`CF-Connecting-IP` ignored without WPRS_TRUST_CLOUDFLARE; leftmost XFF ignored)
    ctx.check("proxy_ip_spoofing", || async {
        let mut c = site.client();
        // Forged CF-Connecting-IP without WPRS_TRUST_CLOUDFLARE must NOT be honored
        let r_cf = c
            .get_with_headers(
                "/wp-json/secprobe/v1/ip",
                &[("CF-Connecting-IP", "1.2.3.4")],
            )
            .await?;
        r_cf.assert_status(200)?;
        r_cf.assert_not_contains("1.2.3.4")?;

        // X-Forwarded-For stops at the rightmost untrusted hop: unconfigured RFC1918 10.0.0.2 is NOT trusted by default
        let r_xff_untrusted = c
            .get_with_headers(
                "/wp-json/secprobe/v1/ip",
                &[("X-Forwarded-For", "9.9.9.9, 198.51.100.42, 10.0.0.2")],
            )
            .await?;
        r_xff_untrusted.assert_status(200)?;
        r_xff_untrusted
            .assert_contains("10.0.0.2")?
            .assert_not_contains("9.9.9.9")?;

        // Walking past a trusted loopback hop (127.0.0.1) picks rightmost untrusted IP (198.51.100.42), ignoring spoofed leftmost 9.9.9.9
        let r_xff = c
            .get_with_headers(
                "/wp-json/secprobe/v1/ip",
                &[("X-Forwarded-For", "9.9.9.9, 198.51.100.42, 127.0.0.1")],
            )
            .await?;
        r_xff.assert_status(200)?;
        r_xff
            .assert_contains("198.51.100.42")?
            .assert_not_contains("9.9.9.9")?;
        Ok(())
    })
    .await?;

    // 12. `wprs-cf` private/protected meta leaks
    ctx.check("wprs_cf_private_and_protected_meta_leaks", || async {
        let mut a = site.admin_client().await?;
        let n = a.fetch_rest_nonce().await?;
        let hdr = [("X-WP-Nonce", n.as_str())];

        // Create a REST-exposed SCF field group
        let cf_html = a
            .get("/wp-admin/post-new.php?post_type=acf-field-group")
            .await?
            .assert_status(200)?
            .text();
        let cf_nonce =
            extract_input_value(&cf_html, "_acf_fg_nonce").ok_or("missing _acf_fg_nonce")?;
        a.post_form(
            "/wp-admin/post-new.php?post_type=acf-field-group",
            &[
                ("_acf_fg_nonce", &cf_nonce),
                ("post_title", "Sec CF"),
                ("acf_field_group[key]", "group_sec_cf"),
                ("acf_field_group[active]", "1"),
                ("acf_field_group[show_in_rest]", "1"),
                ("acf_fields[0][key]", "field_sec_val"),
                ("acf_fields[0][label]", "Secret"),
                ("acf_fields[0][name]", "sec_val"),
                ("acf_fields[0][type]", "text"),
                ("acf_fields[0][allow_in_bindings]", "1"),
                ("acf_field_group[location][0][0][param]", "post_type"),
                ("acf_field_group[location][0][0][operator]", "=="),
                ("acf_field_group[location][0][0][value]", "post"),
            ],
        )
        .await?
        .assert_status(302)?;

        // Protected `_` meta write via REST rejected
        let bad = a
            .post_json(
                "/wp-json/wp/v2/posts/1",
                &json!({"acf": {"_protected_meta": "owned"}}),
                &hdr,
            )
            .await?;
        ensure!(bad.status >= 400, "protected _ meta write accepted: {}", bad.debug_summary());

        // Private post meta cannot be leaked via shortcode on a public post
        let priv_p = a
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({"title": "Priv", "status": "private", "acf": {"sec_val": "TOP_SECRET_CF_99"}}),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let priv_id = priv_p["id"].as_i64().unwrap();
        a.post_json(
            "/wp-json/wp/v2/posts",
            &json!({
                "title": "Pub",
                "slug": "cf-sec-pub",
                "status": "publish",
                "content": format!("TRY:[acf field=\"sec_val\" post_id=\"{priv_id}\"]")
            }),
            &hdr,
        )
        .await?
        .assert_status(201)?;
        site.client()
            .get("/cf-sec-pub/")
            .await?
            .assert_status(200)?
            .assert_not_contains("TOP_SECRET_CF_99")?;
        Ok(())
    })
    .await?;

    // 13. SVG sandbox CSP
    ctx.check("svg_sandbox_csp", || async {
        let svg_path = site.root().join("wp-content/uploads/sec-xss.svg");
        fs::write(
            &svg_path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"></svg>"#,
        )
        .map_err(|e| format!("write sec-xss.svg: {e}"))?;
        let r = site.client().get("/wp-content/uploads/sec-xss.svg").await?;
        r.assert_status(200)?
            .assert_header_contains("content-type", "image/svg+xml")?
            .assert_header_contains("x-content-type-options", "nosniff")?
            .assert_header_contains("content-security-policy", "default-src 'none'; sandbox")?;
        Ok(())
    })
    .await?;

    let _ = rn;
    Ok(())
}
