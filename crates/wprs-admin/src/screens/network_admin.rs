//! Full WordPress Multisite Network Admin UI (`wp-admin/network/*`),
//! `wp-admin/my-sites.php`, and `wp-admin/network.php` (when multisite is enabled).
//!
//! Reuses `wprs_admin::ms_admin` and `wprs_admin::ms_list_tables` for table
//! columns, views, row actions, site navigation tabs, and setup steps.

use super::Result;
use super::multisite_ops::{self, CreateSiteArgs, SiteRecord};
use super::page::{self, Admin, esc_attr, esc_html, esc_url, lossy};
use crate::Ctx;
use std::collections::BTreeMap;
use wprs_admin::ms_admin::{
    NetworkStep1Config, NetworkStep2Config, UserBlogSummary, choose_primary_blog,
    network_edit_site_nav, network_step1, network_step2,
};
use wprs_admin::ms_list_tables::{
    MsSiteRecord, MsThemeRecord, MsUserRecord, MsUserSiteRecord, WpMsSitesListTable,
    WpMsThemesListTable, WpMsUsersListTable,
};
use wprs_feeds::Response;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;

fn parse_form(body: &[u8]) -> PhpArray {
    wprs_php::functions::parse_str_arrays(body)
}

fn parse_query(query: &str) -> PhpArray {
    wprs_php::functions::parse_str_arrays(query.as_bytes())
}

fn param(arr: &PhpArray, name: &str) -> String {
    match arr.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => String::from_utf8_lossy(s).into_owned(),
        Some(Value::Int(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn param_list(arr: &PhpArray, name: &str) -> Vec<String> {
    match arr.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::Array(sub)) => sub
            .iter()
            .map(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .collect(),
        Some(Value::String(s)) if !s.is_empty() => vec![String::from_utf8_lossy(s).into_owned()],
        _ => Vec::new(),
    }
}

fn col_str(row: &wprs_query::Row, name: &str) -> String {
    row.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| v.as_deref())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default()
}

fn col_i64(row: &wprs_query::Row, name: &str) -> i64 {
    col_str(row, name).trim().parse::<i64>().unwrap_or(0)
}

fn site_opt_str(ctx: &mut Ctx, key: &str, default: &str) -> String {
    match wprs_options::site::get(ctx, key, Value::String(default.as_bytes().to_vec())) {
        Ok(Value::String(s)) => String::from_utf8_lossy(&s).into_owned(),
        Ok(Value::Int(n)) => n.to_string(),
        Ok(Value::Bool(true)) => "1".to_string(),
        Ok(Value::Bool(false)) => String::new(),
        _ => default.to_string(),
    }
}

fn verify_nonce(ctx: &mut Ctx, token: &str, action: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    let user_id = ctx.current_user;
    let session_tok = ctx
        .cookies
        .iter()
        .find(|(n, _)| n.starts_with(b"wordpress_logged_in_"))
        .map(|(_, v)| wprs_auth::cookie::session_token(Some(v.as_slice())))
        .unwrap_or_default();
    wprs_auth::cookie::wp_verify_nonce(
        ctx,
        token.as_bytes(),
        &Value::String(action.as_bytes().to_vec()),
        user_id,
        &session_tok,
    )
    .ok()
    .flatten()
    .is_some()
}

fn make_nonce(ctx: &mut Ctx, action: &str) -> Result<String> {
    page::nonce(ctx, action)
}

fn redirect_network(ctx: &mut Ctx, admin: &Admin, rel: &str) -> Result<Response> {
    let headers = page::response_headers(ctx, admin)?;
    let url = multisite_ops::network_admin_url(ctx, rel);
    crate::login::redirect(ctx, headers, url.into_bytes(), 302)
}

fn redirect_url(ctx: &mut Ctx, admin: &Admin, url: &str) -> Result<Response> {
    let headers = page::response_headers(ctx, admin)?;
    crate::login::redirect(ctx, headers, url.as_bytes().to_vec(), 302)
}

fn esc_net_url(ctx: &mut Ctx, rel: &str) -> Result<String> {
    let url = multisite_ops::network_admin_url(ctx, rel);
    esc_url(ctx, url.as_bytes())
}

fn esc_opt_attr(ctx: &mut Ctx, key: &str, def: &str) -> Result<String> {
    let val = site_opt_str(ctx, key, def);
    esc_attr(ctx, val.as_bytes())
}

fn esc_opt_html(ctx: &mut Ctx, key: &str, def: &str) -> Result<String> {
    let val = site_opt_str(ctx, key, def);
    esc_html(ctx, val.as_bytes())
}

/// Render a complete WordPress Network Admin page with authentic top bar,
/// Network Admin sidebar navigation, and `.wrap` body.
fn render_network_page(
    ctx: &mut Ctx,
    admin: &Admin,
    title: &str,
    active_slug: &str,
    content_html: &str,
) -> Result<Response> {
    let net_name = site_opt_str(ctx, "site_name", "My Network");
    let net_name_esc = esc_html(ctx, net_name.as_bytes())?;
    let title_esc = esc_html(ctx, title.as_bytes())?;
    let site_root = multisite_ops::network_site_url(ctx, "");
    let site_root_trim = site_root.trim_end_matches('/');
    let net_admin_base = multisite_ops::network_admin_url(ctx, "");
    let main_admin_url = format!("{site_root_trim}/wp-admin/");
    let my_sites_url = format!("{site_root_trim}/wp-admin/my-sites.php");

    let nav_items: &[(&str, &str, &str, &str)] = &[
        ("index.php", "Dashboard", "dashicons-dashboard", "index.php"),
        (
            "sites.php",
            "Sites",
            "dashicons-admin-multisite",
            "sites.php",
        ),
        ("users.php", "Users", "dashicons-admin-users", "users.php"),
        (
            "themes.php",
            "Themes",
            "dashicons-admin-appearance",
            "themes.php",
        ),
        (
            "plugins.php",
            "Plugins",
            "dashicons-admin-plugins",
            "plugins.php",
        ),
        (
            "settings.php",
            "Settings",
            "dashicons-admin-settings",
            "settings.php",
        ),
    ];

    let mut menu_html = String::from(
        "<div id=\"adminmenumain\" role=\"navigation\" aria-label=\"Main menu\">\
         <div id=\"adminmenuback\"></div>\
         <div id=\"adminmenuwrap\">\
         <ul id=\"adminmenu\">",
    );
    for (slug, label, icon, href) in nav_items {
        let is_current = active_slug == *slug
            || (*slug == "sites.php" && active_slug.starts_with("site-"))
            || (*slug == "users.php" && active_slug.starts_with("user-"))
            || (*slug == "settings.php" && active_slug == "setup.php")
            || (*slug == "index.php" && active_slug == "upgrade.php");
        let li_class = if is_current {
            "wp-has-current-submenu wp-menu-open menu-top"
        } else {
            "wp-not-current-submenu menu-top"
        };
        let a_class = if is_current {
            "wp-has-current-submenu wp-menu-open menu-top"
        } else {
            "wp-not-current-submenu menu-top"
        };
        let full_href = esc_url(ctx, format!("{net_admin_base}{href}").as_bytes())?;
        let rendered_icon = wprs_admin::icons::resolve_menu_icon(icon);
        menu_html.push_str(&format!(
            "<li class=\"{li_class}\"><a href=\"{full_href}\" class=\"{a_class}\">\
             <div class=\"wp-menu-image{img_class}\"{img_style} aria-hidden=\"true\">{img}</div>\
             <div class=\"wp-menu-name\">{label}</div></a>",
            img_class = rendered_icon.img_class,
            img_style = rendered_icon.img_style,
            img = rendered_icon.img,
        ));
        // Submenus
        let subs: &[(&str, &str)] = match *slug {
            "index.php" => &[("Home", "index.php"), ("Upgrade Network", "upgrade.php")],
            "sites.php" => &[("All Sites", "sites.php"), ("Add New Site", "site-new.php")],
            "users.php" => &[("All Users", "users.php"), ("Add New User", "user-new.php")],
            "settings.php" => &[
                ("Network Settings", "settings.php"),
                ("Network Setup", "setup.php"),
            ],
            _ => &[],
        };
        if !subs.is_empty() {
            menu_html.push_str("<ul class=\"wp-submenu wp-submenu-wrap\">");
            for (sub_label, sub_href) in subs {
                let sub_cur = if active_slug == *sub_href {
                    " class=\"current\""
                } else {
                    ""
                };
                let full_sub = esc_url(ctx, format!("{net_admin_base}{sub_href}").as_bytes())?;
                menu_html.push_str(&format!(
                    "<li{sub_cur}><a href=\"{full_sub}\"{sub_cur}>{sub_label}</a></li>"
                ));
            }
            menu_html.push_str("</ul>");
        }
        menu_html.push_str("</li>");
    }
    menu_html.push_str("</ul></div></div>");

    let my_sites_esc = esc_url(ctx, my_sites_url.as_bytes())?;
    let main_admin_esc = esc_url(ctx, main_admin_url.as_bytes())?;
    let net_home_esc = esc_url(ctx, net_admin_base.as_bytes())?;
    let body = format!(
        "<!DOCTYPE html>\n\
         <html lang=\"en-US\">\n\
         <head>\n\
         <meta http-equiv=\"Content-Type\" content=\"text/html; charset=UTF-8\" />\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1.0\">\n\
         <title>{title_esc} &lsaquo; {net_name_esc} &#8212; WPRS</title>\n\
         <link rel=\"stylesheet\" href=\"{site_root_trim}/wp-includes/css/dashicons.min.css\" media=\"all\" />\n\
         <link rel=\"stylesheet\" href=\"{site_root_trim}/wp-includes/css/admin-bar.min.css\" media=\"all\" />\n\
         <link rel=\"stylesheet\" href=\"{site_root_trim}/wp-includes/css/buttons.min.css\" media=\"all\" />\n\
         <link rel=\"stylesheet\" href=\"{site_root_trim}/wp-admin/css/common.min.css\" media=\"all\" />\n\
         <link rel=\"stylesheet\" href=\"{site_root_trim}/wp-admin/css/forms.min.css\" media=\"all\" />\n\
         <link rel=\"stylesheet\" href=\"{site_root_trim}/wp-admin/css/list-tables.min.css\" media=\"all\" />\n\
         <link rel=\"stylesheet\" href=\"{site_root_trim}/wp-admin/css/dashboard.min.css\" media=\"all\" />\n\
         <link rel=\"stylesheet\" href=\"{site_root_trim}/wp-admin/css/themes.min.css\" media=\"all\" />\n\
         <link rel=\"stylesheet\" href=\"{site_root_trim}/wp-admin/css/l10n.min.css\" media=\"all\" />\n\
         </head>\n\
         <body class=\"wp-admin wp-core-ui network-admin admin-bar admin-color-fresh\">\n\
         <div id=\"wpwrap\">\n\
         {menu_html}\n\
         <div id=\"wpcontent\">\n\
         <div id=\"wpadminbar\" class=\"nojq\">\n\
           <div class=\"quicklinks\" id=\"wp-toolbar\" role=\"navigation\" aria-label=\"Toolbar\">\n\
             <ul id=\"wp-admin-bar-root-default\" class=\"ab-top-menu\">\n\
               <li id=\"wp-admin-bar-my-sites\"><a class=\"ab-item\" href=\"{my_sites_esc}\">My Sites</a></li>\n\
               <li id=\"wp-admin-bar-network-admin\"><a class=\"ab-item\" href=\"{net_home_esc}\">Network Admin: {net_name_esc}</a></li>\n\
               <li id=\"wp-admin-bar-site-name\"><a class=\"ab-item\" href=\"{main_admin_esc}\">Main Site Dashboard</a></li>\n\
             </ul>\n\
           </div>\n\
         </div>\n\
         <div id=\"wpbody\" role=\"main\">\n\
         <div id=\"wpbody-content\">\n\
         {content_html}\n\
         <div class=\"clear\"></div>\n\
         </div>\n\
         </div>\n\
         </div>\n\
         <div id=\"wpfooter\" role=\"contentinfo\">\n\
           <p id=\"footer-left\" class=\"alignleft\"><span id=\"footer-thankyou\">Thank you for creating with <a href=\"https://wprs.dev/\">WPRS</a>.</span></p>\n\
           <p id=\"footer-upgrade\" class=\"alignright\">Version 7.2</p>\n\
           <div class=\"clear\"></div>\n\
         </div>\n\
         </div>\n\
         </body>\n\
         </html>\n"
    );
    let headers = page::response_headers(ctx, admin)?;
    Ok(Response {
        status: 200,
        headers,
        body: body.into_bytes(),
    })
}

/// The capability core checks at the top of a network screen that
/// wp-admin/network/menu.php does not list, so the menu gate lets it through:
/// the site-*.php tabs (`manage_sites`), the settings form target and the
/// network setup screen.
fn unlisted_screen_capability(base: &str) -> Option<&'static str> {
    match base {
        "site-info.php" | "site-users.php" | "site-themes.php" | "site-settings.php" => {
            Some("manage_sites")
        }
        "edit.php" => Some("manage_network_options"),
        "setup.php" => Some("setup_network"),
        _ => None,
    }
}

