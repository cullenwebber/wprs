//! WP_REST_Request::has_valid_params/sanitize_params for the ported routes'
//! registered arguments, plus rest_filter_response_fields (`_fields`).
//!
//! Only `page`, `per_page` and `context=view` are ported among registered
//! arguments; a request carrying any other registered argument is refused
//! explicitly. Unregistered arguments are ignored as in PHP, except the
//! server-level `_envelope`, `_jsonp`, `_method`, `_wpnonce` and `_pretty`,
//! which are not ported. `_locale=user` (sent by apiFetch on every editor
//! request) is ported for users whose locale is the site locale.
use crate::{RestError, RestResponse, assoc, text, unsupported};
use wprs_php::{Key, PhpArray, Value};

#[derive(Clone, Copy)]
pub(crate) enum Arg {
    Int {
        min: Option<i64>,
        max: Option<i64>,
    },
    Context,
    /// The terms controller's integer `post` filter.
    PostId,
    /// The comments controller's `post` array of integers.
    PostIds,
    /// An array of integers (include, exclude, author, ...).
    IntArray,
    /// A string enum.
    Enum(&'static [&'static str]),
    /// The `search` string (sanitize_text_field runs in the controller).
    Search,
    Statuses,
    /// A plain `string` argument without a sanitize callback.
    Str,
    /// The themes controller's `status` (an array of active/inactive).
    ThemeStatuses,
    /// The attachments controller's `status` (inherit, private, trash).
    MediaStatuses,
    /// The comments controller's `status` (`@since 7.2.0`: array or comma-separated list).
    CommentStatuses,
    /// A `boolean` schema argument (rest_is_boolean / rest_sanitize_boolean).
    Bool,
    /// The posts controller's `slug` (wp_parse_slug_list).
    Slugs,
    /// An array-of-strings argument without a sanitize callback (wp_parse_list).
    Strings,
    /// The attachments controller's `media_type`: an array whose items are
    /// one of get_media_types()' keys.
    MediaTypes,
    /// A taxonomy filter (`categories`, `tags_exclude`, ...): a term-ID
    /// list or the object form (`terms`, `include_children`, `operator`).
    Terms,
    /// A string argument with the sanitize_key sanitize callback.
    Key,
    /// A `string` argument with `format: date-time` (rest_parse_date), as
    /// the before/after collection filters register it.
    DateTime,
    /// The search controller's `subtype` (sanitize_subtypes).
    Subtypes,
    /// `format`: unique items from get_post_format_slugs().
    Formats,
    /// An array of strings from a fixed enum.
    EnumList(&'static [&'static str]),
    /// `has_published_posts`: type [boolean, array] with REST post type
    /// items (rest_get_best_type_for_value tries boolean first).
    PublishedPosts,
    /// A `string` argument with `format: email`: is_email validation, then
    /// sanitize_text_field.
    Email,
    /// The block directory's `context`: the only enum value is `view`.
    ContextView,
    /// A `string` schema argument: an array value is rest_invalid_type.
    Text,
    /// A `string` schema argument with `minLength: 1`.
    TextMin1,
    /// The icons controller's `collection`: a string with the pattern
    /// `^[a-z0-9]([a-z0-9_-]*[a-z0-9])?$`.
    IconSlug,
    PluginPath,
    PluginSlug,
    PluginStatus,
    /// An argument registered without a type or validation callback
    /// (the index routes' `context` and `namespace`): any string.
    Free,
    /// An argument whose only callback is a total sanitizer (absint): no
    /// value is ever invalid.
    Ignored,
    /// A `type: object` schema argument (rest_is_object): '' or an array.
    Object,
    /// The abilities list `meta`: an object whose `annotations` object holds
    /// the nullable booleans readonly, destructive and idempotent.
    AbilityMeta,
    Unported,
}
use Arg::{Context, Enum, Int, IntArray, PostId, PostIds, Search, Unported};

const ICON_SLUG_PATTERN: &str = "^[a-z0-9]([a-z0-9_-]*[a-z0-9])?$";

/// GET arguments for controllers with route-specific validation.
/// List path arguments when a query parameter can override the capture.
fn gated_args(route: &str) -> Option<Vec<(&'static str, Arg)>> {
    Some(match route {
        // url and format have a type but no callbacks (sanitize stage);
        // maxwidth and maxheight only sanitize through absint.
        crate::oembed::PROXY => vec![
            ("url", Arg::Text),
            ("format", Enum(&["json", "xml"])),
            ("maxwidth", Arg::Ignored),
            ("maxheight", Arg::Ignored),
            ("discover", Arg::Bool),
        ],
        // The widget type id is the URL's (required string). instance is an
        // object schema; form_data only sanitizes through wp_parse_str, which
        // casts any value to string, so no value is ever invalid.
        r#"/wp/v2/widget-types/(?P<id>[a-zA-Z0-9_-]+)/encode"# => {
            vec![("instance", Arg::Object), ("form_data", Arg::Ignored)]
        }
        r#"/wp/v2/widget-types/(?P<id>[a-zA-Z0-9_-]+)/render"# => vec![("instance", Arg::Object)],
        crate::application_passwords::COLLECTION
        | crate::application_passwords::INTROSPECT
        | crate::application_passwords::ITEM => vec![("context", Context)],
        crate::block_renderer::ROUTE => crate::block_renderer::ARGS.to_vec(),
        crate::block_types::COLLECTION | crate::block_types::NAMESPACE => {
            vec![("context", Context), ("namespace", Arg::Text)]
        }
        crate::block_types::ITEM => {
            vec![
                ("context", Context),
                ("name", Arg::Text),
                ("namespace", Arg::Text),
            ]
        }
        crate::icons::ICONS | crate::icons::SCOPED => vec![
            ("context", Context),
            PAGE,
            PER_PAGE,
            ("search", Search),
            ("collection", Arg::IconSlug),
        ],
        crate::icons::ICON => vec![("context", Context), ("name", Arg::Text)],
        crate::icons::COLLECTIONS => vec![("context", Context), PAGE, PER_PAGE, ("search", Search)],
        crate::icons::COLLECTION => vec![("context", Context), ("slug", Arg::Text)],
        "/wp/v2/block-directory/search" => {
            vec![
                ("context", Arg::ContextView),
                PAGE,
                PER_PAGE,
                ("term", Arg::TextMin1),
            ]
        }
        // per_page keeps its 1..100 bounds; search has minLength 1; the added
        // arguments carry a type only (sanitize stage).
        "/wp/v2/pattern-directory/patterns" => vec![
            ("context", Context),
            PAGE,
            PER_PAGE,
            ("search", Arg::TextMin1),
            (
                "category",
                Int {
                    min: Some(1),
                    max: None,
                },
            ),
            (
                "keyword",
                Int {
                    min: Some(1),
                    max: None,
                },
            ),
            ("slug", Arg::Strings),
            (
                "offset",
                Int {
                    min: None,
                    max: None,
                },
            ),
            ("order", Enum(&["asc", "desc"])),
            (
                "orderby",
                Enum(&[
                    "author",
                    "date",
                    "id",
                    "include",
                    "modified",
                    "parent",
                    "relevance",
                    "slug",
                    "include_slugs",
                    "title",
                    "favorite_count",
                ]),
            ),
        ],
        // page and per_page carry no callbacks (sanitize stage); category and
        // namespace validate as strings then sanitize_key. meta is an object
        // schema (sanitize stage); a malformed nested value is Unsupported.
        "/wp-abilities/v1/abilities" => vec![
            ("context", Context),
            PAGE,
            PER_PAGE,
            ("category", Arg::Key),
            ("namespace", Arg::Key),
            ("meta", Arg::AbilityMeta),
        ],
        "/wp-abilities/v1/categories" => vec![("context", Context), PAGE, PER_PAGE],
        // The item route registers the slug only (a URL parameter).
        r#"/wp-abilities/v1/categories/(?P<slug>[a-z0-9]+(?:-[a-z0-9]+)*)"# => vec![],
        _ => return None,
    })
}

const POST_ORDERBY: &[&str] = &[
    "author",
    "date",
    "id",
    "include",
    "modified",
    "parent",
    "relevance",
    "slug",
    "include_slugs",
    "title",
];
const PAGE_ORDERBY: &[&str] = &[
    "author",
    "date",
    "id",
    "include",
    "modified",
    "parent",
    "relevance",
    "slug",
    "include_slugs",
    "title",
    "menu_order",
];

const PAGE: (&str, Arg) = (
    "page",
    Int {
        min: Some(1),
        max: None,
    },
);
const PER_PAGE: (&str, Arg) = (
    "per_page",
    Int {
        min: Some(1),
        max: Some(100),
    },
);

