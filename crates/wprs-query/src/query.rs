//! `WP_Query` conditional methods and the `query.php` template tags built on
//! them: `is_single`, `is_page`, `is_attachment`, `is_author`, `is_category`,
//! `is_tag`, `is_tax`, `is_post_type_archive`, `is_singular`, `is_feed` and
//! the flag readers (`is_home`, `is_404`, `is_main_query`, ...), plus
//! `get_query_var`, `set_query_var`, `get_queried_object` and
//! `get_queried_object_id`.

use wprs_php::{PhpArray, Value};

use crate::{
    QueryContext, QueryError,
    post_functions::{Output, PostTypes, get_page_by_path},
    wp_query::{QueriedObject, WpQuery, get_queried_object, post_field},
};

/// `array_map( 'strval', (array) $value )`.
fn strval_list(value: &Value) -> Vec<Vec<u8>> {
    match value {
        Value::Array(list) => list.iter().map(|(_, v)| v.to_string_bytes()).collect(),
        Value::Null => Vec::new(),
        other => vec![other.to_string_bytes()],
    }
}

fn empty(value: &Value) -> bool {
    !value.to_bool()
}

fn field(row: &crate::Row, name: &str) -> Vec<u8> {
    post_field(row, name).unwrap_or_default().to_vec()
}

fn queried<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
) -> Result<Option<QueriedObject>, QueryError> {
    Ok(get_queried_object(ctx, query)?.0)
}

/// The flag with this name (`is_single`, `is_404`, ...).
pub fn flag(query: &WpQuery, name: &str) -> bool {
    query
        .flags
        .named()
        .into_iter()
        .find(|(n, _)| *n == name)
        .is_some_and(|(_, v)| v)
}

/// `WP_Query::is_main_query()`.
pub fn is_main_query(query: &WpQuery) -> bool {
    query.main
}

/// `WP_Query::get( $query_var, $default_value = '' )`.
pub fn get_query_var(query: &WpQuery, var: &Value, default: &Value) -> Value {
    query
        .vars
        .get_bytes(&var.to_string_bytes())
        .cloned()
        .unwrap_or_else(|| default.clone())
}

/// `WP_Query::set( $query_var, $value )`.
pub fn set_query_var(query: &mut WpQuery, var: &Value, value: Value) {
    query
        .vars
        .insert(wprs_php::Key::from_bytes(var.to_string_bytes()), value);
}

/// `WP_Query::is_single( $post = '' )`.
pub fn is_single<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    post: &Value,
) -> Result<bool, QueryError> {
    if !query.flags.is_single {
        return Ok(false);
    }
    if empty(post) {
        return Ok(true);
    }
    let Some(QueriedObject::Post(obj)) = queried(ctx, query)? else {
        return Ok(false);
    };
    post_match(ctx, &obj, post, true)
}

/// `WP_Query::is_page( $page = '' )`.
pub fn is_page<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    page: &Value,
) -> Result<bool, QueryError> {
    if !query.flags.is_page {
        return Ok(false);
    }
    if empty(page) {
        return Ok(true);
    }
    let Some(QueriedObject::Post(obj)) = queried(ctx, query)? else {
        return Ok(false);
    };
    post_match(ctx, &obj, page, false)
}

