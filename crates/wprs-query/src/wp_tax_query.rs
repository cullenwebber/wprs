//! wp-includes/class-wp-tax-query.php: sanitize_query (first-order clauses,
//! nested groups, relations, queried_terms) and the SQL of get_sql_for_query /
//! get_sql_for_clause, including table alias sharing between IN siblings of
//! an OR relation and the EXISTS / NOT EXISTS operators.
use crate::{QueryContext, QueryError, php_string, quote, sql_text};
use wprs_model::registry;
use wprs_php::{Key, PhpArray, Value};

/// A sanitized first-order clause (array_merge of the defaults and the
/// clause). `operator` is kept as given: only get_sql_for_clause uppercases it.
#[derive(Debug, Clone, PartialEq)]
pub struct Clause {
    pub taxonomy: String,
    pub terms: Vec<Value>,
    pub field: String,
    pub operator: String,
    pub include_children: bool,
}
impl Clause {
    pub fn new(taxonomy: &str, terms: Vec<Value>) -> Self {
        Self {
            taxonomy: taxonomy.into(),
            terms,
            field: "term_id".into(),
            operator: "IN".into(),
            include_children: true,
        }
    }
    pub fn field(mut self, field: &str) -> Self {
        self.field = field.into();
        self
    }
    pub fn operator(mut self, operator: &str) -> Self {
        self.operator = operator.into();
        self
    }
    pub fn children(mut self, include: bool) -> Self {
        self.include_children = include;
        self
    }
}

/// One entry of a sanitized query: a first-order clause or a nested query.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Clause(Clause),
    Nested(Group),
}

/// A sanitized query array: its `relation` key (present on every nested
/// query, and on the top level only when given) and its clauses.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Group {
    pub relation: Option<String>,
    pub nodes: Vec<Node>,
}

#[derive(Debug, Clone, Default)]
pub struct TaxQuery {
    /// WP_Tax_Query::$relation.
    pub relation: String,
    /// WP_Tax_Query::$queries.
    pub queries: Group,
    /// `queried_terms`: taxonomy => (terms, field), in clause order.
    pub queried_terms: Vec<(String, Vec<Value>, String)>,
}

pub struct Sql {
    pub join: String,
    pub where_: String,
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

/// WP_Tax_Query::sanitize_relation.
fn sanitize_relation(value: &Value) -> Result<String, QueryError> {
    if matches!(value, Value::Array(_) | Value::Object { .. }) {
        return Err(QueryError::Unsupported("non-scalar tax query relations"));
    }
    Ok(if php_string(Some(value))?.eq_ignore_ascii_case(b"OR") {
        "OR".into()
    } else {
        "AND".into()
    })
}

/// WP_Tax_Query::is_first_order_clause for an array.
fn is_first_order(array: &PhpArray) -> bool {
    array.is_empty()
        || ["terms", "taxonomy", "include_children", "field", "operator"]
            .iter()
            .any(|name| array.get(&key(name)).is_some())
}

fn scalar_text(value: &Value, what: &'static str) -> Result<String, QueryError> {
    match value {
        Value::Array(_) | Value::Object { .. } | Value::Null => Err(QueryError::Unsupported(what)),
        _ => Ok(String::from_utf8_lossy(&php_string(Some(value))?).into_owned()),
    }
}

impl TaxQuery {
    /// WP_Tax_Query::__construct for an already sanitized list of clauses.
    pub fn new(queries: Vec<Clause>) -> Self {
        let mut this = Self {
            relation: "AND".into(),
            ..Self::default()
        };
        for clause in queries {
            this.record(&clause);
            this.queries.nodes.push(Node::Clause(clause));
        }
        this
    }

    /// WP_Tax_Query::__construct( $tax_query ).
    pub fn from_array(tax_query: &PhpArray) -> Result<Self, QueryError> {
        let mut this = Self::default();
        this.relation = match tax_query.get(&key("relation")) {
            Some(relation) => sanitize_relation(relation)?,
            None => "AND".into(),
        };
        this.queries = this.sanitize_query(tax_query)?;
        Ok(this)
    }

    /// Append a first-order clause, as `$tax_query[] = array( ... )` does
    /// before construction.
    pub fn push(&mut self, clause: Clause) {
        self.record(&clause);
        self.queries.nodes.push(Node::Clause(clause));
    }

