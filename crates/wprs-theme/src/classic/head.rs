//! The document actions of a classic theme: default-filters.php's wp_head,
//! wp_footer, wp_enqueue_scripts, enqueue_block_assets and
//! wp_print_footer_scripts callbacks, registered as request hooks so theme
//! callbacks interleave by priority and can remove them; the front-end
//! WP_Styles and WP_Scripts queues they print; and
//! wp_load_classic_theme_block_styles_on_demand() with
//! wp_hoist_late_printed_styles(), which moves the block styles printed at
//! wp_footer into the HEAD through the template enhancement output buffer.
use super::{echo, take_hook_error};
use crate::styles::{Style, Styles, print_styles};
use crate::{ThemeContext, ThemeError, page};
use std::sync::Arc;
use wprs_hooks::{Callback, apply_filters, do_action};
use wprs_php::Value;
use wprs_query::wp_query::{QueriedObject, WpQuery, get_queried_object};

fn unsupported<T>(part: impl Into<String>) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

const BLOCK_STYLES_PLACEHOLDER: &str = ":root { --wp-internal-comment: \"Placeholder for wp_hoist_late_printed_styles() to replace with the block styles printed at wp_footer.\" }";
const GLOBAL_STYLES_PLACEHOLDER: &str = ":root { --wp-internal-comment: \"Placeholder for wp_hoist_late_printed_styles() to replace with the global-styles printed at wp_footer.\" }";

/// One registered WP_Scripts item of the ported subset.
#[derive(Debug, Clone)]
pub struct Script {
    pub handle: String,
    /// `$src`; None is `false`.
    pub src: Option<Vec<u8>>,
    pub deps: Vec<String>,
    /// `$ver`: None is `null` (no version argument).
    pub ver: Option<String>,
    pub in_footer: bool,
    pub strategy: Option<&'static str>,
}

/// The request's WP_Styles and WP_Scripts state for a classic theme.
#[derive(Debug, Default)]
pub struct Assets {
    pub(crate) styles: Styles,
    scripts: Vec<Script>,
    script_queue: Vec<String>,
    scripts_done: Vec<String>,
    hoist: Option<Hoist>,
    /// The output buffer level wp_start_template_enhancement_output_buffer()
    /// opened.
    enhancement_level: Option<usize>,
    /// wp_admin_bar_render()'s static $rendered.
    admin_bar_rendered: bool,
}

/// wp_hoist_late_printed_styles(): the placeholder comment and the styles
/// its capture callback printed at wp_print_footer_scripts.
#[derive(Debug, Default, Clone)]
struct Hoist {
    placeholder: String,
    core_blocks: Vec<u8>,
    other_blocks: Vec<u8>,
    global: Vec<u8>,
    late: Vec<u8>,
}

fn assets<C: ThemeContext>(ctx: &mut C) -> &mut Assets {
    &mut ctx.theme_state().classic.assets
}

/// Core callbacks wp-admin runs through its own ported asset code (the
/// block editor's asset hooks and footer script printing). Their front-end
/// implementations here are not registered in the admin, where they would
/// run a second time against the theme's queues.
const ADMIN_PORTED: &[(&str, &str)] = &[
    ("wp_print_footer_scripts", "_wp_footer_scripts"),
    ("enqueue_block_assets", "wp_enqueue_classic_theme_styles"),
    (
        "enqueue_block_assets",
        "wp_enqueue_registered_block_scripts_and_styles",
    ),
    ("enqueue_block_assets", "enqueue_block_styles_assets"),
];

fn add<C: ThemeContext + 'static>(
    ctx: &mut C,
    hook: &str,
    id: &str,
    priority: i64,
    f: fn(&mut C) -> Result<(), ThemeError>,
) {
    if ctx.is_admin() && ADMIN_PORTED.contains(&(hook, id)) {
        return;
    }
    super::add_action(ctx, hook, id, priority, f);
}

fn return_true<C: ThemeContext + 'static>(ctx: &mut C, hook: &str) {
    ctx.hooks().add(
        hook,
        "__return_true",
        0,
        Callback {
            function: Arc::new(|_: &mut C, _: &[Value]| Value::Bool(true)),
            accepted_args: 0,
        },
    );
}

fn noop(_: &mut impl ThemeContext) -> Result<(), ThemeError> {
    Ok(())
}

/// wp_setup_widgets_block_editor().
fn setup_widgets_block_editor<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    super::supports::add_theme_support(ctx, "widgets-block-editor", Vec::new())?;
    Ok(())
}

