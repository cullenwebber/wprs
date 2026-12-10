//! class-wp-rest-posts-controller.php create_item/update_item and their
//! permission checks (prepare_item_for_database, handle_status_param,
//! handle_terms, handle_template, sticky), post.php wp_insert_post and
//! wp_update_post, wp_unique_post_slug, the default status-transition
//! callbacks (term counts, _publish_post_hook, _future_post_hook, the calendar
//! block option, fresh_site) and the post_updated callbacks (revisions,
//! changed slugs and dates), for posts and pages.
use crate::post_updates::save_revision;
use crate::post_writes::{
    field, local_datetime, model_error, param, sanitize_saved, set, site_time, title_slug,
};
use crate::{
    Matched, Outcome, RestContext, RestError, RestErrorResponse, cron, posts, require_unhooked,
    unsupported,
};
use chrono::{NaiveDateTime, Utc};
use wprs_db::Field;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;

const ZERO_DATE: &[u8] = b"0000-00-00 00:00:00";

/// The post write arguments validated by their handlers, not as the
/// collection's GET filters of the same names. Dispatch leaves them out of
/// the generic parameter validation of every write, whatever its route.
pub(crate) const HANDLER_VALIDATED_ARGS: [&str; 23] = [
    "id",
    "title",
    "content",
    "excerpt",
    "status",
    "slug",
    "date",
    "date_gmt",
    "password",
    "author",
    "sticky",
    "categories",
    "tags",
    "wp_pattern_category",
    "meta",
    "featured_media",
    "format",
    "template",
    "parent",
    "menu_order",
    "comment_status",
    "ping_status",
    "force",
];

/// `$post_type->cap->{$name}_posts`.
fn cap(ty: &posts::PostType, name: &str) -> Vec<u8> {
    match wprs_auth::capabilities::post_type(ty.name.as_bytes())
        .and_then(|caps| caps.get(&format!("{name}_posts")))
    {
        Some(cap) => cap.as_bytes().to_vec(),
        None => {
            let plural = if ty.name == "page" { "pages" } else { "posts" };
            format!("{name}_{plural}").into_bytes()
        }
    }
}

fn error(code: &'static str, message: &'static str, status: u16) -> Outcome {
    Ok(Err(RestErrorResponse {
        code,
        message,
        status,
    }))
}

fn quoted(value: &[u8]) -> String {
    format!("'{}'", String::from_utf8_lossy(&wprs_db::esc_sql(value)))
}

/// PHP empty() on a request value.
fn filled(args: &PhpArray, name: &str) -> bool {
    param(args, name).is_some_and(Value::to_bool)
}

fn int_arg(args: &PhpArray, name: &str) -> Result<Option<i64>, RestError> {
    match param(args, name) {
        None => Ok(None),
        Some(Value::Int(value)) => Ok(Some(*value)),
        Some(Value::String(value))
            if !value.is_empty() && value.iter().all(u8::is_ascii_digit) && value.len() < 18 =>
        {
            Ok(Some(Value::String(value.clone()).to_int()))
        }
        _ => unsupported(format!("REST post argument {name} outside integers")),
    }
}

/// The sanitized `categories`/`tags` list: an array of integer IDs (or a
/// single integer for `menus` on `nav_menu_item`).
fn term_ids(args: &PhpArray, base: &str) -> Result<Option<Vec<i64>>, RestError> {
    if base == "menus" {
        return Ok(int_arg(args, base)?.map(|id| vec![id]));
    }
    match param(args, base) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut ids = Vec::new();
            for (index, (key, value)) in items.iter().enumerate() {
                if *key != Key::Int(index as i64) {
                    return unsupported(format!("REST {base} outside integer lists"));
                }
                match value {
                    Value::Int(id) if *id >= 0 => ids.push(*id),
                    _ => return unsupported(format!("REST {base} outside integer lists")),
                }
            }
            Ok(Some(ids))
        }
        _ => unsupported(format!("REST {base} outside integer lists")),
    }
}

fn sticky_arg(args: &PhpArray) -> Result<Option<bool>, RestError> {
    match param(args, "sticky") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        _ => unsupported("REST sticky argument outside booleans"),
    }
}

/// Request arguments outside the ported subset refuse before any check runs.
fn check_supported_args(ty: &posts::PostType, args: &PhpArray) -> Result<(), RestError> {
    if param(args, "featured_media").is_some() {
        return unsupported("REST post write argument featured_media");
    }
    if let Some(format) = param(args, "format") {
        let valid = ty.formats
            && matches!(
                format,
                Value::String(s) if matches!(
                    s.as_slice(),
                    b"standard"
                        | b"aside"
                        | b"chat"
                        | b"gallery"
                        | b"link"
                        | b"image"
                        | b"quote"
                        | b"status"
                        | b"video"
                        | b"audio"
                )
            );
        if !valid {
            return unsupported("REST post write argument format");
        }
    }
    match param(args, "meta") {
        None => {}
        Some(Value::Array(meta)) if meta.is_empty() => {}
        // The footnotes meta field (registered for the types that support the
        // editor, custom fields and revisions) with a string value.
        Some(Value::Array(meta))
            if crate::post_updates::revisioned_meta_keys(ty.name).contains(&"footnotes")
                && meta.iter().all(|(key, value)| {
                    matches!(key, Key::String(k) if k == b"footnotes")
                        && matches!(value, Value::String(_))
                }) => {}
        // wp_block's registered wp_pattern_sync_status (enum partial,
        // unsynced), as the Patterns screens send it.
        Some(Value::Array(meta))
            if ty.synced_pattern
                && meta.iter().all(|(key, value)| {
                    matches!(key, Key::String(k) if k == b"wp_pattern_sync_status")
                        && matches!(value, Value::String(s) if s == b"partial" || s == b"unsynced")
                }) => {}
        Some(_) => return unsupported("REST post meta writes other than footnotes strings"),
    }
    match param(args, "template") {
        None => {}
        Some(Value::String(template)) if template.is_empty() => {}
        Some(_) => return unsupported("REST post template writes"),
    }
    if let Some(status) = param(args, "status")
        && !matches!(status, Value::String(s) if matches!(s.as_slice(), b"publish" | b"future" | b"draft" | b"pending" | b"private"))
    {
        return unsupported("REST post status outside the core statuses");
    }
    for name in ["comment_status", "ping_status"] {
        if let Some(value) = param(args, name)
            && !matches!(value, Value::String(s) if s == b"open" || s == b"closed")
        {
            return unsupported(format!("REST {name} outside open/closed"));
        }
    }
    for name in ["date", "date_gmt"] {
        match param(args, name) {
            None | Some(Value::Null) => {}
            Some(Value::String(s))
                if wprs_query::date_query::rest_parse_date(s)
                    .is_some_and(|parsed| parsed.is_some()) => {}
            Some(_) => return unsupported(format!("invalid REST {name}")),
        }
    }
    if let Some(password) = param(args, "password")
        && !matches!(password, Value::String(_))
    {
        return unsupported("REST password outside strings");
    }
    if ty.name == "post" {
        sticky_arg(args)?;
    }
    for (_, route) in ty.taxonomies {
        if let Some(base) = route.strip_prefix("/wp/v2/") {
            term_ids(args, base)?;
        }
    }
    for name in ["author", "parent", "menu_order"] {
        int_arg(args, name)?;
    }
    if ty.name == "post" && param(args, "parent").is_some() {
        return unsupported("REST parent arguments for posts");
    }
    if ty.name == "post" && param(args, "menu_order").is_some() {
        return unsupported("REST menu_order arguments for posts");
    }
    if ty.name == "page" && param(args, "excerpt").is_some() {
        return unsupported("REST page excerpt arguments");
    }
    Ok(())
}

fn rest_taxonomies(ty: &posts::PostType) -> Vec<(&'static str, &'static str)> {
    ty.taxonomies
        .iter()
        .filter_map(|(name, route)| route.strip_prefix("/wp/v2/").map(|base| (*name, base)))
        .collect()
}

/// check_assign_terms_permission.
fn can_assign_terms<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    args: &PhpArray,
) -> Result<bool, RestError> {
    for (taxonomy, base) in rest_taxonomies(ty) {
        for id in term_ids(args, base)?.unwrap_or_default() {
            if term_taxonomy_id(ctx, id, taxonomy)?.is_none() {
                continue;
            }
            if !crate::can(ctx, b"assign_term", &[Value::Int(id)])? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn current_user<C: RestContext>(ctx: &C) -> i64 {
    wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) as i64
}

/// create_item_permissions_check.
pub(crate) fn create_permission<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    args: &PhpArray,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    check_supported_args(ty, args)?;
    let code = crate::auth_required_code(ctx);
    if filled(args, "id") {
        return Ok(Err(RestErrorResponse {
            code: "rest_post_exists",
            message: "Cannot create existing post.",
            status: 400,
        }));
    }
    if let Some(author) = int_arg(args, "author")?
        && author != 0
        && author != current_user(ctx)
        && !crate::can(ctx, &cap(ty, "edit_others"), &[])?
    {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_edit_others",
            message: "Sorry, you are not allowed to create posts as this user.",
            status: code,
        }));
    }
    if filled(args, "sticky")
        && (!crate::can(ctx, &cap(ty, "edit_others"), &[])?
            || !crate::can(ctx, &cap(ty, "publish"), &[])?)
    {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_assign_sticky",
            message: "Sorry, you are not allowed to make posts sticky.",
            status: code,
        }));
    }
    if let Err(error) = posts::create_permission(ctx, ty)? {
        return Ok(Err(error));
    }
    if !can_assign_terms(ctx, ty, args)? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_assign_term",
            message: "Sorry, you are not allowed to assign the provided terms.",
            status: code,
        }));
    }
    Ok(Ok(()))
}

fn is_sticky<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    Ok(sticky_posts(ctx)?.is_some_and(|ids| ids.contains(&id)))
}

/// get_option( 'sticky_posts' ) as integers, or None when not an array.
fn sticky_posts<C: RestContext>(ctx: &mut C) -> Result<Option<Vec<i64>>, RestError> {
    let Value::Array(stickies) = wprs_options::get(ctx, "sticky_posts", None)? else {
        return Ok(None);
    };
    let mut ids: Vec<i64> = Vec::new();
    for (_, value) in stickies.iter() {
        let id = value.to_int();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(Some(ids))
}

/// update_item_permissions_check.
pub(crate) fn update_permission<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    matched: &Matched,
    args: &PhpArray,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if let Err(error) = posts::write_permission(ctx, ty, matched, false)? {
        return Ok(Err(error));
    }
    check_supported_args(ty, args)?;
    let code = crate::auth_required_code(ctx);
    let id = Value::String(matched.param("id").unwrap_or_default().to_vec()).to_int();
    if let Some(author) = int_arg(args, "author")?
        && author != 0
        && author != current_user(ctx)
        && !crate::can(ctx, &cap(ty, "edit_others"), &[])?
    {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_edit_others",
            message: "Sorry, you are not allowed to update posts as this user.",
            status: code,
        }));
    }
    if let Some(sticky) = param(args, "sticky")
        && !matches!(sticky, Value::Null)
        && is_sticky(ctx, id)? != sticky.to_bool()
        && (!crate::can(ctx, &cap(ty, "edit_others"), &[])?
            || !crate::can(ctx, &cap(ty, "publish"), &[])?)
    {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_assign_sticky",
            message: "Sorry, you are not allowed to make posts sticky.",
            status: code,
        }));
    }
    if !can_assign_terms(ctx, ty, args)? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_assign_term",
            message: "Sorry, you are not allowed to assign the provided terms.",
            status: code,
        }));
    }
    Ok(Ok(()))
}

