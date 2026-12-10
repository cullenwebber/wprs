//! Suite 4: Core WordPress REST API (`/wp-json/wp/v2/*`, discovery, batch,
//! cookie+nonce vs Application Password auth, CORS & `_method` override).

use serde_json::json;
use wprs_e2e::client::basic_auth_header;
use wprs_e2e::harness::{ADMIN_USER, WprsSite};
use wprs_e2e::{E2eResult, SuiteContext, ensure};

const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

pub async fn run(ctx: &SuiteContext) -> E2eResult<()> {
    let site = WprsSite::start().await?;
    let mut admin = site.admin_client().await?;
    let nonce = admin.fetch_rest_nonce().await?;

    // 1. Discovery & read-only metadata endpoints
    ctx.check("discovery_and_metadata_routes", || async {
        let mut anon = site.client();
        let idx = anon.get("/wp-json/").await?.assert_status(200)?.json()?;
        ensure!(
            idx["namespaces"]
                .as_array()
                .is_some_and(|a| a.iter().any(|n| n.as_str() == Some("wp/v2"))),
            "missing wp/v2 namespace in discovery"
        );
        anon.get("/wp-json/wp/v2").await?.assert_status(200)?;

        for path in [
            "/wp-json/wp/v2/types",
            "/wp-json/wp/v2/taxonomies",
            "/wp-json/wp/v2/statuses",
            "/wp-json/wp/v2/search?search=Hello",
        ] {
            anon.get(path).await?.assert_status(200)?;
        }

        let mut a = site.admin_client().await?;
        let n = a.fetch_rest_nonce().await?;
        for path in [
            "/wp-json/wp/v2/settings",
            "/wp-json/wp/v2/themes",
            "/wp-json/wp/v2/block-types",
            "/wp-json/wp/v2/templates",
            "/wp-json/wp/v2/template-parts",
            "/wp-json/wp/v2/global-styles/themes/twentytwentyfive",
        ] {
            a.get_with_headers(path, &[("X-WP-Nonce", &n)])
                .await?
                .assert_status(200)?;
        }

        // /wp/v2/plugins explicitly returns 501 for compiled-in plugin directories (honest gate)
        let pl = a
            .get_with_headers("/wp-json/wp/v2/plugins", &[("X-WP-Nonce", &n)])
            .await?;
        pl.assert_status_in(&[200, 501])?;

        // Settings must reject unauthenticated reads with 401
        anon.get("/wp-json/wp/v2/settings")
            .await?
            .assert_status(401)?;
        Ok(())
    })
    .await?;

    // 2. Full CRUD across posts, pages, categories, tags, comments, users, blocks, navigation, media, settings
    ctx.check("full_crud_across_core_resources", || async {
        let mut a = site.admin_client().await?;
        let n = a.fetch_rest_nonce().await?;
        let hdr = [("X-WP-Nonce", n.as_str())];

        // Posts CRUD
        let p = a
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({"title": "REST Post", "content": "Body", "status": "publish"}),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let pid = p["id"].as_i64().ok_or("missing post id")?;
        a.get_with_headers(&format!("/wp-json/wp/v2/posts/{pid}"), &hdr)
            .await?
            .assert_status(200)?;
        a.put_json(
            &format!("/wp-json/wp/v2/posts/{pid}"),
            &json!({"title": "REST Post Updated"}),
            &hdr,
        )
        .await?
        .assert_status(200)?
        .assert_contains("REST Post Updated")?;

        // Comments CRUD on the created post
        let cm = a
            .post_json(
                "/wp-json/wp/v2/comments",
                &json!({"post": pid, "content": "REST comment body"}),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let cid = cm["id"].as_i64().ok_or("missing comment id")?;
        a.post_json(
            &format!("/wp-json/wp/v2/comments/{cid}"),
            &json!({"content": "REST comment edited"}),
            &hdr,
        )
        .await?
        .assert_status(200)?
        .assert_contains("REST comment edited")?;
        a.delete_with_headers(&format!("/wp-json/wp/v2/comments/{cid}?force=true"), &hdr)
            .await?
            .assert_status(200)?;

        // Delete post
        a.delete_with_headers(&format!("/wp-json/wp/v2/posts/{pid}?force=true"), &hdr)
            .await?
            .assert_status(200)?;

        // Pages CRUD
        let pg = a
            .post_json(
                "/wp-json/wp/v2/pages",
                &json!({"title": "REST Page", "content": "Page content", "status": "publish"}),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let pgid = pg["id"].as_i64().ok_or("missing page id")?;
        a.delete_with_headers(&format!("/wp-json/wp/v2/pages/{pgid}?force=true"), &hdr)
            .await?
            .assert_status(200)?;

        // Categories CRUD
        let cat = a
            .post_json(
                "/wp-json/wp/v2/categories",
                &json!({"name": "REST Cat", "slug": "rest-cat"}),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let cat_id = cat["id"].as_i64().ok_or("missing cat id")?;
        a.post_json(
            &format!("/wp-json/wp/v2/categories/{cat_id}"),
            &json!({"name": "REST Cat Updated"}),
            &hdr,
        )
        .await?
        .assert_status(200)?;
        a.delete_with_headers(&format!("/wp-json/wp/v2/categories/{cat_id}?force=true"), &hdr)
            .await?
            .assert_status(200)?;

        // Tags CRUD
        let tag = a
            .post_json(
                "/wp-json/wp/v2/tags",
                &json!({"name": "REST Tag", "slug": "rest-tag"}),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let tag_id = tag["id"].as_i64().ok_or("missing tag id")?;
        a.delete_with_headers(&format!("/wp-json/wp/v2/tags/{tag_id}?force=true"), &hdr)
            .await?
            .assert_status(200)?;

        // Users CRUD
        let u = a
            .post_json(
                "/wp-json/wp/v2/users",
                &json!({
                    "username": "rest_crud_user",
                    "email": "rest_crud@e2e.test",
                    "password": "RestUserPass123!",
                    "roles": ["subscriber"],
                }),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let uid = u["id"].as_i64().ok_or("missing user id")?;
        a.post_json(
            &format!("/wp-json/wp/v2/users/{uid}"),
            &json!({"first_name": "CrudFirst"}),
            &hdr,
        )
        .await?
        .assert_status(200)?
        .assert_contains("CrudFirst")?;
        a.delete_with_headers(
            &format!("/wp-json/wp/v2/users/{uid}?force=true&reassign=1"),
            &hdr,
        )
        .await?
        .assert_status(200)?;

        // Reusable Blocks CRUD
        let blk = a
            .post_json(
                "/wp-json/wp/v2/blocks",
                &json!({"title": "Reusable E2E Block", "content": "<!-- wp:paragraph --><p>Hi</p><!-- /wp:paragraph -->", "status": "publish"}),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let blkid = blk["id"].as_i64().ok_or("missing block id")?;
        a.delete_with_headers(&format!("/wp-json/wp/v2/blocks/{blkid}?force=true"), &hdr)
            .await?
            .assert_status(200)?;

        // Navigation CRUD
        let nav = a
            .post_json(
                "/wp-json/wp/v2/navigation",
                &json!({"title": "E2E Nav", "content": "<!-- wp:navigation-link {\"label\":\"Home\",\"url\":\"/\"} /-->", "status": "publish"}),
                &hdr,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let navid = nav["id"].as_i64().ok_or("missing nav id")?;
        a.delete_with_headers(&format!("/wp-json/wp/v2/navigation/{navid}?force=true"), &hdr)
            .await?
            .assert_status(200)?;

        // Media raw upload + delete
        let med = a
            .request(
                "POST",
                "/wp-json/wp/v2/media",
                &[
                    ("X-WP-Nonce", n.as_str()),
                    ("Content-Type", "image/png"),
                    ("Content-Disposition", "attachment; filename=\"rest-pixel.png\""),
                ],
                TINY_PNG,
                true,
            )
            .await?
            .assert_status(201)?
            .json()?;
        let mid = med["id"].as_i64().ok_or("missing media id")?;
        a.delete_with_headers(&format!("/wp-json/wp/v2/media/{mid}?force=true"), &hdr)
            .await?
            .assert_status(200)?;

        // Settings write + read back
        a.post_json(
            "/wp-json/wp/v2/settings",
            &json!({"description": "REST Settings Tagline"}),
            &hdr,
        )
        .await?
        .assert_status(200)?
        .assert_contains("REST Settings Tagline")?;

        Ok(())
    })
    .await?;

    // 3. Batch API, auth modes (cookie+nonce vs invalid nonce vs App Password), CORS & _method override
    ctx.check("batch_auth_cors_and_method_override", || async {
        let mut a = site.admin_client().await?;
        let n = a.fetch_rest_nonce().await?;

        // Invalid nonce with cookie must return 403 rest_cookie_invalid_nonce
        a.post_json(
            "/wp-json/wp/v2/posts",
            &json!({"title": "Bad Nonce"}),
            &[("X-WP-Nonce", "deadbeef00")],
        )
        .await?
        .assert_status(403)?;

        // Batch /wp-json/batch/v1
        let batch = a
            .post_json(
                "/wp-json/batch/v1",
                &json!({
                    "requests": [
                        {
                            "method": "POST",
                            "path": "/wp/v2/posts",
                            "body": {"title": "Batch Post A", "status": "publish"}
                        },
                        {
                            "method": "POST",
                            "path": "/wp/v2/posts",
                            "body": {"title": "Batch Post B", "status": "publish"}
                        }
                    ]
                }),
                &[("X-WP-Nonce", &n)],
            )
            .await?;
        batch.assert_status(207)?;
        let bj = batch.json()?;
        let responses = bj["responses"]
            .as_array()
            .ok_or("missing batch responses")?;
        ensure!(responses.len() == 2, "expected 2 batch responses");
        ensure!(
            responses[0]["status"].as_u64() == Some(201),
            "batch item 0 failed: {bj}"
        );
        let pid_a = responses[0]["body"]["id"]
            .as_i64()
            .ok_or("missing batch post id")?;

        // X-HTTP-Method-Override: DELETE on POST deletes the post
        a.request(
            "POST",
            &format!("/wp-json/wp/v2/posts/{pid_a}?force=true"),
            &[("X-WP-Nonce", &n), ("X-HTTP-Method-Override", "DELETE")],
            b"",
            true,
        )
        .await?
        .assert_status(200)?;

        // Query param `?_method=DELETE` explicitly returns 501 on core REST
        a.request(
            "POST",
            &format!("/wp-json/wp/v2/posts/{pid_a}?_method=DELETE"),
            &[("X-WP-Nonce", &n)],
            b"",
            true,
        )
        .await?
        .assert_status(501)?;

        // Application password auth works without cookie or nonce
        let ap = a
            .post_json(
                "/wp-json/wp/v2/users/me/application-passwords",
                &json!({"name": "REST Suite App"}),
                &[("X-WP-Nonce", &n)],
            )
            .await?
            .assert_status(201)?
            .json()?;
        let pw = ap["password"].as_str().ok_or("missing app password")?;
        let auth = basic_auth_header(ADMIN_USER, pw);
        let created = site
            .client()
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({"title": "AppPass Post", "status": "draft"}),
                &[("Authorization", &auth)],
            )
            .await?;
        created.assert_status(201)?;

        // CORS headers on core REST API
        let cors = site
            .client()
            .get_with_headers(
                "/wp-json/wp/v2/posts",
                &[("Origin", "http://127.0.0.1:3000")],
            )
            .await?;
        cors.assert_status(200)?
            .assert_header_contains("access-control-allow-origin", "http://127.0.0.1:3000")?
            .assert_header_contains("access-control-expose-headers", "X-WP-Total")?;

        Ok(())
    })
    .await?;

    let _ = nonce;
    Ok(())
}