/// Registered GET arguments, in registration order (validation order).
fn route_args(route: &str) -> Option<Vec<(&'static str, Arg)>> {
    let unported =
        |names: &[&'static str]| names.iter().map(|n| (*n, Unported)).collect::<Vec<_>>();
    if let Some(args) = gated_args(route) {
        return Some(args);
    }
    if let Some(names) = crate::gated::unported_args(route) {
        return Some(unported(names));
    }
    if route == crate::oembed::EMBED {
        // url (required, format uri), format (json/xml), maxwidth (absint).
        return Some(vec![
            ("url", Arg::Str),
            ("format", Enum(&["json", "xml"])),
            (
                "maxwidth",
                Int {
                    min: None,
                    max: None,
                },
            ),
        ]);
    }
    if route == "/wp-block-editor/v1/url-details" {
        // url: required, wp_http_validate_url, sanitize_url (in the handler).
        return Some(vec![("url", Arg::Str)]);
    }
    if route == "/wp/v2/view-config" {
        // The context argument is not registered.
        return Some(vec![("kind", Arg::Str), ("name", Arg::Str)]);
    }
    if route == "/wp/v2/entity-actions" || route == "/wp/v2/entity-fields" {
        return Some(vec![("kind", Arg::TextMin1), ("name", Arg::TextMin1)]);
    }
    if route == "/wp/v2/settings"
        // /batch/v1 registers POST arguments only; nothing validates the
        // query of an OPTIONS request (rest_handle_options_request).
        || route == "/batch/v1"
        || route == "/wp-block-editor/v1/navigation-fallback"
        || route == "/wp/v2/block-patterns/categories"
        || route == "/wp/v2/block-patterns/patterns"
        || route.starts_with("/wp-site-health/v1/tests/")
        || route == "/wp-site-health/v1/directory-sizes"
    {
        // The settings GET endpoint registers no arguments (not even context).
        return Some(Vec::new());
    }
    if route
        == r#"/wp/v2/global-styles/themes/(?P<stylesheet>[\/\s%\w\.\(\)\[\]\@_\-]+)/variations"#
        || route
            == r#"/wp/v2/global-styles/themes/(?P<stylesheet>[^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)"#
    {
        return Some(vec![("stylesheet", Unported)]);
    }
    if route == crate::media_sideload::SIDELOAD_ROUTE
        || route == crate::media_sideload::FINALIZE_ROUTE
        || route == crate::media_sideload::POST_PROCESS_ROUTE
        || route == crate::media_edit::EDIT_ROUTE
    {
        // id, image_size, convert_format and sub_sizes are validated by
        // media_sideload::validate_params; no query arguments are registered.
        return Some(vec![("id", Unported)]);
    }
    if route == crate::global_styles::REVISIONS {
        // get_collection_params without exclude, include, search, order and
        // orderby; the context argument is read raw.
        return Some(vec![
            ("parent", Unported),
            ("context", Arg::Free),
            PAGE,
            PER_PAGE,
            ("offset", Unported),
        ]);
    }
    if route == r"/wp/v2/global-styles/(?P<id>[\/\d+]+)" {
        return Some(vec![("id", Unported)]);
    }
    if route == crate::themes::ITEM {
        // _sanitize_stylesheet_callback runs in the controller.
        return Some(vec![("stylesheet", Arg::Free)]);
    }
    if route == "/wp/v2/templates" || route == "/wp/v2/template-parts" {
        let any_int = Int {
            min: None,
            max: None,
        };
        return Some(vec![
            ("context", Context),
            ("wp_id", any_int),
            ("area", Arg::Str),
            ("post_type", Arg::Str),
        ]);
    }
    if route == "/wp/v2/templates/lookup" || route == "/wp/v2/template-parts/lookup" {
        return Some(vec![
            ("slug", Arg::Str),
            ("is_custom", Arg::Bool),
            ("template_prefix", Arg::Str),
        ]);
    }
    if route == crate::templates::TEMPLATE_REVISIONS || route == crate::templates::PART_REVISIONS {
        // Only the default collection parameters are ported.
        let mut args = vec![("parent", Arg::Free), ("context", Context)];
        args.extend(unported(&[
            "page", "per_page", "search", "exclude", "include", "offset", "order", "orderby",
        ]));
        return Some(args);
    }
    if route == crate::templates::TEMPLATE_REVISION
        || route == crate::templates::PART_REVISION
        || route == crate::templates::TEMPLATE_AUTOSAVE
        || route == crate::templates::PART_AUTOSAVE
    {
        return Some(vec![
            ("parent", Arg::Free),
            ("id", Unported),
            ("context", Context),
        ]);
    }
    if route == crate::templates::TEMPLATES_ITEM
        || route == crate::templates::PARTS_ITEM
        || route == crate::templates::TEMPLATE_AUTOSAVES
        || route == crate::templates::PART_AUTOSAVES
    {
        // `id` is read and sanitized by the handler (_sanitize_template_id).
        return Some(vec![("id", Arg::Free), ("context", Context)]);
    }
    if route == crate::font_families::COLLECTIONS {
        // get_collection_params without search.
        return Some(vec![("context", Context), PAGE, PER_PAGE]);
    }
    if route == crate::font_families::COLLECTION {
        return Some(vec![("slug", Unported), ("context", Context)]);
    }
    if route == crate::themes::COLLECTION {
        // get_collection_params registers only `status` (no context).
        return Some(vec![("status", Arg::ThemeStatuses)]);
    }
    if route == "/" {
        return Some(vec![("context", Arg::Free)]);
    }
    if crate::index::NAMESPACE_ROUTES.contains(&route) {
        return Some(vec![("namespace", Arg::Free), ("context", Arg::Free)]);
    }
    let mut args = vec![("context", Context)];
    match route {
        "/wp/v2/media" => {
            let any_int = Int {
                min: None,
                max: None,
            };
            args.extend([PAGE, PER_PAGE]);
            // Attachment searches also match file names
            // (wp_allow_query_attachment_by_filename).
            args.push(("search", Search));
            args.extend([("after", Arg::DateTime), ("modified_after", Arg::DateTime)]);
            args.extend([("author", IntArray), ("author_exclude", IntArray)]);
            args.extend([
                ("before", Arg::DateTime),
                ("modified_before", Arg::DateTime),
            ]);
            args.extend([("exclude", IntArray), ("include", IntArray)]);
            args.extend(unported(&["search_semantics"]));
            args.push(("offset", any_int));
            args.push(("order", Enum(&["asc", "desc"])));
            args.push(("orderby", Enum(POST_ORDERBY)));
            args.extend([("parent", IntArray), ("parent_exclude", IntArray)]);
            args.extend(unported(&["search_columns"]));
            args.push(("slug", Arg::Slugs));
            args.push(("status", Arg::MediaStatuses));
            args.extend([("media_type", Arg::MediaTypes), ("mime_type", Arg::Strings)]);
        }
        // The posts collection parameters without dates, search, search
        // columns and status; orderby id or include; faces also drop slug.
        crate::font_families::FAMILIES | crate::font_families::FACES => {
            if route == crate::font_families::FACES {
                args.insert(0, ("font_family_id", Unported));
            }
            args.extend([PAGE, PER_PAGE]);
            args.extend([("exclude", IntArray), ("include", IntArray)]);
            args.extend(unported(&["search_semantics"]));
            args.push((
                "offset",
                Int {
                    min: None,
                    max: None,
                },
            ));
            args.push(("order", Enum(&["asc", "desc"])));
            args.push(("orderby", Enum(&["id", "include"])));
            if route == crate::font_families::FAMILIES {
                args.push(("slug", Arg::Slugs));
            }
        }
        crate::font_families::FAMILY => {
            args.insert(0, ("id", Unported));
        }
        crate::font_families::FACE => {
            args.insert(0, ("id", Unported));
            args.insert(0, ("font_family_id", Unported));
        }
        crate::menu_items::COLLECTION => {
            // The posts controller's parameters for nav_menu_item (title and
            // editor support, the nav_menu taxonomy), then the menu items
            // controller's menu_order, order and orderby (per_page defaults
            // to 100 in validate).
            let any_int = Int {
                min: None,
                max: None,
            };
            args.extend([PAGE, PER_PAGE, ("search", Search)]);
            args.extend([("after", Arg::DateTime), ("modified_after", Arg::DateTime)]);
            args.extend([
                ("before", Arg::DateTime),
                ("modified_before", Arg::DateTime),
            ]);
            args.extend([("exclude", IntArray), ("include", IntArray)]);
            args.push(("search_semantics", Enum(&["exact"])));
            args.push(("offset", any_int));
            args.push(("order", Enum(&["asc", "desc"])));
            args.push(("orderby", Enum(PAGE_ORDERBY)));
            args.push((
                "search_columns",
                Arg::EnumList(&["post_title", "post_content", "post_excerpt"]),
            ));
            args.push(("slug", Arg::Slugs));
            args.push(("status", Arg::Statuses));
            args.push(("tax_relation", Enum(&["AND", "OR"])));
            args.extend([("menus", Arg::Terms), ("menus_exclude", Arg::Terms)]);
            args.push(("menu_order", any_int));
        }
        "/wp/v2/posts" | "/wp/v2/pages" | "/wp/v2/blocks" | "/wp/v2/navigation" => {
            args.extend([PAGE, PER_PAGE, ("search", Search)]);
            args.extend([("after", Arg::DateTime), ("modified_after", Arg::DateTime)]);
            if route != "/wp/v2/blocks" && route != "/wp/v2/navigation" {
                args.extend([("author", IntArray), ("author_exclude", IntArray)]);
            }
            args.extend([
                ("before", Arg::DateTime),
                ("modified_before", Arg::DateTime),
            ]);
            args.extend([("exclude", IntArray), ("include", IntArray)]);
            if route == "/wp/v2/pages" {
                args.push((
                    "menu_order",
                    Int {
                        min: None,
                        max: None,
                    },
                ));
            }
            args.push(("search_semantics", Enum(&["exact"])));
            args.push((
                "offset",
                Int {
                    min: None,
                    max: None,
                },
            ));
            args.push(("order", Enum(&["asc", "desc"])));
            args.push((
                "orderby",
                Enum(if route == "/wp/v2/pages" {
                    PAGE_ORDERBY
                } else {
                    POST_ORDERBY
                }),
            ));
            if route == "/wp/v2/pages" {
                args.extend([("parent", IntArray), ("parent_exclude", IntArray)]);
            }
            args.push((
                "search_columns",
                Arg::EnumList(&["post_title", "post_content", "post_excerpt"]),
            ));
            args.push(("slug", Arg::Slugs));
            args.push(("status", Arg::Statuses));
            if route == "/wp/v2/posts" {
                args.push(("tax_relation", Enum(&["AND", "OR"])));
                args.extend([
                    ("categories", Arg::Terms),
                    ("categories_exclude", Arg::Terms),
                    ("tags", Arg::Terms),
                    ("tags_exclude", Arg::Terms),
                    ("sticky", Arg::Bool),
                    ("ignore_sticky", Arg::Bool),
                ]);
                args.push(("format", Arg::Formats));
            }
            if route == "/wp/v2/blocks" {
                args.push(("tax_relation", Enum(&["AND", "OR"])));
                args.extend(unported(&[
                    "wp_pattern_category",
                    "wp_pattern_category_exclude",
                ]));
            }
        }
        "/wp/v2/users" => {
            args.extend([PAGE, PER_PAGE, ("search", Search)]);
            args.extend([("exclude", IntArray), ("include", IntArray)]);
            args.push((
                "offset",
                Int {
                    min: None,
                    max: None,
                },
            ));
            args.push(("order", Enum(&["asc", "desc"])));
            args.push((
                "orderby",
                Enum(&[
                    "id",
                    "include",
                    "name",
                    "registered_date",
                    "slug",
                    "include_slugs",
                    "email",
                    "url",
                ]),
            ));
            args.extend([
                ("slug", Arg::Strings),
                ("roles", Arg::Strings),
                ("capabilities", Arg::Strings),
            ]);
            args.push(("who", Enum(&["authors"])));
            args.push(("has_published_posts", Arg::PublishedPosts));
            args.push((
                "search_columns",
                Arg::EnumList(&["email", "name", "id", "username", "slug"]),
            ));
        }
        "/wp/v2/categories" | "/wp/v2/tags" | "/wp/v2/wp_pattern_category" | "/wp/v2/menus" => {
            let any_int = Int {
                min: None,
                max: None,
            };
            args.extend([PAGE, PER_PAGE, ("search", Search)]);
            args.extend([("exclude", IntArray), ("include", IntArray)]);
            if route != "/wp/v2/categories" {
                args.push(("offset", any_int));
            }
            args.push(("order", Enum(&["asc", "desc"])));
            args.push((
                "orderby",
                Enum(&[
                    "id",
                    "include",
                    "name",
                    "slug",
                    "include_slugs",
                    "term_group",
                    "description",
                    "count",
                ]),
            ));
            args.push(("hide_empty", Arg::Bool));
            if route == "/wp/v2/categories" {
                args.push(("parent", any_int));
            }
            args.push(("post", PostId));
            args.push(("slug", Arg::Strings));
        }
        "/wp/v2/comments" => {
            args.extend([PAGE, PER_PAGE, ("search", Search)]);
            args.push(("after", Arg::DateTime));
            args.extend([("author", IntArray), ("author_exclude", IntArray)]);
            args.push(("author_email", Arg::Email));
            args.push(("before", Arg::DateTime));
            args.extend([("exclude", IntArray), ("include", IntArray)]);
            args.push((
                "offset",
                Int {
                    min: None,
                    max: None,
                },
            ));
            args.push(("order", Enum(&["asc", "desc"])));
            args.push((
                "orderby",
                Enum(&[
                    "date", "date_gmt", "id", "include", "post", "parent", "type",
                ]),
            ));
            args.extend([("parent", IntArray), ("parent_exclude", IntArray)]);
            args.push(("post", PostIds));
            args.extend([("status", Arg::CommentStatuses), ("type", Arg::Key)]);
            args.push(("password", Arg::Str));
        }
        r"/wp/v2/posts/(?P<id>[\d]+)"
        | r"/wp/v2/pages/(?P<id>[\d]+)"
        | r"/wp/v2/blocks/(?P<id>[\d]+)"
        | r"/wp/v2/navigation/(?P<id>[\d]+)" => {
            args.insert(0, ("id", Unported));
            // Registered when the schema has an excerpt (not wp_navigation).
            if route != r"/wp/v2/navigation/(?P<id>[\d]+)" {
                args.push((
                    "excerpt_length",
                    Int {
                        min: None,
                        max: None,
                    },
                ));
            }
            args.push(("password", Arg::Str));
        }
        r"/wp/v2/media/(?P<id>[\d]+)" => {
            args.insert(0, ("id", Unported));
        }
        r"/wp/v2/menu-items/(?P<id>[\d]+)" => {
            args.insert(0, ("id", Unported));
            args.push(("password", Arg::Str));
        }
        r"/wp/v2/comments/(?P<id>[\d]+)" => {
            args.insert(0, ("id", Unported));
            args.push(("password", Arg::Str));
        }
        r"/wp/v2/users/(?P<id>[\d]+)"
        | r"/wp/v2/categories/(?P<id>[\d]+)"
        | r"/wp/v2/tags/(?P<id>[\d]+)"
        | r"/wp/v2/wp_pattern_category/(?P<id>[\d]+)"
        | r"/wp/v2/menus/(?P<id>[\d]+)" => {
            args.insert(0, ("id", Unported));
        }
        "/wp/v2/search" => {
            args.extend([PAGE, PER_PAGE, ("search", Search)]);
            args.push(("type", Enum(&["post", "term", "post-format"])));
            args.push(("subtype", Arg::Subtypes));
            args.extend([("exclude", IntArray), ("include", IntArray)]);
        }
        "/wp/v2/types" | "/wp/v2/statuses" | "/wp/v2/users/me" => {}
        r"/wp/v2/posts/(?P<parent>[\d]+)/revisions"
        | r"/wp/v2/pages/(?P<parent>[\d]+)/revisions"
        | r"/wp/v2/blocks/(?P<parent>[\d]+)/revisions"
        | r"/wp/v2/navigation/(?P<parent>[\d]+)/revisions" => {
            args.insert(0, ("parent", Unported));
            args.extend([PAGE, PER_PAGE, ("search", Search)]);
            args.extend([("exclude", IntArray), ("include", IntArray)]);
            args.push((
                "offset",
                Int {
                    min: None,
                    max: None,
                },
            ));
            args.push(("order", Enum(&["asc", "desc"])));
            args.push((
                "orderby",
                Enum(&[
                    "date",
                    "id",
                    "include",
                    "relevance",
                    "slug",
                    "include_slugs",
                    "title",
                ]),
            ));
        }
        r"/wp/v2/posts/(?P<id>[\d]+)/autosaves"
        | r"/wp/v2/pages/(?P<id>[\d]+)/autosaves"
        | r"/wp/v2/blocks/(?P<id>[\d]+)/autosaves"
        | r"/wp/v2/navigation/(?P<id>[\d]+)/autosaves"
        | r"/wp/v2/menu-items/(?P<id>[\d]+)/autosaves" => {
            args.insert(0, ("parent", Unported));
            args.insert(1, ("id", Unported));
        }
        r"/wp/v2/posts/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"
        | r"/wp/v2/pages/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"
        | r"/wp/v2/posts/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"
        | r"/wp/v2/pages/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"
        | r"/wp/v2/blocks/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"
        | r"/wp/v2/blocks/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"
        | r"/wp/v2/navigation/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"
        | r"/wp/v2/navigation/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"
        | r"/wp/v2/menu-items/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"
        | r"/wp/v2/global-styles/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)" => {
            args.insert(0, ("parent", Unported));
            args.insert(1, ("id", Unported));
        }
        "/wp/v2/widget-types" => {}
        r#"/wp/v2/widget-types/(?P<id>[a-zA-Z0-9_-]+)"# => {
            args.insert(0, ("id", Unported));
        }
        "/wp/v2/widgets" => args.push(("sidebar", Arg::Str)),
        r#"/wp/v2/widgets/(?P<id>[\w\-]+)"# => {
            args.insert(0, ("id", Unported));
        }
        "/wp/v2/sidebars" => {}
        r#"/wp/v2/sidebars/(?P<id>[\w-]+)"# => {
            args.insert(0, ("id", Unported));
        }
        "/wp/v2/menu-locations" => {}
        r"/wp/v2/menu-locations/(?P<location>[\w-]+)" => {
            args.insert(0, ("location", Unported));
        }
        "/wp/v2/taxonomies" => args.push(("type", Arg::Str)),
        r"/wp/v2/types/(?P<type>[\w-]+)" => args.insert(0, ("type", Unported)),
        r"/wp/v2/statuses/(?P<status>[\w-]+)" => args.insert(0, ("status", Arg::Text)),
        r"/wp/v2/taxonomies/(?P<taxonomy>[\w-]+)" => args.insert(0, ("taxonomy", Unported)),
        _ => return None,
    }
    Some(args)
}

