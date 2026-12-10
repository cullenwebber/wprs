//! `wp core` (wp-cli/core-command Core_Command, WP-CLI 2.11.0). Unported
//! leaves (`run: None`) fail explicitly; their synopses keep `wp core` usage
//! exact. Downloads, installs, updates and checksums stay unported: wprs
//! never contacts wordpress.org.

use super::format::{Formatter, arg_string, truthy};
use super::{Assoc, Cli, Command, Globals, Halt, Param};
use std::path::Path;
use wprs_php::Value;
use wprs_query::QueryContext;

const CHECK_UPDATE_FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: &["table", "csv", "count", "json", "yaml"],
    default: Some("table"),
};

const CORE_INSTALL_PARAMS: &[Param] = &[
    Param {
        name: "url",
        desc: "The address of the new site.",
        options: &[],
        default: None,
    },
    Param {
        name: "title",
        desc: "The title of the new site.",
        options: &[],
        default: None,
    },
    Param {
        name: "admin_user",
        desc: "The name of the admin user.",
        options: &[],
        default: None,
    },
    Param {
        name: "admin_email",
        desc: "The email address for the admin user.",
        options: &[],
        default: None,
    },
];

const MULTISITE_INSTALL_PARAMS: &[Param] = &[
    Param {
        name: "title",
        desc: "The title of the new site.",
        options: &[],
        default: None,
    },
    Param {
        name: "admin_user",
        desc: "The name of the admin user.",
        options: &[],
        default: Some("admin"),
    },
    Param {
        name: "admin_email",
        desc: "The email address for the admin user.",
        options: &[],
        default: None,
    },
];

/// The pinned wp-includes/version.php values Core_Command::get_wp_details
/// reads (`$wp_local_package` is not set there).
const WP_VERSION: &str = "7.2";
const TINYMCE_VERSION: &str = "49110-20250317";

pub(super) static COMMANDS: &[Command] = &[
    Command {
        path: "core check-update",
        alias: None,
        synopsis: "[--minor] [--major] [--force-check] [--field=<field>] [--fields=<fields>] [--format=<format>]",
        params: &[CHECK_UPDATE_FORMAT],
        run: Some(check_update),
    },
    Command {
        path: "core download",
        alias: None,
        synopsis: "[<download-url>] [--path=<path>] [--locale=<locale>] [--version=<version>] [--skip-content] [--force] [--insecure] [--extract]",
        params: &[],
        run: Some(download_unreachable),
    },
    Command {
        path: "core install",
        alias: None,
        synopsis: "--url=<url> --title=<site-title> --admin_user=<username> [--admin_password=<password>] --admin_email=<email> [--locale=<locale>] [--skip-email]",
        params: CORE_INSTALL_PARAMS,
        run: Some(install),
    },
    Command {
        path: "core is-installed",
        alias: None,
        synopsis: "[--network]",
        params: &[],
        run: Some(is_installed),
    },
    Command {
        path: "core multisite-convert",
        alias: None,
        synopsis: "[--title=<network-title>] [--base=<url-path>] [--subdomains] [--skip-config]",
        params: &[],
        run: Some(multisite_convert),
    },
    Command {
        path: "core multisite-install",
        alias: None,
        synopsis: "[--url=<url>] [--base=<url-path>] [--subdomains] --title=<site-title> --admin_user=<username> [--admin_password=<password>] --admin_email=<email> [--skip-email] [--skip-config]",
        params: MULTISITE_INSTALL_PARAMS,
        run: Some(multisite_install),
    },
    Command {
        path: "core update",
        alias: None,
        synopsis: "[<zip>] [--minor] [--version=<version>] [--force] [--locale=<locale>] [--insecure]",
        params: &[],
        run: Some(update),
    },
    Command {
        path: "core update-db",
        alias: None,
        synopsis: "[--network] [--dry-run]",
        params: &[],
        run: Some(update_db),
    },
    Command {
        path: "core verify-checksums",
        alias: None,
        synopsis: "[--include-root] [--version=<version>] [--locale=<locale>] [--insecure]",
        params: &[],
        run: Some(verify_checksums_unreachable),
    },
    Command {
        path: "core version",
        alias: None,
        synopsis: "[--extra]",
        params: &[],
        run: Some(version),
    },
];

