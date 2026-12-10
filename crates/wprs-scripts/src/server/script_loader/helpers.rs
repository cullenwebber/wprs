//! script-loader.php and general-template.php functions that act on the
//! global WP_Scripts / WP_Styles objects (7.2), over
//! `wprs_scripts::deps::WpDeps`: wp_localize_jquery_ui_datepicker(),
//! wp_just_in_time_script_localization(), wp_enqueue_classic_theme_styles(),
//! wp_enqueue_editor_format_library_assets(),
//! wp_enqueue_editor_block_directory_assets(),
//! wp_should_load_block_editor_scripts_and_styles(), add_thickbox() and
//! wp_admin_css(). The locale is en_US.
use crate::Ctx;
use wprs_php::{Key, PhpArray, Value};
use wprs_scripts::deps::{Group, WpDeps};

type Result<T> = std::result::Result<T, String>;

fn err(e: impl std::fmt::Debug) -> String {
    format!("{e:?}")
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn list(items: &[&str]) -> Value {
    let mut a = PhpArray::new();
    for (i, s) in items.iter().enumerate() {
        a.insert(Key::Int(i as i64), text(s));
    }
    Value::Array(a)
}

fn assoc(items: Vec<(&str, Value)>) -> Value {
    let mut a = PhpArray::new();
    for (k, v) in items {
        a.insert(Key::from_bytes(k.as_bytes().to_vec()), v);
    }
    Value::Array(a)
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const MONTHS_ABBREV: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const WEEKDAYS_ABBREV: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const WEEKDAYS_INITIAL: [&str; 7] = ["S", "M", "T", "W", "T", "F", "S"];

/// wp_localize_jquery_ui_datepicker()
pub(crate) fn wp_localize_jquery_ui_datepicker(ctx: &mut Ctx, scripts: &mut WpDeps) -> Result<()> {
    if !scripts.query("jquery-ui-datepicker", "enqueued") {
        return Ok(());
    }
    let format = wprs_options::get(ctx, "date_format", None)
        .map_err(err)?
        .to_string_bytes();
    // str_replace() with arrays replaces each search in turn over the
    // whole string.
    let pairs: [(&[u8], &[u8]); 10] = [
        (b"d", b"dd"),
        (b"j", b"d"),
        (b"l", b"DD"),
        (b"z", b"o"),
        (b"F", b"MM"),
        (b"M", b"M"),
        (b"n", b"m"),
        (b"m", b"mm"),
        (b"Y", b"yy"),
        (b"y", b"y"),
    ];
    let mut format = format;
    for (from, to) in pairs {
        format = replace(&format, from, to);
    }
    let start = wprs_options::get(ctx, "start_of_week", None).map_err(err)?;
    let first_day = Value::Int(start.to_int().abs());
    let defaults = assoc(vec![
        ("closeText", text("Close")),
        ("currentText", text("Today")),
        ("monthNames", list(&MONTHS)),
        ("monthNamesShort", list(&MONTHS_ABBREV)),
        ("nextText", text("Next")),
        ("prevText", text("Previous")),
        ("dayNames", list(&WEEKDAYS)),
        ("dayNamesShort", list(&WEEKDAYS_ABBREV)),
        ("dayNamesMin", list(&WEEKDAYS_INITIAL)),
        ("dateFormat", Value::String(format)),
        ("firstDay", first_day),
        ("isRTL", Value::Bool(false)),
    ]);
    // JSON_HEX_TAG | JSON_UNESCAPED_SLASHES
    let encoded =
        wprs_php::functions_php::wp_json_encode(&defaults, 1 | 64, 512).unwrap_or_default();
    let script = [
        b"jQuery(function(jQuery){jQuery.datepicker.setDefaults(".as_slice(),
        &encoded,
        b");});",
    ]
    .concat();
    scripts.add_inline_script("jquery-ui-datepicker", Value::String(script), "after");
    Ok(())
}

fn replace(haystack: &[u8], needle: &[u8], with: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < haystack.len() {
        if haystack[at..].starts_with(needle) {
            out.extend_from_slice(with);
            at += needle.len();
        } else {
            out.push(haystack[at]);
            at += 1;
        }
    }
    out
}

/// wp_just_in_time_script_localization()
pub(crate) fn wp_just_in_time_script_localization(ctx: &mut Ctx, scripts: &mut WpDeps) {
    let tags = wprs_formatting::texturize::TexturizeContext::shortcode_tags(ctx);
    let shortcodes = {
        let mut a = PhpArray::new();
        for (i, t) in tags.into_iter().enumerate() {
            a.insert(Key::Int(i as i64), Value::String(t));
        }
        Value::Array(a)
    };
    // AUTOSAVE_INTERVAL (default 60); the site is blog 1.
    let autosave_interval = ctx.autosave_interval();
    scripts.localize(
        "autosave",
        "autosaveL10n",
        assoc(vec![
            ("autosaveInterval", autosave_interval),
            ("blog_id", Value::Int(1)),
        ]),
    );
    scripts.localize(
        "mce-view",
        "mceViewL10n",
        assoc(vec![("shortcodes", shortcodes.clone())]),
    );
    // wp_get_word_count_type() of the untranslated locale.
    scripts.localize(
        "word-count",
        "wordCountL10n",
        assoc(vec![("type", text("words")), ("shortcodes", shortcodes)]),
    );
}

/// wp_enqueue_classic_theme_styles()
pub(crate) fn wp_enqueue_classic_theme_styles(ctx: &mut Ctx, styles: &mut WpDeps) -> Result<()> {
    // wp_theme_has_theme_json(): the bundled themes ship theme.json; a
    // loaded classic theme does not.
    let has_theme_json = wprs_theme::classic::loaded(ctx).is_none();
    if !has_theme_json {
        styles.enqueue(&["classic-theme-styles".to_string()]);
    }
    Ok(())
}

/// wp_enqueue_editor_format_library_assets()
pub(crate) fn wp_enqueue_editor_format_library_assets(scripts: &mut WpDeps, styles: &mut WpDeps) {
    scripts.enqueue(&["wp-format-library".to_string()]);
    styles.enqueue(&["wp-format-library".to_string()]);
}

/// wp_enqueue_editor_block_directory_assets()
pub(crate) fn wp_enqueue_editor_block_directory_assets(scripts: &mut WpDeps, styles: &mut WpDeps) {
    scripts.enqueue(&["wp-block-directory".to_string()]);
    styles.enqueue(&["wp-block-directory".to_string()]);
}

/// wp_should_load_block_editor_scripts_and_styles(): `screen` is the
/// current WP_Screen's is_block_editor(), None without a screen.
pub(crate) fn wp_should_load_block_editor_scripts_and_styles(
    ctx: &mut Ctx,
    screen: Option<bool>,
) -> Value {
    wprs_hooks::apply_filters(
        ctx,
        "should_load_block_editor_scripts_and_styles",
        Value::Bool(screen.unwrap_or(false)),
        &[],
    )
}

/// add_thickbox(): `network_admin` is is_network_admin().
pub(crate) fn add_thickbox(
    ctx: &mut Ctx,
    scripts: &mut WpDeps,
    styles: &mut WpDeps,
    network_admin: bool,
) {
    scripts.enqueue(&["thickbox".to_string()]);
    styles.enqueue(&["thickbox".to_string()]);
    if network_admin {
        let noop: crate::vars::FilterFn =
            std::sync::Arc::new(|_, args| args.first().cloned().unwrap_or(Value::Null));
        wprs_hooks::HookContext::hooks(ctx).add(
            "admin_head",
            "_thickbox_path_admin_subfolder",
            10,
            wprs_hooks::Callback {
                accepted_args: 1,
                function: noop,
            },
        );
    }
}

/// wp_admin_css( $file, $force_echo ): the echoed output. `printed` is
/// did_action( 'wp_print_styles' ).
pub(crate) fn wp_admin_css(
    ctx: &mut Ctx,
    styles: &mut WpDeps,
    file: &str,
    force_echo: bool,
    printed: bool,
) -> Result<Vec<u8>> {
    let handle = file.strip_prefix("css/").unwrap_or(file);
    if styles.query(handle, "registered") {
        if force_echo || printed {
            // wp_print_styles( $handle )
            let before = styles.out.len();
            styles
                .do_items(ctx, Some(vec![handle.to_string()]), Group::False)
                .map_err(err)?;
            return Ok(styles.out.split_off(before));
        }
        styles.enqueue(&[handle.to_string()]);
        return Ok(Vec::new());
    }
    let uri = crate::general_template::wp_admin_css_uri(ctx, file)?;
    let uri = wprs_feeds::content::esc_url(ctx, &uri).map_err(err)?;
    let link = [b"<link rel='stylesheet' href='".as_slice(), &uri, b"' />\n"].concat();
    let out = wprs_hooks::apply_filters(ctx, "wp_admin_css", Value::String(link), &[text(file)]);
    // is_rtl() is false for en_US.
    Ok(out.to_string_bytes())
}

/// wp_enqueue_code_editor( $args ): the settings, or `false`.
pub(crate) fn wp_enqueue_code_editor(
    ctx: &mut Ctx,
    scripts: &mut WpDeps,
    styles: &mut WpDeps,
    args: &PhpArray,
) -> Result<Value> {
    let user = ctx.current_user;
    if user != 0 {
        // wp_get_current_user()->syntax_highlighting: the user meta.
        let value =
            crate::admin::page::user_option(ctx, user, "syntax_highlighting").map_err(err)?;
        if value == text("false") {
            return Ok(Value::Bool(false));
        }
    }
    let settings = crate::code_editor::wp_get_code_editor_settings(ctx, args)?;
    let codemirror = match &settings {
        Value::Array(a) => a
            .get(&Key::from_bytes(b"codemirror".to_vec()))
            .cloned()
            .unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let empty = |v: &Value| match v {
        Value::Array(a) => a.is_empty(),
        other => !other.to_bool(),
    };
    if empty(&settings) || empty(&codemirror) {
        return Ok(Value::Bool(false));
    }
    scripts.enqueue(&["code-editor".to_string()]);
    styles.enqueue(&["code-editor".to_string()]);
    if let Value::Array(cm) = &codemirror
        && let Some(mode) = cm.get(&Key::from_bytes(b"mode".to_vec()))
    {
        let name = match mode {
            Value::String(s) => Some(s.clone()),
            Value::Array(m) => match m.get(&Key::from_bytes(b"name".to_vec())) {
                Some(Value::String(s)) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        };
        let lint = cm
            .get(&Key::from_bytes(b"lint".to_vec()))
            .is_some_and(|v| !empty(v));
        if lint && let Some(name) = name {
            let enqueue = |scripts: &mut WpDeps, h: &str| scripts.enqueue(&[h.to_string()]);
            match name.as_slice() {
                b"css" | b"text/css" | b"text/x-scss" | b"text/x-less" => {
                    enqueue(scripts, "csslint")
                }
                b"htmlmixed"
                | b"text/html"
                | b"php"
                | b"application/x-httpd-php"
                | b"text/x-php" => {
                    enqueue(scripts, "htmlhint");
                    enqueue(scripts, "csslint");
                    let can =
                        wprs_auth::capabilities::current_user_can(ctx, b"unfiltered_html", &[])
                            .map_err(err)?;
                    if !can {
                        enqueue(scripts, "htmlhint-kses");
                    }
                }
                b"javascript"
                | b"application/ecmascript"
                | b"application/json"
                | b"application/javascript"
                | b"application/ld+json"
                | b"text/typescript"
                | b"application/typescript" => enqueue(scripts, "jsonlint"),
                _ => {}
            }
        }
    }
    // JSON_HEX_TAG | JSON_UNESCAPED_SLASHES
    let encoded =
        wprs_php::functions_php::wp_json_encode(&settings, 1 | 64, 512).unwrap_or_default();
    let script = [
        b"jQuery.extend( wp.codeEditor.defaultSettings, ".as_slice(),
        &encoded,
        b" );",
    ]
    .concat();
    scripts.add_inline_script("code-editor", Value::String(script), "after");
    wprs_hooks::do_action(
        ctx,
        "wp_enqueue_code_editor",
        std::slice::from_ref(&settings),
    );
    Ok(settings)
}
