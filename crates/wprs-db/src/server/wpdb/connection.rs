//! The database half of wp-includes/class-wpdb.php (7.2): query(),
//! insert(), replace(), update(), delete(), get_var(), get_row(), get_col(),
//! get_results(), the field processing (formats, column charsets and lengths,
//! strip_invalid_text) and check_safe_collation(), on a connected utf8mb4
//! wpdb. The pure helpers live in wprs_php::wpdb.
use crate::Ctx;
use std::collections::HashMap;
use wprs_php::wpdb as pure;
use wprs_php::{Key, PhpArray, Value};

/// wp_set_wpdb_vars(): the core columns wpdb formats as `%d`.
pub(crate) const FIELD_TYPES: &[&str] = &[
    "post_author",
    "post_parent",
    "menu_order",
    "term_id",
    "term_group",
    "term_taxonomy_id",
    "parent",
    "count",
    "object_id",
    "term_order",
    "ID",
    "comment_ID",
    "comment_post_ID",
    "comment_parent",
    "user_id",
    "link_id",
    "link_owner",
    "link_rating",
    "option_id",
    "blog_id",
    "meta_id",
    "post_id",
    "user_status",
    "umeta_id",
    "comment_karma",
    "comment_count",
    "active",
    "cat_id",
    "deleted",
    "lang_id",
    "mature",
    "public",
    "site_id",
    "spam",
];

/// One SHOW FULL COLUMNS row.
#[derive(Debug, Clone)]
struct ColumnMeta {
    kind: Vec<u8>,
    collation: Option<Vec<u8>>,
}

/// A row of `last_result`: column => value, in column order (later duplicate
/// names replace earlier ones in place, as object properties do).
pub(crate) type ResultRow = PhpArray;

/// The value a charset lookup produces: a charset name, `false`, or a
/// WP_Error code.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Charset {
    Name(Vec<u8>),
    False,
    Error,
}

/// get_col_length(): `false`, or ( type, length ).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ColLength {
    False,
    Length { byte: bool, length: u64 },
    Error,
}

/// A field process_fields() carries: value, format, charset, length.
#[derive(Debug, Clone)]
struct Field {
    name: Key,
    value: Value,
    format: Value,
    charset: Charset,
    length: ColLength,
    ascii_flag: Option<bool>,
}

#[derive(Debug, Clone)]
pub(crate) struct Wpdb {
    pub last_query: Option<Vec<u8>>,
    pub last_error: Vec<u8>,
    pub insert_id: u64,
    pub rows_affected: u64,
    pub num_rows: u64,
    pub last_result: Vec<ResultRow>,
    pub field_types: Vec<(String, String)>,
    check_current_query: bool,
    checking_collation: bool,
    table_charset: HashMap<Vec<u8>, Charset>,
    col_meta: HashMap<Vec<u8>, Vec<(Vec<u8>, ColumnMeta)>>,
    pub charset: Vec<u8>,
    pub allow_unsafe_unquoted_parameters: bool,
}

