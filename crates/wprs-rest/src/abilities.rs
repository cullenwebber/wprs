//! The `wp-abilities/v1` read controllers
//! (class-wp-rest-abilities-v1-list-controller.php and
//! class-wp-rest-abilities-v1-categories-controller.php) over the registry
//! core fills on `wp_abilities_api_init`: the `site` and `user` categories
//! and the three `core/*` abilities (abilities.php). Running an ability
//! is ported for the two abilities that need no environment probe
//! (`core/get-site-info`, `core/get-user-info`) and their default input.
use crate::handlers::{Call, Check, Handler, Permission, PermissionCallback, READABLE, Verdict};
use crate::{
    Outcome, RestContext, RestErrorResponse, RestResponse, add_link, assoc, list, require_unhooked,
    text, unsupported,
};
use serde_json::{Value as Json, json};
use std::sync::OnceLock;
use wprs_php::Value;

const NAMESPACE: &str = "wp-abilities/v1";
const ABILITIES: &str = "/wp-abilities/v1/abilities";
const ABILITY: &str = r"/wp-abilities/v1/abilities/(?P<name>[a-zA-Z0-9\-\/]+)";
const CATEGORIES: &str = "/wp-abilities/v1/categories";
const CATEGORY: &str = r"/wp-abilities/v1/categories/(?P<slug>[a-z0-9]+(?:-[a-z0-9]+)*)";

struct Ability {
    name: &'static str,
    label: &'static str,
    description: &'static str,
    category: &'static str,
    input_schema: Json,
    output_schema: Json,
}

/// An `{type, title, description}` schema property.
fn prop(kind: &str, title: &str, description: &str) -> Json {
    json!({"type": kind, "title": title, "description": description})
}

/// The `fields` input every core ability takes.
fn input_schema(fields: &[&str]) -> Json {
    json!({
        "type": "object",
        "properties": {
            "fields": {
                "type": "array",
                "items": {"type": "string", "enum": fields},
                "description": "Optional: Limit response to specific fields. If omitted, all fields are returned.",
            },
        },
        "additionalProperties": false,
        "default": [],
    })
}

fn output_schema(properties: Json) -> Json {
    json!({"type": "object", "properties": properties, "additionalProperties": false})
}

/// wp_register_core_abilities(), in registration order.
fn registered() -> &'static [Ability] {
    static DATA: OnceLock<Vec<Ability>> = OnceLock::new();
    DATA.get_or_init(|| {
        let site = json!({
            "name": prop("string", "Site Title", "The site title."),
            "description": prop("string", "Tagline", "The site tagline."),
            "url": prop("string", "Site Address (URL)", "The public URL where visitors access the site. May differ from the WordPress installation URL."),
            "wpurl": prop("string", "WordPress Address (URL)", "The URL where WordPress core files are served. May differ from the public site URL."),
            "admin_email": prop("string", "Administration Email Address", "The site administrator email address."),
            "charset": prop("string", "Site Charset", "The site character encoding."),
            "language": prop("string", "Site Language", "The site locale in dash form (e.g. en-US)."),
            "version": prop("string", "WordPress Version", "The WordPress core version running on this site."),
        });
        let mut roles = prop(
            "array",
            "Roles",
            "Roles assigned to the user, such as administrator, editor, author, contributor, or subscriber.",
        );
        roles["items"] = json!({"type": "string"});
        let user = json!({
            "id": prop("integer", "User ID", "Unique identifier for the user."),
            "display_name": prop("string", "Display Name", "Public-facing name selected by the user."),
            "user_nicename": prop("string", "User Nicename", "URL-friendly slug for the user. Defaults to the username."),
            "user_login": prop("string", "Username", "Login identifier for the user. Cannot be changed once set."),
            "roles": roles,
            "locale": prop("string", "Language", "Locale code for the user, such as en_US."),
            "first_name": prop("string", "First Name", "Given name."),
            "last_name": prop("string", "Last Name", "Family name."),
            "nickname": prop("string", "Nickname", "Informal name. Defaults to the username."),
            "description": prop("string", "Biographical Info", "User-authored biography. May be empty."),
            "user_url": prop("string", "Website", "Personal website URL."),
        });
        let mut environment = prop(
            "string",
            "Environment Type",
            "The site's runtime environment classification.",
        );
        environment["enum"] = json!(["production", "staging", "development", "local"]);
        let env = json!({
            "environment": environment,
            "php_version": prop("string", "PHP Version", "The PHP runtime version executing WordPress."),
            "db_server_info": prop("string", "Database Server Info", "The database server vendor and version string reported by the driver."),
            "wp_version": prop("string", "WordPress Version", "The WordPress core version running on this site."),
        });
        let keys = |properties: &Json| -> Vec<String> {
            properties
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default()
        };
        let fields = |properties: &Json| {
            let names = keys(properties);
            input_schema(&names.iter().map(String::as_str).collect::<Vec<_>>())
        };
        vec![
            Ability {
                name: "core/get-site-info",
                label: "Get Site Information",
                description: "Returns site information configured in WordPress. By default returns all fields, or optionally a filtered subset.",
                category: "site",
                input_schema: fields(&site),
                output_schema: output_schema(site),
            },
            Ability {
                name: "core/get-user-info",
                label: "Get User Information",
                description: "Returns profile details for the current authenticated user to support personalization, auditing, and access-aware behavior. By default returns all fields, or optionally a filtered subset.",
                category: "user",
                input_schema: fields(&user),
                output_schema: output_schema(user),
            },
            Ability {
                name: "core/get-environment-info",
                label: "Get Environment Info",
                description: "Returns core details about the site's runtime context for diagnostics and compatibility (environment, PHP runtime, database server info, WordPress version). By default returns all fields, or optionally a filtered subset.",
                category: "site",
                input_schema: fields(&env),
                output_schema: output_schema(env),
            },
        ]
    })
}

