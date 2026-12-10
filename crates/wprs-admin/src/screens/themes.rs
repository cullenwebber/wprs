//! wp-admin/themes.php for the compiled-in block themes: the theme browser
//! (wp_prepare_themes_for_js(), the PHP-rendered cards and the Backbone
//! templates), its notices and help, and wp_update_themes() on
//! load-themes.php without its wordpress.org request (SPEC §6.21: the
//! request is treated as failed, as it is offline).
use super::Result;
use super::options::Request;
use super::page::{self, Admin, esc_attr, esc_html, esc_url, lossy, nonce, option_bytes};
use super::routes::Screen;
use crate::Ctx;
use wprs_feeds::Response;
use wprs_php::{Key, PhpArray, Value};
use wprs_theme::ThemeContext as _;
use wprs_theme::bundled::{self, Bundled};
use wprs_theme::theme_info::style_header;

/// An installed theme: a bundled block theme or the active compiled classic
/// theme.
#[derive(Clone, Copy)]
pub struct Installed {
    pub stylesheet: &'static str,
    style_css: &'static str,
    /// WP_Theme::get_screenshot( 'relative' ).
    pub screenshot: &'static str,
    pub bundled: Option<&'static Bundled>,
}

impl Installed {
    pub fn of(theme: &'static Bundled) -> Self {
        Self {
            stylesheet: theme.stylesheet,
            style_css: theme.style_css,
            screenshot: theme.screenshot,
            bundled: Some(theme),
        }
    }
}

pub fn file_header(theme: &Installed, header: &str) -> String {
    style_header(theme.style_css, header)
}

impl Installed {
    pub fn style_css(&self) -> &'static str {
        self.style_css
    }
}

/// The compiled classic themes `wprs.toml` names under `[themes] installed`.
pub static INSTALLED_CLASSIC_THEMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// The compiled classic themes the site has installed. They ship in every
/// wprs install root, while a WordPress site has a classic theme's directory
/// only when it was installed: the ones `[themes] installed` names, and the
/// active one, which certainly was.
fn classic_installed(ctx: &mut Ctx) -> Result<Vec<Installed>> {
    let mut out = Vec::new();
    for theme in wprs_theme::classic::installed(ctx).map_err(|e| e.to_string())? {
        let files = theme.files();
        let screenshot = ["png", "gif", "jpg", "jpeg", "webp"]
            .iter()
            .find_map(|ext| {
                files
                    .iter()
                    .find(|f| f.strip_prefix("screenshot.") == Some(ext))
                    .copied()
            })
            .unwrap_or("");
        out.push(Installed {
            stylesheet: theme.stylesheet(),
            style_css: theme.style_css(),
            screenshot,
            bundled: None,
        });
    }
    Ok(out)
}

const TEMPLATES: &str = include_str!("templates/themes.html");
/// wp_print_admin_notice_templates() and wp_print_update_row_templates().
pub const UPDATE_NOTICES: &str = include_str!("templates/update_notices.html");

/// WP_Theme::translate_header( 'Tags' )'s list: the deprecated tags, then
/// get_theme_feature_list( false ).
pub const TAG_NAMES: &[(&str, &str)] = &[
    ("black", "Black"),
    ("blue", "Blue"),
    ("brown", "Brown"),
    ("gray", "Gray"),
    ("green", "Green"),
    ("orange", "Orange"),
    ("pink", "Pink"),
    ("purple", "Purple"),
    ("red", "Red"),
    ("silver", "Silver"),
    ("tan", "Tan"),
    ("white", "White"),
    ("yellow", "Yellow"),
    ("dark", "Dark"),
    ("light", "Light"),
    ("fixed-layout", "Fixed Layout"),
    ("fluid-layout", "Fluid Layout"),
    ("responsive-layout", "Responsive Layout"),
    ("blavatar", "Blavatar"),
    ("photoblogging", "Photoblogging"),
    ("seasonal", "Seasonal"),
    ("blog", "Blog"),
    ("e-commerce", "E-Commerce"),
    ("education", "Education"),
    ("entertainment", "Entertainment"),
    ("food-and-drink", "Food & Drink"),
    ("holiday", "Holiday"),
    ("news", "News"),
    ("photography", "Photography"),
    ("portfolio", "Portfolio"),
    ("accessibility-ready", "Accessibility Ready"),
    ("block-patterns", "Block Editor Patterns"),
    ("block-styles", "Block Editor Styles"),
    ("custom-background", "Custom Background"),
    ("custom-colors", "Custom Colors"),
    ("custom-header", "Custom Header"),
    ("custom-logo", "Custom Logo"),
    ("editor-style", "Editor Style"),
    ("featured-image-header", "Featured Image Header"),
    ("featured-images", "Featured Images"),
    ("footer-widgets", "Footer Widgets"),
    ("full-site-editing", "Site Editor"),
    ("full-width-template", "Full Width Template"),
    ("post-formats", "Post Formats"),
    ("sticky-post", "Sticky Post"),
    ("style-variations", "Style Variations"),
    ("template-editing", "Template Editing"),
    ("theme-options", "Theme Options"),
    ("grid-layout", "Grid Layout"),
    ("one-column", "One Column"),
    ("two-columns", "Two Columns"),
    ("three-columns", "Three Columns"),
    ("four-columns", "Four Columns"),
    ("left-sidebar", "Left Sidebar"),
    ("right-sidebar", "Right Sidebar"),
    ("wide-blocks", "Wide Blocks"),
];

/// Sanitize a plain theme header value (leaves plain text without markup
/// unchanged, escapes any HTML special characters).
fn sanitize_header(ctx: &mut Ctx, value: String) -> Result<String> {
    if !value.contains(['<', '>', '&']) {
        return Ok(value);
    }
    let stripped = wprs_php::tags::strip_tags(value.as_bytes());
    esc_html(ctx, &stripped)
}

/// The theme headers themes.php shows, already through display().
pub struct ThemeData {
    pub theme: Installed,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    author_uri: String,
    parent: Option<String>,
    tags: String,
    requires_wp: String,
    requires_php: String,
}

