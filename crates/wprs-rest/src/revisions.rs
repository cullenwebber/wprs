//! WP_REST_Revisions_Controller and WP_REST_Autosaves_Controller reads for
//! posts and pages: the revision and autosave collections with their default
//! collection parameters, single revisions and the latest autosave.
use crate::posts::{PostType, get_post, rfc3339};
use crate::url::{add_query_arg, rest_url};
use crate::{
    Links, Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, add_link,
    assoc, for_collection, list, require_unhooked, text, unsupported,
};
use wprs_feeds::{content, permalinks};
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;
use wprs_query::wp_query::{WpQuery, post_field, post_id};

fn field(row: &Row, name: &str) -> Vec<u8> {
    post_field(row, name).unwrap_or_default().to_vec()
}
fn int(bytes: &[u8]) -> i64 {
    Value::String(bytes.to_vec()).to_int()
}

fn invalid_parent() -> RestErrorResponse {
    RestErrorResponse {
        code: "rest_post_invalid_parent",
        message: "Invalid post parent ID.",
        status: 404,
    }
}

/// WP_REST_Revisions_Controller::get_parent.
fn get_parent<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    id: &[u8],
) -> Result<Result<Row, RestErrorResponse>, RestError> {
    let id = int(id);
    if id <= 0 {
        return Ok(Err(invalid_parent()));
    }
    Ok(match get_post(ctx, id)? {
        Some(post) if field(&post, "post_type") == ty.name.as_bytes() => Ok(post),
        _ => Err(invalid_parent()),
    })
}

/// get_items_permissions_check of the revisions (`parent` parameter) and
/// autosaves (`id` parameter) collections; also the single-item checks.
pub(crate) fn permission<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
    autosaves: bool,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let param = if autosaves { "id" } else { "parent" };
    let parent = match get_parent(ctx, ty, matched.param(param).unwrap_or_default())? {
        Ok(parent) => parent,
        Err(error) => return Ok(Err(error)),
    };
    if !crate::can(ctx, b"edit_post", &[Value::Int(post_id(&parent))])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_read",
            message: if param == "id" {
                "Sorry, you are not allowed to view autosaves of this post."
            } else {
                "Sorry, you are not allowed to view revisions of this post."
            },
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

/// WP_REST_Autosaves_Controller::create_item_permissions_check.
pub(crate) fn create_autosave_permission<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
    args: &PhpArray,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let id = match args.get_bytes(b"id") {
        Some(value) => value.to_int(),
        None => int(matched.param("id").unwrap_or_default()),
    };
    if id == 0 {
        return Ok(Err(RestErrorResponse {
            code: "rest_post_invalid_id",
            message: "Invalid item ID.",
            status: 404,
        }));
    }
    crate::post_save::update_permission(ctx, ty, matched, args)
}

/// WP_REST_Revisions_Controller::delete_item_permissions_check. The server
/// also evaluates this callback when constructing a GET response's Allow.
pub(crate) fn delete_permission<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let parent = match get_parent(ctx, ty, matched.param("parent").unwrap_or_default())? {
        Ok(parent) => parent,
        Err(error) => return Ok(Err(error)),
    };
    let denied = |message| RestErrorResponse {
        code: "rest_cannot_delete",
        message,
        status: crate::auth_required_code(ctx),
    };
    let parent_denied = denied("Sorry, you are not allowed to delete revisions of this post.");
    let revision_denied = denied("Sorry, you are not allowed to delete this revision.");
    if !crate::can(ctx, b"delete_post", &[Value::Int(post_id(&parent))])? {
        return Ok(Err(parent_denied));
    }
    let revision = match get_revision(ctx, matched)? {
        Ok(revision) => revision,
        Err(error) => return Ok(Err(error)),
    };
    if let Err(error) = permission(ctx, ty, matched, false)? {
        return Ok(Err(error));
    }
    if !crate::can(ctx, b"delete_post", &[Value::Int(post_id(&revision))])? {
        return Ok(Err(revision_denied));
    }
    Ok(Ok(()))
}

/// prepare_date_response( $date_gmt, $date ).
fn date(gmt: &[u8], local: Option<&[u8]>) -> Result<Value, RestError> {
    if gmt == b"0000-00-00 00:00:00" {
        return Ok(Value::Null);
    }
    rfc3339(local.unwrap_or(gmt))
}

/// The session token of the request's logged-in cookie (wp_get_session_token).
fn session_token<C: RestContext>(ctx: &mut C) -> Result<Vec<u8>, RestError> {
    let siteurl = crate::string_of(wprs_options::get(ctx, "siteurl", None)?, "siteurl")?;
    let names = wprs_auth::cookie::CookieNames::new(&siteurl);
    let cookie = ctx.cookie(names.logged_in.as_bytes()).map(<[u8]>::to_vec);
    Ok(wprs_auth::cookie::session_token(cookie.as_deref()))
}

/// get_preview_post_link( $parent, preview_id + preview_nonce ) for a
/// viewable post or page.
fn preview_link<C: RestContext>(ctx: &mut C, parent: i64) -> Result<Value, RestError> {
    let Some(post) = get_post(ctx, parent)? else {
        return unsupported("preview link of a missing parent");
    };
    let user = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx);
    let token = session_token(ctx)?;
    let action = text(format!("post_preview_{parent}").as_bytes());
    let nonce = wprs_auth::cookie::wp_create_nonce(ctx, &action, user, &token)
        .map_err(|e| RestError::Unsupported(e.to_string()))?;
    let args = [
        (b"preview_id".to_vec(), Value::Int(parent)),
        (b"preview_nonce".to_vec(), text(&nonce)),
    ];
    let link = permalinks::get_preview_post_link_with(ctx, &post, &args, b"")?;
    Ok(text(&link))
}

