//! WP_REST_Global_Styles_Controller reads: the active theme's global styles
//! (`/wp/v2/global-styles/themes/<stylesheet>`), its style variations
//! (`.../variations`) and a user global styles post
//! (`/wp/v2/global-styles/<id>`), for the bundled block themes.
use crate::posts::{get_post, latest_revision};
use crate::url::rest_url;
use crate::{
    Links, Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, add_link,
    assoc, can, for_collection, list, require_unhooked, text, unsupported,
};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;
use wprs_query::wp_query::{post_field, post_id};

fn field(row: &Row, name: &str) -> Vec<u8> {
    post_field(row, name).unwrap_or_default().to_vec()
}

fn empty_object() -> Value {
    Value::Object {
        class: "stdClass".into(),
        properties: PhpArray::new(),
    }
}

/// `$request['context']` as these routes see it: none of them registers a
/// `context` argument, so the raw query value (or null) is used.
fn context(q: &crate::params::Query) -> Result<Option<Vec<u8>>, RestError> {
    match q.raw.get(&Key::from_bytes(b"context".to_vec())) {
        None => Ok(None),
        Some(Value::String(s)) if matches!(s.as_slice(), b"view" | b"edit" | b"embed") => {
            Ok(Some(s.clone()))
        }
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(_) => unsupported("global styles contexts other than view, edit and embed"),
    }
}

fn require_english<C: RestContext>(_ctx: &mut C) -> Result<(), RestError> {
    Ok(())
}

/// get_stylesheet() and the bundled block theme behind it; None for the
/// loaded classic theme.
pub(crate) fn current_theme<C: RestContext>(
    ctx: &mut C,
) -> Result<(&'static str, Option<&'static wprs_theme::bundled::Bundled>), RestError> {
    for hook in [
        "wp_theme_json_data_default",
        "wp_theme_json_data_blocks",
        "wp_theme_json_data_theme",
        "wp_theme_json_data_user",
        "theme_json_get_style_nodes",
    ] {
        require_unhooked(ctx, hook)?;
    }
    require_english(ctx)?;
    wprs_theme::bundled::current(ctx)
        .map_err(|_| RestError::Unsupported("global styles of an unbundled or child theme".into()))
}

/// user_raw_data() for the current theme.
fn user_raw_data(
    theme: Option<&'static wprs_theme::bundled::Bundled>,
    config: serde_json::Value,
) -> Result<serde_json::Value, RestError> {
    Ok(match theme {
        Some(theme) => wprs_theme::theme_json::user_raw_data(theme, config)?,
        None => wprs_theme::theme_json::classic_user_raw_data(config)?,
    })
}

/// wp_register_block_style_variations_from_theme_json_partials() ran in
/// this request (prepare_item_for_database with styles or settings).
#[derive(Debug, Default)]
struct PartialsRegistered(bool);

/// Whether the theme's block style variation partials are registered in
/// WP_Block_Styles_Registry: by a save in this request, or by
/// WP_Theme_JSON_Resolver::get_theme_data() once the merged data loaded.
/// Until then `new WP_Theme_JSON( $config, 'custom' )` drops their
/// variations as unregistered.
pub(crate) fn partials_registered<C: RestContext>(ctx: &mut C) -> bool {
    let state = ctx.theme_state();
    state.merged_data.is_some() || state.features.get_mut::<PartialsRegistered>().0
}

/// WP_Theme_JSON_Resolver::get_resolved_theme_uris: only `file:./`
/// background images resolve to theme file links, which the bundled
/// themes' data does not use.
fn require_no_theme_uris(data: &serde_json::Value) -> Result<(), RestError> {
    let file = |styles: &serde_json::Value| {
        styles
            .pointer("/background/backgroundImage/url")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|url| url.starts_with("file:./"))
    };
    let styles = &data["styles"];
    if file(styles)
        || styles["blocks"]
            .as_object()
            .is_some_and(|blocks| blocks.values().any(file))
    {
        return unsupported("theme file links for file: background images");
    }
    Ok(())
}

/// get_theme_item_permissions_check (also the variations check).
pub(crate) fn theme_permission<C: RestContext>(
    ctx: &mut C,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if can(ctx, b"edit_posts", &[])? {
        return Ok(Ok(()));
    }
    for name in crate::discovery::show_in_rest_types() {
        let Some(args) = crate::type_objects::post_type_args(name) else {
            return unsupported(format!("post type caps of {name}"));
        };
        let cap = crate::type_objects::edit_posts_cap(args);
        if can(ctx, cap.as_bytes(), &[])? {
            return Ok(Ok(()));
        }
    }
    if can(ctx, b"edit_theme_options", &[])? {
        return Ok(Ok(()));
    }
    Ok(Err(RestErrorResponse {
        code: "rest_cannot_read_global_styles",
        message: "Sorry, you are not allowed to access the global styles on this site.",
        status: crate::auth_required_code(ctx),
    }))
}