/// A string request field: a string, or `{ raw }` for title/content/excerpt.
fn text_arg(args: &PhpArray, name: &str) -> Result<Option<Vec<u8>>, RestError> {
    match param(args, name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(Value::Array(value)) if matches!(name, "title" | "content" | "excerpt") => {
            match value.get(&Key::from_bytes(b"raw".to_vec())) {
                // The title takes `raw` only when it is not empty().
                Some(Value::String(raw)) if name == "title" && (raw.is_empty() || raw == b"0") => {
                    Ok(None)
                }
                Some(Value::String(raw)) => Ok(Some(raw.clone())),
                None => Ok(None),
                Some(_) => unsupported(format!("REST {name}.raw outside strings")),
            }
        }
        _ => unsupported(format!("REST post argument {name} outside strings")),
    }
}

/// A (site time, GMT) MySQL datetime pair.
pub(crate) type LocalAndGmt = (Vec<u8>, Vec<u8>);

/// rest_get_date_with_gmt( $date, $is_utc ): returns `None` when
/// `rest_parse_date()` rejects the string.
pub(crate) fn rest_date<C: RestContext>(
    ctx: &mut C,
    value: &[u8],
    is_utc: bool,
) -> Result<Option<LocalAndGmt>, RestError> {
    let Some(parsed) = wprs_query::date_query::rest_parse_date(value) else {
        return Err(RestError::Unsupported(
            "REST dates with trailing newline".into(),
        ));
    };
    let Some((ts, has_timezone)) = parsed else {
        return Ok(None);
    };
    if !is_utc && !has_timezone {
        let local = wprs_php::date::gmdate_mysql(ts).into_bytes();
        let gmt = gmt_from_date(ctx, &local)?;
        Ok(Some((local, gmt)))
    } else {
        let gmt = wprs_php::date::gmdate_mysql(ts).into_bytes();
        let local = site_time(ctx, ts)?;
        Ok(Some((local, gmt)))
    }
}

/// get_gmt_from_date( $local ).
pub fn gmt_from_date<C: RestContext>(ctx: &mut C, local: &[u8]) -> Result<Vec<u8>, RestError> {
    Ok(local_datetime(ctx, local)?
        .with_timezone(&Utc)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
        .into_bytes())
}

pub(crate) fn timestamp(gmt: &[u8]) -> Result<i64, RestError> {
    std::str::from_utf8(gmt)
        .ok()
        .and_then(|value| NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").ok())
        .map(|date| date.and_utc().timestamp())
        .ok_or_else(|| RestError::Unsupported("post dates outside MySQL datetimes".into()))
}

/// wp_resolve_post_date()'s validation: `^(\d{4})-(\d{1,2})-(\d{1,2})` then wp_checkdate().
fn resolved_date_valid<C: RestContext>(ctx: &mut C, date: &[u8]) -> bool {
    let digits = |from: usize, max: usize| {
        date.get(from..)
            .map(|rest| {
                rest.iter()
                    .take(max)
                    .take_while(|b| b.is_ascii_digit())
                    .count()
            })
            .unwrap_or(0)
    };
    if digits(0, 4) != 4 || date.get(4) != Some(&b'-') {
        return false;
    }
    let month_len = digits(5, 2);
    if month_len == 0 || date.get(5 + month_len) != Some(&b'-') {
        return false;
    }
    let day_len = digits(6 + month_len, 2);
    if day_len == 0 {
        return false;
    }
    let number = |from: usize, len: usize| Value::String(date[from..from + len].to_vec()).to_int();
    let year = number(0, 4);
    let month = number(5, month_len);
    let day = number(6 + month_len, day_len);
    wprs_query::date_query::wp_checkdate(ctx, month, day, year, date)
}

/// The slug subset that sanitize_title() returns unchanged.
fn plain_slug(slug: &[u8]) -> bool {
    slug.iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        && slug.len() <= 200
}

/// wp_unique_post_slug for posts and pages.
pub(crate) fn unique_post_slug<C: RestContext>(
    ctx: &mut C,
    slug: Vec<u8>,
    id: i64,
    status: &[u8],
    ty: &posts::PostType,
    parent: i64,
) -> Result<Vec<u8>, RestError> {
    Ok(
        wp_unique_post_slug_value(ctx, &slug, id, status, ty.name.as_bytes(), parent)?
            .to_string_bytes(),
    )
}

/// `wp-includes/post.php::wp_unique_post_slug( $slug, $post_id, $post_status,
/// $post_type, $post_parent )` with the default rewrite feeds and pagination base.
pub fn wp_unique_post_slug_value<C: RestContext>(
    ctx: &mut C,
    slug: &[u8],
    id: i64,
    status: &[u8],
    post_type: &[u8],
    parent: i64,
) -> Result<Value, RestError> {
    if matches!(status, b"draft" | b"pending" | b"auto-draft")
        || (status == b"inherit" && post_type == b"revision")
        || post_type == b"user_request"
    {
        return Ok(Value::String(slug.to_vec()));
    }
    let text = |v: &[u8]| Value::String(v.to_vec());
    let override_slug = wprs_hooks::apply_filters(
        ctx,
        "pre_wp_unique_post_slug",
        Value::Null,
        &[
            text(slug),
            Value::Int(id),
            text(status),
            text(post_type),
            Value::Int(parent),
        ],
    );
    if !matches!(override_slug, Value::Null) {
        return Ok(override_slug);
    }
    let prefix = ctx.table_prefix();
    let feeds: [&[u8]; 5] = [b"feed", b"rdf", b"rss", b"rss2", b"atom"];
    let hierarchical =
        wprs_model::post_api::is_post_type_hierarchical(&Value::String(post_type.to_vec()));
    if post_type != b"attachment" && hierarchical && post_type == b"nav_menu_item" {
        return Ok(text(slug));
    }
    let kind = if post_type == b"attachment" {
        0
    } else if hierarchical {
        1
    } else {
        2
    };
    // $wpdb->get_var( $check_sql ): the found post_name, if any.
    let check = |ctx: &mut C, candidate: &[u8]| -> Result<Option<Vec<u8>>, RestError> {
        let sql = match kind {
            0 => format!(
                "SELECT post_name FROM {prefix}posts WHERE post_name = {} AND ID != {id} LIMIT 1",
                quoted(candidate)
            ),
            1 => format!(
                "SELECT post_name FROM {prefix}posts WHERE post_name = {} AND post_type IN ({}, 'attachment') AND ID != {id} AND post_parent = {parent} LIMIT 1",
                quoted(candidate),
                quoted(post_type)
            ),
            _ => format!(
                "SELECT post_name FROM {prefix}posts WHERE post_name = {} AND post_type = {} AND ID != {id} LIMIT 1",
                quoted(candidate),
                quoted(post_type)
            ),
        };
        Ok(ctx.query_column(&sql)?.into_iter().next())
    };
    let truthy =
        |found: &Option<Vec<u8>>| found.as_ref().is_some_and(|f| !f.is_empty() && f != b"0");
    let found = check(ctx, slug)?;
    let reserved = feeds.contains(&slug) || slug == b"embed";
    let bad = match kind {
        0 => wprs_hooks::apply_filters(
            ctx,
            "wp_unique_post_slug_is_bad_attachment_slug",
            Value::Bool(false),
            &[text(slug)],
        )
        .to_bool(),
        1 => {
            let rest = slug.strip_prefix(b"page").unwrap_or(slug);
            let paged = !rest.is_empty() && rest.iter().all(u8::is_ascii_digit);
            let filtered = wprs_hooks::apply_filters(
                ctx,
                "wp_unique_post_slug_is_bad_hierarchical_slug",
                Value::Bool(false),
                &[text(slug), text(post_type), Value::Int(parent)],
            )
            .to_bool();
            paged || filtered
        }
        _ => {
            let mut conflicts = false;
            if post_type == b"post"
                && (!truthy(&found) || found.as_deref() != Some(slug))
                && !slug.is_empty()
                && slug.iter().all(u8::is_ascii_digit)
            {
                conflicts = date_archive_conflict(ctx, slug)?;
            }
            let filtered = wprs_hooks::apply_filters(
                ctx,
                "wp_unique_post_slug_is_bad_flat_slug",
                Value::Bool(false),
                &[text(slug), text(post_type)],
            )
            .to_bool();
            conflicts || filtered
        }
    };
    let mut result = slug.to_vec();
    if truthy(&found) || reserved || bad {
        let mut suffix = 2;
        loop {
            let suffix_text = suffix.to_string();
            let mut alt = wprs_model::post_api::_truncate_post_slug(
                slug,
                200 - (suffix_text.len() as i64 + 1),
            );
            alt.push(b'-');
            alt.extend_from_slice(suffix_text.as_bytes());
            let taken = truthy(&check(ctx, &alt)?);
            suffix += 1;
            if !taken {
                result = alt;
                break;
            }
        }
    }
    Ok(wprs_hooks::apply_filters(
        ctx,
        "wp_unique_post_slug",
        Value::String(result),
        &[
            Value::Int(id),
            text(status),
            text(post_type),
            Value::Int(parent),
            text(slug),
        ],
    ))
}

/// The numeric-slug date archive conflict of wp_unique_post_slug for posts.
fn date_archive_conflict<C: RestContext>(ctx: &mut C, slug: &[u8]) -> Result<bool, RestError> {
    let number = Value::String(slug.to_vec()).to_int();
    if number == 0 {
        return Ok(false);
    }
    let structure = crate::string_of(
        wprs_options::get(ctx, "permalink_structure", None)?,
        "permalink_structure",
    )?;
    // array_values( array_filter( explode( '/', ... ) ) ).
    let parts: Vec<&[u8]> = structure
        .split(|b| *b == b'/')
        .filter(|part| !part.is_empty() && *part != b"0")
        .collect();
    let Some(index) = parts.iter().position(|part| *part == b"%postname%") else {
        return Ok(false);
    };
    Ok(index == 0
        || (parts[index - 1] == b"%year%" && number < 13)
        || (parts[index - 1] == b"%monthnum%" && number < 32))
}

/// term_exists( (int) $id, $taxonomy )['term_taxonomy_id'].
fn term_taxonomy_id<C: RestContext>(
    ctx: &mut C,
    id: i64,
    taxonomy: &str,
) -> Result<Option<i64>, RestError> {
    if id == 0 {
        return Ok(None);
    }
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_column(&format!(
            "SELECT tt.term_taxonomy_id FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE t.term_id = {id} AND tt.taxonomy = '{taxonomy}' LIMIT 1"
        ))?
        .first()
        .map(|tt| Value::String(tt.clone()).to_int()))
}

/// wp_get_object_terms( $id, $taxonomy, fields => tt_ids ).
pub(crate) fn object_tt_ids<C: RestContext>(
    ctx: &mut C,
    id: i64,
    taxonomy: &str,
) -> Result<Vec<i64>, RestError> {
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_column(&format!(
            "SELECT tt.term_taxonomy_id FROM {prefix}term_taxonomy AS tt INNER JOIN {prefix}term_relationships AS tr ON tt.term_taxonomy_id = tr.term_taxonomy_id WHERE tt.taxonomy = '{taxonomy}' AND tr.object_id = {id} ORDER BY tt.term_taxonomy_id"
        ))?
        .into_iter()
        .map(|tt| Value::String(tt).to_int())
        .collect())
}

/// wp_get_post_categories( $id ): term IDs ordered by name.
fn post_categories<C: RestContext>(ctx: &mut C, id: i64) -> Result<Vec<i64>, RestError> {
    let prefix = ctx.table_prefix();
    Ok(ctx
        .query_column(&format!(
            "SELECT t.term_id FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id INNER JOIN {prefix}term_relationships AS tr ON tr.term_taxonomy_id = tt.term_taxonomy_id WHERE tt.taxonomy = 'category' AND tr.object_id = {id} ORDER BY t.name ASC"
        ))?
        .into_iter()
        .map(|id| Value::String(id).to_int())
        .collect())
}