    /// The queried_terms bookkeeping of sanitize_query.
    fn record(&mut self, clause: &Clause) {
        if clause.taxonomy.is_empty() || clause.operator == "NOT IN" {
            return;
        }
        if !self
            .queried_terms
            .iter()
            .any(|(t, _, _)| *t == clause.taxonomy)
        {
            self.queried_terms
                .push((clause.taxonomy.clone(), Vec::new(), String::new()));
        }
        let entry = self
            .queried_terms
            .iter_mut()
            .find(|(t, _, _)| *t == clause.taxonomy)
            .expect("queried taxonomy");
        // terms/field are set once per taxonomy (isset checks).
        if !clause.terms.is_empty() && entry.1.is_empty() {
            entry.1 = clause.terms.clone();
        }
        if !clause.field.is_empty() && entry.2.is_empty() {
            entry.2 = clause.field.clone();
        }
    }

    /// WP_Tax_Query::sanitize_query.
    fn sanitize_query(&mut self, queries: &PhpArray) -> Result<Group, QueryError> {
        let mut group = Group::default();
        for (k, query) in queries.iter() {
            if matches!(k, Key::String(name) if name == b"relation") {
                group.relation = Some(sanitize_relation(query)?);
                continue;
            }
            let Value::Array(array) = query else { continue };
            if is_first_order(array) {
                let get = |name: &str| array.get(&key(name));
                let taxonomy = match get("taxonomy") {
                    None => String::new(),
                    Some(v) => scalar_text(v, "non-scalar tax query taxonomies")?,
                };
                let terms = match get("terms") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Array(list)) => list.iter().map(|(_, v)| v.clone()).collect(),
                    Some(Value::Object { .. }) => {
                        return Err(QueryError::Unsupported("object tax query terms"));
                    }
                    Some(other) => vec![other.clone()],
                };
                let field = match get("field") {
                    None => "term_id".into(),
                    Some(v) => scalar_text(v, "non-scalar tax query fields")?,
                };
                let operator = match get("operator") {
                    None => "IN".into(),
                    Some(v) => scalar_text(v, "non-scalar tax query operators")?,
                };
                let include_children = get("include_children").is_none_or(Value::to_bool);
                let clause = Clause {
                    taxonomy,
                    terms,
                    field,
                    operator,
                    include_children,
                };
                self.record(&clause);
                group.nodes.push(Node::Clause(clause));
            } else {
                let mut nested = self.sanitize_query(array)?;
                if nested.relation.is_some() || !nested.nodes.is_empty() {
                    // All queries with children must have a relation.
                    nested.relation.get_or_insert_with(|| "AND".into());
                    group.nodes.push(Node::Nested(nested));
                }
            }
        }
        Ok(group)
    }

    /// `! empty( $tax_query->queries )`.
    pub fn is_empty(&self) -> bool {
        self.queries.relation.is_none() && self.queries.nodes.is_empty()
    }

    /// The top-level first-order clauses (parse_query's flag loop).
    pub fn first_order(&self) -> impl Iterator<Item = &Clause> {
        self.queries.nodes.iter().filter_map(|node| match node {
            Node::Clause(clause) => Some(clause),
            Node::Nested(_) => None,
        })
    }

    /// WP_Tax_Query::get_sql($primary_table, $primary_id_column).
    pub fn get_sql<C: QueryContext>(
        &self,
        ctx: &mut C,
        primary_table: &str,
        primary_id_column: &str,
    ) -> Result<Sql, QueryError> {
        self.get_sql_clauses(ctx, primary_table, primary_id_column)
    }

    /// WP_Tax_Query::get_sql_clauses().
    pub fn get_sql_clauses<C: QueryContext>(
        &self,
        ctx: &mut C,
        primary_table: &str,
        primary_id_column: &str,
    ) -> Result<Sql, QueryError> {
        let mut aliases: Vec<String> = Vec::new();
        let (join, where_) = self.sql_for_query(
            ctx,
            &self.queries,
            0,
            &mut aliases,
            primary_table,
            primary_id_column,
        )?;
        Ok(Sql {
            join,
            where_: if where_.is_empty() {
                where_
            } else {
                format!(" AND {where_}")
            },
        })
    }

    /// WP_Tax_Query::find_compatible_table_alias($clause, $parent_query) over
    /// sibling `(operator, alias)` tuples.
    pub fn find_compatible_table_alias(
        clause_operator: &str,
        parent_relation: Option<&str>,
        siblings: &[(String, Option<String>)],
    ) -> Option<String> {
        if clause_operator != "IN" || parent_relation != Some("OR") {
            return None;
        }
        siblings
            .iter()
            .find(|(op, alias)| {
                !op.is_empty()
                    && op != "0"
                    && op.eq_ignore_ascii_case("IN")
                    && alias.as_ref().is_some_and(|a| !a.is_empty() && a != "0")
            })
            .and_then(|(_, alias)| alias.clone())
            .map(|alias| {
                alias
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '_' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect::<String>()
            })
    }

    /// WP_Tax_Query::find_compatible_table_alias($clause, $parent_query) on PHP
    /// arrays, returning `Value::Bool(false)` or `Value::String(alias)`.
    pub fn find_compatible_table_alias_array(clause: &PhpArray, parent_query: &PhpArray) -> Value {
        let clause_op = match clause.get(&key("operator")) {
            Some(Value::String(s)) => String::from_utf8_lossy(s).into_owned(),
            _ => return Value::Bool(false),
        };
        if clause_op != "IN" {
            return Value::Bool(false);
        }
        let parent_rel = match parent_query.get(&key("relation")) {
            Some(Value::String(s)) => String::from_utf8_lossy(s).into_owned(),
            _ => return Value::Bool(false),
        };
        if parent_rel != "OR" {
            return Value::Bool(false);
        }
        let mut siblings = Vec::new();
        for (_, v) in parent_query.iter() {
            let Value::Array(sibling) = v else {
                continue;
            };
            if !is_first_order(sibling) {
                continue;
            }
            let alias = sibling
                .get(&key("alias"))
                .filter(|v| v.to_bool())
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned());
            let op = sibling
                .get(&key("operator"))
                .filter(|v| v.to_bool())
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            if alias.is_none() || op.is_empty() {
                continue;
            }
            siblings.push((op, alias));
        }
        match Self::find_compatible_table_alias(&clause_op, Some(&parent_rel), &siblings) {
            Some(alias) => Value::String(alias.into_bytes()),
            None => Value::Bool(false),
        }
    }

    /// WP_Tax_Query::get_sql_for_query.
    fn sql_for_query<C: QueryContext>(
        &self,
        ctx: &mut C,
        group: &Group,
        depth: usize,
        aliases: &mut Vec<String>,
        table: &str,
        column: &str,
    ) -> Result<(String, String), QueryError> {
        let indent = "  ".repeat(depth);
        let mut joins: Vec<String> = Vec::new();
        let mut wheres: Vec<String> = Vec::new();
        // Earlier first-order siblings: (operator, alias) once processed.
        let mut siblings: Vec<(String, Option<String>)> = Vec::new();
        for node in &group.nodes {
            match node {
                Node::Clause(clause) => {
                    let (clause_joins, clause_where) = self.sql_for_clause(
                        ctx,
                        clause,
                        group,
                        &mut siblings,
                        aliases,
                        table,
                        column,
                    )?;
                    wheres.push(clause_where.unwrap_or_default());
                    joins.extend(clause_joins);
                }
                Node::Nested(nested) => {
                    let (join, where_) =
                        self.sql_for_query(ctx, nested, depth + 1, aliases, table, column)?;
                    wheres.push(where_);
                    joins.push(join);
                }
            }
        }
        // array_filter: '' and '0' are empty.
        let keep = |s: &String| !s.is_empty() && s != "0";
        let joins: Vec<String> = joins.into_iter().filter(keep).collect();
        let wheres: Vec<String> = wheres.into_iter().filter(keep).collect();
        let relation = group.relation.as_deref().unwrap_or("AND");
        let mut unique: Vec<String> = Vec::new();
        for join in joins {
            if !unique.contains(&join) {
                unique.push(join);
            }
        }
        let where_ = if wheres.is_empty() {
            String::new()
        } else {
            format!(
                "( \n  {indent}{}\n{indent})",
                wheres.join(&format!(" \n  {indent}{relation} \n  {indent}"))
            )
        };
        Ok((unique.join(" "), where_))
    }

    /// WP_Tax_Query::get_sql_for_clause: the clause's joins and its single
    /// WHERE string (None when the clause returns an empty `where` array).
    #[allow(clippy::too_many_arguments)]
    fn sql_for_clause<C: QueryContext>(
        &self,
        ctx: &mut C,
        clause: &Clause,
        parent: &Group,
        siblings: &mut Vec<(String, Option<String>)>,
        aliases: &mut Vec<String>,
        table: &str,
        column: &str,
    ) -> Result<(Vec<String>, Option<String>), QueryError> {
        let no_results = || Ok((vec![String::new()], Some("0 = 1".to_string())));
        let Some(terms) = clean(ctx, clause)? else {
            // The clause became a WP_Error: no longer an array sibling.
            return no_results();
        };
        let prefix = ctx.table_prefix();
        let relationships = format!("{prefix}term_relationships");
        let operator = clause.operator.to_ascii_uppercase();
        let list = terms.join(",");
        let (join, where_) = match operator.as_str() {
            "IN" => {
                if terms.is_empty() {
                    siblings.push((clause.operator.clone(), None));
                    return no_results();
                }
                // find_compatible_table_alias: an IN clause under an OR
                // relation shares the first earlier IN sibling's alias.
                let shared = Self::find_compatible_table_alias(
                    &clause.operator,
                    parent.relation.as_deref(),
                    siblings,
                );
                let mut join = String::new();
                let alias = match shared {
                    Some(alias) => {
                        siblings.push((clause.operator.clone(), None));
                        alias
                    }
                    None => {
                        let i = aliases.len();
                        let alias = if i > 0 {
                            format!("tt{i}")
                        } else {
                            relationships.clone()
                        };
                        aliases.push(alias.clone());
                        siblings.push((clause.operator.clone(), Some(alias.clone())));
                        join += &format!(" LEFT JOIN {relationships}");
                        if i > 0 {
                            join += &format!(" AS {alias}");
                        }
                        join += &format!(" ON ({table}.{column} = {alias}.object_id)");
                        alias
                    }
                };
                (
                    join,
                    format!("{alias}.term_taxonomy_id {operator} ({list})"),
                )
            }
            "NOT IN" => {
                siblings.push((clause.operator.clone(), None));
                if terms.is_empty() {
                    return Ok((Vec::new(), None));
                }
                (
                    String::new(),
                    format!(
                        "{table}.{column} NOT IN (\n\t\t\t\tSELECT object_id\n\t\t\t\tFROM {relationships}\n\t\t\t\tWHERE term_taxonomy_id IN ({list})\n\t\t\t)"
                    ),
                )
            }
            "AND" => {
                siblings.push((clause.operator.clone(), None));
                if terms.is_empty() {
                    return Ok((Vec::new(), None));
                }
                (
                    String::new(),
                    format!(
                        "(\n\t\t\t\tSELECT COUNT(1)\n\t\t\t\tFROM {relationships}\n\t\t\t\tWHERE term_taxonomy_id IN ({list})\n\t\t\t\tAND object_id = {table}.{column}\n\t\t\t) = {}",
                        terms.len()
                    ),
                )
            }
            "NOT EXISTS" | "EXISTS" => {
                siblings.push((clause.operator.clone(), None));
                let taxonomy_table = format!("{prefix}term_taxonomy");
                (
                    String::new(),
                    format!(
                        "{operator} (\n\t\t\t\t\tSELECT 1\n\t\t\t\t\tFROM {relationships}\n\t\t\t\t\tINNER JOIN {taxonomy_table}\n\t\t\t\t\tON {taxonomy_table}.term_taxonomy_id = {relationships}.term_taxonomy_id\n\t\t\t\t\tWHERE {taxonomy_table}.taxonomy = {}\n\t\t\t\t\tAND {relationships}.object_id = {table}.{column}\n\t\t\t\t)",
                        quote(clause.taxonomy.as_bytes())?
                    ),
                )
            }
            _ => {
                siblings.push((clause.operator.clone(), None));
                (String::new(), String::new())
            }
        };
        Ok((vec![join], Some(where_)))
    }
}

