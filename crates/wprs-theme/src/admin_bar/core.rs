//! Single-site front-end toolbar: admin-bar.php and WP_Admin_Bar's bound tree.
use crate::{ThemeContext, ThemeError};
use wprs_feeds::content;
use wprs_hooks::apply_filters;
use wprs_php::Value;
use wprs_query::{
    Row,
    wp_query::{QueriedObject, WpQuery, get_queried_object, post_id},
};

fn unsupported<T>(s: &str) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(s.into()))
}
pub(crate) fn option<C: ThemeContext>(ctx: &mut C, name: &str) -> Result<String, ThemeError> {
    Ok(match wprs_options::get(ctx, name, None)? {
        Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
        Value::Int(n) => n.to_string(),
        Value::Bool(true) => "1".into(),
        _ => String::new(),
    })
}
/// Per-request admin-bar state (`global $show_admin_bar`).
#[derive(Debug, Default)]
struct AdminBarState {
    show_override: Option<bool>,
}

/// `wp-includes/admin-bar.php::show_admin_bar( $show )`.
pub fn set_show_admin_bar<C: ThemeContext>(ctx: &mut C, show: bool) {
    ctx.theme_state()
        .features
        .get_mut::<AdminBarState>()
        .show_override = Some(show);
}

/// Clears the per-request `$show_admin_bar` override (`unset( $GLOBALS['show_admin_bar'] )`).
pub fn reset_show_admin_bar<C: ThemeContext>(ctx: &mut C) {
    ctx.theme_state()
        .features
        .get_mut::<AdminBarState>()
        .show_override = None;
}

/// `wp-includes/admin-bar.php::_get_admin_bar_pref( $context = 'front', $user = 0 )`.
pub fn get_admin_bar_pref<C: ThemeContext>(
    ctx: &mut C,
    context: &str,
    user_id: u64,
) -> Result<bool, ThemeError> {
    let id = if user_id == 0 {
        ctx.current_user_id()
    } else {
        user_id
    };
    if id == 0 {
        return Ok(true);
    }
    let key = format!("show_admin_bar_{context}");
    let pref = wprs_query::cache::get_meta_values(
        ctx,
        wprs_query::cache::MetaGroup::User,
        id as i64,
        key.as_bytes(),
    )?;
    Ok(pref.first().is_none_or(|v| v == b"true"))
}

/// `wp-includes/admin-bar.php::_wp_admin_bar_init()`: resolves the admin bar
/// class via `wp_admin_bar_class` when `is_admin_bar_showing()` is true.
pub fn admin_bar_init<C: ThemeContext>(ctx: &mut C) -> Result<Option<String>, ThemeError> {
    if !showing(ctx)? {
        return Ok(None);
    }
    let class_name = apply_filters(
        ctx,
        "wp_admin_bar_class",
        Value::String(b"WP_Admin_Bar".to_vec()),
        &[],
    );
    Ok(Some(
        String::from_utf8_lossy(&class_name.to_string_bytes()).into_owned(),
    ))
}

/// `wp-includes/admin-bar.php::wp_admin_bar_render()` action sequence:
/// dispatches `admin_bar_menu`, `wp_before_admin_bar_render`, and
/// `wp_after_admin_bar_render` in WordPress order when showing.
pub fn dispatch_render_hooks<C: ThemeContext>(ctx: &mut C) -> Result<bool, ThemeError> {
    if !showing(ctx)? {
        return Ok(false);
    }
    wprs_hooks::do_action(
        ctx,
        "admin_bar_menu",
        &[Value::String(b"WP_Admin_Bar".to_vec())],
    );
    wprs_hooks::do_action(ctx, "wp_before_admin_bar_render", &[]);
    wprs_hooks::do_action(ctx, "wp_after_admin_bar_render", &[]);
    Ok(true)
}

/// `wp-includes/admin-bar.php`: `wp_admin_bar_show_site_icons` filter check.
pub fn show_site_icons<C: ThemeContext>(ctx: &mut C) -> bool {
    apply_filters(ctx, "wp_admin_bar_show_site_icons", Value::Bool(true), &[]) == Value::Bool(true)
}

