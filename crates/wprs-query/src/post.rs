//! `wp-includes/post.php` readers over the posts table: `get_posts`,
//! `get_children`, `get_page_by_path`, `get_all_page_ids`,
//! `wp_get_recent_posts`, `get_available_post_mime_types`,
//! `wp_count_attachments`, `_get_last_post_time`, `get_lastpostdate` and
//! `get_lastpostmodified`.

use wprs_formatting::{query_arg::wp_parse_args, strings::sanitize_key};
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value, functions_php::wp_parse_id_list};

use crate::{
    QueryContext, QueryError, Row, cache, quote,
    wp_query::{WpQuery, post_field},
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

fn empty(value: Option<&Value>) -> bool {
    value.is_none_or(|v| !v.to_bool())
}

/// A `posts` row as `WP_Post::get_instance()` returns it: the declared
/// properties in order, the integer fields cast by `sanitize_post( 'raw' )`
/// and `filter` set to `raw`.
pub fn wp_post_value(row: &Row) -> Value {
    let mut properties = PhpArray::new();
    for (name, value) in row {
        let value = match (name.as_str(), value) {
            ("ID" | "post_parent" | "menu_order", Some(v)) => {
                Value::Int(Value::String(v.clone()).to_int())
            }
            (_, Some(v)) => Value::String(v.clone()),
            (_, None) => Value::Null,
        };
        put(&mut properties, name, value);
    }
    put(&mut properties, "filter", text("raw"));
    Value::Object {
        class: "WP_Post".to_owned(),
        properties,
    }
}

/// `get_object_vars( $post )` for a `WP_Post` value.
pub fn post_vars(post: &Value) -> PhpArray {
    match post {
        Value::Object { properties, .. } => properties.clone(),
        _ => PhpArray::new(),
    }
}

/// `wp-includes/post.php::get_posts( $args )`. Only the default field set
/// (whole posts) is supported; `fields` results other than whole posts are
/// an explicit refusal.
pub fn get_posts<C: QueryContext>(ctx: &mut C, args: &Value) -> Result<Vec<Row>, QueryError> {
    let mut defaults = PhpArray::new();
    put(&mut defaults, "numberposts", Value::Int(5));
    put(&mut defaults, "category", Value::Int(0));
    put(&mut defaults, "orderby", text("date"));
    put(&mut defaults, "order", text("DESC"));
    put(&mut defaults, "include", Value::Array(PhpArray::new()));
    put(&mut defaults, "exclude", Value::Array(PhpArray::new()));
    put(&mut defaults, "meta_key", text(""));
    put(&mut defaults, "meta_value", text(""));
    put(&mut defaults, "post_type", text("post"));
    put(&mut defaults, "suppress_filters", Value::Bool(true));
    let mut parsed = wp_parse_args(ctx, args, &Value::Array(defaults));

    if empty(get(&parsed, "post_status")) {
        let attachment =
            matches!(get(&parsed, "post_type"), Some(Value::String(t)) if t == b"attachment");
        put(
            &mut parsed,
            "post_status",
            text(if attachment { "inherit" } else { "publish" }),
        );
    }
    if !empty(get(&parsed, "numberposts")) && empty(get(&parsed, "posts_per_page")) {
        let n = get(&parsed, "numberposts").cloned().unwrap_or(Value::Null);
        put(&mut parsed, "posts_per_page", n);
    }
    if !empty(get(&parsed, "category")) {
        let c = get(&parsed, "category").cloned().unwrap_or(Value::Null);
        put(&mut parsed, "cat", c);
    }
    if !empty(get(&parsed, "include")) {
        let ids = wp_parse_id_list(get(&parsed, "include").unwrap_or(&Value::Null));
        put(
            &mut parsed,
            "posts_per_page",
            Value::Int(ids.iter().count() as i64),
        );
        put(&mut parsed, "post__in", Value::Array(ids));
    } else if !empty(get(&parsed, "exclude")) {
        let ids = wp_parse_id_list(get(&parsed, "exclude").unwrap_or(&Value::Null));
        put(&mut parsed, "post__not_in", Value::Array(ids));
    }
    put(&mut parsed, "ignore_sticky_posts", Value::Bool(true));
    put(&mut parsed, "no_found_rows", Value::Bool(true));
    if let Some(fields) = get(&parsed, "fields")
        && fields.to_bool()
        && !matches!(fields, Value::String(f) if f == b"all")
    {
        return Err(QueryError::Unsupported("get_posts with a fields argument"));
    }
    let mut query = WpQuery::default();
    query.query(ctx, parsed)?;
    Ok(query.posts)
}

/// `wp-includes/post.php::wp_get_recent_posts( $args, $output = ARRAY_A )`.
/// Returns `Value::Bool( false )` for no results with `OBJECT` output.
pub fn wp_get_recent_posts<C: QueryContext>(
    ctx: &mut C,
    args: &Value,
    output_array: bool,
) -> Result<Value, QueryError> {
    if args.numeric_value().is_some() {
        return Err(QueryError::Unsupported(
            "wp_get_recent_posts with an integer argument",
        ));
    }
    let mut defaults = PhpArray::new();
    put(&mut defaults, "numberposts", Value::Int(10));
    put(&mut defaults, "offset", Value::Int(0));
    put(&mut defaults, "category", Value::Int(0));
    put(&mut defaults, "orderby", text("post_date"));
    put(&mut defaults, "order", text("DESC"));
    put(&mut defaults, "include", text(""));
    put(&mut defaults, "exclude", text(""));
    put(&mut defaults, "meta_key", text(""));
    put(&mut defaults, "meta_value", text(""));
    put(&mut defaults, "post_type", text("post"));
    put(
        &mut defaults,
        "post_status",
        text("draft, publish, future, pending, private"),
    );
    put(&mut defaults, "suppress_filters", Value::Bool(true));
    let parsed = wp_parse_args(ctx, args, &Value::Array(defaults));
    let results = get_posts(ctx, &Value::Array(parsed))?;
    let mut list = PhpArray::new();
    for (i, row) in results.iter().enumerate() {
        let post = wp_post_value(row);
        list.insert(
            Key::Int(i as i64),
            if output_array {
                Value::Array(post_vars(&post))
            } else {
                post
            },
        );
    }
    if output_array {
        return Ok(Value::Array(list));
    }
    Ok(if results.is_empty() {
        Value::Bool(false)
    } else {
        Value::Array(list)
    })
}

/// The shape `get_post( $id, $output )` takes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Output {
    Object,
    ArrayA,
    ArrayN,
}

