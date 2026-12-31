//! Sidebar and widget registry helpers from pinned wp-includes/widgets.php:
//! `register_sidebar`, `register_sidebars`, `unregister_sidebar`,
//! `is_registered_sidebar`, `wp_get_widget_defaults`, `_get_widget_id_base`,
//! `wp_parse_widget_id` and `wp_widget_description`.
//!
//! `register_sidebar()` also calls `add_theme_support( 'widgets' )`; theme
//! feature state belongs to the theme layer, so callers record that themselves.
//! Messages are the English source strings.

use wprs_formatting::{
    escaping::{EscapeContext, esc_html},
    query_arg::wp_parse_args,
};
use wprs_hooks::{apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value, functions::parse_str_arrays, pcre};

/// `$wp_registered_sidebars` and `$wp_registered_widgets`.
#[derive(Clone, Debug)]
pub struct WidgetRegistry {
    pub sidebars: PhpArray,
    pub widgets: PhpArray,
    /// `$wp_registered_widget_controls`.
    pub controls: PhpArray,
    /// `$wp_registered_widget_updates`.
    pub updates: PhpArray,
    /// `$_wp_sidebars_widgets`: the front-end copy of the `sidebars_widgets` option.
    pub sidebars_widgets_cache: Value,
    /// The `sidebars_widgets` option as `get_option()` returns it (`false` when unset).
    pub sidebars_widgets_option: Value,
    /// `did_action( 'widgets_init' )` is non-zero.
    pub widgets_init_done: bool,
    /// The widget options `get_option()` reads and `update_option()` writes (`widget_*`).
    pub options: PhpArray,
}

impl Default for WidgetRegistry {
    fn default() -> Self {
        Self {
            sidebars: PhpArray::new(),
            widgets: PhpArray::new(),
            controls: PhpArray::new(),
            updates: PhpArray::new(),
            sidebars_widgets_cache: Value::Null,
            sidebars_widgets_option: Value::Bool(false),
            widgets_init_done: false,
            options: PhpArray::new(),
        }
    }
}

/// Callbacks core replaced; they stay in `in_array` checks.
const DEPRECATED_CALLBACKS: [&[u8]; 22] = [
    b"wp_widget_pages",
    b"wp_widget_pages_control",
    b"wp_widget_calendar",
    b"wp_widget_calendar_control",
    b"wp_widget_archives",
    b"wp_widget_archives_control",
    b"wp_widget_links",
    b"wp_widget_meta",
    b"wp_widget_meta_control",
    b"wp_widget_search",
    b"wp_widget_recent_entries",
    b"wp_widget_recent_entries_control",
    b"wp_widget_tag_cloud",
    b"wp_widget_tag_cloud_control",
    b"wp_widget_categories",
    b"wp_widget_categories_control",
    b"wp_widget_text",
    b"wp_widget_text_control",
    b"wp_widget_rss",
    b"wp_widget_rss_control",
    b"wp_widget_recent_comments",
    b"wp_widget_recent_comments_control",
];

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn bytes(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn array_key(value: &Value) -> Key {
    match value {
        Value::Int(n) => Key::Int(*n),
        Value::Bool(b) => Key::Int(i64::from(*b)),
        Value::Null => Key::from_bytes(Vec::new()),
        other => Key::from_bytes(other.to_string_bytes()),
    }
}

/// `sprintf( $format, $i )` for `%d`, `%s`, `%%` and their positional forms.
fn sprintf_one(format: &[u8], i: i64) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < format.len() {
        if format[at] != b'%' {
            out.push(format[at]);
            at += 1;
            continue;
        }
        at += 1;
        let digits = format[at..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let positional = digits > 0 && format.get(at + digits) == Some(&b'$');
        if positional {
            at += digits + 1;
        }
        match format.get(at) {
            Some(b'%') if !positional => out.push(b'%'),
            Some(b'd') | Some(b's') => out.extend_from_slice(i.to_string().as_bytes()),
            _ => return Err("unsupported sprintf format".into()),
        }
        at += 1;
    }
    Ok(out)
}

/// wp-includes/widgets.php::is_registered_sidebar( $sidebar_id ).
pub fn is_registered_sidebar(registry: &WidgetRegistry, sidebar_id: &Value) -> bool {
    registry
        .sidebars
        .get(&array_key(sidebar_id))
        .is_some_and(|v| !matches!(v, Value::Null))
}

/// wp-includes/widgets.php::unregister_sidebar( $sidebar_id ).
pub fn unregister_sidebar(registry: &mut WidgetRegistry, sidebar_id: &Value) {
    registry.sidebars.remove(&array_key(sidebar_id));
}

/// wp-includes/widgets.php::register_sidebar( $args ): the registered ID.
pub fn register_sidebar<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
    args: &Value,
) -> Value {
    let i = registry.sidebars.iter().count() as i64 + 1;
    let mut defaults = PhpArray::new();
    for (name, value) in [
        ("name", Value::String(format!("Sidebar {i}").into_bytes())),
        ("id", Value::String(format!("sidebar-{i}").into_bytes())),
        ("description", bytes("")),
        ("class", bytes("")),
        (
            "before_widget",
            bytes("<li id=\"%1$s\" class=\"widget %2$s\">"),
        ),
        ("after_widget", bytes("</li>\n")),
        ("before_title", bytes("<h2 class=\"widgettitle\">")),
        ("after_title", bytes("</h2>\n")),
        ("before_sidebar", bytes("")),
        ("after_sidebar", bytes("")),
        ("show_in_rest", Value::Bool(false)),
    ] {
        defaults.insert(key(name), value);
    }
    let defaults = apply_filters(
        ctx,
        "register_sidebar_defaults",
        Value::Array(defaults),
        &[],
    );
    let sidebar = wp_parse_args(ctx, args, &defaults);
    let id = sidebar.get_bytes(b"id").cloned().unwrap_or(Value::Null);
    registry
        .sidebars
        .insert(array_key(&id), Value::Array(sidebar.clone()));
    do_action(ctx, "register_sidebar", &[Value::Array(sidebar)]);
    id
}

