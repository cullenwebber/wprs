#![forbid(unsafe_code)]
//! Request parsing and the main post query: wp-includes/class-wp.php,
//! class-wp-query.php and class-wp-tax-query.php. Ported for anonymous
//! front-end requests on a plain-permalink single site; unported query
//! features (meta queries, page paths, attachments, rewrite rules,
//! logged-in visibility) fail explicitly rather than guessing.
pub mod cache;
pub mod class_wp_matchesmapregex;
#[path = "wp_date_query.rs"]
pub mod date_query;
#[path = "wp_query/loop_state.rs"]
pub mod loop_state;
pub mod meta;
#[path = "wp_meta_query.rs"]
pub mod meta_query;
pub mod ms_load;
#[path = "post.rs"]
pub mod post_functions;
pub mod post_template;
#[path = "query.rs"]
pub mod query_tags;
#[path = "wp_rewrite.rs"]
pub mod rewrite;
#[path = "rewrite/functions.rs"]
pub mod rewrite_functions;
#[path = "wp_tax_query.rs"]
pub mod tax_query;
pub mod taxonomy_functions;
#[path = "admin_includes/taxonomy.rs"]
pub mod term_admin;
#[path = "wp_term_query.rs"]
pub mod term_query;
#[path = "taxonomy.rs"]
pub mod term_writes;
#[path = "user.rs"]
pub mod user_functions;
#[path = "wp_user_query.rs"]
pub mod user_query;
pub mod wp;
pub mod wp_network;
pub mod wp_network_query;
#[path = "wp_query/core.rs"]
pub mod wp_query;
pub mod wp_site;
pub mod wp_site_query;

use std::fmt;
use wprs_hooks::HookContext;
use wprs_options::{OptionError, OptionsWriteContext};
use wprs_php::{Key, PhpArray, Value};

#[derive(Debug)]
pub enum QueryError {
    Option(OptionError),
    Database,
    Unsupported(&'static str),
    /// wp_die() with an HTTP status (e.g. the GET/POST variable mismatch).
    Die(u16, &'static str),
}
impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Option(error) => error.fmt(f),
            Self::Database => f.write_str("Query database operation failed"),
            Self::Unsupported(part) => write!(f, "Query behavior is not implemented: {part}"),
            Self::Die(status, message) => write!(f, "{message} ({status})"),
        }
    }
}
impl std::error::Error for QueryError {}
impl From<OptionError> for QueryError {
    fn from(error: OptionError) -> Self {
        Self::Option(error)
    }
}
impl<E> From<wprs_formatting::escaping::EscapeError<E>> for QueryError {
    fn from(error: wprs_formatting::escaping::EscapeError<E>) -> Self {
        match error {
            wprs_formatting::escaping::EscapeError::Unsupported(part) => Self::Unsupported(part),
            wprs_formatting::escaping::EscapeError::Context(_) => Self::Database,
        }
    }
}

pub type Row = Vec<(String, Option<Vec<u8>>)>;

