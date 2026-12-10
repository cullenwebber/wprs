//! admin.php's authenticated bootstrap and the ported screens.
use super::page::{self, Admin, lossy, option, option_bytes};
use super::routes::Screen;
use super::{Result, cron, menu};
use crate::{Ctx, login};
use wprs_feeds::Response;
use wprs_php::Value;
use wprs_query::QueryContext as _;

/// The screens admin.php's bootstrap serves from this module.
pub const SCREENS: &[Screen] = &[
    Screen::get_post("options.php", options_php),
    Screen::get_post("post.php", |ctx, pagenow, query| {
        if ctx.method == "POST" {
            post_php_post(ctx, query)
        } else {
            editor_screen(ctx, pagenow, query)
        }
    }),
    Screen::get_post("post-new.php", editor_screen),
    Screen::get("media.php", |ctx, _, query| media_php(ctx, query)),
    Screen::get_post("async-upload.php", async_upload),
    Screen::get("edit-comments.php", |ctx, _, query| {
        edit_comments(ctx, query)
    }),
    Screen::get("widgets.php", theme_feature_screen),
    Screen::get_post("profile.php", profile),
    Screen::get("index.php", serve),
    Screen::get("tools.php", serve),
    Screen::get("media-new.php", serve),
    Screen::get_post("edit.php", serve),
    Screen::get("options-general.php", serve),
    Screen::get("options-reading.php", serve),
    Screen::get("options-discussion.php", serve),
    Screen::get("options-media.php", serve),
    Screen::get("options-writing.php", serve),
];