/// wp_update_term_count for post taxonomies and the link taxonomy.
pub fn update_term_count<C: RestContext>(
    ctx: &mut C,
    tt_ids: &[i64],
    taxonomy: &str,
) -> Result<(), RestError> {
    if taxonomy == "link_category" {
        for hook in ["edit_term_taxonomy", "edited_term_taxonomy"] {
            require_unhooked(ctx, hook)?;
        }
        let prefix = ctx.table_prefix();
        for id in tt_ids.iter().filter(|id| **id != 0) {
            // _update_generic_term_count. Count all relationships, including
            // those of private links.
            ctx.query_column(&format!(
                "UPDATE {prefix}term_taxonomy SET count = (SELECT COUNT(*) FROM \
                 {prefix}term_relationships WHERE term_taxonomy_id = {id}) \
                 WHERE term_taxonomy_id = {id}"
            ))?;
        }
        return Ok(());
    }
    let Some(registered) = wprs_model::registry::taxonomy(taxonomy.as_bytes()) else {
        return unsupported("term counts for unregistered taxonomies");
    };
    // _update_post_term_count over the taxonomy's object types (all post
    // types here; attachment object types count differently).
    if registered.object_type.iter().any(|t| {
        t.starts_with("attachment") || wprs_model::registry::post_type(t.as_bytes()).is_none()
    }) {
        return unsupported("term counts outside post taxonomies");
    }
    let types = registered
        .object_type
        .iter()
        .map(|t| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(", ");
    for hook in ["edit_term_taxonomy", "edited_term_taxonomy"] {
        require_unhooked(ctx, hook)?;
    }
    let statuses = counted_post_statuses(ctx, taxonomy)
        .iter()
        .map(|status| format!("'{}'", String::from_utf8_lossy(&wprs_db::esc_sql(status))))
        .collect::<Vec<_>>()
        .join(", ");
    let prefix = ctx.table_prefix();
    for tt_id in tt_ids.iter().filter(|id| **id != 0) {
        let count = ctx
            .query_column(&format!(
                "SELECT COUNT(*) FROM {prefix}term_relationships, {prefix}posts WHERE {prefix}posts.ID = {prefix}term_relationships.object_id AND post_status IN ({statuses}) AND post_type IN ({types}) AND term_taxonomy_id = {tt_id}"
            ))?
            .first()
            .map(|count| Value::String(count.clone()).to_int())
            .unwrap_or(0);
        ctx.update_rows(
            "term_taxonomy",
            &[("count", Field::Int(count))],
            &[("term_taxonomy_id", Field::Int(*tt_id))],
        )
        .map_err(model_error)?;
    }
    Ok(())
}

/// apply_filters( 'update_post_term_count_statuses', array( 'publish' ), $taxonomy ):
/// the statuses whose posts a term count includes.
pub(crate) fn counted_post_statuses<C: RestContext>(ctx: &mut C, taxonomy: &str) -> Vec<Vec<u8>> {
    let mut props = PhpArray::new();
    props.insert(
        wprs_php::Key::from_bytes(b"name".to_vec()),
        Value::String(taxonomy.as_bytes().to_vec()),
    );
    let mut list = PhpArray::new();
    list.insert(wprs_php::Key::Int(0), Value::String(b"publish".to_vec()));
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "update_post_term_count_statuses",
        Value::Array(list),
        &[Value::Object {
            class: "WP_Taxonomy".into(),
            properties: props,
        }],
    );
    match filtered {
        Value::Array(list) => list.iter().map(|(_, v)| v.to_string_bytes()).collect(),
        other => vec![other.to_string_bytes()],
    }
}

/// wp_set_object_terms( $id, $term_ids, $taxonomy ) with integer IDs.
pub(crate) fn set_object_terms<C: RestContext>(
    ctx: &mut C,
    id: i64,
    terms: &[i64],
    taxonomy: &str,
) -> Result<(), RestError> {
    for hook in [
        "add_term_relationship",
        "added_term_relationship",
        "delete_term_relationships",
        "deleted_term_relationships",
        "set_object_terms",
        "wp_get_object_terms",
        "get_object_terms",
        "wp_get_object_terms_args",
        "pre_insert_term",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let old = object_tt_ids(ctx, id, taxonomy)?;
    let prefix = ctx.table_prefix();
    let mut tt_ids = Vec::new();
    let mut new = Vec::new();
    for term in terms {
        let Some(tt_id) = term_taxonomy_id(ctx, *term, taxonomy)? else {
            // A nonexistent integer term ID is skipped.
            continue;
        };
        tt_ids.push(tt_id);
        if !ctx
            .query_column(&format!("SELECT term_taxonomy_id FROM {prefix}term_relationships WHERE object_id = {id} AND term_taxonomy_id = {tt_id}"))?
            .is_empty()
        {
            continue;
        }
        ctx.insert_row(
            "term_relationships",
            &[
                ("object_id", Field::Int(id)),
                ("term_taxonomy_id", Field::Int(tt_id)),
            ],
        )
        .map_err(model_error)?;
        new.push(tt_id);
    }
    if !new.is_empty() {
        update_term_count(ctx, &new, taxonomy)?;
    }
    let removed: Vec<i64> = old.into_iter().filter(|tt| !tt_ids.contains(tt)).collect();
    if !removed.is_empty() {
        // wp_remove_object_terms.
        let list = removed
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join("', '");
        ctx.query_column(&format!(
            "DELETE FROM {prefix}term_relationships WHERE object_id = {id} AND term_taxonomy_id IN ('{list}')"
        ))?;
        update_term_count(ctx, &removed, taxonomy)?;
    }
    Ok(())
}

fn meta_hooks<C: RestContext>(ctx: &mut C, key: &str) -> Result<(), RestError> {
    for hook in [
        "add_post_metadata".to_string(),
        "update_post_metadata".to_string(),
        "delete_post_metadata".to_string(),
        "get_post_metadata".to_string(),
        format!("sanitize_post_meta_{key}"),
        format!("sanitize_post_meta_{key}_for_post"),
        format!("sanitize_post_meta_{key}_for_page"),
        "add_post_meta".to_string(),
        "added_post_meta".to_string(),
        "update_post_meta".to_string(),
        "updated_post_meta".to_string(),
        "delete_post_meta".to_string(),
        "deleted_post_meta".to_string(),
    ] {
        require_unhooked(ctx, &hook)?;
    }
    Ok(())
}

pub(crate) fn meta_values<C: RestContext>(
    ctx: &mut C,
    id: i64,
    key: &str,
) -> Result<Vec<Vec<u8>>, RestError> {
    let prefix = ctx.table_prefix();
    Ok(ctx.query_column(&format!(
        "SELECT meta_value FROM {prefix}postmeta WHERE post_id = {id} AND meta_key = {} ORDER BY meta_id",
        quoted(key.as_bytes())
    ))?)
}

/// add_post_meta( $id, $key, $value, $unique ) for scalar string values.
pub(crate) fn add_post_meta<C: RestContext>(
    ctx: &mut C,
    id: i64,
    key: &str,
    value: &[u8],
    unique: bool,
) -> Result<(), RestError> {
    crate::post_meta::add_post_meta_value(
        ctx,
        id,
        key.as_bytes(),
        Value::String(value.to_vec()),
        unique,
    )?;
    Ok(())
}

/// update_post_meta( $id, $key, $value ) for scalar string values.
pub(crate) fn update_post_meta<C: RestContext>(
    ctx: &mut C,
    id: i64,
    key: &str,
    value: &[u8],
) -> Result<(), RestError> {
    crate::post_meta::update_post_meta_value(
        ctx,
        id,
        key.as_bytes(),
        Value::String(value.to_vec()),
    )?;
    Ok(())
}

/// delete_post_meta( $id, $key, $value ).
fn delete_post_meta<C: RestContext>(
    ctx: &mut C,
    id: i64,
    key: &str,
    value: &[u8],
) -> Result<(), RestError> {
    crate::post_meta::delete_post_meta_value(
        ctx,
        id,
        key.as_bytes(),
        Some(&Value::String(value.to_vec())),
    )?;
    Ok(())
}

/// The prepared post of prepare_item_for_database: only the fields set.
pub(crate) type Prepared = Vec<(&'static str, Vec<u8>)>;

fn prepared_get<'a>(prepared: &'a Prepared, name: &str) -> Option<&'a Vec<u8>> {
    prepared
        .iter()
        .find(|(field, _)| *field == name)
        .map(|(_, value)| value)
}

/// prepare_item_for_database; Err is the WP_Error response.
pub(crate) fn prepare<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    existing: Option<&Row>,
    args: &PhpArray,
) -> Result<Result<(Prepared, bool), RestErrorResponse>, RestError> {
    let mut prepared: Prepared = Vec::new();
    let mut edit_date = false;
    for name in ["title", "content", "excerpt"] {
        if let Some(value) = text_arg(args, name)? {
            prepared.push(match name {
                "title" => ("post_title", value),
                "content" => ("post_content", value),
                _ => ("post_excerpt", value),
            });
        }
    }
    let current_status = existing.map(|post| field(post, "post_status"));
    if let Some(status) = text_arg(args, "status")?
        && current_status.as_ref() != Some(&status)
    {
        if matches!(status.as_slice(), b"private" | b"publish" | b"future")
            && !crate::can(ctx, &cap(ty, "publish"), &[])?
        {
            return Ok(Err(RestErrorResponse {
                code: "rest_cannot_publish",
                message: if status == b"private" {
                    "Sorry, you are not allowed to create private posts in this post type."
                } else {
                    "Sorry, you are not allowed to publish posts in this post type."
                },
                status: crate::auth_required_code(ctx),
            }));
        }
        prepared.push(("post_status", status));
    }
    if filled(args, "date") {
        let Some((local, gmt)) =
            rest_date(ctx, &text_arg(args, "date")?.unwrap_or_default(), false)?
        else {
            return unsupported("invalid REST date");
        };
        if existing.map(|post| field(post, "post_date")) != Some(local.clone()) {
            prepared.push(("post_date", local));
            prepared.push(("post_date_gmt", gmt));
            edit_date = true;
        }
    } else if filled(args, "date_gmt") {
        let Some((local, gmt)) =
            rest_date(ctx, &text_arg(args, "date_gmt")?.unwrap_or_default(), true)?
        else {
            return unsupported("invalid REST date_gmt");
        };
        if existing.map(|post| field(post, "post_date_gmt")) != Some(gmt.clone()) {
            prepared.push(("post_date", local));
            prepared.push(("post_date_gmt", gmt));
            edit_date = true;
        }
    }
    if matches!(param(args, "date_gmt"), Some(Value::Null))
        || matches!(param(args, "date"), Some(Value::Null))
    {
        set_prepared(&mut prepared, "post_date_gmt", Vec::new());
        set_prepared(&mut prepared, "post_date", Vec::new());
    }
    if let Some(slug) = text_arg(args, "slug")? {
        prepared.push(("post_name", slug));
    }
    if let Some(author) = int_arg(args, "author")?
        && author != 0
    {
        if author != current_user(ctx) {
            let prefix = ctx.table_prefix();
            if ctx
                .query_column(&format!(
                    "SELECT ID FROM {prefix}users WHERE ID = {author} LIMIT 1"
                ))?
                .is_empty()
            {
                return Ok(Err(RestErrorResponse {
                    code: "rest_invalid_author",
                    message: "Invalid author ID.",
                    status: 400,
                }));
            }
        }
        prepared.push(("post_author", author.to_string().into_bytes()));
    }
    let id = existing.map(|post| Value::String(field(post, "ID")).to_int());
    if let Some(password) = text_arg(args, "password")? {
        if !password.is_empty() {
            if ty.name == "post" && filled(args, "sticky") {
                return Ok(Err(RestErrorResponse {
                    code: "rest_invalid_field",
                    message: "A post can not be sticky and have a password.",
                    status: 400,
                }));
            }
            if let Some(id) = id
                && is_sticky(ctx, id)?
            {
                return Ok(Err(RestErrorResponse {
                    code: "rest_invalid_field",
                    message: "A sticky post can not be password protected.",
                    status: 400,
                }));
            }
        }
        prepared.push(("post_password", password));
    }
    if ty.name == "post"
        && filled(args, "sticky")
        && let Some(post) = existing
        && !field(post, "post_password").is_empty()
    {
        // post_password_required(): no request carries the postpass cookie.
        require_unhooked(ctx, "post_password_required")?;
        return Ok(Err(RestErrorResponse {
            code: "rest_invalid_field",
            message: "A password protected post can not be set to sticky.",
            status: 400,
        }));
    }
    if let Some(parent) = int_arg(args, "parent")? {
        if parent != 0 && posts::get_post(ctx, parent)?.is_none() {
            return Ok(Err(RestErrorResponse {
                code: "rest_post_invalid_id",
                message: "Invalid post parent ID.",
                status: 400,
            }));
        }
        prepared.push(("post_parent", parent.to_string().into_bytes()));
    }
    if let Some(order) = int_arg(args, "menu_order")? {
        prepared.push(("menu_order", order.to_string().into_bytes()));
    }
    for name in ["comment_status", "ping_status"] {
        if filled(args, name)
            && let Some(value) = text_arg(args, name)?
        {
            prepared.push((name, value));
        }
    }
    require_unhooked(ctx, "rest_block_hooks_post_types")?;
    require_unhooked(ctx, &format!("rest_pre_insert_{}", ty.name))?;
    if let Some(content) = prepared_get(&prepared, "post_content")
        && content.windows(4).any(|w| w == b"<!--")
    {
        // update_ignored_hooked_blocks_postmeta: only content without hooked
        // blocks is ported.
        require_unhooked(ctx, "hooked_block_types")?;
    }
    Ok(Ok((prepared, edit_date)))
}