/// Dispatch all `/wp-admin/network/*.php` screens when `ctx.is_multisite` is true.
pub(crate) fn serve_network_screen(
    ctx: &mut Ctx,
    pagenow: &'static str,
    query: &str,
) -> Result<Response> {
    let can_manage_network = wprs_auth::capabilities::current_user_can(ctx, b"manage_network", &[])
        .map_err(|e| e.to_string())?;
    if !can_manage_network {
        return super::screens::access_denied(ctx);
    }
    let admin = match super::screens::bootstrap(ctx, pagenow, query)? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let base = pagenow.strip_prefix("network/").unwrap_or(pagenow);
    if let Some(cap) = unlisted_screen_capability(base)
        && !has_network_cap(ctx, cap)?
    {
        return super::screens::access_denied(ctx);
    }
    match base {
        "index.php" | "admin.php" => network_dashboard(ctx, &admin, query),
        "sites.php" => network_sites(ctx, &admin, query),
        "site-new.php" => network_site_new(ctx, &admin, query),
        "site-info.php" => network_site_info(ctx, &admin, query),
        "site-users.php" => network_site_users(ctx, &admin, query),
        "site-themes.php" => network_site_themes(ctx, &admin, query),
        "site-settings.php" => network_site_settings(ctx, &admin, query),
        "users.php" => network_users(ctx, &admin, query),
        "user-new.php" => network_user_new(ctx, &admin, query),
        "user-edit.php" | "profile.php" => {
            network_user_edit(ctx, &admin, query, base == "profile.php")
        }
        "themes.php" => network_themes(ctx, &admin, query),
        "plugins.php" => network_plugins(ctx, &admin, query),
        "settings.php" | "edit.php" => network_settings(ctx, &admin, query),
        "setup.php" => network_setup(ctx, &admin, query),
        "upgrade.php" => network_upgrade(ctx, &admin, query),
        "update-core.php" if super::wprs_update::active() => {
            let mut admin = admin;
            match super::wprs_update::network_screen(ctx, &mut admin, query)? {
                super::wprs_update::NetworkOutcome::Html(content) => {
                    render_network_page(ctx, &admin, "WPRS Updates", "index.php", &content)
                }
                super::wprs_update::NetworkOutcome::Response(response) => Ok(response),
                super::wprs_update::NetworkOutcome::Denied => super::screens::die(
                    ctx,
                    &admin,
                    "Sorry, you are not allowed to update this site.",
                    None,
                    403,
                ),
            }
        }
        "update-core.php" | "update.php" => render_network_page(
            ctx,
            &admin,
            "WPRS Updates",
            "index.php",
            "<div class=\"wrap\"><h1>WPRS Updates</h1><p>You have the latest version of WPRS (7.2).</p></div>",
        ),
        "plugin-editor.php" | "theme-editor.php" => {
            super::screens::die(ctx, &admin, "File editing is disabled in WPRS.", None, 403)
        }
        "plugin-install.php" | "theme-install.php" => render_network_page(
            ctx,
            &admin,
            "Install Extensions",
            base,
            "<div class=\"wrap\"><h1>Install Extensions</h1><p>Plugins and themes in WPRS are compiled into the binary (SPEC &sect;2.3).</p></div>",
        ),
        _ => render_network_page(
            ctx,
            &admin,
            "About WPRS",
            "index.php",
            "<div class=\"wrap\"><h1>About WPRS 1.0.0</h1><p>WPRS Multisite Network Admin.</p></div>",
        ),
    }
}

/// `wp-admin/network/index.php` — Network Dashboard + Right Now widget.
fn network_dashboard(ctx: &mut Ctx, admin: &Admin, _query: &str) -> Result<Response> {
    let site_count = multisite_ops::count_sites(ctx)?;
    let user_count = multisite_ops::count_users(ctx)?;
    let sites_url = esc_net_url(ctx, "sites.php")?;
    let site_new_url = esc_net_url(ctx, "site-new.php")?;
    let users_url = esc_net_url(ctx, "users.php")?;
    let user_new_url = esc_net_url(ctx, "user-new.php")?;

    let site_word = if site_count == 1 { "site" } else { "sites" };
    let user_word = if user_count == 1 { "user" } else { "users" };
    let html = format!(
        "<div class=\"wrap\">\n\
         <h1>Dashboard</h1>\n\
         <div id=\"dashboard-widgets-wrap\">\n\
           <div id=\"dashboard-widgets\" class=\"metabox-holder\">\n\
             <div class=\"postbox-container\">\n\
               <div id=\"network_dashboard_right_now\" class=\"postbox\">\n\
                 <div class=\"postbox-header\"><h2 class=\"hndle\">Right Now</h2></div>\n\
                 <div class=\"inside\">\n\
                   <ul class=\"subsubsub\">\n\
                     <li><a href=\"{site_new_url}\">Create a New Site</a> | </li>\n\
                     <li><a href=\"{user_new_url}\">Create a New User</a></li>\n\
                   </ul>\n\
                   <p class=\"youhave\">You have {site_count} {site_word} and {user_count} {user_word}.</p>\n\
                   <form action=\"{users_url}\" method=\"get\" class=\"search-box\">\n\
                     <p>\n\
                       <label class=\"screen-reader-text\" for=\"all-users\">Search Users:</label>\n\
                       <input type=\"search\" id=\"all-users\" name=\"s\" value=\"\" />\n\
                       <input type=\"submit\" class=\"button\" value=\"Search Users\" />\n\
                     </p>\n\
                   </form>\n\
                   <form action=\"{sites_url}\" method=\"get\" class=\"search-box\">\n\
                     <p>\n\
                       <label class=\"screen-reader-text\" for=\"all-blogs\">Search Sites:</label>\n\
                       <input type=\"search\" id=\"all-blogs\" name=\"s\" value=\"\" />\n\
                       <input type=\"submit\" class=\"button\" value=\"Search Sites\" />\n\
                     </p>\n\
                   </form>\n\
                 </div>\n\
               </div>\n\
             </div>\n\
           </div>\n\
         </div>\n\
         </div>"
    );
    render_network_page(ctx, admin, "Dashboard", "index.php", &html)
}