/// `get_post( $id, $output )` for an ID: the post as an object, associative
/// array or list, `Null` when missing.
pub fn get_post_output<C: QueryContext>(
    ctx: &mut C,
    id: i64,
    output: Output,
) -> Result<Value, QueryError> {
    let Some(row) = cache::get_post(ctx, id)? else {
        return Ok(Value::Null);
    };
    let post = wp_post_value(&row);
    if output == Output::Object {
        return Ok(post);
    }
    // WP_Post::to_array(): the object vars plus the four magic properties
    // (WP_Post::__isset() is true for all of them).
    let mut vars = post_vars(&post);
    let post_id = post_field(&row, "ID").map_or(0, |v| Value::String(v.to_vec()).to_int());
    let ancestors = post_ancestors(ctx, &row)?;
    let mut list = PhpArray::new();
    for (i, a) in ancestors.into_iter().enumerate() {
        list.insert(Key::Int(i as i64), Value::Int(a));
    }
    put(&mut vars, "ancestors", Value::Array(list));
    let template =
        cache::get_meta_values(ctx, cache::MetaGroup::Post, post_id, b"_wp_page_template")?;
    put(
        &mut vars,
        "page_template",
        Value::String(template.into_iter().next().unwrap_or_default()),
    );
    // A post without term relationships has no categories or tags.
    put(&mut vars, "post_category", Value::Array(PhpArray::new()));
    put(&mut vars, "tags_input", Value::Array(PhpArray::new()));
    Ok(shape(
        &Value::Object {
            class: "WP_Post".to_owned(),
            properties: vars,
        },
        output,
    ))
}

/// `get_post_ancestors( $post )` for a post row.
pub fn post_ancestors<C: QueryContext>(ctx: &mut C, row: &Row) -> Result<Vec<i64>, QueryError> {
    let int = |row: &Row, name: &str| {
        post_field(row, name).map_or(0, |v| Value::String(v.to_vec()).to_int())
    };
    let (id, parent) = (int(row, "ID"), int(row, "post_parent"));
    if parent == 0 || parent == id {
        return Ok(Vec::new());
    }
    let mut ancestors = vec![parent];
    let mut current = parent;
    while let Some(ancestor) = cache::get_post(ctx, current)? {
        let next = int(&ancestor, "post_parent");
        if next == 0 || next == id || ancestors.contains(&next) {
            break;
        }
        ancestors.push(next);
        current = next;
    }
    Ok(ancestors)
}

fn shape(post: &Value, output: Output) -> Value {
    match output {
        Output::Object => post.clone(),
        Output::ArrayA => Value::Array(post_vars(post)),
        Output::ArrayN => {
            let mut list = PhpArray::new();
            for (i, (_, v)) in post_vars(post).iter().enumerate() {
                list.insert(Key::Int(i as i64), v.clone());
            }
            Value::Array(list)
        }
    }
}

/// `wp-includes/post.php::get_children( $args = '', $output = OBJECT )` for an
/// argument that is a parent ID, a query array/string or a post object. An
/// empty argument depends on `$GLOBALS['post']`, passed as `global_parent`.
pub fn get_children<C: QueryContext>(
    ctx: &mut C,
    args: &Value,
    output: Output,
    global_parent: Option<i64>,
) -> Result<Value, QueryError> {
    let kids = Value::Array(PhpArray::new());
    let args = if !args.to_bool() {
        match global_parent {
            Some(parent) => {
                let mut a = PhpArray::new();
                put(&mut a, "post_parent", Value::Int(parent));
                Value::Array(a)
            }
            None => return Ok(kids),
        }
    } else if let Value::Object { properties, .. } = args {
        let mut a = PhpArray::new();
        put(
            &mut a,
            "post_parent",
            Value::Int(get(properties, "post_parent").map_or(0, Value::to_int)),
        );
        Value::Array(a)
    } else if args.numeric_value().is_some() {
        let mut a = PhpArray::new();
        put(&mut a, "post_parent", Value::Int(args.to_int()));
        Value::Array(a)
    } else {
        args.clone()
    };
    let mut defaults = PhpArray::new();
    put(&mut defaults, "numberposts", Value::Int(-1));
    put(&mut defaults, "post_type", text("any"));
    put(&mut defaults, "post_status", text("any"));
    put(&mut defaults, "post_parent", Value::Int(0));
    let parsed = wp_parse_args(ctx, &args, &Value::Array(defaults));
    let fields = get(&parsed, "fields").is_some_and(Value::to_bool);
    let children = get_posts(ctx, &Value::Array(parsed))?;
    if children.is_empty() {
        return Ok(kids);
    }
    if fields {
        return Err(QueryError::Unsupported(
            "get_children with a fields argument",
        ));
    }
    cache::update_post_cache(ctx, &children);
    let mut out = PhpArray::new();
    for row in &children {
        let id = crate::wp_query::post_id(row);
        out.insert(Key::Int(id), shape(&wp_post_value(row), output));
    }
    Ok(Value::Array(out))
}