/// wp_admin_bar_site_menu()'s site icon branch: the `<img>` prepended to the
/// title and the `has-site-icon` class, when has_site_icon() holds.
fn site_icon_title<C: ThemeContext>(
    ctx: &mut C,
    title: &str,
) -> Result<(String, &'static str), ThemeError> {
    if !show_site_icons(ctx) {
        return Ok((title.to_string(), ""));
    }
    // has_site_icon() is filterable; its callbacks are not ported.
    if ctx.hooks().has("has_site_icon", None, None).to_bool() {
        return unsupported("has_site_icon callbacks");
    }
    // (bool) get_site_icon_url( 512 ).
    if crate::page::site_icon_url(ctx, 512)?.is_empty() {
        return Ok((title.to_string(), ""));
    }
    let url = crate::page::site_icon_url(ctx, 32)?;
    let url2x = crate::page::site_icon_url(ctx, 64)?;
    let src = content::esc_url(ctx, &url)?;
    let srcset = if !url2x.is_empty() && url != url2x {
        format!(
            " srcset=\"{} 2x\"",
            String::from_utf8_lossy(&content::esc_url(ctx, &url2x)?)
        )
    } else {
        String::new()
    };
    Ok((
        format!(
            "<img class=\"site-icon\" src=\"{}\"{srcset} alt=\"\" width=\"20\" height=\"20\" />{title}",
            String::from_utf8_lossy(&src)
        ),
        "has-site-icon",
    ))
}
/// wp_admin_bar_site_menu(): get_bloginfo( 'name' ) (home URL without the
/// scheme and `www.` when empty), then wp_html_excerpt( $blogname, 40, '&hellip;' ).
fn site_title<C: ThemeContext>(ctx: &mut C) -> Result<String, ThemeError> {
    let mut name = option(ctx, "blogname")?;
    if name.is_empty() || name == "0" {
        let home = String::from_utf8_lossy(&content::home_url(ctx, b"")?).into_owned();
        let rest = home
            .strip_prefix("https://")
            .or_else(|| home.strip_prefix("http://"))
            .unwrap_or(&home);
        name = rest.strip_prefix("www.").unwrap_or(rest).to_string();
    }
    let text =
        wprs_formatting::text::strip_all_tags::<String>(&Value::String(name.into_bytes()), true)
            .map_err(|e| ThemeError::Unsupported(format!("toolbar site title: {e:?}")))?;
    let text = String::from_utf8_lossy(&text).into_owned();
    let mut excerpt: String = text.chars().take(40).collect();
    // preg_replace( '/&[^;\s]{0,6}$/', '', $excerpt ): leftmost match wins.
    let cut = excerpt.match_indices('&').map(|(at, _)| at).find(|at| {
        let tail = &excerpt[at + 1..];
        tail.chars().count() <= 6 && !tail.contains([';', ' ', '\t', '\n', '\r', '\x0b', '\x0c'])
    });
    if let Some(at) = cut {
        excerpt.truncate(at);
    }
    if excerpt != text {
        excerpt = format!(
            "{}&hellip;",
            excerpt.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0b'])
        );
    }
    Ok(excerpt)
}
fn attr<C: ThemeContext>(ctx: &mut C, s: &str) -> Result<String, ThemeError> {
    Ok(String::from_utf8_lossy(&content::esc_attr(ctx, s.as_bytes())?).into_owned())
}
fn url<C: ThemeContext>(ctx: &mut C, s: &str) -> Result<String, ThemeError> {
    Ok(String::from_utf8_lossy(&content::esc_url(ctx, s.as_bytes())?).into_owned())
}
pub(crate) fn user<C: ThemeContext>(ctx: &mut C) -> Result<Row, ThemeError> {
    let id = ctx.current_user_id() as i64;
    wprs_query::cache::get_user(ctx, id)?
        .ok_or_else(|| ThemeError::Unsupported("missing current user".into()))
}
pub fn showing<C: ThemeContext>(ctx: &mut C) -> Result<bool, ThemeError> {
    if crate::customize_preview::hides_admin_bar(ctx) {
        return Ok(false);
    }
    let base = match ctx
        .theme_state()
        .features
        .get_mut::<AdminBarState>()
        .show_override
    {
        Some(v) => v,
        None => {
            let id = ctx.current_user_id();
            if id == 0 {
                false
            } else {
                get_admin_bar_pref(ctx, "front", id)?
            }
        }
    };
    let result = apply_filters(ctx, "show_admin_bar", Value::Bool(base), &[]).to_bool();
    ctx.theme_state()
        .features
        .get_mut::<AdminBarState>()
        .show_override = Some(result);
    Ok(result)
}
pub(crate) fn logout_url<C: ThemeContext>(
    ctx: &mut C,
    redirect: &[u8],
) -> Result<Vec<u8>, ThemeError> {
    let login_path = ctx.custom_login_slug().unwrap_or("wp-login.php").to_owned();
    let mut link = format!("{}/{login_path}?action=logout", option(ctx, "siteurl")?);
    if !redirect.is_empty() {
        link.push_str("&redirect_to=");
        link.push_str(&String::from_utf8_lossy(
            &wprs_formatting::query_arg::urlencode(redirect),
        ));
    }
    link.push_str("&_wpnonce=");
    link.push_str(&String::from_utf8_lossy(&ctx.theme_nonce(b"log-out")?));
    let link = crate::comments::esc_html(ctx, link.as_bytes())?;
    match apply_filters(
        ctx,
        "logout_url",
        Value::String(link),
        &[Value::String(redirect.to_vec())],
    ) {
        Value::String(s) => Ok(s),
        _ => unsupported("non-string logout_url"),
    }
}