pub trait QueryContext: HookContext + OptionsWriteContext {
    /// Post types plugins registered this request (`register_post_type()`),
    /// in registration order after the core table.
    fn registered_post_types(&mut self) -> Vec<&'static wprs_model::registry::PostType> {
        Vec::new()
    }
    /// Post statuses plugins registered this request (`register_post_status()`),
    /// in registration order after the core table.
    fn registered_post_statuses(&mut self) -> Vec<&'static wprs_model::registry::PostStatus> {
        Vec::new()
    }
    fn rewrite_cache(&mut self) -> Option<&mut rewrite::RewriteCache> {
        None
    }
    /// wpdb::get_col for core-built SQL whose values are already escaped.
    fn query_column(&mut self, sql: &str) -> Result<Vec<Vec<u8>>, QueryError>;
    /// wpdb::get_results(ARRAY_A) for core-built SQL.
    fn query_rows(&mut self, sql: &str) -> Result<Vec<Row>, QueryError>;
    /// Execute a write SQL statement (INSERT/UPDATE/DELETE), returning affected rows.
    fn query_execute(&mut self, _sql: &str) -> Result<u64, QueryError> {
        Err(QueryError::Unsupported("write SQL in query context"))
    }
    /// Insert a single row with bound parameters, returning `last_insert_id()`.
    fn query_insert_row(
        &mut self,
        _table: &str,
        _fields: &[(&str, wprs_db::Field)],
    ) -> Result<u64, QueryError> {
        Err(QueryError::Unsupported("insert_row in query context"))
    }
    /// Request state behind `wp_defer_term_counting()` and the deferred queue of
    /// `wp_update_term_count()`; `None` means counting is never deferred.
    fn term_count_state(&mut self) -> Option<&mut term_writes::TermCountState> {
        None
    }
    /// `$wpdb->prefix` (active blog prefix: `wp_` or `wp_{blog_id}_`).
    fn table_prefix(&self) -> String;
    /// `$wpdb->base_prefix` (network global tables prefix, always `wp_`).
    fn base_prefix(&self) -> String {
        self.table_prefix()
    }
    /// Capability checks used by WP_Query's logged-in visibility branches.
    fn query_can(&mut self, _cap: &str, _args: &[Value]) -> Result<bool, QueryError> {
        if self.current_user_id() == 0 {
            Ok(false)
        } else {
            Err(QueryError::Unsupported("query capability context"))
        }
    }
    /// get_current_user_id().
    fn current_user_id(&self) -> u64 {
        0
    }
    /// time(): the request's current Unix time.
    fn query_time(&self) -> Result<i64, QueryError> {
        Err(QueryError::Unsupported("request time in query context"))
    }
    /// current_time( 'mysql' ) for the request (draft previews show it).
    fn query_current_time(&mut self) -> Result<Vec<u8>, QueryError> {
        Err(QueryError::Unsupported("current time in the query context"))
    }
    /// Whether _show_post_preview() added _set_preview to the_preview (a
    /// verified preview_id/preview_nonce pair on this request).
    fn show_post_preview(&self) -> bool {
        false
    }
    /// Record that _set_preview() registered _wp_preview_meta_filter on
    /// get_post_metadata for this request.
    fn activate_preview_meta(&mut self) {}
    /// Whether _set_preview() registered _wp_preview_meta_filter on this request.
    fn preview_meta_active(&self) -> bool {
        false
    }
}

pub(crate) fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}
pub(crate) fn text(value: &[u8]) -> Value {
    Value::String(value.to_vec())
}
pub(crate) fn get<'a>(vars: &'a PhpArray, name: &str) -> Option<&'a Value> {
    vars.get_bytes(name.as_bytes())
}
/// PHP isset().
pub(crate) fn isset(vars: &PhpArray, name: &str) -> bool {
    get(vars, name).is_some_and(|v| !matches!(v, Value::Null))
}
/// PHP empty().
pub(crate) fn empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty() || s == b"0",
        Some(value) => !value.to_bool(),
    }
}
pub(crate) fn var_empty(vars: &PhpArray, name: &str) -> bool {
    empty(get(vars, name))
}
pub(crate) fn is_scalar(value: Option<&Value>) -> bool {
    matches!(
        value,
        Some(Value::Int(_) | Value::Float(_) | Value::String(_) | Value::Bool(_))
    )
}
/// PHP (string) cast for scalars and null.
pub(crate) fn php_string(value: Option<&Value>) -> Result<Vec<u8>, QueryError> {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(Vec::new()),
        Some(Value::Bool(true)) => Ok(b"1".to_vec()),
        Some(Value::Int(n)) => Ok(n.to_string().into_bytes()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Float(_)) => Err(QueryError::Unsupported("float query variable strings")),
        Some(_) => Err(QueryError::Unsupported("array query variable strings")),
    }
}
/// PHP `'' != $value` (PHP 8 loose comparison against the empty string).
pub(crate) fn ne_empty_string(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_)) => true,
        Some(_) => true,
    }
}
pub(crate) fn int(value: Option<&Value>) -> i64 {
    value.map_or(0, Value::to_int)
}
pub(crate) fn absint(value: Option<&Value>) -> i64 {
    int(value).unsigned_abs().min(i64::MAX as u64) as i64
}
/// SQL text for query values. wpdb::query() refuses a statement holding
/// invalid UTF-8 (strip_invalid_text_from_query changes it) and get_results()
/// then returns null. Escaped SQL never holds a raw NUL, so a NUL marks such a
/// statement and `wprs_db::Database::query_rows`/`query_column` answer it with
/// no rows.
pub(crate) fn sql_text(bytes: &[u8]) -> Result<String, QueryError> {
    Ok(match String::from_utf8(bytes.to_vec()) {
        Ok(text) => text,
        Err(_) => String::from("\0"),
    })
}
/// wpdb::prepare('%s') quoting.
pub(crate) fn quote(bytes: &[u8]) -> Result<String, QueryError> {
    Ok(format!("'{}'", sql_text(&wprs_db::esc_sql(bytes))?))
}