/// `wp-includes/post.php::get_page_by_path( $page_path, $output = OBJECT, $post_type = 'page' )`
/// without the salted `post-queries` cache entry.
pub fn get_page_by_path<C: QueryContext>(
    ctx: &mut C,
    page_path: &[u8],
    output: Output,
    post_types: &PostTypes,
) -> Result<Value, QueryError> {
    let decoded = wprs_php::functions::urldecode(page_path);
    let encoded = wprs_formatting::query_arg::rawurlencode(&decoded);
    let encoded = replace(&replace(&encoded, b"%2F", b"/"), b"%20", b" ");
    let trimmed: &[u8] = {
        let start = encoded
            .iter()
            .position(|b| *b != b'/')
            .unwrap_or(encoded.len());
        let end = encoded
            .iter()
            .rposition(|b| *b != b'/')
            .map_or(start, |i| i + 1);
        &encoded[start..end.max(start)]
    };
    let mut parts: Vec<Vec<u8>> = Vec::new();
    for part in trimmed.split(|b| *b == b'/') {
        let title = sanitize_title_for_query(ctx, part)?;
        parts.push(title);
    }
    let in_string = parts
        .iter()
        .map(|p| quote(p))
        .collect::<Result<Vec<_>, _>>()?
        .join(",");
    let types: Vec<Vec<u8>> = match post_types {
        PostTypes::One(t) => vec![t.clone(), b"attachment".to_vec()],
        PostTypes::Many(list) => list.clone(),
    };
    let type_in = types
        .iter()
        .map(|t| quote(t))
        .collect::<Result<Vec<_>, _>>()?
        .join(",");
    let prefix = ctx.table_prefix();
    let rows = ctx.query_rows(&format!(
        "SELECT ID, post_name, post_parent, post_type FROM {prefix}posts WHERE post_name IN ({in_string}) AND post_type IN ({type_in})"
    ))?;
    // OBJECT_K: keyed by ID, a repeated ID keeps its first position.
    let mut pages: Vec<(i64, Row)> = Vec::new();
    for row in rows {
        let id = Value::String(post_field(&row, "ID").unwrap_or_default().to_vec()).to_int();
        match pages.iter().position(|(k, _)| *k == id) {
            Some(i) => pages[i].1 = row,
            None => pages.push((id, row)),
        }
    }
    let revparts: Vec<&Vec<u8>> = parts.iter().rev().collect();
    let name = |row: &Row| post_field(row, "post_name").unwrap_or_default().to_vec();
    let parent_of = |row: &Row| {
        Value::String(post_field(row, "post_parent").unwrap_or_default().to_vec()).to_int()
    };
    let mut found_id = 0;
    for (_, page) in &pages {
        if name(page) != *revparts[0] {
            continue;
        }
        let mut count = 0;
        let mut p = page;
        while parent_of(p) != 0 {
            let parent_id = parent_of(p);
            let Some((_, parent)) = pages.iter().find(|(k, _)| *k == parent_id) else {
                break;
            };
            count += 1;
            if count >= revparts.len() || name(parent) != *revparts[count] {
                break;
            }
            p = parent;
        }
        if parent_of(p) == 0 && revparts.len() == count + 1 && name(p) == *revparts[count] {
            found_id = Value::String(post_field(page, "ID").unwrap_or_default().to_vec()).to_int();
            let page_type = post_field(page, "post_type").unwrap_or_default();
            if let PostTypes::One(t) = post_types
                && page_type == t.as_slice()
            {
                break;
            }
        }
    }
    if found_id != 0 {
        return get_post_output(ctx, found_id, output);
    }
    Ok(Value::Null)
}

/// The `$post_type` argument of `get_page_by_path`.
pub enum PostTypes {
    One(Vec<u8>),
    Many(Vec<Vec<u8>>),
}

fn replace(subject: &[u8], search: &[u8], with: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(subject.len());
    let mut i = 0;
    while i < subject.len() {
        if subject[i..].starts_with(search) {
            out.extend_from_slice(with);
            i += search.len();
        } else {
            out.push(subject[i]);
            i += 1;
        }
    }
    out
}

/// `sanitize_title_for_query( $title )`: `sanitize_title( $title, '', 'query' )`.
fn sanitize_title_for_query<C: QueryContext>(
    ctx: &mut C,
    title: &[u8],
) -> Result<Vec<u8>, QueryError> {
    wprs_formatting::slug::sanitize_title_for_query::<C, ()>(ctx, title)
        .map_err(|_| QueryError::Unsupported("sanitize_title_for_query"))
}