#[derive(Default)]
struct Item {
    id: String,
    title: String,
    href: String,
    class: String,
    label: String,
    tabindex: Option<i32>,
    /// `meta['html']`, printed after the item link.
    html: String,
    /// `meta['onclick']`, already passed through esc_js().
    onclick: String,
    /// `meta['target']`.
    target: String,
    groups: Vec<Group>,
}
struct Group {
    id: String,
    class: String,
    items: Vec<Item>,
}
impl Item {
    fn new(id: &str, title: &str, href: &str) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            href: href.into(),
            ..Self::default()
        }
    }
    fn label(mut self, s: &str) -> Self {
        self.label = s.into();
        self
    }
    fn group(mut self, id: &str, class: &str, items: Vec<Item>) -> Self {
        if !items.is_empty() {
            self.groups.push(Group {
                id: id.into(),
                class: class.into(),
                items,
            });
        }
        self
    }
}
fn group<C: ThemeContext>(ctx: &mut C, g: &Group, label: &str) -> Result<String, ThemeError> {
    let mut out = "<ul role='menu'".to_owned();
    // empty( $node->meta['menu_title'] ): "0" counts as empty.
    if !label.is_empty() && label != "0" {
        out.push_str(&format!(" aria-label='{}'", attr(ctx, label)?));
    }
    out.push_str(&format!(
        " id='wp-admin-bar-{}' class=\"{}\">",
        attr(ctx, &g.id)?,
        attr(ctx, &g.class)?
    ));
    for i in &g.items {
        out.push_str(&item(ctx, i)?);
    }
    out.push_str("</ul>");
    Ok(out)
}
fn item<C: ThemeContext>(ctx: &mut C, i: &Item) -> Result<String, ThemeError> {
    let parent = !i.groups.is_empty();
    let classes = format!("{}{}", if parent { "menupop " } else { "" }, i.class);
    let mut out = format!("<li role='group' id='wp-admin-bar-{}'", attr(ctx, &i.id)?);
    if !classes.trim().is_empty() {
        out.push_str(&format!(" class=\"{}\"", attr(ctx, classes.trim())?));
    }
    out.push('>');
    if i.href.is_empty() {
        out.push_str("<div class=\"ab-item ab-empty-item\"");
    } else {
        out.push_str("<a class='ab-item'");
    }
    if let Some(t) = i.tabindex {
        out.push_str(&format!(" tabindex=\"{t}\""));
    }
    out.push_str(" role=\"menuitem\"");
    if parent {
        out.push_str(" aria-expanded=\"false\"");
    }
    if !i.href.is_empty() {
        out.push_str(&format!(" href='{}'", url(ctx, &i.href)?));
        if !i.onclick.is_empty() {
            out.push_str(&format!(" onclick='{}'", i.onclick));
        }
        if !i.target.is_empty() {
            out.push_str(&format!(" target='{}'", attr(ctx, &i.target)?));
        }
    }
    out.push('>');
    out.push_str(&i.title);
    out.push_str(if i.href.is_empty() { "</div>" } else { "</a>" });
    out.push_str(&i.html);
    if parent {
        out.push_str("<div class=\"ab-sub-wrapper\">");
        for g in &i.groups {
            out.push_str(&group(ctx, g, &i.label)?);
        }
        out.push_str("</div>");
    }
    out.push_str("</li>");
    Ok(out)
}

/// A stored update transient's properties: the object, or the `__php_class`
/// array form a stored object decodes to.
fn transient_properties(value: &Value) -> Option<wprs_php::PhpArray> {
    use wprs_php::Key;
    match value {
        Value::Object { properties, .. } => Some(properties.clone()),
        Value::Array(a) => match (
            a.get(&Key::from_bytes(b"__php_class".to_vec())),
            a.get(&Key::from_bytes(b"__php_properties".to_vec())),
        ) {
            (Some(Value::String(_)), Some(Value::Array(p))) if a.iter().count() == 2 => {
                Some(p.clone())
            }
            _ => None,
        },
        _ => None,
    }
}

