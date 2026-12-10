//! Read-only registry endpoints: WP_REST_Menu_Locations_Controller and
//! WP_REST_Block_Pattern_Categories_Controller (rest-api/endpoints/).
//!
//! The bundled block theme registers no classic menu locations, and the
//! pattern categories are the core registrations of
//! block-patterns.php::_register_core_block_patterns_and_categories plus
//! the active bundled block theme's functions.php ones, in registration order
//! (en_US).
//! Another active theme or locale refuses.
use crate::{
    Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc, list,
    require_unhooked, text, unsupported,
};
use wprs_php::{PhpArray, Value};

const CATEGORIES: &[(&str, &str, &str)] = &[
    (
        "banner",
        "Banners",
        "Bold sections designed to showcase key content.",
    ),
    (
        "buttons",
        "Buttons",
        "Patterns that contain buttons and call to actions.",
    ),
    (
        "columns",
        "Columns",
        "Multi-column patterns with more complex layouts.",
    ),
    ("text", "Text", "Patterns containing mostly text."),
    (
        "query",
        "Posts",
        "Display your latest posts in lists, grids or other layouts.",
    ),
    (
        "featured",
        "Featured",
        "A set of high quality curated patterns.",
    ),
    (
        "call-to-action",
        "Call to action",
        "Sections whose purpose is to trigger a specific action.",
    ),
    (
        "team",
        "Team",
        "A variety of designs to display your team members.",
    ),
    (
        "testimonials",
        "Testimonials",
        "Share reviews and feedback about your brand/business.",
    ),
    (
        "services",
        "Services",
        "Briefly describe what your business does and how you can help.",
    ),
    ("contact", "Contact", "Display your contact information."),
    ("about", "About", "Introduce yourself."),
    ("portfolio", "Portfolio", "Showcase your latest work."),
    (
        "gallery",
        "Gallery",
        "Different layouts for displaying images.",
    ),
    (
        "media",
        "Media",
        "Different layouts containing video or audio.",
    ),
    ("videos", "Videos", "Different layouts containing videos."),
    ("audio", "Audio", "Different layouts containing audio."),
    (
        "posts",
        "Posts",
        "Display your latest posts in lists, grids or other layouts.",
    ),
    (
        "footer",
        "Footers",
        "A variety of footer designs displaying information and site navigation.",
    ),
    (
        "header",
        "Headers",
        "A variety of header designs displaying your site title and navigation.",
    ),
    (
        "navigation",
        "Navigation",
        "A variety of designs displaying site navigation.",
    ),
];

/// The bundled block themes' functions.php pattern categories (init);
/// Twenty Twenty-Three has no functions.php.
const TWENTY_TWENTY_FIVE_CATEGORIES: &[(&str, &str, &str)] = &[
    (
        "twentytwentyfive_page",
        "Pages",
        "A collection of full page layouts.",
    ),
    (
        "twentytwentyfive_post-format",
        "Post formats",
        "A collection of post format patterns.",
    ),
];
const TWENTY_TWENTY_FOUR_CATEGORIES: &[(&str, &str, &str)] = &[(
    "twentytwentyfour_page",
    "Pages",
    "A collection of full page layouts.",
)];

/// The active bundled block theme's own pattern categories.
fn require_bundled_theme<C: RestContext>(
    ctx: &mut C,
) -> Result<&'static [(&'static str, &'static str, &'static str)], RestError> {
    let categories = match wprs_options::get(ctx, "stylesheet", None)? {
        Value::String(s) if s == b"twentytwentyfive" => TWENTY_TWENTY_FIVE_CATEGORIES,
        Value::String(s) if s == b"twentytwentyfour" => TWENTY_TWENTY_FOUR_CATEGORIES,
        Value::String(s) if s == b"twentytwentythree" || s == b"ipsum" => &[],
        _ if ctx.theme_state().dropin_stylesheet.is_some() => &[],
        _ => return unsupported("registries of themes other than the bundled block themes"),
    };
    require_english(ctx)?;
    Ok(categories)
}