/// The `$postarr` entries of wp_insert_post() that are not table columns:
/// `post_category`, `tags_input`, `tax_input`, `meta_input`, `import_id`,
/// `page_template`. A caller sets them with [`set_post_extras`] just before
/// `insert_post_with`, which consumes them.
#[derive(Debug, Default)]
pub struct PostExtras {
    pub post_category: Option<Vec<i64>>,
    pub tags_input: Option<Value>,
    pub tax_input: Vec<(Vec<u8>, Value)>,
    pub meta_input: Vec<(Vec<u8>, Value)>,
    pub import_id: i64,
    pub page_template: Option<Vec<u8>>,
}

/// Stage the non-column `$postarr` entries for the next wp_insert_post().
pub fn set_post_extras<C: RestContext>(ctx: &mut C, extras: PostExtras) {
    *ctx.theme_state().features.get_mut::<PostExtras>() = extras;
}

fn take_post_extras<C: RestContext>(ctx: &mut C) -> PostExtras {
    std::mem::take(ctx.theme_state().features.get_mut::<PostExtras>())
}

/// wp_insert_post / wp_update_post for a prepared REST post. Returns the ID
/// and the post before the save.
fn insert_post<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    before: Option<Row>,
    prepared: &Prepared,
    edit_date: bool,
) -> Result<Result<i64, RestErrorResponse>, RestError> {
    // The controller calls wp_after_insert_post itself, after its meta.
    insert_post_inner(ctx, ty, before, prepared, edit_date, false, false)
}

/// wp_insert_post/wp_update_post; `doing_autosave` is DOING_AUTOSAVE, under
/// which wp_save_post_revision does nothing.
pub(crate) fn insert_post_with<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    before: Option<Row>,
    prepared: &Prepared,
    edit_date: bool,
    doing_autosave: bool,
) -> Result<Result<i64, RestErrorResponse>, RestError> {
    insert_post_inner(ctx, ty, before, prepared, edit_date, doing_autosave, true)
}

