//! WordPress 7.0 Gutenberg boot-based wp-admin screens:
//! - wp-admin/font-library.php (Appearance > Fonts)
//! - wp-admin/options-connectors.php (Settings > Connectors)
use super::page::{self, Admin, option_bytes};
use super::routes::Screen;
use super::{Result, menu, require_unhooked};
use crate::Ctx;
use serde_json::{Value as JsonValue, json};
use wprs_feeds::Response;
use wprs_scripts::modules::Module;

pub(crate) const SCREENS: &[Screen] = &[
    Screen::get("font-library.php", font_library),
    Screen::get("options-connectors.php", options_connectors),
];

/// Boot module asset dependencies (wp-includes/js/dist/script-modules/boot/index.min.asset.php).
const BOOT_ASSET_VERSION: &str = "97d6c844a12f1615212a";
const BOOT_SCRIPT_DEPS: &[&str] = &[
    "react",
    "react-dom",
    "react-jsx-runtime",
    "wp-components",
    "wp-compose",
    "wp-core-data",
    "wp-data",
    "wp-editor",
    "wp-element",
    "wp-html-entities",
    "wp-i18n",
    "wp-keyboard-shortcuts",
    "wp-keycodes",
    "wp-notices",
    "wp-primitives",
    "wp-private-apis",
    "wp-theme",
];

const PRELOAD_INDEX_PATH: &str = "/?_fields=description,gmt_offset,home,image_max_bit_depth,image_sizes,image_size_threshold,image_strip_meta,name,site_icon,site_icon_url,site_logo,timezone_string,url,page_for_posts,page_on_front,show_on_front";

const INIT_JS_FUNCTION: &str = "( mountId, routes, initModules ) => {\n\tconst run = async () => {\n\t\tconst mod = await import( \"@wordpress/boot\" );\n\t\tmod.initSinglePage( { mountId, routes, initModules } );\n\t};\n\tif ( document.readyState === \"loading\" ) {\n\t\tdocument.addEventListener( \"DOMContentLoaded\", run );\n\t} else {\n\t\trun();\n\t}\n}";

const CRITICAL_STYLE: &str = "\t<style>\n\t\t/* Critical styles to prevent layout shifts - inlined for immediate application */\n\n\t\t#wpwrap {\n\t\t\toverflow-y: auto;\n\t\t}\n\t\tbody.js {\n\t\t\tbackground: #fff;\n\t\t}\n\n\t\t/* Reset wp-admin padding */\n\t\tbody.js #wpcontent {\n\t\t\tpadding-inline-start: 0;\n\t\t}\n\t\tbody.js #wpbody-content {\n\t\t\tpadding-bottom: 0;\n\t\t}\n\n\t\t/* Hide legacy admin elements */\n\t\tbody.js #wpbody-content > div:not(.boot-layout-container):not(#screen-meta) {\n\t\t\tdisplay: none;\n\t\t}\n\t\tbody.js #wpfooter {\n\t\t\tdisplay: none;\n\t\t}\n\n\t\t/* Accessibility regions */\n\t\t.a11y-speak-region {\n\t\t\tinset-inline-start: -1px;\n\t\t\ttop: -1px;\n\t\t}\n\n\t\t/* Admin menu indicators */\n\t\tul#adminmenu a.wp-has-current-submenu::after,\n\t\tul#adminmenu > li.current > a.current::after {\n\t\t\tborder-inline-end-color: #fff;\n\t\t}\n\n\t\t/* Media frame fix */\n\t\t.media-frame select.attachment-filters:last-of-type {\n\t\t\twidth: auto;\n\t\t\tmax-width: 100%;\n\t\t}\n\n\t\t/* Responsive overflow fix for #wpwrap */\n\t\t@media (min-width: 782px) {\n\t\t\t#wpwrap {\n\t\t\t\toverflow-y: initial;\n\t\t\t}\n\t\t}\n\t</style>\n";

struct RouteSpec {
    name: &'static str,
    path: &'static str,
    content_ver: Option<&'static str>,
    content_module_deps: &'static [(&'static str, &'static str)],
    route_ver: Option<&'static str>,
    route_module_deps: &'static [(&'static str, &'static str)],
}

