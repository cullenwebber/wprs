//! WP_REST_Sidebars_Controller reads, with the widget registry and
//! retrieve_widgets() they run first (which can update sidebars_widgets).
use crate::handlers::{self, Validate, Validator};
use crate::url::rest_url;
use crate::{
    Links, Matched, Outcome, RestContext, RestError, RestErrorResponse, RestResponse, add_link,
    assoc, list, require_unhooked, text,
};
use wprs_hooks::apply_filters;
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

/// The core widget classes wp_widgets_init() registers, in order:
/// (id_base, option_name, alt_option_name).
pub(crate) const CORE_WIDGETS: &[(&str, &str, Option<&str>)] = &[
    ("pages", "widget_pages", None),
    ("calendar", "widget_calendar", None),
    ("archives", "widget_archives", None),
    ("media_audio", "widget_media_audio", None),
    ("media_image", "widget_media_image", None),
    ("media_gallery", "widget_media_gallery", None),
    ("media_video", "widget_media_video", None),
    ("meta", "widget_meta", None),
    ("search", "widget_search", None),
    ("text", "widget_text", None),
    ("categories", "widget_categories", None),
    (
        "recent-posts",
        "widget_recent-posts",
        Some("widget_recent_entries"),
    ),
    (
        "recent-comments",
        "widget_recent-comments",
        Some("widget_recent_comments"),
    ),
    ("rss", "widget_rss", None),
    ("tag_cloud", "widget_tag_cloud", None),
    ("nav_menu", "widget_nav_menu", None),
    ("custom_html", "widget_custom_html", None),
    ("block", "widget_block", None),
];