fn not_found() -> RestErrorResponse {
    RestErrorResponse {
        code: "rest_theme_not_found",
        message: "Theme not found.",
        status: 404,
    }
}

/// The stylesheet route parameter after _sanitize_global_styles_callback
/// (urldecode) for the theme item; the variations route has no sanitizer.
fn stylesheet(matched: &Matched, decode: bool) -> Vec<u8> {
    let raw = matched.param("stylesheet").unwrap_or_default();
    if decode {
        wprs_php::functions::urldecode(raw)
    } else {
        raw.to_vec()
    }
}

/// get_fields_for_response over the global styles item schema: (name,
/// contexts) of each property, then `_links`.
const SCHEMA: &[(&str, &[&str])] = &[
    ("id", &["embed", "view", "edit"]),
    ("styles", &["view", "edit"]),
    ("settings", &["view", "edit"]),
    ("title", &["embed", "view", "edit"]),
];

struct Fields {
    fields: Vec<Vec<u8>>,
}
impl Fields {
    fn new(q: &crate::params::Query, context: Option<&[u8]>) -> Result<Self, RestError> {
        let mut fields: Vec<Vec<u8>> = SCHEMA
            .iter()
            .filter(|(_, contexts)| {
                context.is_none_or(|c| contexts.iter().any(|x| x.as_bytes() == c))
            })
            .map(|(name, _)| name.as_bytes().to_vec())
            .collect();
        fields.push(b"_links".to_vec());
        if q.raw.get(&Key::from_bytes(b"_embed".to_vec())).is_some() {
            fields.push(b"_embedded".to_vec());
        }
        if let Some(requested) = crate::params::requested_fields(&q.raw)? {
            let mut requested = requested;
            if fields.iter().any(|f| f == b"id") {
                requested.push(b"id".to_vec());
            }
            let fields = requested
                .into_iter()
                .filter(|r| {
                    let first = r.split(|c| *c == b'.').next().unwrap_or_default();
                    fields.iter().any(|f| f == r || f == first)
                })
                .collect();
            return Ok(Self { fields });
        }
        Ok(Self { fields })
    }
    /// rest_is_field_included( $field, $fields ).
    fn includes(&self, name: &str) -> bool {
        let name = name.as_bytes();
        self.fields.iter().any(|field| {
            field == name
                || (field.starts_with(name) && field.get(name.len()) == Some(&b'.'))
                || (name.starts_with(field) && name.get(field.len()) == Some(&b'.'))
        })
    }
}

/// rest_filter_response_by_context over the item schema.
fn filter_by_context(data: Vec<(&'static str, Value)>, context: &[u8]) -> Value {
    assoc(
        data.into_iter()
            .filter(|(name, _)| {
                SCHEMA
                    .iter()
                    .find(|(n, _)| n == name)
                    .is_none_or(|(_, contexts)| contexts.iter().any(|c| c.as_bytes() == context))
            })
            .collect(),
    )
}

fn json_value(value: &serde_json::Value) -> Value {
    Value::from_json(value.clone())
}

/// WP_REST_Global_Styles_Controller::get_theme_item.
pub(crate) fn get_theme_item<C: RestContext + 'static>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let (current, theme) = current_theme(ctx)?;
    let requested = stylesheet(matched, true);
    if requested != current.as_bytes() {
        return Ok(Err(not_found()));
    }
    let request_context = context(q)?;
    let fields = Fields::new(q, request_context.as_deref())?;
    let classic_merged;
    let merged = match theme {
        Some(theme) => wprs_theme::theme_json::theme_merged(theme),
        None => {
            classic_merged = wprs_theme::theme_json::classic_theme_merged(ctx)?;
            &*classic_merged
        }
    };
    let mut data = Vec::new();
    if fields.includes("settings") {
        let settings = match merged.get("settings") {
            Some(settings) => json_value(settings),
            None => Value::Array(PhpArray::new()),
        };
        data.push(("settings", settings));
    }
    if fields.includes("styles") {
        let styles = match merged.get("styles") {
            Some(styles) if !styles.is_null() => json_value(styles),
            _ => Value::Array(PhpArray::new()),
        };
        data.push(("styles", styles));
    }
    let context = request_context.unwrap_or_else(|| b"view".to_vec());
    let mut response = RestResponse::new(filter_by_context(data, &context));
    if fields.includes("_links") || fields.includes("_embedded") {
        let mut links = Links::new();
        // rest_url( sprintf( '%s/%s/themes/%s', ... $request['stylesheet'] ) ).
        let mut path = b"wp/v2/global-styles/themes/".to_vec();
        path.extend_from_slice(&requested);
        let href = rest_url(ctx, &path)?;
        add_link(&mut links, "self", href, Vec::new());
        require_no_theme_uris(merged)?;
        response.links = links;
    }
    Ok(Ok(response))
}

