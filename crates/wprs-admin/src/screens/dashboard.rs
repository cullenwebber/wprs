//! wp-admin/index.php and wp-admin/includes/dashboard.php: the Dashboard
//! screen with its core widgets.
use super::page::{Admin, esc_attr, esc_html, lossy, nonce, option, option_bytes, user_meta};
use super::{Result, require_unhooked, text};
use crate::Ctx;
use chrono::{Datelike, Duration};
use wprs_php::Value;
use wprs_query::{QueryContext as _, Row};
use wprs_theme::ThemeContext;

const WELCOME_PANEL: &str = include_str!("templates/welcome_panel.html");
const SITE_HEALTH: &str = include_str!("templates/site_health.html");
const EVENTS: &str = include_str!("templates/events.html");
const COMMENT_REPLY: &str = include_str!("templates/comment_reply.html");
pub const COMMUNITY_TEMPLATES: &str = include_str!("templates/community_templates.html");
pub const EDITOR_JS: &str = include_str!("templates/editor_js.html");
pub const LINK_DIALOG: &str = include_str!("templates/link_dialog.html");

fn field(row: &Row, name: &str) -> Vec<u8> {
    wprs_feeds::content::field(row, name)
}
fn int(bytes: &[u8]) -> i64 {
    text(bytes).to_int()
}

/// A registered dashboard meta box.
pub struct Widget {
    id: String,
    title: String,
    side: bool,
}

/// Fills `{site}` and `{nonce:action}` placeholders of a copied template.
pub fn fill(ctx: &mut Ctx, template: &str) -> Result<String> {
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let mut out = template.replace("{site}", &site);
    while let Some(at) = out.find("{nonce:") {
        let end = out[at..]
            .find('}')
            .ok_or("unterminated nonce placeholder")?
            + at;
        let action = out[at + 7..end].to_string();
        let value = nonce(ctx, &action)?;
        out.replace_range(at..=end, &value);
    }
    Ok(out)
}

/// index.php before admin-header.php: wp_dashboard_setup(), the screen's
/// scripts, help tabs and sidebar. Returns the registered widgets.
fn setup(ctx: &mut Ctx, admin: &mut Admin) -> Result<Vec<Widget>> {
    for hook in [
        "wp_dashboard_setup",
        "wp_dashboard_widgets",
        "do_meta_boxes",
        "dashboard_glance_items",
        "rightnow_end",
        "dashboard_recent_posts_query_args",
        "dashboard_recent_drafts_query_args",
        "comment_row_actions",
        "comment_class",
        "enter_title_here",
        "privacy_on_link_title",
        "privacy_on_link_text",
        "update_right_now_text",
        "welcome_panel",
        "comment_excerpt_length",
        "get_comment_excerpt",
        "get_comment_author_link",
        "comment_author_link_rel",
        "wp_comment_reply",
        "default_hidden_meta_boxes",
        "hidden_meta_boxes",
        "admin_email_remind_interval",
        "wp_editor_settings",
        "quicktags_settings",
        "the_editor",
        "the_editor_content",
        "wp_editor_expand",
        "comment_status_links",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let mut widgets = Vec::new();
    // Browser and PHP version nags query wordpress.org: removed (SPEC §6.21).
    if admin.can(ctx, "view_site_health_checks")? {
        // WP_Site_Health::maybe_create_scheduled_event().
        if super::cron::next_scheduled(ctx, "wp_site_health_scheduled_check")?.is_none() {
            super::cron::schedule_event_at(
                ctx,
                86_400,
                "weekly",
                "wp_site_health_scheduled_check",
            )?;
        }
        admin.enqueue_style("site-health")?;
        admin.enqueue_script("site-health")?;
        widgets.push(Widget {
            id: "dashboard_site_health".into(),
            title: "Site Health Status".into(),
            side: false,
        });
    }
    if admin.can(ctx, "edit_posts")? {
        widgets.push(Widget {
            id: "dashboard_right_now".into(),
            title: "At a Glance".into(),
            side: false,
        });
    }
    widgets.push(Widget {
        id: "dashboard_activity".into(),
        title: "Activity".into(),
        side: false,
    });
    if admin.can(ctx, "edit_posts")? {
        widgets.push(Widget {
            id: "dashboard_quick_press".into(),
            title: "<span class=\"hide-if-no-js\">Quick Draft</span> <span class=\"hide-if-js\">Your Recent Drafts</span>".into(),
            side: true,
        });
    }
    // wp_dashboard_setup: widgets added by active compiled-in plugins
    // (wp_add_dashboard_widget) land in the normal column after the core ones.
    let plugin_widgets = ctx.plugin_extensions.dashboard_widgets.clone();
    for widget in plugin_widgets {
        if admin.can(ctx, &widget.capability)? {
            widgets.push(Widget {
                id: widget.id.clone(),
                title: widget.title.clone(),
                side: false,
            });
        }
    }
    widgets.push(Widget {
        id: "dashboard_primary".into(),
        title: "WPRS Events and News".into(),
        side: true,
    });
    admin.enqueue_script("dashboard")?;
    if admin.can(ctx, "install_plugins")? {
        admin.enqueue_script("plugin-install")?;
        admin.enqueue_script("updates")?;
    }
    if admin.can(ctx, "upload_files")? {
        admin.enqueue_script("media-upload")?;
    }
    // add_thickbox().
    admin.enqueue_script("thickbox")?;
    admin.enqueue_style("thickbox")?;
    if ctx.theme_state().mobile {
        admin.enqueue_script("jquery-touch-punch")?;
    }
    admin.title = "Dashboard".into();
    admin.parent_file = "index.php".into();
    admin.screen.add_help(("overview".into(), "Overview".into(), "<p>Welcome to your WPRS Dashboard!</p><p>The Dashboard is the first place you will come to every time you log into your site. It is where you will find all your WPRS tools. If you need help, just click the &#8220;Help&#8221; tab above the screen title.</p>".into()));
    admin.screen.add_help(("help-navigation".into(), "Navigation".into(), "<p>The left-hand navigation menu provides links to all of the WPRS administration screens, with submenu items displayed on hover. You can minimize this menu to a narrow icon strip by clicking on the Collapse Menu arrow at the bottom.</p><p>Links in the Toolbar at the top of the screen connect your dashboard and the front end of your site, and provide access to your profile and helpful WPRS information.</p>".into()));
    admin.screen.add_help(("help-layout".into(), "Layout".into(), "<p>You can use the following controls to arrange your Dashboard screen to suit your workflow. This is true on most other administration screens as well.</p><p><strong>Screen Options</strong> &mdash; Use the Screen Options tab to choose which Dashboard boxes to show.</p><p><strong>Drag and Drop</strong> &mdash; To rearrange the boxes, drag and drop by clicking on the title bar of the selected box and releasing when you see a gray dotted-line rectangle appear in the location you want to place the box.</p><p><strong>Box Controls</strong> &mdash; Click the title bar of the box to expand or collapse it. Some boxes added by plugins may have configurable content, and will show a &#8220;Configure&#8221; link in the title bar if you hover over it.</p>".into()));
    let mut help = String::from("<p>The boxes on your Dashboard screen are:</p>");
    if admin.can(ctx, "edit_theme_options")? {
        help.push_str("<p><strong>Welcome</strong> &mdash; Shows links for some of the most common tasks when setting up a new site.</p>");
    }
    if admin.can(ctx, "view_site_health_checks")? {
        help.push_str("<p><strong>Site Health Status</strong> &mdash; Informs you of any potential issues that should be addressed to improve the performance or security of your website.</p>");
    }
    if admin.can(ctx, "edit_posts")? {
        help.push_str("<p><strong>At a Glance</strong> &mdash; Displays a summary of the content on your site and identifies which theme and version of WPRS you are using.</p>");
    }
    help.push_str("<p><strong>Activity</strong> &mdash; Shows the upcoming scheduled posts, recently published posts, and the most recent comments on your posts and allows you to moderate them.</p>");
    if admin.can(ctx, "edit_posts")? {
        help.push_str("<p><strong>Quick Draft</strong> &mdash; Allows you to create a new post and save it as a draft. Also displays links to the 3 most recent draft posts you've started.</p>");
    }
    help.push_str("<p><strong>WPRS Events and News</strong> &mdash; Upcoming events near you as well as the latest news from the official WPRS project and the <a href=\"https://wprs.dev/\">WPRS Planet</a>.</p>");
    admin
        .screen
        .add_help(("help-content".into(), "Content".into(), help));
    admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wprs.dev/\">Documentation on Dashboard</a></p><p><a href=\"https://wprs.dev/\">Support forums</a></p><p><a href=\"https://wprs.dev/\">Version 7.2</a></p>".into());
    Ok(widgets)
}

/// The Dashboard's meta box preferences for the Screen Options tab.
pub fn screen_options(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    let widgets = admin.dashboard_widgets.clone();
    let hidden = hidden_meta_boxes(ctx, admin)?;
    let mut out = String::from(
        "\t\t<fieldset class=\"metabox-prefs\">\n\t\t<legend>Screen elements</legend>\n\t\t<p>\n\t\t\tSome screen elements can be shown or hidden by using the checkboxes.\t\t\tExpand or collapse the elements by clicking on their headings, and arrange them by dragging their headings or by clicking on the up and down arrows.\t\t</p>\n\t\t<div class=\"metabox-prefs-container\">\n\t\t",
    );
    // meta_box_prefs(): contexts in registration order, then priorities.
    for side in [false, true] {
        for (id, title) in widgets
            .iter()
            .filter(|(_, _, s)| *s == side)
            .map(|(i, t, _)| (i, t))
        {
            let checked = if hidden.contains(id) {
                ""
            } else {
                " checked='checked'"
            };
            out.push_str(&format!(
                "<label for=\"{id}-hide\"><input class=\"hide-postbox-tog\" name=\"{id}-hide\" type=\"checkbox\" id=\"{id}-hide\" value=\"{id}\" {checked} />{title}</label>"
            ));
        }
    }
    if admin.can(ctx, "edit_theme_options")? {
        let shown = welcome_checked(ctx, admin)?;
        out.push_str(&format!(
            "<label for=\"wp_welcome_panel-hide\"><input type=\"checkbox\" id=\"wp_welcome_panel-hide\"{} />Welcome</label>\n",
            if shown { " checked='checked'" } else { "" }
        ));
    }
    out.push_str("\t\t</div>\n\t\t</fieldset>\n\t\t");
    Ok(out)
}

