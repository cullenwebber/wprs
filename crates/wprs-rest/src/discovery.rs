//! WP_REST_Post_Types_Controller, WP_REST_Taxonomies_Controller and
//! WP_REST_Post_Statuses_Controller reads.
//!
//! The REST-visible registration facts below are those of the core
//! registrations in post.php (create_initial_post_types), taxonomy.php
//! (create_initial_taxonomies) and post.php (register_post_status calls).
use crate::url::{add_query_arg, rest_url};
use crate::{
    Links, Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, add_link,
    assoc, embed_view, for_collection, list, require_unhooked, text,
};
use wprs_php::{Key, PhpArray, Value};

/// A show_in_rest post type's view-context fields.
struct RestType {
    name: &'static str,
    label: &'static str,
    description: &'static str,
    hierarchical: bool,
    icon: Option<&'static str>,
    /// REST-visible object taxonomies.
    taxonomies: &'static [&'static str],
    rest_base: &'static str,
    /// rest_get_route_for_post_type_items.
    items_route: &'static str,
}
const TYPES: &[RestType] = &[
    RestType {
        name: "post",
        label: "Posts",
        description: "",
        hierarchical: false,
        icon: Some("dashicons-admin-post"),
        taxonomies: &["category", "post_tag"],
        rest_base: "posts",
        items_route: "/wp/v2/posts",
    },
    RestType {
        name: "page",
        label: "Pages",
        description: "",
        hierarchical: true,
        icon: Some("dashicons-admin-page"),
        taxonomies: &[],
        rest_base: "pages",
        items_route: "/wp/v2/pages",
    },
    RestType {
        name: "attachment",
        label: "Media",
        description: "",
        hierarchical: false,
        icon: Some("dashicons-admin-media"),
        taxonomies: &[],
        rest_base: "media",
        items_route: "/wp/v2/media",
    },
    RestType {
        name: "nav_menu_item",
        label: "Navigation Menu Items",
        description: "",
        hierarchical: false,
        icon: None,
        taxonomies: &["nav_menu"],
        rest_base: "menu-items",
        items_route: "/wp/v2/menu-items",
    },
    RestType {
        name: "wp_block",
        label: "Patterns",
        description: "",
        hierarchical: false,
        icon: None,
        taxonomies: &["wp_pattern_category"],
        rest_base: "blocks",
        items_route: "/wp/v2/blocks",
    },
    RestType {
        name: "wp_template",
        label: "Templates",
        description: "Templates to include in your theme.",
        hierarchical: false,
        icon: None,
        taxonomies: &[],
        rest_base: "templates",
        items_route: "/wp/v2/templates",
    },
    RestType {
        name: "wp_template_part",
        label: "Template Parts",
        description: "Template parts to include in your templates.",
        hierarchical: false,
        icon: None,
        taxonomies: &[],
        rest_base: "template-parts",
        items_route: "/wp/v2/template-parts",
    },
    RestType {
        name: "wp_global_styles",
        label: "Global Styles",
        description: "Global styles to include in themes.",
        hierarchical: false,
        icon: None,
        taxonomies: &[],
        rest_base: "global-styles",
        items_route: "/wp/v2/global-styles",
    },
    RestType {
        name: "wp_navigation",
        label: "Navigation Menus",
        description: "Navigation menus that can be inserted into your site.",
        hierarchical: false,
        icon: None,
        taxonomies: &[],
        rest_base: "navigation",
        items_route: "/wp/v2/navigation",
    },
    RestType {
        name: "wp_font_family",
        label: "Font Families",
        description: "",
        hierarchical: false,
        icon: None,
        taxonomies: &[],
        rest_base: "font-families",
        items_route: "/wp/v2/font-families",
    },
    RestType {
        name: "wp_font_face",
        label: "Font Faces",
        description: "",
        hierarchical: false,
        icon: None,
        taxonomies: &[],
        rest_base: "font-families/(?P<font_family_id>[\\d]+)/font-faces",
        items_route: "/wp/v2/font-families/(?P<font_family_id>[\\d]+)/font-faces",
    },
];