/// `wp-includes/post.php::get_all_page_ids()`.
pub fn get_all_page_ids<C: QueryContext>(ctx: &mut C) -> Result<Vec<Vec<u8>>, QueryError> {
    let key = Value::String(b"all_page_ids".to_vec());
    if let Ok(lookup) = ctx.cache().get(&key, b"posts", false)
        && lookup.found
        && let Value::Array(list) = lookup.value
    {
        return Ok(list.iter().map(|(_, v)| v.to_string_bytes()).collect());
    }
    let prefix = ctx.table_prefix();
    let ids = ctx.query_column(&format!(
        "SELECT ID FROM {prefix}posts WHERE post_type = 'page'"
    ))?;
    let mut list = PhpArray::new();
    for (i, id) in ids.iter().enumerate() {
        list.insert(Key::Int(i as i64), Value::String(id.clone()));
    }
    let _ = ctx.cache().add(&key, Value::Array(list), b"posts", 0);
    Ok(ids)
}

/// `wp-includes/post.php::get_available_post_mime_types( $type = 'attachment' )`.
pub fn get_available_post_mime_types<C: QueryContext>(
    ctx: &mut C,
    kind: &[u8],
) -> Result<Vec<Vec<u8>>, QueryError> {
    let filtered = apply_filters(
        ctx,
        "pre_get_available_post_mime_types",
        Value::Null,
        &[Value::String(kind.to_vec())],
    );
    let mime_types: Vec<Vec<u8>> = if let Value::Array(list) = &filtered {
        list.iter().map(|(_, v)| v.to_string_bytes()).collect()
    } else {
        let prefix = ctx.table_prefix();
        ctx.query_column(&format!(
            "SELECT DISTINCT post_mime_type FROM {prefix}posts WHERE post_type = {} AND post_mime_type != ''",
            quote(kind)?
        ))?
    };
    Ok(mime_types
        .into_iter()
        .filter(|m| !m.is_empty() && m.as_slice() != b"0")
        .collect())
}

/// `wp-includes/post.php::wp_count_attachments( $mime_type = '' )`: the counts
/// object's properties (`trash` last).
pub fn wp_count_attachments<C: QueryContext>(
    ctx: &mut C,
    mime_type: &Value,
) -> Result<Value, QueryError> {
    let suffix = if mime_type.to_bool() {
        let parts: Vec<Vec<u8>> = match mime_type {
            Value::Array(list) => list.iter().map(|(_, v)| v.to_string_bytes()).collect(),
            other => vec![other.to_string_bytes()],
        };
        let mut key = b":".to_vec();
        key.extend(replace(&parts.join(&b'-'), b"/", b"_"));
        key
    } else {
        Vec::new()
    };
    let mut cache_key = b"attachments".to_vec();
    cache_key.extend(suffix);
    let key = Value::String(cache_key);
    let cached = match ctx.cache().get(&key, b"counts", false) {
        Ok(l) if l.found => Some(l.value),
        _ => None,
    };
    let counts = match cached {
        Some(Value::Object { properties, .. }) => properties,
        _ => {
            let and = wprs_model::post_api::wp_post_mime_type_where(mime_type, b"");
            let and = String::from_utf8_lossy(&and).into_owned();
            let prefix = ctx.table_prefix();
            let rows = ctx.query_rows(&format!(
                "SELECT post_mime_type, COUNT( * ) AS num_posts FROM {prefix}posts WHERE post_type = 'attachment' AND post_status != 'trash' {and} GROUP BY post_mime_type"
            ))?;
            let mut counts = PhpArray::new();
            for row in rows {
                let mime = post_field(&row, "post_mime_type")
                    .unwrap_or_default()
                    .to_vec();
                let num = post_field(&row, "num_posts").unwrap_or_default().to_vec();
                counts.insert(Key::from_bytes(mime), Value::String(num));
            }
            let trash = ctx.query_column(&format!(
                "SELECT COUNT( * ) FROM {prefix}posts WHERE post_type = 'attachment' AND post_status = 'trash' {and}"
            ))?;
            put(
                &mut counts,
                "trash",
                trash.into_iter().next().map_or(Value::Null, Value::String),
            );
            let _ = ctx.cache().set(
                &key,
                Value::Object {
                    class: "stdClass".to_owned(),
                    properties: counts.clone(),
                },
                b"counts",
                0,
            );
            counts
        }
    };
    Ok(apply_filters(
        ctx,
        "wp_count_attachments",
        Value::Object {
            class: "stdClass".to_owned(),
            properties: counts,
        },
        std::slice::from_ref(mime_type),
    ))
}

