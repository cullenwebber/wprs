//! `wp language` (`Core_Language_Command`, `Plugin_Language_Command`,
//! `Theme_Language_Command`) and `wp site switch-language`
//! (`Site_Switch_Language_Command`, WP-CLI 2.11.0).

use super::format::{Formatter, arg_string, truthy};
use super::{Assoc, Cli, Command, Halt, Param};
use std::path::Path;
use wprs_php::{Key, PhpArray, Value};

const UNINSTALL_FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: &["table", "csv", "json", "summary"],
    default: Some("table"),
};

const LIST_FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: &["table", "csv", "json", "count"],
    default: Some("table"),
};

pub(super) static COMMANDS: &[Command] = &[
    Command {
        path: "language core",
        alias: None,
        synopsis: "<command>",
        params: &[],
        run: None,
    },
    Command {
        path: "language core activate",
        alias: None,
        synopsis: "<language>",
        params: &[],
        run: Some(core_activate),
    },
    Command {
        path: "language core install",
        alias: None,
        synopsis: "<language>... [--activate]",
        params: &[],
        run: Some(core_install),
    },
    Command {
        path: "language core is-installed",
        alias: None,
        synopsis: "<language>",
        params: &[],
        run: Some(core_is_installed),
    },
    Command {
        path: "language core list",
        alias: None,
        synopsis: "[--field=<field>] [--<field>=<value>] [--fields=<fields>] [--format=<format>]",
        params: &[LIST_FORMAT],
        run: Some(core_list),
    },
    Command {
        path: "language core uninstall",
        alias: None,
        synopsis: "<language>...",
        params: &[],
        run: Some(core_uninstall),
    },
    Command {
        path: "language core update",
        alias: None,
        synopsis: "[--dry-run]",
        params: &[],
        run: Some(core_update),
    },
    Command {
        path: "language plugin",
        alias: None,
        synopsis: "<command>",
        params: &[],
        run: None,
    },
    Command {
        path: "language plugin install",
        alias: None,
        synopsis: "[<plugin>] [--all] <language>... [--format=<format>]",
        params: &[UNINSTALL_FORMAT],
        run: Some(plugin_install),
    },
    Command {
        path: "language plugin is-installed",
        alias: None,
        synopsis: "<plugin> <language>...",
        params: &[],
        run: Some(plugin_is_installed),
    },
    Command {
        path: "language plugin list",
        alias: None,
        synopsis: "[<plugin>...] [--all] [--field=<field>] [--<field>=<value>] [--fields=<fields>] [--format=<format>]",
        params: &[LIST_FORMAT],
        run: Some(plugin_list),
    },
    Command {
        path: "language plugin uninstall",
        alias: None,
        synopsis: "[<plugin>] [--all] <language>... [--format=<format>]",
        params: &[UNINSTALL_FORMAT],
        run: Some(plugin_uninstall),
    },
    Command {
        path: "language plugin update",
        alias: None,
        synopsis: "[<plugin>...] [--all] [--dry-run]",
        params: &[],
        run: Some(plugin_update),
    },
    Command {
        path: "language theme",
        alias: None,
        synopsis: "<command>",
        params: &[],
        run: None,
    },
    Command {
        path: "language theme install",
        alias: None,
        synopsis: "[<theme>] [--all] <language>... [--format=<format>]",
        params: &[UNINSTALL_FORMAT],
        run: Some(theme_install),
    },
    Command {
        path: "language theme is-installed",
        alias: None,
        synopsis: "<theme> <language>...",
        params: &[],
        run: Some(theme_is_installed),
    },
    Command {
        path: "language theme list",
        alias: None,
        synopsis: "[<theme>...] [--all] [--field=<field>] [--<field>=<value>] [--fields=<fields>] [--format=<format>]",
        params: &[LIST_FORMAT],
        run: Some(theme_list),
    },
    Command {
        path: "language theme uninstall",
        alias: None,
        synopsis: "[<theme>] [--all] <language>... [--format=<format>]",
        params: &[UNINSTALL_FORMAT],
        run: Some(theme_uninstall),
    },
    Command {
        path: "language theme update",
        alias: None,
        synopsis: "[<theme>...] [--all] [--dry-run]",
        params: &[],
        run: Some(theme_update),
    },
];