/// A show_in_rest taxonomy's view-context fields, in registration order.
struct RestTaxonomy {
    name: &'static str,
    label: &'static str,
    types: &'static [&'static str],
    hierarchical: bool,
    rest_base: &'static str,
}
const TAXONOMIES: &[RestTaxonomy] = &[
    RestTaxonomy {
        name: "category",
        label: "Categories",
        types: &["post"],
        hierarchical: true,
        rest_base: "categories",
    },
    RestTaxonomy {
        name: "post_tag",
        label: "Tags",
        types: &["post"],
        hierarchical: false,
        rest_base: "tags",
    },
    RestTaxonomy {
        name: "nav_menu",
        label: "Navigation Menus",
        types: &["nav_menu_item"],
        hierarchical: false,
        rest_base: "menus",
    },
    RestTaxonomy {
        name: "wp_pattern_category",
        label: "Pattern Categories",
        types: &["wp_block"],
        hierarchical: false,
        rest_base: "wp_pattern_category",
    },
];

fn bad_param(matched: &Matched, name: &str) -> Vec<u8> {
    matched.param(name).unwrap_or_default().to_vec()
}

fn finish<C: RestContext>(
    ctx: &mut C,
    data: Value,
    links: Links,
    embed: bool,
    keep: &[(&str, &[&str])],
) -> Result<RestResponse, RestError> {
    let data = if embed { embed_view(data, keep) } else { data };
    let mut response = RestResponse::new(data);
    response.links = links;
    let _ = ctx;
    Ok(response)
}

const TYPE_EMBED: &[(&str, &[&str])] = &[
    ("name", &[]),
    ("slug", &[]),
    ("icon", &[]),
    ("rest_base", &[]),
    ("rest_namespace", &[]),
    ("template", &[]),
    ("template_lock", &[]),
];

fn prepare_type<C: RestContext>(
    ctx: &mut C,
    ty: &RestType,
    embed: bool,
    edit: bool,
) -> Result<RestResponse, RestError> {
    require_unhooked(ctx, "rest_prepare_post_type")?;
    let extra = if edit {
        let args = crate::type_objects::post_type_args(ty.name)
            .ok_or_else(|| RestError::Unsupported(format!("edit context for {}", ty.name)))?;
        Some(crate::type_objects::post_type_edit(ctx, args)?)
    } else {
        None
    };
    let mut fields = Vec::new();
    if let Some(e) = &extra {
        fields.push(("capabilities", e.capabilities.clone()));
    }
    let desc = if ty.description.is_empty() {
        String::new()
    } else {
        wprs_feeds::i18n::translate(ctx, ty.description)?
    };
    let label = match ty.name {
        "nav_menu_item" | "wp_font_family" | "wp_font_face" => {
            wprs_feeds::i18n::translate(ctx, ty.label)?
        }
        _ => wprs_feeds::i18n::translate_context(ctx, ty.label, "post type general name")?,
    };
    fields.extend([
        ("description", text(desc.as_bytes())),
        ("hierarchical", Value::Bool(ty.hierarchical)),
        ("has_archive", Value::Bool(false)),
    ]);
    if let Some(e) = &extra {
        fields.extend([
            ("visibility", e.visibility.clone()),
            ("viewable", Value::Bool(e.viewable)),
            ("labels", e.labels.clone()),
        ]);
    }
    fields.extend([
        ("name", text(label.as_bytes())),
        ("slug", text(ty.name.as_bytes())),
        ("icon", ty.icon.map_or(Value::Null, |i| text(i.as_bytes()))),
    ]);
    if let Some(e) = &extra {
        fields.push(("supports", e.supports.clone()));
    }
    fields.extend([
        (
            "taxonomies",
            list(ty.taxonomies.iter().map(|t| text(t.as_bytes())).collect()),
        ),
        ("rest_base", text(ty.rest_base.as_bytes())),
        ("rest_namespace", text(b"wp/v2")),
        ("template", list(Vec::new())),
        ("template_lock", Value::Bool(false)),
    ]);
    let mut data = assoc(fields);
    let extra_type_fields = ctx.plugin_rest_type_fields(ty.name, edit)?;
    if !extra_type_fields.is_empty()
        && let Value::Array(ref mut map) = data
    {
        for (name, value) in extra_type_fields {
            map.insert(Key::from_bytes(name.into_bytes()), value);
        }
    }
    let mut links = Links::new();
    let href = rest_url(ctx, b"wp/v2/types")?;
    add_link(&mut links, "collection", href, Vec::new());
    let href = rest_url(ctx, ty.items_route.as_bytes())?;
    add_link(&mut links, "https://api.w.org/items", href, Vec::new());
    finish(ctx, data, links, embed, TYPE_EMBED)
}

