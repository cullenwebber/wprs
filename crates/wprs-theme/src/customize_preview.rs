//! Front-end Customizer preview frame support
//! (`WP_Customize_Manager::customize_preview_init`, `customize_preview_loading_style`,
//! `remove_frameless_preview_messenger_channel`, `customize_preview_settings`,
//! `filter_iframe_security_headers`, `wp_custom_css_cb`).
use crate::{ThemeContext, ThemeError};
use serde_json::{Map, Value as Json, json};
use wprs_feeds::content;
use wprs_php::{Key, Value};

/// Per-request Customizer preview state stored in `ctx.theme_state().features`.
#[derive(Debug, Default)]
pub struct CustomizePreview {
    pub active: bool,
    pub uuid: String,
    pub stylesheet: String,
    pub messenger_channel: Option<String>,
    pub autosaved: bool,
    /// Previewed `custom_css[<stylesheet>]` value from the changeset, if any.
    pub custom_css: Option<String>,
    pub can_customize: bool,
    pub nonces: Vec<(String, String)>,
    pub settings_values: Vec<(String, Json)>,
    pub dirty: Vec<String>,
    pub active_panels: Vec<(String, bool)>,
    pub active_sections: Vec<(String, bool)>,
    pub active_controls: Vec<(String, bool)>,
}

/// _wp_customize_changeset_filter_insert_post_data( $post_data, $supplied_post_data ):
/// keeps a changeset's `post_name` when the insert data dropped it.
pub fn changeset_filter_insert_post_data(post_data: Value, supplied: &Value) -> Value {
    let Value::Array(mut data) = post_data else {
        return post_data;
    };
    let name = Key::String(b"post_name".to_vec());
    let is_changeset = matches!(
        data.get(&Key::String(b"post_type".to_vec())),
        Some(Value::String(kind)) if kind == b"customize_changeset"
    );
    if is_changeset
        && !data.get(&name).is_some_and(Value::to_bool)
        && let Value::Array(supplied) = supplied
        && let Some(supplied_name) = supplied.get(&name)
        && supplied_name.to_bool()
    {
        data.insert(name, supplied_name.clone());
    }
    Value::Array(data)
}

/// `is_customize_preview()` (wp-includes/theme.php).
pub fn is_active<C: ThemeContext>(ctx: &mut C) -> bool {
    ctx.theme_state()
        .features
        .get_mut::<CustomizePreview>()
        .active
}

/// Whether `show_admin_bar( false )` was called because `messenger_channel` is set.
pub fn hides_admin_bar<C: ThemeContext>(ctx: &mut C) -> bool {
    let p = ctx.theme_state().features.get_mut::<CustomizePreview>();
    p.active && p.messenger_channel.is_some()
}

/// `WP_Customize_Manager::customize_preview_loading_style()` (wp_head priority 10).
pub fn loading_style() -> &'static [u8] {
    b"\t\t<style>\n\
\t\t\tbody.wp-customizer-unloading {\n\
\t\t\t\topacity: 0.25;\n\
\t\t\t\tcursor: progress !important;\n\
\t\t\t\t-webkit-transition: opacity 0.5s;\n\
\t\t\t\ttransition: opacity 0.5s;\n\
\t\t\t}\n\
\t\t\tbody.wp-customizer-unloading * {\n\
\t\t\t\tpointer-events: none !important;\n\
\t\t\t}\n\
\t\t\tform.customize-unpreviewable,\n\
\t\t\tform.customize-unpreviewable input,\n\
\t\t\tform.customize-unpreviewable select,\n\
\t\t\tform.customize-unpreviewable button,\n\
\t\t\ta.customize-unpreviewable,\n\
\t\t\tarea.customize-unpreviewable {\n\
\t\t\t\tcursor: not-allowed !important;\n\
\t\t\t}\n\
\t\t</style>\n\
\t\t"
}

/// `WP_Customize_Manager::remove_frameless_preview_messenger_channel()` (wp_head priority 10).
pub fn remove_frameless_script<C: ThemeContext>(ctx: &mut C) -> Vec<u8> {
    let has_channel = ctx
        .theme_state()
        .features
        .get_mut::<CustomizePreview>()
        .messenger_channel
        .is_some();
    if !has_channel {
        return Vec::new();
    }
    b"<script>\n\
\t\t( function() {\n\
\t\t\tif ( parent !== window ) {\n\
\t\t\t\treturn;\n\
\t\t\t}\n\
\t\t\tconst url = new URL( location.href );\n\
\t\t\tif ( url.searchParams.has( 'customize_messenger_channel' ) ) {\n\
\t\t\t\turl.searchParams.delete( 'customize_messenger_channel' );\n\
\t\t\t\tlocation.replace( url );\n\
\t\t\t}\n\
\t\t} )();\n\
\t\t\n//# sourceURL=WP_Customize_Manager%3A%3Aremove_frameless_preview_messenger_channel\n\
</script>\n"
        .to_vec()
}

