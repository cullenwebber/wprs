//! WP_REST_Block_Types_Controller. The bundled blocks and theme registrations
//! come from the pinned registry (harness/php/block-types-data.php). Template
//! part variations are built from the request's active theme and stored parts.
use std::sync::OnceLock;

use crate::handlers::{Call, Check, Handler, Permission, READABLE, Verdict};
use crate::{
    Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, add_link, list, text,
};
use wprs_php::{Key, PhpArray, Value};

pub(crate) const COLLECTION: &str = "/wp/v2/block-types";
pub(crate) const NAMESPACE: &str = r"/wp/v2/block-types/(?P<namespace>[a-zA-Z0-9_-]+)";
pub(crate) const ITEM: &str =
    r"/wp/v2/block-types/(?P<namespace>[a-zA-Z0-9_-]+)/(?P<name>[a-zA-Z0-9_-]+)";

struct Registry {
    blocks: Vec<PhpArray>,
    themes: serde_json::Value,
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut data: serde_json::Value =
            serde_json::from_str(include_str!("../../data/block-types.json"))
                .expect("pinned REST block type data");
        let Value::Array(rows) = Value::from_json(data["blocks"].take()) else {
            unreachable!("block registry list");
        };
        let blocks = rows
            .iter()
            .map(|(_, row)| match row {
                Value::Array(row) => row.clone(),
                _ => unreachable!("block registry row"),
            })
            .collect();
        Registry {
            blocks,
            themes: data["themes"].take(),
        }
    })
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn block_name(block: &PhpArray) -> &[u8] {
    match block.get(&key("name")) {
        Some(Value::String(name)) => name,
        _ => unreachable!("block registry name"),
    }
}

pub(crate) fn registered(name: &[u8]) -> Option<&'static PhpArray> {
    registry()
        .blocks
        .iter()
        .find(|block| block_name(block) == name)
}

fn parameter<'a>(matched: &'a Matched, query: &'a crate::params::Query, name: &str) -> &'a [u8] {
    query
        .string(name)
        .or_else(|| matched.param(name))
        .unwrap_or_default()
}

fn build_plugin_block(name: &str, title: &str) -> PhpArray {
    let mut b = PhpArray::new();
    b.insert(key("api_version"), Value::Int(3));
    b.insert(key("title"), text(title.as_bytes()));
    b.insert(key("name"), text(name.as_bytes()));
    b.insert(key("description"), text(title.as_bytes()));
    b.insert(key("icon"), Value::Null);
    b.insert(key("is_dynamic"), Value::Bool(true));
    b.insert(key("category"), text(b"widgets"));
    b.insert(key("attributes"), Value::Array(PhpArray::new()));
    b.insert(key("provides_context"), Value::Array(PhpArray::new()));
    b.insert(key("uses_context"), Value::Array(PhpArray::new()));
    b.insert(key("supports"), Value::Array(PhpArray::new()));
    b.insert(key("styles"), Value::Array(PhpArray::new()));
    b.insert(key("variations"), Value::Array(PhpArray::new()));
    b.insert(key("keywords"), Value::Array(PhpArray::new()));
    b
}

fn find_plugin<C: RestContext>(
    ctx: &C,
    matched: &Matched,
    query: &crate::params::Query,
) -> Option<PhpArray> {
    let namespace = parameter(matched, query, "namespace");
    let name = parameter(matched, query, "name");
    let target = format!(
        "{}/{}",
        String::from_utf8_lossy(namespace),
        String::from_utf8_lossy(name)
    );
    ctx.plugin_dynamic_blocks()
        .into_iter()
        .find(|(n, _)| n == &target)
        .map(|(n, t)| build_plugin_block(&n, &t))
}

fn find(matched: &Matched, query: &crate::params::Query) -> Option<&'static PhpArray> {
    let namespace = parameter(matched, query, "namespace");
    let name = parameter(matched, query, "name");
    registry().blocks.iter().find(|block| {
        block_name(block)
            .strip_prefix(namespace)
            .and_then(|suffix| suffix.strip_prefix(b"/"))
            == Some(name)
    })
}

fn invalid_block() -> RestErrorResponse {
    RestErrorResponse {
        code: "rest_block_type_invalid",
        message: "Invalid block type.",
        status: 404,
    }
}

fn check_read<C: RestContext>(ctx: &mut C, check: &Check<'_>) -> Verdict {
    if !crate::discovery::can_edit_rest_posts(ctx)? {
        return Ok(Err(RestErrorResponse {
            code: "rest_block_type_cannot_view",
            message: "Sorry, you are not allowed to manage block types.",
            status: crate::auth_required_code(ctx),
        }));
    }
    if check.route == ITEM
        && find(check.matched, check.query).is_none()
        && find_plugin(ctx, check.matched, check.query).is_none()
    {
        return Ok(Err(invalid_block()));
    }
    Ok(Ok(()))
}

