//! The bundled block themes compiled into the product: their unchanged
//! theme.json, templates, template parts, block style partials and
//! translated pattern markup. The active one is chosen by the `stylesheet`
//! and `template` options, as WordPress does; child and unbundled themes
//! refuse explicitly.
use crate::ThemeError;
use serde_json::Value;
use std::sync::OnceLock;
use wprs_php::Value as PhpValue;
use wprs_query::QueryContext;

/// A theme stylesheet enqueued by the theme's functions.php.
pub struct ThemeStyle {
    pub handle: &'static str,
    /// Path below the theme directory URI.
    pub path: &'static str,
    pub ver: &'static str,
    pub css: &'static str,
}

pub struct Bundled {
    pub stylesheet: &'static str,
    pub theme_json: &'static str,
    /// styles/**/*.json partials that declare `blockTypes` (block style
    /// variations registered from theme.json partials).
    pub partials: &'static [&'static str],
    /// Every JSON file under styles/, as (path, source), in the ksort()ed
    /// path order WP_Theme_JSON_Resolver::get_style_variations uses.
    pub style_variations: &'static [(&'static str, &'static str)],
    pub file: fn(&str, &str) -> Option<&'static str>,
    pub pattern: fn(&str) -> Option<&'static str>,
    pub style: Option<ThemeStyle>,
    /// register_block_style() calls with an inline_style, as (block name,
    /// CSS): the CSS is added to the block's `wp-block-*` style handle.
    pub block_styles: &'static [(&'static str, &'static str)],
    /// wp_enqueue_block_style() calls, as (block name, stylesheet): the
    /// stylesheet is enqueued when the block renders.
    pub block_stylesheets: &'static [(&'static str, ThemeStyle)],
    /// style.css, whose header comment holds the theme headers.
    pub style_css: &'static str,
    /// The theme's screenshot file name (WP_Theme::get_screenshot).
    pub screenshot: &'static str,
    /// add_theme_support( 'post-formats', ... ) in functions.php.
    pub post_formats: Option<&'static [&'static str]>,
    /// add_editor_style() stylesheets in functions.php.
    pub editor_styles: &'static [&'static str],
    pub(crate) data: OnceLock<Value>,
}

