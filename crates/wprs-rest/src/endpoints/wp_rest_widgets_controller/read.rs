//! WP_REST_Widgets_Controller reads in the view and embed contexts, and
//! delete_item().
use crate::sidebars::{registered_widget_ids, retrieve_widgets};
use crate::url::rest_url;
use crate::{
    Links, Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, add_link,
    assoc, list, require_unhooked, text,
};
use wprs_php::{Key, PhpArray, Value};

fn unsupported<T>(part: impl Into<String>) -> Result<T, RestError> {
    Err(RestError::Unsupported(part.into()))
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn key_bytes(key: &Key) -> Vec<u8> {
    match key {
        Key::String(s) => s.clone(),
        Key::Int(n) => n.to_string().into_bytes(),
    }
}

fn value_bytes(value: &Value) -> Option<Vec<u8>> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Int(n) => Some(n.to_string().into_bytes()),
        _ => None,
    }
}

/// base64_encode().
pub(crate) fn base64(data: &[u8]) -> Vec<u8> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63]);
        out.push(TABLE[(n >> 12) as usize & 63]);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63]
        } else {
            b'='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63]
        } else {
            b'='
        });
    }
    out
}

/// WP_REST_Widgets_Controller::permissions_check().
pub(crate) fn manage_permission<C: RestContext>(
    ctx: &mut C,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if crate::can(ctx, b"edit_theme_options", &[])? {
        return Ok(Ok(()));
    }
    Ok(Err(RestErrorResponse {
        code: "rest_cannot_manage_widgets",
        message: "Sorry, you are not allowed to manage widgets on this site.",
        status: crate::auth_required_code(ctx),
    }))
}

/// check_read_sidebar_permission(): the sidebar shows in REST.
fn sidebar_readable<C: RestContext>(ctx: &mut C, sidebar_id: &[u8]) -> Result<bool, RestError> {
    Ok(crate::sidebars::sidebar(ctx, sidebar_id)?
        .is_some_and(|s| s.get(&key("show_in_rest")).is_some_and(Value::to_bool)))
}

/// get_items_permissions_check().
pub(crate) fn get_items_permission<C: RestContext>(
    ctx: &mut C,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if q.edit && !crate::can(ctx, b"edit_theme_options", &[])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_forbidden_context",
            message: "Sorry, you are not allowed to edit widgets.",
            status: crate::auth_required_code(ctx),
        }));
    }
    retrieve_widgets(ctx)?;
    if let Some(sidebar) = q.string("sidebar")
        && sidebar_readable(ctx, sidebar)?
    {
        return Ok(Ok(()));
    }
    for (sidebar_id, _) in crate::sidebars::wp_get_sidebars_widgets(ctx)?.iter() {
        if sidebar_readable(ctx, &key_bytes(sidebar_id))? {
            return Ok(Ok(()));
        }
    }
    manage_permission(ctx)
}

/// wp_find_widgets_sidebar( $widget_id ).
pub(crate) fn find_widgets_sidebar<C: RestContext>(
    ctx: &mut C,
    widget_id: &[u8],
) -> Result<Option<Vec<u8>>, RestError> {
    for (sidebar_id, widgets) in crate::sidebars::wp_get_sidebars_widgets(ctx)?.iter() {
        if let Value::Array(widgets) = widgets
            && widgets
                .iter()
                .any(|(_, w)| value_bytes(w).as_deref() == Some(widget_id))
        {
            return Ok(Some(key_bytes(sidebar_id)));
        }
    }
    Ok(None)
}

/// get_item_permissions_check().
pub(crate) fn get_item_permission<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if q.edit && !crate::can(ctx, b"edit_theme_options", &[])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_forbidden_context",
            message: "Sorry, you are not allowed to edit widgets.",
            status: crate::auth_required_code(ctx),
        }));
    }
    retrieve_widgets(ctx)?;
    let widget_id = matched.param("id").unwrap_or_default().to_vec();
    if let Some(sidebar_id) = find_widgets_sidebar(ctx, &widget_id)?
        && sidebar_readable(ctx, &sidebar_id)?
    {
        return Ok(Ok(()));
    }
    manage_permission(ctx)
}