/// default-filters.php's document callbacks and
/// wp_load_classic_theme_block_styles_on_demand(), in registration order.
/// Runs before the theme's functions.php.
pub fn register_defaults<C: ThemeContext + 'static>(ctx: &mut C) {
    // after_setup_theme at priority 1, in default-filters.php order.
    // _add_default_theme_supports() and wp_enable_block_templates() only act
    // for block themes and themes with theme.json, which never load here.
    add(
        ctx,
        "after_setup_theme",
        "_add_default_theme_supports",
        1,
        noop,
    );
    add(
        ctx,
        "after_setup_theme",
        "wp_setup_widgets_block_editor",
        1,
        setup_widgets_block_editor,
    );
    add(
        ctx,
        "after_setup_theme",
        "wp_enable_block_templates",
        1,
        noop,
    );
    register_default_styles(ctx);
    crate::widget_group::register_hooks(ctx);
    add(
        ctx,
        "wp_loaded",
        "_custom_header_background_just_in_time",
        10,
        custom_header_background_just_in_time,
    );
    add(
        ctx,
        "wp_head",
        "rest_output_link_wp_head",
        10,
        rest_output_link,
    );
    add(ctx, "wp_head", "_wp_render_title_tag", 1, render_title_tag);
    add(ctx, "wp_head", "wp_enqueue_scripts", 1, wp_enqueue_scripts);
    add(ctx, "wp_head", "wp_resource_hints", 2, resource_hints);
    add(ctx, "wp_head", "wp_preload_resources", 1, preload_resources);
    add(ctx, "wp_head", "feed_links", 2, feed_links);
    add(ctx, "wp_head", "feed_links_extra", 3, feed_links_extra);
    add(ctx, "wp_head", "rsd_link", 10, rsd_link);
    add(ctx, "wp_head", "locale_stylesheet", 10, locale_stylesheet);
    add(ctx, "wp_head", "wp_robots", 1, robots);
    add(
        ctx,
        "wp_head",
        "print_emoji_detection_script",
        7,
        print_emoji_detection_script,
    );
    add(ctx, "wp_head", "wp_print_styles", 8, wp_print_styles);
    add(
        ctx,
        "wp_head",
        "wp_print_head_scripts",
        9,
        wp_print_head_scripts,
    );
    add(ctx, "wp_head", "wp_generator", 10, generator);
    add(ctx, "wp_head", "rel_canonical", 10, rel_canonical);
    add(
        ctx,
        "wp_head",
        "wp_shortlink_wp_head",
        10,
        shortlink_wp_head,
    );
    add(ctx, "wp_head", "wp_custom_css_cb", 101, custom_css_cb);
    add(ctx, "wp_head", "wp_site_icon", 99, site_icon);
    add(
        ctx,
        "wp_footer",
        "wp_print_speculation_rules",
        10,
        speculation_rules,
    );
    add(
        ctx,
        "wp_footer",
        "wp_print_footer_scripts",
        20,
        wp_print_footer_scripts,
    );
    add(
        ctx,
        "wp_print_footer_scripts",
        "_wp_footer_scripts",
        10,
        wp_footer_scripts,
    );
    add(
        ctx,
        "wp_enqueue_scripts",
        "wp_enqueue_emoji_styles",
        10,
        enqueue_emoji_styles,
    );
    add(ctx, "wp_head", "wp_post_preview_js", 1, post_preview_js);
    add(
        ctx,
        "wp_head",
        "_custom_logo_header_styles",
        10,
        custom_logo_header_styles,
    );
    add(
        ctx,
        "wp_enqueue_scripts",
        "wp_localize_jquery_ui_datepicker",
        1000,
        noop,
    );
    add(
        ctx,
        "wp_enqueue_scripts",
        "wp_common_block_scripts_and_styles",
        10,
        common_block_scripts_and_styles,
    );
    add(
        ctx,
        "wp_enqueue_scripts",
        "wp_enqueue_classic_theme_styles",
        10,
        enqueue_classic_theme_styles,
    );
    add(
        ctx,
        "enqueue_block_assets",
        "wp_enqueue_classic_theme_styles",
        10,
        enqueue_classic_theme_styles,
    );
    add(
        ctx,
        "enqueue_block_assets",
        "wp_enqueue_registered_block_scripts_and_styles",
        10,
        enqueue_registered_block_scripts_and_styles,
    );
    add(
        ctx,
        "enqueue_block_assets",
        "enqueue_block_styles_assets",
        30,
        noop,
    );
    add(
        ctx,
        "wp_enqueue_scripts",
        "wp_enqueue_global_styles",
        10,
        enqueue_global_styles,
    );
    add(
        ctx,
        "wp_footer",
        "wp_enqueue_global_styles",
        1,
        enqueue_global_styles,
    );
    add(
        ctx,
        "wp_enqueue_scripts",
        "wp_enqueue_stored_styles",
        10,
        enqueue_stored_styles,
    );
    add(
        ctx,
        "wp_footer",
        "wp_enqueue_stored_styles",
        1,
        enqueue_stored_styles,
    );
    add(
        ctx,
        "wp_head",
        "wp_enqueue_img_auto_sizes_contain_css_fix",
        0,
        enqueue_img_auto_sizes_contain_css_fix,
    );
    add(
        ctx,
        "wp_head",
        "wp_print_auto_sizes_contain_css_fix",
        1,
        print_auto_sizes_contain_css_fix,
    );
    add(
        ctx,
        "wp_head",
        "wp_maybe_inline_styles",
        1,
        maybe_inline_styles,
    );
    add(
        ctx,
        "wp_footer",
        "wp_maybe_inline_styles",
        1,
        maybe_inline_styles,
    );
    add(
        ctx,
        "wp_enqueue_scripts",
        "wp_enqueue_admin_bar_bump_styles",
        10,
        admin_bar_bump_styles,
    );
    add(
        ctx,
        "wp_enqueue_scripts",
        "wp_enqueue_admin_bar_header_styles",
        10,
        admin_bar_header_styles,
    );
    add(
        ctx,
        "wp_body_open",
        "wp_admin_bar_render",
        0,
        admin_bar_render,
    );
    add(
        ctx,
        "wp_footer",
        "wp_admin_bar_render",
        1000,
        admin_bar_render,
    );
    add(
        ctx,
        "wp_head",
        "wp_oembed_add_discovery_links",
        4,
        oembed_add_discovery_links,
    );
    add(
        ctx,
        "wp_head",
        "wp_oembed_add_discovery_links",
        10,
        oembed_add_discovery_links,
    );
    add(ctx, "wp_head", "wp_oembed_add_host_js", 10, noop);
    add(
        ctx,
        "wp_enqueue_scripts",
        "wp_enqueue_block_template_skip_link",
        10,
        noop,
    );
    add(ctx, "wp_footer", "the_block_template_skip_link", 10, noop);
    add(ctx, "wp_head", "wp_print_font_faces", 50, print_font_faces);
    add(
        ctx,
        "wp_before_include_template",
        "wp_start_template_enhancement_output_buffer",
        1000,
        start_output_buffer,
    );
    // wp_load_classic_theme_block_styles_on_demand() at wp_default_styles.
    return_true(ctx, "wp_should_output_buffer_template_for_enhancement");
    return_true(ctx, "should_load_separate_core_block_assets");
    return_true(ctx, "should_load_block_assets_on_demand");
    add(
        ctx,
        "wp_template_enhancement_output_buffer_started",
        "wp_hoist_late_printed_styles",
        10,
        hoist_late_printed_styles,
    );
    // block-supports/duotone.php: add_action( 'wp_footer', [ 'WP_Duotone',
    // 'output_footer_assets' ], 10 ), registered ahead of the theme's hooks.
    add(
        ctx,
        "wp_footer",
        "WP_Duotone::output_footer_assets",
        10,
        duotone_footer_assets,
    );
    // wp-settings.php: add_action( 'after_setup_theme', [ wp_script_modules(),
    // 'add_hooks' ] ), ahead of the theme's own after_setup_theme callbacks.
    add(
        ctx,
        "after_setup_theme",
        "WP_Script_Modules::add_hooks",
        10,
        add_script_module_hooks,
    );
}

/// WP_Script_Modules::add_hooks() for a classic theme: the import map,
/// enqueued modules, preloads and module data, all at wp_footer priority 10
/// and registered after the theme's functions.php hooks (one callback here;
/// the a11y callback is refused by the printing code when it would print).
fn add_script_module_hooks<C: ThemeContext + 'static>(ctx: &mut C) -> Result<(), ThemeError> {
    add(
        ctx,
        "wp_footer",
        "wprs_script_modules_footer",
        10,
        script_modules_footer,
    );
    Ok(())
}

/// WP_Duotone::output_footer_assets() for a classic theme: the SVG filter
/// definitions, then the block filter CSS as the core-block-supports-duotone
/// style, which prints with the late styles.
fn duotone_footer_assets<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let presets = crate::duotone::used_presets_css(ctx);
    let css = crate::duotone::block_stylesheet(ctx);
    let svg = crate::duotone::output_footer_assets(ctx)?;
    echo(ctx, svg);
    // An empty registered style prints nothing.
    if presets.is_none() && css.is_empty() {
        return Ok(());
    }
    let handle = "core-block-supports-duotone";
    wp_register_style(ctx, handle, None, &[], None, "all");
    if let Some(presets) = presets {
        wp_add_inline_style(ctx, handle, &presets);
    }
    if !css.is_empty() {
        wp_add_inline_style(ctx, handle, &css);
    }
    enqueue_style(ctx, handle)
}

/// print_import_map, print_enqueued_script_modules,
/// print_script_module_preloads and print_script_module_data.
fn script_modules_footer<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if ctx.theme_state().script_modules.is_empty() {
        return Ok(());
    }
    let mut out = crate::script_modules::classic_footer(ctx)?;
    out.extend(page::script_module_data(ctx)?);
    echo(ctx, out);
    Ok(())
}

fn main_query<C: ThemeContext>(ctx: &mut C) -> Result<WpQuery, ThemeError> {
    match ctx.theme_state().main.clone() {
        Some(main) => Ok(main),
        None => unsupported("document hooks without a main query"),
    }
}

fn queried<C: ThemeContext>(
    ctx: &mut C,
    main: &WpQuery,
) -> Result<Option<QueriedObject>, ThemeError> {
    Ok(get_queried_object(ctx, main)?.0)
}

fn doing<C: ThemeContext>(ctx: &mut C, hook: &str) -> bool {
    ctx.hooks().doing(Some(hook))
}

/// wp_should_load_separate_core_block_assets().
fn separate_core_block_assets<C: ThemeContext>(ctx: &mut C) -> Result<bool, ThemeError> {
    let value = apply_filters(
        ctx,
        "should_load_separate_core_block_assets",
        Value::Bool(false),
        &[],
    );
    take_hook_error(ctx)?;
    Ok(value.to_bool())
}

/// wp_should_load_block_assets_on_demand().
pub(crate) fn assets_on_demand<C: ThemeContext>(ctx: &mut C) -> Result<bool, ThemeError> {
    let separate = separate_core_block_assets(ctx)?;
    let value = apply_filters(
        ctx,
        "should_load_block_assets_on_demand",
        Value::Bool(separate),
        &[],
    );
    take_hook_error(ctx)?;
    Ok(value.to_bool())
}