fn require_sanitize_key_unhooked<C: crate::RestContext>(ctx: &mut C) -> Result<(), RestError> {
    crate::require_unhooked(ctx, "sanitize_key")
}

/// Whether a route registers `per_page` (embed_links raises it to its maximum).
pub(crate) fn has_per_page(route: &str) -> bool {
    route_args(route).is_some_and(|args| args.iter().any(|(n, _)| *n == "per_page"))
}

/// The sanitized collection parameters and the raw `$_GET` for links.
pub(crate) struct Query {
    pub raw: PhpArray,
    pub page: i64,
    pub per_page: i64,
    /// `context=embed` (view otherwise).
    pub embed: bool,
    /// `context=edit`, ported only for single posts and pages.
    pub edit: bool,
    /// The sanitized `post` filter, when given.
    pub post: Option<Vec<i64>>,
    /// Other sanitized arguments that were present, by name.
    pub ints: Vec<(&'static str, Vec<i64>)>,
    pub strings: Vec<(&'static str, Vec<u8>)>,
    pub statuses: Option<Vec<Vec<u8>>>,
    pub bools: Vec<(&'static str, bool)>,
    pub slugs: Option<Vec<Vec<u8>>>,
    /// Other array-of-strings arguments that were present, by name.
    pub lists: Vec<(&'static str, Vec<Vec<u8>>)>,
    /// Taxonomy filters in the object form: (name, terms,
    /// include_children, operator is AND).
    pub term_objects: Vec<(&'static str, Vec<i64>, bool, bool)>,
}
impl Query {
    pub(crate) fn list(&self, name: &str) -> Option<&[Vec<u8>]> {
        self.lists
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_slice())
    }
    pub(crate) fn bool(&self, name: &str) -> Option<bool> {
        self.bools.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }
    pub(crate) fn ints(&self, name: &str) -> Option<&[i64]> {
        self.ints
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_slice())
    }
    pub(crate) fn string(&self, name: &str) -> Option<&[u8]> {
        self.strings
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_slice())
    }
}

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

impl Query {
    /// Default parameters with the raw query (used when validation failed).
    pub(crate) fn defaults(raw: &PhpArray) -> Self {
        Self {
            raw: raw.clone(),
            page: 1,
            per_page: 10,
            embed: false,
            edit: false,
            post: None,
            ints: Vec::new(),
            strings: Vec::new(),
            statuses: None,
            bools: Vec::new(),
            slugs: None,
            lists: Vec::new(),
            term_objects: Vec::new(),
        }
    }
}

/// wp_parse_list over a scalar argument.
fn parse_list_values(value: &Value) -> Result<Vec<Value>, RestError> {
    Ok(match value {
        Value::String(s) => s
            .split(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x0b | b','))
            .filter(|p| !p.is_empty())
            .map(|p| Value::String(p.to_vec()))
            .collect(),
        Value::Int(_) => vec![value.clone()],
        // wp_parse_list( $array ): the values, reindexed.
        Value::Array(items) if items.iter().all(|(_, v)| matches!(v, Value::String(_))) => {
            items.iter().map(|(_, v)| v.clone()).collect()
        }
        _ => return unsupported("array-valued list arguments"),
    })
}

/// wp_sprintf's `%l` list formatting (en_US).
pub(crate) fn sprintf_l(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_string(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

pub(crate) fn invalid_string(name: &'static str) -> Invalid {
    Invalid {
        name,
        code: "rest_invalid_type",
        message: format!("{name} is not of type string."),
        data: assoc(vec![("param", text(name.as_bytes()))]),
    }
}

/// rest_validate_value_from_schema checks the string type before the enum.
pub(crate) fn context_error(value: &Value, contexts: &[&str]) -> Option<Invalid> {
    string_enum_error("context", value, contexts)
}

pub(crate) fn string_enum_error(
    name: &'static str,
    value: &Value,
    choices: &[&str],
) -> Option<Invalid> {
    let Value::String(value) = value else {
        return Some(invalid_string(name));
    };
    if choices.iter().any(|allowed| value == allowed.as_bytes()) {
        return None;
    }
    Some(Invalid {
        name,
        code: "rest_not_in_enum",
        message: match choices {
            [only] => format!("{name} is not {only}."),
            _ => format!("{name} is not one of {}.", sprintf_l(choices)),
        },
        data: Value::Null,
    })
}

/// A taxonomy filter object that matches only the object schema of the
/// oneOf (validated, then sanitized): None when it would fail validation.
fn term_object(name: &str, object: &PhpArray) -> Option<(Vec<i64>, bool, bool)> {
    let exclude = name.ends_with("_exclude");
    let hierarchical = name.starts_with("categories");
    let mut terms = Vec::new();
    let mut children = false;
    let mut and = false;
    for (k, v) in object.iter() {
        let Key::String(k) = k else { return None };
        match k.as_slice() {
            b"terms" => {
                // rest_is_array: wp_parse_list of a scalar, else a numeric array.
                let items: Vec<Value> = match v {
                    Value::String(s) => s
                        .split(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x0b | b','))
                        .filter(|p| !p.is_empty())
                        .map(|p| Value::String(p.to_vec()))
                        .collect(),
                    Value::Array(a) if a.iter().all(|(k, _)| matches!(k, Key::Int(_))) => {
                        a.iter().map(|(_, v)| v.clone()).collect()
                    }
                    _ => return None,
                };
                if items.iter().any(|i| {
                    matches!(i, Value::Array(_)) || integer(i).is_none_or(|n| n.fract() != 0.0)
                }) {
                    return None;
                }
                terms = items.iter().map(int_value).collect();
            }
            b"include_children" if hierarchical => {
                children = match v {
                    Value::String(s) => match s.to_ascii_lowercase().as_slice() {
                        b"true" | b"1" => true,
                        b"false" | b"0" => false,
                        _ => return None,
                    },
                    _ => return None,
                };
            }
            b"operator" if !exclude => {
                and = match v {
                    Value::String(s) if s == b"AND" => true,
                    Value::String(s) if s == b"OR" => false,
                    _ => return None,
                };
            }
            _ => return None,
        }
    }
    Some((terms, children, and))
}

pub(crate) fn boolean(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.to_ascii_lowercase().as_slice() {
            b"true" | b"1" => Some(true),
            b"false" | b"0" => Some(false),
            _ => None,
        },
        Value::Int(0) => Some(false),
        Value::Int(1) => Some(true),
        _ => None,
    }
}

/// rest_is_integer and the numeric value used for bounds checks.
pub(crate) fn integer(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Int(n) => *n as f64,
        Value::Float(f) => *f,
        Value::String(_) => match value.numeric_value()? {
            Value::Int(n) => n as f64,
            Value::Float(f) => f,
            _ => return None,
        },
        _ => return None,
    };
    (number.round() == number).then_some(number)
}