/// `wp-admin/network/sites.php` — Sites List Table + row & bulk actions.
fn network_sites(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    let get = parse_query(query);
    let post = if ctx.method == "POST" {
        parse_form(&ctx.rest_body.0)
    } else {
        PhpArray::new()
    };

    // Handle single-site GET/POST actions (`sites.php?action=archiveblog&id=2&_wpnonce=...`)
    let action = {
        let g = param(&get, "action");
        if !g.is_empty() && g != "-1" {
            g
        } else {
            let p1 = param(&post, "action");
            if !p1.is_empty() && p1 != "-1" {
                p1
            } else {
                param(&post, "action2")
            }
        }
    };

    if ctx.method == "POST" && !action.is_empty() && action != "-1" {
        let nonce_val = param(&post, "_wpnonce");
        if !verify_nonce(ctx, &nonce_val, "bulk-sites") {
            return super::screens::die(
                ctx,
                admin,
                "The link you followed has expired.",
                None,
                403,
            );
        }
        let ids = param_list(&post, "allblogs");
        for raw_id in ids {
            let Ok(blog_id) = raw_id.parse::<i64>() else {
                continue;
            };
            if blog_id <= 1 {
                continue;
            }
            match action.as_str() {
                "delete" => {
                    let _ = multisite_ops::delete_site(ctx, blog_id, true);
                }
                "spam" => {
                    let _ = multisite_ops::update_site_status(ctx, blog_id, "spam", 1);
                }
                "notspam" => {
                    let _ = multisite_ops::update_site_status(ctx, blog_id, "spam", 0);
                }
                "archive" => {
                    let _ = multisite_ops::update_site_status(ctx, blog_id, "archived", 1);
                }
                "unarchive" => {
                    let _ = multisite_ops::update_site_status(ctx, blog_id, "archived", 0);
                }
                _ => {}
            }
        }
        return redirect_network(
            ctx,
            admin,
            &format!("sites.php?updated=true&action={action}"),
        );
    }

    if ctx.method == "GET" && !action.is_empty() && action != "-1" {
        let id = param(&get, "id").parse::<i64>().unwrap_or(0);
        let nonce_val = param(&get, "_wpnonce");
        if id > 1 && verify_nonce(ctx, &nonce_val, &format!("{action}_{id}")) {
            match action.as_str() {
                "archiveblog" => multisite_ops::update_site_status(ctx, id, "archived", 1)?,
                "unarchiveblog" => multisite_ops::update_site_status(ctx, id, "archived", 0)?,
                "spamblog" => multisite_ops::update_site_status(ctx, id, "spam", 1)?,
                "unspamblog" => multisite_ops::update_site_status(ctx, id, "spam", 0)?,
                "deactivateblog" => multisite_ops::update_site_status(ctx, id, "deleted", 1)?,
                "activateblog" => multisite_ops::update_site_status(ctx, id, "deleted", 0)?,
                "deleteblog" => multisite_ops::delete_site(ctx, id, true)?,
                _ => {}
            }
            return redirect_network(
                ctx,
                admin,
                &format!("sites.php?updated=true&action={action}"),
            );
        }
    }

    let search = param(&get, "s").to_ascii_lowercase();
    let status_filter = param(&get, "status");
    let all_sites = multisite_ops::list_sites(ctx, None)?;

    let mut counts: BTreeMap<String, i64> = BTreeMap::new();
    counts.insert("all".into(), all_sites.len() as i64);
    for s in &all_sites {
        if s.public != 0 {
            *counts.entry("public".into()).or_default() += 1;
        }
        if s.archived != 0 {
            *counts.entry("archived".into()).or_default() += 1;
        }
        if s.mature != 0 {
            *counts.entry("mature".into()).or_default() += 1;
        }
        if s.spam != 0 {
            *counts.entry("spam".into()).or_default() += 1;
        }
        if s.deleted != 0 {
            *counts.entry("deleted".into()).or_default() += 1;
        }
    }

    let mut ms_records: Vec<MsSiteRecord> = Vec::new();
    for s in &all_sites {
        let matches_status = match status_filter.as_str() {
            "public" => s.public != 0,
            "archived" => s.archived != 0,
            "mature" => s.mature != 0,
            "spam" => s.spam != 0,
            "deleted" => s.deleted != 0,
            _ => true,
        };
        if !matches_status {
            continue;
        }
        let (blogname, _url) = multisite_ops::site_name_and_url(ctx, s);
        if !search.is_empty()
            && !s.domain.to_ascii_lowercase().contains(&search)
            && !s.path.to_ascii_lowercase().contains(&search)
            && !blogname.to_ascii_lowercase().contains(&search)
        {
            continue;
        }
        ms_records.push(MsSiteRecord {
            blog_id: s.blog_id,
            site_id: s.site_id,
            domain: s.domain.clone(),
            path: s.path.clone(),
            registered: s.registered.clone(),
            last_updated: s.last_updated.clone(),
            public: s.public != 0,
            archived: s.archived != 0,
            mature: s.mature != 0,
            spam: s.spam != 0,
            deleted: s.deleted != 0,
            blogname,
            blogdescription: String::new(),
            user_count: 1,
        });
    }

    let mut table = WpMsSitesListTable::new();
    table.is_subdomain = ctx.subdomain_install;
    table.requested_status = status_filter.clone();
    let views = table.get_views(&counts);
    let _bulk = table.get_bulk_actions(true);
    let _cols = table.get_columns(ctx, false);

    let net_base = multisite_ops::network_admin_url(ctx, "");
    let scheme = multisite_ops::network_scheme(ctx);
    let site_new_url = esc_url(ctx, format!("{net_base}site-new.php").as_bytes())?;
    let sites_url = esc_url(ctx, format!("{net_base}sites.php").as_bytes())?;
    let bulk_nonce = make_nonce(ctx, "bulk-sites")?;

    let mut notice = String::new();
    if param(&get, "updated") == "true" {
        notice.push_str("<div id=\"message\" class=\"updated notice is-dismissible\"><p>Site status updated.</p></div>");
    }

    let mut views_html = String::from("<ul class=\"subsubsub\">");
    let mut first_v = true;
    for (_, v) in views.iter() {
        if !first_v {
            views_html.push_str(" | ");
        }
        first_v = false;
        views_html.push_str("<li>");
        views_html.push_str(&lossy(&v.to_string_bytes()));
        views_html.push_str("</li>");
    }
    views_html.push_str("</ul>");

    let mut rows_html = String::new();
    for rec in &ms_records {
        let id = rec.blog_id;
        let disp = esc_html(ctx, rec.display_url().as_bytes())?;
        let name_esc = esc_html(ctx, rec.blogname.as_bytes())?;
        let edit_href = esc_url(ctx, format!("{net_base}site-info.php?id={id}").as_bytes())?;
        let users_href = esc_url(ctx, format!("{net_base}site-users.php?id={id}").as_bytes())?;
        let visit_href = esc_url(
            ctx,
            format!("{scheme}://{}{}", rec.domain, rec.path).as_bytes(),
        )?;
        let dash_href = esc_url(
            ctx,
            format!("{scheme}://{}{}wp-admin/", rec.domain, rec.path).as_bytes(),
        )?;

        let mut states = Vec::new();
        if id == 1 {
            states.push("Main");
        }
        if rec.archived {
            states.push("Archived");
        }
        if rec.spam {
            states.push("Spam");
        }
        if rec.deleted {
            states.push("Deleted");
        }
        if rec.mature {
            states.push("Mature");
        }
        let state_str = if states.is_empty() {
            String::new()
        } else {
            format!(
                " &mdash; <span class=\"post-state\">{}</span>",
                states.join(", ")
            )
        };

        let mut actions = vec![
            format!("<span class=\"edit\"><a href=\"{edit_href}\">Edit</a></span>"),
            format!("<span class=\"backend\"><a href=\"{dash_href}\">Dashboard</a></span>"),
            format!("<span class=\"view\"><a href=\"{visit_href}\">Visit</a></span>"),
        ];
        if id > 1 {
            let (arch_act, arch_lbl) = if rec.archived {
                ("unarchiveblog", "Unarchive")
            } else {
                ("archiveblog", "Archive")
            };
            let n_arch = make_nonce(ctx, &format!("{arch_act}_{id}"))?;
            actions.push(format!(
                "<span class=\"archive\"><a href=\"{sites_url}?action={arch_act}&amp;id={id}&amp;_wpnonce={n_arch}\">{arch_lbl}</a></span>"
            ));
            let (spam_act, spam_lbl) = if rec.spam {
                ("unspamblog", "Not Spam")
            } else {
                ("spamblog", "Spam")
            };
            let n_spam = make_nonce(ctx, &format!("{spam_act}_{id}"))?;
            actions.push(format!(
                "<span class=\"spam\"><a href=\"{sites_url}?action={spam_act}&amp;id={id}&amp;_wpnonce={n_spam}\">{spam_lbl}</a></span>"
            ));
            let (del_act, del_lbl) = if rec.deleted {
                ("activateblog", "Activate")
            } else {
                ("deactivateblog", "Deactivate")
            };
            let n_deact = make_nonce(ctx, &format!("{del_act}_{id}"))?;
            actions.push(format!(
                "<span class=\"deactivate\"><a href=\"{sites_url}?action={del_act}&amp;id={id}&amp;_wpnonce={n_deact}\">{del_lbl}</a></span>"
            ));
            let n_del = make_nonce(ctx, &format!("deleteblog_{id}"))?;
            actions.push(format!(
                "<span class=\"delete\"><a href=\"{sites_url}?action=deleteblog&amp;id={id}&amp;_wpnonce={n_del}\">Delete</a></span>"
            ));
        }

        let cb = table.column_cb(rec, id == 1);
        let reg_esc = esc_html(ctx, rec.registered.as_bytes())?;
        let upd_esc = esc_html(ctx, rec.last_updated.as_bytes())?;
        rows_html.push_str(&format!(
            "<tr>\
             <th scope=\"row\" class=\"check-column\">{cb}</th>\
             <td class=\"blogname column-blogname has-row-actions column-primary\">\
               <strong><a href=\"{edit_href}\" class=\"edit\">{disp}</a>{state_str}</strong>\
               <div>{name_esc}</div>\
               <div class=\"row-actions\">{}</div>\
             </td>\
             <td class=\"lastupdated column-lastupdated\">{upd_esc}</td>\
             <td class=\"registered column-registered\">{reg_esc}</td>\
             <td class=\"users column-users\"><a href=\"{users_href}\">Users</a></td>\
             </tr>",
            actions.join(" | ")
        ));
    }
    if rows_html.is_empty() {
        rows_html.push_str(&format!(
            "<tr class=\"no-items\"><td class=\"colspanchange\" colspan=\"5\">{}</td></tr>",
            table.no_items()
        ));
    }

    let search_esc = esc_attr(ctx, search.as_bytes())?;
    let html = format!(
        "<div class=\"wrap\">\n\
         <h1 class=\"wp-heading-inline\">Sites</h1>\n\
         <a href=\"{site_new_url}\" class=\"page-title-action\">Add Site</a>\n\
         <hr class=\"wp-header-end\">\n\
         {notice}\n\
         {views_html}\n\
         <form method=\"get\" action=\"{sites_url}\">\n\
           <p class=\"search-box\">\n\
             <label class=\"screen-reader-text\" for=\"site-search-input\">Search Sites:</label>\n\
             <input type=\"search\" id=\"site-search-input\" name=\"s\" value=\"{search_esc}\" />\n\
             <input type=\"submit\" id=\"search-submit\" class=\"button\" value=\"Search Sites\" />\n\
           </p>\n\
         </form>\n\
         <form id=\"form-site-list\" action=\"{sites_url}\" method=\"post\">\n\
           <input type=\"hidden\" name=\"_wpnonce\" value=\"{bulk_nonce}\" />\n\
           <div class=\"tablenav top\">\n\
             <div class=\"alignleft actions bulkactions\">\n\
               <select name=\"action\">\n\
                 <option value=\"-1\">Bulk actions</option>\n\
                 <option value=\"delete\">Delete</option>\n\
                 <option value=\"spam\">Mark as spam</option>\n\
                 <option value=\"notspam\">Not spam</option>\n\
                 <option value=\"archive\">Archive</option>\n\
                 <option value=\"unarchive\">Unarchive</option>\n\
               </select>\n\
               <input type=\"submit\" id=\"doaction\" class=\"button action\" value=\"Apply\" />\n\
             </div>\n\
           </div>\n\
           <table class=\"wp-list-table widefat fixed striped sites\">\n\
             <thead><tr>\
               <td id=\"cb\" class=\"manage-column column-cb check-column\"><input type=\"checkbox\" /></td>\
               <th scope=\"col\" class=\"manage-column column-blogname column-primary\">URL</th>\
               <th scope=\"col\" class=\"manage-column column-lastupdated\">Last Updated</th>\
               <th scope=\"col\" class=\"manage-column column-registered\">Registered</th>\
               <th scope=\"col\" class=\"manage-column column-users\">Users</th>\
             </tr></thead>\n\
             <tbody id=\"the-list\">{rows_html}</tbody>\n\
           </table>\n\
         </form>\n\
         </div>"
    );
    render_network_page(ctx, admin, "Sites", "sites.php", &html)
}

/// `wp-admin/network/site-new.php` — Add New Site form + POST handler.
fn network_site_new(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    let get = parse_query(query);
    let mut error_msg = String::new();

    if ctx.method == "POST" {
        let post = parse_form(&ctx.rest_body.0);
        let nonce_val = param(&post, "_wpnonce_add-blog");
        if !verify_nonce(ctx, &nonce_val, "add-blog") {
            return super::screens::die(
                ctx,
                admin,
                "The link you followed has expired.",
                None,
                403,
            );
        }
        // Fields may come as `blog[domain]`, `blog[title]`, `blog[email]` or flat `domain`/`title`/`email`.
        let (raw_slug, title, email) = match post.get(&Key::from_bytes(b"blog".to_vec())) {
            Some(Value::Array(blog)) => (
                param(blog, "domain"),
                param(blog, "title"),
                param(blog, "email"),
            ),
            _ => (
                param(&post, "domain"),
                param(&post, "title"),
                param(&post, "email"),
            ),
        };
        let slug = multisite_ops::sanitize_site_slug(&raw_slug);
        if slug.is_empty() {
            error_msg = "Missing or invalid site address.".to_string();
        } else if title.trim().is_empty() {
            error_msg = "Missing site title.".to_string();
        } else if !wprs_formatting::email::is_email(ctx, email.trim().as_bytes()).to_bool() {
            error_msg = "Invalid email address.".to_string();
        } else {
            let base = ctx.base_prefix();
            let esc_email =
                String::from_utf8_lossy(&wprs_db::esc_sql(email.trim().as_bytes())).into_owned();
            let existing_uid = ctx
                .query_rows(&format!(
                    "SELECT ID FROM `{base}users` WHERE user_email = '{esc_email}' LIMIT 1"
                ))
                .map_err(|e| e.to_string())?
                .first()
                .map(|r| col_i64(r, "ID") as u64);

            let user_id = match existing_uid {
                Some(uid) if uid > 0 => uid,
                _ => {
                    let login = email
                        .split('@')
                        .next()
                        .unwrap_or("siteadmin")
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                        .collect::<String>();
                    let login = if login.is_empty() {
                        format!("user_{slug}")
                    } else {
                        login
                    };
                    let (uid, _) =
                        multisite_ops::create_network_user(ctx, &login, email.trim(), None)?;
                    uid
                }
            };

            let net_domain = multisite_ops::current_network_domain(ctx);
            let net_path = multisite_ops::current_network_path(ctx);
            let scheme = multisite_ops::network_scheme(ctx);
            let (domain, path) = if ctx.subdomain_install {
                (format!("{slug}.{net_domain}"), "/".to_string())
            } else {
                (
                    net_domain,
                    format!("{}{slug}/", net_path.trim_end_matches('/')),
                )
            };

            match multisite_ops::create_site(
                ctx,
                &CreateSiteArgs {
                    domain,
                    path,
                    title: title.trim().to_string(),
                    user_id,
                    network_id: ctx.network_id.max(1),
                    public: true,
                    scheme,
                    default_theme: "twentytwentyfive".to_string(),
                    admin_email: email.trim().to_string(),
                },
            ) {
                Ok(blog_id) => {
                    return redirect_network(
                        ctx,
                        admin,
                        &format!("site-new.php?update=added&id={blog_id}"),
                    );
                }
                Err(err) => error_msg = err,
            }
        }
    }

    let mut notice = String::new();
    if param(&get, "update") == "added" {
        let new_id = param(&get, "id").parse::<i64>().unwrap_or(0);
        let edit_url = esc_net_url(ctx, &format!("site-info.php?id={new_id}"))?;
        notice.push_str(&format!(
            "<div id=\"message\" class=\"updated notice is-dismissible\"><p>Site added. <a href=\"{edit_url}\">Edit Site</a></p></div>"
        ));
    }
    if !error_msg.is_empty() {
        let err_esc = esc_html(ctx, error_msg.as_bytes())?;
        notice.push_str(&format!(
            "<div class=\"notice notice-error\"><p>{err_esc}</p></div>"
        ));
    }

    let nonce = make_nonce(ctx, "add-blog")?;
    let action_url = esc_net_url(ctx, "site-new.php?action=add-site")?;
    let net_domain_raw = multisite_ops::current_network_domain(ctx);
    let net_domain = esc_html(ctx, net_domain_raw.as_bytes())?;
    let addr_field = if ctx.subdomain_install {
        format!(
            "<input name=\"blog[domain]\" type=\"text\" class=\"regular-text ltr\" id=\"site-address\" required />.{net_domain}"
        )
    } else {
        format!(
            "{net_domain}/<input name=\"blog[domain]\" type=\"text\" class=\"regular-text ltr\" id=\"site-address\" required />"
        )
    };

    let html = format!(
        "<div class=\"wrap\">\n\
         <h1 id=\"add-new-site\">Add Site</h1>\n\
         {notice}\n\
         <form method=\"post\" action=\"{action_url}\">\n\
           <input type=\"hidden\" name=\"_wpnonce_add-blog\" value=\"{nonce}\" />\n\
           <table class=\"form-table\" role=\"presentation\">\n\
             <tr class=\"form-field form-required\">\n\
               <th scope=\"row\"><label for=\"site-address\">Site Address (URL) <span class=\"required\">*</span></label></th>\n\
               <td>{addr_field}</td>\n\
             </tr>\n\
             <tr class=\"form-field form-required\">\n\
               <th scope=\"row\"><label for=\"site-title\">Site Title <span class=\"required\">*</span></label></th>\n\
               <td><input name=\"blog[title]\" type=\"text\" class=\"regular-text\" id=\"site-title\" required /></td>\n\
             </tr>\n\
             <tr class=\"form-field form-required\">\n\
               <th scope=\"row\"><label for=\"admin-email\">Admin Email <span class=\"required\">*</span></label></th>\n\
               <td><input name=\"blog[email]\" type=\"email\" class=\"regular-text\" id=\"admin-email\" required /></td>\n\
             </tr>\n\
           </table>\n\
           <p class=\"submit\"><input type=\"submit\" name=\"add-site\" id=\"add-site\" class=\"button button-primary\" value=\"Add Site\" /></p>\n\
         </form>\n\
         </div>"
    );
    render_network_page(ctx, admin, "Add Site", "site-new.php", &html)
}