fn hoisting<C: ThemeContext>(ctx: &mut C) -> bool {
    ctx.hooks()
        .has(
            "wp_template_enhancement_output_buffer_started",
            Some("wp_hoist_late_printed_styles"),
            None,
        )
        .to_bool()
}

// ---------------------------------------------------------------------------
// WP_Styles / WP_Scripts for themes.

/// One stylesheet a theme callback registered, handed to the admin's
/// WP_Styles: ( handle, src, deps, ver, media, inline styles ).
#[derive(Debug, Clone)]
pub struct TakenStyle {
    pub handle: String,
    pub src: Option<Vec<u8>>,
    pub deps: Vec<String>,
    pub ver: String,
    pub media: Option<String>,
    pub after: Vec<String>,
}

/// What theme callbacks registered and enqueued on an admin hook; the
/// admin applies it to its own WP_Scripts and WP_Styles, which these
/// callbacks write to in PHP.
#[derive(Debug, Default)]
pub struct TakenAssets {
    pub scripts: Vec<Script>,
    pub script_queue: Vec<String>,
    pub styles: Vec<TakenStyle>,
    pub style_queue: Vec<String>,
}

/// Empties the theme's queues into a TakenAssets.
pub fn take_assets<C: ThemeContext>(ctx: &mut C) -> TakenAssets {
    let state = assets(ctx);
    let styles = std::mem::take(&mut state.styles);
    TakenAssets {
        scripts: std::mem::take(&mut state.scripts),
        script_queue: std::mem::take(&mut state.script_queue),
        styles: styles
            .registered
            .into_iter()
            .map(|style| TakenStyle {
                handle: style.handle,
                src: style.src,
                deps: style.deps,
                ver: style.ver,
                media: style.media,
                after: style.after,
            })
            .collect(),
        style_queue: styles.queue,
    }
}

/// wp_register_style( $handle, $src, $deps, $ver, $media ). `ver` None is
/// `false` (the WordPress version).
pub fn wp_register_style<C: ThemeContext>(
    ctx: &mut C,
    handle: &str,
    src: Option<&[u8]>,
    deps: &[&str],
    ver: Option<&str>,
    media: &str,
) -> bool {
    let ver = ver.unwrap_or(ctx.version()).to_owned();
    let styles = &mut assets(ctx).styles;
    if styles.registered.iter().any(|s| s.handle == handle) {
        return false;
    }
    styles.register(Style {
        handle: handle.into(),
        src: src.map(<[u8]>::to_vec),
        file: None,
        ver,
        deps: deps.iter().map(|d| (*d).to_owned()).collect(),
        after: Vec::new(),
        inlined_src: None,
        media: Some(media.to_owned()),
    });
    true
}

/// wp_enqueue_style( $handle, $src, $deps, $ver, $media ).
pub fn wp_enqueue_style<C: ThemeContext>(
    ctx: &mut C,
    handle: &str,
    src: Option<&[u8]>,
    deps: &[&str],
    ver: Option<&str>,
    media: &str,
) -> Result<(), ThemeError> {
    if src.is_some() {
        wp_register_style(ctx, handle, src, deps, ver, media);
    }
    enqueue_style(ctx, handle)
}

fn enqueue_style<C: ThemeContext>(ctx: &mut C, handle: &str) -> Result<(), ThemeError> {
    let styles = &mut assets(ctx).styles;
    if styles.registered.iter().all(|s| s.handle != handle) {
        return unsupported(format!("enqueueing the unregistered style {handle}"));
    }
    styles.enqueue(handle);
    Ok(())
}

/// wp_add_inline_style( $handle, $data ).
pub fn wp_add_inline_style<C: ThemeContext>(ctx: &mut C, handle: &str, data: &str) -> bool {
    if data.is_empty() {
        return false;
    }
    match assets(ctx).styles.get(handle) {
        Some(style) => {
            style.after.push(data.to_owned());
            true
        }
        None => false,
    }
}

/// wp_style_add_data( $handle, $key, $value ) for the `rtl` key, which only
/// changes output for right-to-left locales.
pub fn wp_style_add_rtl<C: ThemeContext>(ctx: &mut C, _handle: &str) -> Result<(), ThemeError> {
    if is_rtl(ctx)? {
        return unsupported("RTL stylesheet replacement");
    }
    Ok(())
}

fn is_rtl<C: ThemeContext>(ctx: &mut C) -> Result<bool, ThemeError> {
    Ok(wprs_feeds::i18n::is_rtl(ctx)?)
}

/// wp_register_script( $handle, $src, $deps, $ver, $args ).
pub fn wp_register_script<C: ThemeContext>(ctx: &mut C, script: Script) -> bool {
    let state = assets(ctx);
    if state.scripts.iter().any(|s| s.handle == script.handle) {
        return false;
    }
    state.scripts.push(script);
    true
}

/// wp_enqueue_script( $handle ) for a registered script, or with a source to
/// register first.
pub fn wp_enqueue_script<C: ThemeContext>(
    ctx: &mut C,
    script: Option<Script>,
    handle: &str,
) -> Result<(), ThemeError> {
    if let Some(script) = script {
        wp_register_script(ctx, script);
    }
    if handle == "comment-reply" {
        // The core comment-reply script (footer, async): queued in order and
        // printed by the ported core tag.
        let state = assets(ctx);
        if !state.scripts.iter().any(|s| s.handle == handle) {
            state.scripts.push(Script {
                handle: handle.to_owned(),
                src: None,
                deps: Vec::new(),
                ver: None,
                in_footer: true,
                strategy: Some("async"),
            });
        }
        if !state.script_queue.iter().any(|h| h == handle) {
            state.script_queue.push(handle.to_owned());
        }
        return Ok(());
    }
    let state = assets(ctx);
    if state.scripts.iter().all(|s| s.handle != handle) {
        return unsupported(format!("enqueueing the unregistered script {handle}"));
    }
    if !state.script_queue.iter().any(|h| h == handle) {
        state.script_queue.push(handle.to_owned());
    }
    Ok(())
}

fn script_tag<C: ThemeContext>(ctx: &mut C, script: &Script) -> Result<Vec<u8>, ThemeError> {
    crate::comments::require_unhooked(
        ctx,
        &[
            "script_loader_src",
            "wp_script_attributes",
            "script_loader_tag",
        ],
    )?;
    if !script.deps.is_empty() {
        return unsupported("theme script dependencies");
    }
    let Some(src) = &script.src else {
        return Ok(Vec::new());
    };
    let mut src = src.clone();
    if let Some(ver) = &script.ver {
        src.extend(if src.contains(&b'?') {
            b"&ver="
        } else {
            b"?ver="
        });
        src.extend(wprs_scripts::rawurlencode(ver).as_bytes());
    }
    let src = wprs_feeds::content::esc_url(ctx, &src)?;
    let id = wprs_feeds::content::esc_attr(ctx, format!("{}-js", script.handle).as_bytes())?;
    let mut tag = b"<script".to_vec();
    if let Some(strategy) = script.strategy {
        tag.extend(format!(" {strategy} data-wp-strategy=\"{strategy}\"").as_bytes());
    }
    tag.extend(b" id=\"");
    tag.extend(id);
    tag.extend(b"\" src=\"");
    tag.extend(src);
    tag.extend(b"\"></script>\n");
    Ok(tag)
}