/// wp_welcome_panel()'s non-block-theme columns: the Customizer and the
/// block themes link.
fn classic_welcome_columns(ctx: &mut Ctx, admin: &mut Admin, panel: String) -> Result<String> {
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let block_customize = format!(
        "\t\t\t\t\t\t\t<h3>Customize your entire site with block themes</h3>\n\t\t\t\t<p>Design everything on your site &#8212; from the header down to the footer, all using blocks and patterns.</p>\n\t\t\t\t<a href=\"{site}/wp-admin/site-editor.php\">Open site editor</a>\n\t\t\t\t\t\t"
    );
    let customize_link = if admin.can(ctx, "customize")? {
        format!(
            "\t\t\t\t\t<a class=\"load-customize hide-if-no-customize\" href=\"{site}/wp-admin/customize.php\">Open the Customizer</a>\n\t\t\t\t"
        )
    } else {
        String::new()
    };
    let classic_customize = format!(
        "\t\t\t\t<h3>Start Customizing</h3>\n\t\t\t\t<p>Configure your site&#8217;s logo, header, menus, and more in the Customizer.</p>\n\t\t\t\t{customize_link}\t\t\t"
    );
    let block_styles = format!(
        "\t\t\t\t\t\t\t<h3>Switch up your site&#8217;s look & feel with Styles</h3>\n\t\t\t\t<p>Tweak your site, or give it a whole new look! Get creative &#8212; how about a new color palette or font?</p>\n\t\t\t\t<a href=\"{site}/wp-admin/site-editor.php?p=%2Fstyles\">Edit styles</a>\n\t\t\t\t\t\t"
    );
    let classic_styles = "\t\t\t\t<h3>Discover a new way to build your site.</h3>\n\t\t\t\t<p>There is a new kind of WPRS theme, called a block theme, that lets you build the site you&#8217;ve always wanted &#8212; with blocks and styles.</p>\n\t\t\t\t<a href=\"https://wprs.dev/\">Learn about block themes</a>\n\t\t\t";
    Ok(panel
        .replace(&block_customize, &classic_customize)
        .replace(&block_styles, classic_styles))
}

