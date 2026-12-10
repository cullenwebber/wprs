//! Full `wp-includes/class-wp-term-query.php` (`WP_Term_Query`) implementation.

use std::collections::HashSet;
use wprs_formatting::{
    escaping::EscapeContext, query_arg::wp_parse_args, slug::sanitize_title_for_query,
};
use wprs_hooks::{apply_filters, apply_filters_ref_array, do_action, do_action_ref_array};
use wprs_model::taxonomy_api::{self as model, TaxonomyRegistry, sanitize_term_field};
use wprs_php::{Key, PhpArray, Value, functions_php::wp_parse_id_list};

use crate::{
    QueryContext, QueryError, absint,
    meta_query::MetaQuery,
    quote,
    taxonomy_functions::{
        _get_term_hierarchy, _pad_term_counts, _prime_term_caches, Output, get_term,
        get_term_children, get_terms as global_get_terms, hierarchy_to_map, sanitize_title_save,
        term_row_to_stdclass,
    },
};

fn put(arr: &mut PhpArray, key: &str, value: Value) {
    arr.insert(Key::from_bytes(key.as_bytes().to_vec()), value);
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn get<'a>(arr: &'a PhpArray, key: &str) -> Option<&'a Value> {
    arr.get_bytes(key.as_bytes())
}

fn php_empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::Array(a)) => a.iter().next().is_none(),
        Some(other) => !other.to_bool(),
    }
}