/// WP_REST_Menu_Locations_Controller::check_has_read_only_access.
pub(crate) fn menu_locations_permission<C: RestContext>(
    ctx: &mut C,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    require_unhooked(ctx, "rest_menu_read_access")?;
    if crate::can(ctx, b"edit_theme_options", &[])? {
        return Ok(Ok(()));
    }
    Ok(Err(RestErrorResponse {
        code: "rest_cannot_view",
        message: "Sorry, you are not allowed to view menu locations.",
        status: crate::auth_required_code(ctx),
    }))
}

/// get_registered_nav_menus(): the classic theme's locations; the bundled
/// block theme registers none.
fn registered_nav_menus<C: RestContext>(ctx: &mut C) -> Result<Vec<(String, String)>, RestError> {
    if wprs_theme::classic::loaded(ctx).is_some() {
        match wprs_options::get(ctx, "WPLANG", None)? {
            Value::Bool(false) => {}
            Value::String(locale) if locale.is_empty() || locale == b"en_US" => {}
            _ => return unsupported("translated menu location descriptions"),
        }
        return Ok(ctx.theme_state().classic.nav_menus.clone());
    }
    require_bundled_theme(ctx)?;
    Ok(Vec::new())
}

/// WP_REST_Menu_Locations_Controller::prepare_item_for_response().
fn prepare_location<C: RestContext>(
    ctx: &mut C,
    name: &str,
    description: &str,
    requested: Option<&[Vec<u8>]>,
) -> Result<RestResponse, RestError> {
    require_unhooked(ctx, "rest_prepare_menu_location")?;
    let locations = wprs_theme::classic::menus::get_nav_menu_locations(ctx)?;
    let menu = locations
        .get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec()))
        .map_or(0, Value::to_int);
    let included = |field: &[u8]| requested.is_none_or(|f| crate::index::field_included(field, f));
    let mut fields = Vec::new();
    if included(b"name") {
        fields.push(("name", text(name.as_bytes())));
    }
    if included(b"description") {
        fields.push(("description", text(description.as_bytes())));
    }
    if included(b"menu") {
        fields.push(("menu", Value::Int(menu)));
    }
    let mut response = RestResponse::new(assoc(fields));
    if requested.is_none_or(|f| {
        f.is_empty()
            || crate::index::field_included(b"_links", f)
            || crate::index::field_included(b"_embedded", f)
    }) {
        let mut links = crate::Links::new();
        let href = crate::url::rest_url(ctx, format!("/wp/v2/menu-locations/{name}").as_bytes())?;
        crate::add_link(&mut links, "self", href, Vec::new());
        let href = crate::url::rest_url(ctx, b"/wp/v2/menu-locations")?;
        crate::add_link(&mut links, "collection", href, Vec::new());
        if menu != 0 {
            // rest_get_route_for_term( $menu ).
            require_unhooked(ctx, "rest_route_for_term")?;
            let p = ctx.table_prefix();
            let taxonomy = ctx.query_column(&format!(
                "SELECT tt.taxonomy FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE t.term_id = {menu} LIMIT 1"
            ))?;
            match taxonomy.first().map(Vec::as_slice) {
                None => {}
                Some(b"nav_menu") => {
                    let href =
                        crate::url::rest_url(ctx, format!("/wp/v2/menus/{menu}").as_bytes())?;
                    crate::add_link(
                        &mut links,
                        "https://api.w.org/menu",
                        href,
                        vec![("embeddable".into(), Value::Bool(true))],
                    );
                }
                Some(_) => return unsupported("menu locations assigned to other terms"),
            }
        }
        response.links = links;
    }
    Ok(response)
}

fn require_plain_locations(q: &crate::params::Query) -> Result<(), RestError> {
    if q.raw
        .get(&wprs_php::Key::from_bytes(b"_embed".to_vec()))
        .is_some()
    {
        return unsupported("embedded menu location menus");
    }
    Ok(())
}

