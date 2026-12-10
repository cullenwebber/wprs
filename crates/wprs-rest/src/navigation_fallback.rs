//! WP_REST_Navigation_Fallback_Controller (`/wp-block-editor/v1/navigation-fallback`)
//! and WP_Navigation_Fallback::get_fallback: the most recently published
//! wp_navigation post, or a new one holding the default page list. Classic
//! menu conversion (create_classic_menu_fallback with
//! WP_Classic_To_Block_Menu_Converter) comes first when classic menus exist.
use crate::url::rest_url;
use crate::{
    Links, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, add_link, assoc, can,
    require_unhooked,
};
use wprs_php::{Key, Value};
use wprs_query::Row;

/// get_item_permissions_check.
pub(crate) fn permission<C: RestContext>(
    ctx: &mut C,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    // $post_type->cap->create_posts and ->edit_posts are edit_theme_options.
    if !can(ctx, b"edit_theme_options", &[])?
        || !can(ctx, b"edit_theme_options", &[])?
        || !can(ctx, b"edit_posts", &[])?
    {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_create",
            message: "Sorry, you are not allowed to create Navigation Menus as this user.",
            status: crate::auth_required_code(ctx),
        }));
    }
    // The route registers no arguments: `context` is read unvalidated.
    let edit = matches!(
        q.raw.get(&wprs_php::Key::from_bytes(b"context".to_vec())),
        Some(Value::String(c)) if c == b"edit"
    );
    if edit && !can(ctx, b"edit_theme_options", &[])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_forbidden_context",
            message: "Sorry, you are not allowed to edit Navigation Menus as this user.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

/// get_most_recently_published_navigation.
fn most_recent<C: RestContext>(ctx: &mut C) -> Result<Option<i64>, RestError> {
    let mut args = wprs_php::PhpArray::new();
    args.insert(
        Key::from_bytes(b"post_type".to_vec()),
        Value::String(b"wp_navigation".to_vec()),
    );
    args.insert(
        Key::from_bytes(b"no_found_rows".to_vec()),
        Value::Bool(true),
    );
    args.insert(
        Key::from_bytes(b"update_post_meta_cache".to_vec()),
        Value::Bool(false),
    );
    args.insert(
        Key::from_bytes(b"update_post_term_cache".to_vec()),
        Value::Bool(false),
    );
    args.insert(
        Key::from_bytes(b"order".to_vec()),
        Value::String(b"DESC".to_vec()),
    );
    args.insert(
        Key::from_bytes(b"orderby".to_vec()),
        Value::String(b"date".to_vec()),
    );
    args.insert(
        Key::from_bytes(b"post_status".to_vec()),
        Value::String(b"publish".to_vec()),
    );
    args.insert(Key::from_bytes(b"posts_per_page".to_vec()), Value::Int(1));
    let mut query = wprs_query::wp_query::WpQuery::default();
    query.query(ctx, args)?;
    Ok(query.posts.first().map(wprs_query::wp_query::post_id))
}

/// WP_Navigation_Fallback::get_fallback.
pub fn get_fallback<C: RestContext>(ctx: &mut C) -> Result<Option<i64>, RestError> {
    require_unhooked(ctx, "wp_navigation_should_create_fallback")?;
    if let Some(id) = most_recent(ctx)? {
        return Ok(Some(id));
    }
    if create_classic_menu_fallback(ctx)? {
        return most_recent(ctx);
    }
    // create_default_fallback: core/page-list is registered.
    let prepared: crate::post_save::Prepared = vec![
        ("post_content", b"<!-- wp:page-list /-->".to_vec()),
        ("post_title", b"Navigation".to_vec()),
        ("post_name", b"navigation".to_vec()),
        ("post_status", b"publish".to_vec()),
        ("post_type", b"wp_navigation".to_vec()),
    ];
    match crate::post_save::insert_post_with(
        ctx,
        &crate::posts::WP_NAVIGATION,
        None,
        &prepared,
        false,
        false,
    )? {
        Ok(_) => most_recent(ctx),
        Err(_) => Ok(None),
    }
}