/// wp_get_update_data()['counts']['total'] on the front end, where
/// get_core_updates() does not exist: plugin and theme updates from the
/// stored transients (wprs never contacts wordpress.org).
fn front_update_total<C: ThemeContext>(ctx: &mut C) -> Result<i64, ThemeError> {
    use wprs_php::Key;
    if ctx.hooks().has("wp_get_update_data", None, None).to_bool() {
        return unsupported("wp_get_update_data callbacks");
    }
    let plugins = ctx.theme_can("update_plugins", &[])?;
    let themes = ctx.theme_can("update_themes", &[])?;
    let core = ctx.theme_can("update_core", &[])?;
    let mut total = 0;
    for (name, allowed) in [("update_plugins", plugins), ("update_themes", themes)] {
        if !allowed {
            continue;
        }
        let stored = wprs_options::site_transients::get(ctx, name)?;
        if let Some(properties) = transient_properties(&stored) {
            match properties.get(&Key::from_bytes(b"response".to_vec())) {
                Some(Value::Array(a)) => total += a.iter().count() as i64,
                None | Some(Value::Null) | Some(Value::Bool(false)) => {}
                Some(_) => return unsupported("non-array update responses"),
            }
        }
    }
    if core || plugins || themes {
        // wp_get_translation_updates() reads all three transients.
        for name in ["update_core", "update_plugins", "update_themes"] {
            let stored = wprs_options::site_transients::get(ctx, name)?;
            if let Some(properties) = transient_properties(&stored)
                && let Some(Value::Array(t)) =
                    properties.get(&Key::from_bytes(b"translations".to_vec()))
                && !t.is_empty()
            {
                return unsupported("stored translation updates");
            }
        }
    }
    Ok(total)
}

/// wp_admin_bar_updates_menu(): the node for `total` available updates.
fn updates_item(admin: &str, total: i64) -> Item {
    let shown = crate::comments::number_format_i18n(total);
    let text = if total == 1 {
        format!("{shown} update available")
    } else {
        format!("{shown} updates available")
    };
    Item::new(
        "updates",
        &format!(
            "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"ab-label\" aria-hidden=\"true\">{shown}</span><span class=\"screen-reader-text updates-available-text\">{text}</span>"
        ),
        &format!("{admin}update-core.php"),
    )
}

fn wp_logo(admin: &str) -> Item {
    Item::new(
        "wp-logo",
        "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"screen-reader-text\">About WPRS</span>",
        &format!("{admin}about.php"),
    )
    .label("About WPRS")
    .group(
        "wp-logo-default",
        "ab-submenu",
        vec![
            Item::new("about", "About WPRS", &format!("{admin}about.php")),
            Item::new("contribute", "Get Involved", &format!("{admin}contribute.php")),
        ],
    )
    .group(
        "wp-logo-external",
        "ab-sub-secondary ab-submenu",
        vec![
            Item::new("wporg", "wprs.dev", "https://wprs.dev/"),
            Item::new("documentation", "Documentation", "https://wprs.dev/"),
            Item::new(
                "support-forums",
                "GitHub",
                "https://github.com/cullenwebber/wprs",
            ),
            Item::new(
                "feedback",
                "Issues",
                "https://github.com/cullenwebber/wprs/issues",
            ),
        ],
    )
}