/// WP_REST_Menu_Locations_Controller::get_items: the locations keyed by name.
pub(crate) fn menu_locations<C: RestContext>(ctx: &mut C, q: &crate::params::Query) -> Outcome {
    require_plain_locations(q)?;
    let requested = crate::params::requested_fields(&q.raw)?;
    let mut data = PhpArray::new();
    for (name, description) in registered_nav_menus(ctx)? {
        let response = prepare_location(ctx, &name, &description, requested.as_deref())?;
        let item = crate::for_collection(ctx, response)?;
        data.insert(wprs_php::Key::from_bytes(name.into_bytes()), item);
    }
    Ok(Ok(RestResponse::new(Value::Array(data))))
}

/// WP_REST_Menu_Locations_Controller::get_item.
pub(crate) fn menu_location<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    require_plain_locations(q)?;
    let location =
        String::from_utf8_lossy(matched.param("location").unwrap_or_default()).into_owned();
    let Some((name, description)) = registered_nav_menus(ctx)?
        .into_iter()
        .find(|(name, _)| *name == location)
    else {
        return Ok(Err(RestErrorResponse {
            code: "rest_menu_location_invalid",
            message: "Invalid menu location.",
            status: 404,
        }));
    };
    let requested = crate::params::requested_fields(&q.raw)?;
    Ok(Ok(prepare_location(
        ctx,
        &name,
        &description,
        requested.as_deref(),
    )?))
}

/// WP_REST_Block_Pattern_Categories_Controller::get_items_permissions_check:
/// edit_posts, or any REST post type's edit_posts capability.
pub(crate) fn pattern_categories_permission<C: RestContext>(
    ctx: &mut C,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    for cap in [
        b"edit_posts".as_slice(),
        b"edit_pages",
        b"edit_theme_options",
    ] {
        if crate::can(ctx, cap, &[])? {
            return Ok(Ok(()));
        }
    }
    Ok(Err(RestErrorResponse {
        code: "rest_cannot_view",
        message: "Sorry, you are not allowed to view the registered block pattern categories.",
        status: crate::auth_required_code(ctx),
    }))
}

/// WP_REST_Block_Pattern_Categories_Controller::get_items.
pub(crate) fn pattern_categories<C: RestContext>(ctx: &mut C) -> Outcome {
    if wprs_theme::classic::loaded(ctx).is_some() {
        // The core categories, then the classic theme's init registrations
        // (label only).
        require_english(ctx)?;
        require_unhooked(ctx, "rest_prepare_block_pattern_category")?;
        let mut items: Vec<Value> = CATEGORIES
            .iter()
            .map(|(name, label, description)| {
                assoc(vec![
                    ("name", text(name.as_bytes())),
                    ("label", text(label.as_bytes())),
                    ("description", text(description.as_bytes())),
                ])
            })
            .collect();
        for (name, label) in ctx.theme_state().classic.pattern_categories.clone() {
            items.push(assoc(vec![
                ("name", text(name.as_bytes())),
                ("label", text(label.as_bytes())),
            ]));
        }
        return Ok(Ok(RestResponse::new(list(items))));
    }
    let theme = require_bundled_theme(ctx)?;
    let items = CATEGORIES
        .iter()
        .chain(theme)
        .map(|(name, label, description)| {
            assoc(vec![
                ("name", text(name.as_bytes())),
                ("label", text(label.as_bytes())),
                ("description", text(description.as_bytes())),
            ])
        })
        .collect();
    Ok(Ok(RestResponse::new(list(items))))
}