fn site_edit_tabs(ctx: &mut Ctx, site: &SiteRecord, selected: &str) -> String {
    let net_base = multisite_ops::network_admin_url(ctx, "");
    let pagenow = format!("{selected}.php");
    network_edit_site_nav(ctx, site.blog_id, selected, &pagenow, &net_base, true)
}

fn has_network_cap(ctx: &mut Ctx, cap: &str) -> Result<bool> {
    wprs_auth::capabilities::current_user_can(ctx, cap.as_bytes(), &[]).map_err(|e| e.to_string())
}

/// `wp-admin/network/site-info.php` — Edit Site Info tab.
fn network_site_info(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    if !has_network_cap(ctx, "manage_sites")? {
        return super::screens::access_denied(ctx);
    }
    let get = parse_query(query);
    let id = param(&get, "id").parse::<i64>().unwrap_or(1);
    let Some(mut site) = multisite_ops::get_site_record(ctx, id)? else {
        return super::screens::die(ctx, admin, "The requested site does not exist.", None, 404);
    };

    if ctx.method == "POST" {
        let post = parse_form(&ctx.rest_body.0);
        let nonce_val = param(&post, "_wpnonce");
        if !verify_nonce(ctx, &nonce_val, "edit-site") {
            return super::screens::die(
                ctx,
                admin,
                "The link you followed has expired.",
                None,
                403,
            );
        }
        let blog = match post.get(&Key::from_bytes(b"blog".to_vec())) {
            Some(Value::Array(arr)) => arr.clone(),
            _ => post.clone(),
        };
        let domain = {
            let d = param(&blog, "domain");
            if d.is_empty() { site.domain.clone() } else { d }
        };
        let path = {
            let p = param(&blog, "path");
            if p.is_empty() { site.path.clone() } else { p }
        };
        let registered = {
            let r = param(&blog, "registered");
            if r.is_empty() {
                site.registered.clone()
            } else {
                r
            }
        };
        let last_updated = {
            let u = param(&blog, "last_updated");
            if u.is_empty() {
                site.last_updated.clone()
            } else {
                u
            }
        };
        let flag = |name: &str| if param(&blog, name) == "1" { 1 } else { 0 };
        multisite_ops::update_site_info(
            ctx,
            id,
            &domain,
            &path,
            &registered,
            &last_updated,
            flag("public"),
            flag("archived"),
            flag("mature"),
            flag("spam"),
            flag("deleted"),
        )?;
        return redirect_network(ctx, admin, &format!("site-info.php?id={id}&update=updated"));
    }

    if let Some(fresh) = multisite_ops::get_site_record(ctx, id)? {
        site = fresh;
    }
    let (blogname, _) = multisite_ops::site_name_and_url(ctx, &site);
    let title_esc = esc_html(ctx, format!("Edit Site: {blogname}").as_bytes())?;
    let tabs = site_edit_tabs(ctx, &site, "site-info");
    let nonce = make_nonce(ctx, "edit-site")?;
    let action_url = esc_net_url(ctx, &format!("site-info.php?id={id}"))?;
    let notice = if param(&get, "update") == "updated" {
        "<div id=\"message\" class=\"updated notice is-dismissible\"><p>Site info updated.</p></div>"
    } else {
        ""
    };
    let domain_esc = esc_attr(ctx, site.domain.as_bytes())?;
    let path_esc = esc_attr(ctx, site.path.as_bytes())?;
    let reg_esc = esc_attr(ctx, site.registered.as_bytes())?;
    let upd_esc = esc_attr(ctx, site.last_updated.as_bytes())?;
    let chk = |v: i64| if v != 0 { " checked=\"checked\"" } else { "" };

    let html = format!(
        "<div class=\"wrap\">\n\
         <h1 id=\"edit-site\">{title_esc}</h1>\n\
         {tabs}\n\
         {notice}\n\
         <form method=\"post\" action=\"{action_url}\">\n\
           <input type=\"hidden\" name=\"_wpnonce\" value=\"{nonce}\" />\n\
           <input type=\"hidden\" name=\"id\" value=\"{id}\" />\n\
           <table class=\"form-table\" role=\"presentation\">\n\
             <tr><th scope=\"row\"><label for=\"domain\">Site Address (Domain)</label></th>\
                 <td><input name=\"blog[domain]\" type=\"text\" id=\"domain\" value=\"{domain_esc}\" class=\"regular-text\" /></td></tr>\n\
             <tr><th scope=\"row\"><label for=\"path\">Path</label></th>\
                 <td><input name=\"blog[path]\" type=\"text\" id=\"path\" value=\"{path_esc}\" class=\"regular-text\" /></td></tr>\n\
             <tr><th scope=\"row\"><label for=\"registered\">Registered</label></th>\
                 <td><input name=\"blog[registered]\" type=\"text\" id=\"registered\" value=\"{reg_esc}\" class=\"regular-text\" /></td></tr>\n\
             <tr><th scope=\"row\"><label for=\"last_updated\">Last Updated</label></th>\
                 <td><input name=\"blog[last_updated]\" type=\"text\" id=\"last_updated\" value=\"{upd_esc}\" class=\"regular-text\" /></td></tr>\n\
             <tr><th scope=\"row\">Attributes</th><td>\
               <fieldset>\
                 <label><input type=\"checkbox\" name=\"blog[public]\" value=\"1\"{} /> Public</label><br />\
                 <label><input type=\"checkbox\" name=\"blog[archived]\" value=\"1\"{} /> Archived</label><br />\
                 <label><input type=\"checkbox\" name=\"blog[spam]\" value=\"1\"{} /> Spam</label><br />\
                 <label><input type=\"checkbox\" name=\"blog[deleted]\" value=\"1\"{} /> Deleted</label><br />\
                 <label><input type=\"checkbox\" name=\"blog[mature]\" value=\"1\"{} /> Mature</label>\
               </fieldset>\
             </td></tr>\n\
           </table>\n\
           <p class=\"submit\"><input type=\"submit\" class=\"button button-primary\" value=\"Save Changes\" /></p>\n\
         </form>\n\
         </div>",
        chk(site.public),
        chk(site.archived),
        chk(site.spam),
        chk(site.deleted),
        chk(site.mature),
    );
    render_network_page(ctx, admin, "Edit Site Info", "site-info.php", &html)
}

/// `wp-admin/network/site-users.php` — Site Users tab.
fn network_site_users(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    if !has_network_cap(ctx, "manage_sites")? {
        return super::screens::access_denied(ctx);
    }
    let get = parse_query(query);
    let id = param(&get, "id").parse::<i64>().unwrap_or(1);
    let Some(site) = multisite_ops::get_site_record(ctx, id)? else {
        return super::screens::die(ctx, admin, "The requested site does not exist.", None, 404);
    };

    if ctx.method == "POST" {
        let post = parse_form(&ctx.rest_body.0);
        let action = param(&get, "action");
        let action = if action.is_empty() {
            param(&post, "action")
        } else {
            action
        };
        let nonce_val = param(&post, "_wpnonce");
        if !verify_nonce(ctx, &nonce_val, "site-users") {
            return super::screens::die(
                ctx,
                admin,
                "The link you followed has expired.",
                None,
                403,
            );
        }
        match action.as_str() {
            "adduser" => {
                let username = param(&post, "newuser");
                let role = {
                    let r = param(&post, "new_role");
                    if r.is_empty() {
                        "subscriber".to_string()
                    } else if matches!(
                        r.as_str(),
                        "administrator" | "editor" | "author" | "contributor" | "subscriber"
                    ) || wprs_auth::roles::exists(
                        ctx,
                        &Value::String(r.as_bytes().to_vec()),
                    )
                    .unwrap_or(false)
                    {
                        r
                    } else {
                        return super::screens::die(
                            ctx,
                            admin,
                            "Invalid role specified.",
                            None,
                            400,
                        );
                    }
                };
                if let Some(uid) = wprs_model::user::username_exists(ctx, username.as_bytes())
                    .map_err(|e| e.to_string())?
                {
                    multisite_ops::add_user_to_blog(ctx, id, uid, &role)?;
                    return redirect_network(
                        ctx,
                        admin,
                        &format!("site-users.php?id={id}&update=adduser"),
                    );
                }
            }
            "remove" => {
                let uid = param(&post, "user_id").parse::<u64>().unwrap_or(0);
                if uid > 0 {
                    multisite_ops::remove_user_from_blog(ctx, id, uid)?;
                    return redirect_network(
                        ctx,
                        admin,
                        &format!("site-users.php?id={id}&update=remove"),
                    );
                }
            }
            _ => {}
        }
    }

    let (blogname, _) = multisite_ops::site_name_and_url(ctx, &site);
    let title_esc = esc_html(ctx, format!("Edit Site: {blogname}").as_bytes())?;
    let tabs = site_edit_tabs(ctx, &site, "site-users");
    let nonce = make_nonce(ctx, "site-users")?;
    let action_url = esc_net_url(ctx, &format!("site-users.php?id={id}"))?;

    let base = ctx.base_prefix();
    let bp = ctx.database.blog_prefix(id);
    let cap_key = format!("{bp}capabilities");
    let esc_cap = String::from_utf8_lossy(&wprs_db::esc_sql(cap_key.as_bytes())).into_owned();
    let rows = ctx
        .query_rows(&format!(
            "SELECT u.ID, u.user_login, u.display_name, u.user_email, m.meta_value \
             FROM `{base}users` u INNER JOIN `{base}usermeta` m ON u.ID = m.user_id \
             WHERE m.meta_key = '{esc_cap}' ORDER BY u.ID ASC"
        ))
        .map_err(|e| e.to_string())?;

    let mut rows_html = String::new();
    for row in &rows {
        let uid = col_i64(row, "ID");
        let login = esc_html(ctx, col_str(row, "user_login").as_bytes())?;
        let name = esc_html(ctx, col_str(row, "display_name").as_bytes())?;
        let email = esc_html(ctx, col_str(row, "user_email").as_bytes())?;
        let role_raw = col_str(row, "meta_value");
        let role_esc = esc_html(ctx, role_raw.as_bytes())?;
        rows_html.push_str(&format!(
            "<tr><td><strong>{login}</strong></td><td>{name}</td><td>{email}</td><td>{role_esc}</td>\
             <td><form method=\"post\" action=\"{action_url}\" style=\"display:inline\">\
             <input type=\"hidden\" name=\"_wpnonce\" value=\"{nonce}\" />\
             <input type=\"hidden\" name=\"action\" value=\"remove\" />\
             <input type=\"hidden\" name=\"user_id\" value=\"{uid}\" />\
             <button type=\"submit\" class=\"button-link\">Remove</button></form></td></tr>"
        ));
    }
    if rows_html.is_empty() {
        rows_html.push_str("<tr><td colspan=\"5\">No users found for this site.</td></tr>");
    }

    let notice = match param(&get, "update").as_str() {
        "adduser" => {
            "<div id=\"message\" class=\"updated notice is-dismissible\"><p>User has been added to your site.</p></div>"
        }
        "remove" => {
            "<div id=\"message\" class=\"updated notice is-dismissible\"><p>User removed from this site.</p></div>"
        }
        _ => "",
    };

    let html = format!(
        "<div class=\"wrap\">\n\
         <h1 id=\"edit-site\">{title_esc}</h1>\n\
         {tabs}\n\
         {notice}\n\
         <table class=\"wp-list-table widefat fixed striped users\">\n\
           <thead><tr><th>Username</th><th>Name</th><th>Email</th><th>Role</th><th>Actions</th></tr></thead>\n\
           <tbody>{rows_html}</tbody>\n\
         </table>\n\
         <h2 id=\"add-existing-user\">Add Existing User</h2>\n\
         <form method=\"post\" action=\"{action_url}\">\n\
           <input type=\"hidden\" name=\"_wpnonce\" value=\"{nonce}\" />\n\
           <input type=\"hidden\" name=\"action\" value=\"adduser\" />\n\
           <table class=\"form-table\" role=\"presentation\">\n\
             <tr><th><label for=\"newuser\">Username</label></th>\
                 <td><input type=\"text\" id=\"newuser\" name=\"newuser\" class=\"regular-text\" required /></td></tr>\n\
             <tr><th><label for=\"new_role\">Role</label></th>\
                 <td><select name=\"new_role\" id=\"new_role\">\
                   <option value=\"subscriber\">Subscriber</option>\
                   <option value=\"contributor\">Contributor</option>\
                   <option value=\"author\">Author</option>\
                   <option value=\"editor\">Editor</option>\
                   <option value=\"administrator\">Administrator</option>\
                 </select></td></tr>\n\
           </table>\n\
           <p class=\"submit\"><input type=\"submit\" class=\"button button-primary\" value=\"Add User\" /></p>\n\
         </form>\n\
         </div>"
    );
    render_network_page(ctx, admin, "Site Users", "site-users.php", &html)
}

