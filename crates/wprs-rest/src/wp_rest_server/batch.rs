//! WP_REST_Server::serve_batch_request_v1 (POST /batch/v1).

use crate::{
    Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc, dispatch_request,
    list, match_route,
    params::{Invalid, invalid_response, sprintf_l, string_enum_error},
    require_unhooked, response_to_data, routes, send_allow_header, text, unsupported,
};
use wprs_php::{Key, PhpArray, Value};

/// WP_REST_Server::get_max_batch_size without a rest_get_max_batch_size filter.
pub(crate) const MAX_BATCH_SIZE: usize = 25;
const METHODS: &[&str] = &["POST", "PUT", "PATCH", "DELETE"];
const VALIDATION_MODES: &[&str] = &["require-all-validate", "normal"];
const PARSE_PATH_FAILED: RestErrorResponse = RestErrorResponse {
    code: "parse_path_failed",
    message: "Could not parse the path.",
    status: 400,
};

fn invalid_type(param: &str, expected: &str) -> Invalid {
    Invalid {
        name: "requests",
        code: "rest_invalid_type",
        message: format!("{param} is not of type {expected}."),
        data: assoc(vec![("param", text(param.as_bytes()))]),
    }
}

fn is_numeric_array(array: &PhpArray) -> bool {
    array.iter().all(|(key, _)| matches!(key, Key::Int(_)))
}

fn object(value: &Value, param: &str) -> Result<PhpArray, Invalid> {
    match value {
        Value::Array(array) => Ok(array.clone()),
        Value::String(s) if s.is_empty() => Ok(PhpArray::new()),
        _ => Err(invalid_type(param, "object")),
    }
}

fn validate_headers(value: &Value, param: &str) -> Result<(), Invalid> {
    for (name, value) in object(value, param)?.iter() {
        let name = match name {
            Key::String(s) => String::from_utf8_lossy(s).into_owned(),
            Key::Int(i) => i.to_string(),
        };
        let param = format!("{param}[{name}]");
        match value {
            // The union checks string first. Other scalars are implicitly
            // split by wp_parse_list into a (possibly empty) list of strings.
            Value::String(_) | Value::Bool(_) | Value::Int(_) | Value::Float(_) => {}
            Value::Array(values) if is_numeric_array(values) => {
                for (i, (_, value)) in values.iter().enumerate() {
                    if !matches!(value, Value::String(_)) {
                        return Err(invalid_type(&format!("{param}[{i}]"), "string"));
                    }
                }
            }
            _ => return Err(invalid_type(&param, "string,array")),
        }
    }
    Ok(())
}

fn validate_item(item: &Value, index: usize) -> Result<(), Invalid> {
    let param = format!("requests[{index}]");
    let item = object(item, &param)?;
    if item.get_bytes(b"path").is_none() {
        return Err(Invalid {
            name: "requests",
            code: "rest_property_required",
            message: format!("path is a required property of {param}."),
            data: Value::Null,
        });
    }
    for (name, value) in item.iter() {
        let Key::String(name) = name else { continue };
        match name.as_slice() {
            b"path" | b"method" => {
                let Value::String(value) = value else {
                    let name = String::from_utf8_lossy(name);
                    return Err(invalid_type(&format!("{param}[{name}]"), "string"));
                };
                if name == b"method" && !METHODS.iter().any(|method| method.as_bytes() == value) {
                    return Err(Invalid {
                        name: "requests",
                        code: "rest_not_in_enum",
                        message: format!("{param}[method] is not one of {}.", sprintf_l(METHODS)),
                        data: Value::Null,
                    });
                }
            }
            b"body" => {
                object(value, &format!("{param}[body]"))?;
            }
            b"headers" => validate_headers(value, &format!("{param}[headers]"))?,
            _ => {}
        }
    }
    Ok(())
}

fn validate_requests(value: &Value) -> Result<(), Invalid> {
    let items = match value {
        Value::Array(items) if is_numeric_array(items) => items,
        // rest_sanitize_array uses wp_parse_list for scalars. A nonempty
        // list from a scalar starts with a string, which cannot be an item.
        Value::Bool(false) => return Ok(()),
        Value::String(s)
            if s.iter()
                .all(|b| b.is_ascii_whitespace() || matches!(b, b',' | 0x0b)) =>
        {
            return Ok(());
        }
        Value::String(_) | Value::Bool(true) | Value::Int(_) | Value::Float(_) => {
            return Err(invalid_type("requests[0]", "object"));
        }
        _ => return Err(invalid_type("requests", "array")),
    };
    for (index, (_, item)) in items.iter().enumerate() {
        validate_item(item, index)?;
    }
    if items.iter().count() > MAX_BATCH_SIZE {
        return Err(Invalid {
            name: "requests",
            code: "rest_too_many_items",
            message: format!("requests must contain at most {MAX_BATCH_SIZE} items."),
            data: Value::Null,
        });
    }
    Ok(())
}