/// WP_REST_Revisions_Controller::prepare_item_for_response, and the
/// autosaves controller's preview_link in the edit context.
fn prepare<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    revision: &Row,
    q: &crate::params::Query,
    autosave: bool,
) -> Result<RestResponse, RestError> {
    let previous = ctx.feed_state().post.replace(revision.clone());
    let response = prepare_revision(ctx, ty, revision, q, autosave);
    ctx.feed_state().post = previous;
    response
}

fn prepare_revision<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    revision: &Row,
    q: &crate::params::Query,
    autosave: bool,
) -> Result<RestResponse, RestError> {
    let edit = q.edit;
    let requested = crate::params::requested_fields(&q.raw)?;
    let exact = |name: &str| {
        requested
            .as_ref()
            .is_none_or(|fields| fields.iter().any(|field| field == name.as_bytes()))
    };
    let includes = |name: &str| {
        requested.as_ref().is_none_or(|fields| {
            fields.iter().any(|field| {
                let name = name.as_bytes();
                field == name
                    || (field.starts_with(name) && field.get(name.len()) == Some(&b'.'))
                    || (name.starts_with(field) && name.get(field.len()) == Some(&b'.'))
            })
        })
    };
    require_unhooked(ctx, "rest_prepare_revision")?;
    if autosave {
        require_unhooked(ctx, "rest_prepare_autosave")?;
    }
    let id = post_id(revision);
    let parent = int(&field(revision, "post_parent"));
    let gmt = field(revision, "post_date_gmt");
    let modified_gmt = field(revision, "post_modified_gmt");
    let mut fields = vec![
        ("author", Value::Int(int(&field(revision, "post_author")))),
        ("date", date(&gmt, Some(&field(revision, "post_date")))?),
    ];
    fields.push(("date_gmt", date(&gmt, None)?));
    fields.push(("id", Value::Int(id)));
    fields.push((
        "modified",
        date(&modified_gmt, Some(&field(revision, "post_modified")))?,
    ));
    fields.push(("modified_gmt", date(&modified_gmt, None)?));
    fields.push(("parent", Value::Int(parent)));
    fields.push(("slug", text(&field(revision, "post_name"))));
    fields.retain(|(name, _)| exact(name));
    for (name, column) in [
        ("guid", "guid"),
        ("title", "post_title"),
        ("content", "post_content"),
        ("excerpt", "post_excerpt"),
    ] {
        if !includes(name)
            || (q.embed && matches!(name, "guid" | "content"))
            || (name == "excerpt" && !ty.excerpt())
            || (matches!(name, "content" | "excerpt") && ty.name == "nav_menu_item")
        {
            continue;
        }
        let raw = field(revision, column);
        let mut data = Vec::new();
        // The guid's rendered value comes first; the others start with raw.
        if name != "guid" && edit && includes(&format!("{name}.raw")) {
            data.push(("raw", text(&raw)));
        }
        if includes(&format!("{name}.rendered")) {
            let rendered = match name {
                "guid" => apply_filters(ctx, "get_the_guid", text(&raw), &[Value::Int(id)]),
                "title" => text(&content::get_the_title(ctx, revision)?),
                "content" => text(&content::the_content(ctx, &raw)?),
                _ => text(&content::the_excerpt(ctx, &raw)?),
            };
            data.push(("rendered", rendered));
        }
        // The menu items schema declares guid without sub-properties, so its
        // raw value survives the context filter of the autosaves controller.
        if name == "guid" && (edit || ty.name == "nav_menu_item") && includes("guid.raw") {
            data.push(("raw", text(&raw)));
        }
        fields.push((name, assoc(data)));
    }
    if !q.embed && includes("meta") {
        require_unhooked(ctx, "default_post_metadata")?;
        require_unhooked(ctx, "get_post_metadata")?;
        let is_revision_row = field(revision, "post_type") == b"revision";
        let revisioned_keys = if is_revision_row {
            Some(crate::revisions_api::revision_meta_keys(
                ctx,
                ty.name.as_bytes(),
            ))
        } else {
            None
        };
        let include_key = |meta_key: &[u8]| -> bool {
            revisioned_keys
                .as_ref()
                .is_none_or(|keys| keys.iter().any(|k| k.as_slice() == meta_key))
        };
        let prefix = ctx.table_prefix();
        if matches!(ty.name, "wp_navigation" | "nav_menu_item") {
            // No meta is registered for the type: an empty PHP array.
            fields.push(("meta", list(Vec::new())));
        } else {
            let mut meta_entries: Vec<(&str, Value)> = Vec::new();
            if include_key(b"footnotes") {
                let footnotes = ctx
                    .query_column(&format!(
                        "SELECT meta_value FROM {prefix}postmeta WHERE post_id = {id} AND meta_key = 'footnotes' ORDER BY meta_id ASC LIMIT 1"
                    ))?
                    .into_iter()
                    .next()
                    .unwrap_or_default();
                // The stored value as get_post_meta() returns it (SPEC 5.3).
                let footnotes = match wprs_php::decode_stored(&footnotes) {
                    Value::String(text) => text,
                    _ => return unsupported("non-string footnotes meta"),
                };
                meta_entries.push(("footnotes", text(&footnotes)));
            }
            // `@since 7.2.0` (WP_REST_Revision_Meta_Fields): `wp_pattern_sync_status` is NOT
            // registered with `revisions_enabled`, so it is excluded on actual revision rows
            // (and only included when autosaves returns the non-revision draft post itself, or
            // if explicitly added via `wp_post_revision_meta_keys`).
            if ty.synced_pattern && include_key(b"wp_pattern_sync_status") {
                // wp_pattern_sync_status: the enum partial|unsynced, else null.
                let status = ctx
                    .query_column(&format!(
                        "SELECT meta_value FROM {prefix}postmeta WHERE post_id = {id} AND meta_key = 'wp_pattern_sync_status' ORDER BY meta_id ASC LIMIT 1"
                    ))?
                    .into_iter()
                    .next();
                let status = match status {
                    Some(value) if value == b"partial" || value == b"unsynced" => text(&value),
                    _ => Value::Null,
                };
                meta_entries.push(("wp_pattern_sync_status", status));
            }
            if meta_entries.is_empty() {
                fields.push(("meta", list(Vec::new())));
            } else {
                fields.push(("meta", assoc(meta_entries)));
            }
        }
    }
    if autosave && edit && exact("preview_link") && !ty.viewable {
        // get_preview_post_link() of a type that is not viewable: the
        // empty default after the preview_post_link filter.
        require_unhooked(ctx, "preview_post_link")?;
        fields.push(("preview_link", text(b"")));
    } else if autosave && edit && exact("preview_link") {
        // wp_is_post_autosave: the parent of an autosave revision.
        let name = field(revision, "post_name");
        let marker = format!("{parent}-autosave");
        let is_autosave = name.windows(marker.len()).any(|w| w == marker.as_bytes());
        if !ty.viewable {
            require_unhooked(ctx, "preview_post_link")?;
            if is_autosave && get_post(ctx, parent)?.is_none() {
                return unsupported("preview link of a missing parent");
            }
            fields.push(("preview_link", text(b"")));
        } else if is_autosave {
            fields.push(("preview_link", preview_link(ctx, parent)?));
        } else {
            // The draft updated in place: get_preview_post_link( $post ).
            let link = permalinks::get_preview_post_link(ctx, revision)?;
            fields.push(("preview_link", text(&link)));
        }
    }
    let mut data = assoc(fields);
    if q.embed {
        data = crate::embed_view(
            data,
            &[
                ("author", &[]),
                ("date", &[]),
                ("id", &[]),
                ("parent", &[]),
                ("slug", &[]),
                ("title", &[]),
                ("excerpt", &[]),
            ],
        );
    }
    let mut response = RestResponse::new(data);
    let mut links = Links::new();
    if parent != 0 && exact("parent") {
        let href = rest_url(ctx, format!("/wp/v2/{}/{parent}", ty.rest_base).as_bytes())?;
        add_link(&mut links, "parent", href, Vec::new());
    }
    response.links = links;
    Ok(response)
}