/// (int) of a value accepted by rest_is_integer.
fn int_value(value: &Value) -> i64 {
    match value {
        Value::String(_) => value.numeric_value().map_or(0, |v| v.to_int()),
        other => other.to_int(),
    }
}

/// preg_match of ICON_SLUG_PATTERN with the `u` flag; `$` also matches before
/// one trailing newline.
fn icon_slug_matches(value: &[u8]) -> bool {
    if std::str::from_utf8(value).is_err() {
        return false;
    }
    let value = value.strip_suffix(b"\n").unwrap_or(value);
    let edge = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    match value {
        [] => false,
        [only] => edge(only),
        [first, middle @ .., last] => {
            edge(first) && edge(last) && middle.iter().all(|c| edge(c) || matches!(c, b'_' | b'-'))
        }
    }
}

pub(crate) struct Invalid {
    pub name: &'static str,
    pub code: &'static str,
    pub message: String,
    pub data: Value,
}

impl Invalid {
    // A validation callback returning false supplies a message with no WP_Error details.
    pub(crate) fn plain(name: &'static str, message: &str) -> Self {
        Self {
            name,
            code: "",
            message: message.into(),
            data: Value::Null,
        }
    }
}

/// rest_validate_value_from_schema for the ported integer schemas.
fn validate_int(
    name: &'static str,
    value: &Value,
    min: Option<i64>,
    max: Option<i64>,
) -> Option<Invalid> {
    let Some(number) = integer(value) else {
        return Some(Invalid {
            name,
            code: "rest_invalid_type",
            message: format!("{name} is not of type integer."),
            data: assoc(vec![("param", text(name.as_bytes()))]),
        });
    };
    let message = match (min, max) {
        (Some(min), None) if number < min as f64 => {
            format!("{name} must be greater than or equal to {min}")
        }
        (None, Some(max)) if number > max as f64 => {
            format!("{name} must be less than or equal to {max}")
        }
        (Some(min), Some(max)) if number < min as f64 || number > max as f64 => {
            format!("{name} must be between {min} (inclusive) and {max} (inclusive)")
        }
        _ => return None,
    };
    Some(Invalid {
        name,
        code: "rest_out_of_bounds",
        message,
        data: Value::Null,
    })
}

/// determine_locale() with `$_GET['_locale'] === 'user'` on a JSON request
/// switches to get_user_locale(): the user's `locale` meta, or get_locale()
/// when it is empty. That only matters when it differs from the site
/// locale, which is not ported. Any other `_locale` value is ignored.
fn user_locale_is_site_locale<C: crate::RestContext>(ctx: &mut C) -> Result<(), RestError> {
    for hook in ["pre_determine_locale", "determine_locale", "locale"] {
        crate::require_unhooked(ctx, hook)?;
    }
    let user = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx);
    if user == 0 {
        return Ok(());
    }
    crate::require_unhooked(ctx, "get_user_metadata")?;
    let prefix = ctx.table_prefix();
    let rows = ctx.query_column(&format!(
        "SELECT meta_value FROM {prefix}usermeta WHERE user_id = {user} AND meta_key = 'locale' ORDER BY umeta_id ASC LIMIT 1"
    ))?;
    let Some(locale) = rows.into_iter().next().filter(|l| !l.is_empty()) else {
        return Ok(());
    };
    let site = match wprs_options::get(ctx, "WPLANG", None)? {
        Value::String(site) if !site.is_empty() => site,
        _ => b"en_US".to_vec(),
    };
    if locale != site {
        return unsupported("REST _locale=user for a user locale other than the site's");
    }
    Ok(())
}

/// The raw items and their names.
type EnumItems = (Vec<Value>, Vec<Vec<u8>>);

/// An array argument whose string items must be in `values`: wp_parse_list,
/// then rest_not_in_enum for the first item outside the enum. Ok(None) is
/// the validation error, already pushed onto `invalid`.
fn enum_list(
    name: &'static str,
    value: &Value,
    values: &[&str],
    invalid: &mut Vec<Invalid>,
) -> Result<Option<EnumItems>, RestError> {
    let items = parse_list_values(value)?;
    let mut names = Vec::new();
    for (at, item) in items.iter().enumerate() {
        let Value::String(item) = item else {
            return unsupported(format!("non-string {name} items"));
        };
        if !values.iter().any(|v| v.as_bytes() == item.as_slice()) {
            invalid.push(Invalid {
                name,
                code: "rest_not_in_enum",
                message: format!("{name}[{at}] is not one of {}.", sprintf_l(values)),
                data: Value::Null,
            });
            return Ok(None);
        }
        names.push(item.clone());
    }
    Ok(Some((items, names)))
}