fn print_scripts<C: ThemeContext>(ctx: &mut C, footer: bool) -> Result<(), ThemeError> {
    let queue = assets(ctx).script_queue.clone();
    for handle in queue {
        let state = assets(ctx);
        if state.scripts_done.contains(&handle) {
            continue;
        }
        let script = state
            .scripts
            .iter()
            .find(|s| s.handle == handle)
            .cloned()
            .expect("queued scripts are registered");
        if script.in_footer != footer {
            continue;
        }
        let tag = if script.handle == "comment-reply" {
            let saved = std::mem::replace(
                &mut ctx.theme_state().enqueued_scripts,
                vec!["comment-reply".to_owned()],
            );
            let tag = crate::comments::footer_scripts(ctx);
            ctx.theme_state().enqueued_scripts = saved;
            tag?
        } else {
            script_tag(ctx, &script)?
        };
        echo(ctx, tag);
        assets(ctx).scripts_done.push(handle);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// wp_head.

/// wp_head().
pub fn wp_head<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    do_action(ctx, "wp_head", &[]);
    let extra = crate::page::filtered_head_meta(ctx)?;
    super::echo(ctx, extra);
    take_hook_error(ctx)
}

/// wp_footer().
pub fn wp_footer<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    do_action(ctx, "wp_footer", &[]);
    take_hook_error(ctx)
}

/// wp_body_open().
pub fn wp_body_open<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    do_action(ctx, "wp_body_open", &[]);
    take_hook_error(ctx)
}

pub fn render_title_tag<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if !super::supports::current_theme_supports(ctx, "title-tag", &[])? {
        return Ok(());
    }
    let main = main_query(ctx)?;
    let queried = queried(ctx, &main)?;
    let title = page::document_title(ctx, &main, &queried)?;
    echo(ctx, [b"<title>".as_slice(), &title, b"</title>\n"].concat());
    Ok(())
}

fn wp_enqueue_scripts<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    do_action(ctx, "wp_enqueue_scripts", &[]);
    take_hook_error(ctx)
}

fn resource_hints<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    crate::comments::require_unhooked(ctx, &["wp_resource_hints"])?;
    // wp_dependencies_unique_hosts(): only the site's own host is used by the
    // ported queues, and that host is never hinted.
    let site = page::option(ctx, "siteurl")?;
    let state = assets(ctx);
    let external = state
        .styles
        .registered
        .iter()
        .filter(|s| state.styles.queue.contains(&s.handle))
        .filter_map(|s| s.src.as_ref())
        .chain(
            state
                .scripts
                .iter()
                .filter(|s| state.script_queue.contains(&s.handle))
                .filter_map(|s| s.src.as_ref()),
        )
        .any(|src| src.starts_with(b"http") && !src.starts_with(&site));
    if external {
        return unsupported("resource hints for external hosts");
    }
    Ok(())
}

fn preload_resources<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    crate::comments::require_unhooked(ctx, &["wp_preload_resources"])
}

fn feed_links<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if !super::supports::current_theme_supports(ctx, "automatic-feed-links", &[])? {
        return Ok(());
    }
    let links = page::feed_links(ctx)?;
    echo(ctx, links);
    Ok(())
}

fn feed_links_extra<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let main = main_query(ctx)?;
    let queried = queried(ctx, &main)?;
    let links = page::feed_links_extra(ctx, &main, &queried)?;
    echo(ctx, links);
    Ok(())
}

fn rsd_link<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let link = page::rsd_link(ctx)?;
    echo(ctx, link);
    Ok(())
}

fn locale_stylesheet<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if is_rtl(ctx)? {
        return unsupported("locale stylesheets");
    }
    crate::comments::require_unhooked(ctx, &["locale_stylesheet_uri"])
}

fn robots<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let main = main_query(ctx)?;
    let robots = page::robots(ctx, &main)?;
    echo(ctx, robots);
    Ok(())
}

fn print_emoji_detection_script<C: ThemeContext + 'static>(ctx: &mut C) -> Result<(), ThemeError> {
    // Not yet at wp_print_footer_scripts: printed there.
    add(
        ctx,
        "wp_print_footer_scripts",
        "_print_emoji_detection_script",
        10,
        emoji_detection_script,
    );
    Ok(())
}

fn emoji_detection_script<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let script = page::emoji_detection_script(ctx)?;
    echo(ctx, script);
    Ok(())
}

fn wp_print_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    crate::comments::require_unhooked(ctx, &["print_styles_array"])?;
    do_action(ctx, "wp_print_styles", &[]);
    take_hook_error(ctx)?;
    let mut styles = std::mem::take(&mut assets(ctx).styles);
    let queue = styles.queue.clone();
    let printed = print_styles(ctx, &mut styles, &queue);
    assets(ctx).styles = styles;
    echo(ctx, printed?);
    Ok(())
}

fn wp_print_head_scripts<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    crate::comments::require_unhooked(ctx, &["wp_print_scripts", "print_head_scripts"])?;
    // The shared registry's head scripts (the media shortcodes') are not
    // ordered with the classic queue.
    if !crate::comments::head_scripts(ctx)?.is_empty() {
        return unsupported("block-rendered head scripts in classic themes");
    }
    print_scripts(ctx, false)
}

fn generator<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let tag = page::generator(ctx)?;
    echo(ctx, tag);
    Ok(())
}

/// rel_canonical() followed by wp_shortlink_wp_head(), which the ported
/// helper prints together; both run at priority 10 with nothing registered
/// between them.
fn rel_canonical<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let main = main_query(ctx)?;
    let queried = queried(ctx, &main)?;
    let removed_shortlink = !ctx
        .hooks()
        .has("wp_head", Some("wp_shortlink_wp_head"), None)
        .to_bool();
    if removed_shortlink {
        return unsupported("wp_head without wp_shortlink_wp_head");
    }
    let links = page::canonical_and_shortlink(ctx, &main, &queried)?;
    echo(ctx, links);
    Ok(())
}

fn shortlink_wp_head<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    // Printed by rel_canonical(), registered just before it.
    if !ctx
        .hooks()
        .has("wp_head", Some("rel_canonical"), None)
        .to_bool()
    {
        return unsupported("wp_head without rel_canonical");
    }
    Ok(())
}

fn rest_output_link<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let main = main_query(ctx)?;
    let queried = queried(ctx, &main)?;
    let link = page::rest_output_link(ctx, &main, &queried)?;
    echo(ctx, link);
    Ok(())
}

/// wp_default_styles() for the handles classic documents enqueue.
fn register_default_styles<C: ThemeContext>(ctx: &mut C) {
    let ver = ctx.version().to_owned();
    // WP_Styles prefixes relative sources with its base URL (siteurl).
    let site = match wprs_options::get(ctx, "siteurl", None) {
        Ok(Value::String(site)) => site,
        _ => Vec::new(),
    };
    for (handle, deps) in [
        ("dashicons", Vec::new()),
        ("admin-bar", vec!["dashicons".to_string()]),
    ] {
        assets(ctx).styles.register(Style {
            handle: handle.into(),
            src: Some(
                [
                    site.as_slice(),
                    format!("/wp-includes/css/{handle}.min.css").as_bytes(),
                ]
                .concat(),
            ),
            file: None,
            ver: ver.clone(),
            deps,
            after: Vec::new(),
            inlined_src: None,
            media: None,
        });
    }
    register_default_style(
        ctx,
        "wp-block-library",
        "/wp-includes/css/dist/block-library/common.min.css",
        crate::assets::BLOCK_LIBRARY_COMMON,
    );
    register_default_style(
        ctx,
        "classic-theme-styles",
        "/wp-includes/css/classic-themes.min.css",
        include_str!("../../../../assets/wp-includes/css/classic-themes.min.css"),
    );
}

/// wp_get_custom_css_post( $stylesheet ): the `custom_css` post, or `None`.
/// `current` is `get_stylesheet() === $stylesheet`.
pub fn wp_get_custom_css_post<C: ThemeContext>(
    ctx: &mut C,
    stylesheet: &str,
    current: bool,
) -> Result<Option<wprs_query::Row>, ThemeError> {
    let mut post = None;
    let post_id = if current {
        let id = super::mods::get_theme_mod(ctx, "custom_css_post_id", Value::Bool(false))?;
        if id.to_int() > 0 {
            post = crate::comments::get_post(ctx, id.to_int())?;
        }
        Some(id)
    } else {
        None
    };
    // `-1` indicates no post exists; no query necessary.
    if post.is_none() && post_id != Some(Value::Int(-1)) {
        // The WP_Query (any registered status, name = sanitize_title(),
        // newest first), cached in the custom_css_post_id theme mod.
        if !stylesheet
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return unsupported("custom CSS lookups for stylesheets sanitize_title() changes");
        }
        let p = ctx.table_prefix();
        let rows = ctx.query_rows(&format!(
            "SELECT ID FROM {p}posts WHERE post_type = 'custom_css' AND post_name = '{stylesheet}' ORDER BY post_date DESC LIMIT 1"
        ))?;
        let found = rows.first().map(wprs_query::wp_query::post_id);
        if current {
            super::mods::set_theme_mod(ctx, "custom_css_post_id", Value::Int(found.unwrap_or(-1)))?;
        }
        if let Some(id) = found {
            post = crate::comments::get_post(ctx, id)?;
        }
    }
    Ok(post)
}