/// `wp-includes/post.php::_get_last_post_time( $timezone, $field, $post_type = 'any' )`.
pub fn get_last_post_time<C: QueryContext>(
    ctx: &mut C,
    timezone: &[u8],
    field: &[u8],
    post_type: &[u8],
) -> Result<Value, QueryError> {
    if field != b"date" && field != b"modified" {
        return Ok(Value::Bool(false));
    }
    let timezone = timezone.to_ascii_lowercase();
    let field_str = String::from_utf8_lossy(field).into_owned();
    let tz_str = String::from_utf8_lossy(&timezone).into_owned();
    let mut key = format!("lastpost{field_str}:{tz_str}").into_bytes();
    if post_type != b"any" {
        key.push(b':');
        key.extend(match sanitize_key(ctx, post_type) {
            Value::String(s) => s,
            other => other.to_string_bytes(),
        });
    }
    let cache_key = Value::String(key.clone());
    if let Ok(lookup) = ctx.cache().get(&cache_key, b"timeinfo", false)
        && lookup.found
    {
        return Ok(lookup.value);
    }
    let post_types = if post_type == b"any" {
        "'post', 'page', 'attachment'".to_owned()
    } else {
        let sanitized = match sanitize_key(ctx, post_type) {
            Value::String(s) => s,
            other => other.to_string_bytes(),
        };
        let escaped = wprs_db::esc_sql(&sanitized);
        format!("'{}'", String::from_utf8_lossy(&escaped))
    };
    let prefix = ctx.table_prefix();
    let sql = match timezone.as_slice() {
        b"gmt" => format!(
            "SELECT post_{field_str}_gmt FROM {prefix}posts WHERE post_status = 'publish' AND post_type IN ({post_types}) ORDER BY post_{field_str}_gmt DESC LIMIT 1"
        ),
        b"blog" => format!(
            "SELECT post_{field_str} FROM {prefix}posts WHERE post_status = 'publish' AND post_type IN ({post_types}) ORDER BY post_{field_str}_gmt DESC LIMIT 1"
        ),
        b"server" => format!(
            "SELECT DATE_ADD(post_{field_str}_gmt, INTERVAL '0' SECOND) FROM {prefix}posts WHERE post_status = 'publish' AND post_type IN ({post_types}) ORDER BY post_{field_str}_gmt DESC LIMIT 1"
        ),
        _ => return Ok(Value::Bool(false)),
    };
    let date = ctx.query_column(&sql)?.into_iter().next();
    match date {
        Some(date) if Value::String(date.clone()).to_bool() => {
            let value = Value::String(date);
            let _ = ctx.cache().set(&cache_key, value.clone(), b"timeinfo", 0);
            Ok(value)
        }
        _ => Ok(Value::Bool(false)),
    }
}

/// `wp-includes/post.php::get_lastpostdate( $timezone = 'server', $post_type = 'any' )`.
pub fn get_lastpostdate<C: QueryContext>(
    ctx: &mut C,
    timezone: &[u8],
    post_type: &[u8],
) -> Result<Value, QueryError> {
    let date = get_last_post_time(ctx, timezone, b"date", post_type)?;
    Ok(apply_filters(
        ctx,
        "get_lastpostdate",
        date,
        &[Value::String(timezone.to_vec()), text("date")],
    ))
}

/// `wp-includes/post.php::get_lastpostmodified( $timezone = 'server', $post_type = 'any' )`.
pub fn get_lastpostmodified<C: QueryContext>(
    ctx: &mut C,
    timezone: &[u8],
    post_type: &[u8],
) -> Result<Value, QueryError> {
    let timezone = timezone.to_ascii_lowercase();
    let pre = apply_filters(
        ctx,
        "pre_get_lastpostmodified",
        Value::Bool(false),
        &[
            Value::String(timezone.clone()),
            Value::String(post_type.to_vec()),
        ],
    );
    if !matches!(pre, Value::Bool(false)) {
        return Ok(pre);
    }
    let lastpostdate = get_lastpostdate(ctx, &timezone, post_type)?;
    let mut modified = get_last_post_time(ctx, &timezone, b"modified", post_type)?;
    // `$lastpostdate > $lastpostmodified`: PHP compares the date strings
    // (false against a string compares as a boolean).
    let newer = match (&lastpostdate, &modified) {
        (Value::String(a), Value::String(b)) => a > b,
        (a, b) => a.to_bool() && !b.to_bool(),
    };
    if newer {
        modified = lastpostdate;
    }
    Ok(apply_filters(
        ctx,
        "get_lastpostmodified",
        modified,
        &[Value::String(timezone), Value::String(post_type.to_vec())],
    ))
}

