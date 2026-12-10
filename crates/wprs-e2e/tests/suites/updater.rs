//! Suite 9b: Self-Updater (`wprs-update`) — `update-core.php` check/status,
//! signed Ed25519 manifest verification against a local mock release server,
//! and container deploy-hook trigger verification against a local mock webhook
//! receiver.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use serde_json::json;
use wprs_e2e::client::extract_input_value;
use wprs_e2e::harness::{SiteOptions, WprsSite};
use wprs_e2e::mock::{MockReply, MockServer};
use wprs_e2e::{E2eResult, SuiteContext, ensure};

pub async fn run(ctx: &SuiteContext) -> E2eResult<()> {
    let mock = MockServer::start().await?;
    let hook_token = "e2e-deploy-hook-bearer-secret";

    let site = WprsSite::start_with(SiteOptions {
        update_feed: Some(format!("{}/{{channel}}.json", mock.base_url())),
        update_mode: Some("managed".to_string()),
        deploy_hook: Some(mock.url("/deploy-hook")),
        deploy_hook_token: Some(hook_token.to_string()),
        ..SiteOptions::default()
    })
    .await?;

    let health = site
        .client()
        .get("/__wprs/health")
        .await?
        .assert_status(200)?
        .json()?;
    let running_version = health["version"]
        .as_str()
        .ok_or("health missing version")?
        .to_string();

    // 1. update-core.php status JSON & signed manifest verification against local mock feed
    ctx.check("signed_manifest_verification_and_status", || async {
        let mut a = site.admin_client().await?;

        // Status JSON endpoint
        let st = a
            .get("/wp-admin/update-core.php?action=wprs-update-status")
            .await?;
        st.assert_status(200)?;
        let _ = st.json()?;

        // Case A: Unknown key_id must be rejected (never accept untrusted keys)
        let inner_payload = serde_json::to_vec(&json!({
            "channel": "stable",
            "generated_at": 1_800_000_000u64,
            "expires_at": 2_000_000_000u64,
            "releases": []
        }))
        .unwrap();
        let b64_payload = base64::engine::general_purpose::STANDARD.encode(&inner_payload);
        let bad_sig = base64::engine::general_purpose::STANDARD.encode([0u8; 64]);

        mock.set_route(
            "/stable.json",
            MockReply::json(
                200,
                json!({
                    "format": "wprs-update-feed/1",
                    "key_id": "0000000000000000",
                    "payload": b64_payload,
                    "signature": bad_sig,
                })
                .to_string(),
            ),
        );
        mock.clear_requests();
        let r_unk = a.get("/wp-admin/update-core.php?force-check=1").await?;
        r_unk
            .assert_status(200)?
            .assert_contains("update check failed")?;
        ensure!(
            mock.requests().iter().any(|r| r.path == "/stable.json"),
            "updater did not fetch /stable.json from local mock server"
        );

        // Case B: Known compiled-in key_id with forged Ed25519 signature must fail signature check
        mock.set_route(
            "/stable.json",
            MockReply::json(
                200,
                json!({
                    "format": "wprs-update-feed/1",
                    "key_id": "e471e56924dc9cef",
                    "payload": b64_payload,
                    "signature": bad_sig,
                })
                .to_string(),
            ),
        );
        let r_badsig = a.get("/wp-admin/update-core.php?force-check=1").await?;
        r_badsig
            .assert_status(200)?
            .assert_contains("update check failed")?;

        // Case C: Malformed JSON from feed fails gracefully without crashing
        mock.set_route("/stable.json", MockReply::text(200, "NOT_JSON{{{"));
        let r_mal = a.get("/wp-admin/update-core.php?force-check=1").await?;
        r_mal
            .assert_status(200)?
            .assert_contains("update check failed")?;

        Ok(())
    })
    .await?;

    // 2. Container deploy-hook trigger verification against local mock receiver
    ctx.check("deploy_hook_trigger_verification", || async {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let checked_json = json!({
            "last_checked": now,
            "version_checked": running_version,
            "offer": {
                "version": "99.0.0",
                "notes_url": "https://wprs.dev/releases/99.0.0",
                "security": false,
                "automatic": false
            },
            "error": null
        })
        .to_string();
        // Seed the cached update offer transient directly into wp_options using WPRS's stored-value JSON string encoding
        let stored_val = serde_json::to_string(&checked_json)
            .map_err(|e| format!("encode stored json: {e}"))?
            .replace('\'', "''");
        site.sqlite_exec(&format!(
            "DELETE FROM wp_options WHERE option_name IN ('_site_transient_wprs_update_core', '_site_transient_timeout_wprs_update_core');\
             INSERT INTO wp_options (option_name, option_value, autoload) VALUES ('_site_transient_wprs_update_core', '{stored_val}', 'yes');"
        ))?;

        let mut a = site.admin_client().await?;
        let page = a
            .get("/wp-admin/update-core.php")
            .await?
            .assert_status(200)?
            .assert_contains("99.0.0")?
            .text();
        let upgrade_nonce = extract_input_value(&page, "_wpnonce")
            .ok_or("missing _wpnonce (upgrade-core) on update-core.php")?;

        mock.clear_requests();
        mock.set_route("/deploy-hook", MockReply::json(200, r#"{"deployed":true}"#));

        // Missing/invalid nonce must be rejected (403)
        a.post_form(
            "/wp-admin/update-core.php?action=do-core-upgrade",
            &[("version", "99.0.0"), ("_wpnonce", "invalid_nonce")],
        )
        .await?
        .assert_status(403)?;
        ensure!(
            mock.requests().is_empty(),
            "deploy hook fired despite invalid CSRF nonce!"
        );

        // Valid nonce triggers the deploy hook against our local mock webhook server
        let trig = a
            .post_form(
                "/wp-admin/update-core.php?action=do-core-upgrade",
                &[("version", "99.0.0"), ("_wpnonce", &upgrade_nonce)],
            )
            .await?;
        trig.assert_status(200)?
            .assert_contains("Triggered deploy hook")?;

        let reqs = mock.requests();
        let hook_req = reqs
            .iter()
            .find(|r| r.path == "/deploy-hook")
            .ok_or_else(|| format!("mock server did not receive POST /deploy-hook: {reqs:?}"))?;
        ensure!(hook_req.method == "POST", "deploy hook must be POST");
        ensure!(
            hook_req.headers.get("authorization").map(String::as_str)
                == Some(&format!("Bearer {hook_token}")),
            "deploy hook Authorization header mismatch: {:?}",
            hook_req.headers
        );
        let body_json: serde_json::Value = serde_json::from_slice(&hook_req.body)
            .map_err(|e| format!("deploy hook body not JSON: {e}"))?;
        ensure!(
            body_json["event"].as_str() == Some("wprs_update")
                && body_json["to"].as_str() == Some("99.0.0"),
            "unexpected deploy hook payload: {body_json}"
        );
        Ok(())
    })
    .await?;

    // 3. Reject unsafe deploy_hook URL (plain http to non-loopback or wordpress.org)
    ctx.check("deploy_hook_url_validation", || async {
        let bad_site = WprsSite::start_with(SiteOptions {
            update_feed: Some(format!("{}/{{channel}}.json", mock.base_url())),
            update_mode: Some("managed".to_string()),
            deploy_hook: Some("http://example.com/insecure-hook".to_string()),
            ..SiteOptions::default()
        })
        .await?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        let checked_json = json!({
            "last_checked": now,
            "version_checked": running_version,
            "offer": {
                "version": "99.0.0",
                "notes_url": "https://wprs.dev/releases/99.0.0",
                "security": false,
                "automatic": false
            },
            "error": null
        })
        .to_string();
        let stored_val = serde_json::to_string(&checked_json)
            .map_err(|e| format!("encode stored json: {e}"))?
            .replace('\'', "''");
        bad_site.sqlite_exec(&format!(
            "DELETE FROM wp_options WHERE option_name IN ('_site_transient_wprs_update_core', '_site_transient_timeout_wprs_update_core');\
             INSERT INTO wp_options (option_name, option_value, autoload) VALUES ('_site_transient_wprs_update_core', '{stored_val}', 'yes');"
        ))?;

        let mut a = bad_site.admin_client().await?;
        let page = a.get("/wp-admin/update-core.php").await?.assert_status(200)?.text();
        let nonce = extract_input_value(&page, "_wpnonce").ok_or("missing nonce")?;
        let resp = a
            .post_form(
                "/wp-admin/update-core.php?action=do-core-upgrade",
                &[("version", "99.0.0"), ("_wpnonce", &nonce)],
            )
            .await?;
        resp.assert_status(200)?
            .assert_contains("Deploy hook failed")?;
        Ok(())
    })
    .await?;

    Ok(())
}