fn available_theme_slugs() -> Vec<(&'static str, &'static str, &'static str)> {
    let mut list = vec![
        ("twentytwentyfive", "Twenty Twenty-Five", "1.4"),
        ("twentytwentyfour", "Twenty Twenty-Four", "1.3"),
        ("twentytwentythree", "Twenty Twenty-Three", "1.6"),
    ];
    if let Some(classic) = super::INSTALLED_CLASSIC_THEMES.get() {
        for slug in classic {
            if slug == "twentytwentyone" {
                list.push(("twentytwentyone", "Twenty Twenty-One", "2.4"));
            }
        }
    }
    list
}

/// `wp-admin/network/site-themes.php` — Site Themes tab.
fn network_site_themes(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    if !has_network_cap(ctx, "manage_sites")? {
        return super::screens::access_denied(ctx);
    }
    let get = parse_query(query);
    let id = param(&get, "id").parse::<i64>().unwrap_or(1);
    let Some(site) = multisite_ops::get_site_record(ctx, id)? else {
        return super::screens::die(ctx, admin, "The requested site does not exist.", None, 404);
    };

    let action = param(&get, "action");
    if !action.is_empty() {
        let theme = param(&get, "theme");
        let nonce_val = param(&get, "_wpnonce");
        if !theme.is_empty() && verify_nonce(ctx, &nonce_val, &format!("{action}-theme_{theme}")) {
            match action.as_str() {
                "enable" => multisite_ops::set_blog_theme_enabled(ctx, id, &theme, true)?,
                "disable" => multisite_ops::set_blog_theme_enabled(ctx, id, &theme, false)?,
                _ => {}
            }
            return redirect_network(ctx, admin, &format!("site-themes.php?id={id}&enabled=1"));
        }
    }

    let (blogname, _) = multisite_ops::site_name_and_url(ctx, &site);
    let title_esc = esc_html(ctx, format!("Edit Site: {blogname}").as_bytes())?;
    let tabs = site_edit_tabs(ctx, &site, "site-themes");
    let net_allowed = multisite_ops::get_network_allowed_themes(ctx)?;
    let blog_allowed = multisite_ops::get_blog_allowed_themes(ctx, id)?;
    let base_url = esc_net_url(ctx, &format!("site-themes.php?id={id}"))?;

    let mut rows_html = String::new();
    for (slug, name, ver) in available_theme_slugs() {
        if net_allowed.contains(slug) {
            continue;
        }
        let is_enabled = blog_allowed.contains(slug);
        let (act, lbl) = if is_enabled {
            ("disable", "Disable")
        } else {
            ("enable", "Enable")
        };
        let n = make_nonce(ctx, &format!("{act}-theme_{slug}"))?;
        let status = if is_enabled { "Enabled" } else { "Disabled" };
        rows_html.push_str(&format!(
            "<tr><td><strong>{name}</strong> (<code>{slug}</code>)</td><td>{ver}</td><td>{status}</td>\
             <td><a href=\"{base_url}&amp;action={act}&amp;theme={slug}&amp;_wpnonce={n}\">{lbl}</a></td></tr>"
        ));
    }
    if rows_html.is_empty() {
        rows_html
            .push_str("<tr><td colspan=\"4\">All available themes are network-enabled.</td></tr>");
    }

    let html = format!(
        "<div class=\"wrap\">\n\
         <h1 id=\"edit-site\">{title_esc}</h1>\n\
         {tabs}\n\
         <p>Network enabled themes are not shown on this screen.</p>\n\
         <table class=\"wp-list-table widefat fixed striped themes\">\n\
           <thead><tr><th>Theme</th><th>Version</th><th>Status</th><th>Action</th></tr></thead>\n\
           <tbody>{rows_html}</tbody>\n\
         </table>\n\
         </div>"
    );
    render_network_page(ctx, admin, "Site Themes", "site-themes.php", &html)
}

/// `wp-admin/network/site-settings.php` — Site Settings tab (direct `wp_{id}_options` editor).
fn network_site_settings(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    if !has_network_cap(ctx, "manage_sites")? {
        return super::screens::access_denied(ctx);
    }
    let get = parse_query(query);
    let id = param(&get, "id").parse::<i64>().unwrap_or(1);
    let Some(site) = multisite_ops::get_site_record(ctx, id)? else {
        return super::screens::die(ctx, admin, "The requested site does not exist.", None, 404);
    };

    if ctx.method == "POST" {
        let post = parse_form(&ctx.rest_body.0);
        let nonce_val = param(&post, "_wpnonce");
        if !verify_nonce(ctx, &nonce_val, "edit-site") {
            return super::screens::die(
                ctx,
                admin,
                "The link you followed has expired.",
                None,
                403,
            );
        }
        if let Some(Value::Array(opts)) = post.get(&Key::from_bytes(b"option".to_vec())) {
            ctx.switch_to_blog(id);
            for (k, v) in opts.iter() {
                if let Key::String(name_bytes) = k {
                    let name = String::from_utf8_lossy(name_bytes);
                    if name.starts_with('_') || name == "wprs_db_version" || name == "db_version" {
                        continue;
                    }
                    let _ = wprs_options::update(ctx, &name, v.clone(), &Value::Null);
                }
            }
            ctx.restore_current_blog();
        }
        return redirect_network(
            ctx,
            admin,
            &format!("site-settings.php?id={id}&update=updated"),
        );
    }

    let (blogname, _) = multisite_ops::site_name_and_url(ctx, &site);
    let title_esc = esc_html(ctx, format!("Edit Site: {blogname}").as_bytes())?;
    let tabs = site_edit_tabs(ctx, &site, "site-settings");
    let nonce = make_nonce(ctx, "edit-site")?;
    let action_url = esc_net_url(ctx, &format!("site-settings.php?id={id}"))?;
    let notice = if param(&get, "update") == "updated" {
        "<div id=\"message\" class=\"updated notice is-dismissible\"><p>Site options updated.</p></div>"
    } else {
        ""
    };

    let bp = ctx.database.blog_prefix(id);
    let opt_rows = ctx
        .query_rows(&format!(
            "SELECT option_name, option_value FROM `{bp}options` \
             WHERE option_name NOT LIKE '\\_%' ORDER BY option_name ASC LIMIT 200"
        ))
        .map_err(|e| e.to_string())?;

    let mut rows_html = String::new();
    for row in &opt_rows {
        let name = col_str(row, "option_name");
        let val = col_str(row, "option_value");
        let name_esc = esc_html(ctx, name.as_bytes())?;
        let name_attr = esc_attr(ctx, name.as_bytes())?;
        let val_esc = esc_attr(ctx, val.as_bytes())?;
        let disabled = if val.starts_with('{') || val.starts_with('[') || name == "wprs_db_version"
        {
            " disabled=\"disabled\""
        } else {
            ""
        };
        rows_html.push_str(&format!(
            "<tr class=\"form-field\">\
             <th scope=\"row\"><label for=\"opt-{name_attr}\">{name_esc}</label></th>\
             <td><input class=\"regular-text\" name=\"option[{name_attr}]\" id=\"opt-{name_attr}\" type=\"text\" value=\"{val_esc}\"{disabled} /></td>\
             </tr>"
        ));
    }

    let html = format!(
        "<div class=\"wrap\">\n\
         <h1 id=\"edit-site\">{title_esc}</h1>\n\
         {tabs}\n\
         {notice}\n\
         <form method=\"post\" action=\"{action_url}\">\n\
           <input type=\"hidden\" name=\"_wpnonce\" value=\"{nonce}\" />\n\
           <table class=\"form-table\" role=\"presentation\">{rows_html}</table>\n\
           <p class=\"submit\"><input type=\"submit\" class=\"button button-primary\" value=\"Save Changes\" /></p>\n\
         </form>\n\
         </div>"
    );
    render_network_page(ctx, admin, "Site Settings", "site-settings.php", &html)
}

/// `wp-admin/network/users.php` — Network Users list table.
fn network_users(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    let get = parse_query(query);
    let action = param(&get, "action");
    if !action.is_empty() {
        let uid = param(&get, "id").parse::<i64>().unwrap_or(0);
        let nonce_val = param(&get, "_wpnonce");
        if uid > 0 && verify_nonce(ctx, &nonce_val, &format!("{action}_{uid}")) {
            let base = ctx.base_prefix();
            let is_target_super =
                wprs_auth::capabilities::is_super_admin(ctx, uid).unwrap_or(false);
            match action.as_str() {
                "spamuser" if uid as u64 != ctx.current_user && !is_target_super => {
                    let _ = ctx.query_execute(&format!(
                        "UPDATE `{base}users` SET user_status = 1 WHERE ID = {uid}"
                    ));
                }
                "notspamuser" => {
                    let _ = ctx.query_execute(&format!(
                        "UPDATE `{base}users` SET user_status = 0 WHERE ID = {uid}"
                    ));
                }
                "deleteuser" if uid as u64 != ctx.current_user && !is_target_super => {
                    let _ = ctx.query_execute(&format!(
                        "DELETE FROM `{base}usermeta` WHERE user_id = {uid}"
                    ));
                    let _ =
                        ctx.query_execute(&format!("DELETE FROM `{base}users` WHERE ID = {uid}"));
                }
                _ => {}
            }
            return redirect_network(ctx, admin, "users.php?updated=true");
        }
    }

    let search = param(&get, "s").to_ascii_lowercase();
    let base = ctx.base_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT ID, user_login, display_name, user_email, user_registered, user_status \
             FROM `{base}users` ORDER BY ID ASC"
        ))
        .map_err(|e| e.to_string())?;

    let mut super_logins = std::collections::HashSet::new();
    if let Ok(Value::Array(arr)) = wprs_auth::capabilities::get_super_admins(ctx) {
        for (_, v) in arr.iter() {
            super_logins.insert(String::from_utf8_lossy(&v.to_string_bytes()).into_owned());
        }
    }

    let table = WpMsUsersListTable::new();
    let _cols = table.get_columns(ctx);
    let _bulk = table.get_bulk_actions(true);

    let net_base = multisite_ops::network_admin_url(ctx, "");
    let users_url = esc_url(ctx, format!("{net_base}users.php").as_bytes())?;
    let user_new_url = esc_url(ctx, format!("{net_base}user-new.php").as_bytes())?;

    let mut rows_html = String::new();
    for row in &rows {
        let uid = col_i64(row, "ID");
        let login = col_str(row, "user_login");
        let display = col_str(row, "display_name");
        let email = col_str(row, "user_email");
        let reg = col_str(row, "user_registered");
        let is_spam = col_i64(row, "user_status") != 0;
        if !search.is_empty()
            && !login.to_ascii_lowercase().contains(&search)
            && !email.to_ascii_lowercase().contains(&search)
            && !display.to_ascii_lowercase().contains(&search)
        {
            continue;
        }
        let is_super = super_logins.contains(&login);
        let blogs = multisite_ops::get_user_blogs(ctx, uid as u64).unwrap_or_default();
        let site_recs: Vec<MsUserSiteRecord> = blogs
            .iter()
            .map(|(s, _name, _url)| MsUserSiteRecord {
                userblog_id: s.blog_id,
                site_id: s.site_id,
                domain: s.domain.clone(),
                path: s.path.clone(),
                archived: s.archived != 0,
                mature: s.mature != 0,
                spam: s.spam != 0,
                deleted: s.deleted != 0,
            })
            .collect();
        let urec = MsUserRecord {
            id: uid,
            user_login: login.clone(),
            first_name: display.clone(),
            last_name: String::new(),
            user_email: email.clone(),
            user_registered: reg.clone(),
            spam: is_spam,
            deleted: false,
            is_super_admin: is_super,
            sites: site_recs,
        };
        let edit_url = format!("{net_base}user-edit.php?user_id={uid}");
        let cb = table.column_cb(&urec);
        let col_u = table.column_username(&urec, true, &edit_url);
        let col_n = table.column_name(&urec);
        let col_e = table.column_email(&urec);
        let col_r = table.column_registered(&urec);
        let col_b = table.column_blogs(ctx, &urec, &net_base);
        let n_del = make_nonce(ctx, &format!("deleteuser_{uid}"))?;
        let del_action = if uid as u64 != ctx.current_user && !is_super {
            format!(
                " | <span class=\"delete\"><a href=\"{users_url}?action=deleteuser&amp;id={uid}&amp;_wpnonce={n_del}\">Delete</a></span>"
            )
        } else {
            String::new()
        };
        let edit_esc = esc_url(ctx, edit_url.as_bytes())?;
        rows_html.push_str(&format!(
            "<tr>\
             <th scope=\"row\" class=\"check-column\">{cb}</th>\
             <td class=\"username column-username has-row-actions column-primary\">{col_u}\
               <div class=\"row-actions\"><span class=\"edit\"><a href=\"{edit_esc}\">Edit</a></span>{del_action}</div>\
             </td>\
             <td class=\"name column-name\">{col_n}</td>\
             <td class=\"email column-email\">{col_e}</td>\
             <td class=\"registered column-registered\">{col_r}</td>\
             <td class=\"blogs column-blogs\">{col_b}</td>\
             </tr>"
        ));
    }

    let notice = if param(&get, "updated") == "true" {
        "<div id=\"message\" class=\"updated notice is-dismissible\"><p>User updated.</p></div>"
    } else {
        ""
    };
    let search_esc = esc_attr(ctx, search.as_bytes())?;
    let html = format!(
        "<div class=\"wrap\">\n\
         <h1 class=\"wp-heading-inline\">Users</h1>\n\
         <a href=\"{user_new_url}\" class=\"page-title-action\">Add User</a>\n\
         <hr class=\"wp-header-end\">\n\
         {notice}\n\
         <form method=\"get\" action=\"{users_url}\">\n\
           <p class=\"search-box\">\n\
             <label class=\"screen-reader-text\" for=\"all-user-search-input\">Search Users:</label>\n\
             <input type=\"search\" id=\"all-user-search-input\" name=\"s\" value=\"{search_esc}\" />\n\
             <input type=\"submit\" class=\"button\" value=\"Search Users\" />\n\
           </p>\n\
         </form>\n\
         <table class=\"wp-list-table widefat fixed striped users\">\n\
           <thead><tr>\
             <td class=\"manage-column column-cb check-column\"><input type=\"checkbox\" /></td>\
             <th scope=\"col\">Username</th>\
             <th scope=\"col\">Name</th>\
             <th scope=\"col\">Email</th>\
             <th scope=\"col\">Registered</th>\
             <th scope=\"col\">Sites</th>\
           </tr></thead>\n\
           <tbody>{rows_html}</tbody>\n\
         </table>\n\
         </div>"
    );
    render_network_page(ctx, admin, "Users", "users.php", &html)
}

