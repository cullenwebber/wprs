//! Suite 5: XML-RPC (`xmlrpc.php`) — system.listMethods, wp.getUsersBlogs,
//! posts/terms/comments CRUD & capability/PII boundaries, pingback SSRF guards,
//! multicall amplification protection, and brute-force rate limiting.

use regex::Regex;
use serde_json::json;
use wprs_e2e::client::extract_input_value;
use wprs_e2e::harness::{ADMIN_PASS, ADMIN_USER, WprsSite};
use wprs_e2e::mock::{MockReply, MockServer};
use wprs_e2e::{E2eResult, SuiteContext, ensure};

async fn xmlrpc_call(
    client: &mut wprs_e2e::client::HttpClient,
    method_name: &str,
    params_xml: &str,
) -> E2eResult<wprs_e2e::client::Response> {
    let body = format!(
        r#"<?xml version="1.0"?><methodCall><methodName>{method_name}</methodName><params>{params_xml}</params></methodCall>"#
    );
    client
        .request(
            "POST",
            "/xmlrpc.php",
            &[("Content-Type", "text/xml; charset=UTF-8")],
            body.as_bytes(),
            false,
        )
        .await
}

fn xml_str(s: &str) -> String {
    format!("<param><value><string>{s}</string></value></param>")
}

fn xml_int(n: i64) -> String {
    format!("<param><value><int>{n}</int></value></param>")
}