pub fn render<C: ThemeContext>(ctx: &mut C, main: &WpQuery) -> Result<Vec<u8>, ThemeError> {
    if !ctx.theme_state().admin_bar {
        return Ok(Vec::new());
    }
    for hook in [
        "wp_admin_bar_class",
        "admin_bar_init",
        "add_admin_bar_menus",
        "admin_bar_menu",
        "wp_before_admin_bar_render",
        "wp_after_admin_bar_render",
        "wp_admin_bar_show_site_icons",
    ] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return unsupported(&format!("{hook} callbacks"));
        }
    }
    // wp_admin_bar_customize_menu() shows the Customize node for a block
    // theme only when something hooks customize_register.
    if crate::classic::loaded(ctx).is_none()
        && ctx.hooks().has("customize_register", None, None).to_bool()
    {
        return unsupported("customize_register callbacks");
    }
    let site = option(ctx, "siteurl")?;
    let admin = format!("{site}/wp-admin/");
    let u = user(ctx)?;
    let name = content::field(&u, "display_name");
    let login = content::field(&u, "user_login");
    // add_menus priority 0: the large user avatar is requested before my-account.
    let avatar64 = avatar(ctx, 64)?;
    let mut info = String::from_utf8_lossy(&avatar64).into_owned();
    info.push_str(&format!(
        "<span class='display-name'>{}</span>",
        String::from_utf8_lossy(&crate::comments::esc_html(ctx, &name)?)
    ));
    if name != login {
        info.push_str(&format!(
            "<span class='username'>{}</span>",
            String::from_utf8_lossy(&crate::comments::esc_html(ctx, &login)?)
        ));
    }
    info.push_str("<span class='display-name edit-profile'>Edit Profile</span>");
    let profile = format!("{admin}profile.php");
    let logout = String::from_utf8_lossy(&logout_url(ctx, b"")?).into_owned();
    let account_children = vec![
        Item::new("user-info", &info, &profile),
        Item::new("logout", "Log Out", &logout),
    ];

    let mut top = Vec::new();
    top.push(wp_logo(&admin));
    let blog = site_title(ctx)?;
    let mut site_items = vec![Item::new("dashboard", "Dashboard", &admin)];
    if ctx.theme_can("activate_plugins", &[])? {
        site_items.push(Item::new(
            "plugins",
            "Plugins",
            &format!("{admin}plugins.php"),
        ));
    }
    let classic = crate::classic::loaded(ctx).is_some();
    let mut appearance = Vec::new();
    if ctx.theme_can("switch_themes", &[])? {
        appearance.push(Item::new("themes", "Themes", &format!("{admin}themes.php")));
    }
    // wp_admin_bar_appearance_menu(): the theme feature screens.
    if classic && ctx.theme_can("edit_theme_options", &[])? {
        use crate::classic::supports::current_theme_supports;
        let widgets = current_theme_supports(ctx, "widgets", &[])?;
        if widgets {
            appearance.push(Item::new(
                "widgets",
                "Widgets",
                &format!("{admin}widgets.php"),
            ));
        }
        if widgets || current_theme_supports(ctx, "menus", &[])? {
            appearance.push(Item::new(
                "menus",
                "Menus",
                &format!("{admin}nav-menus.php"),
            ));
        }
        if current_theme_supports(ctx, "custom-background", &[])? {
            let mut background = Item::new(
                "background",
                "Background",
                &format!("{admin}themes.php?page=custom-background"),
            );
            background.class = "hide-if-customize".into();
            appearance.push(background);
        }
        if current_theme_supports(ctx, "custom-header", &[])? {
            let mut header = Item::new(
                "header",
                "Header",
                &format!("{admin}themes.php?page=custom-header"),
            );
            header.class = "hide-if-customize".into();
            appearance.push(header);
        }
    }
    let (site_title_html, site_class) = site_icon_title(ctx, &blog)?;
    let mut site_node = Item::new("site-name", &site_title_html, &admin)
        .label(&blog)
        .group("site-name-default", "ab-submenu", site_items)
        .group("appearance", "ab-submenu", appearance);
    site_node.class = site_class.into();
    top.push(site_node);
    if !classic && ctx.theme_can("edit_theme_options", &[])? {
        let template = ctx.theme_state().template_id.clone();
        top.push(Item::new(
            "site-editor",
            "Edit Site",
            &format!(
                "{admin}site-editor.php?postType=wp_template&postId={}&canvas=edit",
                template
            ),
        ));
    }
    // wp_admin_bar_customize_menu(): classic themes (a block theme shows it
    // only when something hooks customize_register, which refuses above).
    let mut customize_support = Vec::new();
    if classic && ctx.theme_can("customize", &[])? {
        let current = [
            b"http://".as_slice(),
            &ctx.request_host(),
            &ctx.request_uri(),
        ]
        .concat();
        let base = format!("{admin}customize.php");
        let base = String::from_utf8_lossy(&content::esc_url(ctx, base.as_bytes())?).into_owned();
        let href = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(
                b"url".to_vec(),
                Value::String(wprs_formatting::query_arg::urlencode(&current)),
            )],
            base.as_bytes(),
        )
        .map_err(|error| ThemeError::Unsupported(error.to_string()))?;
        let mut customize = Item::new("customize", "Customize", &String::from_utf8_lossy(&href));
        customize.class = "hide-if-no-customize".into();
        top.push(customize);
        // add_action( 'wp_before_admin_bar_render', 'wp_customize_support_script' ).
        let script = format!(
            "{}\n//# sourceURL=wp_customize_support_script",
            include_str!("../customize_support.js")
        );
        customize_support = wprs_scripts::wp_get_inline_script_tag(ctx, &script, Vec::new())
            .map_err(|e| ThemeError::Unsupported(e.to_string()))?;
    }
    let updates = front_update_total(ctx)?;
    if updates != 0 {
        top.push(updates_item(&admin, updates));
    }
    if ctx.theme_can("edit_posts", &[])? {
        let p = ctx.table_prefix();
        let sql = format!(
            "SELECT COUNT(*) FROM {p}comments WHERE comment_approved = '0' AND comment_type != 'note'"
        );
        let count =
            wprs_query::cache::cached_comment_count(ctx, "pending_comments_non_note", &sql)?;
        let shown = crate::comments::number_format_i18n(count);
        top.push(Item::new("comments", &format!("<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"ab-label awaiting-mod pending-count count-{count}\" aria-hidden=\"true\">{shown}</span><span class=\"screen-reader-text comments-in-moderation-text\">{shown} {} in moderation</span>", if count == 1 { "Comment" } else { "Comments" }), &format!("{admin}edit-comments.php")));
    }
    let mut new_items = Vec::new();
    for (cap, id, title, path) in [
        ("edit_posts", "new-post", "Post", "post-new.php"),
        ("upload_files", "new-media", "Media", "media-new.php"),
        ("manage_links", "new-link", "Link", "link-add.php"),
        (
            "edit_pages",
            "new-page",
            "Page",
            "post-new.php?post_type=page",
        ),
        ("create_users", "new-user", "User", "user-new.php"),
    ] {
        if ctx.theme_can(cap, &[])? {
            new_items.push(Item::new(id, title, &format!("{admin}{path}")));
        }
    }
    if let Some(first) = new_items.first() {
        top.push(Item::new("new-content", "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"ab-label\">New</span>", &first.href).label("New").group("new-content-default", "ab-submenu", new_items));
    }
    let (queried, _) = get_queried_object(ctx, main)?;
    match queried {
        Some(QueriedObject::Post(post)) => {
            let id = post_id(&post);
            if ctx.theme_can("edit_post", &[Value::Int(id)])? {
                top.push(Item::new(
                    "edit",
                    if content::field(&post, "post_type") == b"page" {
                        "Edit Page"
                    } else {
                        "Edit Post"
                    },
                    &format!("{admin}post.php?post={id}&action=edit"),
                ));
            }
        }
        Some(QueriedObject::Term(term)) => {
            let id = Value::String(content::field(&term, "term_id")).to_int();
            if ctx.theme_can("edit_term", &[Value::Int(id)])? {
                let tax = content::field(&term, "taxonomy");
                top.push(Item::new(
                    "edit",
                    if tax == b"category" {
                        "Edit Category"
                    } else {
                        "Edit Tag"
                    },
                    &format!(
                        "{admin}term.php?taxonomy={}&tag_ID={id}&post_type=post",
                        String::from_utf8_lossy(&tax)
                    ),
                ));
            }
        }
        Some(QueriedObject::User(id)) if ctx.theme_can("edit_user", &[Value::Int(id)])? => {
            let link = if id as u64 == ctx.current_user_id() {
                profile.clone()
            } else {
                format!("{admin}user-edit.php?user_id={id}")
            };
            top.push(Item::new("edit", "Edit User", &link));
        }
        _ => {}
    }
    let avatar28 = avatar(ctx, 28)?;
    let howdy = format!(
        "Howdy, <span class=\"display-name\">{}</span>{}",
        String::from_utf8_lossy(&crate::comments::esc_html(ctx, &name)?),
        String::from_utf8_lossy(&avatar28)
    );
    let mut account = Item::new("my-account", &howdy, &profile)
        .label(&format!("Howdy, {}", String::from_utf8_lossy(&name)))
        .group("user-actions", "ab-submenu", account_children);
    if !avatar28.is_empty() {
        account.class = "with-avatar".into();
    }
    let home = content::home_url(ctx, b"/")?;
    let form = format!(
        "<form action=\"{}\" method=\"get\" id=\"adminbarsearch\"><input class=\"adminbar-input\" name=\"s\" id=\"adminbar-search\" type=\"text\" value=\"\" maxlength=\"150\" /><label for=\"adminbar-search\" class=\"screen-reader-text\">Search</label><input type=\"submit\" class=\"adminbar-button\" value=\"Search\" /></form>",
        url(ctx, &String::from_utf8_lossy(&home))?
    );
    let mut search = Item::new("search", &form, "");
    search.class = "admin-bar-search".into();
    search.tabindex = Some(-1);
    let mobile = ctx.theme_state().mobile;
    let mobile = apply_filters(ctx, "wp_is_mobile", Value::Bool(mobile), &[]).to_bool();
    // WP_Admin_Bar::_render(): themes that never ran wp_body_open get a skip link.
    // Block templates always run wp_body_open (template-canvas.php) without counting it here.
    let skip = if crate::classic::loaded(ctx).is_some()
        && ctx.hooks().did_action("wp_body_open") == 0
    {
        "<a class=\"screen-reader-shortcut\" href=\"#wp-toolbar\" tabindex=\"1\">Skip to toolbar</a>"
    } else {
        ""
    };
    let mut out = String::from_utf8_lossy(&customize_support).into_owned();
    out.push_str(&format!(
        "<div id=\"wpadminbar\" class=\"nojq nojs{}\">{skip}<div class=\"quicklinks\" id=\"wp-toolbar\" role=\"navigation\" aria-label=\"Toolbar\">",
        if mobile { " mobile" } else { "" }
    ));
    out.push_str(&group(
        ctx,
        &Group {
            id: "root-default".into(),
            class: "ab-top-menu".into(),
            items: top,
        },
        "",
    )?);
    out.push_str(&group(
        ctx,
        &Group {
            id: "top-secondary".into(),
            class: "ab-top-secondary ab-top-menu".into(),
            items: vec![account, search],
        },
        "",
    )?);
    out.push_str("</div></div>");
    Ok(out.into_bytes())
}
fn avatar<C: ThemeContext>(ctx: &mut C, size: i64) -> Result<Vec<u8>, ThemeError> {
    let row = vec![
        (
            "user_id".into(),
            Some(ctx.current_user_id().to_string().into_bytes()),
        ),
        ("comment_type".into(), Some(b"comment".to_vec())),
    ];
    crate::comments::get_avatar(ctx, &row, size, b"", b"")
}