/// `wp-admin/network/user-new.php` — Add New Network User.
fn network_user_new(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    let get = parse_query(query);
    let mut error_msg = String::new();

    if ctx.method == "POST" {
        let post = parse_form(&ctx.rest_body.0);
        let nonce_val = param(&post, "_wpnonce_add-user");
        if !verify_nonce(ctx, &nonce_val, "add-user") {
            return super::screens::die(
                ctx,
                admin,
                "The link you followed has expired.",
                None,
                403,
            );
        }
        let (login, email) = match post.get(&Key::from_bytes(b"user".to_vec())) {
            Some(Value::Array(u)) => (param(u, "username"), param(u, "email")),
            _ => (param(&post, "username"), param(&post, "email")),
        };
        match multisite_ops::create_network_user(ctx, &login, &email, None) {
            Ok((uid, _)) => {
                return redirect_network(
                    ctx,
                    admin,
                    &format!("user-new.php?update=added&id={uid}"),
                );
            }
            Err(err) => error_msg = err,
        }
    }

    let mut notice = String::new();
    if param(&get, "update") == "added" {
        notice.push_str(
            "<div id=\"message\" class=\"updated notice is-dismissible\"><p>User added.</p></div>",
        );
    }
    if !error_msg.is_empty() {
        let err_esc = esc_html(ctx, error_msg.as_bytes())?;
        notice.push_str(&format!(
            "<div class=\"notice notice-error\"><p>{err_esc}</p></div>"
        ));
    }
    let nonce = make_nonce(ctx, "add-user")?;
    let action_url = esc_net_url(ctx, "user-new.php?action=add-user")?;
    let html = format!(
        "<div class=\"wrap\">\n\
         <h1 id=\"add-new-user\">Add User</h1>\n\
         {notice}\n\
         <form method=\"post\" action=\"{action_url}\">\n\
           <input type=\"hidden\" name=\"_wpnonce_add-user\" value=\"{nonce}\" />\n\
           <table class=\"form-table\" role=\"presentation\">\n\
             <tr class=\"form-field form-required\">\n\
               <th scope=\"row\"><label for=\"username\">Username <span class=\"required\">*</span></label></th>\
               <td><input type=\"text\" class=\"regular-text\" name=\"user[username]\" id=\"username\" required /></td>\n\
             </tr>\n\
             <tr class=\"form-field form-required\">\n\
               <th scope=\"row\"><label for=\"email\">Email <span class=\"required\">*</span></label></th>\n\
               <td><input type=\"email\" class=\"regular-text\" name=\"user[email]\" id=\"email\" required /></td>\n\
             </tr>\n\
           </table>\n\
           <p class=\"submit\"><input type=\"submit\" name=\"add-user\" id=\"add-user\" class=\"button button-primary\" value=\"Add User\" /></p>\n\
         </form>\n\
         </div>"
    );
    render_network_page(ctx, admin, "Add User", "user-new.php", &html)
}

/// `wp-admin/network/user-edit.php` (and `network/profile.php`) — Edit User + Super Admin toggle.
fn network_user_edit(
    ctx: &mut Ctx,
    admin: &Admin,
    query: &str,
    own_profile: bool,
) -> Result<Response> {
    let get = parse_query(query);
    let user_id = if own_profile {
        ctx.current_user as i64
    } else {
        param(&get, "user_id")
            .parse::<i64>()
            .unwrap_or(ctx.current_user as i64)
    };
    // map_meta_cap( 'edit_user' ) on multisite: users edit themselves, anyone
    // else needs manage_network_users. The Super Admin row is for other users
    // and needs manage_network_options (user-edit.php).
    let is_self = user_id == ctx.current_user as i64;
    if !is_self && !has_network_cap(ctx, "manage_network_users")? {
        return super::screens::die(
            ctx,
            admin,
            "Sorry, you are not allowed to edit this user.",
            None,
            403,
        );
    }
    let can_set_super = !own_profile
        && !is_self
        && has_network_cap(ctx, "manage_network_options")?
        && wprs_auth::capabilities::is_super_admin(ctx, 0).map_err(|e| e.to_string())?;
    let base = ctx.base_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT ID, user_login, display_name, user_email FROM `{base}users` WHERE ID = {user_id} LIMIT 1"
        ))
        .map_err(|e| e.to_string())?;
    let Some(user_row) = rows.first() else {
        return super::screens::die(ctx, admin, "Invalid user ID.", None, 404);
    };

    if ctx.method == "POST" {
        let post = parse_form(&ctx.rest_body.0);
        let nonce_val = param(&post, "_wpnonce");
        if !verify_nonce(ctx, &nonce_val, &format!("update-user_{user_id}")) {
            return super::screens::die(
                ctx,
                admin,
                "The link you followed has expired.",
                None,
                403,
            );
        }
        let email = param(&post, "email");
        let display_name = param(&post, "display_name");
        if !email.trim().is_empty() && !display_name.trim().is_empty() {
            let esc_e =
                String::from_utf8_lossy(&wprs_db::esc_sql(email.trim().as_bytes())).into_owned();
            let esc_d = String::from_utf8_lossy(&wprs_db::esc_sql(display_name.trim().as_bytes()))
                .into_owned();
            ctx.query_execute(&format!(
                "UPDATE `{base}users` SET user_email = '{esc_e}', display_name = '{esc_d}' WHERE ID = {user_id}"
            ))
            .map_err(|e| e.to_string())?;
        }
        // Toggle Super Admin status (`grant_super_admin` / `revoke_super_admin`).
        if can_set_super {
            let want_super =
                param(&post, "super_admin") == "on" || param(&post, "super_admin") == "1";
            if want_super {
                let _ = wprs_auth::capabilities::grant_super_admin_for(ctx, user_id);
            } else {
                let _ = wprs_auth::capabilities::revoke_super_admin_for(ctx, user_id);
            }
        }
        let target = if own_profile {
            "profile.php?updated=1".to_string()
        } else {
            format!("user-edit.php?user_id={user_id}&updated=1")
        };
        return redirect_network(ctx, admin, &target);
    }

    let login = esc_html(ctx, col_str(user_row, "user_login").as_bytes())?;
    let display = esc_attr(ctx, col_str(user_row, "display_name").as_bytes())?;
    let email = esc_attr(ctx, col_str(user_row, "user_email").as_bytes())?;
    let is_super = wprs_auth::capabilities::is_super_admin(ctx, user_id).unwrap_or(false);
    let super_checked = if is_super { " checked=\"checked\"" } else { "" };
    let nonce = make_nonce(ctx, &format!("update-user_{user_id}"))?;
    let action_rel = if own_profile {
        "profile.php".to_string()
    } else {
        format!("user-edit.php?user_id={user_id}")
    };
    let action_url = esc_net_url(ctx, &action_rel)?;
    let notice = if param(&get, "updated") == "1" {
        "<div id=\"message\" class=\"updated notice is-dismissible\"><p>User updated.</p></div>"
    } else {
        ""
    };
    let super_row = if !can_set_super {
        String::new()
    } else {
        format!(
            "<tr><th scope=\"row\">Super Admin</th>\
             <td><label><input type=\"checkbox\" name=\"super_admin\" id=\"super_admin\" value=\"1\"{super_checked} /> \
             Grant this user super admin privileges for the Network.</label></td></tr>"
        )
    };

    let html = format!(
        "<div class=\"wrap\">\n\
         <h1>Edit User {login}</h1>\n\
         {notice}\n\
         <form method=\"post\" action=\"{action_url}\">\n\
           <input type=\"hidden\" name=\"_wpnonce\" value=\"{nonce}\" />\n\
           <table class=\"form-table\" role=\"presentation\">\n\
             <tr><th>Username</th><td><strong>{login}</strong></td></tr>\n\
             <tr><th><label for=\"display_name\">Display Name</label></th>\
                 <td><input type=\"text\" name=\"display_name\" id=\"display_name\" value=\"{display}\" class=\"regular-text\" /></td></tr>\n\
             <tr><th><label for=\"email\">Email</label></th>\
                 <td><input type=\"email\" name=\"email\" id=\"email\" value=\"{email}\" class=\"regular-text\" /></td></tr>\n\
             {super_row}\n\
           </table>\n\
           <p class=\"submit\"><input type=\"submit\" class=\"button button-primary\" value=\"Update User\" /></p>\n\
         </form>\n\
         </div>"
    );
    render_network_page(ctx, admin, "Edit User", "users.php", &html)
}