/// The shared ID / title / name / path match of `is_single` and `is_page`.
fn post_match<C: QueryContext>(
    ctx: &mut C,
    obj: &crate::Row,
    wanted: &Value,
    single: bool,
) -> Result<bool, QueryError> {
    let wanted = strval_list(wanted);
    if wanted.contains(&field(obj, "ID"))
        || wanted.contains(&field(obj, "post_title"))
        || wanted.contains(&field(obj, "post_name"))
    {
        return Ok(true);
    }
    let id = Value::String(field(obj, "ID")).to_int();
    for path in &wanted {
        // `! strpos( $path, '/' )`: no slash, or one at position 0.
        if !path.iter().skip(1).any(|b| *b == b'/') {
            continue;
        }
        let post_types = if single {
            PostTypes::One(field(obj, "post_type"))
        } else {
            PostTypes::One(b"page".to_vec())
        };
        let found = get_page_by_path(ctx, path, Output::Object, &post_types)?;
        if let Value::Object { properties, .. } = found
            && properties.get_bytes(b"ID").map(Value::to_int) == Some(id)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `WP_Query::is_attachment( $attachment = '' )`.
pub fn is_attachment<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    attachment: &Value,
) -> Result<bool, QueryError> {
    if !query.flags.is_attachment {
        return Ok(false);
    }
    if empty(attachment) {
        return Ok(true);
    }
    let Some(QueriedObject::Post(obj)) = queried(ctx, query)? else {
        return Ok(false);
    };
    let wanted = strval_list(attachment);
    Ok(wanted.contains(&field(&obj, "ID"))
        || wanted.contains(&field(&obj, "post_title"))
        || wanted.contains(&field(&obj, "post_name")))
}

/// `WP_Query::is_author( $author = '' )`.
pub fn is_author<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    author: &Value,
) -> Result<bool, QueryError> {
    if !query.flags.is_author {
        return Ok(false);
    }
    if empty(author) {
        return Ok(true);
    }
    let Some(QueriedObject::User(id)) = queried(ctx, query)? else {
        return Ok(false);
    };
    let wanted = strval_list(author);
    if wanted.contains(&id.to_string().into_bytes()) {
        return Ok(true);
    }
    let prefix = ctx.table_prefix();
    let nickname = ctx
        .query_column(&format!(
            "SELECT meta_value FROM {prefix}usermeta WHERE user_id = {id} AND meta_key = 'nickname' ORDER BY umeta_id ASC LIMIT 1"
        ))?
        .into_iter()
        .next()
        .unwrap_or_default();
    if wanted.contains(&nickname) {
        return Ok(true);
    }
    let nicename = ctx
        .query_column(&format!(
            "SELECT user_nicename FROM {prefix}users WHERE ID = {id} LIMIT 1"
        ))?
        .into_iter()
        .next()
        .unwrap_or_default();
    Ok(wanted.contains(&nicename))
}

fn term_match<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    wanted: &Value,
) -> Result<bool, QueryError> {
    let Some(QueriedObject::Term(term)) = queried(ctx, query)? else {
        return Ok(false);
    };
    let wanted = strval_list(wanted);
    Ok(wanted.contains(&field(&term, "term_id"))
        || wanted.contains(&field(&term, "name"))
        || wanted.contains(&field(&term, "slug")))
}

/// `WP_Query::is_category( $category = '' )`.
pub fn is_category<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    category: &Value,
) -> Result<bool, QueryError> {
    if !query.flags.is_category {
        return Ok(false);
    }
    if empty(category) {
        return Ok(true);
    }
    term_match(ctx, query, category)
}

/// `WP_Query::is_tag( $tag = '' )`.
pub fn is_tag<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    tag: &Value,
) -> Result<bool, QueryError> {
    if !query.flags.is_tag {
        return Ok(false);
    }
    if empty(tag) {
        return Ok(true);
    }
    term_match(ctx, query, tag)
}

/// `WP_Query::is_tax( $taxonomy = '', $term = '' )`.
pub fn is_tax<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    taxonomy: &Value,
    term: &Value,
) -> Result<bool, QueryError> {
    if !query.flags.is_tax {
        return Ok(false);
    }
    if empty(taxonomy) {
        return Ok(true);
    }
    let Some(QueriedObject::Term(obj)) = queried(ctx, query)? else {
        return Ok(false);
    };
    let registry = wprs_model::taxonomy_api::TaxonomyRegistry::with_core_defaults();
    let queried_taxonomy = field(&obj, "taxonomy");
    let allowed = strval_list(taxonomy).into_iter().any(|name| {
        name == queried_taxonomy
            && wprs_model::taxonomy_api::taxonomy_exists(&registry, &Value::String(name))
    });
    if !allowed {
        return Ok(false);
    }
    if empty(term) {
        return Ok(true);
    }
    let wanted = strval_list(term);
    Ok(wanted.contains(&field(&obj, "term_id"))
        || wanted.contains(&field(&obj, "name"))
        || wanted.contains(&field(&obj, "slug")))
}