pub static TWENTY_TWENTY_FIVE: Bundled = Bundled {
    stylesheet: "twentytwentyfive",
    theme_json: include_str!("../../../wp-content/themes/twentytwentyfive/theme.json"),
    partials: &[
        include_str!("../../../wp-content/themes/twentytwentyfive/styles/blocks/01-display.json"),
        include_str!("../../../wp-content/themes/twentytwentyfive/styles/blocks/02-subtitle.json"),
        include_str!(
            "../../../wp-content/themes/twentytwentyfive/styles/blocks/03-annotation.json"
        ),
        include_str!("../../../wp-content/themes/twentytwentyfive/styles/blocks/post-terms-1.json"),
        include_str!("../../../wp-content/themes/twentytwentyfive/styles/sections/section-1.json"),
        include_str!("../../../wp-content/themes/twentytwentyfive/styles/sections/section-2.json"),
        include_str!("../../../wp-content/themes/twentytwentyfive/styles/sections/section-3.json"),
        include_str!("../../../wp-content/themes/twentytwentyfive/styles/sections/section-4.json"),
        include_str!("../../../wp-content/themes/twentytwentyfive/styles/sections/section-5.json"),
    ],
    style_variations: &[
        (
            "styles/01-evening.json",
            include_str!("../../../wp-content/themes/twentytwentyfive/styles/01-evening.json"),
        ),
        (
            "styles/02-noon.json",
            include_str!("../../../wp-content/themes/twentytwentyfive/styles/02-noon.json"),
        ),
        (
            "styles/03-dusk.json",
            include_str!("../../../wp-content/themes/twentytwentyfive/styles/03-dusk.json"),
        ),
        (
            "styles/04-afternoon.json",
            include_str!("../../../wp-content/themes/twentytwentyfive/styles/04-afternoon.json"),
        ),
        (
            "styles/05-twilight.json",
            include_str!("../../../wp-content/themes/twentytwentyfive/styles/05-twilight.json"),
        ),
        (
            "styles/06-morning.json",
            include_str!("../../../wp-content/themes/twentytwentyfive/styles/06-morning.json"),
        ),
        (
            "styles/07-sunrise.json",
            include_str!("../../../wp-content/themes/twentytwentyfive/styles/07-sunrise.json"),
        ),
        (
            "styles/08-midnight.json",
            include_str!("../../../wp-content/themes/twentytwentyfive/styles/08-midnight.json"),
        ),
        (
            "styles/blocks/01-display.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/blocks/01-display.json"
            ),
        ),
        (
            "styles/blocks/02-subtitle.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/blocks/02-subtitle.json"
            ),
        ),
        (
            "styles/blocks/03-annotation.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/blocks/03-annotation.json"
            ),
        ),
        (
            "styles/blocks/post-terms-1.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/blocks/post-terms-1.json"
            ),
        ),
        (
            "styles/colors/01-evening.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/colors/01-evening.json"
            ),
        ),
        (
            "styles/colors/02-noon.json",
            include_str!("../../../wp-content/themes/twentytwentyfive/styles/colors/02-noon.json"),
        ),
        (
            "styles/colors/03-dusk.json",
            include_str!("../../../wp-content/themes/twentytwentyfive/styles/colors/03-dusk.json"),
        ),
        (
            "styles/colors/04-afternoon.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/colors/04-afternoon.json"
            ),
        ),
        (
            "styles/colors/05-twilight.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/colors/05-twilight.json"
            ),
        ),
        (
            "styles/colors/06-morning.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/colors/06-morning.json"
            ),
        ),
        (
            "styles/colors/07-sunrise.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/colors/07-sunrise.json"
            ),
        ),
        (
            "styles/colors/08-midnight.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/colors/08-midnight.json"
            ),
        ),
        (
            "styles/sections/section-1.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/sections/section-1.json"
            ),
        ),
        (
            "styles/sections/section-2.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/sections/section-2.json"
            ),
        ),
        (
            "styles/sections/section-3.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/sections/section-3.json"
            ),
        ),
        (
            "styles/sections/section-4.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/sections/section-4.json"
            ),
        ),
        (
            "styles/sections/section-5.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/sections/section-5.json"
            ),
        ),
        (
            "styles/typography/typography-preset-1.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/typography/typography-preset-1.json"
            ),
        ),
        (
            "styles/typography/typography-preset-2.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/typography/typography-preset-2.json"
            ),
        ),
        (
            "styles/typography/typography-preset-3.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/typography/typography-preset-3.json"
            ),
        ),
        (
            "styles/typography/typography-preset-4.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/typography/typography-preset-4.json"
            ),
        ),
        (
            "styles/typography/typography-preset-5.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/typography/typography-preset-5.json"
            ),
        ),
        (
            "styles/typography/typography-preset-6.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/typography/typography-preset-6.json"
            ),
        ),
        (
            "styles/typography/typography-preset-7.json",
            include_str!(
                "../../../wp-content/themes/twentytwentyfive/styles/typography/typography-preset-7.json"
            ),
        ),
    ],
    file: crate::files::twentytwentyfive,
    pattern: crate::patterns::twentytwentyfive,
    // twentytwentyfive_enqueue_styles.
    style: Some(ThemeStyle {
        handle: "twentytwentyfive-style",
        path: "style.min.css",
        ver: "1.4",
        css: include_str!("../../../wp-content/themes/twentytwentyfive/style.min.css"),
    }),
    // twentytwentyfive_block_styles(): the checkmark list style.
    block_styles: &[(
        "core/list",
        "\n\t\t\t\tul.is-style-checkmark-list {\n\t\t\t\t\tlist-style-type: \"\\2713\";\n\t\t\t\t}\n\n\t\t\t\tul.is-style-checkmark-list li {\n\t\t\t\t\tpadding-inline-start: 1ch;\n\t\t\t\t}",
    )],
    block_stylesheets: &[],
    style_css: include_str!("../../../wp-content/themes/twentytwentyfive/style.css"),
    screenshot: "screenshot.png",
    post_formats: Some(&[
        "aside", "audio", "chat", "gallery", "image", "link", "quote", "status", "video",
    ]),
    editor_styles: &["assets/css/editor-style.css"],
    data: OnceLock::new(),
};