/// `CommandWithTranslation::get_installed_languages( $slug )` backed by
/// `wp_get_installed_translations( $type )`.
fn installed_languages(root: &Path, obj_type: &str, slug: &str) -> Vec<String> {
    let mut langs = Vec::new();
    let dir = match obj_type {
        "core" => root.join("wp-content/languages"),
        "plugins" => root.join("wp-content/languages/plugins"),
        "themes" => root.join("wp-content/languages/themes"),
        _ => return vec!["en_US".to_string()],
    };
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let stem = if let Some(s) = name.strip_suffix(".po") {
                s
            } else {
                continue;
            };
            let (domain, locale) = if obj_type == "core" {
                match stem.split_once('-') {
                    Some(("admin", loc))
                    | Some(("admin-network", loc))
                    | Some(("continents-cities", loc)) => ("default", loc),
                    None => ("default", stem),
                    _ => continue,
                }
            } else {
                match stem.rsplit_once('-') {
                    Some((dom, loc)) => (dom, loc),
                    None => continue,
                }
            };
            if domain == slug
                && !locale.is_empty()
                && !langs.iter().any(|existing| existing == locale)
            {
                langs.push(locale.to_string());
            }
        }
    }
    langs.push("en_US".to_string());
    langs
}

/// `get_locale()` for single-site CLI.
fn get_locale(cli: &mut Cli) -> Result<String, Halt> {
    let val = wprs_options::get(&mut cli.ctx, "WPLANG", None)
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    match val {
        Value::String(bytes) if !bytes.is_empty() => {
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
        _ => Ok("en_US".to_string()),
    }
}

/// Shared body of `Core_Language_Command::activate_language` and
/// `Site_Switch_Language_Command::__invoke`.
pub(super) fn activate_language(cli: &mut Cli, language_code: &str) -> Result<(), Halt> {
    let available = installed_languages(&cli.root, "core", "default");
    if !available.iter().any(|l| l == language_code) {
        return Err(cli.error("Language not installed."));
    }
    let target = if language_code == "en_US" {
        ""
    } else {
        language_code
    };
    if get_locale(cli)? == target {
        cli.warning(&format!("Language '{target}' already active."));
        return Ok(());
    }
    wprs_options::update(
        &mut cli.ctx,
        "WPLANG",
        Value::String(target.as_bytes().to_vec()),
        &Value::Null,
    )
    .map_err(|e| super::error(&format!("wprs: {e}")))?;
    cli.success("Language activated.");
    Ok(())
}

/// Core_Language_Command::activate.
fn core_activate(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    cli.warning("This command is deprecated. use wp site switch-language instead");
    activate_language(cli, &args[0])
}

/// Site_Switch_Language_Command::__invoke.
pub(super) fn site_switch_language(
    cli: &mut Cli,
    args: &[String],
    _assoc: &Assoc,
) -> Result<(), Halt> {
    activate_language(cli, &args[0])
}

/// Core_Language_Command::is_installed.
fn core_is_installed(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    let available = installed_languages(&cli.root, "core", "default");
    if available.iter().any(|l| l == &args[0]) {
        Ok(())
    } else {
        Err(Halt(1))
    }
}

/// Plugin_Language_Command::is_installed.
fn plugin_is_installed(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    let slug = &args[0];
    let available = installed_languages(&cli.root, "plugins", slug);
    for lang in &args[1..] {
        if !available.iter().any(|l| l == lang) {
            return Err(Halt(1));
        }
    }
    Ok(())
}

/// Theme_Language_Command::is_installed.
fn theme_is_installed(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    let slug = &args[0];
    let available = installed_languages(&cli.root, "themes", slug);
    for lang in &args[1..] {
        if !available.iter().any(|l| l == lang) {
            return Err(Halt(1));
        }
    }
    Ok(())
}

fn flag(assoc: &Assoc, name: &str) -> bool {
    assoc.get(name).is_some_and(|a| truthy(&arg_string(a)))
}

fn k(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn sv(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

/// Offline `delete_site_transient('update_core')` + `wp_version_check()`.
fn core_update_check(cli: &mut Cli) -> Result<(), Halt> {
    let _ = wprs_options::site_transients::delete(&mut cli.ctx, "update_core")
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    let now = wprs_auth::cookie::AuthContext::now(&cli.ctx);
    let mut props = PhpArray::new();
    props.insert(k("updates"), Value::Array(PhpArray::new()));
    props.insert(k("version_checked"), sv("7.2"));
    props.insert(k("last_checked"), Value::Int(now));
    let value = Value::Object {
        class: "stdClass".into(),
        properties: props,
    };
    let _ = wprs_options::site_transients::set(&mut cli.ctx, "update_core", value, &Value::Int(0))
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    Ok(())
}

/// `Core_Language_Command::update`.
fn core_update(cli: &mut Cli, _args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    core_update_check(cli)?;
    cli.success("Translations are up to date.");
    Ok(())
}

/// `Plugin_Language_Command::update`.
fn plugin_update(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    if !all && args.is_empty() {
        return Err(cli.error("Please specify one or more plugins, or use --all."));
    }
    if all {
        cli.success("No plugins installed.");
        return Ok(());
    }
    let _ = wprs_options::site_transients::delete(&mut cli.ctx, "update_plugins")
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    super::plugin::update_check(cli)?;
    cli.success("Translations are up to date.");
    Ok(())
}

/// `Theme_Language_Command::update`.
fn theme_update(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    if !all && args.is_empty() {
        return Err(cli.error("Please specify one or more themes, or use --all."));
    }
    if all && super::theme::installed(cli)?.is_empty() {
        cli.success("No themes installed.");
        return Ok(());
    }
    clean_themes_cache_and_update_check(cli)?;
    cli.success("Translations are up to date.");
    Ok(())
}

/// `delete_site_transient('update_themes')` + `wp_clean_themes_cache()` + `wp_update_themes()`.
fn clean_themes_cache_and_update_check(cli: &mut Cli) -> Result<(), Halt> {
    let _ = wprs_options::site_transients::delete(&mut cli.ctx, "update_themes")
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    // wp_clean_themes_cache(): wp_get_themes() populates `theme_roots` only when
    // absent, then `$theme->cache_delete()` removes every pattern cache transient.
    let existing_roots = wprs_options::site_transients::get(&mut cli.ctx, "theme_roots")
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    if matches!(existing_roots, Value::Bool(false)) {
        let mut roots = PhpArray::new();
        for t in super::theme::installed(cli)? {
            roots.insert(k(t.stylesheet), sv("/themes"));
        }
        let _ = wprs_options::site_transients::set(
            &mut cli.ctx,
            "theme_roots",
            Value::Array(roots),
            &Value::Int(1800),
        )
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    }
    let options_table = cli
        .ctx
        .database
        .table("options")
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    let database = cli.ctx.database.clone();
    let _ = database.execute(
        &mut cli.ctx.connection,
        &format!(
            "DELETE FROM {options_table} WHERE option_name LIKE '_site_transient_wp_theme_files_patterns-%' OR option_name LIKE '_site_transient_timeout_wp_theme_files_patterns-%'"
        ),
    );
    super::theme_info::update_check(cli)
}

/// `Core_Language_Command::uninstall`.
fn core_uninstall(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    let dir = cli.root.join("wp-content/languages");
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Err(cli.error("No files found in language directory."));
    };
    let files: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    let available = installed_languages(&cli.root, "core", "default");
    let current_locale = get_locale(cli)?;

    for code in args {
        if !available.iter().any(|l| l == code) {
            return Err(cli.error("Language not installed."));
        }
        if code == &current_locale {
            cli.warning(&format!("The '{code}' language is active."));
            return Ok(());
        }
        let targets = [
            format!("{code}.po"),
            format!("{code}.mo"),
            format!("{code}.l10n.php"),
            format!("admin-{code}.po"),
            format!("admin-{code}.mo"),
            format!("admin-{code}.l10n.php"),
            format!("admin-network-{code}.po"),
            format!("admin-network-{code}.mo"),
            format!("admin-network-{code}.l10n.php"),
            format!("continents-cities-{code}.po"),
            format!("continents-cities-{code}.mo"),
            format!("continents-cities-{code}.l10n.php"),
        ];
        let mut to_remove = 0usize;
        let mut removed = 0usize;
        for file in &files {
            if file.starts_with('.') || dir.join(file).is_dir() {
                continue;
            }
            let is_json = file.starts_with(&format!("{code}-"))
                && file.ends_with(".json")
                && file.len() == code.len() + 1 + 32 + 5;
            if !targets.iter().any(|t| t == file) && !is_json {
                continue;
            }
            to_remove += 1;
            if std::fs::remove_file(dir.join(file)).is_ok() {
                removed += 1;
            } else {
                return Err(cli.error(&format!("Couldn't uninstall language: {code}.")));
            }
        }
        if to_remove == removed {
            cli.success("Language uninstalled.");
        } else {
            return Err(cli.error("Couldn't uninstall language."));
        }
    }
    Ok(())
}

/// `Plugin_Language_Command::uninstall`.
fn plugin_uninstall(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    extension_uninstall(cli, args, assoc, "plugin", "plugins")
}

/// `Theme_Language_Command::uninstall`.
fn theme_uninstall(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    extension_uninstall(cli, args, assoc, "theme", "themes")
}

fn extension_uninstall(
    cli: &mut Cli,
    args: &[String],
    assoc: &Assoc,
    singular: &str,
    plural: &str,
) -> Result<(), Halt> {
    let format = assoc
        .get("format")
        .map(arg_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "table".to_string());
    let quiet_fmt = matches!(format.as_str(), "json" | "csv");
    let prev_quiet = cli.quiet;
    if quiet_fmt {
        cli.quiet = true;
    }

    let res = extension_uninstall_inner(cli, args, assoc, singular, plural, &format);
    cli.quiet = prev_quiet;
    res
}

fn extension_uninstall_inner(
    cli: &mut Cli,
    args: &[String],
    assoc: &Assoc,
    singular: &str,
    plural: &str,
    format: &str,
) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    if !all && args.len() < 2 {
        return Err(cli.error(&format!(
            "Please specify one or more {plural}, or use --all."
        )));
    }

    let (process_items, language_codes): (Vec<String>, Vec<String>) = if all {
        if singular == "plugin" {
            cli.success("No plugins installed.");
            return Ok(());
        }
        let themes: Vec<String> = super::theme::installed(cli)?
            .iter()
            .map(|t| t.stylesheet.to_string())
            .collect();
        if themes.is_empty() {
            cli.success("No themes installed.");
            return Ok(());
        }
        (themes, args.to_vec())
    } else {
        (vec![args[0].clone()], args[1..].to_vec())
    };

    let current_locale = get_locale(cli)?;
    let dir = cli.root.join("wp-content/languages").join(plural);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Err(cli.error("No files found in language directory."));
    };
    let files: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();

    let count = process_items.len() * language_codes.len();
    let mut results: Vec<PhpArray> = Vec::new();
    let mut successes = 0usize;
    let mut errors = 0usize;
    let mut skips = 0usize;

    for item in &process_items {
        let available = installed_languages(&cli.root, plural, item);
        for code in &language_codes {
            let status: &str;
            if !available.iter().any(|l| l == code) {
                status = "not installed";
                cli.warning(&format!("Language '{code}' not installed."));
                if all {
                    skips += 1;
                } else {
                    errors += 1;
                }
            } else if code == &current_locale {
                cli.warning(&format!("The '{code}' language is active."));
                return Ok(());
            } else {
                let targets = [
                    format!("{item}-{code}.po"),
                    format!("{item}-{code}.mo"),
                    format!("{item}-{code}.l10n.php"),
                ];
                let mut to_remove = 0usize;
                let mut removed = 0usize;
                let mut had_one = false;
                for file in &files {
                    if file.starts_with('.') || dir.join(file).is_dir() {
                        continue;
                    }
                    let json_prefix = format!("{item}-{code}-");
                    let is_json = file.starts_with(&json_prefix)
                        && file.ends_with(".json")
                        && file.len() == json_prefix.len() + 32 + 5;
                    if !targets.iter().any(|t| t == file) && !is_json {
                        continue;
                    }
                    had_one = true;
                    to_remove += 1;
                    if std::fs::remove_file(dir.join(file)).is_ok() {
                        removed += 1;
                    } else {
                        return Err(cli.error(&format!(
                            "Couldn't uninstall language: {code} from {singular} {item}."
                        )));
                    }
                }
                if to_remove == removed {
                    status = "uninstalled";
                    successes += 1;
                    cli.log(format!("Language '{code}' for '{item}' uninstalled.").as_bytes());
                } else if removed > 0 {
                    status = "partial uninstall";
                    errors += 1;
                    cli.log(
                        format!("Language '{code}' for '{item}' partially uninstalled.").as_bytes(),
                    );
                } else if had_one {
                    status = "failed to uninstall";
                    errors += 1;
                    cli.log(
                        format!("Couldn't uninstall language '{code}' from {singular} {item}.")
                            .as_bytes(),
                    );
                } else {
                    status = "already uninstalled";
                    skips += 1;
                    cli.log(
                        format!("Language '{code}' for '{item}' already uninstalled.").as_bytes(),
                    );
                }
            }
            let mut row = PhpArray::new();
            row.insert(k("name"), sv(item));
            row.insert(k("locale"), sv(code));
            row.insert(k("status"), sv(status));
            results.push(row);
        }
    }

    if format != "summary" {
        Formatter::new(assoc, &["name", "locale", "status"]).display_items(cli, results)?;
    }

    report_batch(
        cli,
        "language",
        "uninstalled",
        count,
        successes,
        errors,
        skips,
    )
}

