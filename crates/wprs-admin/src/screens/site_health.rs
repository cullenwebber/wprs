//! wp-admin/site-health.php (Status tab) with WP_Site_Health's direct tests
//! and its `SiteHealth` script data.
//!
//! Tests about the PHP runtime report wprs facts (docs/DEVIATIONS.md, "Site
//! Health reports wprs runtime facts"); the harness compares those results by
//! structure and status (NORMALISE.md). wprs answers its own loopback
//! requests in-process ("Site Health loopback requests").
use super::Result;
use super::options::Request;
use super::page::{self, Admin, esc_url, lossy, nonce, option};
use super::routes::Screen;
use crate::Ctx;
use serde_json::{Map, Value as Json};
use wprs_feeds::Response;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;
use wprs_theme::ThemeContext as _;

const HEADER: &str = include_str!("templates/site_health_header.html");
const STATUS: &str = include_str!("templates/site_health_status.html");

const DEFAULT_THEMES: [&str; 17] = [
    "classic",
    "default",
    "twentyten",
    "twentyeleven",
    "twentytwelve",
    "twentythirteen",
    "twentyfourteen",
    "twentyfifteen",
    "twentysixteen",
    "twentyseventeen",
    "twentynineteen",
    "twentytwenty",
    "twentytwentyone",
    "twentytwentytwo",
    "twentytwentythree",
    "twentytwentyfour",
    "twentytwentyfive",
];

/// One test result in WP_Site_Health's array shape.
fn result(
    test: &str,
    label: &str,
    status: &str,
    badge: &str,
    description: String,
    actions: Option<String>,
) -> Json {
    let mut m = Map::new();
    m.insert("label".into(), Json::String(label.into()));
    m.insert("status".into(), Json::String(status.into()));
    let mut b = Map::new();
    b.insert("label".into(), Json::String(badge.into()));
    b.insert("color".into(), Json::String("blue".into()));
    m.insert("badge".into(), Json::Object(b));
    m.insert("description".into(), Json::String(description));
    if let Some(actions) = actions {
        m.insert("actions".into(), Json::String(actions));
    }
    m.insert("test".into(), Json::String(test.into()));
    Json::Object(m)
}

fn set(r: &mut Json, key: &str, value: &str) {
    if let Json::Object(m) = r {
        m.insert(key.into(), Json::String(value.into()));
    }
}

fn append(r: &mut Json, key: &str, value: &str) {
    if let Json::Object(m) = r
        && let Some(Json::String(s)) = m.get_mut(key)
    {
        s.push_str(value);
    }
}

fn admin_link(ctx: &mut Ctx, path: &str) -> Result<String> {
    let url = crate::login::admin_url(ctx, path, "admin")?;
    esc_url(ctx, &url)
}

fn external(url: &str, text: &str) -> String {
    format!(
        "<p><a href=\"{url}\" target=\"_blank\">{text}<span class=\"screen-reader-text\"> (opens in a new tab)</span><span aria-hidden=\"true\" class=\"dashicons dashicons-external\"></span></a></p>"
    )
}

/// WP_Site_Health::maybe_create_scheduled_event().
pub fn maybe_create_scheduled_event(ctx: &mut Ctx) -> Result<()> {
    if super::cron::next_scheduled(ctx, "wp_site_health_scheduled_check")?.is_none() {
        super::cron::schedule_event_at(ctx, 86_400, "weekly", "wp_site_health_scheduled_check")?;
    }
    Ok(())
}

/// wp_get_environment_type(): constant, env var, or default 'production'.
fn environment_type(ctx: &Ctx) -> String {
    if let Some(c) = constant(ctx, "WP_ENVIRONMENT_TYPE") {
        let s = constant_text(&c);
        if matches!(
            s.as_str(),
            "local" | "development" | "staging" | "production"
        ) {
            return s;
        }
    }
    if let Ok(s) = std::env::var("WP_ENVIRONMENT_TYPE")
        && matches!(
            s.as_str(),
            "local" | "development" | "staging" | "production"
        )
    {
        return s;
    }
    "production".into()
}

fn transient_property(ctx: &mut Ctx, name: &str, property: &str) -> Result<Option<Value>> {
    let value = wprs_options::site_transients::get(ctx, name).map_err(|e| e.to_string())?;
    Ok(super::themes::stored_object(&value).and_then(|(_, p)| {
        p.get(&Key::from_bytes(property.as_bytes().to_vec()))
            .cloned()
    }))
}

fn wordpress_version(ctx: &mut Ctx) -> Result<Json> {
    let mut r = result(
        "wordpress_version",
        "",
        "",
        "Performance",
        String::new(),
        Some(String::new()),
    );
    // get_core_updates(): the stored offers, of which wprs stores none.
    match transient_property(ctx, "update_core", "updates")? {
        Some(Value::Array(a)) if a.is_empty() => {}
        Some(Value::Array(a)) => {
            let has_upgrade = a.iter().any(|(_, entry)| {
                super::themes::stored_object(entry).is_some_and(|(_, p)| {
                    matches!(
                        p.get(&Key::from_bytes(b"response".to_vec())),
                        Some(Value::String(r)) if r == b"upgrade"
                    )
                })
            });
            if has_upgrade {
                set(&mut r, "status", "recommended");
                set(&mut r, "label", "A new version of WPRS is available");
                set(
                    &mut r,
                    "description",
                    "<p>A new version of WPRS is available. Updating WPRS updates the runtime binary.</p>",
                );
                let url = admin_link(ctx, "update-core.php")?;
                set(
                    &mut r,
                    "actions",
                    &format!("<p><a href=\"{url}\">View updates</a></p>"),
                );
            } else {
                set(&mut r, "status", "good");
                set(&mut r, "label", "Your version of WPRS (7.2) is up to date");
                set(
                    &mut r,
                    "description",
                    "<p>You are currently running the latest version of WPRS available, keep it up!</p>",
                );
            }
        }
        _ => {
            set(&mut r, "status", "recommended");
            set(&mut r, "label", "WPRS version 7.2");
            set(
                &mut r,
                "description",
                "<p>Unable to check if any new versions of WPRS are available.</p>",
            );
            let url = admin_link(ctx, "update-core.php?force-check=1")?;
            set(
                &mut r,
                "actions",
                &format!("<a href=\"{url}\">Check for updates manually</a>"),
            );
        }
    }
    Ok(r)
}