pub static TWENTY_TWENTY_THREE: Bundled = Bundled {
    stylesheet: "twentytwentythree",
    theme_json: include_str!("../../../wp-content/themes/twentytwentythree/theme.json"),
    // Its styles/*.json are whole-site style variations without blockTypes.
    partials: &[],
    style_variations: &[
        (
            "styles/aubergine.json",
            include_str!("../../../wp-content/themes/twentytwentythree/styles/aubergine.json"),
        ),
        (
            "styles/block-out.json",
            include_str!("../../../wp-content/themes/twentytwentythree/styles/block-out.json"),
        ),
        (
            "styles/canary.json",
            include_str!("../../../wp-content/themes/twentytwentythree/styles/canary.json"),
        ),
        (
            "styles/electric.json",
            include_str!("../../../wp-content/themes/twentytwentythree/styles/electric.json"),
        ),
        (
            "styles/grapes.json",
            include_str!("../../../wp-content/themes/twentytwentythree/styles/grapes.json"),
        ),
        (
            "styles/marigold.json",
            include_str!("../../../wp-content/themes/twentytwentythree/styles/marigold.json"),
        ),
        (
            "styles/pilgrimage.json",
            include_str!("../../../wp-content/themes/twentytwentythree/styles/pilgrimage.json"),
        ),
        (
            "styles/pitch.json",
            include_str!("../../../wp-content/themes/twentytwentythree/styles/pitch.json"),
        ),
        (
            "styles/sherbet.json",
            include_str!("../../../wp-content/themes/twentytwentythree/styles/sherbet.json"),
        ),
        (
            "styles/whisper.json",
            include_str!("../../../wp-content/themes/twentytwentythree/styles/whisper.json"),
        ),
    ],
    file: crate::files::twentytwentythree,
    pattern: crate::patterns::twentytwentythree,
    // No functions.php: the theme enqueues no stylesheet.
    style: None,
    block_styles: &[],
    block_stylesheets: &[],
    style_css: include_str!("../../../wp-content/themes/twentytwentythree/style.css"),
    screenshot: "screenshot.png",
    post_formats: None,
    editor_styles: &[],
    data: OnceLock::new(),
};

pub static TWENTY_TWENTY_FOUR: Bundled = Bundled {
    stylesheet: "twentytwentyfour",
    theme_json: include_str!("../../../wp-content/themes/twentytwentyfour/theme.json"),
    // Its styles/*.json are whole-site style variations without blockTypes.
    partials: &[],
    style_variations: &[
        (
            "styles/ember.json",
            include_str!("../../../wp-content/themes/twentytwentyfour/styles/ember.json"),
        ),
        (
            "styles/fossil.json",
            include_str!("../../../wp-content/themes/twentytwentyfour/styles/fossil.json"),
        ),
        (
            "styles/ice.json",
            include_str!("../../../wp-content/themes/twentytwentyfour/styles/ice.json"),
        ),
        (
            "styles/maelstrom.json",
            include_str!("../../../wp-content/themes/twentytwentyfour/styles/maelstrom.json"),
        ),
        (
            "styles/mint.json",
            include_str!("../../../wp-content/themes/twentytwentyfour/styles/mint.json"),
        ),
        (
            "styles/onyx.json",
            include_str!("../../../wp-content/themes/twentytwentyfour/styles/onyx.json"),
        ),
        (
            "styles/rust.json",
            include_str!("../../../wp-content/themes/twentytwentyfour/styles/rust.json"),
        ),
    ],
    file: crate::files::twentytwentyfour,
    pattern: crate::patterns::twentytwentyfour,
    // functions.php enqueues no theme stylesheet.
    style: None,
    // twentytwentyfour_block_styles.
    block_styles: TWENTY_TWENTY_FOUR_BLOCK_STYLES,
    // twentytwentyfour_block_stylesheets: the version is the theme's.
    block_stylesheets: &[(
        "core/button",
        ThemeStyle {
            handle: "twentytwentyfour-button-style-outline",
            path: "assets/css/button-outline.css",
            ver: "1.6",
            css: include_str!(
                "../../../wp-content/themes/twentytwentyfour/assets/css/button-outline.css"
            ),
        },
    )],
    style_css: include_str!("../../../wp-content/themes/twentytwentyfour/style.css"),
    screenshot: "screenshot.png",
    post_formats: None,
    editor_styles: &[],
    data: OnceLock::new(),
};

