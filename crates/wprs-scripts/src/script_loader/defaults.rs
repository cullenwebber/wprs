//! The ported subset of wp_default_scripts, wp_default_packages_scripts and
//! wp_default_styles (wp-includes/script-loader.php): the login screen's
//! styles and the utils and user-profile/wp-tooltip script closures.
//!
//! Versions are hardcoded from the pinned WordPress 7.2 sources: literal
//! `$scripts->add()` versions in script-loader.php and package versions from
//! wp-includes/assets/script-loader-packages.php (hooks.js, i18n.js,
//! dom-ready.js, a11y.js). Paths use the non-SCRIPT_DEBUG `.min` suffixes.
use crate::{Dependencies, Dependency, Kind, L10n, ScriptError, Ver};

fn text(value: &str) -> L10n {
    L10n::Text(value.into())
}

/// Request-dependent values wp_default_scripts localizes.
pub struct ScriptData {
    /// site_url(); the registry base URL.
    pub base_url: String,
    /// get_bloginfo( 'version' ).
    pub version: String,
    /// includes_url( '/js/zxcvbn.min.js' ).
    pub zxcvbn_src: String,
    /// admin_url( 'admin-ajax.php', 'relative' ).
    pub ajax_url: String,
    /// `(int) $_GET['user_id']`.
    pub user_id: i64,
    /// wp_create_nonce( 'reset-password-for-' . $user_id ).
    pub reset_password_nonce: String,
    /// SITECOOKIEPATH, get_current_user_id(), time() and whether site_url()
    /// is HTTPS, for the utils script's userSettings.
    pub site_cookie_path: String,
    pub current_user: u64,
    pub time: i64,
    pub secure: bool,
}

/// wp_default_scripts / wp_default_packages_scripts after `init`.
pub fn scripts(data: &ScriptData) -> Result<Dependencies, ScriptError> {
    let mut s = Dependencies::new(
        Kind::Scripts,
        &data.base_url,
        &data.version,
        &["/wp-admin/js/", "/wp-includes/js/"],
    );
    let v = |version: &str| Ver::Text(version.into());
    // wp_default_packages_scripts.
    s.add(Dependency::new(
        "wp-a11y",
        Some("/wp-includes/js/dist/a11y.min.js"),
        &["wp-dom-ready", "wp-i18n"],
        v("31c6cec5a4ff7aff483d"),
        true,
    ));
    s.set_translations("wp-a11y");
    s.add(Dependency::new(
        "wp-dom-ready",
        Some("/wp-includes/js/dist/dom-ready.min.js"),
        &[],
        v("3fe927cab37bf38d6a23"),
        true,
    ));
    s.add(Dependency::new(
        "wp-hooks",
        Some("/wp-includes/js/dist/hooks.min.js"),
        &[],
        v("f0f188028580e8dc1255"),
        true,
    ));
    s.add(Dependency::new(
        "wp-i18n",
        Some("/wp-includes/js/dist/i18n.min.js"),
        &["wp-hooks"],
        v("1dfe7db3940c23ea9216"),
        true,
    ));
    // _x( 'ltr', 'text direction' ) in the default locale.
    s.add_inline_script(
        "wp-i18n",
        "wp.i18n.setLocaleData( { 'text direction\\u0004ltr': [ 'ltr' ] } );",
        true,
    );
    // wp_default_scripts.
    s.add(Dependency::new(
        "clipboard",
        Some("/wp-includes/js/clipboard.min.js"),
        &[],
        v("2.0.11"),
        true,
    ));
    s.add(Dependency::new(
        "wp-tooltip",
        Some("/wp-includes/js/wp-tooltip.js"),
        &[],
        Ver::Default,
        true,
    ));
    s.add(Dependency::new(
        "jquery",
        None,
        &["jquery-core", "jquery-migrate"],
        v("3.7.1"),
        false,
    ));
    s.add(Dependency::new(
        "jquery-core",
        Some("/wp-includes/js/jquery/jquery.min.js"),
        &[],
        v("3.7.1"),
        false,
    ));
    s.add(Dependency::new(
        "jquery-migrate",
        Some("/wp-includes/js/jquery/jquery-migrate.min.js"),
        &[],
        v("3.4.1"),
        false,
    ));
    s.add(Dependency::new(
        "utils",
        Some("/wp-includes/js/utils.min.js"),
        &[],
        Ver::Default,
        false,
    ));
    s.localize(
        "utils",
        "userSettings",
        vec![
            ("url".into(), text(&data.site_cookie_path)),
            ("uid".into(), text(&data.current_user.to_string())),
            ("time".into(), text(&data.time.to_string())),
            ("secure".into(), text(if data.secure { "1" } else { "" })),
        ],
    )?;
    s.add(Dependency::new(
        "underscore",
        Some("/wp-includes/js/underscore.min.js"),
        &[],
        v("1.13.8"),
        true,
    ));
    s.add(Dependency::new(
        "wp-util",
        Some("/wp-includes/js/wp-util.min.js"),
        &["underscore", "jquery"],
        Ver::Default,
        true,
    ));
    s.localize(
        "wp-util",
        "_wpUtilSettings",
        vec![(
            "ajax".into(),
            L10n::Map(vec![("url".into(), text(&data.ajax_url))]),
        )],
    )?;
    s.add(Dependency::new(
        "zxcvbn-async",
        Some("/wp-includes/js/zxcvbn-async.min.js"),
        &[],
        v("1.0"),
        false,
    ));
    s.localize(
        "zxcvbn-async",
        "_zxcvbnSettings",
        vec![("src".into(), text(&data.zxcvbn_src))],
    )?;
    s.add(Dependency::new(
        "password-strength-meter",
        Some("/wp-admin/js/password-strength-meter.min.js"),
        &["jquery", "zxcvbn-async"],
        Ver::Default,
        true,
    ));
    s.localize(
        "password-strength-meter",
        "pwsL10n",
        vec![
            ("unknown".into(), text("Password strength unknown")),
            ("short".into(), text("Very weak")),
            ("bad".into(), text("Weak")),
            ("good".into(), text("Medium")),
            ("strong".into(), text("Strong")),
            ("mismatch".into(), text("Mismatch")),
        ],
    )?;
    s.set_translations("password-strength-meter");
    s.add(Dependency::new(
        "user-profile",
        Some("/wp-admin/js/user-profile.min.js"),
        &[
            "clipboard",
            "jquery",
            "password-strength-meter",
            "wp-util",
            "wp-a11y",
        ],
        Ver::Default,
        true,
    ));
    s.set_translations("user-profile");
    s.add(Dependency::new(
        "password-toggle",
        Some("/wp-admin/js/password-toggle.min.js"),
        &[],
        Ver::Default,
        true,
    ));
    s.set_translations("password-toggle");
    s.add(Dependency::new(
        "language-chooser",
        Some("/wp-admin/js/language-chooser.min.js"),
        &["jquery"],
        Ver::Default,
        true,
    ));
    s.localize(
        "user-profile",
        "userProfileL10n",
        vec![
            ("user_id".into(), text(&data.user_id.to_string())),
            ("nonce".into(), text(&data.reset_password_nonce)),
        ],
    )?;
    Ok(s)
}