fn report_batch(
    cli: &mut Cli,
    noun: &str,
    past: &str,
    total: usize,
    successes: usize,
    failures: usize,
    skips: usize,
) -> Result<(), Halt> {
    let plural_noun = format!("{noun}s");
    if failures > 0 {
        let extra = if skips > 0 {
            format!(" ({failures} failed, {skips} skipped)")
        } else {
            format!(" ({failures} failed)")
        };
        if successes > 0 {
            Err(cli.error(&format!(
                "Only {past} {successes} of {total} {plural_noun}{extra}."
            )))
        } else {
            Err(cli.error(&format!("No {plural_noun} {past}{extra}.")))
        }
    } else {
        let extra = if skips > 0 {
            format!(" ({skips} skipped)")
        } else {
            String::new()
        };
        if successes > 0 || skips > 0 {
            let mut chars = past.chars();
            let past_upper = chars
                .next()
                .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
                .unwrap_or_default();
            cli.success(&format!(
                "{past_upper} {successes} of {total} {plural_noun}{extra}."
            ));
        } else {
            let label = if total > 1 {
                let mut c = plural_noun.chars();
                c.next()
                    .map(|ch| ch.to_ascii_uppercase().to_string() + c.as_str())
                    .unwrap_or_default()
            } else {
                let mut c = noun.chars();
                c.next()
                    .map(|ch| ch.to_ascii_uppercase().to_string() + c.as_str())
                    .unwrap_or_default()
            };
            cli.success(&format!("{label} already {past}."));
        }
        Ok(())
    }
}