pub(crate) const TWENTY_TWENTY_FOUR_BLOCK_STYLES: &[(&str, &str)] = &[
    (
        "core/details",
        r#"
				.is-style-arrow-icon-details {
					padding-top: var(--wp--preset--spacing--10);
					padding-bottom: var(--wp--preset--spacing--10);
				}

				.is-style-arrow-icon-details summary {
					list-style-type: "\2193\00a0\00a0\00a0";
				}

				.is-style-arrow-icon-details[open]>summary {
					list-style-type: "\2192\00a0\00a0\00a0";
				}"#,
    ),
    (
        "core/post-terms",
        r#"
				.is-style-pill a,
				.is-style-pill span:not([class], [data-rich-text-placeholder]) {
					display: inline-block;
					background-color: var(--wp--preset--color--base-2);
					padding: 0.375rem 0.875rem;
					border-radius: var(--wp--preset--spacing--20);
				}

				.is-style-pill a:hover {
					background-color: var(--wp--preset--color--contrast-3);
				}"#,
    ),
    (
        "core/list",
        r#"
				ul.is-style-checkmark-list {
					list-style-type: "\2713";
				}

				ul.is-style-checkmark-list li {
					padding-inline-start: 1ch;
				}"#,
    ),
    (
        "core/navigation-link",
        r#"
				.is-style-arrow-link .wp-block-navigation-item__label:after {
					content: "\2197";
					padding-inline-start: 0.25rem;
					vertical-align: middle;
					text-decoration: none;
					display: inline-block;
				}"#,
    ),
    (
        "core/heading",
        r#"
				.is-style-asterisk:before {
					content: '';
					width: 1.5rem;
					height: 3rem;
					background: var(--wp--preset--color--contrast-2, currentColor);
					clip-path: path('M11.93.684v8.039l5.633-5.633 1.216 1.23-5.66 5.66h8.04v1.737H13.2l5.701 5.701-1.23 1.23-5.742-5.742V21h-1.737v-8.094l-5.77 5.77-1.23-1.217 5.743-5.742H.842V9.98h8.162l-5.701-5.7 1.23-1.231 5.66 5.66V.684h1.737Z');
					display: block;
				}

				/* Hide the asterisk if the heading has no content, to avoid using empty headings to display the asterisk only, which is an A11Y issue */
				.is-style-asterisk:empty:before {
					content: none;
				}

				.is-style-asterisk:-moz-only-whitespace:before {
					content: none;
				}

				.is-style-asterisk.has-text-align-center:before {
					margin: 0 auto;
				}

				.is-style-asterisk.has-text-align-right:before {
					margin-left: auto;
				}

				.rtl .is-style-asterisk.has-text-align-left:before {
					margin-right: auto;
				}"#,
    ),
];