pub(crate) fn validators<C: RestContext>() -> Vec<crate::handlers::Validator<C>> {
    use crate::handlers::{CREATABLE, Validator, missing_params_response};
    vec![Validator::new("/batch/v1", CREATABLE, |ctx, request| {
        require_unhooked(ctx, "rest_get_max_batch_size")?;
        if matches!(
            request.args.get_bytes(b"requests"),
            None | Some(Value::Null)
        ) {
            return Ok(Some(missing_params_response(&["requests"])));
        }
        // The registered type supplies rest_parse_request_arg as the
        // sanitizer. Errors follow the order of the supplied parameters.
        let invalid: Vec<_> = request
            .args
            .iter()
            .filter_map(|(name, value)| match name {
                Key::String(name) if name == b"requests" => validate_requests(value).err(),
                Key::String(name) if name == b"validation" => {
                    string_enum_error("validation", value, VALIDATION_MODES)
                }
                _ => None,
            })
            .collect();
        Ok((!invalid.is_empty()).then(|| invalid_response(invalid)))
    })]
}

/// The routes registered with `allow_batch => array( 'v1' => true )`:
/// WP_REST_Posts_Controller (and the blocks, navigation and menu-items
/// subclasses; attachments, templates, global styles and fonts opt out),
/// WP_REST_Terms_Controller (menus included), WP_REST_Users_Controller's
/// collection and item, and WP_REST_Widgets_Controller.
fn allows_batch(route: &str) -> bool {
    matches!(
        route,
        "/wp/v2/posts"
            | r"/wp/v2/posts/(?P<id>[\d]+)"
            | "/wp/v2/pages"
            | r"/wp/v2/pages/(?P<id>[\d]+)"
            | "/wp/v2/menu-items"
            | r"/wp/v2/menu-items/(?P<id>[\d]+)"
            | "/wp/v2/blocks"
            | r"/wp/v2/blocks/(?P<id>[\d]+)"
            | "/wp/v2/navigation"
            | r"/wp/v2/navigation/(?P<id>[\d]+)"
            | "/wp/v2/categories"
            | r"/wp/v2/categories/(?P<id>[\d]+)"
            | "/wp/v2/tags"
            | r"/wp/v2/tags/(?P<id>[\d]+)"
            | "/wp/v2/menus"
            | r"/wp/v2/menus/(?P<id>[\d]+)"
            | "/wp/v2/wp_pattern_category"
            | r"/wp/v2/wp_pattern_category/(?P<id>[\d]+)"
            | "/wp/v2/users"
            | r"/wp/v2/users/(?P<id>[\d]+)"
            | "/wp/v2/widgets"
            | r"/wp/v2/widgets/(?P<id>[\w\-]+)"
    )
}

/// One WP_REST_Request built from a batch item.
struct Single {
    route: Vec<u8>,
    method: String,
    /// The query parameters (from the path).
    query: PhpArray,
    /// get_params(): the query overridden by the body parameters.
    arguments: PhpArray,
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

/// The batch item as WP_REST_Request, after the route's own argument
/// validation of `requests` (has_valid_params on the batch request).
fn parse_item<C: RestContext>(ctx: &mut C, item: &Value) -> Result<Option<Single>, RestError> {
    let Value::Array(item) = item else {
        unreachable!("batch item passed schema validation");
    };
    let Some(Value::String(path)) = item.get_bytes(b"path") else {
        unreachable!("batch path passed schema validation");
    };
    let method = match item.get_bytes(b"method") {
        Some(Value::String(method)) => String::from_utf8_lossy(method).into_owned(),
        _ => "POST".to_string(),
    };
    // Batch headers accompany an empty raw body. The core callbacks that
    // allow batching use the explicit body params and the outer request's auth.
    let parts = match wprs_formatting::url_parse::wp_parse_url(path, -1) {
        Value::Array(parts) => parts,
        _ => return Ok(None),
    };
    let route = match parts.get_bytes(b"path") {
        Some(Value::String(route)) => route.clone(),
        _ => Vec::new(),
    };
    let mut query = PhpArray::new();
    if let Some(Value::String(q)) = parts.get(&key("query"))
        && !q.is_empty()
        && q != b"0"
    {
        require_unhooked(ctx, "wp_parse_str")?;
        query = wprs_php::functions::parse_str_arrays(q);
    }
    let mut arguments = query.clone();
    if let Some(Value::Array(body)) = item.get_bytes(b"body") {
        for (name, value) in body.iter() {
            if matches!(name, Key::String(n) if n.starts_with(b"_")) {
                return unsupported("REST server-control arguments in batch bodies");
            }
            arguments.insert(name.clone(), value.clone());
        }
    }
    Ok(Some(Single {
        route,
        method,
        query,
        arguments,
    }))
}

/// The first pass: match_request_to_handler, the allow_batch check,
/// has_valid_params and sanitize_params. Returns the error response, with
/// the matched route when the request reached one.
fn validate<C: RestContext + 'static>(
    ctx: &mut C,
    single: &Single,
) -> Result<Option<RestResponse>, RestError> {
    let Some(matched) = match_route(ctx, &single.route, &single.method)? else {
        return Ok(Some(
            RestErrorResponse {
                code: "rest_no_route",
                message: "No route was found matching the URL and request method.",
                status: 404,
            }
            .into_response(),
        ));
    };
    if !allows_batch(routes::ROUTES[matched.index].0) {
        let mut response = RestErrorResponse {
            code: "rest_batch_not_allowed",
            message: "The requested route does not support batch requests.",
            status: 400,
        }
        .into_response();
        response.matched_route = Some(matched.index);
        response.matched_state = Some(matched);
        return Ok(Some(response));
    }
    dispatch_request(
        ctx,
        &single.route,
        &single.method,
        &single.arguments,
        None,
        true,
    )
}