/// WP_REST_Global_Styles_Controller::get_theme_items.
pub(crate) fn get_theme_items<C: RestContext + 'static>(ctx: &mut C, matched: &Matched) -> Outcome {
    let (current, theme) = current_theme(ctx)?;
    if stylesheet(matched, false) != current.as_bytes() {
        return Ok(Err(not_found()));
    }
    // wp_register_block_style_variations_from_theme_json_partials registers
    // the block-scoped partials; normalization reads them from the theme.
    // A classic theme has no styles directory.
    let variations = match theme {
        Some(theme) => wprs_theme::theme_json::style_variations(theme, "theme")?,
        None => Vec::new(),
    };
    let mut items = Vec::new();
    for variation in variations {
        require_no_theme_uris(&variation)?;
        let response = RestResponse::new(json_value(&variation));
        items.push(for_collection(ctx, response)?);
    }
    Ok(Ok(RestResponse::new(list(items))))
}

fn not_found_post() -> RestErrorResponse {
    RestErrorResponse {
        code: "rest_global_styles_not_found",
        message: "No global styles config exists with that ID.",
        status: 404,
    }
}

/// WP_REST_Global_Styles_Controller::get_post: `(int) $id`, where the
/// route's `[\/\d+]+` id may carry slashes and plus signs.
fn global_styles_post<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
) -> Result<Result<Row, RestErrorResponse>, RestError> {
    let id = Value::String(matched.param("id").unwrap_or_default().to_vec()).to_int();
    if id <= 0 {
        return Ok(Err(not_found_post()));
    }
    Ok(match get_post(ctx, id)? {
        Some(post) if field(&post, "post_type") == b"wp_global_styles" => Ok(post),
        _ => Err(not_found_post()),
    })
}

/// WP_REST_Posts_Controller::check_update_permission for the post type.
fn check_update_permission<C: RestContext>(ctx: &mut C, post: &Row) -> Result<bool, RestError> {
    can(ctx, b"edit_post", &[Value::Int(post_id(post))])
}

/// get_item_permissions_check.
pub(crate) fn item_permission<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let post = match global_styles_post(ctx, matched)? {
        Ok(post) => post,
        Err(error) => return Ok(Err(error)),
    };
    if context(q)?.as_deref() == Some(b"edit") && !check_update_permission(ctx, &post)? {
        return Ok(Err(RestErrorResponse {
            code: "rest_forbidden_context",
            message: "Sorry, you are not allowed to edit this global style.",
            status: crate::auth_required_code(ctx),
        }));
    }
    if !can(ctx, b"read_post", &[Value::Int(post_id(&post))])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_view",
            message: "Sorry, you are not allowed to view this global style.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

/// update_item_permissions_check.
pub(crate) fn update_permission<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let post = match global_styles_post(ctx, matched)? {
        Ok(post) => post,
        Err(error) => return Ok(Err(error)),
    };
    if !check_update_permission(ctx, &post)? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_edit",
            message: "Sorry, you are not allowed to edit this global style.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

