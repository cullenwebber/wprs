//! wp-includes/vars.php (7.2): `$pagenow`, the browser and server
//! globals and wp_is_mobile(); with the general-template.php and theme.php
//! functions that read them: user_can_richedit(), wp_default_editor(),
//! wp_meta(), _add_default_theme_supports() and
//! _wp_customize_loader_settings().
use crate::Ctx;
use wprs_php::pcre;
use wprs_php::{Key, PhpArray, Value};

type Result<T> = std::result::Result<T, String>;
pub(crate) type FilterFn = std::sync::Arc<dyn Fn(&mut Ctx, &[Value]) -> Value + Send + Sync>;

fn err(e: impl std::fmt::Debug) -> String {
    format!("{e:?}")
}

/// The `$_SERVER` entries vars.php reads; None is unset.
#[derive(Debug, Clone, Default)]
pub(crate) struct Server {
    pub php_self: Option<Vec<u8>>,
    pub user_agent: Option<Vec<u8>>,
    pub server_software: Option<Vec<u8>>,
    pub sec_ch_ua_mobile: Option<Vec<u8>>,
}

/// is_admin(), is_network_admin() and is_user_admin() for the request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum AdminArea {
    #[default]
    None,
    Site,
    Network,
    User,
}

/// The globals vars.php sets.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Globals {
    pub pagenow: Vec<u8>,
    pub is_lynx: bool,
    pub is_gecko: bool,
    pub is_win_ie: bool,
    pub is_mac_ie: bool,
    pub is_opera: bool,
    pub is_ns4: bool,
    pub is_safari: bool,
    /// `$is_chrome`: the use_google_chrome_frame result for Chrome Frame.
    pub is_chrome: Value,
    pub is_iphone: bool,
    pub is_ie: bool,
    pub is_edge: bool,
    pub is_apache: bool,
    pub is_iis: bool,
    pub is_iis7: bool,
    pub is_nginx: bool,
    pub is_caddy: bool,
    /// header( 'X-UA-Compatible: chrome=1' ) was sent.
    pub chrome_frame_header: bool,
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || haystack.windows(needle.len()).any(|w| w == needle)
}

fn icontains(haystack: &[u8], needle: &[u8]) -> bool {
    contains(&haystack.to_ascii_lowercase(), &needle.to_ascii_lowercase())
}

fn capture(groups: &pcre::Groups, subject: &[u8], i: usize) -> Option<Vec<u8>> {
    groups
        .get(i)
        .copied()
        .flatten()
        .map(|(s, e)| subject[s..e].to_vec())
}

/// The `$pagenow` block.
fn pagenow(server: &Server, area: AdminArea) -> Result<Vec<u8>> {
    // An unset PHP_SELF reads as null: preg_match() sees ''.
    let php_self = server.php_self.clone().unwrap_or_default();
    if area != AdminArea::None {
        let pattern: &[u8] = match area {
            AdminArea::Network => br"#/wp-admin/network/?(.*?)$#i",
            AdminArea::User => br"#/wp-admin/user/?(.*?)$#i",
            _ => br"#/wp-admin/?(.*?)$#i",
        };
        let found = pcre::preg_match(pattern, &php_self).map_err(err)?;
        let mut page = found
            .as_ref()
            .and_then(|g| capture(g, &php_self, 1))
            .filter(|m| !m.is_empty() && m != b"0")
            .unwrap_or_default();
        // trim( $pagenow, '/' )
        let start = page.iter().position(|b| *b != b'/').unwrap_or(page.len());
        let end = page
            .iter()
            .rposition(|b| *b != b'/')
            .map_or(start, |p| p + 1);
        page = page[start..end].to_vec();
        page = pcre::preg_replace(br"#\?.*?$#", b"", &page, None)
            .map_err(err)?
            .0;
        if page.is_empty() || page == b"index" || page == b"index.php" {
            return Ok(b"index.php".to_vec());
        }
        let found = pcre::preg_match(br"#(.*?)(/|$)#", &page).map_err(err)?;
        let mut page = found
            .as_ref()
            .and_then(|g| capture(g, &page, 1))
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !page.ends_with(b".php") {
            page.extend_from_slice(b".php");
        }
        return Ok(page);
    }
    let found = pcre::preg_match(br"#([^/]+\.php)([?/].*?)?$#i", &php_self).map_err(err)?;
    Ok(
        match found.as_ref().and_then(|g| capture(g, &php_self, 1)) {
            Some(page) => page.to_ascii_lowercase(),
            None => b"index.php".to_vec(),
        },
    )
}