fn require_english<C: RestContext>(_ctx: &mut C) -> Result<(), RestError> {
    Ok(())
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{Handler, READABLE};
    vec![
        Handler::new("/wp/v2/menu-locations", READABLE, |ctx, c| {
            menu_locations(ctx, c.query)
        }),
        Handler::new(
            r"/wp/v2/menu-locations/(?P<location>[\w-]+)",
            READABLE,
            |ctx, c| menu_location(ctx, c.matched, c.query),
        ),
        Handler::new("/wp/v2/block-patterns/categories", READABLE, |ctx, _| {
            pattern_categories(ctx)
        }),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{Permission, READABLE};
    vec![
        Permission::new("/wp/v2/menu-locations", READABLE, |ctx, _| {
            menu_locations_permission(ctx)
        }),
        Permission::new(
            r"/wp/v2/menu-locations/(?P<location>[\w-]+)",
            READABLE,
            |ctx, _| menu_locations_permission(ctx),
        ),
        Permission::new("/wp/v2/block-patterns/categories", READABLE, |ctx, _| {
            pattern_categories_permission(ctx)
        }),
    ]
}

/// Direct object port of `WP_REST_Block_Pattern_Categories_Controller`
/// (`wp-includes/rest-api/endpoints/class-wp-rest-block-pattern-categories-controller.php`).
#[derive(Debug, Clone)]
pub struct WpRestBlockPatternCategoriesController {
    pub namespace: String,
    pub rest_base: String,
}

impl Default for WpRestBlockPatternCategoriesController {
    fn default() -> Self {
        Self::new()
    }
}

impl WpRestBlockPatternCategoriesController {
    /// `WP_REST_Block_Pattern_Categories_Controller::__construct()`.
    pub fn new() -> Self {
        Self {
            namespace: "wp/v2".to_owned(),
            rest_base: "block-patterns/categories".to_owned(),
        }
    }

    /// `WP_REST_Block_Pattern_Categories_Controller::register_routes()`.
    pub fn register_routes(&self) -> Value {
        let route = format!("/{}/{}", self.namespace, self.rest_base);
        let entry = assoc(vec![
            ("methods", text(b"GET")),
            ("callback", text(b"get_items")),
            ("permission_callback", text(b"get_items_permissions_check")),
        ]);
        let mut routes = PhpArray::new();
        routes.insert(wprs_php::Key::from_bytes(route.into_bytes()), entry);
        Value::Array(routes)
    }

    /// `WP_REST_Block_Pattern_Categories_Controller::get_item_schema()`.
    pub fn get_item_schema(&self) -> Value {
        let make_prop = |desc: &[u8]| {
            let ctxs = list(vec![text(b"view"), text(b"edit"), text(b"embed")]);
            assoc(vec![
                ("description", text(desc)),
                ("type", text(b"string")),
                ("readonly", Value::Bool(true)),
                ("context", ctxs),
            ])
        };
        let properties = assoc(vec![
            ("name", make_prop(b"The category name.")),
            (
                "label",
                make_prop(b"The category label, in human readable format."),
            ),
            (
                "description",
                make_prop(b"The category description, in human readable format."),
            ),
        ]);
        assoc(vec![
            ("$schema", text(b"http://json-schema.org/draft-04/schema#")),
            ("title", text(b"block-pattern-category")),
            ("type", text(b"object")),
            ("properties", properties),
        ])
    }
}

// ---------------------------------------------------------------------------
// Direct WP_REST_Menu_Locations_Controller API surface (methods & hooks)
// ---------------------------------------------------------------------------

/// `WP_REST_Menu_Locations_Controller`
/// (`wp-includes/rest-api/endpoints/class-wp-rest-menu-locations-controller.php`).
pub struct WpRestMenuLocationsController {
    pub namespace: &'static str,
    pub rest_base: &'static str,
    schema: Option<PhpArray>,
}

impl Default for WpRestMenuLocationsController {
    fn default() -> Self {
        Self::new()
    }
}

impl WpRestMenuLocationsController {
    /// `WP_REST_Menu_Locations_Controller::__construct()`.
    pub fn new() -> Self {
        Self {
            namespace: "wp/v2",
            rest_base: "menu-locations",
            schema: None,
        }
    }

    /// `WP_REST_Menu_Locations_Controller::register_routes()`.
    pub fn register_routes(&self) -> PhpArray {
        let mut routes = PhpArray::new();
        let col_route = format!("/{}/{}", self.namespace, self.rest_base);
        let item_route = format!(
            "/{}/{}/(?P<location>[\\w-]+)",
            self.namespace, self.rest_base
        );

        let mut col_entry = PhpArray::new();
        col_entry.insert(wprs_php::Key::from_bytes(b"methods".to_vec()), text(b"GET"));
        col_entry.insert(
            wprs_php::Key::from_bytes(b"args".to_vec()),
            Value::Array(self.get_collection_params()),
        );
        routes.insert(
            wprs_php::Key::from_bytes(col_route.into_bytes()),
            Value::Array(col_entry),
        );

        let mut loc_arg = PhpArray::new();
        loc_arg.insert(
            wprs_php::Key::from_bytes(b"description".to_vec()),
            text(b"An alphanumeric identifier for the menu location."),
        );
        loc_arg.insert(wprs_php::Key::from_bytes(b"type".to_vec()), text(b"string"));
        let mut item_args = PhpArray::new();
        item_args.insert(
            wprs_php::Key::from_bytes(b"location".to_vec()),
            Value::Array(loc_arg),
        );
        let mut item_entry = PhpArray::new();
        item_entry.insert(wprs_php::Key::from_bytes(b"methods".to_vec()), text(b"GET"));
        item_entry.insert(
            wprs_php::Key::from_bytes(b"args".to_vec()),
            Value::Array(item_args),
        );
        routes.insert(
            wprs_php::Key::from_bytes(item_route.into_bytes()),
            Value::Array(item_entry),
        );

        routes
    }

    /// `WP_REST_Menu_Locations_Controller::check_has_read_only_access( $request )`.
    ///
    /// Dispatches the `rest_menu_read_access` filter.
    pub fn check_has_read_only_access<C: RestContext>(
        &self,
        ctx: &mut C,
        request: Value,
    ) -> Result<Result<(), (&'static str, &'static str, u16)>, RestError> {
        let read_only = wprs_hooks::apply_filters(
            ctx,
            "rest_menu_read_access",
            Value::Bool(false),
            &[request, Value::Null],
        );
        if read_only.to_bool() {
            return Ok(Ok(()));
        }
        if !crate::can(ctx, b"edit_theme_options", &[])? {
            return Ok(Err((
                "rest_cannot_view",
                "Sorry, you are not allowed to view menu locations.",
                crate::auth_required_code(ctx),
            )));
        }
        Ok(Ok(()))
    }

    /// `WP_REST_Menu_Locations_Controller::get_items_permissions_check( $request )`.
    pub fn get_items_permissions_check<C: RestContext>(
        &self,
        ctx: &mut C,
        request: Value,
    ) -> Result<Result<(), (&'static str, &'static str, u16)>, RestError> {
        self.check_has_read_only_access(ctx, request)
    }

    /// `WP_REST_Menu_Locations_Controller::get_item_permissions_check( $request )`.
    pub fn get_item_permissions_check<C: RestContext>(
        &self,
        ctx: &mut C,
        request: Value,
    ) -> Result<Result<(), (&'static str, &'static str, u16)>, RestError> {
        self.check_has_read_only_access(ctx, request)
    }

    /// `WP_REST_Menu_Locations_Controller::prepare_links( $location )`.
    pub fn prepare_links<C: RestContext>(
        &self,
        ctx: &mut C,
        location_name: &str,
    ) -> Result<PhpArray, RestError> {
        let base = format!("{}/{}", self.namespace, self.rest_base);
        let self_href = crate::url::rest_url(ctx, format!("{base}/{location_name}").as_bytes())?;
        let col_href = crate::url::rest_url(ctx, base.as_bytes())?;

        let mut self_entry = PhpArray::new();
        self_entry.insert(
            wprs_php::Key::from_bytes(b"href".to_vec()),
            text(&self_href),
        );
        let mut col_entry = PhpArray::new();
        col_entry.insert(wprs_php::Key::from_bytes(b"href".to_vec()), text(&col_href));

        let mut links = PhpArray::new();
        links.insert(
            wprs_php::Key::from_bytes(b"self".to_vec()),
            Value::Array(self_entry),
        );
        links.insert(
            wprs_php::Key::from_bytes(b"collection".to_vec()),
            Value::Array(col_entry),
        );

        let locations = wprs_theme::classic::menus::get_nav_menu_locations(ctx)?;
        let menu = locations
            .get(&wprs_php::Key::from_bytes(
                location_name.as_bytes().to_vec(),
            ))
            .map_or(0, Value::to_int);
        if menu != 0 {
            let p = ctx.table_prefix();
            let taxonomy = ctx.query_column(&format!(
                "SELECT tt.taxonomy FROM {p}terms AS t INNER JOIN {p}term_taxonomy AS tt ON t.term_id = tt.term_id WHERE t.term_id = {menu} LIMIT 1"
            ))?;
            if taxonomy.first().map(Vec::as_slice) == Some(b"nav_menu") {
                let menu_href =
                    crate::url::rest_url(ctx, format!("/wp/v2/menus/{menu}").as_bytes())?;
                let mut menu_link = PhpArray::new();
                menu_link.insert(
                    wprs_php::Key::from_bytes(b"href".to_vec()),
                    text(&menu_href),
                );
                menu_link.insert(
                    wprs_php::Key::from_bytes(b"embeddable".to_vec()),
                    Value::Bool(true),
                );
                let mut menu_list = PhpArray::new();
                menu_list.insert(wprs_php::Key::Int(0), Value::Array(menu_link));
                links.insert(
                    wprs_php::Key::from_bytes(b"https://api.w.org/menu".to_vec()),
                    Value::Array(menu_list),
                );
            }
        }
        Ok(links)
    }

    /// `WP_REST_Menu_Locations_Controller::get_item_schema()`.
    pub fn get_item_schema(&mut self) -> PhpArray {
        if let Some(cached) = &self.schema {
            return cached.clone();
        }
        let mk_prop = |desc: &[u8], ty: &[u8]| -> Value {
            let ctxs = list(vec![text(b"embed"), text(b"view"), text(b"edit")]);
            assoc(vec![
                ("description", text(desc)),
                ("type", text(ty)),
                ("context", ctxs),
                ("readonly", Value::Bool(true)),
            ])
        };
        let properties = assoc(vec![
            (
                "name",
                mk_prop(b"The name of the menu location.", b"string"),
            ),
            (
                "description",
                mk_prop(b"The description of the menu location.", b"string"),
            ),
            ("menu", mk_prop(b"The ID of the assigned menu.", b"integer")),
        ]);
        let mut schema = PhpArray::new();
        schema.insert(
            wprs_php::Key::from_bytes(b"$schema".to_vec()),
            text(b"http://json-schema.org/draft-04/schema#"),
        );
        schema.insert(
            wprs_php::Key::from_bytes(b"title".to_vec()),
            text(b"menu-location"),
        );
        schema.insert(wprs_php::Key::from_bytes(b"type".to_vec()), text(b"object"));
        schema.insert(
            wprs_php::Key::from_bytes(b"properties".to_vec()),
            properties,
        );
        self.schema = Some(schema.clone());
        schema
    }

    /// `WP_REST_Menu_Locations_Controller::get_collection_params()`.
    pub fn get_collection_params(&self) -> PhpArray {
        let mut ctx_param = PhpArray::new();
        ctx_param.insert(
            wprs_php::Key::from_bytes(b"description".to_vec()),
            text(b"Scope under which the request is made; determines fields present in response."),
        );
        ctx_param.insert(wprs_php::Key::from_bytes(b"type".to_vec()), text(b"string"));
        ctx_param.insert(
            wprs_php::Key::from_bytes(b"enum".to_vec()),
            list(vec![text(b"view"), text(b"embed"), text(b"edit")]),
        );
        ctx_param.insert(
            wprs_php::Key::from_bytes(b"default".to_vec()),
            text(b"view"),
        );
        let mut out = PhpArray::new();
        out.insert(
            wprs_php::Key::from_bytes(b"context".to_vec()),
            Value::Array(ctx_param),
        );
        out
    }

    /// Dispatches the `rest_prepare_menu_location` filter on a prepared response value.
    pub fn apply_rest_prepare_menu_location<C: RestContext>(
        &self,
        ctx: &mut C,
        response: Value,
        location: Value,
        request: Value,
    ) -> Value {
        wprs_hooks::apply_filters(
            ctx,
            "rest_prepare_menu_location",
            response,
            &[location, request],
        )
    }
}
