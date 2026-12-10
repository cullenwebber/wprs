//! Suite 2: Core Auth, Sessions, Password Reset, Application Passwords, Role
//! Capability Boundaries & Multisite Network Admin Isolation.

use regex::Regex;
use serde_json::json;
use wprs_e2e::client::{
    basic_auth_header, extract_href_containing, extract_input_value, to_request_path,
};
use wprs_e2e::harness::{ADMIN_PASS, ADMIN_USER, SiteOptions, WprsSite};
use wprs_e2e::{E2eResult, SuiteContext, ensure};

pub async fn run(ctx: &SuiteContext) -> E2eResult<()> {
    let site = WprsSite::start().await?;

    // 1. Login, remember-me cookie, tampered HMAC rejection, logout & session invalidation
    ctx.check("login_logout_remember_me_and_cookie_hmac", || async {
        let mut c = site.client();
        let login_resp = c
            .login_at("/wp-login.php", ADMIN_USER, ADMIN_PASS, true)
            .await?;
        // Remember-me cookie should include a max-age/expires attribute in Set-Cookie
        let set_cookies = login_resp.headers_all("set-cookie");
        ensure!(
            set_cookies
                .iter()
                .any(|h| h.to_ascii_lowercase().contains("expires=")),
            "remember-me login did not emit persistent Expires cookie: {set_cookies:?}"
        );

        // Authenticated dashboard works
        let dash = c.get("/wp-admin/").await?;
        dash.assert_status(200)?.assert_contains("Dashboard")?;

        // Snapshot cookies before logout so we can verify session invalidation after logout
        let saved_cookies = c.cookies.clone();

        // Tamper HMAC in auth cookie -> must be rejected (302 to wp-login.php)
        let mut tampered = site.client();
        for key in saved_cookies.keys() {
            let val = saved_cookies.get(key).unwrap_or("");
            if key.starts_with("wordpress_") && key != "wordpress_test_cookie" {
                tampered.cookies.set(key, format!("{val}TAMPERED"));
            } else {
                tampered.cookies.set(key, val);
            }
        }
        let bad = tampered.get("/wp-admin/").await?;
        bad.assert_status(302)?;
        ensure!(
            bad.location().unwrap_or("").contains("wp-login.php"),
            "tampered cookie did not redirect to login: {:?}",
            bad.location()
        );

        // Logout with real logout nonce from dashboard toolbar
        let logout_href = extract_href_containing(&dash.text(), "action=logout")
            .ok_or("could not find logout link on dashboard")?;
        let out = c.get(&to_request_path(&logout_href)).await?;
        out.assert_status(302)?;

        // Replaying the pre-logout cookie must now fail because the session token was destroyed
        let mut replayed = site.client();
        replayed.cookies = saved_cookies;
        let after = replayed.get("/wp-admin/").await?;
        after.assert_status(302)?;
        ensure!(
            after.location().unwrap_or("").contains("wp-login.php"),
            "replayed post-logout session cookie was unexpectedly accepted"
        );
        Ok(())
    })
    .await?;

    // 2. Password reset flow via mail log
    ctx.check("password_reset_flow", || async {
        // Create a dedicated user to reset
        let mut admin = site.admin_client().await?;
        let nonce = admin.fetch_rest_nonce().await?;
        let u = admin
            .post_json(
                "/wp-json/wp/v2/users",
                &json!({
                    "username": "resetuser",
                    "email": "resetuser@e2e.test",
                    "password": "OldPassword123!",
                    "roles": ["subscriber"],
                }),
                &[("X-WP-Nonce", &nonce)],
            )
            .await?;
        u.assert_status(201)?;

        let mut c = site.client();
        let lp = c
            .post_form(
                "/wp-login.php?action=lostpassword",
                &[("user_login", "resetuser")],
            )
            .await?;
        lp.assert_status(302)?;
        ensure!(
            lp.location().unwrap_or("").contains("checkemail=confirm"),
            "lostpassword redirect unexpected: {:?}",
            lp.location()
        );

        let mails = site.read_mail_log()?;
        let reset_msg = mails
            .iter()
            .rev()
            .find(|m| {
                m["to"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|t| t.as_str() == Some("resetuser@e2e.test")))
            })
            .ok_or("password reset email not found in mail.jsonl")?;
        let body = reset_msg["message"]
            .as_str()
            .ok_or("mail entry missing message string")?;
        let re = Regex::new(r"https?://[^\s<>]+/wp-login\.php\?[^\s<>]+").expect("regex");
        let reset_url = re
            .find(body)
            .map(|m| wprs_e2e::client::html_unescape(m.as_str()))
            .ok_or_else(|| format!("reset link not found in email:\n{body}"))?;
        let parsed = url::Url::parse(&reset_url)
            .map_err(|e| format!("invalid reset url {reset_url:?}: {e}"))?;
        let mut rp_key = String::new();
        let mut rp_login = String::new();
        for (k, v) in parsed.query_pairs() {
            if k == "key" {
                rp_key = v.into_owned();
            } else if k == "login" {
                rp_login = v.into_owned();
            }
        }
        ensure!(
            !rp_key.is_empty() && !rp_login.is_empty(),
            "reset URL missing key/login: {reset_url}"
        );

        // Step 2: GET rp link sets wp-resetpass cookie and 302s to clean ?action=rp
        let r1 = c
            .get(&format!(
                "/wp-login.php?action=rp&key={rp_key}&login={rp_login}"
            ))
            .await?;
        r1.assert_status(302)?;
        let r2 = c.get("/wp-login.php?action=rp").await?;
        r2.assert_status(200)?;
        let form_key =
            extract_input_value(&r2.text(), "rp_key").unwrap_or_else(|| rp_key.to_string());

        // Step 3: POST new password
        let r3 = c
            .post_form(
                "/wp-login.php?action=resetpass",
                &[
                    ("rp_key", &form_key),
                    ("pass1", "BrandNewPass999!"),
                    ("pass2", "BrandNewPass999!"),
                ],
            )
            .await?;
        r3.assert_status(200)?
            .assert_contains("Your password has been reset")?;

        // Step 4: Verify old password fails and new password succeeds
        let mut c2 = site.client();
        c2.get("/wp-login.php").await?.assert_status(200)?;
        let old_try = c2
            .post_form(
                "/wp-login.php",
                &[
                    ("log", "resetuser"),
                    ("pwd", "OldPassword123!"),
                    ("testcookie", "1"),
                ],
            )
            .await?;
        old_try.assert_status(200)?;
        c2.login("resetuser", "BrandNewPass999!").await?;
        Ok(())
    })
    .await?;

    // 3. Application Passwords: create, authenticate via Basic Auth, introspect, revoke
    ctx.check("application_passwords_lifecycle", || async {
        let mut admin = site.admin_client().await?;
        let nonce = admin.fetch_rest_nonce().await?;
        let created = admin
            .post_json(
                "/wp-json/wp/v2/users/me/application-passwords",
                &json!({"name": "E2E Automation"}),
                &[("X-WP-Nonce", &nonce)],
            )
            .await?;
        created.assert_status(201)?;
        let cj = created.json()?;
        let uuid = cj["uuid"].as_str().ok_or("missing app password uuid")?;
        let password = cj["password"]
            .as_str()
            .ok_or("missing plaintext app password")?;

        // Authenticate anonymously via HTTP Basic Auth (no cookie, no nonce)
        let auth_hdr = basic_auth_header(ADMIN_USER, password);
        let mut basic_client = site.client();
        let introspect = basic_client
            .get_with_headers(
                "/wp-json/wp/v2/users/me/application-passwords/introspect",
                &[("Authorization", &auth_hdr)],
            )
            .await?;
        introspect.assert_status(200)?;
        ensure!(
            introspect.json()?["uuid"].as_str() == Some(uuid),
            "introspect returned wrong uuid"
        );

        let settings = basic_client
            .get_with_headers("/wp-json/wp/v2/settings", &[("Authorization", &auth_hdr)])
            .await?;
        settings.assert_status(200)?;

        // Revoke application password
        let del = admin
            .delete_with_headers(
                &format!("/wp-json/wp/v2/users/me/application-passwords/{uuid}"),
                &[("X-WP-Nonce", &nonce)],
            )
            .await?;
        del.assert_status(200)?;

        // Revoked password must now be rejected (401)
        let after = basic_client
            .get_with_headers("/wp-json/wp/v2/settings", &[("Authorization", &auth_hdr)])
            .await?;
        after.assert_status(401)?;
        Ok(())
    })
    .await?;

    // 4. Role capability boundaries (Subscriber vs Contributor vs Author vs Editor vs Admin)
    ctx.check("role_capability_boundaries", || async {
        let mut admin = site.admin_client().await?;
        let admin_nonce = admin.fetch_rest_nonce().await?;

        // Admin creates a post to test edit_others_posts boundaries
        let admin_post = admin
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({"title": "Admin Owned Post", "content": "Owned by admin", "status": "publish"}),
                &[("X-WP-Nonce", &admin_nonce)],
            )
            .await?;
        admin_post.assert_status(201)?;
        let admin_post_id = admin_post.json()?["id"].as_i64().ok_or("missing post id")?;

        for (user, role) in [
            ("role_sub", "subscriber"),
            ("role_contrib", "contributor"),
            ("role_author", "author"),
            ("role_editor", "editor"),
        ] {
            let r = admin
                .post_json(
                    "/wp-json/wp/v2/users",
                    &json!({
                        "username": user,
                        "email": format!("{user}@e2e.test"),
                        "password": "RolePass123!",
                        "roles": [role],
                    }),
                    &[("X-WP-Nonce", &admin_nonce)],
                )
                .await?;
            r.assert_status(201)?;
        }

        // Helper to fetch REST nonce for a role user (use profile.php or application password)
        async fn login_with_app_pass(
            site: &WprsSite,
            admin: &mut wprs_e2e::client::HttpClient,
            admin_nonce: &str,
            username: &str,
        ) -> E2eResult<(wprs_e2e::client::HttpClient, String)> {
            let users = admin
                .get_with_headers(
                    &format!("/wp-json/wp/v2/users?search={username}&context=edit"),
                    &[("X-WP-Nonce", admin_nonce)],
                )
                .await?
                .assert_status(200)?
                .json()?;
            let uid = users[0]["id"].as_i64().ok_or("missing user id")?;
            let ap = admin
                .post_json(
                    &format!("/wp-json/wp/v2/users/{uid}/application-passwords"),
                    &json!({"name": "role-test"}),
                    &[("X-WP-Nonce", admin_nonce)],
                )
                .await?
                .assert_status(201)?
                .json()?;
            let pw = ap["password"].as_str().ok_or("missing app pw")?;
            let mut c = site.client();
            c.login(username, "RolePass123!").await?;
            Ok((c, basic_auth_header(username, pw)))
        }

        // Subscriber: cannot create posts, cannot open options-general.php
        let (mut sub_c, sub_auth) = login_with_app_pass(&site, &mut admin, &admin_nonce, "role_sub").await?;
        sub_c.get("/wp-admin/options-general.php").await?.assert_status(403)?;
        site.client()
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({"title": "Sub Post", "status": "draft"}),
                &[("Authorization", &sub_auth)],
            )
            .await?
            .assert_status(403)?;

        // Contributor: can create draft, CANNOT publish
        let (_contrib_c, contrib_auth) =
            login_with_app_pass(&site, &mut admin, &admin_nonce, "role_contrib").await?;
        site.client()
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({"title": "Contrib Draft", "status": "draft"}),
                &[("Authorization", &contrib_auth)],
            )
            .await?
            .assert_status(201)?;
        site.client()
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({"title": "Contrib Publish", "status": "publish"}),
                &[("Authorization", &contrib_auth)],
            )
            .await?
            .assert_status(403)?;

        // Author: can publish own post, CANNOT edit Admin's post
        let (_author_c, author_auth) =
            login_with_app_pass(&site, &mut admin, &admin_nonce, "role_author").await?;
        site.client()
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({"title": "Author Publish", "status": "publish"}),
                &[("Authorization", &author_auth)],
            )
            .await?
            .assert_status(201)?;
        site.client()
            .post_json(
                &format!("/wp-json/wp/v2/posts/{admin_post_id}"),
                &json!({"title": "Author Hijack"}),
                &[("Authorization", &author_auth)],
            )
            .await?
            .assert_status(403)?;

        // Editor: CAN edit Admin's post, CANNOT read/write settings
        let (_editor_c, editor_auth) =
            login_with_app_pass(&site, &mut admin, &admin_nonce, "role_editor").await?;
        site.client()
            .post_json(
                &format!("/wp-json/wp/v2/posts/{admin_post_id}"),
                &json!({"title": "Editor Updated Post"}),
                &[("Authorization", &editor_auth)],
            )
            .await?
            .assert_status(200)?;
        site.client()
            .get_with_headers("/wp-json/wp/v2/settings", &[("Authorization", &editor_auth)])
            .await?
            .assert_status(403)?;

        // Admin: CAN read settings
        admin
            .get_with_headers("/wp-json/wp/v2/settings", &[("X-WP-Nonce", &admin_nonce)])
            .await?
            .assert_status(200)?;

        Ok(())
    })
    .await?;

    // 5. Multisite network admin isolation
    ctx.check("multisite_network_admin_isolation", || async {
        let ms_site = WprsSite::start_with(SiteOptions {
            title: "Multisite E2E".to_string(),
            multisite: true,
            ..SiteOptions::default()
        })
        .await?;

        // Super admin accesses network admin screens
        let mut super_admin = ms_site.admin_client().await?;
        for path in [
            "/wp-admin/network/",
            "/wp-admin/network/sites.php",
            "/wp-admin/network/users.php",
            "/wp-admin/network/settings.php",
        ] {
            super_admin.get(path).await?.assert_status(200)?;
        }

        // Create a sub-site via CLI and verify it serves
        ms_site.wp(&[
            "site",
            "create",
            "--slug=subblog",
            "--title=Sub Blog E2E",
            "--email=admin@e2e.test",
        ])?;
        ms_site
            .client()
            .get("/subblog/")
            .await?
            .assert_status(200)?
            .assert_contains("Sub Blog E2E")?;

        // Create a non-super-admin subscriber and verify network admin is 403
        ms_site.wp(&[
            "user",
            "create",
            "netuser",
            "netuser@e2e.test",
            "--role=subscriber",
            "--user_pass=NetPass123!",
        ])?;
        let mut net_sub = ms_site.client();
        net_sub.login("netuser", "NetPass123!").await?;
        for path in [
            "/wp-admin/network/",
            "/wp-admin/network/sites.php",
            "/wp-admin/network/users.php",
            "/wp-admin/network/settings.php",
        ] {
            net_sub.get(path).await?.assert_status(403)?;
        }
        Ok(())
    })
    .await?;

    Ok(())
}