/// WP_REST_Global_Styles_Controller::get_item / prepare_item_for_response.
pub(crate) fn get_item<C: RestContext + 'static>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let post = match global_styles_post(ctx, matched)? {
        Ok(post) => post,
        Err(error) => return Ok(Err(error)),
    };
    require_unhooked(ctx, "rest_prepare_wp_global_styles")?;
    let (_, theme) = current_theme(ctx)?;
    let id = post_id(&post);
    let raw: Option<serde_json::Value> = serde_json::from_slice(&field(&post, "post_content")).ok();
    let is_user = raw
        .as_ref()
        .is_some_and(|raw| raw["isGlobalStylesUserThemeJSON"] == serde_json::Value::Bool(true));
    let config = match raw {
        Some(raw) if is_user && partials_registered(ctx) => Some(user_raw_data(theme, raw)?),
        Some(raw) if is_user => Some(wprs_theme::theme_json::user_raw_data_unregistered_partials(
            raw,
        )?),
        _ => None,
    };
    let request_context = context(q)?;
    let fields = Fields::new(q, request_context.as_deref())?;
    let mut data: Vec<(&'static str, Value)> = Vec::new();
    if fields.includes("id") {
        data.push(("id", Value::Int(id)));
    }
    if fields.includes("title") {
        let mut title = Vec::new();
        if fields.includes("title.raw") {
            title.push(("raw", text(&field(&post, "post_title"))));
        }
        if fields.includes("title.rendered") {
            // The controller filters protected_title_format and
            // private_title_format to '%s' while it prepares the item, so
            // get_the_title() adds no prefix: render the row as a public one.
            let mut titled = post.clone();
            if !field(&post, "post_password").is_empty()
                || field(&post, "post_status") == b"private"
            {
                require_unhooked(ctx, "protected_title_format")?;
                require_unhooked(ctx, "private_title_format")?;
                crate::post_writes::set(&mut titled, "post_password", Vec::new());
                crate::post_writes::set(&mut titled, "post_status", b"publish".to_vec());
            }
            let rendered = wprs_feeds::content::get_the_title(ctx, &titled)?;
            title.push(("rendered", text(&rendered)));
        }
        data.push(("title", assoc(title)));
    }
    let section = |name: &str| -> Value {
        match &config {
            Some(config) => match config.get(name) {
                Some(value) if !php_empty(value) => json_value(value),
                _ => empty_object(),
            },
            None => empty_object(),
        }
    };
    if fields.includes("settings") {
        data.push(("settings", section("settings")));
    }
    if fields.includes("styles") {
        data.push(("styles", section("styles")));
    }
    let context = request_context.unwrap_or_else(|| b"view".to_vec());
    let mut response = RestResponse::new(filter_by_context(data, &context));
    if fields.includes("_links") || fields.includes("_embedded") {
        let mut links = Links::new();
        let self_href = rest_url(ctx, format!("wp/v2/global-styles/{id}").as_bytes())?;
        add_link(&mut links, "self", self_href.clone(), Vec::new());
        let about = rest_url(ctx, b"wp/v2/types/wp_global_styles")?;
        add_link(&mut links, "about", about, Vec::new());
        // post_type_supports( 'wp_global_styles', 'revisions' ).
        let (_, count) = latest_revision(ctx, id)?;
        let history = rest_url(
            ctx,
            format!("/wp/v2/global-styles/{id}/revisions").as_bytes(),
        )?;
        add_link(
            &mut links,
            "version-history",
            history,
            vec![("count".into(), Value::Int(count))],
        );
        if let Some(config) = &config {
            require_no_theme_uris(config)?;
        }
        // get_available_actions: the post type's cap->publish_posts.
        let Some(args) = crate::type_objects::post_type_args("wp_global_styles") else {
            return unsupported("wp_global_styles capabilities");
        };
        let publish = crate::type_objects::post_type_caps(args)
            .into_iter()
            .find(|(name, _)| *name == "publish_posts")
            .map(|(_, cap)| cap)
            .unwrap_or_default();
        if can(ctx, publish.as_bytes(), &[])? {
            add_link(
                &mut links,
                "https://api.w.org/action-publish",
                self_href.clone(),
                Vec::new(),
            );
        }
        if can(ctx, b"edit_css", &[])? {
            add_link(
                &mut links,
                "https://api.w.org/action-edit-css",
                self_href,
                Vec::new(),
            );
        }
        response.links = links;
    }
    Ok(Ok(response))
}

/// PHP empty() over a decoded JSON value.
fn php_empty(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => true,
        serde_json::Value::Bool(b) => !b,
        serde_json::Value::String(s) => s.is_empty() || s == "0",
        serde_json::Value::Number(n) => n.as_f64() == Some(0.0),
        serde_json::Value::Array(a) => a.is_empty(),
        serde_json::Value::Object(o) => o.is_empty(),
    }
}