/// wp-includes/widgets.php::register_sidebars( $number, $args ).
pub fn register_sidebars<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
    number: i64,
    args: &Value,
) -> Result<(), String> {
    let args = match args {
        Value::String(query) => parse_str_arrays(query),
        Value::Array(a) => a.clone(),
        _ => PhpArray::new(),
    };
    let get = |name: &str| {
        args.get_bytes(name.as_bytes())
            .filter(|v| !matches!(v, Value::Null))
    };
    for i in 1..=number {
        let mut sidebar_args = args.clone();
        let name = if number > 1 {
            match get("name") {
                Some(format) => sprintf_one(&format.to_string_bytes(), i)?,
                None => format!("Sidebar {i}").into_bytes(),
            }
        } else {
            get("name").map_or_else(|| b"Sidebar".to_vec(), Value::to_string_bytes)
        };
        sidebar_args.insert(key("name"), Value::String(name));
        if let Some(id) = get("id") {
            let base = id.clone();
            sidebar_args.insert(key("id"), base.clone());
            let mut n = 2;
            while is_registered_sidebar(
                registry,
                sidebar_args.get_bytes(b"id").unwrap_or(&Value::Null),
            ) {
                let next = [base.to_string_bytes(), format!("-{n}").into_bytes()].concat();
                sidebar_args.insert(key("id"), Value::String(next));
                n += 1;
            }
        } else {
            let mut n = registry.sidebars.iter().count() as i64;
            loop {
                n += 1;
                let id = Value::String(format!("sidebar-{n}").into_bytes());
                let taken = is_registered_sidebar(registry, &id);
                sidebar_args.insert(key("id"), id);
                if !taken {
                    break;
                }
            }
        }
        register_sidebar(ctx, registry, &Value::Array(sidebar_args));
    }
    Ok(())
}

/// wp-includes/widgets.php::wp_get_widget_defaults().
pub fn wp_get_widget_defaults(registry: &WidgetRegistry) -> PhpArray {
    let mut defaults = PhpArray::new();
    for (index, _) in registry.sidebars.iter() {
        defaults.insert(index.clone(), Value::Array(PhpArray::new()));
    }
    defaults
}

/// wp-includes/widgets.php::_get_widget_id_base( $id ).
pub fn get_widget_id_base(id: &[u8]) -> Vec<u8> {
    pcre::preg_replace(b"/-[0-9]+$/", b"", id, None).map_or_else(|_| id.to_vec(), |(out, _)| out)
}

/// wp-includes/widgets.php::wp_parse_widget_id( $id ): `id_base`, and `number`
/// when the ID ends in `-N`.
pub fn wp_parse_widget_id(id: &[u8]) -> PhpArray {
    let mut parsed = PhpArray::new();
    if let Ok(Some(groups)) = pcre::preg_match(b"/^(.+)-(\\d+)$/", id)
        && let (Some(Some((b0, e0))), Some(Some((b1, e1)))) = (groups.get(1), groups.get(2))
    {
        parsed.insert(key("id_base"), Value::String(id[*b0..*e0].to_vec()));
        parsed.insert(
            key("number"),
            Value::Int(Value::String(id[*b1..*e1].to_vec()).to_int()),
        );
    } else {
        parsed.insert(key("id_base"), Value::String(id.to_vec()));
    }
    parsed
}

/// wp-includes/widgets.php::wp_widget_description( $id ): `None` is null.
pub fn wp_widget_description<C: EscapeContext>(
    ctx: &mut C,
    registry: &WidgetRegistry,
    id: &Value,
) -> Option<Value> {
    if matches!(id, Value::Array(_) | Value::Null | Value::Object { .. }) {
        return None;
    }
    let Some(Value::Array(widget)) = registry.widgets.get(&array_key(id)) else {
        return None;
    };
    let description = widget
        .get_bytes(b"description")
        .filter(|v| !matches!(v, Value::Null))?;
    esc_html(ctx, &description.to_string_bytes()).ok()
}

fn php_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.is_empty() || s == b"0",
        Value::Array(a) => a.iter().next().is_none(),
        other => !other.to_bool(),
    }
}

fn deprecated(callback: &Value) -> bool {
    matches!(callback, Value::String(s) if DEPRECATED_CALLBACKS.contains(&s.as_slice()))
}

/// `array_merge( $a, $b )` for string-keyed widget arrays.
fn merge(a: &PhpArray, b: &PhpArray) -> PhpArray {
    let mut out = a.clone();
    let mut next = out.iter().filter(|(k, _)| matches!(k, Key::Int(_))).count() as i64;
    for (k, v) in b.iter() {
        match k {
            Key::Int(_) => {
                out.insert(Key::Int(next), v.clone());
                next += 1;
            }
            Key::String(_) => out.insert(k.clone(), v.clone()),
        }
    }
    out
}

fn list(items: &[Value]) -> Value {
    let mut out = PhpArray::new();
    for (i, v) in items.iter().enumerate() {
        out.insert(Key::Int(i as i64), v.clone());
    }
    Value::Array(out)
}

fn id_base_key(id: &[u8]) -> Key {
    Key::from_bytes(get_widget_id_base(id))
}

/// The name, callback, options and extra parameters a widget or control registers with.
#[derive(Clone, Copy)]
pub struct WidgetArgs<'a> {
    pub name: &'a Value,
    pub callback: &'a Value,
    pub options: &'a Value,
    pub params: &'a [Value],
}

