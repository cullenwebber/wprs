//! `WP_REST_Entity_Fields_Controller` (`/wp/v2/entity-fields`, `@since 7.2.0`):
//! retrieves DataViews entity field definitions and script modules registered
//! for an entity kind and name.
use crate::{
    Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc, can, list, text,
    unsupported,
};
use wprs_php::{Key, Value};

pub(crate) const ROUTE: &str = "/wp/v2/entity-fields";

const REST_POST_TYPES: &[&str] = &[
    "post",
    "page",
    "attachment",
    "nav_menu_item",
    "wp_block",
    "wp_template",
    "wp_template_part",
    "wp_global_styles",
    "wp_navigation",
    "wp_font_family",
    "wp_font_face",
];

const REST_TAXONOMIES: &[&str] = &["category", "post_tag", "nav_menu", "wp_pattern_category"];

fn param<'a>(q: &'a crate::params::Query, name: &str) -> Result<&'a [u8], RestError> {
    match q.raw.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => Ok(s),
        _ => unsupported(format!("entity-fields requests without a string {name}")),
    }
}

/// `WP_REST_Entity_Fields_Controller::get_required_capability( $kind, $name )`.
pub(crate) fn required_capability(kind: &[u8], name: &[u8]) -> Result<Option<String>, RestError> {
    match kind {
        b"postType" => {
            let name_str = String::from_utf8_lossy(name);
            if !REST_POST_TYPES.contains(&name_str.as_ref()) {
                return Ok(None);
            }
            let Some(args) = crate::type_objects::post_type_args(&name_str) else {
                return Ok(None);
            };
            Ok(Some(crate::type_objects::edit_posts_cap(args)))
        }
        b"taxonomy" => {
            let name_str = String::from_utf8_lossy(name);
            if !REST_TAXONOMIES.contains(&name_str.as_ref()) {
                return Ok(None);
            }
            Ok(wprs_auth::capabilities::TAXONOMIES
                .iter()
                .find(|(t, _)| *t == name_str.as_ref())
                .map(|(_, caps)| caps[0].to_string()))
        }
        b"root" => Ok(Some("manage_options".to_string())),
        _ => Ok(Some("edit_posts".to_string())),
    }
}

/// `WP_REST_Entity_Fields_Controller::get_items_permissions_check()`.
pub(crate) fn permission<C: RestContext>(
    ctx: &mut C,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let optional = |name: &str| -> Result<Option<&[u8]>, RestError> {
        match q.raw.get(&Key::from_bytes(name.as_bytes().to_vec())) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.as_slice())),
            Some(_) => unsupported(format!("entity-fields requests with a non-string {name}")),
        }
    };
    let kind = optional("kind")?.unwrap_or_default();
    let name = match optional("name")? {
        Some(name) => name,
        None if matches!(kind, b"postType" | b"taxonomy") => {
            return Ok(Err(RestErrorResponse {
                code: "rest_entity_fields_invalid_entity",
                message: "Invalid entity kind or name.",
                status: 404,
            }));
        }
        None => b"",
    };
    let Some(capability) = required_capability(kind, name)? else {
        return Ok(Err(RestErrorResponse {
            code: "rest_entity_fields_invalid_entity",
            message: "Invalid entity kind or name.",
            status: 404,
        }));
    };
    if !can(ctx, capability.as_bytes(), &[])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_read",
            message: "Sorry, you are not allowed to read the fields of this entity.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

/// `WP_REST_Entity_Fields_Controller::get_items()`.
pub(crate) fn get_items<C: RestContext>(_ctx: &mut C, q: &crate::params::Query) -> Outcome {
    let kind = param(q, "kind")?.to_vec();
    let name = param(q, "name")?.to_vec();
    let response = assoc(vec![
        ("kind", text(&kind)),
        ("name", text(&name)),
        ("fields", list(Vec::new())),
        ("script_modules", list(Vec::new())),
    ]);
    Ok(Ok(RestResponse::new(response)))
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{Handler, READABLE};
    vec![Handler::new(ROUTE, READABLE, |ctx, c| {
        get_items(ctx, c.query)
    })]
}

/// The argument check of each endpoint: `kind` and `name` are required.
pub(crate) fn validators<C: RestContext>() -> Vec<crate::handlers::Validator<C>> {
    use crate::handlers::{READABLE, Validator, missing_params_response};
    vec![Validator::new(ROUTE, READABLE, |_, v| {
        let missing: Vec<&str> = ["kind", "name"]
            .into_iter()
            .filter(|name| {
                v.args
                    .get(&Key::from_bytes(name.as_bytes().to_vec()))
                    .is_none()
            })
            .collect();
        Ok((!missing.is_empty()).then(|| missing_params_response(&missing)))
    })]
}

/// The `permission_callback` of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{Permission, READABLE};
    vec![Permission::new(ROUTE, READABLE, |ctx, c| {
        permission(ctx, c.query)
    })]
}

#[cfg(test)]
mod tests {
    use super::required_capability;

    #[test]
    fn resolves_required_capabilities_matching_wp72() {
        assert_eq!(
            required_capability(b"postType", b"post")
                .unwrap()
                .as_deref(),
            Some("edit_posts")
        );
        assert_eq!(
            required_capability(b"postType", b"page")
                .unwrap()
                .as_deref(),
            Some("edit_pages")
        );
        assert_eq!(required_capability(b"postType", b"revision").unwrap(), None);
        assert_eq!(
            required_capability(b"postType", b"nonexistent").unwrap(),
            None
        );
        assert_eq!(
            required_capability(b"taxonomy", b"category")
                .unwrap()
                .as_deref(),
            Some("manage_categories")
        );
        assert_eq!(required_capability(b"taxonomy", b"unknown").unwrap(), None);
        assert_eq!(
            required_capability(b"root", b"site").unwrap().as_deref(),
            Some("manage_options")
        );
        assert_eq!(
            required_capability(b"customKind", b"thing")
                .unwrap()
                .as_deref(),
            Some("edit_posts")
        );
    }
}