/// wp_parse_widget_id(): ( id_base, number ).
pub(crate) fn parse_widget_id(id: &[u8]) -> (Vec<u8>, Option<i64>) {
    if let Some(at) = id.iter().rposition(|c| *c == b'-')
        && at > 0
        && at + 1 < id.len()
        && id[at + 1..].iter().all(u8::is_ascii_digit)
    {
        let number = Value::String(id[at + 1..].to_vec()).to_int();
        return (id[..at].to_vec(), Some(number));
    }
    (id.to_vec(), None)
}

/// prepare_item_for_response() for the view context; Err for
/// rest_invalid_widget.
pub(crate) fn prepare<C: RestContext + 'static>(
    ctx: &mut C,
    widget_id: &[u8],
    sidebar_id: &[u8],
    requested: Option<&[Vec<u8>]>,
    edit: bool,
) -> Result<Result<RestResponse, RestErrorResponse>, RestError> {
    if !registered_widget_ids(ctx)?.iter().any(|id| id == widget_id) {
        return Ok(Err(RestErrorResponse {
            code: "rest_invalid_widget",
            message: "The requested widget is invalid.",
            status: 500,
        }));
    }
    require_unhooked(ctx, "rest_prepare_widget")?;
    let (id_base, _) = parse_widget_id(widget_id);
    let included = |name: &[u8]| requested.is_none_or(|f| crate::index::field_included(name, f));
    let mut rendered = Vec::new();
    if included(b"rendered") && sidebar_id != b"wp_inactive_widgets" {
        rendered = render(ctx, widget_id, sidebar_id)?;
        rendered = wprs_formatting::protocols::trim(&rendered).to_vec();
    }
    let mut fields = vec![
        ("id", text(widget_id)),
        ("id_base", text(&id_base)),
        ("sidebar", text(sidebar_id)),
        ("rendered", text(&rendered)),
    ];
    // The edit context's rendered_form and instance.
    if edit {
        let mut rendered_form = Value::Null;
        // A registered number with no stored instance (`_register_one()`):
        // $all_instances[ $number ] is undefined, so null.
        let unsaved = id_base == b"block"
            && wprs_theme::classic::widgets::widget_instance(ctx, widget_id)?.is_none();
        if included(b"rendered_form")
            && let Some(form) = if unsaved {
                wprs_theme::classic::widgets::wp_render_unsaved_widget_control(ctx, widget_id)?
            } else {
                wprs_theme::classic::widgets::wp_render_widget_control(ctx, widget_id)?
            }
        {
            rendered_form = text(wprs_formatting::protocols::trim(&form));
        }
        fields.push(("rendered_form", rendered_form));
        let mut instance = Value::Null;
        if included(b"instance")
            && let Some((_, settings)) =
                wprs_theme::classic::widgets::widget_instance(ctx, widget_id)?
        {
            let value = Value::Array(settings.clone());
            let serialized = wprs_php::storage::php_serialize(&value)
                .map_err(|e| RestError::Unsupported(e.to_string()))?;
            let hash = wprs_auth::cookie::wp_hash(ctx, &serialized, "auth")
                .map_err(|e| RestError::Unsupported(e.to_string()))?;
            // show_instance_in_rest: every core widget class.
            let raw = if settings.is_empty() {
                Value::Object {
                    class: "stdClass".into(),
                    properties: wprs_php::PhpArray::new(),
                }
            } else {
                value
            };
            instance = assoc(vec![
                ("encoded", text(&base64(&serialized))),
                ("hash", text(hash.as_bytes())),
                ("raw", raw),
            ]);
        } else if included(b"instance") && unsaved && parse_widget_id(widget_id).1.is_some() {
            let serialized = wprs_php::storage::php_serialize(&Value::Null)
                .map_err(|e| RestError::Unsupported(e.to_string()))?;
            let hash = wprs_auth::cookie::wp_hash(ctx, &serialized, "auth")
                .map_err(|e| RestError::Unsupported(e.to_string()))?;
            let raw = Value::Object {
                class: "stdClass".into(),
                properties: wprs_php::PhpArray::new(),
            };
            instance = assoc(vec![
                ("encoded", text(&base64(&serialized))),
                ("hash", text(hash.as_bytes())),
                ("raw", raw),
            ]);
        }
        fields.push(("instance", instance));
    }
    let mut response = RestResponse::new(assoc(fields));
    if requested.is_none_or(|f| {
        f.is_empty()
            || crate::index::field_included(b"_links", f)
            || crate::index::field_included(b"_embedded", f)
    }) {
        let about_base = if id_base.is_empty() || id_base == b"0" {
            widget_id.to_vec()
        } else {
            id_base.clone()
        };
        let mut links = Links::new();
        let href = rest_url(
            ctx,
            [b"/wp/v2/widgets/".as_slice(), widget_id]
                .concat()
                .as_slice(),
        )?;
        add_link(&mut links, "self", href, Vec::new());
        let href = rest_url(ctx, b"/wp/v2/widgets")?;
        add_link(&mut links, "collection", href, Vec::new());
        let href = rest_url(
            ctx,
            [b"/wp/v2/widget-types/".as_slice(), &about_base]
                .concat()
                .as_slice(),
        )?;
        add_link(
            &mut links,
            "about",
            href,
            vec![("embeddable".into(), Value::Bool(true))],
        );
        let href = rest_url(
            ctx,
            [b"/wp/v2/sidebars/".as_slice(), sidebar_id, b"/"]
                .concat()
                .as_slice(),
        )?;
        add_link(&mut links, "https://api.w.org/sidebar", href, Vec::new());
        response.links = links;
    }
    Ok(Ok(response))
}

