use std::{
    sync::{Arc, Barrier},
    thread,
    time::Duration,
};
use wprs_cache::{
    CommentQueryCacheEntry, MetaGroup, ObjectCache, PersistentCache, SharedCacheConfig,
    SharedGroup, SharedObjectCache,
};
use wprs_php::{Key, PhpArray, Value};

fn sample_alloptions(site_name: &[u8]) -> Value {
    let mut arr = PhpArray::new();
    arr.insert(
        Key::from_bytes(b"blogname".to_vec()),
        Value::String(site_name.to_vec()),
    );
    arr.insert(
        Key::from_bytes(b"siteurl".to_vec()),
        Value::String(b"https://example.test".to_vec()),
    );
    Value::Array(arr)
}

#[test]
fn cross_request_hits_and_write_invalidation() {
    let shared: Arc<dyn PersistentCache> = Arc::new(SharedObjectCache::new(SharedCacheConfig {
        max_entries: 1000,
        ttl_secs: 60,
    }));

    // Request 1 populates alloptions, post, meta, comment, term, object_terms, user.
    {
        let mut req1 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(req1.get_alloptions_ref(false).is_none());
        assert!(req1.add_alloptions(sample_alloptions(b"First"), true));

        let post = vec![
            ("ID".to_string(), Some(b"42".to_vec())),
            ("post_title".to_string(), Some(b"Hello".to_vec())),
        ];
        assert!(req1.get_post(42).is_none());
        req1.add_post(42, post.clone());
        req1.set_meta(MetaGroup::Post, 42, vec![(b"k".to_vec(), b"v".to_vec())]);
        req1.set_post_query("home".into(), true, vec![post.clone()]);

        let comment = vec![("comment_ID".to_string(), Some(b"7".to_vec()))];
        req1.add_comment(7, comment);
        req1.set_comment_query("c7".into(), CommentQueryCacheEntry::Count(1));

        let term = vec![("term_id".to_string(), Some(b"3".to_vec()))];
        req1.add_term(3, term);
        req1.set_object_terms("category", 42, vec![3]);

        let user = vec![
            ("ID".to_string(), Some(b"1".to_vec())),
            ("user_login".to_string(), Some(b"admin".to_vec())),
        ];
        req1.add_user(1, user, Some(b"admin".to_vec()));
    }

    // Request 2 hits everything from the shared cache without touching DB.
    {
        let mut req2 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        let all = req2.get_alloptions_ref(false).expect("alloptions L2 hit");
        if let Value::Array(arr) = all {
            assert_eq!(
                arr.get_bytes(b"blogname"),
                Some(&Value::String(b"First".to_vec()))
            );
        } else {
            panic!("expected array");
        }
        assert!(req2.has_post(42));
        assert_eq!(
            req2.get_post(42).unwrap()[1].1.as_deref(),
            Some(b"Hello".as_slice())
        );
        assert!(req2.has_meta(MetaGroup::Post, 42));
        assert_eq!(
            req2.get_meta(MetaGroup::Post, 42),
            Some([(b"k".to_vec(), b"v".to_vec())].as_slice())
        );
        assert!(req2.get_post_query("home", true).is_some());
        assert!(req2.has_comment(7));
        assert!(matches!(
            req2.get_comment_query("c7"),
            Some(CommentQueryCacheEntry::Count(1))
        ));
        assert!(req2.has_term(3));
        assert_eq!(req2.get_object_terms("category", 42), Some(vec![3]));
        assert!(req2.has_user(1));
        assert_eq!(req2.get_user_id_by_login(b"admin"), Some(1));
    }

    // SQL write on wp_posts invalidates posts & post queries, NOT options or users.
    shared.invalidate_sql("UPDATE `wp_posts` SET post_title = 'New' WHERE ID = 42");
    {
        let mut req3 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(!req3.has_post(42));
        assert!(req3.get_post(42).is_none());
        assert!(req3.get_post_query("home", true).is_none());
        // Options and users are untouched.
        assert!(req3.get_alloptions_ref(false).is_some());
        assert!(req3.has_user(1));
    }

    // SELECT and CREATE TEMPORARY TABLE must NOT invalidate anything.
    let epoch_before = shared.stats().write_epoch;
    shared.invalidate_sql("SELECT * FROM wp_options");
    shared.invalidate_sql("CREATE TEMPORARY TABLE `wprs_probe` LIKE `wp_options`");
    assert_eq!(shared.stats().write_epoch, epoch_before);

    // SQL write on wp_options invalidates options.
    shared.invalidate_sql(
        "UPDATE `wp_options` SET option_value = 'Second' WHERE option_name = 'blogname'",
    );
    {
        let mut req4 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(req4.get_alloptions_ref(false).is_none());
        assert!(req4.add_alloptions(sample_alloptions(b"Second"), true));
    }
    {
        let mut req5 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        let Value::Array(arr) = req5.get_alloptions_ref(false).unwrap() else {
            panic!("expected array");
        };
        assert_eq!(
            arr.get_bytes(b"blogname"),
            Some(&Value::String(b"Second".to_vec()))
        );
    }

    // Explicit flush clears everything across requests (wp cache flush).
    {
        let mut req6 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(req6.flush());
    }
    {
        let mut req7 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(req7.get_alloptions_ref(false).is_none());
        assert!(!req7.has_user(1));
        assert!(!req7.has_term(3));
    }
}

#[test]
fn epoch_prevents_stale_writeback_after_concurrent_invalidation() {
    let shared: Arc<dyn PersistentCache> = Arc::new(SharedObjectCache::new(SharedCacheConfig {
        max_entries: 100,
        ttl_secs: 60,
    }));

    // Reader starts and sees a miss on post 10 (captures epoch E).
    let mut reader = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
    assert!(reader.get_post(10).is_none());

    // Writer commits an UPDATE to wp_posts while reader is still querying DB.
    shared.invalidate_sql("UPDATE wp_posts SET post_title = 'Fresh' WHERE ID = 10");

    // Slow reader tries to populate L2 with the stale pre-write row.
    reader.add_post(10, vec![("post_title".into(), Some(b"Stale".to_vec()))]);

    // A subsequent request must NOT see the stale row in shared cache.
    let mut next = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
    assert!(!next.has_post(10));
    assert!(next.get_post(10).is_none());

    // Next request reads fresh data and populates L2 cleanly.
    next.add_post(10, vec![("post_title".into(), Some(b"Fresh".to_vec()))]);
    let mut third = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
    assert_eq!(
        third.get_post(10).unwrap()[0].1.as_deref(),
        Some(b"Fresh".as_slice())
    );
}

#[test]
fn bounded_eviction_and_ttl_expiry() {
    let shared: Arc<dyn PersistentCache> = Arc::new(SharedObjectCache::new(SharedCacheConfig {
        max_entries: 10,
        ttl_secs: 0,
    }));
    let mut cache = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
    for id in 1..=35 {
        cache.add_post(id, vec![("ID".into(), Some(id.to_string().into_bytes()))]);
    }
    let stats = shared.stats();
    assert!(
        stats.entries <= 10,
        "entries {} exceeded max_entries 10",
        stats.entries
    );
    assert!(stats.evictions > 0);

    // TTL expiry test (1 second TTL).
    let ttl_shared: Arc<dyn PersistentCache> =
        Arc::new(SharedObjectCache::new(SharedCacheConfig {
            max_entries: 100,
            ttl_secs: 1,
        }));
    {
        let mut c1 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&ttl_shared)));
        c1.add_post(1, vec![("ID".into(), Some(b"1".to_vec()))]);
    }
    {
        let mut c2 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&ttl_shared)));
        assert!(c2.get_post(1).is_some());
    }
    thread::sleep(Duration::from_millis(1100));
    {
        let mut c3 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&ttl_shared)));
        assert!(c3.get_post(1).is_none());
    }
}