fn term_text(value: &Value) -> Result<Vec<u8>, QueryError> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Int(n) => Ok(n.to_string().into_bytes()),
        _ => Err(QueryError::Unsupported("non-scalar tax query terms")),
    }
}

/// functions.php::wp_parse_id_list.
pub(crate) fn parse_id_list(terms: &[Value]) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::new();
    for term in terms {
        let id = term.to_int().unsigned_abs().min(i64::MAX as u64) as i64;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// WP_Tax_Query::clean_query, returning term_taxonomy_ids, or None for the
/// WP_Error (no results) cases.
fn clean<C: QueryContext>(ctx: &mut C, clause: &Clause) -> Result<Option<Vec<String>>, QueryError> {
    if clause.taxonomy.is_empty() {
        if clause.field != "term_taxonomy_id" {
            return Ok(None);
        }
        // include_children is forced off and transform_query is a no-op for
        // the term_taxonomy_id field: the parsed ID list stays.
        return Ok(Some(
            parse_id_list(&clause.terms)
                .into_iter()
                .map(|id| id.to_string())
                .collect(),
        ));
    }
    let Some(taxonomy) = registry::taxonomy(clause.taxonomy.as_bytes()) else {
        return Ok(None);
    };
    let mut field = clause.field.clone();
    let mut terms: Vec<Value> = if field == "slug" || field == "name" {
        let mut unique: Vec<Value> = Vec::new();
        for term in &clause.terms {
            if !unique.contains(term) {
                unique.push(term.clone());
            }
        }
        unique
    } else {
        parse_id_list(&clause.terms)
            .into_iter()
            .map(Value::Int)
            .collect()
    };
    if taxonomy.hierarchical && clause.include_children {
        let Some(ids) = transform(
            ctx,
            taxonomy,
            &mut terms,
            &mut field,
            "term_id",
            &clause.operator,
        )?
        else {
            return Ok(None);
        };
        let hierarchy = term_hierarchy(ctx, taxonomy)?;
        let mut children: Vec<Value> = Vec::new();
        for term in ids {
            children.extend(term_children(&hierarchy, term).into_iter().map(Value::Int));
            children.push(Value::Int(term));
        }
        terms = children;
    }
    Ok(transform(
        ctx,
        taxonomy,
        &mut terms,
        &mut field,
        "term_taxonomy_id",
        &clause.operator,
    )?
    .map(|ids| ids.into_iter().map(|id| id.to_string()).collect()))
}

/// WP_Tax_Query::transform_query via the WP_Term_Query SQL it issues
/// (`get => all`, `orderby => none`), returning integer IDs.
fn transform<C: QueryContext>(
    ctx: &mut C,
    taxonomy: &registry::Taxonomy,
    terms: &mut Vec<Value>,
    field: &mut String,
    resulting: &str,
    operator: &str,
) -> Result<Option<Vec<i64>>, QueryError> {
    let ids = |terms: &[Value]| terms.iter().map(Value::to_int).collect::<Vec<_>>();
    if terms.is_empty() || field == resulting {
        return Ok(Some(ids(terms)));
    }
    let filtered: Vec<Value> = terms.iter().filter(|t| t.to_bool()).cloned().collect();
    if filtered.is_empty() {
        terms.clear();
        *field = resulting.into();
        return Ok(Some(Vec::new()));
    }
    let condition = match field.as_str() {
        "slug" => {
            let mut slugs = Vec::new();
            for term in &filtered {
                let slug = wprs_formatting::slug::sanitize_title::<_, std::convert::Infallible>(
                    ctx,
                    &term_text(term)?,
                    b"",
                )?;
                slugs.push(sql_text(&wprs_db::esc_sql(&slug))?);
            }
            format!("t.slug IN ('{}')", slugs.join("', '"))
        }
        "term_taxonomy_id" => format!(
            "tt.term_taxonomy_id IN ({})",
            parse_id_list(&filtered)
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",")
        ),
        "name" => {
            let mut names = Vec::new();
            for term in &filtered {
                let san = wprs_model::taxonomy_api::sanitize_term_field(
                    ctx,
                    b"name",
                    Value::String(term_text(term)?),
                    0,
                    taxonomy.name.as_bytes(),
                    b"db",
                )?;
                let unslashed = crate::term_query::stripslashes(&san.to_string_bytes());
                names.push(sql_text(&wprs_db::esc_sql(&unslashed))?);
            }
            format!("t.name IN ('{}')", names.join("', '"))
        }
        _ => format!(
            "t.term_id IN ( {} )",
            parse_id_list(&filtered)
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",")
        ),
    };
    let prefix = ctx.table_prefix();
    let mut sql = format!(
        "SELECT  t.*, tt.* FROM {prefix}terms AS t  INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ({}) AND {condition}",
        quote(taxonomy.name.as_bytes())?
    );
    if !taxonomy.hierarchical {
        sql += &format!(" LIMIT {}", filtered.len());
    }
    let rows = ctx.query_rows(&sql)?;
    if operator == "AND" && rows.len() < terms.len() {
        return Ok(None);
    }
    let column = if resulting == "term_id" {
        "term_id"
    } else {
        "term_taxonomy_id"
    };
    let mut out = Vec::new();
    for row in rows {
        // t.* and tt.* both carry term_id; the later tt column wins, as in PHP.
        let value = row
            .iter()
            .rev()
            .find(|(name, _)| name == column)
            .and_then(|(_, value)| value.clone())
            .ok_or(QueryError::Database)?;
        out.push(Value::String(value).to_int());
    }
    *terms = out.iter().copied().map(Value::Int).collect();
    *field = resulting.into();
    Ok(Some(out))
}

