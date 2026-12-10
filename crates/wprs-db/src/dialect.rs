//! Cross-engine SQL dialect translation (MySQL -> SQLite & PostgreSQL).
//!
//! WordPress core queries are generated in MySQL syntax. When `driver` is
//! [`DatabaseDriver::MySql`], SQL passes straight through with zero overhead.
//! When `driver` is [`DatabaseDriver::Sqlite`] or [`DatabaseDriver::Postgres`],
//! this module tokenizes the SQL statement (preserving string literals, comments,
//! and placeholders) and translates MySQL-specific syntax into standard SQL for
//! the target engine.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseDriver {
    #[default]
    MySql,
    Sqlite,
    Postgres,
}

impl DatabaseDriver {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MySql => "mysql",
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
        }
    }
}

/// Outcome of translating a MySQL SQL statement for a non-MySQL backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranslatedSql {
    /// Intercepted `SELECT FOUND_ROWS()` -> return connection's cached count.
    FoundRows,
    /// Intercepted `SELECT LAST_INSERT_ID() [AS alias]` -> return connection's cached insert id.
    LastInsertId { alias: String },
    /// Normal executable SQL statement (possibly with a companion count query for
    /// `SQL_CALC_FOUND_ROWS`, or an inferred primary-key column for Postgres `RETURNING`).
    Statement {
        sql: String,
        found_rows_sql: Option<String>,
        returning_pk: Option<&'static str>,
    },
    /// Multiple DDL statements (e.g., `CREATE TABLE` + `CREATE INDEX` statements).
    Multi(Vec<String>),
}

/// Token emitted by the MySQL-aware SQL lexer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Word(String),
    Backtick(String),
    SingleQuoted(String), // Decoded raw content (MySQL escapes resolved, except \% and \_ kept for LIKE)
    DoubleQuoted(String),
    Number(String),
    Placeholder,
    LParen,
    RParen,
    Comma,
    Dot,
    Semicolon,
    Op(String),
    Space,
}

impl Tok {
    fn is_word(&self, kw: &str) -> bool {
        matches!(self, Tok::Word(w) if w.eq_ignore_ascii_case(kw))
    }
}

fn tokenize(sql: &str) -> Vec<Tok> {
    let bytes = sql.as_bytes();
    let mut toks = Vec::with_capacity(sql.len() / 4 + 8);
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];

        // Whitespace
        if b.is_ascii_whitespace() {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            toks.push(Tok::Space);
            continue;
        }

        // Block comments /* ... */
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            if i + 1 < bytes.len() {
                i += 2;
            } else {
                // Unclosed block comment consumes through EOF so trailing byte is not leaked.
                i = bytes.len();
            }
            toks.push(Tok::Space);
            continue;
        }

        // MySQL '#' line comments
        if b == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            toks.push(Tok::Space);
            continue;
        }

        // Line comments -- ...
        if b == b'-'
            && bytes.get(i + 1) == Some(&b'-')
            && bytes.get(i + 2).is_none_or(|c| c.is_ascii_whitespace())
        {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            toks.push(Tok::Space);
            continue;
        }

        // Backtick-quoted identifier
        if b == b'`' {
            i += 1;
            let mut ident = String::new();
            while i < bytes.len() {
                if bytes[i] == b'`' {
                    if bytes.get(i + 1) == Some(&b'`') {
                        ident.push('`');
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    let ch = sql[i..].chars().next().expect("utf8");
                    ident.push(ch);
                    i += ch.len_utf8();
                }
            }
            toks.push(Tok::Backtick(ident));
            continue;
        }

        // Single-quoted string (MySQL backslash escapes + '' escapes)
        if b == b'\'' {
            i += 1;
            let mut val = String::new();
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    let next = bytes[i + 1];
                    match next {
                        b'0' => val.push('\0'),
                        b'n' => val.push('\n'),
                        b'r' => val.push('\r'),
                        b't' => val.push('\t'),
                        b'\\' => val.push('\\'),
                        b'\'' => val.push('\''),
                        b'"' => val.push('"'),
                        b'Z' => val.push('\x1a'),
                        b'%' | b'_' => {
                            val.push('\\');
                            val.push(next as char);
                        }
                        _ => {
                            let ch = sql[i + 1..].chars().next().expect("utf8");
                            val.push(ch);
                            i += 1 + ch.len_utf8();
                            continue;
                        }
                    }
                    i += 2;
                } else if c == b'\'' {
                    if bytes.get(i + 1) == Some(&b'\'') {
                        val.push('\'');
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    let ch = sql[i..].chars().next().expect("utf8");
                    val.push(ch);
                    i += ch.len_utf8();
                }
            }
            toks.push(Tok::SingleQuoted(val));
            continue;
        }

        // Double-quoted string or identifier
        if b == b'"' {
            i += 1;
            let mut val = String::new();
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    let next = bytes[i + 1];
                    match next {
                        b'\\' => val.push('\\'),
                        b'"' => val.push('"'),
                        b'\'' => val.push('\''),
                        b'n' => val.push('\n'),
                        b'r' => val.push('\r'),
                        b't' => val.push('\t'),
                        _ => {
                            let ch = sql[i + 1..].chars().next().expect("utf8");
                            val.push(ch);
                            i += 1 + ch.len_utf8();
                            continue;
                        }
                    }
                    i += 2;
                } else if c == b'"' {
                    if bytes.get(i + 1) == Some(&b'"') {
                        val.push('"');
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    let ch = sql[i..].chars().next().expect("utf8");
                    val.push(ch);
                    i += ch.len_utf8();
                }
            }
            toks.push(Tok::DoubleQuoted(val));
            continue;
        }

        // Placeholder ?
        if b == b'?' {
            toks.push(Tok::Placeholder);
            i += 1;
            continue;
        }

        // Single-char delimiters
        match b {
            b'(' => {
                toks.push(Tok::LParen);
                i += 1;
                continue;
            }
            b')' => {
                toks.push(Tok::RParen);
                i += 1;
                continue;
            }
            b',' => {
                toks.push(Tok::Comma);
                i += 1;
                continue;
            }
            b'.' => {
                toks.push(Tok::Dot);
                i += 1;
                continue;
            }
            b';' => {
                toks.push(Tok::Semicolon);
                i += 1;
                continue;
            }
            _ => {}
        }

        // Numbers
        if b.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            toks.push(Tok::Number(sql[start..i].to_owned()));
            continue;
        }

        // Identifiers / keywords (including @@system_vars and @user_vars)
        if b.is_ascii_alphabetic() || b == b'_' || b == b'@' {
            let start = i;
            if b == b'@' {
                i += 1;
                if bytes.get(i) == Some(&b'@') {
                    i += 1;
                }
            }
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            toks.push(Tok::Word(sql[start..i].to_owned()));
            continue;
        }

        // Multi-char operators
        let two = sql.get(i..i + 2);
        if matches!(
            two,
            Some("<=" | ">=" | "!=" | "<>" | "||" | "&&" | ":=" | "::" | "->")
        ) {
            toks.push(Tok::Op(two.unwrap().to_owned()));
            i += 2;
            continue;
        }

        let ch = sql[i..].chars().next().expect("utf8");
        toks.push(Tok::Op(ch.to_string()));
        i += ch.len_utf8();
    }

    toks
}

fn non_space_indices(toks: &[Tok]) -> Vec<usize> {
    toks.iter()
        .enumerate()
        .filter_map(|(idx, t)| (!matches!(t, Tok::Space)).then_some(idx))
        .collect()
}

fn sql_quote_literal(val: &str, driver: DatabaseDriver) -> String {
    let escaped = match driver {
        // Postgres text does not permit NUL bytes inside string literals.
        DatabaseDriver::Postgres => val.replace('\0', "").replace('\'', "''"),
        _ => val.replace('\'', "''"),
    };
    format!("'{escaped}'")
}

fn decode_hex_literal(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.as_chunks::<2>().0 {
        let s = std::str::from_utf8(chunk).ok()?;
        out.push(u8::from_str_radix(s, 16).ok()?);
    }
    Some(out)
}

/// Primary key column for each WordPress table suffix, used to append `RETURNING <pk>`
/// on PostgreSQL `INSERT INTO` statements so `last_insert_id()` works automatically.
pub fn table_auto_increment_pk(table_name: &str) -> Option<&'static str> {
    let lower = table_name.to_ascii_lowercase();
    for (suffix, pk) in [
        ("posts", "id"),
        ("users", "id"),
        ("usermeta", "umeta_id"),
        ("termmeta", "meta_id"),
        ("terms", "term_id"),
        ("term_taxonomy", "term_taxonomy_id"),
        ("commentmeta", "meta_id"),
        ("comments", "comment_id"),
        ("links", "link_id"),
        ("options", "option_id"),
        ("postmeta", "meta_id"),
        ("blogs", "blog_id"),
        ("blogmeta", "meta_id"),
        ("registration_log", "id"),
        ("site", "id"),
        ("sitemeta", "meta_id"),
        ("signups", "signup_id"),
        // Compiled-in plugin tables (`wprs-plugin-smtp`).
        ("wpmailsmtp_emails_log", "id"),
        ("wpmailsmtp_debug_events", "id"),
        ("wpmailsmtp_tasks_meta", "id"),
    ] {
        if lower == suffix || lower.ends_with(&format!("_{suffix}")) {
            return Some(pk);
        }
    }
    None
}

/// Conflict target columns for `ON DUPLICATE KEY UPDATE` / `REPLACE INTO` by WordPress table suffix.
fn table_conflict_columns(table_name: &str) -> &'static str {
    let lower = table_name.to_ascii_lowercase();
    if lower == "options" || lower.ends_with("_options") {
        "option_name"
    } else if lower == "term_relationships" || lower.ends_with("_term_relationships") {
        "object_id, term_taxonomy_id"
    } else if lower == "term_taxonomy" || lower.ends_with("_term_taxonomy") {
        "term_id, taxonomy"
    } else if let Some(pk) = table_auto_increment_pk(&lower) {
        pk
    } else {
        "id"
    }
}

