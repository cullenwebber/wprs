//! Suite 1: Core Frontend, Themes, Feeds, Sitemaps, oEmbed & Static Assets.

use std::fs;

use serde_json::json;
use wprs_e2e::client::{extract_href_containing, to_request_path};
use wprs_e2e::harness::WprsSite;
use wprs_e2e::{E2eResult, SuiteContext, ensure};

pub async fn run(ctx: &SuiteContext) -> E2eResult<()> {
    let site = WprsSite::start().await?;
    let mut admin = site.admin_client().await?;
    let nonce = admin.fetch_rest_nonce().await?;

    // Seed an extra tag, category, and 12 posts so pagination, tags, date archives, and pages all have data.
    let tag_resp = admin
        .post_json(
            "/wp-json/wp/v2/tags",
            &json!({"name": "RustTag", "slug": "rust-tag"}),
            &[("X-WP-Nonce", &nonce)],
        )
        .await?;
    tag_resp.assert_status(201)?;
    let tag_id = tag_resp.json()?["id"].as_i64().ok_or("missing tag id")?;

    let cat_resp = admin
        .post_json(
            "/wp-json/wp/v2/categories",
            &json!({"name": "Engineering", "slug": "engineering"}),
            &[("X-WP-Nonce", &nonce)],
        )
        .await?;
    cat_resp.assert_status(201)?;
    let cat_id = cat_resp.json()?["id"]
        .as_i64()
        .ok_or("missing category id")?;

    let mut last_post_id = 1i64;
    for i in 1..=11 {
        let p = admin
            .post_json(
                "/wp-json/wp/v2/posts",
                &json!({
                    "title": format!("Pagination Post {i}"),
                    "content": format!("Content body for post {i} with searchable token E2E_UNIQUE_TOKEN."),
                    "status": "publish",
                    "categories": [cat_id],
                    "tags": [tag_id],
                }),
                &[("X-WP-Nonce", &nonce)],
            )
            .await?;
        p.assert_status(201)?;
        last_post_id = p.json()?["id"].as_i64().unwrap_or(1);
    }

    let page_resp = admin
        .post_json(
            "/wp-json/wp/v2/pages",
            &json!({
                "title": "About WPRS E2E",
                "slug": "about-wprs-e2e",
                "content": "Dedicated E2E static page content.",
                "status": "publish",
            }),
            &[("X-WP-Nonce", &nonce)],
        )
        .await?;
    page_resp.assert_status(201)?;

    // 1. Core routes: home, single post, page, category, tag, author, date archive, search, 404, pagination
    ctx.check("frontend_routes_and_pagination", || async {
        let mut c = site.client();
        c.get("/")
            .await?
            .assert_status(200)?
            .assert_contains("WPRS E2E Site")?;
        c.get("/hello-world/")
            .await?
            .assert_status(200)?
            .assert_contains("Hello world")?;
        c.get("/about-wprs-e2e/")
            .await?
            .assert_status(200)?
            .assert_contains("Dedicated E2E static page content.")?;
        c.get("/category/engineering/")
            .await?
            .assert_status(200)?
            .assert_contains("Pagination Post")?;
        c.get("/tag/rust-tag/")
            .await?
            .assert_status(200)?
            .assert_contains("Pagination Post")?;
        c.get("/author/admin/")
            .await?
            .assert_status(200)?
            .assert_contains("Pagination Post")?;
        // Date archive from today's post year (read from REST post date)
        let post_json = c
            .get(&format!("/wp-json/wp/v2/posts/{last_post_id}"))
            .await?
            .assert_status(200)?
            .json()?;
        let date_str = post_json["date"].as_str().unwrap_or("2026-01-01");
        let year = &date_str[0..4];
        let month = &date_str[5..7];
        c.get(&format!("/{year}/{month}/"))
            .await?
            .assert_status(200)?
            .assert_contains("Pagination Post")?;
        c.get("/?s=E2E_UNIQUE_TOKEN")
            .await?
            .assert_status(200)?
            .assert_contains("Pagination Post")?;
        c.get("/page/2/")
            .await?
            .assert_status(200)?
            .assert_contains("Hello world")?;
        c.get("/this-route-definitely-does-not-exist-404/")
            .await?
            .assert_status(404)?;
        Ok(())
    })
    .await?;

    // 2. Comment submission & display via wp-comments-post.php
    ctx.check("comment_submission_and_display", || async {
        // Admin submits a comment (auto-approved) and verifies it displays on the single post
        let mut a = site.admin_client().await?;
        let post_id_s = last_post_id.to_string();
        let resp = a
            .post_form(
                "/wp-comments-post.php",
                &[
                    ("comment_post_ID", &post_id_s),
                    ("comment", "E2E live submitted comment body!"),
                    ("comment_parent", "0"),
                ],
            )
            .await?;
        resp.assert_status(302)?;
        let loc = resp
            .location()
            .ok_or("comment POST missing Location redirect")?;
        ensure!(
            loc.contains("#comment-"),
            "expected #comment- anchor in {loc:?}"
        );

        let mut c = site.client();
        let single_path = to_request_path(loc)
            .split('#')
            .next()
            .unwrap_or("/")
            .to_string();
        c.get(&single_path)
            .await?
            .assert_status(200)?
            .assert_contains("E2E live submitted comment body!")?;

        // Non-POST to wp-comments-post.php must return 405
        c.get("/wp-comments-post.php").await?.assert_status(405)?;
        Ok(())
    })
    .await?;

    // 3. All 4 shipped themes switching and rendering cleanly
    ctx.check("all_four_shipped_themes", || async {
        let mut a = site.admin_client().await?;
        let mut c = site.client();
        for theme in [
            "twentytwentyfour",
            "twentytwentythree",
            "twentytwentyone",
            "twentytwentyfive",
        ] {
            let themes_page = a
                .get("/wp-admin/themes.php")
                .await?
                .assert_status(200)?
                .text();
            let needle = format!("action=activate&stylesheet={theme}");
            if let Some(href) = extract_href_containing(&themes_page, &needle) {
                let act = a.get(&to_request_path(&href)).await?;
                act.assert_status(302)?;
            } else {
                // Fallback if already active or via CLI
                site.wp(&["theme", "activate", theme])?;
            }
            let home = c.get("/").await?;
            home.assert_status(200)?
                .assert_contains("<html")?
                .assert_contains("WPRS E2E Site")?;
            let style = c
                .get(&format!("/wp-content/themes/{theme}/style.css"))
                .await?;
            style.assert_status(200)?;
        }
        Ok(())
    })
    .await?;

    // 4. Feeds, Sitemaps, robots.txt, oEmbed
    ctx.check("feeds_sitemaps_robots_oembed", || async {
        let mut c = site.client();
        c.get("/feed/")
            .await?
            .assert_status(200)?
            .assert_contains("<rss")?;
        c.get("/comments/feed/")
            .await?
            .assert_status(200)?
            .assert_contains("<rss")?;
        c.get("/feed/atom/")
            .await?
            .assert_status(200)?
            .assert_contains("<feed")?;
        c.get("/feed/rdf/")
            .await?
            .assert_status(200)?
            .assert_contains("<rdf:RDF")?;
        c.get("/wp-sitemap.xml")
            .await?
            .assert_status(200)?
            .assert_contains("<sitemapindex")?;
        c.get("/wp-sitemap-posts-post-1.xml")
            .await?
            .assert_status(200)?
            .assert_contains("<urlset")?;
        c.get("/robots.txt")
            .await?
            .assert_status(200)?
            .assert_header_contains("content-type", "text/plain")?
            .assert_contains("User-agent:")?;

        let post_url = format!("{}/hello-world/", site.base_url());
        let encoded_url: String =
            url::form_urlencoded::byte_serialize(post_url.as_bytes()).collect();
        let oembed = c
            .get(&format!("/wp-json/oembed/1.0/embed?url={encoded_url}"))
            .await?;
        oembed.assert_status(200)?;
        let oj = oembed.json()?;
        ensure!(
            oj["type"].as_str() == Some("rich"),
            "unexpected oEmbed JSON: {oj}"
        );
        Ok(())
    })
    .await?;

    // A site icon appears in the RSS2 and Atom feeds
    ctx.check("feeds_with_site_icon", || async {
        let mut own = WprsSite::start().await?;
        let mut a = own.admin_client().await?;
        let nonce = a.fetch_rest_nonce().await?;
        let png = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==",
        )
        .map_err(|e| format!("png: {e}"))?;
        let media = a
            .request(
                "POST",
                "/wp-json/wp/v2/media",
                &[
                    ("X-WP-Nonce", &nonce),
                    ("Content-Type", "image/png"),
                    ("Content-Disposition", "attachment; filename=\"icon.png\""),
                ],
                &png,
                true,
            )
            .await?;
        media.assert_status(201)?;
        let media = media.json()?;
        let id = media["id"].as_i64().ok_or("missing media id")?.to_string();
        let url = media["source_url"].as_str().ok_or("missing media url")?;
        own.wp(&["option", "update", "site_icon", &id])?;
        own.restart().await?;
        let mut c = own.client();
        c.get("/feed/")
            .await?
            .assert_status(200)?
            .assert_contains(&format!(
                "<image>\n\t<url>{url}</url>\n\t<title>WPRS E2E Site</title>\n\t<link>{}</link>\n\t<width>32</width>\n\t<height>32</height>\n</image>",
                own.base_url()
            ))?;
        c.get("/feed/atom/")
            .await?
            .assert_status(200)?
            .assert_contains(&format!("<icon>{url}</icon>"))?;
        Ok(())
    })
    .await?;

    // 5. Static & upload asset serving: ETag/304, gzip/brotli, Range, SVG sandbox CSP, sensitive files blocked
    ctx.check("static_assets_compression_range_svg_and_blocks", || async {
        let uploads = site.root().join("wp-content/uploads");
        let sample_txt = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ".repeat(64);
        fs::write(uploads.join("e2e-range.txt"), &sample_txt)
            .map_err(|e| format!("write e2e-range.txt: {e}"))?;
        let sample_svg =
            r#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
        fs::write(uploads.join("e2e-vector.svg"), sample_svg)
            .map_err(|e| format!("write e2e-vector.svg: {e}"))?;
        fs::write(uploads.join(".secret-dotfile"), "TOP_SECRET_DOTFILE")
            .map_err(|e| format!("write dotfile: {e}"))?;
        fs::write(uploads.join("leak.sqlite"), "SQLITE_SECRET")
            .map_err(|e| format!("write leak.sqlite: {e}"))?;
        fs::write(uploads.join("leak.toml"), "TOML_SECRET")
            .map_err(|e| format!("write leak.toml: {e}"))?;

        let mut c = site.client();

        // ETag + 304 Not Modified
        let r1 = c.get("/wp-content/uploads/e2e-range.txt").await?;
        r1.assert_status(200)?
            .assert_header_contains("x-content-type-options", "nosniff")?;
        let etag = r1
            .header("etag")
            .ok_or("missing ETag on static asset")?
            .to_string();
        let r304 = c
            .get_with_headers(
                "/wp-content/uploads/e2e-range.txt",
                &[("If-None-Match", &etag)],
            )
            .await?;
        r304.assert_status(304)?;

        // Gzip compression
        let rgz = c
            .get_with_headers(
                "/wp-content/uploads/e2e-range.txt",
                &[("Accept-Encoding", "gzip")],
            )
            .await?;
        rgz.assert_status(200)?
            .assert_header_contains("content-encoding", "gzip")?;
        ensure!(
            rgz.decoded_body()? == sample_txt.as_bytes(),
            "gzip decoded body mismatch"
        );

        // Brotli compression
        let rbr = c
            .get_with_headers(
                "/wp-content/uploads/e2e-range.txt",
                &[("Accept-Encoding", "br")],
            )
            .await?;
        rbr.assert_status(200)?
            .assert_header_contains("content-encoding", "br")?;
        ensure!(
            rbr.decoded_body()? == sample_txt.as_bytes(),
            "brotli decoded body mismatch"
        );

        // HTTP Range (206 Partial Content) + unsatisfiable Range (416)
        let r206 = c
            .get_with_headers(
                "/wp-content/uploads/e2e-range.txt",
                &[("Range", "bytes=0-9")],
            )
            .await?;
        r206.assert_status(206)?
            .assert_header_contains("content-range", "bytes 0-9/")?;
        ensure!(
            r206.body == b"0123456789",
            "unexpected Range body: {:?}",
            r206.text()
        );
        let r416 = c
            .get_with_headers(
                "/wp-content/uploads/e2e-range.txt",
                &[("Range", "bytes=999999-1000000")],
            )
            .await?;
        r416.assert_status(416)?;

        // SVG sandbox CSP
        let rsvg = c.get("/wp-content/uploads/e2e-vector.svg").await?;
        rsvg.assert_status(200)?
            .assert_header_contains("content-type", "image/svg+xml")?
            .assert_header_contains("x-content-type-options", "nosniff")?
            .assert_header_contains("content-security-policy", "default-src 'none'; sandbox")?;

        // Dotfiles, config, and SQLite blocked
        for blocked in [
            "/wprs.toml",
            "/site.sqlite",
            "/.env",
            "/wp-content/uploads/.secret-dotfile",
            "/wp-content/uploads/leak.sqlite",
            "/wp-content/uploads/leak.toml",
            "/wp-content/../wprs.toml",
        ] {
            let rb = c.get(blocked).await?;
            rb.assert_status(404)?
                .assert_not_contains("AUTH_KEY")?
                .assert_not_contains("TOP_SECRET_DOTFILE")?
                .assert_not_contains("SQLITE_SECRET")?
                .assert_not_contains("TOML_SECRET")?;
        }
        Ok(())
    })
    .await?;

    Ok(())
}
