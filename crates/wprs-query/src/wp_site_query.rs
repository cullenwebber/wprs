//! `wp-includes/class-wp-site-query.php`: `WP_Site_Query`.

use crate::{
    QueryContext, QueryError,
    date_query::DateQuery,
    key,
    meta_query::{MetaQuery, Sql as MetaSql},
    text,
    wp_site::WpSite,
};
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

fn is_numeric_val(v: Option<&Value>) -> bool {
    let Some(val) = v else { return false };
    match val {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(_) => val.numeric_value().is_some(),
        _ => false,
    }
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

fn strip_leading_and(s: &str) -> String {
    let trimmed = s.trim_start();
    if let Some(rest) = trimmed.strip_prefix("AND")
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return rest.trim_start().to_string();
    }
    s.to_string()
}

/// `WP_Site_Query`.
pub struct SiteQuery {
    pub request: String,
    pub query_vars: PhpArray,
    pub query_var_defaults: PhpArray,
    pub meta_query: Option<MetaQuery>,
    pub meta_query_clauses: Option<MetaSql>,
    pub date_query: Option<DateQuery>,
    pub sites: Value,
    pub found_sites: i64,
    pub max_num_pages: i64,
}

impl SiteQuery {
    /// `WP_Site_Query::__construct( $query = '' )`.
    pub fn new<C: QueryContext>(ctx: &mut C, query: Option<&Value>) -> Result<Self, QueryError> {
        let mut defaults = PhpArray::new();
        for (k, v) in [
            ("fields", text(b"")),
            ("ID", text(b"")),
            ("site__in", text(b"")),
            ("site__not_in", text(b"")),
            ("number", Value::Int(100)),
            ("offset", text(b"")),
            ("no_found_rows", Value::Bool(true)),
            ("orderby", text(b"id")),
            ("order", text(b"ASC")),
            ("network_id", Value::Int(0)),
            ("network__in", text(b"")),
            ("network__not_in", text(b"")),
            ("domain", text(b"")),
            ("domain__in", text(b"")),
            ("domain__not_in", text(b"")),
            ("path", text(b"")),
            ("path__in", text(b"")),
            ("path__not_in", text(b"")),
            ("public", Value::Null),
            ("archived", Value::Null),
            ("mature", Value::Null),
            ("spam", Value::Null),
            ("deleted", Value::Null),
            ("lang_id", Value::Null),
            ("lang__in", text(b"")),
            ("lang__not_in", text(b"")),
            ("search", text(b"")),
            ("search_columns", Value::Array(PhpArray::new())),
            ("count", Value::Bool(false)),
            ("date_query", Value::Null),
            ("update_site_cache", Value::Bool(true)),
            ("update_site_meta_cache", Value::Bool(true)),
            ("meta_query", text(b"")),
            ("meta_key", text(b"")),
            ("meta_value", text(b"")),
            ("meta_type", text(b"")),
            ("meta_compare", text(b"")),
        ] {
            defaults.insert(key(k), v);
        }
        let mut q = Self {
            request: String::new(),
            query_vars: PhpArray::new(),
            query_var_defaults: defaults,
            meta_query: None,
            meta_query_clauses: None,
            date_query: None,
            sites: Value::Null,
            found_sites: 0,
            max_num_pages: 0,
        };
        if let Some(arg) = query
            && arg.to_bool()
        {
            q.query(ctx, arg)?;
        }
        Ok(q)
    }

