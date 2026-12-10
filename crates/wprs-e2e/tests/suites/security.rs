//! Suite 8: `wprs-security` Plugin — Admin Settings UI, Security Response
//! Headers, Login Brute-Force Lockout & Unlock (`wp-login.php` & `xmlrpc.php`),
//! Author Enumeration Blocking (including forged cookie bypass test), XML-RPC
//! Disable Toggle & Custom Login Slug.

use wprs_e2e::client::extract_input_value;
use wprs_e2e::harness::{ADMIN_PASS, ADMIN_USER, WprsSite};
use wprs_e2e::{E2eResult, SuiteContext, ensure};

pub async fn run(ctx: &SuiteContext) -> E2eResult<()> {
    let site = WprsSite::start().await?;
    site.wp(&["plugin", "activate", "wprs-security"])?;

    // 1. Admin Settings UI + CSRF nonce + Security response headers
    ctx.check("admin_settings_and_security_headers", || async {
        let mut a = site.admin_client().await?;
        let page = a.get("/wp-admin/admin.php?page=wprs-security").await?;
        page.assert_status(200)?
            .assert_contains("wprs_security_nonce")?;

        // Security response headers present on responses by default
        let home = site.client().get("/").await?;
        home.assert_status(200)?;
        home.assert_header_contains("x-content-type-options", "nosniff")?
            .assert_header_contains("x-frame-options", "SAMEORIGIN")?
            .assert_header_contains("referrer-policy", "strict-origin-when-cross-origin")?
            .assert_header_contains("permissions-policy", "camera=()")?;

        // Missing CSRF nonce -> 403
        a.post_form(
            "/wp-admin/admin.php?page=wprs-security",
            &[("wprs_security_action", "save_settings")],
        )
        .await?
        .assert_status(403)?;

        let _ = page;
        Ok(())
    })
    .await?;

    // 2. Author enumeration blocking (`/?author=1`, forged cookie bypass, REST `/wp/v2/users`)
    ctx.check("author_enumeration_and_forged_cookie_bypass", || async {
        // Anonymous `/?author=1` -> 404
        site.client().get("/?author=1").await?.assert_status(404)?;

        // Forged `wordpress_logged_in_*` cookie MUST STILL get 404
        let mut forged = site.client();
        forged
            .get_with_headers(
                "/?author=1",
                &[(
                    "Cookie",
                    "wordpress_logged_in_deadbeef1234567890abcdef12345678=admin%7C9999999999%7Ctok%7Cbadhmac",
                )],
            )
            .await?
            .assert_status(404)?;

        // Unauthenticated REST `/wp-json/wp/v2/users` -> 401
        site.client()
            .get("/wp-json/wp/v2/users")
            .await?
            .assert_status(401)?;

        // Authenticated admin CAN access `/?author=1` (302 canonical redirect or 200)
        let mut a = site.admin_client().await?;
        let auth_r = a.get("/?author=1").await?;
        auth_r.assert_status_in(&[200, 301, 302])?;
        Ok(())
    })
    .await?;

    // 3. XML-RPC disable toggle (403 by default, 200 when disabled)
    ctx.check("xmlrpc_disable_toggle", || async {
        // Default disable_xmlrpc = true -> 403
        site.client()
            .get("/xmlrpc.php?rsd")
            .await?
            .assert_status(403)?
            .assert_contains("XML-RPC services are disabled")?;

        let mut a = site.admin_client().await?;
        let html = a
            .get("/wp-admin/admin.php?page=wprs-security")
            .await?
            .assert_status(200)?
            .text();
        let nonce = extract_input_value(&html, "wprs_security_nonce")
            .ok_or("missing wprs_security_nonce")?;

        // Disable XML-RPC blocking (omit disable_xmlrpc checkbox), set max_login_attempts=3
        a.post_form(
            "/wp-admin/admin.php?page=wprs-security",
            &[
                ("wprs_security_nonce", &nonce),
                ("wprs_security_action", "save_settings"),
                ("block_rest_user_enum", "1"),
                ("block_author_enum", "1"),
                ("generic_login_errors", "1"),
                ("security_headers", "1"),
                ("rate_limit_enabled", "1"),
                ("max_login_attempts", "3"),
                ("attempt_window_mins", "15"),
                ("lockout_duration_mins", "30"),
            ],
        )
        .await?
        .assert_status(302)?;

        // Now XML-RPC RSD works (200)
        site.client()
            .get("/xmlrpc.php?rsd")
            .await?
            .assert_status(200)?
            .assert_contains("<rsd")?;
        Ok(())
    })
    .await?;

    // 4. Login brute-force lockout & admin IP unlock (`wp-login.php`)
    ctx.check("bruteforce_lockout_and_unlock", || async {
        // Use a dedicated client IP via rightmost X-Forwarded-For (trusted loopback peer)
        let victim_ip = "198.51.100.77";
        let mut attacker = site.client();

        let mut saw_generic = false;
        let mut locked = false;
        for _ in 0..4 {
            let r = attacker
                .post_form_with_headers(
                    "/wp-login.php",
                    &[
                        ("log", ADMIN_USER),
                        ("pwd", "WrongPassword123"),
                        ("wp-submit", "Log In"),
                    ],
                    &[("X-Forwarded-For", victim_ip)],
                )
                .await?;
            r.assert_status(200)?;
            let body = r.text();
            if body.contains("Invalid username or password.") {
                saw_generic = true;
            }
            if body.contains("Too many failed login attempts") {
                locked = true;
                break;
            }
        }
        ensure!(saw_generic, "expected generic login error message");
        ensure!(locked, "expected brute-force lockout after 3 failures");

        // Even with the RIGHT password, locked IP must remain blocked
        let blocked_good = attacker
            .post_form_with_headers(
                "/wp-login.php",
                &[
                    ("log", ADMIN_USER),
                    ("pwd", ADMIN_PASS),
                    ("wp-submit", "Log In"),
                ],
                &[("X-Forwarded-For", victim_ip)],
            )
            .await?;
        blocked_good.assert_status(200)?;
        blocked_good.assert_contains("Too many failed login attempts")?;

        // Admin unlocks that IP via Security admin screen
        let mut a = site.admin_client().await?;
        let html = a
            .get("/wp-admin/admin.php?page=wprs-security")
            .await?
            .assert_status(200)?
            .text();
        let nonce = extract_input_value(&html, "wprs_security_nonce")
            .ok_or("missing wprs_security_nonce")?;
        a.post_form(
            "/wp-admin/admin.php?page=wprs-security",
            &[
                ("wprs_security_nonce", &nonce),
                ("wprs_security_action", "unlock_ip"),
                ("ip", victim_ip),
            ],
        )
        .await?
        .assert_status(302)?;

        // Unlocked IP can now log in successfully
        let unlocked_login = attacker
            .post_form_with_headers(
                "/wp-login.php",
                &[
                    ("log", ADMIN_USER),
                    ("pwd", ADMIN_PASS),
                    ("wp-submit", "Log In"),
                ],
                &[("X-Forwarded-For", victim_ip)],
            )
            .await?;
        unlocked_login.assert_status(302)?;
        Ok(())
    })
    .await?;

    // 5. Custom login slug
    ctx.check("custom_login_slug", || async {
        let mut a = site.admin_client().await?;
        let html = a
            .get("/wp-admin/admin.php?page=wprs-security")
            .await?
            .assert_status(200)?
            .text();
        let nonce = extract_input_value(&html, "wprs_security_nonce")
            .ok_or("missing wprs_security_nonce")?;

        a.post_form(
            "/wp-admin/admin.php?page=wprs-security",
            &[
                ("wprs_security_nonce", &nonce),
                ("wprs_security_action", "save_settings"),
                ("custom_login_slug", "vault-entry-99"),
                ("disable_xmlrpc", "1"),
                ("block_rest_user_enum", "1"),
                ("block_author_enum", "1"),
                ("generic_login_errors", "1"),
                ("security_headers", "1"),
                ("rate_limit_enabled", "1"),
                ("max_login_attempts", "5"),
                ("attempt_window_mins", "15"),
                ("lockout_duration_mins", "30"),
            ],
        )
        .await?
        .assert_status(302)?;

        // /wp-login.php and anonymous /wp-admin/ now return 404
        let mut anon = site.client();
        anon.get("/wp-login.php").await?.assert_status(404)?;
        anon.get("/wp-admin/").await?.assert_status(404)?;
        anon.get("/wp-admin/options-general.php")
            .await?
            .assert_status(404)?;

        // Custom login slug serves login page and authenticates cleanly
        let mut custom = site.client();
        custom
            .login_at("/vault-entry-99", ADMIN_USER, ADMIN_PASS, false)
            .await?;
        custom.get("/wp-admin/").await?.assert_status(200)?;

        Ok(())
    })
    .await?;

    Ok(())
}