/// wp-includes/widgets.php::wp_register_sidebar_widget(). `is_callable` is PHP's `is_callable()`.
pub fn wp_register_sidebar_widget<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
    id: &[u8],
    args: WidgetArgs<'_>,
    is_callable: &dyn Fn(&Value) -> bool,
) {
    let WidgetArgs {
        name,
        callback: output_callback,
        options,
        params,
    } = args;
    let id = id.to_ascii_lowercase();
    let id_key = Key::from_bytes(id.clone());
    if php_empty(output_callback) {
        registry.widgets.remove(&id_key);
        return;
    }
    if deprecated(output_callback) && !is_callable(output_callback) {
        registry.controls.remove(&id_key);
        registry.updates.remove(&id_base_key(&id));
        return;
    }
    let mut defaults = PhpArray::new();
    defaults.insert(key("classname"), output_callback.clone());
    let options = wp_parse_args(ctx, options, &Value::Array(defaults));
    let mut widget = PhpArray::new();
    widget.insert(key("name"), name.clone());
    widget.insert(key("id"), Value::String(id.clone()));
    widget.insert(key("callback"), output_callback.clone());
    widget.insert(key("params"), list(params));
    let widget = merge(&widget, &options);
    if is_callable(output_callback)
        && (registry
            .widgets
            .get(&id_key)
            .is_none_or(|v| matches!(v, Value::Null))
            || registry.widgets_init_done)
    {
        do_action(
            ctx,
            "wp_register_sidebar_widget",
            &[Value::Array(widget.clone())],
        );
        registry.widgets.insert(id_key, Value::Array(widget));
    }
}

/// wp-includes/widgets.php::wp_register_widget_control().
pub fn wp_register_widget_control<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
    id: &[u8],
    args: WidgetArgs<'_>,
    is_callable: &dyn Fn(&Value) -> bool,
) {
    let WidgetArgs {
        name,
        callback: control_callback,
        options,
        params,
    } = args;
    let id = id.to_ascii_lowercase();
    let id_key = Key::from_bytes(id.clone());
    let base_key = id_base_key(&id);
    if php_empty(control_callback) {
        registry.controls.remove(&id_key);
        registry.updates.remove(&base_key);
        return;
    }
    if deprecated(control_callback) && !is_callable(control_callback) {
        registry.widgets.remove(&id_key);
        return;
    }
    if registry
        .controls
        .get(&id_key)
        .is_some_and(|v| !matches!(v, Value::Null))
        && !registry.widgets_init_done
    {
        return;
    }
    let widget = control_widget(ctx, &id, name, control_callback, options, params);
    registry
        .controls
        .insert(id_key, Value::Array(widget.clone()));
    if registry
        .updates
        .get(&base_key)
        .is_some_and(|v| !matches!(v, Value::Null))
    {
        return;
    }
    let mut update = widget;
    // isset( $widget['params'][0]['number'] ) becomes -1.
    if let Some(Value::Array(p)) = update.get_bytes(b"params").cloned()
        && let Some(Value::Array(first)) = p.get(&Key::Int(0)).cloned()
        && first
            .get_bytes(b"number")
            .is_some_and(|v| !matches!(v, Value::Null))
    {
        let mut first = first;
        first.insert(key("number"), Value::Int(-1));
        let mut p = p;
        p.insert(Key::Int(0), Value::Array(first));
        update.insert(key("params"), Value::Array(p));
    }
    for name in ["width", "height", "name", "id"] {
        update.remove(&key(name));
    }
    registry.updates.insert(base_key, Value::Array(update));
}

fn control_widget<C: EscapeContext>(
    ctx: &mut C,
    id: &[u8],
    name: &Value,
    callback: &Value,
    options: &Value,
    params: &[Value],
) -> PhpArray {
    let mut defaults = PhpArray::new();
    defaults.insert(key("width"), Value::Int(250));
    defaults.insert(key("height"), Value::Int(200));
    let mut options = wp_parse_args(ctx, options, &Value::Array(defaults));
    for dimension in ["width", "height"] {
        let n = options
            .get_bytes(dimension.as_bytes())
            .map_or(0, Value::to_int);
        options.insert(key(dimension), Value::Int(n));
    }
    let mut widget = PhpArray::new();
    widget.insert(key("name"), name.clone());
    widget.insert(key("id"), Value::String(id.to_vec()));
    widget.insert(key("callback"), callback.clone());
    widget.insert(key("params"), list(params));
    merge(&widget, &options)
}

/// wp-includes/widgets.php::wp_unregister_widget_control( $id ).
pub fn wp_unregister_widget_control<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
    id: &[u8],
    is_callable: &dyn Fn(&Value) -> bool,
) {
    let empty = bytes("");
    wp_register_widget_control(
        ctx,
        registry,
        id,
        WidgetArgs {
            name: &empty,
            callback: &empty,
            options: &Value::Array(PhpArray::new()),
            params: &[],
        },
        is_callable,
    );
}

/// wp-includes/widgets.php::wp_unregister_sidebar_widget( $id ).
pub fn wp_unregister_sidebar_widget<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
    id: &[u8],
    is_callable: &dyn Fn(&Value) -> bool,
) {
    do_action(
        ctx,
        "wp_unregister_sidebar_widget",
        &[Value::String(id.to_vec())],
    );
    let empty = bytes("");
    wp_register_sidebar_widget(
        ctx,
        registry,
        id,
        WidgetArgs {
            name: &empty,
            callback: &empty,
            options: &Value::Array(PhpArray::new()),
            params: &[],
        },
        is_callable,
    );
    wp_unregister_widget_control(ctx, registry, id, is_callable);
}

/// wp-includes/widgets.php::_register_widget_update_callback().
pub fn register_widget_update_callback(
    registry: &mut WidgetRegistry,
    id_base: &[u8],
    update_callback: &Value,
    options: &PhpArray,
    params: &[Value],
) {
    let base_key = Key::from_bytes(id_base.to_vec());
    if registry
        .updates
        .get(&base_key)
        .is_some_and(|v| !matches!(v, Value::Null))
    {
        if php_empty(update_callback) {
            registry.updates.remove(&base_key);
        }
        return;
    }
    let mut widget = PhpArray::new();
    widget.insert(key("callback"), update_callback.clone());
    widget.insert(key("params"), list(params));
    registry
        .updates
        .insert(base_key, Value::Array(merge(&widget, options)));
}