fn flag(assoc: &Assoc, name: &str) -> bool {
    assoc.get(name).is_some_and(|a| truthy(&arg_string(a)))
}

/// Core_Command::install. The site already booted (`is_blog_installed()` is
/// true), so WP-CLI prints the already-installed notice and exits 0.
fn install(cli: &mut Cli, _args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    cli.log(b"WPRS is already installed.");
    Ok(())
}

/// Core_Command::is_installed. The site booted, so is_blog_installed() is
/// true; wprs is single-site, so `--network` halts 1.
fn is_installed(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    if flag(assoc, "network") && !cli.ctx.is_multisite {
        return Err(Halt(1));
    }
    Ok(())
}

/// Core_Command::version, with templates/versions.mustache for `--extra`.
fn version(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    if !flag(assoc, "extra") {
        cli.line(WP_VERSION.as_bytes());
        return Ok(());
    }
    // preg_match( '/(\d)(\d+)-/', $tinymce_version ).
    let digits = TINYMCE_VERSION.split('-').next().unwrap_or("");
    let mce = if digits.len() >= 2 && digits.bytes().all(|b| b.is_ascii_digit()) {
        format!("{}.{} ({TINYMCE_VERSION})", &digits[..1], &digits[1..])
    } else {
        TINYMCE_VERSION.to_string()
    };
    super::format::out(
        format!(
            "WPRS version: 1.0.0 (WP compat {WP_VERSION})\nDatabase revision: {}\nTinyMCE version:   {mce}\nPackage language:  en_US\n",
            wprs_db::DB_VERSION
        )
        .as_bytes(),
    );
    Ok(())
}

/// Core_Command::update_db.
fn update_db(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    if flag(assoc, "network") {
        return Err(cli.error("This is not a multisite installation."));
    }
    let dry_run = flag(assoc, "dry-run");
    if dry_run {
        cli.log(b"Performing a dry run, with no database modification.");
    }
    // __get_option( 'db_version' ) reads directly from wp_options.
    let options_table = cli
        .ctx
        .database
        .table("options")
        .map_err(|_| super::unsupported("the options table name"))?;
    let rows = cli
        .ctx
        .query_rows(&format!(
            "SELECT option_value FROM {options_table} WHERE option_name = 'db_version' LIMIT 1"
        ))
        .map_err(|e| super::error(&format!("wprs: could not read db_version: {e}")))?;
    let current = rows
        .first()
        .and_then(|r| r.iter().find(|(k, _)| k == "option_value"))
        .and_then(|(_, v)| v.as_deref())
        .map(|b| Value::String(b.to_vec()).to_int())
        .unwrap_or(0);
    let target: i64 = wprs_db::DB_VERSION.parse().unwrap_or(0);
    if current != target {
        if dry_run {
            cli.success(&format!(
                "WPRS database will be upgraded from db version {current} to {target}."
            ));
            Ok(())
        } else {
            Err(super::unsupported(
                "running wp_upgrade() for an older db_version",
            ))
        }
    } else {
        cli.success(&format!(
            "WPRS database already at latest db version {target}."
        ));
        Ok(())
    }
}

fn download_unreachable(_: &mut Cli, _: &[String], _: &Assoc) -> Result<(), Halt> {
    unreachable!("wp core download runs before_wp_load")
}

/// Dispatch `@when before_wp_load` `wp core download`.
pub(super) fn try_run_before_wp_load(
    path: &str,
    globals: &Globals,
    args: &[String],
    assoc: &Assoc,
) -> Option<Result<(), Halt>> {
    match path {
        "core download" => Some(download(globals, args, assoc)),
        "core verify-checksums" => Some(verify_checksums(globals, assoc)),
        _ => None,
    }
}

fn verify_checksums_unreachable(_: &mut Cli, _: &[String], _: &Assoc) -> Result<(), Halt> {
    unreachable!("wp core verify-checksums runs before_wp_load")
}