/// wp_render_widget() on a REST request, where the main query never ran.
fn render<C: RestContext + 'static>(
    ctx: &mut C,
    widget_id: &[u8],
    sidebar_id: &[u8],
) -> Result<Vec<u8>, RestError> {
    let sidebar = if wprs_theme::classic::loaded(ctx).is_some() {
        ctx.theme_state()
            .classic
            .widgets
            .sidebars
            .iter()
            .find(|(id, _)| id == sidebar_id)
            .map(|(_, sidebar)| sidebar.clone())
    } else {
        crate::sidebars::registered_sidebars(ctx)?
            .into_iter()
            .find(|(id, _)| id == sidebar_id)
            .map(|(_, sidebar)| sidebar)
    };
    let sidebar = match sidebar {
        Some(sidebar) => Some(sidebar),
        None if sidebar_id == b"wp_inactive_widgets" => Some(PhpArray::new()),
        None => None,
    };
    let saved = ctx.theme_state().main.clone();
    if saved.is_none() {
        ctx.theme_state().main = Some(wprs_query::wp_query::WpQuery::default());
    }
    let result = wprs_theme::classic::widgets::wp_render_widget_with_sidebar(
        ctx, widget_id, sidebar_id, sidebar,
    );
    ctx.theme_state().main = saved;
    Ok(result?)
}

/// WP_REST_Widgets_Controller::get_items().
pub(crate) fn get_items<C: RestContext + 'static>(
    ctx: &mut C,
    q: &crate::params::Query,
) -> Outcome {
    retrieve_widgets(ctx)?;
    let requested = crate::params::requested_fields(&q.raw)?;
    let manage = crate::can(ctx, b"edit_theme_options", &[])?;
    let filter = q.string("sidebar").map(<[u8]>::to_vec);
    let mut prepared = Vec::new();
    for (sidebar_id, widgets) in crate::sidebars::wp_get_sidebars_widgets(ctx)?.iter() {
        let sidebar_id = key_bytes(sidebar_id);
        if filter.as_ref().is_some_and(|f| *f != sidebar_id) {
            continue;
        }
        if !manage && !sidebar_readable(ctx, &sidebar_id)? {
            continue;
        }
        let Value::Array(widgets) = widgets else {
            return unsupported("non-array sidebar widget lists");
        };
        for (_, widget_id) in widgets.iter() {
            let Some(widget_id) = value_bytes(widget_id) else {
                continue;
            };
            if let Ok(response) =
                prepare(ctx, &widget_id, &sidebar_id, requested.as_deref(), q.edit)?
            {
                prepared.push(crate::for_collection(ctx, response)?);
            }
        }
    }
    Ok(Ok(RestResponse::new(list(prepared))))
}