/// array_keys( $wp_registered_widgets ) after WP_Widget_Factory's
/// _register_widgets(): each class's numbered instances in its settings,
/// or its `-1`-numbered placeholder.
pub(crate) fn registered_widget_ids<C: RestContext>(
    ctx: &mut C,
) -> Result<Vec<Vec<u8>>, RestError> {
    // $wp_registered_widgets is built once, at widgets_init: later option
    // writes of the request register nothing (see `PendingWidgets`).
    let snapshot = ctx
        .theme_state()
        .features
        .get_mut::<WidgetsSnapshot>()
        .0
        .clone();
    let mut ids = match snapshot {
        Some(ids) => ids,
        None => {
            let ids = stored_widget_ids(ctx)?;
            ctx.theme_state().features.get_mut::<WidgetsSnapshot>().0 = Some(ids.clone());
            ids
        }
    };
    // Widgets registered by this request's saves.
    for id in ctx
        .theme_state()
        .features
        .get_mut::<crate::widget_writes::PendingWidgets>()
        .0
        .clone()
    {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The registered widget ids at the request's first lookup.
#[derive(Debug, Default)]
struct WidgetsSnapshot(Option<Vec<Vec<u8>>>);

fn stored_widget_ids<C: RestContext>(ctx: &mut C) -> Result<Vec<Vec<u8>>, RestError> {
    if wprs_options::get(ctx, "link_manager_enabled", None)?.to_bool() {
        return unsupported("the Links widget");
    }
    require_unhooked(ctx, "wp_register_sidebar_widget")?;
    let mut ids = Vec::new();
    for (id_base, option, _alt) in CORE_WIDGETS {
        // WP_Widget::get_settings().
        let settings = wprs_options::get(ctx, option, None)?;
        if settings == Value::Bool(false) {
            // get_settings() would save the (alt option) settings: a write.
            return unsupported(format!("the missing {option} option"));
        }
        let settings = match settings {
            Value::Array(settings) => settings,
            _ => PhpArray::new(),
        };
        if !settings.is_empty() && settings.get(&key("_multiwidget")).is_none() {
            return unsupported("wp_convert_widget_settings()");
        }
        let mut empty = true;
        for (number, _) in settings.iter() {
            if matches!(number, Key::String(s) if s == b"_multiwidget" || s == b"__i__") {
                continue;
            }
            // is_numeric( $number ): integer keys, or numeric string keys.
            let numeric = match number {
                Key::Int(_) => true,
                Key::String(s) => Value::String(s.clone()).numeric_value().is_some(),
            };
            if numeric {
                let id = [id_base.as_bytes(), b"-", &key_bytes(number)].concat();
                let id = id.to_ascii_lowercase();
                if !ids.contains(&id) {
                    ids.push(id);
                }
                empty = false;
            }
        }
        if empty {
            let id = format!("{id_base}-1").into_bytes();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    Ok(ids)
}

/// $wp_registered_sidebars: the classic theme's registered sidebars, in
/// order; for a block theme, _wp_block_theme_register_classic_sidebars()'s
/// copy of the previous classic theme's (the wp_classic_sidebars theme mod).
pub fn registered_sidebars<C: RestContext>(
    ctx: &mut C,
) -> Result<Vec<(Vec<u8>, PhpArray)>, RestError> {
    if wprs_theme::classic::loaded(ctx).is_some() {
        return Ok(ctx.theme_state().classic.widgets.sidebars.clone());
    }
    let classic =
        wprs_theme::classic::mods::get_theme_mod(ctx, "wp_classic_sidebars", Value::Bool(false))?;
    let mut sidebars: Vec<(Vec<u8>, PhpArray)> = Vec::new();
    if let Value::Array(classic) = classic {
        for (_, sidebar) in classic.iter() {
            let Value::Array(sidebar) = sidebar else {
                return unsupported("non-array wp_classic_sidebars entries");
            };
            let Some(Value::String(id)) = sidebar.get(&key("id")) else {
                return unsupported("wp_classic_sidebars entries without a string id");
            };
            let id = id.clone();
            match sidebars.iter_mut().find(|(known, _)| *known == id) {
                Some((_, known)) => *known = sidebar.clone(),
                None => sidebars.push((id, sidebar.clone())),
            }
        }
    }
    Ok(sidebars)
}

fn array_of_lists(value: &Value) -> PhpArray {
    match value {
        Value::Array(a) => a.clone(),
        _ => PhpArray::new(),
    }
}

/// array_merge() of list-like arrays: values renumbered.
fn merge_lists(lists: &[&Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for value in lists {
        match value {
            Value::Array(a) => out.extend(a.iter().map(|(_, v)| v.clone())),
            Value::Null => {}
            other => out.push((*other).clone()),
        }
    }
    out
}

fn as_list(values: Vec<Value>) -> Value {
    let mut array = PhpArray::new();
    for (i, v) in values.into_iter().enumerate() {
        array.insert(Key::Int(i as i64), v);
    }
    Value::Array(array)
}

/// _wp_remove_unregistered_widgets(): array_intersect() keeps keys.
fn remove_unregistered(sidebars: &PhpArray, allowed: &[Vec<u8>]) -> PhpArray {
    let mut out = PhpArray::new();
    for (sidebar, widgets) in sidebars.iter() {
        let value = match widgets {
            Value::Array(widgets) => {
                let mut kept = PhpArray::new();
                for (k, id) in widgets.iter() {
                    let string = match id {
                        Value::String(s) => s.clone(),
                        Value::Int(n) => n.to_string().into_bytes(),
                        _ => continue,
                    };
                    if allowed.contains(&string) {
                        kept.insert(k.clone(), id.clone());
                    }
                }
                Value::Array(kept)
            }
            other => other.clone(),
        };
        out.insert(sidebar.clone(), value);
    }
    out
}

/// stripos( $haystack, $needle ) !== false.
fn contains_i(haystack: &[u8], needle: &[u8]) -> bool {
    let h = haystack.to_ascii_lowercase();
    let n = needle.to_ascii_lowercase();
    n.is_empty() || h.windows(n.len()).any(|w| w == n.as_slice())
}

/// wp_map_sidebars_widgets( $existing_sidebars_widgets ).
fn map_sidebars_widgets<C: RestContext>(
    ctx: &mut C,
    existing: PhpArray,
    registered: &[Vec<u8>],
) -> Result<PhpArray, RestError> {
    let inactive = key("wp_inactive_widgets");
    let mut new = PhpArray::new();
    new.insert(inactive.clone(), Value::Array(PhpArray::new()));
    if existing.is_empty() {
        return Ok(new);
    }
    let mut existing = existing;
    for (sidebar, widgets) in existing.clone().iter() {
        let name = key_bytes(sidebar);
        if name == b"wp_inactive_widgets" || name.starts_with(b"orphaned_widgets") {
            let merged = merge_lists(&[new.get(&inactive).unwrap_or(&Value::Null), widgets]);
            new.insert(inactive.clone(), as_list(merged));
            existing.remove(sidebar);
        }
    }
    if existing.iter().count() == 1 && registered.len() == 1 {
        let (_, widgets) = existing.iter().last().expect("one sidebar");
        new.insert(Key::from_bytes(registered[0].clone()), widgets.clone());
        return Ok(new);
    }
    for sidebar in registered {
        let k = Key::from_bytes(sidebar.clone());
        if let Some(widgets) = existing.get(&k).cloned() {
            new.insert(k.clone(), widgets);
            existing.remove(&k);
        } else if new.get(&k).is_none() {
            new.insert(k, Value::Array(PhpArray::new()));
        }
    }
    if !existing.is_empty() {
        // Map widgets from sidebars with matching slugs.
        const GROUPS: &[&[&str]] = &[
            &["sidebar", "primary", "main", "right"],
            &["second", "left"],
            &["sidebar-2", "footer", "bottom"],
            &["header", "top"],
        ];
        for group in GROUPS {
            for slug in group.iter() {
                for new_sidebar in registered {
                    if !contains_i(new_sidebar, slug.as_bytes())
                        && !contains_i(slug.as_bytes(), new_sidebar)
                    {
                        continue;
                    }
                    'existing: for (sidebar, widgets) in existing.clone().iter() {
                        let name = key_bytes(sidebar);
                        for slug in group.iter() {
                            if !contains_i(&name, slug.as_bytes())
                                && !contains_i(slug.as_bytes(), &name)
                            {
                                continue;
                            }
                            let nonempty = match widgets {
                                Value::Array(a) => !a.is_empty(),
                                Value::Null | Value::Bool(false) => false,
                                Value::String(s) => !(s.is_empty() || s == b"0"),
                                other => other.to_bool(),
                            };
                            if nonempty {
                                let k = Key::from_bytes(new_sidebar.clone());
                                let merged =
                                    merge_lists(&[new.get(&k).unwrap_or(&Value::Null), widgets]);
                                new.insert(k, as_list(merged));
                                existing.remove(sidebar);
                                // continue 3: the next new sidebar.
                                break 'existing;
                            }
                        }
                    }
                }
            }
        }
    }
    // Move any remaining widgets to inactive.
    for (_, widgets) in existing.iter() {
        if let Value::Array(w) = widgets
            && !w.is_empty()
        {
            let merged = merge_lists(&[new.get(&inactive).unwrap_or(&Value::Null), widgets]);
            new.insert(inactive.clone(), as_list(merged));
        }
    }
    // The previous theme's assignments (get_theme_mod( 'sidebars_widgets' )).
    let old =
        wprs_theme::classic::mods::get_theme_mod(ctx, "sidebars_widgets", Value::Bool(false))?;
    let old_data = match &old {
        Value::Array(a) => a.get(&key("data")).cloned(),
        _ => None,
    };
    if let Some(Value::Array(old_data)) = old_data {
        // array_filter(): drop falsy entries (empty sidebars).
        let mut old = PhpArray::new();
        for (k, v) in old_data.iter() {
            let truthy = match v {
                Value::Array(a) => !a.is_empty(),
                other => other.to_bool(),
            };
            if truthy {
                old.insert(k.clone(), v.clone());
            }
        }
        for (new_sidebar, new_widgets) in new.iter() {
            let nonempty = match new_widgets {
                Value::Array(a) => !a.is_empty(),
                other => other.to_bool(),
            };
            if old.get(new_sidebar).is_some() && nonempty {
                old.remove(new_sidebar);
            }
        }
        for (sidebar, _) in old.clone().iter() {
            if key_bytes(sidebar).starts_with(b"orphaned_widgets") {
                old.remove(sidebar);
            }
        }
        let all_widgets = registered_widget_ids(ctx)?;
        let mut old = remove_unregistered(&old, &all_widgets);
        for (k, v) in new.clone().iter() {
            if !matches!(v, Value::Array(_)) {
                new.insert(k.clone(), Value::Array(PhpArray::new()));
            }
        }
        if !old.is_empty() {
            // foreach by value: each loop walks a copy taken when it starts.
            for (old_sidebar, old_widgets) in old.clone().iter() {
                for (new_sidebar, new_widgets) in new.clone().iter() {
                    let Value::Array(old_widgets) = old_widgets else {
                        continue;
                    };
                    let new_widgets = array_of_lists(new_widgets);
                    for (k, widget_id) in old_widgets.iter() {
                        // array_search( $widget_id, $new_widgets, true ).
                        let Some((active_key, _)) =
                            new_widgets.iter().find(|(_, v)| *v == widget_id)
                        else {
                            continue;
                        };
                        if key_bytes(new_sidebar) == b"wp_inactive_widgets" {
                            if let Some(Value::Array(current)) = new.get(&inactive).cloned() {
                                let mut inactive_widgets = current;
                                inactive_widgets.remove(active_key);
                                new.insert(inactive.clone(), Value::Array(inactive_widgets));
                            }
                        } else if let Some(Value::Array(mut widgets)) =
                            old.get(old_sidebar).cloned()
                        {
                            widgets.remove(k);
                            old.insert(old_sidebar.clone(), Value::Array(widgets));
                        }
                    }
                }
            }
        }
        // array_merge( $new, $old ): string keys from $old replace.
        for (k, v) in old.iter() {
            if matches!(k, Key::Int(_)) {
                return unsupported("numeric sidebar IDs");
            }
            new.insert(k.clone(), v.clone());
        }
    }
    Ok(new)
}

/// The `$sidebars_widgets` global as wp_get_sidebars_widgets() leaves it:
/// the option without array_version.
fn sidebars_widgets_global<C: RestContext>(ctx: &mut C) -> Result<PhpArray, RestError> {
    match wprs_options::get(ctx, "sidebars_widgets", Some(Value::Array(PhpArray::new())))? {
        Value::Array(mut a) => {
            a.remove(&key("array_version"));
            Ok(a)
        }
        _ => unsupported("non-array sidebars_widgets"),
    }
}

/// The `$sidebars_widgets` global as wp_get_sidebars_widgets() last set it.
#[derive(Debug, Default)]
struct SidebarsGlobal(Option<PhpArray>);

/// WP_REST_Sidebars_Controller's $widgets_retrieved: retrieve_widgets() ran
/// for this request.
#[derive(Debug, Default)]
struct WidgetsRetrieved(bool);

/// retrieve_widgets(): reconcile the stored widget assignments with the
/// registered sidebars and widgets, saving them (update_option() writes
/// only a changed value).
pub fn retrieve_widgets<C: RestContext>(ctx: &mut C) -> Result<(), RestError> {
    let retrieved = &mut ctx.theme_state().features.get_mut::<WidgetsRetrieved>().0;
    if *retrieved {
        return Ok(());
    }
    *retrieved = true;
    let registered: Vec<Vec<u8>> = registered_sidebars(ctx)?
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let widget_ids = registered_widget_ids(ctx)?;
    // retrieve_widgets() reads the `$sidebars_widgets` global, which
    // wp_get_sidebars_widgets() last set: a write since then (an assignment
    // made before the first retrieve_widgets() of the request) is not in it.
    let stale = ctx
        .theme_state()
        .features
        .get_mut::<SidebarsGlobal>()
        .0
        .take();
    let mut sidebars = match stale {
        Some(stale) if !stale.is_empty() => stale,
        _ => sidebars_widgets_global(ctx)?,
    };
    let theme_mod =
        wprs_theme::classic::mods::get_theme_mod(ctx, "sidebars_widgets", Value::Bool(false))?;
    if !matches!(theme_mod, Value::Array(_)) {
        if sidebars.is_empty() {
            return Ok(());
        }
        let mut keys: Vec<Vec<u8>> = sidebars.iter().map(|(k, _)| key_bytes(k)).collect();
        keys.sort();
        let mut registered_sorted = registered.clone();
        registered_sorted.sort();
        if keys == registered_sorted {
            return Ok(());
        }
    }
    sidebars = remove_unregistered(&sidebars, &widget_ids);
    sidebars = map_sidebars_widgets(ctx, sidebars, &registered)?;
    for (k, v) in sidebars.clone().iter() {
        if !matches!(v, Value::Array(_)) {
            sidebars.insert(k.clone(), Value::Array(PhpArray::new()));
        }
    }
    let shown: Vec<Vec<u8>> = sidebars
        .iter()
        .flat_map(|(_, v)| {
            array_of_lists(v)
                .iter()
                .map(|(_, id)| id.clone())
                .collect::<Vec<_>>()
        })
        .filter_map(|id| match id {
            Value::String(s) => Some(s),
            Value::Int(n) => Some(n.to_string().into_bytes()),
            _ => None,
        })
        .collect();
    let mut lost = Vec::new();
    for id in &widget_ids {
        if shown.contains(id) {
            continue;
        }
        // preg_replace( '/.+?-([0-9]+)$/', '$1', $widget_id ).
        let number = match id.iter().rposition(|c| *c == b'-') {
            Some(at)
                if at > 0 && at + 1 < id.len() && id[at + 1..].iter().all(u8::is_ascii_digit) =>
            {
                id[at + 1..].to_vec()
            }
            _ => id.clone(),
        };
        let numeric = Value::String(number.clone()).numeric_value();
        if numeric.is_some() && Value::String(number).to_int() < 2 {
            continue;
        }
        lost.push(Value::String(id.clone()));
    }
    let inactive_key = key("wp_inactive_widgets");
    let current = sidebars.get(&inactive_key).cloned().unwrap_or(Value::Null);
    let mut merged = lost;
    merged.extend(merge_lists(&[&current]));
    sidebars.insert(inactive_key, as_list(merged));
    // wp_set_sidebars_widgets().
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

/// wp_get_sidebars_widgets() on a REST (non-admin) request after
/// retrieve_widgets().
pub(crate) fn wp_get_sidebars_widgets<C: RestContext>(ctx: &mut C) -> Result<PhpArray, RestError> {
    let sidebars = sidebars_widgets_global(ctx)?;
    ctx.theme_state().features.get_mut::<SidebarsGlobal>().0 = Some(sidebars.clone());
    let filtered = apply_filters(ctx, "sidebars_widgets", Value::Array(sidebars), &[]);
    match filtered {
        Value::Array(a) => Ok(a),
        _ => unsupported("non-array sidebars_widgets filter results"),
    }
}

/// wp_get_sidebar( $id ).
pub(crate) fn sidebar<C: RestContext>(
    ctx: &mut C,
    id: &[u8],
) -> Result<Option<PhpArray>, RestError> {
    get_sidebar(ctx, id)
}

fn get_sidebar<C: RestContext>(ctx: &mut C, id: &[u8]) -> Result<Option<PhpArray>, RestError> {
    for (registered, sidebar) in registered_sidebars(ctx)? {
        if registered == id {
            return Ok(Some(sidebar));
        }
    }
    if id == b"wp_inactive_widgets" {
        let mut sidebar = PhpArray::new();
        sidebar.insert(key("id"), text(b"wp_inactive_widgets"));
        sidebar.insert(key("name"), text(b"Inactive widgets"));
        return Ok(Some(sidebar));
    }
    Ok(None)
}

fn shows_in_rest(sidebar: &PhpArray) -> bool {
    sidebar
        .get(&key("show_in_rest"))
        .is_some_and(Value::to_bool)
}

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

/// get_items_permissions_check().
pub(crate) fn get_items_permission<C: RestContext>(
    ctx: &mut C,
    q: &crate::params::Query,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    if q.edit && !crate::can(ctx, b"edit_theme_options", &[])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_forbidden_context",
            message: "Sorry, you are not allowed to edit sidebars.",
            status: crate::auth_required_code(ctx),
        }));
    }
    retrieve_widgets(ctx)?;
    for (id, _) in wp_get_sidebars_widgets(ctx)?.iter() {
        if let Some(sidebar) = get_sidebar(ctx, &key_bytes(id))?
            && shows_in_rest(&sidebar)
        {
            return Ok(Ok(()));
        }
    }
    manage_permission(ctx)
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
            message: "Sorry, you are not allowed to edit sidebars.",
            status: crate::auth_required_code(ctx),
        }));
    }
    retrieve_widgets(ctx)?;
    let id = matched.param("id").unwrap_or_default().to_vec();
    if let Some(sidebar) = get_sidebar(ctx, &id)?
        && shows_in_rest(&sidebar)
    {
        return Ok(Ok(()));
    }
    manage_permission(ctx)
}