/// wp_get_custom_css( $stylesheet ): the CSS through `wp_get_custom_css`.
pub fn wp_get_custom_css<C: ThemeContext>(
    ctx: &mut C,
    stylesheet: &str,
    current: bool,
) -> Result<Vec<u8>, ThemeError> {
    let post = wp_get_custom_css_post(ctx, stylesheet, current)?;
    let css = post
        .map(|post| wprs_feeds::content::field(&post, "post_content"))
        .unwrap_or_default();
    let css = apply_filters(
        ctx,
        "wp_get_custom_css",
        Value::String(css),
        &[Value::String(stylesheet.as_bytes().to_vec())],
    );
    take_hook_error(ctx)?;
    let Value::String(css) = css else {
        return unsupported("non-string wp_get_custom_css results");
    };
    Ok(css)
}

/// wp_custom_css_cb(): the markup it prints for the active stylesheet, or
/// `None` when it prints nothing.
pub fn wp_custom_css_cb_markup<C: ThemeContext>(
    ctx: &mut C,
    stylesheet: &str,
) -> Result<Option<Vec<u8>>, ThemeError> {
    let styles = wp_get_custom_css(ctx, stylesheet, true)?;
    let empty = styles.is_empty() || styles == b"0";
    if empty && !crate::customize_preview::is_active(ctx) {
        return Ok(None);
    }
    let mut processor = wprs_html::tag_processor::TagProcessor::new(b"<style></style>".to_vec());
    processor.next_tag(None);
    processor.set_attribute(
        b"id",
        wprs_html::tag_processor::AttributeValue::Text(b"wp-custom-css".to_vec()),
    );
    processor.set_modifiable_text(&[b"\n".as_slice(), &styles, b"\n"].concat());
    let mut html = processor.get_updated_html();
    html.push(b'\n');
    Ok(Some(html))
}

/// wp_custom_css_cb(): the Additional CSS of the active stylesheet.
fn custom_css_cb<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let Some((stylesheet, _)) = super::loaded(ctx) else {
        return Ok(());
    };
    if let Some(markup) = wp_custom_css_cb_markup(ctx, stylesheet)? {
        echo(ctx, markup);
    }
    Ok(())
}

fn site_icon<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let tags = page::site_icon_tags(ctx)?;
    echo(ctx, tags);
    Ok(())
}

fn post_preview_js<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let main = main_query(ctx)?;
    if main.flags.is_preview
        && let Some(post) = ctx.feed_state().post.clone()
    {
        let tag = crate::page::post_preview_js_tag(ctx, &post)?;
        echo(ctx, tag);
    }
    Ok(())
}

/// _custom_header_background_just_in_time(): completes the custom header
/// and background registrations and hooks their wp_head callbacks.
pub fn custom_header_background_just_in_time<C: ThemeContext + 'static>(
    ctx: &mut C,
) -> Result<(), ThemeError> {
    if super::supports::current_theme_supports(ctx, "custom-header", &[])? {
        let mut jit = wprs_php::PhpArray::new();
        jit.insert(
            wprs_php::Key::from_bytes(b"__jit".to_vec()),
            Value::Bool(true),
        );
        super::supports::add_theme_support(ctx, "custom-header", vec![Value::Array(jit)])?;
        let callback = super::supports::get_theme_support(
            ctx,
            "custom-header",
            &[Value::String(b"wp-head-callback".to_vec())],
        );
        // add_action( 'wp_head', $args[0]['wp-head-callback'] ) for a theme's own callback.
        if callback.to_bool() {
            return unsupported("custom-header wp-head-callback");
        }
    }
    if super::supports::current_theme_supports(ctx, "custom-background", &[])? {
        let mut jit = wprs_php::PhpArray::new();
        jit.insert(
            wprs_php::Key::from_bytes(b"__jit".to_vec()),
            Value::Bool(true),
        );
        super::supports::add_theme_support(ctx, "custom-background", vec![Value::Array(jit)])?;
        let callback = super::supports::get_theme_support(
            ctx,
            "custom-background",
            &[Value::String(b"wp-head-callback".to_vec())],
        );
        match callback {
            Value::String(name) if name == b"_custom_background_cb" => {
                add(
                    ctx,
                    "wp_head",
                    "_custom_background_cb",
                    10,
                    custom_background_cb,
                );
            }
            _ => return unsupported("custom-background wp-head-callback other than the default"),
        }
    }
    Ok(())
}

/// _custom_background_cb(): the custom background color style.
fn custom_background_cb<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let setting = |name: &str| Value::String(name.as_bytes().to_vec());
    let default_image =
        super::supports::get_theme_support(ctx, "custom-background", &[setting("default-image")]);
    let image = super::mods::get_theme_mod(ctx, "background_image", default_image)?;
    if image.to_bool() {
        return unsupported("custom background images");
    }
    let default_color =
        super::supports::get_theme_support(ctx, "custom-background", &[setting("default-color")]);
    let color = super::mods::get_theme_mod(ctx, "background_color", default_color.clone())?;
    // `get_theme_support( ... ) === $color` sets $color to false.
    if color == default_color || !color.to_bool() {
        return Ok(());
    }
    let Value::String(color) = color else {
        return unsupported("non-string background colors");
    };
    // maybe_hash_hex_color(): sanitize_hex_color_no_hash() then '#'.
    let unhashed: &[u8] = color.strip_prefix(b"#").unwrap_or(&color);
    let valid = matches!(unhashed.len(), 3 | 6) && unhashed.iter().all(u8::is_ascii_hexdigit);
    if !valid {
        return unsupported("background colors that are not hex colors");
    }
    let style = [b"background-color: #".as_slice(), unhashed, b";"].concat();
    echo(
        ctx,
        [
            b"<style id=\"custom-background-css\">\nbody.custom-background { ".as_slice(),
            &style,
            b" }\n</style>\n",
        ]
        .concat(),
    );
    Ok(())
}

fn custom_logo_header_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let header_text = super::supports::get_theme_support(
        ctx,
        "custom-logo",
        &[Value::String(b"header-text".to_vec())],
    );
    if header_text.to_bool()
        && !super::supports::current_theme_supports(
            ctx,
            "custom-header",
            &[Value::String(b"header-text".to_vec())],
        )?
        && !super::mods::get_theme_mod(ctx, "header_text", Value::Bool(true))?.to_bool()
    {
        return unsupported("custom logo header text styles");
    }
    Ok(())
}

fn oembed_add_discovery_links<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    // The priority-10 duplicate removes itself the first time either runs.
    ctx.hooks()
        .remove("wp_head", "wp_oembed_add_discovery_links", 10);
    let main = main_query(ctx)?;
    let queried = queried(ctx, &main)?;
    let links = page::oembed_discovery_links(ctx, &main, &queried)?;
    echo(ctx, links);
    Ok(())
}

fn print_font_faces<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let merged = crate::global_styles::merged(ctx)?;
    let faces = page::font_faces(ctx, &merged)?;
    echo(ctx, faces);
    Ok(())
}