/// WP_REST_Widgets_Controller::get_item().
pub(crate) fn get_item<C: RestContext + 'static>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    retrieve_widgets(ctx)?;
    let widget_id = matched.param("id").unwrap_or_default().to_vec();
    let Some(sidebar_id) = find_widgets_sidebar(ctx, &widget_id)? else {
        return Ok(Err(RestErrorResponse {
            code: "rest_widget_not_found",
            message: "No widget was found with that id.",
            status: 404,
        }));
    };
    let requested = crate::params::requested_fields(&q.raw)?;
    prepare(ctx, &widget_id, &sidebar_id, requested.as_deref(), q.edit)
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{DELETABLE, Handler, READABLE};
    vec![
        Handler::new("/wp/v2/widgets", READABLE, |ctx, c| get_items(ctx, c.query)),
        Handler::new(r#"/wp/v2/widgets/(?P<id>[\w\-]+)"#, READABLE, |ctx, c| {
            get_item(ctx, c.matched, c.query)
        }),
        Handler::new(r#"/wp/v2/widgets/(?P<id>[\w\-]+)"#, DELETABLE, |ctx, c| {
            delete_item(ctx, c.matched, c.args)
        }),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{CREATABLE, DELETABLE, EDITABLE, Permission, READABLE};
    vec![
        Permission::new("/wp/v2/widgets", READABLE, |ctx, c| {
            get_items_permission(ctx, c.query)
        }),
        Permission::new("/wp/v2/widgets", CREATABLE, |ctx, _| manage_permission(ctx)),
        Permission::new(r#"/wp/v2/widgets/(?P<id>[\w\-]+)"#, READABLE, |ctx, c| {
            get_item_permission(ctx, c.matched, c.query)
        }),
        Permission::new(r#"/wp/v2/widgets/(?P<id>[\w\-]+)"#, EDITABLE, |ctx, _| {
            manage_permission(ctx)
        }),
        Permission::new(r#"/wp/v2/widgets/(?P<id>[\w\-]+)"#, DELETABLE, |ctx, _| {
            manage_permission(ctx)
        }),
    ]
}

/// wp_assign_widget_to_sidebar( $widget_id, $sidebar_id ), then
/// wp_set_sidebars_widgets().
pub(crate) fn assign_widget_to_sidebar<C: RestContext>(
    ctx: &mut C,
    widget_id: &[u8],
    sidebar_id: &[u8],
) -> Result<(), RestError> {
    let mut sidebars = crate::sidebars::wp_get_sidebars_widgets(ctx)?;
    for (maybe_sidebar_id, widgets) in sidebars.clone().iter() {
        if key_bytes(maybe_sidebar_id) == sidebar_id {
            continue;
        }
        let Value::Array(widgets) = widgets else {
            return unsupported("non-array sidebar widget lists");
        };
        // unset() keeps the other keys as they are.
        let mut kept = widgets.clone();
        for (i, maybe_widget_id) in widgets.iter() {
            if matches!(maybe_widget_id, Value::String(s) if s == widget_id) {
                kept.remove(i);
            }
        }
        if kept != *widgets {
            sidebars.insert(maybe_sidebar_id.clone(), Value::Array(kept));
        }
    }
    if !sidebar_id.is_empty() {
        // $sidebars[ $sidebar_id ][] = $widget_id.
        let sidebar_key = Key::from_bytes(sidebar_id.to_vec());
        let mut widgets = match sidebars.get(&sidebar_key) {
            None | Some(Value::Null) => PhpArray::new(),
            Some(Value::Array(widgets)) => widgets.clone(),
            Some(_) => return unsupported("appending to a non-array sidebar widget list"),
        };
        let next = widgets
            .iter()
            .filter_map(|(k, _)| match k {
                Key::Int(n) => Some(n + 1),
                Key::String(_) => None,
            })
            .max()
            .unwrap_or(0)
            .max(0);
        widgets.insert(Key::Int(next), text(widget_id));
        sidebars.insert(sidebar_key, Value::Array(widgets));
    }
    if sidebars.get(&key("array_version")).is_none() {
        sidebars.insert(key("array_version"), Value::Int(3));
    }
    wprs_options::update(
        ctx,
        "sidebars_widgets",
        Value::Array(sidebars),
        &Value::Null,
    )?;
    Ok(())
}