/// wp_revisions_enabled for a post or page: no revision constant and no
/// wp_revisions_to_keep filters.
pub(crate) fn require_revision_defaults<C: RestContext>(
    ctx: &mut C,
    ty: &PostType,
) -> Result<(), RestError> {
    if let Some(name) = ctx.unported_write_constant() {
        return unsupported(format!("revision listings with {name} configured"));
    }
    require_unhooked(ctx, "wp_revisions_to_keep")?;
    require_unhooked(ctx, &format!("wp_{}_revisions_to_keep", ty.name))?;
    Ok(())
}

pub(crate) fn children<C: RestContext>(ctx: &mut C, parent: i64) -> Result<Vec<Row>, RestError> {
    let prefix = ctx.table_prefix();
    Ok(ctx.query_rows(&format!(
        "SELECT {prefix}posts.* FROM {prefix}posts WHERE 1=1 AND {prefix}posts.post_parent = {parent} AND {prefix}posts.post_type = 'revision' AND (({prefix}posts.post_status = 'inherit')) ORDER BY {prefix}posts.post_date DESC, {prefix}posts.ID DESC"
    ))?)
}

/// WP_REST_Revisions_Controller::get_items: a WP_Query over the parent's
/// revisions with the mapped collection parameters.
pub(crate) fn get_items<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let parent = match get_parent(ctx, ty, matched.param("parent").unwrap_or_default())? {
        Ok(parent) => parent,
        Err(error) => return Ok(Err(error)),
    };
    let orderby = q.string("orderby").unwrap_or(b"date").to_vec();
    let search = q.string("search").map(<[u8]>::to_vec);
    if orderby == b"relevance" && search.as_deref().is_none_or(|s| s.is_empty() || s == b"0") {
        return Ok(Err(RestErrorResponse {
            code: "rest_no_search_term_defined",
            message: "You need to define a search term to order by relevance.",
            status: 400,
        }));
    }
    if orderby == b"include" && q.ints("include").is_none_or(<[i64]>::is_empty) {
        return Ok(Err(RestErrorResponse {
            code: "rest_orderby_include_missing_include",
            message: "You need to define an include parameter to order by include.",
            status: 400,
        }));
    }
    require_unhooked(ctx, "rest_revision_query")?;
    let parent_id = post_id(&parent);
    require_revision_defaults(ctx, ty)?;
    let ids = |name: &str| {
        list(
            q.ints(name)
                .unwrap_or_default()
                .iter()
                .map(|id| Value::Int(*id))
                .collect(),
        )
    };
    let per_page_given = q.raw.get(&Key::from_bytes(b"per_page".to_vec())).is_some();
    let mut args: Vec<(&str, Value)> = vec![
        ("post_parent", Value::Int(parent_id)),
        ("post_type", text(b"revision")),
        ("post_status", text(b"inherit")),
        (
            "posts_per_page",
            Value::Int(if per_page_given { q.per_page } else { -1 }),
        ),
        // prepare_items_query maps the request orderby; 'date' resolves to
        // 'date ID' for backward compatibility.
        (
            "orderby",
            text(match orderby.as_slice() {
                b"date" => b"date ID".as_slice(),
                b"id" => b"ID",
                b"include" => b"post__in",
                b"slug" => b"post_name",
                b"include_slugs" => b"post_name__in",
                other => other,
            }),
        ),
        ("order", text(q.string("order").unwrap_or(b"desc"))),
        ("suppress_filters", Value::Bool(true)),
        ("post__not_in", ids("exclude")),
        ("post__in", ids("include")),
        ("paged", Value::Int(q.page)),
    ];
    if let Some(offset) = q.ints("offset") {
        args.push(("offset", Value::Int(offset[0])));
    }
    if let Some(search) = &search {
        args.push(("s", text(search)));
    }
    for (name, _) in &args {
        require_unhooked(ctx, &format!("rest_query_var-{name}"))?;
    }
    let offset = q.ints("offset").map_or(0, |o| o[0]);
    let page = q.page;
    let mut vars = PhpArray::new();
    for (name, value) in &args {
        vars.insert(Key::from_bytes(name.as_bytes().to_vec()), value.clone());
    }
    let mut query = WpQuery::default();
    query.query(ctx, vars.clone())?;
    let mut total = query.found_posts;
    if total < 1 {
        // Out of bounds: count again without pagination or offset.
        vars.remove(&Key::from_bytes(b"paged".to_vec()));
        vars.remove(&Key::from_bytes(b"offset".to_vec()));
        vars.insert(Key::from_bytes(b"fields".to_vec()), text(b"ids"));
        vars.insert(Key::from_bytes(b"posts_per_page".to_vec()), Value::Int(1));
        let mut count = WpQuery::default();
        count.query(ctx, vars)?;
        total = count.found_posts;
    }
    let per_page = query
        .vars
        .get(&Key::from_bytes(b"posts_per_page".to_vec()))
        .map_or(0, Value::to_int);
    let max_pages = if per_page > 0 {
        (total + per_page - 1) / per_page
    } else {
        i64::from(total > 0)
    };
    if total > 0 {
        if offset >= total {
            return Ok(Err(RestErrorResponse {
                code: "rest_revision_invalid_offset_number",
                message: "The offset number requested is larger than or equal to the number of available revisions.",
                status: 400,
            }));
        } else if offset == 0 && page > max_pages {
            return Ok(Err(RestErrorResponse {
                code: "rest_revision_invalid_page_number",
                message: "The page number requested is larger than the number of pages available.",
                status: 400,
            }));
        }
    }
    let mut items = Vec::new();
    for revision in query.posts.clone() {
        let response = prepare(ctx, ty, &revision, q, false)?;
        items.push(for_collection(ctx, response)?);
    }
    let mut response = RestResponse::new(list(items));
    response.header("X-WP-Total", total.to_string(), true);
    response.header("X-WP-TotalPages", max_pages.to_string(), true);
    if page > 1 || max_pages > page {
        let parent_param = int(matched.param("parent").unwrap_or_default());
        let base_path = rest_url(
            ctx,
            format!("wp/v2/{}/{parent_param}/revisions", ty.rest_base).as_bytes(),
        )?;
        let encoded: Vec<(Vec<u8>, Value)> = crate::url::urlencode_flat(&q.raw)?
            .iter()
            .map(|(k, v)| {
                let name = match k {
                    Key::Int(n) => n.to_string().into_bytes(),
                    Key::String(s) => s.clone(),
                };
                (name, v.clone())
            })
            .collect();
        let base = add_query_arg(ctx, &encoded, &base_path)?;
        if page > 1 {
            let prev = (page - 1).min(max_pages);
            let link = add_query_arg(ctx, &[(b"page".to_vec(), Value::Int(prev))], &base)?;
            response.link_header("prev", &link, &[]);
        }
        if max_pages > page {
            let link = add_query_arg(ctx, &[(b"page".to_vec(), Value::Int(page + 1))], &base)?;
            response.link_header("next", &link, &[]);
        }
    }
    Ok(Ok(response))
}