/// Checksum_Core_Command::__invoke (offline install check; network fetch refuses explicitly).
fn verify_checksums(globals: &Globals, assoc: &Assoc) -> Result<(), Halt> {
    let has_version = assoc
        .get("version")
        .map(arg_string)
        .is_some_and(|v| !v.is_empty());
    if !has_version {
        let root = globals
            .path
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        if !root.join("wp-includes/version.php").is_file() {
            return Err(super::error(
                "This does not seem to be a WPRS install.\nPass --path=`path/to/site`.",
            ));
        }
    }
    Err(super::unsupported(
        "fetching core checksums from api.wordpress.org",
    ))
}

/// Core_Command::download (offline validation & existing-files checks).
fn download(globals: &Globals, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let download_dir = match assoc.get("path").map(arg_string).filter(|s| !s.is_empty()) {
        Some(p) => std::path::PathBuf::from(p),
        None => globals
            .path
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| std::path::PathBuf::from(".")),
    };
    let wordpress_present = [
        "wp-load.php",
        "wp-mail.php",
        "wp-cron.php",
        "wp-links-opml.php",
    ]
    .iter()
    .any(|f| download_dir.join(f).is_file());
    if wordpress_present && !flag(assoc, "force") {
        return Err(super::error("WPRS files seem to already be present here."));
    }
    let locale = assoc
        .get("locale")
        .map(arg_string)
        .unwrap_or_else(|| "en_US".to_string());
    let skip_content = flag(assoc, "skip-content");
    let extract = assoc
        .get("extract")
        .map(|a| truthy(&arg_string(a)))
        .unwrap_or(true);
    if skip_content && !extract {
        return Err(super::error(
            "Cannot use both --skip-content and --no-extract at the same time.",
        ));
    }
    let from_url = args.first().is_some_and(|s| !s.is_empty());
    if from_url {
        if assoc.get("version").is_some() {
            return Err(super::error(
                "Version option is not available for URL downloads.",
            ));
        }
        if skip_content || locale != "en_US" {
            return Err(super::error(
                "Skip content and locale options are not available for URL downloads.",
            ));
        }
    }
    Err(super::unsupported(
        "downloading WordPress core from the network",
    ))
}

/// Offline `wp_version_check( [], $force_check )`.
fn wp_version_check_offline(cli: &mut Cli, force_check: bool) -> Result<(), Halt> {
    wprs_runtime::admin::wp_version_check(&mut cli.ctx, force_check)
        .map_err(|e| super::error(&format!("wprs: {e}")))
}

/// Core_Command::check_update.
fn check_update(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let format = assoc
        .get("format")
        .map(arg_string)
        .unwrap_or_else(|| "table".to_string());
    wp_version_check_offline(cli, flag(assoc, "force-check"))?;
    if format != "table" {
        Formatter::new(assoc, &["version", "update_type", "package_url"])
            .display_items(cli, Vec::new())
    } else {
        cli.success("WPRS is at the latest version.");
        Ok(())
    }
}

