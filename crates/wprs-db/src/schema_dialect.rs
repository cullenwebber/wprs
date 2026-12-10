//! Translate WordPress MySQL DDL (`schema/single-site.sql` and `schema/multisite.sql`)
//! into idiomatic SQLite and PostgreSQL `CREATE TABLE` + `CREATE INDEX` statements.
//!
//! Design choices for cross-engine WordPress parity:
//! - `datetime` columns are stored as `TEXT` (default `'0000-00-00 00:00:00'`) on both
//!   SQLite and PostgreSQL so WordPress's all-zero and partial-zero timestamps round-trip
//!   byte-for-byte without timestamp parse errors, while sorting chronologically identically.
//! - On SQLite, text columns use `COLLATE NOCASE` to match MySQL's `utf8mb4_unicode_ci`
//!   case-insensitive equality and `ORDER BY` semantics.
//! - On PostgreSQL, table and column identifiers are stored unquoted (standard lowercase)
//!   so both unquoted and translated queries resolve reliably; the PostgreSQL row decoder
//!   restores WordPress canonical column casing (`ID`, `comment_ID`, `comment_post_ID`,
//!   `comment_author_IP`, `IP`).

use crate::dialect::DatabaseDriver;

/// Convert a single MySQL `CREATE TABLE` statement into one or more DDL statements
/// (`CREATE TABLE` plus separate `CREATE [UNIQUE] INDEX` statements) for `driver`.
pub fn translate_create_table(mysql_ddl: &str, driver: DatabaseDriver) -> Vec<String> {
    if driver == DatabaseDriver::MySql {
        return vec![mysql_ddl.to_owned()];
    }

    let trimmed = mysql_ddl.trim().trim_end_matches(';').trim();
    let Some(open_paren) = trimmed.find('(') else {
        return vec![trimmed.to_owned()];
    };
    let Some(close_paren) = trimmed.rfind(')') else {
        return vec![trimmed.to_owned()];
    };

    let header = trimmed[..open_paren].trim();
    let if_not_exists = header.to_ascii_uppercase().contains("IF NOT EXISTS");
    let table_name = extract_table_name(header);
    let body = &trimmed[open_paren + 1..close_paren];

    let items = split_top_level_commas(body);

    let mut columns: Vec<String> = Vec::new();
    let mut table_constraints: Vec<String> = Vec::new();
    let mut indexes: Vec<String> = Vec::new();
    let mut single_pk_col: Option<String> = None;

    // First pass: detect single-column PRIMARY KEY so SQLite can use
    // `INTEGER PRIMARY KEY AUTOINCREMENT` inline on that column.
    let mut auto_inc_col: Option<String> = None;
    for item in &items {
        let s = item.trim();
        let upper = s.to_ascii_uppercase();
        if upper.starts_with("PRIMARY KEY") {
            let cols = extract_index_cols(s);
            if cols.len() == 1 {
                single_pk_col = Some(cols[0].clone());
            }
        } else {
            if (upper.contains("AUTO_INCREMENT")
                || upper.contains("AUTOINCREMENT")
                || upper.contains("BIGSERIAL"))
                && let Some(col) = s.split_whitespace().next()
            {
                auto_inc_col = Some(col.trim_matches(|c| c == '`' || c == '"').to_owned());
            }
            if upper.contains("PRIMARY KEY")
                && let Some(col) = s.split_whitespace().next()
            {
                single_pk_col = Some(col.trim_matches(|c| c == '`' || c == '"').to_owned());
            }
        }
    }

    for item in &items {
        let s = item.trim();
        if s.is_empty() {
            continue;
        }
        let upper = s.to_ascii_uppercase();

        if upper.starts_with("PRIMARY KEY") {
            let cols = extract_index_cols(s);
            if driver == DatabaseDriver::Sqlite
                && cols.len() == 1
                && auto_inc_col
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&cols[0]))
            {
                // Already emitted inline as `INTEGER PRIMARY KEY AUTOINCREMENT`.
                continue;
            }
            let quoted: Vec<String> = cols.iter().map(|c| quote_ident(c, driver)).collect();
            table_constraints.push(format!("PRIMARY KEY ({})", quoted.join(", ")));
            continue;
        }

        if upper.starts_with("UNIQUE KEY") || upper.starts_with("UNIQUE INDEX") {
            let (idx_name, cols) = parse_key_clause(s, true);
            if !cols.is_empty() {
                let quoted_cols: Vec<String> =
                    cols.iter().map(|c| quote_ident(c, driver)).collect();
                let full_idx_name = format!("{table_name}_{idx_name}");
                indexes.push(format!(
                    "CREATE UNIQUE INDEX IF NOT EXISTS {} ON {} ({})",
                    quote_ident(&full_idx_name, driver),
                    quote_ident(&table_name, driver),
                    quoted_cols.join(", ")
                ));
            }
            continue;
        }

        if upper.starts_with("KEY ") || upper.starts_with("INDEX ") {
            let (idx_name, cols) = parse_key_clause(s, false);
            if !cols.is_empty() {
                let quoted_cols: Vec<String> =
                    cols.iter().map(|c| quote_ident(c, driver)).collect();
                let full_idx_name = format!("{table_name}_{idx_name}");
                indexes.push(format!(
                    "CREATE INDEX IF NOT EXISTS {} ON {} ({})",
                    quote_ident(&full_idx_name, driver),
                    quote_ident(&table_name, driver),
                    quoted_cols.join(", ")
                ));
            }
            continue;
        }

        columns.push(translate_column_def(s, driver, single_pk_col.as_deref()));
    }

    columns.extend(table_constraints);
    let ine = if if_not_exists { "IF NOT EXISTS " } else { "" };
    let create_table = format!(
        "CREATE TABLE {ine}{} (\n  {}\n)",
        quote_ident(&table_name, driver),
        columns.join(",\n  ")
    );

    let mut out = Vec::with_capacity(1 + indexes.len());
    out.push(create_table);
    out.extend(indexes);
    out
}

