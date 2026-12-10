//! Ports of the TinyMCE script registration and printing helpers:
//! - `wp-includes/script-loader.php`: `wp_register_tinymce_scripts`, `wp_tinymce_inline_scripts`,
//!   `wp_register_development_scripts`
//! - `wp-includes/class-wp-editor.php`: `wp_fullscreen_html`, `wp_link_dialog`,
//!   `print_tinymce_scripts`, `print_default_editor_scripts`

use crate::editor::{EditorState, default_settings, get_baseurl, parse_init, wp_mce_translation};
use crate::editor_dialog::LINK_DIALOG_HTML;
use wprs_hooks::{HookContext, apply_filters};
use wprs_php::functions_php::wp_json_encode;
use wprs_php::{Key, PhpArray, Value};
use wprs_scripts::deps::WpDeps;

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn s(v: &str) -> Value {
    Value::String(v.as_bytes().to_vec())
}

fn list(items: &[&str]) -> Value {
    let mut a = PhpArray::new();
    for (i, v) in items.iter().enumerate() {
        a.insert(Key::Int(i as i64), s(v));
    }
    Value::Array(a)
}

/// The globals and constants `wp_register_tinymce_scripts()` reads.
pub struct TinymceEnv<'a> {
    pub tinymce_version: &'a str,
    /// `wp_scripts_get_suffix()` and `wp_scripts_get_suffix( 'dev' )`.
    pub suffix: &'a str,
    pub dev_suffix: &'a str,
    /// `$compress_scripts` and `$concatenate_scripts` after `script_concat_settings()`.
    pub compress_scripts: bool,
    pub concatenate_scripts: bool,
}

/// `wp_register_tinymce_scripts( $scripts, $deprecated = false )`
///
/// Since WordPress 7.2.0, the `wp-tinymce.js` bundle is no longer registered
/// regardless of `$compress_scripts`, `$concatenate_scripts`, or the deprecated
/// `$force_uncompressed` parameter. TinyMCE core (`wp-tinymce-root`) and the
/// compat3x plugin (`wp-tinymce`) are always registered as separate files.
pub fn wp_register_tinymce_scripts(
    deps: &mut WpDeps,
    _deprecated: bool,
    env: &TinymceEnv,
    includes_url: impl Fn(&str) -> String,
) {
    let version = s(env.tinymce_version);
    let none = || Value::Array(PhpArray::new());
    deps.add(
        "wp-tinymce-root",
        s(&format!(
            "{}tinymce{}.js",
            includes_url("js/tinymce/"),
            env.dev_suffix
        )),
        none(),
        version.clone(),
        Value::Null,
    );
    deps.add(
        "wp-tinymce",
        s(&format!(
            "{}plugins/compat3x/plugin{}.js",
            includes_url("js/tinymce/"),
            env.dev_suffix
        )),
        list(&["wp-tinymce-root"]),
        version.clone(),
        Value::Null,
    );
    deps.add(
        "wp-tinymce-lists",
        s(&includes_url(&format!(
            "js/tinymce/plugins/lists/plugin{}.js",
            env.suffix
        ))),
        list(&["wp-tinymce"]),
        version,
        Value::Null,
    );
}

/// `wp_register_development_scripts( $scripts )`
pub fn wp_register_development_scripts(
    deps: &mut WpDeps,
    script_debug: bool,
    run_core_tests: bool,
) {
    if !script_debug || !deps.is_registered("react") || run_core_tests {
        return;
    }
    deps.add(
        "wp-react-refresh-runtime",
        s("/wp-includes/js/dist/development/react-refresh-runtime.js"),
        Value::Array(PhpArray::new()),
        s("0.14.0"),
        Value::Null,
    );
    deps.add(
        "wp-react-refresh-entry",
        s("/wp-includes/js/dist/development/react-refresh-entry.js"),
        list(&["wp-react-refresh-runtime"]),
        s("0.14.0"),
        Value::Null,
    );
    if let Some(react) = deps.registered.iter_mut().find(|d| d.handle == "react") {
        react.deps.push("wp-react-refresh-entry".into());
    }
}

fn implode(v: &Value, sep: &[u8]) -> Vec<u8> {
    match v {
        Value::Array(a) => a
            .iter()
            .map(|(_, v)| v.to_string_bytes())
            .collect::<Vec<_>>()
            .join(sep),
        other => other.to_string_bytes(),
    }
}

