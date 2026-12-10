/// wp-includes/class-wpdb.php::determine_charset for the supported MySQL 8.0+ /
/// MariaDB 10.6+ baseline, where has_cap('utf8mb4_520') is always true.
pub fn determine_charset(charset: &str, collate: &str) -> (String, String) {
    let charset = if charset == "utf8" {
        "utf8mb4"
    } else {
        charset
    };
    let mut collate = collate.to_owned();
    if charset == "utf8mb4" {
        if collate.is_empty() || collate == "utf8_general_ci" {
            collate = "utf8mb4_unicode_ci".into();
        } else {
            collate = collate.replace("utf8_", "utf8mb4_");
        }
    }
    if collate == "utf8mb4_unicode_ci" {
        collate = "utf8mb4_unicode_520_ci".into();
    }
    (charset.into(), collate)
}

/// Default filtering from wp-includes/class-wpdb.php::set_sql_mode. This keeps
/// PHP's case-sensitive comparison and deliberately retains NO_ZERO_IN_DATE.
/// The incompatible_sql_modes hook is a separate, unfinished subsystem.
pub fn compatible_sql_modes(modes: &str) -> Vec<String> {
    const INCOMPATIBLE: &[&str] = &[
        "NO_ZERO_DATE",
        "ONLY_FULL_GROUP_BY",
        "STRICT_TRANS_TABLES",
        "STRICT_ALL_TABLES",
        "TRADITIONAL",
        "ANSI",
        "NO_BACKSLASH_ESCAPES",
    ];
    modes
        .split(',')
        .filter(|mode| !mode.is_empty() && !INCOMPATIBLE.contains(mode))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_no_backslash_escapes_and_other_incompatible_modes() {
        let filtered = compatible_sql_modes(
            "NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION,NO_BACKSLASH_ESCAPES,STRICT_TRANS_TABLES",
        );
        assert_eq!(
            filtered,
            vec![
                "NO_ZERO_IN_DATE",
                "ERROR_FOR_DIVISION_BY_ZERO",
                "NO_ENGINE_SUBSTITUTION",
            ]
        );
        assert!(compatible_sql_modes("NO_BACKSLASH_ESCAPES").is_empty());
    }
}
