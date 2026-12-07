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
    ];
    modes
        .split(',')
        .filter(|mode| !mode.is_empty() && !INCOMPATIBLE.contains(mode))
        .map(str::to_owned)
        .collect()
}

/// The sql_mode a pooled connection is given: `compatible_sql_modes` without
/// NO_BACKSLASH_ESCAPES. PHP's mysqli_real_escape_string() adapts to that
/// mode; `esc_sql` here always writes backslash escapes, so a session that
/// kept the mode would read `\'` as a backslash followed by the end of the
/// string.
pub fn session_sql_modes(modes: &str) -> String {
    compatible_sql_modes(modes)
        .into_iter()
        .filter(|mode| mode != "NO_BACKSLASH_ESCAPES")
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::session_sql_modes;

    #[test]
    fn session_modes_drop_no_backslash_escapes() {
        assert_eq!(
            session_sql_modes("NO_BACKSLASH_ESCAPES,NO_ZERO_IN_DATE,STRICT_TRANS_TABLES"),
            "NO_ZERO_IN_DATE"
        );
        assert_eq!(session_sql_modes("NO_BACKSLASH_ESCAPES"), "");
        assert_eq!(
            session_sql_modes("PIPES_AS_CONCAT,NO_ZERO_IN_DATE"),
            "PIPES_AS_CONCAT,NO_ZERO_IN_DATE"
        );
    }
}