/// wp_register_core_ability_categories(), in registration order.
const CATEGORY_DATA: &[(&str, &str, &str)] = &[
    (
        "site",
        "Site",
        "Abilities that retrieve or modify site information and settings.",
    ),
    (
        "user",
        "User",
        "Abilities that retrieve or modify user information and settings.",
    ),
];

/// The registered `context` of each schema property: fields not listed for
/// the request context are dropped (filter_response_by_context).
const ABILITY_CONTEXTS: &[(&str, &[&str])] = &[
    ("name", &["view", "edit", "embed"]),
    ("label", &["view", "edit", "embed"]),
    ("description", &["view", "edit"]),
    ("category", &["view", "edit", "embed"]),
    ("input_schema", &["view", "edit"]),
    ("output_schema", &["view", "edit"]),
    ("meta", &["view", "edit"]),
];
const CATEGORY_CONTEXTS: &[(&str, &[&str])] = &[
    ("slug", &["view", "edit", "embed"]),
    ("label", &["view", "edit", "embed"]),
    ("description", &["view", "edit"]),
    ("meta", &["view", "edit"]),
];

/// The request's `context` (default `view`); item routes register no
/// `context` argument, so any string is read as given.
fn context(call: &Call<'_>) -> Result<Vec<u8>, crate::RestError> {
    match call
        .query
        .raw
        .get(&wprs_php::Key::from_bytes(b"context".to_vec()))
    {
        None | Some(Value::Null) => Ok(b"view".to_vec()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => unsupported("non-string context on an abilities route"),
    }
}

fn filter_context(
    data: Vec<(&'static str, Value)>,
    table: &[(&str, &[&str])],
    ctx: &[u8],
) -> Value {
    assoc(
        data.into_iter()
            .filter(|(name, _)| {
                table
                    .iter()
                    .find(|(n, _)| n == name)
                    .is_some_and(|(_, contexts)| contexts.iter().any(|c| c.as_bytes() == ctx))
            })
            .collect(),
    )
}

/// WP_Ability::get_meta() for a core ability: the readonly annotations and
/// the public flag, then show_in_rest resolved from it.
fn ability_meta() -> Value {
    assoc(vec![
        (
            "annotations",
            assoc(vec![
                ("readonly", Value::Bool(true)),
                ("destructive", Value::Bool(false)),
                ("idempotent", Value::Bool(true)),
            ]),
        ),
        ("public", Value::Bool(true)),
        ("show_in_rest", Value::Bool(true)),
    ])
}

/// The input schema as the response carries it: rest_filter_response_by_context
/// casts the empty-array `default` of an `object` schema to an object.
fn input_schema_value(ability: &Ability) -> Value {
    let mut schema = Value::from_json(ability.input_schema.clone());
    if let Value::Array(array) = &mut schema {
        array.insert(
            wprs_php::Key::from_bytes(b"default".to_vec()),
            Value::Object {
                class: "stdClass".into(),
                properties: wprs_php::PhpArray::new(),
            },
        );
    }
    schema
}

/// WP_REST_Abilities_V1_List_Controller::prepare_item_for_response().
fn prepare_ability<C: RestContext>(
    ctx: &mut C,
    ability: &Ability,
    request_context: &[u8],
) -> Result<RestResponse, crate::RestError> {
    let data = vec![
        ("name", text(ability.name.as_bytes())),
        ("label", text(ability.label.as_bytes())),
        ("description", text(ability.description.as_bytes())),
        ("category", text(ability.category.as_bytes())),
        ("input_schema", input_schema_value(ability)),
        (
            "output_schema",
            Value::from_json(ability.output_schema.clone()),
        ),
        ("meta", ability_meta()),
    ];
    let mut response = RestResponse::new(filter_context(data, ABILITY_CONTEXTS, request_context));
    let mut links = crate::Links::new();
    let item = format!("/{NAMESPACE}/abilities/{}", ability.name);
    let href = crate::url::rest_url(ctx, item.as_bytes())?;
    add_link(&mut links, "self", href, Vec::new());
    let href = crate::url::rest_url(ctx, ABILITIES.as_bytes())?;
    add_link(&mut links, "collection", href, Vec::new());
    let href = crate::url::rest_url(ctx, format!("{item}/run").as_bytes())?;
    add_link(&mut links, "wp:action-run", href, Vec::new());
    response.links = links;
    Ok(response)
}

/// WP_REST_Abilities_V1_Categories_Controller::prepare_item_for_response().
fn prepare_category<C: RestContext>(
    ctx: &mut C,
    (slug, label, description): (&str, &str, &str),
    request_context: &[u8],
) -> Result<RestResponse, crate::RestError> {
    let data = vec![
        ("slug", text(slug.as_bytes())),
        ("label", text(label.as_bytes())),
        ("description", text(description.as_bytes())),
        ("meta", list(Vec::new())),
    ];
    let mut response = RestResponse::new(filter_context(data, CATEGORY_CONTEXTS, request_context));
    let mut links = crate::Links::new();
    let href = crate::url::rest_url(ctx, format!("/{NAMESPACE}/categories/{slug}").as_bytes())?;
    add_link(&mut links, "self", href, Vec::new());
    let href = crate::url::rest_url(ctx, CATEGORIES.as_bytes())?;
    add_link(&mut links, "collection", href, Vec::new());
    let href = crate::url::rest_url(
        ctx,
        format!("/{NAMESPACE}/abilities?category={slug}").as_bytes(),
    )?;
    add_link(&mut links, "abilities", href, Vec::new());
    response.links = links;
    Ok(response)
}

fn not_found(code: &'static str, message: &'static str) -> RestErrorResponse {
    RestErrorResponse {
        code,
        message,
        status: 404,
    }
}

/// The page of `total` items the request asks for, with the collection
/// headers and prev/next links.
fn finish<C: RestContext>(
    ctx: &mut C,
    call: &Call<'_>,
    route: &str,
    total: usize,
    mut items: Vec<Value>,
) -> Outcome {
    let per_page = if call
        .query
        .raw
        .get(&wprs_php::Key::from_bytes(b"per_page".to_vec()))
        .is_some()
    {
        call.query.per_page
    } else {
        50
    };
    let page = call.query.page.max(1);
    let max_pages = (total as i64 + per_page - 1) / per_page;
    let mut response = if call.head {
        RestResponse::new(list(Vec::new()))
    } else {
        items = items.split_off(items.len().min(((page - 1) * per_page) as usize));
        items.truncate(per_page as usize);
        RestResponse::new(list(items))
    };
    response.header("X-WP-Total", total.to_string(), true);
    response.header("X-WP-TotalPages", max_pages.to_string(), true);
    crate::pagination_links(
        ctx,
        &mut response,
        call.query,
        route.as_bytes(),
        page,
        max_pages,
    )?;
    Ok(Ok(response))
}

fn get_abilities<C: RestContext>(ctx: &mut C, call: &Call<'_>) -> Outcome {
    require_unhooked(ctx, "wp_register_ability_args")?;
    require_unhooked(ctx, "rest_abilities_collection_params")?;
    if call
        .args
        .get(&wprs_php::Key::from_bytes(b"meta".to_vec()))
        .is_some_and(|m| m.to_bool())
    {
        return unsupported("the abilities meta filter");
    }
    let request_context = context(call)?;
    // `! empty()`: the strings '' and '0' do not filter.
    let non_empty = |name| {
        call.query
            .string(name)
            .filter(|s| !s.is_empty() && *s != b"0")
    };
    let category = non_empty("category");
    let namespace = non_empty("namespace").map(|ns| {
        let mut prefix = ns.to_vec();
        while prefix.last() == Some(&b'/') {
            prefix.pop();
        }
        prefix.push(b'/');
        prefix
    });
    let matched: Vec<&Ability> = registered()
        .iter()
        .filter(|a| category.is_none_or(|c| a.category.as_bytes() == c))
        .filter(|a| {
            namespace
                .as_ref()
                .is_none_or(|ns| a.name.as_bytes().starts_with(ns))
        })
        .collect();
    let total = matched.len();
    let mut items = Vec::new();
    if !call.head {
        for ability in matched {
            let response = prepare_ability(ctx, ability, &request_context)?;
            items.push(crate::for_collection(ctx, response)?);
        }
    }
    finish(ctx, call, ABILITIES, total, items)
}

fn get_ability<C: RestContext>(ctx: &mut C, call: &Call<'_>) -> Outcome {
    require_unhooked(ctx, "wp_register_ability_args")?;
    let name = call.matched.param("name").unwrap_or_default();
    let Some(ability) = registered().iter().find(|a| a.name.as_bytes() == name) else {
        return Ok(Err(not_found(
            "rest_ability_not_found",
            "Ability not found.",
        )));
    };
    let request_context = context(call)?;
    Ok(Ok(prepare_ability(ctx, ability, &request_context)?))
}

fn get_categories<C: RestContext>(ctx: &mut C, call: &Call<'_>) -> Outcome {
    require_unhooked(ctx, "wp_register_ability_category_args")?;
    let request_context = context(call)?;
    let total = CATEGORY_DATA.len();
    let mut items = Vec::new();
    if !call.head {
        for category in CATEGORY_DATA {
            let response = prepare_category(ctx, *category, &request_context)?;
            items.push(crate::for_collection(ctx, response)?);
        }
    }
    finish(ctx, call, CATEGORIES, total, items)
}

fn get_category<C: RestContext>(ctx: &mut C, call: &Call<'_>) -> Outcome {
    require_unhooked(ctx, "wp_register_ability_category_args")?;
    let slug = call.matched.param("slug").unwrap_or_default();
    let Some(category) = CATEGORY_DATA.iter().find(|c| c.0.as_bytes() == slug) else {
        return Ok(Err(not_found(
            "rest_ability_category_not_found",
            "Ability category not found.",
        )));
    };
    let request_context = context(call)?;
    Ok(Ok(prepare_category(ctx, *category, &request_context)?))
}

pub(crate) const RUN: &str = r"/wp-abilities/v1/abilities/(?P<name>[a-zA-Z0-9\-\/]+?)/run";
const RUN_METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE"];

/// Every guard WP_Ability::execute() and check_ability_permissions() run
/// callbacks through.
const RUN_HOOKS: &[&str] = &[
    "wp_register_ability_args",
    "wp_ability_invoked",
    "wp_pre_execute_ability",
    "wp_ability_normalize_input",
    "wp_ability_validate_input",
    "wp_ability_permission_result",
    "wp_before_execute_ability",
    "wp_after_execute_ability",
];

/// WP_REST_Abilities_V1_Run_Controller::check_ability_permissions(). Every
/// core ability is read-only, so only GET passes validate_request_method.
fn run_permission<C: RestContext>(ctx: &mut C, check: &Check<'_>, method: &str) -> Verdict {
    let name = check.matched.param("name").unwrap_or_default();
    let Some(ability) = registered().iter().find(|a| a.name.as_bytes() == name) else {
        return Ok(Err(not_found(
            "rest_ability_not_found",
            "Ability not found.",
        )));
    };
    if method != "GET" {
        return Ok(Err(RestErrorResponse {
            code: "rest_ability_invalid_method",
            message: "Read-only abilities require GET method.",
            status: 405,
        }));
    }
    for hook in RUN_HOOKS {
        require_unhooked(ctx, hook)?;
    }
    // The input comes from the query: any value needs schema validation.
    if check
        .args
        .get(&wprs_php::Key::from_bytes(b"input".to_vec()))
        .is_some_and(|v| !matches!(v, Value::Null))
    {
        return unsupported("input for a core ability");
    }
    // The permission_callbacks: manage_options, or is_user_logged_in.
    let allowed = if ability.category == "user" {
        wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) != 0
    } else {
        crate::can(ctx, b"manage_options", &[])?
    };
    if allowed {
        return Ok(Ok(()));
    }
    Ok(Err(RestErrorResponse {
        code: "rest_ability_cannot_execute",
        message: "Sorry, you are not allowed to execute this ability.",
        status: crate::auth_required_code(ctx),
    }))
}

/// get_bloginfo( $field ) for each field of `core/get-site-info`.
fn site_info<C: RestContext>(ctx: &mut C) -> Result<Vec<(&'static str, Value)>, crate::RestError> {
    match wprs_options::get(ctx, "WPLANG", None)? {
        Value::Bool(false) => {}
        Value::String(locale) if locale.is_empty() || locale == b"en_US" => {}
        _ => return unsupported("get-site-info for a non-English locale"),
    }
    for hook in [
        "home_url",
        "site_url",
        "locale",
        "pre_determine_locale",
        "determine_locale",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let option = |ctx: &mut C, name: &str| -> Result<Value, crate::RestError> {
        match wprs_options::get(ctx, name, None)? {
            Value::String(s) => Ok(Value::String(s)),
            Value::Bool(false) | Value::Null => Ok(text(b"")),
            _ => unsupported(format!("non-string {name} option")),
        }
    };
    let home = wprs_feeds::links::home_url(ctx, b"", Value::Null)?;
    let wpurl = option(ctx, "siteurl")?;
    let charset = match option(ctx, "blog_charset")? {
        Value::String(s) if s.is_empty() => text(b"UTF-8"),
        other => other,
    };
    Ok(vec![
        ("name", option(ctx, "blogname")?),
        ("description", option(ctx, "blogdescription")?),
        ("url", text(&home)),
        ("wpurl", wpurl),
        ("admin_email", option(ctx, "admin_email")?),
        ("charset", charset),
        ("language", text(b"en-US")),
        ("version", text(b"7.2")),
    ])
}

/// WP_REST_Abilities_V1_Run_Controller::execute_ability() with the default
/// input (every field).
fn run_ability<C: RestContext>(ctx: &mut C, call: &Call<'_>) -> Outcome {
    let name = call.matched.param("name").unwrap_or_default();
    let result = match name {
        b"core/get-site-info" => site_info(ctx)?,
        b"core/get-user-info" => crate::users::ability_user_info(ctx)?,
        _ => return unsupported("running an ability that reads the PHP runtime"),
    };
    Ok(Ok(RestResponse::new(assoc(result))))
}

/// The run route's permission_callback, for each method.
pub(crate) fn permissions<C: RestContext>() -> Vec<Permission<C>> {
    let get: PermissionCallback<C> = |ctx, c| run_permission(ctx, c, "GET");
    let post: PermissionCallback<C> = |ctx, c| run_permission(ctx, c, "POST");
    let put: PermissionCallback<C> = |ctx, c| run_permission(ctx, c, "PUT");
    let patch: PermissionCallback<C> = |ctx, c| run_permission(ctx, c, "PATCH");
    let delete: PermissionCallback<C> = |ctx, c| run_permission(ctx, c, "DELETE");
    vec![
        Permission::new(RUN, &RUN_METHODS[0..1], get),
        Permission::new(RUN, &RUN_METHODS[1..2], post),
        Permission::new(RUN, &RUN_METHODS[2..3], put),
        Permission::new(RUN, &RUN_METHODS[3..4], patch),
        Permission::new(RUN, &RUN_METHODS[4..5], delete),
    ]
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<Handler<C>> {
    vec![
        Handler::new(ABILITIES, READABLE, |ctx, call| get_abilities(ctx, call)),
        Handler::new(ABILITY, READABLE, |ctx, call| get_ability(ctx, call)),
        Handler::new(CATEGORIES, READABLE, |ctx, call| get_categories(ctx, call)),
        Handler::new(CATEGORY, READABLE, |ctx, call| get_category(ctx, call)),
        Handler::new(RUN, RUN_METHODS, |ctx, call| run_ability(ctx, call)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_names_are_unique() {
        let mut names: Vec<_> = registered().iter().map(|a| a.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), registered().len());
    }
}