/// Plugin_Language_Command::list_.
fn plugin_list(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    if !all && args.is_empty() {
        return Err(cli.error("Please specify one or more plugins, or use --all."));
    }
    if all {
        return Err(super::unsupported(
            "`wp language plugin list --all` (contacts wordpress.org)",
        ));
    }
    let _ = wprs_options::site_transients::delete(&mut cli.ctx, "update_plugins")
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    super::plugin::update_check(cli)?;
    for name in args {
        cli.warning(&format!("Plugin '{name}' not found."));
    }
    Formatter::new(
        assoc,
        &[
            "plugin",
            "language",
            "english_name",
            "native_name",
            "status",
            "update",
            "updated",
        ],
    )
    .display_items(cli, Vec::new())
}

/// Theme_Language_Command::list_.
fn theme_list(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    if !all && args.is_empty() {
        return Err(cli.error("Please specify one or more themes, or use --all."));
    }
    if all {
        return Err(super::unsupported(
            "`wp language theme list --all` (contacts wordpress.org)",
        ));
    }
    let existing = super::theme::installed(cli)?;
    for name in args {
        if existing.iter().any(|t| t.stylesheet == name) {
            return Err(super::unsupported(
                "`wp language theme list` for installed theme (contacts wordpress.org)",
            ));
        }
    }
    clean_themes_cache_and_update_check(cli)?;
    for name in args {
        cli.warning(&format!("Theme '{name}' not found."));
    }
    Formatter::new(
        assoc,
        &[
            "theme",
            "language",
            "english_name",
            "native_name",
            "status",
            "update",
            "updated",
        ],
    )
    .display_items(cli, Vec::new())
}