/// WP_REST_Revisions_Controller::get_item.
pub(crate) fn get_item<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let parent = match get_parent(ctx, ty, matched.param("parent").unwrap_or_default())? {
        Ok(parent) => parent,
        Err(error) => return Ok(Err(error)),
    };
    let revision = match get_revision(ctx, matched)? {
        Ok(revision) => revision,
        Err(error) => return Ok(Err(error)),
    };
    let parent_id = post_id(&parent);
    if parent_id != int(&field(&revision, "post_parent")) {
        let message = format!(
            "The revision does not belong to the specified parent with id of \"{parent_id}\""
        );
        let mut response = RestResponse::new(assoc(vec![
            ("code", text(b"rest_revision_parent_id_mismatch")),
            ("message", text(message.as_bytes())),
            ("data", assoc(vec![("status", Value::Int(404))])),
        ]));
        response.status = 404;
        return Ok(Ok(response));
    }
    Ok(Ok(prepare(ctx, ty, &revision, q, false)?))
}

/// wp_delete_post_revision( $revision_id ) / wp_delete_post( $revision_id, true ).
pub fn wp_delete_post_revision<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    if id <= 0 {
        return Ok(false);
    }
    let Some(revision) = get_post(ctx, id)? else {
        return Ok(false);
    };
    if field(&revision, "post_type") != b"revision" {
        return Ok(false);
    }
    for hook in [
        "pre_delete_post",
        "before_delete_post",
        "delete_post_revision",
        "delete_post",
        "deleted_post_revision",
        "deleted_post",
        "after_delete_post",
        "wp_delete_post_revision",
        "delete_postmeta",
        "deleted_postmeta",
        "delete_post_meta",
        "deleted_post_meta",
    ] {
        require_unhooked(ctx, hook)?;
    }
    crate::post_deletes::delete_rows(ctx, id)?;
    Ok(true)
}

/// WP_REST_Revisions_Controller::delete_item.
pub(crate) fn delete_item<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
    args: &PhpArray,
    q: &crate::params::Query,
) -> Outcome {
    let revision = match get_revision(ctx, matched)? {
        Ok(revision) => revision,
        Err(error) => return Ok(Err(error)),
    };
    if !crate::post_deletes::force(args)? {
        return Ok(Err(RestErrorResponse {
            code: "rest_trash_not_supported",
            message: "Revisions do not support trashing. Set 'force=true' to delete.",
            status: 501,
        }));
    }
    let previous = prepare(ctx, ty, &revision, q, false)?.data;
    let deleted = wp_delete_post_revision(ctx, post_id(&revision))?;
    require_unhooked(ctx, "rest_delete_revision")?;
    if !deleted {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_delete",
            message: "The post cannot be deleted.",
            status: 500,
        }));
    }
    Ok(Ok(RestResponse::new(assoc(vec![
        ("deleted", Value::Bool(true)),
        ("previous", previous),
    ]))))
}