pub async fn run(ctx: &SuiteContext) -> E2eResult<()> {
    let site = WprsSite::start().await?;

    // 1. RSD discovery, non-POST 405, system.listMethods, wp.getUsersBlogs
    ctx.check("discovery_list_methods_and_get_users_blogs", || async {
        let mut c = site.client();
        c.get("/xmlrpc.php?rsd")
            .await?
            .assert_status(200)?
            .assert_contains("<rsd")?;
        c.get("/xmlrpc.php").await?.assert_status(405)?;

        let lm = xmlrpc_call(&mut c, "system.listMethods", "").await?;
        lm.assert_status(200)?
            .assert_contains("wp.getUsersBlogs")?
            .assert_contains("wp.newPost")?
            .assert_contains("wp.getTerms")?
            .assert_contains("wp.getComments")?
            .assert_contains("pingback.ping")?;

        let blogs = xmlrpc_call(
            &mut c,
            "wp.getUsersBlogs",
            &format!("{}{}", xml_str(ADMIN_USER), xml_str(ADMIN_PASS)),
        )
        .await?;
        blogs
            .assert_status(200)?
            .assert_contains("WPRS E2E Site")?
            .assert_not_contains("<fault>")?;

        // Invalid credentials return XML-RPC fault 403
        let bad = xmlrpc_call(
            &mut c,
            "wp.getUsersBlogs",
            &format!("{}{}", xml_str(ADMIN_USER), xml_str("WrongPass")),
        )
        .await?;
        bad.assert_status(200)?
            .assert_contains("<fault>")?
            .assert_contains("403")?;
        Ok(())
    })
    .await?;

    // 2. wp.newPost / getPost / editPost / deletePost lifecycle
    ctx.check("posts_crud", || async {
        let mut c = site.client();
        let params = format!(
            "{}{}{}<param><value><struct>\
            <member><name>post_title</name><value><string>XMLRPC Created Post</string></value></member>\
            <member><name>post_content</name><value><string>XMLRPC body text</string></value></member>\
            <member><name>post_status</name><value><string>publish</string></value></member>\
            </struct></value></param>",
            xml_int(1),
            xml_str(ADMIN_USER),
            xml_str(ADMIN_PASS),
        );
        let new_r = xmlrpc_call(&mut c, "wp.newPost", &params).await?;
        new_r.assert_status(200)?.assert_not_contains("<fault>")?;
        let re = Regex::new(r"<string>(\d+)</string>").expect("regex");
        let post_id: i64 = re
            .captures(&new_r.text())
            .and_then(|c| c[1].parse().ok())
            .ok_or_else(|| format!("missing post id in wp.newPost: {}", new_r.text()))?;

        let get_r = xmlrpc_call(
            &mut c,
            "wp.getPost",
            &format!("{}{}{}{}", xml_int(1), xml_str(ADMIN_USER), xml_str(ADMIN_PASS), xml_int(post_id)),
        )
        .await?;
        get_r.assert_status(200)?.assert_contains("XMLRPC Created Post")?;

        let edit_r = xmlrpc_call(
            &mut c,
            "wp.editPost",
            &format!(
                "{}{}{}{}<param><value><struct>\
                <member><name>post_title</name><value><string>XMLRPC Edited Title</string></value></member>\
                </struct></value></param>",
                xml_int(1),
                xml_str(ADMIN_USER),
                xml_str(ADMIN_PASS),
                xml_int(post_id),
            ),
        )
        .await?;
        edit_r.assert_status(200)?.assert_contains("<boolean>1</boolean>")?;

        let get2 = xmlrpc_call(
            &mut c,
            "wp.getPost",
            &format!("{}{}{}{}", xml_int(1), xml_str(ADMIN_USER), xml_str(ADMIN_PASS), xml_int(post_id)),
        )
        .await?;
        get2.assert_status(200)?.assert_contains("XMLRPC Edited Title")?;

        let del_r = xmlrpc_call(
            &mut c,
            "wp.deletePost",
            &format!("{}{}{}{}", xml_int(1), xml_str(ADMIN_USER), xml_str(ADMIN_PASS), xml_int(post_id)),
        )
        .await?;
        del_r.assert_status(200)?.assert_contains("<boolean>1</boolean>")?;
        Ok(())
    })
    .await?;

    // 3. wp.getTerms / newTerm / editTerm lifecycle
    ctx.check("terms_crud", || async {
        let mut c = site.client();
        let new_t = xmlrpc_call(
            &mut c,
            "wp.newTerm",
            &format!(
                "{}{}{}<param><value><struct>\
                <member><name>name</name><value><string>XMLRPC Term</string></value></member>\
                <member><name>taxonomy</name><value><string>category</string></value></member>\
                </struct></value></param>",
                xml_int(1),
                xml_str(ADMIN_USER),
                xml_str(ADMIN_PASS),
            ),
        )
        .await?;
        new_t.assert_status(200)?.assert_not_contains("<fault>")?;
        let re = Regex::new(r"<string>(\d+)</string>").expect("regex");
        let term_id: i64 = re
            .captures(&new_t.text())
            .and_then(|c| c[1].parse().ok())
            .ok_or_else(|| format!("missing term id in wp.newTerm: {}", new_t.text()))?;

        let edit_t = xmlrpc_call(
            &mut c,
            "wp.editTerm",
            &format!(
                "{}{}{}{}<param><value><struct>\
                <member><name>name</name><value><string>XMLRPC Term Updated</string></value></member>\
                <member><name>taxonomy</name><value><string>category</string></value></member>\
                </struct></value></param>",
                xml_int(1),
                xml_str(ADMIN_USER),
                xml_str(ADMIN_PASS),
                xml_int(term_id),
            ),
        )
        .await?;
        edit_t.assert_status(200)?.assert_contains("<boolean>1</boolean>")?;

        let list_t = xmlrpc_call(
            &mut c,
            "wp.getTerms",
            &format!(
                "{}{}{}{}",
                xml_int(1),
                xml_str(ADMIN_USER),
                xml_str(ADMIN_PASS),
                xml_str("category"),
            ),
        )
        .await?;
        list_t.assert_status(200)?.assert_contains("XMLRPC Term Updated")?;
        Ok(())
    })
    .await?;

    // 4. wp.getComments capability / PII boundaries
    ctx.check("comments_capability_and_pii_boundaries", || async {
        let mut admin = site.admin_client().await?;
        let nonce = admin.fetch_rest_nonce().await?;
        // Create subscriber and a held (unapproved) comment containing private email PII
        admin
            .post_json(
                "/wp-json/wp/v2/users",
                &json!({
                    "username": "xmlrpc_sub",
                    "email": "xmlrpc_sub@e2e.test",
                    "password": "SubPass123!",
                    "roles": ["subscriber"],
                }),
                &[("X-WP-Nonce", &nonce)],
            )
            .await?
            .assert_status(201)?;

        admin
            .post_json(
                "/wp-json/wp/v2/comments",
                &json!({
                    "post": 1,
                    "author_name": "Secret Commenter",
                    "author_email": "private-pii@secret.test",
                    "content": "Held moderation comment text",
                    "status": "hold",
                }),
                &[("X-WP-Nonce", &nonce)],
            )
            .await?
            .assert_status(201)?;

        let mut c = site.client();
        // Admin can read held comment & PII
        let adm_r = xmlrpc_call(
            &mut c,
            "wp.getComments",
            &format!(
                "{}{}{}",
                xml_int(1),
                xml_str(ADMIN_USER),
                xml_str(ADMIN_PASS)
            ),
        )
        .await?;
        adm_r
            .assert_status(200)?
            .assert_contains("Held moderation comment text")?;

        // Subscriber must NOT receive held moderation comment or private email PII
        let sub_r = xmlrpc_call(
            &mut c,
            "wp.getComments",
            &format!(
                "{}{}{}",
                xml_int(1),
                xml_str("xmlrpc_sub"),
                xml_str("SubPass123!")
            ),
        )
        .await?;
        sub_r
            .assert_status(200)?
            .assert_not_contains("Held moderation comment text")?
            .assert_not_contains("private-pii@secret.test")?;
        Ok(())
    })
    .await?;

    // 5. Pingback SSRF guard (blocks internal loopback fetch)
    ctx.check("pingback_ssrf_guard", || async {
        let mock = MockServer::start().await?;
        mock.set_route(
            "/ping-source",
            MockReply::text(
                200,
                format!(r#"<a href="{}/hello-world/">link</a>"#, site.base_url()),
            ),
        );
        let mut c = site.client();
        let pb = xmlrpc_call(
            &mut c,
            "pingback.ping",
            &format!(
                "{}{}",
                xml_str(&mock.url("/ping-source")),
                xml_str(&format!("{}/hello-world/", site.base_url())),
            ),
        )
        .await?;
        pb.assert_status(200)?.assert_contains("<fault>")?;
        ensure!(
            mock.requests().is_empty(),
            "pingback SSRF guard leaked outbound request to loopback mock server: {:?}",
            mock.requests()
        );
        Ok(())
    })
    .await?;

    // 6. Multicall amplification guard + brute-force rate limiting with wprs-security
    ctx.check("multicall_and_bruteforce_rate_limiting", || async {
        let mut c = site.client();
        // system.multicall must abort subsequent calls once first auth fails
        let mc_body = r#"<?xml version="1.0"?><methodCall><methodName>system.multicall</methodName><params><param><value><array><data>
            <value><struct><member><name>methodName</name><value><string>wp.getUsersBlogs</string></value></member><member><name>params</name><value><array><data><value><string>admin</string></value><value><string>wrong1</string></value></data></array></value></member></struct></value>
            <value><struct><member><name>methodName</name><value><string>wp.getUsersBlogs</string></value></member><member><name>params</name><value><array><data><value><string>admin</string></value><value><string>E2eAdminPass123!</string></value></data></array></value></member></struct></value>
        </data></array></value></param></params></methodCall>"#;
        let mc = c
            .request(
                "POST",
                "/xmlrpc.php",
                &[("Content-Type", "text/xml")],
                mc_body.as_bytes(),
                false,
            )
            .await?;
        mc.assert_status(200)?
            .assert_not_contains("WPRS E2E Site")?
            .assert_contains("403")?;

        // Activate wprs-security, allow XML-RPC (disable_xmlrpc=false), set threshold=3, and trigger lockout
        site.wp(&["plugin", "activate", "wprs-security"])?;
        let mut admin = site.admin_client().await?;
        let sec_html = admin
            .get("/wp-admin/admin.php?page=wprs-security")
            .await?
            .assert_status(200)?
            .text();
        let sec_nonce = extract_input_value(&sec_html, "wprs_security_nonce")
            .ok_or("missing wprs_security_nonce")?;
        admin
            .post_form(
                "/wp-admin/admin.php?page=wprs-security",
                &[
                    ("wprs_security_nonce", &sec_nonce),
                    ("wprs_security_action", "save_settings"),
                    ("rate_limit_enabled", "1"),
                    ("max_login_attempts", "3"),
                    ("attempt_window_mins", "15"),
                    ("lockout_duration_mins", "30"),
                    ("security_headers", "1"),
                    // omitting disable_xmlrpc sets it to false!
                ],
            )
            .await?
            .assert_status(302)?;

        let mut locked = false;
        for _ in 0..4 {
            let r = xmlrpc_call(
                &mut c,
                "wp.getUsersBlogs",
                &format!("{}{}", xml_str(ADMIN_USER), xml_str("BadXmlRpcPass")),
            )
            .await?;
            r.assert_status(200)?;
            if r.text().contains("Too many failed login attempts") {
                locked = true;
                break;
            }
        }
        ensure!(locked, "XML-RPC brute-force lockout did not trigger after 3 failed attempts");
        Ok(())
    })
    .await?;

    Ok(())
}