/// `after_insert`: wp_insert_post fires wp_after_insert_post itself (its
/// wp_save_post_revision_on_insert saves the revision of an update).
fn insert_post_inner<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    before: Option<Row>,
    prepared: &Prepared,
    edit_date: bool,
    doing_autosave: bool,
    after_insert: bool,
) -> Result<Result<i64, RestErrorResponse>, RestError> {
    let update = before.is_some();
    let extras = take_post_extras(ctx);
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    // wp_update_post merges the stored row; wp_insert_post starts from defaults.
    let mut postarr: Row = match &before {
        Some(before) => before.clone(),
        None => Vec::new(),
    };
    let mut clear_date = false;
    if let Some(before) = &before
        && matches!(
            field(before, "post_status").as_slice(),
            b"draft" | b"pending" | b"auto-draft"
        )
        && !edit_date
        && field(before, "post_date_gmt") == ZERO_DATE
    {
        clear_date = true;
    }
    for (name, value) in prepared {
        set(&mut postarr, name, value.clone());
    }
    if clear_date {
        set(&mut postarr, "post_date", site_time(ctx, now)?);
        set(&mut postarr, "post_date_gmt", Vec::new());
    }
    let id = before
        .as_ref()
        .map(|post| Value::String(field(post, "ID")).to_int())
        .unwrap_or(0);
    let previous_status = before
        .as_ref()
        .map(|post| field(post, "post_status"))
        .unwrap_or_else(|| b"new".to_vec());
    if wprs_options::get(ctx, "use_balanceTags", None)?.to_bool() {
        return unsupported("REST post writes with automatic tag balancing");
    }
    // post_updated's core callbacks (priorities 10 and 12) and wp_after_insert_post's
    // (9) run inline: other callbacks must come after them.
    if ctx
        .hooks()
        .lowest_priority("post_updated")
        .is_some_and(|p| p < 12)
    {
        return unsupported("post_updated callbacks before the core ones");
    }
    if !after_insert {
        // The REST controller fires wp_after_insert_post itself, after its meta.
        require_unhooked(ctx, "wp_after_insert_post")?;
    } else if ctx
        .hooks()
        .lowest_priority("wp_after_insert_post")
        .is_some_and(|p| p < 9)
    {
        return unsupported("wp_after_insert_post callbacks before the core one");
    }
    for hook in [
        "sanitize_title",
        "default_category_post_types",
        "post_stuck",
        "post_unstuck",
        "_wp_post_revision_fields",
        "wp_save_post_revision_check_for_changes",
        "wp_save_post_revision_post_has_changed",
        "wp_revisions_to_keep",
        "get_attached_file",
    ] {
        require_unhooked(ctx, hook)?;
    }
    require_unhooked(ctx, &format!("wp_{}_revisions_to_keep", ty.name))?;
    let postarr_value = row_array(&postarr);
    // sanitize_post( 'db' ): the title/content/excerpt save filters.
    let title = sanitize_saved(ctx, "title", &field(&postarr, "post_title"))?;
    let content = sanitize_saved(ctx, "content", &field(&postarr, "post_content"))?;
    let excerpt = sanitize_saved(ctx, "excerpt", &field(&postarr, "post_excerpt"))?;
    let empty = |value: &[u8]| value.is_empty() || value == b"0";
    // post_type_supports( editor, title and excerpt ): of the core types
    // written here only posts do.
    let supports_all = ty.name == "post"
        || (ty.registered_supports("editor")
            && ty.registered_supports("title")
            && ty.registered_supports("excerpt"));
    let maybe_empty = supports_all && empty(&title) && empty(&content) && empty(&excerpt);
    let maybe_empty = wprs_hooks::apply_filters(
        ctx,
        "wp_insert_post_empty_content",
        Value::Bool(maybe_empty),
        std::slice::from_ref(&postarr_value),
    );
    if maybe_empty.to_bool() {
        return Ok(Err(RestErrorResponse {
            code: "empty_content",
            message: "Content, title, and excerpt are empty.",
            status: 400,
        }));
    }
    let mut status = field(&postarr, "post_status");
    if status.is_empty() {
        status = b"draft".to_vec();
    }
    let mut post_category = match (&extras.post_category, &before) {
        (Some(given), _) => given.clone(),
        (None, Some(_)) if ty.name == "post" => post_categories(ctx, id)?,
        _ => Vec::new(),
    };
    post_category.retain(|id| *id != 0);
    if post_category.is_empty() && ty.name == "post" && status != b"auto-draft" {
        post_category = vec![wprs_options::get(ctx, "default_category", None)?.to_int()];
    }
    let mut post_name = if prepared_get(prepared, "post_name").is_some() || update {
        field(&postarr, "post_name")
    } else {
        Vec::new()
    };
    if status == b"pending" {
        let can_publish = if update {
            crate::can(ctx, b"publish_post", &[Value::Int(id)])?
        } else {
            crate::can(ctx, &cap(ty, "publish"), &[])?
        };
        if !can_publish {
            post_name = Vec::new();
        }
    }
    if post_name.is_empty() {
        if !matches!(status.as_slice(), b"draft" | b"pending" | b"auto-draft") {
            post_name = title_slug(ctx, &title, b"")?;
        }
    } else {
        // sanitize_title( $post_name, '', 'old-save' ): an updated post keeps a
        // stored slug that already is its own old-save form.
        let check_name = wprs_formatting::slug::sanitize_title_for_query::<
            C,
            std::convert::Infallible,
        >(ctx, &post_name)
        .map_err(|error| RestError::Unsupported(format!("{error:?}")))?;
        if update
            && wprs_formatting::query_arg::urlencode(&post_name).to_ascii_lowercase() == check_name
            && before
                .as_ref()
                .is_some_and(|post| field(post, "post_name") == check_name)
        {
            post_name = check_name;
        } else {
            post_name = title_slug(ctx, &post_name, b"")?;
        }
    }
    let post_date_arg = field(&postarr, "post_date");
    let post_date_gmt_arg = field(&postarr, "post_date_gmt");
    // wp_resolve_post_date.
    let post_date = if post_date_arg.is_empty() || post_date_arg == ZERO_DATE {
        if post_date_gmt_arg.is_empty() || post_date_gmt_arg == ZERO_DATE {
            site_time(ctx, now)?
        } else {
            site_time(ctx, timestamp(&post_date_gmt_arg)?)?
        }
    } else {
        post_date_arg
    };
    // wp_resolve_post_date(): the date must start with a valid Y-m-d.
    if !resolved_date_valid(ctx, &post_date) {
        return Ok(Err(RestErrorResponse {
            code: "invalid_date",
            message: "Invalid date.",
            status: 400,
        }));
    }
    let post_date_gmt = if post_date_gmt_arg.is_empty() || post_date_gmt_arg == ZERO_DATE {
        if matches!(status.as_slice(), b"draft" | b"pending" | b"auto-draft") {
            ZERO_DATE.to_vec()
        } else {
            gmt_from_date(ctx, &post_date)?
        }
    } else {
        post_date_gmt_arg
    };
    let (modified, modified_gmt) = if update || post_date == ZERO_DATE {
        (
            site_time(ctx, now)?,
            wprs_php::date::gmdate_mysql(now).into_bytes(),
        )
    } else {
        (post_date.clone(), post_date_gmt.clone())
    };
    if status == b"publish" {
        if timestamp(&post_date_gmt)? - now >= 60 {
            status = b"future".to_vec();
        }
    } else if status == b"future" && timestamp(&post_date_gmt)? - now < 60 {
        status = b"publish".to_vec();
    }
    // get_default_comment_status(): pages are closed; other types read the
    // option only when they support comments (trackbacks for pings).
    let comment_status = match field(&postarr, "comment_status") {
        value if !value.is_empty() => value,
        _ if update => b"closed".to_vec(),
        _ if ty.name == "page" || !ty.comments => b"closed".to_vec(),
        _ => crate::string_of(
            wprs_options::get(ctx, "default_comment_status", None)?,
            "default_comment_status",
        )?,
    };
    let ping_status = match field(&postarr, "ping_status") {
        value if !value.is_empty() => value,
        _ if ty.name != "post" => b"closed".to_vec(),
        _ => crate::string_of(
            wprs_options::get(ctx, "default_ping_status", None)?,
            "default_ping_status",
        )?,
    };
    // sanitize_trackback_urls( $postarr['to_ping'] ).
    let to_ping = wprs_formatting::links::sanitize_trackback_urls(ctx, &field(&postarr, "to_ping"))
        .map_err(|error| RestError::Unsupported(format!("{error:?}")))?
        .to_string_bytes();
    let menu_order = Value::String(field(&postarr, "menu_order")).to_int();
    let mut password = field(&postarr, "post_password");
    if status == b"private" {
        password = Vec::new();
    }
    let parent = Value::String(field(&postarr, "post_parent")).to_int();
    // apply_filters( 'wp_insert_post_parent', ... ) with its core callback,
    // wp_check_post_hierarchy_for_loops().
    let parent = crate::post_api_writes::wp_check_post_hierarchy_for_loops(ctx, parent, id)?;
    let parent = wprs_hooks::apply_filters(
        ctx,
        "wp_insert_post_parent",
        Value::Int(parent),
        &[Value::Int(id), postarr_value.clone(), postarr_value.clone()],
    )
    .to_int();
    if previous_status == b"trash" && status != b"trash" {
        // get_post_meta( $post_id, '_wp_desired_post_slug', true ).
        let desired = meta_values(ctx, id, "_wp_desired_post_slug")?
            .into_iter()
            .next()
            .filter(|slug| !slug.is_empty() && slug != b"0");
        if let Some(desired) = desired {
            crate::post_meta::delete_post_meta_value(ctx, id, b"_wp_desired_post_slug", None)?;
            post_name = desired;
        }
    }
    if !post_name.is_empty() && status != b"trash" {
        let add = wprs_hooks::apply_filters(
            ctx,
            "add_trashed_suffix_to_trashed_posts",
            Value::Bool(true),
            &[Value::String(post_name.clone()), Value::Int(id)],
        );
        if add.to_bool() {
            crate::post_api_writes::wp_add_trashed_suffix_to_post_name_for_trashed_posts(
                ctx, &post_name, id,
            )?;
        }
    }
    if status == b"trash" && previous_status != b"trash" && previous_status != b"new" {
        post_name = crate::post_api_writes::wp_add_trashed_suffix_to_post_name_for_post(ctx, id)?;
    }
    let post_name = unique_post_slug(ctx, post_name, id, &status, ty, parent)?;
    let author = match field(&postarr, "post_author") {
        value if !value.is_empty() => value,
        _ => current_user(ctx).to_string().into_bytes(),
    };
    let guid = before
        .as_ref()
        .map(|post| field(post, "guid"))
        .unwrap_or_else(|| field(&postarr, "guid"));
    let data: Vec<(&str, Vec<u8>)> = vec![
        ("post_author", author),
        ("post_date", post_date.clone()),
        ("post_date_gmt", post_date_gmt),
        ("post_content", content),
        (
            "post_content_filtered",
            field(&postarr, "post_content_filtered"),
        ),
        ("post_title", title.clone()),
        ("post_excerpt", excerpt),
        ("post_status", status.clone()),
        ("post_type", ty.name.as_bytes().to_vec()),
        ("comment_status", comment_status),
        ("ping_status", ping_status),
        ("post_password", password),
        ("post_name", post_name.clone()),
        ("to_ping", to_ping),
        ("pinged", field(&postarr, "pinged")),
        ("post_modified", modified),
        ("post_modified_gmt", modified_gmt),
        ("post_parent", parent.to_string().into_bytes()),
        ("menu_order", menu_order.to_string().into_bytes()),
        ("post_mime_type", field(&postarr, "post_mime_type")),
        ("guid", guid),
    ];
    // apply_filters( 'wp_insert_post_data', $data, $postarr, $unsanitized_postarr, $update ).
    let mut data_array = PhpArray::new();
    for (name, value) in &data {
        data_array.insert(
            wprs_php::Key::from_bytes(name.as_bytes().to_vec()),
            Value::String(value.clone()),
        );
    }
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "wp_insert_post_data",
        Value::Array(data_array),
        &[
            postarr_value.clone(),
            postarr_value.clone(),
            Value::Bool(update),
        ],
    );
    let Value::Array(filtered) = filtered else {
        return unsupported("wp_insert_post_data returning a non-array");
    };
    let mut data = data;
    for (name, value) in data.iter_mut() {
        match filtered.get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec())) {
            Some(v) => *value = v.to_string_bytes(),
            None => return unsupported("wp_insert_post_data dropping a column"),
        }
    }
    if filtered.iter().count() != data.len() {
        return unsupported("wp_insert_post_data adding a column");
    }
    let data_value = {
        let mut a = PhpArray::new();
        for (name, value) in &data {
            a.insert(
                wprs_php::Key::from_bytes(name.as_bytes().to_vec()),
                Value::String(value.clone()),
            );
        }
        Value::Array(a)
    };
    if update {
        wprs_hooks::do_action(ctx, "pre_post_update", &[Value::Int(id), data_value]);
    } else {
        wprs_hooks::do_action(ctx, "pre_post_insert", &[data_value]);
    }
    let fields: Vec<(&str, Field)> = data
        .iter()
        .map(|(name, value)| {
            (
                *name,
                if matches!(*name, "post_author" | "post_parent" | "menu_order") {
                    Field::Int(Value::String(value.clone()).to_int())
                } else {
                    Field::Text(value.clone())
                },
            )
        })
        .collect();
    let id = if update {
        ctx.update_rows("posts", &fields, &[("ID", Field::Int(id))])
            .map_err(model_error)?;
        id
    } else {
        let mut fields = fields;
        // `import_id`: used when no post has that ID yet.
        if extras.import_id > 0 {
            let prefix = ctx.table_prefix();
            let taken = ctx.query_column(&format!(
                "SELECT ID FROM {prefix}posts WHERE ID = {}",
                extras.import_id
            ))?;
            if taken.is_empty() {
                fields.push(("ID", Field::Int(extras.import_id)));
            }
        }
        ctx.insert_row("posts", &fields).map_err(model_error)? as i64
    };
    if post_name.is_empty() && !matches!(status.as_slice(), b"draft" | b"pending" | b"auto-draft") {
        let slug = title_slug(ctx, &title, id.to_string().as_bytes())?;
        let slug = unique_post_slug(ctx, slug, id, &status, ty, parent)?;
        ctx.update_rows(
            "posts",
            &[("post_name", Field::Text(slug))],
            &[("ID", Field::Int(id))],
        )
        .map_err(model_error)?;
    }
    if ty.name == "post" {
        // wp_set_post_categories.
        set_object_terms(ctx, id, &post_category, "category")?;
        // wp_set_post_tags( $post_id, $postarr['tags_input'] ).
        if let Some(tags) = &extras.tags_input {
            crate::post_api_writes::wp_set_post_tags(ctx, &Value::Int(id), tags, false)?;
        }
    }
    // $postarr['tax_input']: only taxonomies the user may assign terms in.
    for (taxonomy, terms) in &extras.tax_input {
        let name = String::from_utf8_lossy(taxonomy).into_owned();
        let Some(object) = crate::type_objects::taxonomy_object(ctx, &name)? else {
            // _doing_it_wrong( __FUNCTION__, 'Invalid taxonomy: %s.', '4.4.0' ), WP_DEBUG off.
            let mut message = b"Invalid taxonomy: ".to_vec();
            message.extend_from_slice(taxonomy);
            message.push(b'.');
            wprs_hooks::doing_it_wrong(ctx, b"wp_insert_post", &message, b"4.4.0", false);
            continue;
        };
        let terms = match terms {
            Value::Array(list) => {
                // array_filter() keeps the keys.
                let mut kept = PhpArray::new();
                for (key, value) in list.iter().filter(|(_, v)| v.to_bool()) {
                    kept.insert(key.clone(), value.clone());
                }
                Value::Array(kept)
            }
            other => other.clone(),
        };
        let assign = match &object.cap {
            Value::Object { properties, .. } | Value::Array(properties) => properties
                .get(&wprs_php::Key::from_bytes(b"assign_terms".to_vec()))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        if crate::can(ctx, &assign, &[])? {
            crate::post_api_writes::wp_set_post_terms(ctx, &Value::Int(id), &terms, &name, false)?;
        }
    }
    // $postarr['meta_input'].
    for (key, value) in &extras.meta_input {
        crate::post_meta::update_post_meta_value(ctx, id, key, value.clone())?;
    }
    // A new post without a GUID gets its permalink.
    let current_guid = ctx
        .query_column(&format!(
            "SELECT guid FROM {}posts WHERE ID = {id}",
            ctx.table_prefix()
        ))?
        .into_iter()
        .next()
        .unwrap_or_default();
    if !update && current_guid.is_empty() {
        let post = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
        let guid = wprs_feeds::content::get_permalink(ctx, &post)?;
        ctx.update_rows(
            "posts",
            &[("guid", Field::Text(guid))],
            &[("ID", Field::Int(id))],
        )
        .map_err(model_error)?;
    }
    // $postarr['page_template']: 'default' is always valid.
    if let Some(template) = extras.page_template.as_ref().filter(|t| !t.is_empty()) {
        if template != b"default" {
            return unsupported("wp_insert_post page_template other than default");
        }
        update_post_meta(ctx, id, "_wp_page_template", template)?;
    }
    transition_post_status(ctx, ty, id, &status, &previous_status)?;
    let post_value = wprs_query::post_functions::wp_post_value(
        &posts::get_post(ctx, id)?.ok_or(RestError::Database)?,
    );
    if update {
        let both = [Value::Int(id), post_value.clone()];
        wprs_hooks::do_action(ctx, &format!("edit_post_{}", ty.name), &both);
        wprs_hooks::do_action(ctx, "edit_post", &both);
    }
    if let Some(before) = &before {
        let after = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
        // post_updated: wp_save_post_revision, wp_check_for_changed_slugs and
        // wp_check_for_changed_dates.
        // wp_save_post_revision is skipped here: wp_after_insert_post saves
        // the revision (wp_save_post_revision_on_insert).
        check_for_changed_slugs(ctx, ty, id, &after, before)?;
        check_for_changed_dates(ctx, ty, id, &after, before)?;
        let after_value = wprs_query::post_functions::wp_post_value(&after);
        let before_value = wprs_query::post_functions::wp_post_value(before);
        wprs_hooks::do_action(
            ctx,
            "post_updated",
            &[Value::Int(id), after_value, before_value],
        );
    }
    let three = [Value::Int(id), post_value, Value::Bool(update)];
    wprs_hooks::do_action(ctx, &format!("save_post_{}", ty.name), &three);
    // save_post's core callback, delete_get_calendar_cache().
    let _ = ctx
        .cache()
        .delete(&Value::String(b"get_calendar".to_vec()), b"calendar");
    wprs_hooks::do_action(ctx, "save_post", &three);
    wprs_hooks::do_action(ctx, "wp_insert_post", &three);
    if after_insert {
        // wp_after_insert_post( $post, $update, $post_before ).
        if update && !doing_autosave {
            after_insert_revision(ctx, id)?;
        }
        let post = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
        let before_value = before
            .as_ref()
            .map_or(Value::Null, wprs_query::post_functions::wp_post_value);
        wprs_hooks::do_action(
            ctx,
            "wp_after_insert_post",
            &[
                Value::Int(id),
                wprs_query::post_functions::wp_post_value(&post),
                Value::Bool(update),
                before_value,
            ],
        );
    }
    Ok(Ok(id))
}