/// `wp_tinymce_inline_scripts()`
pub fn wp_tinymce_inline_scripts<C: HookContext>(
    ctx: &mut C,
    deps: &mut WpDeps,
    script_debug: bool,
    includes_url: impl Fn(&str) -> String,
) {
    let mut base = PhpArray::new();
    base.insert(key("tinymce"), Value::Bool(true));
    let editor_settings = apply_filters(
        ctx,
        "wp_editor_settings",
        Value::Array(base),
        &[s("classic-block")],
    );
    let plugins = list(&[
        "charmap",
        "colorpicker",
        "hr",
        "lists",
        "media",
        "paste",
        "tabfocus",
        "textcolor",
        "fullscreen",
        "wordpress",
        "wpautoresize",
        "wpeditimage",
        "wpemoji",
        "wpgallery",
        "wplink",
        "wpdialogs",
        "wptextpattern",
        "wpview",
    ]);
    let plugins = apply_filters(ctx, "tiny_mce_plugins", plugins, &[s("classic-block")]);
    // array_unique() keeps the first of equal string values.
    let plugins_joined = match &plugins {
        Value::Array(a) => {
            let mut seen: Vec<Vec<u8>> = Vec::new();
            for (_, v) in a.iter() {
                let b = v.to_string_bytes();
                if !seen.contains(&b) {
                    seen.push(b);
                }
            }
            seen.join(&b',')
        }
        other => other.to_string_bytes(),
    };
    let disable_captions = apply_filters(ctx, "disable_captions", s(""), &[]).to_bool();
    let toolbar1 = apply_filters(
        ctx,
        "mce_buttons",
        list(&[
            "formatselect",
            "bold",
            "italic",
            "bullist",
            "numlist",
            "blockquote",
            "alignleft",
            "aligncenter",
            "alignright",
            "link",
            "unlink",
            "wp_more",
            "spellchecker",
            "wp_add_media",
            "wp_adv",
        ]),
        &[s("classic-block")],
    );
    let toolbar2 = apply_filters(
        ctx,
        "mce_buttons_2",
        list(&[
            "strikethrough",
            "hr",
            "forecolor",
            "pastetext",
            "removeformat",
            "charmap",
            "outdent",
            "indent",
            "undo",
            "redo",
            "wp_help",
        ]),
        &[s("classic-block")],
    );
    let toolbar3 = apply_filters(
        ctx,
        "mce_buttons_3",
        Value::Array(PhpArray::new()),
        &[s("classic-block")],
    );
    let toolbar4 = apply_filters(
        ctx,
        "mce_buttons_4",
        Value::Array(PhpArray::new()),
        &[s("classic-block")],
    );
    let external_plugins = apply_filters(
        ctx,
        "mce_external_plugins",
        Value::Array(PhpArray::new()),
        &[s("classic-block")],
    );
    let mut settings = PhpArray::new();
    settings.insert(key("plugins"), Value::String(plugins_joined));
    settings.insert(key("toolbar1"), Value::String(implode(&toolbar1, b",")));
    settings.insert(key("toolbar2"), Value::String(implode(&toolbar2, b",")));
    settings.insert(key("toolbar3"), Value::String(implode(&toolbar3, b",")));
    settings.insert(key("toolbar4"), Value::String(implode(&toolbar4, b",")));
    settings.insert(
        key("external_plugins"),
        Value::String(wp_json_encode(&external_plugins, 0, 512).unwrap_or_default()),
    );
    settings.insert(key("classic_block_editor"), Value::Bool(true));
    if disable_captions {
        settings.insert(key("wpeditimage_disable_captions"), Value::Bool(true));
    }
    if let Value::Array(es) = &editor_settings
        && let Some(Value::Array(extra)) = es.get(&key("tinymce"))
        && !extra.is_empty()
    {
        settings = wprs_formatting::query_arg::php_array_merge(&settings, extra);
    }
    let settings = apply_filters(
        ctx,
        "tiny_mce_before_init",
        Value::Array(settings),
        &[s("classic-block")],
    );
    let init_obj = match &settings {
        Value::Array(a) => parse_init(a),
        _ => b"{}".to_vec(),
    };
    let base_url = wp_json_encode(&s(&includes_url("js/tinymce")), 1 | 64, 512).unwrap_or_default();
    let mut script = b"window.wpEditorL10n = {\n\t\ttinymce: {\n\t\t\tbaseURL: ".to_vec();
    script.extend(base_url);
    script.extend_from_slice(b",\n\t\t\tsuffix: ");
    script.extend_from_slice(if script_debug { b"\"\"" } else { b"\".min\"" });
    script.extend_from_slice(b",\n\t\t\tsettings: ");
    script.extend(init_obj);
    script.extend_from_slice(b",\n\t\t}\n\t}");
    deps.add_inline_script("wp-block-library", Value::String(script), "before");
}

/// `_WP_Editors::wp_fullscreen_html()`: only a deprecation notice (function, version).
pub fn wp_fullscreen_html() -> (&'static str, &'static str) {
    ("wp_fullscreen_html", "4.3.0")
}

/// `_WP_Editors::wp_link_dialog()` over `self::$link_dialog_printed`.
pub fn wp_link_dialog(printed: &mut bool, nonce: &str) -> Vec<u8> {
    if *printed {
        return Vec::new();
    }
    *printed = true;
    LINK_DIALOG_HTML.replace("{NONCE}", nonce).into_bytes()
}

