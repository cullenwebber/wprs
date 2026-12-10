//! wp-admin/options-general.php (Settings > General): the form for an
//! administrator. The save is options.php (see `options.rs`).
use super::page::{Admin, esc_attr, esc_html, esc_url, lossy, option, option_bytes};
use super::settings::{checked_helper, form_option, require_no_settings_sections, settings_fields};
use super::{Result, require_unhooked};
use crate::Ctx;
use chrono::{DateTime, Offset, TimeZone};
use chrono_tz::{OffsetComponents, OffsetName, Tz};
use std::sync::OnceLock;
use wprs_php::Value;

/// PHP's timezone_identifiers_list() (ALL), the ALL_WITH_BC list and
/// wp_timezone_choice()'s sorted order of the continent zones, generated
/// from the pinned reference's PHP (see the header line of the file).
const TIMEZONES: &str = include_str!("timezones.txt");

struct Zones {
    all: Vec<&'static str>,
    with_bc: Vec<&'static str>,
    choice: Vec<&'static str>,
}

fn zones() -> &'static Zones {
    static ZONES: OnceLock<Zones> = OnceLock::new();
    ZONES.get_or_init(|| {
        let mut zones = Zones {
            all: Vec::new(),
            with_bc: Vec::new(),
            choice: Vec::new(),
        };
        let mut section = None;
        for line in TIMEZONES.lines() {
            match line {
                "" => {}
                l if l.starts_with('#') => {}
                "[all]" | "[bc]" | "[choice]" => section = Some(line),
                l => match section {
                    Some("[all]") => zones.all.push(l),
                    Some("[bc]") => zones.with_bc.push(l),
                    Some("[choice]") => zones.choice.push(l),
                    _ => {}
                },
            }
        }
        zones
    })
}

/// A name in timezone_identifiers_list( DateTimeZone::ALL_WITH_BC ) that
/// the compiled tz database also knows (the option sanitizer's test).
pub(crate) fn valid_timezone(name: &str) -> bool {
    zones().with_bc.contains(&name)
        && name.parse::<Tz>().is_ok()
        && !DIFFERENT_RULES.contains(&name)
}

/// Zones whose rules in PHP's bundled timezone database differ from the
/// compiled one (found by comparing every ALL_WITH_BC identifier's current
/// state and next transition with PHP 8.3, tzdata 2026.1). They are refused.
const DIFFERENT_RULES: [&str; 7] = [
    "CET",
    "EET",
    "MET",
    "WET",
    "Europe/Chisinau",
    "Europe/Tiraspol",
    "Factory",
];

