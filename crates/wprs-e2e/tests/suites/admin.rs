//! Suite 3: Core WP-Admin Screens, Form+Nonce CRUD Lifecycles, admin-ajax.php,
//! admin-post.php & Media Upload/Delete.

use wprs_e2e::client::{MultipartFile, extract_input_value};
use wprs_e2e::harness::WprsSite;
use wprs_e2e::{E2eResult, SuiteContext, ensure};

/// Minimal valid 1x1 red PNG image (67 bytes).
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

pub async fn run(ctx: &SuiteContext) -> E2eResult<()> {
    let site = WprsSite::start().await?;

    // 1. All major admin screens return 200 for admin and 302 redirect for anonymous
    ctx.check("all_major_admin_screens", || async {
        let block_theme_screens = [
            "/wp-admin/index.php",
            "/wp-admin/edit.php",
            "/wp-admin/post-new.php",
            "/wp-admin/post.php?post=1&action=edit",
            "/wp-admin/upload.php",
            "/wp-admin/edit-comments.php",
            "/wp-admin/edit-tags.php?taxonomy=category",
            "/wp-admin/edit-tags.php?taxonomy=post_tag",
            "/wp-admin/users.php",
            "/wp-admin/user-new.php",
            "/wp-admin/profile.php",
            "/wp-admin/themes.php",
            "/wp-admin/customize.php",
            "/wp-admin/plugins.php",
            "/wp-admin/tools.php",
            "/wp-admin/export.php",
            "/wp-admin/options-general.php",
            "/wp-admin/options-writing.php",
            "/wp-admin/options-reading.php",
            "/wp-admin/options-discussion.php",
            "/wp-admin/options-media.php",
            "/wp-admin/options-permalink.php",
            "/wp-admin/options-privacy.php",
            "/wp-admin/site-health.php",
            "/wp-admin/update-core.php",
        ];

        let mut anon = site.client();
        let anon_r = anon.get("/wp-admin/index.php").await?;
        anon_r.assert_status(302)?;
        ensure!(
            anon_r.location().unwrap_or("").contains("wp-login.php"),
            "anonymous /wp-admin/ did not redirect to login"
        );

        let mut a = site.admin_client().await?;
        for path in block_theme_screens {
            let r = a.get(path).await?;
            r.assert_status(200)?;
            ensure!(
                !r.body.is_empty(),
                "admin screen {path} returned empty body"
            );
        }

        // Classic-theme screens (nav-menus.php & widgets.php require a classic theme activated via HTTP)
        let themes_html = a
            .get("/wp-admin/themes.php")
            .await?
            .assert_status(200)?
            .text();
        if let Some(href) = wprs_e2e::client::extract_href_containing(
            &themes_html,
            "action=activate&stylesheet=twentytwentyone",
        ) {
            let p = wprs_e2e::client::to_request_path(&href);
            let p = if p.starts_with('/') {
                p
            } else {
                format!("/wp-admin/{p}")
            };
            a.get(&p).await?.assert_status(302)?;
        }
        for path in [
            "/wp-admin/nav-menus.php?action=edit&menu=0",
            "/wp-admin/widgets.php",
        ] {
            let r = a.get(path).await?;
            r.assert_status(200)?;
            ensure!(
                !r.body.is_empty(),
                "classic admin screen {path} returned empty body"
            );
        }
        let themes_html2 = a
            .get("/wp-admin/themes.php")
            .await?
            .assert_status(200)?
            .text();
        if let Some(href) = wprs_e2e::client::extract_href_containing(
            &themes_html2,
            "action=activate&stylesheet=twentytwentyfive",
        ) {
            let p = wprs_e2e::client::to_request_path(&href);
            let p = if p.starts_with('/') {
                p
            } else {
                format!("/wp-admin/{p}")
            };
            a.get(&p).await?.assert_status(302)?;
        }
        Ok(())
    })
    .await?;

    // 2. Full CRUD lifecycles via admin forms + nonces
    ctx.check("admin_form_nonce_crud_lifecycles", || async {
        let mut a = site.admin_client().await?;

        // A. Update General Settings (blogname) via options.php
        let opts_html = a
            .get("/wp-admin/options-general.php")
            .await?
            .assert_status(200)?
            .text();
        let opts_nonce = extract_input_value(&opts_html, "_wpnonce")
            .ok_or("missing _wpnonce on options-general.php")?;
        // Missing nonce must fail 403
        a.post_form(
            "/wp-admin/options.php",
            &[
                ("option_page", "general"),
                ("action", "update"),
                ("blogname", "Should Not Save"),
            ],
        )
        .await?
        .assert_status(403)?;

        let base_url = site.base_url();
        let save_opts = a
            .post_form(
                "/wp-admin/options.php",
                &[
                    ("option_page", "general"),
                    ("action", "update"),
                    ("_wpnonce", &opts_nonce),
                    ("blogname", "WPRS Renamed Title"),
                    ("blogdescription", "Updated via E2E form"),
                    ("siteurl", &base_url),
                    ("home", &base_url),
                    ("new_admin_email", "admin@e2e.test"),
                    ("default_role", "subscriber"),
                    ("date_format", "F j, Y"),
                    ("time_format", "g:i a"),
                    ("start_of_week", "1"),
                    ("gmt_offset", "0"),
                    ("timezone_string", ""),
                    ("WPLANG", ""),
                    ("site_icon", "0"),
                ],
            )
            .await?;
        save_opts.assert_status(302)?;
        let home_r = site.client().get("/").await?;
        if home_r.status != 200 {
            return Err(format!(
                "GET / after options.php save returned {}:\n{}\n--- serve.log ---\n{}",
                home_r.status,
                home_r.debug_summary(),
                site.server_log_tail()
            ));
        }
        home_r.assert_contains("WPRS Renamed Title")?;

        // B. Create a category via edit-tags.php form
        let tags_html = a
            .get("/wp-admin/edit-tags.php?taxonomy=category")
            .await?
            .assert_status(200)?
            .text();
        let tag_nonce = extract_input_value(&tags_html, "_wpnonce_add-tag")
            .ok_or("missing _wpnonce_add-tag on edit-tags.php")?;
        let add_cat = a
            .post_form(
                "/wp-admin/edit-tags.php",
                &[
                    ("action", "add-tag"),
                    ("taxonomy", "category"),
                    ("post_type", "post"),
                    ("_wpnonce_add-tag", &tag_nonce),
                    ("tag-name", "Admin Form Category"),
                    ("slug", "admin-form-category"),
                ],
            )
            .await?;
        add_cat.assert_status(302)?;
        a.get("/wp-admin/edit-tags.php?taxonomy=category")
            .await?
            .assert_status(200)?
            .assert_contains("Admin Form Category")?;

        // C. Save a Quick Draft via post.php form from Dashboard
        let dash_html = a
            .get("/wp-admin/index.php")
            .await?
            .assert_status(200)?
            .text();
        let qd_id = extract_input_value(&dash_html, "post_ID")
            .ok_or("missing Quick Draft post_ID on dashboard")?;
        let qd_nonce = extract_input_value(&dash_html, "_wpnonce")
            .ok_or("missing Quick Draft _wpnonce on dashboard")?;
        let save_qd = a
            .post_form(
                "/wp-admin/post.php",
                &[
                    ("action", "post-quickdraft-save"),
                    ("post_ID", &qd_id),
                    ("post_type", "post"),
                    ("_wpnonce", &qd_nonce),
                    ("post_title", "Quick Draft From Admin Form"),
                    ("content", "Quick draft body saved via post.php"),
                ],
            )
            .await?;
        save_qd.assert_status(200)?;
        a.get("/wp-admin/edit.php")
            .await?
            .assert_status(200)?
            .assert_contains("Quick Draft From Admin Form")?;

        // D. Create user via user-new.php form
        let unew_html = a
            .get("/wp-admin/user-new.php")
            .await?
            .assert_status(200)?
            .text();
        let unew_nonce = extract_input_value(&unew_html, "_wpnonce_create-user")
            .ok_or("missing _wpnonce_create-user on user-new.php")?;
        let create_u = a
            .post_form(
                "/wp-admin/user-new.php",
                &[
                    ("action", "createuser"),
                    ("_wpnonce_create-user", &unew_nonce),
                    ("user_login", "formcreateduser"),
                    ("email", "formcreated@e2e.test"),
                    ("pass1", "FormUserPass123!"),
                    ("pass2", "FormUserPass123!"),
                    ("role", "author"),
                ],
            )
            .await?;
        create_u.assert_status(302)?;
        a.get("/wp-admin/users.php")
            .await?
            .assert_status(200)?
            .assert_contains("formcreateduser")?;

        Ok(())
    })
    .await?;

    // 3. admin-ajax.php & admin-post.php
    ctx.check("admin_ajax_and_admin_post", || async {
        let mut a = site.admin_client().await?;
        let mut anon = site.client();

        // Missing action -> 400 "0"
        anon.get("/wp-admin/admin-ajax.php")
            .await?
            .assert_status(400)?
            .assert_contains("0")?;

        // Logged-in check
        a.get("/wp-admin/admin-ajax.php?action=logged-in")
            .await?
            .assert_status(200)?
            .assert_contains("1")?;

        // Generate password (nopriv + auth)
        let gp = a
            .post_form(
                "/wp-admin/admin-ajax.php",
                &[("action", "generate-password")],
            )
            .await?;
        gp.assert_status(200)?;
        ensure!(
            gp.json()?["success"].as_bool() == Some(true),
            "generate-password failed: {}",
            gp.text()
        );

        // Heartbeat POST with heartbeatSettings nonce
        let dash = a
            .get("/wp-admin/index.php")
            .await?
            .assert_status(200)?
            .text();
        let hb_nonce = dash
            .find("heartbeatSettings")
            .and_then(|pos| {
                let tail = &dash[pos..];
                regex::Regex::new(r#""nonce"\s*:\s*"([^"]+)""#)
                    .ok()?
                    .captures(tail)
                    .map(|c| c[1].to_string())
            })
            .ok_or("missing heartbeatSettings nonce on dashboard")?;
        let hb = a
            .post_form(
                "/wp-admin/admin-ajax.php",
                &[
                    ("action", "heartbeat"),
                    ("_nonce", &hb_nonce),
                    ("screen_id", "dashboard"),
                ],
            )
            .await?;
        hb.assert_status(200)?;
        ensure!(
            hb.json()?.get("server_time").is_some(),
            "heartbeat missing server_time: {}",
            hb.text()
        );

        // query-attachments
        let qa = a
            .post_form(
                "/wp-admin/admin-ajax.php",
                &[("action", "query-attachments")],
            )
            .await?;
        qa.assert_status(200)?;
        ensure!(
            qa.json()?["success"].as_bool() == Some(true),
            "query-attachments failed"
        );

        // Bad nonce on protected ajax action (add-tag) -> 403 "-1"
        a.post_form(
            "/wp-admin/admin-ajax.php",
            &[
                ("action", "add-tag"),
                ("taxonomy", "category"),
                ("tag-name", "NoNonceCat"),
                ("_wpnonce_add-tag", "invalid_nonce"),
            ],
        )
        .await?
        .assert_status(403)?;

        // admin-post.php: empty action -> 200; unknown action -> 400 wp_die (WordPress behavior)
        a.get("/wp-admin/admin-post.php")
            .await?
            .assert_status(200)?;
        a.get("/wp-admin/admin-post.php?action=e2e_unregistered")
            .await?
            .assert_status(400)?;
        a.post_form(
            "/wp-admin/admin-post.php",
            &[("action", "e2e_unregistered")],
        )
        .await?
        .assert_status(400)?;
        Ok(())
    })
    .await?;

    // 4. Media upload via async-upload.php & permanent delete via REST
    ctx.check("media_upload_and_delete", || async {
        let mut a = site.admin_client().await?;
        let media_html = a
            .get("/wp-admin/media-new.php")
            .await?
            .assert_status(200)?
            .text();
        let media_nonce = extract_input_value(&media_html, "_wpnonce")
            .ok_or("missing _wpnonce on media-new.php")?;

        let up = a
            .post_multipart(
                "/wp-admin/async-upload.php",
                &[("_wpnonce", &media_nonce), ("action", "upload-attachment")],
                &[MultipartFile {
                    field_name: "async-upload",
                    filename: "e2e-pixel.png",
                    content_type: "image/png",
                    bytes: TINY_PNG,
                }],
                &[],
            )
            .await?;
        up.assert_status(200)?;
        let uj = up.json()?;
        ensure!(
            uj["success"].as_bool() == Some(true),
            "media upload failed: {uj}"
        );
        let attachment_id = uj["data"]["id"].as_i64().ok_or("missing attachment id")?;
        let media_url = uj["data"]["url"].as_str().ok_or("missing attachment url")?;

        // Uploaded asset must be publicly served
        let rel_path = wprs_e2e::client::to_request_path(media_url);
        let served = site.client().get(&rel_path).await?;
        served
            .assert_status(200)?
            .assert_header_contains("content-type", "image/png")?;

        // Delete attachment via REST
        let rest_nonce = a.fetch_rest_nonce().await?;
        a.delete_with_headers(
            &format!("/wp-json/wp/v2/media/{attachment_id}?force=true"),
            &[("X-WP-Nonce", &rest_nonce)],
        )
        .await?
        .assert_status(200)?;

        // File should be gone after force delete
        site.client().get(&rel_path).await?.assert_status(404)?;
        Ok(())
    })
    .await?;

    // Switching the site address to HTTPS rewrites old http links in content
    ctx.check("https_switch_rewrites_old_home_links", || async {
        let mut own = WprsSite::start().await?;
        let http = own.base_url();
        let https = http.replacen("http://", "https://", 1);
        own.wp(&[
            "post",
            "create",
            "--post_status=publish",
            "--post_name=linked",
            "--post_title=Linked",
            &format!("--post_content=<p><a href=\"{http}/about\">about</a></p>"),
        ])?;
        own.wp(&["option", "update", "fresh_site", "0"])?;
        own.wp(&["option", "update", "siteurl", &https])?;
        own.wp(&["option", "update", "home", &https])?;
        own.restart().await?;
        let mut c = own.client();
        c.get("/linked/")
            .await?
            .assert_status(200)?
            .assert_contains(&format!("{https}/about"))?
            .assert_not_contains(&format!("{http}/about"))?;
        c.get("/feed/")
            .await?
            .assert_status(200)?
            .assert_contains(&format!("{https}/about"))?;

        // General Settings records the switch too
        own.wp(&["option", "update", "home", &http])?;
        own.wp(&["option", "update", "siteurl", &http])?;
        own.restart().await?;
        let flag =
            "SELECT option_value FROM wp_options WHERE option_name = 'https_migration_required'";
        ensure!(
            own.sqlite_query_string(flag)?.is_none(),
            "https_migration_required should be gone after switching back"
        );
        let mut a = own.admin_client().await?;
        let page = a
            .get("/wp-admin/options-general.php")
            .await?
            .assert_status(200)?
            .text();
        let nonce = extract_input_value(&page, "_wpnonce").ok_or("missing options nonce")?;
        a.post_form(
            "/wp-admin/options.php",
            &[
                ("option_page", "general"),
                ("action", "update"),
                ("_wpnonce", &nonce),
                ("blogname", "WPRS E2E Site"),
                ("siteurl", &http),
                ("home", &https),
                ("new_admin_email", "admin@e2e.test"),
                ("default_role", "subscriber"),
                ("timezone_string", "UTC"),
                ("date_format", "F j, Y"),
                ("time_format", "g:i a"),
                ("start_of_week", "1"),
            ],
        )
        .await?
        .assert_status(302)?;
        ensure!(
            own.sqlite_query_string(flag)?.as_deref() == Some("1"),
            "General Settings did not set https_migration_required"
        );
        Ok(())
    })
    .await?;

    Ok(())
}