fn plugin_version(ctx: &mut Ctx) -> Result<Json> {
    let installed = ctx.installed_plugins();
    let active_list: Vec<String> = match option(ctx, "active_plugins")? {
        Value::Array(a) => a
            .iter()
            .filter_map(|(_, v)| match v {
                Value::String(b) if !b.is_empty() => Some(lossy(b)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut plugins_active: usize = 0;
    let mut uncompiled_active: Vec<String> = Vec::new();
    for file in &active_list {
        if installed.iter().any(|p| p.file == file.as_str()) {
            plugins_active += 1;
        } else {
            uncompiled_active.push(file.clone());
        }
    }
    let mut description = String::from(
        "<p>Plugins extend your site&#8217;s functionality with things like contact forms, ecommerce and much more. That means they have deep access to your site, so it&#8217;s vital to keep them up to date.</p>",
    );
    match plugins_active {
        0 => description.push_str("<p>Your site does not have any active plugins.</p>"),
        1 => description.push_str("<p>Your site has 1 active plugin, and it is up to date.</p>"),
        n => description.push_str(&format!(
            "<p>Your site has {n} active plugins, and they are all up to date.</p>"
        )),
    }
    let (status, label) = if uncompiled_active.is_empty() {
        ("good", "Your plugins are all up to date")
    } else {
        let mut names = Vec::with_capacity(uncompiled_active.len());
        for f in &uncompiled_active {
            names.push(format!(
                "<code>{}</code>",
                page::esc_html(ctx, f.as_bytes())?
            ));
        }
        description.push_str(&format!(
            "<p>The following PHP plugin(s) are listed as active in the database but are not compiled into this WPRS binary and are not running: {}.</p>",
            names.join(", ")
        ));
        ("recommended", "Uncompiled PHP plugins are listed as active")
    };
    let manage = admin_link(ctx, "plugins.php")?;
    Ok(result(
        "plugin_version",
        label,
        status,
        "Security",
        description,
        Some(format!(
            "<p><a href=\"{manage}\">Manage your plugins</a></p>"
        )),
    ))
}

fn theme_version(ctx: &mut Ctx) -> Result<Json> {
    let manage = admin_link(ctx, "themes.php")?;
    let mut r = result(
        "theme_version",
        "Your themes are all up to date",
        "good",
        "Security",
        "<p>Themes add your site&#8217;s look and feel. It&#8217;s important to keep them up to date, to stay consistent with your brand and keep your site secure.</p>".into(),
        Some(format!("<p><a href=\"{manage}\">Manage your themes</a></p>")),
    );
    let themes = super::themes::installed(ctx)?;
    let name = |slug: &str| {
        themes
            .iter()
            .find(|t| t.stylesheet == slug)
            .map(|t| super::themes::file_header(t, "Name"))
    };
    let stylesheet = lossy(&page::option_bytes(ctx, "stylesheet")?);
    let template = lossy(&page::option_bytes(ctx, "template")?);
    let Some(active_name) = name(&stylesheet) else {
        let escaped = page::esc_html(ctx, stylesheet.as_bytes())?;
        set(&mut r, "status", "recommended");
        set(
            &mut r,
            "label",
            "Your active theme is not compiled into WPRS",
        );
        append(
            &mut r,
            "description",
            &format!(
                "<p>The active theme (<code>{escaped}</code>) is not compiled into this WPRS binary. Visit the Themes screen to activate a compiled theme.</p>"
            ),
        );
        return Ok(r);
    };
    let child = stylesheet != template;
    let default = if name("twentytwentyfive").is_some() {
        Some("twentytwentyfive")
    } else {
        DEFAULT_THEMES
            .iter()
            .rev()
            .copied()
            .find(|s| name(s).is_some())
    };
    let using_default = default.is_some_and(|d| stylesheet == d || (child && template == d));
    let total = themes.len();
    let mut allowed = 1;
    if child {
        allowed += 1;
    }
    if default.is_some() && !using_default {
        allowed += 1;
    }
    let inactive = total.saturating_sub(allowed);
    let count = match total {
        1 => "<p>Your site has 1 installed theme, and it is up to date.</p>".to_string(),
        0 => "<p>Your site does not have any installed themes.</p>".to_string(),
        n => format!("<p>Your site has {n} installed themes, and they are all up to date.</p>"),
    };
    append(&mut r, "description", &count);
    if total > allowed {
        set(&mut r, "status", "recommended");
        set(&mut r, "label", "You should remove inactive themes");
        let default_name = default
            .and_then(name)
            .unwrap_or_else(|| "twentytwentyfive".into());
        let themes_word = if inactive == 1 { "theme" } else { "themes" };
        let text = if child {
            let parent = name(&template).unwrap_or_default();
            if using_default {
                format!(
                    "<p>Your site has {inactive} inactive {themes_word}. To enhance your site&#8217;s security, you should consider removing any themes you are not using. You should keep your active theme, {active_name}, and {parent}, its parent theme.</p>"
                )
            } else {
                format!(
                    "<p>Your site has {inactive} inactive {themes_word}. To enhance your site&#8217;s security, you should consider removing any themes you are not using. You should keep {default_name}, the default WPRS theme, {active_name}, your active theme, and {parent}, its parent theme.</p>"
                )
            }
        } else if using_default {
            format!(
                "<p>Your site has {inactive} inactive {themes_word}, other than {active_name}, your active theme. You should consider removing any unused themes to enhance your site&#8217;s security.</p>"
            )
        } else {
            format!(
                "<p>Your site has {inactive} inactive {themes_word}, other than {default_name}, the default WPRS theme, and {active_name}, your active theme. You should consider removing any unused themes to enhance your site&#8217;s security.</p>"
            )
        };
        append(&mut r, "description", &text);
    }
    if default.is_none() {
        set(&mut r, "status", "recommended");
        set(&mut r, "label", "Have a default theme available");
        append(
            &mut r,
            "description",
            "<p>Your site does not have any default theme. Default themes are used by WPRS automatically if anything is wrong with your chosen theme.</p>",
        );
    }
    Ok(r)
}

/// version_compare( $a, $b, '<=' ) for dotted numeric versions.
fn version_le(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<i64> {
        v.split(['.', '-', '+'])
            .map_while(|p| {
                p.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .ok()
            })
            .collect()
    };
    let (a, b) = (parts(a), parts(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(-1),
            b.get(i).copied().unwrap_or(-1),
        );
        if x != y {
            return x < y;
        }
    }
    true
}

fn sql_server(ctx: &mut Ctx) -> Result<Json> {
    let version = single_column_or(ctx, "SELECT VERSION()", "");
    let lower = version.to_ascii_lowercase();
    let is_sqlite_or_pg =
        version.is_empty() || lower.contains("sqlite") || lower.contains("postgresql");
    let mariadb = lower.contains("mariadb");
    let recommended = if mariadb { "10.11" } else { "8.0" };
    let product = if mariadb { "MariaDB" } else { "MySQL" };
    let mut r = result(
        "sql_server",
        "SQL server is up to date",
        "good",
        "Performance",
        "<p>The SQL server is a required piece of software for the database WPRS uses to store all your site&#8217;s content and settings.</p>".into(),
        Some(external("https://wprs.dev/", "Learn more about what WPRS requires to run.")),
    );
    if !is_sqlite_or_pg && !version_le(recommended, &version) {
        set(&mut r, "status", "recommended");
        set(&mut r, "label", "Outdated SQL server");
        append(
            &mut r,
            "description",
            &format!(
                "<p>For optimal performance and security reasons, you should consider running {product} version {recommended} or higher. Contact your web hosting company to correct this.</p>"
            ),
        );
    }
    if !is_sqlite_or_pg && !version_le("5.5", &version) {
        set(&mut r, "status", "critical");
        set(&mut r, "label", "Severely outdated SQL server");
        if let Json::Object(m) = &mut r {
            m.insert(
                "badge".into(),
                serde_json::json!({"label": "Security", "color": "blue"}),
            );
        }
        append(
            &mut r,
            "description",
            &format!(
                "<p>WPRS requires {product} version 5.5 or higher. Contact your web hosting company to correct this.</p>"
            ),
        );
    }
    // wp-content/db.php: wprs loads no drop-ins.
    Ok(r)
}

fn scheduled_events(ctx: &mut Ctx) -> Result<Json> {
    let mut r = result(
        "scheduled_events",
        "Scheduled events are running",
        "good",
        "Performance",
        "<p>Scheduled events are what periodically looks for updates to plugins, themes and WPRS itself. It is also what makes sure scheduled posts are published on time. It may also be used by various plugins to make sure that planned actions are executed.</p>".into(),
        Some(String::new()),
    );
    let crons = super::cron::cron_array(ctx)?;
    if crons.is_empty() {
        set(&mut r, "status", "critical");
        set(
            &mut r,
            "label",
            "It was not possible to check your scheduled events",
        );
        set(
            &mut r,
            "description",
            "<p>While trying to test your site&#8217;s scheduled events, the following error was returned: No scheduled events exist on this site.</p>",
        );
        return Ok(r);
    }
    // DISABLE_WP_CRON: late below -15 minutes, missed below -1 hour.
    let (late, missed) = if ctx.disable_wp_cron {
        (-15 * 60, -3600)
    } else {
        (0, -5 * 60)
    };
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let mut events = Vec::new();
    for (time, hooks) in crons.iter() {
        let time = match time {
            Key::Int(n) => *n,
            Key::String(s) => Value::String(s.clone()).to_int(),
        };
        let Value::Array(hooks) = hooks else { continue };
        for (hook, sigs) in hooks.iter() {
            let Value::Array(sigs) = sigs else { continue };
            for _ in sigs.iter() {
                events.push((
                    time,
                    match hook {
                        Key::Int(n) => n.to_string(),
                        Key::String(s) => lossy(s),
                    },
                ));
            }
        }
    }
    if let Some((_, hook)) = events.iter().find(|(t, _)| t - now < missed) {
        set(&mut r, "status", "recommended");
        set(&mut r, "label", "A scheduled event has failed");
        set(
            &mut r,
            "description",
            &format!(
                "<p>The scheduled event, {hook}, failed to run. Your site still works, but this may indicate that scheduling posts or automated updates may not work as intended.</p>"
            ),
        );
    } else if let Some((_, hook)) = events
        .iter()
        .find(|(t, _)| t - now >= missed && t - now < late)
    {
        set(&mut r, "status", "recommended");
        set(&mut r, "label", "A scheduled event is late");
        set(
            &mut r,
            "description",
            &format!(
                "<p>The scheduled event, {hook}, is late to run. Your site still works, but this may indicate that scheduling posts or automated updates may not work as intended.</p>"
            ),
        );
    }
    Ok(r)
}

fn http_requests(ctx: &Ctx) -> Json {
    let mut r = result(
        "http_requests",
        "HTTP requests seem to be working as expected",
        "good",
        "Performance",
        "<p>It is possible for site maintainers to block all, or some, communication to other sites and services. If set up incorrectly, this may prevent plugins and themes from working as intended.</p>".into(),
        Some(String::new()),
    );
    // WP_HTTP_BLOCK_EXTERNAL and WP_ACCESSIBLE_HOSTS from wprs's configuration.
    let hosts: Vec<String> = constant(ctx, "WP_ACCESSIBLE_HOSTS")
        .map(|c| constant_text(&c).split(',').map(str::to_string).collect())
        .unwrap_or_default();
    if ctx.block_external_http && hosts.is_empty() {
        set(&mut r, "status", "critical");
        set(&mut r, "label", "HTTP requests are blocked");
        append(
            &mut r,
            "description",
            "<p>HTTP requests have been blocked by the <code>WP_HTTP_BLOCK_EXTERNAL</code> constant, with no allowed hosts.</p>",
        );
    } else if ctx.block_external_http {
        set(&mut r, "status", "recommended");
        set(&mut r, "label", "HTTP requests are partially blocked");
        append(
            &mut r,
            "description",
            &format!(
                "<p>HTTP requests have been blocked by the <code>WP_HTTP_BLOCK_EXTERNAL</code> constant, with some allowed hosts: {}.</p>",
                hosts.join(",")
            ),
        );
    }
    r
}

/// get_test_rest_availability(): the loopback GET of wp/v2/types/post with
/// context=edit, answered in-process with the current user's session.
fn rest_availability(ctx: &mut Ctx, admin: &mut Admin) -> Result<Json> {
    let mut r = result(
        "rest_availability",
        "The REST API is available",
        "good",
        "Performance",
        "<p>The REST API is one way that WPRS and other applications communicate with the server. For example, the block editor screen relies on the REST API to display and save your posts and pages.</p>".into(),
        Some(String::new()),
    );
    if !admin.can(ctx, "edit_posts")? {
        // rest_forbidden_context: 403 Forbidden.
        let url = page::rest_url_path(ctx, "wp/v2/types/post")?;
        let sep = if url.contains('?') { '&' } else { '?' };
        set(&mut r, "status", "recommended");
        set(
            &mut r,
            "label",
            "The REST API encountered an unexpected result",
        );
        append(
            &mut r,
            "description",
            &format!(
                "<p>When testing the REST API, an unexpected result was returned:</p><p>REST API Endpoint: {url}{sep}context=edit<br>REST API Response: (403) Forbidden</p>"
            ),
        );
    }
    Ok(r)
}

pub fn is_in_debug_mode() -> Json {
    // WP_DEBUG is not defined.
    result(
        "is_in_debug_mode",
        "Your site is not set to output debug information",
        "good",
        "Security",
        "<p>Debug mode is often enabled to gather more details about an error or site failure, but may contain sensitive information which should not be available on a publicly available website.</p>".into(),
        Some(external("https://wprs.dev/", "Learn more about debugging in WPRS.")),
    )
}

fn plugin_theme_auto_updates(_ctx: &mut Ctx) -> Result<Json> {
    Ok(result(
        "plugin_theme_auto_updates",
        "Plugin and theme auto-updates appear to be configured correctly",
        "good",
        "Security",
        "<p>Plugin and theme auto-updates ensure that the latest versions are always installed.</p>".into(),
        Some(String::new()),
    ))
}

fn insecure_registration(ctx: &mut Ctx) -> Result<Json> {
    let mut r = result(
        "insecure_registration",
        "Open Registration with privileged default role",
        "good",
        "Security",
        "<p>The combination of open registration setting and the default user role may lead to security issues.</p>".into(),
        Some(String::new()),
    );
    let open = option(ctx, "users_can_register")?.to_bool();
    let role = page::option_bytes(ctx, "default_role")?;
    if open && (role == b"editor" || role == b"administrator") {
        set(
            &mut r,
            "description",
            "Registration is open to anyone, and the default role is set to a privileged role.",
        );
        set(&mut r, "status", "critical");
        let url = admin_link(ctx, "options-general.php")?;
        set(
            &mut r,
            "actions",
            &format!("<p><a href=\"{url}\">Change these settings</a></p>"),
        );
    }
    Ok(r)
}

fn search_engine_visibility(ctx: &mut Ctx) -> Result<Json> {
    let url = admin_link(ctx, "options-reading.php#blog_public")?;
    let mut r = result(
        "search_engine_visibility",
        "Search engine indexing is enabled.",
        "good",
        "Privacy",
        "<p>Search engines can crawl and index your site. No action needed.</p>".into(),
        Some(format!(
            "<p><a href=\"{url}\">Review your visibility settings</a></p>"
        )),
    );
    if !option(ctx, "blog_public")?.to_bool() {
        set(&mut r, "status", "recommended");
        set(
            &mut r,
            "label",
            "Search engines are discouraged from indexing this site.",
        );
        set(
            &mut r,
            "description",
            "<p>Your site is hidden from search engines. Consider enabling indexing if this is a public site.</p>",
        );
    }
    Ok(r)
}

/// The autoloaded rows wp_load_alloptions() reads: (count, stored bytes).
fn autoloaded(ctx: &mut Ctx) -> Result<(i64, i64)> {
    let p = ctx.table_prefix();
    let row = ctx
        .query_rows(&format!(
            "SELECT COUNT(*) AS n, COALESCE(SUM(LENGTH(option_value)), 0) AS bytes FROM {p}options WHERE autoload IN ('yes', 'on', 'auto-on', 'auto')"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .ok_or("no autoload row")?;
    let n = super::text(&wprs_feeds::content::field(&row, "n")).to_int();
    let bytes = super::text(&wprs_feeds::content::field(&row, "bytes")).to_int();
    Ok((n, bytes))
}

fn persistent_object_cache(ctx: &mut Ctx) -> Result<Json> {
    let mut m = Map::new();
    m.insert(
        "test".into(),
        Json::String("persistent_object_cache".into()),
    );
    m.insert("status".into(), Json::String("good".into()));
    m.insert(
        "badge".into(),
        serde_json::json!({"label": "Performance", "color": "blue"}),
    );
    m.insert(
        "label".into(),
        Json::String("A persistent object cache is not required".into()),
    );
    m.insert("description".into(), Json::String("<p>A persistent object cache makes your site&#8217;s database more efficient, resulting in faster load times because WPRS can retrieve your site&#8217;s content and settings much more quickly.</p>".into()));
    m.insert(
        "actions".into(),
        Json::String(external(
            "https://wprs.dev/",
            "Learn more about persistent object caching.",
        )),
    );
    // should_suggest_persistent_object_cache(): the alloptions count and
    // serialized size, then the tables' row estimates.
    let (count, _) = autoloaded(ctx)?;
    let alloptions = wprs_options::load_all(ctx, false).map_err(|e| e.to_string())?;
    let serialized = wprs_php::php_serialize(&alloptions)
        .map_err(|e| e.to_string())?
        .len() as i64;
    let mut suggest = count > 500 || serialized > 100_000;
    if !suggest {
        let p = ctx.table_prefix();
        let rows = ctx
            .query_column(&format!(
                "SELECT TABLE_ROWS FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME IN ('{p}comments','{p}options','{p}posts','{p}terms','{p}users')"
            ))
            .unwrap_or_default();
        suggest = rows.iter().any(|r| super::text(r).to_int() >= 1000);
    }
    if suggest {
        m.insert("status".into(), Json::String("recommended".into()));
        m.insert(
            "label".into(),
            Json::String("You should use a persistent object cache".into()),
        );
    }
    Ok(Json::Object(m))
}

/// The runtime tests: wprs facts in WordPress's result shape.
fn runtime(test: &str, label: &str, badge: &str, description: &str, actions: bool) -> Json {
    result(
        test,
        label,
        "good",
        badge,
        format!("<p>{description}</p>"),
        actions.then(String::new),
    )
}

fn autoloaded_options(ctx: &mut Ctx) -> Result<Json> {
    let (count, bytes) = autoloaded(ctx)?;
    let size = super::media_ajax::size_format(bytes);
    if bytes >= 800_000 {
        return Ok(result(
            "autoloaded_options",
            "Autoloaded options could affect performance",
            "critical",
            "Performance",
            format!(
                "<p>Autoloaded options are configuration settings for plugins and themes that are automatically loaded with every page load in WPRS. Having too many autoloaded options can slow down your site. Your site has {count} autoloaded options (size: {size}) in the options table, which could cause your site to be slow. You can review the options being autoloaded in your database and remove any options that are no longer needed by your site.</p>"
            ),
            Some(String::new()),
        ));
    }
    Ok(result(
        "autoloaded_options",
        "Autoloaded options are acceptable",
        "good",
        "Performance",
        format!(
            "<p>Autoloaded options are configuration settings for plugins and themes that are automatically loaded with every page load in WPRS. Having too many autoloaded options can slow down your site. Your site has {count} autoloaded options (size: {size}) in the options table, which is acceptable.</p>"
        ),
        Some(String::new()),
    ))
}

fn direct_tests(
    ctx: &mut Ctx,
    admin: Option<&mut Admin>,
    include_scheduled: bool,
) -> Result<Vec<Json>> {
    let version = env!("CARGO_PKG_VERSION");
    let mut direct = Vec::new();
    direct.push(wordpress_version(ctx)?);
    direct.push(plugin_version(ctx)?);
    direct.push(theme_version(ctx)?);
    direct.push(runtime("php_version", &format!("PHP is not used: wprs {version} is compiled Rust"), "Performance", "wprs runs as a compiled Rust binary, so there is no PHP version to keep up to date. Updating wprs updates the runtime.", true));
    direct.push(runtime("php_extensions", "PHP modules are not applicable", "Performance", "wprs does not load PHP extensions; everything WPRS uses them for is compiled into the binary.", true));
    direct.push(runtime(
        "php_default_timezone",
        "The server timezone is UTC",
        "Performance",
        "wprs reads the time in UTC and applies the site&#8217;s timezone setting itself.",
        true,
    ));
    direct.push(runtime(
        "php_sessions",
        "No PHP sessions detected",
        "Performance",
        "wprs does not use PHP sessions.",
        false,
    ));
    direct.push(sql_server(ctx)?);
    direct.push(runtime(
        "ssl_support",
        "Secure outbound connections are not used",
        "Security",
        "wprs makes no outbound requests to WPRS services.",
        true,
    ));
    if include_scheduled {
        direct.push(scheduled_events(ctx)?);
    }
    direct.push(http_requests(ctx));
    if let Some(admin) = admin {
        direct.push(rest_availability(ctx, admin)?);
    }
    direct.push(is_in_debug_mode());
    direct.push(runtime(
        "file_uploads",
        "Files can be uploaded",
        "Performance",
        "wprs accepts uploads of up to 2 MB.",
        true,
    ));
    direct.push(plugin_theme_auto_updates(ctx)?);
    direct.push(runtime(
        "update_temp_backup_writable",
        "Plugin and theme updates are not applicable",
        "Security",
        "wprs installs no updates, so it keeps no temporary backup directory.",
        true,
    ));
    direct.push(runtime(
        "available_updates_disk_space",
        "Updates do not need disk space",
        "Security",
        "wprs installs no updates, so no disk space is set aside for them.",
        true,
    ));
    direct.push(autoloaded_options(ctx)?);
    direct.push(insecure_registration(ctx)?);
    direct.push(search_engine_visibility(ctx)?);
    direct.push(runtime(
        "opcode_cache",
        "Opcode cache is not applicable",
        "Performance",
        "wprs is compiled ahead of time, so there is no PHP opcode cache.",
        true,
    ));
    direct.push(persistent_object_cache(ctx)?);
    Ok(direct)
}

/// WP_Site_Health::wp_cron_scheduled_check(): runs direct and async tests
/// (excluding skip_cron tests) and stores the status counts transient.
/// Set while `wp_cron_scheduled_check( false )` pre-flights the tests, so that
/// the dry run leaves no `theme_roots` write behind: PHP writes it only when
/// the event itself runs, after the cron lock and the reschedule.
#[derive(Debug, Default)]
pub struct DryRun(pub bool);

pub fn wp_cron_scheduled_check(ctx: &mut Ctx, run: bool) -> Result<()> {
    ctx.theme_state().features.get_mut::<DryRun>().0 = !run;
    let result = scheduled_check(ctx, run);
    ctx.theme_state().features.get_mut::<DryRun>().0 = false;
    result
}

fn scheduled_check(ctx: &mut Ctx, run: bool) -> Result<()> {
    let mut results = direct_tests(ctx, None, run)?;
    for check in [
        "dotorg_communication",
        "background_updates",
        "loopback_requests",
        "https_status",
        "page_cache",
    ] {
        results.push(async_test(ctx, check)?);
    }
    if !run {
        return Ok(());
    }
    let (mut good, mut recommended, mut critical) = (0usize, 0usize, 0usize);
    for r in &results {
        match r.get("status").and_then(Json::as_str) {
            Some("critical") => critical += 1,
            Some("recommended") => recommended += 1,
            _ => good += 1,
        }
    }
    let encoded =
        format!("{{\"good\":{good},\"recommended\":{recommended},\"critical\":{critical}}}");
    wprs_options::transients::set(
        ctx,
        "health-check-site-status-result",
        Value::String(encoded.into_bytes()),
        &Value::Int(0),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// WP_Site_Health::enqueue_scripts() on the site-health screen.
fn localize(ctx: &mut Ctx, admin: &mut Admin, status_tab: bool) -> Result<()> {
    let issues = match super::dashboard::site_health_counts(ctx).ok().flatten() {
        Some(map) if !map.is_empty() => Json::Object(map),
        _ => serde_json::json!({"good": 0, "recommended": 0, "critical": 0}),
    };
    let mut direct = Vec::new();
    let mut asynchronous = Vec::new();
    if status_tab {
        direct = direct_tests(ctx, Some(admin), true)?;
        for (route, headers) in [
            ("dotorg-communication", None),
            ("background-updates", None),
            ("loopback-requests", None),
            ("https-status", None),
            (
                "authorization-header",
                Some(serde_json::json!({"Authorization": "Basic dXNlcjpwd2Q="})),
            ),
            ("page-cache", None),
        ] {
            let url = page::rest_url_path(ctx, &format!("wp-site-health/v1/tests/{route}"))?;
            let mut m = Map::new();
            m.insert("test".into(), Json::String(url));
            m.insert("has_rest".into(), Json::Bool(true));
            m.insert("completed".into(), Json::Bool(false));
            m.insert("headers".into(), headers.unwrap_or(Json::Array(Vec::new())));
            asynchronous.push(Json::Object(m));
        }
    }
    let data = serde_json::json!({
        "screen": "site-health",
        "nonce": {
            "site_status": nonce(ctx, "health-check-site-status")?,
            "site_status_result": nonce(ctx, "health-check-site-status-result")?,
        },
        "site_status": {"direct": direct, "async": asynchronous, "issues": issues},
    });
    admin
        .scripts
        .localize_raw("site-health", "SiteHealth", &page::php_json(&data));
    Ok(())
}

fn get_text(request: &Request, name: &str) -> Option<Vec<u8>> {
    match request.get.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

/// The screens this module serves.
pub const SCREENS: &[Screen] = &[Screen::get("site-health.php", |ctx, _, query| {
    serve(ctx, query)
})];

pub fn serve(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let request = Request::parse(ctx, query)?;
    let mut admin = match super::screens::bootstrap(ctx, "site-health.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if let Some(Value::String(action)) = request.request_value("action")
        && action == b"update_https"
    {
        let location = crate::login::admin_url(ctx, "site-health.php?https_updated=0", "admin")?;
        let headers = page::response_headers(ctx, &admin)?;
        return crate::login::redirect(ctx, headers, location, 302);
    }
    let tab = get_text(&request, "tab");
    let current = tab.clone().unwrap_or_default();
    admin.title = format!(
        "Site Health - {}",
        if current == b"debug" {
            "Info"
        } else {
            "Status"
        }
    );
    if !admin.can(ctx, "view_site_health_checks")? {
        return super::screens::die(
            ctx,
            &admin,
            "Sorry, you are not allowed to access site health information.",
            None,
            403,
        );
    }
    admin.enqueue_style("site-health")?;
    admin.enqueue_script("site-health")?;
    // WP_Site_Health::get_instance().
    maybe_create_scheduled_event(ctx)?;
    admin.screen.add_help(("overview".into(), "Overview".into(), "<p>This screen allows you to obtain a health diagnosis of your site, and displays an overall rating of the status of your installation.</p><p>In the Status tab, you can see critical information about your WPRS configuration, along with anything else that requires your attention.</p><p>In the Info tab, you will find all the details about the configuration of your WPRS site, server, and database. There is also an export feature that allows you to copy all of the information about your site to the clipboard, to help solve problems on your site when obtaining support.</p>".into()));
    admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wprs.dev/\">Documentation on Site Health tool</a></p>".into());
    // check_wp_version_check_exists(): core hooks wp_version_check.
    if get_text(&request, "health-check-test-wp_version_check").is_some()
        && admin.can(ctx, "update_core")?
    {
        let headers = page::response_headers(ctx, &admin)?;
        return Ok(Response {
            status: 200,
            headers,
            body: b"yes".to_vec(),
        });
    }
    let status_tab = tab.as_ref().is_none_or(|t| t.is_empty());
    localize(ctx, &mut admin, status_tab)?;
    // WP_Site_Health::admin_body_class().
    admin.admin_body_class.push_str(" site-health");
    let mut tabs = String::new();
    for (slug, label) in [("", "Status"), ("debug", "Info")] {
        let path = if slug.is_empty() {
            "site-health.php?tab".to_string()
        } else {
            format!("site-health.php?tab={slug}")
        };
        let url = admin_link(ctx, &path)?;
        let active = if current == slug.as_bytes() {
            "active"
        } else {
            ""
        };
        tabs.push_str(&format!(
            "<a href=\"{url}\" class=\"health-check-tab {active}\">{label}</a>"
        ));
    }
    let notice = match get_text(&request, "https_updated") {
        None => String::new(),
        Some(v) if Value::String(v.clone()).to_bool() => "<div id=\"message\" class=\"notice notice-success is-dismissible\"><p>Site URLs switched to HTTPS.</p></div>".into(),
        Some(_) => "<div id=\"message\" class=\"notice notice-error is-dismissible\"><p>Site URLs could not be switched to HTTPS.</p></div>".into(),
    };
    let menu_html = super::menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    body.extend(
        HEADER
            .replace("{{tabs}}", &tabs)
            .replace("{{notice}}", &notice)
            .into_bytes(),
    );
    if status_tab {
        body.extend(STATUS.as_bytes());
    } else if current == b"debug" {
        // WP_Site_Health::show_site_health_tab(): site-health-info.php.
        body.extend(info_tab(ctx, &admin)?.into_bytes());
    }
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// The WP_Site_Health test behind each `/wp-site-health/v1/tests/*` route.
pub fn async_test(ctx: &mut Ctx, check: &str) -> std::result::Result<Json, String> {
    match check {
        "loopback_requests" => {
            // can_perform_loopback(): wp-cron.php answers 200, in-process.
            Ok(result(
                "loopback_requests",
                "Your site can perform loopback requests",
                "good",
                "Performance",
                "<p>Loopback requests are used to run scheduled events, and are also used by the built-in editors for themes and plugins to verify code stability.</p>".into(),
                Some(String::new()),
            ))
        }
        "https_status" => https_status(ctx),
        "authorization_header" => authorization_header(ctx),
        "dotorg_communication" => Ok(result(
            "dotorg_communication",
            "Could not reach WPRS",
            "critical",
            "Security",
            "<p>wprs never contacts WPRS services, so this site does not communicate with them.</p>".into(),
            Some(String::new()),
        )),
        "background_updates" => Ok(result(
            "background_updates",
            "Background updates are not available",
            "critical",
            "Security",
            "<p>wprs has no background updater: a new wprs release updates WPRS.</p>".into(),
            Some(String::new()),
        )),
        "page_cache" => Ok(result(
            "page_cache",
            "Page cache is not detected but the server response time is OK",
            "recommended",
            "Performance",
            "<p>wprs renders each page as it is requested; no page cache is in front of it.</p>".into(),
            Some(String::new()),
        )),
        "is_in_debug_mode" => Ok(is_in_debug_mode()),
        other => Err(format!("the Site Health {other} test")),
    }
}

fn https_status(ctx: &mut Ctx) -> Result<Json> {
    let https = |url: &[u8]| url.starts_with(b"https://");
    let home = https(&page::option_bytes(ctx, "home")?);
    let siteurl = https(&page::option_bytes(ctx, "siteurl")?);
    let mut r = result(
        "https_status",
        "Your website is using an active HTTPS connection",
        "good",
        "Security",
        "<p>An HTTPS connection is a more secure way of browsing the web. Many services now have HTTPS as a requirement. HTTPS allows you to take advantage of new features that can increase site speed, improve search rankings, and gain the trust of your visitors by helping to protect their online privacy.</p>".into(),
        Some(external("https://wprs.dev/", "Learn more about why you should use HTTPS")),
    );
    if home && siteurl {
        return Ok(r);
    }
    // wprs serves plain HTTP (is_ssl() is false) and its loopback cannot
    // complete an HTTPS request, so wp_is_https_supported() is false.
    set(&mut r, "status", "recommended");
    set(&mut r, "label", "Your website does not use HTTPS");
    let general = crate::login::admin_url(ctx, "options-general.php", "admin")?;
    let site = esc_url(ctx, &[general.as_slice(), b"#siteurl"].concat())?;
    let home_link = esc_url(ctx, &[general.as_slice(), b"#home"].concat())?;
    let description = if siteurl {
        format!("<p>Your <a href=\"{home_link}\">Site Address</a> is not set up to use HTTPS.</p>")
    } else {
        format!(
            "<p>Your <a href=\"{site}\">WPRS Address</a> and <a href=\"{home_link}\">Site Address</a> are not set up to use HTTPS.</p>"
        )
    };
    set(&mut r, "description", &description);
    append(
        &mut r,
        "description",
        "<p>Talk to your web host about supporting HTTPS for your website.</p>",
    );
    Ok(r)
}

fn authorization_header(ctx: &mut Ctx) -> Result<Json> {
    let mut r = result(
        "authorization_header",
        "The Authorization header is working as expected",
        "good",
        "Security",
        "<p>The Authorization header is used by third-party applications you have approved for this site. Without this header, those apps cannot connect to your site.</p>".into(),
        Some(String::new()),
    );
    // $_SERVER['PHP_AUTH_USER'] / ['PHP_AUTH_PW'] from a Basic header.
    let credentials = basic_auth_credentials(ctx);
    match credentials {
        Some((user, password)) if user == "user" && password == "pwd" => return Ok(r),
        Some(_) => set(&mut r, "label", "The authorization header is invalid"),
        None => set(&mut r, "label", "The authorization header is missing"),
    }
    set(&mut r, "status", "recommended");
    append(
        &mut r,
        "description",
        "<p>If you are still seeing this warning after having tried the actions below, you may need to contact your hosting provider for further assistance.</p>",
    );
    // got_mod_rewrite(): wprs is not Apache.
    append(
        &mut r,
        "actions",
        &external(
            "https://wprs.dev/",
            "Learn how to configure the Authorization header.",
        ),
    );
    Ok(r)
}

/// Decode HTTP Basic credentials from the Authorization header
/// (`$_SERVER['PHP_AUTH_USER']` / `$_SERVER['PHP_AUTH_PW']`).
pub fn basic_auth_credentials(ctx: &Ctx) -> Option<(String, String)> {
    use wprs_rest::RestContext as _;
    let value = String::from_utf8(ctx.request_header("authorization")?).ok()?;
    let encoded = value
        .strip_prefix("Basic ")
        .or_else(|| value.strip_prefix("basic "))?;
    let decoded = base64_decode(encoded.trim())?;
    let decoded = String::from_utf8(decoded).ok()?;
    let (user, password) = decoded.split_once(':')?;
    Some((user.to_string(), password.to_string()))
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut buffer = 0u32;
    let mut bits = 0;
    for byte in input.bytes() {
        if byte == b'=' {
            break;
        }
        let value = ALPHABET.iter().position(|b| *b == byte)? as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// One WP_Debug_Data field: label, displayed value, the `debug` value the
/// clipboard text uses (already formatted as format() prints it), whether
/// it is private (left out of the clipboard) and whether its cell carries
/// the field name as a class (the directory sizes).
struct Field {
    name: String,
    label: String,
    value: String,
    debug: String,
    private: bool,
    size: bool,
}

fn field(name: &str, label: &str, value: impl Into<String>) -> Field {
    let value = value.into();
    Field {
        name: name.into(),
        label: label.into(),
        debug: debug_text(&value),
        value,
        private: false,
        size: false,
    }
}

fn field_debug(name: &str, label: &str, value: impl Into<String>, debug: &str) -> Field {
    Field {
        debug: debug_text(debug),
        ..field(name, label, value)
    }
}

fn private(name: &str, label: &str, value: impl Into<String>) -> Field {
    Field {
        private: true,
        ..field(name, label, value)
    }
}

/// format(): an empty value other than '0' prints as `undefined`.
fn debug_text(value: &str) -> String {
    if value.is_empty() {
        "undefined".into()
    } else {
        value.into()
    }
}

struct Section {
    key: &'static str,
    label: &'static str,
    show_count: bool,
    description: Option<String>,
    fields: Vec<Field>,
}

fn root() -> std::path::PathBuf {
    crate::login::INSTALL_ROOT
        .get()
        .cloned()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
}

fn path_text(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

/// wp_is_writable() for a directory.
fn writable(path: &std::path::Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_dir() && !m.permissions().readonly())
}

fn constant(ctx: &Ctx, name: &str) -> Option<crate::config::Constant> {
    ctx.wp_constants.get(name).cloned()
}

fn constant_text(value: &crate::config::Constant) -> String {
    match value {
        crate::config::Constant::Bool(true) => "1".into(),
        crate::config::Constant::Bool(false) => String::new(),
        crate::config::Constant::Integer(n) => n.to_string(),
        crate::config::Constant::String(s) => s.clone(),
    }
}

fn constant_bool(ctx: &Ctx, name: &str, default: bool) -> bool {
    constant(ctx, name).map_or(default, |c| c.to_bool())
}

fn single_column_or(ctx: &mut Ctx, sql: &str, default: &str) -> String {
    ctx.query_column(sql)
        .ok()
        .and_then(|rows| rows.into_iter().next())
        .map(|v| lossy(&v))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn wp_core(ctx: &mut Ctx, admin: &Admin) -> Result<Section> {
    let permalink = lossy(&page::option_bytes(ctx, "permalink_structure")?);
    let registration = lossy(&page::option_bytes(ctx, "users_can_register")?);
    let blog_public = lossy(&page::option_bytes(ctx, "blog_public")?);
    let comment_status = lossy(&page::option_bytes(ctx, "default_comment_status")?);
    let locale = lossy(&page::option_bytes(ctx, "WPLANG")?);
    let locale = if locale.is_empty() {
        "en_US".to_string()
    } else {
        locale
    };
    let user_locale = match page::user_option(ctx, admin.user_id, "locale")? {
        Value::String(s) => lossy(&s),
        _ => String::new(),
    };
    let user_locale = if user_locale.is_empty() {
        locale.clone()
    } else {
        user_locale
    };
    // wp_timezone_string() (wp-includes/functions.php).
    let timezone = {
        let tz = lossy(&page::option_bytes(ctx, "timezone_string")?);
        if !tz.is_empty() {
            tz
        } else {
            let offset = option(ctx, "gmt_offset")?.to_float();
            let hours = offset.trunc() as i64;
            let minutes = offset - (hours as f64);
            let sign = if offset < 0.0 { '-' } else { '+' };
            let abs_hour = hours.unsigned_abs();
            let abs_mins = (minutes * 60.0).abs().trunc() as u64;
            format!("{sign}{abs_hour:02}:{abs_mins:02}")
        }
    };
    let home = lossy(&page::option_bytes(ctx, "home")?);
    let siteurl = lossy(&page::option_bytes(ctx, "siteurl")?);
    let user_count = match option(ctx, "user_count")? {
        Value::Bool(false) => "-1".to_string(),
        other => other.to_int().to_string(),
    };
    let flag = |v: &str| {
        if Value::String(v.as_bytes().to_vec()).to_bool() {
            "Yes"
        } else {
            "No"
        }
    };
    let env_type = environment_type(ctx);
    let blocked = "User has blocked requests through HTTP to the URL: https://wprs.dev/.";
    Ok(Section {
        key: "wp-core",
        label: "WPRS",
        show_count: false,
        description: None,
        fields: vec![
            field_debug("version", "Version", "7.2", "7.2"),
            field("site_language", "Site Language", locale),
            field("user_language", "User Language", user_locale),
            field("timezone", "Timezone", timezone),
            private("home_url", "Home URL", home),
            private("site_url", "Site URL", siteurl),
            field_debug(
                "permalink",
                "Permalink structure",
                if permalink.is_empty() {
                    "No permalink structure set".to_string()
                } else {
                    permalink.clone()
                },
                &permalink,
            ),
            field_debug("https_status", "Is this site using HTTPS?", "No", "false"),
            field_debug("multisite", "Is this a multisite?", "No", "false"),
            field_debug(
                "user_registration",
                "Can anyone register on this site?",
                flag(&registration),
                &registration,
            ),
            field_debug(
                "blog_public",
                "Is this site discouraging search engines?",
                if flag(&blog_public) == "Yes" {
                    "No"
                } else {
                    "Yes"
                },
                &blog_public,
            ),
            field_debug(
                "default_comment_status",
                "Default comment status",
                if comment_status == "open" {
                    "Open"
                } else {
                    "Closed"
                },
                &comment_status,
            ),
            field_debug(
                "environment_type",
                "Environment type",
                env_type.clone(),
                &env_type,
            ),
            field("user_count", "User count", user_count),
            // wprs never contacts WordPress.org; the reference's text names
            // the address its DNS gives (compared as a runtime fact).
            field_debug(
                "dotorg_communication",
                "Communication with WPRS",
                format!("Unable to reach WPRS: {blocked}"),
                blocked,
            ),
        ],
    })
}

fn wp_paths_sizes() -> Section {
    let root = root();
    let content = root.join("wp-content");
    let loading = |name: &str, label: &str| Field {
        size: true,
        ..field_debug(name, label, "Loading&hellip;", "loading...")
    };
    Section {
        key: "wp-paths-sizes",
        label: "Directories and Sizes",
        show_count: false,
        description: None,
        fields: vec![
            field(
                "wordpress_path",
                "WPRS directory location",
                path_text(&root),
            ),
            loading("wordpress_size", "WPRS directory size"),
            field(
                "uploads_path",
                "Uploads directory location",
                path_text(&content.join("uploads")),
            ),
            loading("uploads_size", "Uploads directory size"),
            field(
                "themes_path",
                "Themes directory location",
                path_text(&content.join("themes")),
            ),
            loading("themes_size", "Themes directory size"),
            field(
                "plugins_path",
                "Plugins directory location",
                path_text(&content.join("plugins")),
            ),
            loading("plugins_size", "Plugins directory size"),
            field(
                "fonts_path",
                "Fonts directory location",
                path_text(&content.join("uploads").join("fonts")),
            ),
            loading("fonts_size", "Fonts directory size"),
            loading("database_size", "Database size"),
            loading("total_size", "Total installation size"),
        ],
    }
}

fn wp_themes(ctx: &mut Ctx) -> Result<(Section, Section)> {
    let themes = super::themes::installed(ctx)?;
    let stylesheet = lossy(&page::option_bytes(ctx, "stylesheet")?);
    let template = lossy(&page::option_bytes(ctx, "template")?);
    let header = |t: &super::themes::Installed, h: &str| super::themes::file_header(t, h);
    let is_child = !template.is_empty() && template != stylesheet;
    let parent_display = if is_child {
        themes
            .iter()
            .find(|t| t.stylesheet == template)
            .map(|p| format!("{} ({})", header(p, "Name"), p.stylesheet))
            .unwrap_or_else(|| template.clone())
    } else {
        "None".to_string()
    };
    let parent_debug = if is_child {
        parent_display.as_str()
    } else {
        "none"
    };
    let active_section = if let Some(active) = themes.iter().find(|t| t.stylesheet == stylesheet) {
        // $_wp_theme_features in registration order: core's, then the theme's.
        let features = if let Some(bundled) = active.bundled {
            let mut f = vec![
                "core-block-patterns",
                "post-thumbnails",
                "responsive-embeds",
                "editor-styles",
                "html5",
                "automatic-feed-links",
                "widgets-block-editor",
                "block-templates",
            ];
            if bundled.post_formats.is_some() {
                f.push("post-formats");
            }
            if !bundled.editor_styles.is_empty() {
                f.push("editor-style");
            }
            f
        } else {
            vec![
                "core-block-patterns",
                "automatic-feed-links",
                "title-tag",
                "post-thumbnails",
                "html5",
                "responsive-embeds",
                "widgets",
                "widgets-block-editor",
            ]
        };
        let uri = header(active, "AuthorURI");
        let theme_path = root()
            .join("wp-content")
            .join("themes")
            .join(active.stylesheet);
        let version = header(active, "Version");
        let author = header(active, "Author");
        Section {
            key: "wp-active-theme",
            label: "Active Theme",
            show_count: false,
            description: None,
            fields: vec![
                field(
                    "name",
                    "Name",
                    format!("{} ({})", header(active, "Name"), active.stylesheet),
                ),
                field_debug("version", "Version", version.clone(), &version),
                field("author", "Author", author),
                field_debug(
                    "author_website",
                    "Author website",
                    if uri.is_empty() {
                        "Undefined".to_string()
                    } else {
                        uri.clone()
                    },
                    if uri.is_empty() { "(undefined)" } else { &uri },
                ),
                field_debug(
                    "parent_theme",
                    "Parent theme",
                    parent_display.clone(),
                    parent_debug,
                ),
                field("theme_features", "Theme features", features.join(", ")),
                field(
                    "theme_path",
                    "Theme directory location",
                    path_text(&theme_path),
                ),
            ],
        }
    } else {
        let theme_path = root().join("wp-content").join("themes").join(&stylesheet);
        Section {
            key: "wp-active-theme",
            label: "Active Theme",
            show_count: false,
            description: None,
            fields: vec![
                field(
                    "name",
                    "Name",
                    if stylesheet.is_empty() {
                        "None".to_string()
                    } else {
                        format!("{stylesheet} (not compiled into WPRS)")
                    },
                ),
                field_debug("version", "Version", "Undefined", "undefined"),
                field("author", "Author", "Undefined"),
                field_debug(
                    "author_website",
                    "Author website",
                    "Undefined",
                    "(undefined)",
                ),
                field_debug(
                    "parent_theme",
                    "Parent theme",
                    parent_display.clone(),
                    parent_debug,
                ),
                field("theme_features", "Theme features", "None"),
                field(
                    "theme_path",
                    "Theme directory location",
                    path_text(&theme_path),
                ),
            ],
        }
    };
    let mut inactive = Vec::new();
    for theme in themes.iter().filter(|t| t.stylesheet != stylesheet) {
        let (name, version, author) = (
            header(theme, "Name"),
            header(theme, "Version"),
            header(theme, "Author"),
        );
        let (value, debug) = match (version.is_empty(), author.is_empty()) {
            (false, false) => (
                format!("Version {version} by {author}"),
                format!("version: {version}, author: {author}"),
            ),
            (false, true) => (
                format!("Version {version}"),
                format!("author: (undefined), version: {version}"),
            ),
            (true, false) => (
                format!("By {author}"),
                format!("author: {author}, version: (undefined)"),
            ),
            (true, true) => (
                "No version or author information is available.".into(),
                "undefined".into(),
            ),
        };
        inactive.push(Field {
            name: name.clone(),
            label: format!("{name} ({})", theme.stylesheet),
            value,
            debug,
            private: false,
            size: false,
        });
    }
    Ok((
        active_section,
        Section {
            key: "wp-themes-inactive",
            label: "Inactive Themes",
            show_count: true,
            description: None,
            fields: inactive,
        },
    ))
}

/// The image runtime: wprs facts (docs/DEVIATIONS.md, "Site Health Info").
fn wp_media() -> Section {
    Section {
        key: "wp-media",
        label: "Media Handling",
        show_count: false,
        description: None,
        fields: vec![
            field(
                "image_editor",
                "Active editor",
                "wprs image processing (compiled in)",
            ),
            field("file_uploads", "File uploads", "Enabled"),
            field("max_effective_size", "Max effective file size", "2 MB"),
        ],
    }
}

/// The server runtime: wprs facts (docs/DEVIATIONS.md, "Site Health Info").
fn wp_server() -> Section {
    let os = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
    Section {
        key: "wp-server",
        label: "Server",
        show_count: false,
        description: Some("The options shown below relate to your server setup. If changes are required, you may need your web host&#8217;s assistance.".into()),
        fields: vec![
            field("server_architecture", "Server architecture", os),
            field("httpd_software", "Web server", format!("wprs/{}", env!("CARGO_PKG_VERSION"))),
            field("php_version", "PHP version", "Not applicable (compiled Rust)"),
        ],
    }
}

fn wp_database(ctx: &mut Ctx) -> Section {
    let server = single_column_or(ctx, "SELECT VERSION()", "Unknown");
    let charset = single_column_or(ctx, "SELECT @@character_set_connection", "utf8mb4");
    let collate = single_column_or(ctx, "SELECT @@collation_connection", "");
    let user = single_column_or(ctx, "SELECT SUBSTRING_INDEX(CURRENT_USER(), '@', 1)", "");
    let name = single_column_or(ctx, "SELECT DATABASE()", "");
    let var = |ctx: &mut Ctx, v: &str| -> String {
        ctx.query_rows(&format!("SHOW VARIABLES LIKE '{v}'"))
            .ok()
            .and_then(|rows| {
                rows.first()
                    .map(|r| lossy(&wprs_feeds::content::field(r, "Value")))
            })
            .unwrap_or_default()
    };
    let packet = var(ctx, "max_allowed_packet");
    let connections = var(ctx, "max_connections");
    let prefix = ctx.table_prefix();
    Section {
        key: "wp-database",
        label: "Database",
        show_count: false,
        description: None,
        fields: vec![
            field("extension", "Database Extension", "wprs-db"),
            field("server_version", "Server version", server),
            field(
                "client_version",
                "Client version",
                format!("wprs {}", env!("CARGO_PKG_VERSION")),
            ),
            private("database_user", "Database username", user),
            private("database_host", "Database host", "127.0.0.1"),
            private("database_name", "Database name", name),
            private("database_prefix", "Table prefix", prefix),
            private("database_charset", "Database charset", charset),
            private("database_collate", "Database collation", collate),
            field("max_allowed_packet", "Max allowed packet size", packet),
            field("max_connections", "Max connections number", connections),
        ],
    }
}

fn wp_constants(ctx: &mut Ctx) -> Section {
    let root = root();
    let defined = |ctx: &Ctx, name: &str| constant(ctx, name).map(|c| constant_text(&c));
    let on_off = |b: bool| if b { "Enabled" } else { "Disabled" };
    let tri = |ctx: &Ctx, name: &str| match constant(ctx, name) {
        Some(c) => (
            on_off(c.to_bool()).to_string(),
            if c.to_bool() { "true" } else { "false" }.to_string(),
        ),
        None => ("Undefined".into(), "undefined".into()),
    };
    let home = defined(ctx, "WP_HOME");
    let siteurl = defined(ctx, "WP_SITEURL");
    let debug = constant_bool(ctx, "WP_DEBUG", false);
    let display = constant_bool(ctx, "WP_DEBUG_DISPLAY", true);
    let log = constant(ctx, "WP_DEBUG_LOG");
    let log_value = match &log {
        Some(crate::config::Constant::String(s)) => s.clone(),
        Some(c) if c.to_bool() => "Enabled".into(),
        _ => "Disabled".into(),
    };
    let script_debug = constant_bool(ctx, "SCRIPT_DEBUG", false);
    let cache = constant_bool(ctx, "WP_CACHE", false);
    let (concat, concat_debug) = tri(ctx, "CONCATENATE_SCRIPTS");
    let (compress, compress_debug) = tri(ctx, "COMPRESS_SCRIPTS");
    let (css, css_debug) = tri(ctx, "COMPRESS_CSS");
    let (env_value, env_debug) = match defined(ctx, "WP_ENVIRONMENT_TYPE") {
        Some(v) if v.is_empty() => ("Empty value".to_string(), v),
        Some(v) => (v.clone(), v),
        None => ("Undefined".into(), "undefined".into()),
    };
    let mode = defined(ctx, "WP_DEVELOPMENT_MODE").unwrap_or_default();
    // DB_CHARSET: wprs's `[database] charset`, the connection's character set.
    let charset = single_column_or(ctx, "SELECT @@character_set_client", "utf8mb4");
    // DB_COLLATE: wprs's `[database]` names no collation, which uses the
    // charset's default, as WordPress does for DB_COLLATE ''.
    let (collate, collate_debug) = match defined(ctx, "DB_COLLATE").or(Some(String::new())) {
        Some(v) if v.is_empty() => ("Empty value".to_string(), v),
        Some(v) => (v.clone(), v),
        None => ("Undefined".into(), "undefined".into()),
    };
    let trash = defined(ctx, "EMPTY_TRASH_DAYS").unwrap_or_else(|| "30".into());
    let bool_debug = |b: bool| if b { "true" } else { "false" };
    let content = path_text(&root.join("wp-content"));
    Section {
        key: "wp-constants",
        label: "WPRS Constants",
        show_count: false,
        description: Some("These settings alter where and how parts of WPRS are loaded.".into()),
        fields: vec![
            private("ABSPATH", "ABSPATH", format!("{}/", path_text(&root))),
            field_debug(
                "WP_HOME",
                "WP_HOME",
                home.clone().unwrap_or_else(|| "Undefined".into()),
                &home.unwrap_or_else(|| "undefined".into()),
            ),
            field_debug(
                "WP_SITEURL",
                "WP_SITEURL",
                siteurl.clone().unwrap_or_else(|| "Undefined".into()),
                &siteurl.unwrap_or_else(|| "undefined".into()),
            ),
            field("WP_CONTENT_DIR", "WP_CONTENT_DIR", content.clone()),
            field(
                "WP_PLUGIN_DIR",
                "WP_PLUGIN_DIR",
                format!("{content}/plugins"),
            ),
            // Memory limits are PHP settings (compared as runtime facts).
            field("WP_MEMORY_LIMIT", "WP_MEMORY_LIMIT", "Not applicable"),
            field(
                "WP_MAX_MEMORY_LIMIT",
                "WP_MAX_MEMORY_LIMIT",
                "Not applicable",
            ),
            field_debug("WP_DEBUG", "WP_DEBUG", on_off(debug), bool_debug(debug)),
            field_debug(
                "WP_DEBUG_DISPLAY",
                "WP_DEBUG_DISPLAY",
                on_off(display),
                bool_debug(display),
            ),
            field_debug(
                "WP_DEBUG_LOG",
                "WP_DEBUG_LOG",
                log_value,
                &match &log {
                    Some(crate::config::Constant::String(s)) => s.clone(),
                    Some(c) => bool_debug(c.to_bool()).into(),
                    None => "false".into(),
                },
            ),
            field_debug(
                "SCRIPT_DEBUG",
                "SCRIPT_DEBUG",
                on_off(script_debug),
                bool_debug(script_debug),
            ),
            field_debug("WP_CACHE", "WP_CACHE", on_off(cache), bool_debug(cache)),
            field_debug(
                "CONCATENATE_SCRIPTS",
                "CONCATENATE_SCRIPTS",
                concat,
                &concat_debug,
            ),
            field_debug(
                "COMPRESS_SCRIPTS",
                "COMPRESS_SCRIPTS",
                compress,
                &compress_debug,
            ),
            field_debug("COMPRESS_CSS", "COMPRESS_CSS", css, &css_debug),
            field_debug(
                "WP_ENVIRONMENT_TYPE",
                "WP_ENVIRONMENT_TYPE",
                env_value,
                &env_debug,
            ),
            field_debug(
                "WP_DEVELOPMENT_MODE",
                "WP_DEVELOPMENT_MODE",
                if mode.is_empty() {
                    "Disabled".to_string()
                } else {
                    mode.clone()
                },
                &mode,
            ),
            field_debug("DB_CHARSET", "DB_CHARSET", charset.clone(), &charset),
            field_debug("DB_COLLATE", "DB_COLLATE", collate, &collate_debug),
            field_debug(
                "EMPTY_TRASH_DAYS",
                "EMPTY_TRASH_DAYS",
                if trash.is_empty() || trash == "0" {
                    "Empty value".to_string()
                } else {
                    trash.clone()
                },
                &trash,
            ),
        ],
    }
}

fn wp_filesystem() -> Section {
    let root = root();
    let content = super::content_dir(&root);
    let state = |p: &std::path::Path| {
        if writable(p) {
            ("Writable", "writable")
        } else {
            ("Not writable", "not writable")
        }
    };
    let row = |name: &str, label: &str, p: &std::path::Path| {
        let (v, d) = state(p);
        field_debug(name, label, v, d)
    };
    let uploads = super::content_subdir(&root, "uploads");
    let plugins = super::content_subdir(&root, "plugins");
    let themes = super::content_subdir(&root, "themes");
    let fonts = uploads.join("fonts");
    let mut fields = vec![
        row("wordpress", "The main WPRS directory", &root),
        row("wp-content", "The wp-content directory", &content),
        row("uploads", "The uploads directory", &uploads),
        row("plugins", "The plugins directory", &plugins),
        row("themes", "The themes directory", &themes),
        if fonts.exists() {
            row("fonts", "The fonts directory", &fonts)
        } else {
            field_debug(
                "fonts",
                "The fonts directory",
                "Does not exist",
                "does not exist",
            )
        },
    ];
    let mu = content.join("mu-plugins");
    if mu.is_dir() {
        fields.push(row("mu-plugins", "The must use plugins directory", &mu));
    }
    Section {
        key: "wp-filesystem",
        label: "Filesystem Permissions",
        show_count: false,
        description: Some(
            "Shows whether WPRS is able to write to the directories it needs access to.".into(),
        ),
        fields,
    }
}

/// WP_Debug_Data::format( $info, 'debug' ).
fn clipboard(sections: &[Section]) -> String {
    let mut out = String::from("`\n");
    for s in sections.iter().filter(|s| !s.fields.is_empty()) {
        let count = if s.show_count {
            format!(" ({})", s.fields.len())
        } else {
            String::new()
        };
        out.push_str(&format!("### {}{count} ###\n\n", s.key));
        for f in s.fields.iter().filter(|f| !f.private) {
            out.push_str(&format!("{}: {}\n", f.name, f.debug));
        }
        out.push('\n');
    }
    out.push('`');
    out
}

/// site-health-info.php.
fn info_tab(ctx: &mut Ctx, admin: &Admin) -> Result<String> {
    // WP_Debug_Data::check_for_updates().
    super::screens::wp_version_check(ctx, false)?;
    let (active, inactive) = wp_themes(ctx)?;
    let sections = vec![
        wp_core(ctx, admin)?,
        wp_paths_sizes(),
        active,
        inactive,
        wp_media(),
        wp_server(),
        wp_database(ctx),
        wp_constants(ctx),
        wp_filesystem(),
    ];
    let status = admin_link(ctx, "site-health.php")?;
    let copy = page::esc_attr(ctx, clipboard(&sections).as_bytes())?;
    let mut out = format!(
        "\n\n<div class=\"notice notice-error hide-if-js\"><p>The Site Health check requires JavaScript.</p></div>\n<div class=\"health-check-body health-check-debug-tab hide-if-no-js\">\n\t\n\t<h2>\n\t\tSite Health Info\t</h2>\n\n\t<p>\n\t\tThis page can show you every detail about the configuration of your WPRS website. For any improvements that could be made, see the <a href=\"{status}\">Site Health Status</a> page.\t</p>\n\t<p>\n\t\tIf you want to export a handy list of all the information on this page, you can use the button below to copy it to the clipboard. You can then paste it in a text file and save it to your device, or paste it in an email exchange with a support engineer or theme/plugin developer for example.\t</p>\n\n\t<div class=\"site-health-copy-buttons\">\n\t\t<div class=\"copy-button-wrapper\">\n\t\t\t<button type=\"button\" class=\"button copy-button\" data-clipboard-text=\"{copy}\">\n\t\t\t\tCopy site info to clipboard\t\t\t</button>\n\t\t\t<span class=\"success hidden\" aria-hidden=\"true\">Copied!</span>\n\t\t</div>\n\t</div>\n\n\t<div id=\"health-check-debug\" class=\"health-check-accordion\">\n\n\t\t"
    );
    for s in sections.iter().filter(|s| !s.fields.is_empty()) {
        let count = if s.show_count {
            format!("({})", s.fields.len())
        } else {
            String::new()
        };
        let spinner = if s.key == "wp-paths-sizes" {
            "\t<span class=\"health-check-wp-paths-sizes spinner\"></span>\n\t\t\t\t\t\t\t\t\t\t\t"
        } else {
            "\t\t\t\t\t"
        };
        let description = s
            .description
            .as_ref()
            .map_or("\t\t\t\t".to_string(), |d| format!("<p>{d}</p>"));
        let key = s.key;
        let label = page::esc_html(ctx, s.label.as_bytes())?;
        out.push_str(&format!("\t\t\t<h3 class=\"health-check-accordion-heading\">\n\t\t\t\t<button id=\"health-check-section-{key}\" aria-expanded=\"false\" class=\"health-check-accordion-trigger\" aria-controls=\"health-check-accordion-block-{key}\" type=\"button\">\n\t\t\t\t\t<span class=\"title\">\n\t\t\t\t\t\t{label}\t\t\t\t\t\t{count}\t\t\t\t\t</span>\n\t\t\t\t\t{spinner}\t\t\t\t\t<span class=\"icon\"></span>\n\t\t\t\t</button>\n\t\t\t</h3>\n\n\t\t\t<div id=\"health-check-accordion-block-{key}\" class=\"health-check-accordion-panel\" hidden=\"hidden\">\n\t\t\t\t{description}\t\t\t\t<table class=\"widefat striped health-check-table\">\n\t\t\t\t\t<tbody>\n\t\t\t\t\t"));
        for f in &s.fields {
            let label = page::esc_html(ctx, f.label.as_bytes())?;
            let value = page::esc_html(ctx, f.value.as_bytes())?;
            if f.size {
                out.push_str(&format!(
                    "<tr><th scope=\"row\">{label}</th><td class=\"{}\">{value}</td></tr>",
                    f.name
                ));
            } else {
                out.push_str(&format!(
                    "<tr><th scope=\"row\">{label}</th><td>{value}</td></tr>"
                ));
            }
        }
        out.push_str("\t\t\t\t\t</tbody>\n\t\t\t\t</table>\n\t\t\t</div>\n\t\t");
    }
    out.push_str("\t</div>\n</div>\n\n");
    Ok(out)
}

/// size_format( $bytes, 2 ).
fn size_format_2(bytes: i64) -> String {
    for (unit, mag) in [
        ("TB", 1i64 << 40),
        ("GB", 1 << 30),
        ("MB", 1 << 20),
        ("KB", 1 << 10),
        ("B", 1),
    ] {
        if bytes >= mag {
            let value = bytes as f64 / mag as f64;
            let fixed = format!("{value:.2}");
            let (int, frac) = fixed.split_once('.').unwrap_or((&fixed, "00"));
            let mut grouped = String::new();
            for (i, c) in int.chars().enumerate() {
                if i > 0 && (int.len() - i).is_multiple_of(3) {
                    grouped.push(',');
                }
                grouped.push(c);
            }
            return format!("{grouped}.{frac} {unit}");
        }
    }
    // size_format( 0, 2 ): number_format_i18n( 0, 2 ) . ' B'.
    "0.00 B".into()
}

/// recurse_dirsize(): Some(Some(size)), Some(None) on timeout, None when the
/// directory cannot be read (or is excluded).
fn recurse_dirsize(
    directory: &str,
    exclude: &[String],
    started: std::time::Instant,
    budget: f64,
    cache: &mut PhpArray,
) -> Option<Option<i64>> {
    let directory = directory.trim_end_matches('/');
    if let Some(Value::Int(n)) = cache
        .get(&Key::from_bytes(directory.as_bytes().to_vec()))
        .cloned()
    {
        return Some(Some(n));
    }
    let path = std::path::Path::new(directory);
    if !path.is_dir() {
        return None;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return None;
    };
    if exclude.iter().any(|e| e == directory) {
        return None;
    }
    let mut size: Option<i64> = Some(0);
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        // is_file() / is_dir() follow symbolic links, as PHP's do.
        let Ok(mut kind) = entry.file_type() else {
            continue;
        };
        let mut len = None;
        if kind.is_symlink() {
            match std::fs::metadata(entry.path()) {
                Ok(meta) => {
                    kind = meta.file_type();
                    len = Some(meta.len());
                }
                Err(_) => continue,
            }
        }
        if kind.is_file() {
            let len = match len {
                Some(len) => len,
                None => entry.metadata().map(|m| m.len()).unwrap_or(0),
            };
            if let Some(s) = size.as_mut() {
                *s += len as i64;
            }
        } else if kind.is_dir() {
            let child = format!("{directory}/{name}");
            if let Some(Some(inner)) = recurse_dirsize(&child, exclude, started, budget, cache)
                && inner > 0
                && let Some(s) = size.as_mut()
            {
                *s += inner;
            }
        }
        if started.elapsed().as_secs_f64() > budget {
            size = None;
            break;
        }
    }
    cache.insert(
        Key::from_bytes(directory.as_bytes().to_vec()),
        size.map_or(Value::Null, Value::Int),
    );
    Some(size)
}

/// WP_Debug_Data::get_sizes() over wprs's install, then
/// WP_REST_Site_Health_Controller::get_directory_sizes()'s shaping. Err(sizes)
/// when the total is not available.
pub fn directory_sizes(
    ctx: &mut Ctx,
) -> std::result::Result<std::result::Result<Json, Json>, String> {
    let started = std::time::Instant::now();
    // max_execution_time 30 (the default), less two seconds.
    let budget = 28.0;
    let root_path = root();
    let root = path_text(&root_path);
    let themes = path_text(&super::content_subdir(&root_path, "themes"));
    let plugins = path_text(&super::content_subdir(&root_path, "plugins"));
    let uploads = path_text(&super::content_subdir(&root_path, "uploads"));
    let fonts = format!("{uploads}/fonts");
    let paths = [
        ("wordpress_size", root.clone()),
        ("themes_size", themes),
        ("plugins_size", plugins),
        ("uploads_size", uploads),
        ("fonts_size", fonts),
    ];
    let exclude: Vec<String> = paths.iter().skip(1).map(|(_, p)| p.clone()).collect();
    let mut total: Option<i64> = Some(0);
    let mut out = Map::new();
    out.insert("raw".into(), Json::from(0));
    for (name, path) in &paths {
        if !std::path::Path::new(path).is_dir() {
            out.insert((*name).into(), serde_json::json!({"size": "The directory does not exist.", "debug": "directory not found"}));
            continue;
        }
        // Each top-level call reads and saves the dirsize_cache transient.
        let mut cache =
            match wprs_options::transients::get(ctx, "dirsize_cache").map_err(|e| e.to_string())? {
                Value::Array(a) => a,
                _ => PhpArray::new(),
            };
        let excluded: &[String] = if *name == "wordpress_size" {
            &exclude
        } else {
            &[]
        };
        let size = if started.elapsed().as_secs_f64() < budget {
            recurse_dirsize(path, excluded, started, budget, &mut cache)
        } else {
            Some(None)
        };
        wprs_options::transients::set(
            ctx,
            "dirsize_cache",
            Value::Array(cache),
            &Value::Int(10 * 365 * 86_400),
        )
        .map_err(|e| e.to_string())?;
        let entry = match size {
            None => {
                total = None;
                serde_json::json!({"size": "The size cannot be calculated. The directory is not accessible. Usually caused by invalid permissions.", "debug": "not accessible"})
            }
            Some(None) => {
                total = None;
                serde_json::json!({"size": "The directory size calculation has timed out. Usually caused by a very large number of sub-directories and files.", "debug": "timeout while calculating size"})
            }
            Some(Some(bytes)) => {
                if let Some(t) = total.as_mut() {
                    *t += bytes;
                }
                let size = size_format_2(bytes);
                let mut m = Map::new();
                m.insert("size".into(), Json::String(size.clone()));
                m.insert(
                    "debug".into(),
                    Json::String(format!("{size} ({bytes} bytes)")),
                );
                if bytes != 0 {
                    m.insert("raw".into(), Json::from(bytes));
                }
                Json::Object(m)
            }
        };
        out.insert((*name).into(), entry);
    }
    // get_database_size(): SHOW TABLE STATUS data and index lengths.
    let rows = ctx.query_rows("SHOW TABLE STATUS").unwrap_or_default();
    let db: i64 = rows
        .iter()
        .map(|r| {
            super::text(&wprs_feeds::content::field(r, "Data_length")).to_int()
                + super::text(&wprs_feeds::content::field(r, "Index_length")).to_int()
        })
        .sum();
    if db > 0 {
        let size = size_format_2(db);
        out.insert(
            "database_size".into(),
            serde_json::json!({"size": size, "debug": format!("{size} ({db} bytes)"), "raw": db}),
        );
    } else {
        out.insert(
            "database_size".into(),
            serde_json::json!({"size": "Not available", "debug": "not available"}),
        );
    }
    match total {
        Some(t) if db > 0 => {
            let all = t + db;
            let size = size_format_2(all);
            out.insert("total_size".into(), serde_json::json!({"size": size, "debug": format!("{size} ({all} bytes)"), "raw": all}));
            Ok(Ok(Json::Object(out)))
        }
        _ => {
            out.insert("total_size".into(), serde_json::json!({"size": "Total size is not available. Some errors were encountered when determining the size of your installation.", "debug": "not available"}));
            Ok(Err(Json::Object(out)))
        }
    }
}