/// A row as the array wp_insert_post() receives.
fn row_array(row: &Row) -> Value {
    let mut out = PhpArray::new();
    for (name, value) in row {
        out.insert(
            wprs_php::Key::from_bytes(name.as_bytes().to_vec()),
            value.clone().map_or(Value::Null, Value::String),
        );
    }
    Value::Array(out)
}

/// wp_after_insert_post( $post, true, ... ): wp_save_post_revision_on_insert.
pub(crate) fn after_insert_revision<C: RestContext>(ctx: &mut C, id: i64) -> Result<(), RestError> {
    let prefix = ctx.table_prefix();
    // wp_save_post_revision: post_type_supports( $post->post_type, 'revisions' ).
    let post_type = ctx.query_column(&format!(
        "SELECT post_type FROM {prefix}posts WHERE ID = {id}"
    ))?;
    let Some(post_type) = post_type.first() else {
        return Ok(());
    };
    if matches!(
        post_type.as_slice(),
        b"wp_font_family" | b"wp_font_face" | b"nav_menu_item"
    ) {
        return Ok(());
    }
    if let Some(ty) = posts::registered_type(ctx, post_type)
        && !ty.registered_supports("revisions")
    {
        return Ok(());
    }
    if !ctx
        .query_rows(&format!("SELECT meta_key FROM {prefix}postmeta WHERE post_id = {id} AND meta_key = '_wp_ignored_hooked_blocks' LIMIT 1"))?
        .is_empty()
    {
        return unsupported("revisions of posts with ignored hooked blocks metadata");
    }
    let after = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
    save_revision(ctx, id, &after)
}

/// wp_transition_post_status with the core default callbacks.
fn transition_post_status<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    id: i64,
    new: &[u8],
    old: &[u8],
) -> Result<(), RestError> {
    let new_name = String::from_utf8_lossy(new).into_owned();
    let old_name = String::from_utf8_lossy(old).into_owned();
    let type_hook = format!("{new_name}_{}", ty.name);
    // The core callbacks below run inline; other callbacks run after them,
    // which matches PHP only when none is registered before the last core one.
    let core_type_priority = match type_hook.as_str() {
        "publish_post" | "publish_page" => 10,
        _ if new == b"future" => 5,
        _ => i64::MIN,
    };
    for (hook, last_core) in [
        ("transition_post_status", 20),
        (type_hook.as_str(), core_type_priority),
    ] {
        if ctx
            .hooks()
            .lowest_priority(hook)
            .is_some_and(|p| p < last_core)
        {
            return unsupported("transition callbacks before the core ones");
        }
    }
    // _transition_post_status: GUID reset, private_to_published, the
    // lastpost* and post-count caches, and the future-post cron hook.
    crate::post_api_writes::_transition_post_status(ctx, new, old, id)?;
    // _update_term_count_on_transition_post_status.
    if new != old && (new == b"publish") != (old == b"publish") {
        for (taxonomy, _) in ty.taxonomies {
            let tt_ids = object_tt_ids(ctx, id, taxonomy)?;
            update_term_count(ctx, &tt_ids, taxonomy)?;
        }
    }
    // _wp_auto_add_pages_to_menu.
    if new == b"publish" && old != b"publish" && ty.name == "page" {
        let post = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
        if field(&post, "post_parent") == b"0"
            && let Value::Array(options) = wprs_options::get(ctx, "nav_menu_options", None)?
            && options
                .get(&Key::from_bytes(b"auto_add".to_vec()))
                .is_some_and(Value::to_bool)
        {
            return unsupported("publishing pages with menus set to auto-add pages");
        }
    }
    // block_core_calendar_update_has_published_post_on_transition_post_status.
    if new != old && ty.name == "post" && (new == b"publish" || old == b"publish") {
        let prefix = ctx.table_prefix();
        let has = !ctx
            .query_column(&format!("SELECT 1 as test FROM {prefix}posts WHERE post_type = 'post' AND post_status = 'publish' LIMIT 1"))?
            .is_empty();
        wprs_options::update(
            ctx,
            "wp_calendar_block_has_published_posts",
            Value::Bool(has),
            &Value::Null,
        )?;
    }
    let post_value = wprs_query::post_functions::wp_post_value(
        &posts::get_post(ctx, id)?.ok_or(RestError::Database)?,
    );
    wprs_hooks::do_action(
        ctx,
        "transition_post_status",
        &[
            Value::String(new.to_vec()),
            Value::String(old.to_vec()),
            post_value.clone(),
        ],
    );
    wprs_hooks::do_action(
        ctx,
        &format!("{old_name}_to_{new_name}"),
        std::slice::from_ref(&post_value),
    );
    if new == b"publish" && matches!(ty.name, "post" | "page") {
        // _delete_option_fresh_site (publish_post and publish_page).
        wprs_options::update(
            ctx,
            "fresh_site",
            Value::String(b"0".to_vec()),
            &Value::Bool(false),
        )?;
        if ty.name == "post" {
            publish_post_hook(ctx, id)?;
        }
    }
    if new == b"future" {
        // _future_post_hook.
        let post = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
        let gmt = gmt_from_date(ctx, &field(&post, "post_date"))?;
        cron::clear_scheduled_hook(ctx, "publish_future_post", &[id])?;
        cron::schedule_single_event(ctx, timestamp(&gmt)?, "publish_future_post", &[id])?;
    }
    wprs_hooks::do_action(
        ctx,
        &type_hook,
        &[Value::Int(id), post_value, Value::String(old.to_vec())],
    );
    Ok(())
}

/// _publish_post_hook.
fn publish_post_hook<C: RestContext>(ctx: &mut C, id: i64) -> Result<(), RestError> {
    if wprs_options::get(ctx, "default_pingback_flag", None)?.to_bool() {
        add_post_meta(ctx, id, "_pingme", b"1", true)?;
    }
    add_post_meta(ctx, id, "_encloseme", b"1", true)?;
    // get_to_ping( $post_id ): the sanitized trackback URLs, split on whitespace.
    let to_ping = match posts::get_post(ctx, id)? {
        Some(post) => {
            let sanitized =
                wprs_formatting::links::sanitize_trackback_urls(ctx, &field(&post, "to_ping"))
                    .map_err(|error| RestError::Unsupported(format!("{error:?}")))?
                    .to_string_bytes();
            let mut list = PhpArray::new();
            for (index, url) in sanitized
                .split(|b| b.is_ascii_whitespace())
                .filter(|part| !part.is_empty())
                .enumerate()
            {
                list.insert(Key::Int(index as i64), Value::String(url.to_vec()));
            }
            wprs_hooks::apply_filters(ctx, "get_to_ping", Value::Array(list), &[])
        }
        None => Value::Bool(false),
    };
    let has_to_ping = match &to_ping {
        Value::Array(list) => !list.is_empty(),
        other => other.to_bool(),
    };
    if has_to_ping {
        add_post_meta(ctx, id, "_trackbackme", b"1", false)?;
    }
    if !cron::next_scheduled(ctx, "do_pings", &[])? {
        let now = wprs_auth::cookie::AuthContext::now(ctx);
        cron::schedule_single_event(ctx, now, "do_pings", &[])?;
    }
    Ok(())
}

/// wp_check_for_changed_slugs.
fn check_for_changed_slugs<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    id: i64,
    after: &Row,
    before: &Row,
) -> Result<(), RestError> {
    let (new, old) = (field(after, "post_name"), field(before, "post_name"));
    if new == old || field(after, "post_status") != b"publish" || ty.hierarchical {
        return Ok(());
    }
    let old_slugs = meta_values(ctx, id, "_wp_old_slug")?;
    if !old.is_empty() && !old_slugs.contains(&old) {
        add_post_meta(ctx, id, "_wp_old_slug", &old, false)?;
    }
    if old_slugs.contains(&new) {
        delete_post_meta(ctx, id, "_wp_old_slug", &new)?;
    }
    Ok(())
}

/// wp_check_for_changed_dates.
fn check_for_changed_dates<C: RestContext>(
    ctx: &mut C,
    ty: &posts::PostType,
    id: i64,
    after: &Row,
    before: &Row,
) -> Result<(), RestError> {
    let day = |row: &Row| field(row, "post_date").get(..10).map(<[u8]>::to_vec);
    let (Some(new), Some(old)) = (day(after), day(before)) else {
        return Ok(());
    };
    if new == old || field(after, "post_status") != b"publish" || ty.hierarchical {
        return Ok(());
    }
    if old == b"0000-00-00" {
        return unsupported("changed-date tracking from a zero post date");
    }
    let old_dates = meta_values(ctx, id, "_wp_old_date")?;
    if old_dates.contains(&new) {
        delete_post_meta(ctx, id, "_wp_old_date", &new)?;
    }
    if !old_dates.contains(&old) {
        add_post_meta(ctx, id, "_wp_old_date", &old, false)?;
    }
    Ok(())
}

/// stick_post / unstick_post.
fn set_sticky<C: RestContext>(ctx: &mut C, id: i64, sticky: bool) -> Result<(), RestError> {
    let Some(mut stickies) = sticky_posts(ctx)? else {
        if sticky {
            return unsupported("sticky posts with a non-array sticky_posts option");
        }
        return Ok(());
    };
    let present = stickies.contains(&id);
    if sticky == present {
        return Ok(());
    }
    if sticky {
        stickies.push(id);
    } else {
        stickies.retain(|stuck| *stuck != id);
    }
    let mut value = PhpArray::new();
    for (index, stuck) in stickies.into_iter().enumerate() {
        value.insert(Key::Int(index as i64), Value::Int(stuck));
    }
    wprs_options::update(ctx, "sticky_posts", Value::Array(value), &Value::Null)?;
    Ok(())
}