fn enqueue_img_auto_sizes_contain_css_fix<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let Value::Int(priority) =
        ctx.hooks()
            .has("wp_head", Some("wp_print_auto_sizes_contain_css_fix"), None)
    else {
        return Ok(());
    };
    ctx.hooks()
        .remove("wp_head", "wp_print_auto_sizes_contain_css_fix", priority);
    let add = apply_filters(ctx, "wp_img_tag_add_auto_sizes", Value::Bool(true), &[]);
    take_hook_error(ctx)?;
    if !add.to_bool() {
        return Ok(());
    }
    let handle = "wp-img-auto-sizes-contain";
    wp_register_style(ctx, handle, None, &[], None, "all");
    wp_add_inline_style(
        ctx,
        handle,
        "img:is([sizes=auto i],[sizes^=\"auto,\" i]){contain-intrinsic-size:3000px 1500px}",
    );
    assets(ctx).styles.queue.insert(0, handle.into());
    Ok(())
}

fn print_auto_sizes_contain_css_fix<C: ThemeContext>(_: &mut C) -> Result<(), ThemeError> {
    unsupported("wp_print_auto_sizes_contain_css_fix")
}

fn maybe_inline_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    sync_block_styles(ctx)?;
    let limit = apply_filters(ctx, "styles_inline_size_limit", Value::Int(40000), &[]);
    take_hook_error(ctx)?;
    let limit = usize::try_from(limit.to_int()).unwrap_or(0);
    assets(ctx).styles.maybe_inline(limit);
    Ok(())
}

/// _wp_admin_bar_init() at template_redirect priority 0, when the toolbar
/// shows: WP_Admin_Bar::initialize() enqueues the admin-bar script and
/// style and hooks wp_admin_bar_header and _admin_bar_bump_cb on wp_head
/// (both removed again by the wp_enqueue_scripts callbacks below).
pub fn admin_bar_init<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if !ctx.theme_state().admin_bar {
        return Ok(());
    }
    if super::supports::current_theme_supports(ctx, "admin-bar", &[])? {
        return unsupported("admin-bar theme support callbacks");
    }
    enqueue_style(ctx, "admin-bar")
}

/// wp_enqueue_admin_bar_bump_styles().
fn admin_bar_bump_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if ctx.theme_state().admin_bar {
        wp_add_inline_style(
            ctx,
            "admin-bar",
            "\n\t\t@media screen { html { margin-top: 32px !important; } }\n\t\t@media screen and ( max-width: 782px ) { html { margin-top: 46px !important; } }\n\t",
        );
    }
    Ok(())
}

/// wp_enqueue_admin_bar_header_styles().
fn admin_bar_header_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if ctx.theme_state().admin_bar {
        wp_add_inline_style(
            ctx,
            "admin-bar",
            "@media print { #wpadminbar { display:none; } }",
        );
    }
    Ok(())
}

/// wp_admin_bar_render(), once per request.
fn admin_bar_render<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if !ctx.theme_state().admin_bar || assets(ctx).admin_bar_rendered {
        return Ok(());
    }
    // WP_Admin_Bar::_render() adds a skip link when wp_body_open did not run.
    assets(ctx).admin_bar_rendered = true;
    let main = main_query(ctx)?;
    let html = crate::admin_bar::render(ctx, &main)?;
    echo(ctx, html);
    Ok(())
}

// ---------------------------------------------------------------------------
// wp_enqueue_scripts and enqueue_block_assets.

fn enqueue_emoji_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    // wp_enqueue_emoji_styles(): print_emoji_styles is never hooked here, so
    // the remove_action() back-compat path has nothing to remove.
    let has_detection = ctx
        .hooks()
        .has("wp_head", Some("print_emoji_detection_script"), None)
        .to_bool();
    if !has_detection {
        return Ok(());
    }
    let handle = "wp-emoji-styles";
    wp_register_style(ctx, handle, None, &[], None, "all");
    wp_add_inline_style(
        ctx,
        handle,
        "\n\timg.wp-smiley, img.emoji {\n\t\tdisplay: inline !important;\n\t\tborder: none !important;\n\t\tbox-shadow: none !important;\n\t\theight: 1em !important;\n\t\twidth: 1em !important;\n\t\tmargin: 0 0.07em !important;\n\t\tvertical-align: -0.1em !important;\n\t\tbackground: none !important;\n\t\tpadding: 0 !important;\n\t}",
    );
    enqueue_style(ctx, handle)
}

fn common_block_scripts_and_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if !separate_core_block_assets(ctx)? {
        return unsupported("the combined block-library stylesheet");
    }
    enqueue_style(ctx, "wp-block-library")?;
    do_action(ctx, "enqueue_block_assets", &[]);
    take_hook_error(ctx)
}

fn register_default_style<C: ThemeContext>(
    ctx: &mut C,
    handle: &str,
    src: &str,
    file: &'static str,
) {
    let ver = ctx.version().to_owned();
    assets(ctx).styles.register(Style {
        handle: handle.into(),
        src: Some(src.as_bytes().to_vec()),
        file: Some(file),
        ver,
        deps: Vec::new(),
        after: Vec::new(),
        inlined_src: None,
        media: None,
    });
}

fn enqueue_classic_theme_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    enqueue_style(ctx, "classic-theme-styles")
}

fn enqueue_registered_block_scripts_and_styles<C: ThemeContext>(
    ctx: &mut C,
) -> Result<(), ThemeError> {
    if !assets_on_demand(ctx)? {
        return unsupported("block assets loaded for every registered block");
    }
    if hoisting(ctx) {
        let handle = "wp-block-styles-placeholder";
        wp_register_style(ctx, handle, None, &[], None, "all");
        wp_add_inline_style(ctx, handle, BLOCK_STYLES_PLACEHOLDER);
        enqueue_style(ctx, handle)?;
    }
    Ok(())
}

fn enqueue_global_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let on_demand = assets_on_demand(ctx)?;
    if doing(ctx, "wp_footer") && !on_demand {
        return Ok(());
    }
    if doing(ctx, "wp_enqueue_scripts") && on_demand {
        if hoisting(ctx) {
            let handle = "wp-global-styles-placeholder";
            wp_register_style(ctx, handle, None, &[], None, "all");
            wp_add_inline_style(ctx, handle, GLOBAL_STYLES_PLACEHOLDER);
            enqueue_style(ctx, handle)?;
        }
        return Ok(());
    }
    for hook in [
        "wp_theme_json_get_style_nodes",
        "wp_theme_json_data_default",
        "wp_theme_json_data_blocks",
        "wp_theme_json_data_theme",
        "wp_theme_json_data_user",
    ] {
        crate::comments::require_unhooked(ctx, &[hook])?;
    }
    let resolved = crate::global_styles::merged_resolved(ctx)?;
    let stylesheet = resolved.classic_global()?;
    if stylesheet.is_empty() {
        return Ok(());
    }
    wp_register_style(ctx, "global-styles", None, &[], None, "all");
    wp_add_inline_style(ctx, "global-styles", stylesheet);
    enqueue_style(ctx, "global-styles")?;
    // wp_add_global_styles_for_blocks().
    page::styles_for_blocks_cache(ctx, &resolved)?;
    sync_block_styles(ctx)?;
    for entry in resolved.block_node_styles()? {
        if on_demand
            && let Some(handle) = &entry.core_handle
            && !assets(ctx).styles.queue.contains(handle)
        {
            continue;
        }
        wp_add_inline_style(ctx, "global-styles", &entry.css);
    }
    Ok(())
}

fn enqueue_stored_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if doing(ctx, "wp_enqueue_scripts") {
        return Ok(());
    }
    let supports = ctx.theme_state().layout_styles.css();
    if !supports.is_empty() {
        let handle = "core-block-supports";
        wp_register_style(ctx, handle, None, &[], None, "all");
        wp_add_inline_style(ctx, handle, &supports);
        enqueue_style(ctx, handle)?;
    }
    Ok(())
}

