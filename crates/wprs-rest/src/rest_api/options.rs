//! rest_handle_options_request (the `rest_pre_dispatch` default for OPTIONS):
//! WP_REST_Server::get_data_for_route in the `help` context, which adds the
//! route schema. The schemas are generated from the pinned reference by
//! `harness/php/rest-route-schemas.php` into `data/route-schemas.json`, with
//! the REST API root URL in schema links left as `{{rest_url}}`.
use crate::url::rest_url;
use crate::{
    RestContext, RestError, RestResponse, assoc, list, require_unhooked, text, unsupported,
};
use std::sync::OnceLock;
use wprs_php::{Key, PhpArray, Value};

/// Routes whose OPTIONS data is ported: their schemas hold no per-site or
/// per-request values beyond the REST URL.
const PORTED: &[&str] = &[
    "/wp/v2/posts",
    "/wp/v2/pages",
    "/wp/v2/media",
    "/wp/v2/blocks",
    "/wp/v2/templates",
    crate::templates::TEMPLATES_ITEM,
    crate::templates::TEMPLATE_AUTOSAVES,
    crate::templates::TEMPLATE_AUTOSAVE,
    "/wp/v2/template-parts",
    crate::templates::PARTS_ITEM,
    crate::templates::PART_AUTOSAVES,
    crate::templates::PART_AUTOSAVE,
    "/wp/v2/block-directory/search",
    "/wp/v2/navigation",
    r"/wp/v2/navigation/(?P<id>[\d]+)",
    "/wp/v2/settings",
    r"/wp/v2/global-styles/(?P<id>[\/\d+]+)",
    "/wp/v2/menus",
    r"/wp/v2/menus/(?P<id>[\d]+)",
    crate::font_families::FAMILIES,
    crate::font_families::FAMILY,
    crate::font_families::FACES,
    // The block editor's api-fetch batching asks for the batch route's
    // maxItems with OPTIONS; it has no schema, only endpoint arguments.
    "/batch/v1",
];

fn schemas() -> &'static Vec<(String, serde_json::Value)> {
    static DATA: OnceLock<Vec<(String, serde_json::Value)>> = OnceLock::new();
    DATA.get_or_init(|| {
        let document: serde_json::Value =
            serde_json::from_str(include_str!("../../data/route-schemas.json"))
                .expect("pinned REST route schemas");
        document["schemas"]
            .as_array()
            .expect("schemas")
            .iter()
            .map(|entry| {
                (
                    entry["route"].as_str().expect("route").to_string(),
                    entry["schema"].clone(),
                )
            })
            .collect()
    })
}

/// Fill `{{rest_url}}` placeholders with rest_url().
fn fill(value: &serde_json::Value, root: &str) -> serde_json::Value {
    match value {
        serde_json::Value::String(s) => match s.strip_prefix("{{rest_url}}") {
            Some(rest) => serde_json::Value::String(format!("{root}{rest}")),
            None => value.clone(),
        },
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(|v| fill(v, root)).collect())
        }
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), fill(v, root)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The OPTIONS response for a request route: the first matching route's
/// help data, or an empty array when no route matches.
pub(crate) fn handle<C: RestContext>(ctx: &mut C, path: &[u8]) -> Result<RestResponse, RestError> {
    require_unhooked(ctx, "rest_endpoints")?;
    let Some(matched) = crate::match_route(ctx, path, "*")? else {
        return Ok(RestResponse::new(Value::Array(PhpArray::new())));
    };
    let route = crate::routes::ROUTES[matched.index].0;
    if !PORTED.contains(&route) {
        return unsupported(format!("OPTIONS requests to {route}"));
    }
    crate::index::require_english_descriptions(ctx)?;
    let Some(entry) = crate::index::route_entry(route) else {
        return unsupported(format!("route data for {route}"));
    };
    let Value::Array(mut data) = Value::from_json(entry.clone()) else {
        return unsupported("non-array REST route data");
    };
    if let Some((_, schema)) = schemas().iter().find(|(r, _)| r == route) {
        let root = String::from_utf8_lossy(&rest_url(ctx, b"")?).into_owned();
        data.insert(
            Key::from_bytes(b"schema".to_vec()),
            Value::from_json(fill(schema, &root)),
        );
    }
    if !route.contains("(?P<") {
        let href = rest_url(ctx, route.as_bytes())?;
        data.insert(
            Key::from_bytes(b"_links".to_vec()),
            assoc(vec![(
                "self",
                list(vec![assoc(vec![("href", text(&href))])]),
            )]),
        );
    }
    let mut response = RestResponse::new(Value::Array(data));
    response.matched_route = Some(matched.index);
    response.matched_state = Some(matched);
    Ok(response)
}
