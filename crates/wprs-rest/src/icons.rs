//! The pinned core icon registry and its two REST controllers
//! (class-wp-rest-icons-controller.php and class-wp-rest-icon-collections-controller.php).
use crate::handlers::{Call, Handler, Permission, PermissionCallback, READABLE, Verdict};
use crate::{RestContext, RestErrorResponse, RestResponse, assoc, list, text};
use serde::Deserialize;
use std::sync::OnceLock;
use wprs_php::Value;

pub(crate) const ICONS: &str = "/wp/v2/icons";
pub(crate) const SCOPED: &str = r"/wp/v2/icons/(?P<collection>[a-z0-9](?:[a-z0-9_-]*[a-z0-9])?)";
pub(crate) const ICON: &str =
    r"/wp/v2/icons/(?P<name>[a-z0-9](?:[a-z0-9_-]*[a-z0-9])?/[a-z0-9](?:[a-z0-9_-]*[a-z0-9])?)";
pub(crate) const COLLECTIONS: &str = "/wp/v2/icon-collections";
pub(crate) const COLLECTION: &str =
    r"/wp/v2/icon-collections/(?P<slug>[a-z0-9](?:[a-z0-9_-]*[a-z0-9])?)";

pub(crate) fn is_listing(route: &str) -> bool {
    matches!(route, ICONS | SCOPED | COLLECTIONS)
}

// icons.php::_wp_register_default_icon_collections().
const CORE: &[u8] = b"core";

#[derive(Deserialize)]
struct Icon {
    name: String,
    label: String,
    content: String,
    collection: String,
    #[serde(default)]
    keywords: Vec<String>,
}

/// WP_Icons_Registry::get_registered_icons() in registration order.
fn registered_icons() -> &'static [Icon] {
    static DATA: OnceLock<Vec<Icon>> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../data/icons.json")).expect("pinned icons")
    })
}

fn parameter<'a>(call: &'a Call<'_>, name: &str) -> Option<&'a [u8]> {
    call.query.string(name).or_else(|| call.matched.param(name))
}

/// get_items_permissions_check(), also used by each item permission callback.
fn permission<C: RestContext>(ctx: &mut C, message: &'static str) -> Verdict {
    if crate::discovery::can_edit_rest_posts(ctx)? {
        return Ok(Ok(()));
    }
    Ok(Err(RestErrorResponse {
        code: "rest_cannot_view",
        message,
        status: crate::auth_required_code(ctx),
    }))
}

fn missing(code: &str, kind: &str, id: &[u8]) -> RestResponse {
    let mut message = format!("{kind} not found: \"").into_bytes();
    message.extend_from_slice(id);
    message.extend_from_slice(b"\".");
    let mut response = RestResponse::new(assoc(vec![
        ("code", text(code.as_bytes())),
        ("message", text(&message)),
        ("data", assoc(vec![("status", Value::Int(404))])),
    ]));
    response.status = 404;
    response
}

fn missing_collection(slug: &[u8]) -> RestResponse {
    missing("rest_icon_collection_not_found", "Icon collection", slug)
}

/// WP_REST_Icons_Controller::prepare_item_for_response(). All five fields
/// (`@since 7.2.0` adds `keywords`) are available in each context. The server applies `_fields`.
fn icon_data(icon: &Icon) -> Value {
    let keywords = list(icon.keywords.iter().map(|k| text(k.as_bytes())).collect());
    assoc(vec![
        ("name", text(icon.name.as_bytes())),
        ("label", text(icon.label.as_bytes())),
        ("content", text(icon.content.as_bytes())),
        ("collection", text(icon.collection.as_bytes())),
        ("keywords", keywords),
    ])
}

/// WP_REST_Icons_Controller::get_items(). The registry uses stripos() on
/// name and label, and treats the search string '0' as empty.
fn get_icons(call: &Call<'_>) -> RestResponse {
    let collection = parameter(call, "collection");
    if let Some(slug) = collection
        && slug != CORE
    {
        return missing_collection(slug);
    }
    let search = call
        .query
        .string("search")
        .filter(|s| !s.is_empty() && *s != b"0");
    let matches = |field: &str, search: &[u8]| {
        field
            .as_bytes()
            .windows(search.len())
            .any(|part| part.eq_ignore_ascii_case(search))
    };
    let icons = registered_icons()
        .iter()
        .filter(|icon| collection.is_none_or(|slug| icon.collection.as_bytes() == slug))
        .filter(|icon| search.is_none_or(|s| matches(&icon.name, s) || matches(&icon.label, s)))
        .map(icon_data)
        .collect();
    RestResponse::new(list(icons))
}

/// WP_REST_Icons_Controller::get_item().
fn get_icon(call: &Call<'_>) -> RestResponse {
    let name = parameter(call, "name").unwrap_or_default();
    registered_icons()
        .iter()
        .find(|icon| icon.name.as_bytes() == name)
        .map_or_else(
            || missing("rest_icon_not_found", "Icon", name),
            |icon| RestResponse::new(icon_data(icon)),
        )
}

/// WP_REST_Icon_Collections_Controller::prepare_item_for_response().
fn collection_data() -> Value {
    assoc(vec![
        ("slug", text(CORE)),
        ("label", text(b"WordPress")),
        ("description", text(b"Default icon collection.")),
    ])
}

/// WP_REST_Icon_Collections_Controller::get_item().
fn get_collection(call: &Call<'_>) -> RestResponse {
    let slug = parameter(call, "slug").unwrap_or_default();
    if slug == CORE {
        RestResponse::new(collection_data())
    } else {
        missing_collection(slug)
    }
}

pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<Handler<C>> {
    vec![
        Handler::new(ICONS, READABLE, |_, call| Ok(Ok(get_icons(call)))),
        Handler::new(SCOPED, READABLE, |_, call| Ok(Ok(get_icons(call)))),
        Handler::new(ICON, READABLE, |_, call| Ok(Ok(get_icon(call)))),
        Handler::new(COLLECTIONS, READABLE, |_, _| {
            Ok(Ok(RestResponse::new(list(vec![collection_data()]))))
        }),
        Handler::new(COLLECTION, READABLE, |_, call| Ok(Ok(get_collection(call)))),
    ]
}

pub(crate) fn permissions<C: RestContext>() -> Vec<Permission<C>> {
    let icons: PermissionCallback<C> = |ctx, _| {
        permission(
            ctx,
            "Sorry, you are not allowed to view the registered icons.",
        )
    };
    let collections: PermissionCallback<C> = |ctx, _| {
        permission(
            ctx,
            "Sorry, you are not allowed to view the registered icon collections.",
        )
    };
    vec![
        Permission::new(ICONS, READABLE, icons),
        Permission::new(SCOPED, READABLE, icons),
        Permission::new(ICON, READABLE, icons),
        Permission::new(COLLECTIONS, READABLE, collections),
        Permission::new(COLLECTION, READABLE, collections),
    ]
}