fn prepare<C: RestContext>(
    ctx: &mut C,
    call: &Call<'_>,
    block: &PhpArray,
) -> Result<RestResponse, RestError> {
    crate::require_unhooked(ctx, "rest_prepare_block_type")?;
    if call.head {
        return Ok(RestResponse::new(list(vec![])));
    }
    let fields = crate::params::requested_fields(call.args)?;
    let includes = |name: &str| {
        fields.as_ref().is_none_or(|fields| {
            fields.iter().any(|field| {
                field == name.as_bytes()
                    || field
                        .strip_prefix(name.as_bytes())
                        .is_some_and(|rest| rest.starts_with(b"."))
            })
        })
    };
    let name = std::str::from_utf8(block_name(block)).expect("ASCII block registry name");
    let mut data = block.clone();
    let (stylesheet, _) = wprs_theme::bundled::current(ctx)?;
    if let Some(overrides) = registry().themes[stylesheet][name].as_object() {
        for (field, value) in overrides {
            if includes(field) {
                data.insert(key(field), Value::from_json(value.clone()));
            }
        }
    }
    if includes("variations") {
        crate::require_unhooked(ctx, "get_block_type_variations")?;
        if name == "core/template-part" {
            let mut variations =
                wprs_theme::block_templates::build_template_part_block_variations(ctx)?;
            // The template-part callback sets instance descriptions to a
            // boolean. The REST variations schema casts it to a string.
            for variation in variations.as_array_mut().expect("template part variations") {
                if variation["description"] == true {
                    variation["description"] = "1".into();
                }
            }
            data.insert(key("variations"), Value::from_json(variations));
        }
    }
    let mut response = RestResponse::new(Value::Array(data));
    if crate::params::includes_links(call.args)? {
        let namespace = name.split_once('/').expect("namespaced block name").0;
        for (rel, path) in [
            ("collection", COLLECTION.to_string()),
            ("self", format!("{COLLECTION}/{name}")),
            ("up", format!("{COLLECTION}/{namespace}")),
        ] {
            let href = crate::url::rest_url(ctx, path.as_bytes())?;
            add_link(&mut response.links, rel, href, vec![]);
        }
        if block.get(&key("is_dynamic")) == Some(&Value::Bool(true)) {
            let path = format!("/wp/v2/block-renderer/{name}");
            let href = crate::url::rest_url(ctx, path.as_bytes())?;
            let href =
                crate::url::add_query_arg(ctx, &[(b"context".to_vec(), text(b"edit"))], &href)?;
            add_link(
                &mut response.links,
                "https://api.w.org/render-block",
                href,
                vec![],
            );
        }
    }
    Ok(response)
}

fn items<C: RestContext>(ctx: &mut C, call: &Call<'_>) -> Outcome {
    if call.head {
        return Ok(Ok(RestResponse::new(list(vec![]))));
    }
    let namespace = parameter(call.matched, call.query, "namespace");
    let mut items = Vec::new();
    for block in &registry().blocks {
        if !matches!(namespace, b"" | b"0")
            && block_name(block).split(|&b| b == b'/').next() != Some(namespace)
        {
            continue;
        }
        let mut response = prepare(ctx, call, block)?;
        if !response.links.is_empty() {
            let links = crate::compact_links(ctx, &response.links)?;
            if let Value::Array(data) = &mut response.data {
                data.insert(key("_links"), links);
            }
        }
        items.push(response.data);
    }
    for (pname, ptitle) in ctx.plugin_dynamic_blocks() {
        if !matches!(namespace, b"" | b"0")
            && pname.as_bytes().split(|&b| b == b'/').next() != Some(namespace)
        {
            continue;
        }
        let block = build_plugin_block(&pname, &ptitle);
        let mut response = prepare(ctx, call, &block)?;
        if !response.links.is_empty() {
            let links = crate::compact_links(ctx, &response.links)?;
            if let Value::Array(data) = &mut response.data {
                data.insert(key("_links"), links);
            }
        }
        items.push(response.data);
    }
    Ok(Ok(RestResponse::new(list(items))))
}

fn item<C: RestContext>(ctx: &mut C, call: &Call<'_>) -> Outcome {
    if let Some(block) = find(call.matched, call.query) {
        return Ok(Ok(prepare(ctx, call, block)?));
    }
    if let Some(block) = find_plugin(ctx, call.matched, call.query) {
        return Ok(Ok(prepare(ctx, call, &block)?));
    }
    Ok(Err(invalid_block()))
}

pub(crate) fn handlers<C: RestContext>() -> Vec<Handler<C>> {
    vec![
        Handler::new(COLLECTION, READABLE, items),
        Handler::new(NAMESPACE, READABLE, items),
        Handler::new(ITEM, READABLE, item),
    ]
}

pub(crate) fn permissions<C: RestContext>() -> Vec<Permission<C>> {
    [COLLECTION, NAMESPACE, ITEM]
        .into_iter()
        .map(|route| Permission::new(route, READABLE, check_read))
        .collect()
}