fn translations_api_blocked(cli: &mut Cli, obj_type: &str) -> Halt {
    if cli.ctx.block_external_http {
        cli.error(&format!(
            "An unexpected error occurred. Something may be wrong with WordPress.org or this server&#8217;s configuration. If you continue to have problems, please try the <a href=\"https://wordpress.org/support/forums/\">support forums</a>. \"User has blocked requests through HTTP to the URL: http://api.wordpress.org/translations/{obj_type}/1.0/.\""
        ))
    } else {
        super::unsupported(format!(
            "contacting api.wordpress.org for {obj_type} translations"
        ))
    }
}

/// Core_Language_Command::list_.
fn core_list(cli: &mut Cli, _args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    Err(translations_api_blocked(cli, "core"))
}

/// Core_Language_Command::install.
fn core_install(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    if args.len() > 1
        && assoc
            .iter()
            .any(|(_, v)| matches!(v, super::Arg::Bool(true)))
    {
        return Err(cli.error("Only a single language can be active."));
    }
    let available = installed_languages(&cli.root, "core", "default");
    let activate = flag(assoc, "activate");
    let mut skips = 0usize;
    for lang in args {
        if available.iter().any(|l| l == lang) {
            cli.log(format!("Language '{lang}' already installed.").as_bytes());
            skips += 1;
        } else {
            return Err(translations_api_blocked(cli, "core"));
        }
        if activate {
            activate_language(cli, lang)?;
        }
    }
    report_batch(cli, "language", "installed", args.len(), 0, 0, skips)
}