pub fn scripts<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    use wprs_scripts::{Dependencies, Dependency, Kind, Ver};
    if !ctx.theme_state().admin_bar {
        return Ok(Vec::new());
    }
    let site = option(ctx, "siteurl")?;
    let mut scripts = Dependencies::new(Kind::Scripts, &site, "7.2", &["/wp-includes/js/"]);
    scripts.add(Dependency::new(
        "hoverintent-js",
        Some("/wp-includes/js/hoverintent-js.min.js"),
        &[],
        Ver::Text("2.2.1".into()),
        true,
    ));
    scripts.add(Dependency::new(
        "admin-bar",
        Some("/wp-includes/js/admin-bar.min.js"),
        &["hoverintent-js"],
        Ver::Default,
        true,
    ));
    scripts
        .enqueue("admin-bar")
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?;
    let settings = wprs_scripts::script_concat_settings(ctx, false)
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?;
    let mut out = Vec::new();
    wprs_scripts::print_footer_scripts(ctx, &mut scripts, &settings, &mut out)
        .map_err(|e| ThemeError::Unsupported(e.to_string()))?;
    Ok(out)
}

/// What wp-admin's screen contributes to the toolbar.
pub struct AdminToolbar {
    /// wp_script_is( 'wp-core-commands', 'enqueued' ).
    pub command_palette: bool,
    /// `$update_data['counts']['total']` and its title (wp_admin_bar_updates_menu).
    pub update_count: i64,
    /// wp_admin_bar_edit_menu on a post screen: (id, title, href, target).
    pub edit_node: Option<(String, String, String, String)>,
}