/// The steps of create_item/update_item after wp_insert_post.
fn after_insert<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &posts::PostType,
    id: i64,
    args: &PhpArray,
    create: bool,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    require_unhooked(ctx, &format!("rest_insert_{}", ty.name))?;
    require_unhooked(ctx, &format!("rest_after_insert_{}", ty.name))?;
    if ty.name == "post" {
        match sticky_arg(args)? {
            Some(sticky) => set_sticky(ctx, id, sticky)?,
            None if create => set_sticky(ctx, id, false)?,
            None => {}
        }
    }
    if ty.formats
        && let Some(Value::String(format)) = param(args, "format")
        && !format.is_empty()
        && format != b"0"
    {
        set_post_format(ctx, id, format)?;
    }
    if param(args, "template").is_some() {
        // handle_template( '' ): an empty template is never a page template.
        update_post_meta(ctx, id, "_wp_page_template", b"")?;
    }
    for (taxonomy, base) in rest_taxonomies(ty) {
        if let Some(ids) = term_ids(args, base)? {
            set_object_terms(ctx, id, &ids, taxonomy)?;
        }
    }
    // WP_REST_Meta_Fields::update_value for wp_block's sync status.
    if ty.synced_pattern
        && let Some(Value::Array(meta)) = param(args, "meta")
        && let Some(Value::String(value)) =
            meta.get(&Key::from_bytes(b"wp_pattern_sync_status".to_vec()))
    {
        let value = value.clone();
        // sanitize_meta: sanitize_text_field keeps the enum values.
        let stored = meta_values(ctx, id, "wp_pattern_sync_status")?;
        let same = stored.len() == 1
            && matches!(wprs_php::decode_stored(&stored[0]), Value::String(s) if s == value);
        if !same {
            require_unhooked(
                ctx,
                "sanitize_post_meta_wp_pattern_sync_status_for_wp_block",
            )?;
            require_unhooked(ctx, "sanitize_post_meta_wp_pattern_sync_status")?;
            if !crate::can(
                ctx,
                b"edit_post_meta",
                &[Value::Int(id), crate::text(b"wp_pattern_sync_status")],
            )? {
                return Ok(Err(RestErrorResponse {
                    code: "rest_cannot_update",
                    message: "Sorry, you are not allowed to edit the wp_pattern_sync_status custom field.",
                    status: crate::auth_required_code(ctx),
                }));
            }
            update_metadata(ctx, id, "wp_pattern_sync_status", &value)?;
        }
    }
    // WP_REST_Meta_Fields::update_value for the footnotes field.
    if let Some(Value::Array(meta)) = param(args, "meta")
        && let Some(Value::String(value)) = meta.get(&Key::from_bytes(b"footnotes".to_vec()))
    {
        // sanitize_meta: _wp_filter_post_meta_footnotes, which
        // _wp_footnotes_kses_init hooks for a user without unfiltered_html.
        let value = if crate::can(ctx, b"unfiltered_html", &[])? {
            value.clone()
        } else {
            wprs_formatting::footnotes::filter_post_meta_footnotes(ctx, value)
                .map_err(|error| RestError::Unsupported(format!("footnotes kses: {error}")))?
        };
        // update_meta_value: no change when the one stored value is equal.
        let stored = meta_values(ctx, id, "footnotes")?;
        let same = stored.len() == 1
            && matches!(wprs_php::decode_stored(&stored[0]), Value::String(s) if s == value);
        if !same {
            // edit_post_meta for a registered, unprotected key maps to edit_post.
            require_unhooked(ctx, "auth_post_meta_footnotes")?;
            require_unhooked(ctx, &format!("auth_post_{}_meta_footnotes", ty.name))?;
            if !crate::can(
                ctx,
                b"edit_post_meta",
                &[Value::Int(id), crate::text(b"footnotes")],
            )? {
                return Ok(Err(RestErrorResponse {
                    code: "rest_cannot_update",
                    message: "Sorry, you are not allowed to edit the footnotes custom field.",
                    status: crate::auth_required_code(ctx),
                }));
            }
            update_metadata(ctx, id, "footnotes", &value)?;
        }
    }
    Ok(Ok(()))
}

/// update_metadata( 'post', $id, $key, $value ) for a scalar string: adds
/// the row when the key is absent, else rewrites every row of the key.
pub(crate) fn update_metadata<C: RestContext>(
    ctx: &mut C,
    id: i64,
    key: &str,
    value: &[u8],
) -> Result<(), RestError> {
    meta_hooks(ctx, key)?;
    // maybe_serialize per SPEC 5.3: a string that would decode is quoted.
    let stored = wprs_php::encode_stored(&Value::String(value.to_vec()))
        .map_err(|_| RestError::Unsupported("post meta encoding".into()))?;
    if meta_values(ctx, id, key)?.is_empty() {
        ctx.insert_row(
            "postmeta",
            &[
                ("post_id", Field::Int(id)),
                ("meta_key", Field::text(key)),
                ("meta_value", Field::Text(stored)),
            ],
        )
        .map_err(model_error)?;
        return Ok(());
    }
    ctx.update_rows(
        "postmeta",
        &[("meta_value", Field::Text(stored))],
        &[("post_id", Field::Int(id)), ("meta_key", Field::text(key))],
    )
    .map_err(model_error)?;
    Ok(())
}

pub(crate) fn create<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &posts::PostType,
    args: &PhpArray,
) -> Outcome {
    if filled(args, "id") {
        return error("rest_post_exists", "Cannot create existing post.", 400);
    }
    let (mut prepared, edit_date) = match prepare(ctx, ty, None, args)? {
        Ok(prepared) => prepared,
        Err(error) => return Ok(Err(error)),
    };
    if let Some(slug) = prepared_get(&prepared, "post_name").cloned()
        && !slug.is_empty()
        && let Some(status) = prepared_get(&prepared, "post_status")
        && matches!(status.as_slice(), b"draft" | b"pending")
    {
        if !plain_slug(&slug) {
            return unsupported("REST post slugs outside the lowercase ASCII subset");
        }
        let parent = prepared_get(&prepared, "post_parent")
            .map(|parent| Value::String(parent.clone()).to_int())
            .unwrap_or(0);
        let slug = unique_post_slug(ctx, slug, 0, b"publish", ty, parent)?;
        set_prepared(&mut prepared, "post_name", slug);
    }
    let id = match insert_post(ctx, ty, None, &prepared, edit_date)? {
        Ok(id) => id,
        Err(error) => return Ok(Err(error)),
    };
    if let Err(error) = after_insert(ctx, ty, id, args, true)? {
        return Ok(Err(error));
    }
    ctx.plugin_rest_update_post_fields(id, ty.name, args)?;
    let mut response = posts::written_response(ctx, ty, id)?;
    response.status = 201;
    response.header(
        "Location",
        String::from_utf8_lossy(&crate::url::rest_url(
            ctx,
            format!("wp/v2/{}/{id}", ty.rest_base).as_bytes(),
        )?)
        .into_owned(),
        true,
    );
    Ok(Ok(response))
}

fn set_prepared(prepared: &mut Prepared, name: &'static str, value: Vec<u8>) {
    match prepared.iter_mut().find(|(field, _)| *field == name) {
        Some((_, current)) => *current = value,
        None => prepared.push((name, value)),
    }
}

pub(crate) fn update<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &posts::PostType,
    matched: &Matched,
    args: &PhpArray,
) -> Outcome {
    let id = Value::String(matched.param("id").unwrap_or_default().to_vec()).to_int();
    let before = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
    let (mut prepared, edit_date) = match prepare(ctx, ty, Some(&before), args)? {
        Ok(prepared) => prepared,
        Err(error) => return Ok(Err(error)),
    };
    let status = prepared_get(&prepared, "post_status")
        .cloned()
        .unwrap_or_else(|| field(&before, "post_status"));
    if let Some(slug) = prepared_get(&prepared, "post_name").cloned()
        && !slug.is_empty()
        && matches!(status.as_slice(), b"draft" | b"pending")
    {
        if !plain_slug(&slug) {
            return unsupported("REST post slugs outside the lowercase ASCII subset");
        }
        let parent = prepared_get(&prepared, "post_parent")
            .map(|parent| Value::String(parent.clone()).to_int())
            .unwrap_or(0);
        let slug = unique_post_slug(ctx, slug, id, b"publish", ty, parent)?;
        set_prepared(&mut prepared, "post_name", slug);
    }
    match insert_post(ctx, ty, Some(before), &prepared, edit_date)? {
        Ok(_) => {}
        Err(error) => return Ok(Err(error)),
    }
    if let Err(error) = after_insert(ctx, ty, id, args, false)? {
        return Ok(Err(error));
    }
    ctx.plugin_rest_update_post_fields(id, ty.name, args)?;
    // wp_after_insert_post( $post, true, $post_before ).
    after_insert_revision(ctx, id)?;
    Ok(Ok(posts::written_response(ctx, ty, id)?))
}

/// check_and_publish_future_post( $post ) for posts and pages.
pub(crate) fn check_and_publish_future_post<C: RestContext>(
    ctx: &mut C,
    id: i64,
) -> Result<(), RestError> {
    let Some(post) = posts::get_post(ctx, id)? else {
        return Ok(());
    };
    if field(&post, "post_status") != b"future" {
        return Ok(());
    }
    let time = timestamp(&field(&post, "post_date_gmt"))?;
    if time > wprs_auth::cookie::AuthContext::now(ctx) {
        // Someone jumped the gun: reschedule for the post's own date.
        cron::clear_scheduled_hook(ctx, "publish_future_post", &[id])?;
        cron::schedule_single_event(ctx, time, "publish_future_post", &[id])?;
        return Ok(());
    }
    publish_post(ctx, id)
}

/// wp_publish_post( $post ) for posts and pages, with the core callbacks on
/// the hooks it fires.
pub(crate) fn publish_post<C: RestContext>(ctx: &mut C, id: i64) -> Result<(), RestError> {
    let Some(post) = posts::get_post(ctx, id)? else {
        return Ok(());
    };
    let old_status = field(&post, "post_status");
    if old_status == b"publish" {
        return Ok(());
    }
    let ty = match field(&post, "post_type").as_slice() {
        b"post" => &posts::POST,
        b"page" => &posts::PAGE,
        _ => return unsupported("wp_publish_post for other post types"),
    };
    if old_status == b"trash" || old_status == b"auto-draft" {
        return unsupported("wp_publish_post from the trash or an auto-draft");
    }
    for hook in [
        "transition_post_status",
        "edit_post",
        "save_post",
        "wp_insert_post",
        "wp_after_insert_post",
        "post_updated",
        "clean_post_cache",
        "default_category_post_types",
        "_wp_post_revision_fields",
        "wp_save_post_revision_check_for_changes",
        "wp_save_post_revision_post_has_changed",
        "wp_revisions_to_keep",
        "set_object_terms",
        "added_term_relationship",
    ] {
        require_unhooked(ctx, hook)?;
    }
    for hook in [
        format!("edit_post_{}", ty.name),
        format!("save_post_{}", ty.name),
        format!("wp_{}_revisions_to_keep", ty.name),
    ] {
        require_unhooked(ctx, &hook)?;
    }
    if ctx.unported_write_constant().is_some() {
        return unsupported("wp_publish_post with a configured revision constant");
    }
    // A default term for taxonomies that have one: category on posts.
    if ty.name == "post" && object_tt_ids(ctx, id, "category")?.is_empty() {
        let default = wprs_options::get(ctx, "default_category", None)?.to_int();
        if default != 0 {
            set_object_terms(ctx, id, &[default], "category")?;
        }
    }
    ctx.update_rows(
        "posts",
        &[("post_status", Field::Text(b"publish".to_vec()))],
        &[("ID", Field::Int(id))],
    )
    .map_err(model_error)?;
    transition_post_status(ctx, ty, id, b"publish", &old_status)?;
    // wp_after_insert_post: wp_save_post_revision_on_insert.
    after_insert_revision(ctx, id)
}

/// wp_insert_post( array( 'post_title' => $title, 'post_status' => 'draft',
/// 'post_type' => 'page', 'post_content' => $content ), true ) by the
/// current user. None when wp_insert_post() returns a WP_Error.
pub fn wp_insert_draft_page<C: RestContext>(
    ctx: &mut C,
    author: i64,
    title: &[u8],
    content: &[u8],
) -> Result<Option<i64>, RestError> {
    let prepared: Prepared = vec![
        ("post_author", author.to_string().into_bytes()),
        ("post_content", content.to_vec()),
        ("post_status", b"draft".to_vec()),
        ("post_title", title.to_vec()),
        ("post_type", b"page".to_vec()),
    ];
    Ok(insert_post_with(ctx, &posts::PAGE, None, &prepared, false, false)?.ok())
}

/// wp_unique_post_slug() for a post type by name, as a string.
pub fn wp_unique_post_slug<C: RestContext>(
    ctx: &mut C,
    slug: Vec<u8>,
    id: i64,
    status: &[u8],
    post_type: &[u8],
    parent: i64,
) -> Result<Vec<u8>, RestError> {
    Ok(wp_unique_post_slug_value(ctx, &slug, id, status, post_type, parent)?.to_string_bytes())
}

/// wp_set_object_terms() for integer term IDs on an object.
pub fn wp_set_object_terms<C: RestContext>(
    ctx: &mut C,
    id: i64,
    terms: &[i64],
    taxonomy: &str,
) -> Result<(), RestError> {
    set_object_terms(ctx, id, terms, taxonomy)
}