fn options_php(ctx: &mut Ctx, pagenow: &'static str, query: &str) -> Result<Response> {
    let mut request = super::options::Request::parse(ctx, query)?;
    let mut admin = match bootstrap(ctx, pagenow, "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    super::options::handle(ctx, &mut admin, &mut request)
}

fn async_upload(ctx: &mut Ctx, pagenow: &'static str, query: &str) -> Result<Response> {
    let mut admin = match bootstrap(ctx, pagenow, "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if ctx.method != "POST" {
        if !admin.can(ctx, "upload_files")? {
            return die(
                ctx,
                &admin,
                "Sorry, you are not allowed to upload files.",
                None,
                403,
            );
        }
        return die(ctx, &admin, "Invalid upload request.", None, 400);
    }
    super::media::async_upload(ctx, &mut admin, query)
}

/// profile.php defines IS_PROFILE_PAGE and includes user-edit.php directly.
fn profile(ctx: &mut Ctx, pagenow: &'static str, query: &str) -> Result<Response> {
    super::user_edit::serve(ctx, pagenow, query)
}

fn error_notice(errors: &[&str]) -> String {
    format!(
        "<div class=\"notice error\"><p>{}</p></div>",
        errors.join("</p>\n<p>")
    )
}

/// The form and notices shared by user-edit.php and profile.php.
pub fn user_edit_form(
    ctx: &mut Ctx,
    mut admin: Admin,
    user_id: u64,
    own: bool,
    referer: &[u8],
    query: &str,
    errors: &[&str],
) -> Result<Response> {
    let mut profile = super::profile::prepare_user(ctx, &mut admin, user_id, own, referer)?;
    if admin.pagenow == "user-edit.php" {
        // wp_admin_bar_edit_menu(): the author archive's View node on 'user-edit'.
        let nicename = profile.user.raw_text(ctx, "user_nicename")?;
        let link = wprs_feeds::permalinks::get_author_posts_url(ctx, user_id as i64, &nicename)
            .map_err(|e| e.to_string())?;
        admin.toolbar_edit_node = Some((
            "view".into(),
            "View User".into(),
            page::lossy(&link),
            String::new(),
        ));
    }
    profile.errors = super::profile::user_notices(ctx, query, own, referer)?;
    if !errors.is_empty() {
        profile.errors.push_str(&error_notice(errors));
    }
    form_response(ctx, admin, &profile)
}

fn form_response(
    ctx: &mut Ctx,
    mut admin: Admin,
    profile: &super::profile::Profile,
) -> Result<Response> {
    let menu_html = menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    body.extend(super::profile::render(ctx, &mut admin, profile)?.into_bytes());
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// The screens rendered here from a prepare step and a content step.
fn serve(ctx: &mut Ctx, pagenow: &'static str, query: &str) -> Result<Response> {
    let mut settings_updated = false;
    let mut welcome_toggle: Option<(bool, Vec<u8>)> = None;
    let args = if pagenow == "edit.php" {
        super::edit::Args::parse(query)?
    } else if pagenow.starts_with("options-") && !query.is_empty() {
        // admin.php treats $_GET['page'] as a plugin page; with no plugins
        // registered, user_can_access_admin_page() denies access (403).
        let get = wprs_php::functions::parse_str(query.as_bytes()).ok_or("unparseable query")?;
        if get
            .get(&wprs_php::Key::from_bytes(b"page".to_vec()))
            .is_some()
        {
            return access_denied(ctx);
        }
        // options-head.php reads settings-updated.
        settings_updated = get
            .get(&wprs_php::Key::from_bytes(b"settings-updated".to_vec()))
            .is_some_and(Value::to_bool);
        super::edit::Args::default()
    } else if pagenow == "index.php" && !query.is_empty() {
        // index.php reads admin_email_remind_later and welcome (WP_Screen::render_screen_options).
        welcome_toggle = parse_welcome_toggle(query);
        super::edit::Args::default()
    } else {
        super::edit::Args::default()
    };
    let typenow = if pagenow == "edit.php" {
        super::edit::typenow(&args)?
    } else {
        String::new()
    };
    if pagenow == "edit.php" && !ctx.plugin_extensions.admin_pages.is_empty() {
        let get = wprs_php::functions::parse_str(query.as_bytes()).unwrap_or_default();
        if let Some(Value::String(page_bytes)) =
            get.get(&wprs_php::Key::from_bytes(b"page".to_vec()))
        {
            let page_name = lossy(page_bytes);
            let full_slug = format!("edit.php?post_type={typenow}&page={page_name}");
            if let Some(reg) = ctx
                .plugin_extensions
                .find_admin_page(&full_slug)
                .or_else(|| ctx.plugin_extensions.find_admin_page(&page_name))
            {
                return serve_plugin_admin_page(ctx, query, get, reg);
            }
        }
        let cpt_slug = format!("edit.php?post_type={typenow}");
        if let Some(reg) = ctx.plugin_extensions.find_admin_page(&cpt_slug) {
            return serve_plugin_admin_page(ctx, query, get, reg);
        }
    }
    let mut admin = match bootstrap(ctx, pagenow, &typenow)? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if pagenow == "edit.php"
        && let Some(resp) = plugin_cpt_redirect(ctx, &admin, pagenow, &typenow)?
    {
        return Ok(resp);
    }
    if pagenow == "edit.php" {
        // WP_Screen::get() keeps a registered $_REQUEST['taxonomy'].
        admin.screen.taxonomy = args.screen_taxonomy();
    }
    // The screen file up to admin-header.php.
    let mut list_table = None;
    match pagenow {
        "tools.php" => tools_prepare(ctx, &mut admin)?,
        "media-new.php" => {
            if let Err(message) = super::media::prepare(ctx, &mut admin)? {
                return die(ctx, &admin, &message, None, 500);
            }
        }
        "index.php" => {
            if let Some((show, nonce)) = welcome_toggle {
                if !super::media_ajax::verify_nonce(ctx, &nonce, "welcome-panel-nonce")? {
                    return die(ctx, &admin, "The link you followed has expired.", None, 403);
                }
                super::dashboard::set_welcome_panel(ctx, &mut admin, show)?;
            }
            super::dashboard::prepare(ctx, &mut admin)?;
        }
        "options-reading.php" => {
            if let Err(message) = super::settings::reading_prepare(ctx, &mut admin)? {
                return die(ctx, &admin, &message, None, 500);
            }
        }
        "options-discussion.php" => {
            if let Err(message) = super::settings::discussion_prepare(ctx, &mut admin)? {
                return die(ctx, &admin, &message, None, 500);
            }
        }
        "options-media.php" => {
            if let Err(message) = super::settings::media_prepare(ctx, &mut admin)? {
                return die(ctx, &admin, &message, None, 500);
            }
        }
        "options-writing.php" => {
            if let Err(message) = super::settings::writing_prepare(ctx, &mut admin)? {
                return die(ctx, &admin, &message, None, 500);
            }
        }
        "options-general.php" => {
            if let Err(message) = super::general::prepare(ctx, &mut admin)? {
                return die(ctx, &admin, &message, None, 500);
            }
        }
        "edit.php" => {
            if ctx.method == "POST"
                && let Some(response) = super::edit::handle_post(ctx, &admin, &args)?
            {
                return Ok(response);
            }
            match super::edit::prepare(ctx, &mut admin, &args)? {
                Ok(table) => {
                    if let Some(response) = table.response {
                        return Ok(response);
                    }
                    if let Some(location) = table.redirect.clone() {
                        // set_pagination_args(): a page past the end redirects.
                        let headers = page::response_headers(ctx, &admin)?;
                        return login::redirect(ctx, headers, location, 302);
                    }
                    admin.screen.options = super::edit::screen_options(ctx, &admin, &table)?;
                    list_table = Some(table);
                }
                Err(message) => return die(ctx, &admin, &message, None, 403),
            }
        }
        _ => {
            return die(
                ctx,
                &admin,
                "Sorry, you are not allowed to access this page.",
                None,
                403,
            );
        }
    }
    admin.settings_updated = settings_updated;
    let menu_html = menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    let content = match pagenow {
        "tools.php" => tools(ctx, &mut admin)?,
        "media-new.php" => super::media::render(ctx, &mut admin)?,
        "edit.php" => {
            let table = list_table.ok_or("edit.php without its list table")?;
            super::edit::render(ctx, &mut admin, &table)?
        }
        "options-reading.php" => super::settings::reading_render(ctx)?,
        "options-discussion.php" => super::settings::discussion_render(ctx)?,
        "options-media.php" => super::settings::media_render(ctx)?,
        "options-writing.php" => super::settings::writing_render(ctx)?,
        "options-general.php" => super::general::render(ctx, &mut admin)?,
        _ => {
            let content = super::dashboard::render(ctx, &mut admin)?;
            super::dashboard::localize(ctx, &mut admin)?;
            content
        }
    };
    body.extend(content.into_bytes());
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// admin.php up to `load-{$pagenow}`: cron events, the admin menu, admin_init
/// and the current screen. Err(response) is the access-denied wp_die().
pub fn bootstrap(
    ctx: &mut Ctx,
    pagenow: &'static str,
    typenow: &str,
) -> Result<std::result::Result<Admin, Response>> {
    // Schedule Trash collection and transient cleanup.
    if cron::next_scheduled(ctx, "wp_scheduled_delete")?.is_none() {
        cron::schedule_event(ctx, "daily", "wp_scheduled_delete")?;
    }
    if cron::next_scheduled(ctx, "delete_expired_transients")?.is_none() {
        cron::schedule_event(ctx, "daily", "delete_expired_transients")?;
    }
    let mut admin = Admin::new(ctx, pagenow)?;
    admin.typenow = typenow.into();
    // wp_enqueue_script( 'common' ).
    admin.enqueue_script("common")?;
    if !menu::build(ctx, &mut admin)? {
        return Ok(Err(access_denied(ctx)?));
    }
    // admin_init default callbacks.
    admin_init(ctx, &mut admin)?;
    admin.hook_suffix = pagenow.into();
    // set_current_screen(): WP_Screen::get( $hook_suffix ).
    let (id, base) = match pagenow {
        "index.php" => ("dashboard".to_string(), "dashboard".to_string()),
        "edit.php" => (format!("edit-{typenow}"), "edit".to_string()),
        "edit-comments.php" => ("edit-comments".to_string(), "edit-comments".to_string()),
        // WP_Screen::get(): post.php and post-new.php are the post type's
        // `post` screen; post-new.php adds the 'add' action.
        "post.php" | "post-new.php" => {
            let post_type = if typenow.is_empty() { "post" } else { typenow };
            if pagenow == "post-new.php" {
                admin.screen_action = "add".into();
            }
            (post_type.to_string(), "post".to_string())
        }
        // WP_Screen::get: *-new screens drop the suffix (action 'add').
        "media-new.php" => ("media".to_string(), "media".to_string()),
        _ => {
            let id = pagenow.trim_end_matches(".php").to_string();
            (id.clone(), id)
        }
    };
    admin.screen.id = id;
    admin.screen.base = base;
    admin.screen.post_type = if matches!(pagenow, "post.php" | "post-new.php") && typenow.is_empty()
    {
        "post".into()
    } else {
        typenow.into()
    };
    let load_hook = format!("load-{pagenow}");
    if wprs_hooks::HookContext::hooks(ctx)
        .has(&load_hook, None, None)
        .to_bool()
    {
        wprs_hooks::do_action(ctx, &load_hook, &[]);
    }
    Ok(Ok(admin))
}

/// The core admin_init callbacks, in their priority/registration order.
pub fn admin_init(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    // Theme and compiled-plugin admin_init callbacks run before core's.
    if wprs_hooks::HookContext::hooks(ctx)
        .has("admin_init", None, None)
        .to_bool()
    {
        wprs_hooks::do_action(ctx, "admin_init", &[]);
        if wprs_theme::classic::loaded(ctx).is_some() {
            wprs_theme::classic::take_hook_error(ctx).map_err(|e| e.to_string())?;
        }
    }
    admin_init_events(ctx)?;
    admin_init_rest(ctx, admin)
}

/// The admin_init callbacks that write: the scheduled events. Shared with
/// admin-ajax.php, which runs admin_init without a screen.
pub fn admin_init_events(ctx: &mut Ctx) -> Result<()> {
    // register_admin_color_schemes (1); WP_Privacy_Policy_Content::add_suggested_content (1)
    // only collects text for the privacy settings screen.
    // wp_schedule_update_user_counts (is_main_site()).
    if cron::next_scheduled(ctx, "wp_update_user_counts")?.is_none() {
        cron::schedule_event(ctx, "twicedaily", "wp_update_user_counts")?;
    }
    // _wp_check_for_scheduled_split_terms.
    if !option(ctx, "finished_splitting_shared_terms")?.to_bool()
        && cron::next_scheduled(ctx, "wp_split_shared_term_batch")?.is_none()
    {
        cron::schedule_single_event(ctx, 60, "wp_split_shared_term_batch")?;
    }
    // _wp_check_for_scheduled_update_comment_type.
    if !option(ctx, "finished_updating_comment_type")?.to_bool()
        && cron::next_scheduled(ctx, "wp_update_comment_type_batch")?.is_none()
    {
        cron::schedule_single_event(ctx, 60, "wp_update_comment_type_batch")?;
    }
    maybe_update_checks(ctx)?;
    privacy_text_change_check(ctx)
}

/// `last_checked` of a stored update transient, None when unset.
fn last_checked(value: &Value) -> Result<Option<i64>> {
    let Some((_, properties)) = super::themes::stored_object(value) else {
        return Ok(None);
    };
    Ok(
        match properties.get(&wprs_php::Key::from_bytes(b"last_checked".to_vec())) {
            None | Some(Value::Null) => None,
            Some(Value::Int(t)) => Some(*t),
            Some(Value::Float(f)) => Some(*f as i64),
            Some(Value::String(s)) => {
                let t = Value::String(s.clone()).to_int();
                (t > 0).then_some(t)
            }
            Some(_) => None,
        },
    )
}

/// _maybe_update_core(), _maybe_update_plugins() and _maybe_update_themes()
/// on admin_init. wprs never asks wordpress.org (SPEC §6.21): a check that
/// is due stamps its transient's last_checked and stops, as WordPress does
/// when the request fails.
fn maybe_update_checks(ctx: &mut Ctx) -> Result<()> {
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let core = wprs_options::site_transients::get(ctx, "update_core").map_err(|e| e.to_string())?;
    let version = super::themes::stored_object(&core).and_then(|(_, p)| {
        p.get(&wprs_php::Key::from_bytes(b"version_checked".to_vec()))
            .cloned()
    });
    let current_version = matches!(&version, Some(Value::String(v)) if v == b"7.2");
    let fresh = last_checked(&core)?.is_some_and(|t| 12 * 3600 > now - t);
    if !(fresh && current_version) {
        wp_version_check(ctx, false)?;
    }
    let plugins =
        wprs_options::site_transients::get(ctx, "update_plugins").map_err(|e| e.to_string())?;
    if !last_checked(&plugins)?.is_some_and(|t| 12 * 3600 > now - t) {
        super::themes::offline_update_check(ctx, "update_plugins", 12 * 3600, &[])?;
    }
    let themes =
        wprs_options::site_transients::get(ctx, "update_themes").map_err(|e| e.to_string())?;
    if !last_checked(&themes)?.is_some_and(|t| 12 * 3600 > now - t) {
        let installed = super::themes::installed(ctx)?;
        let checked: Vec<(String, String)> = installed
            .iter()
            .map(|t| {
                (
                    t.stylesheet.to_string(),
                    wprs_theme::theme_info::style_header(t.style_css(), "Version"),
                )
            })
            .collect();
        super::themes::offline_update_check(ctx, "update_themes", 12 * 3600, &checked)?;
    }
    Ok(())
}

/// wp_version_check( array(), $force_check ) with the request to
/// wordpress.org failing (SPEC §6.21): an outdated or missing transient
/// starts over; outside the minute between checks (or when forced)
/// last_checked is stamped and saved, and the check stops there.
pub fn wp_version_check(ctx: &mut Ctx, force: bool) -> Result<()> {
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let core = wprs_options::site_transients::get(ctx, "update_core").map_err(|e| e.to_string())?;
    let stored = super::themes::stored_object(&core);
    let version = stored.as_ref().and_then(|(_, p)| {
        p.get(&wprs_php::Key::from_bytes(b"version_checked".to_vec()))
            .cloned()
    });
    let current_version = matches!(&version, Some(Value::String(v)) if v == b"7.2");
    let mut properties = match stored {
        Some((class, properties)) if class == "stdClass" && current_version => properties,
        _ => {
            let mut p = wprs_php::PhpArray::new();
            p.insert(
                wprs_php::Key::from_bytes(b"updates".to_vec()),
                Value::Array(wprs_php::PhpArray::new()),
            );
            p.insert(
                wprs_php::Key::from_bytes(b"version_checked".to_vec()),
                Value::String(b"7.2".to_vec()),
            );
            p
        }
    };
    let recent = match properties.get(&wprs_php::Key::from_bytes(b"last_checked".to_vec())) {
        Some(Value::Int(t)) => 60 > now - t,
        _ => false,
    };
    if force || !recent {
        properties.insert(
            wprs_php::Key::from_bytes(b"last_checked".to_vec()),
            Value::Int(now),
        );
        let value = Value::Object {
            class: "stdClass".into(),
            properties,
        };
        wprs_options::site_transients::set(ctx, "update_core", value, &Value::Int(0))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn admin_init_rest(ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    // wp_set_client_side_media_processing_flag.
    super::cross_origin::set_client_side_media_processing_flag(ctx, &mut admin.scripts);
    // wp_admin_headers, send_frame_options_header: response_headers().
    // _maybe_update_core/_plugins/_themes: admin_init_events().
    // default_password_nag_handler: acts only on ?default_password_nag=0.
    // _wp_admin_bar_init: WP_Admin_Bar::initialize().
    admin.enqueue_script("admin-bar")?;
    admin.enqueue_style("admin-bar")?;
    ctx.theme.admin_bar = true;
    ctx.theme.apple_os = ctx.user_agent.as_ref().is_some_and(|ua| {
        let ua = lossy(ua).to_ascii_lowercase();
        ["macintosh", "mac os x", "mac_powerpc"]
            .iter()
            .any(|p| ua.contains(p))
    });
    page::localize(ctx, admin)?;
    Ok(())
}

/// WP_Privacy_Policy_Content::text_change_check (admin_init, 100) when the
/// only suggested text is core's: an unchanged cache stores the
/// 'not-changed' state; a changed one (its admin notice) refuses.
fn privacy_text_change_check(ctx: &mut Ctx) -> Result<()> {
    let policy = match option(ctx, "wp_page_for_privacy_policy")? {
        Value::String(s) => Value::String(s).to_int(),
        Value::Int(n) => n,
        _ => 0,
    };
    if policy == 0 {
        return Ok(());
    }
    let p = ctx.table_prefix();
    let old: Vec<Value> = ctx
        .query_column(&format!(
            "SELECT meta_value FROM {p}postmeta WHERE post_id = {policy} AND meta_key = '_wp_suggested_privacy_policy_content' ORDER BY meta_id"
        ))
        .map_err(|e| e.to_string())?
        .iter()
        .map(|v| wprs_php::storage::decode_stored(v))
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    if !wprs_auth::capabilities::current_user_can(ctx, b"edit_post", &[Value::Int(policy)])
        .map_err(|e| e.to_string())?
    {
        return Ok(());
    }
    let home = page::option_bytes(ctx, "home")?;
    let text = wprs_admin::upgrade::privacy_policy_text(&home);
    // $new: core's section (added at priority 1), then the theme's.
    let mut new: Vec<(Vec<u8>, Vec<u8>)> = vec![(b"WPRS".to_vec(), text)];
    if let Some(added) = ctx
        .theme
        .features
        .get::<wprs_theme::classic::PrivacyPolicyContent>()
    {
        new.extend(added.0.clone());
    }
    // $old without removed entries, reduced to plugin_name and policy_text.
    let key = |k: &str| wprs_php::Key::from_bytes(k.as_bytes().to_vec());
    let mut current = Vec::new();
    for entry in &old {
        let Value::Array(entry) = entry else {
            continue;
        };
        if entry.get(&key("removed")).is_some_and(Value::to_bool) {
            continue;
        }
        if let (Some(Value::String(name)), Some(Value::String(text))) = (
            entry.get(&key("plugin_name")),
            entry.get(&key("policy_text")),
        ) {
            current.push((name.clone(), text.clone()));
        }
    }
    // sort( $old ); sort( $new ); $new != $old.
    current.sort();
    new.sort();
    let state: &[u8] = if current != new {
        b"changed"
    } else {
        b"not-changed"
    };
    let cached = option(ctx, "_wp_suggested_policy_text_has_changed")?;
    if cached != Value::String(state.to_vec()) {
        wprs_options::update(
            ctx,
            "_wp_suggested_policy_text_has_changed",
            Value::String(state.to_vec()),
            &Value::Bool(false),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// wp_die( $message, $title, $status ) after admin_init sent the admin
/// headers.
pub fn die(
    ctx: &mut Ctx,
    admin: &Admin,
    message: &str,
    title: Option<&str>,
    status: u16,
) -> Result<Response> {
    let mut response = access_denied(ctx)?;
    let mut body = lossy(&response.body).replace(
        "<div class=\"wp-die-message\">Sorry, you are not allowed to access this page.</div>",
        &format!("<div class=\"wp-die-message\">{message}</div>"),
    );
    if let Some(title) = title {
        body = body.replace(
            "<title>WPRS &rsaquo; Error</title>",
            &format!("<title>{title}</title>"),
        );
    }
    response.body = body.into_bytes();
    response.status = status;
    let mut headers = page::response_headers(ctx, admin)?;
    headers.retain(|(name, _)| name != "Content-Type");
    let content_type = response
        .headers
        .iter()
        .find(|(name, _)| name == "Content-Type")
        .cloned()
        .ok_or("die page without a content type")?;
    headers.push(content_type);
    response.headers = headers;
    Ok(response)
}

/// wp_die( __( 'Sorry, you are not allowed to access this page.' ), 403 )
/// through _default_wp_die_handler.
pub fn access_denied(ctx: &mut Ctx) -> Result<Response> {
    let charset = lossy(&option_bytes(ctx, "blog_charset")?);
    let mut out = String::from(
        "<!DOCTYPE html>\n<html lang=\"en-US\">\n<head>\n\t<meta http-equiv=\"Content-Type\" content=\"text/html; charset=",
    );
    out.push_str(&charset);
    // wp_robots() with wp_robots_no_robots and the max-image-preview
    // default, both keyed on blog_public.
    let robots = if option(ctx, "blog_public")?.to_bool() {
        "max-image-preview:large, noindex, follow"
    } else {
        "noindex, nofollow"
    };
    out.push_str(&format!("\" />\n\t<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n\t\t<meta name='robots' content='{robots}' />\n\t<title>WPRS &rsaquo; Error</title>\n"));
    out.push_str(include_str!("../../../wprs-runtime/src/wp_die_style.html"));
    out.push_str("</head>\n<body id=\"error-page\">\n\t<div class=\"wp-die-message\">Sorry, you are not allowed to access this page.</div></body>\n</html>\n\t");
    let _ = login::esc_html;
    Ok(Response {
        status: 403,
        headers: vec![
            (
                "Content-Type".into(),
                format!("text/html; charset={charset}"),
            ),
            ("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()),
            (
                "Cache-Control".into(),
                "no-cache, must-revalidate, max-age=0, no-store, private".into(),
            ),
        ],
        body: out.into_bytes(),
    })
}

/// wp-admin/tools.php up to admin-header.php.
fn tools_prepare(_ctx: &mut Ctx, admin: &mut Admin) -> Result<()> {
    admin.title = "Tools".into();
    admin.screen.add_help((
        "converter".into(),
        "Categories and Tags Converter".into(),
        "<p>Categories have hierarchy, meaning that you can nest sub-categories. Tags do not have hierarchy and cannot be nested. Sometimes people start out using one on their posts, then later realize that the other would work better for their content.</p><p>The Categories and Tags Converter link on this screen will take you to the Import screen, where that Converter is one of the plugins you can install. Once that plugin is installed, the Activate Plugin &amp; Run Importer link will take you to a screen where you can choose to convert tags into categories or vice versa.</p>".into(),
    ));
    admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wordpress.org/documentation/article/tools-screen/\">Documentation on Tools</a></p><p><a href=\"https://wordpress.org/support/forums/\">Support forums</a></p>".into());
    Ok(())
}

/// wp-admin/tools.php after admin-header.php.
fn tools(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    let mut out = String::from("<div class=\"wrap\">\n<h1>Tools</h1>\n");
    if admin.can(ctx, "import")?
        && (admin.can(ctx, "manage_categories")? || admin.can(ctx, "manage_post_tags")?)
    {
        out.push_str("\t\t<div class=\"card\">\n\t\t\t<h2 class=\"title\">Categories and Tags Converter</h2>\n\t\t\t<p>\n\t\t\tIf you want to convert your categories to tags (or vice versa), use the <a href=\"import.php\">Categories and Tags Converter</a> available from the Import screen.\t\t\t</p>\n\t\t</div>\n\t\t");
    }
    out.push_str("</div>\n");
    Ok(out)
}

/// A POST to post.php: the editpost action for attachments (and plugin meta boxes on posts/pages).
fn post_php_post(ctx: &mut Ctx, query: &str) -> Result<Response> {
    if !ctx.plugin_extensions.admin_pages.is_empty() {
        let raw_get = wprs_php::functions::parse_str(query.as_bytes()).unwrap_or_default();
        let raw_post = wprs_php::functions::parse_str_arrays(&ctx.rest_body.0);
        let id = raw_post
            .get(&wprs_php::Key::from_bytes(b"post_ID".to_vec()))
            .or_else(|| raw_get.get(&wprs_php::Key::from_bytes(b"post".to_vec())))
            .map(Value::to_int)
            .unwrap_or(0);
        let post_type = if id > 0 {
            ctx.query_rows(&format!(
                "SELECT post_type FROM {}posts WHERE ID = {id} LIMIT 1",
                ctx.table_prefix()
            ))
            .ok()
            .and_then(|rows| rows.into_iter().next())
            .map(|r| lossy(&wprs_feeds::content::field(&r, "post_type")))
            .unwrap_or_default()
        } else {
            raw_post
                .get(&wprs_php::Key::from_bytes(b"post_type".to_vec()))
                .or_else(|| raw_get.get(&wprs_php::Key::from_bytes(b"post_type".to_vec())))
                .map(|v| lossy(&v.to_string_bytes()))
                .unwrap_or_default()
        };
        if !post_type.is_empty() {
            let slug = format!("post.php?post_type={post_type}");
            if let Some(reg) = ctx.plugin_extensions.find_admin_page(&slug) {
                return serve_plugin_admin_page(ctx, query, raw_get, reg);
            }
        }
    }
    if !ctx.plugin_extensions.meta_boxes.is_empty() {
        let raw_get = wprs_php::functions::parse_str_arrays(query.as_bytes());
        let raw_post = wprs_php::functions::parse_str_arrays(&ctx.rest_body.0);
        let get_str = |arr: &wprs_php::PhpArray, k: &str| match arr
            .get(&wprs_php::Key::from_bytes(k.as_bytes().to_vec()))
        {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        };
        let action = get_str(&raw_post, "action")
            .or_else(|| get_str(&raw_get, "action"))
            .unwrap_or_default();
        let meta_box_loader = get_str(&raw_get, "meta-box-loader").is_some();
        if (action == b"editpost" || meta_box_loader)
            && get_str(&raw_post, "deletepost").is_none()
            && get_str(&raw_post, "wp-preview").is_none()
        {
            let get_post = get_str(&raw_get, "post").map(|v| Value::String(v).to_int());
            let post_id_field = get_str(&raw_post, "post_ID").map(|v| Value::String(v).to_int());
            let id = get_post.or(post_id_field).unwrap_or(0);
            if id > 0
                && let Some(post) = ctx
                    .query_rows(&format!(
                        "SELECT * FROM {}posts WHERE ID = {id} LIMIT 1",
                        ctx.table_prefix()
                    ))
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .next()
            {
                let post_type = lossy(&wprs_feeds::content::field(&post, "post_type"));
                if post_type != "attachment" {
                    let admin = match bootstrap(ctx, "post.php", &post_type)? {
                        Ok(admin) => admin,
                        Err(denied) => return Ok(denied),
                    };
                    if !wprs_auth::capabilities::current_user_can(
                        ctx,
                        b"edit_post",
                        &[Value::Int(id)],
                    )
                    .map_err(|e| e.to_string())?
                    {
                        return die(
                            ctx,
                            &admin,
                            "Sorry, you are not allowed to edit this item.",
                            None,
                            403,
                        );
                    }
                    let nonce_ok = if let Some(n) = get_str(&raw_post, "_wpnonce") {
                        super::media_ajax::verify_nonce(ctx, &n, &format!("update-post_{id}"))?
                    } else if let Some(n) = get_str(&raw_get, "meta-box-loader-nonce") {
                        super::media_ajax::verify_nonce(ctx, &n, "meta-box-loader")?
                    } else {
                        false
                    };
                    if !nonce_ok {
                        return super::options::nonce_ays(ctx, &admin, None);
                    }
                    let boxes = ctx.plugin_extensions.meta_boxes_for(&post_type);
                    for mb in boxes {
                        if let Some(save) = mb.save_post {
                            save(ctx, id, &raw_post);
                        }
                    }
                    let location = login::admin_url(
                        ctx,
                        &format!("post.php?post={id}&action=edit&message=1"),
                        "admin",
                    )?;
                    let headers = page::response_headers(ctx, &admin)?;
                    return login::redirect(ctx, headers, location, 302);
                }
            }
        }
    }
    let request = super::options::Request::parse(ctx, query)?;
    let int = |v: Option<Vec<u8>>| v.map(|v| Value::String(v).to_int());
    let get_post = request
        .get
        .get(&wprs_php::Key::from_bytes(b"post".to_vec()))
        .map(|v| v.to_int());
    let post_id_field = int(request
        .post
        .get(&wprs_php::Key::from_bytes(b"post_ID".to_vec()))
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            _ => None,
        }));
    if let (Some(a), Some(b)) = (get_post, post_id_field)
        && a != b
    {
        let admin = match bootstrap(ctx, "post.php", "")? {
            Ok(admin) => admin,
            Err(denied) => return Ok(denied),
        };
        return die(
            ctx,
            &admin,
            "A post ID mismatch has been detected.",
            Some("Sorry, you are not allowed to edit this item."),
            400,
        );
    }
    let id = get_post.or(post_id_field).unwrap_or(0);
    let action = request.request("action").unwrap_or_default();
    if action == b"post-quickdraft-save"
        && request.request("deletepost").is_none()
        && request.request("wp-preview").is_none()
    {
        return super::dashboard::quick_draft_save(ctx, &request, id);
    }
    let post = if id > 0 {
        ctx.query_rows(&format!(
            "SELECT * FROM {}posts WHERE ID = {id} LIMIT 1",
            ctx.table_prefix()
        ))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
    } else {
        None
    };
    if action != b"editpost"
        || request.request("deletepost").is_some()
        || request.request("wp-preview").is_some()
    {
        let admin = match bootstrap(ctx, "post.php", "")? {
            Ok(admin) => admin,
            Err(denied) => return Ok(denied),
        };
        let target = if id > 0 && request.request("wp-preview").is_some() {
            format!("post.php?post={id}&action=edit")
        } else {
            "edit.php".to_string()
        };
        let location = login::admin_url(ctx, &target, "admin")?;
        let headers = page::response_headers(ctx, &admin)?;
        return login::redirect(ctx, headers, location, 302);
    }
    let Some(post) = post else {
        let admin = match bootstrap(ctx, "post.php", "")? {
            Ok(admin) => admin,
            Err(denied) => return Ok(denied),
        };
        return die(
            ctx,
            &admin,
            "You attempted to edit an item that does not exist. Perhaps it was deleted?",
            None,
            404,
        );
    };
    let post_type = lossy(&wprs_feeds::content::field(&post, "post_type"));
    let mut admin = match bootstrap(ctx, "post.php", &post_type)? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if post_type != "attachment" {
        if !wprs_auth::capabilities::current_user_can(ctx, b"edit_post", &[Value::Int(id)])
            .map_err(|e| e.to_string())?
        {
            return die(
                ctx,
                &admin,
                "Sorry, you are not allowed to edit this item.",
                None,
                403,
            );
        }
        let nonce_ok = if let Some(n) = request.request("_wpnonce") {
            super::media_ajax::verify_nonce(ctx, &n, &format!("update-post_{id}"))?
        } else if let Some(n) = request.request("meta-box-loader-nonce") {
            super::media_ajax::verify_nonce(ctx, &n, "meta-box-loader")?
        } else {
            false
        };
        if !nonce_ok {
            let referer = super::options::nonce_ays_referer(ctx, &request);
            return super::options::nonce_ays(ctx, &admin, referer.as_deref());
        }
        let location = login::admin_url(
            ctx,
            &format!("post.php?post={id}&action=edit&message=1"),
            "admin",
        )?;
        let headers = page::response_headers(ctx, &admin)?;
        return login::redirect(ctx, headers, location, 302);
    }
    if let Some(posted) = request
        .post
        .get(&wprs_php::Key::from_bytes(b"post_type".to_vec()))
        && !matches!(posted, Value::String(s) if *s == post_type.as_bytes())
    {
        return die(
            ctx,
            &admin,
            "A post type mismatch has been detected.",
            Some("Sorry, you are not allowed to edit this item."),
            400,
        );
    }
    match super::edit_form_attachment::edit_post(ctx, &mut admin, &request, &post)? {
        super::edit_form_attachment::Saved::Redirect(location) => {
            let headers = page::response_headers(ctx, &admin)?;
            login::redirect(ctx, headers, location.into_bytes(), 302)
        }
        super::edit_form_attachment::Saved::Die(message, status) => {
            die(ctx, &admin, &message, None, status)
        }
        super::edit_form_attachment::Saved::Ays => {
            let referer = super::options::nonce_ays_referer(ctx, &request);
            super::options::nonce_ays(ctx, &admin, referer.as_deref())
        }
    }
}

/// Redirect classic WordPress CPT admin URLs (`edit.php?post_type=...`,
/// `post-new.php?post_type=...`) to the owning plugin's registered admin screen
/// when that plugin is active (e.g. `wprs-commerce` Products, Coupons, Orders).
fn plugin_cpt_redirect(
    ctx: &mut Ctx,
    admin: &Admin,
    pagenow: &str,
    post_type: &str,
) -> Result<Option<Response>> {
    let target = match (pagenow, post_type) {
        ("post-new.php", "product") => {
            Some(("wc-products", "admin.php?page=wc-products&action=new"))
        }
        ("edit.php", "product") => Some(("wc-products", "admin.php?page=wc-products")),
        ("post-new.php", "shop_coupon") => {
            Some(("wc-coupons", "admin.php?page=wc-coupons&action=new"))
        }
        ("edit.php", "shop_coupon") => Some(("wc-coupons", "admin.php?page=wc-coupons")),
        ("post-new.php", "shop_order") => {
            Some(("wc-orders", "admin.php?page=wc-orders&action=new"))
        }
        ("edit.php", "shop_order") => Some(("wc-orders", "admin.php?page=wc-orders")),
        _ => None,
    };
    let Some((slug, rel)) = target else {
        return Ok(None);
    };
    if ctx.plugin_extensions.find_admin_page(slug).is_none() {
        return Ok(None);
    }
    let location = login::admin_url(ctx, rel, "admin")?;
    let headers = page::response_headers(ctx, admin)?;
    Ok(Some(login::redirect(ctx, headers, location, 302)?))
}

/// post-new.php and post.php?action=edit: the block editor screen.
fn editor_screen(ctx: &mut Ctx, pagenow: &'static str, query: &str) -> Result<Response> {
    if !ctx.plugin_extensions.admin_pages.is_empty() {
        let get = wprs_php::functions::parse_str(query.as_bytes()).unwrap_or_default();
        let action = get
            .get(&wprs_php::Key::from_bytes(b"action".to_vec()))
            .map(|v| lossy(&v.to_string_bytes()))
            .unwrap_or_default();
        let is_post_method = ctx.method.eq_ignore_ascii_case("POST");
        let intercept =
            pagenow == "post-new.php" || is_post_method || action.is_empty() || action == "edit";
        if intercept {
            let pt = if pagenow == "post-new.php" {
                get.get(&wprs_php::Key::from_bytes(b"post_type".to_vec()))
                    .map(|v| lossy(&v.to_string_bytes()))
                    .unwrap_or_default()
            } else {
                let id = get
                    .get(&wprs_php::Key::from_bytes(b"post".to_vec()))
                    .map(Value::to_int)
                    .unwrap_or(0);
                if id > 0 {
                    ctx.query_rows(&format!(
                        "SELECT post_type FROM {}posts WHERE ID = {id} LIMIT 1",
                        ctx.table_prefix()
                    ))
                    .ok()
                    .and_then(|rows| rows.into_iter().next())
                    .map(|r| lossy(&wprs_feeds::content::field(&r, "post_type")))
                    .unwrap_or_default()
                } else {
                    get.get(&wprs_php::Key::from_bytes(b"post_type".to_vec()))
                        .map(|v| lossy(&v.to_string_bytes()))
                        .unwrap_or_default()
                }
            };
            if !pt.is_empty() {
                let slug = format!("{pagenow}?post_type={pt}");
                if let Some(reg) = ctx.plugin_extensions.find_admin_page(&slug) {
                    return serve_plugin_admin_page(ctx, query, get, reg);
                }
            }
        }
    }
    let request = super::editor::Request::parse(pagenow, query)?;
    let typenow = super::editor::typenow(ctx, pagenow, &request)?;
    let mut admin = match bootstrap(ctx, pagenow, &typenow)? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if pagenow == "post.php" && request.action.is_empty() {
        let location = login::admin_url(ctx, "edit.php", "admin")?;
        let headers = page::response_headers(ctx, &admin)?;
        return login::redirect(ctx, headers, location, 302);
    }
    if pagenow == "post-new.php"
        && let Some(resp) = plugin_cpt_redirect(ctx, &admin, pagenow, &typenow)?
    {
        return Ok(resp);
    }
    if matches!(request.action.as_slice(), b"delete" | b"trash" | b"untrash") {
        return super::editor::post_action(ctx, &admin, &request, query);
    }
    // load-post.php / load-post-new.php: wp_set_up_cross_origin_isolation.
    let isolate = cross_origin_isolation(ctx, &mut admin, &typenow, query)?;
    let mut response = editor_response(ctx, &mut admin, pagenow, &request)?;
    if isolate {
        // The output buffer callback: the header, then
        // wp_add_crossorigin_attributes over everything printed.
        let site_url = option_bytes(ctx, "siteurl")?;
        response.headers.push((
            "Document-Isolation-Policy".into(),
            "isolate-and-credentialless".into(),
        ));
        response.body = super::cross_origin::add_crossorigin_attributes(&site_url, &response.body);
    }
    Ok(response)
}

/// wp_set_up_cross_origin_isolation() on the post editor screens: whether
/// it starts the cross-origin isolation output buffer.
fn cross_origin_isolation(
    ctx: &mut Ctx,
    admin: &mut Admin,
    typenow: &str,
    query: &str,
) -> Result<bool> {
    if !super::cross_origin::enabled(ctx) {
        return Ok(false);
    }
    // $screen->is_block_editor(): the ported editor screens are the block
    // editor for every post type but attachments (use_block_editor_for_post_type).
    if typenow == "attachment" {
        return Ok(false);
    }
    // A third-party `action` other than 'edit' skips isolation.
    let get = wprs_php::functions::parse_str(query.as_bytes()).ok_or("unparseable query")?;
    if let Some(action) = get.get(&wprs_php::Key::from_bytes(b"action".to_vec()))
        && !matches!(action, Value::String(s) if s == b"edit")
    {
        return Ok(false);
    }
    if !admin.can(ctx, "upload_files")? {
        return Ok(false);
    }
    // wp_start_cross_origin_isolation_output_buffer.
    Ok(super::cross_origin::should_start_cross_origin_isolation_output_buffer(ctx))
}

fn editor_response(
    ctx: &mut Ctx,
    admin: &mut Admin,
    pagenow: &'static str,
    request: &super::editor::Request,
) -> Result<Response> {
    let prepared = if pagenow == "post-new.php" {
        super::editor::prepare_new(ctx, admin, request)?
    } else {
        super::editor::prepare_edit(ctx, admin, request)?
    };
    let editor = match prepared {
        Ok(editor) => editor,
        Err(super::editor::Denied::Die(message, title, status)) => {
            return die(ctx, admin, &message, title.as_deref(), status);
        }
        Err(super::editor::Denied::Redirect(location)) => {
            let headers = page::response_headers(ctx, admin)?;
            return login::redirect(ctx, headers, location.into_bytes(), 302);
        }
    };
    if pagenow == "post.php" {
        admin.edit_title = super::editor::post_title_for_admin_title(ctx, editor.ty, &editor.post)?;
        admin.toolbar_edit_node = super::editor::toolbar_edit_node(ctx, editor.ty, &editor.post)?;
    }
    let menu_html = menu::output(ctx, admin)?;
    let mut body = page::header(ctx, admin, &menu_html)?;
    body.extend(editor.content.into_bytes());
    body.extend(page::footer(ctx, admin)?);
    let headers = page::response_headers(ctx, admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// edit-comments.php: a bulk action's redirect, else the list.
fn edit_comments(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let mut admin = match bootstrap(ctx, "edit-comments.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    // The edit_posts wp_die() comes first; prepare() prints it.
    if admin.can(ctx, "edit_posts")?
        && let Some(response) = super::comments_bulk::handle(ctx, &mut admin, query)?
    {
        return Ok(response);
    }
    let table = match super::comments_list::prepare(ctx, &mut admin, query)? {
        Ok(table) => table,
        Err(message) => return die(ctx, &admin, &message, None, 403),
    };
    admin.screen.options = Some(super::comments_list::screen_options(&table));
    let menu_html = menu::output(ctx, &mut admin)?;
    let mut body = page::header(ctx, &mut admin, &menu_html)?;
    let content = super::comments_list::render(ctx, &mut admin, &table)?;
    body.extend(content.into_bytes());
    body.extend(page::footer(ctx, &mut admin)?);
    let headers = page::response_headers(ctx, &admin)?;
    Ok(Response {
        status: 200,
        headers,
        body,
    })
}

/// wp-admin/media.php: deprecated; every action redirects to upload.php
/// with error=deprecated (and the item for edit/editattachment).
fn media_php(ctx: &mut Ctx, query: &str) -> Result<Response> {
    let get = wprs_php::functions::parse_str(query.as_bytes()).unwrap_or_default();
    let text = |name: &str| match get.get(&wprs_php::Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    let admin = match bootstrap(ctx, "media.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let action = text("action").unwrap_or_default();
    let target = match action.as_slice() {
        b"edit" | b"editattachment" => {
            let id = text("attachment_id").unwrap_or_default();
            if id.is_empty() || id == b"0" {
                "upload.php?error=deprecated".to_string()
            } else {
                format!(
                    "upload.php?item={}&error=deprecated",
                    Value::String(id).to_int()
                )
            }
        }
        _ => "upload.php?error=deprecated".to_string(),
    };
    let location = login::admin_url(ctx, &target, "admin")?;
    let headers = page::response_headers(ctx, &admin)?;
    login::redirect(ctx, headers, location, 302)
}

/// widgets.php: permission and theme-support checks.
fn theme_feature_screen(ctx: &mut Ctx, pagenow: &'static str, _query: &str) -> Result<Response> {
    let mut admin = match bootstrap(ctx, pagenow, "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let widgets = match wprs_theme::bundled::current(ctx).map_err(|e| e.to_string())? {
        (_, Some(theme)) => wprs_theme::theme_info::theme_support(theme, "widgets").is_some(),
        (_, None) => wprs_theme::classic::supports::current_theme_supports(ctx, "widgets", &[])
            .map_err(|e| e.to_string())?,
    };
    let permission = "<h1>You need a higher level of permission.</h1><p>Sorry, you are not allowed to edit theme options on this site.</p>";
    if !admin.can(ctx, "edit_theme_options")? {
        return die(ctx, &admin, permission, None, 403);
    }
    if !widgets {
        return die(
            ctx,
            &admin,
            "The theme you are currently using is not widget-aware, meaning that it has no sidebars that you are able to change. For information on making your theme widget-aware, please <a href=\"https://developer.wordpress.org/themes/functionality/widgets/\">follow these instructions</a>.",
            None,
            500,
        );
    }
    let _ = &mut admin;
    super::widgets_screen::serve(ctx, admin)
}

/// Dispatch a registered compiled-in plugin admin page (for `admin.php?page=...`,
/// `edit.php?post_type=...`, `post-new.php?post_type=...`, and `post.php?post_type=...`).
pub fn serve_plugin_admin_page(
    ctx: &mut Ctx,
    raw_query: &str,
    get: wprs_php::PhpArray,
    reg: wprs_sdk::AdminPageRegistration<Ctx>,
) -> Result<Response> {
    let mut admin = match bootstrap(ctx, "admin.php", "")? {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if !admin.can(ctx, &reg.meta.capability)? {
        return die(
            ctx,
            &admin,
            "Sorry, you are not allowed to access this page.",
            None,
            403,
        );
    }
    let page_slug = if reg.meta.slug.contains(".php") {
        reg.meta.slug.clone()
    } else {
        format!("admin.php?page={}", reg.meta.slug)
    };
    let parent_file = match reg.meta.parent_slug.as_deref() {
        Some(parent) if parent.contains(".php") => parent.to_owned(),
        Some(parent) => format!("admin.php?page={parent}"),
        None => page_slug.clone(),
    };
    admin.title = reg.meta.page_title.clone();
    admin.parent_file = parent_file;
    admin.submenu_file = Some(page_slug);
    if let Some(Value::String(path)) = get.get(&wprs_php::Key::from_bytes(b"path".to_vec())) {
        let encoded: String = lossy(path)
            .chars()
            .map(|c| {
                if c == '/' {
                    "%2F".to_owned()
                } else {
                    c.to_string()
                }
            })
            .collect();
        let route_slug = format!("{}&path={encoded}", reg.meta.slug);
        if let Some(route) = ctx.plugin_extensions.find_admin_page(&route_slug) {
            admin.parent_file = match route.meta.parent_slug.as_deref() {
                Some(parent) if parent.contains(".php") => parent.to_owned(),
                Some(parent) => format!("admin.php?page={parent}"),
                None => format!("admin.php?page={route_slug}"),
            };
            admin.submenu_file = Some(format!("admin.php?page={route_slug}"));
        }
    }
    let screen_id = format!(
        "toplevel_page_{}",
        reg.meta
            .slug
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect::<String>()
    );
    admin.screen.id = screen_id.clone();
    admin.screen.base = screen_id;

    let post = if ctx.method == "POST" {
        wprs_php::functions::parse_str_arrays(&ctx.rest_body.0)
    } else {
        wprs_php::PhpArray::new()
    };
    let req = wprs_sdk::AdminPageRequest {
        method: ctx.method.clone(),
        query: get,
        post,
        raw_query: raw_query.to_owned(),
    };
    match (reg.handler)(ctx, &req) {
        wprs_sdk::AdminPageResponse::Html(content) => {
            let menu_html = super::menu::output(ctx, &mut admin)?;
            let mut body = page::header(ctx, &mut admin, &menu_html)?;
            body.extend(content.into_bytes());
            body.extend(page::footer(ctx, &mut admin)?);
            let headers = page::response_headers(ctx, &admin)?;
            Ok(Response {
                status: 200,
                headers,
                body,
            })
        }
        wprs_sdk::AdminPageResponse::Page {
            body_classes,
            head_html,
            content,
            footer_html,
        } => {
            if !body_classes.is_empty() {
                if !admin.admin_body_class.is_empty() {
                    admin.admin_body_class.push(' ');
                }
                admin.admin_body_class.push_str(&body_classes.join(" "));
            }
            if !head_html.is_empty() {
                admin.admin_head.push_str(&head_html);
            }
            if !footer_html.is_empty() {
                admin.footer_scripts.push_str(&footer_html);
            }
            let menu_html = super::menu::output(ctx, &mut admin)?;
            let mut body = page::header(ctx, &mut admin, &menu_html)?;
            body.extend(content.into_bytes());
            body.extend(page::footer(ctx, &mut admin)?);
            let headers = page::response_headers(ctx, &admin)?;
            Ok(Response {
                status: 200,
                headers,
                body,
            })
        }
        wprs_sdk::AdminPageResponse::Redirect(location) => {
            let headers = page::response_headers(ctx, &admin)?;
            crate::login::redirect(ctx, headers, location.into_bytes(), 302)
        }
        wprs_sdk::AdminPageResponse::Download {
            content_type,
            filename,
            body,
        } => {
            let safe_name: String = filename
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .collect();
            let safe_name = if safe_name.is_empty() {
                "export.json".to_owned()
            } else {
                safe_name
            };
            Ok(Response {
                status: 200,
                headers: vec![
                    ("Content-Type".into(), content_type),
                    (
                        "Content-Disposition".into(),
                        format!("attachment; filename=\"{safe_name}\""),
                    ),
                    ("X-Content-Type-Options".into(), "nosniff".into()),
                ],
                body,
            })
        }
        wprs_sdk::AdminPageResponse::Error { status, message } => {
            die(ctx, &admin, &message, None, status)
        }
    }
}

fn parse_welcome_toggle(query: &str) -> Option<(bool, Vec<u8>)> {
    let get = wprs_php::functions::parse_str(query.as_bytes())?;
    let Some(Value::String(v)) = get.get(&wprs_php::Key::from_bytes(b"welcome".to_vec())) else {
        return None;
    };
    let nonce = match get
        .get(&wprs_php::Key::from_bytes(b"welcomepanelnonce".to_vec()))
        .or_else(|| get.get(&wprs_php::Key::from_bytes(b"_wpnonce".to_vec())))
    {
        Some(Value::String(n)) => n.clone(),
        _ => Vec::new(),
    };
    Some((!v.is_empty() && v.as_slice() != b"0", nonce))
}

#[cfg(test)]
mod welcome_csrf_tests {
    use super::*;

    #[test]
    fn parse_welcome_toggle_extracts_show_and_nonce() {
        assert_eq!(parse_welcome_toggle("foo=bar"), None);
        assert_eq!(parse_welcome_toggle("welcome=0"), Some((false, Vec::new())));
        assert_eq!(
            parse_welcome_toggle("welcome=0&welcomepanelnonce=abc123"),
            Some((false, b"abc123".to_vec()))
        );
        assert_eq!(
            parse_welcome_toggle("welcome=1&_wpnonce=xyz789"),
            Some((true, b"xyz789".to_vec()))
        );
    }
}