/// `wp_custom_css_cb()` (wp-includes/theme.php, wp_head priority 101).
pub fn custom_css_tag<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let previewing = is_active(ctx);
    let preview_css = ctx
        .theme_state()
        .features
        .get_mut::<CustomizePreview>()
        .custom_css
        .clone();
    let css = if let Some(css) = preview_css {
        css
    } else {
        let theme = crate::bundled::active(ctx)?;
        let mods = wprs_options::get(ctx, &format!("theme_mods_{}", theme.stylesheet), None)?;
        let post_id_mod = match &mods {
            Value::Array(mods) => mods
                .get(&Key::from_bytes(b"custom_css_post_id".to_vec()))
                .map(Value::to_int),
            _ => None,
        };
        match post_id_mod {
            Some(-1) => String::new(),
            Some(id) if id > 0 => {
                let p = ctx.table_prefix();
                ctx.query_column(&format!(
                    "SELECT post_content FROM {p}posts WHERE ID = {id} AND post_type = 'custom_css' LIMIT 1"
                ))?
                .first()
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default()
            }
            _ => {
                let p = ctx.table_prefix();
                let slug = String::from_utf8_lossy(&wprs_db::esc_sql(theme.stylesheet.as_bytes()))
                    .into_owned();
                ctx.query_column(&format!(
                    "SELECT post_content FROM {p}posts WHERE post_type = 'custom_css' AND post_name = '{slug}' ORDER BY ID DESC LIMIT 1"
                ))?
                .first()
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default()
            }
        }
    };
    if css.is_empty() && !previewing {
        return Ok(Vec::new());
    }
    // Neutralize any case-insensitive `</style` RAWTEXT breakout sequence using CSS escape
    // (`\3c\2fstyle`) matching WP's HTML Tag Processor / custom CSS handling.
    let mut safe_css = String::with_capacity(css.len());
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes
            .get(i..i + 7)
            .is_some_and(|w| w.eq_ignore_ascii_case(b"</style"))
        {
            safe_css.push_str("\\3c\\2fstyle");
            i += 7;
        } else {
            let ch = css[i..].chars().next().unwrap_or('\0');
            safe_css.push(ch);
            i += ch.len_utf8();
        }
    }
    Ok(format!("\t\t<style id=\"wp-custom-css\">\n{safe_css}\t\t</style>\n\t\t").into_bytes())
}

/// `customize-preview` stylesheet link tag when enqueued by `customize_preview_init()`.
pub fn preview_style_tag<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    if !is_active(ctx) {
        return Ok(Vec::new());
    }
    let href = crate::page::site_url(ctx, "wp-includes/css/customize-preview.min.css?ver=7.2")?;
    let href = String::from_utf8_lossy(&href);
    Ok(
        format!("<link rel='stylesheet' id='customize-preview-css' href='{href}' media='all' />\n")
            .into_bytes(),
    )
}

/// `customize-base` and `customize-preview` footer scripts when enqueued by `customize_preview_init()`.
pub fn preview_footer_scripts<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    if !is_active(ctx) {
        return Ok(Vec::new());
    }
    let base_src = crate::page::site_url(ctx, "wp-includes/js/customize-base.min.js?ver=7.2")?;
    let prev_src = crate::page::site_url(ctx, "wp-includes/js/customize-preview.min.js?ver=7.2")?;
    let base_src = String::from_utf8_lossy(&base_src);
    let prev_src = String::from_utf8_lossy(&prev_src);
    Ok(format!(
        "<script src=\"{base_src}\" id=\"customize-base-js\"></script>\n\
         <script src=\"{prev_src}\" id=\"customize-preview-js\"></script>\n"
    )
    .into_bytes())
}

/// Strip `customize_theme`, `customize_changeset_uuid`, `customize_messenger_channel`
/// from a request URI for `_wpCustomizeSettings.url.self`.
fn strip_state_query_params(uri: &str) -> String {
    let Some((path, query)) = uri.split_once('?') else {
        return uri.to_string();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let key = pair.split_once('=').map_or(*pair, |(k, _)| k);
            !matches!(
                key,
                "customize_theme" | "customize_changeset_uuid" | "customize_messenger_channel"
            )
        })
        .collect();
    if kept.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{}", kept.join("&"))
    }
}

