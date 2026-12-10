use wprs_db::{compatible_sql_modes, determine_charset};

#[test]
fn pinned_wpdb_charset_and_sql_mode_vectors() {
    let document: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/database.json")).unwrap();
    assert_eq!(document["reference_version"], "7.2");
    assert_eq!(document["source"], "wp-includes/class-wpdb.php");
    let cases = document["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 48 + 1024);
    for case in cases {
        let input = &case["input"];
        let actual = match case["function"].as_str().unwrap() {
            "db_determine_charset" => {
                let (charset, collate) =
                    determine_charset(input[0].as_str().unwrap(), input[1].as_str().unwrap());
                serde_json::json!({"charset":charset, "collate":collate})
            }
            "db_sql_modes" => {
                let mut modes = compatible_sql_modes(input.as_str().unwrap());
                modes.sort();
                serde_json::json!(modes)
            }
            other => panic!("Unknown database oracle function {other}"),
        };
        assert_eq!(actual, case["expected"], "{}", case["id"]);
    }
}