/// `WP_Query::is_post_type_archive( $post_types = '' )`.
pub fn is_post_type_archive(query: &WpQuery, post_types: &Value) -> bool {
    if empty(post_types) || !query.flags.is_post_type_archive {
        return query.flags.is_post_type_archive;
    }
    let mut post_type = query
        .vars
        .get_bytes(b"post_type")
        .cloned()
        .unwrap_or(Value::String(Vec::new()));
    if let Value::Array(list) = &post_type {
        let first = list
            .iter()
            .next()
            .map_or(Value::Bool(false), |(_, v)| v.clone());
        post_type = first;
    }
    let Some(object) = wprs_model::post_api::get_post_type_object(&post_type) else {
        return false;
    };
    let wanted: Vec<Value> = match post_types {
        Value::Array(list) => list.iter().map(|(_, v)| v.clone()).collect(),
        other => vec![other.clone()],
    };
    wanted
        .iter()
        .any(|w| matches!(w, Value::String(s) if s == object.name.as_bytes()))
}

/// `WP_Query::is_singular( $post_types = '' )`.
pub fn is_singular<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    post_types: &Value,
) -> Result<bool, QueryError> {
    if empty(post_types) || !query.flags.is_singular {
        return Ok(query.flags.is_singular);
    }
    let Some(QueriedObject::Post(obj)) = queried(ctx, query)? else {
        return Ok(false);
    };
    let post_type = field(&obj, "post_type");
    let wanted: Vec<Value> = match post_types {
        Value::Array(list) => list.iter().map(|(_, v)| v.clone()).collect(),
        other => vec![other.clone()],
    };
    Ok(wanted
        .iter()
        .any(|w| matches!(w, Value::String(s) if *s == post_type)))
}

/// `WP_Query::is_feed( $feeds = '' )`.
pub fn is_feed(query: &WpQuery, feeds: &Value) -> bool {
    if empty(feeds) || !query.flags.is_feed {
        return query.flags.is_feed;
    }
    let mut var = query
        .vars
        .get_bytes(b"feed")
        .cloned()
        .unwrap_or(Value::String(Vec::new()));
    if matches!(&var, Value::String(s) if s == b"feed") {
        // get_default_feed(): the default_feed filter's `rss2`.
        var = Value::String(b"rss2".to_vec());
    }
    let wanted: Vec<Value> = match feeds {
        Value::Array(list) => list.iter().map(|(_, v)| v.clone()).collect(),
        other => vec![other.clone()],
    };
    wanted.contains(&var)
}

/// Properties of the queried object for `get_queried_object()`, as plain
/// arrays (the term or post row; a user by ID).
pub fn queried_object_value<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
) -> Result<Value, QueryError> {
    Ok(match queried(ctx, query)? {
        Some(QueriedObject::Post(row)) => crate::post_functions::wp_post_value(&row),
        Some(QueriedObject::Term(row)) => {
            let mut props = PhpArray::new();
            for (name, value) in &row {
                props.insert(
                    wprs_php::Key::from_bytes(name.as_bytes().to_vec()),
                    value.clone().map_or(Value::Null, Value::String),
                );
            }
            Value::Object {
                class: "WP_Term".to_owned(),
                properties: props,
            }
        }
        Some(QueriedObject::User(id)) => Value::Int(id),
        None => Value::Null,
    })
}

fn query_var_int(query: &WpQuery, name: &str) -> Option<i64> {
    let value = get_query_var(
        query,
        &Value::String(name.as_bytes().to_vec()),
        &Value::Null,
    );
    value.to_bool().then(|| value.to_int())
}