/// WP_Widget::update_callback() with the delete_widget POST fields:
/// get_settings(), unset( $all_instances[ $number ] ), save_settings().
fn delete_widget_settings<C: RestContext>(
    ctx: &mut C,
    widget_id: &[u8],
    id_base: &[u8],
    number: Option<i64>,
) -> Result<(), RestError> {
    let Some((_, option, _)) = crate::sidebars::CORE_WIDGETS
        .iter()
        .find(|(base, _, _)| base.as_bytes() == id_base)
    else {
        return unsupported("deleting widgets outside the core WP_Widget classes");
    };
    let mut settings = match wprs_options::get(ctx, option, None)? {
        Value::Bool(false) => return unsupported(format!("the missing {option} option")),
        Value::Array(settings) => settings,
        _ => PhpArray::new(),
    };
    if !settings.is_empty() && settings.get(&key("_multiwidget")).is_none() {
        return unsupported("wp_convert_widget_settings()");
    }
    settings.remove(&key("_multiwidget"));
    settings.remove(&key("__i__"));
    // $wp_registered_widgets[ $del_id ]['params'][0]['number'], when
    // "$id_base-$number" is the deleted id.
    if let Some(number) = number
        && [id_base, b"-", number.to_string().as_bytes()].concat() == widget_id
    {
        settings.remove(&Key::Int(number));
    }
    settings.insert(key("_multiwidget"), Value::Int(1));
    wprs_options::update(ctx, option, Value::Array(settings), &Value::Null)?;
    Ok(())
}

/// WP_REST_Widgets_Controller::delete_item().
pub(crate) fn delete_item<C: RestContext + 'static>(
    ctx: &mut C,
    matched: &Matched,
    args: &PhpArray,
) -> Outcome {
    for hook in ["delete_widget", "rest_delete_widget"] {
        require_unhooked(ctx, hook)?;
    }
    if args.get(&key("_fields")).is_some() {
        return unsupported("_fields on widget deletes");
    }
    retrieve_widgets(ctx)?;
    let widget_id = matched.param("id").unwrap_or_default().to_vec();
    let Some(sidebar_id) = find_widgets_sidebar(ctx, &widget_id)? else {
        return Ok(Err(RestErrorResponse {
            code: "rest_widget_not_found",
            message: "No widget was found with that id.",
            status: 404,
        }));
    };
    // $request['context'] = 'edit'.
    if crate::post_deletes::force(args)? {
        let mut response = match prepare(ctx, &widget_id, &sidebar_id, None, true)? {
            Ok(response) => response,
            // set_data() on the WP_Error is a fatal error.
            Err(_) => return unsupported("force-deleting an unregistered widget"),
        };
        let (id_base, number) = parse_widget_id(&widget_id);
        delete_widget_settings(ctx, &widget_id, &id_base, number)?;
        assign_widget_to_sidebar(ctx, &widget_id, b"")?;
        // The same response keeps its links.
        let previous = std::mem::replace(&mut response.data, Value::Null);
        response.data = assoc(vec![("deleted", Value::Bool(true)), ("previous", previous)]);
        Ok(Ok(response))
    } else {
        assign_widget_to_sidebar(ctx, &widget_id, b"wp_inactive_widgets")?;
        prepare(ctx, &widget_id, b"wp_inactive_widgets", None, true)
    }
}
