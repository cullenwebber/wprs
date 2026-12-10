//! Route table registered by create_initial_rest_routes and the other default
//! rest_api_init callbacks in the pinned WordPress 7.1.4 source, in registration
//! order, with each route's handler methods. Generated from
//! `rest_get_server()->get_routes()` on the reference installation.
/// Routes WP_REST_Attachments_Controller registers only while
/// wp_is_client_side_media_processing_enabled().
pub const CLIENT_MEDIA_ROUTES: &[&str] = &[
    r#"/wp/v2/media/(?P<id>[\d]+)/sideload"#,
    r#"/wp/v2/media/(?P<id>[\d]+)/finalize"#,
];

pub const ROUTES: &[(&str, &[&str])] = &[
    (r#"/"#, &["GET"]),
    (r#"/batch/v1"#, &["POST"]),
    (r#"/oembed/1.0"#, &["GET"]),
    (r#"/oembed/1.0/embed"#, &["GET"]),
    (r#"/oembed/1.0/proxy"#, &["GET"]),
    (r#"/wp/v2"#, &["GET"]),
    (r#"/wp/v2/posts"#, &["GET", "POST"]),
    (
        r#"/wp/v2/posts/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/posts/(?P<parent>[\d]+)/revisions"#, &["GET"]),
    (
        r#"/wp/v2/posts/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"#,
        &["GET", "DELETE"],
    ),
    (r#"/wp/v2/posts/(?P<id>[\d]+)/autosaves"#, &["GET", "POST"]),
    (
        r#"/wp/v2/posts/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"#,
        &["GET"],
    ),
    (r#"/wp/v2/pages"#, &["GET", "POST"]),
    (
        r#"/wp/v2/pages/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/pages/(?P<parent>[\d]+)/revisions"#, &["GET"]),
    (
        r#"/wp/v2/pages/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"#,
        &["GET", "DELETE"],
    ),
    (r#"/wp/v2/pages/(?P<id>[\d]+)/autosaves"#, &["GET", "POST"]),
    (
        r#"/wp/v2/pages/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"#,
        &["GET"],
    ),
    (r#"/wp/v2/media"#, &["GET", "POST"]),
    (
        r#"/wp/v2/media/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/media/(?P<id>[\d]+)/post-process"#, &["POST"]),
    (r#"/wp/v2/media/(?P<id>[\d]+)/edit"#, &["POST"]),
    (r#"/wp/v2/media/(?P<id>[\d]+)/sideload"#, &["POST"]),
    (r#"/wp/v2/media/(?P<id>[\d]+)/finalize"#, &["POST"]),
    (r#"/wp/v2/menu-items"#, &["GET", "POST"]),
    (
        r#"/wp/v2/menu-items/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (
        r#"/wp/v2/menu-items/(?P<id>[\d]+)/autosaves"#,
        &["GET", "POST"],
    ),
    (
        r#"/wp/v2/menu-items/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"#,
        &["GET"],
    ),
    (r#"/wp/v2/blocks"#, &["GET", "POST"]),
    (
        r#"/wp/v2/blocks/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/blocks/(?P<parent>[\d]+)/revisions"#, &["GET"]),
    (
        r#"/wp/v2/blocks/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"#,
        &["GET", "DELETE"],
    ),
    (r#"/wp/v2/blocks/(?P<id>[\d]+)/autosaves"#, &["GET", "POST"]),
    (
        r#"/wp/v2/blocks/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"#,
        &["GET"],
    ),
    (
        r#"/wp/v2/templates/(?P<parent>([^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)[\/\w%-]+)/revisions"#,
        &["GET"],
    ),
    (
        r#"/wp/v2/templates/(?P<parent>([^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)[\/\w%-]+)/revisions/(?P<id>[\d]+)"#,
        &["GET", "DELETE"],
    ),
    (
        r#"/wp/v2/templates/(?P<id>([^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)[\/\w%-]+)/autosaves"#,
        &["GET", "POST"],
    ),
    (
        r#"/wp/v2/templates/(?P<parent>([^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)[\/\w%-]+)/autosaves/(?P<id>[\d]+)"#,
        &["GET"],
    ),
    (r#"/wp/v2/templates"#, &["GET", "POST"]),
    (r#"/wp/v2/templates/lookup"#, &["GET"]),
    (
        r#"/wp/v2/templates/(?P<id>([^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)[\/\w%-]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (
        r#"/wp/v2/template-parts/(?P<parent>([^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)[\/\w%-]+)/revisions"#,
        &["GET"],
    ),
    (
        r#"/wp/v2/template-parts/(?P<parent>([^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)[\/\w%-]+)/revisions/(?P<id>[\d]+)"#,
        &["GET", "DELETE"],
    ),
    (
        r#"/wp/v2/template-parts/(?P<id>([^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)[\/\w%-]+)/autosaves"#,
        &["GET", "POST"],
    ),
    (
        r#"/wp/v2/template-parts/(?P<parent>([^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)[\/\w%-]+)/autosaves/(?P<id>[\d]+)"#,
        &["GET"],
    ),
    (r#"/wp/v2/template-parts"#, &["GET", "POST"]),
    (r#"/wp/v2/template-parts/lookup"#, &["GET"]),
    (
        r#"/wp/v2/template-parts/(?P<id>([^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)[\/\w%-]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (
        r#"/wp/v2/global-styles/(?P<parent>[\d]+)/revisions"#,
        &["GET"],
    ),
    (
        r#"/wp/v2/global-styles/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"#,
        &["GET"],
    ),
    (
        r#"/wp/v2/global-styles/themes/(?P<stylesheet>[\/\s%\w\.\(\)\[\]\@_\-]+)/variations"#,
        &["GET"],
    ),
    (
        r#"/wp/v2/global-styles/themes/(?P<stylesheet>[^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)"#,
        &["GET"],
    ),
    (
        r#"/wp/v2/global-styles/(?P<id>[\/\d+]+)"#,
        &["GET", "POST", "PUT", "PATCH"],
    ),
    (r#"/wp/v2/navigation"#, &["GET", "POST"]),
    (
        r#"/wp/v2/navigation/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/navigation/(?P<parent>[\d]+)/revisions"#, &["GET"]),
    (
        r#"/wp/v2/navigation/(?P<parent>[\d]+)/revisions/(?P<id>[\d]+)"#,
        &["GET", "DELETE"],
    ),
    (
        r#"/wp/v2/navigation/(?P<id>[\d]+)/autosaves"#,
        &["GET", "POST"],
    ),
    (
        r#"/wp/v2/navigation/(?P<parent>[\d]+)/autosaves/(?P<id>[\d]+)"#,
        &["GET"],
    ),
    (r#"/wp/v2/font-families"#, &["GET", "POST"]),
    (
        r#"/wp/v2/font-families/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (
        r#"/wp/v2/font-families/(?P<font_family_id>[\d]+)/font-faces"#,
        &["GET", "POST"],
    ),
    (
        r#"/wp/v2/font-families/(?P<font_family_id>[\d]+)/font-faces/(?P<id>[\d]+)"#,
        &["GET", "DELETE"],
    ),
    (r#"/wp/v2/types"#, &["GET"]),
    (r#"/wp/v2/types/(?P<type>[\w-]+)"#, &["GET"]),
    (r#"/wp/v2/statuses"#, &["GET"]),
    (r#"/wp/v2/statuses/(?P<status>[\w-]+)"#, &["GET"]),
    (r#"/wp/v2/taxonomies"#, &["GET"]),
    (r#"/wp/v2/taxonomies/(?P<taxonomy>[\w-]+)"#, &["GET"]),
    (r#"/wp/v2/categories"#, &["GET", "POST"]),
    (
        r#"/wp/v2/categories/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/tags"#, &["GET", "POST"]),
    (
        r#"/wp/v2/tags/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/menus"#, &["GET", "POST"]),
    (
        r#"/wp/v2/menus/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/wp_pattern_category"#, &["GET", "POST"]),
    (
        r#"/wp/v2/wp_pattern_category/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/users"#, &["GET", "POST"]),
    (
        r#"/wp/v2/users/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (
        r#"/wp/v2/users/me"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (
        r#"/wp/v2/users/(?P<user_id>(?:[\d]+|me))/application-passwords"#,
        &["GET", "POST", "DELETE"],
    ),
    (
        r#"/wp/v2/users/(?P<user_id>(?:[\d]+|me))/application-passwords/introspect"#,
        &["GET"],
    ),
    (
        r#"/wp/v2/users/(?P<user_id>(?:[\d]+|me))/application-passwords/(?P<uuid>[\w\-]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/comments"#, &["GET", "POST"]),
    (
        r#"/wp/v2/comments/(?P<id>[\d]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/search"#, &["GET"]),
    (
        r#"/wp/v2/block-renderer/(?P<name>[a-z0-9-]+/[a-z0-9-]+)"#,
        &["GET", "POST"],
    ),
    (r#"/wp/v2/block-types"#, &["GET"]),
    (
        r#"/wp/v2/block-types/(?P<namespace>[a-zA-Z0-9_-]+)"#,
        &["GET"],
    ),
    (
        r#"/wp/v2/block-types/(?P<namespace>[a-zA-Z0-9_-]+)/(?P<name>[a-zA-Z0-9_-]+)"#,
        &["GET"],
    ),
    (r#"/wp/v2/settings"#, &["GET", "POST", "PUT", "PATCH"]),
    (r#"/wp/v2/themes"#, &["GET"]),
    (
        r#"/wp/v2/themes/(?P<stylesheet>[^\/:<>\*\?"\|]+(?:\/[^\/:<>\*\?"\|]+)?)"#,
        &["GET"],
    ),
    (r#"/wp/v2/plugins"#, &["GET", "POST"]),
    (
        r#"/wp/v2/plugins/(?P<plugin>[^.\/]+(?:\/[^.\/]+)?)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/sidebars"#, &["GET"]),
    (
        r#"/wp/v2/sidebars/(?P<id>[\w-]+)"#,
        &["GET", "POST", "PUT", "PATCH"],
    ),
    (r#"/wp/v2/widget-types"#, &["GET"]),
    (r#"/wp/v2/widget-types/(?P<id>[a-zA-Z0-9_-]+)"#, &["GET"]),
    (
        r#"/wp/v2/widget-types/(?P<id>[a-zA-Z0-9_-]+)/encode"#,
        &["POST"],
    ),
    (
        r#"/wp/v2/widget-types/(?P<id>[a-zA-Z0-9_-]+)/render"#,
        &["POST"],
    ),
    (r#"/wp/v2/widgets"#, &["GET", "POST"]),
    (
        r#"/wp/v2/widgets/(?P<id>[\w\-]+)"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp/v2/block-directory/search"#, &["GET"]),
    (r#"/wp/v2/pattern-directory/patterns"#, &["GET"]),
    (r#"/wp/v2/block-patterns/patterns"#, &["GET"]),
    (r#"/wp/v2/block-patterns/categories"#, &["GET"]),
    (r#"/wp-site-health/v1"#, &["GET"]),
    (r#"/wp-site-health/v1/tests/background-updates"#, &["GET"]),
    (r#"/wp-site-health/v1/tests/loopback-requests"#, &["GET"]),
    (r#"/wp-site-health/v1/tests/https-status"#, &["GET"]),
    (r#"/wp-site-health/v1/tests/dotorg-communication"#, &["GET"]),
    (r#"/wp-site-health/v1/tests/authorization-header"#, &["GET"]),
    (r#"/wp-site-health/v1/directory-sizes"#, &["GET"]),
    (r#"/wp-site-health/v1/tests/page-cache"#, &["GET"]),
    (r#"/wp-block-editor/v1"#, &["GET"]),
    (r#"/wp-block-editor/v1/url-details"#, &["GET"]),
    (r#"/wp/v2/menu-locations"#, &["GET"]),
    (r#"/wp/v2/menu-locations/(?P<location>[\w-]+)"#, &["GET"]),
    (r#"/wp-block-editor/v1/export"#, &["GET"]),
    (r#"/wp-block-editor/v1/navigation-fallback"#, &["GET"]),
    (r#"/wp/v2/font-collections"#, &["GET"]),
    (r#"/wp/v2/font-collections/(?P<slug>[\/\w-]+)"#, &["GET"]),
    (r#"/wp-abilities/v1"#, &["GET"]),
    (r#"/wp-abilities/v1/categories"#, &["GET"]),
    (
        r#"/wp-abilities/v1/categories/(?P<slug>[a-z0-9]+(?:-[a-z0-9]+)*)"#,
        &["GET"],
    ),
    (
        r#"/wp-abilities/v1/abilities/(?P<name>[a-zA-Z0-9\-\/]+?)/run"#,
        &["GET", "POST", "PUT", "PATCH", "DELETE"],
    ),
    (r#"/wp-abilities/v1/abilities"#, &["GET"]),
    (
        r#"/wp-abilities/v1/abilities/(?P<name>[a-zA-Z0-9\-\/]+)"#,
        &["GET"],
    ),
    (crate::icons::ICONS, &["GET"]),
    (crate::icons::SCOPED, &["GET"]),
    (crate::icons::ICON, &["GET"]),
    (crate::icons::COLLECTIONS, &["GET"]),
    (crate::icons::COLLECTION, &["GET"]),
    (r#"/wp/v2/view-config"#, &["GET"]),
    (r#"/wp/v2/entity-actions"#, &["GET"]),
    (r#"/wp/v2/entity-fields"#, &["GET"]),
];