/// Core_Command::update.
fn update(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    if let Some(pkg) = args.first().filter(|s| !s.is_empty()) {
        if !Path::new(pkg).is_file() && !pkg.starts_with("http://") && !pkg.starts_with("https://")
        {
            cli.log(b"Starting update...");
            super::init::schedule_temp_backup_cleanup(&mut cli.ctx)?;
            // Core_Upgrader::upgrade() acquires and releases `core_updater.lock`
            // via WP_Upgrader::create_lock() / release_lock().
            let now = wprs_auth::cookie::AuthContext::now(&cli.ctx);
            let locked = wprs_options::add(
                &mut cli.ctx,
                "core_updater.lock",
                Value::Int(now),
                &Value::Bool(false),
            )
            .map_err(|e| super::error(&format!("wprs: {e}")))?;
            if !locked {
                return Err(cli.error("Another update is currently in progress."));
            }
            cli.log(format!("Downloading update from {pkg}...").as_bytes());
            let _ = wprs_options::delete(&mut cli.ctx, "core_updater.lock")
                .map_err(|e| super::error(&format!("wprs: {e}")))?;
            return Err(cli.error(&format!(
                "Failed to get url '{pkg}': Only HTTP(S) requests are handled.."
            )));
        }
        return Err(super::unsupported("installing a core update package"));
    }
    let version = assoc
        .get("version")
        .map(arg_string)
        .filter(|s| !s.is_empty());
    match version.as_deref() {
        None => {
            wp_version_check_offline(cli, false)?;
            if flag(assoc, "minor") {
                cli.success("WPRS is at the latest minor release.");
            } else {
                cli.success("WPRS is up to date.");
            }
            Ok(())
        }
        Some(ver) => {
            let ver = if ver == "trunk" { "nightly" } else { ver };
            let needs_update = ver == "nightly"
                || flag(assoc, "force")
                || wprs_php::functions_php::php_version_compare(
                    WP_VERSION.as_bytes(),
                    ver.as_bytes(),
                ) == std::cmp::Ordering::Less;
            if needs_update && (ver != WP_VERSION || flag(assoc, "force")) {
                Err(super::unsupported(
                    "downloading a WordPress core update from wordpress.org",
                ))
            } else {
                cli.success("WPRS is up to date.");
                Ok(())
            }
        }
    }
}

fn option_string(cli: &mut Cli, name: &str) -> Result<String, Halt> {
    let v = wprs_options::get(&mut cli.ctx, name, None)
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    Ok(match v {
        Value::String(b) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    })
}

/// Core_Command::get_clean_basedomain().
fn clean_basedomain(cli: &mut Cli) -> Result<String, Halt> {
    let siteurl = option_string(cli, "siteurl")?;
    let rest = siteurl
        .strip_prefix("https://")
        .or_else(|| siteurl.strip_prefix("http://"))
        .unwrap_or(&siteurl);
    Ok(rest.split('/').next().unwrap_or("").to_string())
}