/// wp_timezone_choice( $selected_zone ) for the default locale.
fn timezone_choice(ctx: &mut Ctx, selected_zone: &str) -> Result<String> {
    let zones = zones();
    let mut structure: Vec<String> = Vec::new();
    if selected_zone.is_empty() {
        structure.push("<option selected=\"selected\" value=\"\">Select a city</option>".into());
    }
    // A deprecated but valid timezone string is shown at the top as it is.
    if !zones.all.contains(&selected_zone) && zones.with_bc.contains(&selected_zone) {
        structure.push(format!(
            "<option selected=\"selected\" value=\"{}\" dir=\"auto\">{}</option>",
            esc_attr(ctx, selected_zone.as_bytes())?,
            esc_html(ctx, selected_zone.as_bytes())?
        ));
    }
    let parts = |zone: &str| -> Vec<String> { zone.split('/').map(str::to_string).collect() };
    for (key, zone) in zones.choice.iter().enumerate() {
        let part = parts(zone);
        let continent = &part[0];
        let different = |other: Option<&&str>| match other {
            None => true,
            Some(other) => parts(other)[0] != *continent,
        };
        let city = part.get(1).filter(|c| !c.is_empty());
        let display = match city {
            None => continent.replace('_', " "),
            Some(city) => {
                if different(key.checked_sub(1).and_then(|k| zones.choice.get(k))) {
                    structure.push(format!(
                        "<optgroup label=\"{}\" dir=\"auto\">",
                        esc_attr(ctx, continent.replace('_', " ").as_bytes())?
                    ));
                }
                let mut display = city.replace('_', " ");
                if let Some(subcity) = part.get(2).filter(|c| !c.is_empty()) {
                    display.push_str(" - ");
                    display.push_str(&subcity.replace('_', " "));
                }
                display
            }
        };
        let selected = if *zone == selected_zone {
            "selected=\"selected\" "
        } else {
            ""
        };
        structure.push(format!(
            "<option {selected}value=\"{}\" dir=\"auto\">{}</option>",
            esc_attr(ctx, zone.as_bytes())?,
            esc_html(ctx, display.as_bytes())?
        ));
        if city.is_some() && different(zones.choice.get(key + 1)) {
            structure.push("</optgroup>".into());
        }
    }
    let selected = if selected_zone == "UTC" {
        "selected=\"selected\" "
    } else {
        ""
    };
    structure.push("<optgroup label=\"UTC\" dir=\"auto\">".into());
    structure.push(format!(
        "<option {selected}value=\"UTC\" dir=\"auto\">UTC</option>"
    ));
    structure.push("</optgroup>".into());
    structure.push("<optgroup label=\"Manual Offsets\" dir=\"auto\">".into());
    const OFFSETS: [f64; 53] = [
        -12.0, -11.5, -11.0, -10.5, -10.0, -9.5, -9.0, -8.5, -8.0, -7.5, -7.0, -6.5, -6.0, -5.5,
        -5.0, -4.5, -4.0, -3.5, -3.0, -2.5, -2.0, -1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5, 2.0, 2.5,
        3.0, 3.5, 4.0, 4.5, 5.0, 5.5, 5.75, 6.0, 6.5, 7.0, 7.5, 8.0, 8.5, 8.75, 9.0, 9.5, 10.0,
        10.5, 11.0, 11.5, 12.0, 12.75, 13.0,
    ];
    let offsets: Vec<f64> = OFFSETS.iter().copied().chain([13.75, 14.0]).collect();
    for offset in offsets {
        // PHP's float to string conversion: 5.75, 10, -0.5.
        let number = if offset.fract() == 0.0 {
            format!("{}", offset as i64)
        } else {
            format!("{offset}")
        };
        let value = if offset >= 0.0 {
            format!("UTC+{number}")
        } else {
            format!("UTC{number}")
        };
        let name = value
            .replace(".25", ":15")
            .replace(".5", ":30")
            .replace(".75", ":45");
        let selected = if value == selected_zone {
            "selected=\"selected\" "
        } else {
            ""
        };
        structure.push(format!(
            "<option {selected}value=\"{}\" dir=\"auto\">{}</option>",
            esc_attr(ctx, value.as_bytes())?,
            esc_html(ctx, name.as_bytes())?
        ));
    }
    structure.push("</optgroup>".into());
    Ok(structure.join("\n"))
}