/// `wp-includes/post.php::_prime_post_parent_id_caches( $ids )`: caches
/// `post_parent:<id>` in the `posts` group for the IDs not yet cached.
pub fn prime_post_parent_id_caches<C: QueryContext>(
    ctx: &mut C,
    ids: &[Value],
) -> Result<(), QueryError> {
    let mut unique: Vec<i64> = Vec::new();
    for id in ids {
        if wprs_hooks::validate_cache_id(ctx, id, false) {
            let int = id.to_int();
            if !unique.contains(&int) {
                unique.push(int);
            }
        }
    }
    if unique.is_empty() {
        return Ok(());
    }
    let mut missing = Vec::new();
    for id in &unique {
        let key = Value::String(format!("post_parent:{id}").into_bytes());
        let found = ctx
            .cache()
            .get(&key, b"posts", false)
            .map(|l| l.found)
            .unwrap_or(false);
        if !found {
            missing.push(*id);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let prefix = ctx.table_prefix();
    let joined = missing
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let rows = ctx.query_rows(&format!(
        "SELECT {prefix}posts.ID, {prefix}posts.post_parent FROM {prefix}posts WHERE ID IN ({joined})"
    ))?;
    for row in rows {
        let id = post_field(&row, "ID").map_or(0, |v| Value::String(v.to_vec()).to_int());
        let parent =
            post_field(&row, "post_parent").map_or(0, |v| Value::String(v.to_vec()).to_int());
        let _ = ctx.cache().add(
            &Value::String(format!("post_parent:{id}").into_bytes()),
            Value::Int(parent),
            b"posts",
            0,
        );
    }
    Ok(())
}

/// `get_object_taxonomies( $post_type )` for the core types: the taxonomies
/// registered for `post`; none for the others.
fn object_taxonomies(post_type: &[u8]) -> &'static [&'static str] {
    if post_type == b"post" {
        &["category", "post_tag", "post_format"]
    } else {
        &[]
    }
}

/// `wp-includes/post.php::clean_post_cache( $post )` for a post ID.
pub fn clean_post_cache<C: QueryContext>(ctx: &mut C, post: &Value) -> Result<(), QueryError> {
    let Some(row) = cache::get_post(ctx, post.to_int())? else {
        return Ok(());
    };
    let id = crate::wp_query::post_id(&row);
    let post_type = post_field(&row, "post_type").unwrap_or_default().to_vec();
    {
        let cache = ctx.cache();
        cache.clean_post_cache(&[]);
        let _ = cache.delete(
            &Value::String(format!("post_parent:{id}").into_bytes()),
            b"posts",
        );
    }
    cache::clean_post_cache(ctx, &[id]);
    // clean_object_term_cache( $post->ID, $post->post_type )
    for taxonomy in object_taxonomies(&post_type) {
        ctx.cache().clean_object_term_cache(&[id], Some(taxonomy));
    }
    let _ = ctx
        .cache()
        .delete(&Value::String(b"wp_get_archives".to_vec()), b"general");
    wprs_hooks::do_action(
        ctx,
        "clean_post_cache",
        &[Value::Int(id), wp_post_value(&row)],
    );
    if post_type == b"page" {
        let _ = ctx
            .cache()
            .delete(&Value::String(b"all_page_ids".to_vec()), b"posts");
        wprs_hooks::do_action(ctx, "clean_page_cache", &[Value::Int(id)]);
    }
    ctx.cache().set_last_changed(b"posts");
    Ok(())
}

/// `wp-includes/taxonomy.php::update_object_term_cache( $object_ids, $object_type )`:
/// the relationship caches (and the term rows they name) for objects whose
/// relationships are not cached yet.
pub fn update_object_term_cache<C: QueryContext>(
    ctx: &mut C,
    object_ids: &[i64],
    object_types: &[Vec<u8>],
) -> Result<(), QueryError> {
    if object_ids.is_empty() {
        return Ok(());
    }
    let mut taxonomies: Vec<&'static str> = Vec::new();
    for post_type in object_types {
        for taxonomy in object_taxonomies(post_type) {
            if !taxonomies.contains(taxonomy) {
                taxonomies.push(taxonomy);
            }
        }
    }
    let mut non_cached: Vec<i64> = Vec::new();
    for taxonomy in &taxonomies {
        for id in object_ids {
            if !ctx.cache().has_object_terms(taxonomy, *id) && !non_cached.contains(id) {
                non_cached.push(*id);
            }
        }
    }
    if non_cached.is_empty() || taxonomies.is_empty() {
        return Ok(());
    }
    let prefix = ctx.table_prefix();
    let ids = non_cached
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let list = taxonomies
        .iter()
        .map(|t| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(",");
    let rows = ctx.query_rows(&format!(
        "SELECT t.*, tt.*, tr.object_id FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON tt.term_id = t.term_id INNER JOIN {prefix}term_relationships AS tr ON tr.term_taxonomy_id = tt.term_taxonomy_id WHERE tt.taxonomy IN ({list}) AND tr.object_id IN ({ids})"
    ))?;
    let mut related: std::collections::HashMap<(String, i64), Vec<i64>> =
        std::collections::HashMap::new();
    let mut term_rows = Vec::new();
    for row in rows {
        let int =
            |name: &str| post_field(&row, name).map_or(0, |v| Value::String(v.to_vec()).to_int());
        let taxonomy =
            String::from_utf8_lossy(post_field(&row, "taxonomy").unwrap_or_default()).into_owned();
        related
            .entry((taxonomy, int("object_id")))
            .or_default()
            .push(int("term_id"));
        term_rows.push(row);
    }
    for id in &non_cached {
        for taxonomy in &taxonomies {
            let terms = related
                .remove(&((*taxonomy).to_owned(), *id))
                .unwrap_or_default();
            ctx.cache().set_object_terms(taxonomy, *id, terms);
        }
    }
    cache::update_term_cache(ctx, &term_rows);
    Ok(())
}

/// `wp-includes/post.php::_prime_post_caches( $ids, $update_term_cache, $update_meta_cache )`.
pub fn prime_post_caches_full<C: QueryContext>(
    ctx: &mut C,
    ids: &[i64],
    update_term_cache: bool,
    update_meta_cache: bool,
) -> Result<(), QueryError> {
    cache::prime_post_caches(ctx, ids, update_meta_cache)?;
    if update_term_cache {
        let mut types: Vec<Vec<u8>> = Vec::new();
        for id in ids {
            if let Some(row) = cache::get_post(ctx, *id)? {
                let t = post_field(&row, "post_type").unwrap_or_default().to_vec();
                if !types.contains(&t) {
                    types.push(t);
                }
            }
        }
        update_object_term_cache(ctx, ids, &types)?;
    }
    Ok(())
}

/// `wp-includes/post.php::update_post_caches( &$posts, $post_type, $update_term_cache, $update_meta_cache )`.
pub fn update_post_caches<C: QueryContext>(
    ctx: &mut C,
    posts: &[Row],
    post_type: &Value,
    update_term_cache: bool,
    update_meta_cache: bool,
) -> Result<(), QueryError> {
    if posts.is_empty() {
        return Ok(());
    }
    cache::update_post_cache(ctx, posts);
    let ids: Vec<i64> = posts.iter().map(crate::wp_query::post_id).collect();
    let post_type = if post_type.to_bool() {
        post_type.clone()
    } else {
        Value::String(b"any".to_vec())
    };
    if update_term_cache {
        let types: Vec<Vec<u8>> = match &post_type {
            Value::Array(list) => list.iter().map(|(_, v)| v.to_string_bytes()).collect(),
            Value::String(t) if t == b"any" => {
                let mut types: Vec<Vec<u8>> = Vec::new();
                for row in posts {
                    let t = post_field(row, "post_type").unwrap_or_default().to_vec();
                    if !types.contains(&t) {
                        types.push(t);
                    }
                }
                types
            }
            other => vec![other.to_string_bytes()],
        };
        if !types.is_empty() {
            update_object_term_cache(ctx, &ids, &types)?;
        }
    }
    if update_meta_cache {
        cache::update_meta_cache(ctx, wprs_cache::MetaGroup::Post, &ids)?;
    }
    Ok(())
}

/// `wp-includes/post.php::update_post_parent_caches( $posts )`.
pub fn update_post_parent_caches<C: QueryContext>(
    ctx: &mut C,
    posts: &[Row],
) -> Result<(), QueryError> {
    let mut parents: Vec<i64> = Vec::new();
    for post in posts {
        let parent =
            post_field(post, "post_parent").map_or(0, |v| Value::String(v.to_vec()).to_int().abs());
        if parent != 0 && !parents.contains(&parent) {
            parents.push(parent);
        }
    }
    if parents.is_empty() {
        return Ok(());
    }
    // _prime_post_caches( $parent_ids, false ): terms off, meta on.
    prime_post_caches_full(ctx, &parents, false, true)
}

/// `wp-includes/post.php::get_pages( $args )`: the pages as `WP_Post` values
/// keyed as PHP leaves them (exclude_tree unsets entries), or `false`.
pub fn get_pages<C: QueryContext>(ctx: &mut C, args: &Value) -> Result<Value, QueryError> {
    let mut defaults = PhpArray::new();
    for (name, value) in [
        ("child_of", Value::Int(0)),
        ("sort_order", text("ASC")),
        ("sort_column", text("post_title")),
        ("hierarchical", Value::Int(1)),
        ("exclude", Value::Array(PhpArray::new())),
        ("include", Value::Array(PhpArray::new())),
        ("meta_key", text("")),
        ("meta_value", text("")),
        ("authors", text("")),
        ("parent", Value::Int(-1)),
        ("exclude_tree", Value::Array(PhpArray::new())),
        ("number", text("")),
        ("offset", Value::Int(0)),
        ("post_type", text("page")),
        ("post_status", text("publish")),
    ] {
        put(&mut defaults, name, value);
    }
    let parsed = wp_parse_args(ctx, args, &Value::Array(defaults));
    let arg = |name: &str| get(&parsed, name).cloned().unwrap_or(Value::Null);
    let number = arg("number").to_int();
    let offset = arg("offset").to_int();
    let mut child_of = arg("child_of").to_int();
    let mut hierarchical = arg("hierarchical");
    let mut parent = arg("parent");
    let post_type = arg("post_type");
    // in_array( $post_type, get_post_types( [ 'hierarchical' => true ] ), true ).
    if !matches!(post_type, Value::String(_))
        || !wprs_model::post_api::is_post_type_hierarchical(&post_type)
    {
        return Ok(Value::Bool(false));
    }
    // `$parent > 0`: an array is always greater than an integer.
    if (matches!(parent, Value::Array(_)) || parent.to_float() > 0.0) && child_of == 0 {
        hierarchical = Value::Bool(false);
    }
    let statuses: Vec<Value> = match arg("post_status") {
        Value::Array(list) => list.iter().map(|(_, v)| v.clone()).collect(),
        other => other
            .to_string_bytes()
            .split(|b| *b == b',')
            .map(|s| Value::String(s.to_vec()))
            .collect(),
    };
    // array_diff( $post_status, get_post_stati() ): every status must be registered.
    if statuses
        .iter()
        .any(|s| wprs_model::registry::post_status(&s.to_string_bytes()).is_none())
    {
        return Ok(Value::Bool(false));
    }
    let mut status_list = PhpArray::new();
    for (i, s) in statuses.into_iter().enumerate() {
        status_list.insert(Key::Int(i as i64), s);
    }
    let mut query = PhpArray::new();
    put(&mut query, "orderby", text("post_title"));
    put(&mut query, "order", text("ASC"));
    put(
        &mut query,
        "post__not_in",
        Value::Array(wp_parse_id_list(&arg("exclude"))),
    );
    put(&mut query, "meta_key", arg("meta_key"));
    put(&mut query, "meta_value", arg("meta_value"));
    put(&mut query, "posts_per_page", Value::Int(-1));
    put(&mut query, "offset", Value::Int(offset));
    put(&mut query, "post_type", post_type);
    put(&mut query, "post_status", Value::Array(status_list));
    put(&mut query, "update_post_term_cache", Value::Bool(false));
    put(&mut query, "update_post_meta_cache", Value::Bool(false));
    put(&mut query, "ignore_sticky_posts", Value::Bool(true));
    put(&mut query, "no_found_rows", Value::Bool(true));
    if arg("include").to_bool() {
        child_of = 0;
        parent = Value::Int(-1);
        for name in ["post__not_in", "meta_key", "meta_value"] {
            query.remove(&Key::from_bytes(name.as_bytes().to_vec()));
        }
        hierarchical = Value::Bool(false);
        put(
            &mut query,
            "post__in",
            Value::Array(wp_parse_id_list(&arg("include"))),
        );
    }
    if arg("authors").to_bool() {
        let authors = wprs_php::functions_php::wp_parse_list(&arg("authors"));
        if authors.iter().next().is_some() {
            let mut ids = PhpArray::new();
            for (_, author) in authors.iter() {
                let mut id = author.to_int();
                if id == 0 {
                    match crate::user_functions::get_data_by(ctx, b"login", author)? {
                        Some(row) => {
                            id = post_field(&row, "ID")
                                .map_or(0, |v| Value::String(v.to_vec()).to_int());
                            if id == 0 {
                                continue;
                            }
                        }
                        None => continue,
                    }
                }
                let next = ids.iter().count() as i64;
                ids.insert(Key::Int(next), Value::Int(id));
            }
            put(&mut query, "author__in", Value::Array(ids));
        }
    }
    match &parent {
        Value::Array(list) => {
            let mut ids = PhpArray::new();
            for (i, (_, v)) in list.iter().enumerate() {
                ids.insert(Key::Int(i as i64), Value::Int(v.to_int().abs()));
            }
            if ids.iter().next().is_some() {
                put(&mut query, "post_parent__in", Value::Array(ids));
            }
        }
        other if other.to_float() >= 0.0 => put(&mut query, "post_parent", other.clone()),
        _ => {}
    }
    // sort_column: a list of fields, *_modified_gmt read as *_modified.
    let order = arg("sort_order");
    let columns = wprs_php::functions_php::wp_parse_list(&arg("sort_column"));
    if columns.iter().next().is_some() {
        let mut orderby = PhpArray::new();
        for (_, column) in columns.iter() {
            let mut name = wprs_php::functions::trim_default(&column.to_string_bytes()).to_vec();
            if name == b"post_modified_gmt" || name == b"modified_gmt" {
                name.truncate(name.len() - 4);
            }
            orderby.insert(Key::from_bytes(name), order.clone());
        }
        put(&mut query, "orderby", Value::Array(orderby));
    }
    if order.to_bool() {
        put(&mut query, "order", order);
    }
    if number != 0 {
        put(&mut query, "posts_per_page", Value::Int(number));
    }
    let query = apply_filters(
        ctx,
        "get_pages_query_args",
        Value::Array(query),
        &[Value::Array(parsed.clone())],
    );
    let Value::Array(query) = query else {
        return Err(QueryError::Unsupported(
            "get_pages_query_args returning a non-array",
        ));
    };
    let mut wp_query = WpQuery::default();
    wp_query.query(ctx, query)?;
    let mut pages: Vec<Row> = wp_query.posts;
    let node = |row: &Row| wprs_model::post_api::PageNode {
        id: post_field(row, "ID").map_or(0, |v| Value::String(v.to_vec()).to_int()),
        post_parent: post_field(row, "post_parent")
            .map_or(0, |v| Value::String(v.to_vec()).to_int()),
        post_name: post_field(row, "post_name").unwrap_or_default().to_vec(),
    };
    let children_of = |pages: &[Row], id: i64| -> Vec<i64> {
        let nodes: Vec<_> = pages.iter().map(node).collect();
        wprs_model::post_api::get_page_children(id, &nodes)
            .into_iter()
            .map(|n| n.id)
            .collect()
    };
    if child_of != 0 || hierarchical.to_bool() {
        let order = children_of(&pages, child_of);
        let by_id: Vec<(i64, Row)> = pages.iter().map(|r| (node(r).id, r.clone())).collect();
        pages = order
            .into_iter()
            .filter_map(|id| by_id.iter().find(|(i, _)| *i == id).map(|(_, r)| r.clone()))
            .collect();
    }
    let mut out = PhpArray::new();
    for (i, row) in pages.iter().enumerate() {
        out.insert(Key::Int(i as i64), wp_post_value(row));
    }
    if arg("exclude_tree").to_bool() {
        let mut exclude: Vec<i64> = wp_parse_id_list(&arg("exclude_tree"))
            .iter()
            .map(|(_, v)| v.to_int())
            .collect();
        for id in exclude.clone() {
            exclude.extend(children_of(&pages, id));
        }
        for (i, row) in pages.iter().enumerate() {
            if exclude.contains(&node(row).id) {
                out.remove(&Key::Int(i as i64));
            }
        }
    }
    Ok(apply_filters(
        ctx,
        "get_pages",
        Value::Array(out),
        &[Value::Array(parsed)],
    ))
}