/// taxonomy.php::_get_term_hierarchy: the `{taxonomy}_children` option,
/// rebuilt from term parents and saved when absent.
fn term_hierarchy<C: QueryContext>(
    ctx: &mut C,
    taxonomy: &registry::Taxonomy,
) -> Result<Vec<(i64, Vec<i64>)>, QueryError> {
    let option = format!("{}_children", taxonomy.name);
    let parse = |array: &PhpArray| {
        array
            .iter()
            .map(|(parent, children)| {
                let parent = match parent {
                    wprs_php::Key::Int(n) => *n,
                    wprs_php::Key::String(s) => Value::String(s.clone()).to_int(),
                };
                let children = match children {
                    Value::Array(list) => list.iter().map(|(_, v)| v.to_int()).collect(),
                    _ => Vec::new(),
                };
                (parent, children)
            })
            .collect::<Vec<_>>()
    };
    if let Value::Array(children) = wprs_options::get(ctx, &option, None)? {
        return Ok(parse(&children));
    }
    let prefix = ctx.table_prefix();
    let rows = ctx.query_rows(&format!(
        "SELECT  t.term_id, tt.parent FROM {prefix}terms AS t  INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ({}) ORDER BY t.term_id ASC",
        quote(taxonomy.name.as_bytes())?
    ))?;
    let mut children = PhpArray::new();
    for row in rows {
        let value = |name: &str| {
            row.iter()
                .find(|(n, _)| n == name)
                .and_then(|(_, v)| v.clone())
                .map_or(0, |v| Value::String(v).to_int())
        };
        let (term_id, parent) = (value("term_id"), value("parent"));
        if parent > 0 {
            let entry = children.get_mut(&wprs_php::Key::Int(parent));
            match entry {
                Some(Value::Array(list)) => {
                    let next = list.iter().count() as i64;
                    list.insert(wprs_php::Key::Int(next), Value::Int(term_id));
                }
                _ => {
                    let mut list = PhpArray::new();
                    list.insert(wprs_php::Key::Int(0), Value::Int(term_id));
                    children.insert(wprs_php::Key::Int(parent), Value::Array(list));
                }
            }
        }
    }
    wprs_options::update(ctx, &option, Value::Array(children.clone()), &Value::Null)?;
    Ok(parse(&children))
}

/// taxonomy.php::get_term_children.
fn term_children(hierarchy: &[(i64, Vec<i64>)], term: i64) -> Vec<i64> {
    let Some((_, direct)) = hierarchy.iter().find(|(parent, _)| *parent == term) else {
        return Vec::new();
    };
    let mut children = direct.clone();
    for &child in direct {
        if child == term {
            continue;
        }
        if hierarchy.iter().any(|(parent, _)| *parent == child) {
            children.extend(term_children(hierarchy, child));
        }
    }
    children
}

/// `wp-includes/taxonomy.php::get_tax_sql( $tax_query, $primary_table, $primary_id_column )`.
pub fn get_tax_sql<C: QueryContext>(
    ctx: &mut C,
    tax_query: &PhpArray,
    primary_table: &str,
    primary_id_column: &str,
) -> Result<Sql, QueryError> {
    let query = TaxQuery::from_array(tax_query)?;
    query.get_sql(ctx, primary_table, primary_id_column)
}