pub fn theme_data(ctx: &mut Ctx, theme: Installed) -> Result<ThemeData> {
    let theme = &theme;
    let template = file_header(theme, "Template");
    let parent = if template.is_empty() || template == theme.stylesheet {
        None
    } else {
        Some(sanitize_header(ctx, template)?)
    };
    let name = sanitize_header(ctx, file_header(theme, "Name"))?;
    let name = if name.is_empty() {
        theme.stylesheet.to_string()
    } else {
        name
    };
    let description = sanitize_header(ctx, file_header(theme, "Description"))?;
    // markup_header(): wptexturize() of the description.
    let description = lossy(
        &wprs_formatting::texturize::wptexturize(ctx, description.as_bytes())
            .map_err(|e| format!("{e:?}"))?,
    );
    let author = sanitize_header(ctx, file_header(theme, "Author"))?;
    let author_uri = file_header(theme, "AuthorURI");
    let author_uri = if author_uri.is_empty() {
        String::new()
    } else {
        esc_url(ctx, author_uri.as_bytes())?
    };
    // sanitize_header( 'Tags' ), translate_header( 'Tags' ), then the list
    // item separator.
    let mut tags = Vec::new();
    for raw in file_header(theme, "Tags")
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != "0")
    {
        let slug = match raw {
            "fixed-width" => "fixed-layout",
            "flexible-width" => "fluid-layout",
            t => t,
        };
        let label = TAG_NAMES
            .iter()
            .find(|(s, _)| *s == slug)
            .map_or_else(|| slug.to_string(), |(_, name)| (*name).to_string());
        if label.contains(['<', '>']) {
            tags.push(sanitize_header(ctx, label)?);
        } else {
            tags.push(label);
        }
    }
    Ok(ThemeData {
        theme: *theme,
        name,
        version: sanitize_header(ctx, file_header(theme, "Version"))?,
        description,
        author,
        author_uri,
        parent,
        tags: tags.join(", "),
        requires_wp: file_header(theme, "RequiresWP"),
        requires_php: file_header(theme, "RequiresPHP"),
    })
}

impl ThemeData {
    /// display( 'Author' ) with markup.
    pub fn author_and_uri(&self) -> String {
        if self.author_uri.is_empty() {
            if self.author.is_empty() {
                return "Anonymous".into();
            }
            return self.author.clone();
        }
        format!("<a href=\"{}\">{}</a>", self.author_uri, self.author)
    }
}

/// version_compare( $current, $required, '>=' ) for dotted versions.
fn version_at_least(current: &str, required: &str) -> bool {
    if required.is_empty() {
        return true;
    }
    let parts = |v: &str| -> Vec<u64> {
        v.split(['.', '-', '+'])
            .map_while(|p| {
                let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
                digits.parse().ok()
            })
            .collect()
    };
    let (a, b) = (parts(current), parts(required));
    if b.is_empty() {
        return true;
    }
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    true
}

fn intern_theme_str(s: String) -> &'static str {
    static POOL: std::sync::OnceLock<std::sync::RwLock<std::collections::HashSet<&'static str>>> =
        std::sync::OnceLock::new();
    let pool = POOL.get_or_init(|| std::sync::RwLock::new(std::collections::HashSet::new()));
    if let Ok(guard) = pool.read()
        && let Some(&existing) = guard.get(s.as_str())
    {
        return existing;
    }
    let leaked: &'static str = Box::leak(s.into_boxed_str());
    if let Ok(mut guard) = pool.write() {
        guard.insert(leaked);
    }
    leaked
}

fn dropin_installed() -> Vec<Installed> {
    crate::dropin::discovered_themes()
        .into_iter()
        .map(|t| {
            let css = crate::dropin::dropin_theme_style_css(&t);
            let shot = crate::dropin::dropin_theme_screenshot(&t.root);
            Installed {
                stylesheet: intern_theme_str(t.slug),
                style_css: intern_theme_str(css),
                screenshot: intern_theme_str(shot),
                bundled: None,
            }
        })
        .collect()
}

/// The installed themes (search_theme_directories() order), without updating
/// the `theme_roots` site transient.
pub fn installed_uncached(ctx: &mut Ctx) -> Result<Vec<Installed>> {
    // asort( $found_themes ): by "dir/style.css".
    let mut themes: Vec<Installed> = bundled::ALL.iter().map(|t| Installed::of(t)).collect();
    themes.extend(classic_installed(ctx)?);
    for dropin in dropin_installed() {
        if !themes.iter().any(|t| t.stylesheet == dropin.stylesheet) {
            themes.push(dropin);
        }
    }
    themes.sort_by_key(|t| format!("{}/style.css", t.stylesheet));
    Ok(themes)
}