/// The tz database's next transition after `now`, as
/// timezone_transitions_get( $tz, time() )[1]: PHP generates them up to the
/// end of 2037. Returns the timestamp and the new state's isdst.
fn next_transition(tz: Tz, now: i64) -> Option<(i64, bool)> {
    const END: i64 = 2_145_916_800;
    let state = |ts: i64| {
        let at = DateTime::from_timestamp(ts, 0)?;
        let offset = tz.offset_from_utc_datetime(&at.naive_utc());
        Some((
            offset.fix().local_minus_utc(),
            offset.dst_offset().num_seconds() != 0,
            offset.abbreviation().map(str::to_string),
        ))
    };
    let start = state(now)?;
    let mut low = now;
    let mut high = now;
    while high < END {
        high = (high + 86_400).min(END);
        if state(high)? != start {
            // Bisect to the first second of the new state.
            while high - low > 1 {
                let mid = low + (high - low) / 2;
                if state(mid)? == start {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            return Some((high, state(high)?.1));
        }
        low = high;
    }
    None
}

/// date_i18n( $format, false, $gmt ) and wp_date( $format, $timestamp ) for
/// the default locale, in the site timezone or UTC.
pub(crate) fn date_i18n(ctx: &mut Ctx, format: &str, timestamp: i64, gmt: bool) -> Result<String> {
    for hook in ["pre_wp_date", "wp_date", "date_i18n"] {
        require_unhooked(ctx, hook)?;
    }
    let date = if gmt {
        DateTime::from_timestamp(timestamp, 0)
            .ok_or("timestamp out of range")?
            .fixed_offset()
    } else {
        let at = DateTime::from_timestamp(timestamp, 0).ok_or("timestamp out of range")?;
        wprs_theme::date::site_datetime(ctx, &at.to_rfc3339()).map_err(|e| e.to_string())?
    };
    wprs_theme::date::format(ctx, &date, format).map_err(|e| e.to_string())
}

/// options-general.php up to admin-header.php. Err(message) is the
/// manage_options wp_die().
pub(crate) fn prepare(ctx: &mut Ctx, admin: &mut Admin) -> Result<std::result::Result<(), String>> {
    if !admin.can(ctx, "manage_options")? {
        return Ok(Err(
            "Sorry, you are not allowed to manage options for this site.".into(),
        ));
    }
    admin.title = "General Settings".into();
    admin.parent_file = "options-general.php".into();
    // options_general_add_js() on admin_head.
    let home = crate::login::home_url(ctx, "")?;
    let home = serde_json::to_string(&lossy(&home))
        .map_err(|e| e.to_string())?
        .replace('/', "\\/")
        .replace("\\/", "/")
        .replace('<', "\\u003C")
        .replace('>', "\\u003E");
    admin.admin_head.push_str(&format!(
        "<script>\n\tjQuery( function($) {{\n\t\tvar $siteName = $( '#wp-admin-bar-site-name' ).children( 'a' ).first(),\n\t\t\t$siteIconPreview = $('#site-icon-preview-site-title'),\n\t\t\thomeURL = ( {home} || '' ).replace( /^(https?:\\/\\/)?(www\\.)?/, '' );\n\n\t\t$( '#blogname' ).on( 'input', function() {{\n\t\t\tvar title = $.trim( $( this ).val() ) || homeURL,\n\t\t\t\t$siteIcon = $siteName.children();\n\n\t\t\t// Truncate to 40 characters.\n\t\t\tif ( 40 < title.length ) {{\n\t\t\t\ttitle = title.substring( 0, 40 ) + '\\u2026';\n\t\t\t}}\n\n\t\t\t$siteName.text( title ).prepend( $siteIcon );\n\t\t\t$siteIconPreview.text( title );\n\t\t}});\n\n\t\t$( 'input[name=\"date_format\"]' ).on( 'click', function() {{\n\t\t\tif ( 'date_format_custom_radio' !== $(this).attr( 'id' ) )\n\t\t\t\t$( 'input[name=\"date_format_custom\"]' ).val( $( this ).val() ).closest( 'fieldset' ).find( '.example' ).text( $( this ).parent( 'label' ).children( '.format-i18n' ).text() );\n\t\t}});\n\n\t\t$( 'input[name=\"date_format_custom\"]' ).on( 'click input', function() {{\n\t\t\t$( '#date_format_custom_radio' ).prop( 'checked', true );\n\t\t}});\n\n\t\t$( 'input[name=\"time_format\"]' ).on( 'click', function() {{\n\t\t\tif ( 'time_format_custom_radio' !== $(this).attr( 'id' ) )\n\t\t\t\t$( 'input[name=\"time_format_custom\"]' ).val( $( this ).val() ).closest( 'fieldset' ).find( '.example' ).text( $( this ).parent( 'label' ).children( '.format-i18n' ).text() );\n\t\t}});\n\n\t\t$( 'input[name=\"time_format_custom\"]' ).on( 'click input', function() {{\n\t\t\t$( '#time_format_custom_radio' ).prop( 'checked', true );\n\t\t}});\n\n\t\t$( 'input[name=\"date_format_custom\"], input[name=\"time_format_custom\"]' ).on( 'input', function() {{\n\t\t\tvar format = $( this ),\n\t\t\t\tfieldset = format.closest( 'fieldset' ),\n\t\t\t\texample = fieldset.find( '.example' ),\n\t\t\t\tspinner = fieldset.find( '.spinner' );\n\n\t\t\t// Debounce the event callback while users are typing.\n\t\t\tclearTimeout( $.data( this, 'timer' ) );\n\t\t\t$( this ).data( 'timer', setTimeout( function() {{\n\t\t\t\t// If custom date is not empty.\n\t\t\t\tif ( format.val() ) {{\n\t\t\t\t\tspinner.addClass( 'is-active' );\n\n\t\t\t\t\t$.post( ajaxurl, {{\n\t\t\t\t\t\taction: 'date_format_custom' === format.attr( 'name' ) ? 'date_format' : 'time_format',\n\t\t\t\t\t\tdate \t: format.val()\n\t\t\t\t\t}}, function( d ) {{ spinner.removeClass( 'is-active' ); example.text( d ); }} );\n\t\t\t\t}}\n\t\t\t}}, 500 ) );\n\t\t}} );\n\n\t\tvar languageSelect = $( '#WPLANG' );\n\t\t$( 'form' ).on( 'submit', function() {{\n\t\t\t/*\n\t\t\t * Don't show a spinner for English and installed languages,\n\t\t\t * as there is nothing to download.\n\t\t\t */\n\t\t\tif ( ! languageSelect.find( 'option:selected' ).data( 'installed' ) ) {{\n\t\t\t\t$( '#submit', this ).after( '<span class=\"spinner language-install-spinner is-active\" />' );\n\t\t\t}}\n\t\t}});\n\t}} );\n</script>\n\t"
    ));
    for hook in [
        "default_role_dropdown_excluded_roles",
        "date_formats",
        "time_formats",
    ] {
        require_unhooked(ctx, hook)?;
    }
    admin.screen.add_help((
        "overview".into(),
        "Overview".into(),
        "<p>The fields on this screen determine some of the basics of your site setup.</p><p>Most themes show the site title at the top of every page, in the title bar of the browser, and as the identifying name for syndicated feeds. Many themes also show the tagline.</p><p>Two terms you will want to know are the WPRS URL and the site URL. The WPRS URL is where the core WPRS installation files are, and the site URL is the address a visitor uses in the browser to go to your site.</p><p>Though the terms refer to two different concepts, in practice, they can be the same address or different. For example, you can have the core WPRS installation files in the root directory (<code>https://example.com</code>), in which case the two URLs would be the same. Or the <a href=\"https://wprs.dev/\">WPRS files can be in a subdirectory</a> (<code>https://example.com/wordpress</code>). In that case, the WPRS URL and the site URL would be different.</p><p>Both WPRS URL and site URL can start with either <code>http://</code> or <code>https://</code>. A URL starting with <code>https://</code> requires an SSL certificate, so be sure that you have one before changing to <code>https://</code>. With <code>https://</code>, a padlock will appear next to the address in the browser address bar. Both <code>https://</code> and the padlock signal that your site meets some basic security requirements, which can build trust with your visitors and with search engines.</p><p>If you want site visitors to be able to register themselves, check the membership box. If you want the site administrator to register every new user, leave the box unchecked. In either case, you can set a default user role for all new users.</p><p>You can set the language, and WPRS will automatically download and install the translation files (available if your filesystem is writable).</p><p>UTC means Coordinated Universal Time.</p><p>You must click the Save Changes button at the bottom of the screen for new settings to take effect.</p>".into(),
    ));
    admin.screen.set_help_sidebar("<p><strong>For more information:</strong></p><p><a href=\"https://wprs.dev/\">Documentation on General Settings</a></p><p><a href=\"https://wprs.dev/\">Support forums</a></p>".into());
    Ok(Ok(()))
}

/// options-general.php after admin-header.php.
pub(crate) fn render(ctx: &mut Ctx, admin: &mut Admin) -> Result<String> {
    require_no_settings_sections(ctx)?;
    let mut out = String::from(
        "\n<div class=\"wrap\">\n<h1>General Settings</h1>\n\n<form method=\"post\" action=\"options.php\" novalidate=\"novalidate\">\n",
    );
    out.push_str(&settings_fields(ctx, "general")?);
    out.push_str("\n<table class=\"form-table\" role=\"presentation\">\n\n<tr>\n<th scope=\"row\"><label for=\"blogname\">Site Title</label></th>\n<td><input name=\"blogname\" type=\"text\" id=\"blogname\" value=\"");
    out.push_str(&form_option(ctx, "blogname")?);
    out.push_str("\" class=\"regular-text\" /></td>\n</tr>\n\n");
    out.push_str("<tr>\n<th scope=\"row\"><label for=\"blogdescription\">Tagline</label></th>\n<td><input name=\"blogdescription\" type=\"text\" id=\"blogdescription\" aria-describedby=\"tagline-description\" value=\"");
    out.push_str(&form_option(ctx, "blogdescription")?);
    out.push_str("\" class=\"regular-text\" />\n<p class=\"description\" id=\"tagline-description\">In a few words, explain what this site is about. Example: &#8220;Just another WPRS site.&#8221;</p></td>\n</tr>\n\n");
    if admin.can(ctx, "upload_files")? {
        super::media_enqueue::wp_enqueue_media(ctx, admin, None)?;
        admin.enqueue_script("site-icon")?;
        let icon_id = option(ctx, "site_icon")?.to_int();
        let icon_url = wprs_theme::page::site_icon_url(ctx, 512).map_err(|e| e.to_string())?;
        let icon_src = esc_url(ctx, &icon_url)?;
        let has_icon = !icon_src.is_empty();
        let (
            preview_class,
            button_class,
            alternate_class,
            button_state,
            button_label,
            remove_hidden,
        ) = if has_icon {
            (
                "has-site-icon",
                "button",
                "upload-button button-hero button",
                "1",
                "Change Site Icon",
                "",
            )
        } else {
            (
                "hidden",
                "upload-button button-hero button",
                "button",
                "",
                "Choose a Site Icon",
                " hidden",
            )
        };
        let (app_alt, browser_alt, css_url) = if has_icon {
            let alt = super::edit_form_attachment::attachment_alt(ctx, icon_id)?;
            let description = if alt.is_empty() {
                let path = icon_url
                    .split(|b| matches!(b, b'?' | b'#'))
                    .next()
                    .unwrap_or_default();
                let filename = path.rsplit(|b| *b == b'/').next().unwrap_or_default();
                format!(
                    "The current image has no alternative text. The file name is: {}",
                    lossy(filename)
                )
            } else {
                format!("Current image: {}", lossy(&alt))
            };
            let css_url =
                wprs_formatting::url::sanitize_url(ctx, Value::String(icon_url), Value::Null)
                    .map_err(|e| e.to_string())?
                    .to_string_bytes();
            // A quoted CSS string in a raw HTML style element.
            let css_url = lossy(&css_url)
                .replace('\\', "\\5c ")
                .replace('\'', "\\27 ")
                .replace('<', "\\3c ")
                .replace('\n', "\\a ")
                .replace('\r', "\\d ")
                .replace('\x0c', "\\c ");
            (
                esc_attr(ctx, format!("App icon preview: {description}").as_bytes())?,
                esc_attr(
                    ctx,
                    format!("Browser icon preview: {description}").as_bytes(),
                )?,
                css_url,
            )
        } else {
            (String::new(), String::new(), String::new())
        };
        out.push_str(&format!("<tr class=\"hide-if-no-js site-icon-section\">\n<th scope=\"row\">Site Icon</th>\n<td>\n\t\n\t<style>\n\t:root {{\n\t\t--site-icon-url: url( '{css_url}' );\n\t}}\n\t</style>\n\n\t<div id=\"site-icon-preview\" class=\"site-icon-preview settings {preview_class}\">\n\t\t<div class=\"direction-wrap\">\n\t\t\t<img id=\"app-icon-preview\" src=\"{icon_src}\" class=\"app-icon-preview\" alt=\"{app_alt}\" />\n\t\t\t<div class=\"site-icon-preview-browser\">\n\t\t\t\t<svg role=\"img\" aria-hidden=\"true\" fill=\"none\" xmlns=\"http://www.w3.org/2000/svg\" class=\"browser-buttons\"><path fill-rule=\"evenodd\" clip-rule=\"evenodd\" d=\"M0 20a6 6 0 1 1 12 0 6 6 0 0 1-12 0Zm18 0a6 6 0 1 1 12 0 6 6 0 0 1-12 0Zm24-6a6 6 0 1 0 0 12 6 6 0 0 0 0-12Z\" /></svg>\n\t\t\t\t<div class=\"site-icon-preview-tab\">\n\t\t\t\t\t<img id=\"browser-icon-preview\" src=\"{icon_src}\" class=\"browser-icon-preview\" alt=\"{browser_alt}\" />\n\t\t\t\t\t<div class=\"site-icon-preview-site-title\" id=\"site-icon-preview-site-title\" aria-hidden=\"true\">"));
        out.push_str(&lossy(&crate::login::bloginfo_display(
            ctx, "name", "blogname",
        )?));
        out.push_str("</div>\n\t\t\t\t\t\t<svg role=\"img\" aria-hidden=\"true\" fill=\"none\" xmlns=\"http://www.w3.org/2000/svg\" class=\"close-button\">\n\t\t\t\t\t\t\t<path d=\"M12 13.0607L15.7123 16.773L16.773 15.7123L13.0607 12L16.773 8.28772L15.7123 7.22706L12 10.9394L8.28771 7.22705L7.22705 8.28771L10.9394 12L7.22706 15.7123L8.28772 16.773L12 13.0607Z\" />\n\t\t\t\t\t\t</svg>\n\t\t\t\t\t</div>\n\t\t\t\t</div>\n\t\t\t</div>\n\t\t</div>\n\t</div>\n\n\t<input type=\"hidden\" name=\"site_icon\" id=\"site_icon_hidden_field\" value=\"");
        out.push_str(&form_option(ctx, "site_icon")?);
        out.push_str(&format!("\" />\n\t<div class=\"site-icon-action-buttons\">\n\t\t<button type=\"button\"\n\t\t\tid=\"choose-from-library-button\"\n\t\t\tclass=\"{button_class}\"\n\t\t\tdata-alt-classes=\"{alternate_class}\"\n\t\t\tdata-size=\"512\"\n\t\t\tdata-choose-text=\"Choose a Site Icon\"\n\t\t\tdata-update-text=\"Change Site Icon\"\n\t\t\tdata-update=\"Set as Site Icon\"\n\t\t\tdata-state=\"{button_state}\"\n\n\t\t>\n\t\t\t\t\t\t\t{button_label}\t\t\t\t\t</button>\n\t\t<button\n\t\t\tid=\"js-remove-site-icon\"\n\t\t\ttype=\"button\"\n\t\t\tclass=\"button button-secondary reset remove-site-icon{remove_hidden}\"\t\t>\n\t\t\tRemove Site Icon\t\t</button>\n\t</div>\n\n\t<p class=\"description\">\n\t\tThe Site Icon is what you see in browser tabs, bookmark bars, and within the WPRS mobile apps. It should be square and at least <strong>512 by 512</strong> pixels.\t</p>\n\n</td>\n</tr>\n\n\t"));
    }
    let site_url_constant = ctx.wp_constants.contains_key("WP_SITEURL");
    let home_constant = ctx.wp_constants.contains_key("WP_HOME");
    for (name, label, describedby, constant, description) in [
        ("siteurl", "WPRS Address (URL)", "", site_url_constant, ""),
        (
            "home",
            "Site Address (URL)",
            " aria-describedby=\"home-description\"",
            home_constant,
            "\n\t<p class=\"description\" id=\"home-description\">\n\t\tEnter the same address here unless you <a href=\"https://wprs.dev/\">want your site home page to be different from your WPRS installation directory</a>.</p>\n",
        ),
    ] {
        let (disabled, class) = if constant {
            (" disabled='disabled'", " disabled")
        } else {
            ("", "")
        };
        let (lead, trail) = if name == "siteurl" {
            ("\n", "")
        } else {
            ("", "\n")
        };
        let description = if constant && name == "home" {
            "\n\t"
        } else if constant {
            ""
        } else {
            description
        };
        out.push_str(&format!(
            "{lead}<tr>\n<th scope=\"row\"><label for=\"{name}\">{label}</label></th>\n<td><input name=\"{name}\" type=\"url\" id=\"{name}\"{describedby} value=\"{}\"{disabled} class=\"regular-text code{class}\" />{description}</td>\n</tr>\n\n{trail}",
            form_option(ctx, name)?
        ));
    }
    out.push_str("<tr>\n<th scope=\"row\"><label for=\"new_admin_email\">Administration Email Address</label></th>\n<td><input name=\"new_admin_email\" type=\"email\" id=\"new_admin_email\" aria-describedby=\"new-admin-email-description\" value=\"");
    out.push_str(&form_option(ctx, "admin_email")?);
    out.push_str("\" class=\"regular-text ltr\" />\n<p class=\"description\" id=\"new-admin-email-description\">This address is used for admin purposes. If you change this, an email will be sent to your new address to confirm it. <strong>The new address will not become active until confirmed.</strong></p>\n");
    let new_admin_email = option(ctx, "new_admin_email")?;
    if new_admin_email.to_bool() && option(ctx, "admin_email")? != new_admin_email {
        for hook in [
            "wp_nonce_url",
            "wp_admin_notice",
            "wp_admin_notice_args",
            "wp_admin_notice_markup",
        ] {
            require_unhooked(ctx, hook)?;
        }
        let new_admin_email = new_admin_email.to_string_bytes();
        let dismiss = crate::login::admin_url(ctx, "options.php?dismiss=new_admin_email", "admin")?;
        let token = super::page::nonce(ctx, "dismiss-1-new_admin_email")?;
        let dismiss = wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"_wpnonce".to_vec(), Value::String(token.into_bytes()))],
            &dismiss,
        )
        .map_err(|e| e.to_string())?;
        let dismiss = esc_html(ctx, &dismiss)?;
        // wp_kses_post() normalizes the &#038; esc_url() wrote back to &amp;.
        let dismiss = esc_url(ctx, dismiss.as_bytes())?.replace("&#038;", "&amp;");
        out.push_str(&format!(
            "<div class=\"notice updated inline\"><p>There is a pending change of the admin email to <code>{}</code>. <a href=\"{dismiss}\">Cancel</a></p></div>",
            esc_html(ctx, &new_admin_email)?
        ));
    }
    out.push_str("</td>\n</tr>\n\n");
    // Membership and the default role.
    out.push_str("<tr>\n<th scope=\"row\">Membership</th>\n<td><fieldset><legend class=\"screen-reader-text\"><span>Membership</span></legend><label for=\"users_can_register\">\n<input name=\"users_can_register\" type=\"checkbox\" id=\"users_can_register\" value=\"1\" ");
    out.push_str(checked_helper("1", &option(ctx, "users_can_register")?));
    out.push_str(" />\n\tAnyone can register</label>\n</fieldset></td>\n</tr>\n\n<tr>\n<th scope=\"row\"><label for=\"default_role\">New User Default Role</label></th>\n<td>\n\t");
    out.push_str(&default_role_select(ctx)?);
    out.push_str("</td>\n</tr>\n\n\t");
    // The Site Language row appears when a language is installed or
    // downloadable; neither is the case here.
    super::profile::available_languages(ctx)?;
    super::profile::available_translations(ctx)?;
    out.push_str(&timezone_row(ctx)?);
    out.push_str(&date_time_rows(ctx)?);
    out.push_str("<tr>\n<th scope=\"row\"><label for=\"start_of_week\">Week Starts On</label></th>\n<td><select name=\"start_of_week\" id=\"start_of_week\">\n");
    let start = option(ctx, "start_of_week")?.to_int();
    for (index, day) in [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ]
    .iter()
    .enumerate()
    {
        let selected = if start == index as i64 {
            "selected=\"selected\""
        } else {
            ""
        };
        out.push_str(&format!(
            "\n\t<option value='{index}' {selected}>{day}</option>"
        ));
    }
    out.push_str("</select></td>\n</tr>\n</table>\n\n\n<p class=\"submit\"><input type=\"submit\" name=\"submit\" id=\"submit\" class=\"button button-primary\" value=\"Save Changes\"  /></p></form>\n\n</div>\n\n");
    Ok(out)
}