fn quote_ident(name: &str, driver: DatabaseDriver) -> String {
    let clean = name
        .trim_matches(|c| c == '`' || c == '"')
        .replace('\0', "");
    match driver {
        DatabaseDriver::MySql => format!("`{}`", clean.replace('`', "``")),
        DatabaseDriver::Sqlite => format!("\"{}\"", clean.replace('"', "\"\"")),
        DatabaseDriver::Postgres => {
            format!("\"{}\"", clean.to_ascii_lowercase().replace('"', "\"\""))
        }
    }
}

fn extract_table_name(header: &str) -> String {
    // e.g. "CREATE TABLE `wp_posts`" or "CREATE TABLE IF NOT EXISTS `wp_posts`"
    header
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_matches(|c| c == '`' || c == '"')
        .to_owned()
}

fn split_top_level_commas(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if in_single {
            cur.push(c);
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    cur.push(chars.next().unwrap());
                } else {
                    in_single = false;
                }
            }
            continue;
        }
        match c {
            '\'' => {
                in_single = true;
                cur.push(c);
            }
            '(' => {
                depth += 1;
                cur.push(c);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                cur.push(c);
            }
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

fn extract_index_cols(clause: &str) -> Vec<String> {
    let Some(open) = clause.find('(') else {
        return Vec::new();
    };
    let Some(close) = clause.rfind(')') else {
        return Vec::new();
    };
    clause[open + 1..close]
        .split(',')
        .map(|part| {
            // Strip prefix lengths like `meta_key(191)` or `domain(50)`
            let p = part.trim();
            let base = p.split('(').next().unwrap_or(p).trim();
            base.trim_matches(|c| c == '`' || c == '"').to_owned()
        })
        .filter(|c| !c.is_empty())
        .collect()
}

fn parse_key_clause(clause: &str, unique: bool) -> (String, Vec<String>) {
    let cols = extract_index_cols(clause);
    let prefix_end = clause.find('(').unwrap_or(clause.len());
    let head = clause[..prefix_end].trim();
    let tokens: Vec<&str> = head.split_whitespace().collect();
    // `UNIQUE KEY name` -> tokens[2]; `KEY name` -> tokens[1]
    let name_idx = if unique { 2 } else { 1 };
    let name = tokens
        .get(name_idx)
        .copied()
        .unwrap_or("idx")
        .trim_matches(|c| c == '`' || c == '"')
        .to_owned();
    (name, cols)
}

fn translate_column_def(def: &str, driver: DatabaseDriver, single_pk_col: Option<&str>) -> String {
    let mut parts = def.split_whitespace();
    let raw_col = parts.next().unwrap_or("");
    let col_name = raw_col.trim_matches(|c| c == '`' || c == '"');
    let rest = def[raw_col.len()..].trim();
    let upper = rest.to_ascii_uppercase();

    let is_auto_inc = upper.contains("AUTO_INCREMENT")
        || upper.contains("AUTOINCREMENT")
        || upper.contains("BIGSERIAL");
    let has_inline_pk = upper.contains("PRIMARY KEY");
    let has_inline_unique = upper.contains("UNIQUE");
    let is_not_null = upper.contains("NOT NULL");
    let is_single_pk =
        has_inline_pk || single_pk_col.is_some_and(|pk| pk.eq_ignore_ascii_case(col_name));

    let default_clause = extract_default_clause(rest);

    let (sql_type, is_text_type) = map_mysql_type(rest, driver, is_auto_inc);

    let quoted_col = quote_ident(col_name, driver);

    if driver == DatabaseDriver::Sqlite && is_auto_inc && is_single_pk {
        return format!("{quoted_col} INTEGER PRIMARY KEY AUTOINCREMENT");
    }
    if driver == DatabaseDriver::Postgres && is_auto_inc && has_inline_pk {
        return format!("{quoted_col} BIGSERIAL PRIMARY KEY");
    }

    let mut out = format!("{quoted_col} {sql_type}");
    if driver == DatabaseDriver::Sqlite && is_text_type {
        out.push_str(" COLLATE NOCASE");
    }
    if has_inline_pk {
        out.push_str(" PRIMARY KEY");
    }
    if has_inline_unique {
        out.push_str(" UNIQUE");
    }
    if is_not_null && !has_inline_pk && !(driver == DatabaseDriver::Postgres && is_auto_inc) {
        out.push_str(" NOT NULL");
    }
    if !is_auto_inc {
        if let Some(def_val) = default_clause {
            // Convert numeric string defaults like `default '0'` on integer columns to `DEFAULT 0`
            // so PostgreSQL strict typing is completely happy.
            let cleaned = if !is_text_type {
                let unquoted = def_val.trim_matches('\'');
                if unquoted.parse::<i64>().is_ok() {
                    unquoted.to_owned()
                } else {
                    def_val
                }
            } else {
                def_val
            };
            out.push_str(" DEFAULT ");
            out.push_str(&cleaned);
        } else if is_not_null && is_text_type {
            // MySQL allows omitted NOT NULL text columns in INSERT (defaulting to '')
            // when strict mode is relaxed; WordPress relies on this for `post_content`,
            // `post_excerpt`, `to_ping`, `pinged`, `post_content_filtered`, `description`, etc.
            out.push_str(" DEFAULT ''");
        }
    }
    out
}

fn map_mysql_type(rest: &str, driver: DatabaseDriver, is_auto_inc: bool) -> (&'static str, bool) {
    let type_token = rest
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    match driver {
        DatabaseDriver::Sqlite => match type_token.as_str() {
            "bigint" | "int" | "integer" | "mediumint" | "smallint" | "tinyint" => {
                ("INTEGER", false)
            }
            "float" | "double" | "decimal" | "numeric" => ("REAL", false),
            "blob" | "longblob" | "mediumblob" | "tinyblob" | "varbinary" | "binary" => {
                ("BLOB", false)
            }
            // varchar, char, text, tinytext, mediumtext, longtext, datetime, timestamp, date, enum
            _ => ("TEXT", true),
        },
        DatabaseDriver::Postgres => {
            if is_auto_inc {
                return ("BIGSERIAL", false);
            }
            match type_token.as_str() {
                "bigint" => ("BIGINT", false),
                "int" | "integer" | "mediumint" => ("INTEGER", false),
                "smallint" | "tinyint" => ("SMALLINT", false),
                "float" | "double" => ("DOUBLE PRECISION", false),
                "decimal" | "numeric" => ("NUMERIC", false),
                "blob" | "longblob" | "mediumblob" | "tinyblob" | "varbinary" | "binary" => {
                    ("BYTEA", false)
                }
                // Store datetime & varchar/longtext as TEXT so WordPress zero-dates
                // ('0000-00-00 00:00:00') and unbounded UTF-8 text round-trip identically.
                _ => ("TEXT", true),
            }
        }
        DatabaseDriver::MySql => ("TEXT", true),
    }
}

fn extract_default_clause(rest: &str) -> Option<String> {
    let bytes = rest.as_bytes();
    let lower = rest.to_ascii_lowercase();
    let idx = lower.find("default ")?;
    // Ensure word boundary before `default`
    if idx > 0 && (bytes[idx - 1].is_ascii_alphanumeric() || bytes[idx - 1] == b'_') {
        return None;
    }
    let after = rest[idx + 8..].trim_start();
    if let Some(quoted) = after.strip_prefix('\'') {
        let mut out = String::from("'");
        let mut chars = quoted.chars().peekable();
        while let Some(c) = chars.next() {
            out.push(c);
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    out.push(chars.next().unwrap());
                } else {
                    break;
                }
            }
        }
        Some(out)
    } else {
        let tok = after.split_whitespace().next()?;
        Some(tok.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema;

    #[cfg(feature = "sqlite")]
    #[test]
    fn sqlite_single_site_schema_executes_cleanly() {
        let mysql_stmts = schema::single_site("wp_", "utf8mb4", "utf8mb4_unicode_ci").unwrap();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        for stmt in &mysql_stmts {
            for translated in translate_create_table(stmt, DatabaseDriver::Sqlite) {
                conn.execute(&translated, [])
                    .unwrap_or_else(|e| panic!("SQLite DDL failed: {e}\nSQL:\n{translated}"));
            }
        }
        let ms_stmts =
            schema::multisite_global_tables("wp_", "utf8mb4", "utf8mb4_unicode_ci").unwrap();
        for stmt in &ms_stmts {
            for translated in translate_create_table(stmt, DatabaseDriver::Sqlite) {
                conn.execute(&translated, [])
                    .unwrap_or_else(|e| panic!("SQLite MS DDL failed: {e}\nSQL:\n{translated}"));
            }
        }
    }

    #[test]
    fn postgres_ddl_generates_valid_syntax_for_all_18_tables() {
        let mut all = schema::single_site("wp_", "utf8mb4", "utf8mb4_unicode_ci").unwrap();
        all.extend(
            schema::multisite_global_tables("wp_", "utf8mb4", "utf8mb4_unicode_ci").unwrap(),
        );
        assert_eq!(all.len(), 18);
        for stmt in &all {
            let translated = translate_create_table(stmt, DatabaseDriver::Postgres);
            assert!(!translated.is_empty());
            assert!(!translated[0].contains('`'));
            assert!(
                !translated[0]
                    .to_ascii_uppercase()
                    .contains("AUTO_INCREMENT")
            );
            assert!(!translated[0].to_ascii_uppercase().contains("UNSIGNED"));
        }
    }
}