/// Whether the current user can `cap->edit_posts` of a type.
fn can_edit_type<C: RestContext>(ctx: &mut C, ty: &RestType) -> Result<bool, RestError> {
    let args = crate::type_objects::post_type_args(ty.name)
        .ok_or_else(|| RestError::Unsupported(format!("capabilities of {}", ty.name)))?;
    let cap = crate::type_objects::edit_posts_cap(args);
    crate::can(ctx, cap.as_bytes(), &[])
}

/// WP_REST_Post_Types_Controller::get_items_permissions_check.
pub(crate) fn types_permission<C: RestContext>(
    ctx: &mut C,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if q.edit {
        for ty in TYPES {
            if can_edit_type(ctx, ty)? {
                return Ok(Ok(()));
            }
        }
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_view",
            message: "Sorry, you are not allowed to edit posts in this post type.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

fn keyed(items: Vec<(&'static str, Value)>) -> Value {
    let mut array = PhpArray::new();
    for (name, value) in items {
        array.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
    }
    Value::Array(array)
}

pub(crate) fn get_types<C: RestContext>(ctx: &mut C, q: &crate::params::Query) -> Outcome {
    let mut items = Vec::new();
    for ty in TYPES {
        if q.edit && !can_edit_type(ctx, ty)? {
            continue;
        }
        let response = prepare_type(ctx, ty, q.embed, q.edit)?;
        items.push((ty.name, for_collection(ctx, response)?));
    }
    Ok(Ok(RestResponse::new(keyed(items))))
}

pub(crate) fn get_type<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let name = bad_param(matched, "type");
    if let Some(ty) = TYPES.iter().find(|t| t.name.as_bytes() == name.as_slice()) {
        if q.edit && !can_edit_type(ctx, ty)? {
            return Ok(Err(RestErrorResponse {
                code: "rest_forbidden_context",
                message: "Sorry, you are not allowed to edit posts in this post type.",
                status: crate::auth_required_code(ctx),
            }));
        }
        return Ok(Ok(prepare_type(ctx, ty, q.embed, q.edit)?));
    }
    if wprs_model::registry::post_type(&name).is_some() {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_read_type",
            message: "Cannot view post type.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Err(RestErrorResponse {
        code: "rest_type_invalid",
        message: "Invalid post type.",
        status: 404,
    }))
}

const TAXONOMY_EMBED: &[(&str, &[&str])] = &[
    ("name", &[]),
    ("slug", &[]),
    ("rest_base", &[]),
    ("rest_namespace", &[]),
];