#[test]
fn request_private_groups_and_filtered_alloptions_never_leak_across_requests() {
    let shared: Arc<dyn PersistentCache> = Arc::new(SharedObjectCache::new(SharedCacheConfig {
        max_entries: 100,
        ttl_secs: 60,
    }));

    // Request 1 stores user/auth-specific data in default/counts groups and a
    // filtered (non-shareable) alloptions copy.
    {
        let mut req1 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        req1.set(
            &Value::String(b"current_user_secret".to_vec()),
            Value::String(b"admin-only".to_vec()),
            b"default",
            0,
        )
        .unwrap();
        req1.set(
            &Value::String(b"posts-readable".to_vec()),
            Value::Int(99),
            b"counts",
            0,
        )
        .unwrap();
        req1.add_alloptions(sample_alloptions(b"FilteredForUser1"), false);
        req1.suspend_additions(&Value::Bool(true));
    }

    // Request 2 must NOT see any of request 1's private groups, filtered
    // alloptions, or suspension flag.
    {
        let mut req2 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(
            !req2
                .get(
                    &Value::String(b"current_user_secret".to_vec()),
                    b"default",
                    false
                )
                .unwrap()
                .found
        );
        assert!(
            !req2
                .get(&Value::String(b"posts-readable".to_vec()), b"counts", false)
                .unwrap()
                .found
        );
        assert!(req2.get_alloptions_ref(false).is_none());
        assert!(!req2.suspend_additions(&Value::Null));
    }
}