/// wp-includes/widgets.php::_register_widget_form_callback().
pub fn register_widget_form_callback<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
    id: &[u8],
    name: &Value,
    form_callback: &Value,
    options: &Value,
    params: &[Value],
) {
    let id = id.to_ascii_lowercase();
    let id_key = Key::from_bytes(id.clone());
    if php_empty(form_callback) {
        registry.controls.remove(&id_key);
        return;
    }
    if registry
        .controls
        .get(&id_key)
        .is_some_and(|v| !matches!(v, Value::Null))
        && !registry.widgets_init_done
    {
        return;
    }
    let widget = control_widget(ctx, &id, name, form_callback, options, params);
    registry.controls.insert(id_key, Value::Array(widget));
}

/// wp-includes/widgets.php::wp_get_sidebars_widgets() for a front-end request.
pub fn wp_get_sidebars_widgets<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
) -> Value {
    if php_empty(&registry.sidebars_widgets_cache) {
        registry.sidebars_widgets_cache = match &registry.sidebars_widgets_option {
            Value::Bool(false) | Value::Null => Value::Array(PhpArray::new()),
            other => other.clone(),
        };
    }
    let mut sidebars = registry.sidebars_widgets_cache.clone();
    if let Value::Array(a) = &mut sidebars
        && a.get_bytes(b"array_version")
            .is_some_and(|v| !matches!(v, Value::Null))
    {
        a.remove(&key("array_version"));
    }
    apply_filters(ctx, "sidebars_widgets", sidebars, &[])
}

/// wp-includes/widgets.php::wp_set_sidebars_widgets( $sidebars_widgets ).
pub fn wp_set_sidebars_widgets(registry: &mut WidgetRegistry, sidebars_widgets: &Value) {
    registry.sidebars_widgets_cache = Value::Null;
    let mut value = sidebars_widgets.clone();
    if let Value::Array(a) = &mut value
        && a.get_bytes(b"array_version")
            .is_none_or(|v| matches!(v, Value::Null))
    {
        a.insert(key("array_version"), Value::Int(3));
    }
    registry.sidebars_widgets_option = value;
}

/// wp-includes/widgets.php::wp_assign_widget_to_sidebar( $widget_id, $sidebar_id ).
pub fn wp_assign_widget_to_sidebar<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
    widget_id: &Value,
    sidebar_id: &Value,
) {
    let Value::Array(mut sidebars) = wp_get_sidebars_widgets(ctx, registry) else {
        return;
    };
    let keys: Vec<Key> = sidebars.iter().map(|(k, _)| k.clone()).collect();
    for sidebar_key in keys {
        let Some(Value::Array(widgets)) = sidebars.get(&sidebar_key).cloned() else {
            continue;
        };
        let sidebar_value = match &sidebar_key {
            Key::Int(n) => Value::Int(*n),
            Key::String(s) => Value::String(s.clone()),
        };
        for (i, maybe) in widgets.iter() {
            if strict_same(widget_id, maybe) && !strict_same(sidebar_id, &sidebar_value) {
                let mut widgets = widgets.clone();
                widgets.remove(i);
                sidebars.insert(sidebar_key.clone(), Value::Array(widgets));
                break;
            }
        }
    }
    if !php_empty(sidebar_id) {
        let k = array_key(sidebar_id);
        let mut target = match sidebars.get(&k) {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        let next = target
            .iter()
            .filter_map(|(k, _)| if let Key::Int(n) = k { Some(*n) } else { None })
            .max()
            .map_or(0, |n| n + 1);
        target.insert(Key::Int(next), widget_id.clone());
        sidebars.insert(k, Value::Array(target));
    }
    wp_set_sidebars_widgets(registry, &Value::Array(sidebars));
}

fn strict_same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Null, Value::Null) => true,
        (Value::Float(x), Value::Float(y)) => x == y,
        _ => false,
    }
}

/// wp-includes/widgets.php::is_dynamic_sidebar().
pub fn is_dynamic_sidebar(registry: &WidgetRegistry) -> bool {
    let Value::Array(sidebars_widgets) = &registry.sidebars_widgets_option else {
        return false;
    };
    for (index, _) in registry.sidebars.iter() {
        let Some(entry) = sidebars_widgets.get(index) else {
            continue;
        };
        if php_empty(entry) {
            continue;
        }
        let widgets: Vec<Value> = match entry {
            Value::Array(a) => a.iter().map(|(_, v)| v.clone()).collect(),
            other => vec![other.clone()],
        };
        for widget in widgets {
            if registry.widgets.get(&array_key(&widget)).is_some() {
                return true;
            }
        }
    }
    false
}

/// wp-includes/widgets.php::is_active_sidebar( $index ).
pub fn is_active_sidebar<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
    index: &Value,
) -> Value {
    let index = match index {
        Value::Int(n) => Value::String(format!("sidebar-{n}").into_bytes()),
        other => Value::String(
            wprs_formatting::slug::sanitize_title::<C, C::Error>(
                ctx,
                &other.to_string_bytes(),
                b"",
            )
            .unwrap_or_default(),
        ),
    };
    let sidebars_widgets = wp_get_sidebars_widgets(ctx, registry);
    let active = matches!(&sidebars_widgets, Value::Array(a)
        if a.get(&array_key(&index)).is_some_and(|v| !php_empty(v)));
    apply_filters(ctx, "is_active_sidebar", Value::Bool(active), &[index])
}

