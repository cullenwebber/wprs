//! WP_REST_Block_Renderer_Controller.
use crate::handlers::{Call, Check, Handler, Permission, Verdict};
use crate::params::{self, Arg, Invalid, Query};
use crate::{
    Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc, text,
};
use wprs_blocks::{Block, render::render_block};
use wprs_php::{Key, PhpArray, Value};

pub(crate) const ROUTE: &str = r"/wp/v2/block-renderer/(?P<name>[a-z0-9-]+/[a-z0-9-]+)";
const METHODS: &[&str] = &["GET", "POST"];
pub(crate) const ARGS: &[(&str, Arg)] = &[("name", Arg::Text), ("post_id", Arg::PostId)];

pub(crate) fn handlers<C: RestContext>() -> Vec<Handler<C>> {
    vec![Handler::new(ROUTE, METHODS, get_item)]
}

pub(crate) fn permissions<C: RestContext>() -> Vec<Permission<C>> {
    vec![Permission::new(ROUTE, METHODS, check_read)]
}

pub(crate) fn name<'a>(matched: &'a Matched, args: &'a PhpArray) -> &'a [u8] {
    match args.get_bytes(b"name") {
        Some(Value::String(name)) => name,
        Some(Value::Null) | None => matched.param("name").unwrap_or_default(),
        Some(_) => b"",
    }
}

// The controller registers explicit validation callbacks for these arguments.
// WP_REST_Request runs them before the default sanitizers for name and post_id.
pub(crate) fn validate_args(matched: &Matched, args: &PhpArray) -> Option<RestResponse> {
    let default_context = text(b"view");
    let context = match args.get_bytes(b"context") {
        Some(Value::Null) | None => &default_context,
        Some(value) => value,
    };
    let mut errors: Vec<_> = params::context_error(context, &["edit"])
        .into_iter()
        .collect();
    if let Some(value) = args.get_bytes(b"attributes")
        && let Err(error) = attributes(name(matched, args), value)
    {
        errors.push(error);
    }
    (!errors.is_empty()).then(|| params::invalid_response(errors))
}

fn post_id(query: &Query) -> i64 {
    query
        .post
        .as_deref()
        .and_then(|ids| ids.first())
        .copied()
        .unwrap_or_else(|| query.raw.get_bytes(b"post_id").map_or(0, Value::to_int))
}

fn check_read<C: RestContext>(ctx: &mut C, check: &Check<'_>) -> Verdict {
    let id = post_id(check.query);
    let (allowed, message) = if id > 0 {
        (
            crate::posts::get_post(ctx, id)?.is_some()
                && crate::can(ctx, b"edit_post", &[Value::Int(id)])?,
            "Sorry, you are not allowed to read blocks of this post.",
        )
    } else {
        (
            crate::can(ctx, b"edit_posts", &[])?,
            "Sorry, you are not allowed to read blocks as this user.",
        )
    };
    Ok(if allowed {
        Ok(())
    } else {
        Err(RestErrorResponse {
            code: "block_cannot_read",
            message,
            status: crate::auth_required_code(ctx),
        })
    })
}

fn get_item<C: RestContext>(ctx: &mut C, call: &Call<'_>) -> Outcome {
    let id = post_id(call.query);
    if id > 0
        && let Some(post) = crate::posts::get_post(ctx, id)?
    {
        let state = ctx.feed_state();
        let query = state
            .wp_query
            .as_deref()
            .map(wprs_feeds::content::PostdataQuery::of)
            .unwrap_or_default();
        state.postdata = Some((query, post.clone()));
        state.post = Some(post);
    }
    let name = name(call.matched, call.args);
    let is_core_dynamic = crate::block_types::registered(name)
        .is_some_and(|block| block.get_bytes(b"is_dynamic") == Some(&Value::Bool(true)));
    let is_plugin_dynamic = !is_core_dynamic
        && ctx
            .plugin_dynamic_blocks()
            .iter()
            .any(|(n, _)| n.as_bytes() == name);
    if !is_core_dynamic && !is_plugin_dynamic {
        return Ok(Err(RestErrorResponse {
            code: "block_invalid",
            message: "Invalid block.",
            status: 404,
        }));
    }
    let attrs = if is_plugin_dynamic {
        match call.args.get_bytes(b"attributes") {
            Some(Value::Array(params)) => params.clone(),
            _ => PhpArray::new(),
        }
    } else {
        match attributes(
            name,
            call.args.get_bytes(b"attributes").unwrap_or(&Value::Null),
        ) {
            Ok(attrs) => attrs,
            Err(error) => return Ok(Ok(params::invalid_response(vec![error]))),
        }
    };
    let block = Block {
        name: Some(name.to_vec()),
        attrs: Value::Array(attrs),
        inner_blocks: Vec::new(),
        inner_html: Vec::new(),
        inner_content: Vec::new(),
    };
    let rendered =
        render_block(ctx, &block).map_err(|error| RestError::Unsupported(error.to_string()))?;
    Ok(Ok(RestResponse::new(assoc(vec![(
        "rendered",
        text(&rendered),
    )]))))
}