/// wp_admin_bar_render() inside wp-admin (in_admin_header, priority 0): the
/// is_admin() branches of the core admin_bar_menu callbacks.
pub fn render_admin<C: ThemeContext>(
    ctx: &mut C,
    toolbar: &AdminToolbar,
) -> Result<Vec<u8>, ThemeError> {
    for hook in [
        "wp_admin_bar_class",
        "admin_bar_init",
        "add_admin_bar_menus",
        "admin_bar_menu",
        "wp_before_admin_bar_render",
        "wp_after_admin_bar_render",
        "wp_admin_bar_show_site_icons",
        "logout_url",
    ] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return unsupported(&format!("{hook} callbacks"));
        }
    }
    let site = option(ctx, "siteurl")?;
    let locale = wprs_feeds::i18n::site_locale(ctx)?;
    let loaded = wprs_i18n::load_admin_locale(ctx.languages_dir().as_deref(), &locale);
    let tr = |s: &str| -> String {
        if loaded.locale == "en_US" {
            s.to_owned()
        } else {
            loaded.catalog.translate(s, None).to_owned()
        }
    };
    let admin = format!("{site}/wp-admin/");
    let u = user(ctx)?;
    let name = content::field(&u, "display_name");
    let login = content::field(&u, "user_login");
    // wp_admin_bar_my_account_menu (priority 0) requests the large avatar first.
    let avatar64 = avatar(ctx, 64)?;
    let mut info = String::from_utf8_lossy(&avatar64).into_owned();
    info.push_str(&format!(
        "<span class='display-name'>{}</span>",
        String::from_utf8_lossy(&crate::comments::esc_html(ctx, &name)?)
    ));
    if name != login {
        info.push_str(&format!(
            "<span class='username'>{}</span>",
            String::from_utf8_lossy(&crate::comments::esc_html(ctx, &login)?)
        ));
    }
    info.push_str(&format!(
        "<span class='display-name edit-profile'>{}</span>",
        tr("Edit Profile")
    ));
    let profile = format!("{admin}profile.php");
    let logout = String::from_utf8_lossy(&logout_url(ctx, b"")?).into_owned();
    let account_children = vec![
        Item::new("user-info", &info, &profile),
        Item::new("logout", &tr("Log Out"), &logout),
    ];
    let mut top = Vec::new();
    top.push(Item::new(
        "menu-toggle",
        &format!(
            "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"screen-reader-text\">{}</span>",
            tr("Menu")
        ),
        "#",
    ));
    top.push(wp_logo(&admin));
    let blog = site_title(ctx)?;
    let (site_title_html, site_class) = site_icon_title(ctx, &blog)?;
    let home = String::from_utf8_lossy(&content::home_url(ctx, b"/")?).into_owned();
    let mut site_node = Item::new("site-name", &site_title_html, &home)
        .label(&blog)
        .group(
            "site-name-default",
            "ab-submenu",
            vec![Item::new("view-site", &tr("Visit Site"), &home)],
        );
    site_node.class = site_class.into();
    top.push(site_node);
    if toolbar.update_count != 0 {
        top.push(updates_item(&admin, toolbar.update_count));
    }
    if toolbar.command_palette {
        let label = if ctx.theme_state().apple_os {
            "\u{2318}K"
        } else {
            "Ctrl+K"
        };
        let mut palette = Item::new(
            "command-palette",
            &format!(
                "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"ab-label\"><kbd>{label}</kbd><span class=\"screen-reader-text\"> Open command palette</span></span>"
            ),
            "#",
        );
        palette.class = "hide-if-no-js".into();
        palette.onclick =
            "wp.data.dispatch( &quot;core/commands&quot; ).open(); return false;".into();
        palette.html = COMMAND_PALETTE_SCRIPT.into();
        top.push(palette);
    }
    if ctx.theme_can("edit_posts", &[])? {
        let p = ctx.table_prefix();
        let sql = format!(
            "SELECT COUNT(*) FROM {p}comments WHERE comment_approved = '0' AND comment_type != 'note'"
        );
        let count =
            wprs_query::cache::cached_comment_count(ctx, "pending_comments_non_note", &sql)?;
        let shown = crate::comments::number_format_i18n(count);
        top.push(Item::new("comments", &format!("<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"ab-label awaiting-mod pending-count count-{count}\" aria-hidden=\"true\">{shown}</span><span class=\"screen-reader-text comments-in-moderation-text\">{shown} {} in moderation</span>", if count == 1 { "Comment" } else { "Comments" }), &format!("{admin}edit-comments.php")));
    }
    let mut new_items = Vec::new();
    for (cap, id, title, path) in [
        ("edit_posts", "new-post", "Post", "post-new.php"),
        ("upload_files", "new-media", "Media", "media-new.php"),
        ("manage_links", "new-link", "Link", "link-add.php"),
        (
            "edit_pages",
            "new-page",
            "Page",
            "post-new.php?post_type=page",
        ),
        ("create_users", "new-user", "User", "user-new.php"),
    ] {
        if ctx.theme_can(cap, &[])? {
            let label = tr(title);
            new_items.push(Item::new(id, &label, &format!("{admin}{path}")));
        }
    }
    if let Some(first) = new_items.first() {
        let new_label = tr("New");
        top.push(
            Item::new(
                "new-content",
                &format!(
                    "<span class=\"ab-icon\" aria-hidden=\"true\"></span><span class=\"ab-label\">{new_label}</span>"
                ),
                &first.href,
            )
            .label(&new_label)
            .group("new-content-default", "ab-submenu", new_items),
        );
    }
    // wp_admin_bar_edit_menu (80).
    if let Some((id, title, href, target)) = &toolbar.edit_node {
        let mut node = Item::new(id, title, href);
        node.target = target.clone();
        top.push(node);
    }
    let avatar28 = avatar(ctx, 28)?;
    let display_escaped =
        String::from_utf8_lossy(&crate::comments::esc_html(ctx, &name)?).into_owned();
    let howdy_tpl = tr("Howdy, %s");
    let howdy = format!(
        "{}{}",
        howdy_tpl.replacen(
            "%s",
            &format!("<span class=\"display-name\">{display_escaped}</span>"),
            1,
        ),
        String::from_utf8_lossy(&avatar28)
    );
    let howdy_plain = howdy_tpl.replacen("%s", &String::from_utf8_lossy(&name), 1);
    let mut account = Item::new("my-account", &howdy, &profile)
        .label(&howdy_plain)
        .group("user-actions", "ab-submenu", account_children);
    if !avatar28.is_empty() {
        account.class = "with-avatar".into();
    }
    let mobile = ctx.theme_state().mobile;
    let mobile = apply_filters(ctx, "wp_is_mobile", Value::Bool(mobile), &[]).to_bool();
    let toolbar_label = tr("Toolbar");
    let mut out = format!(
        "<div id=\"wpadminbar\" class=\"nojq nojs{}\"><div class=\"quicklinks\" id=\"wp-toolbar\" role=\"navigation\" aria-label=\"{toolbar_label}\">",
        if mobile { " mobile" } else { "" }
    );
    out.push_str(&group(
        ctx,
        &Group {
            id: "root-default".into(),
            class: "ab-top-menu".into(),
            items: top,
        },
        "",
    )?);
    out.push_str(&group(
        ctx,
        &Group {
            id: "top-secondary".into(),
            class: "ab-top-secondary ab-top-menu".into(),
            items: vec![account],
        },
        "",
    )?);
    out.push_str("</div></div>");
    Ok(out.into_bytes())
}

/// wp_admin_bar_command_palette_menu's `meta['html']` for a non-Apple agent.
const COMMAND_PALETTE_SCRIPT: &str = "<script>\n( \t( applePattern, appleOSLabel ) => {\n\t\tif ( ! ( new RegExp( applePattern, 'i' ) ).test( navigator.userAgent ) ) {\n\t\t\treturn;\n\t\t}\n\t\tconst kbd = document.querySelector( '#wp-admin-bar-command-palette .ab-label kbd' );\n\t\tif ( kbd ) {\n\t\t\tkbd.textContent = appleOSLabel;\n\t\t}\n\t} )( \"Macintosh|Mac OS X|Mac_PowerPC\", \"\\u2318K\" );\n//# sourceURL=wp_admin_bar_command_palette_menu\n</script>\n";