/// Validate and sanitize the request's parameters for a matched route.
/// Ok(Err(response)) is the rest_invalid_param error response.
pub(crate) fn validate<C: crate::RestContext>(
    ctx: &mut C,
    route: &str,
    method: &str,
    get: &PhpArray,
    matched: &crate::Matched,
) -> Result<Result<Query, RestResponse>, RestError> {
    for special in ["_method", "_pretty"] {
        if get.get(&key(special)).is_some() {
            return unsupported(format!("REST query parameter {special}"));
        }
    }
    if let Some(Value::String(locale)) = get.get(&key("_locale"))
        && locale == b"user"
    {
        user_locale_is_site_locale(ctx)?;
    }
    let creating_plugin = route == crate::plugins::COLLECTION && method == "POST";
    if creating_plugin && matches!(get.get(&key("slug")), None | Some(Value::Null)) {
        return Ok(Err(crate::handlers::missing_params_response(&["slug"])));
    }
    // The application password endpoints other than GET register the item
    // schema's arguments, which their validator checks (no context).
    let args = if method != "GET" && crate::application_passwords::is_route(route) {
        Some(Vec::new())
    } else {
        crate::plugins::args(route, method).or_else(|| route_args(route))
    };
    let Some(args) = args else {
        return unsupported(format!("REST parameters for {route}"));
    };
    let mut query = Query {
        raw: get.clone(),
        page: 1,
        per_page: 10,
        embed: false,
        edit: false,
        post: None,
        ints: Vec::new(),
        strings: Vec::new(),
        statuses: None,
        bools: Vec::new(),
        slugs: None,
        lists: Vec::new(),
        term_objects: Vec::new(),
    };
    if route == crate::menu_items::COLLECTION {
        // $query_params['per_page']['default'] = 100.
        query.per_page = 100;
    }
    // The proxy's required URL check runs before its schema sanitizers.
    if route == crate::oembed::PROXY && crate::oembed::missing_proxy_url(get) {
        return Ok(Ok(query));
    }
    if route == crate::block_renderer::ROUTE
        && let Some(error) = crate::block_renderer::validate_args(matched, get)
    {
        return Ok(Err(error));
    }
    let mut invalid = Vec::new();
    for (name, arg) in args {
        let Some(value) = get.get(&key(name)) else {
            continue;
        };
        match arg {
            Unported => return unsupported(format!("REST query parameter {name} on {route}")),
            Context if matches!(value, Value::Null) => {}
            Context
                if let Some(contexts) = crate::index::context_enum(route, method)
                    && let Some(error) = context_error(value, &contexts) =>
            {
                invalid.push(error);
            }
            Context => match value {
                Value::String(s) if s == b"view" => {}
                Value::String(s) if s == b"embed" => query.embed = true,
                Value::String(s)
                    if s == b"edit"
                        && matches!(
                            route,
                            "/wp/v2/posts"
                                | "/wp/v2/pages"
                                | "/wp/v2/blocks"
                                | "/wp/v2/media"
                                | r"/wp/v2/media/(?P<id>[\d]+)"
                                | r"/wp/v2/posts/(?P<id>[\d]+)"
                                | r"/wp/v2/pages/(?P<id>[\d]+)"
                                | r"/wp/v2/blocks/(?P<id>[\d]+)"
                                | "/wp/v2/categories"
                                | "/wp/v2/tags"
                                | "/wp/v2/wp_pattern_category"
                                | "/wp/v2/menus"
                                | r"/wp/v2/menus/(?P<id>[\d]+)"
                                | crate::menu_items::COLLECTION
                                | crate::menu_items::ITEM
                                | crate::block_types::COLLECTION
                                | crate::block_types::NAMESPACE
                                | crate::block_types::ITEM
                                | crate::icons::ICONS
                                | crate::icons::SCOPED
                                | crate::icons::ICON
                                | crate::icons::COLLECTIONS
                                | crate::icons::COLLECTION
                                | crate::font_families::FAMILIES
                                | crate::font_families::FAMILY
                                | crate::font_families::FACES
                                | crate::font_families::FACE
                                | crate::font_families::COLLECTIONS
                                | crate::font_families::COLLECTION
                                | "/wp/v2/comments"
                                | r"/wp/v2/comments/(?P<id>[\d]+)"
                                | "/wp/v2/users/me"
                                | "/wp/v2/users"
                                | r"/wp/v2/users/(?P<id>[\d]+)"
                                | r"/wp/v2/categories/(?P<id>[\d]+)"
                                | r"/wp/v2/tags/(?P<id>[\d]+)"
                                | r"/wp/v2/wp_pattern_category/(?P<id>[\d]+)"
                                | "/wp/v2/types"
                                | r"/wp/v2/types/(?P<type>[\w-]+)"
                                | "/wp/v2/statuses"
                                | r"/wp/v2/statuses/(?P<status>[\w-]+)"
                                | "/wp/v2/taxonomies"
                                | r"/wp/v2/taxonomies/(?P<taxonomy>[\w-]+)"
                                | r"/wp/v2/posts/(?P<parent>[\d]+)/revisions"
                                | r"/wp/v2/posts/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"
                                | r"/wp/v2/posts/(?P<id>[\d]+)/autosaves"
                                | r"/wp/v2/posts/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"
                                | r"/wp/v2/pages/(?P<parent>[\d]+)/revisions"
                                | r"/wp/v2/pages/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"
                                | r"/wp/v2/pages/(?P<id>[\d]+)/autosaves"
                                | r"/wp/v2/pages/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"
                                | "/wp/v2/templates"
                                | "/wp/v2/template-parts"
                                | "/wp/v2/navigation"
                                | r"/wp/v2/navigation/(?P<id>[\d]+)"
                                | r"/wp/v2/blocks/(?P<parent>[\d]+)/revisions"
                                | r"/wp/v2/blocks/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"
                                | r"/wp/v2/blocks/(?P<id>[\d]+)/autosaves"
                                | r"/wp/v2/blocks/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"
                                | r"/wp/v2/navigation/(?P<parent>[\d]+)/revisions"
                                | r"/wp/v2/navigation/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"
                                | r"/wp/v2/navigation/(?P<id>[\d]+)/autosaves"
                                | r"/wp/v2/navigation/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"
                                | r"/wp/v2/menu-items/(?P<id>[\d]+)/autosaves"
                                | r"/wp/v2/menu-items/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"
                                | r"/wp/v2/global-styles/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"
                                | crate::templates::TEMPLATES_ITEM
                                | crate::templates::PARTS_ITEM
                                | crate::templates::TEMPLATE_REVISIONS
                                | crate::templates::TEMPLATE_REVISION
                                | crate::templates::TEMPLATE_AUTOSAVES
                                | crate::templates::TEMPLATE_AUTOSAVE
                                | crate::templates::PART_REVISIONS
                                | crate::templates::PART_REVISION
                                | crate::templates::PART_AUTOSAVES
                                | crate::templates::PART_AUTOSAVE
                                | "/wp/v2/sidebars"
                                | r#"/wp/v2/sidebars/(?P<id>[\w-]+)"#
                                | "/wp/v2/widgets"
                                | r#"/wp/v2/widgets/(?P<id>[\w\-]+)"#
                                | "/wp/v2/widget-types"
                                | r#"/wp/v2/widget-types/(?P<id>[a-zA-Z0-9_-]+)"#
                                | "/wp/v2/menu-locations"
                                | r"/wp/v2/menu-locations/(?P<location>[\w-]+)"
                        ) =>
                {
                    query.edit = true
                }
                Value::String(s) if s == b"edit" && crate::gated::edit_context(route) => {
                    query.edit = true
                }
                _ => return unsupported("REST contexts other than view and embed"),
            },
            PostId => match validate_int(name, value, None, None) {
                Some(error) => invalid.push(error),
                None => {
                    query.post = Some(vec![int_value(value)]);
                    query.raw.insert(key(name), Value::Int(int_value(value)));
                }
            },
            IntArray => {
                let items = parse_list_values(value)?;
                match items.iter().position(|item| integer(item).is_none()) {
                    Some(at) => {
                        let item_name = format!("{name}[{at}]");
                        invalid.push(Invalid {
                            name,
                            code: "rest_invalid_type",
                            message: format!("{item_name} is not of type integer."),
                            data: assoc(vec![("param", text(item_name.as_bytes()))]),
                        });
                    }
                    None => {
                        let ids: Vec<i64> = items.iter().map(int_value).collect();
                        query.raw.insert(
                            key(name),
                            crate::list(ids.iter().map(|id| Value::Int(*id)).collect()),
                        );
                        query.ints.push((name, ids));
                    }
                }
            }
            Enum(values) => match value {
                Value::String(s) if values.iter().any(|v| v.as_bytes() == s.as_slice()) => {
                    query.strings.push((name, s.clone()));
                }
                Value::String(_) | Value::Int(_) => {
                    // rest_validate_enum: a one-value enum names it alone.
                    let message = match values {
                        [only] => format!("{name} is not {only}."),
                        _ => format!("{name} is not one of {}.", sprintf_l(values)),
                    };
                    invalid.push(Invalid {
                        name,
                        code: "rest_not_in_enum",
                        message,
                        data: Value::Null,
                    });
                }
                // A string schema rejects an array before it checks the enum.
                Value::Array(_) => invalid.push(Invalid {
                    name,
                    code: "rest_invalid_type",
                    message: format!("{name} is not of type string."),
                    data: assoc(vec![("param", text(name.as_bytes()))]),
                }),
                _ => return unsupported("non-scalar enum arguments"),
            },
            Arg::Key => match value {
                Value::String(s) => {
                    // sanitize_key: lowercase, then only [a-z0-9_-].
                    require_sanitize_key_unhooked(ctx)?;
                    let clean: Vec<u8> = s
                        .to_ascii_lowercase()
                        .into_iter()
                        .filter(|c| {
                            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-')
                        })
                        .collect();
                    query.raw.insert(key(name), text(&clean));
                    query.strings.push((name, clean));
                }
                Value::Array(_) => invalid.push(Invalid {
                    name,
                    code: "rest_invalid_type",
                    message: format!("{name} is not of type string."),
                    data: assoc(vec![("param", text(name.as_bytes()))]),
                }),
                _ => return unsupported(format!("non-string {name} on {route}")),
            },
            Arg::DateTime => match value {
                // rest_validate_value_from_schema: the string type, then the
                // date-time format; sanitize_text_field leaves a valid
                // date-time unchanged.
                Value::String(s) => match wprs_query::date_query::rest_date_valid(s) {
                    Some(true) => query.strings.push((name, s.clone())),
                    Some(false) => invalid.push(Invalid {
                        name,
                        code: "rest_invalid_date",
                        message: "Invalid date.".into(),
                        data: Value::Null,
                    }),
                    None => return unsupported(format!("{name} with a trailing newline")),
                },
                Value::Array(_) => invalid.push(Invalid {
                    name,
                    code: "rest_invalid_type",
                    message: format!("{name} is not of type string."),
                    data: assoc(vec![("param", text(name.as_bytes()))]),
                }),
                _ => return unsupported(format!("non-string {name} on {route}")),
            },
            Arg::PublishedPosts => {
                let boolean = match value {
                    Value::String(s) => match s.to_ascii_lowercase().as_slice() {
                        b"true" | b"1" => Some(true),
                        b"false" | b"0" => Some(false),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(b) = boolean {
                    query.raw.insert(key(name), Value::Bool(b));
                    query.bools.push((name, b));
                } else {
                    // rest_is_array: wp_parse_list, then string items in the
                    // show_in_rest post type enum.
                    let values: Vec<&str> = crate::discovery::show_in_rest_types().collect();
                    if let Some((items, names)) = enum_list(name, value, &values, &mut invalid)? {
                        query.raw.insert(key(name), crate::list(items));
                        query.lists.push((name, names));
                    }
                }
            }
            Arg::Subtypes => {
                // wp_parse_slug_list: sanitize_title, then array_unique.
                let items = parse_list_values(value)?;
                let mut slugs: Vec<(usize, Vec<u8>)> = Vec::new();
                for item in items {
                    let Value::String(item) = item else {
                        return unsupported("non-string subtype items");
                    };
                    let slug =
                        wprs_formatting::slug::sanitize_title::<_, std::convert::Infallible>(
                            ctx, &item, b"",
                        )
                        .map_err(|e| RestError::Unsupported(format!("{e:?}")))?;
                    // rest_sanitize_array reindexes the unique values, so the
                    // index is the position among them.
                    if !slugs.iter().any(|(_, s)| *s == slug) {
                        slugs.push((slugs.len(), slug));
                    }
                }
                let values = crate::search::SUBTYPE_ENUM;
                if let Some((at, _)) = slugs
                    .iter()
                    .find(|(_, s)| !values.iter().any(|v| v.as_bytes() == s.as_slice()))
                {
                    invalid.push(Invalid {
                        name,
                        code: "rest_not_in_enum",
                        message: format!("{name}[{at}] is not one of {}.", sprintf_l(values)),
                        data: Value::Null,
                    });
                    continue;
                }
                // array_intersect keeps the keys, which the pagination links
                // (urlencode_deep of the sanitized query) repeat.
                let kept: Vec<(usize, Vec<u8>)> = if slugs.iter().any(|(_, s)| s == b"any") {
                    vec![(0, b"any".to_vec())]
                } else {
                    // get_search_handler( $request ): the type parameter.
                    let ty = match get.get(&key("type")) {
                        None => Some(b"post".to_vec()),
                        Some(Value::String(t)) => Some(t.clone()),
                        Some(_) => None,
                    };
                    match ty.as_deref().and_then(crate::search::handler_subtypes) {
                        Some(handler) => slugs
                            .into_iter()
                            .filter(|(_, s)| handler.iter().any(|h| h.as_bytes() == s.as_slice()))
                            .collect(),
                        None => {
                            invalid.push(Invalid {
                                name,
                                code: "rest_search_invalid_type",
                                message: "Invalid type parameter.".into(),
                                data: assoc(vec![("status", Value::Int(400))]),
                            });
                            continue;
                        }
                    }
                };
                let mut raw = PhpArray::new();
                for (at, slug) in &kept {
                    raw.insert(Key::Int(*at as i64), text(slug));
                }
                query.raw.insert(key(name), Value::Array(raw));
                query
                    .lists
                    .push((name, kept.into_iter().map(|(_, s)| s).collect()));
            }
            Arg::Formats => {
                const FORMATS: &[&str] = &[
                    "standard", "aside", "chat", "gallery", "link", "image", "quote", "status",
                    "video", "audio",
                ];
                if let Some((items, names)) = enum_list(name, value, FORMATS, &mut invalid)? {
                    // uniqueItems, checked after the items.
                    if names
                        .iter()
                        .enumerate()
                        .any(|(i, n)| names[..i].contains(n))
                    {
                        invalid.push(Invalid {
                            name,
                            code: "rest_duplicate_items",
                            message: format!("{name} has duplicate items."),
                            data: Value::Null,
                        });
                    } else {
                        query.raw.insert(key(name), crate::list(items));
                        query.lists.push((name, names));
                    }
                }
            }
            Arg::EnumList(values) => {
                if let Some((items, names)) = enum_list(name, value, values, &mut invalid)? {
                    query.raw.insert(key(name), crate::list(items));
                    query.lists.push((name, names));
                }
            }
            Arg::Email => match value {
                Value::String(s) => {
                    if wprs_formatting::email::is_email(ctx, s).to_bool() {
                        let clean = wprs_formatting::text::sanitize_text_field(ctx, text(s))
                            .map_err(|e| RestError::Unsupported(e.to_string()))?;
                        let Value::String(clean) = clean else {
                            return unsupported("non-string sanitized email");
                        };
                        query.raw.insert(key(name), text(&clean));
                        query.strings.push((name, clean));
                    } else {
                        invalid.push(Invalid {
                            name,
                            code: "rest_invalid_email",
                            message: "Invalid email address.".into(),
                            data: Value::Null,
                        });
                    }
                }
                Value::Array(_) => invalid.push(Invalid {
                    name,
                    code: "rest_invalid_type",
                    message: format!("{name} is not of type string."),
                    data: assoc(vec![("param", text(name.as_bytes()))]),
                }),
                _ => return unsupported(format!("non-string {name} on {route}")),
            },
            Arg::ContextView if matches!(value, Value::Null) => {}
            Arg::ContextView => invalid.extend(context_error(value, &["view"])),
            Arg::PluginPath => invalid.extend(crate::plugins::path_error(value)),
            Arg::PluginSlug => invalid.extend(crate::plugins::slug_error(value)),
            Arg::PluginStatus if !creating_plugin && matches!(value, Value::Null) => {}
            Arg::PluginStatus => invalid.extend(crate::plugins::status_error(value)),
            Arg::Text | Arg::TextMin1 | Arg::IconSlug => match value {
                Value::String(s) => {
                    if matches!(arg, Arg::TextMin1) && s.is_empty() {
                        invalid.push(Invalid {
                            name,
                            code: "rest_too_short",
                            message: format!("{name} must be at least 1 character long."),
                            data: Value::Null,
                        });
                    } else if matches!(arg, Arg::IconSlug) && !icon_slug_matches(s) {
                        invalid.push(Invalid {
                            name,
                            code: "rest_invalid_pattern",
                            message: format!("{name} does not match pattern {ICON_SLUG_PATTERN}."),
                            data: Value::Null,
                        });
                    } else {
                        query.strings.push((name, s.clone()));
                    }
                }
                _ if matches!(value, Value::Array(_))
                    || matches!(arg, Arg::IconSlug)
                    || matches!(
                        route,
                        crate::icons::ICON
                            | crate::icons::COLLECTION
                            | crate::oembed::PROXY
                            | crate::block_renderer::ROUTE
                            | r"/wp/v2/statuses/(?P<status>[\w-]+)"
                    ) =>
                {
                    invalid.push(invalid_string(name));
                }
                _ => return unsupported(format!("non-string {name} on {route}")),
            },
            Arg::Ignored => {}
            Arg::Object => match value {
                Value::Array(_) | Value::Object { .. } => {}
                Value::String(s) if s.is_empty() => {}
                Value::String(_) | Value::Bool(_) | Value::Int(_) | Value::Float(_) => invalid
                    .push(Invalid {
                        name,
                        code: "rest_invalid_type",
                        message: format!("{name} is not of type object."),
                        data: assoc(vec![("param", text(name.as_bytes()))]),
                    }),
                Value::Null => return unsupported(format!("null {name} on {route}")),
            },
            Arg::AbilityMeta => match value {
                Value::Array(meta) => {
                    // rest_validate_object_value_from_schema visits the value's
                    // own keys in order and stops at the first error.
                    let mut path: Option<String> = None;
                    for (k, annotations) in meta.iter() {
                        if *k != key("annotations") {
                            continue;
                        }
                        match annotations {
                            Value::Array(annotations) => {
                                for (flag, v) in annotations.iter() {
                                    let Key::String(flag) = flag else { continue };
                                    let flag = String::from_utf8_lossy(flag).into_owned();
                                    if !matches!(
                                        flag.as_str(),
                                        "readonly" | "destructive" | "idempotent"
                                    ) {
                                        continue;
                                    }
                                    match v {
                                        Value::Null | Value::Bool(_) | Value::Int(0 | 1) => {}
                                        Value::String(s)
                                            if matches!(
                                                s.as_slice(),
                                                b"true" | b"false" | b"0" | b"1"
                                            ) => {}
                                        Value::Float(_) => {
                                            return unsupported(format!("float {name} flag"));
                                        }
                                        _ => {
                                            path = Some(format!("meta[annotations][{flag}]"));
                                            break;
                                        }
                                    }
                                }
                            }
                            Value::String(s) if s.is_empty() => {}
                            _ => path = Some("meta[annotations]".to_string()),
                        }
                    }
                    if let Some(path) = path {
                        let ty = if path == "meta[annotations]" {
                            "object"
                        } else {
                            "boolean,null"
                        };
                        invalid.push(Invalid {
                            name,
                            code: "rest_invalid_type",
                            message: format!("{path} is not of type {ty}."),
                            data: assoc(vec![("param", text(path.as_bytes()))]),
                        });
                    }
                }
                Value::String(s) if s.is_empty() => {}
                Value::String(_) | Value::Bool(_) | Value::Int(_) | Value::Float(_) => invalid
                    .push(Invalid {
                        name,
                        code: "rest_invalid_type",
                        message: format!("{name} is not of type object."),
                        data: assoc(vec![("param", text(name.as_bytes()))]),
                    }),
                _ => return unsupported(format!("non-array {name} on {route}")),
            },
            Arg::Free => match value {
                Value::String(s) => query.strings.push((name, s.clone())),
                _ => return unsupported(format!("non-string {name} on {route}")),
            },
            Search => match value {
                Value::String(s) => {
                    // The sanitize_callback sanitize_text_field.
                    let clean = wprs_formatting::text::sanitize_text_field(ctx, text(s))
                        .map_err(|e| RestError::Unsupported(e.to_string()))?;
                    let Value::String(clean) = clean else {
                        return unsupported("non-string sanitized search");
                    };
                    query.raw.insert(key(name), text(&clean));
                    query.strings.push((name, clean));
                }
                Value::Null if crate::icons::is_listing(route) => {}
                _ if crate::icons::is_listing(route) => invalid.push(invalid_string(name)),
                _ => return unsupported("non-string search arguments"),
            },
            Arg::CommentStatuses => {
                let items = parse_list_values(value)?;
                let mut statuses: Vec<Vec<u8>> = Vec::new();
                let mut failed = false;
                for (at, item) in items.iter().enumerate() {
                    match item {
                        Value::String(s) => {
                            let clean: Vec<u8> = s
                                .to_ascii_lowercase()
                                .into_iter()
                                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                                .collect();
                            if !clean.is_empty() && !statuses.contains(&clean) {
                                statuses.push(clean);
                            }
                        }
                        Value::Int(n) => {
                            let clean = n.to_string().into_bytes();
                            if !statuses.contains(&clean) {
                                statuses.push(clean);
                            }
                        }
                        _ => {
                            let param = format!("status[{at}]");
                            invalid.push(Invalid {
                                name,
                                code: "rest_invalid_type",
                                message: format!("{param} is not of type string."),
                                data: assoc(vec![("param", text(param.as_bytes()))]),
                            });
                            failed = true;
                            break;
                        }
                    }
                }
                if !failed {
                    query.raw.insert(
                        key(name),
                        crate::list(statuses.iter().map(|s| text(s)).collect()),
                    );
                    query.statuses = Some(statuses);
                }
            }
            Arg::Statuses | Arg::MediaStatuses => {
                let statuses = parse_list_values(value)?;
                let values: Vec<&str> = if matches!(arg, Arg::MediaStatuses) {
                    vec!["inherit", "private", "trash"]
                } else {
                    let mut values: Vec<&str> = wprs_model::registry::POST_STATUSES
                        .iter()
                        .map(|status| status.name)
                        .collect();
                    values.push("any");
                    values
                };
                if let Some((at, _)) = statuses.iter().enumerate().find(|(_, status)| {
                    !values
                        .iter()
                        .any(|allowed| status == &&text(allowed.as_bytes()))
                }) {
                    let param = format!("status[{at}]");
                    invalid.push(Invalid {
                        name,
                        code: "rest_not_in_enum",
                        message: format!("{param} is not one of {}.", sprintf_l(&values)),
                        data: Value::Null,
                    });
                } else {
                    query.statuses = Some(
                        statuses
                            .iter()
                            .filter_map(|status| match status {
                                Value::String(status) => Some(status.clone()),
                                _ => None,
                            })
                            .collect(),
                    );
                    query.raw.insert(key(name), crate::list(statuses));
                }
            }
            PostIds => {
                // rest_sanitize_value_from_schema: wp_parse_list, then integers.
                let items: Vec<Value> = match value {
                    Value::String(s) => s
                        .split(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x0b | b','))
                        .filter(|p| !p.is_empty())
                        .map(|p| Value::String(p.to_vec()))
                        .collect(),
                    Value::Int(_) => vec![value.clone()],
                    // wp_parse_list( $array ): its values.
                    Value::Array(items)
                        if items
                            .iter()
                            .all(|(_, v)| matches!(v, Value::String(_) | Value::Int(_))) =>
                    {
                        items.iter().map(|(_, v)| v.clone()).collect()
                    }
                    _ => return unsupported("non-scalar post filters"),
                };
                if items.iter().any(|item| integer(item).is_none()) {
                    return unsupported("invalid post filter items");
                }
                let ids: Vec<i64> = items.iter().map(int_value).collect();
                query.raw.insert(
                    key(name),
                    crate::list(ids.iter().map(|id| Value::Int(*id)).collect()),
                );
                query.post = Some(ids);
            }
            // has_valid_params skips null, and absint sanitizes it to zero.
            // Neither icon controller uses the sanitized pagination values.
            Int { .. } if matches!(value, Value::Null) && crate::icons::is_listing(route) => {}
            Int { min, max } => match validate_int(name, value, min, max) {
                Some(error) => invalid.push(error),
                None => {
                    let n = int_value(value);
                    query.raw.insert(key(name), Value::Int(n));
                    match name {
                        "page" => query.page = n,
                        "per_page" => query.per_page = n,
                        _ => query.ints.push((name, vec![n])),
                    }
                }
            },
            Arg::Bool => {
                // rest_is_boolean, then rest_sanitize_boolean.
                match boolean(value) {
                    Some(b) => {
                        query.raw.insert(key(name), Value::Bool(b));
                        query.bools.push((name, b));
                    }
                    None => invalid.push(Invalid {
                        name,
                        code: "rest_invalid_type",
                        message: format!("{name} is not of type boolean."),
                        data: assoc(vec![("param", text(name.as_bytes()))]),
                    }),
                }
            }
            Arg::Slugs => {
                // Strings pass the array-of-strings schema; the sanitize
                // callback wp_parse_slug_list runs sanitize_title on each.
                let items = parse_list_values(value)?;
                let mut slugs: Vec<Vec<u8>> = Vec::new();
                for item in items {
                    let Value::String(item) = item else {
                        return unsupported("non-string slug items");
                    };
                    let slug =
                        wprs_formatting::slug::sanitize_title::<_, std::convert::Infallible>(
                            ctx, &item, b"",
                        )
                        .map_err(|e| RestError::Unsupported(format!("{e:?}")))?;
                    if !slugs.contains(&slug) {
                        slugs.push(slug);
                    }
                }
                query.raw.insert(
                    key(name),
                    crate::list(slugs.iter().map(|s| text(s)).collect()),
                );
                query.slugs = Some(slugs);
            }
            Arg::Str => match value {
                Value::String(s) => query.strings.push((name, s.clone())),
                _ => return unsupported(format!("non-string {name} arguments")),
            },
            Arg::MediaTypes => {
                // get_media_types() keys, in the allowed MIME table's order.
                const TYPES: [&str; 5] = ["image", "video", "text", "application", "audio"];
                let items = parse_list_values(value)?;
                let mut types = Vec::new();
                for (at, item) in items.iter().enumerate() {
                    match item {
                        Value::String(s) if TYPES.iter().any(|t| t.as_bytes() == s.as_slice()) => {
                            types.push(s.clone())
                        }
                        Value::String(_) | Value::Int(_) => {
                            invalid.push(Invalid {
                                name,
                                code: "rest_not_in_enum",
                                message: format!(
                                    "media_type[{at}] is not one of image, video, text, application, and audio."
                                ),
                                data: Value::Null,
                            });
                            break;
                        }
                        _ => return unsupported("non-scalar media types"),
                    }
                }
                if types.len() == items.len() {
                    query.raw.insert(
                        key(name),
                        crate::list(types.iter().map(|s| text(s)).collect()),
                    );
                    query.lists.push((name, types));
                }
            }
            Arg::ThemeStatuses => {
                let items = parse_list_values(value)?;
                let mut statuses = Vec::new();
                for (at, item) in items.iter().enumerate() {
                    match item {
                        Value::String(s) if s == b"active" || s == b"inactive" => {
                            statuses.push(s.clone())
                        }
                        Value::String(_) | Value::Int(_) => {
                            invalid.push(Invalid {
                                name,
                                code: "rest_not_in_enum",
                                message: format!("status[{at}] is not one of active and inactive."),
                                data: Value::Null,
                            });
                            break;
                        }
                        _ => return unsupported("non-scalar theme statuses"),
                    }
                }
                if statuses.len() == items.len() {
                    query.raw.insert(
                        key(name),
                        crate::list(statuses.iter().map(|s| text(s)).collect()),
                    );
                    query.lists.push((name, statuses));
                }
            }
            Arg::Strings => {
                let items = parse_list_values(value)?;
                let mut strings = Vec::new();
                for item in items {
                    match item {
                        Value::String(s) => strings.push(s),
                        Value::Int(n) => strings.push(n.to_string().into_bytes()),
                        _ => return unsupported("non-scalar string list items"),
                    }
                }
                query.raw.insert(
                    key(name),
                    crate::list(strings.iter().map(|s| text(s)).collect()),
                );
                if name == "slug" {
                    query.slugs = Some(strings.clone());
                }
                query.lists.push((name, strings));
            }
            Arg::Terms if matches!(value, Value::Array(a) if a.iter().any(|(k, _)| matches!(k, Key::String(_)))) =>
            {
                // The Term ID Taxonomy Query branch of the oneOf schema.
                let Value::Array(object) = value else {
                    unreachable!()
                };
                let Some((terms, children, and)) = term_object(name, object) else {
                    return unsupported("taxonomy filter objects that do not validate");
                };
                query.term_objects.push((name, terms, children, and));
            }
            Arg::Terms => {
                // The term-ID-list branch of the oneOf schema.
                let items = parse_list_values(value)?;
                if items.iter().any(|item| integer(item).is_none()) {
                    return unsupported("taxonomy filters that are not integer lists");
                }
                let ids: Vec<i64> = items.iter().map(int_value).collect();
                query.raw.insert(
                    key(name),
                    crate::list(ids.iter().map(|id| Value::Int(*id)).collect()),
                );
                query.ints.push((name, ids));
            }
        }
    }
    // An argument with a type but no validate_callback is checked by
    // sanitize_params (rest_parse_request_arg), which runs only after
    // has_valid_params found nothing, and visits the query in its own order.
    let (mut late, early): (Vec<Invalid>, Vec<Invalid>) = invalid
        .into_iter()
        .partition(|item| is_sanitize_stage(route, item.name));
    let invalid = if early.is_empty() {
        late.sort_by_key(|item| get.iter().position(|(k, _)| *k == key(item.name)));
        late
    } else {
        early
    };
    if invalid.is_empty() {
        return Ok(Ok(query));
    }
    Ok(Err(invalid_response(invalid)))
}

/// Arguments of the gated controllers that have a `type` but neither a
/// validate nor a sanitize callback.
fn is_sanitize_stage(route: &str, name: &str) -> bool {
    matches!(
        (route, name),
        (
            crate::block_types::COLLECTION
                | crate::block_types::NAMESPACE
                | crate::block_types::ITEM,
            "namespace"
        ) | (crate::block_types::ITEM, "name")
            | (crate::oembed::PROXY, "url" | "format" | "discover")
            | (crate::icons::ICONS | crate::icons::SCOPED, "collection")
            | (crate::icons::ICON, "name")
            | (crate::icons::COLLECTION, "slug")
            | (crate::plugins::COLLECTION, "slug" | "status")
            | ("/wp/v2/block-directory/search", "term")
            | ("/wp-abilities/v1/abilities", "page" | "per_page" | "meta")
            | (
                "/wp/v2/pattern-directory/patterns",
                "category" | "keyword" | "slug" | "offset" | "order" | "orderby"
            )
    )
}

pub(crate) fn invalid_response(invalid: Vec<Invalid>) -> RestResponse {
    let names: Vec<&str> = invalid.iter().map(|i| i.name).collect();
    let mut params = PhpArray::new();
    let mut details = PhpArray::new();
    for item in invalid {
        params.insert(key(item.name), text(item.message.as_bytes()));
        if !item.code.is_empty() {
            details.insert(
                key(item.name),
                assoc(vec![
                    ("code", text(item.code.as_bytes())),
                    ("message", text(item.message.as_bytes())),
                    ("data", item.data),
                ]),
            );
        }
    }
    let message = format!("Invalid parameter(s): {}", names.join(", "));
    let mut response = RestResponse::new(assoc(vec![
        ("code", text(b"rest_invalid_param")),
        ("message", text(message.as_bytes())),
        (
            "data",
            assoc(vec![
                ("status", Value::Int(400)),
                ("params", Value::Array(params)),
                ("details", Value::Array(details)),
            ]),
        ),
    ]));
    response.status = 400;
    response
}

/// wp_parse_list for a `_fields` value.
fn parse_list(value: &Value) -> Result<Vec<Vec<u8>>, RestError> {
    match value {
        Value::String(s) => Ok(s
            .split(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x0b | b','))
            .filter(|p| !p.is_empty())
            .map(<[u8]>::to_vec)
            .collect()),
        _ => unsupported("non-string _fields"),
    }
}

