//! Suite 7: `wprs-cf` Plugin (Secure Custom Fields 6.9.10) — Native SCF
//! wp-admin CPT screens (`acf-field-group`, `acf-post-type`, `acf-taxonomy`,
//! `acf-ui-options-page`, `acf-tools`, `acf-settings-tab-general`), JSON
//! Export/Import & Generate PHP, Post Meta Box Save/Render, Block Bindings
//! (`acf/field`, `wprs-cf/field`), Shortcodes (`[acf]`, `[wprs_cf]`), REST API
//! `acf` Read & Write, and Protected `_` Meta & Private Post Isolation.

use serde_json::json;
use wprs_e2e::client::extract_input_value;
use wprs_e2e::harness::WprsSite;
use wprs_e2e::{E2eResult, SuiteContext, ensure};

pub async fn run(ctx: &SuiteContext) -> E2eResult<()> {
    let site = WprsSite::start().await?;
    site.wp(&["plugin", "activate", "wprs-cf"])?;

    // 1. Native SCF Admin Screens, Field Group CRUD & Tools (Export/Generate PHP/Import)
    ctx.check("field_group_builder_crud_and_json_io", || async {
        let mut a = site.admin_client().await?;
        for screen in [
            "/wp-admin/edit.php?post_type=acf-field-group",
            "/wp-admin/edit.php?post_type=acf-post-type",
            "/wp-admin/edit.php?post_type=acf-taxonomy",
            "/wp-admin/edit.php?post_type=acf-ui-options-page",
            "/wp-admin/edit.php?post_type=acf-field-group&page=acf-tools",
            "/wp-admin/edit.php?post_type=acf-field-group&page=acf-settings-tab-general",
        ] {
            a.get(screen).await?.assert_status(200)?;
        }

        let new_html = a
            .get("/wp-admin/post-new.php?post_type=acf-field-group")
            .await?
            .assert_status(200)?
            .text();
        let fg_nonce = extract_input_value(&new_html, "_acf_fg_nonce")
            .ok_or("missing _acf_fg_nonce on post-new.php?post_type=acf-field-group")?;

        // Missing nonce must fail 403
        a.post_form(
            "/wp-admin/post-new.php?post_type=acf-field-group",
            &[("post_title", "Unauthorized")],
        )
        .await?
        .assert_status(403)?;

        // Create a REST-enabled field group for posts
        let save = a
            .post_form(
                "/wp-admin/post-new.php?post_type=acf-field-group",
                &[
                    ("_acf_fg_nonce", &fg_nonce),
                    ("post_title", "E2E Article Fields"),
                    ("acf_field_group[key]", "group_e2e_article"),
                    ("acf_field_group[active]", "1"),
                    ("acf_field_group[show_in_rest]", "1"),
                    ("acf_fields[0][label]", "Subtitle"),
                    ("acf_fields[0][name]", "subtitle"),
                    ("acf_fields[0][key]", "field_e2e_subtitle"),
                    ("acf_fields[0][type]", "text"),
                    ("acf_fields[0][allow_in_bindings]", "1"),
                    ("acf_fields[1][label]", "Featured Note"),
                    ("acf_fields[1][name]", "featured_note"),
                    ("acf_fields[1][key]", "field_e2e_note"),
                    ("acf_fields[1][type]", "text"),
                    ("acf_fields[1][allow_in_bindings]", "1"),
                    ("acf_field_group[location][0][0][param]", "post_type"),
                    ("acf_field_group[location][0][0][operator]", "=="),
                    ("acf_field_group[location][0][0][value]", "post"),
                ],
            )
            .await?;
        save.assert_status(302)?;
        let edit_loc = save
            .location()
            .ok_or("missing Location header after saving SCF field group")?;
        ensure!(
            edit_loc.contains("post.php?post="),
            "unexpected SCF field group redirect: {edit_loc}"
        );

        // Create a second group with show_in_rest=false for isolation testing
        a.post_form(
            "/wp-admin/post-new.php?post_type=acf-field-group",
            &[
                ("_acf_fg_nonce", &fg_nonce),
                ("post_title", "Internal Only Fields"),
                ("acf_field_group[key]", "group_e2e_internal"),
                ("acf_field_group[active]", "1"),
                // omitting show_in_rest -> false
                ("acf_fields[0][label]", "Internal Secret"),
                ("acf_fields[0][name]", "internal_secret"),
                ("acf_fields[0][key]", "field_e2e_internal_secret"),
                ("acf_fields[0][type]", "text"),
                ("acf_field_group[location][0][0][param]", "post_type"),
                ("acf_field_group[location][0][0][operator]", "=="),
                ("acf_field_group[location][0][0][value]", "post"),
            ],
        )
        .await?
        .assert_status(302)?;

        // Verify list screen shows created field groups & edit screen loads
        a.get("/wp-admin/edit.php?post_type=acf-field-group")
            .await?
            .assert_status(200)?
            .assert_contains("E2E Article Fields")?
            .assert_contains("group_e2e_article")?;

        let edit_path = edit_loc
            .split_once("/wp-admin/")
            .map(|(_, tail)| format!("/wp-admin/{tail}"))
            .unwrap_or_else(|| edit_loc.to_owned());
        a.get(&edit_path)
            .await?
            .assert_status(200)?
            .assert_contains("E2E Article Fields")?;

        // Tools: Export JSON, Generate PHP, Import JSON
        let tools_html = a
            .get("/wp-admin/edit.php?post_type=acf-field-group&page=acf-tools")
            .await?
            .assert_status(200)?
            .text();
        let tools_nonce = extract_input_value(&tools_html, "_acf_tools_nonce")
            .ok_or("missing _acf_tools_nonce on SCF tools page")?;

        let exported = a
            .post_form(
                "/wp-admin/edit.php?post_type=acf-field-group&page=acf-tools",
                &[
                    ("_acf_tools_nonce", &tools_nonce),
                    ("acf_tool_action", "export_json"),
                    ("keys[]", "group_e2e_article"),
                ],
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            exported
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|g| g["key"].as_str())
                == Some("group_e2e_article"),
            "exported SCF JSON mismatch: {exported}"
        );

        a.post_form(
            "/wp-admin/edit.php?post_type=acf-field-group&page=acf-tools",
            &[
                ("_acf_tools_nonce", &tools_nonce),
                ("acf_tool_action", "generate_php"),
                ("keys[]", "group_e2e_article"),
            ],
        )
        .await?
        .assert_status(200)?
        .assert_contains("acf_add_local_field_group")?;

        let import_payload = serde_json::to_string(&json!([{
            "key": "group_e2e_imported",
            "title": "Imported JSON Group",
            "active": true,
            "show_in_rest": 1,
            "fields": [{"key": "field_imp_1", "label": "Imported Label", "name": "imported_label", "type": "text"}],
            "location": [[{"param": "post_type", "operator": "==", "value": "post"}]]
        }]))
        .unwrap();
        a.post_form(
            "/wp-admin/edit.php?post_type=acf-field-group&page=acf-tools",
            &[
                ("_acf_tools_nonce", &tools_nonce),
                ("acf_tool_action", "import_json"),
                ("import_json", &import_payload),
            ],
        )
        .await?
        .assert_status(200)?
        .assert_contains("Imported 1 item(s).")?;

        a.get("/wp-admin/edit.php?post_type=acf-field-group")
            .await?
            .assert_status(200)?
            .assert_contains("Imported JSON Group")?;
        Ok(())
    })
    .await?;

    // 2. Post Meta Box Render & Save + Block Bindings + Shortcodes
    ctx.check("meta_box_block_bindings_and_shortcodes", || async {
        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;

        let post_content = concat!(
            "<!-- wp:paragraph {\"metadata\":{\"bindings\":{\"content\":{\"source\":\"acf/field\",\"args\":{\"key\":\"subtitle\"}}}}} -->",
            "<p>fallback1</p><!-- /wp:paragraph -->\n",
            "<!-- wp:paragraph {\"metadata\":{\"bindings\":{\"content\":{\"source\":\"acf/field\",\"args\":{\"key\":\"featured_note\"}}}}} -->",
            "<p>fallback2</p><!-- /wp:paragraph -->\n",
            "<p>SC1:[acf field=\"subtitle\"]</p>\n",
            "<p>SC2:[acf field=\"featured_note\"]</p>\n",
            "<p>BLOCKED_META:[acf field=\"_edit_lock\"]</p>"
        );

        let created = a
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({
                    "title": "CF Binding Post",
                    "slug": "cf-binding-post",
                    "content": post_content,
                    "status": "publish",
                }),
                &[("X-WP-Nonce", &rn)],
            )
            .await?
            .assert_status(201)?
            .json()?;
        let pid = created["id"].as_i64().ok_or("missing cf post id")?;
        let pid_s = pid.to_string();

        // Render SCF meta box on post.php
        let edit_html = a
            .get(&format!("/wp-admin/post.php?post={pid}&action=edit"))
            .await?
            .assert_status(200)?
            .assert_contains("acf-postbox")?
            .assert_contains("acf[field_e2e_subtitle]")?
            .text();
        let post_nonce = extract_input_value(&edit_html, "_wpnonce")
            .ok_or("missing core _wpnonce on post.php")?;
        let acf_nonce = extract_input_value(&edit_html, "_acf_nonce")
            .ok_or("missing _acf_nonce on post.php")?;

        // Save custom field values via post.php form
        a.post_form(
            "/wp-admin/post.php",
            &[
                ("action", "editpost"),
                ("post_ID", &pid_s),
                ("post_type", "post"),
                ("_wpnonce", &post_nonce),
                ("_acf_nonce", &acf_nonce),
                ("post_title", "CF Binding Post"),
                ("content", post_content),
                ("post_status", "publish"),
                ("acf[field_e2e_subtitle]", "Bound Subtitle Value"),
                ("acf[field_e2e_note]", "ACF Aliased Note Value"),
            ],
        )
        .await?
        .assert_status(302)?;

        // Verify frontend renders block bindings and shortcodes
        let front = site.client().get("/cf-binding-post/").await?;
        front
            .assert_status(200)?
            .assert_contains("Bound Subtitle Value")?
            .assert_contains("ACF Aliased Note Value")?
            .assert_contains("SC1:Bound Subtitle Value")?
            .assert_contains("SC2:ACF Aliased Note Value")?
            .assert_contains("BLOCKED_META:</p>")?;
        Ok(())
    })
    .await?;

    // 3. REST API `acf` read & write + protected `_` meta & private post isolation
    ctx.check("rest_api_and_protected_private_isolation", || async {
        let mut a = site.admin_client().await?;
        let rn = a.fetch_rest_nonce().await?;
        let hdr = [("X-WP-Nonce", rn.as_str())];

        // Create a public post and write fields via REST `acf`
        let p = a
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({
                    "title": "CF REST Post",
                    "status": "publish",
                    "acf": {"subtitle": "Written Via acf"},
                }),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let pid = p["id"].as_i64().ok_or("missing cf rest post id")?;
        ensure!(
            p["acf"]["subtitle"].as_str() == Some("Written Via acf"),
            "acf field missing from REST create response: {p}"
        );
        // show_in_rest=false field must NOT appear in REST response
        ensure!(
            p["acf"].get("internal_secret").is_none(),
            "show_in_rest=false field leaked in REST response: {p}"
        );

        // Update via `acf`
        let p2 = a
            .post_json(
                &format!("/wp-json/wp/v2/posts/{pid}"),
                &json!({"acf": {"featured_note": "Updated Via acf"}}),
                &hdr,
            )
            .await?
            .assert_status(200)?
            .json()?;
        ensure!(
            p2["acf"]["featured_note"].as_str() == Some("Updated Via acf"),
            "acf update failed: {p2}"
        );

        // Protected `_` meta write via REST MUST be rejected (non-2xx)
        let bad_underscore = a
            .post_json(
                &format!("/wp-json/wp/v2/posts/{pid}"),
                &json!({"acf": {"_wp_page_template": "evil.php"}}),
                &hdr,
            )
            .await?;
        ensure!(
            bad_underscore.status >= 400,
            "protected _ meta write unexpectedly succeeded: {}",
            bad_underscore.debug_summary()
        );

        // Unregistered / show_in_rest=false field write via REST MUST be rejected
        let bad_hidden = a
            .post_json(
                &format!("/wp-json/wp/v2/posts/{pid}"),
                &json!({"acf": {"internal_secret": "hacked"}}),
                &hdr,
            )
            .await?;
        ensure!(
            bad_hidden.status >= 400,
            "show_in_rest=false field write unexpectedly succeeded: {}",
            bad_hidden.debug_summary()
        );

        // Private post isolation: public post referencing private post's field via shortcode
        let priv_post = a
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({
                    "title": "Secret Private Post",
                    "status": "private",
                    "acf": {"subtitle": "PRIVATE_POST_SECRET_VALUE"}
                }),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let priv_id = priv_post["id"].as_i64().unwrap();

        a.post_json(
            "/wp-json/wp/v2/posts",
            &json!({
                "title": "Leak Attempt Post",
                "slug": "leak-attempt-post",
                "status": "publish",
                "content": format!("LEAK:[acf field=\"subtitle\" post_id=\"{priv_id}\"]")
            }),
            &hdr,
        )
        .await?
        .assert_status(201)?;

        // Anonymous viewer MUST NOT see private post's field
        site.client()
            .get("/leak-attempt-post/")
            .await?
            .assert_status(200)?
            .assert_not_contains("PRIVATE_POST_SECRET_VALUE")?;

        // Admin (with read_private_posts) CAN see it
        a.get("/leak-attempt-post/")
            .await?
            .assert_status(200)?
            .assert_contains("PRIVATE_POST_SECRET_VALUE")?;
        Ok(())
    })
    .await?;

    Ok(())
}
