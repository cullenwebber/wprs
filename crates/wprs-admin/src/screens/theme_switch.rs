//! wp-includes/theme.php switch_theme() and check_theme_switched(): the
//! activation request's option writes, then the next request's
//! `after_switch_theme` callbacks (_wp_menus_changed, _wp_sidebars_changed
//! through retrieve_widgets( true )) and flush_rewrite_rules().
//!
//! Ported for the compiled-in themes: the bundled block themes and the
//! compiled classic themes (ADR 0014), in either direction. Child themes,
//! the Customizer and themes that are not compiled in refuse.
use super::Result;
use super::page::lossy;
use crate::Ctx;
use wprs_php::{Key, PhpArray, Value};
use wprs_theme::bundled;

fn opt(ctx: &mut Ctx, name: &str) -> Result<Value> {
    wprs_options::get(ctx, name, None).map_err(|e| e.to_string())
}

fn update(ctx: &mut Ctx, name: &str, value: Value, autoload: &Value) -> Result<()> {
    wprs_options::update(ctx, name, value, autoload).map_err(|e| e.to_string())?;
    Ok(())
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => lossy(s),
        _ => String::new(),
    }
}

/// get_theme_mods() for the theme named by the `stylesheet` option.
fn theme_mods(ctx: &mut Ctx) -> Result<PhpArray> {
    let slug = text(&opt(ctx, "stylesheet")?);
    match opt(ctx, &format!("theme_mods_{slug}"))? {
        Value::Array(mods) => Ok(mods),
        Value::Bool(false) => {
            // The deprecated mods_{name} location.
            let name = match opt(ctx, "current_theme")? {
                Value::Bool(false) => compiled(ctx, &slug)
                    .map(|(_, style, _)| wprs_theme::theme_info::style_header(style, "Name"))
                    .unwrap_or_default(),
                other => text(&other),
            };
            if let Value::Array(legacy) = opt(ctx, &format!("mods_{name}"))? {
                return Ok(legacy);
            }
            Ok(PhpArray::new())
        }
        _ => Ok(PhpArray::new()),
    }
}

/// get_theme_mod( $name ) without a default.
pub fn theme_mod(ctx: &mut Ctx, name: &str) -> Result<Value> {
    let val = theme_mods(ctx)?
        .get(&Key::from_bytes(name.as_bytes().to_vec()))
        .cloned()
        .unwrap_or(Value::Bool(false));
    let hook = format!("theme_mod_{name}");
    if wprs_hooks::HookContext::hooks(ctx)
        .has(&hook, None, None)
        .to_bool()
    {
        return Ok(wprs_hooks::apply_filters(ctx, &hook, val, &[]));
    }
    Ok(val)
}

/// set_theme_mod( $name, $value ).
pub fn set_theme_mod(ctx: &mut Ctx, name: &str, value: Value) -> Result<()> {
    let mut mods = theme_mods(ctx)?;
    let key = Key::from_bytes(name.as_bytes().to_vec());
    let old = mods.get(&key).cloned().unwrap_or(Value::Bool(false));
    let hook = format!("pre_set_theme_mod_{name}");
    let value = if wprs_hooks::HookContext::hooks(ctx)
        .has(&hook, None, None)
        .to_bool()
    {
        wprs_hooks::apply_filters(ctx, &hook, value, &[old])
    } else {
        value
    };
    mods.insert(key, value);
    let slug = text(&opt(ctx, "stylesheet")?);
    update(
        ctx,
        &format!("theme_mods_{slug}"),
        Value::Array(mods),
        &Value::Null,
    )
}

/// A compiled-in theme: (stylesheet, style.css, is a block theme).
fn compiled(ctx: &mut Ctx, stylesheet: &str) -> Option<(&'static str, &'static str, bool)> {
    if let Some(theme) = bundled::by_stylesheet(stylesheet) {
        return Some((theme.stylesheet, theme.style_css, true));
    }
    if let Some(theme) = wprs_theme::ThemeContext::classic_themes(ctx)
        .iter()
        .find(|theme| theme.stylesheet() == stylesheet)
    {
        return Some((theme.stylesheet(), theme.style_css(), false));
    }
    super::themes::installed_uncached(ctx)
        .ok()?
        .into_iter()
        .find(|t| t.stylesheet == stylesheet)
        .map(|t| (t.stylesheet, t.style_css(), false))
}