/// vars.php for one request.
pub(crate) fn detect(ctx: &mut Ctx, server: &Server, area: AdminArea) -> Result<Globals> {
    let mut g = Globals {
        pagenow: pagenow(server, area)?,
        is_chrome: Value::Bool(false),
        ..Globals::default()
    };
    if let Some(ua) = &server.user_agent {
        if contains(ua, b"Lynx") {
            g.is_lynx = true;
        } else if contains(ua, b"Edg") {
            g.is_edge = true;
        } else if contains(ua, b"Opera") || contains(ua, b"OPR/") {
            g.is_opera = true;
        } else if icontains(ua, b"chrome") {
            if icontains(ua, b"chromeframe") {
                let is_admin = Value::Bool(area != AdminArea::None);
                g.is_chrome =
                    wprs_hooks::apply_filters(ctx, "use_google_chrome_frame", is_admin, &[]);
                if g.is_chrome.to_bool() {
                    g.chrome_frame_header = true;
                }
                g.is_win_ie = !g.is_chrome.to_bool();
            } else {
                g.is_chrome = Value::Bool(true);
            }
        } else if icontains(ua, b"safari") {
            g.is_safari = true;
        } else if (contains(ua, b"MSIE") || contains(ua, b"Trident")) && contains(ua, b"Win") {
            g.is_win_ie = true;
        } else if contains(ua, b"MSIE") && contains(ua, b"Mac") {
            g.is_mac_ie = true;
        } else if contains(ua, b"Gecko") {
            g.is_gecko = true;
        } else if contains(ua, b"Nav") && contains(ua, b"Mozilla/4.") {
            g.is_ns4 = true;
        }
    }
    if g.is_safari
        && server
            .user_agent
            .as_deref()
            .is_some_and(|ua| icontains(ua, b"mobile"))
    {
        g.is_iphone = true;
    }
    g.is_ie = g.is_mac_ie || g.is_win_ie;
    let software = server.server_software.clone().unwrap_or_default();
    let has = |needle: &[u8]| contains(&software, needle);
    g.is_apache = has(b"Apache") || has(b"LiteSpeed");
    g.is_nginx = has(b"nginx");
    g.is_caddy = has(b"Caddy") || has(b"FrankenPHP");
    g.is_iis = !g.is_apache && (has(b"Microsoft-IIS") || has(b"ExpressionDevServer"));
    if g.is_iis {
        // (int) substr( $s, strpos( $s, 'Microsoft-IIS/' ) + 14 ), with
        // strpos() false counting as 0.
        let at = software
            .windows(14)
            .position(|w| w == b"Microsoft-IIS/")
            .unwrap_or(0)
            + 14;
        let rest = software.get(at..).unwrap_or(&[]);
        g.is_iis7 = Value::String(rest.to_vec()).to_int() >= 7;
    }
    Ok(g)
}

impl Default for Globals {
    fn default() -> Self {
        Self {
            pagenow: Vec::new(),
            is_lynx: false,
            is_gecko: false,
            is_win_ie: false,
            is_mac_ie: false,
            is_opera: false,
            is_ns4: false,
            is_safari: false,
            is_chrome: Value::Bool(false),
            is_iphone: false,
            is_ie: false,
            is_edge: false,
            is_apache: false,
            is_iis: false,
            is_iis7: false,
            is_nginx: false,
            is_caddy: false,
            chrome_frame_header: false,
        }
    }
}

/// wp_is_mobile()
pub(crate) fn wp_is_mobile(ctx: &mut Ctx, server: &Server) -> bool {
    let mobile = if let Some(hint) = &server.sec_ch_ua_mobile {
        hint == b"?1"
    } else {
        match &server.user_agent {
            None => false,
            Some(ua) if ua.is_empty() || ua == b"0" => false,
            Some(ua) => [
                b"Mobile".as_slice(),
                b"Android",
                b"Silk/",
                b"Kindle",
                b"BlackBerry",
                b"Opera Mini",
                b"Opera Mobi",
            ]
            .iter()
            .any(|n| contains(ua, n)),
        }
    };
    wprs_hooks::apply_filters(ctx, "wp_is_mobile", Value::Bool(mobile), &[]).to_bool()
}