/// `_find_post_by_old_slug( $post_type )` without the `post-queries` cache.
pub fn find_post_by_old_slug<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    post_type: &[u8],
) -> Result<i64, QueryError> {
    let prefix = ctx.table_prefix();
    let name = get_query_var(query, &Value::String(b"name".to_vec()), &Value::Null);
    let mut sql = format!(
        "SELECT post_id FROM {prefix}postmeta, {prefix}posts WHERE ID = post_id AND post_type = {} AND meta_key = '_wp_old_slug' AND meta_value = {}",
        crate::quote(post_type)?,
        crate::quote(&name.to_string_bytes())?,
    );
    if let Some(year) = query_var_int(query, "year") {
        sql.push_str(&format!(" AND YEAR(post_date) = {year}"));
    }
    if let Some(month) = query_var_int(query, "monthnum") {
        sql.push_str(&format!(" AND MONTH(post_date) = {month}"));
    }
    if let Some(day) = query_var_int(query, "day") {
        sql.push_str(&format!(" AND DAYOFMONTH(post_date) = {day}"));
    }
    Ok(ctx
        .query_column(&sql)?
        .into_iter()
        .next()
        .map_or(0, |id| Value::String(id).to_int()))
}

/// `_find_post_by_old_date( $post_type )` without the `post-queries` cache.
pub fn find_post_by_old_date<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    post_type: &[u8],
) -> Result<i64, QueryError> {
    let mut date_query = String::new();
    if let Some(year) = query_var_int(query, "year") {
        date_query.push_str(&format!(" AND YEAR(pm_date.meta_value) = {year}"));
    }
    if let Some(month) = query_var_int(query, "monthnum") {
        date_query.push_str(&format!(" AND MONTH(pm_date.meta_value) = {month}"));
    }
    if let Some(day) = query_var_int(query, "day") {
        date_query.push_str(&format!(" AND DAYOFMONTH(pm_date.meta_value) = {day}"));
    }
    if date_query.is_empty() {
        return Ok(0);
    }
    let prefix = ctx.table_prefix();
    let name =
        get_query_var(query, &Value::String(b"name".to_vec()), &Value::Null).to_string_bytes();
    let first = format!(
        "SELECT post_id FROM {prefix}postmeta AS pm_date, {prefix}posts WHERE ID = post_id AND post_type = {} AND meta_key = '_wp_old_date' AND post_name = {}{date_query}",
        crate::quote(post_type)?,
        crate::quote(&name)?,
    );
    let mut id = ctx
        .query_column(&first)?
        .into_iter()
        .next()
        .map_or(0, |v| Value::String(v).to_int());
    if id == 0 {
        let second = format!(
            "SELECT ID FROM {prefix}posts, {prefix}postmeta AS pm_slug, {prefix}postmeta AS pm_date WHERE ID = pm_slug.post_id AND ID = pm_date.post_id AND post_type = {} AND pm_slug.meta_key = '_wp_old_slug' AND pm_slug.meta_value = {} AND pm_date.meta_key = '_wp_old_date'{date_query}",
            crate::quote(post_type)?,
            crate::quote(&name)?,
        );
        id = ctx
            .query_column(&second)?
            .into_iter()
            .next()
            .map_or(0, |v| Value::String(v).to_int());
    }
    Ok(id)
}

/// PHP 8 `sort()` ordering of two scalars: numeric strings compare as numbers,
/// everything else as strings.
fn php_compare(a: &Value, b: &Value) -> std::cmp::Ordering {
    match (a.numeric_value(), b.numeric_value()) {
        (Some(x), Some(y)) => x
            .to_float()
            .partial_cmp(&y.to_float())
            .unwrap_or(std::cmp::Ordering::Equal),
        _ => a.to_string_bytes().cmp(&b.to_string_bytes()),
    }
}