    /// `WP_Site_Query::parse_query( $query = '' )`.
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
        do_action(ctx, "parse_site_query", &[Value::Null]);
    }

    /// `WP_Site_Query::query( $query )`.
    pub fn query<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        query: &Value,
    ) -> Result<Value, QueryError> {
        self.query_vars = wp_parse_args(query);
        self.get_sites(ctx)
    }

    /// `WP_Site_Query::get_sites()`.
    pub fn get_sites<C: QueryContext>(&mut self, ctx: &mut C) -> Result<Value, QueryError> {
        self.parse_query(ctx, None);

        let _ = MetaQuery::parse_query_vars(&self.query_vars)?;
        do_action(ctx, "pre_get_sites", &[Value::Null]);

        // Reparse query vars.
        let mut mq = MetaQuery::parse_query_vars(&self.query_vars)?;
        let blogs_table = format!("{}blogs", ctx.base_prefix());
        if !mq.queries.is_empty() {
            let clauses = mq.get_sql(ctx, "blog", &blogs_table, "blog_id")?;
            self.meta_query_clauses = Some(clauses);
        } else {
            self.meta_query_clauses = None;
        }
        self.meta_query = Some(mq);

        let pre = apply_filters(ctx, "sites_pre_query", Value::Null, &[Value::Null]);
        if !matches!(pre, Value::Null) {
            let count = get(&self.query_vars, "count").is_some_and(Value::to_bool);
            if matches!(pre, Value::Array(_)) && !count {
                self.sites = pre.clone();
            }
            return Ok(pre);
        }

        let is_count = get(&self.query_vars, "count").is_some_and(Value::to_bool);
        let result = self.get_site_ids(ctx)?;
        let non_empty = match &result {
            SiteIdsResult::Count(n) => *n != 0,
            SiteIdsResult::Ids(ids) => !ids.is_empty(),
        };
        if non_empty {
            self.set_found_sites(ctx)?;
        }
        let number = absint(get(&self.query_vars, "number"));
        if self.found_sites > 0 && number > 0 {
            self.max_num_pages = (self.found_sites + number - 1) / number;
        }
        if is_count {
            let n = match result {
                SiteIdsResult::Count(c) => c,
                SiteIdsResult::Ids(ids) => ids.len() as i64,
            };
            return Ok(Value::Int(n));
        }

        let ids = match result {
            SiteIdsResult::Ids(ids) => ids,
            SiteIdsResult::Count(_) => Vec::new(),
        };

        if str_val(get(&self.query_vars, "fields")) == "ids" {
            let mut out = PhpArray::new();
            for (i, id) in ids.into_iter().enumerate() {
                out.insert(Key::Int(i as i64), Value::Int(id));
            }
            self.sites = Value::Array(out.clone());
            return Ok(Value::Array(out));
        }

        let mut sites = PhpArray::new();
        let mut idx = 0i64;
        for id in ids {
            if let Some(site) = WpSite::get_instance(ctx, id)? {
                sites.insert(Key::Int(idx), Value::Array(site.to_array()));
                idx += 1;
            }
        }

        let filtered = apply_filters(ctx, "the_sites", Value::Array(sites), &[Value::Null]);
        self.sites = filtered.clone();
        Ok(filtered)
    }

    /// `WP_Site_Query::get_site_ids()`.
    pub fn get_site_ids<C: QueryContext>(
        &mut self,
        ctx: &mut C,
    ) -> Result<SiteIdsResult, QueryError> {
        let blogs_table = format!("{}blogs", ctx.base_prefix());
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
                            if let Some(parsed) = self.parse_orderby(&blogs_table, &ob) {
                                if ob == "site__in" || ob == "network__in" {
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
                            if let Some(parsed) = self.parse_orderby(&blogs_table, part) {
                                if part == "site__in" || part == "network__in" {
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
            _ => format!("{blogs_table}.blog_id {order}"),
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
            format!("{blogs_table}.blog_id")
        };

        let mut where_parts: Vec<String> = Vec::new();

        let site_id = absint(get(&self.query_vars, "ID"));
        if site_id > 0 {
            where_parts.push(format!("{blogs_table}.blog_id = {site_id}"));
        }

        if let Some(v) = get(&self.query_vars, "site__in")
            && v.to_bool()
        {
            let ids: Vec<String> = parse_id_list(v)
                .into_iter()
                .map(|n| n.to_string())
                .collect();
            where_parts.push(format!("{blogs_table}.blog_id IN ( {} )", ids.join(",")));
        }

        if let Some(v) = get(&self.query_vars, "site__not_in")
            && v.to_bool()
        {
            let ids: Vec<String> = parse_id_list(v)
                .into_iter()
                .map(|n| n.to_string())
                .collect();
            where_parts.push(format!(
                "{blogs_table}.blog_id NOT IN ( {} )",
                ids.join(",")
            ));
        }

        let network_id = absint(get(&self.query_vars, "network_id"));
        if network_id > 0 {
            where_parts.push(format!("site_id = {network_id}"));
        }

        if let Some(v) = get(&self.query_vars, "network__in")
            && v.to_bool()
        {
            let ids: Vec<String> = parse_id_list(v)
                .into_iter()
                .map(|n| n.to_string())
                .collect();
            where_parts.push(format!("site_id IN ( {} )", ids.join(",")));
        }

        if let Some(v) = get(&self.query_vars, "network__not_in")
            && v.to_bool()
        {
            let ids: Vec<String> = parse_id_list(v)
                .into_iter()
                .map(|n| n.to_string())
                .collect();
            where_parts.push(format!("site_id NOT IN ( {} )", ids.join(",")));
        }

        if let Some(v) = get(&self.query_vars, "domain")
            && v.to_bool()
        {
            let d = str_val(Some(v));
            where_parts.push(format!("domain = '{}'", esc_sql_str(&d)));
        }

        if let Some(Value::Array(arr)) = get(&self.query_vars, "domain__in") {
            let escaped: Vec<String> = arr
                .iter()
                .map(|(_, v)| esc_sql_str(&str_val(Some(v))))
                .collect();
            where_parts.push(format!("domain IN ( '{}' )", escaped.join("', '")));
        }

        if let Some(Value::Array(arr)) = get(&self.query_vars, "domain__not_in") {
            let escaped: Vec<String> = arr
                .iter()
                .map(|(_, v)| esc_sql_str(&str_val(Some(v))))
                .collect();
            where_parts.push(format!("domain NOT IN ( '{}' )", escaped.join("', '")));
        }

        if let Some(v) = get(&self.query_vars, "path")
            && v.to_bool()
        {
            let p = str_val(Some(v));
            where_parts.push(format!("path = '{}'", esc_sql_str(&p)));
        }

        if let Some(Value::Array(arr)) = get(&self.query_vars, "path__in") {
            let escaped: Vec<String> = arr
                .iter()
                .map(|(_, v)| esc_sql_str(&str_val(Some(v))))
                .collect();
            where_parts.push(format!("path IN ( '{}' )", escaped.join("', '")));
        }

        if let Some(Value::Array(arr)) = get(&self.query_vars, "path__not_in") {
            let escaped: Vec<String> = arr
                .iter()
                .map(|(_, v)| esc_sql_str(&str_val(Some(v))))
                .collect();
            where_parts.push(format!("path NOT IN ( '{}' )", escaped.join("', '")));
        }

        if is_numeric_val(get(&self.query_vars, "archived")) {
            let archived = absint(get(&self.query_vars, "archived"));
            where_parts.push(format!("archived = '{archived}' "));
        }
        if is_numeric_val(get(&self.query_vars, "mature")) {
            let mature = absint(get(&self.query_vars, "mature"));
            where_parts.push(format!("mature = {mature} "));
        }
        if is_numeric_val(get(&self.query_vars, "spam")) {
            let spam = absint(get(&self.query_vars, "spam"));
            where_parts.push(format!("spam = {spam} "));
        }
        if is_numeric_val(get(&self.query_vars, "deleted")) {
            let deleted = absint(get(&self.query_vars, "deleted"));
            where_parts.push(format!("deleted = {deleted} "));
        }
        if is_numeric_val(get(&self.query_vars, "public")) {
            let public = absint(get(&self.query_vars, "public"));
            where_parts.push(format!("public = {public} "));
        }
        if is_numeric_val(get(&self.query_vars, "lang_id")) {
            let lang_id = absint(get(&self.query_vars, "lang_id"));
            where_parts.push(format!("lang_id = {lang_id} "));
        }

        if let Some(v) = get(&self.query_vars, "lang__in")
            && v.to_bool()
        {
            let ids: Vec<String> = parse_id_list(v)
                .into_iter()
                .map(|n| n.to_string())
                .collect();
            where_parts.push(format!("lang_id IN ( {} )", ids.join(",")));
        }

        if let Some(v) = get(&self.query_vars, "lang__not_in")
            && v.to_bool()
        {
            let ids: Vec<String> = parse_id_list(v)
                .into_iter()
                .map(|n| n.to_string())
                .collect();
            where_parts.push(format!("lang_id NOT IN ( {} )", ids.join(",")));
        }

        let search = str_val(get(&self.query_vars, "search"));
        if !search.is_empty() {
            let mut cols: Vec<String> = Vec::new();
            if let Some(Value::Array(sc)) = get(&self.query_vars, "search_columns") {
                for (_, v) in sc.iter() {
                    let s = str_val(Some(v));
                    if matches!(s.as_str(), "domain" | "path") {
                        cols.push(s);
                    }
                }
            }
            if cols.is_empty() {
                cols = vec!["domain".to_string(), "path".to_string()];
            }
            let mut cols_arr = PhpArray::new();
            for (i, c) in cols.iter().enumerate() {
                cols_arr.insert(Key::Int(i as i64), text(c.as_bytes()));
            }
            let filtered_cols = apply_filters(
                ctx,
                "site_search_columns",
                Value::Array(cols_arr),
                &[text(search.as_bytes()), Value::Null],
            );
            let final_cols: Vec<String> = match filtered_cols {
                Value::Array(a) => a.iter().map(|(_, v)| str_val(Some(v))).collect(),
                _ => cols,
            };
            where_parts.push(Self::get_search_sql(&search, &final_cols));
        }

        if let Some(ref dq_val @ Value::Array(ref arr)) =
            get(&self.query_vars, "date_query").cloned()
            && !arr.is_empty()
        {
            let dq = DateQuery::new(ctx, dq_val, "registered")?;
            let sql = dq.get_sql(ctx)?;
            self.date_query = Some(dq);
            where_parts.push(strip_leading_and(&sql));
        }

        let mut join = String::new();
        let mut groupby = String::new();
        if let Some(mc) = &self.meta_query_clauses {
            join.push_str(&mc.join);
            where_parts.push(strip_leading_and(&mc.where_));
            if !is_count {
                groupby = format!("{blogs_table}.blog_id");
            }
        }

        let where_ = where_parts.join(" AND ");

        let mut clauses_arr = PhpArray::new();
        clauses_arr.insert(key("fields"), text(fields.as_bytes()));
        clauses_arr.insert(key("join"), text(join.as_bytes()));
        clauses_arr.insert(key("where"), text(where_.as_bytes()));
        clauses_arr.insert(key("orderby"), text(orderby.as_bytes()));
        clauses_arr.insert(key("limits"), text(limits.as_bytes()));
        clauses_arr.insert(key("groupby"), text(groupby.as_bytes()));

        let filtered = apply_filters(
            ctx,
            "sites_clauses",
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
        let from_sql = format!("FROM {blogs_table} {join}");

        self.request = format!(
            "{select_sql}\n\t\t\t {from_sql}\n\t\t\t {where_sql}\n\t\t\t {groupby_sql}\n\t\t\t {orderby_sql}\n\t\t\t {limits}"
        );

        if is_count {
            let col = ctx.query_column(&self.request)?;
            let count = col
                .first()
                .map(|b| Value::String(b.clone()).to_int())
                .unwrap_or(0);
            return Ok(SiteIdsResult::Count(count));
        }

        let col = ctx.query_column(&self.request)?;
        let ids: Vec<i64> = col.into_iter().map(|b| Value::String(b).to_int()).collect();
        Ok(SiteIdsResult::Ids(ids))
    }

    /// `WP_Site_Query::set_found_sites()`.
    pub fn set_found_sites<C: QueryContext>(&mut self, ctx: &mut C) -> Result<(), QueryError> {
        let number = absint(get(&self.query_vars, "number"));
        let no_found_rows = get(&self.query_vars, "no_found_rows").is_some_and(Value::to_bool);
        if number > 0 && !no_found_rows {
            let sql_val = apply_filters(
                ctx,
                "found_sites_query",
                text(b"SELECT FOUND_ROWS()"),
                &[Value::Null],
            );
            let sql = str_val(Some(&sql_val));
            let col = ctx.query_column(&sql)?;
            self.found_sites = col
                .first()
                .map(|b| Value::String(b.clone()).to_int())
                .unwrap_or(0);
        }
        Ok(())
    }

    /// `WP_Site_Query::get_search_sql( $search, $columns )`.
    pub fn get_search_sql(search: &str, columns: &[String]) -> String {
        let like = if search.contains('*') {
            let parts: Vec<String> = search.split('*').map(esc_like).collect();
            format!("%{}%", parts.join("%"))
        } else {
            format!("%{}%", esc_like(search))
        };
        let quoted = format!("'{}'", esc_sql_str(&like));
        let searches: Vec<String> = columns
            .iter()
            .map(|col| format!("{col} LIKE {quoted}"))
            .collect();
        format!("({})", searches.join(" OR "))
    }

    /// `WP_Site_Query::parse_orderby( $orderby )`.
    pub fn parse_orderby(&self, blogs_table: &str, orderby: &str) -> Option<String> {
        let parsed = match orderby {
            "site__in" => {
                let ids: Vec<String> = get(&self.query_vars, "site__in")
                    .map(parse_id_list)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|n| n.to_string())
                    .collect();
                Some(format!("FIELD( {blogs_table}.blog_id, {} )", ids.join(",")))
            }
            "network__in" => {
                let ids: Vec<String> = get(&self.query_vars, "network__in")
                    .map(parse_id_list)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|n| n.to_string())
                    .collect();
                Some(format!("FIELD( {blogs_table}.site_id, {} )", ids.join(",")))
            }
            "domain" | "last_updated" | "path" | "registered" | "deleted" | "spam" | "mature"
            | "archived" | "public" => Some(orderby.to_string()),
            "network_id" => Some("site_id".to_string()),
            "domain_length" => Some("CHAR_LENGTH(domain)".to_string()),
            "path_length" => Some("CHAR_LENGTH(path)".to_string()),
            "id" => Some(format!("{blogs_table}.blog_id")),
            _ => None,
        };
        if parsed.is_some() || self.meta_query_clauses.is_none() {
            return parsed;
        }
        let mq = self.meta_query.as_ref()?;
        let meta_clauses = mq.get_clauses();
        let (_, first_val) = meta_clauses.iter().next()?;
        let Value::Array(primary) = first_val else {
            return None;
        };
        let primary_key = str_val(primary.get(&key("key")));
        let eff = if !primary_key.is_empty() && primary_key == orderby {
            "meta_value"
        } else {
            orderby
        };
        match eff {
            "meta_value" => {
                let alias = str_val(primary.get(&key("alias")));
                let ty = str_val(primary.get(&key("type")));
                let cast = str_val(primary.get(&key("cast")));
                if !ty.is_empty() {
                    Some(format!("CAST({alias}.meta_value AS {cast})"))
                } else {
                    Some(format!("{alias}.meta_value"))
                }
            }
            "meta_value_num" => {
                let alias = str_val(primary.get(&key("alias")));
                Some(format!("{alias}.meta_value+0"))
            }
            other => {
                if let Some(Value::Array(clause)) = meta_clauses.get(&key(other)) {
                    let alias = str_val(clause.get(&key("alias")));
                    let cast = str_val(clause.get(&key("cast")));
                    Some(format!("CAST({alias}.meta_value AS {cast})"))
                } else {
                    None
                }
            }
        }
    }

    /// `WP_Site_Query::parse_order( $order )`.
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

pub enum SiteIdsResult {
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