/// $wp_registered_sidebars: the loaded classic theme's sidebars, or a block
/// theme's copy of the previous classic theme's (wp_classic_sidebars).
fn registered_sidebars(ctx: &mut Ctx) -> Result<PhpArray> {
    if wprs_theme::classic::active(ctx)
        .map_err(|e| e.to_string())?
        .is_some()
        && wprs_theme::classic::loaded(ctx).is_none()
    {
        wprs_theme::classic::load_theme(ctx).map_err(|e| e.to_string())?;
        if wprs_theme::classic::loaded(ctx).is_some() {
            wprs_theme::classic::widgets::wp_widgets_init(ctx).map_err(|e| e.to_string())?;
        }
    }
    let mut out = PhpArray::new();
    for (id, sidebar) in wprs_rest::registered_sidebars(ctx).map_err(|e| e.to_string())? {
        out.insert(Key::from_bytes(id), Value::Array(sidebar));
    }
    Ok(out)
}

/// The pattern cache site transient of a theme. WP_Theme::$cache_hash is
/// md5( theme root path . '/' . stylesheet ), a path wprs does not have; the
/// cached entry is recognized by its pattern slugs instead. A theme without
/// pattern files caches an empty list, recognized by its Version.
pub fn delete_pattern_cache(ctx: &mut Ctx, stylesheet: &str) -> Result<()> {
    use wprs_query::QueryContext as _;
    let p = ctx.table_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT option_name, option_value FROM {p}options WHERE option_name LIKE '\\_site\\_transient\\_wp\\_theme\\_files\\_patterns-%'"
        ))
        .map_err(|e| e.to_string())?;
    let prefix = format!("{stylesheet}/");
    let version = |style: &str| wprs_theme::theme_info::style_header(style, "Version");
    // The compiled themes without pattern files, as (stylesheet, Version).
    let patternless: Vec<(&'static str, String)> = wprs_theme::ThemeContext::classic_themes(ctx)
        .iter()
        .map(|theme| (theme.stylesheet(), version(theme.style_css())))
        .collect();
    for row in rows {
        let name = lossy(&wprs_feeds::content::field(&row, "option_name"));
        let value = wprs_php::decode_stored(&wprs_feeds::content::field(&row, "option_value"));
        let Value::Array(data) = value else {
            continue;
        };
        let Some(Value::Array(patterns)) = data.get(&Key::from_bytes(b"patterns".to_vec())) else {
            continue;
        };
        let mut owners = patterns.iter().map(|(_, p)| match p {
            Value::Array(p) => text(
                p.get(&Key::from_bytes(b"slug".to_vec()))
                    .unwrap_or(&Value::Null),
            ),
            _ => String::new(),
        });
        let owned = match owners.next() {
            Some(first) => first.starts_with(&prefix),
            None => {
                let cached = text(
                    data.get(&Key::from_bytes(b"version".to_vec()))
                        .unwrap_or(&Value::Null),
                );
                patternless
                    .iter()
                    .any(|(owner, v)| *v == cached && *owner == stylesheet)
            }
        };
        if owned {
            let transient = name.trim_start_matches("_site_transient_");
            wprs_options::site_transients::delete(ctx, transient).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// switch_theme( $stylesheet ) for a compiled-in theme; `is_admin` is
/// is_admin() (true from wp-admin, false from WP-CLI).
pub fn switch_theme(ctx: &mut Ctx, stylesheet: &str, is_admin: bool) -> Result<()> {
    let (_, new_style, new_block) =
        compiled(ctx, stylesheet).ok_or("switch_theme of a missing theme")?;
    let old = text(&opt(ctx, "stylesheet")?);
    let old_template = text(&opt(ctx, "template")?);
    let old_stylesheet = old.as_str();
    let old_template_str = if old_template.is_empty() {
        old_stylesheet
    } else {
        old_template.as_str()
    };
    // The global, as this request (still under the old theme) registered it.
    let registered = registered_sidebars(ctx)?;
    // validate_theme_requirements(): the bundled themes' requirements hold.
    // The loaded $sidebars_widgets (wp_get_sidebars_widgets()) is kept in
    // the old theme's modifications.
    let mut sidebars = match opt(ctx, "sidebars_widgets")? {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };
    sidebars.remove(&Key::from_bytes(b"array_version".to_vec()));
    let mut saved = PhpArray::new();
    saved.insert(
        Key::from_bytes(b"time".to_vec()),
        Value::Int(wprs_auth::cookie::AuthContext::now(ctx)),
    );
    saved.insert(Key::from_bytes(b"data".to_vec()), Value::Array(sidebars));
    set_theme_mod(ctx, "sidebars_widgets", Value::Array(saved))?;
    let locations = theme_mod(ctx, "nav_menu_locations")?;
    update(
        ctx,
        "theme_switch_menu_locations",
        locations.clone(),
        &Value::Bool(true),
    )?;
    let template = stylesheet.to_string();
    update(
        ctx,
        "template",
        Value::String(template.into_bytes()),
        &Value::Null,
    )?;
    update(
        ctx,
        "stylesheet",
        Value::String(stylesheet.as_bytes().to_vec()),
        &Value::Null,
    )?;
    wprs_options::delete(ctx, "template_root").map_err(|e| e.to_string())?;
    wprs_options::delete(ctx, "stylesheet_root").map_err(|e| e.to_string())?;
    let name = wprs_theme::theme_info::style_header(new_style, "Name");
    update(
        ctx,
        "current_theme",
        Value::String(name.clone().into_bytes()),
        &Value::Null,
    )?;
    // is_admin(): migrate from the old mods_{name} option.
    if is_admin && opt(ctx, &format!("theme_mods_{stylesheet}"))? == Value::Bool(false) {
        // ( array ) get_option( 'mods_' . $new_name ).
        let mut defaults = match opt(ctx, &format!("mods_{name}"))? {
            Value::Array(a) => a,
            other => {
                let mut a = PhpArray::new();
                a.insert(Key::Int(0), other);
                a
            }
        };
        if locations.to_bool()
            && !defaults
                .get(&Key::from_bytes(b"nav_menu_locations".to_vec()))
                .is_some_and(Value::to_bool)
        {
            defaults.insert(
                Key::from_bytes(b"nav_menu_locations".to_vec()),
                locations.clone(),
            );
        }
        wprs_options::add(
            ctx,
            &format!("theme_mods_{stylesheet}"),
            Value::Array(defaults),
            &Value::Null,
        )
        .map_err(|e| e.to_string())?;
    }
    // Stores classic sidebars for later use by block themes.
    if new_block {
        set_theme_mod(ctx, "wp_classic_sidebars", Value::Array(registered))?;
    }
    update(
        ctx,
        "theme_switched",
        Value::String(old_stylesheet.as_bytes().to_vec()),
        &Value::Null,
    )?;
    delete_pattern_cache(ctx, stylesheet)?;
    if !old_stylesheet.is_empty() {
        delete_pattern_cache(ctx, old_stylesheet)?;
    }
    let mut autoload = PhpArray::new();
    autoload.insert(
        Key::from_bytes(format!("theme_mods_{stylesheet}").into_bytes()),
        Value::String(b"yes".to_vec()),
    );
    if !old_stylesheet.is_empty() {
        autoload.insert(
            Key::from_bytes(format!("theme_mods_{old_stylesheet}").into_bytes()),
            Value::String(b"no".to_vec()),
        );
    }
    wprs_options::set_autoload_values(ctx, &autoload).map_err(|e| e.to_string())?;
    let mut new_theme_props = PhpArray::new();
    new_theme_props.insert(
        Key::from_bytes(b"stylesheet".to_vec()),
        Value::String(stylesheet.as_bytes().to_vec()),
    );
    new_theme_props.insert(
        Key::from_bytes(b"template".to_vec()),
        Value::String(stylesheet.as_bytes().to_vec()),
    );
    let new_theme_val = Value::Object {
        class: "WP_Theme".into(),
        properties: new_theme_props,
    };
    let mut old_theme_props = PhpArray::new();
    old_theme_props.insert(
        Key::from_bytes(b"stylesheet".to_vec()),
        Value::String(old_stylesheet.as_bytes().to_vec()),
    );
    old_theme_props.insert(
        Key::from_bytes(b"template".to_vec()),
        Value::String(old_template_str.as_bytes().to_vec()),
    );
    let old_theme_val = Value::Object {
        class: "WP_Theme".into(),
        properties: old_theme_props,
    };
    wprs_hooks::do_action(
        ctx,
        "switch_theme",
        &[
            Value::String(name.into_bytes()),
            new_theme_val,
            old_theme_val,
        ],
    );
    Ok(())
}

/// The core widgets wp_widgets_init() registers, as (id_base, option name).
const CORE_WIDGETS: [&str; 19] = [
    "pages",
    "calendar",
    "archives",
    "links",
    "media_audio",
    "media_image",
    "media_gallery",
    "media_video",
    "meta",
    "search",
    "text",
    "categories",
    "recent-posts",
    "recent-comments",
    "rss",
    "tag_cloud",
    "nav_menu",
    "custom_html",
    "block",
];

/// wp_widgets_init() on `init` (priority 1), as far as the database goes:
/// each core widget's WP_Widget::get_settings() saves a missing option as
/// `['_multiwidget' => 1]` (taking a legacy option's settings first), so
/// every request on an installed site creates the ones a fresh site lacks.
pub fn wp_widgets_init(ctx: &mut Ctx) -> Result<()> {
    for base in CORE_WIDGETS {
        if base == "links" && !opt(ctx, "link_manager_enabled")?.to_bool() {
            continue;
        }
        let name = format!("widget_{base}");
        if opt(ctx, &name)? != Value::Bool(false) {
            continue;
        }
        let alt = match base {
            "recent-posts" => Some("widget_recent_entries"),
            "recent-comments" => Some("widget_recent_comments"),
            _ => None,
        };
        if let Some(alt) = alt
            && let Value::Array(mut legacy) = opt(ctx, alt)?
        {
            legacy.insert(Key::from_bytes(b"_multiwidget".to_vec()), Value::Int(1));
            update(ctx, &name, Value::Array(legacy), &Value::Null)?;
            continue;
        }
        let mut saved = PhpArray::new();
        saved.insert(Key::from_bytes(b"_multiwidget".to_vec()), Value::Int(1));
        update(ctx, &name, Value::Array(saved), &Value::Null)?;
    }
    Ok(())
}

/// _wp_menus_changed(): the new theme's locations mapped from the old
/// theme's (wp_map_nav_menu_locations()).
fn menus_changed(ctx: &mut Ctx) -> Result<()> {
    let old = wprs_options::get(
        ctx,
        "theme_switch_menu_locations",
        Some(Value::Array(PhpArray::new())),
    )
    .map_err(|e| e.to_string())?;
    // get_nav_menu_locations().
    let new = match theme_mod(ctx, "nav_menu_locations")? {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };
    // get_registered_nav_menus(): block themes register none.
    let registered: Vec<String> = if wprs_theme::classic::loaded(ctx).is_some() {
        wprs_theme::ThemeContext::theme_state(ctx)
            .classic
            .nav_menus
            .iter()
            .map(|(location, _)| location.clone())
            .collect()
    } else {
        Vec::new()
    };
    let mapped = map_nav_menu_locations(new, old, &registered)?;
    set_theme_mod(ctx, "nav_menu_locations", Value::Array(mapped))?;
    wprs_options::delete(ctx, "theme_switch_menu_locations").map_err(|e| e.to_string())?;
    Ok(())
}

/// wp_map_nav_menu_locations( $new_nav_menu_locations, $old_nav_menu_locations ).
fn map_nav_menu_locations(new: PhpArray, old: Value, registered: &[String]) -> Result<PhpArray> {
    let is_registered = |k: &Key| {
        registered
            .iter()
            .any(|r| Key::from_bytes(r.as_bytes().to_vec()) == *k)
    };
    // array_intersect_key( $new, $registered_nav_menus ).
    let mut new_locations = PhpArray::new();
    for (k, v) in new.iter() {
        if is_registered(k) {
            new_locations.insert(k.clone(), v.clone());
        }
    }
    let mut old = match old {
        Value::Array(a) if !a.is_empty() => a,
        _ => return Ok(new_locations),
    };
    let reg_key = |r: &String| Key::from_bytes(r.as_bytes().to_vec());
    // One old and one new location: map it.
    if old.iter().count() == 1 && registered.len() == 1 {
        let (_, menu) = old.iter().last().expect("one location");
        new_locations.insert(reg_key(&registered[0]), menu.clone());
        return Ok(new_locations);
    }
    // Locations with the same slug.
    for location in registered {
        let k = reg_key(location);
        if let Some(menu) = old.get(&k).cloned() {
            new_locations.insert(k.clone(), menu);
            old.remove(&k);
        }
    }
    if old.is_empty() {
        return Ok(new_locations);
    }
    const GROUPS: &[&[&str]] = &[
        &["primary", "menu-1", "main", "header", "navigation", "top"],
        &["secondary", "menu-2", "footer", "subsidiary", "bottom"],
        &["social"],
    ];
    // stripos() either way for string keys; numeric keys never match a slug.
    let matches = |k: &Key, slug: &str| match k {
        Key::Int(_) => false,
        Key::String(name) => contains_i(name, slug.as_bytes()) || contains_i(slug.as_bytes(), name),
    };
    for group in GROUPS {
        for slug in group.iter() {
            'new: for location in registered {
                let new_key = reg_key(location);
                if !matches(&new_key, slug) {
                    continue;
                }
                for (old_location, menu) in old.clone().iter() {
                    for slug in group.iter() {
                        if !matches(old_location, slug) {
                            continue;
                        }
                        if old.get(old_location).is_some_and(Value::to_bool) {
                            new_locations.insert(new_key.clone(), menu.clone());
                            old.remove(old_location);
                            continue 'new;
                        }
                    }
                }
            }
        }
    }
    Ok(new_locations)
}

/// stripos( $haystack, $needle ) !== false.
fn contains_i(haystack: &[u8], needle: &[u8]) -> bool {
    let h = haystack.to_ascii_lowercase();
    let n = needle.to_ascii_lowercase();
    n.is_empty() || h.windows(n.len()).any(|w| w == n.as_slice())
}

/// check_theme_switched() on init (priority 99): the `after_switch_theme`
/// callbacks and flush_rewrite_rules() once after a switch. Under a classic
/// theme it runs from the theme's `init` (wprs_theme::classic::init), once
/// widgets_init registered its sidebars; earlier calls leave it pending.
pub fn check_theme_switched(ctx: &mut Ctx) -> Result<()> {
    let switched = opt(ctx, "theme_switched")?;
    if !switched.to_bool() {
        return Ok(());
    }
    if wprs_theme::classic::active(ctx)
        .map_err(|e| e.to_string())?
        .is_some()
        && wprs_theme::classic::loaded(ctx).is_none()
    {
        return Ok(());
    }
    let old = text(&switched);
    let old_name = compiled(ctx, &old)
        .map(|(_, style, _)| wprs_theme::theme_info::style_header(style, "Name"))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| old.clone());
    if opt(ctx, "theme_switched_via_customizer")?.to_bool() {
        update(
            ctx,
            "theme_switched_via_customizer",
            Value::Bool(false),
            &Value::Null,
        )?;
    }
    menus_changed(ctx)?;
    // _wp_sidebars_changed(): retrieve_widgets( true ).
    wprs_rest::retrieve_widgets(ctx).map_err(|e| e.to_string())?;
    let mut old_theme_props = PhpArray::new();
    old_theme_props.insert(
        Key::from_bytes(b"stylesheet".to_vec()),
        Value::String(old.as_bytes().to_vec()),
    );
    old_theme_props.insert(
        Key::from_bytes(b"template".to_vec()),
        Value::String(old.as_bytes().to_vec()),
    );
    let old_theme_val = Value::Object {
        class: "WP_Theme".into(),
        properties: old_theme_props,
    };
    wprs_hooks::do_action(
        ctx,
        "after_switch_theme",
        &[Value::String(old_name.into_bytes()), old_theme_val],
    );
    // flush_rewrite_rules() on wp_loaded: refresh_rewrite_rules() stores the
    // regenerated rules ('' under plain permalinks). The hard flush writes no
    // .htaccess: got_mod_rewrite() is false off Apache.
    let rewrite = wprs_query::rewrite::Rewrite::load(ctx).map_err(|e| e.to_string())?;
    let rules = if rewrite.using_permalinks() {
        wprs_query::rewrite::rules_to_value(&rewrite.rewrite_rules())
    } else {
        Value::String(Vec::new())
    };
    update(ctx, "rewrite_rules", rules, &Value::Null)?;
    update(ctx, "theme_switched", Value::Bool(false), &Value::Null)
}