/// user_can_richedit() for `user_id` (0: logged out), with `$wp_rich_edit`
/// unset.
pub(crate) fn user_can_richedit(
    ctx: &mut Ctx,
    server: &Server,
    globals: &Globals,
    user_id: u64,
) -> Result<Value> {
    let mut rich = false;
    let enabled = if user_id == 0 {
        true
    } else {
        let option = crate::admin::page::user_option(ctx, user_id, "rich_editing").map_err(err)?;
        option == Value::String(b"true".to_vec())
    };
    if enabled {
        let ua = server.user_agent.clone().unwrap_or_default();
        if globals.is_safari {
            rich = !wp_is_mobile(ctx, server) || {
                let found = pcre::preg_match(br"!AppleWebKit/(\d+)!", &ua).map_err(err)?;
                found
                    .as_ref()
                    .and_then(|g| capture(g, &ua, 1))
                    .is_some_and(|m| Value::String(m).to_int() >= 534)
            };
        } else if globals.is_ie {
            rich = contains(&ua, b"Trident/7.0;");
        } else if globals.is_gecko
            || globals.is_chrome.to_bool()
            || globals.is_edge
            || (globals.is_opera && !wp_is_mobile(ctx, server))
        {
            rich = true;
        }
    }
    Ok(wprs_hooks::apply_filters(
        ctx,
        "user_can_richedit",
        Value::Bool(rich),
        &[],
    ))
}

/// get_user_setting() over the request's cookies and the user's option.
struct Settings<'a> {
    ctx: &'a mut Ctx,
    user_id: u64,
    cookies: &'a [(Vec<u8>, Vec<u8>)],
}

impl wprs_options::user_settings::UserSettingsContext for Settings<'_> {
    fn is_admin(&self) -> bool {
        false
    }
    fn wp_doing_ajax(&self) -> bool {
        false
    }
    fn headers_sent(&self) -> bool {
        true
    }
    fn current_user_id(&self) -> i64 {
        self.user_id as i64
    }
    fn is_user_member_of_blog(&self) -> bool {
        true
    }
    fn admin_url(&self) -> &str {
        ""
    }
    fn sitecookiepath(&self) -> &str {
        ""
    }
    fn now(&self) -> i64 {
        0
    }
    fn get_cookie(&self, name: &str) -> Option<String> {
        self.cookies
            .iter()
            .find(|(n, _)| n == name.as_bytes())
            .map(|(_, v)| String::from_utf8_lossy(v).into_owned())
    }
    fn set_cookie_var(&mut self, _name: &str, _value: String) {}
    fn emit_setcookie(&mut self, _cookie: wprs_options::user_settings::SetCookieCall) {}
    fn get_user_option(&mut self, option: &str, user_id: i64) -> Value {
        crate::admin::page::user_option(self.ctx, user_id.max(0) as u64, option)
            .unwrap_or(Value::Bool(false))
    }
    fn update_user_option(
        &mut self,
        _user_id: i64,
        _option: &str,
        _value: Value,
        _is_global: bool,
    ) -> bool {
        false
    }
    fn updated_user_settings(&self) -> Option<&PhpArray> {
        None
    }
    fn set_updated_user_settings(&mut self, _settings: PhpArray) {}
}

/// wp_default_editor()
pub(crate) fn wp_default_editor(
    ctx: &mut Ctx,
    server: &Server,
    globals: &Globals,
    user_id: u64,
    cookies: &[(Vec<u8>, Vec<u8>)],
) -> Result<Value> {
    let rich = user_can_richedit(ctx, server, globals, user_id)?;
    let mut r = if rich.to_bool() {
        b"tinymce".to_vec()
    } else {
        b"html".to_vec()
    };
    // wp_get_current_user() is always an object.
    let mut settings = Settings {
        ctx,
        user_id,
        cookies,
    };
    let ed = wprs_options::user_settings::get_user_setting(
        &mut settings,
        "editor",
        Value::String(b"tinymce".to_vec()),
    );
    if let Value::String(ed) = &ed
        && [b"tinymce".as_slice(), b"html", b"test"].contains(&ed.as_slice())
    {
        r = ed.clone();
    }
    Ok(wprs_hooks::apply_filters(
        ctx,
        "wp_default_editor",
        Value::String(r),
        &[],
    ))
}

/// wp_meta()
pub(crate) fn wp_meta(ctx: &mut Ctx) {
    wprs_hooks::do_action(ctx, "wp_meta", &[]);
}