/// wp_render_block_style_variation_support_styles() registers the
/// block-style-variation-styles handle while blocks render, after
/// wp_enqueue_block_style_variation_styles() (wp_enqueue_scripts, priority 1)
/// queued it: WP_Styles keeps the queued handle and prints it with the late
/// styles once registered. It sits first in the queue, ahead of every handle
/// enqueued at a later priority.
fn enqueue_block_style_variation_styles<C: ThemeContext>(ctx: &mut C) {
    let variations = ctx.theme_state().variation_styles.clone();
    const HANDLE: &str = "block-style-variation-styles";
    if variations.is_empty()
        || assets(ctx)
            .styles
            .registered
            .iter()
            .any(|s| s.handle == HANDLE)
    {
        return;
    }
    let mut style = Styles::inline_only(HANDLE);
    style.deps = vec!["wp-block-library".into(), "global-styles".into()];
    style.after = variations;
    let styles = &mut assets(ctx).styles;
    styles.register(style);
    if !styles.queue.iter().any(|h| h == HANDLE) {
        styles.queue.insert(0, HANDLE.into());
    }
}

/// wp_render_custom_css_support_styles() registers `wp-block-custom-css`
/// while blocks render; wp_enqueue_block_custom_css() queued it at
/// wp_enqueue_scripts priority 1, right after the variation styles handle.
fn enqueue_block_custom_css<C: ThemeContext>(ctx: &mut C) {
    let custom_css = crate::custom_css::styles(ctx);
    let handle = crate::custom_css::HANDLE;
    let styles = &mut assets(ctx).styles;
    if custom_css.is_empty() {
        return;
    }
    if let Some(style) = styles.get(handle) {
        style.after = custom_css;
        return;
    }
    let mut style = Styles::inline_only(handle);
    style.deps = vec!["wp-block-library".into(), "global-styles".into()];
    style.after = custom_css;
    styles.register(style);
    if !styles.queue.iter().any(|h| h == handle) {
        let at = styles
            .queue
            .iter()
            .position(|h| h == "block-style-variation-styles")
            .map_or(0, |i| i + 1);
        styles.queue.insert(at, handle.into());
    }
}

/// The block style handles block rendering enqueued (WP_Block::render's
/// wp_enqueue_style() calls), added to the classic queue.
fn sync_block_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    enqueue_block_style_variation_styles(ctx);
    enqueue_block_custom_css(ctx);
    let site = page::site_url(ctx, "")?;
    for handle in ctx.render_state().enqueued_styles.clone() {
        if assets(ctx).styles.queue.contains(&handle) {
            continue;
        }
        let rtl = wprs_feeds::i18n::is_rtl(ctx)?;
        let Some(style) = crate::styles::block_style_for(&handle, &site, rtl) else {
            return unsupported(format!("style handle {handle}"));
        };
        let styles = &mut assets(ctx).styles;
        styles.register(style);
        styles.enqueue(&handle);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// wp_footer.

fn speculation_rules<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let rules = page::speculation_rules(ctx)?;
    echo(ctx, rules);
    Ok(())
}

fn wp_print_footer_scripts<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if crate::playlist_shortcode::templates_loaded(ctx) {
        return unsupported("playlist templates in classic themes");
    }
    do_action(ctx, "wp_print_footer_scripts", &[]);
    take_hook_error(ctx)
}

/// _wp_footer_scripts(): print_late_styles() and print_footer_scripts().
fn wp_footer_scripts<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    let styles = &assets(ctx).styles;
    if styles.queue.iter().any(|h| !styles.done.contains(h)) {
        return unsupported("late styles without hoisting");
    }
    print_footer_scripts(ctx)
}

fn assets_done<C: ThemeContext>(ctx: &mut C, handle: &str) -> bool {
    assets(ctx).styles.done.iter().any(|h| h == handle)
}

/// print_footer_scripts().
fn print_footer_scripts<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    crate::comments::require_unhooked(ctx, &["print_footer_scripts"])?;
    // The admin-bar script was enqueued first, at template_redirect.
    let toolbar = crate::admin_bar::scripts(ctx)?;
    echo(ctx, toolbar);
    print_scripts(ctx, true)?;
    // A script the theme enqueued is already printed above; the comment form
    // block's own enqueue of it is then a no-op (WP_Dependencies::enqueue).
    if assets(ctx)
        .scripts_done
        .iter()
        .any(|h| h == "comment-reply")
    {
        ctx.theme_state()
            .enqueued_scripts
            .retain(|h| h != "comment-reply");
    }
    let core = crate::comments::footer_scripts(ctx)?;
    echo(ctx, core);
    Ok(())
}

/// wp_hoist_late_printed_styles(), at wp_template_enhancement_output_buffer_started.
fn hoist_late_printed_styles<C: ThemeContext + 'static>(ctx: &mut C) -> Result<(), ThemeError> {
    let main = main_query(ctx)?;
    if main.flags.is_embed {
        return Ok(());
    }
    // uniqid() is time-based; the placeholder never reaches the response.
    let placeholder = "/*wp_block_styles_on_demand_placeholder:wprs*/".to_owned();
    if let Some(library) = assets(ctx).styles.get("wp-block-library") {
        library.after.insert(0, placeholder.clone());
    }
    assets(ctx).hoist = Some(Hoist {
        placeholder,
        ..Hoist::default()
    });
    let footer_priority =
        ctx.hooks()
            .has("wp_print_footer_scripts", Some("_wp_footer_scripts"), None);
    let printing = ctx
        .hooks()
        .has("wp_footer", Some("wp_print_footer_scripts"), None)
        .to_bool();
    match footer_priority {
        Value::Int(priority) if printing => {
            ctx.hooks()
                .remove("wp_print_footer_scripts", "_wp_footer_scripts", priority);
            add(
                ctx,
                "wp_print_footer_scripts",
                "wp_hoist_late_printed_styles:capture",
                priority,
                capture_then_print_footer_scripts,
            );
        }
        _ => add(
            ctx,
            "wp_footer",
            "wp_hoist_late_printed_styles:capture",
            20,
            capture_late_styles,
        ),
    }
    Ok(())
}

fn capture_then_print_footer_scripts<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    capture_late_styles(ctx)?;
    print_footer_scripts(ctx)
}

fn print_into<C: ThemeContext>(ctx: &mut C, handles: &[String]) -> Result<Vec<u8>, ThemeError> {
    let mut styles = std::mem::take(&mut assets(ctx).styles);
    let printed = print_styles(ctx, &mut styles, handles);
    assets(ctx).styles = styles;
    printed
}

/// The capture closure of wp_hoist_late_printed_styles().
fn capture_late_styles<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    sync_block_styles(ctx)?;
    let queue = assets(ctx).styles.queue.clone();
    // array_intersect( every core block type's style_handles, queue ): block
    // registration order, each block's own handles in their declared order
    // (core/post-comments-form lists wp-block-buttons before wp-block-button),
    // duplicates kept. Handles dropped from a block type at run time (the
    // non-interactive core/query) are absent.
    let removed = ctx.render_state().removed_styles.clone();
    let mut core_handles = Vec::new();
    for block in wprs_blocks::registry::registration_order() {
        if !block.name.starts_with("core/") {
            continue;
        }
        for handle in &block.style_handles {
            let dropped = removed.iter().any(|(n, h)| *n == block.name && h == handle);
            if !dropped && queue.contains(handle) {
                core_handles.push(handle.clone());
            }
        }
    }
    let core_blocks = if core_handles.is_empty() {
        Vec::new()
    } else {
        print_into(ctx, &core_handles)?
    };
    let global = if queue.iter().any(|h| h == "global-styles") {
        print_into(ctx, &["global-styles".to_owned()])?
    } else {
        Vec::new()
    };
    // WP_Styles::do_footer_items(): every remaining queued handle.
    let remaining: Vec<String> = queue
        .iter()
        .filter(|h| !assets_done(ctx, h))
        .cloned()
        .collect();
    let late = print_into(ctx, &remaining)?;
    let hoist = assets(ctx).hoist.as_mut().expect("hoisting started");
    hoist.core_blocks = core_blocks;
    hoist.global = global;
    hoist.late = late;
    Ok(())
}