/// Translate a MySQL query into SQLite or PostgreSQL SQL.
pub fn translate(sql: &str, driver: DatabaseDriver) -> TranslatedSql {
    if driver == DatabaseDriver::MySql {
        return TranslatedSql::Statement {
            sql: sql.to_owned(),
            found_rows_sql: None,
            returning_pk: None,
        };
    }

    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return TranslatedSql::Statement {
            sql: String::new(),
            found_rows_sql: None,
            returning_pk: None,
        };
    }

    let toks = tokenize(trimmed);
    let ns = non_space_indices(&toks);
    if ns.is_empty() {
        return TranslatedSql::Statement {
            sql: String::new(),
            found_rows_sql: None,
            returning_pk: None,
        };
    }

    // 1. Intercept `SELECT FOUND_ROWS()`
    if is_select_found_rows(&toks, &ns) {
        return TranslatedSql::FoundRows;
    }

    // 2. Intercept `SELECT LAST_INSERT_ID() [AS alias]`
    if let Some(alias) = parse_select_last_insert_id(&toks, &ns) {
        return TranslatedSql::LastInsertId { alias };
    }

    // 3. `CREATE [TEMPORARY] TABLE ...` (DDL, including `CREATE TABLE x LIKE y`)
    if toks[ns[0]].is_word("CREATE") {
        if let Some(ddl) = try_translate_create_table_like(&toks, &ns, driver) {
            return TranslatedSql::Statement {
                sql: ddl,
                found_rows_sql: None,
                returning_pk: None,
            };
        }
        if (ns.len() >= 2 && toks[ns[1]].is_word("TABLE"))
            || (ns.len() >= 3 && toks[ns[1]].is_word("TEMPORARY") && toks[ns[2]].is_word("TABLE"))
        {
            let stmts = crate::schema_dialect::translate_create_table(trimmed, driver);
            if stmts.len() == 1 {
                return TranslatedSql::Statement {
                    sql: stmts.into_iter().next().unwrap(),
                    found_rows_sql: None,
                    returning_pk: None,
                };
            }
            return TranslatedSql::Multi(stmts);
        }
    }

    // 4. `SHOW [FULL] TABLES [LIKE ...]` / `SHOW COLUMNS FROM tbl [LIKE ...]` / `SHOW VARIABLES LIKE ...`
    if toks[ns[0]].is_word("SHOW")
        && let Some(rewritten) = translate_show(&toks, &ns, driver)
    {
        return TranslatedSql::Statement {
            sql: rewritten,
            found_rows_sql: None,
            returning_pk: None,
        };
    }

    // 4b. MySQL introspection queries used by wp-admin/site-health.php
    if let Some(rewritten) = try_translate_mysql_introspection(&toks, &ns, driver) {
        return TranslatedSql::Statement {
            sql: rewritten,
            found_rows_sql: None,
            returning_pk: None,
        };
    }

    // 5. `START TRANSACTION`
    if ns.len() >= 2 && toks[ns[0]].is_word("START") && toks[ns[1]].is_word("TRANSACTION") {
        let tx = match driver {
            DatabaseDriver::Sqlite => "BEGIN IMMEDIATE",
            DatabaseDriver::Postgres => "BEGIN",
            DatabaseDriver::MySql => "START TRANSACTION",
        };
        return TranslatedSql::Statement {
            sql: tx.to_owned(),
            found_rows_sql: None,
            returning_pk: None,
        };
    }

    // 6. `DROP TEMPORARY TABLE [IF EXISTS] tbl`
    if ns.len() >= 3 && toks[ns[0]].is_word("DROP") && toks[ns[1]].is_word("TEMPORARY") {
        let mut rebuilt = String::from("DROP ");
        let rest_start = ns[2];
        let mut p_idx = 0usize;
        emit_slice(&toks[rest_start..], driver, &mut p_idx, &mut rebuilt);
        return TranslatedSql::Statement {
            sql: rebuilt,
            found_rows_sql: None,
            returning_pk: None,
        };
    }

    // 7. General query translation (handles SQL_CALC_FOUND_ROWS, LIMIT offset,count,
    //    INSERT IGNORE, ON DUPLICATE KEY UPDATE, REPLACE INTO, CAST, functions, LIKE, REGEXP,
    //    placeholders ? -> $1/$2/..., etc.)
    let has_calc_found_rows = ns
        .iter()
        .any(|&idx| toks[idx].is_word("SQL_CALC_FOUND_ROWS"));

    let translated = translate_tokens(&toks, driver);

    let found_rows_sql = if has_calc_found_rows {
        build_found_rows_query(&toks, driver)
    } else {
        None
    };

    // For Postgres INSERT statements, infer PK for RETURNING so last_insert_id works.
    let returning_pk = if driver == DatabaseDriver::Postgres
        && (toks[ns[0]].is_word("INSERT") || toks[ns[0]].is_word("REPLACE"))
    {
        extract_insert_target_table(&toks, &ns).and_then(|t| table_auto_increment_pk(&t))
    } else {
        None
    };

    TranslatedSql::Statement {
        sql: translated,
        found_rows_sql,
        returning_pk,
    }
}

fn is_select_found_rows(toks: &[Tok], ns: &[usize]) -> bool {
    // SELECT FOUND_ROWS() [AS ...]
    ns.len() >= 4
        && toks[ns[0]].is_word("SELECT")
        && toks[ns[1]].is_word("FOUND_ROWS")
        && matches!(toks[ns[2]], Tok::LParen)
        && matches!(toks[ns[3]], Tok::RParen)
}

fn parse_select_last_insert_id(toks: &[Tok], ns: &[usize]) -> Option<String> {
    if ns.len() >= 4
        && toks[ns[0]].is_word("SELECT")
        && toks[ns[1]].is_word("LAST_INSERT_ID")
        && matches!(toks[ns[2]], Tok::LParen)
        && matches!(toks[ns[3]], Tok::RParen)
    {
        if ns.len() >= 6 && toks[ns[4]].is_word("AS") {
            let alias = match &toks[ns[5]] {
                Tok::Word(w) | Tok::Backtick(w) | Tok::DoubleQuoted(w) => w.clone(),
                _ => "LAST_INSERT_ID()".to_owned(),
            };
            return Some(alias);
        }
        return Some("LAST_INSERT_ID()".to_owned());
    }
    None
}

fn try_translate_create_table_like(
    toks: &[Tok],
    ns: &[usize],
    driver: DatabaseDriver,
) -> Option<String> {
    // CREATE [TEMPORARY] TABLE new_tbl LIKE old_tbl
    let mut pos = 1;
    let mut temp = false;
    if ns.get(pos).is_some_and(|&i| toks[i].is_word("TEMPORARY")) {
        temp = true;
        pos += 1;
    }
    if !ns.get(pos).is_some_and(|&i| toks[i].is_word("TABLE")) {
        return None;
    }
    pos += 1;
    let new_tbl = match &toks[*ns.get(pos)?] {
        Tok::Word(w) | Tok::Backtick(w) | Tok::DoubleQuoted(w) => w.clone(),
        _ => return None,
    };
    pos += 1;
    if !ns.get(pos).is_some_and(|&i| toks[i].is_word("LIKE")) {
        return None;
    }
    pos += 1;
    let old_tbl = match &toks[*ns.get(pos)?] {
        Tok::Word(w) | Tok::Backtick(w) | Tok::DoubleQuoted(w) => w.clone(),
        _ => return None,
    };
    if new_tbl.contains('\0') || old_tbl.contains('\0') {
        return None;
    }
    let tmp_kw = if temp { "TEMPORARY " } else { "" };
    match driver {
        DatabaseDriver::Postgres => {
            let new_esc = new_tbl.to_ascii_lowercase().replace('"', "\"\"");
            let old_esc = old_tbl.to_ascii_lowercase().replace('"', "\"\"");
            Some(format!(
                "CREATE {tmp_kw}TABLE \"{new_esc}\" (LIKE \"{old_esc}\" INCLUDING ALL)"
            ))
        }
        DatabaseDriver::Sqlite => {
            let new_esc = new_tbl.replace('"', "\"\"");
            let old_esc = old_tbl.replace('"', "\"\"");
            // SQLite has no `CREATE TABLE x LIKE y`; `CREATE TABLE x AS SELECT * FROM y WHERE 0`
            // copies column names (for option probe tables, `options` has unique option_name so
            // we emit the full schema when `old_tbl` ends with `options`, otherwise AS SELECT).
            if old_tbl.to_ascii_lowercase().ends_with("options") {
                Some(format!(
                    "CREATE {tmp_kw}TABLE \"{new_esc}\" (\n  \
                     \"option_id\" INTEGER PRIMARY KEY AUTOINCREMENT,\n  \
                     \"option_name\" TEXT COLLATE NOCASE NOT NULL DEFAULT '' UNIQUE,\n  \
                     \"option_value\" TEXT COLLATE NOCASE NOT NULL DEFAULT '',\n  \
                     \"autoload\" TEXT COLLATE NOCASE NOT NULL DEFAULT 'yes'\n\
                     )"
                ))
            } else {
                Some(format!(
                    "CREATE {tmp_kw}TABLE \"{new_esc}\" AS SELECT * FROM \"{old_esc}\" WHERE 0"
                ))
            }
        }
        DatabaseDriver::MySql => None,
    }
}