const FONT_LIBRARY_ROUTES: &[RouteSpec] = &[
    RouteSpec {
        name: "font-list",
        path: "/font-list",
        content_ver: Some("94d7f535d3ed8ffb3a10"),
        content_module_deps: &[
            ("@wordpress/a11y", "static"),
            ("@wordpress/route", "static"),
        ],
        route_ver: Some("5bf837c01b0b1bb1bc6f"),
        route_module_deps: &[],
    },
    RouteSpec {
        name: "fonts-home",
        path: "/",
        content_ver: None,
        content_module_deps: &[],
        route_ver: Some("63fba8ad1ac5f2b9aba8"),
        route_module_deps: &[("@wordpress/route", "static")],
    },
];

const OPTIONS_CONNECTORS_ROUTES: &[RouteSpec] = &[RouteSpec {
    name: "connectors-home",
    path: "/",
    content_ver: Some("2d1e1deff36091f228ab"),
    content_module_deps: &[
        ("@wordpress/a11y", "static"),
        ("@wordpress/connectors", "static"),
        ("@wordpress/route", "static"),
    ],
    route_ver: Some("f3b33cd01621a8692a0f"),
    route_module_deps: &[],
}];

fn font_library(ctx: &mut Ctx, pagenow: &'static str, _query: &str) -> Result<Response> {
    let mut admin = match super::screens::bootstrap(ctx, pagenow, "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if !admin.can(ctx, "edit_theme_options")? {
        return super::screens::die(
            ctx,
            &admin,
            "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to manage fonts on this site.</p>",
            None,
            403,
        );
    }
    admin.title = "Fonts".into();
    serve_boot_page(
        ctx,
        &mut admin,
        "font-library",
        "Fonts",
        "The Fonts screen requires JavaScript. Please enable JavaScript in your browser settings to install and manage fonts.",
    )
}

fn options_connectors(ctx: &mut Ctx, pagenow: &'static str, _query: &str) -> Result<Response> {
    let mut admin = match super::screens::bootstrap(ctx, pagenow, "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if !admin.can(ctx, "manage_options")? {
        return super::screens::die(
            ctx,
            &admin,
            "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to manage connectors on this site.</p>",
            None,
            403,
        );
    }
    require_unhooked(ctx, "wp_connectors_init")?;
    require_unhooked(ctx, "wp_supports_ai")?;
    require_unhooked(ctx, "file_mod_allowed")?;
    admin.title = "Connectors".into();
    serve_boot_page(
        ctx,
        &mut admin,
        "options-connectors",
        "Connectors",
        "The Connectors screen requires JavaScript. Please enable JavaScript in your browser settings to manage your connectors.",
    )
}

/// Hooked to `admin_enqueue_scripts` (priority 10, after default-filters.php)
/// by `wp-includes/build/pages/{slug}/page-wp-admin.php`.
pub(crate) fn admin_enqueue_scripts(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    match admin.screen.id.as_str() {
        "font-library" => {
            enqueue_boot_assets(ctx, admin, "font-library", FONT_LIBRARY_ROUTES, None)
        }
        "options-connectors" => {
            let data = connectors_script_module_data(ctx)?;
            enqueue_boot_assets(
                ctx,
                admin,
                "options-connectors",
                OPTIONS_CONNECTORS_ROUTES,
                Some(data),
            )
        }
        _ => Ok(()),
    }
}