/// _add_default_theme_supports()
pub(crate) fn add_default_theme_supports(ctx: &mut Ctx) -> Result<()> {
    if !crate::wp_theme::wp_is_block_theme(ctx).map_err(err)? {
        return Ok(());
    }
    let add = |ctx: &mut Ctx, name: &str, args: Vec<Value>| {
        wprs_theme::classic::supports::add_theme_support(ctx, name, args).map_err(err)
    };
    add(ctx, "post-thumbnails", Vec::new())?;
    add(ctx, "responsive-embeds", Vec::new())?;
    add(ctx, "editor-styles", Vec::new())?;
    let mut html5 = PhpArray::new();
    for (i, f) in [
        "comment-form",
        "comment-list",
        "search-form",
        "gallery",
        "caption",
        "style",
        "script",
    ]
    .iter()
    .enumerate()
    {
        html5.insert(Key::Int(i as i64), Value::String(f.as_bytes().to_vec()));
    }
    add(ctx, "html5", vec![Value::Array(html5)])?;
    add(ctx, "automatic-feed-links", Vec::new())?;
    let return_true: FilterFn = std::sync::Arc::new(|_, _| Value::Bool(true));
    for hook in [
        "should_load_separate_core_block_assets",
        "should_load_block_assets_on_demand",
    ] {
        wprs_hooks::HookContext::hooks(ctx).add(
            hook,
            "__return_true",
            10,
            wprs_hooks::Callback {
                accepted_args: 1,
                function: return_true.clone(),
            },
        );
    }
    // The customize_panel_active closure only acts on WP_Customize_Panel
    // objects, which the Customizer (not ported) creates.
    let pass: FilterFn =
        std::sync::Arc::new(|_, args| args.first().cloned().unwrap_or(Value::Null));
    wprs_hooks::HookContext::hooks(ctx).add(
        "customize_panel_active",
        "_add_default_theme_supports:customize_panel_active",
        10,
        wprs_hooks::Callback {
            accepted_args: 2,
            function: pass,
        },
    );
    Ok(())
}

/// _wp_customize_loader_settings() on a WP_Scripts registry.
pub(crate) fn wp_customize_loader_settings(
    ctx: &mut Ctx,
    server: &Server,
    scripts: &mut wprs_scripts::deps::WpDeps,
) -> Result<()> {
    let admin = crate::login::admin_url(ctx, "", "admin").map_err(err)?;
    let home = wprs_options::get(ctx, "home", None)
        .map_err(err)?
        .to_string_bytes();
    // parse_url( $url )['host'], lowercased.
    let host = |url: &[u8]| -> Vec<u8> {
        match wprs_formatting::url_parse::wp_parse_url(url, -1) {
            Value::Array(parts) => parts
                .get(&Key::from_bytes(b"host".to_vec()))
                .map(Value::to_string_bytes)
                .unwrap_or_default()
                .to_ascii_lowercase(),
            _ => Vec::new(),
        }
    };
    let cross_domain = host(&admin) != host(&home);
    let mobile = wp_is_mobile(ctx, server);
    let ios = mobile && {
        let ua = server.user_agent.clone().unwrap_or_default();
        pcre::preg_match(b"/iPad|iPod|iPhone/", &ua)
            .map_err(err)?
            .is_some()
    };
    let customize = crate::login::admin_url(ctx, "customize.php", "admin").map_err(err)?;
    let url = wprs_feeds::content::esc_url(ctx, &customize).map_err(err)?;
    let settings = serde_json::json!({
        "url": String::from_utf8_lossy(&url),
        "isCrossDomain": cross_domain,
        "browser": {"mobile": mobile, "ios": ios},
        "l10n": {
            "saveAlert": "The changes you made will be lost if you navigate away from this page.",
            "mainIframeTitle": "Customizer",
        },
    });
    // JSON_HEX_TAG | JSON_UNESCAPED_SLASHES
    let encoded = wprs_php::functions_php::wp_json_encode(&Value::from_json(settings), 1 | 64, 512)
        .ok_or("wp_json_encode failed")?;
    let mut script = [
        b"var _wpCustomizeLoaderSettings = ".as_slice(),
        &encoded,
        b";",
    ]
    .concat();
    let data = scripts.get_data("customize-loader", "data");
    if data.to_bool() {
        script = [data.to_string_bytes().as_slice(), b"\n", &script].concat();
    }
    scripts.add_data(
        "customize-loader",
        &Value::String(b"data".to_vec()),
        Value::String(script),
    );
    Ok(())
}