/// Core_Command::multisite_convert_().
fn multisite_convert_inner(
    cli: &mut Cli,
    title: &str,
    base: &str,
    subdomains: bool,
    skip_config: bool,
) -> Result<bool, Halt> {
    let domain = clean_basedomain(cli)?;
    if domain == "localhost" && subdomains {
        return Err(
            cli.error("Multisite with subdomains cannot be configured when domain is 'localhost'.")
        );
    }
    wprs_admin::upgrade_schema_extra::install_network(&mut cli.ctx)
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    let admin_email = option_string(cli, "admin_email")?;
    let default_theme = option_string(cli, "stylesheet")?;
    let default_theme = if default_theme.is_empty() {
        "twentytwentyfive".to_string()
    } else {
        default_theme
    };
    let result = wprs_admin::upgrade_schema_extra::populate_network(
        &mut cli.ctx,
        1,
        &domain,
        &admin_email,
        title,
        base,
        subdomains,
        0,
        "",
        "",
        &default_theme,
    )
    .map_err(|e| super::error(&format!("wprs: {e}")))?;

    match result {
        Value::Bool(true) => {
            cli.log(b"Set up multisite database tables.");
        }
        Value::Array(err) => {
            let codes = err
                .get(&wprs_php::Key::from_bytes(b"error_codes".to_vec()))
                .and_then(|v| match v {
                    Value::Array(a) => Some(
                        a.iter()
                            .filter_map(|(_, c)| match c {
                                Value::String(s) => Some(String::from_utf8_lossy(s).into_owned()),
                                _ => None,
                            })
                            .collect::<Vec<_>>(),
                    ),
                    _ => None,
                })
                .unwrap_or_default();
            if codes.iter().any(|c| c == "siteid_exists") {
                cli.log(b"The network already exists.");
                return Ok(false);
            }
            if codes.iter().any(|c| c == "no_wildcard_dns") {
                cli.warning("Wildcard DNS may not be configured correctly.");
            } else {
                return Err(cli.error(&format!("Could not populate network: {}", codes.join(", "))));
            }
        }
        _ => {}
    }

    let prev_quiet = cli.quiet;
    cli.quiet = true;
    let flush_res = super::rewrite::flush_rules(cli);
    cli.quiet = prev_quiet;
    flush_res?;

    // schema.php::populate_network(): clear Recovery Mode cron hook in Multisite.
    wprs_rest::cron_clear_hook(&mut cli.ctx, "recovery_mode_clean_expired_keys")
        .map_err(|e| super::error(&format!("wprs: {e}")))?;

    let _ = wprs_options::site::delete(&mut cli.ctx, "upload_space_check_disabled")
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    let _ = wprs_options::site::update(&mut cli.ctx, "upload_space_check_disabled", Value::Int(1))
        .map_err(|e| super::error(&format!("wprs: {e}")))?;

    let prefix = cli.ctx.database.prefix().to_string();
    let site_id = cli
        .ctx
        .query_rows(&format!("SELECT id FROM {prefix}site LIMIT 1"))
        .ok()
        .and_then(|rows| {
            rows.first()
                .and_then(|r| r.iter().find(|(k, _)| k == "id"))
                .and_then(|(_, v)| v.as_deref())
                .and_then(|b| std::str::from_utf8(b).ok())
                .and_then(|s| s.parse::<i64>().ok())
        })
        .unwrap_or(1);

    let subdomain_export = if subdomains { "true" } else { "false" };
    let ms_config = format!(
        "define( 'WP_ALLOW_MULTISITE', true );\n\
define( 'MULTISITE', true );\n\
define( 'SUBDOMAIN_INSTALL', {subdomain_export} );\n\
$base = '{base}';\n\
define( 'DOMAIN_CURRENT_SITE', '{domain}' );\n\
define( 'PATH_CURRENT_SITE', '{base}' );\n\
define( 'SITE_ID_CURRENT_SITE', {site_id} );\n\
define( 'BLOG_ID_CURRENT_SITE', 1 );"
    );

    if skip_config {
        cli.log(
            format!(
                "Addition of multisite constants to 'wp-config.php' skipped. You need to add them manually:\n{ms_config}"
            )
            .as_bytes(),
        );
    } else {
        let wp_config = cli.root.join("wp-config.php");
        let token = "/* That's all, stop editing!";
        let updated = std::fs::read_to_string(&wp_config)
            .ok()
            .and_then(|contents| {
                let (before, after) = contents.split_once(token)?;
                let next = format!("{before}\n\n{}\n\n{token}{after}", ms_config.trim());
                std::fs::write(&wp_config, next).ok().map(|()| true)
            })
            .unwrap_or(false);
        if updated {
            cli.log(b"Added multisite constants to 'wp-config.php'.");
        } else {
            cli.warning(&format!(
                "Multisite constants could not be written to 'wp-config.php'. You may need to add them manually:\n{ms_config}"
            ));
        }
    }
    Ok(true)
}

/// Core_Command::multisite_convert.
fn multisite_convert(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let title = match assoc.get("title").map(arg_string) {
        Some(t) => t,
        None => format!("{} Sites", option_string(cli, "blogname")?),
    };
    let base = assoc
        .get("base")
        .map(arg_string)
        .unwrap_or_else(|| "/".to_string());
    let subdomains = flag(assoc, "subdomains");
    let skip_config = flag(assoc, "skip-config");
    if multisite_convert_inner(cli, &title, &base, subdomains, skip_config)? {
        cli.success(
            "Network installed. Don't forget to set up rewrite rules (and a .htaccess file, if using Apache).",
        );
    }
    Ok(())
}

/// Core_Command::multisite_install.
fn multisite_install(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    cli.log(b"Single site database tables already present.");
    let raw_title = assoc.get("title").map(arg_string).unwrap_or_default();
    let title = format!("{raw_title} Sites");
    let base = assoc
        .get("base")
        .map(arg_string)
        .unwrap_or_else(|| "/".to_string());
    let subdomains = flag(assoc, "subdomains");
    let skip_config = flag(assoc, "skip-config");
    if multisite_convert_inner(cli, &title, &base, subdomains, skip_config)? {
        cli.success(
            "Network installed. Don't forget to set up rewrite rules (and a .htaccess file, if using Apache).",
        );
    }
    Ok(())
}