/// `wp-admin/network/themes.php` — Network Themes (Enable / Disable via `allowedthemes` in `wp_sitemeta`).
fn network_themes(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    let get = parse_query(query);
    let action = param(&get, "action");
    if !action.is_empty() {
        let theme = param(&get, "theme");
        let nonce_val = param(&get, "_wpnonce");
        if !theme.is_empty() && verify_nonce(ctx, &nonce_val, &format!("{action}-theme_{theme}")) {
            match action.as_str() {
                "enable" => multisite_ops::set_network_theme_enabled(ctx, &theme, true)?,
                "disable" => multisite_ops::set_network_theme_enabled(ctx, &theme, false)?,
                _ => {}
            }
            return redirect_network(ctx, admin, &format!("themes.php?{action}d=1"));
        }
    }

    let allowed = multisite_ops::get_network_allowed_themes(ctx)?;
    let themes_url = esc_net_url(ctx, "themes.php")?;
    let status_filter = param(&get, "theme_status");
    let status_param = if status_filter.is_empty() {
        "all".to_string()
    } else {
        status_filter
    };
    let mut table = WpMsThemesListTable::new(false, 0, false, &status_param);
    let mut records = Vec::new();
    for (slug, name, ver) in available_theme_slugs() {
        let is_enabled = allowed.contains(slug);
        if (status_param == "enabled" && !is_enabled) || (status_param == "disabled" && is_enabled)
        {
            continue;
        }
        records.push(MsThemeRecord {
            stylesheet: slug.to_string(),
            template: slug.to_string(),
            name: name.to_string(),
            version: ver.to_string(),
            description: format!("Bundled WPRS theme {name}."),
            author: "the WPRS team".to_string(),
            author_uri: String::new(),
            theme_uri: String::new(),
            parent_name: None,
            network_allowed: is_enabled,
            site_allowed: false,
            has_update: false,
            update_supported: false,
            auto_update_enabled: false,
            error_message: None,
        });
    }
    let _cols = table.get_columns();
    table.items = records.clone();

    let mut rows_html = String::new();
    for rec in &records {
        let slug = &rec.stylesheet;
        let name_esc = esc_html(ctx, rec.name.as_bytes())?;
        let desc_esc = esc_html(ctx, rec.description.as_bytes())?;
        let ver_esc = esc_html(ctx, rec.version.as_bytes())?;
        let (act, lbl) = if rec.network_allowed {
            ("disable", "Network Disable")
        } else {
            ("enable", "Network Enable")
        };
        let n = make_nonce(ctx, &format!("{act}-theme_{slug}"))?;
        let row_cls = if rec.network_allowed {
            "active"
        } else {
            "inactive"
        };
        rows_html.push_str(&format!(
            "<tr class=\"{row_cls}\">\
             <td class=\"plugin-title column-primary\"><strong>{name_esc}</strong>\
               <div class=\"row-actions visible\">\
                 <span class=\"{act}\"><a href=\"{themes_url}?action={act}&amp;theme={slug}&amp;_wpnonce={n}\">{lbl}</a></span>\
               </div>\
             </td>\
             <td class=\"column-description desc\"><p>{desc_esc}</p><div class=\"theme-version-author-uri\">Version {ver_esc}</div></td>\
             </tr>"
        ));
    }

    let notice = if param(&get, "enabled") == "1" {
        "<div id=\"message\" class=\"updated notice is-dismissible\"><p>Theme enabled.</p></div>"
    } else if param(&get, "disabled") == "1" {
        "<div id=\"message\" class=\"updated notice is-dismissible\"><p>Theme disabled.</p></div>"
    } else {
        ""
    };

    let html = format!(
        "<div class=\"wrap\">\n\
         <h1>Themes</h1>\n\
         {notice}\n\
         <ul class=\"subsubsub\">\n\
           <li class=\"all\"><a href=\"{themes_url}?theme_status=all\">All</a> | </li>\n\
           <li class=\"enabled\"><a href=\"{themes_url}?theme_status=enabled\">Enabled</a> | </li>\n\
           <li class=\"disabled\"><a href=\"{themes_url}?theme_status=disabled\">Disabled</a></li>\n\
         </ul>\n\
         <table class=\"wp-list-table widefat plugins\">\n\
           <thead><tr><th scope=\"col\" class=\"manage-column column-name column-primary\">Theme</th>\
           <th scope=\"col\" class=\"manage-column column-description\">Description</th></tr></thead>\n\
           <tbody>{rows_html}</tbody>\n\
         </table>\n\
         </div>"
    );
    render_network_page(ctx, admin, "Themes", "themes.php", &html)
}

/// `wp-admin/network/plugins.php` — Network Activate / Deactivate compiled plugins via `active_sitewide_plugins`.
fn network_plugins(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    let get = parse_query(query);
    let action = param(&get, "action");
    if !action.is_empty() {
        let plugin = param(&get, "plugin");
        let nonce_val = param(&get, "_wpnonce");
        if !plugin.is_empty() && verify_nonce(ctx, &nonce_val, &format!("{action}-plugin_{plugin}"))
        {
            match action.as_str() {
                "activate" => multisite_ops::set_network_plugin_active(ctx, &plugin, true)?,
                "deactivate" => multisite_ops::set_network_plugin_active(ctx, &plugin, false)?,
                _ => {}
            }
            return redirect_network(ctx, admin, &format!("plugins.php?{action}d=true"));
        }
    }

    let active_map = multisite_ops::get_network_active_plugins(ctx)?;
    let plugins_url = esc_net_url(ctx, "plugins.php")?;
    let compiled = ctx.plugins.list();

    let mut rows_html = String::new();
    for meta in &compiled {
        let is_active = active_map.contains_key(meta.file.as_str());
        let name_esc = esc_html(ctx, meta.name.as_bytes())?;
        let desc_esc = esc_html(ctx, meta.description.as_bytes())?;
        let ver_esc = esc_html(ctx, meta.version.as_bytes())?;
        let file_enc = wprs_formatting::query_arg::urlencode(meta.file.as_bytes());
        let file_enc_s = lossy(&file_enc);
        let (act, lbl) = if is_active {
            ("deactivate", "Network Deactivate")
        } else {
            ("activate", "Network Activate")
        };
        let n = make_nonce(ctx, &format!("{act}-plugin_{}", meta.file))?;
        let row_cls = if is_active { "active" } else { "inactive" };
        rows_html.push_str(&format!(
            "<tr class=\"{row_cls}\">\
             <td class=\"plugin-title column-primary\"><strong>{name_esc}</strong>\
               <div class=\"row-actions visible\">\
                 <span class=\"{act}\"><a href=\"{plugins_url}?action={act}&amp;plugin={file_enc_s}&amp;_wpnonce={n}\">{lbl}</a></span>\
               </div>\
             </td>\
             <td class=\"column-description desc\"><p>{desc_esc}</p><div class=\"plugin-version-author-uri\">Version {ver_esc}</div></td>\
             </tr>"
        ));
    }
    if rows_html.is_empty() {
        rows_html.push_str(
            "<tr class=\"no-items\"><td class=\"colspanchange\" colspan=\"2\">No plugins are currently available.</td></tr>",
        );
    }

    let notice = if param(&get, "activated") == "true" {
        "<div id=\"message\" class=\"updated notice is-dismissible\"><p>Plugin network activated.</p></div>"
    } else if param(&get, "deactivated") == "true" {
        "<div id=\"message\" class=\"updated notice is-dismissible\"><p>Plugin network deactivated.</p></div>"
    } else {
        ""
    };

    let html = format!(
        "<div class=\"wrap\">\n\
         <h1>Plugins</h1>\n\
         {notice}\n\
         <table class=\"wp-list-table widefat plugins\">\n\
           <thead><tr><th scope=\"col\" class=\"manage-column column-name column-primary\">Plugin</th>\
           <th scope=\"col\" class=\"manage-column column-description\">Description</th></tr></thead>\n\
           <tbody>{rows_html}</tbody>\n\
         </table>\n\
         </div>"
    );
    render_network_page(ctx, admin, "Plugins", "plugins.php", &html)
}

/// `wp-admin/network/settings.php` (and `network/edit.php?action=siteoptions`) — Network Settings.
fn network_settings(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    if !has_network_cap(ctx, "manage_network_options")? {
        return super::screens::access_denied(ctx);
    }
    let get = parse_query(query);
    if ctx.method == "POST" {
        let post = parse_form(&ctx.rest_body.0);
        let nonce_val = param(&post, "_wpnonce");
        if !verify_nonce(ctx, &nonce_val, "siteoptions") {
            return super::screens::die(
                ctx,
                admin,
                "The link you followed has expired.",
                None,
                403,
            );
        }
        let text_options = [
            "site_name",
            "admin_email",
            "registration",
            "registrationnotification",
            "welcome_email",
            "welcome_user_email",
            "first_post",
            "first_page",
            "first_comment",
            "first_comment_author",
            "first_comment_email",
            "first_comment_url",
            "blog_upload_space",
            "upload_filetypes",
            "fileupload_maxk",
            "WPLANG",
        ];
        for opt in text_options {
            if post
                .get(&Key::from_bytes(opt.as_bytes().to_vec()))
                .is_some()
            {
                let val = param(&post, opt);
                wprs_options::site::update(ctx, opt, Value::String(val.into_bytes()))
                    .map_err(|e| e.to_string())?;
            }
        }
        // Checkboxes
        let add_new_users = if param(&post, "add_new_users") == "1" {
            "1"
        } else {
            "0"
        };
        wprs_options::site::update(ctx, "add_new_users", Value::String(add_new_users.into()))
            .map_err(|e| e.to_string())?;
        let space_disabled = if param(&post, "upload_space_check_disabled") == "1" {
            "1"
        } else {
            "0"
        };
        wprs_options::site::update(
            ctx,
            "upload_space_check_disabled",
            Value::String(space_disabled.into()),
        )
        .map_err(|e| e.to_string())?;

        // Array-valued whitespace-separated options (`illegal_names`, `limited_email_domains`, `banned_email_domains`).
        for list_opt in [
            "illegal_names",
            "limited_email_domains",
            "banned_email_domains",
        ] {
            if post
                .get(&Key::from_bytes(list_opt.as_bytes().to_vec()))
                .is_some()
            {
                let raw = param(&post, list_opt);
                let mut arr = PhpArray::new();
                for (i, tok) in raw.split_whitespace().enumerate() {
                    arr.insert(Key::Int(i as i64), Value::String(tok.as_bytes().to_vec()));
                }
                wprs_options::site::update(ctx, list_opt, Value::Array(arr))
                    .map_err(|e| e.to_string())?;
            }
        }
        return redirect_network(ctx, admin, "settings.php?updated=true");
    }

    let site_name = esc_opt_attr(ctx, "site_name", "My Network")?;
    let admin_email = esc_opt_attr(ctx, "admin_email", "")?;
    let registration = site_opt_str(ctx, "registration", "none");
    let reg_notify = site_opt_str(ctx, "registrationnotification", "yes");
    let add_new = site_opt_str(ctx, "add_new_users", "0");
    let welcome_email = esc_opt_html(ctx, "welcome_email", "")?;
    let welcome_user_email = esc_opt_html(ctx, "welcome_user_email", "")?;
    let first_post = esc_opt_html(ctx, "first_post", "")?;
    let first_page = esc_opt_html(ctx, "first_page", "")?;
    let first_comment = esc_opt_html(ctx, "first_comment", "")?;
    let upload_filetypes = esc_opt_attr(ctx, "upload_filetypes", "jpg jpeg png gif pdf")?;
    let blog_upload_space = esc_opt_attr(ctx, "blog_upload_space", "100")?;
    let fileupload_maxk = esc_opt_attr(ctx, "fileupload_maxk", "1500")?;
    let space_disabled = site_opt_str(ctx, "upload_space_check_disabled", "1");

    let illegal_names =
        match wprs_options::site::get(ctx, "illegal_names", Value::Array(PhpArray::new())) {
            Ok(Value::Array(arr)) => arr
                .iter()
                .map(|(_, v)| lossy(&v.to_string_bytes()))
                .collect::<Vec<_>>()
                .join(" "),
            Ok(Value::String(s)) => lossy(&s),
            _ => String::new(),
        };
    let illegal_esc = esc_attr(ctx, illegal_names.as_bytes())?;

    let nonce = make_nonce(ctx, "siteoptions")?;
    let action_url = esc_net_url(ctx, "edit.php?action=siteoptions")?;
    let notice = if param(&get, "updated") == "true" {
        "<div id=\"message\" class=\"updated notice is-dismissible\"><p>Settings saved.</p></div>"
    } else {
        ""
    };
    let radio = |cur: &str, val: &str| {
        if cur == val {
            " checked=\"checked\""
        } else {
            ""
        }
    };
    let chk = |cur: &str, on: &str| {
        if cur == on {
            " checked=\"checked\""
        } else {
            ""
        }
    };

    let html = format!(
        "<div class=\"wrap\">\n\
         <h1>Network Settings</h1>\n\
         {notice}\n\
         <form method=\"post\" action=\"{action_url}\">\n\
           <input type=\"hidden\" name=\"_wpnonce\" value=\"{nonce}\" />\n\
           <h2>Operational Settings</h2>\n\
           <table class=\"form-table\" role=\"presentation\">\n\
             <tr><th><label for=\"site_name\">Network Title</label></th>\
                 <td><input name=\"site_name\" type=\"text\" id=\"site_name\" class=\"regular-text\" value=\"{site_name}\" /></td></tr>\n\
             <tr><th><label for=\"admin_email\">Network Admin Email</label></th>\
                 <td><input name=\"admin_email\" type=\"email\" id=\"admin_email\" class=\"regular-text\" value=\"{admin_email}\" /></td></tr>\n\
           </table>\n\
           <h2>Registration Settings</h2>\n\
           <table class=\"form-table\" role=\"presentation\">\n\
             <tr><th>Allow new registrations</th><td>\
               <fieldset>\
                 <label><input name=\"registration\" type=\"radio\" value=\"none\"{} /> Registration is disabled</label><br />\
                 <label><input name=\"registration\" type=\"radio\" value=\"user\"{} /> User accounts may be registered</label><br />\
                 <label><input name=\"registration\" type=\"radio\" value=\"blog\"{} /> Logged in users may register new sites</label><br />\
                 <label><input name=\"registration\" type=\"radio\" value=\"all\"{} /> Both sites and user accounts can be registered</label>\
               </fieldset>\
             </td></tr>\n\
             <tr><th>Registration notification</th><td>\
               <label><input name=\"registrationnotification\" type=\"checkbox\" value=\"yes\"{} /> Send the network admin an email notification every time someone registers a site or user account</label>\
             </td></tr>\n\
             <tr><th>Add Users</th><td>\
               <label><input name=\"add_new_users\" type=\"checkbox\" value=\"1\"{} /> Allow site administrators to add new users to their site</label>\
             </td></tr>\n\
             <tr><th><label for=\"illegal_names\">Banned Names</label></th>\
                 <td><input name=\"illegal_names\" type=\"text\" id=\"illegal_names\" class=\"large-text\" value=\"{illegal_esc}\" /></td></tr>\n\
           </table>\n\
           <h2>New Site Settings</h2>\n\
           <table class=\"form-table\" role=\"presentation\">\n\
             <tr><th><label for=\"welcome_email\">Welcome Email</label></th>\
                 <td><textarea name=\"welcome_email\" id=\"welcome_email\" rows=\"4\" cols=\"45\" class=\"large-text\">{welcome_email}</textarea></td></tr>\n\
             <tr><th><label for=\"welcome_user_email\">Welcome User Email</label></th>\
                 <td><textarea name=\"welcome_user_email\" id=\"welcome_user_email\" rows=\"4\" cols=\"45\" class=\"large-text\">{welcome_user_email}</textarea></td></tr>\n\
             <tr><th><label for=\"first_post\">First Post</label></th>\
                 <td><textarea name=\"first_post\" id=\"first_post\" rows=\"3\" cols=\"45\" class=\"large-text\">{first_post}</textarea></td></tr>\n\
             <tr><th><label for=\"first_page\">First Page</label></th>\
                 <td><textarea name=\"first_page\" id=\"first_page\" rows=\"3\" cols=\"45\" class=\"large-text\">{first_page}</textarea></td></tr>\n\
             <tr><th><label for=\"first_comment\">First Comment</label></th>\
                 <td><textarea name=\"first_comment\" id=\"first_comment\" rows=\"3\" cols=\"45\" class=\"large-text\">{first_comment}</textarea></td></tr>\n\
           </table>\n\
           <h2>Upload Settings</h2>\n\
           <table class=\"form-table\" role=\"presentation\">\n\
             <tr><th>Site upload space</th><td>\
               <label><input type=\"checkbox\" name=\"upload_space_check_disabled\" value=\"1\"{} /> Disable upload space limit</label><br />\
               <input name=\"blog_upload_space\" type=\"number\" min=\"0\" value=\"{blog_upload_space}\" class=\"small-text\" /> MB\
             </td></tr>\n\
             <tr><th><label for=\"upload_filetypes\">Upload file types</label></th>\
                 <td><input name=\"upload_filetypes\" type=\"text\" id=\"upload_filetypes\" class=\"large-text\" value=\"{upload_filetypes}\" /></td></tr>\n\
             <tr><th><label for=\"fileupload_maxk\">Max upload file size</label></th>\
                 <td><input name=\"fileupload_maxk\" type=\"number\" id=\"fileupload_maxk\" min=\"0\" value=\"{fileupload_maxk}\" class=\"small-text\" /> KB</td></tr>\n\
           </table>\n\
           <p class=\"submit\"><input type=\"submit\" name=\"submit\" id=\"submit\" class=\"button button-primary\" value=\"Save Changes\" /></p>\n\
         </form>\n\
         </div>",
        radio(&registration, "none"),
        radio(&registration, "user"),
        radio(&registration, "blog"),
        radio(&registration, "all"),
        chk(&reg_notify, "yes"),
        chk(&add_new, "1"),
        chk(&space_disabled, "1"),
    );
    render_network_page(ctx, admin, "Network Settings", "settings.php", &html)
}