#[test]
fn concurrent_readers_and_writers_stay_coherent() {
    let shared: Arc<dyn PersistentCache> = Arc::new(SharedObjectCache::new(SharedCacheConfig {
        max_entries: 500,
        ttl_secs: 60,
    }));
    let threads = 6;
    let barrier = Arc::new(Barrier::new(threads));
    let mut handles = Vec::new();
    for tid in 0..threads {
        let shared = Arc::clone(&shared);
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            for iter in 0..100 {
                let mut cache = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
                let id = (iter % 20) as i64 + 1;
                if tid == 0 && iter % 5 == 0 {
                    shared.invalidate_group(SharedGroup::Posts);
                } else {
                    if cache.get_post(id).is_none() {
                        cache.add_post(id, vec![("ID".into(), Some(id.to_string().into_bytes()))]);
                    }
                    if let Some(row) = cache.get_post(id) {
                        assert_eq!(row[0].1.as_deref(), Some(id.to_string().as_bytes()));
                    }
                }
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    let stats = shared.stats();
    assert!(stats.hits > 0);
    assert!(stats.invalidations > 0);
}

#[test]
fn wp_query_and_readonly_sql_cache_invalidate_on_dependent_table_writes() {
    use wprs_cache::{SqlDepMask, WpQueryCacheEntry};

    let shared: Arc<dyn PersistentCache> = Arc::new(SharedObjectCache::new(SharedCacheConfig {
        max_entries: 1000,
        ttl_secs: 60,
    }));

    // Verify SqlDepMask refuses non-deterministic / session-dependent SQL.
    assert!(
        SqlDepMask::from_readonly_select("SELECT SQL_CALC_FOUND_ROWS ID FROM wp_posts").is_none()
    );
    assert!(SqlDepMask::from_readonly_select("SELECT FOUND_ROWS()").is_none());
    assert!(SqlDepMask::from_readonly_select("SELECT LAST_INSERT_ID()").is_none());
    assert!(SqlDepMask::from_readonly_select("SELECT * FROM wp_posts ORDER BY RAND()").is_none());
    assert!(
        SqlDepMask::from_readonly_select("SELECT * FROM wp_posts WHERE post_date < NOW()")
            .is_none()
    );
    assert!(SqlDepMask::from_readonly_select("UPDATE wp_posts SET post_title = 'x'").is_none());
    // Unmapped/custom tables map conservatively to SqlDepMask::OTHER.
    assert_eq!(
        SqlDepMask::from_readonly_select("SELECT * FROM wp_links"),
        Some(SqlDepMask::OTHER)
    );

    // WP_Query SQL allows SQL_CALC_FOUND_ROWS and tracks joined tables.
    let wpq_sql = "SELECT SQL_CALC_FOUND_ROWS wp_posts.ID FROM wp_posts LEFT JOIN wp_term_relationships ON (wp_posts.ID = wp_term_relationships.object_id) WHERE 1=1";
    let wpq_mask = SqlDepMask::from_wp_query_sql(wpq_sql).expect("valid wp_query mask");
    assert!(wpq_mask.contains(SharedGroup::Posts));
    assert!(wpq_mask.contains(SharedGroup::Terms));
    assert!(wpq_mask.contains(SharedGroup::ObjectTerms));

    // Read-only template lookup SQL tracks posts + terms + object_terms.
    let tpl_sql = "SELECT p.* FROM wp_posts p WHERE p.post_type = 'wp_template' AND p.ID IN (SELECT tr.object_id FROM wp_term_relationships tr INNER JOIN wp_term_taxonomy tt ON tr.term_taxonomy_id = tt.term_taxonomy_id INNER JOIN wp_terms t ON tt.term_id = t.term_id)";
    let tpl_mask = SqlDepMask::from_readonly_select(tpl_sql).expect("valid readonly mask");

    // Request 1 populates wp_query, sql_rows, sql_column, options_derived, and salted term-queries.
    {
        let mut req1 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        let wpq_stamp = req1.dep_stamp(wpq_mask).unwrap();
        req1.set_wp_query(
            "home_main".into(),
            WpQueryCacheEntry::Ids {
                ids: vec![5, 1],
                found_posts: 6,
            },
            wpq_stamp,
        );
        let tpl_stamp = req1.dep_stamp(tpl_mask).unwrap();
        req1.set_sql_rows(
            tpl_sql.into(),
            vec![vec![("ID".into(), Some(b"99".to_vec()))]],
            tpl_stamp,
        );
        req1.set_sql_column(
            "SELECT ID FROM wp_posts WHERE post_type = 'page'".into(),
            vec![b"2".to_vec()],
            req1.dep_stamp(SqlDepMask::single(SharedGroup::Posts))
                .unwrap(),
        );
        req1.set_options_derived("wp_rewrite", Arc::new(String::from("compiled-rules")));
        let salt = req1.get_last_changed(b"terms");
        req1.set_salted(
            &Value::String(b"tq:1".to_vec()),
            Value::Int(42),
            b"term-queries",
            &[salt],
            0,
        )
        .unwrap();
        req1.add(
            &Value::String(b"admin-slug".to_vec()),
            Value::Int(1),
            b"userslugs",
            0,
        )
        .unwrap();
        req1.add(
            &Value::String(b"admin@example.test".to_vec()),
            Value::Int(1),
            b"useremail",
            0,
        )
        .unwrap();
    }

    // Request 2 hits all of them across requests.
    {
        let mut req2 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(matches!(
            req2.get_wp_query("home_main", wpq_mask),
            Some(WpQueryCacheEntry::Ids { ref ids, found_posts: 6 }) if ids == &[5, 1]
        ));
        assert_eq!(req2.get_sql_rows(tpl_sql, tpl_mask).unwrap().len(), 1);
        assert_eq!(
            req2.get_sql_column(
                "SELECT ID FROM wp_posts WHERE post_type = 'page'",
                SqlDepMask::single(SharedGroup::Posts)
            )
            .unwrap(),
            vec![b"2".to_vec()]
        );
        assert_eq!(
            req2.get_options_derived::<String>("wp_rewrite")
                .as_deref()
                .map(String::as_str),
            Some("compiled-rules")
        );
        let salt = req2.get_last_changed(b"terms");
        assert_eq!(
            req2.get_salted(&Value::String(b"tq:1".to_vec()), b"term-queries", &[salt])
                .unwrap(),
            Some(Value::Int(42))
        );
        assert_eq!(
            req2.get(&Value::String(b"admin-slug".to_vec()), b"userslugs", false)
                .unwrap()
                .value,
            Value::Int(1)
        );
        assert_eq!(
            req2.get(
                &Value::String(b"admin@example.test".to_vec()),
                b"useremail",
                false
            )
            .unwrap()
            .value,
            Value::Int(1)
        );
    }

    // Writing to wp_term_relationships invalidates term-joined wp_query, template query, and term-queries,
    // while leaving posts-only sql_column and options_derived intact.
    shared.invalidate_sql(
        "INSERT INTO wp_term_relationships (object_id, term_taxonomy_id) VALUES (1, 2)",
    );
    {
        let mut req3 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(req3.get_wp_query("home_main", wpq_mask).is_none());
        assert!(req3.get_sql_rows(tpl_sql, tpl_mask).is_none());
        let salt = req3.get_last_changed(b"terms");
        assert_eq!(
            req3.get_salted(&Value::String(b"tq:1".to_vec()), b"term-queries", &[salt])
                .unwrap(),
            None
        );
        assert!(
            req3.get_sql_column(
                "SELECT ID FROM wp_posts WHERE post_type = 'page'",
                SqlDepMask::single(SharedGroup::Posts)
            )
            .is_some()
        );
        assert!(req3.get_options_derived::<String>("wp_rewrite").is_some());
    }

    // Writing to wp_options invalidates options_derived.
    shared.invalidate_sql(
        "UPDATE wp_options SET option_value = '' WHERE option_name = 'permalink_structure'",
    );
    {
        let mut req4 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(req4.get_options_derived::<String>("wp_rewrite").is_none());
    }
}

#[test]
fn sharded_shared_cache_high_concurrency_stress() {
    let shared: Arc<dyn PersistentCache> = Arc::new(SharedObjectCache::new(SharedCacheConfig {
        max_entries: 4000,
        ttl_secs: 60,
    }));
    let threads = 16;
    let barrier = Arc::new(Barrier::new(threads));
    let mut handles = Vec::new();
    for tid in 0..threads {
        let shared = Arc::clone(&shared);
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            for iter in 0..200 {
                let mut cache = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
                let id = ((tid * 31 + iter) % 128) as i64 + 1;
                if tid == 0 && iter % 25 == 0 {
                    shared.invalidate_sql("UPDATE wp_posts SET post_modified = '2026-12-01'");
                } else {
                    if cache.get_post(id).is_none() {
                        cache.add_post(id, vec![("ID".into(), Some(id.to_string().into_bytes()))]);
                    }
                    if let Some(row) = cache.get_post(id) {
                        assert_eq!(row[0].1.as_deref(), Some(id.to_string().as_bytes()));
                    }
                }
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    let stats = shared.stats();
    assert!(stats.hits > 0);
    assert!(stats.entries <= 4000);
}

#[test]
fn page_cache_coherence_bypass_and_304_etag() {
    use wprs_cache::{
        PageCache, PageCacheConfig, PageCacheKey, PageCacheLookup,
        page_cache::{is_request_cacheable, is_response_cacheable},
    };

    // Request eligibility rules: anonymous GET/HEAD only, no auth/commenter/postpass cookies, no POST.
    assert!(is_request_cacheable(
        "GET",
        "/",
        "",
        &[],
        false,
        false,
        false
    ));
    assert!(is_request_cacheable(
        "HEAD",
        "/?p=1",
        "p=1",
        &[],
        false,
        false,
        false
    ));
    assert!(!is_request_cacheable(
        "POST",
        "/",
        "",
        &[],
        false,
        false,
        false
    ));
    assert!(!is_request_cacheable(
        "GET",
        "/wp-admin/",
        "",
        &[],
        false,
        false,
        false
    ));
    assert!(!is_request_cacheable(
        "GET",
        "/wp-login.php",
        "",
        &[],
        false,
        false,
        false
    ));
    assert!(!is_request_cacheable(
        "GET",
        "/",
        "preview=true",
        &[],
        false,
        false,
        false
    ));
    assert!(!is_request_cacheable(
        "GET",
        "/",
        "",
        &[],
        true,
        false,
        false
    ));
    assert!(!is_request_cacheable(
        "GET",
        "/",
        "",
        &[],
        false,
        true,
        false
    ));
    assert!(!is_request_cacheable(
        "GET",
        "/",
        "",
        &[(b"wordpress_logged_in_abc".to_vec(), b"tok".to_vec())],
        false,
        false,
        false
    ));
    assert!(!is_request_cacheable(
        "GET",
        "/",
        "",
        &[(b"comment_author_hash".to_vec(), b"Alice".to_vec())],
        false,
        false,
        false
    ));
    assert!(!is_request_cacheable(
        "GET",
        "/",
        "",
        &[(b"wp-postpass_abc".to_vec(), b"pw".to_vec())],
        false,
        false,
        false
    ));

    // Response eligibility rules: 200/301/404, no Set-Cookie, no private/no-store.
    assert!(is_response_cacheable(
        200,
        &[("Content-Type".into(), "text/html".into())],
        100
    ));
    assert!(is_response_cacheable(404, &[], 50));
    assert!(!is_response_cacheable(302, &[], 0));
    assert!(!is_response_cacheable(500, &[], 0));
    assert!(!is_response_cacheable(
        200,
        &[("Set-Cookie".into(), "a=b".into())],
        100
    ));
    assert!(!is_response_cacheable(
        200,
        &[("Cache-Control".into(), "private, max-age=60".into())],
        100
    ));
    assert!(!is_response_cacheable(
        200,
        &[("Cache-Control".into(), "no-store".into())],
        100
    ));

    // Shared write_epoch between SharedObjectCache and PageCache guarantees instant invalidation.
    let shared = Arc::new(SharedObjectCache::new(SharedCacheConfig::default()));
    let page_cache = PageCache::new(
        PageCacheConfig {
            max_entries: 100,
            ttl_secs: 60,
        },
        shared.write_epoch_arc(),
    );
    let key = PageCacheKey {
        host: "127.0.0.1:8081".into(),
        is_ssl: false,
        path: "/".into(),
        query: String::new(),
        mobile: false,
        ie: Some(false),
        origin: Vec::new(),
        accept: Vec::new(),
    };

    assert!(matches!(
        page_cache.lookup(&key, None),
        PageCacheLookup::Miss
    ));
    let epoch = page_cache.current_epoch();
    let stored = page_cache
        .store(
            key.clone(),
            200,
            vec![("Content-Type".into(), "text/html; charset=UTF-8".into())],
            b"<html>Hello</html>".to_vec(),
            epoch,
        )
        .expect("cacheable response stored");
    assert!(!stored.etag.is_empty());

    // Warm hit returns exact bytes.
    match page_cache.lookup(&key, None) {
        PageCacheLookup::Hit(resp) => {
            assert_eq!(resp.status, 200);
            assert_eq!(resp.body.as_ref(), b"<html>Hello</html>");
            assert_eq!(resp.etag, stored.etag);
        }
        other => panic!("expected Hit, got {other:?}"),
    }

    // Matching If-None-Match (exact or weak W/) returns 304 NotModified.
    assert!(matches!(
        page_cache.lookup(&key, Some(stored.etag.as_bytes())),
        PageCacheLookup::NotModified { .. }
    ));
    let weak = format!("W/{}", stored.etag);
    assert!(matches!(
        page_cache.lookup(&key, Some(weak.as_bytes())),
        PageCacheLookup::NotModified { .. }
    ));

    // Any DB write instantly invalidates PageCache in O(1).
    shared.invalidate_sql("UPDATE wp_posts SET post_title = 'Updated' WHERE ID = 1");
    assert!(matches!(
        page_cache.lookup(&key, None),
        PageCacheLookup::Miss
    ));

    // Stale write-back with pre-write epoch is rejected.
    assert!(
        page_cache
            .store(key.clone(), 200, vec![], b"stale".to_vec(), epoch)
            .is_none()
    );
    assert!(matches!(
        page_cache.lookup(&key, None),
        PageCacheLookup::Miss
    ));
}

#[test]
fn page_cache_precompress_gzip_and_borrowed_key_lookup() {
    use flate2::read::GzDecoder;
    use std::io::Read;
    use wprs_cache::{
        PageCache, PageCacheConfig, PageCacheKey, PageCacheKeyRef, PageCacheLookup,
        page_cache::{accepts_gzip, is_compressible_content_type},
    };

    assert!(!accepts_gzip(None));
    assert!(!accepts_gzip(Some(b"identity")));
    assert!(!accepts_gzip(Some(b"br, deflate")));
    assert!(!accepts_gzip(Some(b"gzip;q=0")));
    assert!(!accepts_gzip(Some(b"deflate, gzip; q=0.0")));
    assert!(accepts_gzip(Some(b"gzip")));
    assert!(accepts_gzip(Some(b"deflate, gzip, br")));
    assert!(accepts_gzip(Some(b"x-gzip;q=0.5")));

    assert!(is_compressible_content_type("text/html; charset=UTF-8"));
    assert!(is_compressible_content_type("application/json"));
    assert!(is_compressible_content_type(
        "application/rss+xml; charset=UTF-8"
    ));
    assert!(is_compressible_content_type("image/svg+xml"));
    assert!(!is_compressible_content_type("image/png"));
    assert!(!is_compressible_content_type("font/woff2"));

    let cache = PageCache::new(PageCacheConfig::default(), None);
    let key = PageCacheKey {
        host: "example.com".into(),
        is_ssl: false,
        path: "/".into(),
        query: "p=1".into(),
        mobile: false,
        ie: Some(false),
        origin: Vec::new(),
        accept: b"text/html".to_vec(),
    };
    let html = format!(
        "<!doctype html><html><body>{}</body></html>",
        "Hello WPRS! ".repeat(40)
    );
    let epoch = cache.current_epoch();
    let stored = cache
        .store(
            key,
            200,
            vec![("Content-Type".into(), "text/html; charset=UTF-8".into())],
            html.as_bytes().to_vec(),
            epoch,
        )
        .expect("stored");
    assert!(stored.is_compressible());
    assert!(
        !stored.is_gzip_cached(),
        "gzip must not be compressed eagerly during PageCache::store"
    );
    assert!(
        !stored.is_brotli_cached(),
        "brotli must not be compressed eagerly during PageCache::store"
    );
    let gz = stored
        .get_or_init_gzip()
        .expect("compressible HTML compressed on demand");
    assert!(stored.is_gzip_cached());
    assert!(
        !stored.is_brotli_cached(),
        "requesting gzip must leave brotli uninitialized"
    );
    assert!(gz.len() < stored.body.len());

    // Decompress and verify 100% byte-for-byte parity.
    let mut decoder = GzDecoder::new(gz.as_ref());
    let mut roundtrip = Vec::new();
    decoder.read_to_end(&mut roundtrip).unwrap();
    assert_eq!(roundtrip, html.as_bytes());

    // Borrowed lookup with mixed-case Host matches without allocating.
    let key_ref = PageCacheKeyRef {
        host: "EXAMPLE.COM",
        is_ssl: false,
        path: "/",
        query: "p=1",
        mobile: false,
        ie: Some(false),
        origin: b"",
        accept: b"text/html",
    };
    match cache.lookup_ref(&key_ref, None) {
        PageCacheLookup::Hit(hit) => {
            assert_eq!(hit.body.as_ref(), html.as_bytes());
            assert_eq!(hit.get_or_init_gzip().map(|b| b.len()), Some(gz.len()));
        }
        other => panic!("expected Hit, got {other:?}"),
    }

    // Already-encoded or binary responses are NOT pre-compressed.
    let bin_key = PageCacheKey {
        host: "example.com".into(),
        is_ssl: false,
        path: "/img".into(),
        query: String::new(),
        mobile: false,
        ie: Some(false),
        origin: Vec::new(),
        accept: Vec::new(),
    };
    let bin = cache
        .store(
            bin_key,
            200,
            vec![("Content-Type".into(), "image/png".into())],
            vec![0u8; 1024],
            epoch,
        )
        .expect("stored");
    assert!(!bin.is_compressible());
    assert!(bin.get_or_init_gzip().is_none());
    assert!(bin.get_or_init_brotli().is_none());
}

#[test]
fn page_cache_precompress_brotli_and_rfc9110_negotiation() {
    use brotli::Decompressor;
    use std::io::Read;
    use wprs_cache::{
        AcceptedEncodings, ContentEncoding, PageCache, PageCacheConfig, PageCacheKey,
        page_cache::{accepts_br, accepts_gzip},
    };

    // Strict parity invariant: absent header or identity -> Identity.
    assert_eq!(
        AcceptedEncodings::parse(None).choose(true, true),
        ContentEncoding::Identity
    );
    assert_eq!(
        AcceptedEncodings::parse(Some(b"identity")).choose(true, true),
        ContentEncoding::Identity
    );
    assert_eq!(
        AcceptedEncodings::parse(Some(b"deflate")).choose(true, true),
        ContentEncoding::Identity
    );
    assert!(!accepts_br(None));
    assert!(!accepts_br(Some(b"gzip")));
    assert!(!accepts_br(Some(b"br;q=0")));
    assert!(accepts_br(Some(b"br")));
    assert!(accepts_br(Some(b"gzip, deflate, br")));

    // Prefer br over gzip on equal q-values; honor explicit q-values and q=0.
    assert_eq!(
        AcceptedEncodings::parse(Some(b"gzip, deflate, br")).choose(true, true),
        ContentEncoding::Brotli
    );
    assert_eq!(
        AcceptedEncodings::parse(Some(b"gzip;q=1.0, br;q=0.5")).choose(true, true),
        ContentEncoding::Gzip
    );
    assert_eq!(
        AcceptedEncodings::parse(Some(b"br;q=0, gzip")).choose(true, true),
        ContentEncoding::Gzip
    );
    assert_eq!(
        AcceptedEncodings::parse(Some(b"br, gzip;q=0")).choose(true, true),
        ContentEncoding::Brotli
    );
    assert_eq!(
        AcceptedEncodings::parse(Some(b"br;q=0, gzip;q=0")).choose(true, true),
        ContentEncoding::Identity
    );
    assert!(!accepts_gzip(Some(b"br, gzip;q=0")));
    assert_eq!(
        AcceptedEncodings::parse(Some(b"br")).choose(false, true),
        ContentEncoding::Identity
    );
    assert_eq!(
        AcceptedEncodings::parse(Some(b"br, gzip")).choose(false, true),
        ContentEncoding::Gzip
    );

    // Pre-compresses compressible HTML into both gzip and brotli with exact round-trip parity.
    let cache = PageCache::with_epochs(PageCacheConfig::default(), None);
    let key = PageCacheKey {
        host: "example.com".into(),
        is_ssl: false,
        path: "/".into(),
        query: String::new(),
        mobile: false,
        ie: Some(false),
        origin: Vec::new(),
        accept: b"text/html".to_vec(),
    };
    let html = format!(
        "<!doctype html><html><head><title>WPRS</title></head><body>{}</body></html>",
        "<article class=\"post\"><h2>Hello WPRS</h2><p>Paragraph text for brotli benchmark.</p></article>\n".repeat(40)
    );
    let stamp = cache.current_stamp(wprs_cache::PageDepMask::ALL);
    let stored = cache
        .store_with_stamp(
            key,
            200,
            vec![("Content-Type".into(), "text/html; charset=UTF-8".into())],
            html.as_bytes().to_vec(),
            stamp,
        )
        .expect("stored");
    assert!(stored.is_compressible());
    assert!(!stored.is_gzip_cached());
    assert!(!stored.is_brotli_cached());
    let br = stored
        .get_or_init_brotli()
        .expect("brotli compressed on demand");
    assert!(stored.is_brotli_cached());
    assert!(
        !stored.is_gzip_cached(),
        "requesting brotli must leave gzip uninitialized"
    );
    let gz = stored
        .get_or_init_gzip()
        .expect("gzip compressed on demand");
    assert!(stored.is_gzip_cached());
    assert!(br.len() < stored.body.len());
    assert!(br.len() <= gz.len());

    let mut decoder = Decompressor::new(br.as_ref(), 4096);
    let mut roundtrip = Vec::new();
    decoder.read_to_end(&mut roundtrip).unwrap();
    assert_eq!(roundtrip, html.as_bytes());
}

#[test]
fn granular_page_cache_invalidation_preserves_unrelated_routes_and_never_serves_stale() {
    use wprs_cache::{
        PageCache, PageCacheConfig, PageCacheKey, PageCacheLookup, PageDepMask, SqlDepMask,
        page_cache::classify_page_dep_mask,
    };

    // Verify route classifier and SqlDepMask mapping.
    assert_eq!(
        classify_page_dep_mask("/wp-json/wp/v2/categories", ""),
        PageDepMask::TERMS | PageDepMask::OPTIONS
    );
    assert_eq!(
        classify_page_dep_mask("/", "rest_route=%2Fwp%2Fv2%2Ftags"),
        PageDepMask::TERMS | PageDepMask::OPTIONS
    );
    assert_eq!(
        classify_page_dep_mask("/wp-json/wp/v2/categories", "post=1"),
        PageDepMask::TERMS | PageDepMask::POSTS | PageDepMask::OPTIONS
    );
    assert_eq!(
        classify_page_dep_mask("/wp-json/wp/v2/categories", "_embed=1"),
        PageDepMask::ALL
    );
    assert_eq!(
        classify_page_dep_mask("/wp-json/wp/v2/users", ""),
        PageDepMask::USERS | PageDepMask::POSTS | PageDepMask::OPTIONS
    );
    assert_eq!(
        classify_page_dep_mask("/wp-json/wp/v2/media", ""),
        PageDepMask::POSTS | PageDepMask::OPTIONS
    );
    assert_eq!(
        classify_page_dep_mask("/wp-json/wp/v2/comments", ""),
        PageDepMask::COMMENTS | PageDepMask::POSTS | PageDepMask::USERS | PageDepMask::OPTIONS
    );
    assert_eq!(
        classify_page_dep_mask("/wp-json/wp/v2/types", ""),
        PageDepMask::OPTIONS
    );
    assert_eq!(
        classify_page_dep_mask("/robots.txt", ""),
        PageDepMask::OPTIONS
    );
    assert_eq!(classify_page_dep_mask("/", ""), PageDepMask::ALL);

    let sql_mask = SqlDepMask::single(SharedGroup::Terms).with(SharedGroup::Options);
    assert_eq!(
        PageDepMask::from_sql_dep_mask(sql_mask),
        PageDepMask::TERMS | PageDepMask::OPTIONS
    );

    let make_key = |path: &str| PageCacheKey {
        host: "127.0.0.1:8081".into(),
        is_ssl: false,
        path: path.into(),
        query: String::new(),
        mobile: false,
        ie: Some(false),
        origin: Vec::new(),
        accept: Vec::new(),
    };

    let shared = Arc::new(SharedObjectCache::new(SharedCacheConfig::default()));
    let page_cache = PageCache::with_epochs(PageCacheConfig::default(), shared.page_epochs_arc());

    let store_route = |path: &str, body: &[u8]| {
        let mask = classify_page_dep_mask(path, "");
        let stamp = page_cache.current_stamp(mask);
        page_cache
            .store_with_stamp(
                make_key(path),
                200,
                vec![("Content-Type".into(), "application/json".into())],
                body.to_vec(),
                stamp,
            )
            .expect("route stored");
    };
    let is_hit = |path: &str| {
        matches!(
            page_cache.lookup(&make_key(path), None),
            PageCacheLookup::Hit(_)
        )
    };

    let populate_all = || {
        store_route("/", b"<html>home</html>");
        store_route("/wp-json/wp/v2/categories", b"[{\"id\":1}]");
        store_route("/wp-json/wp/v2/tags", b"[]");
        store_route("/wp-json/wp/v2/users", b"[{\"id\":1}]");
        store_route("/wp-json/wp/v2/media", b"[]");
        store_route("/wp-json/wp/v2/comments", b"[{\"id\":1}]");
        store_route("/wp-json/wp/v2/types", b"{}");
    };
    populate_all();

    // 1. Comment-only write invalidates `/` and `/wp/v2/comments`,
    //    while preserving categories, tags, users, media, and types!
    shared.invalidate_sql(
        "INSERT INTO wp_comments (comment_post_ID, comment_content) VALUES (1, 'Nice post')",
    );
    assert!(!is_hit("/"));
    assert!(!is_hit("/wp-json/wp/v2/comments"));
    assert!(is_hit("/wp-json/wp/v2/categories"));
    assert!(is_hit("/wp-json/wp/v2/tags"));
    assert!(is_hit("/wp-json/wp/v2/users"));
    assert!(is_hit("/wp-json/wp/v2/media"));
    assert!(is_hit("/wp-json/wp/v2/types"));

    // 2. Postmeta / posts write invalidates media, users (has_published_posts),
    //    comments, and `/`, while preserving categories, tags, and types!
    populate_all();
    shared.invalidate_sql(
        "UPDATE wp_postmeta SET meta_value = 'updated' WHERE post_id = 1 AND meta_key = '_edit_lock'",
    );
    assert!(!is_hit("/"));
    assert!(!is_hit("/wp-json/wp/v2/media"));
    assert!(!is_hit("/wp-json/wp/v2/users"));
    assert!(!is_hit("/wp-json/wp/v2/comments"));
    assert!(is_hit("/wp-json/wp/v2/categories"));
    assert!(is_hit("/wp-json/wp/v2/tags"));
    assert!(is_hit("/wp-json/wp/v2/types"));

    // 3. Term write invalidates categories, tags, and `/`,
    //    while preserving users, media, comments, and types!
    populate_all();
    shared.invalidate_sql("UPDATE wp_terms SET name = 'News' WHERE term_id = 1");
    assert!(!is_hit("/"));
    assert!(!is_hit("/wp-json/wp/v2/categories"));
    assert!(!is_hit("/wp-json/wp/v2/tags"));
    assert!(is_hit("/wp-json/wp/v2/users"));
    assert!(is_hit("/wp-json/wp/v2/media"));
    assert!(is_hit("/wp-json/wp/v2/comments"));
    assert!(is_hit("/wp-json/wp/v2/types"));

    // 4. User write invalidates users, comments, and `/`,
    //    while preserving categories, tags, media, and types!
    populate_all();
    shared.invalidate_sql("UPDATE wp_users SET display_name = 'Admin 2' WHERE ID = 1");
    assert!(!is_hit("/"));
    assert!(!is_hit("/wp-json/wp/v2/users"));
    assert!(!is_hit("/wp-json/wp/v2/comments"));
    assert!(is_hit("/wp-json/wp/v2/categories"));
    assert!(is_hit("/wp-json/wp/v2/tags"));
    assert!(is_hit("/wp-json/wp/v2/media"));
    assert!(is_hit("/wp-json/wp/v2/types"));

    // 5. Options write bumps the global epoch, invalidating EVERYTHING immediately!
    populate_all();
    shared.invalidate_sql(
        "UPDATE wp_options SET option_value = 'New Blog' WHERE option_name = 'blogname'",
    );
    assert!(!is_hit("/"));
    assert!(!is_hit("/wp-json/wp/v2/categories"));
    assert!(!is_hit("/wp-json/wp/v2/tags"));
    assert!(!is_hit("/wp-json/wp/v2/users"));
    assert!(!is_hit("/wp-json/wp/v2/media"));
    assert!(!is_hit("/wp-json/wp/v2/comments"));
    assert!(!is_hit("/wp-json/wp/v2/types"));

    // 6. Unrecognized DDL / OTHER write bumps the global epoch, invalidating EVERYTHING!
    populate_all();
    shared.invalidate_sql("ALTER TABLE wp_custom_table ADD COLUMN flag INT");
    assert!(!is_hit("/wp-json/wp/v2/categories"));
    assert!(!is_hit("/wp-json/wp/v2/types"));

    // 7. Stale write-back after a relevant bucket write is rejected, while an unrelated
    //    bucket write does NOT block storing an independent route.
    let cat_stamp = page_cache.current_stamp(PageDepMask::TERMS | PageDepMask::OPTIONS);
    shared.invalidate_sql("INSERT INTO wp_comments (comment_post_ID) VALUES (1)");
    assert!(
        page_cache
            .store_with_stamp(
                make_key("/wp-json/wp/v2/categories"),
                200,
                vec![],
                b"still-fresh".to_vec(),
                cat_stamp,
            )
            .is_some()
    );
    let stale_cat_stamp = page_cache.current_stamp(PageDepMask::TERMS | PageDepMask::OPTIONS);
    shared.invalidate_sql("UPDATE wp_terms SET slug = 'changed' WHERE term_id = 1");
    assert!(
        page_cache
            .store_with_stamp(
                make_key("/wp-json/wp/v2/categories"),
                200,
                vec![],
                b"stale".to_vec(),
                stale_cat_stamp,
            )
            .is_none()
    );

    // 8. Standalone PageCache::invalidate_sql (no SharedObjectCache) obeys the same rules.
    let standalone = PageCache::with_epochs(PageCacheConfig::default(), None);
    let s_cat = standalone.current_stamp(PageDepMask::TERMS | PageDepMask::OPTIONS);
    let s_home = standalone.current_stamp(PageDepMask::ALL);
    standalone
        .store_with_stamp(
            make_key("/wp-json/wp/v2/categories"),
            200,
            vec![],
            b"cat".to_vec(),
            s_cat,
        )
        .unwrap();
    standalone
        .store_with_stamp(make_key("/"), 200, vec![], b"home".to_vec(), s_home)
        .unwrap();
    standalone.invalidate_sql("SELECT * FROM wp_options");
    standalone.invalidate_sql("CREATE TEMPORARY TABLE probe LIKE wp_posts");
    assert!(matches!(
        standalone.lookup(&make_key("/"), None),
        PageCacheLookup::Hit(_)
    ));
    standalone.invalidate_sql("DELETE FROM wp_comments WHERE comment_ID = 9");
    assert!(matches!(
        standalone.lookup(&make_key("/"), None),
        PageCacheLookup::Miss
    ));
    assert!(matches!(
        standalone.lookup(&make_key("/wp-json/wp/v2/categories"), None),
        PageCacheLookup::Hit(_)
    ));
    standalone.invalidate_sql("UPDATE wp_options SET option_value = 'x' WHERE option_name = 'y'");
    assert!(matches!(
        standalone.lookup(&make_key("/wp-json/wp/v2/categories"), None),
        PageCacheLookup::Miss
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn single_flight_64_concurrent_misses_invoke_producer_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Barrier as AsyncBarrier;
    use wprs_cache::{
        FlightOutcome, FlightSlot, PageCache, PageCacheConfig, PageCacheKey, PageCacheLookup,
        PageDepMask,
    };

    let cache = Arc::new(PageCache::with_epochs(PageCacheConfig::default(), None));
    let key = PageCacheKey {
        host: "127.0.0.1:8081".into(),
        is_ssl: false,
        path: "/stampede".into(),
        query: String::new(),
        mobile: false,
        ie: Some(false),
        origin: Vec::new(),
        accept: b"text/html".to_vec(),
    };
    let expected_body = format!("<html>{}</html>", "Single-flight payload ".repeat(30));
    let producer_calls = Arc::new(AtomicUsize::new(0));
    let n = 64usize;
    let barrier = Arc::new(AsyncBarrier::new(n));

    let mut handles = Vec::with_capacity(n);
    for _ in 0..n {
        let cache = Arc::clone(&cache);
        let key = key.clone();
        let expected_body = expected_body.clone();
        let producer_calls = Arc::clone(&producer_calls);
        let barrier = Arc::clone(&barrier);
        handles.push(tokio::spawn(async move {
            barrier.wait().await;
            match cache.acquire_flight(key, PageDepMask::ALL, None) {
                FlightSlot::Leader(guard) => {
                    producer_calls.fetch_add(1, Ordering::SeqCst);
                    // Hold the flight open briefly so all 63 peers coalesce onto us.
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    guard
                        .finish_store(
                            200,
                            vec![("Content-Type".into(), "text/html; charset=UTF-8".into())],
                            expected_body.into_bytes(),
                        )
                        .expect("leader stored response")
                }
                FlightSlot::Follower(waiter) => match waiter.wait().await {
                    FlightOutcome::Cached(resp) => resp,
                    FlightOutcome::Bypass => panic!("expected Cached outcome for follower"),
                },
                FlightSlot::Hit(resp) => resp,
                FlightSlot::NotModified { .. } | FlightSlot::Disabled => {
                    panic!("unexpected slot")
                }
            }
        }));
    }

    let mut first_etag = None;
    for handle in handles {
        let resp = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("task did not deadlock")
            .expect("task succeeded");
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body.as_ref(), expected_body.as_bytes());
        assert!(resp.is_compressible());
        assert!(resp.get_or_init_gzip().is_some());
        assert!(resp.get_or_init_brotli().is_some());
        if let Some(etag) = &first_etag {
            assert_eq!(&resp.etag, etag);
        } else {
            first_etag = Some(resp.etag.clone());
        }
    }

    assert_eq!(
        producer_calls.load(Ordering::SeqCst),
        1,
        "producer must run exactly once across 64 concurrent misses"
    );
    let stats = cache.stats();
    assert_eq!(stats.stores, 1);
    assert_eq!(stats.coalesced + stats.hits, (n - 1) as u64);
    assert!(matches!(cache.lookup(&key, None), PageCacheLookup::Hit(_)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn single_flight_panic_and_non_cacheable_fallback_wake_all_waiters() {
    use tokio::sync::Barrier as AsyncBarrier;
    use wprs_cache::{
        FlightOutcome, FlightSlot, PageCache, PageCacheConfig, PageCacheKey, PageDepMask,
    };

    let cache = Arc::new(PageCache::with_epochs(PageCacheConfig::default(), None));

    // Case 1: Leader panics -> RAII FlightGuard drop wakes all followers cleanly with Bypass,
    // and removes the in-flight entry so a later request can populate normally.
    let panic_key = PageCacheKey {
        host: "127.0.0.1:8081".into(),
        is_ssl: false,
        path: "/panic-route".into(),
        query: String::new(),
        mobile: false,
        ie: Some(false),
        origin: Vec::new(),
        accept: Vec::new(),
    };
    let leader_slot = cache.acquire_flight(panic_key.clone(), PageDepMask::ALL, None);
    let FlightSlot::Leader(leader_guard) = leader_slot else {
        panic!("expected leader");
    };
    let followers = 16usize;
    let ready = Arc::new(AsyncBarrier::new(followers + 1));
    let mut waiter_handles = Vec::with_capacity(followers);
    for _ in 0..followers {
        let FlightSlot::Follower(waiter) =
            cache.acquire_flight(panic_key.clone(), PageDepMask::ALL, None)
        else {
            panic!("expected follower");
        };
        let ready = Arc::clone(&ready);
        waiter_handles.push(tokio::spawn(async move {
            ready.wait().await;
            tokio::time::timeout(Duration::from_secs(3), waiter.wait())
                .await
                .expect("follower must wake without deadlocking")
        }));
    }
    let panic_task = tokio::spawn(async move {
        let _guard = leader_guard;
        ready.wait().await;
        panic!("simulated leader failure");
    });
    assert!(panic_task.await.is_err());
    for h in waiter_handles {
        assert!(matches!(h.await.unwrap(), FlightOutcome::Bypass));
    }
    // Slot must be cleared so a subsequent leader succeeds cleanly.
    match cache.acquire_flight(panic_key.clone(), PageDepMask::ALL, None) {
        FlightSlot::Leader(g) => {
            assert!(g.finish_store(200, vec![], b"recovered".to_vec()).is_some());
        }
        _ => panic!("expected fresh leader after panic recovery"),
    }

    // Case 2: Leader receives non-cacheable response (Set-Cookie) -> wakes all followers with Bypass.
    let uncacheable_key = PageCacheKey {
        host: "127.0.0.1:8081".into(),
        is_ssl: false,
        path: "/sets-cookie".into(),
        query: String::new(),
        mobile: false,
        ie: Some(false),
        origin: Vec::new(),
        accept: Vec::new(),
    };
    let FlightSlot::Leader(guard) =
        cache.acquire_flight(uncacheable_key.clone(), PageDepMask::ALL, None)
    else {
        panic!("expected leader");
    };
    let mut nc_handles = Vec::with_capacity(8);
    for _ in 0..8 {
        let FlightSlot::Follower(waiter) =
            cache.acquire_flight(uncacheable_key.clone(), PageDepMask::ALL, None)
        else {
            panic!("expected follower");
        };
        nc_handles.push(tokio::spawn(async move {
            tokio::time::timeout(Duration::from_secs(3), waiter.wait())
                .await
                .expect("follower must wake on non-cacheable response")
        }));
    }
    let stored = guard.finish_store(
        200,
        vec![("Set-Cookie".into(), "session=xyz".into())],
        b"private".to_vec(),
    );
    assert!(stored.is_none());
    for h in nc_handles {
        assert!(matches!(h.await.unwrap(), FlightOutcome::Bypass));
    }

    // Case 3: Concurrent DB write during leader execution invalidates stamp -> wakes followers with Bypass.
    let race_key = PageCacheKey {
        host: "127.0.0.1:8081".into(),
        is_ssl: false,
        path: "/race-route".into(),
        query: String::new(),
        mobile: false,
        ie: Some(false),
        origin: Vec::new(),
        accept: Vec::new(),
    };
    let FlightSlot::Leader(race_guard) = cache.acquire_flight(
        race_key.clone(),
        PageDepMask::POSTS | PageDepMask::OPTIONS,
        None,
    ) else {
        panic!("expected leader");
    };
    let FlightSlot::Follower(race_waiter) = cache.acquire_flight(
        race_key.clone(),
        PageDepMask::POSTS | PageDepMask::OPTIONS,
        None,
    ) else {
        panic!("expected follower");
    };
    let race_handle = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(3), race_waiter.wait())
            .await
            .expect("follower must wake on epoch race")
    });
    cache.invalidate_sql("UPDATE wp_posts SET post_title = 'Race' WHERE ID = 1");
    assert!(
        race_guard
            .finish_store(200, vec![], b"stale-render".to_vec())
            .is_none()
    );
    assert!(matches!(race_handle.await.unwrap(), FlightOutcome::Bypass));
}

#[test]
fn query_rows_cache_strict_coherence_nondeterminism_and_isolation() {
    use wprs_cache::SqlDepMask;

    let shared: Arc<dyn PersistentCache> = Arc::new(SharedObjectCache::new(SharedCacheConfig {
        max_entries: 1000,
        ttl_secs: 60,
    }));

    // (c) Non-deterministic, locking, session, and non-SELECT SQL must NEVER be cached.
    let uncacheable = [
        "SELECT SQL_CALC_FOUND_ROWS ID FROM wp_posts",
        "SELECT FOUND_ROWS()",
        "SELECT LAST_INSERT_ID()",
        "SELECT * FROM wp_posts ORDER BY RAND()",
        "SELECT UUID() FROM wp_posts",
        "SELECT * FROM wp_posts WHERE post_date < NOW()",
        "SELECT * FROM wp_posts WHERE post_date < CURRENT_TIMESTAMP",
        "SELECT UNIX_TIMESTAMP() FROM wp_posts",
        "SELECT SYSDATE() FROM wp_posts",
        "SELECT GET_LOCK('a', 1)",
        "SELECT RELEASE_LOCK('a')",
        "SELECT CONNECTION_ID()",
        "SELECT USER()",
        "SELECT DATABASE()",
        "SELECT * FROM wp_posts WHERE ID = 1 FOR UPDATE",
        "SELECT * FROM wp_posts WHERE ID = 1 LOCK IN SHARE MODE",
        "SELECT * FROM wp_posts INTO OUTFILE '/tmp/out'",
        "SHOW TABLES",
        "DESCRIBE wp_posts",
        "EXPLAIN SELECT * FROM wp_posts",
        "SELECT @@version",
        "SELECT @x := 1 FROM wp_posts",
        "SELECT * FROM information_schema.tables",
        "SELECT * FROM mysql.user",
    ];
    for sql in uncacheable {
        assert!(
            SqlDepMask::from_readonly_select(sql).is_none(),
            "SQL must NOT be cacheable: {sql}"
        );
    }

    // String literals containing keywords must NOT falsely reject pure SELECTs,
    // and column names like `user_id` must NOT match `USER()`.
    let safe_posts_sql = "SELECT ID, post_title FROM wp_posts WHERE post_author = 1 AND post_title = 'now() for update'";
    assert_eq!(
        SqlDepMask::from_readonly_select(safe_posts_sql),
        Some(SqlDepMask::single(SharedGroup::Posts))
    );
    let safe_users_sql = "SELECT ID, user_login FROM wp_users WHERE ID = 1";
    assert_eq!(
        SqlDepMask::from_readonly_select(safe_users_sql),
        Some(SqlDepMask::single(SharedGroup::Users))
    );

    // Unknown/plugin tables and table-less SELECTs map to SqlDepMask::OTHER.
    let custom_sql = "SELECT id, label FROM wp_wprs_cf_groups WHERE active = 1";
    assert_eq!(
        SqlDepMask::from_readonly_select(custom_sql),
        Some(SqlDepMask::OTHER)
    );
    assert_eq!(
        SqlDepMask::from_readonly_select("SELECT 1"),
        Some(SqlDepMask::OTHER)
    );
    let join_custom_sql =
        "SELECT p.ID FROM wp_posts p INNER JOIN wp_custom_ext e ON e.post_id = p.ID";
    assert_eq!(
        SqlDepMask::from_readonly_select(join_custom_sql),
        Some(SqlDepMask::single(SharedGroup::Posts).with(SharedGroup::Other))
    );

    // (a) Repeated SELECT hits cache (0 SQL) with table_prefix isolation.
    let posts_mask = SqlDepMask::from_readonly_select(safe_posts_sql).unwrap();
    let users_mask = SqlDepMask::from_readonly_select(safe_users_sql).unwrap();
    let custom_mask = SqlDepMask::from_readonly_select(custom_sql).unwrap();

    let posts_rows = Arc::new(vec![vec![("ID".to_owned(), Some(b"1".to_vec()))]]);
    let users_rows = Arc::new(vec![vec![("ID".to_owned(), Some(b"1".to_vec()))]]);
    let custom_rows = Arc::new(vec![vec![("id".to_owned(), Some(b"7".to_vec()))]]);
    let blog2_rows = Arc::new(vec![vec![("ID".to_owned(), Some(b"2".to_vec()))]]);

    {
        let mut req1 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        let p_stamp = req1.dep_stamp(posts_mask).unwrap();
        let u_stamp = req1.dep_stamp(users_mask).unwrap();
        let c_stamp = req1.dep_stamp(custom_mask).unwrap();
        req1.set_query_rows(
            "wp_".into(),
            safe_posts_sql.into(),
            Arc::clone(&posts_rows),
            p_stamp,
        );
        req1.set_query_rows(
            "wp_2_".into(),
            safe_posts_sql.into(),
            Arc::clone(&blog2_rows),
            p_stamp,
        );
        req1.set_query_rows(
            "wp_".into(),
            safe_users_sql.into(),
            Arc::clone(&users_rows),
            u_stamp,
        );
        req1.set_query_rows(
            "wp_".into(),
            custom_sql.into(),
            Arc::clone(&custom_rows),
            c_stamp,
        );
    }

    {
        let mut req2 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        let hit_p = req2
            .get_query_rows("wp_", safe_posts_sql, posts_mask)
            .expect("posts cache hit");
        assert_eq!(hit_p[0][0].1.as_deref(), Some(b"1".as_slice()));
        let hit_p2 = req2
            .get_query_rows("wp_2_", safe_posts_sql, posts_mask)
            .expect("blog2 prefix isolated hit");
        assert_eq!(hit_p2[0][0].1.as_deref(), Some(b"2".as_slice()));
        assert!(
            req2.get_query_rows("wp_3_", safe_posts_sql, posts_mask)
                .is_none()
        );
        assert!(
            req2.get_query_rows("wp_", safe_users_sql, users_mask)
                .is_some()
        );
        assert!(
            req2.get_query_rows("wp_", custom_sql, custom_mask)
                .is_some()
        );
    }

    // (b) & (d) INSERT/UPDATE/DELETE on wp_posts immediately invalidates posts queries,
    // while preserving unrelated users and custom queries!
    shared.invalidate_sql("UPDATE wp_posts SET post_title = 'Updated' WHERE ID = 1");
    {
        let mut req3 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(
            req3.get_query_rows("wp_", safe_posts_sql, posts_mask)
                .is_none()
        );
        assert!(
            req3.get_query_rows("wp_2_", safe_posts_sql, posts_mask)
                .is_none()
        );
        // Unrelated tables remain cached!
        assert!(
            req3.get_query_rows("wp_", safe_users_sql, users_mask)
                .is_some()
        );
        assert!(
            req3.get_query_rows("wp_", custom_sql, custom_mask)
                .is_some()
        );
    }

    // Re-populate posts, then test DELETE on wp_users preserves posts.
    {
        let mut req4 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        let p_stamp = req4.dep_stamp(posts_mask).unwrap();
        req4.set_query_rows(
            "wp_".into(),
            safe_posts_sql.into(),
            Arc::clone(&posts_rows),
            p_stamp,
        );
    }
    shared.invalidate_sql("DELETE FROM wp_users WHERE ID = 99");
    {
        let mut req5 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(
            req5.get_query_rows("wp_", safe_users_sql, users_mask)
                .is_none()
        );
        assert!(
            req5.get_query_rows("wp_", safe_posts_sql, posts_mask)
                .is_some()
        );
    }

    // Unclassified write on custom plugin table immediately invalidates SqlDepMask::OTHER.
    shared.invalidate_sql("INSERT INTO wp_wprs_cf_groups (label) VALUES ('Hero')");
    {
        let mut req6 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(
            req6.get_query_rows("wp_", custom_sql, custom_mask)
                .is_none()
        );
    }

    // Also test dep_derived write coherence.
    let derived_mask = SqlDepMask::single(SharedGroup::Posts).with(SharedGroup::Options);
    {
        let req7 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        let stamp = req7.dep_stamp(derived_mask).unwrap();
        req7.set_dep_derived(
            "editor:preload:1".into(),
            Arc::new("payload".to_owned()),
            stamp,
        );
        let hit = req7
            .get_dep_derived::<String>("editor:preload:1", derived_mask)
            .expect("dep_derived hit");
        assert_eq!(hit.as_str(), "payload");
    }
    // Unrelated write to comments preserves dep_derived(Posts | Options).
    shared.invalidate_sql("INSERT INTO wp_comments (comment_post_ID) VALUES (1)");
    {
        let req8 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(
            req8.get_dep_derived::<String>("editor:preload:1", derived_mask)
                .is_some()
        );
    }
    // Write to wp_options immediately invalidates dep_derived(Posts | Options).
    shared
        .invalidate_sql("UPDATE wp_options SET option_value = 'x' WHERE option_name = 'blogname'");
    {
        let req9 = ObjectCache::with_shared(false, 1, Some(Arc::clone(&shared)));
        assert!(
            req9.get_dep_derived::<String>("editor:preload:1", derived_mask)
                .is_none()
        );
    }
}

#[test]
fn temporary_word_in_write_literal_still_invalidates_caches() {
    use wprs_cache::{PageDepMask, SharedGroup};

    let shared: Arc<dyn PersistentCache> = Arc::new(SharedObjectCache::new(SharedCacheConfig {
        max_entries: 100,
        ttl_secs: 60,
    }));
    let before_posts = shared.epoch(SharedGroup::Posts);
    // An UPDATE whose string literal contains "temporary" MUST still invalidate.
    shared.invalidate_sql(
        "UPDATE wp_posts SET post_status = 'private', post_content = 'temporary draft' WHERE ID = 1",
    );
    assert_ne!(shared.epoch(SharedGroup::Posts), before_posts);
    assert!(
        PageDepMask::from_write_sql(
            "UPDATE wp_posts SET post_content = 'temporary notice' WHERE ID = 1"
        )
        .is_some()
    );
    // Actual CREATE/DROP TEMPORARY TABLE probes remain ignored.
    assert!(PageDepMask::from_write_sql("CREATE TEMPORARY TABLE wp_tmp (id INT)").is_none());
    assert!(PageDepMask::from_write_sql("DROP TEMPORARY TABLE IF EXISTS wp_tmp").is_none());
}

#[test]
fn page_cache_isolates_scheme_and_rejects_multisite_core_and_no_cache() {
    use wprs_cache::page_cache::{is_request_cacheable_parts, is_response_cacheable};
    use wprs_cache::{PageCache, PageCacheConfig, PageCacheKey, PageCacheLookup};

    let shared = Arc::new(SharedObjectCache::new(SharedCacheConfig::default()));
    let cache = PageCache::new(PageCacheConfig::default(), shared.write_epoch_arc());
    let http_key = PageCacheKey {
        host: "example.com".into(),
        is_ssl: false,
        path: "/".into(),
        query: String::new(),
        mobile: false,
        ie: Some(false),
        origin: Vec::new(),
        accept: Vec::new(),
    };
    let mut https_key = http_key.clone();
    https_key.is_ssl = true;

    let epoch = cache.current_epoch();
    assert!(
        cache
            .store(http_key.clone(), 200, vec![], b"http".to_vec(), epoch)
            .is_some()
    );
    assert!(matches!(
        cache.lookup(&http_key, None),
        PageCacheLookup::Hit(_)
    ));
    assert!(matches!(
        cache.lookup(&https_key, None),
        PageCacheLookup::Miss
    ));

    // Subdirectory multisite & duplicate-slash core paths must not be cached.
    assert!(!is_request_cacheable_parts(
        "GET",
        "/site2/wp-cron.php",
        "",
        false,
        false,
        false,
        false
    ));
    assert!(!is_request_cacheable_parts(
        "GET",
        "/site2/wp-admin/index.php",
        "",
        false,
        false,
        false,
        false
    ));
    assert!(!is_request_cacheable_parts(
        "GET",
        "//wp-login.php",
        "",
        false,
        false,
        false,
        false
    ));

    // Cache-Control: no-cache or max-age=0 must not be cached.
    assert!(!is_response_cacheable(
        200,
        &[(
            "Cache-Control".into(),
            "no-cache, must-revalidate, max-age=0".into()
        )],
        10
    ));
    assert!(!is_response_cacheable(
        200,
        &[("Cache-Control".into(), "public, max-age=0".into())],
        10
    ));
}