/// wp_default_styles for the login and installer screens' dependency closures.
pub fn styles(base_url: &str, version: &str, rtl: bool) -> Dependencies {
    let mut s = Dependencies::new(
        Kind::Styles,
        base_url,
        version,
        &["/wp-admin/", "/wp-includes/css/"],
    );
    s.text_direction = if rtl { "rtl" } else { "ltr" }.into();
    for (handle, src, deps) in [
        (
            "wp-tooltip",
            "/wp-admin/css/wp-tooltip.min.css",
            &["dashicons"][..],
        ),
        ("forms", "/wp-admin/css/forms.min.css", &[][..]),
        ("l10n", "/wp-admin/css/l10n.min.css", &[][..]),
        (
            "login",
            "/wp-admin/css/login.min.css",
            &[
                "dashicons",
                "buttons",
                "forms",
                "l10n",
                "wp-base-styles",
                "wp-tooltip",
            ][..],
        ),
        (
            "install",
            "/wp-admin/css/install.min.css",
            &["dashicons", "buttons", "forms", "l10n", "wp-base-styles"][..],
        ),
        ("buttons", "/wp-includes/css/buttons.min.css", &[][..]),
        ("dashicons", "/wp-includes/css/dashicons.min.css", &[][..]),
        (
            "wp-base-styles",
            "/wp-includes/css/dist/base-styles/admin-schemes.min.css",
            &[][..],
        ),
    ] {
        s.add(Dependency::new(
            handle,
            Some(src),
            deps,
            Ver::Default,
            false,
        ));
    }
    s
}

/// Immutable registry from the standalone load-scripts/load-styles bootstrap.
/// Regenerate with harness/php/asset-registry.php against the pinned checkout.
pub const ASSET_REGISTRY_JSON: &str = include_str!("../../data/asset-registry.json");