/// The installed themes (search_theme_directories() order), with the
/// `theme_roots` site transient it keeps.
pub fn installed(ctx: &mut Ctx) -> Result<Vec<Installed>> {
    let cache_expiration = wprs_hooks::apply_filters(
        ctx,
        "wp_cache_themes_persistently",
        Value::Bool(false),
        &[Value::String(b"search_theme_directories".to_vec())],
    );
    let expiration = if cache_expiration.to_bool() {
        if let Value::Array(cached) =
            wprs_options::site_transients::get(ctx, "theme_roots").map_err(|e| e.to_string())?
        {
            let mut from_cache: Vec<Installed> = Vec::new();
            let all_classic = classic_installed(ctx)?;
            let all_dropin = dropin_installed();
            for (k, v) in cached.iter() {
                if v != &Value::String(b"/themes".to_vec()) {
                    continue;
                }
                let slug = match k {
                    Key::String(b) => b.clone(),
                    Key::Int(n) => n.to_string().into_bytes(),
                };
                let slug_str = String::from_utf8_lossy(&slug);
                if let Some(t) = bundled::by_stylesheet(&slug_str) {
                    from_cache.push(Installed::of(t));
                } else if let Some(t) = all_classic
                    .iter()
                    .chain(all_dropin.iter())
                    .find(|t| t.stylesheet == slug_str)
                {
                    from_cache.push(*t);
                }
            }
            return Ok(from_cache);
        }
        match cache_expiration {
            Value::Int(n) => n,
            _ => 1800,
        }
    } else {
        1800
    };
    let themes = installed_uncached(ctx)?;
    if !ctx
        .theme_state()
        .features
        .get_mut::<super::site_health::DryRun>()
        .0
    {
        wprs_theme::theme_info::cache_theme_roots_with_expiration(
            ctx,
            themes.iter().map(|theme| theme.stylesheet),
            expiration,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(themes)
}

/// A stored PHP object: the decoded `{"__php_class", "__php_properties"}`
/// form (SPEC §5.3) or an object value. None for anything else.
pub fn stored_object(value: &Value) -> Option<(String, PhpArray)> {
    match value {
        Value::Object { class, properties } => Some((class.clone(), properties.clone())),
        Value::Array(a) => {
            let class = a.get(&Key::from_bytes(b"__php_class".to_vec()))?;
            let properties = a.get(&Key::from_bytes(b"__php_properties".to_vec()))?;
            match (class, properties) {
                (Value::String(c), Value::Array(p)) if a.iter().count() == 2 => {
                    Some((lossy(c), p.clone()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// wp_update_themes() as hooked on load-themes.php (an hour's timeout).
fn update_themes(ctx: &mut Ctx, themes: &[Installed]) -> Result<()> {
    let checked: Vec<(String, String)> = themes
        .iter()
        .map(|t| (t.stylesheet.to_string(), file_header(t, "Version")))
        .collect();
    offline_update_check(ctx, "update_themes", 3600, &checked)
}

/// wp_update_themes() / wp_update_plugins() with the update request failing
/// (SPEC §6.21): within `timeout` of the last check and with the installed
/// versions unchanged nothing happens; otherwise the transient gets the new
/// last_checked time and the check stops, as when wordpress.org is out of
/// reach.
pub fn offline_update_check(
    ctx: &mut Ctx,
    transient: &str,
    timeout: i64,
    checked: &[(String, String)],
) -> Result<()> {
    let last = wprs_options::site_transients::get(ctx, transient).map_err(|e| e.to_string())?;
    let mut properties = match stored_object(&last) {
        Some((class, properties)) if class == "stdClass" => properties,
        _ => PhpArray::new(),
    };
    let prop = |name: &str| {
        properties
            .get(&Key::from_bytes(name.as_bytes().to_vec()))
            .cloned()
    };
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let time_not_changed = match prop("last_checked") {
        Some(Value::Int(t)) => timeout > now - t,
        Some(Value::Float(t)) => timeout > now - (t as i64),
        Some(Value::String(s)) if !s.is_empty() && s.iter().all(u8::is_ascii_digit) => {
            timeout > now - Value::String(s).to_int()
        }
        _ => false,
    };
    if time_not_changed {
        let mut changed = false;
        let stored = match prop("checked") {
            Some(Value::Array(a)) => a,
            _ => PhpArray::new(),
        };
        for (slug, version) in checked {
            match stored.get(&Key::from_bytes(slug.as_bytes().to_vec())) {
                Some(Value::String(v)) if v == version.as_bytes() => {}
                Some(v @ (Value::Int(_) | Value::Float(_)))
                    if v.to_string_bytes() == version.as_bytes() => {}
                _ => changed = true,
            }
        }
        if let Some(Value::Array(response)) = prop("response") {
            for (slug, _) in response.iter() {
                let slug = match slug {
                    Key::String(s) => lossy(s),
                    Key::Int(n) => n.to_string(),
                };
                if !checked.iter().any(|(s, _)| *s == slug) {
                    changed = true;
                }
            }
        }
        if !changed {
            return Ok(());
        }
    }
    // Update last_checked "to prevent multiple blocking requests"; the
    // wordpress.org request is never made, as if it failed.
    properties.insert(Key::from_bytes(b"last_checked".to_vec()), Value::Int(now));
    let value = Value::Object {
        class: "stdClass".into(),
        properties,
    };
    wprs_options::site_transients::set(ctx, transient, value, &Value::Int(0))
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// human_time_diff( $from ) from now.
pub fn human_time_diff(diff: i64) -> String {
    // The caller checks the human_time_diff filter.
    let diff = diff.abs();
    let plural = |n: i64, one: &str, many: &str| {
        let n = n.max(1);
        if n == 1 {
            format!("{n} {one}")
        } else {
            format!("{n} {many}")
        }
    };
    let round = |d: f64| d.round() as i64;
    const MINUTE: i64 = 60;
    const HOUR: i64 = 3600;
    const DAY: i64 = 86_400;
    const WEEK: i64 = 7 * DAY;
    const MONTH: i64 = 30 * DAY;
    const YEAR: i64 = 365 * DAY;
    if diff < MINUTE {
        plural(diff, "second", "seconds")
    } else if diff < HOUR {
        plural(round(diff as f64 / MINUTE as f64), "minute", "minutes")
    } else if diff < DAY {
        plural(round(diff as f64 / HOUR as f64), "hour", "hours")
    } else if diff < WEEK {
        plural(round(diff as f64 / DAY as f64), "day", "days")
    } else if diff < MONTH {
        plural(round(diff as f64 / WEEK as f64), "week", "weeks")
    } else if diff < YEAR {
        plural(round(diff as f64 / MONTH as f64), "month", "months")
    } else {
        plural(round(diff as f64 / YEAR as f64), "year", "years")
    }
}

/// wp_get_auto_update_message().
pub fn auto_update_message(ctx: &mut Ctx) -> Result<String> {
    let Some(next) = super::cron::next_scheduled(ctx, "wp_version_check")? else {
        return Ok("Automatic update not scheduled. There may be a problem with WP-Cron.".into());
    };
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let diff = human_time_diff(next - now);
    Ok(if now - next > 0 {
        format!("Automatic update overdue by {diff}. There may be a problem with WP-Cron.")
    } else {
        format!("Automatic update scheduled in {diff}.")
    })
}

/// One wp_prepare_themes_for_js() entry, with what the card needs.
struct Prepared {
    data: ThemeData,
    active: bool,
    activate: Option<String>,
    customize: Option<String>,
    delete: Option<String>,
    compatible_wp: bool,
    compatible_php: bool,
}

fn prepare_themes(
    ctx: &mut Ctx,
    admin: &mut Admin,
    themes: Vec<Installed>,
    current: &str,
) -> Result<(Vec<Prepared>, serde_json::Value)> {
    let mut no_updates = PhpArray::new();
    if admin.can(ctx, "update_themes")? {
        let stored =
            wprs_options::site_transients::get(ctx, "update_themes").map_err(|e| e.to_string())?;
        if let Some((_, properties)) = stored_object(&stored)
            && let Some(Value::Array(a)) = properties.get(&Key::from_bytes(b"no_update".to_vec()))
        {
            no_updates = a.clone();
        }
    }
    let mut data = Vec::new();
    for theme in themes {
        data.push(theme_data(ctx, theme)?);
    }
    // WP_Theme::sort_by_name(): strnatcasecmp() of the translated names.
    data.sort_by_key(|d| d.name.to_lowercase());
    if let Some(at) = data.iter().position(|d| d.theme.stylesheet == current) {
        let active = data.remove(at);
        data.insert(0, active);
    }
    let auto_updates =
        match wprs_options::site::get(ctx, "auto_update_themes", Value::Array(PhpArray::new()))
            .map_err(|e| e.to_string())?
        {
            Value::Array(a) => a,
            _ => PhpArray::new(),
        };
    let can_options = admin.can(ctx, "edit_theme_options")?;
    let can_switch = admin.can(ctx, "switch_themes")?;
    let can_delete = admin.can(ctx, "delete_themes")?;
    let can_update = admin.can(ctx, "update_themes")?;
    // The return URL: remove_query_arg( wp_removable_query_args(), REQUEST_URI ).
    let uri = lossy(&ctx.request_uri.clone());
    let current_uri = if uri.contains('?') {
        let removable: Vec<(Vec<u8>, Value)> = page::REMOVABLE_QUERY_ARGS
            .iter()
            .map(|k| (k.as_bytes().to_vec(), Value::Bool(false)))
            .collect();
        lossy(
            &wprs_formatting::query_arg::add_query_arg(ctx, &removable, uri.as_bytes())
                .map_err(|e| e.to_string())?,
        )
    } else {
        uri
    };
    let current_uri = lossy(
        &wprs_formatting::url::sanitize_url(
            ctx,
            Value::String(current_uri.into_bytes()),
            Value::Null,
        )
        .map_err(|e| format!("{e:?}"))?
        .to_string_bytes(),
    );
    let encoded = lossy(&wprs_formatting::query_arg::urlencode(
        current_uri.as_bytes(),
    ));
    let wp_version = "7.2";
    let mut prepared = Vec::new();
    let mut json = Vec::new();
    for d in data {
        let slug = d.theme.stylesheet;
        let encoded_slug = lossy(&wprs_formatting::query_arg::urlencode(slug.as_bytes()));
        let supported = no_updates
            .get(&Key::from_bytes(slug.as_bytes().to_vec()))
            .is_some();
        let auto_update = auto_updates
            .iter()
            .any(|(_, v)| matches!(v, Value::String(s) if s == slug.as_bytes()));
        let block_theme = d.theme.bundled.is_some();
        // Block themes: the Site Editor (with a theme preview for others);
        // classic themes: the Customizer, wp_customize_url( $slug ).
        let customize = if can_options && !block_theme {
            if !admin.can(ctx, "customize")? {
                None
            } else {
                let url = lossy(&crate::login::admin_url(ctx, "customize.php", "admin")?);
                let url = format!("{url}?theme={encoded_slug}&return={encoded}");
                Some(esc_url(ctx, url.as_bytes())?)
            }
        } else if can_options {
            let mut url = lossy(&crate::login::admin_url(ctx, "site-editor.php", "admin")?);
            url.push('?');
            if slug != current {
                url.push_str(&format!("wp_theme_preview={encoded_slug}&"));
            }
            url.push_str(&format!("return={encoded}"));
            Some(esc_url(ctx, url.as_bytes())?)
        } else {
            None
        };
        let nonce_url = |ctx: &mut Ctx, action: &str, nonce_action: &str| -> Result<String> {
            let url = lossy(&crate::login::admin_url(
                ctx,
                &format!("themes.php?action={action}&stylesheet={encoded_slug}"),
                "admin",
            )?);
            let n = nonce(ctx, nonce_action)?;
            Ok(format!("{url}&_wpnonce={n}").replace('&', "&amp;"))
        };
        let activate = if can_switch {
            Some(nonce_url(ctx, "activate", &format!("switch-theme_{slug}"))?)
        } else {
            None
        };
        let delete = if can_delete {
            Some(nonce_url(ctx, "delete", &format!("delete-theme_{slug}"))?)
        } else {
            None
        };
        let compatible_wp = version_at_least(wp_version, &d.requires_wp);
        let compatible_php = version_at_least("8.3.20", &d.requires_php);
        let screenshot_list = if d.theme.screenshot.is_empty() {
            Vec::new()
        } else {
            vec![format!(
                "{}/wp-content/themes/{slug}/{}",
                lossy(&option_bytes(ctx, "siteurl")?),
                d.theme.screenshot
            )]
        };
        let parent_json = d
            .parent
            .as_deref()
            .map(serde_json::Value::from)
            .unwrap_or(serde_json::Value::Bool(false));
        json.push(serde_json::json!({
            "id": slug,
            "name": d.name,
            "screenshot": screenshot_list,
            "description": d.description,
            "author": d.author,
            "authorAndUri": d.author_and_uri(),
            "tags": d.tags,
            "version": d.version,
            "compatibleWP": compatible_wp,
            "compatiblePHP": compatible_php,
            "updateResponse": {"compatibleWP": true, "compatiblePHP": true},
            "parent": parent_json,
            "active": slug == current,
            "hasUpdate": false,
            "hasPackage": false,
            "update": if can_update { serde_json::json!("") } else { serde_json::json!(false) },
            "autoupdate": {"enabled": auto_update, "supported": supported, "forced": null},
            "actions": {
                "activate": activate,
                "customize": customize,
                "delete": delete,
                "autoupdate": null,
            },
            "blockTheme": block_theme,
        }));
        prepared.push(Prepared {
            active: slug == current,
            data: d,
            activate,
            customize,
            delete,
            compatible_wp,
            compatible_php,
        });
    }
    Ok((prepared, serde_json::Value::Array(json)))
}

/// One theme card, as the PHP loop prints it.
fn card(ctx: &mut Ctx, admin: &mut Admin, theme: &Prepared) -> Result<String> {
    let d = &theme.data;
    let slug = d.theme.stylesheet;
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let details = esc_attr(ctx, format!("View Theme Details for {}", d.name).as_bytes())?;
    let mut out = if d.theme.screenshot.is_empty() {
        format!(
            "<div class=\"theme{}\">\n\t\t\t<div class=\"theme-screenshot blank\"></div>\n\t\n",
            if theme.active { " active" } else { "" }
        )
    } else {
        let shot = esc_url(
            ctx,
            format!(
                "{site}/wp-content/themes/{slug}/{}?ver={}",
                d.theme.screenshot, d.version
            )
            .as_bytes(),
        )?;
        format!(
            "<div class=\"theme{}\">\n\t\t\t<div class=\"theme-screenshot\">\n\t\t\t<img src=\"{shot}\" alt=\"\" />\n\t\t</div>\n\t\n",
            if theme.active { " active" } else { "" }
        )
    };
    if !theme.compatible_wp || !theme.compatible_php {
        let msg = if !theme.compatible_wp && !theme.compatible_php {
            "This theme does not work with your versions of WPRS and PHP."
        } else if !theme.compatible_wp {
            "This theme does not work with your version of WPRS."
        } else {
            "This theme does not work with your version of PHP."
        };
        out.push_str(&format!(
            "\t\t<div class=\"update-message notice inline notice-error notice-alt\"><p>{msg}</p></div>\n"
        ));
    }
    out.push_str(&format!(
        "\t\t<button type=\"button\" class=\"more-details\" id=\"{slug}-action\"\n\t\taria-label=\"{details}\"\n\t>Theme Details</button>\n\t<div class=\"theme-author\">\n\t\tBy {}\t</div>\n\n\t<div class=\"theme-id-container\">\n",
        d.author
    ));
    if theme.active {
        out.push_str(&format!(
            "\t\t\t\t\t<h2 class=\"theme-name\" id=\"{slug}-name\">\n\t\t\t\t<span>Active:</span> {}\t\t\t</h2>\n\t\t\n\t\t<div class=\"theme-actions\">\n\t\t",
            d.name
        ));
        out.push_str("\t\t\t");
        if let Some(customize) = &theme.customize
            && admin.can(ctx, "edit_theme_options")?
            && admin.can(ctx, "customize")?
        {
            let href = esc_url(ctx, customize.as_bytes())?;
            let label = esc_attr(ctx, format!("Customize {}", d.name).as_bytes())?;
            out.push_str(&format!(
                "\t\t\t\t\t\t<a class=\"button button-compact button-primary customize load-customize hide-if-no-customize\"\n\t\t\t\t\thref=\"{href}\"\n\t\t\t\t\taria-label=\"{label}\"\n\t\t\t\t>Customize</a>\n\t\t\t"
            ));
        }
        out.push_str("\t\t\n\t\t</div>\n\t</div>\n</div>\n");
    } else {
        out.push_str(&format!(
            "\t\t\t\t\t<h2 class=\"theme-name\" id=\"{slug}-name\">{}</h2>\n\t\t\n\t\t<div class=\"theme-actions\">\n\t\t",
            d.name
        ));
        let activate = esc_url(ctx, theme.activate.clone().unwrap_or_default().as_bytes())?;
        out.push_str(&format!(
            "\t\t\t\t\t\t\t<a class=\"button button-compact activate\"\n\t\t\t\thref=\"{activate}\"\n\t\t\t\taria-label=\"Activate {{{{ data.name }}}}\"\n\t\t\t>Activate</a>\n\n\t\t\t"
        ));
        if admin.can(ctx, "edit_theme_options")? {
            let href = esc_url(ctx, theme.customize.clone().unwrap_or_default().as_bytes())?;
            out.push_str(&format!(
                "\t\t\t\t<a class=\"button button-compact button-primary load-customize hide-if-no-customize\"\n\t\t\t\t\thref=\"{href}\"\n\t\t\t\t\taria-label=\"Live Preview {{{{ data.name }}}}\"\n\t\t\t\t>Live Preview</a>\n\t\t\t"
            ));
        }
        out.push_str("\t\t\n\t\t</div>\n\t</div>\n</div>\n");
    }
    let _ = &theme.delete;
    Ok(out)
}

/// wp_get_admin_notice() with an id, extra classes and dismissibility.
fn notice(id: &str, class: &str, dismissible: bool, message: &str) -> String {
    format!(
        "<div id=\"{id}\" class=\"notice{} {class}\"><p>{message}</p></div>",
        if dismissible { " is-dismissible" } else { "" }
    )
}

/// The `$current_theme_actions` buttons from the Appearance submenu.
fn current_theme_actions(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    let items: Vec<_> = admin
        .menu
        .submenu
        .iter()
        .find(|(parent, _)| parent == "themes.php")
        .map(|(_, items)| items.iter().map(|(_, item)| item.clone()).collect())
        .unwrap_or_default();
    let mut actions = Vec::new();
    for item in items {
        let file = item.get(2).cloned().unwrap_or_default();
        if matches!(
            file.as_str(),
            "themes.php"
                | "theme-editor.php"
                | "site-editor.php"
                | "edit.php?post_type=wp_navigation"
        ) || file.starts_with("customize.php")
        {
            continue;
        }
        let cap = item.get(1).cloned().unwrap_or_default();
        if admin
            .menu
            .submenu
            .iter()
            .any(|(parent, items)| *parent == file && !items.is_empty())
        {
            continue;
        }
        if file.is_empty() || !admin.can(ctx, &cap)? {
            continue;
        }
        let name = item.first().cloned().unwrap_or_default();
        // add_theme_page() items are stored here with their themes.php?page=
        // URL; PHP's $item[2] is the bare page slug.
        let file = file
            .strip_prefix("themes.php?page=")
            .map_or(file.clone(), str::to_string);
        if admin.can(ctx, "customize")? {
            let control = match file.as_str() {
                "custom-header" => Some("header_image"),
                "custom-background" => Some("background_image"),
                _ => None,
            };
            if let Some(control) = control {
                actions.push(format!(
                    "<a class='button button-compact hide-if-no-customize' href='customize.php?autofocus[control]={control}'>{name}</a>"
                ));
            }
        }
        // file_exists( ABSPATH . "wp-admin/$menu_file" ).
        let path = file.split('?').next().unwrap_or_default();
        if matches!(path, "custom-header" | "custom-background") || !path.ends_with(".php") {
            let href = esc_url(ctx, format!("themes.php?page={file}").as_bytes())?;
            actions.push(format!(
                "<a class='button button-compact' href='{href}'>{name}</a>"
            ));
            continue;
        }
        // $parent_file is themes.php; no other item is current.
        let href = esc_url(ctx, file.as_bytes())?;
        actions.push(format!(
            "<a class='button button-compact' href='{href}'>{name}</a>"
        ));
    }
    Ok(actions.join(" "))
}

/// `$_GET['stylesheet']` (slashed) for the nonce action and the theme it names.
fn requested_stylesheet(request: &Request) -> Vec<u8> {
    match request.get.get(&Key::from_bytes(b"stylesheet".to_vec())) {
        Some(Value::String(s)) => s.clone(),
        _ => Vec::new(),
    }
}

/// check_admin_referer( $action ): Ok(None) when the nonce verifies.
fn check_referer(
    ctx: &mut Ctx,
    admin: &Admin,
    request: &Request,
    action: &[u8],
) -> Result<Option<Response>> {
    let nonce = request
        .request_slashed("_wpnonce")
        .map(|n| super::options::unslash(&n))
        .unwrap_or_default();
    if super::media_ajax::verify_nonce(ctx, &nonce, &lossy(action))? {
        return Ok(None);
    }
    let referer = super::options::nonce_ays_referer(ctx, request);
    super::options::nonce_ays(ctx, admin, referer.as_deref()).map(Some)
}

/// The theme a plain slug names, or None for one that does not exist.
pub fn named_theme(ctx: &mut Ctx, stylesheet: &[u8]) -> Result<Option<Installed>> {
    if stylesheet.is_empty()
        || !stylesheet
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Ok(None);
    }
    let name = lossy(stylesheet);
    if let Some(theme) = bundled::by_stylesheet(&name) {
        return Ok(Some(Installed::of(theme)));
    }
    Ok(classic_installed(ctx)?
        .into_iter()
        .chain(dropin_installed())
        .find(|t| t.stylesheet == name))
}

/// themes.php's `action` branches for users who can switch themes. None
/// leaves an unknown action to the screen.
fn action_request(
    ctx: &mut Ctx,
    admin: &mut Admin,
    request: &Request,
    action: &Value,
) -> Result<Option<Response>> {
    let Value::String(action) = action else {
        return Ok(None);
    };
    let stylesheet = requested_stylesheet(request);
    let redirect = |ctx: &mut Ctx, admin: &Admin, path: &str| -> Result<Option<Response>> {
        let location = crate::login::admin_url(ctx, path, "admin")?;
        let headers = page::response_headers(ctx, admin)?;
        crate::login::redirect(ctx, headers, location, 302).map(Some)
    };
    match action.as_slice() {
        b"activate" => {
            let nonce_action = [b"switch-theme_".as_slice(), &stylesheet].concat();
            if let Some(ays) = check_referer(ctx, admin, request, &nonce_action)? {
                return Ok(Some(ays));
            }
            let Some(theme) = named_theme(ctx, &stylesheet)? else {
                let slug = lossy(&stylesheet);
                let uncompiled_on_disk = !slug.is_empty()
                    && !slug.contains(['/', '\\', '\0'])
                    && !slug.contains("..")
                    && crate::login::INSTALL_ROOT
                        .get()
                        .is_some_and(|root| super::theme_dir(root, &slug).is_dir());
                let msg = if uncompiled_on_disk {
                    "<h1>Theme cannot be activated.</h1><p>This PHP theme is not compiled into WPRS. WPRS runs bundled block themes and compiled Rust classic themes rather than PHP theme files.</p>"
                } else {
                    "<h1>An error occurred.</h1><p>The requested theme does not exist.</p>"
                };
                return super::screens::die(ctx, admin, msg, None, 403).map(Some);
            };
            super::theme_switch::switch_theme(ctx, theme.stylesheet, true)?;
            redirect(ctx, admin, "themes.php?activated=true")
        }
        b"delete" => {
            let nonce_action = [b"delete-theme_".as_slice(), &stylesheet].concat();
            if let Some(ays) = check_referer(ctx, admin, request, &nonce_action)? {
                return Ok(Some(ays));
            }
            if !admin.can(ctx, "delete_themes")? {
                return super::screens::die(
                    ctx,
                    admin,
                    "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to delete this item.</p>",
                    None,
                    403,
                )
                .map(Some);
            }
            // wp_get_theme( '' ) is the active theme, whose Template header
            // is empty: the active-child redirect.
            if stylesheet.is_empty() {
                return redirect(ctx, admin, "themes.php?delete-active-child=true");
            }
            if named_theme(ctx, &stylesheet)?.is_none() {
                return super::screens::die(
                    ctx,
                    admin,
                    "<h1>An error occurred while deleting the theme.</h1><p>The requested theme does not exist.</p>",
                    None,
                    403,
                )
                .map(Some);
            }
            // delete_theme(): themes are compiled into the binary; removing
            // one is a rebuild without its crate (SPEC §7.4).
            super::screens::die(
                ctx,
                admin,
                "<h1>Theme cannot be deleted.</h1><p>Themes are compiled into the WPRS binary and cannot be deleted at runtime. Remove the theme from your build configuration and rebuild WPRS instead.</p>",
                None,
                403,
            )
            .map(Some)
        }
        b"enable-auto-update" | b"disable-auto-update" => {
            // wp_is_auto_update_enabled_for_type( 'theme' ) is false:
            // automatic updates are removed (SPEC §6.21).
            let verb = if action.starts_with(b"enable") {
                "enable"
            } else {
                "disable"
            };
            super::screens::die(
                ctx,
                admin,
                &format!("Sorry, you are not allowed to {verb} themes automatic updates."),
                None,
                500,
            )
            .map(Some)
        }
        b"resume" => {
            let nonce_action = [b"resume-theme_".as_slice(), &stylesheet].concat();
            if let Some(ays) = check_referer(ctx, admin, request, &nonce_action)? {
                return Ok(Some(ays));
            }
            if named_theme(ctx, &stylesheet)?.is_none() {
                return super::screens::die(
                    ctx,
                    admin,
                    "<h1>An error occurred.</h1><p>The requested theme does not exist.</p>",
                    None,
                    403,
                )
                .map(Some);
            }
            redirect(ctx, admin, "themes.php?resumed=true")
        }
        _ => Ok(None),
    }
}

/// The screens this module serves.
pub const SCREENS: &[Screen] = &[Screen::get("themes.php", |ctx, _, query| serve(ctx, query))];

pub fn serve(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let request = Request::parse(ctx, query)?;
    let mut admin = match super::screens::bootstrap(ctx, "themes.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    // load-themes.php: wp_update_themes().
    let themes = installed(ctx)?;
    update_themes(ctx, &themes)?;
    if !admin.can(ctx, "switch_themes")? && !admin.can(ctx, "edit_theme_options")? {
        return super::screens::die(
            ctx,
            &admin,
            "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to edit theme options on this site.</p>",
            None,
            403,
        );
    }
    let get = |name: &str| {
        request
            .get
            .get(&Key::from_bytes(name.as_bytes().to_vec()))
            .cloned()
    };
    if admin.can(ctx, "switch_themes")?
        && let Some(action) = get("action")
        && let Some(response) = action_request(ctx, &mut admin, &request, &action)?
    {
        return Ok(response);
    }
    admin.title = "Themes".into();
    admin.parent_file = "themes.php".into();
    if admin.can(ctx, "switch_themes")? {
        admin.screen.add_help(("overview".into(), "Overview".into(), "<p>This screen is used for managing your installed themes. Aside from the default theme(s) included with your WPRS installation, themes are designed and developed by third parties.</p><p>From this screen you can:</p><ul><li>Hover or tap to see Activate and Live Preview buttons.</li><li>Click Customize for the active theme or Live Preview for any other theme to see a live preview.</li><li>Click on a theme to open the Theme Details dialog and see the theme name, version, author, description, tags, and the Delete link.</li><li>Use the buttons at the top of the dialog, or <code>alt</code>/<code>option</code> plus the left or right arrow keys on your keyboard, to navigate between themes quickly.</li></ul><p>The active theme is displayed highlighted as the first theme.</p><p>The search for installed themes will search for terms in their name, description, author, or tag. <span id=\"live-search-desc\">The search results will be updated as you type.</span></p>".into()));
    }
    if admin.can(ctx, "install_themes")? {
        admin.screen.add_help(("adding-themes".into(), "Adding Themes".into(), "<p>If you would like to see more themes to choose from, click on the &#8220;Add Theme&#8221; button and you will be able to browse or search for additional themes from the <a href=\"https://wprs.dev/\">WPRS Theme Directory</a>. Themes in the WPRS Theme Directory are designed and developed by third parties, and are compatible with the license WPRS uses. Oh, and they are free!</p>".into()));
    }
    if admin.can(ctx, "edit_theme_options")? && admin.can(ctx, "customize")? {
        admin.screen.add_help(("customize-preview-themes".into(), "Previewing and Customizing".into(), "<p>Tap or hover on any theme then click the Live Preview button to see a live preview of that theme and change theme options in a separate, full-screen view. You can also find a Live Preview button at the bottom of the theme details screen. Any installed theme can be previewed and customized in this way.</p><p>The theme being previewed is fully interactive &mdash; navigate to different pages to see how the theme handles posts, archives, and other page templates. The settings may differ depending on what theme features the theme being previewed supports. To accept the new settings and activate the theme all in one step, click the Activate &amp; Publish button above the menu.</p><p>When previewing on smaller monitors, you can use the collapse icon at the bottom of the left-hand pane. This will hide the pane, giving you more room to preview your site in the new theme. To bring the pane back, click on the collapse icon again.</p>".into()));
    }
    // Auto-updates are disabled (wp_is_auto_update_enabled_for_type()).
    admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wprs.dev/\">Documentation on Using Themes</a></p><p><a href=\"https://wprs.dev/\">Documentation on Managing Themes</a></p><p><a href=\"https://wprs.dev/\">Support forums</a></p>".into());
    let current = lossy(&option_bytes(ctx, "stylesheet")?);
    let template = lossy(&option_bytes(ctx, "template")?);
    let active = themes.iter().find(|t| t.stylesheet == current).copied();
    let is_child = !template.is_empty() && template != current;
    let listed = if admin.can(ctx, "switch_themes")? {
        themes
    } else if let Some(active) = active {
        vec![active]
    } else {
        Vec::new()
    };
    let (prepared, json) = prepare_themes(ctx, &mut admin, listed, &current)?;
    let can_install = admin.can(ctx, "install_themes")?;
    let install_uri = if can_install {
        serde_json::json!(lossy(&crate::login::admin_url(
            ctx,
            "theme-install.php",
            "admin"
        )?))
    } else {
        serde_json::Value::Null
    };
    let settings = serde_json::json!({
        "themes": json,
        "settings": {
            "canInstall": can_install,
            "installURI": install_uri,
            "confirmDelete": "Are you sure you want to delete this theme?\n\nClick 'Cancel' to go back, 'OK' to confirm the delete.",
            "adminUrl": "/wp-admin/",
        },
        "l10n": {
            "addNew": "Add Theme",
            "search": "Search installed themes",
            "themesFound": "Number of Themes found: %d",
            "noThemesFound": "No themes found. Try a different search.",
            "themeViewed": "Theme details: %s",
        },
    });
    admin
        .scripts
        .localize_raw("theme", "_wpThemeSettings", &page::php_json(&settings));
    // add_thickbox(); the theme and updates scripts.
    admin.enqueue_script("thickbox")?;
    admin.enqueue_style("thickbox")?;
    admin.enqueue_script("theme")?;
    admin.enqueue_script("updates")?;
    let menu_html = super::menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    let searching = matches!(get("search"), Some(v) if v.to_bool());
    let mut out = format!(
        "<div class=\"wrap\">\n\t<h1 class=\"wp-heading-inline\">Themes\t\t<span class=\"title-count theme-count\">{}</span>\n\t</h1>\n\t",
        if searching {
            "&hellip;".to_string()
        } else {
            prepared.len().to_string()
        }
    );
    if can_install {
        let url = crate::login::admin_url(ctx, "theme-install.php", "admin")?;
        let url = esc_url(ctx, &url)?;
        out.push_str(&format!(
            "\t\t<a href=\"{url}\" class=\"hide-if-no-js page-title-action\">Add Theme</a>\n\t"
        ));
    }
    out.push_str("\t<hr class=\"wp-header-end\">\n\t<form class=\"search-form search-themes\"><p class=\"search-box\"></p></form>\n\n");
    let home = format!("{}/", lossy(&option_bytes(ctx, "home")?));
    let home = esc_url(ctx, home.as_bytes())?;
    let isset = |name: &str| get(name).is_some();
    if isset("broken") {
        out.push_str(&notice(
            "message1",
            "updated",
            true,
            "The active theme is broken. Reverting to the default theme.",
        ));
    } else if isset("activated") {
        let text = if isset("previewed") {
            "Settings saved and theme activated."
        } else {
            "New theme activated."
        };
        out.push_str(&notice(
            "message2",
            "updated",
            true,
            &format!("{text} <a href=\"{home}\">Visit site</a>"),
        ));
    } else if isset("deleted") {
        out.push_str(&notice("message3", "updated", true, "Theme deleted."));
    } else if isset("delete-active-child") {
        out.push_str(&notice(
            "message4",
            "error",
            false,
            "You cannot delete a theme while it has an active child theme.",
        ));
    } else if isset("resumed") {
        out.push_str(&notice("message5", "updated", true, "Theme resumed."));
    } else if matches!(get("error"), Some(Value::String(e)) if e == b"resuming") {
        out.push_str(&notice(
            "message6",
            "error",
            false,
            "Theme could not be resumed because it triggered a <strong>fatal error</strong>.",
        ));
    } else if isset("enabled-auto-update") {
        out.push_str(&notice(
            "message7",
            "updated",
            true,
            "Theme will be auto-updated.",
        ));
    } else if isset("disabled-auto-update") {
        out.push_str(&notice(
            "message8",
            "updated",
            true,
            "Theme will no longer be auto-updated.",
        ));
    }
    if active.is_none() {
        let escaped_current = esc_html(ctx, current.as_bytes())?;
        let msg = if is_child {
            let escaped_parent = esc_html(ctx, template.as_bytes())?;
            format!(
                "The active child theme (<code>{escaped_current}</code>, parent <code>{escaped_parent}</code>) is not compiled into this WPRS binary. Please activate one of the compiled themes below."
            )
        } else {
            format!(
                "The active theme (<code>{escaped_current}</code>) is a PHP theme that is not compiled into this WPRS binary. Please activate one of the compiled themes below."
            )
        };
        out.push_str(&notice(
            "wprs-uncompiled-theme",
            "notice-warning",
            false,
            &msg,
        ));
    }
    let actions = current_theme_actions(ctx, &mut admin)?;
    out.push_str(&format!(
        "<div class=\"theme-browser{}\">\n\t<div class=\"themes wp-clearfix\">\n\n",
        if searching { " search-loading" } else { "" }
    ));
    for theme in &prepared {
        out.push_str(&card(ctx, &mut admin, theme)?);
    }
    out.push_str("\t</div>\n</div>\n<div class=\"theme-overlay\" tabindex=\"0\" role=\"dialog\" aria-label=\"Theme Details\"></div>\n\n<p class=\"no-themes\">No themes found. Try a different search.</p>\n\n</div><!-- .wrap -->\n");
    let message = auto_update_message(ctx)?;
    let templates = super::dashboard::fill(ctx, TEMPLATES)?
        .replace("{auto_update_message}", &message)
        .replace("{current_theme_actions}", &actions);
    out.push_str(&templates);
    out.push_str(&super::dashboard::fill(ctx, UPDATE_NOTICES)?);
    update_localizations(ctx, &mut admin)?;
    body.extend(out.into_bytes());
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// The `updates` script data: _wpUpdatesSettings and _wpUpdatesItemCounts.
pub fn update_localizations(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    update_settings(ctx, admin)?;
    item_counts(ctx, admin, None)
}

/// The `updates` script's _wpUpdatesSettings.
pub fn update_settings(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    let updates = nonce(ctx, "updates")?;
    admin.scripts.localize_raw(
        "updates",
        "_wpUpdatesSettings",
        &format!("{{\"ajax_nonce\":\"{updates}\"}}"),
    );
    Ok(())
}

/// _wpUpdatesItemCounts: the plugin lists (plugins.php) and
/// wp_get_update_data().
pub fn item_counts(ctx: &mut Ctx, admin: &mut Admin, plugins: Option<&str>) -> Result<()> {
    let counts = page::update_counts(ctx, admin)?;
    let plugins = plugins.map_or(String::new(), |p| format!("\"plugins\":{p},"));
    admin.scripts.localize_raw(
        "updates",
        "_wpUpdatesItemCounts",
        &format!(
            "{{{plugins}\"totals\":{{\"counts\":{{\"plugins\":{},\"themes\":{},\"wordpress\":{},\"translations\":{},\"total\":{}}},\"title\":\"\"}}}}",
            counts.plugins, counts.themes, counts.wordpress, counts.translations, counts.total
        ),
    );
    Ok(())
}