/// Request values `print_tinymce_scripts()` and `print_default_editor_scripts()` read.
pub struct PrintEnv<'a> {
    pub user_locale: &'a str,
    pub is_rtl: bool,
    pub user_can_richedit: bool,
    pub script_debug: bool,
    pub nonce: &'a str,
    pub tinymce_version: &'a str,
    pub bloginfo_language: &'a str,
    pub wp_version: &'a str,
}

/// The statics `print_*` touch.
#[derive(Debug, Default)]
pub struct PrintState {
    pub tinymce_scripts_printed: bool,
    pub link_dialog_printed: bool,
}

/// `_WP_Editors::print_tinymce_scripts()`; `print_wp_tinymce` is `wp_print_scripts( array( 'wp-tinymce' ) )`.
pub fn print_tinymce_scripts<C: HookContext>(
    ctx: &mut C,
    editor: &mut EditorState,
    state: &mut PrintState,
    env: &PrintEnv,
    includes_url: &impl Fn(&str) -> String,
    print_wp_tinymce: impl FnOnce() -> Vec<u8>,
) -> Vec<u8> {
    if state.tinymce_scripts_printed {
        return Vec::new();
    }
    state.tinymce_scripts_printed = true;
    let mut out = print_wp_tinymce();
    out.extend_from_slice(b"<script>\n");
    out.extend(wp_mce_translation(
        ctx,
        editor,
        "",
        false,
        env.user_locale,
        env.is_rtl,
        || includes_url("js/tinymce"),
    ));
    out.extend_from_slice(b"</script>\n");
    out
}

/// `_WP_Editors::print_default_editor_scripts()`
pub fn print_default_editor_scripts<C: HookContext>(
    ctx: &mut C,
    editor: &mut EditorState,
    state: &mut PrintState,
    env: &PrintEnv,
    includes_url: impl Fn(&str) -> String,
    print_wp_tinymce: impl FnOnce() -> Vec<u8>,
) -> Vec<u8> {
    let settings = if env.user_can_richedit {
        let mce_locale = crate::editor::get_mce_locale(editor, env.user_locale);
        let mut settings = default_settings(
            env.tinymce_version,
            &mce_locale,
            env.bloginfo_language,
            env.wp_version,
            env.script_debug,
            &includes_url,
        );
        settings.insert(key("toolbar1"), s("bold,italic,bullist,numlist,link"));
        settings.insert(key("wpautop"), Value::Bool(false));
        settings.insert(key("indent"), Value::Bool(true));
        settings.insert(key("elementpath"), Value::Bool(false));
        if env.is_rtl {
            settings.insert(key("directionality"), s("rtl"));
        }
        settings.insert(
            key("plugins"),
            s("charmap,colorpicker,hr,lists,paste,tabfocus,textcolor,fullscreen,wordpress,wpautoresize,wpeditimage,wpemoji,wpgallery,wplink,wptextpattern"),
        );
        parse_init(&settings)
    } else {
        b"{}".to_vec()
    };
    let mut out = b"\t\t<script>\n\t\twindow.wp = window.wp || {};\n\t\twindow.wp.editor = window.wp.editor || {};\n\t\twindow.wp.editor.getDefaultSettings = function() {\n\t\t\treturn {\n\t\t\t\ttinymce: ".to_vec();
    out.extend(settings);
    out.extend_from_slice(b",\n\t\t\t\tquicktags: {\n\t\t\t\t\tbuttons: 'strong,em,link,ul,ol,li,code'\n\t\t\t\t}\n\t\t\t};\n\t\t};\n\n\t\t");
    if env.user_can_richedit {
        let suffix = if env.script_debug { "" } else { ".min" };
        let baseurl = get_baseurl(editor, || includes_url("js/tinymce"));
        out.extend_from_slice(
            format!(
                "\t\t\tvar tinyMCEPreInit = {{\n\t\t\t\tbaseURL: \"{baseurl}\",\n\t\t\t\tsuffix: \"{suffix}\",\n\t\t\t\tmceInit: {{}},\n\t\t\t\tqtInit: {{}},\n\t\t\t\tload_ext: function(url,lang){{var sl=tinymce.ScriptLoader;sl.markDone(url+'/langs/'+lang+'.js');sl.markDone(url+'/langs/'+lang+'_dlg.js');}}\n\t\t\t}};\n\t\t\t"
            )
            .as_bytes(),
        );
    }
    out.extend_from_slice(b"\t\t</script>\n\t\t");
    if env.user_can_richedit {
        out.extend(print_tinymce_scripts(
            ctx,
            editor,
            state,
            env,
            &includes_url,
            print_wp_tinymce,
        ));
    }
    wprs_hooks::do_action(ctx, "print_default_editor_scripts", &[]);
    out.extend(wp_link_dialog(&mut state.link_dialog_printed, env.nonce));
    out
}