/// wp-includes/widgets.php::is_active_widget(): the sidebar ID, or `None` for false.
pub fn is_active_widget<C: EscapeContext>(
    ctx: &mut C,
    registry: &mut WidgetRegistry,
    callback: &Value,
    widget_id: &Value,
    id_base: &Value,
    skip_inactive: bool,
) -> Option<Value> {
    let Value::Array(sidebars) = wp_get_sidebars_widgets(ctx, registry) else {
        return None;
    };
    for (sidebar, widgets) in sidebars.iter() {
        let sidebar_name = match sidebar {
            Key::Int(n) => n.to_string().into_bytes(),
            Key::String(s) => s.clone(),
        };
        if skip_inactive
            && (sidebar_name == b"wp_inactive_widgets"
                || sidebar_name.starts_with(b"orphaned_widgets"))
        {
            continue;
        }
        let Value::Array(widgets) = widgets else {
            continue;
        };
        for (_, widget) in widgets.iter() {
            let registered = registry.widgets.get(&array_key(widget));
            let reg = |name: &str| match registered {
                Some(Value::Array(w)) => w
                    .get_bytes(name.as_bytes())
                    .filter(|v| !matches!(v, Value::Null)),
                _ => None,
            };
            let by_callback =
                !php_empty(callback) && reg("callback").is_some_and(|c| strict_same(c, callback));
            let by_base = !php_empty(id_base)
                && strict_same(
                    &Value::String(get_widget_id_base(&widget.to_string_bytes())),
                    id_base,
                );
            if (by_callback || by_base)
                && (php_empty(widget_id) || reg("id").is_some_and(|i| strict_same(i, widget_id)))
            {
                return Some(match sidebar {
                    Key::Int(n) => Value::Int(*n),
                    Key::String(s) => Value::String(s.clone()),
                });
            }
        }
    }
    None
}

fn key_text(k: &Key) -> Vec<u8> {
    match k {
        Key::Int(n) => n.to_string().into_bytes(),
        Key::String(s) => s.clone(),
    }
}

fn key_value(k: &Key) -> Value {
    match k {
        Key::Int(n) => Value::Int(*n),
        Key::String(s) => Value::String(s.clone()),
    }
}

/// wp-includes/widgets.php::_wp_remove_unregistered_widgets(): `allowed` empty means the
/// registered widget IDs.
pub fn wp_remove_unregistered_widgets(
    registry: &WidgetRegistry,
    sidebars_widgets: &PhpArray,
    allowed: &[Value],
) -> PhpArray {
    let allowed: Vec<Vec<u8>> = if allowed.is_empty() {
        registry.widgets.iter().map(|(k, _)| key_text(k)).collect()
    } else {
        allowed.iter().map(Value::to_string_bytes).collect()
    };
    let mut out = PhpArray::new();
    for (sidebar, widgets) in sidebars_widgets.iter() {
        let kept = match widgets {
            Value::Array(list) => {
                let mut kept = PhpArray::new();
                for (k, w) in list.iter() {
                    if allowed.contains(&w.to_string_bytes()) {
                        kept.insert(k.clone(), w.clone());
                    }
                }
                Value::Array(kept)
            }
            other => other.clone(),
        };
        out.insert(sidebar.clone(), kept);
    }
    out
}

/// wp-includes/widgets.php::wp_get_sidebar( $id ): `None` is null.
pub fn wp_get_sidebar(registry: &WidgetRegistry, id: &Value) -> Option<Value> {
    for (_, sidebar) in registry.sidebars.iter() {
        if let Value::Array(s) = sidebar
            && s.get_bytes(b"id").is_some_and(|v| strict_same(v, id))
        {
            return Some(sidebar.clone());
        }
    }
    if matches!(id, Value::String(s) if s == b"wp_inactive_widgets") {
        let mut inactive = PhpArray::new();
        inactive.insert(key("id"), bytes("wp_inactive_widgets"));
        inactive.insert(key("name"), bytes("Inactive widgets"));
        return Some(Value::Array(inactive));
    }
    None
}

fn stripos_found(haystack: &[u8], needle: &[u8]) -> bool {
    let h = haystack.to_ascii_lowercase();
    let n = needle.to_ascii_lowercase();
    n.is_empty() || h.windows(n.len()).any(|w| w == &n[..])
}

fn as_list(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(a) => a.iter().map(|(_, v)| v.clone()).collect(),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    }
}

fn append_all(target: &mut PhpArray, items: &[Value]) {
    let start = target
        .iter()
        .filter_map(|(k, _)| if let Key::Int(n) = k { Some(*n) } else { None })
        .max()
        .map_or(0, |n| n + 1);
    for (offset, item) in items.iter().enumerate() {
        target.insert(Key::Int(start + offset as i64), item.clone());
    }
}

/// `array_merge( $a, (array) $b )` for widget ID lists.
fn merge_lists(a: &Value, b: &[Value]) -> Value {
    let mut out = PhpArray::new();
    append_all(&mut out, &as_list(a));
    append_all(&mut out, b);
    Value::Array(out)
}