/// WP_Theme_JSON_Resolver::get_user_data_from_wp_global_styles( $theme )
/// lookup: the newest published wp_global_styles post with the theme's
/// wp_theme term. None when there is none (creating it is not ported).
pub(crate) fn user_global_styles_post_id<C: RestContext>(
    ctx: &mut C,
    stylesheet: &str,
) -> Result<Option<i64>, RestError> {
    let mut tax_clause = wprs_php::PhpArray::new();
    tax_clause.insert(
        Key::from_bytes(b"taxonomy".to_vec()),
        Value::String(b"wp_theme".to_vec()),
    );
    tax_clause.insert(
        Key::from_bytes(b"field".to_vec()),
        Value::String(b"name".to_vec()),
    );
    tax_clause.insert(
        Key::from_bytes(b"terms".to_vec()),
        Value::String(stylesheet.as_bytes().to_vec()),
    );
    let mut tax_query = wprs_php::PhpArray::new();
    tax_query.insert(Key::Int(0), Value::Array(tax_clause));

    let mut statuses = wprs_php::PhpArray::new();
    statuses.insert(Key::Int(0), Value::String(b"publish".to_vec()));

    let mut args = wprs_php::PhpArray::new();
    args.insert(Key::from_bytes(b"posts_per_page".to_vec()), Value::Int(1));
    args.insert(
        Key::from_bytes(b"orderby".to_vec()),
        Value::String(b"date".to_vec()),
    );
    args.insert(
        Key::from_bytes(b"order".to_vec()),
        Value::String(b"desc".to_vec()),
    );
    args.insert(
        Key::from_bytes(b"post_type".to_vec()),
        Value::String(b"wp_global_styles".to_vec()),
    );
    args.insert(
        Key::from_bytes(b"post_status".to_vec()),
        Value::Array(statuses),
    );
    args.insert(
        Key::from_bytes(b"ignore_sticky_posts".to_vec()),
        Value::Bool(true),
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
        Key::from_bytes(b"tax_query".to_vec()),
        Value::Array(tax_query),
    );

    let mut query = wprs_query::wp_query::WpQuery::default();
    query.query(ctx, args)?;
    Ok(query.posts.first().map(wprs_query::wp_query::post_id))
}

/// WP_Theme_JSON_Resolver::get_user_global_styles_post_id(): the active
/// theme's user global styles post, created as
/// get_user_data_from_wp_global_styles( $theme, true ) creates it when the
/// theme has none.
pub fn get_or_create_user_global_styles_post_id<C: RestContext>(
    ctx: &mut C,
) -> Result<Option<i64>, RestError> {
    let (stylesheet, _) = current_theme(ctx)?;
    if let Some(id) = user_global_styles_post_id(ctx, stylesheet)? {
        return Ok(Some(id));
    }
    // wp_insert_post( ..., true ); the content_save_pre filters
    // (wp_filter_global_styles_post for users without unfiltered_html) run
    // in sanitize_post.
    let content = b"{\"version\": 3, \"isGlobalStylesUserThemeJSON\": true }".to_vec();
    let prepared: crate::post_save::Prepared = vec![
        ("post_content", content),
        ("post_status", b"publish".to_vec()),
        ("post_title", b"Custom Styles".to_vec()),
        ("post_type", b"wp_global_styles".to_vec()),
        // sprintf( 'wp-global-styles-%s', urlencode( $stylesheet ) ).
        (
            "post_name",
            format!("wp-global-styles-{stylesheet}").into_bytes(),
        ),
    ];
    let id = match crate::post_save::insert_post_with(
        ctx,
        &crate::posts::WP_GLOBAL_STYLES,
        None,
        &prepared,
        false,
        false,
    )? {
        Ok(id) => id,
        Err(_) => return Ok(None),
    };
    crate::site_terms::tax_input(ctx, id, "wp_theme", stylesheet)?;
    Ok(Some(id))
}