/// WP_REST_Revisions_Controller::get_revision.
fn get_revision<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
) -> Result<Result<Row, RestErrorResponse>, RestError> {
    let id = int(matched.param("id").unwrap_or_default());
    let revision = if id > 0 { get_post(ctx, id)? } else { None };
    Ok(revision
        .filter(|row| field(row, "post_type") == b"revision")
        .ok_or(RestErrorResponse {
            code: "rest_post_invalid_id",
            message: "Invalid revision ID.",
            status: 404,
        }))
}

/// WP_REST_Autosaves_Controller::get_items.
pub(crate) fn get_autosaves<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let parent = match get_parent(ctx, ty, matched.param("id").unwrap_or_default())? {
        Ok(parent) => parent,
        Err(error) => return Ok(Err(error)),
    };
    let parent_id = post_id(&parent);
    let marker = format!("{parent_id}-autosave");
    let mut items = Vec::new();
    for revision in children(ctx, parent_id)? {
        let name = field(&revision, "post_name");
        if name.windows(marker.len()).any(|w| w == marker.as_bytes()) {
            let response = prepare(ctx, ty, &revision, q, true)?;
            items.push(for_collection(ctx, response)?);
        }
    }
    Ok(Ok(RestResponse::new(list(items))))
}

/// WP_REST_Autosaves_Controller::get_item: the latest autosave of the parent
/// by any user (the `id` parameter is not read).
pub(crate) fn get_autosave<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let parent_id = int(matched.param("parent").unwrap_or_default());
    if parent_id <= 0 {
        return Ok(Err(RestErrorResponse {
            code: "rest_post_invalid_id",
            message: "Invalid post parent ID.",
            status: 404,
        }));
    }
    let prefix = ctx.table_prefix();
    let autosave = ctx
        .query_rows(&format!(
            "SELECT * FROM {prefix}posts WHERE {prefix}posts.post_name = '{parent_id}-autosave-v1' AND {prefix}posts.post_parent = {parent_id} AND {prefix}posts.post_type = 'revision' AND (({prefix}posts.post_status = 'inherit')) ORDER BY {prefix}posts.post_date DESC LIMIT 0, 1"
        ))?
        .into_iter()
        .next();
    let Some(autosave) = autosave else {
        return Ok(Err(RestErrorResponse {
            code: "rest_post_no_autosave",
            message: "There is no autosave revision for this post.",
            status: 404,
        }));
    };
    Ok(Ok(prepare(ctx, ty, &autosave, q, true)?))
}

/// wp_check_post_lock( $post_id ): another user's lock within the window.
pub(crate) fn post_lock_is_active<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    let prefix = ctx.table_prefix();
    let meta = |ctx: &mut C, key: &str| -> Result<Option<Vec<u8>>, RestError> {
        Ok(ctx
            .query_column(&format!(
                "SELECT meta_value FROM {prefix}postmeta WHERE post_id = {id} AND meta_key = '{key}' ORDER BY meta_id ASC LIMIT 1"
            ))?
            .into_iter()
            .next())
    };
    let Some(lock) = meta(ctx, "_edit_lock")?.filter(|l| !l.is_empty() && l != b"0") else {
        return Ok(false);
    };
    let mut parts = lock.splitn(2, |&b| b == b':');
    let time = int(parts.next().unwrap_or_default());
    let user = match parts.next() {
        Some(user) => int(user),
        None => int(&meta(ctx, "_edit_last")?.unwrap_or_default()),
    };
    if user <= 0
        || ctx
            .query_column(&format!("SELECT ID FROM {prefix}users WHERE ID = {user}"))?
            .is_empty()
    {
        return Ok(false);
    }
    require_unhooked(ctx, "wp_check_post_lock_window")?;
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let current = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) as i64;
    Ok(time != 0 && time > now - 150 && user != current)
}

/// WP_REST_Autosaves_Controller::create_item. A draft by the current user
/// without another user's lock is updated in place (wp_update_post under
/// DOING_AUTOSAVE); autosave revisions of other posts are not ported.
pub(crate) fn create_autosave<C: RestContext + 'static>(
    ctx: &mut C,
    ty: &PostType,
    matched: &Matched,
    args: &wprs_php::PhpArray,
    q: &crate::params::Query,
) -> Outcome {
    let parent = match get_parent(ctx, ty, matched.param("id").unwrap_or_default())? {
        Ok(parent) => parent,
        Err(error) => return Ok(Err(error)),
    };
    let id = post_id(&parent);
    let (prepared, edit_date) = if ty.name == "nav_menu_item" {
        crate::menu_items::prepare_autosave(ctx, &parent, id, args)?;
        (Vec::new(), false)
    } else {
        match crate::post_save::prepare(ctx, ty, Some(&parent), args)? {
            Ok(prepared) => prepared,
            Err(error) => return Ok(Err(error)),
        }
    };
    let user = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) as i64;
    let status = field(&parent, "post_status");
    let is_draft = status == b"draft" || status == b"auto-draft";
    let own_draft = is_draft && int(&field(&parent, "post_author")) == user;
    if !own_draft || post_lock_is_active(ctx, id)? {
        let autosave_id = create_post_autosave(ctx, &parent, &prepared, args, user)?;
        let autosave = get_post(ctx, autosave_id)?.ok_or(RestError::Database)?;
        let mut q = crate::params::Query::defaults(&q.raw);
        q.edit = true;
        return Ok(Ok(prepare(ctx, ty, &autosave, &q, true)?));
    }
    if let Err(error) =
        crate::post_save::insert_post_with(ctx, ty, Some(parent), &prepared, edit_date, true)?
    {
        return Ok(Err(error));
    }
    let post = get_post(ctx, id)?.ok_or(RestError::Database)?;
    let mut q = crate::params::Query::defaults(&q.raw);
    q.edit = true;
    Ok(Ok(prepare(ctx, ty, &post, &q, true)?))
}