/// wp-includes/widgets.php::wp_map_sidebars_widgets( $existing_sidebars_widgets ).
/// `theme_mod` is `get_theme_mod( 'sidebars_widgets' )` (`Null` when unset).
pub fn wp_map_sidebars_widgets(
    registry: &WidgetRegistry,
    existing_sidebars_widgets: &Value,
    theme_mod: &Value,
) -> Value {
    let mut new_sw = PhpArray::new();
    new_sw.insert(key("wp_inactive_widgets"), Value::Array(PhpArray::new()));
    let Value::Array(existing_in) = existing_sidebars_widgets else {
        return Value::Array(new_sw);
    };
    if existing_in.iter().next().is_none() {
        return Value::Array(new_sw);
    }
    let mut existing = existing_in.clone();
    for (sidebar, widgets) in existing_in.iter() {
        let name = key_text(sidebar);
        if name == b"wp_inactive_widgets" || name.starts_with(b"orphaned_widgets") {
            let merged = merge_lists(
                new_sw
                    .get_bytes(b"wp_inactive_widgets")
                    .unwrap_or(&Value::Null),
                &as_list(widgets),
            );
            new_sw.insert(key("wp_inactive_widgets"), merged);
            existing.remove(sidebar);
        }
    }
    if existing.iter().count() == 1 && registry.sidebars.iter().count() == 1 {
        let first = registry
            .sidebars
            .iter()
            .next()
            .map(|(k, _)| k.clone())
            .expect("one");
        let (last_key, last) = existing
            .iter()
            .last()
            .map(|(k, v)| (k.clone(), v.clone()))
            .expect("one");
        existing.remove(&last_key);
        new_sw.insert(first, last);
        return Value::Array(new_sw);
    }
    let existing_keys: Vec<Key> = existing.iter().map(|(k, _)| k.clone()).collect();
    for (sidebar, _) in registry.sidebars.iter() {
        if existing_keys.contains(sidebar) {
            let value = existing.get(sidebar).cloned().unwrap_or(Value::Null);
            new_sw.insert(sidebar.clone(), value);
            existing.remove(sidebar);
        } else if new_sw.get(sidebar).is_none() {
            new_sw.insert(sidebar.clone(), Value::Array(PhpArray::new()));
        }
    }
    if existing.iter().next().is_some() {
        let groups: [&[&str]; 4] = [
            &["sidebar", "primary", "main", "right"],
            &["second", "left"],
            &["sidebar-2", "footer", "bottom"],
            &["header", "top"],
        ];
        for group in groups {
            // `$slug` is shared by the outer and the innermost loop.
            let mut slug: &str;
            for outer in group {
                slug = outer;
                'new_sidebars: for (new_sidebar, _) in registry.sidebars.iter() {
                    let new_name = key_text(new_sidebar);
                    if !stripos_found(&new_name, slug.as_bytes())
                        && !stripos_found(slug.as_bytes(), &new_name)
                    {
                        continue;
                    }
                    let snapshot: Vec<(Key, Value)> = existing
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    for (sidebar, _) in snapshot {
                        let sidebar_name = key_text(&sidebar);
                        for inner in group {
                            slug = inner;
                            if !stripos_found(&sidebar_name, slug.as_bytes())
                                && !stripos_found(slug.as_bytes(), &sidebar_name)
                            {
                                continue;
                            }
                            if existing.get(&sidebar).is_some_and(|v| !php_empty(v)) {
                                let current =
                                    existing.get(&sidebar).cloned().unwrap_or(Value::Null);
                                let merged = merge_lists(
                                    new_sw.get(new_sidebar).unwrap_or(&Value::Null),
                                    &as_list(&current),
                                );
                                new_sw.insert(new_sidebar.clone(), merged);
                                existing.remove(&sidebar);
                                continue 'new_sidebars;
                            }
                        }
                    }
                }
            }
        }
    }
    for (_, widgets) in existing.iter() {
        if matches!(widgets, Value::Array(_)) && !php_empty(widgets) {
            let merged = merge_lists(
                new_sw
                    .get_bytes(b"wp_inactive_widgets")
                    .unwrap_or(&Value::Null),
                &as_list(widgets),
            );
            new_sw.insert(key("wp_inactive_widgets"), merged);
        }
    }
    let old_data = match theme_mod {
        Value::Array(m) => m
            .get_bytes(b"data")
            .filter(|v| !matches!(v, Value::Null))
            .cloned(),
        _ => None,
    };
    if let Some(Value::Array(old_all)) = old_data {
        let mut old = PhpArray::new();
        for (k, v) in old_all.iter() {
            if !php_empty(v) {
                old.insert(k.clone(), v.clone());
            }
        }
        for (new_sidebar, new_widgets) in new_sw.clone().iter() {
            if old.get(new_sidebar).is_some() && !php_empty(new_widgets) {
                old.remove(new_sidebar);
            }
        }
        for (sidebar, _) in old.clone().iter() {
            if key_text(sidebar).starts_with(b"orphaned_widgets") {
                old.remove(sidebar);
            }
        }
        let mut old = wp_remove_unregistered_widgets(registry, &old, &[]);
        for (k, v) in new_sw.clone().iter() {
            if !matches!(v, Value::Array(_)) {
                new_sw.insert(k.clone(), Value::Array(PhpArray::new()));
            }
        }
        if old.iter().next().is_some() {
            for (old_sidebar, old_widgets) in old.clone().iter() {
                for (new_sidebar, new_widgets) in new_sw.clone().iter() {
                    let Value::Array(old_list) = old_widgets else {
                        continue;
                    };
                    for (list_key, widget_id) in old_list.iter() {
                        let active = match new_widgets {
                            Value::Array(nw) => nw
                                .iter()
                                .find(|(_, w)| strict_same(w, widget_id))
                                .map(|(k, _)| k.clone()),
                            _ => None,
                        };
                        if let Some(active_key) = active {
                            if matches!(new_sidebar, Key::String(s) if s == b"wp_inactive_widgets")
                            {
                                if let Some(Value::Array(inactive)) =
                                    new_sw.get_bytes(b"wp_inactive_widgets").cloned()
                                {
                                    let mut inactive = inactive;
                                    inactive.remove(&active_key);
                                    new_sw
                                        .insert(key("wp_inactive_widgets"), Value::Array(inactive));
                                }
                            } else if let Some(Value::Array(mut list)) =
                                old.get(old_sidebar).cloned()
                            {
                                list.remove(list_key);
                                old.insert(old_sidebar.clone(), Value::Array(list));
                            }
                        }
                    }
                }
            }
        }
        // array_merge: string keys overwrite, integer keys renumber.
        let mut merged = PhpArray::new();
        let mut next = 0i64;
        for part in [&new_sw, &old] {
            for (k, v) in part.iter() {
                match k {
                    Key::Int(_) => {
                        merged.insert(Key::Int(next), v.clone());
                        next += 1;
                    }
                    Key::String(_) => merged.insert(k.clone(), v.clone()),
                }
            }
        }
        new_sw = merged;
    }
    let _ = key_value;
    Value::Array(new_sw)
}

/// wp-includes/widgets.php::wp_use_widgets_block_editor(): the `use_widgets_block_editor`
/// filter over `get_theme_support( 'widgets-block-editor' )`.
pub fn wp_use_widgets_block_editor<C: EscapeContext>(ctx: &mut C, theme_support: Value) -> Value {
    apply_filters(ctx, "use_widgets_block_editor", theme_support, &[])
}