/// wp_start_template_enhancement_output_buffer() before the template is
/// included.
fn start_output_buffer<C: ThemeContext>(ctx: &mut C) -> Result<(), ThemeError> {
    if start_enhancement_buffer(ctx)? {
        // ob_start() happens before the started action in PHP; the level is
        // recorded so the response flush can finalize it.
    }
    Ok(())
}

fn start_enhancement_buffer<C: ThemeContext>(ctx: &mut C) -> Result<bool, ThemeError> {
    let has_filter = ctx
        .hooks()
        .has("wp_template_enhancement_output_buffer", None, None)
        .to_bool()
        || ctx
            .hooks()
            .has(
                "wp_finalized_template_enhancement_output_buffer",
                None,
                None,
            )
            .to_bool();
    let started = apply_filters(
        ctx,
        "wp_should_output_buffer_template_for_enhancement",
        Value::Bool(has_filter),
        &[],
    );
    take_hook_error(ctx)?;
    if !started.to_bool() {
        return Ok(false);
    }
    for hook in [
        "wp_template_enhancement_output_buffer",
        "wp_finalized_template_enhancement_output_buffer",
    ] {
        crate::comments::require_unhooked(ctx, &[hook])?;
    }
    super::ob_start(ctx);
    let level = ctx.theme_state().classic.output.len() - 1;
    assets(ctx).enhancement_level = Some(level);
    do_action(ctx, "wp_template_enhancement_output_buffer_started", &[]);
    take_hook_error(ctx)?;
    Ok(true)
}

/// wp_finalize_template_enhancement_output_buffer() for an HTML response:
/// the wp_template_enhancement_output_buffer filter callback of
/// wp_hoist_late_printed_styles().
/// The shutdown flush of the open output buffers: the template enhancement
/// buffer's contents pass through
/// wp_finalize_template_enhancement_output_buffer().
pub(crate) fn flush_output<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let mut output = std::mem::take(&mut ctx.theme_state().classic.output);
    let Some(level) = assets(ctx).enhancement_level.take() else {
        return Ok(output.concat());
    };
    let buffer = output.split_off(level).concat();
    let finalized = finalize_output_buffer(ctx, buffer)?;
    let mut body = output.concat();
    body.extend(finalized);
    Ok(body)
}

fn finalize_output_buffer<C: ThemeContext>(
    ctx: &mut C,
    buffer: Vec<u8>,
) -> Result<Vec<u8>, ThemeError> {
    let Some(hoist) = assets(ctx).hoist.take() else {
        return Ok(buffer);
    };
    let inlined_src = assets(ctx)
        .styles
        .registered
        .iter()
        .find(|s| s.handle == "wp-block-library")
        .and_then(|s| s.inlined_src.clone());
    hoist_styles(ctx, buffer, hoist, inlined_src)
}

fn hoist_styles<C: ThemeContext>(
    ctx: &mut C,
    buffer: Vec<u8>,
    mut hoist: Hoist,
    inlined_src: Option<Vec<u8>>,
) -> Result<Vec<u8>, ThemeError> {
    use wprs_html::tag_processor::{AttributeValue, Query, TagProcessor};
    let mut processor = TagProcessor::new(buffer.clone());
    let query = Query {
        match_offset: 1,
        visit_closers: true,
        ..Query::default()
    };
    let mut global_at = None;
    let mut blocks_at = None;
    let mut library = None;
    let mut head_end = None;
    while processor.next_tag(Some(&query)) {
        let tag = processor.get_tag();
        let id = processor.get_attribute(b"id").and_then(|a| match a {
            wprs_html::tag_processor::Attribute::Value(text) => Some(text),
            _ => None,
        });
        let span = processor.current_token_span();
        if tag.as_deref() == Some(b"STYLE")
            && id.as_deref() == Some(b"wp-global-styles-placeholder-inline-css")
        {
            global_at = span;
        } else if tag.as_deref() == Some(b"STYLE")
            && id.as_deref() == Some(b"wp-block-styles-placeholder-inline-css")
        {
            blocks_at = span;
        } else if tag.as_deref() == Some(b"STYLE")
            && id.as_deref() == Some(b"wp-block-library-inline-css")
        {
            library = span.map(|span| (span, processor.get_modifiable_text()));
        } else if tag.as_deref() == Some(b"HEAD") && processor.is_tag_closer() {
            head_end = span;
            break;
        }
    }
    // (start, length, replacement), applied from the end.
    let mut updates: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    if let Some((start, length)) = global_at {
        updates.push((start, length, std::mem::take(&mut hoist.global)));
    }
    if let Some(((start, length), css_text)) = library {
        let placeholder = hoist.placeholder.as_bytes();
        let mut css = css_text.clone();
        let mut extra = Vec::new();
        if let Some(at) = css_text
            .windows(placeholder.len())
            .position(|w| w == placeholder)
        {
            css = css_text[..at].to_vec();
            if !css.trim_ascii().is_empty()
                && let Some(src) = &inlined_src
            {
                let src =
                    wprs_formatting::url::esc_url_raw(ctx, Value::String(src.clone()), Value::Null)
                        .map_err(|e| ThemeError::Unsupported(format!("{e:?}")))?;
                let Value::String(src) = src else {
                    return unsupported("non-string inlined_src");
                };
                css.extend(b"\n/*# sourceURL=");
                css.extend(src);
                css.extend(b" */\n");
            }
            extra = css_text[at + placeholder.len()..].to_vec();
        }
        let tag = if css.trim_ascii().is_empty() {
            Vec::new()
        } else {
            let mut style = TagProcessor::new(buffer[start..start + length].to_vec());
            style.next_tag(None);
            style.set_modifiable_text(&css);
            style.get_updated_html()
        };
        let mut inserted = std::mem::take(&mut hoist.core_blocks);
        let only_source_url =
            wprs_php::pcre::preg_match(b":^\\s*(/\\*# sourceURL=\\S+? \\*/\\s*)?$:s", &extra)
                .map_err(|e| ThemeError::Unsupported(format!("{e:?}")))?
                .is_some();
        if !only_source_url {
            let mut style = TagProcessor::new(b"<style></style>".to_vec());
            style.next_tag(None);
            style.set_attribute(
                b"id",
                AttributeValue::Text(b"wp-block-library-inline-css-extra".to_vec()),
            );
            style.set_modifiable_text(&extra);
            inserted.extend(style.get_updated_html());
            inserted.push(b'\n');
        }
        let mut replacement = tag;
        if !inserted.is_empty() {
            replacement.push(b'\n');
            replacement.extend(inserted);
        }
        updates.push((start, length, replacement));
    }
    if let Some((start, length)) = blocks_at {
        let replacement = if hoist.other_blocks.is_empty() {
            Vec::new()
        } else {
            [b"\n".as_slice(), &std::mem::take(&mut hoist.other_blocks)].concat()
        };
        updates.push((start, length, replacement));
    }
    let remaining = [
        hoist.core_blocks.as_slice(),
        &hoist.other_blocks,
        &hoist.global,
        &hoist.late,
    ]
    .concat();
    if !remaining.is_empty()
        && let Some((start, _)) = head_end
    {
        updates.push((start, 0, [remaining.as_slice(), b"\n"].concat()));
    }
    updates.sort_by_key(|(start, _, _)| std::cmp::Reverse(*start));
    let mut out = buffer;
    for (start, length, replacement) in updates {
        out.splice(start..start + length, replacement);
    }
    Ok(out)
}

/// wp_get_inline_script_tag( $data ) with no attributes.
pub fn wp_get_inline_script_tag<C: ThemeContext>(
    ctx: &mut C,
    data: &str,
) -> Result<Vec<u8>, ThemeError> {
    wprs_scripts::wp_get_inline_script_tag(ctx, data, Vec::new())
        .map_err(|e| ThemeError::Unsupported(e.to_string()))
}