/// `wp-admin/network/setup.php` — Network Setup screen (`network_step1` / `network_step2`).
fn network_setup(ctx: &mut Ctx, admin: &Admin, _query: &str) -> Result<Response> {
    let domain = multisite_ops::current_network_domain(ctx);
    let path = multisite_ops::current_network_path(ctx);
    let login_url = multisite_ops::network_site_url(ctx, "wp-login.php");
    let step_html = if ctx.is_multisite {
        let cfg = NetworkStep2Config {
            subdomain_install: ctx.subdomain_install,
            is_multisite: true,
            is_nginx: true,
            abspath: "/".to_string(),
            login_url,
        };
        let wp_html = network_step2(ctx, &cfg)?;
        let sub_bool = if ctx.subdomain_install {
            "true"
        } else {
            "false"
        };
        format!(
            "{wp_html}\n\
             <h3>WPRS Configuration (<code>wprs.toml</code>)</h3>\n\
             <textarea class=\"code\" readonly=\"readonly\" cols=\"100\" rows=\"8\">[wordpress]\n\
             MULTISITE = true\n\
             SUBDOMAIN_INSTALL = {sub_bool}\n\
             DOMAIN_CURRENT_SITE = \"{domain}\"\n\
             PATH_CURRENT_SITE = \"{path}\"\n\
             SITE_ID_CURRENT_SITE = 1\n\
             BLOG_ID_CURRENT_SITE = 1</textarea>"
        )
    } else {
        let cfg = NetworkStep1Config {
            site_name: Some(site_opt_str(ctx, "blogname", "My Site")),
            admin_email: Some(site_opt_str(ctx, "admin_email", "admin@example.com")),
            subdomain_install: Some(false),
            error_messages: Vec::new(),
            nonce_field: String::new(),
            allow_subdirectory_const: true,
        };
        network_step1(ctx, &cfg)?
    };

    let html =
        format!("<div class=\"wrap\"><h1>Create a Network of WPRS Sites</h1>{step_html}</div>");
    render_network_page(ctx, admin, "Network Setup", "setup.php", &html)
}

/// `wp-admin/network/upgrade.php` — Upgrade Network screen.
fn network_upgrade(ctx: &mut Ctx, admin: &Admin, query: &str) -> Result<Response> {
    let get = parse_query(query);
    let post = if ctx.method == "POST" {
        parse_form(&ctx.rest_body.0)
    } else {
        PhpArray::new()
    };
    let action = {
        let p = param(&post, "action");
        if p.is_empty() {
            param(&get, "action")
        } else {
            p
        }
    };
    let sites = multisite_ops::list_sites(ctx, None)?;
    let upgrade_url = esc_net_url(ctx, "upgrade.php?action=upgrade")?;

    let body = if action == "upgrade" {
        let nonce_val = {
            let p = param(&post, "_wpnonce");
            if p.is_empty() {
                param(&get, "_wpnonce")
            } else {
                p
            }
        };
        if ctx.method != "POST" || !verify_nonce(ctx, &nonce_val, "upgrade-network") {
            return super::screens::die(
                ctx,
                admin,
                "The link you followed has expired.",
                None,
                403,
            );
        }
        let mut upgraded = Vec::new();
        for site in &sites {
            ctx.switch_to_blog(site.blog_id);
            let _ = wprs_options::update(
                ctx,
                "db_version",
                Value::String(wprs_db::DB_VERSION.into()),
                &Value::Null,
            );
            ctx.restore_current_blog();
            upgraded.push(format!(
                "<li>{}</li>",
                esc_html(ctx, site.url("http").as_bytes())?
            ));
        }
        let _ = wprs_options::site::update(
            ctx,
            "wpmu_upgrade_site",
            Value::String(wprs_db::DB_VERSION.into()),
        );
        format!(
            "<div class=\"wrap\"><h1>Upgrade Network</h1>\
             <p>All done! Upgraded {} site(s).</p><ul>{}</ul></div>",
            upgraded.len(),
            upgraded.join("")
        )
    } else {
        let nonce = make_nonce(ctx, "upgrade-network")?;
        format!(
            "<div class=\"wrap\"><h1>Upgrade Network</h1>\
             <p>You can upgrade all {} sites on your network here.</p>\
             <form method=\"post\" action=\"{upgrade_url}\">\
               <input type=\"hidden\" name=\"_wpnonce\" value=\"{nonce}\" />\
               <input type=\"hidden\" name=\"action\" value=\"upgrade\" />\
               <p><input type=\"submit\" class=\"button button-primary\" value=\"Upgrade Network\" /></p>\
             </form></div>",
            sites.len()
        )
    };
    render_network_page(ctx, admin, "Upgrade Network", "upgrade.php", &body)
}

/// `wp-admin/my-sites.php` when `ctx.is_multisite` is true.
pub(crate) fn serve_my_sites(ctx: &mut Ctx, _query: &str) -> Result<Response> {
    let admin = match super::screens::bootstrap(ctx, "my-sites.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if ctx.method == "POST" {
        let post = parse_form(&ctx.rest_body.0);
        let nonce_val = param(&post, "_wpnonce");
        if verify_nonce(ctx, &nonce_val, "my-sites") {
            let primary = param(&post, "primary_blog").parse::<i64>().unwrap_or(0);
            if primary > 0 {
                let allowed_blogs = multisite_ops::get_user_blogs(ctx, ctx.current_user)?;
                if allowed_blogs.iter().any(|b| b.0.blog_id == primary) {
                    let _ = wprs_model::meta::update(
                        ctx,
                        wprs_model::meta::MetaType::User,
                        ctx.current_user,
                        b"primary_blog",
                        Value::String(primary.to_string().into_bytes()),
                    );
                }
            }
            let site_root = multisite_ops::network_site_url(ctx, "wp-admin/my-sites.php?updated=1");
            return redirect_url(ctx, &admin, &site_root);
        }
    }

    let user_blogs = multisite_ops::get_user_blogs(ctx, ctx.current_user)?;
    let primary_blog = wprs_query::cache::get_meta_single(
        ctx,
        wprs_query::cache::MetaGroup::User,
        ctx.current_user as i64,
        b"primary_blog",
    )
    .ok()
    .flatten()
    .and_then(|b| String::from_utf8_lossy(&b).trim().parse::<i64>().ok())
    .unwrap_or(1);

    let summaries: Vec<UserBlogSummary> = user_blogs
        .iter()
        .map(|(s, name, url)| UserBlogSummary {
            userblog_id: s.blog_id,
            blogname: name.clone(),
            admin_url: format!("{}/wp-admin/", url.trim_end_matches('/')),
            home_url: url.clone(),
        })
        .collect();
    let primary_select = choose_primary_blog(&summaries, primary_blog);

    let mut cards = String::from("<ul class=\"my-sites striped\">");
    for (_site, name, url) in &user_blogs {
        let name_esc = esc_html(ctx, name.as_bytes())?;
        let visit_esc = esc_url(ctx, url.as_bytes())?;
        let dash_esc = esc_url(
            ctx,
            format!("{}/wp-admin/", url.trim_end_matches('/')).as_bytes(),
        )?;
        cards.push_str(&format!(
            "<li><h3>{name_esc}</h3>\
             <p class=\"my-sites-actions\"><a href=\"{visit_esc}\">Visit</a> | <a href=\"{dash_esc}\">Dashboard</a></p></li>"
        ));
    }
    cards.push_str("</ul>");

    let nonce = make_nonce(ctx, "my-sites")?;
    let my_sites_raw = multisite_ops::network_site_url(ctx, "wp-admin/my-sites.php");
    let action_url = esc_url(ctx, my_sites_raw.as_bytes())?;
    let html = format!(
        "<div class=\"wrap\">\n\
         <h1>My Sites</h1>\n\
         <form id=\"myblogs\" method=\"post\" action=\"{action_url}\">\n\
           <input type=\"hidden\" name=\"_wpnonce\" value=\"{nonce}\" />\n\
           <table class=\"form-table\" role=\"presentation\">{primary_select}</table>\n\
           {cards}\n\
           <p class=\"submit\"><input type=\"submit\" class=\"button button-primary\" value=\"Save Changes\" /></p>\n\
         </form>\n\
         </div>"
    );
    render_network_page(ctx, &admin, "My Sites", "index.php", &html)
}

/// `wp-admin/network.php` when `ctx.is_multisite` or `WP_ALLOW_MULTISITE` is enabled.
pub(crate) fn serve_network_setup_entry(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let mut admin = match super::screens::bootstrap(ctx, "network.php", query)? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if !admin.can(ctx, "setup_network")? {
        return super::screens::die(
            ctx,
            &admin,
            "Sorry, you are not allowed to manage options for this site.",
            None,
            500,
        );
    }
    network_setup(ctx, &admin, query)
}