fn sorted_list(values: Vec<Value>) -> Value {
    let mut values = values;
    values.sort_by(php_compare);
    let mut out = PhpArray::new();
    for (i, v) in values.into_iter().enumerate() {
        out.insert(wprs_php::Key::Int(i as i64), v);
    }
    Value::Array(out)
}

fn as_list(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(list) => list.iter().map(|(_, v)| v.clone()).collect(),
        other => vec![other.clone()],
    }
}

/// `WP_Query::generate_cache_key( $args, $sql )`: `wp_query:<md5>`.
pub fn generate_cache_key(
    query: &WpQuery,
    args: &PhpArray,
    sql: &[u8],
) -> Result<String, QueryError> {
    let mut args = args.clone();
    for name in [
        "cache_results",
        "fields",
        "lazy_load_term_meta",
        "update_post_meta_cache",
        "update_post_term_cache",
        "update_menu_item_cache",
        "suppress_filters",
    ] {
        args.remove(&wprs_php::Key::from_bytes(name.as_bytes().to_vec()));
    }
    let key = |name: &str| wprs_php::Key::from_bytes(name.as_bytes().to_vec());
    let post_type = args.get(&key("post_type")).cloned();
    let post_type = match post_type {
        Some(v) if v.to_bool() => {
            if matches!(&v, Value::String(s) if s == b"any") {
                // array_values( get_post_types( [ 'exclude_from_search' => false ] ) )
                Value::Array(
                    ["post", "page", "attachment"]
                        .iter()
                        .enumerate()
                        .map(|(i, n)| {
                            (
                                wprs_php::Key::Int(i as i64),
                                Value::String(n.as_bytes().to_vec()),
                            )
                        })
                        .fold(PhpArray::new(), |mut a, (k, v)| {
                            a.insert(k, v);
                            a
                        }),
                )
            } else {
                v
            }
        }
        _ => Value::String(if query.flags.is_attachment {
            b"attachment".to_vec()
        } else if query.flags.is_page {
            b"page".to_vec()
        } else {
            b"post".to_vec()
        }),
    };
    args.insert(key("post_type"), sorted_list(as_list(&post_type)));
    for name in ["post__in", "post_parent__in"] {
        if let Some(Value::Array(list)) = args.get(&key(name)).cloned() {
            let mut ids: Vec<i64> = Vec::new();
            for (_, v) in list.iter() {
                let id = v.to_int().abs();
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            args.insert(
                key(name),
                sorted_list(ids.into_iter().map(Value::Int).collect()),
            );
        }
    }
    if let Some(Value::Array(list)) = args.get(&key("post_name__in")).cloned() {
        let mut names: Vec<Value> = Vec::new();
        for (_, v) in list.iter() {
            if !names.contains(v) {
                names.push(v.clone());
            }
        }
        args.insert(key("post_name__in"), sorted_list(names));
    }
    if let Some(status) = args.get(&key("post_status")).cloned()
        && !matches!(status, Value::Null)
    {
        args.insert(key("post_status"), sorted_list(as_list(&status)));
    }
    if !args.iter().any(|(k, _)| k == &key("orderby")) {
        args.insert(key("orderby"), Value::String(b"date".to_vec()));
    }
    // ksort( $args )
    let mut entries: Vec<(wprs_php::Key, Value)> =
        args.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    entries.sort_by(|a, b| {
        let text = |k: &wprs_php::Key| match k {
            wprs_php::Key::Int(n) => n.to_string().into_bytes(),
            wprs_php::Key::String(s) => s.clone(),
        };
        match (&a.0, &b.0) {
            (wprs_php::Key::Int(x), wprs_php::Key::Int(y)) => x.cmp(y),
            _ => text(&a.0).cmp(&text(&b.0)),
        }
    });
    let mut sorted = PhpArray::new();
    for (k, v) in entries {
        sorted.insert(k, v);
    }
    let mut data = wprs_php::php_serialize(&Value::Array(sorted))
        .map_err(|_| QueryError::Unsupported("serializing query arguments"))?;
    data.extend_from_slice(sql);
    Ok(format!("wp_query:{}", wprs_php::functions::md5_hex(&data)))
}

/// `query.php::is_random()` (`@since 7.2.0`).
pub fn is_random(query: &WpQuery) -> bool {
    query.flags.is_random
}

/// `query.php::wp_is_random_content_redirect_enabled()` (`@since 7.2.0`).
pub fn wp_is_random_content_redirect_enabled<C: QueryContext>(ctx: &mut C) -> bool {
    wprs_hooks::apply_filters(
        ctx,
        "wp_enable_random_content_redirect",
        Value::Bool(true),
        &[],
    )
    .to_bool()
}

/// Whether a registered post type is `randomable` (`@since 7.2.0`).
///
/// Built-in `post` is `randomable => true`, `page` and `attachment` are `false`,
/// and any other post type defaults to `publicly_queryable && has_archive`.
pub fn is_post_type_randomable(post_type: &str) -> bool {
    match post_type {
        "post" => true,
        "page" | "attachment" => false,
        other => wprs_model::registry::post_type(other.as_bytes())
            .is_some_and(|pt| pt.publicly_queryable && pt.has_archive),
    }
}

/// `query.php::wp_get_random_content_post_types( WP_Query $query )` (`@since 7.2.0`).
pub fn wp_get_random_content_post_types(query: &WpQuery) -> Vec<String> {
    let raw = query.vars.get_bytes(b"post_type");
    let raw_empty = match raw {
        None | Some(Value::Null) | Some(Value::Bool(false)) => true,
        Some(Value::String(s)) => s.is_empty() || s == b"0",
        Some(Value::Array(a)) => a.is_empty(),
        _ => false,
    };

    let candidates: Vec<String> =
        if raw_empty && query.flags.is_tax && !query.tax_query.queried_terms.is_empty() {
            let mut queried_taxonomies = Vec::new();
            for (tax_name, _, _) in &query.tax_query.queried_terms {
                queried_taxonomies.push(tax_name.as_bytes());
            }
            let mut types = Vec::new();
            for pt in wprs_model::registry::POST_TYPES {
                if pt.exclude_from_search {
                    continue;
                }
                let shares_tax = wprs_model::registry::TAXONOMIES.iter().any(|t| {
                    queried_taxonomies.contains(&t.name.as_bytes())
                        && t.object_type.contains(&pt.name)
                });
                if shares_tax {
                    types.push(pt.name.to_string());
                }
            }
            types
        } else if raw_empty && !query.flags.is_search {
            vec!["post".to_string()]
        } else if raw_empty || matches!(raw, Some(Value::String(s)) if s == b"any") {
            wprs_model::registry::POST_TYPES
                .iter()
                .filter(|pt| !pt.exclude_from_search)
                .map(|pt| pt.name.to_string())
                .collect()
        } else {
            match raw {
                Some(Value::String(s)) => vec![String::from_utf8_lossy(s).into_owned()],
                Some(Value::Array(arr)) => arr
                    .iter()
                    .filter_map(|(_, v)| match v {
                        Value::String(s) => Some(String::from_utf8_lossy(s).into_owned()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            }
        };

    let mut out = Vec::new();
    for pt in candidates {
        if is_post_type_randomable(&pt) && !out.contains(&pt) {
            out.push(pt);
        }
    }
    out
}

/// `query.php::wp_is_random_content_query( WP_Query $query )` (`@since 7.2.0`).
pub fn wp_is_random_content_query<C: QueryContext>(
    ctx: &mut C,
    query: &WpQuery,
    request_method: &str,
) -> bool {
    if !query.flags.is_random
        || !query.main
        || query.admin
        || !wp_is_random_content_redirect_enabled(ctx)
    {
        return false;
    }
    if !request_method.eq_ignore_ascii_case("GET") && !request_method.eq_ignore_ascii_case("HEAD") {
        return false;
    }
    !wp_get_random_content_post_types(query).is_empty()
}