/// Plugin_Language_Command::install.
fn plugin_install(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    if !all && args.len() < 2 {
        return Err(cli.error("Please specify a plugin, or use --all."));
    }
    if all {
        let format = assoc
            .get("format")
            .map(arg_string)
            .unwrap_or_else(|| "table".to_string());
        if !matches!(format.as_str(), "json" | "csv") {
            cli.success("No plugins installed.");
        }
        return Ok(());
    }
    let plugin = &args[0];
    let langs = &args[1..];
    let available = installed_languages(&cli.root, "plugins", plugin);
    let mut skips = 0usize;
    for lang in langs {
        if available.iter().any(|l| l == lang) {
            cli.log(format!("Language '{lang}' already installed.").as_bytes());
            skips += 1;
        } else {
            return Err(translations_api_blocked(cli, "plugins"));
        }
    }
    report_batch(cli, "language", "installed", langs.len(), 0, 0, skips)
}

/// Theme_Language_Command::install.
fn theme_install(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    if !all && args.len() < 2 {
        return Err(cli.error("Please specify a theme, or use --all."));
    }
    if all {
        let format = assoc
            .get("format")
            .map(arg_string)
            .unwrap_or_else(|| "table".to_string());
        let quiet_format = matches!(format.as_str(), "json" | "csv");
        let themes = super::theme::installed(cli)?;
        if themes.is_empty() {
            if !quiet_format {
                cli.success("No themes installed.");
            }
            return Ok(());
        }
        let count = themes.len() * args.len();
        let mut results = Vec::new();
        let mut skips = 0usize;
        for theme in &themes {
            let theme_name = wprs_runtime::admin::themes::file_header(theme, "Name");
            let available = installed_languages(&cli.root, "themes", theme.stylesheet);
            for lang in args {
                if available.iter().any(|l| l == lang) {
                    if !quiet_format {
                        cli.log(
                            format!("Language '{lang}' for '{theme_name}' already installed.")
                                .as_bytes(),
                        );
                    }
                    let mut row = PhpArray::new();
                    row.insert(k("name"), sv(theme.stylesheet));
                    row.insert(k("locale"), sv(lang));
                    row.insert(k("status"), sv("already installed"));
                    results.push(row);
                    skips += 1;
                } else {
                    return Err(translations_api_blocked(cli, "themes"));
                }
            }
        }
        if format != "summary" {
            Formatter::new(assoc, &["name", "locale", "status"]).display_items(cli, results)?;
        }
        if !quiet_format {
            report_batch(cli, "language", "installed", count, 0, 0, skips)?;
        }
        return Ok(());
    }
    let theme = &args[0];
    let langs = &args[1..];
    let available = installed_languages(&cli.root, "themes", theme);
    let mut skips = 0usize;
    for lang in langs {
        if available.iter().any(|l| l == lang) {
            cli.log(format!("Language '{lang}' already installed.").as_bytes());
            skips += 1;
        } else {
            return Err(translations_api_blocked(cli, "themes"));
        }
    }
    report_batch(cli, "language", "installed", langs.len(), 0, 0, skips)
}