/// `WP_Customize_Manager::customize_preview_settings()` (wp_footer priority 20).
pub fn preview_settings_script<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let (
        active,
        uuid,
        stylesheet,
        messenger_channel,
        autosaved,
        can_customize,
        nonces,
        settings_values,
        dirty,
        active_panels,
        active_sections,
        active_controls,
    ) = {
        let p = ctx.theme_state().features.get_mut::<CustomizePreview>();
        if !p.active {
            return Ok(Vec::new());
        }
        (
            p.active,
            p.uuid.clone(),
            p.stylesheet.clone(),
            p.messenger_channel.clone(),
            p.autosaved,
            p.can_customize,
            p.nonces.clone(),
            p.settings_values.clone(),
            p.dirty.clone(),
            p.active_panels.clone(),
            p.active_sections.clone(),
            p.active_controls.clone(),
        )
    };
    if !active {
        return Ok(Vec::new());
    }

    let uri = String::from_utf8_lossy(&ctx.request_uri()).into_owned();
    let self_url = if uri.is_empty() {
        String::from_utf8_lossy(&content::home_url(ctx, b"/")?).into_owned()
    } else {
        strip_state_query_params(&uri)
    };
    let home = String::from_utf8_lossy(&content::home_url(ctx, b"/")?).into_owned();
    let host = home
        .strip_prefix("https://")
        .or_else(|| home.strip_prefix("http://"))
        .unwrap_or(&home)
        .split('/')
        .next()
        .unwrap_or("")
        .to_string();

    let mut nonce_map = Map::new();
    if can_customize {
        for (k, v) in nonces {
            nonce_map.insert(k, Json::String(v));
        }
    }
    let mut panels_map = Map::new();
    for (k, v) in active_panels {
        panels_map.insert(k, Json::Bool(v));
    }
    let mut sections_map = Map::new();
    for (k, v) in active_sections {
        sections_map.insert(k, Json::Bool(v));
    }
    let mut controls_map = Map::new();
    for (k, v) in active_controls {
        controls_map.insert(k, Json::Bool(v));
    }

    let settings = json!({
        "changeset": {
            "uuid": uuid,
            "autosaved": autosaved,
        },
        "timeouts": {
            "selectiveRefresh": 250,
            "keepAliveSend": 1000,
        },
        "theme": {
            "stylesheet": stylesheet,
            "active": true,
            "isBlockTheme": true,
        },
        "url": {
            "self": self_url,
            "allowed": [home],
            "allowedHosts": [host],
            "isCrossDomain": false,
        },
        "channel": messenger_channel,
        "activePanels": if panels_map.is_empty() { Json::Array(vec![]) } else { Json::Object(panels_map) },
        "activeSections": if sections_map.is_empty() { Json::Array(vec![]) } else { Json::Object(sections_map) },
        "activeControls": if controls_map.is_empty() { Json::Array(vec![]) } else { Json::Object(controls_map) },
        "settingValidities": [],
        "nonce": if can_customize { Json::Object(nonce_map) } else { Json::Array(vec![]) },
        "l10n": {
            "shiftClickToEdit": "Shift-click to edit this element.",
            "linkUnpreviewable": "This link is not live-previewable.",
            "formUnpreviewable": "This form is not live-previewable.",
        },
        "_dirty": dirty,
    });

    let settings_json = serde_json::to_string(&settings)
        .unwrap_or_else(|_| "{}".to_string())
        .replace('<', "\\u003C")
        .replace('>', "\\u003E");

    let mut out = format!(
        "<script>\n\
         \t\t\tvar _wpCustomizeSettings = {settings_json};\n\
         \t\t\t_wpCustomizeSettings.values = {{}};\n\
         \t\t\t(function( v ) {{\n"
    );
    if can_customize {
        for (id, val) in settings_values {
            let id_js = serde_json::to_string(&id)
                .unwrap_or_else(|_| "\"\"".to_string())
                .replace('<', "\\u003C")
                .replace('>', "\\u003E")
                .replace('\u{2028}', "\\u2028")
                .replace('\u{2029}', "\\u2029");
            let val_js = serde_json::to_string(&val)
                .unwrap_or_else(|_| "null".to_string())
                .replace('<', "\\u003C")
                .replace('>', "\\u003E")
                .replace('\u{2028}', "\\u2028")
                .replace('\u{2029}', "\\u2029");
            out.push_str(&format!("\t\t\t\tv[{id_js}] = {val_js};\n"));
        }
    }
    out.push_str(
        "\t\t\t\t\t\t\t})( _wpCustomizeSettings.values );\n\
         \t\t\n//# sourceURL=WP_Customize_Manager%3A%3Acustomize_preview_settings\n\
         </script>\n\
         <script>\n\
         var _customizePartialRefreshExports = {\"partials\":[],\"renderQueryVar\":\"wp_customize_render_partials\",\"l10n\":{\"shiftClickToEdit\":\"Shift-click to edit this element.\",\"clickEditMenu\":\"Click to edit this menu.\",\"clickEditWidget\":\"Click to edit this widget.\",\"clickEditTitle\":\"Click to edit the site title.\",\"clickEditMisc\":\"Click to edit this element.\",\"badDocumentWrite\":\"document.write() is forbidden\"}};\n\
         //# sourceURL=WP_Customize_Selective_Refresh%3A%3Aexport_preview_data\n\
         </script>\n",
    );
    Ok(out.into_bytes())
}