/// set_post_format( $post, $format ): validates the slug, creates the
/// `post-format-<slug>` term in `post_format` when absent, and assigns it
/// (or clears `post_format` terms for `standard` / empty / unknown slugs).
pub fn set_post_format<C: RestContext>(
    ctx: &mut C,
    post_id: i64,
    format: &[u8],
) -> Result<(), RestError> {
    let key = if format.is_empty() || format == b"0" {
        Vec::new()
    } else {
        crate::comment_writes::sanitize_key(format)
    };
    let valid = matches!(
        key.as_slice(),
        b"aside"
            | b"chat"
            | b"gallery"
            | b"link"
            | b"image"
            | b"quote"
            | b"status"
            | b"video"
            | b"audio"
    );
    if !valid {
        return set_object_terms(ctx, post_id, &[], "post_format");
    }
    let term_slug = format!("post-format-{}", String::from_utf8_lossy(&key));
    let prefix = ctx.table_prefix();
    let existing = ctx
        .query_column(&format!(
            "SELECT t.term_id FROM {prefix}terms AS t INNER JOIN {prefix}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy = 'post_format' AND t.slug = '{term_slug}' LIMIT 1"
        ))?
        .into_iter()
        .next()
        .map(|id| Value::String(id).to_int());
    let term_id = match existing {
        Some(id) if id > 0 => id,
        _ => {
            if !ctx
                .query_column(&format!(
                    "SELECT term_id FROM {prefix}terms WHERE slug = '{term_slug}' LIMIT 1"
                ))?
                .is_empty()
            {
                return unsupported("post_format slug collision in wp_terms");
            }
            for hook in [
                "pre_insert_term",
                "create_term",
                "created_term",
                "create_post_format",
                "created_post_format",
                "clean_term_cache",
                "edit_term_taxonomy",
                "edited_term_taxonomy",
            ] {
                require_unhooked(ctx, hook)?;
            }
            let term_id = ctx
                .insert_row(
                    "terms",
                    &[
                        ("name", Field::text(&term_slug)),
                        ("slug", Field::text(&term_slug)),
                        ("term_group", Field::Int(0)),
                    ],
                )
                .map_err(model_error)? as i64;
            ctx.insert_row(
                "term_taxonomy",
                &[
                    ("term_id", Field::Int(term_id)),
                    ("taxonomy", Field::text("post_format")),
                    ("description", Field::text("")),
                    ("parent", Field::Int(0)),
                    ("count", Field::Int(0)),
                ],
            )
            .map_err(model_error)?;
            term_id
        }
    };
    set_object_terms(ctx, post_id, &[term_id], "post_format")
}

/// wp_update_post( $postarr ) from wp-admin's edit_post() for a post or
/// page: the given (unslashed) fields over the stored row, then
/// wp_after_insert_post with its revision. Ok(Err(code)) is the WP_Error
/// wp_insert_post returns.
pub fn wp_update_post_fields<C: RestContext>(
    ctx: &mut C,
    id: i64,
    fields: Vec<(&'static str, Vec<u8>)>,
) -> Result<Result<i64, &'static str>, RestError> {
    let before = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
    let ty = match field(&before, "post_type").as_slice() {
        b"post" => &posts::POST,
        b"page" => &posts::PAGE,
        _ => return unsupported("wp_update_post for other post types"),
    };
    let prepared: Prepared = fields;
    Ok(
        match insert_post_with(ctx, ty, Some(before), &prepared, false, false)? {
            Ok(id) => Ok(id),
            Err(error) => Err(error.code),
        },
    )
}

/// wp_insert_post( $postarr, true ) for a new post or page, or
/// wp_update_post( $postarr, true ) when `id` names a stored one, with the
/// given (unslashed) fields, as WP-CLI's `wp post create`/`update` call
/// them. Ok(Err(message)) is the WP_Error message.
pub fn wp_save_post_fields<C: RestContext>(
    ctx: &mut C,
    post_type: &[u8],
    id: Option<i64>,
    fields: Vec<(&'static str, Vec<u8>)>,
) -> Result<Result<i64, &'static str>, RestError> {
    let before = match id {
        Some(id) => match posts::get_post(ctx, id)? {
            Some(before) => Some(before),
            None => return Ok(Err("Invalid post ID.")),
        },
        None => None,
    };
    let post_type = if !post_type.is_empty() {
        post_type.to_vec()
    } else if let Some(before) = &before {
        field(before, "post_type")
    } else {
        b"post".to_vec()
    };
    let ty = match post_type.as_slice() {
        b"post" => &posts::POST,
        b"page" => &posts::PAGE,
        b"wp_block" => &posts::WP_BLOCK,
        b"wp_navigation" => &posts::WP_NAVIGATION,
        b"wp_template" => &posts::WP_TEMPLATE,
        b"wp_template_part" => &posts::WP_TEMPLATE_PART,
        other => match posts::registered_type(ctx, other) {
            Some(ty) => ty,
            None => return unsupported("wp_insert_post for other post types"),
        },
    };
    let mut prepared: Prepared = fields;
    if before.is_some() {
        prepared.push(("post_type", post_type));
    }
    Ok(
        match insert_post_with(ctx, ty, before, &prepared, false, false)? {
            Ok(id) => Ok(id),
            Err(error) => Err(error.message),
        },
    )
}

fn key_to_bytes(key: &wprs_php::Key) -> Vec<u8> {
    match key {
        wprs_php::Key::Int(i) => i.to_string().into_bytes(),
        wprs_php::Key::String(s) => s.clone(),
    }
}

/// wp_insert_post( $postarr, true ) / wp_update_post( $postarr, true ) for a
/// `$postarr` array: `ID` selects the update. Entries that are table columns,
/// `post_category`, `tags_input`, `tax_input`, `meta_input`, `import_id`,
/// `page_template` and `edit_date` are honoured; other keys are ignored as
/// PHP ignores them. Ok(Err(message)) is the WP_Error message.
pub fn wp_save_post_array<C: RestContext>(
    ctx: &mut C,
    postarr: &PhpArray,
    update_only: bool,
) -> Result<Result<i64, &'static str>, RestError> {
    const COLUMNS: &[&str] = &[
        "post_author",
        "post_date",
        "post_date_gmt",
        "post_content",
        "post_content_filtered",
        "post_title",
        "post_excerpt",
        "post_status",
        "comment_status",
        "ping_status",
        "post_password",
        "post_name",
        "post_parent",
        "menu_order",
        "post_mime_type",
        "to_ping",
        "pinged",
        "guid",
    ];
    let get = |name: &str| postarr.get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec()));
    let scalar = |value: &Value| -> Result<Vec<u8>, RestError> {
        match value {
            Value::Array(_) | Value::Object { .. } => unsupported("array post field"),
            other => Ok(other.to_string_bytes()),
        }
    };
    let id = get("ID").map_or(0, Value::to_int);
    let before = if id != 0 {
        match posts::get_post(ctx, id)? {
            Some(before) => Some(before),
            None => return Ok(Err("Invalid post ID.")),
        }
    } else if update_only {
        return Ok(Err("Invalid post ID."));
    } else {
        None
    };
    let post_type = match (&before, get("post_type")) {
        (_, Some(value)) if !scalar(value)?.is_empty() => scalar(value)?,
        (Some(before), _) => field(before, "post_type"),
        _ => b"post".to_vec(),
    };
    let ty = match post_type.as_slice() {
        b"post" => &posts::POST,
        b"page" => &posts::PAGE,
        b"wp_block" => &posts::WP_BLOCK,
        b"wp_navigation" => &posts::WP_NAVIGATION,
        b"wp_template" => &posts::WP_TEMPLATE,
        b"wp_template_part" => &posts::WP_TEMPLATE_PART,
        other => match posts::registered_type(ctx, other) {
            Some(ty) => ty,
            None => return unsupported("wp_insert_post for other post types"),
        },
    };
    let mut fields: Prepared = Vec::new();
    for name in COLUMNS {
        if let Some(value) = get(name) {
            fields.push((*name, scalar(value)?));
        }
    }
    let mut extras = PostExtras::default();
    if let Some(value) = get("post_category") {
        extras.post_category = Some(match value {
            Value::Array(list) => list.iter().map(|(_, v)| v.to_int()).collect(),
            _ => return unsupported("non-array post_category"),
        });
    }
    extras.tags_input = get("tags_input").cloned();
    if let Some(value) = get("tax_input") {
        let Value::Array(list) = value else {
            return unsupported("non-array tax_input");
        };
        for (key, terms) in list.iter() {
            extras.tax_input.push((key_to_bytes(key), terms.clone()));
        }
    }
    if let Some(value) = get("meta_input") {
        let Value::Array(list) = value else {
            return unsupported("non-array meta_input");
        };
        for (key, meta) in list.iter() {
            extras.meta_input.push((key_to_bytes(key), meta.clone()));
        }
    }
    extras.import_id = get("import_id").map_or(0, Value::to_int);
    extras.page_template = get("page_template").map(Value::to_string_bytes);
    let edit_date = get("edit_date").is_some_and(Value::to_bool);
    set_post_extras(ctx, extras);
    Ok(
        match insert_post_with(ctx, ty, before, &fields, edit_date, false)? {
            Ok(id) => Ok(id),
            Err(error) => Err(error.message),
        },
    )
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{CREATABLE, EDITABLE, Handler};
    use crate::posts;
    vec![
        Handler::new("/wp/v2/posts", CREATABLE, |ctx, c| {
            create(ctx, &posts::POST, c.args)
        }),
        Handler::new(r"/wp/v2/posts/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            update(ctx, &posts::POST, c.matched, c.args)
        }),
        Handler::new("/wp/v2/pages", CREATABLE, |ctx, c| {
            create(ctx, &posts::PAGE, c.args)
        }),
        Handler::new(r"/wp/v2/pages/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            update(ctx, &posts::PAGE, c.matched, c.args)
        }),
        Handler::new("/wp/v2/blocks", CREATABLE, |ctx, c| {
            create(ctx, &posts::WP_BLOCK, c.args)
        }),
        Handler::new(r"/wp/v2/blocks/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            update(ctx, &posts::WP_BLOCK, c.matched, c.args)
        }),
        Handler::new("/wp/v2/navigation", CREATABLE, |ctx, c| {
            create(ctx, &posts::WP_NAVIGATION, c.args)
        }),
        Handler::new(r"/wp/v2/navigation/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            update(ctx, &posts::WP_NAVIGATION, c.matched, c.args)
        }),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{CREATABLE, EDITABLE, Permission};
    use crate::posts;
    vec![
        Permission::new("/wp/v2/posts", CREATABLE, |ctx, c| {
            create_permission(ctx, &posts::POST, c.args)
        }),
        Permission::new(r"/wp/v2/posts/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            update_permission(ctx, &posts::POST, c.matched, c.args)
        }),
        Permission::new("/wp/v2/pages", CREATABLE, |ctx, c| {
            create_permission(ctx, &posts::PAGE, c.args)
        }),
        Permission::new(r"/wp/v2/pages/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            update_permission(ctx, &posts::PAGE, c.matched, c.args)
        }),
        Permission::new("/wp/v2/blocks", CREATABLE, |ctx, c| {
            create_permission(ctx, &posts::WP_BLOCK, c.args)
        }),
        Permission::new(r"/wp/v2/blocks/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            update_permission(ctx, &posts::WP_BLOCK, c.matched, c.args)
        }),
        Permission::new("/wp/v2/navigation", CREATABLE, |ctx, c| {
            create_permission(ctx, &posts::WP_NAVIGATION, c.args)
        }),
        Permission::new(r"/wp/v2/navigation/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            update_permission(ctx, &posts::WP_NAVIGATION, c.matched, c.args)
        }),
    ]
}