fn esc_like(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &b in bytes {
        if matches!(b, b'\\' | b'%' | b'_') {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

pub(crate) fn stripslashes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'0' => out.push(0),
                other => out.push(other),
            }
            i += 2;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn strip_leading_and(s: &str) -> String {
    let trimmed = s.trim_start();
    if let Some(rest) = trimmed.strip_prefix("AND") {
        rest.trim_start().to_string()
    } else {
        s.to_string()
    }
}

fn default_query_vars() -> PhpArray {
    let mut d = PhpArray::new();
    put(&mut d, "taxonomy", Value::Null);
    put(&mut d, "object_ids", Value::Null);
    put(&mut d, "orderby", text("name"));
    put(&mut d, "order", text("ASC"));
    put(&mut d, "hide_empty", Value::Bool(true));
    put(&mut d, "include", Value::Array(PhpArray::new()));
    put(&mut d, "exclude", Value::Array(PhpArray::new()));
    put(&mut d, "exclude_tree", Value::Array(PhpArray::new()));
    put(&mut d, "number", text(""));
    put(&mut d, "offset", text(""));
    put(&mut d, "fields", text("all"));
    put(&mut d, "name", text(""));
    put(&mut d, "slug", text(""));
    put(&mut d, "term_taxonomy_id", text(""));
    put(&mut d, "hierarchical", Value::Bool(true));
    put(&mut d, "search", text(""));
    put(&mut d, "name__like", text(""));
    put(&mut d, "description__like", text(""));
    put(&mut d, "pad_counts", Value::Bool(false));
    put(&mut d, "get", text(""));
    put(&mut d, "child_of", Value::Int(0));
    put(&mut d, "parent", text(""));
    put(&mut d, "childless", Value::Bool(false));
    put(&mut d, "cache_domain", text("core"));
    put(&mut d, "cache_results", Value::Bool(true));
    put(&mut d, "update_term_meta_cache", Value::Bool(true));
    put(&mut d, "meta_query", text(""));
    put(&mut d, "meta_key", text(""));
    put(&mut d, "meta_value", text(""));
    put(&mut d, "meta_type", text(""));
    put(&mut d, "meta_compare", text(""));
    d
}

/// `WP_Term_Query`.
#[derive(Debug, Clone)]
pub struct TermQuery {
    pub request: String,
    pub sql_clauses: PhpArray,
    pub meta_query: MetaQuery,
    /// `$this->meta_query` is `false` until `get_terms()` sets up the `WP_Meta_Query`.
    pub meta_query_ready: bool,
    pub meta_table: Option<String>,
    pub query_vars: PhpArray,
    pub query_var_defaults: PhpArray,
    pub terms: Value,
}

impl Default for TermQuery {
    fn default() -> Self {
        Self::new()
    }
}

impl TermQuery {
    /// `WP_Term_Query::__construct( $query = '' )` without immediate query execution.
    pub fn new() -> Self {
        let mut sql_clauses = PhpArray::new();
        put(&mut sql_clauses, "select", text(""));
        put(&mut sql_clauses, "from", text(""));
        put(&mut sql_clauses, "where", Value::Array(PhpArray::new()));
        put(&mut sql_clauses, "orderby", text(""));
        put(&mut sql_clauses, "limits", text(""));
        Self {
            request: String::new(),
            sql_clauses,
            meta_query: MetaQuery::default(),
            meta_query_ready: false,
            meta_table: None,
            query_vars: PhpArray::new(),
            query_var_defaults: default_query_vars(),
            terms: Value::Null,
        }
    }

    /// `WP_Term_Query::__construct( $query = '' )`, executing `$this->query($query)` if non-empty.
    pub fn with_query<C: QueryContext + EscapeContext>(
        ctx: &mut C,
        reg: &TaxonomyRegistry,
        query: &Value,
    ) -> Result<Self, QueryError> {
        let mut q = Self::new();
        if !php_empty(Some(query)) {
            q.query(ctx, reg, query)?;
        }
        Ok(q)
    }

    /// Serialize this query object's public properties as a `WP_Term_Query` Value
    /// (matching `get_object_vars( $term_query )` in PHP; `sql_clauses` is protected).
    pub fn to_value(&self) -> Value {
        let mut mq_props = PhpArray::new();
        put(
            &mut mq_props,
            "queries",
            Value::Array(self.meta_query.queries.clone()),
        );
        put(
            &mut mq_props,
            "relation",
            match &self.meta_query.relation {
                Some(r) => text(r),
                None => Value::Null,
            },
        );
        put(
            &mut mq_props,
            "meta_table",
            match &self.meta_table {
                Some(t) => text(t),
                None => Value::Null,
            },
        );
        put(
            &mut mq_props,
            "meta_id_column",
            if self.meta_table.is_some() {
                text("term_id")
            } else {
                Value::Null
            },
        );
        put(
            &mut mq_props,
            "primary_table",
            if self.meta_table.is_some() {
                text("t")
            } else {
                Value::Null
            },
        );
        put(
            &mut mq_props,
            "primary_id_column",
            if self.meta_table.is_some() {
                text("term_id")
            } else {
                Value::Null
            },
        );
        let mq_obj = Value::Object {
            class: "WP_Meta_Query".to_owned(),
            properties: mq_props,
        };

        let mut props = PhpArray::new();
        put(
            &mut props,
            "request",
            if self.request.is_empty() {
                Value::Null
            } else {
                text(&self.request)
            },
        );
        put(
            &mut props,
            "meta_query",
            if self.meta_query_ready {
                mq_obj
            } else {
                Value::Bool(false)
            },
        );
        put(
            &mut props,
            "query_vars",
            Value::Array(self.query_vars.clone()),
        );
        put(
            &mut props,
            "query_var_defaults",
            Value::Array(self.query_var_defaults.clone()),
        );
        put(&mut props, "terms", self.terms.clone());
        Value::Object {
            class: "WP_Term_Query".to_owned(),
            properties: props,
        }
    }

    /// `WP_Term_Query::parse_query( $query = '' )`.
    pub fn parse_query<C: QueryContext>(&mut self, ctx: &mut C, query: &Value) {
        let raw_query = if php_empty(Some(query)) {
            Value::Array(self.query_vars.clone())
        } else {
            query.clone()
        };

        let parsed_raw = match &raw_query {
            Value::Array(a) => a.clone(),
            _ => wp_parse_args(ctx, &raw_query, &Value::Array(PhpArray::new())),
        };

        let taxonomies_val = match get(&parsed_raw, "taxonomy") {
            Some(v) if !matches!(v, Value::Null) => {
                let mut arr = PhpArray::new();
                match v {
                    Value::Array(ta) => arr = ta.clone(),
                    other => {
                        arr.insert(Key::Int(0), other.clone());
                    }
                }
                Value::Array(arr)
            }
            _ => Value::Null,
        };

        let filtered_defaults = apply_filters(
            ctx,
            "get_terms_defaults",
            Value::Array(self.query_var_defaults.clone()),
            std::slice::from_ref(&taxonomies_val),
        );
        if let Value::Array(d) = filtered_defaults {
            self.query_var_defaults = d;
        }

        let mut q = wp_parse_args(
            ctx,
            &raw_query,
            &Value::Array(self.query_var_defaults.clone()),
        );

        let num = absint(get(&q, "number"));
        let off = absint(get(&q, "offset"));
        put(&mut q, "number", Value::Int(num));
        put(&mut q, "offset", Value::Int(off));

        if get(&q, "parent").map_or(0, Value::to_int) > 0 {
            put(&mut q, "child_of", Value::Bool(false));
        }

        if matches!(get(&q, "get"), Some(Value::String(s)) if s == b"all") {
            put(&mut q, "childless", Value::Bool(false));
            put(&mut q, "child_of", Value::Int(0));
            put(&mut q, "hide_empty", Value::Int(0));
            put(&mut q, "hierarchical", Value::Bool(false));
            put(&mut q, "pad_counts", Value::Bool(false));
        }

        put(&mut q, "taxonomy", taxonomies_val);
        self.query_vars = q;

        let obj = self.to_value();
        do_action(ctx, "parse_term_query", &[obj]);
    }

    /// `WP_Term_Query::query( $query )`.
    pub fn query<C: QueryContext + EscapeContext>(
        &mut self,
        ctx: &mut C,
        reg: &TaxonomyRegistry,
        query: &Value,
    ) -> Result<Value, QueryError> {
        self.query_vars = wp_parse_args(ctx, query, &Value::Array(PhpArray::new()));
        self.get_terms(ctx, reg)
    }

    /// `WP_Term_Query::get_terms()`.
    pub fn get_terms<C: QueryContext + EscapeContext>(
        &mut self,
        ctx: &mut C,
        reg: &TaxonomyRegistry,
    ) -> Result<Value, QueryError> {
        let initial = Value::Array(self.query_vars.clone());
        self.parse_query(ctx, &initial);
        self.meta_query = MetaQuery::parse_query_vars(&self.query_vars)?;
        self.meta_query_ready = true;

        let q_obj = self.to_value();
        do_action_ref_array(ctx, "pre_get_terms", &[q_obj]);

        let mut args = self.query_vars.clone();
        let taxonomies: Vec<Vec<u8>> = match get(&args, "taxonomy") {
            Some(Value::Array(ta)) => ta.iter().map(|(_, v)| v.to_string_bytes()).collect(),
            Some(Value::Null) | None => Vec::new(),
            Some(other) => vec![other.to_string_bytes()],
        };
        let mut tax_arr_val = PhpArray::new();
        for (i, t) in taxonomies.iter().enumerate() {
            tax_arr_val.insert(Key::Int(i as i64), Value::String(t.clone()));
        }
        let tax_val = Value::Array(tax_arr_val);

        let has_hierarchical_tax = if taxonomies.is_empty() {
            true
        } else {
            taxonomies
                .iter()
                .any(|t| model::is_taxonomy_hierarchical(reg, &Value::String(t.clone())))
        };
        if !has_hierarchical_tax {
            put(&mut args, "hierarchical", Value::Bool(false));
            put(&mut args, "pad_counts", Value::Bool(false));
        }

        if get(&args, "parent").map_or(0, Value::to_int) > 0 {
            put(&mut args, "child_of", Value::Bool(false));
        }
        if matches!(get(&args, "get"), Some(Value::String(s)) if s == b"all") {
            put(&mut args, "childless", Value::Bool(false));
            put(&mut args, "child_of", Value::Int(0));
            put(&mut args, "hide_empty", Value::Int(0));
            put(&mut args, "hierarchical", Value::Bool(false));
            put(&mut args, "pad_counts", Value::Bool(false));
        }

        let filtered_args = apply_filters(
            ctx,
            "get_terms_args",
            Value::Array(args),
            std::slice::from_ref(&tax_val),
        );
        args = match filtered_args {
            Value::Array(a) => a,
            _ => PhpArray::new(),
        };
        self.query_vars = args.clone();

        let child_of = get(&args, "child_of").map_or(0, Value::to_int);
        let parent_raw = get(&args, "parent").cloned().unwrap_or_else(|| text(""));
        let parent_int = parent_raw.to_int();

        let check_parent = if child_of != 0 {
            Some(child_of)
        } else if parent_raw.to_bool() {
            Some(parent_int)
        } else {
            None
        };

        let fields_mode = get(&args, "fields")
            .map(Value::to_string_bytes)
            .unwrap_or_else(|| b"all".to_vec());

        if let Some(p) = check_parent {
            let mut in_hierarchy = false;
            for t in &taxonomies {
                let hier = _get_term_hierarchy(ctx, reg, t)?;
                if hier.get(&Key::Int(p)).is_some() {
                    in_hierarchy = true;
                }
            }
            if !in_hierarchy {
                if fields_mode == b"count" {
                    return Ok(Value::Int(0));
                }
                self.terms = Value::Array(PhpArray::new());
                return Ok(self.terms.clone());
            }
        }

        let mut orderby_raw = get(&self.query_vars, "orderby")
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        if orderby_raw == b"term_order" && php_empty(get(&self.query_vars, "object_ids")) {
            orderby_raw = b"term_id".to_vec();
        }
        let mut orderby = self.parse_orderby(ctx, &orderby_raw)?;
        if !orderby.is_empty() {
            orderby = format!("ORDER BY {orderby}");
        }
        let mut order = Self::parse_order(get(&self.query_vars, "order"));

        let mut where_clauses = PhpArray::new();
        if !taxonomies.is_empty() {
            let escaped: Vec<String> = taxonomies
                .iter()
                .map(|t| String::from_utf8_lossy(&wprs_db::esc_sql(t)).into_owned())
                .collect();
            put(
                &mut where_clauses,
                "taxonomy",
                text(&format!("tt.taxonomy IN ('{}')", escaped.join("', '"))),
            );
        }

        let mut exclude = get(&args, "exclude")
            .filter(|v| !php_empty(Some(v)))
            .cloned()
            .unwrap_or_else(|| Value::Array(PhpArray::new()));
        let mut exclude_tree = get(&args, "exclude_tree")
            .filter(|v| !php_empty(Some(v)))
            .cloned()
            .unwrap_or_else(|| Value::Array(PhpArray::new()));
        let include = get(&args, "include")
            .filter(|v| !php_empty(Some(v)))
            .cloned()
            .unwrap_or_else(|| Value::Array(PhpArray::new()));

        if !php_empty(Some(&include)) {
            exclude = text("");
            exclude_tree = text("");
            let inc_ids = wp_parse_id_list(&include);
            let list = inc_ids
                .iter()
                .map(|(_, v)| v.to_int().to_string())
                .collect::<Vec<_>>()
                .join(",");
            put(
                &mut where_clauses,
                "inclusions",
                text(&format!("t.term_id IN ( {list} )")),
            );
        }

        let mut exclusions: Vec<i64> = Vec::new();
        if !php_empty(Some(&exclude_tree)) {
            let roots = wp_parse_id_list(&exclude_tree);
            let first_tax = taxonomies.first().cloned().unwrap_or_default();
            for (_, root) in roots.iter() {
                let rid = root.to_int();
                exclusions.push(rid);
                let mut child_args = PhpArray::new();
                put(
                    &mut child_args,
                    "taxonomy",
                    Value::String(first_tax.clone()),
                );
                put(&mut child_args, "child_of", Value::Int(rid));
                put(&mut child_args, "fields", text("ids"));
                put(&mut child_args, "hide_empty", Value::Int(0));
                if let Value::Array(kids) =
                    global_get_terms(ctx, reg, &Value::Array(child_args), &text(""))?
                {
                    for (_, kid) in kids.iter() {
                        exclusions.push(kid.to_int());
                    }
                }
            }
        }
        if !php_empty(Some(&exclude)) {
            let mut ex = wp_parse_id_list(&exclude)
                .iter()
                .map(|(_, v)| v.to_int())
                .collect::<Vec<_>>();
            ex.extend(exclusions);
            exclusions = ex;
        }
        if get(&args, "childless").is_some_and(Value::to_bool) {
            for t in &taxonomies {
                let hier = _get_term_hierarchy(ctx, reg, t)?;
                let mut parents: Vec<i64> = hier
                    .iter()
                    .map(|(k, _)| match k {
                        Key::Int(n) => *n,
                        Key::String(s) => Value::String(s.clone()).to_int(),
                    })
                    .collect();
                parents.extend(exclusions);
                exclusions = parents;
            }
        }

        let excl_sql = if !exclusions.is_empty() {
            let list = exclusions
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            format!("t.term_id NOT IN ({list})")
        } else {
            String::new()
        };
        let excl_filtered = apply_filters(
            ctx,
            "list_terms_exclusions",
            text(&excl_sql),
            &[Value::Array(args.clone()), tax_val.clone()],
        );
        let excl_str = String::from_utf8_lossy(&excl_filtered.to_string_bytes()).into_owned();
        if !excl_str.is_empty() && excl_str != "0" {
            put(
                &mut where_clauses,
                "exclusions",
                text(&strip_leading_and(&excl_str)),
            );
        }

        // name filter
        let names: Vec<Vec<u8>> = match get(&args, "name") {
            Some(Value::String(s)) if s.is_empty() => Vec::new(),
            Some(Value::Array(a)) => a.iter().map(|(_, v)| v.to_string_bytes()).collect(),
            Some(Value::Null) | None => Vec::new(),
            Some(other) => vec![other.to_string_bytes()],
        };
        {
            let mut name_arr = PhpArray::new();
            for (i, n) in names.iter().enumerate() {
                name_arr.insert(Key::Int(i as i64), Value::String(n.clone()));
            }
            put(&mut args, "name", Value::Array(name_arr));
        }
        if !names.is_empty() {
            let first_tax = taxonomies.first().map_or(&[][..], Vec::as_slice);
            let mut esc_names = Vec::with_capacity(names.len());
            for n in &names {
                let san = sanitize_term_field(
                    ctx,
                    b"name",
                    Value::String(n.clone()),
                    0,
                    first_tax,
                    b"db",
                )?;
                let unslashed = stripslashes(&san.to_string_bytes());
                esc_names.push(String::from_utf8_lossy(&wprs_db::esc_sql(&unslashed)).into_owned());
            }
            put(
                &mut where_clauses,
                "name",
                text(&format!("t.name IN ('{}')", esc_names.join("', '"))),
            );
        }

        // slug filter
        let slugs_raw: Vec<Vec<u8>> = match get(&args, "slug") {
            Some(Value::String(s)) if s.is_empty() => Vec::new(),
            Some(Value::Array(a)) => a.iter().map(|(_, v)| v.to_string_bytes()).collect(),
            Some(Value::Null) | None => Vec::new(),
            Some(other) => vec![other.to_string_bytes()],
        };
        let mut sanitized_slugs = Vec::with_capacity(slugs_raw.len());
        for s in &slugs_raw {
            let san = sanitize_title_save(ctx, s)?;
            sanitized_slugs.push(String::from_utf8_lossy(&san).into_owned());
        }
        {
            let mut slug_arr = PhpArray::new();
            for (i, s) in sanitized_slugs.iter().enumerate() {
                slug_arr.insert(Key::Int(i as i64), text(s));
            }
            put(&mut args, "slug", Value::Array(slug_arr));
        }
        if !sanitized_slugs.is_empty() {
            let escaped: Vec<String> = sanitized_slugs
                .iter()
                .map(|s| String::from_utf8_lossy(&wprs_db::esc_sql(s.as_bytes())).into_owned())
                .collect();
            put(
                &mut where_clauses,
                "slug",
                text(&format!("t.slug IN ('{}')", escaped.join("', '"))),
            );
        }

        // term_taxonomy_id filter
        let tt_ids: Vec<i64> = match get(&args, "term_taxonomy_id") {
            Some(Value::String(s)) if s.is_empty() => Vec::new(),
            Some(Value::Array(a)) => a.iter().map(|(_, v)| v.to_int()).collect(),
            Some(Value::Null) | None => Vec::new(),
            Some(other) => vec![other.to_int()],
        };
        {
            let mut tt_arr = PhpArray::new();
            for (i, id) in tt_ids.iter().enumerate() {
                tt_arr.insert(Key::Int(i as i64), Value::Int(*id));
            }
            put(&mut args, "term_taxonomy_id", Value::Array(tt_arr));
        }
        if !tt_ids.is_empty() {
            let list = tt_ids
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            put(
                &mut where_clauses,
                "term_taxonomy_id",
                text(&format!("tt.term_taxonomy_id IN ({list})")),
            );
        }

        if let Some(like_val) = get(&args, "name__like")
            && like_val.to_bool()
        {
            let like = [
                b"%".as_slice(),
                &esc_like(&like_val.to_string_bytes()),
                b"%",
            ]
            .concat();
            put(
                &mut where_clauses,
                "name__like",
                text(&format!("t.name LIKE {}", quote(&like)?)),
            );
        }
        if let Some(like_val) = get(&args, "description__like")
            && like_val.to_bool()
        {
            let like = [
                b"%".as_slice(),
                &esc_like(&like_val.to_string_bytes()),
                b"%",
            ]
            .concat();
            put(
                &mut where_clauses,
                "description__like",
                text(&format!("tt.description LIKE {}", quote(&like)?)),
            );
        }

        // object_ids filter
        let object_ids: Vec<i64> = match get(&args, "object_ids") {
            Some(Value::String(s)) if s.is_empty() => Vec::new(),
            Some(Value::Array(a)) => a.iter().map(|(_, v)| v.to_int()).collect(),
            Some(Value::Null) | None => Vec::new(),
            Some(other) => vec![other.to_int()],
        };
        {
            let mut oid_arr = PhpArray::new();
            for (i, id) in object_ids.iter().enumerate() {
                oid_arr.insert(Key::Int(i as i64), Value::Int(*id));
            }
            put(&mut args, "object_ids", Value::Array(oid_arr));
        }
        if !object_ids.is_empty() {
            let list = object_ids
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            put(
                &mut where_clauses,
                "object_ids",
                text(&format!("tr.object_id IN ({list})")),
            );
            put(&mut args, "hide_empty", Value::Bool(false));
        }
        self.query_vars = args.clone();

        let parent_is_empty_str = matches!(&parent_raw, Value::String(s) if s.is_empty());
        if !parent_is_empty_str {
            put(
                &mut where_clauses,
                "parent",
                text(&format!("tt.parent = '{parent_int}'")),
            );
        }

        let mut hierarchical = get(&args, "hierarchical").is_some_and(Value::to_bool);
        if fields_mode == b"count" {
            hierarchical = false;
        }
        let hide_empty = get(&args, "hide_empty").is_some_and(Value::to_bool);
        if hide_empty && !hierarchical {
            put(&mut where_clauses, "count", text("tt.count > 0"));
        }

        let number = get(&args, "number").map_or(0, Value::to_int);
        let offset = get(&args, "offset").map_or(0, Value::to_int);
        let mut limits = if number > 0 && !hierarchical && child_of == 0 && parent_is_empty_str {
            if offset > 0 {
                format!("LIMIT {offset},{number}")
            } else {
                format!("LIMIT {number}")
            }
        } else {
            String::new()
        };

        if let Some(search_val) = get(&args, "search")
            && search_val.to_bool()
        {
            let sql = Self::get_search_sql(&search_val.to_string_bytes())?;
            put(&mut where_clauses, "search", text(&sql));
        }

        let mut join = String::new();
        let mut distinct = String::new();

        self.meta_query = MetaQuery::parse_query_vars(&self.query_vars)?;
        let mq_sql = self.meta_query.get_sql(ctx, "term", "t", "term_id")?;
        self.meta_table = Some(format!("{}termmeta", ctx.table_prefix()));
        if !self.meta_query.clauses.is_empty() {
            join.push_str(&mq_sql.join);
            put(
                &mut where_clauses,
                "meta_query",
                text(&strip_leading_and(&mq_sql.where_)),
            );
            distinct.push_str("DISTINCT");
        }

        let mut selects: Vec<String> = Vec::new();
        if fields_mode == b"count" {
            orderby.clear();
            order.clear();
            selects.push("COUNT(*)".to_string());
        } else {
            selects.push("t.term_id".to_string());
            if fields_mode == b"all_with_object_id" && !object_ids.is_empty() {
                selects.push("tr.object_id".to_string());
            }
        }
        let default_select_str = selects.join(", ");
        let mut selects_arr = PhpArray::new();
        for (i, s) in selects.iter().enumerate() {
            selects_arr.insert(Key::Int(i as i64), text(s));
        }
        let filtered_selects = apply_filters(
            ctx,
            "get_terms_fields",
            Value::Array(selects_arr),
            &[Value::Array(args.clone()), tax_val.clone()],
        );
        let mut fields = match filtered_selects {
            Value::Array(a) => a
                .iter()
                .map(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .collect::<Vec<_>>()
                .join(", "),
            other => String::from_utf8_lossy(&other.to_string_bytes()).into_owned(),
        };

        let prefix = ctx.table_prefix();
        join.push_str(&format!(
            " INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id"
        ));
        if !object_ids.is_empty() {
            join.push_str(&format!(
                " INNER JOIN {prefix}term_relationships AS tr ON tr.term_taxonomy_id = tt.term_taxonomy_id"
            ));
            distinct = "DISTINCT".to_string();
        }

        let mut where_str = where_clauses
            .iter()
            .map(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .collect::<Vec<_>>()
            .join(" AND ");
        put(&mut self.sql_clauses, "where", Value::Array(where_clauses));

        let mut pieces = PhpArray::new();
        put(&mut pieces, "fields", text(&fields));
        put(&mut pieces, "join", text(&join));
        put(&mut pieces, "where", text(&where_str));
        put(&mut pieces, "distinct", text(&distinct));
        put(&mut pieces, "orderby", text(&orderby));
        put(&mut pieces, "order", text(&order));
        put(&mut pieces, "limits", text(&limits));

        let filtered_clauses = apply_filters(
            ctx,
            "terms_clauses",
            Value::Array(pieces),
            &[tax_val.clone(), Value::Array(args.clone())],
        );
        if let Value::Array(c) = filtered_clauses {
            fields = get(&c, "fields")
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            join = get(&c, "join")
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            where_str = get(&c, "where")
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            distinct = get(&c, "distinct")
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            orderby = get(&c, "orderby")
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            order = get(&c, "order")
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            limits = get(&c, "limits")
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
        }

        let fields_is_filtered = default_select_str != fields;
        let where_clause = if !where_str.is_empty() {
            format!("WHERE {where_str}")
        } else {
            String::new()
        };

        let select_clause = format!("SELECT {distinct} {fields}");
        let from_clause = format!("FROM {prefix}terms AS t {join}");
        let orderby_clause = if !orderby.is_empty() {
            format!("{orderby} {order}")
        } else {
            String::new()
        };
        put(&mut self.sql_clauses, "select", text(&select_clause));
        put(&mut self.sql_clauses, "from", text(&from_clause));
        put(&mut self.sql_clauses, "orderby", text(&orderby_clause));
        put(&mut self.sql_clauses, "limits", text(&limits));

        self.request = format!(
            "{select_clause}\n\t\t\t {from_clause}\n\t\t\t {where_clause}\n\t\t\t {orderby_clause}\n\t\t\t {limits}"
        );

        self.terms = Value::Null;
        let pre_obj = self.to_value();
        let pre = apply_filters_ref_array(ctx, "terms_pre_query", &[Value::Null, pre_obj]);
        if !matches!(pre, Value::Null) {
            self.terms = pre;
            return Ok(self.terms.clone());
        }

        let cache_results = get(&args, "cache_results").is_some_and(Value::to_bool);
        let pad_counts = get(&args, "pad_counts").is_some_and(Value::to_bool);
        let update_meta_cache = get(&args, "update_term_meta_cache").is_some_and(Value::to_bool);

        let mut cache_key = String::new();
        let mut last_changed = 0u64;
        if cache_results {
            cache_key = self.generate_cache_key(&args, &self.request)?;
            last_changed = ctx.cache().get_last_changed(b"terms");
            if let Ok(Some(cached_val)) =
                ctx.cache()
                    .get_salted(&text(&cache_key), b"term-queries", &[last_changed])
            {
                if fields_mode == b"ids" {
                    let mut out = PhpArray::new();
                    if let Value::Array(arr) = cached_val {
                        for (k, v) in arr.iter() {
                            out.insert(k.clone(), Value::Int(v.to_int()));
                        }
                    }
                    self.terms = Value::Array(out);
                    return Ok(self.terms.clone());
                } else if fields_mode == b"count" {
                    self.terms = cached_val;
                    return Ok(self.terms.clone());
                } else {
                    let term_ids = extract_term_ids(
                        &cached_val,
                        (fields_mode == b"all_with_object_id" && !object_ids.is_empty())
                            || (fields_mode == b"all" && pad_counts)
                            || fields_is_filtered,
                    );
                    _prime_term_caches(ctx, &term_ids, update_meta_cache)?;
                    let populated = Self::populate_terms(ctx, reg, &cached_val)?;
                    let formatted = Self::format_terms(&populated, &fields_mode);
                    self.terms = Value::Array(formatted);
                    return Ok(self.terms.clone());
                }
            }
        }

        if fields_mode == b"count" {
            let rows = ctx.query_rows(&self.request)?;
            let count_val = rows
                .first()
                .and_then(|r| r.first())
                .and_then(|(_, v)| v.clone())
                .map_or_else(|| text("0"), Value::String);
            if cache_results {
                let _ = ctx.cache().set_salted(
                    &text(&cache_key),
                    count_val.clone(),
                    b"term-queries",
                    &[last_changed],
                    0,
                );
            }
            return Ok(count_val);
        }

        let rows = ctx.query_rows(&self.request)?;
        if rows.is_empty() {
            self.terms = Value::Array(PhpArray::new());
            if cache_results {
                let _ = ctx.cache().set_salted(
                    &text(&cache_key),
                    self.terms.clone(),
                    b"term-queries",
                    &[last_changed],
                    0,
                );
            }
            return Ok(self.terms.clone());
        }

        let mut raw_rows = PhpArray::new();
        let mut raw_term_ids = Vec::with_capacity(rows.len());
        for (i, row) in rows.iter().enumerate() {
            let obj = term_row_to_stdclass(row);
            if let Value::Object { properties, .. } = &obj
                && let Some(tid) = properties.get_bytes(b"term_id")
            {
                raw_term_ids.push(tid.to_int());
            }
            raw_rows.insert(Key::Int(i as i64), obj);
        }
        _prime_term_caches(ctx, &raw_term_ids, false)?;
        let mut term_objects = Self::populate_terms(ctx, reg, &Value::Array(raw_rows))?;

        if child_of != 0 {
            for t in &taxonomies {
                let hier = _get_term_hierarchy(ctx, reg, t)?;
                if hier.iter().next().is_some() {
                    let map = hierarchy_to_map(&hier);
                    let mut ancestors = HashSet::new();
                    let list: Vec<Value> = term_objects.iter().map(|(_, v)| v.clone()).collect();
                    let filtered = filter_term_children(child_of, &list, &map, &mut ancestors);
                    let mut next = PhpArray::new();
                    for (i, item) in filtered.into_iter().enumerate() {
                        next.insert(Key::Int(i as i64), item);
                    }
                    term_objects = next;
                }
            }
        }

        if pad_counts && fields_mode == b"all" {
            for t in &taxonomies {
                _pad_term_counts(ctx, reg, &mut term_objects, t)?;
            }
        }

        if hierarchical && hide_empty {
            let keys: Vec<Key> = term_objects.iter().map(|(k, _)| k.clone()).collect();
            for k in keys {
                let (count, tid, tax) = match term_objects.get(&k) {
                    Some(Value::Object { properties, .. }) => (
                        properties.get_bytes(b"count").map_or(0, Value::to_int),
                        properties.get_bytes(b"term_id").map_or(0, Value::to_int),
                        properties
                            .get_bytes(b"taxonomy")
                            .map(Value::to_string_bytes)
                            .unwrap_or_default(),
                    ),
                    _ => continue,
                };
                if count == 0 {
                    let mut has_non_empty_child = false;
                    if let Value::Array(children) = get_term_children(ctx, reg, tid, &tax)? {
                        for (_, cid) in children.iter() {
                            let child = get_term(
                                ctx,
                                reg,
                                &Value::Int(cid.to_int()),
                                &tax,
                                Output::Object,
                                b"raw",
                            )?;
                            if let Value::Object { class, properties } = child
                                && class == "WP_Term"
                                && properties.get_bytes(b"count").map_or(0, Value::to_int) != 0
                            {
                                has_non_empty_child = true;
                                break;
                            }
                        }
                    }
                    if !has_non_empty_child {
                        term_objects.remove(&k);
                    }
                }
            }
        }

        if hierarchical && number > 0 {
            let total = term_objects.iter().count() as i64;
            if offset >= total {
                term_objects = PhpArray::new();
            } else {
                let mut sliced = PhpArray::new();
                for (k, v) in term_objects
                    .iter()
                    .skip(offset as usize)
                    .take(number as usize)
                {
                    sliced.insert(k.clone(), v.clone());
                }
                term_objects = sliced;
            }
        }

        if cache_results {
            let term_cache = if fields_mode == b"all_with_object_id" && !object_ids.is_empty() {
                let mut tc = PhpArray::new();
                for (i, (_, t)) in term_objects.iter().enumerate() {
                    if let Value::Object { properties, .. } = t {
                        let mut p = PhpArray::new();
                        put(
                            &mut p,
                            "term_id",
                            properties
                                .get_bytes(b"term_id")
                                .cloned()
                                .unwrap_or(Value::Null),
                        );
                        put(
                            &mut p,
                            "object_id",
                            properties
                                .get_bytes(b"object_id")
                                .cloned()
                                .unwrap_or(Value::Null),
                        );
                        tc.insert(
                            Key::Int(i as i64),
                            Value::Object {
                                class: "stdClass".to_owned(),
                                properties: p,
                            },
                        );
                    }
                }
                Value::Array(tc)
            } else if fields_mode == b"all" && pad_counts {
                let mut tc = PhpArray::new();
                for (i, (_, t)) in term_objects.iter().enumerate() {
                    if let Value::Object { properties, .. } = t {
                        let mut p = PhpArray::new();
                        put(
                            &mut p,
                            "term_id",
                            properties
                                .get_bytes(b"term_id")
                                .cloned()
                                .unwrap_or(Value::Null),
                        );
                        put(
                            &mut p,
                            "count",
                            properties
                                .get_bytes(b"count")
                                .cloned()
                                .unwrap_or(Value::Null),
                        );
                        tc.insert(
                            Key::Int(i as i64),
                            Value::Object {
                                class: "stdClass".to_owned(),
                                properties: p,
                            },
                        );
                    }
                }
                Value::Array(tc)
            } else if fields_is_filtered {
                Value::Array(term_objects.clone())
            } else {
                let mut tc = PhpArray::new();
                for (k, t) in term_objects.iter() {
                    if let Value::Object { properties, .. } = t {
                        tc.insert(
                            k.clone(),
                            properties
                                .get_bytes(b"term_id")
                                .cloned()
                                .unwrap_or(Value::Null),
                        );
                    }
                }
                Value::Array(tc)
            };
            let _ = ctx.cache().set_salted(
                &text(&cache_key),
                term_cache,
                b"term-queries",
                &[last_changed],
                0,
            );
        }

        let formatted = Self::format_terms(&term_objects, &fields_mode);
        self.terms = Value::Array(formatted);
        Ok(self.terms.clone())
    }

    /// `WP_Term_Query::parse_orderby( $orderby_raw )`.
    pub fn parse_orderby<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        orderby_raw: &[u8],
    ) -> Result<String, QueryError> {
        let lower = String::from_utf8_lossy(orderby_raw).to_ascii_lowercase();
        let mut maybe_orderby_meta = false;

        let mut orderby = match lower.as_str() {
            "term_id" | "name" | "slug" | "term_group" => format!("t.{lower}"),
            "count" | "parent" | "taxonomy" | "term_taxonomy_id" | "description" => {
                format!("tt.{lower}")
            }
            "term_order" => "tr.term_order".to_string(),
            "include" if !php_empty(get(&self.query_vars, "include")) => {
                let inc =
                    wp_parse_id_list(get(&self.query_vars, "include").unwrap_or(&Value::Null));
                let list = inc
                    .iter()
                    .map(|(_, v)| v.to_int().to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                format!("FIELD( t.term_id, {list} )")
            }
            "slug__in" if matches!(get(&self.query_vars, "slug"), Some(Value::Array(a)) if a.iter().next().is_some()) =>
            {
                let Some(Value::Array(slugs)) = get(&self.query_vars, "slug").cloned() else {
                    unreachable!()
                };
                let mut list = Vec::new();
                for (_, s) in slugs.iter() {
                    let san = sanitize_title_for_query::<_, ()>(ctx, &s.to_string_bytes())?;
                    list.push(String::from_utf8_lossy(&wprs_db::esc_sql(&san)).into_owned());
                }
                format!("FIELD( t.slug, '{}')", list.join("', '"))
            }
            "none" => String::new(),
            "" | "id" => "t.term_id".to_string(),
            _ => {
                maybe_orderby_meta = true;
                "t.name".to_string()
            }
        };

        let qv_tax = get(&self.query_vars, "taxonomy")
            .cloned()
            .unwrap_or(Value::Null);
        let filtered = apply_filters(
            ctx,
            "get_terms_orderby",
            text(&orderby),
            &[Value::Array(self.query_vars.clone()), qv_tax],
        );
        orderby = String::from_utf8_lossy(&filtered.to_string_bytes()).into_owned();

        if maybe_orderby_meta {
            let meta_ob = self.parse_orderby_meta(ctx, &lower)?;
            if !meta_ob.is_empty() {
                orderby = meta_ob;
            }
        }
        Ok(orderby)
    }

    /// `WP_Term_Query::parse_orderby_meta( $orderby_raw )`.
    pub fn parse_orderby_meta<C: QueryContext>(
        &mut self,
        ctx: &mut C,
        orderby_raw: &str,
    ) -> Result<String, QueryError> {
        let _ = self.meta_query.get_sql(ctx, "term", "t", "term_id")?;
        if self.meta_query.clauses.is_empty() || orderby_raw.is_empty() {
            return Ok(String::new());
        }

        let mut allowed_keys: Vec<String> = Vec::new();
        let primary = &self.meta_query.clauses[0].1;
        let primary_key = primary
            .get_bytes(b"key")
            .filter(|v| v.to_bool())
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned());
        if let Some(ref pk) = primary_key {
            allowed_keys.push(pk.clone());
        }
        allowed_keys.push("meta_value".to_string());
        allowed_keys.push("meta_value_num".to_string());
        for (k, _) in &self.meta_query.clauses {
            allowed_keys.push(k.clone());
        }

        if !allowed_keys.iter().any(|k| k == orderby_raw) {
            return Ok(String::new());
        }

        let primary_alias = primary
            .get_bytes(b"alias")
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        let primary_type = primary.get_bytes(b"type").is_some_and(Value::to_bool);
        let primary_cast = primary
            .get_bytes(b"cast")
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_else(|| "CHAR".to_string());

        if primary_key.as_deref() == Some(orderby_raw) || orderby_raw == "meta_value" {
            return Ok(if primary_type {
                format!("CAST({primary_alias}.meta_value AS {primary_cast})")
            } else {
                format!("{primary_alias}.meta_value")
            });
        }
        if orderby_raw == "meta_value_num" {
            return Ok(format!("{primary_alias}.meta_value+0"));
        }
        if let Some((_, clause)) = self
            .meta_query
            .clauses
            .iter()
            .find(|(k, _)| k == orderby_raw)
        {
            let alias = clause
                .get_bytes(b"alias")
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            let cast = clause
                .get_bytes(b"cast")
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_else(|| "CHAR".to_string());
            return Ok(format!("CAST({alias}.meta_value AS {cast})"));
        }
        Ok(String::new())
    }

    /// `WP_Term_Query::parse_order( $order )`.
    pub fn parse_order(order: Option<&Value>) -> String {
        match order {
            Some(Value::String(s)) if !s.is_empty() && s != b"0" => {
                if s.eq_ignore_ascii_case(b"ASC") {
                    "ASC".to_string()
                } else {
                    "DESC".to_string()
                }
            }
            _ => "DESC".to_string(),
        }
    }

    /// `WP_Term_Query::get_search_sql( $search )`.
    pub fn get_search_sql(search: &[u8]) -> Result<String, QueryError> {
        let like = [b"%".as_slice(), &esc_like(search), b"%"].concat();
        let quoted = quote(&like)?;
        Ok(format!(
            "((t.name LIKE {quoted}) OR (t.slug LIKE {quoted}))"
        ))
    }

    /// `WP_Term_Query::populate_terms( $terms )`.
    pub fn populate_terms<C: QueryContext + EscapeContext>(
        ctx: &mut C,
        reg: &TaxonomyRegistry,
        terms: &Value,
    ) -> Result<PhpArray, QueryError> {
        let mut out = PhpArray::new();
        let Value::Array(arr) = terms else {
            return Ok(out);
        };
        for (key, term_data) in arr.iter() {
            let mut resolved = match term_data {
                Value::Object { properties, .. } if properties.get_bytes(b"term_id").is_some() => {
                    let tid = properties
                        .get_bytes(b"term_id")
                        .cloned()
                        .unwrap_or(Value::Null);
                    let mut term = get_term(ctx, reg, &tid, b"", Output::Object, b"raw")?;
                    if let Value::Object {
                        properties: tprops, ..
                    } = &mut term
                    {
                        if let Some(oid) = properties.get_bytes(b"object_id") {
                            put(tprops, "object_id", Value::Int(oid.to_int()));
                        }
                        if let Some(cnt) = properties.get_bytes(b"count") {
                            put(tprops, "count", Value::Int(cnt.to_int()));
                        }
                    }
                    term
                }
                other => get_term(ctx, reg, other, b"", Output::Object, b"raw")?,
            };
            if let Value::Object { class, .. } = &mut resolved
                && class == "WP_Term"
            {
                out.insert(key.clone(), resolved);
            }
        }
        Ok(out)
    }

    /// `WP_Term_Query::format_terms( $term_objects, $_fields )`.
    pub fn format_terms(term_objects: &PhpArray, fields: &[u8]) -> PhpArray {
        if fields == b"all" || fields == b"all_with_object_id" {
            return term_objects.clone();
        }
        let mut out = PhpArray::new();
        let mut seq = 0i64;
        for (_, term) in term_objects.iter() {
            let Value::Object { properties, .. } = term else {
                continue;
            };
            let tid = properties.get_bytes(b"term_id").map_or(0, Value::to_int);
            match fields {
                b"id=>parent" => {
                    let parent = properties
                        .get_bytes(b"parent")
                        .cloned()
                        .unwrap_or(Value::Int(0));
                    out.insert(Key::Int(tid), parent);
                }
                b"ids" => {
                    out.insert(Key::Int(seq), Value::Int(tid));
                    seq += 1;
                }
                b"tt_ids" => {
                    let ttid = properties
                        .get_bytes(b"term_taxonomy_id")
                        .map_or(0, Value::to_int);
                    out.insert(Key::Int(seq), Value::Int(ttid));
                    seq += 1;
                }
                b"names" => {
                    let name = properties
                        .get_bytes(b"name")
                        .cloned()
                        .unwrap_or_else(|| text(""));
                    out.insert(Key::Int(seq), name);
                    seq += 1;
                }
                b"slugs" => {
                    let slug = properties
                        .get_bytes(b"slug")
                        .cloned()
                        .unwrap_or_else(|| text(""));
                    out.insert(Key::Int(seq), slug);
                    seq += 1;
                }
                b"id=>name" => {
                    let name = properties
                        .get_bytes(b"name")
                        .cloned()
                        .unwrap_or_else(|| text(""));
                    out.insert(Key::Int(tid), name);
                }
                b"id=>slug" => {
                    let slug = properties
                        .get_bytes(b"slug")
                        .cloned()
                        .unwrap_or_else(|| text(""));
                    out.insert(Key::Int(tid), slug);
                }
                _ => {}
            }
        }
        out
    }

    /// `WP_Term_Query::generate_cache_key( array $args, $sql )`.
    pub fn generate_cache_key(&self, args: &PhpArray, sql: &str) -> Result<String, QueryError> {
        let mut cache_args = PhpArray::new();
        for (k, _) in self.query_var_defaults.iter() {
            if let Some(v) = args.get(k) {
                cache_args.insert(k.clone(), v.clone());
            }
        }
        cache_args.remove(&Key::from_bytes(b"cache_results".to_vec()));
        cache_args.remove(&Key::from_bytes(b"update_term_meta_cache".to_vec()));

        let fields = get(args, "fields")
            .map(Value::to_string_bytes)
            .unwrap_or_else(|| b"all".to_vec());
        if fields != b"count" && fields != b"all_with_object_id" {
            put(&mut cache_args, "fields", text("all"));
        }

        let mut data = wprs_php::php_serialize(&Value::Array(cache_args))
            .map_err(|_| QueryError::Unsupported("serializing term query arguments"))?;
        data.extend_from_slice(sql.as_bytes());
        Ok(format!("get_terms:{}", wprs_php::functions::md5_hex(&data)))
    }
}

fn filter_term_children(
    term_id: i64,
    terms: &[Value],
    hierarchy: &std::collections::HashMap<i64, Vec<i64>>,
    ancestors: &mut HashSet<i64>,
) -> Vec<Value> {
    if terms.is_empty() {
        return Vec::new();
    }
    let mut term_list = Vec::new();
    let has_children = !hierarchy.is_empty();
    for term in terms {
        let (tid, parent) = match term {
            Value::Object { properties, .. } => (
                properties.get_bytes(b"term_id").map_or(0, Value::to_int),
                properties.get_bytes(b"parent").map_or(0, Value::to_int),
            ),
            _ => continue,
        };
        if tid == term_id {
            continue;
        }
        if parent == term_id {
            term_list.push(term.clone());
            if !has_children {
                continue;
            }
            if !ancestors.contains(&tid) && hierarchy.contains_key(&tid) {
                ancestors.insert(tid);
                let children = filter_term_children(tid, terms, hierarchy, ancestors);
                term_list.extend(children);
            }
        }
    }
    term_list
}

fn extract_term_ids(cached: &Value, is_object_list: bool) -> Vec<i64> {
    let mut ids = Vec::new();
    let Value::Array(arr) = cached else {
        return ids;
    };
    for (_, v) in arr.iter() {
        if is_object_list {
            if let Value::Object { properties, .. } = v
                && let Some(tid) = properties.get_bytes(b"term_id")
            {
                ids.push(tid.to_int());
            }
        } else {
            ids.push(v.to_int());
        }
    }
    ids
}
