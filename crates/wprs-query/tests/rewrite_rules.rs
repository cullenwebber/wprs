//! Generated rules must equal the `rewrite_rules` option PHP stored after
//! flushing each permalink variant (tests/rules/*.tsv, captured from the
//! reference with harness/php/variant.php).
use wprs_query::rewrite::Rewrite;

fn check(name: &str, structure: &str, category_base: &str, tag_base: &str) {
    let path = format!("{}/tests/rules/{name}.tsv", env!("CARGO_MANIFEST_DIR"));
    let expected: Vec<(String, String)> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| {
            let (k, v) = l.split_once('\t').unwrap();
            (k.to_string(), v.to_string())
        })
        .collect();
    let rules = Rewrite::new(structure, category_base, tag_base, 0, true).rewrite_rules();
    for (i, (got, want)) in rules.0.iter().zip(&expected).enumerate() {
        assert_eq!(got, want, "{name}: rule {i}");
    }
    assert_eq!(rules.0.len(), expected.len(), "{name}: rule count");
}

#[test]
fn postname() {
    check("postname", "/%postname%/", "", "");
}
#[test]
fn day_name() {
    check("day-name", "/%year%/%monthnum%/%day%/%postname%/", "", "");
}
#[test]
fn month_name() {
    check("month-name", "/%year%/%monthnum%/%postname%/", "", "");
}
#[test]
fn numeric() {
    check("numeric", "/archives/%post_id%", "", "");
}
#[test]
fn custom() {
    check("custom", "/blog/%category%/%postname%/", "topics", "labels");
}

#[test]
fn random_rewrite_rules_options() {
    let mut rw = Rewrite::new("/%postname%/", "", "", 0, true);
    assert!(rw.post_permalinks_share_random_base());
    assert!(rw.random_rewrite_rules_with(false, false, &[]).0.is_empty());

    let taken = rw.random_rewrite_rules_with(true, true, &[("book", "books")]);
    assert!(
        !taken.0.iter().any(|(r, _)| r == "random/?$"),
        "published page/post at /random/ omits base rule"
    );
    assert!(
        taken
            .0
            .iter()
            .any(|(r, q)| r == "random/books/?$" && q == "index.php?post_type=book&random=1"),
        "randomable custom post type gets /random/<slug>/ rule"
    );

    rw.random_base = "surprise".into();
    let custom_base = rw.random_rewrite_rules();
    assert!(
        custom_base
            .0
            .iter()
            .any(|(r, q)| r == "surprise/?$" && q == "index.php?random=1")
    );
    assert!(custom_base.0.iter().any(|(r, q)| {
        r == "surprise/category/(.+?)/?$" && q == "index.php?category_name=$matches[1]&random=1"
    }));
}