pub static IPSUM: Bundled = Bundled {
    stylesheet: "ipsum",
    theme_json: include_str!("../../../wp-content/themes/ipsum/theme.json"),
    partials: &[
        include_str!("../../../wp-content/themes/ipsum/styles/blocks/crop-contents.json"),
        include_str!("../../../wp-content/themes/ipsum/styles/blocks/display.json"),
        include_str!("../../../wp-content/themes/ipsum/styles/blocks/dot-separator.json"),
        include_str!("../../../wp-content/themes/ipsum/styles/blocks/plain-on-color.json"),
    ],
    style_variations: &[
        (
            "styles/blocks/crop-contents.json",
            include_str!("../../../wp-content/themes/ipsum/styles/blocks/crop-contents.json"),
        ),
        (
            "styles/blocks/display.json",
            include_str!("../../../wp-content/themes/ipsum/styles/blocks/display.json"),
        ),
        (
            "styles/blocks/dot-separator.json",
            include_str!("../../../wp-content/themes/ipsum/styles/blocks/dot-separator.json"),
        ),
        (
            "styles/blocks/plain-on-color.json",
            include_str!("../../../wp-content/themes/ipsum/styles/blocks/plain-on-color.json"),
        ),
        (
            "styles/colors/01-blue-hour.json",
            include_str!("../../../wp-content/themes/ipsum/styles/colors/01-blue-hour.json"),
        ),
        (
            "styles/colors/02-sunrise.json",
            include_str!("../../../wp-content/themes/ipsum/styles/colors/02-sunrise.json"),
        ),
        (
            "styles/colors/03-morning.json",
            include_str!("../../../wp-content/themes/ipsum/styles/colors/03-morning.json"),
        ),
        (
            "styles/colors/04-high-noon.json",
            include_str!("../../../wp-content/themes/ipsum/styles/colors/04-high-noon.json"),
        ),
        (
            "styles/colors/05-golden-hour.json",
            include_str!("../../../wp-content/themes/ipsum/styles/colors/05-golden-hour.json"),
        ),
        (
            "styles/colors/06-evening.json",
            include_str!("../../../wp-content/themes/ipsum/styles/colors/06-evening.json"),
        ),
        (
            "styles/colors/07-after-hours.json",
            include_str!("../../../wp-content/themes/ipsum/styles/colors/07-after-hours.json"),
        ),
        (
            "styles/typography/archivo-condensed.json",
            include_str!(
                "../../../wp-content/themes/ipsum/styles/typography/archivo-condensed.json"
            ),
        ),
        (
            "styles/typography/archivo.json",
            include_str!("../../../wp-content/themes/ipsum/styles/typography/archivo.json"),
        ),
        (
            "styles/typography/besley.json",
            include_str!("../../../wp-content/themes/ipsum/styles/typography/besley.json"),
        ),
        (
            "styles/typography/jetbrains-mono.json",
            include_str!("../../../wp-content/themes/ipsum/styles/typography/jetbrains-mono.json"),
        ),
        (
            "styles/typography/stix-two-text.json",
            include_str!("../../../wp-content/themes/ipsum/styles/typography/stix-two-text.json"),
        ),
    ],
    file: crate::files::ipsum,
    pattern: crate::patterns::ipsum,
    style: Some(ThemeStyle {
        handle: "ipsum-style",
        path: "style.min.css",
        ver: "1.0",
        css: include_str!("../../../wp-content/themes/ipsum/style.min.css"),
    }),
    block_styles: IPSUM_BLOCK_STYLES,
    block_stylesheets: &[],
    style_css: include_str!("../../../wp-content/themes/ipsum/style.css"),
    screenshot: "screenshot.jpg",
    post_formats: None,
    editor_styles: &["style.css", "assets/css/editor-style.css"],
    data: OnceLock::new(),
};