/// A `_fields` hierarchy: name => (true | nested).
enum Keep {
    All,
    Some(Vec<(Vec<u8>, Keep)>),
}

fn keyed_fields(fields: &[Vec<u8>]) -> Vec<(Vec<u8>, Keep)> {
    let mut root: Vec<(Vec<u8>, Keep)> = Vec::new();
    'fields: for field in fields {
        let parts: Vec<&[u8]> = field.split(|c| *c == b'.').collect();
        let mut level = &mut root;
        for part in &parts[..parts.len() - 1] {
            let at = match level.iter().position(|(k, _)| k == part) {
                Some(at) => {
                    if matches!(level[at].1, Keep::All) {
                        continue 'fields;
                    }
                    at
                }
                None => {
                    level.push((part.to_vec(), Keep::Some(Vec::new())));
                    level.len() - 1
                }
            };
            let Keep::Some(next) = &mut level[at].1 else {
                unreachable!("checked above")
            };
            level = next;
        }
        let last = parts[parts.len() - 1].to_vec();
        match level.iter().position(|(k, _)| *k == last) {
            Some(at) => level[at].1 = Keep::All,
            None => level.push((last, Keep::All)),
        }
    }
    root
}

/// _rest_array_intersect_key_recursive.
fn intersect(value: Value, keep: &[(Vec<u8>, Keep)]) -> Value {
    let Value::Array(array) = value else {
        return value;
    };
    let mut out = PhpArray::new();
    for (k, v) in array.iter() {
        let name = match k {
            Key::Int(n) => n.to_string().into_bytes(),
            Key::String(s) => s.clone(),
        };
        if let Some((_, rule)) = keep.iter().find(|(n, _)| *n == name) {
            let v = match (v, rule) {
                (Value::Array(_), Keep::Some(nested)) => intersect(v.clone(), nested),
                _ => v.clone(),
            };
            out.insert(k.clone(), v);
        }
    }
    Value::Array(out)
}