/// WP_REST_Global_Styles_Controller::validate_custom_css.
fn custom_css_error(css: &Value) -> Result<Option<RestErrorResponse>, RestError> {
    let Value::String(css) = css else {
        return unsupported("non-string custom CSS");
    };
    // preg_match( '#</?\w+#', $css ).
    let tag = css.windows(2).enumerate().any(|(at, pair)| {
        pair[0] == b'<'
            && (pair[1].is_ascii_alphanumeric()
                || pair[1] == b'_'
                || (pair[1] == b'/'
                    && css
                        .get(at + 2)
                        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')))
    });
    Ok(tag.then_some(RestErrorResponse {
        code: "rest_custom_css_illegal_markup",
        message: "Markup is not allowed in CSS.",
        status: 400,
    }))
}

fn json_to_value(value: &serde_json::Value) -> Value {
    Value::from_json(value.clone())
}

/// WP_REST_Posts_Controller::update_item with the global styles
/// prepare_item_for_database, then the response in the edit context.
pub(crate) fn update_item<C: RestContext + 'static>(
    ctx: &mut C,
    matched: &Matched,
    args: &PhpArray,
) -> Outcome {
    let before = match global_styles_post(ctx, matched)? {
        Ok(post) => post,
        Err(error) => return Ok(Err(error)),
    };
    for hook in [
        "rest_pre_insert_wp_global_styles",
        "rest_insert_wp_global_styles",
        "rest_after_insert_wp_global_styles",
        "rest_prepare_wp_global_styles",
        "wp_theme_json_data_user",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let arg = |name: &str| {
        args.get(&Key::from_bytes(name.as_bytes().to_vec()))
            .cloned()
    };
    // Only id, styles, settings and title are the route's arguments;
    // prepare_item_for_database reads nothing else, so other request
    // fields (status, slug, author, ...) are ignored unvalidated.
    let existing: Option<serde_json::Value> =
        serde_json::from_slice(&field(&before, "post_content"))
            .ok()
            .filter(|config: &serde_json::Value| {
                config.is_object()
                    && config
                        .get("isGlobalStylesUserThemeJSON")
                        .is_some_and(|v| !php_empty(v))
            });
    let mut prepared: crate::post_save::Prepared = Vec::new();
    let styles = arg("styles").filter(|v| !matches!(v, Value::Null));
    let settings = arg("settings").filter(|v| !matches!(v, Value::Null));
    if styles.is_some() || settings.is_some() {
        ctx.theme_state().features.get_mut::<PartialsRegistered>().0 = true;
        let mut config = PhpArray::new();
        let existing_part = |name: &str| {
            existing
                .as_ref()
                .and_then(|c| c.get(name))
                .filter(|v| !v.is_null())
                .map(json_to_value)
        };
        match &styles {
            Some(styles) => {
                if let Value::Array(styles) = styles
                    && let Some(css) = styles.get(&Key::from_bytes(b"css".to_vec()))
                    && !matches!(css, Value::Null)
                    && let Some(error) = custom_css_error(css)?
                {
                    return Ok(Err(error));
                }
                config.insert(Key::from_bytes(b"styles".to_vec()), styles.clone());
            }
            None => {
                if let Some(value) = existing_part("styles") {
                    config.insert(Key::from_bytes(b"styles".to_vec()), value);
                }
            }
        }
        match &settings {
            Some(settings) => {
                config.insert(Key::from_bytes(b"settings".to_vec()), settings.clone());
            }
            None => {
                if let Some(value) = existing_part("settings") {
                    config.insert(Key::from_bytes(b"settings".to_vec()), value);
                }
            }
        }
        config.insert(
            Key::from_bytes(b"isGlobalStylesUserThemeJSON".to_vec()),
            Value::Bool(true),
        );
        config.insert(Key::from_bytes(b"version".to_vec()), Value::Int(3));
        let content = crate::json::encode_with(
            &Value::Array(config),
            crate::json::Flags {
                hex_tag: true,
                unescaped_slashes: true,
                hex_amp: true,
            },
        )?;
        prepared.push(("post_content", content));
    }
    match arg("title") {
        Some(Value::String(title)) => prepared.push(("post_title", title)),
        Some(Value::Array(title)) => match title.get(&Key::from_bytes(b"raw".to_vec())) {
            Some(Value::String(raw)) if !raw.is_empty() && raw != b"0" => {
                prepared.push(("post_title", raw.clone()))
            }
            Some(Value::String(_)) | None => {}
            Some(_) => return unsupported("non-string global styles title.raw"),
        },
        None | Some(Value::Null) => {}
        Some(_) => return unsupported("global styles titles outside strings and objects"),
    }
    match crate::post_save::insert_post_with(
        ctx,
        &crate::posts::WP_GLOBAL_STYLES,
        Some(before),
        &prepared,
        false,
        false,
    )? {
        Ok(_) => {}
        Err(mut error) => {
            error.status = 400;
            return Ok(Err(error));
        }
    }
    let mut raw = PhpArray::new();
    raw.insert(Key::from_bytes(b"context".to_vec()), text(b"edit"));
    let q = crate::params::Query::defaults(&raw);
    get_item(ctx, matched, &q)
}

pub(crate) const REVISIONS: &str = r"/wp/v2/global-styles/(?P<parent>[\d]+)/revisions";

/// WP_REST_Revisions_Controller::get_parent for wp_global_styles.
fn revisions_parent<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
) -> Result<Result<Row, RestErrorResponse>, RestError> {
    let id = Value::String(matched.param("parent").unwrap_or_default().to_vec()).to_int();
    let post = if id > 0 { get_post(ctx, id)? } else { None };
    Ok(post
        .filter(|p| field(p, "post_type") == b"wp_global_styles")
        .ok_or(RestErrorResponse {
            code: "rest_post_invalid_parent",
            message: "Invalid post parent ID.",
            status: 404,
        }))
}

/// WP_REST_Revisions_Controller::get_items_permissions_check.
pub(crate) fn revisions_permission<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    let parent = match revisions_parent(ctx, matched)? {
        Ok(parent) => parent,
        Err(error) => return Ok(Err(error)),
    };
    if !can(ctx, b"edit_post", &[Value::Int(post_id(&parent))])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_read",
            message: "Sorry, you are not allowed to view revisions of this post.",
            status: crate::auth_required_code(ctx),
        }));
    }
    Ok(Ok(()))
}