/// wp-includes/widgets.php::wp_convert_widget_settings() for a front-end request: the
/// in-memory `$_wp_sidebars_widgets` is updated, nothing is saved.
pub fn wp_convert_widget_settings(
    registry: &mut WidgetRegistry,
    base_name: &[u8],
    settings: &Value,
) -> Value {
    let mut single = false;
    match settings {
        s if php_empty(s) => single = true,
        Value::Array(a) => {
            for (k, _) in a.iter() {
                let name = key_text(k);
                if name == b"number" {
                    continue;
                }
                let numeric =
                    matches!(k, Key::Int(_)) || Value::String(name).numeric_value().is_some();
                if !numeric {
                    single = true;
                    break;
                }
            }
        }
        _ => {}
    }
    let mut settings = settings.clone();
    if single {
        let mut wrapped = PhpArray::new();
        wrapped.insert(Key::Int(2), settings);
        settings = Value::Array(wrapped);
        if php_empty(&registry.sidebars_widgets_cache) {
            registry.sidebars_widgets_cache = match &registry.sidebars_widgets_option {
                Value::Bool(false) | Value::Null => Value::Array(PhpArray::new()),
                other => other.clone(),
            };
        }
        if let Value::Array(sidebars) = &mut registry.sidebars_widgets_cache {
            let indexes: Vec<Key> = sidebars.iter().map(|(k, _)| k.clone()).collect();
            'sidebars: for index in indexes {
                let Some(Value::Array(sidebar)) = sidebars.get(&index).cloned() else {
                    continue;
                };
                for (i, name) in sidebar.iter() {
                    if matches!(name, Value::String(n) if n == base_name) {
                        let mut updated = sidebar.clone();
                        updated.insert(i.clone(), Value::String([base_name, b"-2"].concat()));
                        sidebars.insert(index.clone(), Value::Array(updated));
                        break 'sidebars;
                    }
                }
            }
        }
    }
    if let Value::Array(a) = &mut settings {
        a.insert(key("_multiwidget"), Value::Int(1));
    }
    settings
}

fn esc_attr_bytes<C: EscapeContext>(ctx: &mut C, text: &[u8]) -> Vec<u8> {
    wprs_formatting::escaping::esc_attr(ctx, text)
        .map(|v| v.to_string_bytes())
        .unwrap_or_default()
}

fn int_arg(args: &PhpArray, name: &str) -> Option<i64> {
    args.get_bytes(name.as_bytes())
        .filter(|v| !matches!(v, Value::Null))
        .map(Value::to_int)
}

/// wp-includes/widgets.php::wp_widget_rss_process( $widget_rss, false ): the feed is not fetched.
pub fn wp_widget_rss_process<C: wprs_formatting::url::UrlContext>(
    ctx: &mut C,
    widget_rss: &PhpArray,
) -> PhpArray {
    let mut items = widget_rss.get_bytes(b"items").map_or(0, Value::to_int);
    if !(1..=20).contains(&items) {
        items = 10;
    }
    let raw_url = widget_rss
        .get_bytes(b"url")
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let url = wprs_formatting::url::sanitize_url(
        ctx,
        Value::String(wprs_php::tags::strip_tags(&raw_url)),
        Value::Null,
    )
    .map(|v| v.to_string_bytes())
    .unwrap_or_default();
    let raw_title = widget_rss
        .get_bytes(b"title")
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let title = wprs_php::functions::trim_default(&wprs_php::tags::strip_tags(&raw_title)).to_vec();
    let mut out = PhpArray::new();
    out.insert(key("title"), Value::String(title));
    out.insert(key("url"), Value::String(url));
    out.insert(key("link"), bytes(""));
    out.insert(key("items"), Value::Int(items));
    out.insert(key("error"), Value::Bool(false));
    for name in ["show_summary", "show_author", "show_date"] {
        out.insert(
            key(name),
            Value::Int(int_arg(widget_rss, name).unwrap_or(0)),
        );
    }
    out
}