fn prepare_taxonomy<C: RestContext>(
    ctx: &mut C,
    tax: &RestTaxonomy,
    q: &crate::params::Query,
) -> Result<RestResponse, RestError> {
    let (embed, edit) = (q.embed, q.edit);
    // The taxonomies controller tests in_array( $field, $fields, true ).
    let requested = crate::params::requested_fields(&q.raw)?;
    let wanted = |name: &str| {
        requested
            .as_ref()
            .is_none_or(|f| f.iter().any(|f| f == name.as_bytes()))
    };
    require_unhooked(ctx, "rest_prepare_taxonomy")?;
    let extra = if edit {
        let args = crate::type_objects::taxonomy_args(tax.name)
            .ok_or_else(|| RestError::Unsupported(format!("edit context for {}", tax.name)))?;
        Some(crate::type_objects::taxonomy_edit(ctx, args)?)
    } else {
        None
    };
    let tax_label = if tax.name == "nav_menu" {
        wprs_feeds::i18n::translate(ctx, tax.label)?
    } else {
        wprs_feeds::i18n::translate_context(ctx, tax.label, "taxonomy general name")?
    };
    let mut fields = vec![
        ("name", text(tax_label.as_bytes())),
        ("slug", text(tax.name.as_bytes())),
    ];
    if let Some(e) = &extra {
        fields.push(("capabilities", e.capabilities.clone()));
    }
    fields.push(("description", text(b"")));
    if let Some(e) = &extra {
        fields.push(("labels", e.labels.clone()));
    }
    fields.push((
        "types",
        list(tax.types.iter().map(|t| text(t.as_bytes())).collect()),
    ));
    if let Some(e) = &extra {
        fields.push(("show_cloud", Value::Bool(e.show_cloud)));
    }
    fields.extend([
        ("hierarchical", Value::Bool(tax.hierarchical)),
        ("rest_base", text(tax.rest_base.as_bytes())),
        ("rest_namespace", text(b"wp/v2")),
    ]);
    if let Some(e) = &extra {
        fields.push(("visibility", e.visibility.clone()));
    }
    fields.retain(|(name, _)| wanted(name));
    let data = assoc(fields);
    let mut links = Links::new();
    let href = rest_url(ctx, b"wp/v2/taxonomies")?;
    add_link(&mut links, "collection", href, Vec::new());
    let href = rest_url(ctx, format!("/wp/v2/{}", tax.rest_base).as_bytes())?;
    add_link(&mut links, "https://api.w.org/items", href, Vec::new());
    finish(ctx, data, links, embed, TAXONOMY_EMBED)
}

/// current_user_can( $taxonomy->cap->assign_terms ).
fn can_assign<C: RestContext>(ctx: &mut C, tax: &RestTaxonomy) -> Result<bool, RestError> {
    let args = crate::type_objects::taxonomy_args(tax.name)
        .ok_or_else(|| RestError::Unsupported(format!("capabilities of {}", tax.name)))?;
    crate::can(
        ctx,
        crate::type_objects::assign_terms_cap(args).as_bytes(),
        &[],
    )
}

/// WP_REST_Taxonomies_Controller::get_items_permissions_check without `type`:
/// any registered show_in_rest taxonomy whose terms the user can assign.
/// get_object_taxonomies( $request['type'] ) when a non-empty `type` is
/// given: the taxonomy is registered for that object type.
fn for_type(q: &crate::params::Query, taxonomy: &str) -> bool {
    match q.string("type") {
        Some(object_type) if !object_type.is_empty() && object_type != b"0" => {
            wprs_model::registry::taxonomy(taxonomy.as_bytes())
                .is_some_and(|t| t.object_type.iter().any(|o| o.as_bytes() == object_type))
        }
        _ => true,
    }
}