fn string_field(sidebar: &PhpArray, name: &str) -> Option<Vec<u8>> {
    match sidebar.get(&key(name)) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

/// (status, name, description, class, [before/after widget/title]).
type SidebarFields = (&'static str, Vec<u8>, Vec<u8>, Vec<u8>, [Vec<u8>; 4]);

/// prepare_item_for_response() for the default context.
fn prepare<C: RestContext>(ctx: &mut C, sidebar: &PhpArray) -> Result<RestResponse, RestError> {
    require_unhooked(ctx, "rest_prepare_sidebar")?;
    let id = string_field(sidebar, "id").unwrap_or_default();
    let registered = registered_sidebars(ctx)?.into_iter().any(|(r, _)| r == id);
    let mut fields: Vec<(&str, Value)> = vec![("id", text(&id))];
    let (status, name, description, class, html): SidebarFields;
    if registered {
        status = "active";
        name = string_field(sidebar, "name").unwrap_or_default();
        // wp_sidebar_description(): wp_kses( ..., 'sidebar_description' ).
        description = match string_field(sidebar, "description") {
            Some(d) if d.iter().any(|c| matches!(c, b'<' | b'&' | b'>')) => {
                return unsupported("sidebar descriptions with markup");
            }
            Some(d) => d,
            None => Vec::new(),
        };
        class = string_field(sidebar, "class").unwrap_or_default();
        html = [
            string_field(sidebar, "before_widget").unwrap_or_default(),
            string_field(sidebar, "after_widget").unwrap_or_default(),
            string_field(sidebar, "before_title").unwrap_or_default(),
            string_field(sidebar, "after_title").unwrap_or_default(),
        ];
    } else {
        status = "inactive";
        name = string_field(sidebar, "name").unwrap_or_default();
        description = Vec::new();
        class = Vec::new();
        // Unset: the schema defaults ('').
        html = Default::default();
    }
    // wp_is_block_theme() marks every sidebar inactive.
    let status = if ctx.is_block_theme() {
        "inactive"
    } else {
        status
    };
    fields.push(("name", text(&name)));
    fields.push(("description", text(&description)));
    fields.push(("class", text(&class)));
    for (field, value) in [
        "before_widget",
        "after_widget",
        "before_title",
        "after_title",
    ]
    .into_iter()
    .zip(html)
    {
        fields.push((field, text(&value)));
    }
    fields.push(("status", text(status.as_bytes())));
    // widgets: the sidebar's widgets that are registered, renumbered.
    let registered_widgets = registered_widget_ids(ctx)?;
    let sidebars = wp_get_sidebars_widgets(ctx)?;
    let widgets: Vec<Value> = match sidebars.get(&Key::from_bytes(id.clone())) {
        Some(Value::Array(w)) => w
            .iter()
            .filter(|(_, v)| match v {
                Value::String(s) => registered_widgets.contains(s),
                Value::Int(n) => registered_widgets.contains(&n.to_string().into_bytes()),
                _ => false,
            })
            .map(|(_, v)| v.clone())
            .collect(),
        _ => Vec::new(),
    };
    // rest_validate_value_from_schema( type array, items object|string ).
    if widgets.iter().any(|w| !matches!(w, Value::String(_))) {
        return unsupported("non-string sidebar widget IDs");
    }
    fields.push(("widgets", list(widgets)));
    let mut response = RestResponse::new(assoc(fields));
    let mut links = Links::new();
    let href = rest_url(ctx, b"/wp/v2/sidebars")?;
    add_link(&mut links, "collection", href, Vec::new());
    let href = rest_url(
        ctx,
        [b"/wp/v2/sidebars/".as_slice(), &id].concat().as_slice(),
    )?;
    add_link(&mut links, "self", href, Vec::new());
    let base = rest_url(ctx, b"/wp/v2/widgets")?;
    let href =
        wprs_formatting::query_arg::add_query_arg(ctx, &[(b"sidebar".to_vec(), text(&id))], &base)
            .map_err(|e| RestError::Unsupported(e.to_string()))?;
    add_link(
        &mut links,
        "https://api.w.org/widget",
        href,
        vec![("embeddable".into(), Value::Bool(true))],
    );
    response.links = links;
    Ok(response)
}

/// WP_REST_Sidebars_Controller::get_items().
pub(crate) fn get_items<C: RestContext>(ctx: &mut C, q: &crate::params::Query) -> Outcome {
    if q.raw.get(&key("_embed")).is_some() {
        return unsupported("embedded sidebar widgets");
    }
    retrieve_widgets(ctx)?;
    let manage = crate::can(ctx, b"edit_theme_options", &[])?;
    let mut data = Vec::new();
    for (id, _) in wp_get_sidebars_widgets(ctx)?.iter() {
        let Some(sidebar) = get_sidebar(ctx, &key_bytes(id))? else {
            continue;
        };
        if !manage && !shows_in_rest(&sidebar) {
            continue;
        }
        let response = prepare(ctx, &sidebar)?;
        data.push(crate::for_collection(ctx, response)?);
    }
    Ok(Ok(RestResponse::new(list(data))))
}

/// WP_REST_Sidebars_Controller::get_item().
pub(crate) fn get_item<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    q: &crate::params::Query,
) -> Outcome {
    if q.raw.get(&key("_embed")).is_some() {
        return unsupported("embedded sidebar widgets");
    }
    retrieve_widgets(ctx)?;
    let id = matched.param("id").unwrap_or_default().to_vec();
    let Some(sidebar) = get_sidebar(ctx, &id)? else {
        return Ok(Err(RestErrorResponse {
            code: "rest_sidebar_not_found",
            message: "No sidebar exists with that id.",
            status: 404,
        }));
    };
    Ok(Ok(prepare(ctx, &sidebar)?))
}

/// The `widgets` check of the update endpoint (type array, items object or
/// string, default []). Only lists of non-empty strings are supported.
fn validate_update<C: RestContext>(
    _: &mut C,
    request: &Validate<'_>,
) -> Result<Option<RestResponse>, RestError> {
    match request.args.get(&key("widgets")) {
        None | Some(Value::Null) | Some(Value::String(_)) => Ok(None),
        Some(Value::Array(items)) => {
            if items.iter().any(|(_, v)| match v {
                Value::String(s) => s.is_empty(),
                _ => true,
            }) {
                return unsupported("sidebar widgets other than non-empty strings");
            }
            if items.iter().any(|(k, _)| !matches!(k, Key::Int(_))) {
                return unsupported("a sidebar widgets object");
            }
            Ok(None)
        }
        Some(_) => unsupported("a scalar non-string sidebar widgets argument"),
    }
}

/// wp_set_sidebars_widgets().
fn wp_set_sidebars_widgets<C: RestContext>(
    ctx: &mut C,
    mut sidebars: PhpArray,
) -> Result<(), RestError> {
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

/// WP_REST_Sidebars_Controller::update_item().
pub(crate) fn update_item<C: RestContext>(
    ctx: &mut C,
    matched: &Matched,
    args: &PhpArray,
) -> Outcome {
    let id = matched.param("id").unwrap_or_default().to_vec();
    let Some(existing) = get_sidebar(ctx, &id)? else {
        return unsupported("updating an unregistered sidebar");
    };
    if id.iter().all(u8::is_ascii_digit) {
        return unsupported("a numeric sidebar id");
    }
    // isset( $request['widgets'] ): the update args carry no default.
    let requested: Option<Vec<Vec<u8>>> = match args.get(&key("widgets")) {
        None | Some(Value::Null) => None,
        // rest_is_array(): wp_parse_list() splits a string on [\s,]+.
        Some(Value::String(list)) => Some(
            list.split(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c | b','))
                .filter(|part| !part.is_empty())
                .map(<[u8]>::to_vec)
                .collect(),
        ),
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(|(_, v)| match v {
                    Value::String(s) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
        ),
        Some(_) => return unsupported("a non-array sidebar widgets argument"),
    };
    let Some(requested) = requested else {
        require_unhooked(ctx, "rest_save_sidebar")?;
        return Ok(Ok(prepare(ctx, &existing)?));
    };
    let original = wp_get_sidebars_widgets(ctx)?;
    let mut sidebars = original.clone();
    let inactive = b"wp_inactive_widgets".as_slice();
    let mut next_inactive = match original.get(&key("wp_inactive_widgets")) {
        None | Some(Value::Null) => 0,
        Some(Value::Array(w)) => w
            .iter()
            .filter_map(|(k, _)| match k {
                Key::Int(n) => Some(n + 1),
                Key::String(_) => None,
            })
            .max()
            .unwrap_or(0)
            .max(0),
        Some(_) => return unsupported("a non-array inactive widgets list"),
    };
    for (sidebar_key, widgets) in original.iter() {
        let sidebar_id = key_bytes(sidebar_key);
        let Value::Array(widgets) = widgets else {
            continue;
        };
        for (i, widget_id) in widgets.iter() {
            let listed = matches!(widget_id, Value::String(s) if requested.contains(s));
            if sidebar_id != id
                && listed
                && let Some(Value::Array(list)) = sidebars.get(sidebar_key)
            {
                let mut list = list.clone();
                list.remove(i);
                sidebars.insert(sidebar_key.clone(), Value::Array(list));
            }
            if sidebar_id == id && !listed {
                let mut list = match sidebars.get(&Key::from_bytes(inactive.to_vec())) {
                    Some(Value::Array(w)) => w.clone(),
                    _ => PhpArray::new(),
                };
                list.insert(Key::Int(next_inactive), widget_id.clone());
                next_inactive += 1;
                sidebars.insert(Key::from_bytes(inactive.to_vec()), Value::Array(list));
            }
        }
    }
    let mut list = PhpArray::new();
    for (n, widget) in requested.iter().enumerate() {
        list.insert(Key::Int(n as i64), text(widget));
    }
    sidebars.insert(Key::from_bytes(id.clone()), Value::Array(list));
    wp_set_sidebars_widgets(ctx, sidebars)?;
    let Some(sidebar) = get_sidebar(ctx, &id)? else {
        return unsupported("an unregistered sidebar after an update");
    };
    require_unhooked(ctx, "rest_save_sidebar")?;
    Ok(Ok(prepare(ctx, &sidebar)?))
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{Handler, READABLE};
    vec![
        Handler::new("/wp/v2/sidebars", READABLE, |ctx, c| {
            get_items(ctx, c.query)
        }),
        Handler::new(r#"/wp/v2/sidebars/(?P<id>[\w-]+)"#, READABLE, |ctx, c| {
            get_item(ctx, c.matched, c.query)
        }),
        Handler::new(
            r#"/wp/v2/sidebars/(?P<id>[\w-]+)"#,
            handlers::EDITABLE,
            |ctx, c| update_item(ctx, c.matched, c.args),
        ),
    ]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{EDITABLE, Permission, READABLE};
    vec![
        Permission::new("/wp/v2/sidebars", READABLE, |ctx, c| {
            get_items_permission(ctx, c.query)
        }),
        Permission::new(r#"/wp/v2/sidebars/(?P<id>[\w-]+)"#, READABLE, |ctx, c| {
            get_item_permission(ctx, c.matched, c.query)
        }),
        // update_item_permissions_check() (the Allow header's other methods).
        Permission::new(r#"/wp/v2/sidebars/(?P<id>[\w-]+)"#, EDITABLE, |ctx, _| {
            manage_permission(ctx)
        }),
    ]
}

/// The argument checks of the write endpoint.
pub(crate) fn validators<C: RestContext>() -> Vec<Validator<C>> {
    vec![Validator::new(
        r#"/wp/v2/sidebars/(?P<id>[\w-]+)"#,
        handlers::EDITABLE,
        validate_update::<C>,
    )]
}