/// wp-includes/widgets.php::wp_widget_rss_form( $args, $inputs ): the printed form.
pub fn wp_widget_rss_form<C: wprs_formatting::url::UrlContext + EscapeContext>(
    ctx: &mut C,
    args: &PhpArray,
    inputs: &Value,
) -> Vec<u8> {
    let names = [
        "url",
        "title",
        "items",
        "show_summary",
        "show_author",
        "show_date",
    ];
    let mut defaults = PhpArray::new();
    for n in names {
        defaults.insert(key(n), Value::Bool(true));
    }
    let inputs = wp_parse_args(ctx, inputs, &Value::Array(defaults));
    let input = |n: &str| {
        inputs
            .get_bytes(n.as_bytes())
            .cloned()
            .unwrap_or(Value::Null)
    };
    let truthy = |v: &Value| match v {
        Value::String(s) => !(s.is_empty() || s == b"0"),
        other => other.to_bool(),
    };
    let text_arg = |n: &str| {
        args.get_bytes(n.as_bytes())
            .filter(|v| !matches!(v, Value::Null))
            .map(Value::to_string_bytes)
    };
    let title = text_arg("title").unwrap_or_default();
    let url = text_arg("url").unwrap_or_default();
    let mut items = int_arg(args, "items").unwrap_or(0);
    if !(1..=20).contains(&items) {
        items = 10;
    }
    let flag = |n: &str| int_arg(args, n).unwrap_or_else(|| input(n).to_int());
    let (summary, author, date) = (flag("show_summary"), flag("show_author"), flag("show_date"));
    let mut out: Vec<u8> = Vec::new();
    let mut put = |s: &[u8]| out.extend_from_slice(s);
    if args.get_bytes(b"error").is_some_and(truthy) {
        let error = args
            .get_bytes(b"error")
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let escaped = esc_html(ctx, &error)
            .map(|v| v.to_string_bytes())
            .unwrap_or_default();
        put(b"<p class=\"widget-error\"><strong>RSS Error:</strong> ");
        put(&escaped);
        put(b"</p>");
    }
    let number = esc_attr_bytes(
        ctx,
        &args
            .get_bytes(b"number")
            .map(Value::to_string_bytes)
            .unwrap_or_default(),
    );
    let n = |put: &mut dyn FnMut(&[u8])| put(&number);
    if truthy(&input("url")) {
        put(b"\t<p><label for=\"rss-url-");
        n(&mut put);
        put(b"\">Enter the RSS feed URL here:</label>\n\t<input class=\"widefat\" id=\"rss-url-");
        n(&mut put);
        put(b"\" name=\"widget-rss[");
        n(&mut put);
        put(b"][url]\" type=\"text\" value=\"");
        let escaped = wprs_formatting::url::esc_url(
            ctx,
            Value::String(url.clone()),
            Value::Null,
            Value::String(b"display".to_vec()),
        )
        .map(|v| v.to_string_bytes())
        .unwrap_or_default();
        put(&escaped);
        put(b"\" /></p>\n");
    }
    if truthy(&input("title")) {
        put(b"\t<p><label for=\"rss-title-");
        n(&mut put);
        put(b"\">Give the feed a title (optional):</label>\n\t<input class=\"widefat\" id=\"rss-title-");
        n(&mut put);
        put(b"\" name=\"widget-rss[");
        n(&mut put);
        put(b"][title]\" type=\"text\" value=\"");
        let escaped = esc_attr_bytes(ctx, &title);
        put(&escaped);
        put(b"\" /></p>\n");
    }
    if truthy(&input("items")) {
        put(b"\t<p><label for=\"rss-items-");
        n(&mut put);
        put(b"\">How many items would you like to display?</label>\n\t<select id=\"rss-items-");
        n(&mut put);
        put(b"\" name=\"widget-rss[");
        n(&mut put);
        put(b"][items]\">\n\t");
        for i in 1..=20 {
            put(format!("<option value='{i}' ").as_bytes());
            if i == items {
                put(b" selected='selected'");
            }
            put(format!(">{i}</option>").as_bytes());
        }
        put(b"\t</select></p>\n");
    }
    let any_display = truthy(&input("show_summary"))
        || truthy(&input("show_author"))
        || truthy(&input("show_date"));
    if any_display {
        put(b"\t<p>\n\t");
        for (name, value, label) in [
            ("show_summary", summary, "Display item content?"),
            ("show_author", author, "Display item author if available?"),
            ("show_date", date, "Display item date?"),
        ] {
            if truthy(&input(name)) {
                let dashed = name.replace('_', "-");
                put(format!("\t\t<input id=\"rss-{dashed}-").as_bytes());
                n(&mut put);
                put(b"\" name=\"widget-rss[");
                n(&mut put);
                put(format!("][{name}]\" type=\"checkbox\" value=\"1\" ").as_bytes());
                if value == 1 {
                    put(b" checked='checked'");
                }
                put(format!(" />\n\t\t<label for=\"rss-{dashed}-").as_bytes());
                n(&mut put);
                put(format!("\">{label}</label><br />\n\t").as_bytes());
            }
        }
        put(b"\t</p>\n\t");
    }
    for name in names {
        if matches!(input(name), Value::String(ref s) if s == b"hidden") {
            let id = esc_attr_bytes(ctx, name.replace('_', "-").as_bytes());
            put(b"<input type=\"hidden\" id=\"rss-");
            put(&id);
            put(b"-");
            n(&mut put);
            put(b"\" name=\"widget-rss[");
            n(&mut put);
            put(b"][");
            let attr = esc_attr_bytes(ctx, name.as_bytes());
            put(&attr);
            put(b"]\" value=\"");
            let value = match name {
                "title" => title.clone(),
                "url" => url.clone(),
                "items" => items.to_string().into_bytes(),
                "show_summary" => summary.to_string().into_bytes(),
                "show_author" => author.to_string().into_bytes(),
                _ => date.to_string().into_bytes(),
            };
            let value = esc_attr_bytes(ctx, &value);
            put(&value);
            put(b"\" />\n\t\t");
        }
    }
    out
}

/// wp-includes/widgets.php::wp_sidebar_description( $id ): `None` is null.
pub fn wp_sidebar_description<C: wprs_formatting::kses::KsesContext>(
    ctx: &mut C,
    registry: &WidgetRegistry,
    id: &Value,
) -> Option<Value> {
    if matches!(id, Value::Array(_) | Value::Null | Value::Object { .. }) {
        return None;
    }
    let Some(Value::Array(sidebar)) = registry.sidebars.get(&array_key(id)) else {
        return None;
    };
    let description = sidebar
        .get_bytes(b"description")
        .filter(|v| !matches!(v, Value::Null))?;
    wprs_formatting::kses::kses(
        ctx,
        &description.to_string_bytes(),
        &bytes("sidebar_description"),
        None,
    )
    .ok()
    .map(Value::String)
}

/// wp-includes/widgets.php::wp_check_widget_editor_deps(): `scripts` and
/// `styles` answer `$wp_scripts->query( $handle, 'enqueued' )` and the same on
/// `$wp_styles`. Messages are the English source strings.
pub fn wp_check_widget_editor_deps<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    scripts: &dyn Fn(&str) -> bool,
    styles: &dyn Fn(&str) -> bool,
    wp_debug: bool,
) {
    if !(scripts("wp-edit-widgets") || scripts("wp-customize-widgets")) {
        return;
    }
    if scripts("wp-editor") {
        wprs_hooks::doing_it_wrong(
            ctx,
            b"wp_enqueue_script()",
            b"\"wp-editor\" script should not be enqueued together with the new widgets editor (wp-edit-widgets or wp-customize-widgets).",
            b"5.8.0",
            wp_debug,
        );
    }
    if styles("wp-edit-post") {
        wprs_hooks::doing_it_wrong(
            ctx,
            b"wp_enqueue_style()",
            b"\"wp-edit-post\" style should not be enqueued together with the new widgets editor (wp-edit-widgets or wp-customize-widgets).",
            b"5.8.0",
            wp_debug,
        );
    }
}