/// WP_REST_Autosaves_Controller::create_post_autosave: a new autosave
/// revision when the submitted fields differ from the post, or the user's
/// existing autosave when nothing changed. Overwriting an existing
/// autosave and revisioned meta are not ported.
pub(crate) fn create_post_autosave<C: RestContext>(
    ctx: &mut C,
    post: &Row,
    prepared: &crate::post_save::Prepared,
    args: &wprs_php::PhpArray,
    user: i64,
) -> Result<i64, RestError> {
    use crate::post_writes::{model_error, row_fields, set, site_time};
    // (array) $request->get_param( 'meta' ): post_save::prepare already
    // limited it to registered string values.
    let meta = match crate::post_writes::param(args, "meta") {
        None => wprs_php::PhpArray::new(),
        Some(Value::Array(meta)) => meta.clone(),
        Some(_) => return unsupported("autosaves with non-array meta"),
    };
    let revisioned: &[&str] = if meta.is_empty() {
        &[]
    } else {
        require_unhooked(ctx, "wp_post_revision_meta_keys")?;
        crate::post_updates::revisioned_meta_keys(&String::from_utf8_lossy(&field(
            post,
            "post_type",
        )))
    };
    let meta_value = |key: &str| meta.get(&wprs_php::Key::from_bytes(key.as_bytes().to_vec()));
    for hook in [
        "_wp_post_revision_fields",
        "wp_creating_autosave",
        "_wp_put_post_revision",
        "wp_insert_post_data",
        "wp_insert_post",
        "save_post",
        "save_post_revision",
        "wp_after_insert_post",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let id = post_id(post);
    // _wp_post_revision_data( $post_data, true ): fields missing from the
    // request are null (empty).
    let value = |name: &str| -> Vec<u8> {
        prepared
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let fields = ["post_title", "post_content", "post_excerpt"];
    // Only the fields the request sets are in $new_autosave.
    let present = |name: &str| prepared.iter().any(|(k, _)| *k == name);
    let mut different = fields.iter().filter(|name| present(name)).any(|name| {
        crate::post_updates::normalize_whitespace(&value(name))
            != crate::post_updates::normalize_whitespace(&field(post, name))
    });
    let prefix = ctx.table_prefix();
    // Check if meta values have changed: get_metadata_raw( single ) is the
    // first row unserialized, or null without one; a missing key is ''.
    if !different {
        for key in revisioned {
            let old = ctx
                .query_column(&format!(
                    "SELECT meta_value FROM {prefix}postmeta WHERE post_id = {id} AND meta_key = '{key}' ORDER BY meta_id ASC LIMIT 1"
                ))?
                .into_iter()
                .next()
                .map(|raw| wprs_php::decode_stored(&raw));
            let new = match meta_value(key) {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => Vec::new(),
                Some(_) => return unsupported("autosaves with non-string revisioned meta"),
            };
            if !matches!(old, Some(Value::String(ref s)) if *s == new) {
                different = true;
                break;
            }
        }
    }
    let old = ctx.query_column(&format!(
        "SELECT ID FROM {prefix}posts WHERE post_parent = {id} AND post_type = 'revision' AND post_status = 'inherit' AND post_name = '{id}-autosave-v1' AND post_author = {user} ORDER BY post_date DESC LIMIT 1"
    ))?;
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let local = site_time(ctx, now)?;
    let gmt = wprs_php::date::gmdate_mysql(now).into_bytes();
    // wp_update_post / _wp_put_post_revision both reach wp_insert_post,
    // whose sanitize_post( 'db' ) runs the title/content/excerpt save filters.
    let mut saved: Vec<(&str, Vec<u8>)> = Vec::new();
    for name in fields {
        let filtered = crate::post_writes::sanitize_saved(
            ctx,
            name.trim_start_matches("post_"),
            &value(name),
        )?;
        saved.push((name, filtered));
    }
    let value = |name: &str| -> Vec<u8> {
        saved
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    if let Some(old) = old.first() {
        let old = int(old);
        if !different {
            return Ok(old);
        }
        // wp_update_post( $new_autosave + ID + post_author ): the empty
        // revision dates make wp_insert_post stamp the current time.
        // wp_update_post merges the old autosave's other fields, and
        // sanitize_post( 'db' ) filters the merged row again.
        let stored = ctx
            .query_rows(&format!(
                "SELECT post_title, post_content, post_excerpt FROM {prefix}posts WHERE ID = {old}"
            ))?
            .into_iter()
            .next()
            .ok_or_else(|| RestError::Unsupported("autosave vanished".into()))?;
        let mut changes: Vec<(&str, wprs_db::Field)> = Vec::new();
        for name in fields {
            let filtered = if present(name) {
                value(name)
            } else {
                crate::post_writes::sanitize_saved(
                    ctx,
                    name.trim_start_matches("post_"),
                    &field(&stored, name),
                )?
            };
            changes.push((name, wprs_db::Field::Text(filtered)));
        }
        changes.push(("post_author", wprs_db::Field::Int(user)));
        changes.push(("post_date", wprs_db::Field::Text(local.clone())));
        changes.push(("post_date_gmt", wprs_db::Field::Text(gmt.clone())));
        changes.push(("post_modified", wprs_db::Field::Text(local.clone())));
        changes.push(("post_modified_gmt", wprs_db::Field::Text(gmt.clone())));
        for hook in [
            "pre_post_update",
            "post_updated",
            "edit_post",
            "edit_post_revision",
        ] {
            require_unhooked(ctx, hook)?;
        }
        ctx.update_rows("posts", &changes, &[("ID", wprs_db::Field::Int(old))])
            .map_err(model_error)?;
        attach_revisioned_meta(ctx, old, revisioned, &meta)?;
        return Ok(old);
    }
    let mut revision: Row = Vec::new();
    for name in fields {
        set(&mut revision, name, value(name));
    }
    for (name, v) in [
        ("post_parent", id.to_string()),
        ("post_name", format!("{id}-autosave-v1")),
        ("post_status", "inherit".into()),
        ("post_type", "revision".into()),
        ("comment_status", "closed".into()),
        ("ping_status", "closed".into()),
        ("post_author", user.to_string()),
    ] {
        set(&mut revision, name, v.into_bytes());
    }
    for name in [
        "post_content_filtered",
        "post_password",
        "to_ping",
        "pinged",
        "post_mime_type",
        "guid",
    ] {
        set(&mut revision, name, Vec::new());
    }
    for (name, v) in [
        ("post_date", &local),
        ("post_date_gmt", &gmt),
        ("post_modified", &local),
        ("post_modified_gmt", &gmt),
    ] {
        set(&mut revision, name, v.clone());
    }
    let revision_id = ctx
        .insert_row("posts", &row_fields(&revision))
        .map_err(model_error)? as i64;
    let guid =
        wprs_feeds::links::home_url(ctx, format!("?p={revision_id}").as_bytes(), Value::Null)?;
    ctx.update_rows(
        "posts",
        &[("guid", wprs_db::Field::Text(guid))],
        &[("ID", wprs_db::Field::Int(revision_id))],
    )
    .map_err(model_error)?;
    attach_revisioned_meta(ctx, revision_id, revisioned, &meta)?;
    Ok(revision_id)
}

/// Attached any passed meta values that have revisions enabled:
/// update_metadata( 'post', $revision_id, $key, wp_slash( $value ) ).
fn attach_revisioned_meta<C: RestContext>(
    ctx: &mut C,
    revision_id: i64,
    revisioned: &[&str],
    meta: &wprs_php::PhpArray,
) -> Result<(), RestError> {
    for key in revisioned {
        match meta.get(&wprs_php::Key::from_bytes(key.as_bytes().to_vec())) {
            None | Some(Value::Null) => {}
            Some(Value::String(value)) => {
                crate::post_save::update_metadata(ctx, revision_id, key, value)?
            }
            Some(_) => return unsupported("autosaves with non-string revisioned meta"),
        }
    }
    Ok(())
}

/// wp_delete_post( $id, true ) for a revision or autosave: the hooks that
/// would run must be unused, then its meta, term relationships and row go.
pub(crate) fn delete_revision_rows<C: RestContext>(ctx: &mut C, id: i64) -> Result<(), RestError> {
    for hook in [
        "pre_delete_post",
        "before_delete_post",
        "delete_post",
        "deleted_post",
        "after_delete_post",
        "delete_post_revision",
        "deleted_post_revision",
        "delete_postmeta",
        "deleted_postmeta",
        "delete_term_relationships",
        "deleted_term_relationships",
        "rest_delete_revision",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let prefix = ctx.table_prefix();
    for table in [
        "postmeta WHERE post_id",
        "term_relationships WHERE object_id",
    ] {
        ctx.query_column(&format!("DELETE FROM {prefix}{table} = {id}"))?;
    }
    ctx.query_column(&format!("DELETE FROM {prefix}posts WHERE ID = {id}"))?;
    Ok(())
}

/// The trashing error of WP_REST_Revisions_Controller::delete_item.
pub(crate) fn trash_not_supported() -> RestErrorResponse {
    RestErrorResponse {
        code: "rest_trash_not_supported",
        message: "Revisions do not support trashing. Set 'force=true' to delete.",
        status: 501,
    }
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{CREATABLE, DELETABLE, Handler, READABLE};
    use crate::posts;
    vec![
        Handler::new(
            r"/wp/v2/posts/(?P<parent>[\d]+)/revisions",
            READABLE,
            |ctx, c| get_items(ctx, &posts::POST, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/posts/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| get_item(ctx, &posts::POST, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/posts/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            DELETABLE,
            |ctx, c| delete_item(ctx, &posts::POST, c.matched, c.args, c.query),
        ),
        Handler::new(
            r"/wp/v2/posts/(?P<id>[\d]+)/autosaves",
            READABLE,
            |ctx, c| get_autosaves(ctx, &posts::POST, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/posts/(?P<id>[\d]+)/autosaves",
            CREATABLE,
            |ctx, c| create_autosave(ctx, &posts::POST, c.matched, c.args, c.query),
        ),
        Handler::new(
            r"/wp/v2/posts/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| get_autosave(ctx, &posts::POST, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/pages/(?P<parent>[\d]+)/revisions",
            READABLE,
            |ctx, c| get_items(ctx, &posts::PAGE, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/pages/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| get_item(ctx, &posts::PAGE, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/pages/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            DELETABLE,
            |ctx, c| delete_item(ctx, &posts::PAGE, c.matched, c.args, c.query),
        ),
        Handler::new(
            r"/wp/v2/pages/(?P<id>[\d]+)/autosaves",
            READABLE,
            |ctx, c| get_autosaves(ctx, &posts::PAGE, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/pages/(?P<id>[\d]+)/autosaves",
            CREATABLE,
            |ctx, c| create_autosave(ctx, &posts::PAGE, c.matched, c.args, c.query),
        ),
        Handler::new(
            r"/wp/v2/pages/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| get_autosave(ctx, &posts::PAGE, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/blocks/(?P<parent>[\d]+)/revisions",
            READABLE,
            |ctx, c| get_items(ctx, &posts::WP_BLOCK, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/blocks/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| get_item(ctx, &posts::WP_BLOCK, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/blocks/(?P<id>[\d]+)/autosaves",
            READABLE,
            |ctx, c| get_autosaves(ctx, &posts::WP_BLOCK, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/blocks/(?P<id>[\d]+)/autosaves",
            CREATABLE,
            |ctx, c| create_autosave(ctx, &posts::WP_BLOCK, c.matched, c.args, c.query),
        ),
        Handler::new(
            r"/wp/v2/blocks/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| get_autosave(ctx, &posts::WP_BLOCK, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/navigation/(?P<parent>[\d]+)/revisions",
            READABLE,
            |ctx, c| get_items(ctx, &posts::WP_NAVIGATION, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/navigation/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| get_item(ctx, &posts::WP_NAVIGATION, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/navigation/(?P<id>[\d]+)/autosaves",
            READABLE,
            |ctx, c| get_autosaves(ctx, &posts::WP_NAVIGATION, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/navigation/(?P<id>[\d]+)/autosaves",
            CREATABLE,
            |ctx, c| create_autosave(ctx, &posts::WP_NAVIGATION, c.matched, c.args, c.query),
        ),
        Handler::new(
            r"/wp/v2/navigation/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| get_autosave(ctx, &posts::WP_NAVIGATION, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/blocks/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            DELETABLE,
            |ctx, c| delete_item(ctx, &posts::WP_BLOCK, c.matched, c.args, c.query),
        ),
        Handler::new(
            r"/wp/v2/navigation/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            DELETABLE,
            |ctx, c| delete_item(ctx, &posts::WP_NAVIGATION, c.matched, c.args, c.query),
        ),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{CREATABLE, DELETABLE, Permission, READABLE};
    use crate::posts;
    vec![
        Permission::new(
            r"/wp/v2/posts/(?P<parent>[\d]+)/revisions",
            READABLE,
            |ctx, c| permission(ctx, &posts::POST, c.matched, false),
        ),
        Permission::new(
            r"/wp/v2/posts/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| permission(ctx, &posts::POST, c.matched, false),
        ),
        Permission::new(
            r"/wp/v2/posts/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            DELETABLE,
            |ctx, c| delete_permission(ctx, &posts::POST, c.matched),
        ),
        Permission::new(
            r"/wp/v2/posts/(?P<id>[\d]+)/autosaves",
            READABLE,
            |ctx, c| permission(ctx, &posts::POST, c.matched, true),
        ),
        Permission::new(
            r"/wp/v2/posts/(?P<id>[\d]+)/autosaves",
            CREATABLE,
            |ctx, c| create_autosave_permission(ctx, &posts::POST, c.matched, c.args),
        ),
        Permission::new(
            r"/wp/v2/posts/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| permission(ctx, &posts::POST, c.matched, false),
        ),
        Permission::new(
            r"/wp/v2/pages/(?P<parent>[\d]+)/revisions",
            READABLE,
            |ctx, c| permission(ctx, &posts::PAGE, c.matched, false),
        ),
        Permission::new(
            r"/wp/v2/pages/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| permission(ctx, &posts::PAGE, c.matched, false),
        ),
        Permission::new(
            r"/wp/v2/pages/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            DELETABLE,
            |ctx, c| delete_permission(ctx, &posts::PAGE, c.matched),
        ),
        Permission::new(
            r"/wp/v2/pages/(?P<id>[\d]+)/autosaves",
            READABLE,
            |ctx, c| permission(ctx, &posts::PAGE, c.matched, true),
        ),
        Permission::new(
            r"/wp/v2/pages/(?P<id>[\d]+)/autosaves",
            CREATABLE,
            |ctx, c| create_autosave_permission(ctx, &posts::PAGE, c.matched, c.args),
        ),
        Permission::new(
            r"/wp/v2/pages/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| permission(ctx, &posts::PAGE, c.matched, false),
        ),
        Permission::new(
            r"/wp/v2/blocks/(?P<parent>[\d]+)/revisions",
            READABLE,
            |ctx, c| permission(ctx, &posts::WP_BLOCK, c.matched, false),
        ),
        Permission::new(
            r"/wp/v2/blocks/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| permission(ctx, &posts::WP_BLOCK, c.matched, false),
        ),
        Permission::new(
            r"/wp/v2/blocks/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            DELETABLE,
            |ctx, c| delete_permission(ctx, &posts::WP_BLOCK, c.matched),
        ),
        Permission::new(
            r"/wp/v2/blocks/(?P<id>[\d]+)/autosaves",
            READABLE,
            |ctx, c| permission(ctx, &posts::WP_BLOCK, c.matched, true),
        ),
        Permission::new(
            r"/wp/v2/blocks/(?P<id>[\d]+)/autosaves",
            CREATABLE,
            |ctx, c| crate::post_save::update_permission(ctx, &posts::WP_BLOCK, c.matched, c.args),
        ),
        Permission::new(
            r"/wp/v2/blocks/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| permission(ctx, &posts::WP_BLOCK, c.matched, false),
        ),
        Permission::new(
            r"/wp/v2/navigation/(?P<parent>[\d]+)/revisions",
            READABLE,
            |ctx, c| permission(ctx, &posts::WP_NAVIGATION, c.matched, false),
        ),
        Permission::new(
            r"/wp/v2/navigation/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| permission(ctx, &posts::WP_NAVIGATION, c.matched, false),
        ),
        Permission::new(
            r"/wp/v2/navigation/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            DELETABLE,
            |ctx, c| delete_permission(ctx, &posts::WP_NAVIGATION, c.matched),
        ),
        Permission::new(
            r"/wp/v2/navigation/(?P<id>[\d]+)/autosaves",
            READABLE,
            |ctx, c| permission(ctx, &posts::WP_NAVIGATION, c.matched, true),
        ),
        Permission::new(
            r"/wp/v2/navigation/(?P<id>[\d]+)/autosaves",
            CREATABLE,
            |ctx, c| {
                crate::post_save::update_permission(ctx, &posts::WP_NAVIGATION, c.matched, c.args)
            },
        ),
        Permission::new(
            r"/wp/v2/navigation/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| permission(ctx, &posts::WP_NAVIGATION, c.matched, false),
        ),
    ]
}