/// get_decoded_global_styles_json.
fn decoded_user_json(content: &[u8]) -> Option<serde_json::Value> {
    let decoded: serde_json::Value = serde_json::from_slice(content).ok()?;
    (decoded["isGlobalStylesUserThemeJSON"] == serde_json::Value::Bool(true)).then_some(decoded)
}

/// WP_REST_Global_Styles_Revisions_Controller::prepare_item_for_response.
fn prepare_revision(
    theme: Option<&'static wprs_theme::bundled::Bundled>,
    revision: &Row,
    parent_id: i64,
    embed: bool,
) -> Result<Value, RestError> {
    let Some(config) = decoded_user_json(&field(revision, "post_content")) else {
        return unsupported("global styles revisions without user theme.json data");
    };
    let mut data: Vec<(&'static str, Value)> = Vec::new();
    let filled = |name: &str| config.get(name).is_some_and(|v| !php_empty(v));
    if filled("styles") || filled("settings") {
        let raw = user_raw_data(theme, config.clone())?;
        require_no_theme_uris(&raw)?;
        for name in ["settings", "styles"] {
            let value = match raw.get(name) {
                Some(value) if !php_empty(value) => json_value(value),
                _ => empty_object(),
            };
            data.push((name, value));
        }
    }
    let date = |name: &str| crate::posts::rfc3339(&field(revision, name));
    data.push((
        "author",
        Value::Int(Value::String(field(revision, "post_author")).to_int()),
    ));
    data.push(("date", date("post_date")?));
    data.push(("date_gmt", date("post_date_gmt")?));
    data.push(("id", Value::Int(post_id(revision))));
    data.push(("modified", date("post_modified")?));
    data.push(("modified_gmt", date("post_modified_gmt")?));
    data.push(("parent", Value::Int(parent_id)));
    let item = assoc(data);
    Ok(if embed {
        crate::embed_view(
            item,
            &[("author", &[]), ("date", &[]), ("id", &[]), ("parent", &[])],
        )
    } else {
        item
    })
}

/// WP_REST_Revisions_Controller::get_item for global styles revisions.
pub(crate) fn get_revision<C: RestContext + 'static>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let parent = match revisions_parent(ctx, matched)? {
        Ok(parent) => parent,
        Err(error) => return Ok(Err(error)),
    };
    let id = Value::String(matched.param("id").unwrap_or_default().to_vec()).to_int();
    let revision = if id > 0 { get_post(ctx, id)? } else { None };
    let Some(revision) = revision.filter(|r| field(r, "post_type") == b"revision") else {
        return Ok(Err(RestErrorResponse {
            code: "rest_post_invalid_id",
            message: "Invalid revision ID.",
            status: 404,
        }));
    };
    let parent_id = post_id(&parent);
    if Value::String(field(&revision, "post_parent")).to_int() != parent_id {
        return unsupported("global styles revisions of another parent");
    }
    require_unhooked(ctx, "rest_prepare_wp_global_styles")?;
    let (_, theme) = current_theme(ctx)?;
    let context = context(q)?.unwrap_or_else(|| b"view".to_vec());
    let item = prepare_revision(theme, &revision, parent_id, context == b"embed")?;
    Ok(Ok(RestResponse::new(item)))
}