const IPSUM_BLOCK_STYLES: &[(&str, &str)] = &[
    (
        "core/code",
        ".wp-block-code.is-style-evening{background-color:#000000;color:#fafafa;border-color:#fafafa40;}",
    ),
    (
        "core/site-logo",
        ".wp-block-site-logo.is-style-sharp{border-radius:0;}",
    ),
    (
        "core/template-part",
        r#"
				.wp-block-template-part.is-style-sticky-bottom {
					position: sticky;
					inset-block-end: 0;
					z-index: 10;
					width: fit-content;
					margin-inline-start: auto;
				}"#,
    ),
    (
        "core/search",
        r#"
				.wp-block-search.is-style-outline .wp-block-search__button.has-icon.wp-element-button {
					border: 1px solid transparent;
				}

				.wp-block-search.is-style-outline .wp-block-search__button.wp-element-button:not(:hover):not(:focus):not(:active) {
					background-color: var(--wp--preset--color--base);
					border: 1px dotted var(--wp--preset--color--contrast);
					color: var(--wp--preset--color--contrast);
				}"#,
    ),
    (
        "core/post-template",
        r#"
				.wp-block-post-template.is-style-hover-together .wp-block-post > .wp-block-group,
				.wp-block-post-template.is-style-hover-together .wp-block-post > .wp-block-group a {
					transition: color 0.15s ease-out;
				}

				.wp-block-post-template.is-style-hover-together .wp-block-post > .wp-block-group:has(> :hover),
				.wp-block-post-template.is-style-hover-together .wp-block-post > .wp-block-group:has(> :hover) a {
					color: var(--wp--preset--color--accent-3);
				}

				@media (prefers-reduced-motion: no-preference) {
					@keyframes tilt-settle {
						35% {
							transform: rotate(-1deg);
						}

						100% {
							transform: rotate(0deg);
						}
					}

					.wp-block-post-template.is-style-hover-together .wp-block-post > .wp-block-group:has(> :hover) .wp-block-post-featured-image img {
						animation: tilt-settle 0.5s ease-out;
					}
				}"#,
    ),
];

pub static ALL: [&Bundled; 4] = [
    &IPSUM,
    &TWENTY_TWENTY_FIVE,
    &TWENTY_TWENTY_FOUR,
    &TWENTY_TWENTY_THREE,
];

pub fn by_stylesheet(stylesheet: &str) -> Option<&'static Bundled> {
    ALL.into_iter().find(|theme| theme.stylesheet == stylesheet)
}

fn option<C: QueryContext>(ctx: &mut C, name: &str) -> Result<String, ThemeError> {
    match wprs_options::get(ctx, name, None)? {
        PhpValue::String(s) => String::from_utf8(s)
            .map_err(|_| ThemeError::Unsupported("invalid UTF-8 theme setting".into())),
        PhpValue::Bool(false) => Ok(String::new()),
        _ => Err(ThemeError::Unsupported(format!("non-string {name}"))),
    }
}

/// get_stylesheet() with the bundled block theme behind it, or None for the
/// classic theme this request loaded (no block template files and no
/// theme.json of its own).
pub fn current<C: crate::ThemeContext>(
    ctx: &mut C,
) -> Result<(&'static str, Option<&'static Bundled>), ThemeError> {
    if let Some((stylesheet, _)) = crate::classic::loaded(ctx) {
        return Ok((stylesheet, None));
    }
    if let Some(stylesheet) = ctx.theme_state().dropin_stylesheet {
        return Ok((stylesheet, None));
    }
    let theme = active(ctx)?;
    Ok((theme.stylesheet, Some(theme)))
}

/// The active bundled theme (get_stylesheet() === get_template()).
pub fn active<C: QueryContext>(ctx: &mut C) -> Result<&'static Bundled, ThemeError> {
    let stylesheet = option(ctx, "stylesheet")?;
    match by_stylesheet(&stylesheet) {
        Some(theme) if option(ctx, "template")? == stylesheet => Ok(theme),
        _ => Err(ThemeError::Unsupported(format!(
            "unbundled or child theme {stylesheet}"
        ))),
    }
}