// The custom callbacks validate against the registered block's attributes.
// WordPress omits the parameter name when it calls the schema validator, so
// nested errors start at [attribute] rather than attributes[attribute].
fn attributes(block: &[u8], value: &Value) -> Result<PhpArray, Invalid> {
    let mut sanitized = PhpArray::new();
    let Some(block) = crate::block_types::registered(block) else {
        return Ok(sanitized);
    };
    let params = match value {
        Value::Array(params) => params,
        Value::Null => return Ok(sanitized),
        Value::String(value) if value.is_empty() => return Ok(sanitized),
        _ => return Err(invalid_type("", "object")),
    };
    let schemas = match block.get_bytes(b"attributes") {
        Some(Value::Array(schemas)) => Some(schemas),
        _ => None,
    };
    for (key, value) in params.iter() {
        let property = match key {
            Key::String(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            Key::Int(number) => number.to_string(),
        };
        let Some(Value::Array(schema)) = schemas.and_then(|schemas| schemas.get(key)) else {
            return Err(invalid(
                "rest_additional_properties_forbidden",
                format!("{property} is not a valid property of Object."),
            ));
        };
        let path = format!("[{property}]");
        sanitized.insert(key.clone(), attribute(value, schema, &path)?);
    }
    Ok(sanitized)
}

fn invalid(code: &'static str, message: String) -> Invalid {
    Invalid {
        name: "attributes",
        code,
        message,
        data: Value::Null,
    }
}

fn invalid_type(path: &str, types: &str) -> Invalid {
    Invalid {
        data: assoc(vec![("param", text(path.as_bytes()))]),
        ..invalid(
            "rest_invalid_type",
            format!("{path} is not of type {types}."),
        )
    }
}

fn attribute(value: &Value, schema: &PhpArray, path: &str) -> Result<Value, Invalid> {
    let sanitized = match schema.get_bytes(b"type") {
        Some(Value::String(kind)) => sanitize_type(value, kind, schema, path)?
            .ok_or_else(|| invalid_type(path, &String::from_utf8_lossy(kind)))?,
        // The core multi-type attributes use ["string", "boolean"], in that order.
        Some(Value::Array(_)) => sanitize_type(value, b"string", schema, path)?
            .or_else(|| params::boolean(value).map(Value::Bool))
            .ok_or_else(|| invalid_type(path, "string,boolean"))?,
        _ => value.clone(),
    };
    if let Some(Value::Array(options)) = schema.get_bytes(b"enum")
        && !options.iter().any(|(_, option)| option == &sanitized)
    {
        let options: Vec<_> = options
            .iter()
            .map(|(_, option)| match option {
                Value::String(bytes) => String::from_utf8_lossy(bytes),
                Value::Bool(false) => "".into(),
                value => value.to_int().to_string().into(),
            })
            .collect();
        let options: Vec<&str> = options.iter().map(AsRef::as_ref).collect();
        let message = match options.as_slice() {
            [only] => format!("{path} is not {only}."),
            _ => format!("{path} is not one of {}.", params::sprintf_l(&options)),
        };
        return Err(invalid("rest_not_in_enum", message));
    }
    Ok(sanitized)
}

fn sanitize_type(
    value: &Value,
    kind: &[u8],
    schema: &PhpArray,
    path: &str,
) -> Result<Option<Value>, Invalid> {
    Ok(match kind {
        b"boolean" => params::boolean(value).map(Value::Bool),
        b"string" => matches!(value, Value::String(_)).then(|| value.clone()),
        b"object" => match value {
            Value::Array(_) => Some(value.clone()),
            Value::String(s) if s.is_empty() => Some(Value::Array(PhpArray::new())),
            _ => None,
        },
        b"array" => {
            let items = match value {
                Value::Array(items) if items.iter().all(|(key, _)| matches!(key, Key::Int(_))) => {
                    items.iter().map(|(_, value)| value.clone()).collect()
                }
                Value::String(s) => s
                    .split(u8::is_ascii_whitespace)
                    .flat_map(|word| word.split(|b| *b == b','))
                    .filter(|word| !word.is_empty())
                    .map(text)
                    .collect(),
                Value::Bool(false) => Vec::new(),
                Value::Bool(true) => vec![text(b"1")],
                Value::Int(n) => vec![text(n.to_string().as_bytes())],
                Value::Float(n) => vec![text(wprs_php::storage::php_float_string(*n).as_bytes())],
                _ => return Ok(None),
            };
            let items = if let Some(Value::Array(schema)) = schema.get_bytes(b"items") {
                items
                    .iter()
                    .enumerate()
                    .map(|(index, value)| attribute(value, schema, &format!("{path}[{index}]")))
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                items
            };
            Some(crate::list(items))
        }
        b"number" | b"integer" => {
            let Some(number) = value.numeric_value() else {
                return Ok(None);
            };
            let numeric = match number {
                Value::Int(n) => n as f64,
                Value::Float(n) => n,
                _ => return Ok(None),
            };
            if kind == b"integer" && params::integer(&number).is_none() {
                return Ok(None);
            }
            if let (Some(min), Some(max)) =
                (schema.get_bytes(b"minimum"), schema.get_bytes(b"maximum"))
                && (numeric < min.to_int() as f64 || numeric > max.to_int() as f64)
            {
                return Err(invalid(
                    "rest_out_of_bounds",
                    format!(
                        "{path} must be between {} (inclusive) and {} (inclusive)",
                        min.to_int(),
                        max.to_int()
                    ),
                ));
            }
            Some(if kind == b"integer" {
                Value::Int(number.to_int())
            } else {
                Value::Float(numeric)
            })
        }
        // Rich text and missing types have no REST type check.
        _ => Some(value.clone()),
    })
}