/// WP_REST_Global_Styles_Revisions_Controller::get_items.
pub(crate) fn get_revisions<C: RestContext + 'static>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    let parent = match revisions_parent(ctx, matched)? {
        Ok(parent) => parent,
        Err(error) => return Ok(Err(error)),
    };
    if decoded_user_json(&field(&parent, "post_content")).is_none() {
        return Ok(Err(RestErrorResponse {
            code: "rest_global_styles_not_found",
            message: "Cannot find user global styles revisions.",
            status: 404,
        }));
    }
    require_unhooked(ctx, "rest_prepare_wp_global_styles")?;
    crate::revisions::require_revision_defaults(ctx, &crate::posts::WP_GLOBAL_STYLES)?;
    let (_, theme) = current_theme(ctx)?;
    let parent_id = post_id(&parent);
    let all = crate::revisions::children(ctx, parent_id)?;
    let total = all.len() as i64;
    let per_page_given = q.raw.get(&Key::from_bytes(b"per_page".to_vec())).is_some();
    // `page` has the collection default 1 (always set, mapped to paged);
    // `per_page` has none, so posts_per_page stays -1 without it.
    let per_page = if per_page_given { q.per_page } else { -1 };
    let page = q.page;
    let revisions: Vec<Row> = if per_page > 0 {
        let start = ((page.max(1) - 1) * per_page) as usize;
        all.into_iter()
            .skip(start)
            .take(per_page as usize)
            .collect()
    } else {
        all
    };
    let max_pages = if per_page > 0 {
        (total + per_page - 1) / per_page
    } else {
        i64::from(total > 0)
    };
    if total > 0 && page > max_pages {
        return Ok(Err(RestErrorResponse {
            code: "rest_revision_invalid_page_number",
            message: "The page number requested is larger than the number of pages available.",
            status: 400,
        }));
    }
    let context = context(q)?.unwrap_or_else(|| b"view".to_vec());
    // filter_response_by_context: the revisions schema merged with the
    // global styles one keeps author, date, id and parent for embed.
    let embed = context == b"embed";
    let mut items = Vec::new();
    for revision in &revisions {
        items.push(prepare_revision(theme, revision, parent_id, embed)?);
    }
    let mut response = RestResponse::new(list(items));
    response.header("X-WP-Total", total.to_string(), true);
    response.header("X-WP-TotalPages", max_pages.to_string(), true);
    let route = format!("wp/v2/global-styles/{parent_id}/revisions");
    crate::pagination_links(ctx, &mut response, q, route.as_bytes(), page, max_pages)?;
    Ok(Ok(response))
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{EDITABLE, Handler, READABLE};
    vec![
        Handler::new(
            r#"/wp/v2/global-styles/themes/(?P<stylesheet>[\/\s%\w\.\(\)\[\]\@_\-]+)/variations"#,
            READABLE,
            |ctx, c| get_theme_items(ctx, c.matched),
        ),
        Handler::new(
            r#"/wp/v2/global-styles/themes/(?P<stylesheet>[^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)"#,
            READABLE,
            |ctx, c| get_theme_item(ctx, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/global-styles/(?P<id>[\/\d+]+)",
            READABLE,
            |ctx, c| get_item(ctx, c.matched, c.query),
        ),
        Handler::new(
            r"/wp/v2/global-styles/(?P<id>[\/\d+]+)",
            EDITABLE,
            |ctx, c| update_item(ctx, c.matched, c.args),
        ),
        Handler::new(REVISIONS, READABLE, |ctx, c| {
            get_revisions(ctx, c.matched, c.query)
        }),
        Handler::new(
            r"/wp/v2/global-styles/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| get_revision(ctx, c.matched, c.query),
        ),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{EDITABLE, Permission, READABLE};
    vec![
        Permission::new(
            r#"/wp/v2/global-styles/themes/(?P<stylesheet>[\/\s%\w\.\(\)\[\]\@_\-]+)/variations"#,
            READABLE,
            |ctx, _| theme_permission(ctx),
        ),
        Permission::new(
            r#"/wp/v2/global-styles/themes/(?P<stylesheet>[^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)"#,
            READABLE,
            |ctx, _| theme_permission(ctx),
        ),
        Permission::new(
            r"/wp/v2/global-styles/(?P<id>[\/\d+]+)",
            READABLE,
            |ctx, c| item_permission(ctx, c.matched, c.query),
        ),
        Permission::new(
            r"/wp/v2/global-styles/(?P<id>[\/\d+]+)",
            EDITABLE,
            |ctx, c| update_permission(ctx, c.matched),
        ),
        Permission::new(REVISIONS, READABLE, |ctx, c| {
            revisions_permission(ctx, c.matched)
        }),
        Permission::new(
            r"/wp/v2/global-styles/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)",
            READABLE,
            |ctx, c| revisions_permission(ctx, c.matched),
        ),
    ]
}