fn is_list(array: &PhpArray) -> bool {
    array
        .iter()
        .enumerate()
        .all(|(i, (k, _))| *k == Key::Int(i as i64))
}

/// Whether a controller adds its links: get_fields_for_response lists
/// `_links` (and `_embedded` when the request has `_embed`), and the
/// controllers check rest_is_field_included( '_links' ) or ( '_embedded' ).
pub(crate) fn includes_links(get: &PhpArray) -> Result<bool, RestError> {
    match get.get(&key("_fields")) {
        None => Ok(true),
        Some(value) => {
            let fields: Vec<Vec<u8>> = parse_list(value)?
                .into_iter()
                .map(|f| wprs_auth::pluggable::php_trim(&f).to_vec())
                .collect();
            let included = |name: &[u8]| {
                fields.iter().any(|f| {
                    f == name
                        || (f.starts_with(name) && f.get(name.len()) == Some(&b'.'))
                        || (name.starts_with(f) && name.get(f.len()) == Some(&b'.'))
                })
            };
            Ok(fields.is_empty()
                || included(b"_links")
                || (get.get(&key("_embed")).is_some() && included(b"_embedded")))
        }
    }
}

/// get_fields_for_response's requested `_fields` (trimmed), or None when the
/// request has none: for controllers that test `in_array( $field, $fields )`
/// instead of rest_is_field_included.
pub(crate) fn requested_fields(get: &PhpArray) -> Result<Option<Vec<Vec<u8>>>, RestError> {
    let Some(value) = get.get(&key("_fields")) else {
        return Ok(None);
    };
    let fields: Vec<Vec<u8>> = parse_list(value)?
        .into_iter()
        .map(|f| wprs_auth::pluggable::php_trim(&f).to_vec())
        .collect();
    Ok(if fields.is_empty() {
        None
    } else {
        Some(fields)
    })
}