/// Handle `?welcome=0` / `?welcome=1` on `index.php` (`WP_Screen::render_screen_options()`).
pub fn set_welcome_panel(ctx: &mut Ctx, admin: &mut Admin, show: bool) -> Result<()> {
    if admin.can(ctx, "edit_theme_options")? {
        wprs_model::meta::update(
            ctx,
            wprs_model::meta::MetaType::User,
            admin.user_id,
            b"show_welcome_panel",
            Value::Int(i64::from(show)),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// `(int) get_user_meta( $id, 'show_welcome_panel', true )` with the
/// admin-email rule for the value 2.
fn welcome_checked(ctx: &mut Ctx, admin: &Admin) -> Result<bool> {
    let value = user_meta(ctx, admin.user_id, "show_welcome_panel")?.map_or(0, |v| v.to_int());
    if value == 2 {
        let email = user_email(ctx, admin.user_id)?;
        return Ok(email == option_bytes(ctx, "admin_email")?);
    }
    Ok(value != 0)
}

fn user_email(ctx: &mut Ctx, user_id: u64) -> Result<Vec<u8>> {
    let p = ctx.table_prefix();
    Ok(ctx
        .query_column(&format!(
            "SELECT user_email FROM {p}users WHERE ID = {user_id} LIMIT 1"
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .unwrap_or_default())
}

/// get_hidden_meta_boxes() for the dashboard.
fn hidden_meta_boxes(ctx: &mut Ctx, admin: &Admin) -> Result<Vec<String>> {
    match super::page::user_option(ctx, admin.user_id, "metaboxhidden_dashboard")? {
        Value::Array(hidden) => Ok(hidden
            .iter()
            .map(|(_, v)| {
                lossy(&match v {
                    Value::String(s) => s.clone(),
                    other => other.to_int().to_string().into_bytes(),
                })
            })
            .collect()),
        _ => Ok(Vec::new()),
    }
}

/// wp-admin/index.php: everything between admin-header.php and admin-footer.php.
pub fn render(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    let widgets = std::mem::take(&mut admin.pending_widgets);
    let mut out = String::with_capacity(32 * 1024);
    out.push_str("<div class=\"wrap\">\n\t<h1>Dashboard</h1>\n\n\t");
    out.push_str(&remind_later_notice(ctx)?);
    out.push_str("\n\n");
    if admin.can(ctx, "edit_theme_options")? {
        let hide = !welcome_checked(ctx, admin)?;
        let classes = if hide {
            "welcome-panel hidden"
        } else {
            "welcome-panel"
        };
        let nonce = nonce(ctx, "welcome-panel-nonce")?;
        let close = esc_url_admin(ctx, &format!("?welcome=0&welcomepanelnonce={nonce}"))?;
        out.push_str(&format!("\t<div id=\"welcome-panel\" class=\"{classes}\">\n\t\t<input type=\"hidden\" id=\"welcomepanelnonce\" name=\"welcomepanelnonce\" value=\"{nonce}\" />\t\t<a class=\"welcome-panel-close\" href=\"{close}\" aria-label=\"Dismiss the welcome panel\">Dismiss</a>\n\t\t\t"));
        let mut panel = fill(ctx, WELCOME_PANEL)?;
        if wprs_theme::classic::loaded(ctx).is_some() {
            panel = classic_welcome_columns(ctx, admin, panel)?;
        }
        out.push_str(&panel);
        out.push_str("\t</div>\n\t\t</div>\n");
    }
    out.push_str("\n\t<div id=\"dashboard-widgets-wrap\">\n\t<div id=\"dashboard-widgets\" class=\"metabox-holder\">\n");
    let hidden = hidden_meta_boxes(ctx, admin)?;
    let closed = match super::page::user_option(ctx, admin.user_id, "closedpostboxes_dashboard")? {
        Value::Array(a) => a
            .iter()
            .map(|(_, v)| match v {
                Value::String(s) => lossy(s),
                _ => String::new(),
            })
            .collect(),
        _ => Vec::new(),
    };
    let boxes = sorted_boxes(ctx, admin, &widgets)?;
    for (index, context) in ["normal", "side", "column3", "column4"].iter().enumerate() {
        out.push_str(&format!(
            "\t<div id=\"postbox-container-{}\" class=\"postbox-container\">\n\t<div id=\"{context}-sortables\" class=\"meta-box-sortables\">",
            index + 1
        ));
        for priority in ["sorted", "core"] {
            let ids: Vec<Option<usize>> = boxes
                .iter()
                .filter(|b| b.context == *context && b.priority == priority)
                .map(|b| b.widget)
                .collect();
            // A box moved without a known title is skipped.
            for widget in ids.into_iter().flatten() {
                let widget = &widgets[widget];
                let content = match widget.id.as_str() {
                    "dashboard_site_health" => site_health(ctx)?,
                    "dashboard_right_now" => right_now(ctx, admin)?,
                    "dashboard_activity" => activity(ctx, admin)?,
                    "dashboard_quick_press" => quick_press(ctx, admin)?,
                    "dashboard_primary" => {
                        let loading = "<p class=\"widget-loading hide-if-no-js\">Loading&hellip;</p><div class=\"notice notice-error inline hide-if-js\"><p>This widget requires JavaScript.</p></div>";
                        let feeds = primary_feeds(ctx, false)?;
                        fill(ctx, EVENTS)?.replace(loading, &feeds)
                    }
                    other => match ctx
                        .plugin_extensions
                        .dashboard_widgets
                        .iter()
                        .find(|w| w.id == other)
                        .cloned()
                    {
                        Some(plugin) => (plugin.render)(ctx),
                        None => String::new(),
                    },
                };
                out.push_str(&postbox(
                    widget,
                    hidden.contains(&widget.id),
                    closed.contains(&widget.id),
                    &content,
                ));
            }
        }
        out.push_str("</div>\t</div>\n");
    }
    out.push_str("</div>\n\n\t");
    let closed_nonce = nonce(ctx, "closedpostboxes")?;
    let order_nonce = nonce(ctx, "meta-box-order")?;
    out.push_str(&format!("<input type=\"hidden\" id=\"closedpostboxesnonce\" name=\"closedpostboxesnonce\" value=\"{closed_nonce}\" /><input type=\"hidden\" id=\"meta-box-order-nonce\" name=\"meta-box-order-nonce\" value=\"{order_nonce}\" />\t</div><!-- dashboard-widgets-wrap -->\n\n</div><!-- wrap -->\n\n\n"));
    // wp_print_community_events_templates().
    out.push_str(COMMUNITY_TEMPLATES);
    Ok(out)
}

/// One `$wp_meta_boxes['dashboard'][ $context ][ $priority ][ $id ]` entry;
/// `widget` is None where add_meta_box() stored a null title.
struct Slot {
    context: String,
    priority: &'static str,
    id: String,
    widget: Option<usize>,
}

/// The dashboard's meta boxes after do_meta_boxes() applied the user's
/// `meta-box-order_dashboard`: each listed ID goes through add_meta_box(
/// $id, null, null, $screen, $context, 'sorted' ). Slots keep PHP's array
/// order: contexts and priorities are rendered in fixed orders, and within a
/// priority the insertion order holds (an existing key keeps its place).
fn sorted_boxes(ctx: &mut Ctx, admin: &Admin, widgets: &[Widget]) -> Result<Vec<Slot>> {
    let mut slots: Vec<Slot> = widgets
        .iter()
        .enumerate()
        .map(|(i, w)| Slot {
            context: if w.side { "side" } else { "normal" }.to_string(),
            priority: "core",
            id: w.id.to_string(),
            widget: Some(i),
        })
        .collect();
    let sorted = super::page::user_option(ctx, admin.user_id, "meta-box-order_dashboard")?;
    if !sorted.to_bool() {
        return Ok(slots);
    }
    let Value::Array(sorted) = sorted else {
        // foreach over a scalar only warns.
        return Ok(slots);
    };
    for (context, ids) in sorted.iter() {
        let context = match context {
            wprs_php::Key::String(c) => lossy(c),
            wprs_php::Key::Int(n) => n.to_string(),
        };
        let Value::String(ids) = ids else {
            continue;
        };
        for id in ids.split(|b| *b == b',') {
            if id.is_empty() || id == b"0" || id == b"dashboard_browser_nag" {
                continue;
            }
            let id = lossy(id);
            // add_meta_box(): search the high/core/default/low priorities of
            // every context (not 'sorted'), take the box's title and
            // callback, and remove it there.
            let mut widget = None;
            if let Some(at) = slots
                .iter()
                .position(|s| s.priority == "core" && s.id == id)
            {
                widget = slots.remove(at).widget;
            }
            match slots
                .iter_mut()
                .find(|s| s.priority == "sorted" && s.context == context && s.id == id)
            {
                Some(slot) => slot.widget = widget,
                None => slots.push(Slot {
                    context: context.clone(),
                    priority: "sorted",
                    id,
                    widget,
                }),
            }
        }
    }
    Ok(slots)
}

fn esc_url_admin(ctx: &mut Ctx, path: &str) -> Result<String> {
    let url = crate::login::admin_url(ctx, path, "admin")?;
    super::page::esc_url(ctx, &url)
}

/// do_meta_boxes() markup for one box.
fn postbox(widget: &Widget, hidden: bool, closed: bool, content: &str) -> String {
    postbox_markup(&widget.id, &widget.title, hidden, closed, content)
}

/// do_meta_boxes() markup for one box with this id and title.
pub fn postbox_markup(id: &str, title: &str, hidden: bool, closed: bool, content: &str) -> String {
    let label = wprs_php::tags::strip_tags(title.as_bytes());
    let label = lossy(&label).replace('"', "&quot;");
    let mut out = format!(
        "<div id=\"{id}\" class=\"postbox {}{}\"  role=\"region\" aria-label=\"{label}\">\n<div class=\"postbox-header\"><h2 class=\"hndle\" id=\"{id}-title\">{title}</h2>\n<div class=\"handle-actions hide-if-no-js\">",
        if closed { "closed" } else { "" },
        if hidden { " hide-if-js" } else { "" },
    );
    for (class, indicator, text, suffix, extra) in [
        (
            "handle-order-higher",
            "order-higher-indicator",
            "Move up",
            "handle-order-higher-description",
            "",
        ),
        (
            "handle-order-lower",
            "order-lower-indicator",
            "Move down",
            "handle-order-lower-description",
            "",
        ),
        (
            "handlediv",
            "toggle-indicator",
            "Show or hide panel",
            "handlediv",
            " aria-expanded=\"true\"",
        ),
    ] {
        out.push_str(&format!(
            "<span class=\"wp-tooltip wp-is-tooltip\">\n\t\t\t\t<button aria-label=\"{text}\" type=\"button\" class=\"{class} wp-tooltip__toggle\"{extra} aria-describedby=\"{id}-title\">\n\t\t\t\t\t\t\t<span class=\"screen-reader-text\">{text}</span>\n\t\t\t\t\t\t\t<span class=\"{indicator}\" aria-hidden=\"true\"></span>\n\t\t\t\t\t\t</button>\n\t\t\t\t<span popover=\"hint\" id=\"{id}-{suffix}\" class=\"wp-tooltip__bubble\" role=\"tooltip\"><span id=\"{id}-{suffix}-text\" class=\"wp-tooltip__text\">{text}</span></span></span>"
        ));
    }
    out.push_str("</div></div><div class=\"inside\">\n");
    out.push_str(content);
    out.push_str("</div>\n</div>\n");
    out
}

/// The stored `health-check-site-status-result` counts: None when no
/// result is stored; the decoded JSON map otherwise (empty when it is not a
/// non-empty array).
pub fn site_health_counts(
    ctx: &mut Ctx,
) -> Result<Option<serde_json::Map<String, serde_json::Value>>> {
    let stored = wprs_options::transients::get(ctx, "health-check-site-status-result")
        .map_err(|e| e.to_string())?;
    let text = match stored {
        Value::Bool(false) | Value::Null => return Ok(None),
        Value::String(s) => s,
        Value::Array(a) => {
            let mut map = serde_json::Map::new();
            for (k, v) in a.iter() {
                let key = match k {
                    wprs_php::Key::String(s) => lossy(s),
                    wprs_php::Key::Int(n) => n.to_string(),
                };
                map.insert(key, serde_json::json!(v.to_int()));
            }
            return Ok(Some(map));
        }
        other => other.to_string_bytes(),
    };
    Ok(Some(
        match serde_json::from_slice::<serde_json::Value>(&text) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        },
    ))
}

/// A count as PHP's `+` and `(int)` read it from the decoded JSON.
fn count(map: &serde_json::Map<String, serde_json::Value>, key: &str) -> i64 {
    match map.get(key) {
        Some(serde_json::Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(serde_json::Value::String(s)) => text(s.as_bytes()).to_int(),
        Some(serde_json::Value::Bool(b)) => i64::from(*b),
        _ => 0,
    }
}

/// wp_dashboard_site_health().
fn site_health(ctx: &mut Ctx) -> Result<String> {
    let Some(mut counts) = site_health_counts(ctx)? else {
        return fill(ctx, SITE_HEALTH);
    };
    if counts.is_empty() {
        for key in ["good", "recommended", "critical"] {
            counts.insert(key.into(), serde_json::json!(0));
        }
    }
    let recommended = count(&counts, "recommended");
    let critical = count(&counts, "critical");
    let total = recommended + critical;
    let message = if total <= 0 {
        "Great job! Your site currently passes all site health checks."
    } else if critical == 1 {
        "Your site has a critical issue that should be addressed as soon as possible to improve its performance and security."
    } else if critical > 1 {
        "Your site has critical issues that should be addressed as soon as possible to improve its performance and security."
    } else if recommended == 1 {
        "Your site&#8217;s health is looking good, but there is still one thing you can do to improve its performance and security."
    } else {
        "Your site&#8217;s health is looking good, but there are still some things you can do to improve its performance and security."
    };
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let mut out = String::from(
        "\t<div class=\"health-check-widget\">\n\t\t<div class=\"health-check-widget-title-section site-health-progress-wrapper loading hide-if-no-js\">\n\t\t\t<div class=\"site-health-progress\">\n\t\t\t\t<svg aria-hidden=\"true\" focusable=\"false\" width=\"100%\" height=\"100%\" viewBox=\"0 0 200 200\" version=\"1.1\" xmlns=\"http://www.w3.org/2000/svg\">\n\t\t\t\t\t<circle r=\"90\" cx=\"100\" cy=\"100\" fill=\"transparent\" stroke-dasharray=\"565.48\" stroke-dashoffset=\"0\"></circle>\n\t\t\t\t\t<circle id=\"bar\" r=\"90\" cx=\"100\" cy=\"100\" fill=\"transparent\" stroke-dasharray=\"565.48\" stroke-dashoffset=\"0\"></circle>\n\t\t\t\t</svg>\n\t\t\t</div>\n\t\t\t<div class=\"site-health-progress-label\">\n\t\t\t\t\t\t\t\t\tResults are still loading&hellip;\t\t\t\t\t\t\t</div>\n\t\t</div>\n\n\t\t<div class=\"site-health-details\">\n\t\t\t\t\t\t\t<p>\n\t\t\t\t\t\t\t\t\t\t",
    );
    out.push_str(message);
    out.push_str("\t\t\t\t\t\t\t\t</p>\n\t\t\t\n\t\t\t");
    if total > 0 {
        let noun = if total == 1 { "item" } else { "items" };
        out.push_str(&format!("\t\t\t\t<p>\n\t\t\t\t\tTake a look at the <strong>{total} {noun}</strong> on the <a href=\"{site}/wp-admin/site-health.php\">Site Health screen</a>.\t\t\t\t</p>\n\t\t\t"));
    }
    out.push_str("\t\t</div>\n\t</div>\n\n\t");
    Ok(out)
}

/// wp_count_posts( $type )->publish without the readable-perm query.
pub fn count_published(ctx: &mut Ctx, post_type: &str) -> Result<i64> {
    require_unhooked(ctx, "wp_count_posts")?;
    let p = ctx.table_prefix();
    let rows = ctx
        .query_column(&format!(
            "SELECT COUNT(*) FROM {p}posts WHERE post_type = '{post_type}' AND post_status = 'publish'"
        ))
        .map_err(|e| e.to_string())?;
    Ok(rows.first().map_or(0, |n| int(n)))
}

fn number(n: i64) -> String {
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// wp_count_comments() approved and moderated totals.
pub fn comment_counts(ctx: &mut Ctx) -> Result<(i64, i64, i64, i64, i64)> {
    post_comment_counts(ctx, 0)
}

/// wp_count_comments( $post_id ): (approved, moderated, spam, trash, all).
pub fn post_comment_counts(ctx: &mut Ctx, post_id: i64) -> Result<(i64, i64, i64, i64, i64)> {
    require_unhooked(ctx, "wp_count_comments")?;
    let p = ctx.table_prefix();
    let post = if post_id > 0 {
        format!(" AND comment_post_ID = {post_id}")
    } else {
        String::new()
    };
    let rows = ctx
        .query_rows(&format!(
            "SELECT comment_approved, COUNT(*) AS total FROM {p}comments WHERE comment_type NOT IN ('note', 'reaction'){post} GROUP BY comment_approved"
        ))
        .map_err(|e| e.to_string())?;
    let (mut approved, mut moderated, mut spam, mut trash) = (0, 0, 0, 0);
    let mut post_trashed = 0;
    for row in rows {
        let total = int(&field(&row, "total"));
        match field(&row, "comment_approved").as_slice() {
            b"1" => approved += total,
            b"0" => moderated += total,
            b"spam" => spam += total,
            b"trash" => trash += total,
            b"post-trashed" => post_trashed += total,
            _ => {}
        }
    }
    let _ = post_trashed;
    Ok((approved, moderated, spam, trash, approved + moderated))
}

/// wp_dashboard_right_now().
fn right_now(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    let mut out = String::from("\t<div class=\"main\">\n\t<ul>\n\t");
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    for (post_type, single, plural, cap) in [
        ("post", "Published post", "Published posts", "edit_posts"),
        ("page", "Published page", "Published pages", "edit_pages"),
    ] {
        let publish = count_published(ctx, post_type)?;
        if publish == 0 {
            continue;
        }
        let text = format!(
            "{} {}",
            number(publish),
            if publish == 1 { single } else { plural }
        );
        if admin.can(ctx, cap)? {
            out.push_str(&format!(
                "<li class=\"{post_type}-count\"><a href=\"{site}/wp-admin/edit.php?post_status=publish&#038;post_type={post_type}\">{text}</a></li>"
            ));
        } else {
            out.push_str(&format!(
                "<li class=\"{post_type}-count\"><span>{text}</span></li>"
            ));
        }
    }
    let (approved, moderated, ..) = comment_counts(ctx)?;
    if approved != 0 || moderated != 0 {
        let text = format!(
            "{} {}",
            number(approved),
            if approved == 1 { "Comment" } else { "Comments" }
        );
        out.push_str(&format!(
            "\t\t<li class=\"comment-count\">\n\t\t\t<a href=\"edit-comments.php\">{text}</a>\n\t\t</li>\n\t\t"
        ));
        let text = format!(
            "{} {} in moderation",
            number(moderated),
            if moderated == 1 {
                "Comment"
            } else {
                "Comments"
            }
        );
        out.push_str(&format!(
            "<li class=\"comment-mod-count{}\">\n\t\t\t<a href=\"edit-comments.php?comment_status=moderated\" class=\"comments-in-moderation-text\">{text}</a>\n\t\t</li>\n\t\t",
            if moderated == 0 { " hidden" } else { "" }
        ));
    }
    out.push_str("\t</ul>\n\t");
    // update_right_now_message().
    // wp_get_theme(): the active theme's display( 'Name' ).
    let stylesheet = lossy(&option_bytes(ctx, "stylesheet")?);
    let theme =
        if let Some(classic) = wprs_theme::classic::active(ctx).map_err(|e| e.to_string())? {
            let name = wprs_theme::theme_info::style_header(classic.stylesheet.style_css(), "Name");
            esc_html(ctx, name.as_bytes())?
        } else if let Some(active) = wprs_theme::bundled::by_stylesheet(&stylesheet) {
            let name = super::themes::theme_data(ctx, super::themes::Installed::of(active))?
                .name
                .to_string();
            esc_html(ctx, name.as_bytes())?
        } else {
            esc_html(ctx, stylesheet.as_bytes())?
        };
    let theme = if admin.can(ctx, "switch_themes")? {
        format!("<a href=\"themes.php\">{theme}</a>")
    } else {
        theme.to_string()
    };
    if admin.can(ctx, "update_core")? {
        // get_preferred_from_update_core(): no stored core updates.
    }
    out.push_str(&format!(
        "<p id='wp-version-message'><span id=\"wp-version\">WPRS 1.0.0 running {theme} theme.</span></p>"
    ));
    if admin.can(ctx, "manage_options")? && !option(ctx, "blog_public")?.to_bool() {
        out.push_str("<p class='search-engines-info'><a href='options-reading.php'>Search engines discouraged</a></p>");
    }
    out.push_str("\t</div>\n\t");
    Ok(out)
}

/// The current date in the site's time zone, as WordPress's
/// current_time( 'Y-m-d' ) and current_datetime() see it.
fn local_now(ctx: &mut Ctx) -> Result<chrono::DateTime<chrono::FixedOffset>> {
    let now = chrono::DateTime::from_timestamp(wprs_auth::cookie::AuthContext::now(ctx), 0)
        .ok_or("timestamp out of range")?;
    wprs_theme::date::site_datetime(ctx, &now.to_rfc3339()).map_err(|e| e.to_string())
}

fn post_title(ctx: &mut Ctx, post: &Row) -> Result<String> {
    // get_the_title() inside wp-admin: no Protected/Private prefixes.
    let title = field(post, "post_title");
    let id = int(&field(post, "ID"));
    let title = wprs_hooks::apply_filters(ctx, "the_title", text(&title), &[Value::Int(id)]);
    let title = match title {
        Value::String(s) => s,
        other => other.to_string_bytes(),
    };
    // _draft_or_post_title().
    if title.is_empty() {
        return Ok("(no title)".into());
    }
    esc_html(ctx, &title)
}

/// get_edit_post_link( $id ) (display context) for a post the user can edit.
fn edit_post_link(ctx: &mut Ctx, id: i64) -> Result<String> {
    require_unhooked(ctx, "get_edit_post_link")?;
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    Ok(format!(
        "{site}/wp-admin/post.php?post={id}&amp;action=edit"
    ))
}

/// wp_dashboard_recent_posts().
fn recent_posts(
    ctx: &mut Ctx,
    admin: &mut Admin,
    status: &str,
    order: &str,
    title: &str,
    id: &str,
) -> Result<Option<String>> {
    let p = ctx.table_prefix();
    let uid = admin.user_id;
    // WP_Query post_status/perm: 'editable' limits other authors' posts to
    // users who can edit them.
    let status_where = if status == "future" && !admin.can(ctx, "edit_others_posts")? {
        format!("({p}posts.post_author = {uid} AND ({p}posts.post_status = '{status}'))")
    } else {
        format!("(({p}posts.post_status = '{status}'))")
    };
    let rows = ctx
        .query_rows(&format!(
            "SELECT {p}posts.* FROM {p}posts WHERE 1=1 AND {p}posts.post_type = 'post' AND {status_where} ORDER BY {p}posts.post_date {order} LIMIT 0, 5"
        ))
        .map_err(|e| e.to_string())?;
    if rows.is_empty() {
        return Ok(None);
    }
    wprs_query::cache::update_post_cache(ctx, &rows);
    let now = local_now(ctx)?;
    let today = now.format("%Y-%m-%d").to_string();
    let tomorrow = (now + Duration::days(1)).format("%Y-%m-%d").to_string();
    let year = now.year().to_string();
    let time_format = lossy(&option_bytes(ctx, "time_format")?);
    let mut out = format!("<div id=\"{id}\" class=\"activity-block\"><h3>{title}</h3><ul>");
    for post in rows {
        let post_id = int(&field(&post, "ID"));
        let local = field(&post, "post_date");
        let local_text = lossy(&local);
        let datetime = wprs_theme::date::post_datetime(ctx, &local).map_err(|e| e.to_string())?;
        let day = local_text.get(..10).unwrap_or("");
        let date = if day == today {
            "Today".to_string()
        } else if day == tomorrow {
            "Tomorrow".to_string()
        } else if local_text.get(..4).unwrap_or("") != year {
            wprs_theme::date::format(ctx, &datetime, "M jS Y").map_err(|e| e.to_string())?
        } else {
            wprs_theme::date::format(ctx, &datetime, "M jS").map_err(|e| e.to_string())?
        };
        let time =
            wprs_theme::date::format(ctx, &datetime, &time_format).map_err(|e| e.to_string())?;
        let link =
            if wprs_auth::capabilities::current_user_can(ctx, b"edit_post", &[Value::Int(post_id)])
                .map_err(|e| e.to_string())?
            {
                edit_post_link(ctx, post_id)?
            } else {
                lossy(&wprs_feeds::content::get_permalink(ctx, &post).map_err(|e| e.to_string())?)
            };
        let title = post_title(ctx, &post)?;
        let label = esc_attr(ctx, format!("Edit &#8220;{title}&#8221;").as_bytes())?;
        out.push_str(&format!(
            "<li><span>{date}, {time}</span> <a href=\"{link}\" aria-label=\"{label}\">{title}</a></li>"
        ));
    }
    out.push_str("</ul></div>");
    Ok(Some(out))
}

/// wp_dashboard_site_activity().
fn activity(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    let mut out = String::from("<div id=\"activity-widget\">");
    let future = recent_posts(
        ctx,
        admin,
        "future",
        "ASC",
        "Publishing Soon",
        "future-posts",
    )?;
    let recent = recent_posts(
        ctx,
        admin,
        "publish",
        "DESC",
        "Recently Published",
        "published-posts",
    )?;
    let any_posts = future.is_some() || recent.is_some();
    out.push_str(&future.unwrap_or_default());
    out.push_str(&recent.unwrap_or_default());
    let comments = recent_comments(ctx, admin)?;
    if !any_posts && comments.is_none() {
        out.push_str("<div class=\"no-activity\"><p>No activity yet!</p></div>");
    }
    out.push_str(&comments.unwrap_or_default());
    out.push_str("</div>");
    Ok(out)
}

/// post_password_required( $post ) for the dashboard request.
fn password_required(ctx: &mut Ctx, post: &Row) -> Result<bool> {
    Ok(wprs_feeds::content::post_password_required(ctx, post))
}

/// wp_dashboard_recent_comments( 5 ).
fn recent_comments(ctx: &mut Ctx, admin: &mut Admin) -> Result<Option<String>> {
    let p = ctx.table_prefix();
    let edit_posts = admin.can(ctx, "edit_posts")?;
    let status = if edit_posts {
        "( comment_approved = '0' OR comment_approved = '1' )"
    } else {
        "comment_approved = '1'"
    };
    let mut comments: Vec<Row> = Vec::new();
    let (mut offset, mut number) = (0, 25);
    'pages: loop {
        let rows = ctx
            .query_rows(&format!(
                "SELECT {p}comments.* FROM {p}comments WHERE ( {status} ) AND comment_type NOT IN ('note', 'reaction') ORDER BY {p}comments.comment_date_gmt DESC LIMIT {offset},{number}"
            ))
            .map_err(|e| e.to_string())?;
        if rows.is_empty() {
            break;
        }
        let comment_post_ids: Vec<i64> = rows
            .iter()
            .map(|c| int(&field(c, "comment_post_ID")))
            .filter(|&pid| pid > 0)
            .collect();
        wprs_query::cache::prime_post_caches(ctx, &comment_post_ids, false)
            .map_err(|e| e.to_string())?;
        for comment in rows {
            let post_id = int(&field(&comment, "comment_post_ID"));
            let can_edit = wprs_auth::capabilities::current_user_can(
                ctx,
                b"edit_post",
                &[Value::Int(post_id)],
            )
            .map_err(|e| e.to_string())?;
            if !can_edit {
                let post =
                    wprs_theme::comments::get_post(ctx, post_id).map_err(|e| e.to_string())?;
                let protected = match &post {
                    Some(post) => password_required(ctx, post)?,
                    None => false,
                };
                let readable = wprs_auth::capabilities::current_user_can(
                    ctx,
                    b"read_post",
                    &[Value::Int(post_id)],
                )
                .map_err(|e| e.to_string())?;
                if protected || !readable {
                    continue;
                }
            }
            comments.push(comment);
            if comments.len() == 5 {
                break 'pages;
            }
        }
        offset += number;
        number = 50;
    }
    if comments.is_empty() {
        return Ok(None);
    }
    let mut out = String::from(
        "<div id=\"latest-comments\" class=\"activity-block table-view-list\"><h3>Recent Comments</h3><ul id=\"the-comment-list\" data-wp-lists=\"list:comment\">",
    );
    for (index, comment) in comments.iter().enumerate() {
        out.push_str(&comment_row(ctx, admin, comment, index)?);
    }
    out.push_str("\n\t</ul>");
    admin.list_tables += 1;
    if edit_posts {
        out.push_str("<h3 class=\"screen-reader-text\">View more comments</h3>");
        out.push_str(&comment_views(ctx, admin)?);
        admin.list_tables += 1;
    }
    out.push_str(&comment_reply(ctx, admin)?);
    out.push_str("\t</div>");
    Ok(Some(out))
}

/// WP_Comments_List_Table::get_views() for the dashboard.
fn comment_views(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    let (approved, moderated, spam, trash, all) = comment_counts(ctx)?;
    let p = ctx.table_prefix();
    let uid = admin.user_id;
    let mine = ctx
        .query_column(&format!(
            "SELECT COUNT(*) FROM {p}comments WHERE ( ( comment_approved = '0' OR comment_approved = '1' ) ) AND user_id IN ({uid}) AND comment_type NOT IN ('note', 'reaction')"
        ))
        .map_err(|e| e.to_string())?
        .first()
        .map_or(0, |n| int(n));
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let base = format!("{site}/wp-admin/edit-comments.php");
    let mut links = vec![
        format!(
            "<li class='all'><a href=\"{base}?comment_status=all\">All <span class=\"count\">(<span class=\"all-count\">{}</span>)</span></a>",
            number(all)
        ),
        format!(
            "<li class='mine'><a href=\"{base}?comment_status=mine&#038;user_id={uid}\">Mine <span class=\"count\">(<span class=\"mine-count\">{}</span>)</span></a>",
            number(mine)
        ),
        format!(
            "<li class='moderated'><a href=\"{base}?comment_status=moderated\">Pending <span class=\"count\">(<span class=\"pending-count\">{}</span>)</span></a>",
            number(moderated)
        ),
        format!(
            "<li class='approved'><a href=\"{base}?comment_status=approved\">Approved <span class=\"count\">(<span class=\"approved-count\">{}</span>)</span></a>",
            number(approved)
        ),
        format!(
            "<li class='spam'><a href=\"{base}?comment_status=spam\">Spam <span class=\"count\">(<span class=\"spam-count\">{}</span>)</span></a>",
            number(spam)
        ),
    ];
    {
        links.push(format!("<li class='trash'><a href=\"{base}?comment_status=trash\">Trash <span class=\"count\">(<span class=\"trash-count\">{}</span>)</span></a>", number(trash)));
    }
    Ok(format!(
        "<ul class='subsubsub'>\n\t{}</li>\n</ul>",
        links.join(" |</li>\n\t")
    ))
}

/// wp_comment_reply( -1, false, 'dashboard', false ).
fn comment_reply(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    // wp_editor( '', 'replycontent', quicktags only ): _WP_Editors enqueues
    // quicktags and the link dialog, and prints the editor-buttons style.
    admin.editor_used = true;
    admin.enqueue_script("quicktags")?;
    admin.enqueue_script("wplink")?;
    admin.enqueue_script("jquery-ui-autocomplete")?;
    let mut out = fill(ctx, COMMENT_REPLY)?;
    let unfiltered = if admin.can(ctx, "unfiltered_html")? {
        let value = nonce(ctx, "unfiltered-html-comment")?;
        format!(
            "<input type=\"hidden\" id=\"_wp_unfiltered_html_comment\" name=\"_wp_unfiltered_html_comment\" value=\"{value}\" />"
        )
    } else {
        String::new()
    };
    out = out.replace("{unfiltered}", &unfiltered);
    Ok(out)
}

/// _wp_dashboard_recent_comments_row().
pub fn dashboard_comment_row(ctx: &mut Ctx, comment: &Row, index: usize) -> Result<String> {
    comment_row_inner(ctx, comment, index, false)
}

fn comment_row(ctx: &mut Ctx, _admin: &mut Admin, comment: &Row, index: usize) -> Result<String> {
    comment_row_inner(ctx, comment, index, true)
}

fn comment_row_inner(
    ctx: &mut Ctx,
    comment: &Row,
    index: usize,
    include_bypostauthor: bool,
) -> Result<String> {
    let id = int(&field(comment, "comment_ID"));
    if id > 0 && !ctx.cache.has_comment(id) {
        ctx.cache.add_comment(id, comment.clone());
    }
    let post_id = int(&field(comment, "comment_post_ID"));
    let kind = field(comment, "comment_type");
    let kind_class = if kind.is_empty() {
        "comment".to_string()
    } else {
        super::page::sanitize_html_class(ctx, &kind, "comment")?
    };
    let post = wprs_theme::comments::get_post(ctx, post_id).map_err(|e| e.to_string())?;
    let post_link = match &post {
        Some(post) if post_id > 0 => {
            let title = post_title(ctx, post)?;
            let url = wprs_feeds::content::get_permalink(ctx, post).map_err(|e| e.to_string())?;
            let url = super::page::esc_url(ctx, &url)?;
            format!("<a href=\"{url}\">{title}</a>")
        }
        _ => String::new(),
    };
    let approved = field(comment, "comment_approved");
    let status = match approved.as_slice() {
        b"1" => "approved",
        b"spam" => "spam",
        b"trash" => "trash",
        _ => "unapproved",
    };
    let mut actions = String::new();
    if wprs_auth::capabilities::current_user_can(ctx, b"edit_comment", &[Value::Int(id)])
        .map_err(|e| e.to_string())?
    {
        let approve_nonce = nonce(ctx, &format!("approve-comment_{id}"))?;
        let delete_nonce = nonce(ctx, &format!("delete-comment_{id}"))?;
        let url = |action: &str, n: &str| {
            format!("comment.php?action={action}&#038;p={post_id}&#038;c={id}&#038;_wpnonce={n}")
        };
        let view = wprs_theme::comments::comment_link(ctx, comment).map_err(|e| e.to_string())?;
        let view = super::page::esc_url(ctx, &view)?;
        let list = [
            (
                "approve",
                format!(
                    "<a href=\"{}\" data-wp-lists=\"dim:the-comment-list:comment-{id}:unapproved:e7e7d3:e7e7d3:new=approved\" class=\"vim-a aria-button-if-js\" aria-label=\"Approve this comment\">Approve</a>",
                    url("approvecomment", &approve_nonce)
                ),
            ),
            (
                "unapprove",
                format!(
                    "<a href=\"{}\" data-wp-lists=\"dim:the-comment-list:comment-{id}:unapproved:e7e7d3:e7e7d3:new=unapproved\" class=\"vim-u aria-button-if-js\" aria-label=\"Unapprove this comment\">Unapprove</a>",
                    url("unapprovecomment", &approve_nonce)
                ),
            ),
            (
                "reply",
                format!(
                    "<button type=\"button\" onclick=\"window.commentReply && commentReply.open('{id}','{post_id}');\" class=\"vim-r button-link hide-if-no-js\" aria-label=\"Reply to this comment\">Reply</button>"
                ),
            ),
            (
                "edit",
                format!(
                    "<a href=\"comment.php?action=editcomment&amp;c={id}\" aria-label=\"Edit this comment\">Edit</a>"
                ),
            ),
            (
                "spam",
                format!(
                    "<a href=\"{}\" data-wp-lists=\"delete:the-comment-list:comment-{id}::spam=1\" class=\"vim-s vim-destructive aria-button-if-js\" aria-label=\"Mark this comment as spam\">Spam</a>",
                    url("spamcomment", &delete_nonce)
                ),
            ),
            (
                "trash",
                format!(
                    "<a href=\"{}\" data-wp-lists=\"delete:the-comment-list:comment-{id}::trash=1\" class=\"delete vim-d vim-destructive aria-button-if-js\" aria-label=\"Move this comment to the Trash\">Trash</a>",
                    url("trashcomment", &delete_nonce)
                ),
            ),
            (
                "view",
                format!(
                    "<a class=\"comment-link\" href=\"{view}\" aria-label=\"View this comment\">View</a>"
                ),
            ),
        ];
        for (i, (action, link)) in list.iter().enumerate() {
            let i = i + 1;
            let separator =
                if ((*action == "approve" || *action == "unapprove") && i == 2) || i == 1 {
                    ""
                } else {
                    " | "
                };
            let mut class = action.to_string();
            if *action == "reply" {
                class.push_str(" hide-if-no-js");
            }
            if *action == "view" && approved != b"1" {
                class.push_str(" hidden");
            }
            actions.push_str(&format!("<span class='{class}'>{separator}{link}</span>"));
        }
    }
    // comment_class( array( 'comment-item', wp_get_comment_status( $comment ) ) ).
    let mut classes = vec![kind_class];
    let user_id = int(&field(comment, "user_id"));
    if user_id > 0 {
        let p = ctx.table_prefix();
        let nicename = ctx
            .query_column(&format!(
                "SELECT user_nicename FROM {p}users WHERE ID = {user_id} LIMIT 1"
            ))
            .map_err(|e| e.to_string())?
            .into_iter()
            .next();
        if let Some(nicename) = nicename {
            classes.push("byuser".into());
            let class = super::page::sanitize_html_class(ctx, &nicename, &user_id.to_string())?;
            classes.push(format!("comment-author-{class}"));
            if include_bypostauthor
                && let Some(post) = &post
                && int(&field(post, "post_author")) == user_id
            {
                classes.push("bypostauthor".into());
            }
        }
    }
    classes.push(if index.is_multiple_of(2) {
        "even".into()
    } else {
        "odd alt".into()
    });
    classes.push(if index.is_multiple_of(2) {
        "thread-even".into()
    } else {
        "thread-odd thread-alt".into()
    });
    classes.push("depth-1".into());
    classes.push("comment-item".into());
    classes.push(status.into());
    let class = esc_attr(ctx, classes.join(" ").as_bytes())?;
    let mut out = format!("\n\t\t<li id=\"comment-{id}\" class=\"{class}\">\n\n\t\t\t");
    let mut row_class = String::new();
    if option(ctx, "show_avatars")?.to_bool() {
        let avatar = wprs_theme::comments::get_avatar(ctx, comment, 50, b"", b"")
            .map_err(|e| e.to_string())?;
        out.push_str(&lossy(&avatar));
        row_class.push_str(" has-avatar");
    }
    out.push_str(&format!("\n\t\t\t\n\t\t\t<div class=\"dashboard-comment-wrap has-row-actions {row_class}\">\n\t\t\t<p class=\"comment-meta\">\n\t\t\t\t"));
    let author = comment_author_link(ctx, comment)?;
    match kind.as_slice() {
        b"pingback" => {
            if post_link.is_empty() {
                out.push_str("Pingback <span class=\"approve\">[Pending]</span>");
            } else {
                out.push_str(&format!(
                    "Pingback on {post_link} <span class=\"approve\">[Pending]</span>"
                ));
            }
        }
        b"trackback" => {
            if post_link.is_empty() {
                out.push_str("Trackback <span class=\"approve\">[Pending]</span>");
            } else {
                out.push_str(&format!(
                    "Trackback on {post_link} <span class=\"approve\">[Pending]</span>"
                ));
            }
        }
        _ => {
            if post_link.is_empty() {
                out.push_str(&format!(
                    "From <cite class=\"comment-author\">{author}</cite> <span class=\"approve\">[Pending]</span>"
                ));
            } else {
                out.push_str(&format!(
                    "From <cite class=\"comment-author\">{author}</cite> on {post_link} <span class=\"approve\">[Pending]</span>"
                ));
            }
        }
    }
    out.push_str("\t\t\t</p>\n\n\t\t\t\t\t\t\t<blockquote><p>");
    out.push_str(&comment_excerpt(ctx, comment, post.as_ref())?);
    out.push_str("</p></blockquote>\n\t\t\t\t\t\t");
    if !actions.is_empty() {
        out.push_str(&format!(
            "<p class=\"row-actions\">{actions}</p>\n\t\t\t\t\t\t"
        ));
    }
    out.push_str("</div>\n\t\t</li>\n\t");
    Ok(out)
}

/// get_comment_author_link().
fn comment_author_link(ctx: &mut Ctx, comment: &Row) -> Result<String> {
    let url = wprs_theme::comments::comment_author_url(ctx, comment).map_err(|e| e.to_string())?;
    let author = wprs_theme::comments::comment_author(ctx, comment).map_err(|e| e.to_string())?;
    if url.is_empty() || url == b"http://" {
        return Ok(lossy(&author));
    }
    // wp_is_internal_link(): the home host is internal.
    let home = option_bytes(ctx, "home")?;
    let host = |u: &[u8]| -> Vec<u8> {
        let s = lossy(u);
        let rest = s
            .split_once("://")
            .map_or(s.as_str(), |(_, r)| r)
            .to_string();
        rest.split(['/', '?', '#'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .into_bytes()
    };
    let rel = if host(&url) == host(&home) {
        "ugc"
    } else {
        "ugc external nofollow"
    };
    Ok(format!(
        "<a href=\"{}\" class=\"url\" rel=\"{rel}\">{}</a>",
        lossy(&url),
        lossy(&author)
    ))
}

/// comment_excerpt(): get_comment_excerpt() and the convert_chars filter.
fn comment_excerpt(ctx: &mut Ctx, comment: &Row, post: Option<&Row>) -> Result<String> {
    let protected = match post {
        Some(post) => password_required(ctx, post)?,
        None => false,
    };
    let text_bytes = if protected {
        b"Password protected".to_vec()
    } else {
        let content = field(comment, "comment_content")
            .iter()
            .map(|b| if *b == b'\n' || *b == b'\r' { b' ' } else { *b })
            .collect::<Vec<u8>>();
        wprs_php::tags::strip_tags(&content)
    };
    let excerpt = wprs_formatting::chars::wp_trim_words(ctx, &text_bytes, 20, Some(b"&hellip;"))
        .map_err(|e| format!("{e:?}"))?;
    require_unhooked(ctx, "comment_excerpt")?;
    let excerpt = wprs_formatting::chars::convert_chars(&excerpt).map_err(|e| format!("{e:?}"))?;
    Ok(lossy(&excerpt))
}

/// wp_dashboard_quick_press() with an existing auto-draft.
fn quick_press(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    quick_press_with(ctx, admin, None)
}

/// wp_dashboard_quick_press( $message, $notice_type ).
fn quick_press_with(
    ctx: &mut Ctx,
    admin: &mut Admin,
    notice: Option<(&str, &str)>,
) -> Result<String> {
    let last = super::page::user_option(ctx, admin.user_id, "dashboard_quick_press_last_post_id")?
        .to_int();
    let post = if last != 0 {
        wprs_theme::comments::get_post(ctx, last).map_err(|e| e.to_string())?
    } else {
        None
    };
    let post_id = match post {
        Some(post) if field(&post, "post_status") == b"auto-draft" => last,
        // get_default_post_to_edit( 'post', true ), then the user option.
        _ => create_quick_draft(ctx, admin)?,
    };
    let site = lossy(&option_bytes(ctx, "siteurl")?);
    let nonce = nonce(ctx, "add-post")?;
    let referer = esc_attr(ctx, &ctx.request_uri.clone())?;
    // wp_admin_notice( $message, type, role=alert ).
    let notice = match notice {
        Some((message, kind)) => {
            require_unhooked(ctx, "wp_admin_notice")?;
            require_unhooked(ctx, "wp_admin_notice_args")?;
            require_unhooked(ctx, "wp_admin_notice_markup")?;
            format!("<div class=\"notice notice-{kind}\" role=\"alert\"><p>{message}</p></div>")
        }
        None => String::new(),
    };
    let mut out = format!(
        "\n\t<form name=\"post\" action=\"{site}/wp-admin/post.php\" method=\"post\" id=\"quick-press\" class=\"hide-if-no-js\">\n\n\t\t{notice}\n\t\t<div class=\"input-text-wrap\" id=\"title-wrap\">\n\t\t\t<label for=\"title\">\n\t\t\t\tTitle\t\t\t</label>\n\t\t\t<input type=\"text\" name=\"post_title\" id=\"title\" autocomplete=\"off\" />\n\t\t</div>\n\n\t\t<div class=\"textarea-wrap\" id=\"description-wrap\">\n\t\t\t<label for=\"content\">Content</label>\n\t\t\t<textarea name=\"content\" id=\"content\" placeholder=\"What&#8217;s on your mind?\" class=\"mceEditor\" rows=\"3\" cols=\"15\" autocomplete=\"off\"></textarea>\n\t\t</div>\n\n\t\t<p class=\"submit\">\n\t\t\t<input type=\"hidden\" name=\"action\" id=\"quickpost-action\" value=\"post-quickdraft-save\" />\n\t\t\t<input type=\"hidden\" name=\"post_ID\" value=\"{post_id}\" />\n\t\t\t<input type=\"hidden\" name=\"post_type\" value=\"post\" />\n\t\t\t<input type=\"hidden\" id=\"_wpnonce\" name=\"_wpnonce\" value=\"{nonce}\" /><input type=\"hidden\" name=\"_wp_http_referer\" value=\"{referer}\" />\t\t\t<input type=\"submit\" name=\"save\" id=\"save-post\" class=\"button button-primary\" value=\"Save Draft\"  />\t\t\t<br class=\"clear\" />\n\t\t</p>\n\n\t</form>\n\t"
    );
    // wp_dashboard_recent_drafts().
    let p = ctx.table_prefix();
    let uid = admin.user_id;
    let drafts = ctx
        .query_rows(&format!(
            "SELECT {p}posts.* FROM {p}posts WHERE 1=1 AND {p}posts.post_author IN ({uid}) AND {p}posts.post_type = 'post' AND (({p}posts.post_status = 'draft')) ORDER BY {p}posts.post_modified DESC LIMIT 0, 4"
        ))
        .map_err(|e| e.to_string())?;
    if !drafts.is_empty() {
        out.push_str("<div class=\"drafts\">");
        if drafts.len() > 3 {
            out.push_str(&format!(
                "<p class=\"view-all\"><a href=\"{site}/wp-admin/edit.php?post_status=draft\">View all drafts</a></p>\n"
            ));
        }
        out.push_str("<h2 class=\"hide-if-no-js\">Your Recent Drafts</h2>\n<ul>");
        for draft in drafts.iter().take(3) {
            let id = int(&field(draft, "ID"));
            let url = edit_post_link(ctx, id)?;
            let url = super::page::esc_url(ctx, url.as_bytes())?;
            let title = post_title(ctx, draft)?;
            let label = esc_attr(ctx, format!("Edit &#8220;{title}&#8221;").as_bytes())?;
            let datetime = wprs_theme::date::post_datetime(ctx, &field(draft, "post_date"))
                .map_err(|e| e.to_string())?;
            let c = wprs_theme::date::format(ctx, &datetime, "c").map_err(|e| e.to_string())?;
            let date =
                wprs_theme::date::format(ctx, &datetime, "F j, Y").map_err(|e| e.to_string())?;
            out.push_str(&format!("<li>\n<div class=\"draft-title\"><a href=\"{url}\" aria-label=\"{label}\">{title}</a><time datetime=\"{c}\">{date}</time></div>"));
            let content =
                wprs_formatting::chars::wp_trim_words(ctx, &field(draft, "post_content"), 10, None)
                    .map_err(|e| format!("{e:?}"))?;
            if !content.is_empty() {
                out.push_str(&format!(
                    "<p class=\"draft-content\">{}</p>",
                    lossy(&content)
                ));
            }
            out.push_str("</li>\n");
        }
        out.push_str("</ul>\n</div>");
    }
    Ok(out)
}

/// get_default_post_to_edit( $post_type, true ): wp_insert_post() of an
/// auto-draft titled "Auto Draft" by the user, its guid update, and the
/// auto-draft cleanup event. Returns the new post ID.
pub fn insert_auto_draft(ctx: &mut Ctx, uid: u64, post_type: &str) -> Result<i64> {
    let mut postarr = wprs_php::PhpArray::new();
    postarr.insert(
        wprs_php::Key::from_bytes(b"post_title".to_vec()),
        Value::String(b"Auto Draft".to_vec()),
    );
    postarr.insert(
        wprs_php::Key::from_bytes(b"post_type".to_vec()),
        Value::String(post_type.as_bytes().to_vec()),
    );
    postarr.insert(
        wprs_php::Key::from_bytes(b"post_status".to_vec()),
        Value::String(b"auto-draft".to_vec()),
    );
    postarr.insert(
        wprs_php::Key::from_bytes(b"post_author".to_vec()),
        Value::Int(uid as i64),
    );
    let id = match wprs_rest::wp_save_post_array(ctx, &postarr, false) {
        Ok(Ok(id)) => id,
        Ok(Err(message)) => return Err(message.to_string()),
        Err(error) => return Err(error.to_string()),
    };
    if id <= 0 {
        return Err("auto-draft insert returned no ID".into());
    }
    if post_type == "post"
        && wprs_theme::theme_info::current_theme_supports(ctx, "post-formats")
            .map_err(|e| e.to_string())?
    {
        let default_format = option_bytes(ctx, "default_post_format")?;
        if !default_format.is_empty() && default_format != b"0" {
            wprs_rest::set_post_format(ctx, id, &default_format).map_err(|e| e.to_string())?;
        }
    }
    if super::cron::next_scheduled(ctx, "wp_scheduled_auto_draft_delete")?.is_none() {
        super::cron::schedule_event(ctx, "daily", "wp_scheduled_auto_draft_delete")?;
    }
    Ok(id)
}

fn create_quick_draft(ctx: &mut Ctx, admin: &mut Admin) -> Result<i64> {
    let uid = admin.user_id;
    let id = insert_auto_draft(ctx, uid, "post")?;
    let p = ctx.table_prefix();
    let key = format!("{p}dashboard_quick_press_last_post_id");
    let existing = ctx
        .query_column(&format!(
            "SELECT umeta_id FROM {p}usermeta WHERE user_id = {uid} AND meta_key = '{key}'"
        ))
        .map_err(|e| e.to_string())?;
    if existing.is_empty() {
        ctx.query_rows(&format!(
            "INSERT INTO {p}usermeta (user_id, meta_key, meta_value) VALUES ({uid}, '{key}', '{id}')"
        ))
        .map_err(|e| e.to_string())?;
    } else {
        ctx.query_rows(&format!(
            "UPDATE {p}usermeta SET meta_value = '{id}' WHERE user_id = {uid} AND meta_key = '{key}'"
        ))
        .map_err(|e| e.to_string())?;
    }
    wprs_query::cache::clean_meta_cache(ctx, wprs_cache::MetaGroup::User, uid as i64);
    Ok(id)
}

/// index.php: the screen setup that runs before admin-header.php.
pub fn prepare(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    let widgets = setup(ctx, admin)?;
    admin.dashboard_widgets = widgets
        .iter()
        .map(|w| (w.id.to_string(), w.title.to_string(), w.side))
        .collect();
    admin.pending_widgets = widgets;
    Ok(())
}

/// The dashboard-specific localized script data printed in the footer.
pub fn localize(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    let updates = nonce(ctx, "updates")?;
    admin.scripts.localize_raw(
        "updates",
        "_wpUpdatesSettings",
        &format!("{{\"ajax_nonce\":\"{updates}\"}}"),
    );
    if admin.scripts.queue.iter().any(|h| h == "site-health") {
        // WP_Site_Health::enqueue_scripts(): the stored counts, decoded.
        let issues = match site_health_counts(ctx)? {
            Some(map) if !map.is_empty() => super::page::php_json(&serde_json::Value::Object(map)),
            _ => "{\"good\":0,\"recommended\":0,\"critical\":0}".to_string(),
        };
        let a = nonce(ctx, "health-check-site-status")?;
        let b = nonce(ctx, "health-check-site-status-result")?;
        admin.scripts.localize_raw(
            "site-health",
            "SiteHealth",
            &format!("{{\"screen\":\"dashboard\",\"nonce\":{{\"site_status\":\"{a}\",\"site_status_result\":\"{b}\"}},\"site_status\":{{\"direct\":[],\"async\":[],\"issues\":{issues}}}}}"),
        );
    }
    // admin_print_scripts-index.php: wp_localize_community_events().
    let saved_location = super::page::user_option(ctx, admin.user_id, "community-events-location")?;
    let events = nonce(ctx, "community_events")?;
    let time_format = lossy(&option_bytes(ctx, "time_format")?);
    let mut data = serde_json::json!({"nonce": events, "cache": "", "time_format": time_format});
    if let Value::Array(loc) = saved_location {
        let mut loc_map = serde_json::Map::new();
        for (k, v) in loc.iter() {
            let key = match k {
                wprs_php::Key::String(s) => lossy(s),
                wprs_php::Key::Int(n) => n.to_string(),
            };
            loc_map.insert(key, serde_json::Value::String(lossy(&v.to_string_bytes())));
        }
        if !loc_map.is_empty() {
            data["cache"] = serde_json::json!({"location": loc_map, "events": []});
        }
    }
    admin.scripts.localize_raw(
        "dashboard",
        "communityEventsData",
        &super::page::php_json(&data),
    );
    Ok(())
}

/// wp-admin/post.php `post-quickdraft-save`: the Quick Draft form post,
/// edit_post() of the auto-draft, then the widget's markup alone.
pub fn quick_draft_save(
    ctx: &mut Ctx,
    request: &super::options::Request,
    id: i64,
) -> Result<wprs_feeds::Response> {
    use super::options::unslash;
    let post = if id > 0 {
        wprs_theme::comments::get_post(ctx, id).map_err(|e| e.to_string())?
    } else {
        None
    };
    let post_type = post.as_ref().map(|p| lossy(&field(p, "post_type")));
    let mut admin =
        match super::screens::bootstrap(ctx, "post.php", post_type.as_deref().unwrap_or(""))? {
            Ok(admin) => admin,
            Err(denied) => return Ok(denied),
        };
    let posted = |name: &str| {
        request
            .post
            .get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec()))
            .cloned()
    };
    if let (Some(posted_type), Some(post_type)) = (posted("post_type"), &post_type)
        && !matches!(&posted_type, Value::String(s) if *s == post_type.as_bytes())
    {
        return super::screens::die(
            ctx,
            &admin,
            "A post type mismatch has been detected.",
            Some("Sorry, you are not allowed to edit this item."),
            400,
        );
    }
    for hook in [
        "check_admin_referer",
        "enter_title_here",
        "use_block_editor_for_post_type",
        "use_block_editor_for_post",
        "gutenberg_can_edit_post_type",
        "edit_post",
        "post_updated",
        "pre_post_update",
        "save_post",
        "wp_insert_post",
        "wp_insert_post_data",
        "add_meta_boxes",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let headers = super::page::response_headers(ctx, &admin)?;
    let respond = |body: String, headers: Vec<(String, String)>| wprs_feeds::Response {
        status: 200,
        headers,
        body: body.into_bytes(),
    };
    let nonce = request
        .request_slashed("_wpnonce")
        .map(|n| unslash(&n))
        .unwrap_or_default();
    let valid = super::media_ajax::verify_nonce(ctx, &nonce, "add-post")?;
    // get_post_type_object( 'post' )->cap->create_posts.
    if !admin.can(ctx, "edit_posts")? {
        return Ok(respond(String::new(), headers));
    }
    if !valid {
        let out = quick_press_with(
            ctx,
            &mut admin,
            Some((
                "Unable to submit this form, please refresh and try again.",
                "error",
            )),
        )?;
        return Ok(respond(out, headers));
    }
    let Some(post) = post else {
        let out = quick_press_with(
            ctx,
            &mut admin,
            Some((
                "You attempted to edit an item that does not exist. Perhaps it was deleted?",
                "error",
            )),
        )?;
        return Ok(respond(out, headers));
    };
    if post_type.as_deref() != Some("post") {
        let out = quick_press_with(ctx, &mut admin, Some(("Invalid post type.", "error")))?;
        return Ok(respond(out, headers));
    }
    let status = field(&post, "post_status");
    if !matches!(status.as_slice(), b"auto-draft" | b"draft") {
        let out = quick_press_with(
            ctx,
            &mut admin,
            Some(("Draft could not be updated.", "error")),
        )?;
        return Ok(respond(out, headers));
    }
    // trim() of the slashed fields.
    let text = |name: &str| -> Vec<u8> {
        match posted(name) {
            Some(Value::String(s)) => s,
            _ => Vec::new(),
        }
    };
    let title = text("post_title");
    let content = text("content");
    let trim = |v: &[u8]| -> Vec<u8> {
        let ws = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
        let start = v.iter().position(|b| !ws(b)).unwrap_or(v.len());
        let end = v.iter().rposition(|b| !ws(b)).map_or(start, |e| e + 1);
        v[start..end].to_vec()
    };
    let empty = |v: &[u8]| v.is_empty() || v == b"0";
    let trimmed_content = trim(&content);
    if empty(&trim(&title)) && empty(&trimmed_content) {
        let out = quick_press_with(
            ctx,
            &mut admin,
            Some((
                "Cannot create a draft post with empty title and content.",
                "error",
            )),
        )?;
        return Ok(respond(out, headers));
    }
    // Wrap Quick Draft content in a Paragraph block.
    let content = if !empty(&trimmed_content)
        && !trimmed_content
            .windows(21)
            .any(|w| w == b"<!-- wp:paragraph -->")
    {
        let mut lines = Vec::new();
        let mut i = 0;
        while i < trimmed_content.len() {
            match trimmed_content[i] {
                b'\r' if trimmed_content.get(i + 1) == Some(&b'\n') => {
                    lines.extend_from_slice(b"<br />");
                    i += 1;
                }
                b'\r' | b'\n' => lines.extend_from_slice(b"<br />"),
                b => lines.push(b),
            }
            i += 1;
        }
        let mut wrapped = b"<!-- wp:paragraph -->".to_vec();
        wrapped.extend(lines);
        wrapped.extend_from_slice(b"<!-- /wp:paragraph -->");
        wrapped
    } else {
        content
    };
    // edit_post().
    let uid = admin.user_id;
    if !wprs_auth::capabilities::current_user_can(ctx, b"edit_post", &[Value::Int(id)])
        .map_err(|e| e.to_string())?
    {
        return super::screens::die(
            ctx,
            &admin,
            "Sorry, you are not allowed to edit this post.",
            None,
            500,
        );
    }
    // _wp_translate_postdata( true ): no posted status keeps the previous
    // one, an auto-draft becoming a draft.
    let comment_status = option_bytes(ctx, "default_comment_status")?;
    let ping_status = option_bytes(ctx, "default_ping_status")?;
    // update_post_meta( $post_id, '_edit_last', get_current_user_id() ).
    wprs_rest::media_writes::set_meta(
        ctx,
        id,
        "_edit_last",
        &Value::String(uid.to_string().into_bytes()),
    )
    .map_err(|e| e.to_string())?;
    let saved = wprs_rest::wp_update_post_fields(
        ctx,
        id,
        vec![
            ("post_title", unslash(&title)),
            ("post_content", unslash(&content)),
            ("post_status", b"draft".to_vec()),
            ("post_author", uid.to_string().into_bytes()),
            ("comment_status", comment_status),
            ("ping_status", ping_status),
        ],
    )
    .map_err(|e| e.to_string())?;
    if saved.is_err() {
        let out = quick_press_with(ctx, &mut admin, Some(("Unable to save draft.", "error")))?;
        return Ok(respond(out, headers));
    }
    // _fix_attachment_links() returns early for drafts.
    super::edit_form_blocks::set_post_lock(ctx, id, uid)?;
    if admin.can(ctx, "edit_others_posts")? && admin.can(ctx, "publish_posts")? {
        // unstick_post(): remove from sticky_posts if present.
        let sticky = wprs_options::get(ctx, "sticky_posts", None).map_err(|e| e.to_string())?;
        if let Value::Array(ids) = sticky
            && ids.iter().any(|(_, v)| v.to_int() == id)
        {
            let mut filtered = wprs_php::PhpArray::new();
            let mut idx = 0i64;
            for (_, v) in ids.iter() {
                if v.to_int() != id {
                    filtered.insert(wprs_php::Key::Int(idx), v.clone());
                    idx += 1;
                }
            }
            wprs_options::update(ctx, "sticky_posts", Value::Array(filtered), &Value::Null)
                .map_err(|e| e.to_string())?;
        }
    }
    let out = quick_press_with(
        ctx,
        &mut admin,
        Some(("Draft created successfully.", "success")),
    )?;
    Ok(respond(out, headers))
}

/// wp_dashboard_primary() through wp_dashboard_cached_rss_widget(): the
/// cached output, else (outside Ajax) the loading notice, else the two
/// feeds, which cannot be fetched (SPEC §6.21), as RSS errors, cached for
/// twelve hours.
pub fn primary_feeds(ctx: &mut Ctx, doing_ajax: bool) -> Result<String> {
    for hook in [
        "dashboard_primary_link",
        "dashboard_primary_feed",
        "dashboard_primary_title",
        "dashboard_secondary_link",
        "dashboard_secondary_feed",
        "dashboard_secondary_title",
        "dashboard_secondary_items",
        "wp_feed_options",
        "wp_feed_cache_transient_lifetime",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let key = format!(
        "dash_v2_{}",
        wprs_feeds::rss2::md5_hex(b"dashboard_primary_en_US")
    );
    let cached = wprs_options::transients::get(ctx, &key).map_err(|e| e.to_string())?;
    if let Value::String(s) = cached {
        return Ok(lossy(&s));
    }
    if !doing_ajax {
        return Ok("<p class=\"widget-loading hide-if-no-js\">Loading&hellip;</p><div class=\"notice notice-error inline hide-if-js\"><p>This widget requires JavaScript.</p></div>".into());
    }
    let mut out = String::new();
    for url in ["https://wprs.dev/", "https://wprs.dev/"] {
        // wp_widget_rss_output(): fetch_feed()'s SimplePie error.
        let message = esc_html(
            ctx,
            format!("WP HTTP Error: {}", super::screen_ajax::blocked(url)).as_bytes(),
        )?;
        out.push_str(&format!(
            "<div class=\"rss-widget\"><p><strong>RSS Error:</strong> {message}</p></div>"
        ));
    }
    wprs_options::transients::set(
        ctx,
        &key,
        Value::String(out.clone().into_bytes()),
        &Value::Int(12 * 3600),
    )
    .map_err(|e| e.to_string())?;
    Ok(out)
}

/// index.php's notice after "Remind me later" on the admin email check: shown
/// only within a minute of the postponement.
fn remind_later_notice(ctx: &mut Ctx) -> Result<String> {
    let query = lossy(&ctx.request_uri.clone());
    let Some((_, query)) = query.split_once('?') else {
        return Ok(String::new());
    };
    let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
    let set = get
        .get(&wprs_php::Key::from_bytes(
            b"admin_email_remind_later".to_vec(),
        ))
        .is_some_and(Value::to_bool);
    if !set {
        return Ok(String::new());
    }
    require_unhooked(ctx, "admin_email_remind_interval")?;
    let interval = 3 * 86_400;
    let postponed = option(ctx, "admin_email_lifespan")?.to_int();
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    if now - (postponed - interval) >= 60 {
        return Ok(String::new());
    }
    require_unhooked(ctx, "human_time_diff")?;
    let when = super::themes::human_time_diff(interval);
    Ok(format!(
        "<div class=\"notice notice-success is-dismissible\"><p>The admin email verification page will reappear after {when}.</p></div>"
    ))
}