pub(crate) fn taxonomies_permission<C: RestContext>(
    ctx: &mut C,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if q.edit {
        for tax in TAXONOMIES {
            if !for_type(q, tax.name) {
                continue;
            }
            if can_assign(ctx, tax)? {
                return Ok(Ok(()));
            }
        }
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_view",
            message: "Sorry, you are not allowed to manage terms in this taxonomy.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

pub(crate) fn get_taxonomies<C: RestContext>(ctx: &mut C, q: &crate::params::Query) -> Outcome {
    let mut items = Vec::new();
    for tax in TAXONOMIES {
        if !for_type(q, tax.name) {
            continue;
        }
        if q.edit && !can_assign(ctx, tax)? {
            continue;
        }
        let response = prepare_taxonomy(ctx, tax, q)?;
        items.push((tax.name, for_collection(ctx, response)?));
    }
    if items.is_empty() {
        // "Response should still be returned as a JSON object when it is empty."
        return Ok(Ok(RestResponse::new(Value::Object {
            class: "stdClass".into(),
            properties: PhpArray::new(),
        })));
    }
    Ok(Ok(RestResponse::new(keyed(items))))
}

/// get_item_permissions_check: registered but not in REST is forbidden; the
/// edit context needs `cap->assign_terms`.
pub(crate) fn taxonomy_permission<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let name = bad_param(matched, "taxonomy");
    let tax = TAXONOMIES
        .iter()
        .find(|t| t.name.as_bytes() == name.as_slice());
    if tax.is_none() && wprs_model::registry::taxonomy(&name).is_some() {
        let mut error = crate::forbidden();
        error.status = crate::auth_required_code(ctx);
        return Ok(Err(error));
    }
    if let Some(tax) = tax
        && q.edit
        && !can_assign(ctx, tax)?
    {
        return Ok(Err(RestErrorResponse {
            code: "rest_forbidden_context",
            message: "Sorry, you are not allowed to manage terms in this taxonomy.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

pub(crate) fn get_taxonomy<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let name = bad_param(matched, "taxonomy");
    match TAXONOMIES
        .iter()
        .find(|t| t.name.as_bytes() == name.as_slice())
    {
        Some(tax) => Ok(Ok(prepare_taxonomy(ctx, tax, q)?)),
        None => Ok(Err(RestErrorResponse {
            code: "rest_taxonomy_invalid",
            message: "Invalid taxonomy.",
            status: 404,
        })),
    }
}

const STATUS_EMBED: &[(&str, &[&str])] = &[("name", &[]), ("slug", &[])];

/// The label of a registered status (register_post_status calls in post.php).
fn status_label(name: &[u8]) -> Option<&'static str> {
    Some(match name {
        b"publish" => "Published",
        b"future" => "Scheduled",
        b"draft" => "Draft",
        b"pending" => "Pending",
        b"private" => "Private",
        b"trash" => "Trash",
        b"auto-draft" => "auto-draft",
        b"inherit" => "inherit",
        b"request-pending" => "Pending",
        b"request-confirmed" => "Confirmed",
        b"request-failed" => "Failed",
        b"request-completed" => "Completed",
        _ => return None,
    })
}

/// Whether `register_post_status` sets `date_floating = true` for `name`.
fn status_date_floating(name: &str) -> bool {
    matches!(name, "draft" | "pending" | "auto-draft")
}

/// `$request['status']`: query parameter overrides the URL regex parameter.
fn requested_status(matched: &Matched, q: &crate::params::Query) -> Vec<u8> {
    q.string("status")
        .map_or_else(|| bad_param(matched, "status"), <[u8]>::to_vec)
}

/// WP_REST_Post_Statuses_Controller::check_read_permission.
fn can_read_status<C: RestContext>(
    ctx: &mut C,
    status: &wprs_model::registry::PostStatus,
) -> Result<bool, RestError> {
    if status.public {
        return Ok(true);
    }
    if !status.internal || status.name == "trash" {
        for ty in TYPES {
            if can_edit_type(ctx, ty)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// WP_REST_Post_Statuses_Controller::get_items_permissions_check.
pub(crate) fn statuses_permission<C: RestContext>(
    ctx: &mut C,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if q.edit {
        for ty in TYPES {
            if can_edit_type(ctx, ty)? {
                return Ok(Ok(()));
            }
        }
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_view",
            message: "Sorry, you are not allowed to manage post statuses.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

fn prepare_status<C: RestContext>(
    ctx: &mut C,
    status: &wprs_model::registry::PostStatus,
    q: &crate::params::Query,
) -> Result<RestResponse, RestError> {
    let (embed, edit) = (q.embed, q.edit);
    let requested = crate::params::requested_fields(&q.raw)?;
    let wanted = |name: &str| {
        requested
            .as_ref()
            .is_none_or(|f| f.iter().any(|f| f == name.as_bytes()))
    };
    require_unhooked(ctx, "rest_prepare_status")?;
    let raw_label = status_label(status.name.as_bytes()).expect("core post status label");
    let label = match status.name {
        "publish" | "future" | "draft" | "pending" | "private" | "trash" => {
            wprs_feeds::i18n::translate_context(ctx, raw_label, "post status")?
        }
        "request-pending" | "request-confirmed" | "request-failed" | "request-completed" => {
            wprs_feeds::i18n::translate_context(ctx, raw_label, "request status")?
        }
        _ => raw_label.to_owned(),
    };
    let mut fields = vec![("name", text(label.as_bytes()))];
    if edit {
        fields.push(("private", Value::Bool(status.private)));
        fields.push(("protected", Value::Bool(status.protected)));
    }
    fields.push(("public", Value::Bool(status.public)));
    fields.push(("queryable", Value::Bool(status.public)));
    if edit {
        fields.push(("show_in_list", Value::Bool(status.show_in_admin_all_list)));
    }
    fields.push(("slug", text(status.name.as_bytes())));
    fields.push((
        "date_floating",
        Value::Bool(status_date_floating(status.name)),
    ));
    fields.retain(|(name, _)| wanted(name));
    let data = assoc(fields);
    let mut links = Links::new();
    let rest_url = rest_url(ctx, b"/wp/v2/posts")?;
    let href = if status.name == "publish" {
        rest_url
    } else {
        add_query_arg(
            ctx,
            &[(b"status".to_vec(), text(status.name.as_bytes()))],
            &rest_url,
        )?
    };
    add_link(&mut links, "archives", href, Vec::new());
    finish(ctx, data, links, embed, STATUS_EMBED)
}

/// WP_REST_Post_Statuses_Controller::get_items.
pub(crate) fn get_statuses<C: RestContext>(ctx: &mut C, q: &crate::params::Query) -> Outcome {
    let mut items = Vec::new();
    for status in wprs_model::registry::POST_STATUSES
        .iter()
        .filter(|s| !s.internal || s.name == "trash")
    {
        if !can_read_status(ctx, status)? {
            continue;
        }
        let response = prepare_status(ctx, status, q)?;
        items.push((status.name, for_collection(ctx, response)?));
    }
    Ok(Ok(RestResponse::new(keyed(items))))
}

pub(crate) fn status_permission<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let name = requested_status(matched, q);
    let Some(status) = wprs_model::registry::post_status(&name) else {
        return Ok(Err(RestErrorResponse {
            code: "rest_status_invalid",
            message: "Invalid status.",
            status: 404,
        }));
    };
    if !can_read_status(ctx, status)? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_read_status",
            message: "Cannot view status.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

pub(crate) fn get_status<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let name = requested_status(matched, q);
    let Some(status) = wprs_model::registry::post_status(&name) else {
        return Ok(Err(RestErrorResponse {
            code: "rest_status_invalid",
            message: "Invalid status.",
            status: 404,
        }));
    };
    Ok(Ok(prepare_status(ctx, status, q)?))
}

/// get_post_types( array( 'show_in_rest' => true ) ) names, in registration order.
pub(crate) fn show_in_rest_types() -> impl Iterator<Item = &'static str> {
    TYPES.iter().map(|ty| ty.name)
}

/// Whether the user can edit posts of any post type exposed through REST.
pub(crate) fn can_edit_rest_posts<C: RestContext>(ctx: &mut C) -> Result<bool, RestError> {
    if crate::can(ctx, b"edit_posts", &[])? {
        return Ok(true);
    }
    for post_type in show_in_rest_types() {
        let cap = wprs_auth::capabilities::post_type(post_type.as_bytes())
            .and_then(|caps| caps.get("edit_posts"))
            .expect("core REST post type edit capability");
        if crate::can(ctx, cap.as_bytes(), &[])? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// rest_get_route_for_post_type_items; core post types missing from
/// `TYPES` are registered without show_in_rest (or not registered).
pub(crate) fn route_for_post_type_items<C: RestContext>(
    ctx: &mut C,
    post_type: &[u8],
) -> Result<Vec<u8>, RestError> {
    let Some(ty) = TYPES.iter().find(|ty| ty.name.as_bytes() == post_type) else {
        return Ok(Vec::new());
    };
    crate::require_unhooked(ctx, "rest_route_for_post_type_items")?;
    Ok(ty.items_route.as_bytes().to_vec())
}

/// rest_get_route_for_post: '' for a missing post or a type without a route.
pub(crate) fn route_for_post<C: RestContext>(ctx: &mut C, id: i64) -> Result<Vec<u8>, RestError> {
    let Some(post) = crate::posts::get_post(ctx, id)? else {
        return Ok(Vec::new());
    };
    let post_type = wprs_feeds::content::field(&post, "post_type");
    let base = route_for_post_type_items(ctx, &post_type)?;
    if base.is_empty() {
        return Ok(base);
    }
    crate::require_unhooked(ctx, "rest_route_for_post")?;
    let id = wprs_query::wp_query::post_id(&post);
    Ok(format!("{}/{id}", String::from_utf8_lossy(&base)).into_bytes())
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{Handler, READABLE};
    vec![
        Handler::new("/wp/v2/types", READABLE, |ctx, c| {
            crate::discovery::get_types(ctx, c.query)
        }),
        Handler::new(r"/wp/v2/types/(?P<type>[\w-]+)", READABLE, |ctx, c| {
            crate::discovery::get_type(ctx, c.matched, c.query)
        }),
        Handler::new("/wp/v2/taxonomies", READABLE, |ctx, c| {
            crate::discovery::get_taxonomies(ctx, c.query)
        }),
        Handler::new(
            r"/wp/v2/taxonomies/(?P<taxonomy>[\w-]+)",
            READABLE,
            |ctx, c| crate::discovery::get_taxonomy(ctx, c.matched, c.query),
        ),
        Handler::new("/wp/v2/statuses", READABLE, |ctx, c| {
            crate::discovery::get_statuses(ctx, c.query)
        }),
        Handler::new(r"/wp/v2/statuses/(?P<status>[\w-]+)", READABLE, |ctx, c| {
            crate::discovery::get_status(ctx, c.matched, c.query)
        }),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{Permission, READABLE};
    vec![
        Permission::new("/wp/v2/types", READABLE, |ctx, c| {
            types_permission(ctx, c.query)
        }),
        Permission::new(r"/wp/v2/types/(?P<type>[\w-]+)", READABLE, |_, _| {
            Ok(Ok(()))
        }),
        Permission::new("/wp/v2/taxonomies", READABLE, |ctx, c| {
            taxonomies_permission(ctx, c.query)
        }),
        Permission::new(
            r"/wp/v2/taxonomies/(?P<taxonomy>[\w-]+)",
            READABLE,
            |ctx, c| taxonomy_permission(ctx, c.matched, c.query),
        ),
        Permission::new("/wp/v2/statuses", READABLE, |ctx, c| {
            statuses_permission(ctx, c.query)
        }),
        Permission::new(r"/wp/v2/statuses/(?P<status>[\w-]+)", READABLE, |ctx, c| {
            status_permission(ctx, c.matched, c.query)
        }),
    ]
}