/// rest_filter_response_fields on non-error response data.
pub(crate) fn filter_fields(get: &PhpArray, data: Value) -> Result<Value, RestError> {
    let Some(value) = get.get(&key("_fields")) else {
        return Ok(data);
    };
    let fields: Vec<Vec<u8>> = parse_list(value)?
        .into_iter()
        .map(|f| wprs_auth::pluggable::php_trim(&f).to_vec())
        .collect();
    if fields.is_empty() {
        return Ok(data);
    }
    let keep = keyed_fields(&fields);
    Ok(match data {
        Value::Array(items) if is_list(&items) => {
            let mut out = PhpArray::new();
            for (i, (_, item)) in items.iter().enumerate() {
                out.insert(Key::Int(i as i64), intersect(item.clone(), &keep));
            }
            Value::Array(out)
        }
        other => intersect(other, &keep),
    })
}

#[cfg(test)]
mod icon_slug_tests {
    use super::icon_slug_matches;

    #[test]
    fn matches_the_pattern() {
        for ok in ["a", "core", "my-icons_2", "a\n"] {
            assert!(icon_slug_matches(ok.as_bytes()), "{ok:?}");
        }
        for bad in [
            "", "\n", "-a", "a-", "A", "a b", "a\n\n", "core/x", "\u{e9}",
        ] {
            assert!(!icon_slug_matches(bad.as_bytes()), "{bad:?}");
        }
        assert!(!icon_slug_matches(b"a\xff"));
    }
}