fn enqueue_boot_assets(
    ctx: &mut Ctx,
    admin: &mut Admin,
    slug: &str,
    routes: &[RouteSpec],
    module_data: Option<String>,
) -> Result<()> {
    let page_id = format!("{slug}-wp-admin");
    require_unhooked(ctx, &format!("{page_id}_init"))?;
    require_unhooked(ctx, &format!("{page_id}_boot_dependencies"))?;

    // Preload REST API data (wp_*_wp_admin_preload_data).
    let preload_paths = [
        (PRELOAD_INDEX_PATH.to_string(), "GET"),
        ("/wp/v2/settings".to_string(), "OPTIONS"),
    ];
    let preload_data = wprs_rest::preload(ctx, &preload_paths).map_err(|e| format!("{e:?}"))?;
    let preload_bytes =
        wprs_rest::json::encode_with(&preload_data, wprs_rest::json::Flags::default())
            .map_err(|e| format!("{e:?}"))?;
    let preload_json = String::from_utf8_lossy(&preload_bytes);
    admin.scripts.add_inline_script(
        "wp-api-fetch",
        &format!("wp.apiFetch.use( wp.apiFetch.createPreloadingMiddleware( {preload_json} ) );"),
        true,
    );

    // Register route modules and build $routes + $boot_dependencies.
    let mut routes_json = Vec::with_capacity(routes.len());
    let mut boot_deps = vec![("@wordpress/boot".to_string(), "static".to_string())];
    for route in routes {
        let mut entry = serde_json::Map::new();
        entry.insert("path".into(), JsonValue::String(route.path.into()));
        let content_handle = if let Some(ver) = route.content_ver {
            let handle = format!("wp/routes/{}/content", route.name);
            admin.modules.deregister(&handle);
            admin.modules.register(Module {
                id: handle.clone(),
                src: format!(
                    "{{{{site_url}}}}/wp-includes/build/routes/{}/content.min.js",
                    route.name
                ),
                version: Some(ver.into()),
                dependencies: route
                    .content_module_deps
                    .iter()
                    .map(|(id, import)| ((*id).into(), (*import).into()))
                    .collect(),
                in_footer: false,
                fetchpriority: "auto",
            });
            entry.insert("content_module".into(), JsonValue::String(handle.clone()));
            Some(handle)
        } else {
            None
        };
        let route_handle = if let Some(ver) = route.route_ver {
            let handle = format!("wp/routes/{}/route", route.name);
            admin.modules.deregister(&handle);
            admin.modules.register(Module {
                id: handle.clone(),
                src: format!(
                    "{{{{site_url}}}}/wp-includes/build/routes/{}/route.min.js",
                    route.name
                ),
                version: Some(ver.into()),
                dependencies: route
                    .route_module_deps
                    .iter()
                    .map(|(id, import)| ((*id).into(), (*import).into()))
                    .collect(),
                in_footer: false,
                fetchpriority: "auto",
            });
            entry.insert("route_module".into(), JsonValue::String(handle.clone()));
            Some(handle)
        } else {
            None
        };
        if let Some(h) = route_handle {
            boot_deps.push((h, "static".into()));
        }
        if let Some(h) = content_handle {
            boot_deps.push((h, "dynamic".into()));
        }
        routes_json.push(JsonValue::Object(entry));
    }

    // Register prerequisites script + inline init.
    let prereq_handle = format!("{page_id}-prerequisites");
    let mount_id = format!("{page_id}-app");
    admin.scripts.add(wprs_scripts::Dependency::new(
        &prereq_handle,
        None,
        BOOT_SCRIPT_DEPS,
        wprs_scripts::Ver::Text(BOOT_ASSET_VERSION.into()),
        true,
    ));
    let routes_encoded = serde_json::to_string(&routes_json).map_err(|e| e.to_string())?;
    let init_script = format!("( {INIT_JS_FUNCTION} )( \"{mount_id}\", {routes_encoded}, [] );");
    admin
        .scripts
        .add_inline_script(&prereq_handle, &init_script, true);

    // Register prerequisites style (subset of BOOT_SCRIPT_DEPS that are registered styles).
    let style_deps: Vec<&str> = BOOT_SCRIPT_DEPS
        .iter()
        .copied()
        .filter(|h| admin.styles.get(h).is_some())
        .collect();
    admin.styles.add(wprs_scripts::Dependency::new(
        &prereq_handle,
        None,
        &style_deps,
        wprs_scripts::Ver::Text(BOOT_ASSET_VERSION.into()),
        false,
    ));

    // Register boot loader script module ($version defaults to false -> WP version 7.2).
    admin.modules.register(Module {
        id: page_id.clone(),
        src: format!("{{{{site_url}}}}/wp-includes/build/pages/{slug}/loader.js"),
        version: Some("7.2".into()),
        dependencies: boot_deps,
        in_footer: false,
        fetchpriority: "auto",
    });
    if let Some(data) = module_data {
        admin.modules.set_data(&page_id, data);
    }

    // Enqueue prerequisites script, boot module, prerequisites style.
    admin.enqueue_script(&prereq_handle)?;
    admin.modules.enqueue(&page_id).map_err(|e| e.to_string())?;
    admin.enqueue_style(&prereq_handle)?;
    Ok(())
}