fn translate_show(toks: &[Tok], ns: &[usize], driver: DatabaseDriver) -> Option<String> {
    // SHOW [FULL] TABLES [LIKE 'pattern']
    let mut pos = 1;
    if ns.get(pos).is_some_and(|&i| toks[i].is_word("FULL")) {
        pos += 1;
    }
    if ns.get(pos).is_some_and(|&i| toks[i].is_word("TABLES")) {
        pos += 1;
        let like_pat = if ns.get(pos).is_some_and(|&i| toks[i].is_word("LIKE")) {
            pos += 1;
            ns.get(pos).and_then(|&i| match &toks[i] {
                Tok::SingleQuoted(s) => Some(s.clone()),
                _ => None,
            })
        } else {
            None
        };
        return match driver {
            DatabaseDriver::Sqlite => {
                if let Some(pat) = like_pat {
                    Some(format!(
                        "SELECT name FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name NOT LIKE '\\_litestream\\_%' ESCAPE '\\' AND name LIKE {} ESCAPE '\\'",
                        sql_quote_literal(&pat, driver)
                    ))
                } else {
                    Some("SELECT name FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name NOT LIKE '\\_litestream\\_%' ESCAPE '\\'".to_owned())
                }
            }
            DatabaseDriver::Postgres => {
                if let Some(pat) = like_pat {
                    Some(format!(
                        "SELECT table_name FROM information_schema.tables WHERE table_schema = current_schema() AND table_name ILIKE {}",
                        sql_quote_literal(&pat, driver)
                    ))
                } else {
                    Some("SELECT table_name FROM information_schema.tables WHERE table_schema = current_schema()".to_owned())
                }
            }
            DatabaseDriver::MySql => None,
        };
    }

    // SHOW [FULL] COLUMNS FROM tbl [LIKE 'pattern']
    if ns.get(pos).is_some_and(|&i| toks[i].is_word("COLUMNS"))
        && ns.get(pos + 1).is_some_and(|&i| toks[i].is_word("FROM"))
    {
        let tbl = match &toks[*ns.get(pos + 2)?] {
            Tok::Word(w) | Tok::Backtick(w) | Tok::DoubleQuoted(w) => w.clone(),
            _ => return None,
        };
        let like_pat = if ns.get(pos + 3).is_some_and(|&i| toks[i].is_word("LIKE")) {
            ns.get(pos + 4).and_then(|&i| match &toks[i] {
                Tok::SingleQuoted(s) => Some(s.clone()),
                _ => None,
            })
        } else {
            None
        };
        return match driver {
            DatabaseDriver::Sqlite => {
                let mut q = format!(
                    "SELECT name AS \"Field\", type AS \"Type\", CASE WHEN upper(type) LIKE '%TEXT%' OR upper(type) LIKE '%CHAR%' THEN 'utf8mb4_unicode_ci' ELSE NULL END AS \"Collation\" FROM pragma_table_info({})",
                    sql_quote_literal(&tbl, driver)
                );
                if let Some(pat) = like_pat {
                    q.push_str(&format!(
                        " WHERE name LIKE {} ESCAPE '\\'",
                        sql_quote_literal(&pat, driver)
                    ));
                }
                Some(q)
            }
            DatabaseDriver::Postgres => {
                let mut q = format!(
                    "SELECT column_name AS \"Field\", data_type AS \"Type\", CASE WHEN data_type IN ('text', 'character varying', 'character') THEN 'utf8mb4_unicode_ci' ELSE NULL END AS \"Collation\" FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = {}",
                    sql_quote_literal(&tbl.to_ascii_lowercase(), driver)
                );
                if let Some(pat) = like_pat {
                    q.push_str(&format!(
                        " AND column_name ILIKE {}",
                        sql_quote_literal(&pat, driver)
                    ));
                }
                Some(q)
            }
            DatabaseDriver::MySql => None,
        };
    }

    // SHOW TABLE STATUS
    if ns.get(1).is_some_and(|&i| toks[i].is_word("TABLE"))
        && ns.get(2).is_some_and(|&i| toks[i].is_word("STATUS"))
    {
        return match driver {
            DatabaseDriver::Sqlite => Some(
                "SELECT name AS \"Name\", 0 AS \"Data_length\", 0 AS \"Index_length\" FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name NOT LIKE '\\_litestream\\_%' ESCAPE '\\'"
                    .to_owned(),
            ),
            DatabaseDriver::Postgres => Some(
                "SELECT c.relname AS \"Name\", pg_table_size(c.oid) AS \"Data_length\", pg_indexes_size(c.oid) AS \"Index_length\" FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = current_schema() AND c.relkind = 'r'"
                    .to_owned(),
            ),
            DatabaseDriver::MySql => None,
        };
    }

    // SHOW VARIABLES LIKE 'name'
    if ns.get(1).is_some_and(|&i| toks[i].is_word("VARIABLES")) {
        let var_name = if ns.get(2).is_some_and(|&i| toks[i].is_word("LIKE")) {
            ns.get(3).and_then(|&i| match &toks[i] {
                Tok::SingleQuoted(s) => Some(s.clone()),
                _ => None,
            })
        } else {
            None
        }
        .unwrap_or_default();
        let val = match (driver, var_name.as_str()) {
            (DatabaseDriver::Sqlite, "max_allowed_packet") => "1000000000",
            (DatabaseDriver::Sqlite, "max_connections") => "1",
            (DatabaseDriver::Postgres, "max_allowed_packet") => "1073741824",
            (DatabaseDriver::Postgres, "max_connections") => "100",
            _ => "",
        };
        return Some(format!(
            "SELECT {} AS \"Variable_name\", {} AS \"Value\"",
            sql_quote_literal(&var_name, driver),
            sql_quote_literal(val, driver),
        ));
    }

    None
}

fn try_translate_mysql_introspection(
    toks: &[Tok],
    ns: &[usize],
    driver: DatabaseDriver,
) -> Option<String> {
    if !toks[ns[0]].is_word("SELECT") {
        return None;
    }
    if ns.len() == 2
        && let Tok::Word(w) = &toks[ns[1]]
    {
        if w.eq_ignore_ascii_case("@@character_set_connection")
            || w.eq_ignore_ascii_case("@@character_set_client")
            || w.eq_ignore_ascii_case("@@character_set_results")
        {
            return Some("SELECT 'utf8mb4'".to_owned());
        }
        if w.eq_ignore_ascii_case("@@collation_connection") {
            return Some(match driver {
                DatabaseDriver::Sqlite => "SELECT 'NOCASE'".to_owned(),
                DatabaseDriver::Postgres => "SELECT 'C'".to_owned(),
                DatabaseDriver::MySql => return None,
            });
        }
    }
    // `SELECT TABLE_ROWS FROM information_schema.TABLES ...` on SQLite
    if driver == DatabaseDriver::Sqlite
        && ns.iter().any(|&i| toks[i].is_word("information_schema"))
        && ns.iter().any(|&i| toks[i].is_word("TABLE_ROWS"))
    {
        return Some("SELECT 0 AS TABLE_ROWS".to_owned());
    }
    None
}

fn extract_insert_target_table(toks: &[Tok], ns: &[usize]) -> Option<String> {
    let mut pos = 1;
    if ns.get(pos).is_some_and(|&i| toks[i].is_word("IGNORE")) {
        pos += 1;
    }
    if ns.get(pos).is_some_and(|&i| toks[i].is_word("INTO")) {
        pos += 1;
    }
    match &toks[*ns.get(pos)?] {
        Tok::Word(w) | Tok::Backtick(w) | Tok::DoubleQuoted(w) => Some(w.clone()),
        _ => None,
    }
}

/// If `sql` is an `INSERT` into a table that explicitly supplies the auto-increment
/// primary key `pk` (either by naming `pk` in the column list or by omitting the column
/// list altogether), returns the lowercased table name so PostgreSQL's `BIGSERIAL`
/// sequence can be advanced past `MAX(pk)` just like MySQL `AUTO_INCREMENT`.
pub fn pg_explicit_pk_insert_table(sql: &str, pk: &str) -> Option<String> {
    let toks = tokenize(sql);
    let ns = non_space_indices(&toks);
    if ns.len() < 3 || !toks[ns[0]].is_word("INSERT") {
        return None;
    }
    let mut pos = 1;
    if ns.get(pos).is_some_and(|&i| toks[i].is_word("IGNORE")) {
        pos += 1;
    }
    if ns.get(pos).is_some_and(|&i| toks[i].is_word("INTO")) {
        pos += 1;
    }
    let tbl = match &toks[*ns.get(pos)?] {
        Tok::Word(w) | Tok::Backtick(w) | Tok::DoubleQuoted(w) => w.to_ascii_lowercase(),
        _ => return None,
    };
    let next_tok_idx = *ns.get(pos + 1)?;
    if !matches!(toks[next_tok_idx], Tok::LParen) {
        // Positional `INSERT INTO tbl VALUES (...)` supplies every column including `pk`.
        return Some(tbl);
    }
    let close = find_matching_rparen(&toks, next_tok_idx)?;
    for arg in split_args(&toks[next_tok_idx + 1..close]) {
        for t in arg {
            match t {
                Tok::Word(w) | Tok::Backtick(w) | Tok::DoubleQuoted(w)
                    if w.eq_ignore_ascii_case(pk) =>
                {
                    return Some(tbl);
                }
                _ => {}
            }
        }
    }
    None
}