fn is_code(response: &RestResponse, code: &[u8]) -> bool {
    matches!(&response.data, Value::Array(data)
        if matches!(data.get(&key("code")), Some(Value::String(c)) if c == code))
}

/// envelope_response( $response, false )->get_data().
fn envelope<C: RestContext + 'static>(
    ctx: &mut C,
    arguments: &PhpArray,
    response: RestResponse,
) -> Result<Value, RestError> {
    require_unhooked(ctx, "rest_envelope_response")?;
    let status = response.status;
    let mut headers = PhpArray::new();
    for (name, value) in &response.headers {
        headers.insert(key(name), Value::String(value.as_bytes().to_vec()));
    }
    // No `_embed`: the envelope is built with $embed false.
    let mut arguments = arguments.clone();
    arguments.remove(&key("_embed"));
    let body = response_to_data(ctx, &arguments, response)?;
    Ok(assoc(vec![
        ("body", body),
        ("status", Value::Int(i64::from(status))),
        ("headers", Value::Array(headers)),
    ]))
}

pub(crate) fn serve_batch_request_v1<C: RestContext + 'static>(
    ctx: &mut C,
    args: &PhpArray,
) -> Outcome {
    let requires_all = matches!(args.get_bytes(b"validation"), Some(Value::String(v)) if v == b"require-all-validate");
    let mut requests = Vec::new();
    if let Some(Value::Array(items)) = args.get_bytes(b"requests") {
        for (_, item) in items.iter() {
            requests.push(parse_item(ctx, item)?);
        }
    }
    let mut validation = Vec::new();
    for single in &requests {
        validation.push(match single {
            Some(single) => validate(ctx, single)?,
            None => Some(PARSE_PATH_FAILED.into_response()),
        });
    }
    let mut responses = Vec::new();
    if requires_all && validation.iter().any(Option::is_some) {
        for error in validation {
            responses.push(match error {
                Some(mut error) => {
                    error.matched_route = None;
                    error.matched_state = None;
                    error.matched_query = None;
                    envelope(ctx, &PhpArray::new(), error)?
                }
                None => Value::Null,
            });
        }
        let mut response = RestResponse::new(assoc(vec![
            ("failed", Value::String(b"validation".to_vec())),
            ("responses", list(responses)),
        ]));
        response.status = 207;
        return Ok(Ok(response));
    }
    for (single, error) in requests.iter().zip(validation) {
        let Some(single) = single else {
            responses.push(envelope(
                ctx,
                &PhpArray::new(),
                PARSE_PATH_FAILED.into_response(),
            )?);
            continue;
        };
        require_unhooked(ctx, "rest_pre_dispatch")?;
        let mut result = match error {
            // The request that matched no route, or a route without batch
            // support: respond_to_request with the error.
            Some(error) if error.matched_route.is_none() => error,
            Some(error) if is_code(&error, b"rest_batch_not_allowed") => {
                for name in [
                    "rest_request_before_callbacks",
                    "rest_request_after_callbacks",
                ] {
                    require_unhooked(ctx, name)?;
                }
                error
            }
            // A validation error: dispatching again returns it.
            _ => dispatch_request(
                ctx,
                &single.route,
                &single.method,
                &single.arguments,
                None,
                false,
            )?
            .ok_or_else(|| RestError::Unsupported("batch dispatch without a response".into()))?,
        };
        // rest_post_dispatch: rest_send_allow_header, rest_filter_response_fields.
        require_unhooked(ctx, "rest_post_dispatch")?;
        send_allow_header(
            ctx,
            &single.route,
            &single.method,
            &single.query,
            Some(&single.arguments),
            &mut result,
        )?;
        responses.push(envelope(ctx, &single.arguments, result)?);
    }
    let mut response = RestResponse::new(assoc(vec![("responses", list(responses))]));
    response.status = 207;
    Ok(Ok(response))
}

/// WP_REST_Server's batch route (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{CREATABLE, Handler};
    vec![Handler::new("/batch/v1", CREATABLE, |ctx, c| {
        serve_batch_request_v1(ctx, c.args)
    })]
}

/// The batch route registers no permission_callback.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{CREATABLE, Permission};
    vec![Permission::new("/batch/v1", CREATABLE, |_, _| Ok(Ok(())))]
}
