//! `wp-includes/class-wp-network-query.php`: `WP_Network_Query`.

use crate::{QueryContext, QueryError, key, text};
use wprs_hooks::{apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value};

fn get<'a>(arr: &'a PhpArray, name: &str) -> Option<&'a Value> {
    arr.get(&key(name))
}

fn str_val(v: Option<&Value>) -> String {
    v.map(|x| String::from_utf8_lossy(&x.to_string_bytes()).into_owned())
        .unwrap_or_default()
}

fn absint(v: Option<&Value>) -> i64 {
    v.map(|x| x.to_int().saturating_abs()).unwrap_or(0)
}

fn parse_id_list(v: &Value) -> Vec<i64> {
    let mut out = Vec::new();
    match v {
        Value::Array(arr) => {
            for (_, item) in arr.iter() {
                let n = item.to_int().saturating_abs();
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
        other => {
            let s = String::from_utf8_lossy(&other.to_string_bytes()).into_owned();
            for part in s.split(|c: char| c == ',' || c.is_ascii_whitespace()) {
                if part.is_empty() {
                    continue;
                }
                let n = Value::String(part.as_bytes().to_vec())
                    .to_int()
                    .saturating_abs();
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
    }
    out
}

fn esc_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn esc_sql_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\0' => out.push_str("\\0"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

/// `WP_Network_Query`.
#[derive(Debug, Clone)]
pub struct NetworkQuery {
    pub request: String,
    pub query_vars: PhpArray,
    pub query_var_defaults: PhpArray,
    pub networks: Value,
    pub found_networks: i64,
    pub max_num_pages: i64,
}

impl NetworkQuery {
    /// `WP_Network_Query::__construct( $query = '' )`.
    pub fn new<C: QueryContext>(ctx: &mut C, query: Option<&Value>) -> Result<Self, QueryError> {
        let mut defaults = PhpArray::new();
        for (k, v) in [
            ("network__in", text(b"")),
            ("network__not_in", text(b"")),
            ("count", Value::Bool(false)),
            ("fields", text(b"")),
            ("number", text(b"")),
            ("offset", text(b"")),
            ("no_found_rows", Value::Bool(true)),
            ("orderby", text(b"id")),
            ("order", text(b"ASC")),
            ("domain", text(b"")),
            ("domain__in", text(b"")),
            ("domain__not_in", text(b"")),
            ("path", text(b"")),
            ("path__in", text(b"")),
            ("path__not_in", text(b"")),
            ("search", text(b"")),
            ("update_network_cache", Value::Bool(true)),
        ] {
            defaults.insert(key(k), v);
        }
        let mut q = Self {
            request: String::new(),
            query_vars: PhpArray::new(),
            query_var_defaults: defaults,
            networks: Value::Null,
            found_networks: 0,
            max_num_pages: 0,
        };
        if let Some(arg) = query
            && arg.to_bool()
        {
            q.query(ctx, arg)?;
        }
        Ok(q)
    }

    /// `WP_Network_Query::parse_query( $query = '' )`.
    pub fn parse_query<C: QueryContext>(&mut self, ctx: &mut C, query: Option<&Value>) {
        let base = match query {
            Some(v) if v.to_bool() => wp_parse_args(v),
            _ => self.query_vars.clone(),
        };
        let mut merged = self.query_var_defaults.clone();
        for (k, v) in base.iter() {
            merged.insert(k.clone(), v.clone());
        }
        self.query_vars = merged;
        do_action(ctx, "parse_network_query", &[Value::Null]);
    }

    /// `WP_Network_Query::query( $query )`.
    pub fn query<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        query: &Value,
    ) -> Result<Value, QueryError> {
        self.query_vars = wp_parse_args(query);
        self.get_networks(ctx)
    }

    /// `WP_Network_Query::get_networks()`.
    pub fn get_networks<C: QueryContext>(&mut self, ctx: &mut C) -> Result<Value, QueryError> {
        self.parse_query(ctx, None);
        do_action(ctx, "pre_get_networks", &[Value::Null]);

        let pre = apply_filters(ctx, "networks_pre_query", Value::Null, &[Value::Null]);
        if !matches!(pre, Value::Null) {
            let count = get(&self.query_vars, "count").is_some_and(Value::to_bool);
            if matches!(pre, Value::Array(_)) && !count {
                self.networks = pre.clone();
            }
            return Ok(pre);
        }

        let is_count = get(&self.query_vars, "count").is_some_and(Value::to_bool);
        let result = self.get_network_ids(ctx)?;
        let non_empty = match &result {
            NetworkIdsResult::Count(n) => *n != 0,
            NetworkIdsResult::Ids(ids) => !ids.is_empty(),
        };
        if non_empty {
            self.set_found_networks(ctx)?;
        }
        let number = absint(get(&self.query_vars, "number"));
        if self.found_networks > 0 && number > 0 {
            self.max_num_pages = (self.found_networks + number - 1) / number;
        }
        if is_count {
            let n = match result {
                NetworkIdsResult::Count(c) => c,
                NetworkIdsResult::Ids(ids) => ids.len() as i64,
            };
            return Ok(Value::Int(n));
        }

        let ids = match result {
            NetworkIdsResult::Ids(ids) => ids,
            NetworkIdsResult::Count(_) => Vec::new(),
        };

        if str_val(get(&self.query_vars, "fields")) == "ids" {
            let mut out = PhpArray::new();
            for (i, id) in ids.into_iter().enumerate() {
                out.insert(Key::Int(i as i64), Value::Int(id));
            }
            self.networks = Value::Array(out.clone());
            return Ok(Value::Array(out));
        }

        let site_table = format!("{}site", ctx.base_prefix());
        let mut networks = PhpArray::new();
        let mut idx = 0i64;
        for id in ids {
            let rows = ctx.query_rows(&format!(
                "SELECT id, domain, path FROM {site_table} WHERE id = {id} LIMIT 1"
            ))?;
            if let Some(row) = rows.first() {
                let mut obj = PhpArray::new();
                let mut id_val = id;
                let mut domain = Vec::new();
                let mut path = Vec::new();
                for (col, val) in row {
                    match col.as_str() {
                        "id" => {
                            id_val = val
                                .as_ref()
                                .map(|b| Value::String(b.clone()).to_int())
                                .unwrap_or(id);
                        }
                        "domain" => domain = val.clone().unwrap_or_default(),
                        "path" => path = val.clone().unwrap_or_default(),
                        _ => {}
                    }
                }
                obj.insert(key("id"), Value::Int(id_val));
                obj.insert(key("domain"), Value::String(domain));
                obj.insert(key("path"), Value::String(path));
                networks.insert(Key::Int(idx), Value::Array(obj));
                idx += 1;
            }
        }

        let filtered = apply_filters(ctx, "the_networks", Value::Array(networks), &[Value::Null]);
        self.networks = filtered.clone();
        Ok(filtered)
    }

    /// `WP_Network_Query::get_network_ids()`.
    pub fn get_network_ids<C: QueryContext>(
        &mut self,
        ctx: &mut C,
    ) -> Result<NetworkIdsResult, QueryError> {
        let site_table = format!("{}site", ctx.base_prefix());
        let order = Self::parse_order(get(&self.query_vars, "order"));
        let orderby_val = get(&self.query_vars, "orderby").cloned();
        let orderby = match &orderby_val {
            Some(Value::String(s)) if s == b"none" => String::new(),
            Some(Value::Array(a)) if a.is_empty() => String::new(),
            Some(Value::Bool(false)) => String::new(),
            Some(v) if v.to_bool() => {
                let mut orderby_array: Vec<String> = Vec::new();
                match v {
                    Value::Array(arr) => {
                        for (k, val) in arr.iter() {
                            if !val.to_bool() {
                                continue;
                            }
                            let (ob, ord) = match k {
                                Key::Int(_) => (str_val(Some(val)), order.clone()),
                                Key::String(ks) => (
                                    String::from_utf8_lossy(ks).into_owned(),
                                    Self::parse_order(Some(val)),
                                ),
                            };
                            if let Some(parsed) = self.parse_orderby(&site_table, &ob) {
                                if ob == "network__in" {
                                    orderby_array.push(parsed);
                                } else {
                                    orderby_array.push(format!("{parsed} {ord}"));
                                }
                            }
                        }
                    }
                    other => {
                        let s = str_val(Some(other));
                        for part in s.split(|c: char| c == ',' || c.is_ascii_whitespace()) {
                            if part.is_empty() {
                                continue;
                            }
                            if let Some(parsed) = self.parse_orderby(&site_table, part) {
                                if part == "network__in" {
                                    orderby_array.push(parsed);
                                } else {
                                    orderby_array.push(format!("{parsed} {order}"));
                                }
                            }
                        }
                    }
                }
                orderby_array.join(", ")
            }
            _ => format!("{site_table}.id {order}"),
        };

        let number = absint(get(&self.query_vars, "number"));
        let offset = absint(get(&self.query_vars, "offset"));
        let limits = if number > 0 {
            if offset > 0 {
                format!("LIMIT {offset},{number}")
            } else {
                format!("LIMIT {number}")
            }
        } else {
            String::new()
        };

        let is_count = get(&self.query_vars, "count").is_some_and(Value::to_bool);
        let fields = if is_count {
            "COUNT(*)".to_string()
        } else {
            format!("{site_table}.id")
        };

        let mut where_parts: Vec<String> = Vec::new();

        if let Some(v) = get(&self.query_vars, "network__in")
            && v.to_bool()
        {
            let ids: Vec<String> = parse_id_list(v)
                .into_iter()
                .map(|n| n.to_string())
                .collect();
            where_parts.push(format!("{site_table}.id IN ( {} )", ids.join(",")));
        }

        if let Some(v) = get(&self.query_vars, "network__not_in")
            && v.to_bool()
        {
            let ids: Vec<String> = parse_id_list(v)
                .into_iter()
                .map(|n| n.to_string())
                .collect();
            where_parts.push(format!("{site_table}.id NOT IN ( {} )", ids.join(",")));
        }

        if let Some(v) = get(&self.query_vars, "domain")
            && v.to_bool()
        {
            let d = str_val(Some(v));
            where_parts.push(format!("{site_table}.domain = '{}'", esc_sql_str(&d)));
        }

        if let Some(Value::Array(arr)) = get(&self.query_vars, "domain__in") {
            let escaped: Vec<String> = arr
                .iter()
                .map(|(_, v)| esc_sql_str(&str_val(Some(v))))
                .collect();
            where_parts.push(format!(
                "{site_table}.domain IN ( '{}' )",
                escaped.join("', '")
            ));
        }

        if let Some(Value::Array(arr)) = get(&self.query_vars, "domain__not_in") {
            let escaped: Vec<String> = arr
                .iter()
                .map(|(_, v)| esc_sql_str(&str_val(Some(v))))
                .collect();
            where_parts.push(format!(
                "{site_table}.domain NOT IN ( '{}' )",
                escaped.join("', '")
            ));
        }

        if let Some(v) = get(&self.query_vars, "path")
            && v.to_bool()
        {
            let p = str_val(Some(v));
            where_parts.push(format!("{site_table}.path = '{}'", esc_sql_str(&p)));
        }

        if let Some(Value::Array(arr)) = get(&self.query_vars, "path__in") {
            let escaped: Vec<String> = arr
                .iter()
                .map(|(_, v)| esc_sql_str(&str_val(Some(v))))
                .collect();
            where_parts.push(format!(
                "{site_table}.path IN ( '{}' )",
                escaped.join("', '")
            ));
        }

        if let Some(Value::Array(arr)) = get(&self.query_vars, "path__not_in") {
            let escaped: Vec<String> = arr
                .iter()
                .map(|(_, v)| esc_sql_str(&str_val(Some(v))))
                .collect();
            where_parts.push(format!(
                "{site_table}.path NOT IN ( '{}' )",
                escaped.join("', '")
            ));
        }

        let search = str_val(get(&self.query_vars, "search"));
        if !search.is_empty() {
            where_parts.push(Self::get_search_sql(
                &search,
                &[format!("{site_table}.domain"), format!("{site_table}.path")],
            ));
        }

        let join = String::new();
        let where_ = where_parts.join(" AND ");
        let groupby = String::new();

        let mut clauses_arr = PhpArray::new();
        clauses_arr.insert(key("fields"), text(fields.as_bytes()));
        clauses_arr.insert(key("join"), text(join.as_bytes()));
        clauses_arr.insert(key("where"), text(where_.as_bytes()));
        clauses_arr.insert(key("orderby"), text(orderby.as_bytes()));
        clauses_arr.insert(key("limits"), text(limits.as_bytes()));
        clauses_arr.insert(key("groupby"), text(groupby.as_bytes()));

        let filtered = apply_filters(
            ctx,
            "networks_clauses",
            Value::Array(clauses_arr),
            &[Value::Null],
        );
        let (fields, join, where_, orderby, limits, groupby) = match filtered {
            Value::Array(a) => (
                str_val(a.get(&key("fields"))),
                str_val(a.get(&key("join"))),
                str_val(a.get(&key("where"))),
                str_val(a.get(&key("orderby"))),
                str_val(a.get(&key("limits"))),
                str_val(a.get(&key("groupby"))),
            ),
            _ => (fields, join, where_, orderby, limits, groupby),
        };

        let where_sql = if where_.is_empty() {
            String::new()
        } else {
            format!("WHERE {where_}")
        };
        let groupby_sql = if groupby.is_empty() {
            String::new()
        } else {
            format!("GROUP BY {groupby}")
        };
        let orderby_sql = if orderby.is_empty() {
            String::new()
        } else {
            format!("ORDER BY {orderby}")
        };
        let no_found_rows = get(&self.query_vars, "no_found_rows").is_some_and(Value::to_bool);
        let found_rows = if !no_found_rows {
            "SQL_CALC_FOUND_ROWS"
        } else {
            ""
        };
        let select_sql = format!("SELECT {found_rows} {fields}");
        let from_sql = format!("FROM {site_table} {join}");

        self.request = format!(
            "{select_sql}\n\t\t\t {from_sql}\n\t\t\t {where_sql}\n\t\t\t {groupby_sql}\n\t\t\t {orderby_sql}\n\t\t\t {limits}"
        );

        if is_count {
            let col = ctx.query_column(&self.request)?;
            let count = col
                .first()
                .map(|b| Value::String(b.clone()).to_int())
                .unwrap_or(0);
            return Ok(NetworkIdsResult::Count(count));
        }

        let col = ctx.query_column(&self.request)?;
        let ids: Vec<i64> = col.into_iter().map(|b| Value::String(b).to_int()).collect();
        Ok(NetworkIdsResult::Ids(ids))
    }

    /// `WP_Network_Query::set_found_networks()`.
    pub fn set_found_networks<C: QueryContext>(&mut self, ctx: &mut C) -> Result<(), QueryError> {
        let number = absint(get(&self.query_vars, "number"));
        let no_found_rows = get(&self.query_vars, "no_found_rows").is_some_and(Value::to_bool);
        if number > 0 && !no_found_rows {
            let sql_val = apply_filters(
                ctx,
                "found_networks_query",
                text(b"SELECT FOUND_ROWS()"),
                &[Value::Null],
            );
            let sql = str_val(Some(&sql_val));
            let col = ctx.query_column(&sql)?;
            self.found_networks = col
                .first()
                .map(|b| Value::String(b.clone()).to_int())
                .unwrap_or(0);
        }
        Ok(())
    }

    /// `WP_Network_Query::get_search_sql( $search, $columns )`.
    pub fn get_search_sql(search: &str, columns: &[String]) -> String {
        let like = format!("%{}%", esc_like(search));
        let quoted = format!("'{}'", esc_sql_str(&like));
        let searches: Vec<String> = columns
            .iter()
            .map(|col| format!("{col} LIKE {quoted}"))
            .collect();
        format!("({})", searches.join(" OR "))
    }

    /// `WP_Network_Query::parse_orderby( $orderby )`.
    pub fn parse_orderby(&self, site_table: &str, orderby: &str) -> Option<String> {
        if orderby == "network__in" {
            let ids: Vec<String> = get(&self.query_vars, "network__in")
                .map(parse_id_list)
                .unwrap_or_default()
                .into_iter()
                .map(|n| n.to_string())
                .collect();
            Some(format!("FIELD( {site_table}.id, {} )", ids.join(",")))
        } else if orderby == "domain_length" || orderby == "path_length" {
            let field = &orderby[..orderby.len() - 7];
            Some(format!("CHAR_LENGTH({site_table}.{field})"))
        } else if matches!(orderby, "id" | "domain" | "path") {
            Some(format!("{site_table}.{orderby}"))
        } else {
            None
        }
    }

    /// `WP_Network_Query::parse_order( $order )`.
    pub fn parse_order(order: Option<&Value>) -> String {
        let Some(Value::String(bytes)) = order else {
            return "ASC".to_string();
        };
        if bytes.is_empty() {
            return "ASC".to_string();
        }
        if bytes.eq_ignore_ascii_case(b"ASC") {
            "ASC".to_string()
        } else {
            "DESC".to_string()
        }
    }
}

pub enum NetworkIdsResult {
    Count(i64),
    Ids(Vec<i64>),
}

fn wp_parse_args(v: &Value) -> PhpArray {
    match v {
        Value::Array(a) => a.clone(),
        Value::String(s) if !s.is_empty() => {
            let mut out = PhpArray::new();
            for pair in s.split(|&b| b == b'&') {
                if pair.is_empty() {
                    continue;
                }
                let (k, val) = match pair.iter().position(|&b| b == b'=') {
                    Some(i) => (&pair[..i], &pair[i + 1..]),
                    None => (pair, &b""[..]),
                };
                out.insert(Key::from_bytes(k.to_vec()), Value::String(val.to_vec()));
            }
            out
        }
        _ => PhpArray::new(),
    }
}