/// The New User Default Role dropdown.
fn default_role_select(ctx: &mut Ctx) -> Result<String> {
    let selected = option_bytes(ctx, "default_role")?;
    let selected = lossy(&selected);
    let mut out = String::from("\t<select name=\"default_role\" id=\"default_role\">");
    // array_reverse( get_editable_roles() ) without the administrator and
    // editor unless selected.
    for (role, name, _) in super::users::editable_roles(ctx)?.into_iter().rev() {
        if matches!(role.as_str(), "administrator" | "editor") && role != selected {
            continue;
        }
        let value = esc_attr(ctx, role.as_bytes())?;
        if role == selected {
            out.push_str(&format!(
                "\n\t<option selected='selected' value='{value}'>{name}</option>"
            ));
        } else {
            out.push_str(&format!("\n\t<option value='{value}'>{name}</option>"));
        }
    }
    out.push_str("</select>\n");
    Ok(out)
}

/// The Timezone row.
fn timezone_row(ctx: &mut Ctx) -> Result<String> {
    let current_offset = option_bytes(ctx, "gmt_offset")?;
    let mut tzstring = lossy(&option_bytes(ctx, "timezone_string")?);
    let mut check_zone_info = true;
    if tzstring.contains("Etc/GMT") {
        tzstring.clear();
    }
    if tzstring.is_empty() || tzstring == "0" {
        check_zone_info = false;
        let offset = lossy(&current_offset);
        let number: f64 = offset.trim().parse().unwrap_or(0.0);
        tzstring = if number as i64 == 0 {
            "UTC+0".into()
        } else if number < 0.0 {
            format!("UTC{offset}")
        } else {
            format!("UTC+{offset}")
        };
    }
    let mut out = String::from(
        "<tr>\n<th scope=\"row\"><label for=\"timezone_string\">Timezone</label></th>\n<td>\n\n<select id=\"timezone_string\" name=\"timezone_string\" aria-describedby=\"timezone-description\">\n\t",
    );
    out.push_str(&timezone_choice(ctx, &tzstring)?);
    out.push_str("</select>\n\n<p class=\"description\" id=\"timezone-description\">\nChoose either a city in the same timezone as you or a <abbr>UTC</abbr> (Coordinated Universal Time) time offset.</p>\n\n<p class=\"timezone-info\">\n\t<span id=\"utc-time\">\n\t");
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    out.push_str(&format!(
        "Universal time is <code>{}</code>.",
        date_i18n(ctx, "Y-m-d H:i:s", now, true)?
    ));
    out.push_str("\t</span>\n");
    let stored_zone = option(ctx, "timezone_string")?.to_bool();
    let offset_set = !matches!(current_offset.as_slice(), b"" | b"0");
    if stored_zone || offset_set {
        out.push_str(&format!(
            "\t<span id=\"local-time\">\n\tLocal time is <code>{}</code>.\t</span>\n",
            date_i18n(ctx, "Y-m-d H:i:s", now, false)?
        ));
    }
    out.push_str("</p>\n\n");
    if check_zone_info
        && !tzstring.is_empty()
        && let Ok(tz) = tzstring.parse::<Tz>()
    {
        let at = DateTime::from_timestamp(now, 0).ok_or("timestamp out of range")?;
        let dst = tz
            .offset_from_utc_datetime(&at.naive_utc())
            .dst_offset()
            .num_seconds()
            != 0;
        out.push_str("<p class=\"timezone-info\">\n<span>\n\t");
        out.push_str(if dst {
            "This timezone is currently in daylight saving time."
        } else {
            "This timezone is currently in standard time."
        });
        out.push_str("\t<br />\n\t");
        if zones().with_bc.contains(&tzstring.as_str()) {
            match next_transition(tz, now) {
                Some((ts, isdst)) => {
                    out.push(' ');
                    let when = date_i18n(ctx, "F j, Y g:i a", ts, false)?;
                    out.push_str(&format!(
                        "{} <code>{when}</code>.",
                        if isdst {
                            "Daylight saving time begins on:"
                        } else {
                            "Standard time begins on:"
                        }
                    ));
                }
                None => out.push_str("This timezone does not observe daylight saving time."),
            }
        }
        out.push_str("\t</span>\n</p>\n");
    }
    out.push_str("</td>\n</tr>\n\n");
    Ok(out)
}