/// Find the matching `RParen` index for an `LParen` at `open_idx`.
fn find_matching_rparen(toks: &[Tok], open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, t) in toks.iter().enumerate().skip(open_idx) {
        match t {
            Tok::LParen => depth += 1,
            Tok::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

/// Split a token slice (inside parentheses) by top-level commas.
fn split_args(toks: &[Tok]) -> Vec<&[Tok]> {
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, t) in toks.iter().enumerate() {
        match t {
            Tok::LParen => depth += 1,
            Tok::RParen => depth = depth.saturating_sub(1),
            Tok::Comma if depth == 0 => {
                args.push(&toks[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if start <= toks.len() {
        args.push(&toks[start..]);
    }
    args
}

/// Skip `Tok::Space` from `i`.
fn skip_space(toks: &[Tok], mut i: usize) -> usize {
    while i < toks.len() && matches!(toks[i], Tok::Space) {
        i += 1;
    }
    i
}

fn translate_tokens(toks: &[Tok], driver: DatabaseDriver) -> String {
    let mut out = String::with_capacity(toks.len() * 6);
    let mut p_idx = 0usize;
    emit_slice(toks, driver, &mut p_idx, &mut out);
    // Postgres `GROUP BY` + `ORDER BY post_date` and `SELECT DISTINCT YEAR(...), MONTH(...) ORDER BY post_date`
    if driver == DatabaseDriver::Postgres {
        out = fix_postgres_distinct_and_group_order(out);
    }
    out
}

fn is_outside_sql_quotes(sql: &str, target: usize) -> bool {
    let bytes = sql.as_bytes();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    while i < target && i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if b == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
        } else if b == b'\'' {
            in_single = true;
        } else if b == b'"' {
            in_double = true;
        }
        i += 1;
    }
    !in_single && !in_double
}

fn fix_postgres_distinct_and_group_order(mut sql: String) -> String {
    let upper = sql.to_ascii_uppercase();
    // Case 0: PostgreSQL does not allow referencing a SELECT alias in HAVING.
    if let Some(pos) = upper.find("HAVING TERM_TT_COUNT")
        && is_outside_sql_quotes(&sql, pos)
    {
        let mut s = sql[..pos].to_owned();
        s.push_str("HAVING COUNT(*)");
        s.push_str(&sql[pos + "HAVING TERM_TT_COUNT".len()..]);
        sql = s;
    }
    let upper = sql.to_ascii_uppercase();
    // Case 1: SELECT DISTINCT YEAR(post_date) AS year, MONTH(post_date) AS month ... ORDER BY post_date DESC
    if upper.contains("SELECT")
        && upper.contains("DISTINCT")
        && upper.contains("AS YEAR")
        && upper.contains("AS MONTH")
        && let Some(pos) = upper.rfind("ORDER BY POST_DATE DESC")
        && is_outside_sql_quotes(&sql, pos)
    {
        let mut s = sql[..pos].to_owned();
        s.push_str("ORDER BY year DESC, month DESC");
        s.push_str(&sql[pos + "ORDER BY POST_DATE DESC".len()..]);
        return s;
    }
    // Case 2: GROUP BY ... ORDER BY post_date DESC / ASC (archives block)
    if upper.contains("GROUP BY") {
        for (needle, repl) in [
            ("ORDER BY POST_DATE DESC", "ORDER BY MAX(post_date) DESC"),
            ("ORDER BY POST_DATE ASC", "ORDER BY MIN(post_date) ASC"),
            (
                "ORDER BY \"POST_DATE\" DESC",
                "ORDER BY MAX(\"post_date\") DESC",
            ),
            (
                "ORDER BY \"POST_DATE\" ASC",
                "ORDER BY MIN(\"post_date\") ASC",
            ),
        ] {
            if let Some(pos) = upper.rfind(needle)
                && is_outside_sql_quotes(&sql, pos)
            {
                let mut s = sql[..pos].to_owned();
                s.push_str(repl);
                s.push_str(&sql[pos + needle.len()..]);
                return s;
            }
        }
    }
    // Case 3: General PostgreSQL rule: for `SELECT DISTINCT`, every `ORDER BY`
    // expression must appear in the select list. Append missing expressions as
    // hidden `_wprs_ord_N` columns (stripped by `postgres_backend` before returning rows).
    ensure_pg_distinct_order_by_in_select_list(&sql)
}

/// Top-level word span `(start_byte, end_byte)` in `sql` (depth 0, outside quotes).
fn top_level_word_spans(sql: &str) -> Vec<(usize, usize)> {
    let bytes = sql.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    let mut depth = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' || b == b'"' {
            let quote = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == quote {
                    if bytes.get(i + 1) == Some(&quote) {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if b == b'(' {
            depth += 1;
            i += 1;
            continue;
        }
        if b == b')' {
            depth = depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if depth == 0 && (b.is_ascii_alphabetic() || b == b'_') {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            spans.push((start, i));
            continue;
        }
        i += 1;
    }
    spans
}

/// Split `s` on commas at parenthesis depth 0 outside single/double quotes.
fn split_top_level_sql_commas(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut depth = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' || b == b'"' {
            let quote = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == quote {
                    if bytes.get(i + 1) == Some(&quote) {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                parts.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(s[start..].trim());
    parts
}

fn normalize_sql_expr(expr: &str) -> String {
    let mut out = String::with_capacity(expr.len());
    let mut prev_space = false;
    for ch in expr.trim().chars() {
        if ch.is_ascii_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch.to_ascii_lowercase());
            prev_space = false;
        }
    }
    out
}

fn strip_order_direction(item: &str) -> &str {
    let mut s = item.trim();
    loop {
        let spans = top_level_word_spans(s);
        let Some(&(last_s, last_e)) = spans.last() else {
            break;
        };
        if last_e != s.len() {
            break;
        }
        let last_word = &s[last_s..last_e];
        if (last_word.eq_ignore_ascii_case("FIRST") || last_word.eq_ignore_ascii_case("LAST"))
            && spans.len() >= 2
        {
            let (prev_s, prev_e) = spans[spans.len() - 2];
            if s[prev_s..prev_e].eq_ignore_ascii_case("NULLS") {
                s = s[..prev_s].trim_end();
                continue;
            }
        }
        if last_word.eq_ignore_ascii_case("ASC") || last_word.eq_ignore_ascii_case("DESC") {
            s = s[..last_s].trim_end();
            continue;
        }
        break;
    }
    s
}

fn ensure_pg_distinct_order_by_in_select_list(sql: &str) -> String {
    let words = top_level_word_spans(sql);
    if words.len() < 4 {
        return sql.to_owned();
    }
    let w = |idx: usize| &sql[words[idx].0..words[idx].1];
    if !w(0).eq_ignore_ascii_case("SELECT") || !w(1).eq_ignore_ascii_case("DISTINCT") {
        return sql.to_owned();
    }
    if w(2).eq_ignore_ascii_case("ON") {
        return sql.to_owned();
    }
    let distinct_end = words[1].1;
    let Some(from_word_idx) = words
        .iter()
        .enumerate()
        .skip(2)
        .find_map(|(idx, &(s, e))| sql[s..e].eq_ignore_ascii_case("FROM").then_some(idx))
    else {
        return sql.to_owned();
    };
    let from_start = words[from_word_idx].0;

    // Find the last top-level `ORDER BY` after `FROM`
    let mut order_by_word_idx = None;
    for idx in (from_word_idx + 1)..words.len().saturating_sub(1) {
        if w(idx).eq_ignore_ascii_case("ORDER") && w(idx + 1).eq_ignore_ascii_case("BY") {
            order_by_word_idx = Some(idx);
        }
    }
    let Some(order_idx) = order_by_word_idx else {
        return sql.to_owned();
    };
    let order_expr_start = words[order_idx + 1].1;
    let order_expr_end = words
        .iter()
        .skip(order_idx + 2)
        .find_map(|&(s, e)| {
            let kw = &sql[s..e];
            (kw.eq_ignore_ascii_case("LIMIT")
                || kw.eq_ignore_ascii_case("OFFSET")
                || kw.eq_ignore_ascii_case("FETCH")
                || kw.eq_ignore_ascii_case("FOR")
                || kw.eq_ignore_ascii_case("UNION")
                || kw.eq_ignore_ascii_case("INTERSECT")
                || kw.eq_ignore_ascii_case("EXCEPT"))
            .then_some(s)
        })
        .unwrap_or(sql.len());

    // Collect normalized expressions & aliases already in the SELECT list
    let select_list = &sql[distinct_end..from_start];
    let mut existing: Vec<String> = Vec::new();
    for item in split_top_level_sql_commas(select_list) {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        existing.push(normalize_sql_expr(trimmed));
        let item_words = top_level_word_spans(trimmed);
        if let Some(as_pos) = item_words
            .iter()
            .position(|&(s, e)| trimmed[s..e].eq_ignore_ascii_case("AS"))
            && as_pos + 1 < item_words.len()
        {
            let expr_part = trimmed[..item_words[as_pos].0].trim();
            let alias_part = trimmed[item_words[as_pos + 1].0..].trim().trim_matches('"');
            existing.push(normalize_sql_expr(expr_part));
            existing.push(normalize_sql_expr(alias_part));
        }
    }

    let order_slice = sql[order_expr_start..order_expr_end]
        .trim()
        .trim_end_matches(';');
    let mut extra: Vec<String> = Vec::new();
    let mut added_norm: Vec<String> = Vec::new();
    for item in split_top_level_sql_commas(order_slice) {
        let expr = strip_order_direction(item);
        if expr.is_empty() || expr.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let norm = normalize_sql_expr(expr);
        if existing.contains(&norm) || added_norm.contains(&norm) {
            continue;
        }
        let col_idx = extra.len();
        added_norm.push(norm);
        extra.push(format!("{expr} AS _wprs_ord_{col_idx}"));
    }

    if extra.is_empty() {
        return sql.to_owned();
    }

    format!(
        "{}, {} {}",
        sql[..from_start].trim_end(),
        extra.join(", "),
        &sql[from_start..]
    )
}

fn emit_slice(toks: &[Tok], driver: DatabaseDriver, p_idx: &mut usize, out: &mut String) {
    let mut i = 0usize;
    let ns = non_space_indices(toks);
    let target_table = if ns
        .first()
        .is_some_and(|&k| toks[k].is_word("INSERT") || toks[k].is_word("REPLACE"))
    {
        extract_insert_target_table(toks, &ns)
    } else {
        None
    };
    let mut pending_pg_on_conflict_nothing = false;

    while i < toks.len() {
        // 1. Strip `SQL_CALC_FOUND_ROWS`
        if toks[i].is_word("SQL_CALC_FOUND_ROWS") {
            i += 1;
            continue;
        }

        // 2. `INSERT IGNORE INTO`
        if toks[i].is_word("INSERT") {
            let next = skip_space(toks, i + 1);
            if next < toks.len() && toks[next].is_word("IGNORE") {
                match driver {
                    DatabaseDriver::Sqlite => {
                        out.push_str("INSERT OR IGNORE");
                        i = next + 1;
                        continue;
                    }
                    DatabaseDriver::Postgres => {
                        out.push_str("INSERT");
                        pending_pg_on_conflict_nothing = true;
                        i = next + 1;
                        continue;
                    }
                    DatabaseDriver::MySql => {}
                }
            }
        }

        // 3. `REPLACE INTO` on Postgres -> `INSERT INTO ... ON CONFLICT (...) DO UPDATE SET ...`
        if driver == DatabaseDriver::Postgres && toks[i].is_word("REPLACE") {
            let next = skip_space(toks, i + 1);
            if next < toks.len()
                && toks[next].is_word("INTO")
                && let Some(rewritten) = try_rewrite_pg_replace_into(&toks[i..], p_idx)
            {
                out.push_str(&rewritten);
                return;
            }
        }

        // 4. `ON DUPLICATE KEY UPDATE ...`
        if toks[i].is_word("ON") {
            let n1 = skip_space(toks, i + 1);
            let n2 = skip_space(toks, n1 + 1);
            let n3 = skip_space(toks, n2 + 1);
            if n3 < toks.len()
                && toks[n1].is_word("DUPLICATE")
                && toks[n2].is_word("KEY")
                && toks[n3].is_word("UPDATE")
            {
                let conflict_cols = target_table
                    .as_deref()
                    .map(table_conflict_columns)
                    .unwrap_or("id");
                out.push_str(&format!("ON CONFLICT ({conflict_cols}) DO UPDATE SET"));
                // Translate the remaining assignments, converting `VALUES(col)` -> `EXCLUDED.col`
                emit_on_duplicate_assignments(&toks[n3 + 1..], driver, p_idx, out);
                return;
            }
        }

        // 5. `LIMIT offset, count` -> `LIMIT count OFFSET offset`
        if toks[i].is_word("LIMIT") {
            let n1 = skip_space(toks, i + 1);
            if let Some(comma_idx) = find_limit_comma(toks, n1) {
                let n2 = skip_space(toks, comma_idx + 1);
                let end2 = skip_limit_expr(toks, n2);
                out.push_str("LIMIT ");
                emit_slice(&toks[n2..end2], driver, p_idx, out);
                out.push_str(" OFFSET ");
                emit_slice(&toks[n1..comma_idx], driver, p_idx, out);
                i = end2;
                continue;
            }
        }

        // 6. `ORDER BY BINARY expr`
        if toks[i].is_word("ORDER") {
            let n1 = skip_space(toks, i + 1);
            let n2 = skip_space(toks, n1 + 1);
            if n2 < toks.len() && toks[n1].is_word("BY") && toks[n2].is_word("BINARY") {
                let expr_start = skip_space(toks, n2 + 1);
                let expr_end = skip_ident_chain(toks, expr_start);
                out.push_str("ORDER BY ");
                emit_slice(&toks[expr_start..expr_end], driver, p_idx, out);
                match driver {
                    DatabaseDriver::Sqlite => out.push_str(" COLLATE BINARY"),
                    DatabaseDriver::Postgres => out.push_str(" COLLATE \"C\""),
                    DatabaseDriver::MySql => {}
                }
                i = expr_end;
                continue;
            }
        }

        // 7. `NOT REGEXP [BINARY]` / `REGEXP [BINARY]` / `RLIKE [BINARY]`
        if toks[i].is_word("NOT") {
            let n1 = skip_space(toks, i + 1);
            if n1 < toks.len() && (toks[n1].is_word("REGEXP") || toks[n1].is_word("RLIKE")) {
                let n2 = skip_space(toks, n1 + 1);
                let is_bin = n2 < toks.len() && toks[n2].is_word("BINARY");
                let after = if is_bin { n2 + 1 } else { n1 + 1 };
                match driver {
                    DatabaseDriver::Sqlite => out.push_str("NOT REGEXP"),
                    DatabaseDriver::Postgres => out.push_str(if is_bin { "!~" } else { "!~*" }),
                    DatabaseDriver::MySql => out.push_str("NOT REGEXP"),
                }
                i = after;
                continue;
            }
            if n1 < toks.len() && toks[n1].is_word("LIKE") {
                match driver {
                    DatabaseDriver::Postgres => {
                        out.push_str("NOT ILIKE");
                        i = n1 + 1;
                        continue;
                    }
                    DatabaseDriver::Sqlite => {
                        out.push_str("NOT LIKE");
                        i = emit_sqlite_like_rhs(toks, n1 + 1, p_idx, out);
                        continue;
                    }
                    DatabaseDriver::MySql => {}
                }
            }
        }
        if toks[i].is_word("REGEXP") || toks[i].is_word("RLIKE") {
            let n1 = skip_space(toks, i + 1);
            let is_bin = n1 < toks.len() && toks[n1].is_word("BINARY");
            let after = if is_bin { n1 + 1 } else { i + 1 };
            match driver {
                DatabaseDriver::Sqlite => out.push_str("REGEXP"),
                DatabaseDriver::Postgres => out.push_str(if is_bin { "~" } else { "~*" }),
                DatabaseDriver::MySql => out.push_str("REGEXP"),
            }
            i = after;
            continue;
        }

        // 8. `LIKE` (Postgres -> `ILIKE`; SQLite -> `LIKE ... ESCAPE '\'`)
        if toks[i].is_word("LIKE") {
            match driver {
                DatabaseDriver::Postgres => {
                    out.push_str("ILIKE");
                    i += 1;
                    continue;
                }
                DatabaseDriver::Sqlite => {
                    out.push_str("LIKE");
                    i = emit_sqlite_like_rhs(toks, i + 1, p_idx, out);
                    continue;
                }
                DatabaseDriver::MySql => {}
            }
        }

        // 9. Standalone `BINARY` prefix or MySQL charset introducers (`_binary`, `_utf8mb4`, ...)
        if toks[i].is_word("BINARY") {
            // Skip `BINARY` keyword cleanly; on Postgres `=` is already case-sensitive.
            i = skip_space(toks, i + 1);
            continue;
        }
        if let Tok::Word(w) = &toks[i]
            && (w.eq_ignore_ascii_case("_binary")
                || w.eq_ignore_ascii_case("_utf8mb4")
                || w.eq_ignore_ascii_case("_utf8")
                || w.eq_ignore_ascii_case("_utf8mb3")
                || w.eq_ignore_ascii_case("_latin1")
                || w.eq_ignore_ascii_case("_ascii"))
        {
            let next = skip_space(toks, i + 1);
            if matches!(toks.get(next), Some(Tok::SingleQuoted(_)))
                || (matches!(toks.get(next), Some(Tok::Word(x)) if x.eq_ignore_ascii_case("X"))
                    && matches!(toks.get(next + 1), Some(Tok::SingleQuoted(_))))
            {
                i = next;
                continue;
            }
        }

        // 9b. MySQL hex string literal `X'...'` / `x'...'`:
        // On Postgres `X'...'` is a `bit` string (causing `operator does not exist: text = bit`),
        // and on SQLite `X'...'` is a `BLOB` (failing equality against `TEXT` columns).
        // Decode to a standard single-quoted string literal so text comparisons work on both.
        if let Tok::Word(w) = &toks[i]
            && w.eq_ignore_ascii_case("X")
            && let Some(Tok::SingleQuoted(hex)) = toks.get(i + 1)
            && let Some(decoded) = decode_hex_literal(hex)
        {
            match std::str::from_utf8(&decoded) {
                Ok(s) => out.push_str(&sql_quote_literal(s, driver)),
                Err(_) => match driver {
                    DatabaseDriver::Sqlite => {
                        out.push_str("X'");
                        out.push_str(hex);
                        out.push('\'');
                    }
                    DatabaseDriver::Postgres | DatabaseDriver::MySql => {
                        let lossy = String::from_utf8_lossy(&decoded);
                        out.push_str(&sql_quote_literal(&lossy, driver));
                    }
                },
            }
            i += 2;
            continue;
        }

        // 10. `information_schema.TABLES` with `TABLE_SCHEMA = DATABASE()` on Postgres
        if driver == DatabaseDriver::Postgres
            && toks[i].is_word("information_schema")
            && matches!(toks.get(i + 1), Some(Tok::Dot))
            && toks.get(i + 2).is_some_and(|t| t.is_word("TABLES"))
        {
            out.push_str("information_schema.tables");
            i += 3;
            continue;
        }
        if driver == DatabaseDriver::Postgres && toks[i].is_word("TABLE_ROWS") {
            // Postgres information_schema.tables has no TABLE_ROWS column; return 0 safely.
            out.push_str("0 AS table_rows");
            i += 1;
            continue;
        }
        if driver == DatabaseDriver::Postgres && toks[i].is_word("TABLE_SCHEMA") {
            let eq = skip_space(toks, i + 1);
            let rhs = skip_space(toks, eq + 1);
            let lp = skip_space(toks, rhs + 1);
            let rp = skip_space(toks, lp + 1);
            if matches!(toks.get(eq), Some(Tok::Op(op)) if op == "=")
                && toks.get(rhs).is_some_and(|t| t.is_word("DATABASE"))
                && matches!(toks.get(lp), Some(Tok::LParen))
                && matches!(toks.get(rp), Some(Tok::RParen))
            {
                out.push_str("table_schema = current_schema()");
                i = rp + 1;
                continue;
            }
        }

        // 11. Function calls: `FUNC(...)`
        if let Tok::Word(func_name) = &toks[i] {
            let next = skip_space(toks, i + 1);
            if next < toks.len()
                && matches!(toks[next], Tok::LParen)
                && let Some(close) = find_matching_rparen(toks, next)
            {
                let inner = &toks[next + 1..close];
                if let Some(rewritten) = try_translate_function(func_name, inner, driver, p_idx) {
                    out.push_str(&rewritten);
                    i = close + 1;
                    continue;
                }
            }
        }

        // 12. Default token emission
        match &toks[i] {
            Tok::Space => out.push(' '),
            Tok::Word(w) => out.push_str(w),
            Tok::Backtick(ident) => match driver {
                DatabaseDriver::Sqlite => {
                    out.push('"');
                    out.push_str(&ident.replace('"', "\"\""));
                    out.push('"');
                }
                DatabaseDriver::Postgres => {
                    out.push('"');
                    out.push_str(&ident.to_ascii_lowercase().replace('"', "\"\""));
                    out.push('"');
                }
                DatabaseDriver::MySql => {
                    out.push('`');
                    out.push_str(ident);
                    out.push('`');
                }
            },
            Tok::SingleQuoted(val) => {
                out.push_str(&sql_quote_literal(val, driver));
            }
            Tok::DoubleQuoted(val) => {
                // In MySQL, double quotes can be string literals when ANSI_QUOTES is off.
                out.push_str(&sql_quote_literal(val, driver));
            }
            Tok::Number(n) => out.push_str(n),
            Tok::Placeholder => {
                *p_idx += 1;
                match driver {
                    DatabaseDriver::Postgres => out.push_str(&format!("${}", *p_idx)),
                    _ => out.push('?'),
                }
            }
            Tok::LParen => out.push('('),
            Tok::RParen => out.push(')'),
            Tok::Comma => out.push(','),
            Tok::Dot => out.push('.'),
            Tok::Semicolon => out.push(';'),
            Tok::Op(op) => {
                if op == "&&" {
                    out.push_str("AND");
                } else {
                    out.push_str(op);
                }
            }
        }
        i += 1;
    }

    if pending_pg_on_conflict_nothing {
        out.push_str(" ON CONFLICT DO NOTHING");
    }
}

/// Emit the right-hand operand of `LIKE` on SQLite and append `ESCAPE '\'` if not already present.
fn emit_sqlite_like_rhs(toks: &[Tok], start: usize, p_idx: &mut usize, out: &mut String) -> usize {
    let mut i = start;
    if i < toks.len() && matches!(toks[i], Tok::Space) {
        out.push(' ');
        i += 1;
    }
    // Single operand: literal, placeholder, identifier, or function call like CONCAT(...)
    let rhs_start = i;
    if i < toks.len() {
        match &toks[i] {
            Tok::SingleQuoted(_) | Tok::DoubleQuoted(_) | Tok::Placeholder | Tok::Number(_) => {
                i += 1;
            }
            Tok::Word(_) | Tok::Backtick(_) => {
                i += 1;
                let next = skip_space(toks, i);
                if next < toks.len()
                    && matches!(toks[next], Tok::LParen)
                    && let Some(close) = find_matching_rparen(toks, next)
                {
                    i = close + 1;
                }
            }
            Tok::LParen => {
                if let Some(close) = find_matching_rparen(toks, i) {
                    i = close + 1;
                } else {
                    i += 1;
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    emit_slice(&toks[rhs_start..i], DatabaseDriver::Sqlite, p_idx, out);
    let after = skip_space(toks, i);
    if !(after < toks.len() && toks[after].is_word("ESCAPE")) {
        out.push_str(" ESCAPE '\\'");
    }
    i
}

fn emit_on_duplicate_assignments(
    toks: &[Tok],
    driver: DatabaseDriver,
    p_idx: &mut usize,
    out: &mut String,
) {
    let mut i = 0;
    while i < toks.len() {
        if toks[i].is_word("VALUES") {
            let next = skip_space(toks, i + 1);
            if next < toks.len()
                && matches!(toks[next], Tok::LParen)
                && let Some(close) = find_matching_rparen(toks, next)
            {
                let mut col_str = String::new();
                emit_slice(&toks[next + 1..close], driver, p_idx, &mut col_str);
                out.push_str("EXCLUDED.");
                out.push_str(col_str.trim());
                i = close + 1;
                continue;
            }
        }
        emit_slice(&toks[i..i + 1], driver, p_idx, out);
        i += 1;
    }
}

fn try_rewrite_pg_replace_into(toks: &[Tok], p_idx: &mut usize) -> Option<String> {
    // REPLACE INTO tbl (c1, c2, ...) VALUES (...)
    let ns = non_space_indices(toks);
    if ns.len() < 5 {
        return None;
    }
    let tbl_tok = ns[2];
    let tbl_name = match &toks[tbl_tok] {
        Tok::Word(w) | Tok::Backtick(w) | Tok::DoubleQuoted(w) => w.clone(),
        _ => return None,
    };
    let open_cols = ns[3];
    if !matches!(toks[open_cols], Tok::LParen) {
        return None;
    }
    let close_cols = find_matching_rparen(toks, open_cols)?;
    let cols: Vec<String> = split_args(&toks[open_cols + 1..close_cols])
        .into_iter()
        .map(|arg| {
            let mut s = String::new();
            let mut dummy = 0;
            emit_slice(arg, DatabaseDriver::Postgres, &mut dummy, &mut s);
            s.trim().to_owned()
        })
        .filter(|c| !c.is_empty())
        .collect();
    if cols.is_empty() {
        return None;
    }

    let mut out = String::from("INSERT");
    emit_slice(&toks[1..], DatabaseDriver::Postgres, p_idx, &mut out);
    let conflict = table_conflict_columns(&tbl_name);
    let updates: Vec<String> = cols.iter().map(|c| format!("{c} = EXCLUDED.{c}")).collect();
    out.push_str(&format!(
        " ON CONFLICT ({conflict}) DO UPDATE SET {}",
        updates.join(", ")
    ));
    Some(out)
}

fn find_limit_comma(toks: &[Tok], start: usize) -> Option<usize> {
    let mut i = start;
    if i >= toks.len() {
        return None;
    }
    if !matches!(toks[i], Tok::Number(_) | Tok::Placeholder) {
        return None;
    }
    i = skip_space(toks, i + 1);
    if i < toks.len() && matches!(toks[i], Tok::Comma) {
        Some(i)
    } else {
        None
    }
}

fn skip_limit_expr(toks: &[Tok], start: usize) -> usize {
    if start < toks.len() && matches!(toks[start], Tok::Number(_) | Tok::Placeholder) {
        start + 1
    } else {
        start
    }
}

fn skip_ident_chain(toks: &[Tok], start: usize) -> usize {
    let mut i = start;
    while i < toks.len() {
        match &toks[i] {
            Tok::Word(_) | Tok::Backtick(_) | Tok::DoubleQuoted(_) => {
                i += 1;
                if matches!(toks.get(i), Some(Tok::Dot)) {
                    i += 1;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    i
}

fn render_arg(arg: &[Tok], driver: DatabaseDriver, p_idx: &mut usize) -> String {
    let mut s = String::new();
    emit_slice(arg, driver, p_idx, &mut s);
    s.trim().to_owned()
}

fn is_pg_bare_placeholder(s: &str) -> bool {
    s.starts_with('$') && s.len() > 1 && s[1..].bytes().all(|b| b.is_ascii_digit())
}

fn try_translate_function(
    name: &str,
    inner: &[Tok],
    driver: DatabaseDriver,
    p_idx: &mut usize,
) -> Option<String> {
    let upper = name.to_ascii_uppercase();
    match upper.as_str() {
        // PostgreSQL `CONCAT` / `CONCAT_WS` accept `VARIADIC "any"`, so bare `$N`
        // placeholders fail prepare with `could not determine data type of parameter $N`.
        // Casting bare `$N` arguments to `TEXT` lets Postgres infer their wire type cleanly.
        "CONCAT" | "CONCAT_WS" if driver == DatabaseDriver::Postgres => {
            let args = split_args(inner);
            let rendered: Vec<String> = args
                .into_iter()
                .map(|arg| {
                    let s = render_arg(arg, driver, p_idx);
                    if is_pg_bare_placeholder(&s) {
                        format!("CAST({s} AS TEXT)")
                    } else {
                        s
                    }
                })
                .collect();
            Some(format!("{upper}({})", rendered.join(", ")))
        }
        // FIELD(expr, v1, v2, ...) -> CASE expr WHEN v1 THEN 1 WHEN v2 THEN 2 ... ELSE 0 END
        "FIELD" => {
            let args = split_args(inner);
            if args.len() < 2 {
                return None;
            }
            let target = render_arg(args[0], driver, p_idx);
            let mut out = format!("CASE {target}");
            for (idx, arg) in args[1..].iter().enumerate() {
                let val = render_arg(arg, driver, p_idx);
                out.push_str(&format!(" WHEN {val} THEN {}", idx + 1));
            }
            out.push_str(" ELSE 0 END");
            Some(out)
        }
        // IF(cond, a, b) -> CASE WHEN cond THEN a ELSE b END
        "IF" => {
            let args = split_args(inner);
            if args.len() != 3 {
                return None;
            }
            let cond = render_arg(args[0], driver, p_idx);
            let t = render_arg(args[1], driver, p_idx);
            let f = render_arg(args[2], driver, p_idx);
            Some(format!("CASE WHEN {cond} THEN {t} ELSE {f} END"))
        }
        // IFNULL(a, b) -> COALESCE(a, b)
        "IFNULL" => {
            let args = split_args(inner);
            if args.len() != 2 {
                return None;
            }
            let a = render_arg(args[0], driver, p_idx);
            let b = render_arg(args[1], driver, p_idx);
            Some(format!("COALESCE({a}, {b})"))
        }
        // CAST(expr AS type)
        "CAST" => translate_cast(inner, driver, p_idx),
        // DATE_ADD(expr, INTERVAL n UNIT) / DATE_SUB(expr, INTERVAL n UNIT)
        "DATE_ADD" | "DATE_SUB" => translate_date_add_sub(&upper, inner, driver, p_idx),

        // Postgres-only function rewrites (SQLite handles these via native Rust scalar functions)
        "YEAR" if driver == DatabaseDriver::Postgres => {
            let expr = render_arg(inner, driver, p_idx);
            Some(format!(
                "CAST(SUBSTRING(({expr})::text FROM 1 FOR 4) AS INTEGER)"
            ))
        }
        "MONTH" if driver == DatabaseDriver::Postgres => {
            let expr = render_arg(inner, driver, p_idx);
            Some(format!(
                "CAST(SUBSTRING(({expr})::text FROM 6 FOR 2) AS INTEGER)"
            ))
        }
        "DAYOFMONTH" | "DAY" if driver == DatabaseDriver::Postgres => {
            let expr = render_arg(inner, driver, p_idx);
            Some(format!(
                "CAST(SUBSTRING(({expr})::text FROM 9 FOR 2) AS INTEGER)"
            ))
        }
        "HOUR" if driver == DatabaseDriver::Postgres => {
            let expr = render_arg(inner, driver, p_idx);
            Some(format!(
                "CAST(SUBSTRING(({expr})::text FROM 12 FOR 2) AS INTEGER)"
            ))
        }
        "MINUTE" if driver == DatabaseDriver::Postgres => {
            let expr = render_arg(inner, driver, p_idx);
            Some(format!(
                "CAST(SUBSTRING(({expr})::text FROM 15 FOR 2) AS INTEGER)"
            ))
        }
        "SECOND" if driver == DatabaseDriver::Postgres => {
            let expr = render_arg(inner, driver, p_idx);
            Some(format!(
                "CAST(SUBSTRING(({expr})::text FROM 18 FOR 2) AS INTEGER)"
            ))
        }
        "DAYOFWEEK" if driver == DatabaseDriver::Postgres => {
            let expr = render_arg(inner, driver, p_idx);
            Some(format!(
                "(EXTRACT(DOW FROM NULLIF(({expr})::text, '0000-00-00 00:00:00')::timestamp)::integer + 1)"
            ))
        }
        "DAYOFYEAR" if driver == DatabaseDriver::Postgres => {
            let expr = render_arg(inner, driver, p_idx);
            Some(format!(
                "EXTRACT(DOY FROM NULLIF(({expr})::text, '0000-00-00 00:00:00')::timestamp)::integer"
            ))
        }
        "WEEK" if driver == DatabaseDriver::Postgres => {
            let args = split_args(inner);
            let expr = render_arg(args[0], driver, p_idx);
            Some(format!(
                "EXTRACT(WEEK FROM NULLIF(({expr})::text, '0000-00-00 00:00:00')::timestamp)::integer"
            ))
        }
        "DATE_FORMAT" if driver == DatabaseDriver::Postgres => {
            let args = split_args(inner);
            if args.len() != 2 {
                return None;
            }
            let expr = render_arg(args[0], driver, p_idx);
            let fmt_raw = render_arg(args[1], driver, p_idx);
            let unquoted = fmt_raw.trim_matches('\'');
            if unquoted == "%Y-%m-%d" {
                return Some(format!("SUBSTRING(({expr})::text FROM 1 FOR 10)"));
            }
            let pg_fmt = mysql_date_format_to_pg(unquoted);
            Some(format!(
                "TO_CHAR(NULLIF(({expr})::text, '0000-00-00 00:00:00')::timestamp, {})",
                sql_quote_literal(&pg_fmt, driver)
            ))
        }
        "UNIX_TIMESTAMP" if driver == DatabaseDriver::Postgres => {
            let ns = non_space_indices(inner);
            if ns.is_empty() {
                Some("EXTRACT(EPOCH FROM CURRENT_TIMESTAMP)::bigint".to_owned())
            } else {
                let expr = render_arg(inner, driver, p_idx);
                Some(format!(
                    "COALESCE(EXTRACT(EPOCH FROM NULLIF(({expr})::text, '0000-00-00 00:00:00')::timestamp)::bigint, 0)"
                ))
            }
        }
        "NOW" if driver == DatabaseDriver::Postgres => {
            Some("TO_CHAR(CURRENT_TIMESTAMP, 'YYYY-MM-DD HH24:MI:SS')".to_owned())
        }
        "UTC_TIMESTAMP" if driver == DatabaseDriver::Postgres => Some(
            "TO_CHAR(CURRENT_TIMESTAMP AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')".to_owned(),
        ),
        "CURDATE" if driver == DatabaseDriver::Postgres => {
            Some("TO_CHAR(CURRENT_DATE, 'YYYY-MM-DD')".to_owned())
        }
        "UUID" if driver == DatabaseDriver::Postgres => Some("gen_random_uuid()::text".to_owned()),
        "DATABASE" if driver == DatabaseDriver::Postgres => Some("CURRENT_DATABASE()".to_owned()),
        "CURRENT_USER" if driver == DatabaseDriver::Postgres => {
            Some("CURRENT_USER::text".to_owned())
        }
        "SUBSTRING_INDEX" if driver == DatabaseDriver::Postgres => {
            let args = split_args(inner);
            if args.len() != 3 {
                return None;
            }
            let s = render_arg(args[0], driver, p_idx);
            let delim = render_arg(args[1], driver, p_idx);
            let count = render_arg(args[2], driver, p_idx);
            if count == "1" {
                Some(format!("SPLIT_PART(({s})::text, {delim}, 1)"))
            } else {
                Some(format!(
                    "SPLIT_PART(({s})::text, {delim}, ({count})::integer)"
                ))
            }
        }
        "GROUP_CONCAT" if driver == DatabaseDriver::Postgres => {
            let expr = render_arg(inner, driver, p_idx);
            Some(format!("STRING_AGG(({expr})::text, ',')"))
        }
        _ => None,
    }
}

fn mysql_date_format_to_pg(fmt: &str) -> String {
    let mut out = String::with_capacity(fmt.len() * 2);
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c == '%'
            && let Some(spec) = chars.next()
        {
            match spec {
                'Y' => out.push_str("YYYY"),
                'y' => out.push_str("YY"),
                'm' => out.push_str("MM"),
                'd' => out.push_str("DD"),
                'H' => out.push_str("HH24"),
                'i' => out.push_str("MI"),
                's' | 'S' => out.push_str("SS"),
                '%' => out.push('%'),
                other => {
                    out.push('%');
                    out.push(other);
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn translate_cast(inner: &[Tok], driver: DatabaseDriver, p_idx: &mut usize) -> Option<String> {
    // Find top-level `AS`
    let mut depth = 0usize;
    let mut as_pos = None;
    for (idx, t) in inner.iter().enumerate() {
        match t {
            Tok::LParen => depth += 1,
            Tok::RParen => depth = depth.saturating_sub(1),
            _ if depth == 0 && t.is_word("AS") => {
                as_pos = Some(idx);
                break;
            }
            _ => {}
        }
    }
    let as_pos = as_pos?;
    let expr = render_arg(&inner[..as_pos], driver, p_idx);
    let ty_slice = &inner[as_pos + 1..];
    let mut ty_raw = String::new();
    let mut dummy = 0;
    emit_slice(ty_slice, DatabaseDriver::MySql, &mut dummy, &mut ty_raw);
    let ty_upper = ty_raw.trim().to_ascii_uppercase();

    match driver {
        DatabaseDriver::Sqlite => {
            let mapped = if ty_upper.starts_with("SIGNED") || ty_upper.starts_with("UNSIGNED") {
                "INTEGER"
            } else if ty_upper.starts_with("CHAR")
                || ty_upper.starts_with("DATETIME")
                || ty_upper.starts_with("DATE")
                || ty_upper.starts_with("TIME")
            {
                "TEXT"
            } else if ty_upper.starts_with("DECIMAL") || ty_upper.starts_with("NUMERIC") {
                "REAL"
            } else if ty_upper.starts_with("BINARY") {
                "BLOB"
            } else {
                return None;
            };
            Some(format!("CAST({expr} AS {mapped})"))
        }
        DatabaseDriver::Postgres => {
            if ty_upper.starts_with("SIGNED") || ty_upper.starts_with("UNSIGNED") {
                Some(format!(
                    "CAST(CASE WHEN ({expr})::text ~ '^-?[0-9]+$' THEN ({expr})::text ELSE '0' END AS BIGINT)"
                ))
            } else if ty_upper.starts_with("CHAR")
                || ty_upper.starts_with("DATETIME")
                || ty_upper.starts_with("DATE")
                || ty_upper.starts_with("TIME")
                || ty_upper.starts_with("BINARY")
            {
                Some(format!("CAST({expr} AS TEXT)"))
            } else if ty_upper.starts_with("DECIMAL") {
                let mapped = ty_upper.replacen("DECIMAL", "NUMERIC", 1);
                Some(format!(
                    "CAST(CASE WHEN ({expr})::text ~ '^-?[0-9]+(\\.[0-9]+)?$' THEN ({expr})::text ELSE '0' END AS {mapped})"
                ))
            } else {
                None
            }
        }
        DatabaseDriver::MySql => None,
    }
}

fn translate_date_add_sub(
    func: &str,
    inner: &[Tok],
    driver: DatabaseDriver,
    p_idx: &mut usize,
) -> Option<String> {
    let args = split_args(inner);
    if args.len() != 2 {
        return None;
    }
    let expr = render_arg(args[0], driver, p_idx);
    // Second argument is `INTERVAL <amount> <UNIT>`
    let rhs = args[1];
    let ns = non_space_indices(rhs);
    if ns.len() < 3 || !rhs[ns[0]].is_word("INTERVAL") {
        return None;
    }
    let amount = match &rhs[ns[1]] {
        Tok::Number(n) => n.clone(),
        Tok::SingleQuoted(s) => {
            let trimmed = s.trim();
            // Strictly require a numeric interval amount to prevent SQL injection when
            // `wpdb::prepare("... DATE_ADD(col, INTERVAL %s SECOND)", $user)` produces a
            // single-quoted string token.
            let body = trimmed
                .strip_prefix('-')
                .or_else(|| trimmed.strip_prefix('+'))
                .unwrap_or(trimmed);
            let valid_num = !body.is_empty()
                && body.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                && body.bytes().filter(|&b| b == b'.').count() <= 1
                && body.bytes().any(|b| b.is_ascii_digit());
            if !valid_num {
                return None;
            }
            trimmed.to_owned()
        }
        Tok::Op(op) if op == "-" && ns.len() >= 4 => match &rhs[ns[2]] {
            Tok::Number(n) => format!("-{n}"),
            _ => return None,
        },
        _ => return None,
    };
    let unit_idx = if matches!(&rhs[ns[1]], Tok::Op(op) if op == "-") {
        ns.get(3).copied()?
    } else {
        ns[2]
    };
    let unit = match &rhs[unit_idx] {
        Tok::Word(w) => w.to_ascii_uppercase(),
        _ => return None,
    };

    // Fast path: `DATE_ADD(col, INTERVAL '0' SECOND)` is WordPress's no-op date format normalizer.
    if amount == "0" && unit == "SECOND" {
        return Some(match driver {
            DatabaseDriver::Postgres => format!("({expr})::text"),
            DatabaseDriver::Sqlite => expr,
            DatabaseDriver::MySql => return None,
        });
    }

    match driver {
        DatabaseDriver::Sqlite => {
            let helper = if func == "DATE_ADD" {
                "WPRS_DATE_ADD"
            } else {
                "WPRS_DATE_SUB"
            };
            Some(format!("{helper}({expr}, {amount}, '{unit}')"))
        }
        DatabaseDriver::Postgres => {
            let op = if func == "DATE_ADD" { "+" } else { "-" };
            Some(format!(
                "TO_CHAR((NULLIF(({expr})::text, '0000-00-00 00:00:00')::timestamp {op} INTERVAL '{amount} {unit}'), 'YYYY-MM-DD HH24:MI:SS')"
            ))
        }
        DatabaseDriver::MySql => None,
    }
}

/// Build the companion `SELECT COUNT(*) FROM (...) AS _wprs_cnt` query for a
/// `SELECT SQL_CALC_FOUND_ROWS ...` statement by stripping top-level `ORDER BY`
/// and `LIMIT` clauses.
fn build_found_rows_query(toks: &[Tok], driver: DatabaseDriver) -> Option<String> {
    let mut depth = 0usize;
    let mut cut_at = toks.len();

    for (idx, t) in toks.iter().enumerate() {
        match t {
            Tok::LParen => depth += 1,
            Tok::RParen => depth = depth.saturating_sub(1),
            _ if depth == 0 => {
                if t.is_word("ORDER") {
                    let next = skip_space(toks, idx + 1);
                    if next < toks.len() && toks[next].is_word("BY") {
                        cut_at = idx;
                        break;
                    }
                }
                if t.is_word("LIMIT") {
                    cut_at = idx;
                    break;
                }
            }
            _ => {}
        }
    }

    let inner = translate_tokens(&toks[..cut_at], driver);
    Some(format!(
        "SELECT COUNT(*) FROM ({inner}) AS _wprs_found_rows"
    ))
}

/// Restore WordPress canonical mixed-case column names when reading rows from PostgreSQL
/// (which folds unquoted identifiers to lowercase).
pub fn canonical_pg_column_name<'a>(original_sql: &str, pg_col: &'a str) -> Cow<'a, str> {
    match pg_col {
        "comment_post_id" => return Cow::Borrowed("comment_post_ID"),
        "comment_author_ip" => return Cow::Borrowed("comment_author_IP"),
        "comment_id" => {
            if original_sql.contains("comment_ID")
                || (original_sql.contains("comments") && original_sql.contains('*'))
            {
                return Cow::Borrowed("comment_ID");
            }
        }
        "id" => {
            // `wp_site` uses lowercase `id`; `posts`, `users`, `registration_log` use `ID`.
            if original_sql.contains("AS id") || original_sql.contains("as id") {
                return Cow::Borrowed("id");
            }
            if original_sql.contains("ID")
                || ((original_sql.contains("posts")
                    || original_sql.contains("users")
                    || original_sql.contains("registration_log"))
                    && original_sql.contains('*'))
            {
                return Cow::Borrowed("ID");
            }
        }
        "ip" if original_sql.contains("IP")
            || (original_sql.contains("registration_log") && original_sql.contains('*')) =>
        {
            return Cow::Borrowed("IP");
        }
        _ => {}
    }
    Cow::Borrowed(pg_col)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysql_passthrough_is_unchanged() {
        let sql = "SELECT SQL_CALC_FOUND_ROWS `ID` FROM `wp_posts` LIMIT 10, 20";
        assert_eq!(
            translate(sql, DatabaseDriver::MySql),
            TranslatedSql::Statement {
                sql: sql.to_owned(),
                found_rows_sql: None,
                returning_pk: None,
            }
        );
    }

    #[test]
    fn sqlite_translates_limit_calc_found_rows_and_backticks() {
        let sql = "SELECT SQL_CALC_FOUND_ROWS `wp_posts`.ID FROM `wp_posts` WHERE post_status = 'publish' ORDER BY post_date DESC LIMIT 20, 10";
        let TranslatedSql::Statement {
            sql: out,
            found_rows_sql,
            returning_pk,
        } = translate(sql, DatabaseDriver::Sqlite)
        else {
            panic!("expected Statement");
        };
        assert!(!out.contains("SQL_CALC_FOUND_ROWS"));
        assert!(out.contains("\"wp_posts\".ID"));
        assert!(out.contains("LIMIT 10 OFFSET 20"));
        assert!(returning_pk.is_none());
        let count_sql = found_rows_sql.expect("expected found_rows_sql");
        assert!(count_sql.starts_with("SELECT COUNT(*) FROM (SELECT"));
        assert!(!count_sql.contains("LIMIT"));
        assert!(!count_sql.contains("ORDER BY"));
    }

    #[test]
    fn postgres_translates_placeholders_escaping_like_and_returning() {
        let sql = "INSERT INTO `wp_posts` (`post_title`, `post_content`) VALUES (?, 'it\\'s ok')";
        let TranslatedSql::Statement {
            sql: out,
            returning_pk,
            ..
        } = translate(sql, DatabaseDriver::Postgres)
        else {
            panic!("expected Statement");
        };
        assert_eq!(
            out,
            "INSERT INTO \"wp_posts\" (\"post_title\", \"post_content\") VALUES ($1, 'it''s ok')"
        );
        assert_eq!(returning_pk, Some("id"));
    }

    #[test]
    fn translates_on_duplicate_key_and_insert_ignore() {
        let upsert = "INSERT INTO `wp_options` (option_name,option_value,autoload) VALUES (?,?,?) ON DUPLICATE KEY UPDATE option_name=VALUES(option_name),option_value=VALUES(option_value),autoload=VALUES(autoload)";
        let TranslatedSql::Statement { sql: sq, .. } = translate(upsert, DatabaseDriver::Sqlite)
        else {
            panic!();
        };
        assert!(sq.contains("ON CONFLICT (option_name) DO UPDATE SET"));
        assert!(sq.contains("EXCLUDED.option_value"));

        let TranslatedSql::Statement { sql: pg, .. } = translate(upsert, DatabaseDriver::Postgres)
        else {
            panic!();
        };
        assert!(pg.contains("VALUES ($1,$2,$3) ON CONFLICT (option_name) DO UPDATE SET"));

        let ign = "INSERT IGNORE INTO `wp_options` (`option_name`, `option_value`, `autoload`) VALUES ('a', 'b', 'off')";
        let TranslatedSql::Statement { sql: sq_ign, .. } = translate(ign, DatabaseDriver::Sqlite)
        else {
            panic!();
        };
        assert!(sq_ign.starts_with("INSERT OR IGNORE INTO"));

        let TranslatedSql::Statement { sql: pg_ign, .. } = translate(ign, DatabaseDriver::Postgres)
        else {
            panic!();
        };
        assert!(pg_ign.ends_with("ON CONFLICT DO NOTHING"));
    }

    #[test]
    fn translates_field_if_regexp_and_dates() {
        let sql = "SELECT YEAR(post_date) AS year, MONTH(post_date) AS month FROM wp_posts WHERE post_title LIKE '%test%' AND post_name REGEXP '^hello' ORDER BY FIELD( ID, 3, 1, 2 )";
        let TranslatedSql::Statement { sql: pg, .. } = translate(sql, DatabaseDriver::Postgres)
        else {
            panic!();
        };
        assert!(pg.contains("CAST(SUBSTRING((post_date)::text FROM 1 FOR 4) AS INTEGER)"));
        assert!(pg.contains("ILIKE '%test%'"));
        assert!(pg.contains("~* '^hello'"));
        assert!(pg.contains("CASE ID WHEN 3 THEN 1 WHEN 1 THEN 2 WHEN 2 THEN 3 ELSE 0 END"));

        let TranslatedSql::Statement { sql: sq, .. } = translate(sql, DatabaseDriver::Sqlite)
        else {
            panic!();
        };
        assert!(sq.contains("LIKE '%test%' ESCAPE '\\'"));
        assert!(sq.contains("CASE ID WHEN 3 THEN 1 WHEN 1 THEN 2 WHEN 2 THEN 3 ELSE 0 END"));
    }

    #[test]
    fn intercepts_found_rows_and_last_insert_id() {
        assert_eq!(
            translate("SELECT FOUND_ROWS()", DatabaseDriver::Sqlite),
            TranslatedSql::FoundRows
        );
        assert_eq!(
            translate("SELECT LAST_INSERT_ID() AS id", DatabaseDriver::Postgres),
            TranslatedSql::LastInsertId {
                alias: "id".to_owned()
            }
        );
    }

    #[test]
    fn translates_show_tables_and_columns() {
        let TranslatedSql::Statement { sql: sq, .. } =
            translate("SHOW TABLES LIKE 'wp\\_posts'", DatabaseDriver::Sqlite)
        else {
            panic!();
        };
        assert!(sq.contains("sqlite_master"));
        assert!(sq.contains("ESCAPE '\\'"));

        let TranslatedSql::Statement { sql: pg, .. } = translate(
            "SHOW COLUMNS FROM `wp_posts` LIKE 'post_category'",
            DatabaseDriver::Postgres,
        ) else {
            panic!();
        };
        assert!(pg.contains("information_schema.columns"));
        assert!(pg.contains("table_name = 'wp_posts'"));

        let TranslatedSql::Statement { sql: pg_full, .. } = translate(
            "SHOW FULL COLUMNS FROM `wp_posts`",
            DatabaseDriver::Postgres,
        ) else {
            panic!();
        };
        assert!(pg_full.contains("information_schema.columns"));
        assert!(pg_full.contains("\"Collation\""));

        let TranslatedSql::Statement { sql: pg_status, .. } =
            translate("SHOW TABLE STATUS", DatabaseDriver::Postgres)
        else {
            panic!();
        };
        assert!(pg_status.contains("pg_table_size"));
        assert!(pg_status.contains("\"Data_length\""));
    }

    #[test]
    fn postgres_casts_bare_placeholders_inside_concat() {
        let sql = "SELECT a.option_name, b.option_name, b.option_value FROM `wp_options` a, `wp_options` b WHERE a.option_name LIKE ? AND a.option_name NOT LIKE ? AND b.option_name = CONCAT(?, SUBSTRING(a.option_name, 12))";
        let TranslatedSql::Statement { sql: pg, .. } = translate(sql, DatabaseDriver::Postgres)
        else {
            panic!();
        };
        assert!(pg.contains("CONCAT(CAST($3 AS TEXT), SUBSTRING(a.option_name, 12))"));
    }

    #[test]
    fn postgres_appends_hidden_order_by_expressions_for_select_distinct() {
        let sql = "SELECT DISTINCT t.term_id, tr.object_id FROM wp_terms AS t INNER JOIN wp_term_taxonomy AS tt ON t.term_id = tt.term_id INNER JOIN wp_term_relationships AS tr ON tr.term_taxonomy_id = tt.term_taxonomy_id WHERE tt.taxonomy IN ('category') AND tr.object_id IN (1) ORDER BY t.name ASC";
        let TranslatedSql::Statement { sql: pg, .. } = translate(sql, DatabaseDriver::Postgres)
        else {
            panic!();
        };
        assert!(pg.starts_with(
            "SELECT DISTINCT t.term_id, tr.object_id, t.name AS _wprs_ord_0 FROM wp_terms AS t"
        ));

        // Already-projected expression should NOT be duplicated.
        let already = "SELECT DISTINCT p.ID FROM wp_posts AS p ORDER BY p.ID DESC LIMIT 0, 5";
        let TranslatedSql::Statement { sql: pg2, .. } =
            translate(already, DatabaseDriver::Postgres)
        else {
            panic!();
        };
        assert!(!pg2.contains("_wprs_ord_"));
    }

    #[test]
    fn decodes_mysql_hex_string_literals_for_postgres_and_sqlite() {
        let sql = "SELECT * FROM wp_terms t WHERE t.name = X'7477656e74797477656e747966697665' AND t.slug = _binary X'69742773'";
        for drv in [DatabaseDriver::Postgres, DatabaseDriver::Sqlite] {
            let TranslatedSql::Statement { sql: out, .. } = translate(sql, drv) else {
                panic!();
            };
            assert!(
                out.contains("t.name = 'twentytwentyfive'"),
                "{drv:?}: {out}"
            );
            assert!(out.contains("t.slug = 'it''s'"), "{drv:?}: {out}");
            assert!(!out.contains("_binary"), "{drv:?}: {out}");
        }
    }

    #[test]
    fn detects_explicit_pk_inserts_for_postgres_sequence_sync() {
        assert_eq!(
            pg_explicit_pk_insert_table(
                "INSERT INTO \"wp_terms\" (\"term_id\", \"name\") VALUES ($1, $2)",
                "term_id"
            ),
            Some("wp_terms".to_owned())
        );
        assert_eq!(
            pg_explicit_pk_insert_table(
                "INSERT INTO \"wp_terms\" (\"name\", \"slug\") VALUES ($1, $2)",
                "term_id"
            ),
            None
        );
        assert_eq!(
            pg_explicit_pk_insert_table("INSERT INTO \"wp_terms\" VALUES ($1, $2)", "term_id"),
            Some("wp_terms".to_owned())
        );
    }

    #[test]
    fn date_add_rejects_non_numeric_single_quoted_interval_sqli() {
        let payload = "SELECT DATE_ADD(post_date, INTERVAL '1'') OR 1=1; --' SECOND) FROM wp_posts";
        for drv in [DatabaseDriver::Sqlite, DatabaseDriver::Postgres] {
            let TranslatedSql::Statement { sql: out, .. } = translate(payload, drv) else {
                panic!();
            };
            assert!(
                !out.contains("WPRS_DATE_ADD") && !out.contains("TO_CHAR("),
                "non-numeric quoted interval must not be spliced into {drv:?} SQL: {out}"
            );
            assert!(
                out.contains("'1'') OR 1=1; --'"),
                "quoted string must remain safely escaped in {drv:?}: {out}"
            );
        }
        let valid = "SELECT DATE_ADD(post_date, INTERVAL '5' SECOND) FROM wp_posts";
        let TranslatedSql::Statement { sql: sq, .. } = translate(valid, DatabaseDriver::Sqlite)
        else {
            panic!();
        };
        assert!(sq.contains("WPRS_DATE_ADD(post_date, 5, 'SECOND')"), "{sq}");
    }

    #[test]
    fn create_table_like_escapes_embedded_double_quotes() {
        let sql = r#"CREATE TABLE `evil"; DROP TABLE wp_users; --` LIKE `wp_posts`"#;
        for drv in [DatabaseDriver::Sqlite, DatabaseDriver::Postgres] {
            let TranslatedSql::Statement { sql: out, .. } = translate(sql, drv) else {
                panic!();
            };
            assert!(
                out.contains(r#""""#),
                "embedded quote must be doubled in {drv:?}: {out}"
            );
            assert!(
                !out.contains(r#"evil"; DROP"#),
                "quote breakout occurred in {drv:?}: {out}"
            );
        }
    }

    #[test]
    fn tokenizer_handles_multibyte_escape_unclosed_comment_and_hash_comment() {
        // Must not panic on backslash + multi-byte UTF-8 inside double quotes.
        let sql = "SELECT \"\\é\" FROM wp_posts # trailing hash comment\n/* unclosed";
        let TranslatedSql::Statement { sql: out, .. } = translate(sql, DatabaseDriver::Sqlite)
        else {
            panic!();
        };
        assert!(!out.contains("trailing"), "hash comment leaked: {out}");
        assert!(
            !out.ends_with('d'),
            "unclosed block comment leaked final byte: {out}"
        );
    }
}