fn lower(s: &[u8]) -> Vec<u8> {
    s.to_ascii_lowercase()
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn is_dml(query: &[u8], words: &[&str]) -> bool {
    let trimmed = query
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map_or(&[][..], |p| &query[p..]);
    words.iter().any(|w| {
        trimmed.len() > w.len()
            && trimmed[..w.len()].eq_ignore_ascii_case(w.as_bytes())
            && trimmed[w.len()].is_ascii_whitespace()
    })
}

impl Wpdb {
    pub(crate) fn new() -> Self {
        Self {
            last_query: None,
            last_error: Vec::new(),
            insert_id: 0,
            rows_affected: 0,
            num_rows: 0,
            last_result: Vec::new(),
            field_types: FIELD_TYPES
                .iter()
                .map(|f| ((*f).to_string(), "%d".to_string()))
                .collect(),
            check_current_query: true,
            checking_collation: false,
            table_charset: HashMap::new(),
            col_meta: HashMap::new(),
            charset: b"utf8mb4".to_vec(),
            allow_unsafe_unquoted_parameters: true,
        }
    }

    /// flush()
    pub(crate) fn flush(&mut self) {
        self.last_result.clear();
        self.last_query = None;
        self.rows_affected = 0;
        self.num_rows = 0;
        self.last_error.clear();
    }

    /// prepare() returning PHP's value: None for null.
    fn prepare(&self, query: &[u8], args: &[Value]) -> Result<Option<Vec<u8>>, String> {
        pure::prepare(Some(query), args, self.allow_unsafe_unquoted_parameters)
            .map_err(|e| format!("{e:?}"))
    }

    /// query( $query ): the return value (`false` as Value::Bool).
    pub(crate) fn query(&mut self, ctx: &mut Ctx, query: Option<Vec<u8>>) -> Result<Value, String> {
        let query =
            wprs_hooks::apply_filters(ctx, "query", query.map_or(Value::Null, Value::String), &[]);
        if !query.to_bool() {
            self.insert_id = 0;
            return Ok(Value::Bool(false));
        }
        let query = query.to_string_bytes();
        self.flush();
        if self.check_current_query && !pure::check_ascii(&query) {
            let stripped = self.strip_invalid_text_from_query(ctx, &query)?;
            self.flush();
            if stripped.as_deref() != Some(query.as_slice()) {
                self.insert_id = 0;
                self.last_query = Some(query);
                self.last_error = b"WordPress database error: Could not perform query because it contains invalid data.".to_vec();
                return Ok(Value::Bool(false));
            }
        }
        self.check_current_query = true;
        self.last_query = Some(query.clone());
        let outcome = ctx.database.raw_query(&mut ctx.connection, &query);
        wprs_query::cache::invalidate_sql_write(&mut ctx.cache, &String::from_utf8_lossy(&query));
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                self.last_error = error.message.into_bytes();
                if self.insert_id != 0 && is_dml(&query, &["insert", "replace"]) {
                    self.insert_id = 0;
                }
                return Ok(Value::Bool(false));
            }
        };
        if is_dml(&query, &["create", "alter", "truncate", "drop"]) {
            return Ok(Value::Bool(true));
        }
        if is_dml(&query, &["insert", "delete", "update", "replace"]) {
            self.rows_affected = outcome.affected;
            if is_dml(&query, &["insert", "replace"]) {
                self.insert_id = outcome.insert_id;
            }
            return Ok(Value::Int(self.rows_affected as i64));
        }
        let mut rows = Vec::new();
        for values in outcome.rows {
            let mut row = PhpArray::new();
            for (name, value) in outcome.columns.iter().zip(values) {
                row.insert(
                    Key::from_bytes(name.as_bytes().to_vec()),
                    value.map_or(Value::Null, Value::String),
                );
            }
            rows.push(row);
        }
        self.num_rows = rows.len() as u64;
        self.last_result = rows;
        Ok(Value::Int(self.num_rows as i64))
    }

    fn maybe_check_collation(&mut self, ctx: &mut Ctx, query: &[u8]) -> Result<(), String> {
        if self.check_current_query && self.check_safe_collation(ctx, query)? {
            self.check_current_query = false;
        }
        Ok(())
    }

    /// get_var( $query, $x, $y )
    pub(crate) fn get_var(
        &mut self,
        ctx: &mut Ctx,
        query: Option<Vec<u8>>,
        x: usize,
        y: usize,
    ) -> Result<Value, String> {
        if let Some(query) = query.filter(|q| !q.is_empty() && q != b"0") {
            self.maybe_check_collation(ctx, &query)?;
            self.query(ctx, Some(query))?;
        }
        let Some(row) = self.last_result.get(y).filter(|r| !r.is_empty()) else {
            return Ok(Value::Null);
        };
        let values: Vec<Value> = row.iter().map(|(_, v)| v.clone()).collect();
        Ok(match values.get(x) {
            Some(v) if *v != Value::Null && *v != text("") => v.clone(),
            _ => Value::Null,
        })
    }

    /// get_row( $query, $output, $y )
    pub(crate) fn get_row(
        &mut self,
        ctx: &mut Ctx,
        query: Option<Vec<u8>>,
        output: &str,
        y: usize,
    ) -> Result<Value, String> {
        let Some(query) = query.filter(|q| !q.is_empty() && q != b"0") else {
            return Ok(Value::Null);
        };
        self.maybe_check_collation(ctx, &query)?;
        self.query(ctx, Some(query))?;
        let Some(row) = self.last_result.get(y).cloned() else {
            return Ok(Value::Null);
        };
        Ok(match output {
            "OBJECT" => object(row),
            "ARRAY_A" => Value::Array(row),
            "ARRAY_N" => Value::Array(values_list(&row)),
            other if other.eq_ignore_ascii_case("OBJECT") => object(row),
            _ => Value::Null,
        })
    }

    /// get_col( $query, $x )
    pub(crate) fn get_col(
        &mut self,
        ctx: &mut Ctx,
        query: Option<Vec<u8>>,
        x: usize,
    ) -> Result<Value, String> {
        if let Some(query) = query.filter(|q| !q.is_empty() && q != b"0") {
            self.maybe_check_collation(ctx, &query)?;
            self.query(ctx, Some(query))?;
        }
        let mut out = PhpArray::new();
        for i in 0..self.last_result.len() {
            out.insert(Key::Int(i as i64), self.get_var(ctx, None, x, i)?);
        }
        Ok(Value::Array(out))
    }

    /// get_results( $query, $output )
    pub(crate) fn get_results(
        &mut self,
        ctx: &mut Ctx,
        query: Option<Vec<u8>>,
        output: &str,
    ) -> Result<Value, String> {
        let Some(query) = query.filter(|q| !q.is_empty() && q != b"0") else {
            return Ok(Value::Null);
        };
        self.maybe_check_collation(ctx, &query)?;
        self.query(ctx, Some(query))?;
        let rows = self.last_result.clone();
        let list = |items: Vec<Value>| {
            let mut a = PhpArray::new();
            for (i, v) in items.into_iter().enumerate() {
                a.insert(Key::Int(i as i64), v);
            }
            Value::Array(a)
        };
        Ok(match output {
            "OBJECT" => list(rows.into_iter().map(object).collect()),
            "OBJECT_K" => {
                let mut out = PhpArray::new();
                for row in rows {
                    let first = row
                        .iter()
                        .next()
                        .map(|(_, v)| v.clone())
                        .unwrap_or(Value::Null);
                    let key = match first {
                        Value::Null => Key::String(Vec::new()),
                        other => Key::from_bytes(other.to_string_bytes()),
                    };
                    if out.get(&key).is_none() {
                        out.insert(key, object(row));
                    }
                }
                Value::Array(out)
            }
            "ARRAY_N" => list(rows.iter().map(|r| Value::Array(values_list(r))).collect()),
            "ARRAY_A" => list(rows.into_iter().map(Value::Array).collect()),
            other if other.eq_ignore_ascii_case("OBJECT") => {
                list(rows.into_iter().map(object).collect())
            }
            _ => Value::Null,
        })
    }

    /// get_table_charset( $table )
    pub(crate) fn get_table_charset(
        &mut self,
        ctx: &mut Ctx,
        table: &[u8],
    ) -> Result<Charset, String> {
        let tablekey = lower(table);
        let pre = wprs_hooks::apply_filters(
            ctx,
            "pre_get_table_charset",
            Value::Null,
            &[Value::String(table.to_vec())],
        );
        if pre != Value::Null {
            return Ok(match pre {
                Value::Bool(false) => Charset::False,
                other => Charset::Name(other.to_string_bytes()),
            });
        }
        if let Some(cached) = self.table_charset.get(&tablekey) {
            return Ok(cached.clone());
        }
        let quoted: Vec<u8> = {
            let parts: Vec<Vec<u8>> = table
                .split(|b| *b == b'.')
                .map(escape_ident_bytes)
                .collect();
            [b"`".as_slice(), &parts.join(&b"`.`"[..]), b"`"].concat()
        };
        let sql = [b"SHOW FULL COLUMNS FROM ".as_slice(), &quoted].concat();
        let results = self.get_results(ctx, Some(sql), "OBJECT")?;
        let rows: Vec<PhpArray> = match results {
            Value::Array(list) => list
                .iter()
                .filter_map(|(_, v)| match v {
                    Value::Object { properties, .. } => Some(properties.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        if rows.is_empty() {
            return Ok(Charset::Error);
        }
        let field = |row: &PhpArray, name: &str| -> Option<Vec<u8>> {
            row.get(&Key::from_bytes(name.as_bytes().to_vec()))
                .and_then(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    _ => None,
                })
        };
        let mut columns: Vec<(Vec<u8>, ColumnMeta)> = Vec::new();
        for row in &rows {
            let name = lower(&field(row, "Field").unwrap_or_default());
            let meta = ColumnMeta {
                kind: field(row, "Type").unwrap_or_default(),
                collation: field(row, "Collation"),
            };
            match columns.iter_mut().find(|(n, _)| *n == name) {
                Some(slot) => slot.1 = meta,
                None => columns.push((name, meta)),
            }
        }
        self.col_meta.insert(tablekey.clone(), columns.clone());
        let mut charsets: Vec<Vec<u8>> = Vec::new();
        for (_, column) in &columns {
            if let Some(collation) = column
                .collation
                .as_ref()
                .filter(|c| !c.is_empty() && c.as_slice() != b"0")
            {
                let charset = lower(collation.split(|b| *b == b'_').next().unwrap_or(&[]));
                if !charsets.contains(&charset) {
                    charsets.push(charset);
                }
            }
            let kind = column
                .kind
                .split(|b| *b == b'(')
                .next()
                .unwrap_or(&[])
                .to_ascii_uppercase();
            if [
                b"BINARY".as_slice(),
                b"VARBINARY",
                b"TINYBLOB",
                b"MEDIUMBLOB",
                b"BLOB",
                b"LONGBLOB",
            ]
            .contains(&kind.as_slice())
            {
                self.table_charset
                    .insert(tablekey, Charset::Name(b"binary".to_vec()));
                return Ok(Charset::Name(b"binary".to_vec()));
            }
        }
        if let Some(at) = charsets.iter().position(|c| c == b"utf8mb3") {
            charsets.remove(at);
            if !charsets.iter().any(|c| c == b"utf8") {
                charsets.push(b"utf8".to_vec());
            }
        }
        let charset = match charsets.len() {
            1 => Charset::Name(charsets[0].clone()),
            0 => Charset::False,
            _ => {
                charsets.retain(|c| c != b"latin1");
                if charsets.len() == 1 {
                    Charset::Name(charsets[0].clone())
                } else if charsets.len() == 2
                    && charsets.iter().any(|c| c == b"utf8")
                    && charsets.iter().any(|c| c == b"utf8mb4")
                {
                    Charset::Name(b"utf8".to_vec())
                } else {
                    Charset::Name(b"ascii".to_vec())
                }
            }
        };
        self.table_charset.insert(tablekey, charset.clone());
        Ok(charset)
    }

    fn column(&self, tablekey: &[u8], columnkey: &[u8]) -> Option<&ColumnMeta> {
        self.col_meta
            .get(tablekey)?
            .iter()
            .find(|(n, _)| n == columnkey)
            .map(|(_, m)| m)
    }

    /// get_col_charset( $table, $column )
    pub(crate) fn get_col_charset(
        &mut self,
        ctx: &mut Ctx,
        table: &[u8],
        column: &[u8],
    ) -> Result<Charset, String> {
        let tablekey = lower(table);
        let columnkey = lower(column);
        let pre = wprs_hooks::apply_filters(
            ctx,
            "pre_get_col_charset",
            Value::Null,
            &[
                Value::String(table.to_vec()),
                Value::String(column.to_vec()),
            ],
        );
        if pre != Value::Null {
            return Ok(match pre {
                Value::Bool(false) => Charset::False,
                other => Charset::Name(other.to_string_bytes()),
            });
        }
        let empty_charset = !matches!(self.table_charset.get(&tablekey), Some(Charset::Name(n)) if !n.is_empty() && n != b"0");
        if empty_charset {
            let charset = self.get_table_charset(ctx, table)?;
            if charset == Charset::Error {
                return Ok(Charset::Error);
            }
        }
        let table_charset = self
            .table_charset
            .get(&tablekey)
            .cloned()
            .unwrap_or(Charset::False);
        if self.col_meta.get(&tablekey).is_none_or(Vec::is_empty) {
            return Ok(table_charset);
        }
        let Some(meta) = self.column(&tablekey, &columnkey) else {
            return Ok(table_charset);
        };
        match &meta.collation {
            Some(c) if !c.is_empty() && c.as_slice() != b"0" => Ok(Charset::Name(
                c.split(|b| *b == b'_').next().unwrap_or(&[]).to_vec(),
            )),
            _ => Ok(Charset::False),
        }
    }

    /// get_col_length( $table, $column )
    pub(crate) fn get_col_length(
        &mut self,
        ctx: &mut Ctx,
        table: &[u8],
        column: &[u8],
    ) -> Result<ColLength, String> {
        let tablekey = lower(table);
        let columnkey = lower(column);
        if self.col_meta.get(&tablekey).is_none_or(Vec::is_empty) {
            let charset = self.get_table_charset(ctx, table)?;
            if charset == Charset::Error {
                return Ok(ColLength::Error);
            }
        }
        let Some(meta) = self.column(&tablekey, &columnkey) else {
            return Ok(ColLength::False);
        };
        let mut parts = meta.kind.splitn(2, |b| *b == b'(');
        let kind = lower(parts.next().unwrap_or(&[]));
        let length = parts
            .next()
            .filter(|l| !l.is_empty() && *l != b"0")
            .map(|l| {
                let start = l.iter().position(|b| *b != b')').unwrap_or(l.len());
                let end = l.iter().rposition(|b| *b != b')').map_or(start, |p| p + 1);
                Value::String(l[start..end].to_vec()).to_int().max(0) as u64
            })
            .unwrap_or(0);
        Ok(match kind.as_slice() {
            b"char" | b"varchar" => ColLength::Length {
                byte: false,
                length,
            },
            b"binary" | b"varbinary" => ColLength::Length { byte: true, length },
            b"tinyblob" | b"tinytext" => ColLength::Length {
                byte: true,
                length: 255,
            },
            b"blob" | b"text" => ColLength::Length {
                byte: true,
                length: 65535,
            },
            b"mediumblob" | b"mediumtext" => ColLength::Length {
                byte: true,
                length: 16777215,
            },
            b"longblob" | b"longtext" => ColLength::Length {
                byte: true,
                length: 4294967295,
            },
            _ => ColLength::False,
        })
    }

    /// check_safe_collation( $query )
    fn check_safe_collation(&mut self, ctx: &mut Ctx, query: &[u8]) -> Result<bool, String> {
        if self.checking_collation {
            return Ok(true);
        }
        let start = query
            .iter()
            .position(|b| !b"\r\n\t (".contains(b))
            .unwrap_or(query.len());
        let query = &query[start..];
        if matches!(
            wprs_php::pcre::preg_match(br"/^(?:SHOW|DESCRIBE|DESC|EXPLAIN|CREATE)\s/i", query),
            Ok(Some(_))
        ) {
            return Ok(true);
        }
        if pure::check_ascii(query) {
            return Ok(true);
        }
        let Some(table) = pure::get_table_from_query(query)? else {
            return Ok(false);
        };
        if table.is_empty() || table == b"0" {
            return Ok(false);
        }
        self.checking_collation = true;
        let collation = self.get_table_charset(ctx, &table);
        self.checking_collation = false;
        let collation = collation?;
        if collation == Charset::False || collation == Charset::Name(b"latin1".to_vec()) {
            return Ok(true);
        }
        let tablekey = lower(&table);
        let Some(columns) = self.col_meta.get(&tablekey).filter(|c| !c.is_empty()) else {
            return Ok(false);
        };
        const SAFE: [&[u8]; 6] = [
            b"utf8_bin",
            b"utf8_general_ci",
            b"utf8mb3_bin",
            b"utf8mb3_general_ci",
            b"utf8mb4_bin",
            b"utf8mb4_general_ci",
        ];
        for (_, column) in columns {
            let Some(collation) = column
                .collation
                .as_ref()
                .filter(|c| !c.is_empty() && c.as_slice() != b"0")
            else {
                continue;
            };
            if !SAFE.contains(&collation.as_slice()) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The utf8 validity pass of strip_invalid_text().
    fn utf8_clean(value: &[u8], mb4: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(value.len());
        let mut at = 0;
        while at < value.len() {
            let b = value[at];
            let tail = |i: usize| value.get(at + i).is_some_and(|c| (0x80..=0xBF).contains(c));
            let len = match b {
                0x00..=0x7F => 1,
                0xC2..=0xDF if tail(1) => 2,
                0xE0 if value.get(at + 1).is_some_and(|c| (0xA0..=0xBF).contains(c)) && tail(2) => {
                    3
                }
                0xE1..=0xEC | 0xEE | 0xEF if tail(1) && tail(2) => 3,
                0xED if value.get(at + 1).is_some_and(|c| (0x80..=0x9F).contains(c)) && tail(2) => {
                    3
                }
                0xF0 if mb4
                    && value.get(at + 1).is_some_and(|c| (0x90..=0xBF).contains(c))
                    && tail(2)
                    && tail(3) =>
                {
                    4
                }
                0xF1..=0xF3 if mb4 && tail(1) && tail(2) && tail(3) => 4,
                0xF4 if mb4
                    && value.get(at + 1).is_some_and(|c| (0x80..=0x8F).contains(c))
                    && tail(2)
                    && tail(3) =>
                {
                    4
                }
                _ => 0,
            };
            if len == 0 {
                // `| .` drops the byte (newlines are not matched by `.`, and
                // a newline is a valid single byte anyway).
                at += 1;
            } else {
                out.extend_from_slice(&value[at..at + len]);
                at += len;
            }
        }
        out
    }

    /// strip_invalid_text( $data ): the converted fields, or an error.
    fn strip_invalid_text(
        &mut self,
        ctx: &mut Ctx,
        mut data: Vec<Field>,
    ) -> Result<Result<Vec<Field>, ()>, String> {
        let mut db_fields: Vec<usize> = Vec::new();
        for (index, field) in data.iter_mut().enumerate() {
            let (length, mut truncate_by_byte_length) = match &field.length {
                ColLength::Length { byte, length } => (Some(*length), *byte),
                _ => (None, false),
            };
            let Charset::Name(charset) = field.charset.clone() else {
                continue;
            };
            let Value::String(value) = &field.value else {
                continue;
            };
            let mut value = value.clone();
            let mut needs_validation = true;
            if charset == b"latin1" || (field.ascii_flag.is_none() && pure::check_ascii(&value)) {
                truncate_by_byte_length = true;
                needs_validation = false;
            }
            if truncate_by_byte_length {
                if let Some(length) = length
                    && value.len() as u64 > length
                {
                    value.truncate(length as usize);
                }
                if !needs_validation {
                    field.value = Value::String(value);
                    continue;
                }
            }
            if matches!(charset.as_slice(), b"utf8" | b"utf8mb3" | b"utf8mb4") {
                let mut cleaned = Self::utf8_clean(&value, charset == b"utf8mb4");
                if let Some(length) = length {
                    let chars = String::from_utf8_lossy(&cleaned).chars().count() as u64;
                    if chars > length {
                        let s = String::from_utf8_lossy(&cleaned).into_owned();
                        cleaned = s
                            .chars()
                            .take(length as usize)
                            .collect::<String>()
                            .into_bytes();
                    }
                }
                field.value = Value::String(cleaned);
                continue;
            }
            field.value = Value::String(value);
            db_fields.push(index);
        }
        if !db_fields.is_empty() {
            let valid_charset = |c: &[u8]| {
                !c.is_empty() && c.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
            };
            let connection_charset = self.charset.clone();
            if !valid_charset(&connection_charset) {
                return Ok(Err(()));
            }
            let mut sql_parts: Vec<Vec<u8>> = Vec::new();
            let mut alias_indices: Vec<usize> = Vec::new();
            for &index in &db_fields {
                let field = &data[index];
                let charset = match (&field.length, &field.charset) {
                    (ColLength::Length { byte: true, .. }, _) => b"binary".to_vec(),
                    (_, Charset::Name(c)) => c.clone(),
                    _ => Vec::new(),
                };
                if !valid_charset(&charset) {
                    return Ok(Err(()));
                }
                let query = if let ColLength::Length { length, .. } = field.length {
                    let template = [
                        b"CONVERT( LEFT( CONVERT( %s USING ".as_slice(),
                        &charset,
                        format!(" ), {length} ) USING ").as_bytes(),
                        &connection_charset,
                        b" )",
                    ]
                    .concat();
                    self.prepare(&template, std::slice::from_ref(&field.value))?
                } else if charset != b"binary" {
                    let template = [
                        b"CONVERT( CONVERT( %s USING ".as_slice(),
                        &charset,
                        b" ) USING ",
                        &connection_charset,
                        b" )",
                    ]
                    .concat();
                    self.prepare(&template, std::slice::from_ref(&field.value))?
                } else {
                    None
                };
                if let Some(query) = query.filter(|q| !q.is_empty() && q != b"0") {
                    let alias = format!(" AS x_{index}");
                    sql_parts.push([query.as_slice(), alias.as_bytes()].concat());
                    alias_indices.push(index);
                }
            }
            if !sql_parts.is_empty() {
                self.check_current_query = false;
                let sql = [b"SELECT ".as_slice(), &sql_parts.join(&b", "[..])].concat();
                let row = self.get_row(ctx, Some(sql), "ARRAY_A", 0)?;
                let Value::Array(row) = row else {
                    return Ok(Err(()));
                };
                if row.is_empty() {
                    return Ok(Err(()));
                }
                for index in alias_indices {
                    let x = format!("x_{index}").into_bytes();
                    if let Some(v) = row.get(&Key::from_bytes(x)).filter(|v| **v != Value::Null) {
                        data[index].value = v.clone();
                    }
                }
            }
        }
        Ok(Ok(data))
    }

    /// strip_invalid_text_from_query( $query ): the query, or None for an error.
    fn strip_invalid_text_from_query(
        &mut self,
        ctx: &mut Ctx,
        query: &[u8],
    ) -> Result<Option<Vec<u8>>, String> {
        let start = query
            .iter()
            .position(|b| !b"\r\n\t (".contains(b))
            .unwrap_or(query.len());
        if matches!(
            wprs_php::pcre::preg_match(
                br"/^(?:SHOW|DESCRIBE|DESC|EXPLAIN|CREATE)\s/i",
                &query[start..]
            ),
            Ok(Some(_))
        ) {
            return Ok(Some(query.to_vec()));
        }
        let charset = match pure::get_table_from_query(query)? {
            Some(table) if !table.is_empty() && table != b"0" => {
                let charset = self.get_table_charset(ctx, &table)?;
                if charset == Charset::Error {
                    return Ok(None);
                }
                if charset == Charset::Name(b"binary".to_vec()) {
                    return Ok(Some(query.to_vec()));
                }
                charset
            }
            _ => Charset::Name(self.charset.clone()),
        };
        let field = Field {
            name: Key::Int(0),
            value: Value::String(query.to_vec()),
            format: text("%s"),
            charset,
            length: ColLength::False,
            ascii_flag: Some(false),
        };
        match self.strip_invalid_text(ctx, vec![field])? {
            Ok(fields) => Ok(Some(fields[0].value.to_string_bytes())),
            Err(()) => Ok(None),
        }
    }

    /// strip_invalid_text_for_column( $table, $column, $value ): None for a
    /// WP_Error.
    pub(crate) fn strip_invalid_text_for_column(
        &mut self,
        ctx: &mut Ctx,
        table: &[u8],
        column: &[u8],
        value: Value,
    ) -> Result<Result<Value, &'static str>, String> {
        if !matches!(value, Value::String(_)) {
            return Ok(Ok(value));
        }
        let charset = self.get_col_charset(ctx, table, column)?;
        match &charset {
            Charset::False => return Ok(Ok(value)),
            Charset::Name(n) if n.is_empty() || n == b"0" => return Ok(Ok(value)),
            Charset::Error => return Ok(Err("wpdb_get_table_charset_failure")),
            _ => {}
        }
        let length = self.get_col_length(ctx, table, column)?;
        let field = Field {
            name: Key::from_bytes(column.to_vec()),
            value,
            format: text("%s"),
            charset,
            length,
            ascii_flag: None,
        };
        match self.strip_invalid_text(ctx, vec![field])? {
            Ok(fields) => Ok(Ok(fields[0].value.clone())),
            Err(()) => Ok(Err("wpdb_strip_invalid_text_failure")),
        }
    }

    /// process_fields( $table, $data, $format ): None is `false`.
    fn process_fields(
        &mut self,
        ctx: &mut Ctx,
        table: &[u8],
        data: &PhpArray,
        format: &Value,
    ) -> Result<Option<Vec<Field>>, String> {
        // process_field_formats()
        let formats: Vec<Value> = match format {
            Value::Array(a) => a.iter().map(|(_, v)| v.clone()).collect(),
            Value::Null => Vec::new(),
            other => vec![other.clone()],
        };
        let mut remaining = formats.clone();
        let mut fields: Vec<Field> = Vec::new();
        for (name, value) in data.iter() {
            let mut field_format = text("%s");
            if format.to_bool() {
                field_format = if remaining.is_empty() {
                    Value::Null
                } else {
                    remaining.remove(0)
                };
                if !field_format.to_bool() {
                    field_format = formats.first().cloned().unwrap_or(Value::Bool(false));
                }
            } else {
                let key_text = match name {
                    Key::Int(n) => n.to_string(),
                    Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                };
                if let Some((_, f)) = self.field_types.iter().find(|(n, _)| *n == key_text) {
                    field_format = text(f);
                }
            }
            fields.push(Field {
                name: name.clone(),
                value: value.clone(),
                format: field_format,
                charset: Charset::False,
                length: ColLength::False,
                ascii_flag: None,
            });
        }
        let column_name = |k: &Key| match k {
            Key::Int(n) => n.to_string().into_bytes(),
            Key::String(s) => s.clone(),
        };
        // process_field_charsets()
        for field in fields.iter_mut() {
            if field.format == text("%d") || field.format == text("%f") {
                field.charset = Charset::False;
            } else {
                field.charset = self.get_col_charset(ctx, table, &column_name(&field.name))?;
                if field.charset == Charset::Error {
                    return Ok(None);
                }
            }
        }
        // process_field_lengths()
        for field in fields.iter_mut() {
            if field.format == text("%d") || field.format == text("%f") {
                field.length = ColLength::False;
            } else {
                field.length = self.get_col_length(ctx, table, &column_name(&field.name))?;
                if field.length == ColLength::Error {
                    return Ok(None);
                }
            }
        }
        let originals: Vec<Value> = fields.iter().map(|f| f.value.clone()).collect();
        let converted = match self.strip_invalid_text(ctx, fields.clone())? {
            Ok(converted) => converted,
            Err(()) => {
                // A WP_Error !== $data: every field is reported.
                let names: Vec<Vec<u8>> = fields.iter().map(|f| column_name(&f.name)).collect();
                self.set_field_error(&names);
                return Ok(None);
            }
        };
        let problems: Vec<Vec<u8>> = converted
            .iter()
            .zip(&originals)
            .filter(|(c, o)| !php_identical(&c.value, o))
            .map(|(c, _)| column_name(&c.name))
            .collect();
        if !problems.is_empty() {
            self.set_field_error(&problems);
            return Ok(None);
        }
        Ok(Some(converted))
    }

    fn set_field_error(&mut self, problems: &[Vec<u8>]) {
        self.last_error = if problems.len() == 1 {
            [
                b"WordPress database error: Processing the value for the following field failed: "
                    .as_slice(),
                &problems[0],
                b". The supplied value may be too long or contains invalid data.",
            ]
            .concat()
        } else {
            [
                b"WordPress database error: Processing the values for the following fields failed: ".as_slice(),
                &problems.join(&b", "[..]),
                b". The supplied values may be too long or contain invalid data.",
            ]
            .concat()
        };
    }

    fn insert_replace(
        &mut self,
        ctx: &mut Ctx,
        table: &[u8],
        data: &Value,
        format: &Value,
        kind: &str,
    ) -> Result<Value, String> {
        self.insert_id = 0;
        let Value::Array(data) = data else {
            return Err("insert of non-array data".into());
        };
        let Some(fields) = self.process_fields(ctx, table, data, format)? else {
            return Ok(Value::Bool(false));
        };
        let mut formats: Vec<Vec<u8>> = Vec::new();
        let mut values: Vec<Value> = Vec::new();
        let table_esc = escape_ident_bytes(table);
        for field in &fields {
            if field.value == Value::Null {
                formats.push(b"NULL".to_vec());
                continue;
            }
            formats.push(sanitize_wpdb_format(&field.format.to_string_bytes()).to_vec());
            values.push(field.value.clone());
        }
        let names: Vec<Vec<u8>> = fields
            .iter()
            .map(|f| match &f.name {
                Key::Int(n) => n.to_string().into_bytes(),
                Key::String(s) => escape_ident_bytes(s),
            })
            .collect();
        let sql = [
            kind.as_bytes(),
            b" INTO `",
            &table_esc,
            b"` (`",
            &names.join(&b"`, `"[..]),
            b"`) VALUES (",
            &formats.join(&b", "[..]),
            b")",
        ]
        .concat();
        self.check_current_query = false;
        let prepared = self.prepare(&sql, &[array_value(values)])?;
        self.query(ctx, prepared)
    }

    /// insert( $table, $data, $format )
    pub(crate) fn insert(
        &mut self,
        ctx: &mut Ctx,
        table: &[u8],
        data: &Value,
        format: &Value,
    ) -> Result<Value, String> {
        self.insert_replace(ctx, table, data, format, "INSERT")
    }

    /// replace( $table, $data, $format )
    pub(crate) fn replace(
        &mut self,
        ctx: &mut Ctx,
        table: &[u8],
        data: &Value,
        format: &Value,
    ) -> Result<Value, String> {
        self.insert_replace(ctx, table, data, format, "REPLACE")
    }

    /// update( $table, $data, $where, $format, $where_format )
    pub(crate) fn update(
        &mut self,
        ctx: &mut Ctx,
        table: &[u8],
        data: &Value,
        r#where: &Value,
        format: &Value,
        where_format: &Value,
    ) -> Result<Value, String> {
        let (Value::Array(data), Value::Array(r#where)) = (data, r#where) else {
            return Ok(Value::Bool(false));
        };
        let Some(data) = self.process_fields(ctx, table, data, format)? else {
            return Ok(Value::Bool(false));
        };
        let Some(r#where) = self.process_fields(ctx, table, r#where, where_format)? else {
            return Ok(Value::Bool(false));
        };
        let table_esc = escape_ident_bytes(table);
        let mut set_parts: Vec<Vec<u8>> = Vec::new();
        let mut conditions: Vec<Vec<u8>> = Vec::new();
        let mut values: Vec<Value> = Vec::new();
        let name = |f: &Field| match &f.name {
            Key::Int(n) => n.to_string().into_bytes(),
            Key::String(s) => escape_ident_bytes(s),
        };
        for field in &data {
            if field.value == Value::Null {
                set_parts.push([b"`".as_slice(), &name(field), b"` = NULL"].concat());
                continue;
            }
            set_parts.push(
                [
                    b"`".as_slice(),
                    &name(field),
                    b"` = ",
                    sanitize_wpdb_format(&field.format.to_string_bytes()),
                ]
                .concat(),
            );
            values.push(field.value.clone());
        }
        for field in &r#where {
            if field.value == Value::Null {
                conditions.push([b"`".as_slice(), &name(field), b"` IS NULL"].concat());
                continue;
            }
            conditions.push(
                [
                    b"`".as_slice(),
                    &name(field),
                    b"` = ",
                    sanitize_wpdb_format(&field.format.to_string_bytes()),
                ]
                .concat(),
            );
            values.push(field.value.clone());
        }
        let sql = [
            b"UPDATE `".as_slice(),
            &table_esc,
            b"` SET ",
            &set_parts.join(&b", "[..]),
            b" WHERE ",
            &conditions.join(&b" AND "[..]),
        ]
        .concat();
        self.check_current_query = false;
        let prepared = self.prepare(&sql, &[array_value(values)])?;
        self.query(ctx, prepared)
    }

    /// delete( $table, $where, $where_format )
    pub(crate) fn delete(
        &mut self,
        ctx: &mut Ctx,
        table: &[u8],
        r#where: &Value,
        where_format: &Value,
    ) -> Result<Value, String> {
        let Value::Array(r#where) = r#where else {
            return Ok(Value::Bool(false));
        };
        let Some(r#where) = self.process_fields(ctx, table, r#where, where_format)? else {
            return Ok(Value::Bool(false));
        };
        let table_esc = escape_ident_bytes(table);
        let mut conditions: Vec<Vec<u8>> = Vec::new();
        let mut values: Vec<Value> = Vec::new();
        for field in &r#where {
            let name = match &field.name {
                Key::Int(n) => n.to_string().into_bytes(),
                Key::String(s) => escape_ident_bytes(s),
            };
            if field.value == Value::Null {
                conditions.push([b"`".as_slice(), &name, b"` IS NULL"].concat());
                continue;
            }
            conditions.push(
                [
                    b"`".as_slice(),
                    &name,
                    b"` = ",
                    sanitize_wpdb_format(&field.format.to_string_bytes()),
                ]
                .concat(),
            );
            values.push(field.value.clone());
        }
        let sql = [
            b"DELETE FROM `".as_slice(),
            &table_esc,
            b"` WHERE ",
            &conditions.join(&b" AND "[..]),
        ]
        .concat();
        self.check_current_query = false;
        let prepared = self.prepare(&sql, &[array_value(values)])?;
        self.query(ctx, prepared)
    }
}

fn escape_ident_bytes(ident: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ident.len());
    for &b in ident {
        if b == b'`' {
            out.push(b'`');
        }
        out.push(b);
    }
    out
}

fn sanitize_wpdb_format(fmt: &[u8]) -> &'static [u8] {
    match fmt {
        b"%d" => b"%d",
        b"%f" => b"%f",
        _ => b"%s",
    }
}

/// `$data !== $converted_data` per field: PHP identity of the two values.
fn php_identical(a: &Value, b: &Value) -> bool {
    a == b
}

fn array_value(values: Vec<Value>) -> Value {
    let mut array = PhpArray::new();
    for (i, v) in values.into_iter().enumerate() {
        array.insert(Key::Int(i as i64), v);
    }
    Value::Array(array)
}

fn object(row: PhpArray) -> Value {
    Value::Object {
        class: "stdClass".into(),
        properties: row,
    }
}

fn values_list(row: &PhpArray) -> PhpArray {
    let mut out = PhpArray::new();
    for (i, (_, v)) in row.iter().enumerate() {
        out.insert(Key::Int(i as i64), v.clone());
    }
    out
}