/// get_fallback_classic_menu: the menu at the `primary` location, else the
/// menu slugged `primary`, else the most recently created one.
fn fallback_classic_menu<C: RestContext>(ctx: &mut C) -> Result<Option<Row>, RestError> {
    // wp_get_nav_menus(): get_terms( nav_menu, hide_empty false, orderby name ).
    require_unhooked(ctx, "wp_get_nav_menus")?;
    for hook in [
        "get_terms_args",
        "terms_clauses",
        "get_terms",
        "get_term",
        "get_nav_menu",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let p = ctx.table_prefix();
    let menus = ctx.query_rows(&format!(
        "SELECT t.*, tt.* FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE tt.taxonomy IN ('nav_menu') ORDER BY t.name ASC"
    ))?;
    if menus.is_empty() {
        return Ok(None);
    }
    // get_nav_menu_at_primary_location.
    let locations = wprs_theme::classic::menus::get_nav_menu_locations(ctx)?;
    if let Some(primary) = locations.get(&Key::from_bytes(b"primary".to_vec())) {
        let id = primary.to_int();
        if let Some(menu) = wprs_theme::classic::nav_menu::wp_get_nav_menu_object(ctx, id)? {
            return Ok(Some(menu));
        }
    }
    let field = |row: &Row, name: &str| -> Vec<u8> {
        row.iter()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    // get_nav_menu_with_primary_slug.
    if let Some(menu) = menus.iter().find(|m| field(m, "slug") == b"primary") {
        return Ok(Some(menu.clone()));
    }
    // get_most_recently_created_nav_menu: usort by term_id descending (stable).
    let mut sorted = menus;
    sorted.sort_by_key(|m| std::cmp::Reverse(Value::String(field(m, "term_id")).to_int()));
    Ok(sorted.into_iter().next())
}

/// WP_Classic_To_Block_Menu_Converter::to_blocks.
fn to_blocks(
    parent: i64,
    items: &[wprs_theme::classic::nav_menu::MenuItem],
) -> Vec<wprs_blocks::parser::Block> {
    let mut blocks = Vec::new();
    for item in items.iter().filter(|i| i.menu_item_parent == parent) {
        let has_children = items.iter().any(|i| i.menu_item_parent == item.id);
        let text = |b: &[u8]| Value::String(b.to_vec());
        let class_name = if item.classes.is_empty() {
            Value::Null
        } else {
            text(&item.classes.join(&b' '))
        };
        // object_id is the _menu_item_object_id meta string.
        let id = if item.object == b"custom" {
            Value::Null
        } else {
            text(item.object_id.to_string().as_bytes())
        };
        let kind: Vec<u8> = item
            .kind
            .iter()
            .map(|c| if *c == b'_' { b'-' } else { *c })
            .collect();
        let rel = if item.xfn.is_empty() {
            Value::Null
        } else {
            text(&item.xfn)
        };
        let attrs = assoc(vec![
            ("className", class_name),
            ("description", text(&item.description)),
            ("id", id),
            ("kind", text(&kind)),
            ("label", text(&item.title)),
            ("opensInNewTab", Value::Bool(item.target == b"_blank")),
            ("rel", rel),
            ("title", text(&item.attr_title)),
            ("type", text(&item.object)),
            ("url", text(&item.url)),
        ]);
        let inner_blocks = if has_children {
            to_blocks(item.id, items)
        } else {
            Vec::new()
        };
        // innerContent holds each inner block already serialized.
        let inner_content = inner_blocks
            .iter()
            .map(|b| Some(wprs_blocks::serialize::block(b).unwrap_or_default()))
            .collect();
        blocks.push(wprs_blocks::parser::Block {
            name: Some(if has_children {
                b"core/navigation-submenu".to_vec()
            } else {
                b"core/navigation-link".to_vec()
            }),
            attrs,
            inner_blocks,
            inner_html: Vec::new(),
            inner_content,
        });
    }
    blocks
}

/// create_classic_menu_fallback: whether a wp_navigation post was created.
fn create_classic_menu_fallback<C: RestContext>(ctx: &mut C) -> Result<bool, RestError> {
    let Some(menu) = fallback_classic_menu(ctx)? else {
        return Ok(false);
    };
    // WP_Classic_To_Block_Menu_Converter::convert.
    let items = wprs_theme::classic::nav_menu::wp_get_nav_menu_items_without_query(ctx, &menu)?;
    let content = wprs_blocks::serialize::blocks(&to_blocks(0, &items))
        .map_err(|e| RestError::Unsupported(format!("serialize_blocks: {e:?}")))?;
    if content.is_empty() {
        return Ok(false);
    }
    let field = |name: &str| -> Vec<u8> {
        menu.iter()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    // wp_insert_post() wp_unslash()es its (here unslashed) input.
    let unslash = wprs_formatting::comment::stripslashes;
    let prepared: crate::post_save::Prepared = vec![
        ("post_content", unslash(&content)),
        ("post_title", unslash(&field("name"))),
        ("post_name", unslash(&field("slug"))),
        ("post_status", b"publish".to_vec()),
        ("post_type", b"wp_navigation".to_vec()),
    ];
    Ok(crate::post_save::insert_post_with(
        ctx,
        &crate::posts::WP_NAVIGATION,
        None,
        &prepared,
        false,
        false,
    )?
    .is_ok())
}

/// get_item.
pub(crate) fn get_item<C: RestContext + 'static>(ctx: &mut C) -> Outcome {
    require_unhooked(ctx, "rest_prepare_wp_navigation")?;
    let Some(id) = get_fallback(ctx)? else {
        return Ok(Err(RestErrorResponse {
            code: "no_fallback_menu",
            message: "No fallback menu found.",
            status: 404,
        }));
    };
    let mut response = RestResponse::new(assoc(vec![("id", Value::Int(id))]));
    let mut links = Links::new();
    let href = rest_url(ctx, format!("/wp/v2/navigation/{id}").as_bytes())?;
    add_link(
        &mut links,
        "self",
        href,
        vec![("embeddable".into(), Value::Bool(true))],
    );
    response.links = links;
    Ok(Ok(response))
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{Handler, READABLE};
    vec![Handler::new(
        "/wp-block-editor/v1/navigation-fallback",
        READABLE,
        |ctx, _| get_item(ctx),
    )]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{Permission, READABLE};
    vec![Permission::new(
        "/wp-block-editor/v1/navigation-fallback",
        READABLE,
        |ctx, c| permission(ctx, c.query),
    )]
}