fn serve_boot_page(
    ctx: &mut Ctx,
    admin: &mut Admin,
    slug: &str,
    title: &str,
    js_required_message: &str,
) -> Result<Response> {
    let mount_id = format!("{slug}-wp-admin-app");
    let menu_html = menu::output(ctx, admin)?;
    let mut body = page::header(ctx, admin, &menu_html)?;
    let content = format!(
        "<div class=\"wrap hide-if-js\">\n\t<h1 class=\"wp-heading-inline\">{title}</h1>\n\t<div class=\"notice notice-error hide-if-js\"><p>{js_required_message}</p></div></div>\n{CRITICAL_STYLE}\t<div id=\"{mount_id}\" class=\"boot-layout-container\"></div>\n\t"
    );
    body.extend(content.into_bytes());
    body.extend(page::footer(ctx, admin)?);
    let headers = page::response_headers(ctx, admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// _wp_connectors_get_connector_script_module_data() for the default built-in
/// connectors (wp_supports_ai() true, default AI providers + Akismet).
fn connectors_script_module_data(ctx: &mut Ctx) -> Result<String> {
    let plugin_dir = crate::login::INSTALL_ROOT
        .get()
        .cloned()
        .unwrap_or_default()
        .join("wp-content/plugins");
    let active: Vec<String> = match page::option(ctx, "active_plugins")? {
        wprs_php::Value::Array(items) => items
            .iter()
            .filter_map(|(_, v)| match v {
                wprs_php::Value::String(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let plugin_state = |file: &str| -> (bool, bool) {
        let is_activated = active.iter().any(|p| p == file);
        let is_installed = is_activated || plugin_dir.join(file).is_file();
        (is_installed, is_activated)
    };
    let (akismet_installed, akismet_activated) = plugin_state("akismet/akismet.php");
    let (anthropic_installed, anthropic_activated) =
        plugin_state("ai-provider-for-anthropic/plugin.php");
    let (google_installed, google_activated) = plugin_state("ai-provider-for-google/plugin.php");
    let (openai_installed, openai_activated) = plugin_state("ai-provider-for-openai/plugin.php");

    let akismet_key = option_bytes(ctx, "wordpress_api_key")?;
    let akismet_source = if akismet_key.is_empty() {
        "none"
    } else {
        "database"
    };
    let akismet_connected = akismet_source != "none";

    let ai_source = |ctx: &mut Ctx, setting: &str| -> Result<&'static str> {
        let val = option_bytes(ctx, setting)?;
        Ok(if val.is_empty() { "none" } else { "database" })
    };
    let anthropic_source = ai_source(ctx, "connectors_ai_anthropic_api_key")?;
    let google_source = ai_source(ctx, "connectors_ai_google_api_key")?;
    let openai_source = ai_source(ctx, "connectors_ai_openai_api_key")?;

    let payload = json!({
        "connectors": {
            "akismet": {
                "name": "Akismet Anti-spam",
                "description": "Protect your site from spam.",
                "logoUrl": null,
                "type": "spam_filtering",
                "authentication": {
                    "method": "api_key",
                    "settingName": "wordpress_api_key",
                    "credentialsUrl": "https://akismet.com/get/",
                    "keySource": akismet_source,
                    "isConnected": akismet_connected,
                },
                "plugin": {
                    "file": "akismet/akismet.php",
                    "isInstalled": akismet_installed,
                    "isActivated": akismet_activated,
                },
            },
            "anthropic": {
                "name": "Anthropic",
                "description": "Text generation with Claude.",
                "logoUrl": null,
                "type": "ai_provider",
                "authentication": {
                    "method": "api_key",
                    "settingName": "connectors_ai_anthropic_api_key",
                    "credentialsUrl": "https://platform.claude.com/settings/keys",
                    "keySource": anthropic_source,
                    "isConnected": false,
                },
                "plugin": {
                    "file": "ai-provider-for-anthropic/plugin.php",
                    "isInstalled": anthropic_installed,
                    "isActivated": anthropic_activated,
                },
            },
            "google": {
                "name": "Google",
                "description": "Text and image generation with Gemini and Imagen.",
                "logoUrl": null,
                "type": "ai_provider",
                "authentication": {
                    "method": "api_key",
                    "settingName": "connectors_ai_google_api_key",
                    "credentialsUrl": "https://aistudio.google.com/api-keys",
                    "keySource": google_source,
                    "isConnected": false,
                },
                "plugin": {
                    "file": "ai-provider-for-google/plugin.php",
                    "isInstalled": google_installed,
                    "isActivated": google_activated,
                },
            },
            "openai": {
                "name": "OpenAI",
                "description": "Text and image generation with GPT and Dall-E.",
                "logoUrl": null,
                "type": "ai_provider",
                "authentication": {
                    "method": "api_key",
                    "settingName": "connectors_ai_openai_api_key",
                    "credentialsUrl": "https://platform.openai.com/api-keys",
                    "keySource": openai_source,
                    "isConnected": false,
                },
                "plugin": {
                    "file": "ai-provider-for-openai/plugin.php",
                    "isInstalled": openai_installed,
                    "isActivated": openai_activated,
                },
            },
        },
        "isFileModDisabled": false,
    });
    let encoded = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    Ok(encoded.replace('<', "\\u003C").replace('>', "\\u003E"))
}