/// The Date Format and Time Format rows.
fn date_time_rows(ctx: &mut Ctx) -> Result<String> {
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let mut out = String::new();
    for (title, name, formats, doc) in [
        (
            "Date Format",
            "date_format",
            &["F j, Y", "Y-m-d", "m/d/Y", "d/m/Y", "d.m.Y"][..],
            false,
        ),
        (
            "Time Format",
            "time_format",
            &["g:i a", "g:i A", "H:i"][..],
            true,
        ),
    ] {
        let kind = if doc { "time" } else { "date" };
        out.push_str(&format!(
            "<tr>\n<th scope=\"row\">{title}</th>\n<td>\n\t<fieldset><legend class=\"screen-reader-text\"><span>{title}</span></legend>\n"
        ));
        let current = option(ctx, name)?;
        let current_bytes = option_bytes(ctx, name)?;
        let mut custom = true;
        for format in formats {
            out.push_str(&format!(
                "\t<label><input type='radio' name='{name}' value='{}'",
                esc_attr(ctx, format.as_bytes())?
            ));
            if current == Value::String(format.as_bytes().to_vec()) {
                out.push_str(" checked='checked'");
                custom = false;
            }
            out.push_str(&format!(
                " /> <span class=\"date-time-text format-i18n\">{}</span><code>{}</code></label><br />\n",
                date_i18n(ctx, format, now, false)?,
                esc_html(ctx, format.as_bytes())?
            ));
        }
        out.push_str(&format!(
            "<label><input type=\"radio\" name=\"{name}\" id=\"{name}_custom_radio\" value=\"\\c\\u\\s\\t\\o\\m\"{}/> <span class=\"date-time-text date-time-custom-text\">Custom:<span class=\"screen-reader-text\"> enter a custom {kind} format in the following field</span></span></label><label for=\"{name}_custom\" class=\"screen-reader-text\">Custom {kind} format:</label><input type=\"text\" name=\"{name}_custom\" id=\"{name}_custom\" value=\"{}\" class=\"small-text\" /><br /><p><strong>Preview:</strong> <span class=\"example\">{}</span><span class='spinner'></span>\n</p>",
            if custom { " checked='checked'" } else { "" },
            esc_attr(ctx, &current_bytes)?,
            date_i18n(ctx, &lossy(&current_bytes), now, false)?
        ));
        if doc {
            out.push_str("\t<p class='date-time-doc'><a href=\"https://wprs.dev/\">Documentation on date and time formatting</a>.</p>\n");
        }
        out.push_str("\t</fieldset>\n</td>\n</tr>\n");
        if !doc {
            out.push('\n');
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transitions_match_php() {
        // Fixed expectations from PHP 8.3 (tzdata 2026.1) for 1795000000
        // (2026-11-18): timezone_transitions_get( $tz, $ts )[1].
        let now = 1_795_000_000;
        let next = |name: &str| next_transition(name.parse::<Tz>().unwrap(), now);
        assert_eq!(next("Australia/Sydney"), Some((1_806_768_000, false)));
        assert_eq!(next("Asia/Tokyo"), None);
        assert_eq!(next("Europe/London"), Some((1_806_195_600, true)));
    }

    #[test]
    fn timezone_lists() {
        let zones = zones();
        assert_eq!(zones.all.len(), 419);
        assert_eq!(zones.with_bc.len(), 598);
        assert!(valid_timezone("US/Pacific"));
        assert!(!valid_timezone("Mars/Base"));
    }
}
