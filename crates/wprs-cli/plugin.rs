//! `wp plugin` (wp-cli/extension-command Plugin_Command, WP-CLI 2.11.0).
//!
//! wprs runs no PHP plugins and compiles none in (SPEC §2.3, §7.4), so
//! get_plugins() is empty and WP_CLI\Fetchers\Plugin finds nothing: every
//! command that names a plugin takes WP-CLI's not-found path, and `--all`
//! selects no plugins. Leaves that list must-use plugins, print the plugin
//! directory or reach WordPress.org (`run: None`, or the refusals below)
//! fail explicitly.

use super::format::{Formatter, arg_string, truthy};
use super::{Assoc, Cli, Command, Halt, Param};

const FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: &["table", "csv", "json", "yaml"],
    default: Some("table"),
};

const LIST_FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: &["table", "csv", "count", "json", "yaml"],
    default: Some("table"),
};

const LIST_STATUS: Param = Param {
    name: "status",
    desc: "Filter the output by plugin status.",
    options: &["active", "active-network", "dropin", "inactive", "must-use"],
    default: None,
};

const AUTO_UPDATES_STATUS_FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: &["table", "csv", "json", "yaml", "count"],
    default: Some("table"),
};

const UPDATE_FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: &["table", "csv", "json", "summary"],
    default: Some("table"),
};

const VERIFY_FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a specific format.",
    options: &["table", "json", "csv", "yaml", "count"],
    default: Some("table"),
};

const PLUGIN_OBJ_FIELDS: &[&str] = &[
    "name",
    "status",
    "update",
    "version",
    "update_version",
    "auto_update",
];

pub(super) static COMMANDS: &[Command] = &[
    Command {
        path: "plugin activate",
        alias: None,
        synopsis: "[<plugin>...] [--all] [--exclude=<name>] [--network]",
        params: &[],
        run: Some(activate),
    },
    Command {
        path: "plugin auto-updates",
        alias: None,
        synopsis: "<command>",
        params: &[],
        run: None,
    },
    Command {
        path: "plugin auto-updates disable",
        alias: None,
        synopsis: "[<plugin>...] [--all] [--enabled-only]",
        params: &[],
        run: Some(auto_updates_disable),
    },
    Command {
        path: "plugin auto-updates enable",
        alias: None,
        synopsis: "[<plugin>...] [--all] [--disabled-only]",
        params: &[],
        run: Some(auto_updates_enable),
    },
    Command {
        path: "plugin auto-updates status",
        alias: None,
        synopsis: "[<plugin>...] [--all] [--enabled-only] [--disabled-only] [--field=<field>] [--format=<format>]",
        params: &[AUTO_UPDATES_STATUS_FORMAT],
        run: Some(auto_updates_status),
    },
    Command {
        path: "plugin deactivate",
        alias: None,
        synopsis: "[<plugin>...] [--uninstall] [--all] [--exclude=<name>] [--network]",
        params: &[],
        run: Some(deactivate),
    },
    Command {
        path: "plugin delete",
        alias: None,
        synopsis: "[<plugin>...] [--all] [--exclude=<name>]",
        params: &[],
        run: Some(delete),
    },
    Command {
        path: "plugin get",
        alias: None,
        synopsis: "<plugin> [--field=<field>] [--fields=<fields>] [--format=<format>]",
        params: &[FORMAT],
        run: Some(get),
    },
    Command {
        path: "plugin install",
        alias: None,
        synopsis: "<plugin|zip|url>... [--version=<version>] [--force] [--activate] [--activate-network] [--insecure]",
        params: &[],
        run: Some(install),
    },
    Command {
        path: "plugin is-active",
        alias: None,
        synopsis: "<plugin> [--network]",
        params: &[],
        run: Some(is_active),
    },
    Command {
        path: "plugin is-installed",
        alias: None,
        synopsis: "<plugin>",
        params: &[],
        run: Some(is_installed),
    },
    Command {
        path: "plugin list",
        alias: None,
        synopsis: "[--<field>=<value>] [--field=<field>] [--fields=<fields>] [--format=<format>] [--status=<status>] [--skip-update-check] [--recently-active]",
        params: &[LIST_FORMAT, LIST_STATUS],
        run: Some(list),
    },
    Command {
        path: "plugin path",
        alias: None,
        synopsis: "[<plugin>] [--dir]",
        params: &[],
        run: Some(path),
    },
    Command {
        path: "plugin search",
        alias: None,
        synopsis: "<search> [--page=<page>] [--per-page=<per-page>] [--field=<field>] [--fields=<fields>] [--format=<format>]",
        params: &[LIST_FORMAT],
        run: Some(search),
    },
    Command {
        path: "plugin status",
        alias: None,
        synopsis: "[<plugin>]",
        params: &[],
        run: Some(status),
    },
    Command {
        path: "plugin toggle",
        alias: None,
        synopsis: "<plugin>... [--network]",
        params: &[],
        run: Some(toggle),
    },
    Command {
        path: "plugin uninstall",
        alias: None,
        synopsis: "[<plugin>...] [--deactivate] [--skip-delete] [--all] [--exclude=<name>]",
        params: &[],
        run: Some(uninstall),
    },
    Command {
        path: "plugin update",
        alias: None,
        synopsis: "[<plugin>...] [--all] [--exclude=<name>] [--minor] [--patch] [--format=<format>] [--version=<version>] [--dry-run] [--insecure]",
        params: &[UPDATE_FORMAT],
        run: Some(update),
    },
    Command {
        path: "plugin verify-checksums",
        alias: None,
        synopsis: "[<plugin>...] [--all] [--strict] [--version=<version>] [--format=<format>] [--insecure] [--exclude=<name>]",
        params: &[VERIFY_FORMAT],
        run: Some(verify_checksums),
    },
];

fn flag(assoc: &Assoc, name: &str) -> bool {
    assoc.get(name).is_some_and(|a| truthy(&arg_string(a)))
}

/// CommandWithUpgrade::check_optional_args_and_all(): `--all` selects
/// every installed plugin (none; `--exclude` filters nothing), and an
/// empty selection is an error without `--all`, a success with it.
/// Returns the plugin names to act on, or None when the command is done.
fn optional_args_and_all(
    cli: &mut Cli,
    args: &[String],
    assoc: &Assoc,
    past_tense: &str,
) -> Result<Option<Vec<String>>, Halt> {
    let args: Vec<String> = if flag(assoc, "all") {
        Vec::new()
    } else {
        args.to_vec()
    };
    if args.is_empty() {
        if !flag(assoc, "all") {
            return Err(cli.error("Please specify one or more plugins, or use --all."));
        }
        cli.success(&format!("No plugins {past_tense}."));
        return Ok(None);
    }
    Ok(Some(args))
}

/// wp_update_plugins() offline (the CommandWithUpgrade `upgrade_refresh`
/// that `status` runs first): no plugin is installed, so `checked` is empty
/// and a due check only stamps last_checked, as when the request fails.
pub(super) fn update_check(cli: &mut Cli) -> Result<(), Halt> {
    wprs_runtime::admin::require_unhooked(&mut cli.ctx, "plugins_update_check_locales")
        .map_err(super::theme::admin_error)?;
    wprs_runtime::admin::themes::offline_update_check(
        &mut cli.ctx,
        "update_plugins",
        12 * 3600,
        &[],
    )
    .map_err(super::theme::admin_error)
}

/// WP_CLI\Fetchers\Base::get_many(): warns for every name it cannot find.
/// No plugin is installed, so it finds none.
fn get_many(cli: &mut Cli, args: &[String]) {
    for name in args {
        cli.warning(&format!("The '{name}' plugin could not be found."));
    }
}

/// WP_CLI\Utils\report_batch_operation_results() with no successes: every
/// name failed.
fn report_none(cli: &mut Cli, past_tense: &str) -> Halt {
    cli.error(&format!("No plugins {past_tense}."))
}

/// WP_CLI\Fetchers\Base::get_check() for a plugin that is not installed.
fn not_found(cli: &mut Cli, name: &str) -> Halt {
    cli.error(&format!("The '{name}' plugin could not be found."))
}

fn cli_installed_plugins(cli: &Cli) -> Vec<wprs_sdk::PluginMeta> {
    let dir = cli.root.join("wp-content/plugins");
    let mut out: Vec<wprs_sdk::PluginMeta> = if dir.is_dir() {
        cli.ctx
            .plugins
            .list()
            .into_iter()
            .filter(|meta| dir.join(&meta.file).exists() || dir.join(&meta.slug).exists())
            .collect()
    } else {
        Vec::new()
    };
    for meta in wprs_runtime::dropin::installed_dropin_plugin_metas() {
        if !out
            .iter()
            .any(|existing| existing.file == meta.file || existing.slug == meta.slug)
        {
            out.push(meta);
        }
    }
    out
}

fn cli_plugin_short_name(meta: &wprs_sdk::PluginMeta) -> String {
    if let Some((dir, _)) = meta.file.split_once('/') {
        dir.to_owned()
    } else {
        meta.file
            .strip_suffix(".php")
            .unwrap_or(&meta.file)
            .to_owned()
    }
}

fn find_installed_plugin(cli: &Cli, name: &str) -> Option<wprs_sdk::PluginMeta> {
    cli_installed_plugins(cli)
        .into_iter()
        .find(|meta| meta.file == name || meta.slug == name || cli_plugin_short_name(meta) == name)
}

fn read_active_plugins(cli: &mut Cli) -> Vec<String> {
    let Ok(wprs_php::Value::Array(arr)) = wprs_options::get(&mut cli.ctx, "active_plugins", None)
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|(_, v)| match v {
            wprs_php::Value::String(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        })
        .collect()
}

fn write_active_plugins(cli: &mut Cli, mut active: Vec<String>) -> Result<(), Halt> {
    active.sort();
    active.dedup();
    let mut arr = wprs_php::PhpArray::new();
    for (i, file) in active.into_iter().enumerate() {
        arr.insert(
            wprs_php::Key::Int(i as i64),
            wprs_php::Value::String(file.into_bytes()),
        );
    }
    wprs_options::update(
        &mut cli.ctx,
        "active_plugins",
        wprs_php::Value::Array(arr),
        &wprs_php::Value::Bool(false),
    )
    .map_err(|e| cli.error(&e.to_string()))?;
    Ok(())
}

/// Plugin_Command::activate.
fn activate(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let verb = if flag(assoc, "network") {
        "network activated"
    } else {
        "activated"
    };
    let installed = cli_installed_plugins(cli);
    if installed.is_empty() {
        let Some(args) = optional_args_and_all(cli, args, assoc, "activated")? else {
            return Ok(());
        };
        get_many(cli, &args);
        return Err(report_none(cli, verb));
    }
    let targets: Vec<String> = if flag(assoc, "all") {
        installed.iter().map(cli_plugin_short_name).collect()
    } else if args.is_empty() {
        return Err(cli.error("Please specify one or more plugins, or use --all."));
    } else {
        args.to_vec()
    };
    let mut active = read_active_plugins(cli);
    let mut activated = 0usize;
    let mut errors = 0usize;
    for name in &targets {
        if let Some(meta) = find_installed_plugin(cli, name) {
            let short = cli_plugin_short_name(&meta);
            if active.iter().any(|f| f == &meta.file) {
                cli.log(format!("Plugin '{short}' is already active.").as_bytes());
            } else {
                active.push(meta.file.clone());
                if wprs_runtime::dropin::is_dropin_plugin(&meta.file) {
                    let _ = wprs_runtime::dropin::activate_dropin_plugin(&mut cli.ctx, &meta.file);
                } else {
                    let registry = std::sync::Arc::clone(&cli.ctx.plugins);
                    let _ = registry.activate(&meta.file, &mut cli.ctx);
                }
                cli.log(format!("Plugin '{short}' activated.").as_bytes());
                activated += 1;
            }
        } else {
            cli.warning(&format!("The '{name}' plugin could not be found."));
            errors += 1;
        }
    }
    if activated > 0 {
        write_active_plugins(cli, active)?;
        let noun = if activated == 1 { "plugin" } else { "plugins" };
        cli.success(&format!(
            "Activated {activated} of {} {noun}.",
            targets.len()
        ));
        Ok(())
    } else if errors > 0 {
        Err(report_none(cli, verb))
    } else {
        cli.success("Plugin already activated.");
        Ok(())
    }
}

/// Plugin_Command::deactivate.
fn deactivate(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let verb = if flag(assoc, "network") {
        "network deactivated"
    } else {
        "deactivated"
    };
    let installed = cli_installed_plugins(cli);
    if installed.is_empty() {
        let Some(args) = optional_args_and_all(cli, args, assoc, "deactivated")? else {
            return Ok(());
        };
        get_many(cli, &args);
        return Err(report_none(cli, verb));
    }
    let targets: Vec<String> = if flag(assoc, "all") {
        installed.iter().map(cli_plugin_short_name).collect()
    } else if args.is_empty() {
        return Err(cli.error("Please specify one or more plugins, or use --all."));
    } else {
        args.to_vec()
    };
    let mut active = read_active_plugins(cli);
    let mut deactivated = 0usize;
    let mut errors = 0usize;
    for name in &targets {
        if let Some(meta) = find_installed_plugin(cli, name) {
            let short = cli_plugin_short_name(&meta);
            let before = active.len();
            active.retain(|f| f != &meta.file);
            if active.len() != before {
                if wprs_runtime::dropin::is_dropin_plugin(&meta.file) {
                    let _ =
                        wprs_runtime::dropin::deactivate_dropin_plugin(&mut cli.ctx, &meta.file);
                } else {
                    let registry = std::sync::Arc::clone(&cli.ctx.plugins);
                    let _ = registry.deactivate(&meta.file, &mut cli.ctx);
                }
                cli.log(format!("Plugin '{short}' deactivated.").as_bytes());
                deactivated += 1;
            } else {
                cli.log(format!("Plugin '{short}' isn't active.").as_bytes());
            }
        } else {
            cli.warning(&format!("The '{name}' plugin could not be found."));
            errors += 1;
        }
    }
    if deactivated > 0 {
        write_active_plugins(cli, active)?;
        let noun = if deactivated == 1 {
            "plugin"
        } else {
            "plugins"
        };
        cli.success(&format!(
            "Deactivated {deactivated} of {} {noun}.",
            targets.len()
        ));
        Ok(())
    } else if errors > 0 {
        Err(report_none(cli, verb))
    } else {
        cli.success("Plugin already deactivated.");
        Ok(())
    }
}

/// Plugin_Command::toggle.
fn toggle(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let installed = cli_installed_plugins(cli);
    if installed.is_empty() {
        get_many(cli, args);
        return Err(report_none(cli, "toggled"));
    }
    let active = read_active_plugins(cli);
    let mut to_activate = Vec::new();
    let mut to_deactivate = Vec::new();
    let mut errors = 0usize;
    for name in args {
        if let Some(meta) = find_installed_plugin(cli, name) {
            if active.iter().any(|f| f == &meta.file) {
                to_deactivate.push(name.clone());
            } else {
                to_activate.push(name.clone());
            }
        } else {
            cli.warning(&format!("The '{name}' plugin could not be found."));
            errors += 1;
        }
    }
    if !to_activate.is_empty() {
        activate(cli, &to_activate, assoc)?;
    }
    if !to_deactivate.is_empty() {
        deactivate(cli, &to_deactivate, assoc)?;
    }
    if to_activate.is_empty() && to_deactivate.is_empty() && errors > 0 {
        return Err(report_none(cli, "toggled"));
    }
    Ok(())
}

/// Plugin_Command::uninstall.
fn uninstall(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let Some(args) = optional_args_and_all(cli, args, assoc, "uninstalled")? else {
        return Ok(());
    };
    get_many(cli, &args);
    Err(report_none(cli, "uninstalled"))
}

/// Plugin_Command::delete: names it cannot find count as already deleted.
fn delete(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let Some(args) = optional_args_and_all(cli, args, assoc, "deleted")? else {
        return Ok(());
    };
    get_many(cli, &args);
    let noun = if args.len() > 1 { "Plugins" } else { "Plugin" };
    cli.success(&format!("{noun} already deleted."));
    Ok(())
}

/// Plugin_Command::get.
fn get(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    Err(not_found(cli, &args[0]))
}

/// Plugin_Command::is_installed.
fn is_installed(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    if let Some(name) = args.first()
        && find_installed_plugin(cli, name).is_some()
    {
        return Ok(());
    }
    Err(Halt(1))
}

/// Plugin_Command::is_active.
fn is_active(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    if let Some(name) = args.first()
        && let Some(meta) = find_installed_plugin(cli, name)
    {
        let active = read_active_plugins(cli);
        if active.iter().any(|f| f == &meta.file) {
            return Ok(());
        }
    }
    Err(Halt(1))
}

/// Plugin_Command::path. Without a plugin it prints WP_PLUGIN_DIR, which
/// wprs does not have.
/// Plugin_Command::path.
fn path(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    match args.first() {
        Some(name) => Err(not_found(cli, name)),
        None => {
            let dir = cli.root.join("wp-content/plugins");
            cli.line(dir.to_string_lossy().as_bytes());
            Ok(())
        }
    }
}

/// Scan `wp-content/mu-plugins/*.php` like WordPress's `get_mu_plugins()`.
fn mu_plugins(root: &std::path::Path) -> Vec<(String, String)> {
    let dir = root.join("wp-content/mu-plugins");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !name.ends_with(".php") {
                return None;
            }
            entry.path().is_file().then_some(name)
        })
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|file| {
            let version = read_plugin_header_version(&dir.join(&file));
            let name = file.strip_suffix(".php").unwrap_or(&file).to_string();
            (name, version)
        })
        .collect()
}

/// Extract `Version:` from the first 8 KiB of a plugin file (`get_file_data`).
fn read_plugin_header_version(path: &std::path::Path) -> String {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let mut buf = vec![0u8; 8192];
    let n = file.read(&mut buf).unwrap_or(0);
    let text = String::from_utf8_lossy(&buf[..n]).replace('\r', "\n");
    for line in text.lines() {
        let trimmed = line.trim_start_matches([' ', '\t', '/', '*', '#', '@']);
        if trimmed
            .as_bytes()
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"version:"))
        {
            let val = trimmed[8..].trim();
            let val = val
                .split("*/")
                .next()
                .unwrap_or(val)
                .split("?>")
                .next()
                .unwrap_or(val)
                .trim();
            return val.to_string();
        }
    }
    String::new()
}

/// Plugin_Command::status (CommandWithUpgrade::status / status_all).
fn status(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    update_check(cli)?;
    match args.first() {
        Some(name) => Err(not_found(cli, name)),
        None => {
            let items = mu_plugins(&cli.root);
            let n = items.len();
            let noun = if n == 1 { "plugin" } else { "plugins" };
            cli.log(format!("{n} installed {noun}:").as_bytes());
            let padding = items.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
            for (name, version) in &items {
                let mut line = format!("  M {name:<padding$}");
                if !version.is_empty() {
                    line.push(' ');
                    line.push_str(version);
                }
                cli.line(line.as_bytes());
            }
            cli.line(b"");
            if items.is_empty() {
                cli.line(b"Legend: ");
            } else {
                cli.line(b"Legend: M = Must Use");
            }
            Ok(())
        }
    }
}

/// Plugin_Command::list_ (CommandWithUpgrade::_list): lists installed compiled-in
/// plugins, with offline wp_update_plugins() refresh unless --skip-update-check.
fn list(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    if !flag(assoc, "skip-update-check") {
        update_check(cli)?;
    }
    let installed = cli_installed_plugins(cli);
    if installed.is_empty() {
        return Formatter::new(assoc, PLUGIN_OBJ_FIELDS)
            .prefix("plugin")
            .display_items(cli, Vec::new());
    }
    let active = read_active_plugins(cli);
    let status_filter = assoc.get("status").map(arg_string);
    let mut rows = Vec::new();
    for meta in &installed {
        let status = if active.iter().any(|f| f == &meta.file) {
            "active"
        } else {
            "inactive"
        };
        if let Some(filter) = &status_filter
            && filter != status
        {
            continue;
        }
        let mut row = wprs_php::PhpArray::new();
        for (k, v) in [
            ("name", cli_plugin_short_name(meta)),
            ("status", status.to_owned()),
            ("update", "none".to_owned()),
            ("version", meta.version.clone()),
            ("update_version", String::new()),
            ("auto_update", "off".to_owned()),
            ("title", meta.name.clone()),
            ("description", meta.description.clone()),
            ("file", meta.file.clone()),
            ("author", meta.author.clone()),
        ] {
            row.insert(
                wprs_php::Key::from_bytes(k.as_bytes().to_vec()),
                wprs_php::Value::String(v.into_bytes()),
            );
        }
        rows.push(row);
    }
    Formatter::new(assoc, PLUGIN_OBJ_FIELDS)
        .prefix("plugin")
        .display_items(cli, rows)
}

/// Plugin_AutoUpdates_Command::enable.
fn auto_updates_enable(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let Some(args) = optional_args_and_all(cli, args, assoc, "installed")? else {
        return Ok(());
    };
    get_many(cli, &args);
    Err(cli.error("No plugins provided to enable auto-updates for."))
}

/// Plugin_AutoUpdates_Command::disable.
fn auto_updates_disable(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let Some(args) = optional_args_and_all(cli, args, assoc, "installed")? else {
        return Ok(());
    };
    get_many(cli, &args);
    Err(cli.error("No plugins provided to disable auto-updates for."))
}

/// Plugin_AutoUpdates_Command::status.
fn auto_updates_status(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let enabled_only = flag(assoc, "enabled-only");
    let disabled_only = flag(assoc, "disabled-only");
    if enabled_only && disabled_only {
        return Err(cli.error(
            "--enabled-only and --disabled-only are mutually exclusive and cannot be used at the same time.",
        ));
    }
    let Some(args) = optional_args_and_all(cli, args, assoc, "installed")? else {
        return Ok(());
    };
    get_many(cli, &args);
    Formatter::new(assoc, &["name", "status"])
        .prefix("plugin")
        .display_items(cli, Vec::new())
}

/// Plugin_Command::update (CommandWithUpgrade::update_many).
fn update(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let Some(args) = optional_args_and_all(cli, args, assoc, "installed")? else {
        return Ok(());
    };
    update_check(cli)?;
    get_many(cli, &args);
    let failed = args.len();
    Err(cli.error(&format!("No plugins updated ({failed} failed).")))
}

/// Checksum_Plugin_Command::__invoke (`wp plugin verify-checksums`).
fn verify_checksums(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    if flag(assoc, "all") {
        cli.success("Plugin already verified.");
        return Ok(());
    }
    get_many(cli, args);
    Err(cli.error(
        "You need to specify either one or more plugin slugs to check or use the --all flag to check all plugins.",
    ))
}

/// Plugin_Command::install (CommandWithUpgrade::install).
fn install(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    let mut errors = 0usize;
    for slug in args {
        if slug.is_empty() {
            cli.warning("Ignoring ambiguous empty slug value.");
            continue;
        }
        if cli.ctx.block_external_http {
            cli.warning(&format!(
                "{slug}: An unexpected error occurred. Something may be wrong with WordPress.org or this server&#8217;s configuration. If you continue to have problems, please try the <a href=\"https://wordpress.org/support/forums/\">support forums</a>."
            ));
            cli.warning(&format!("The '{slug}' plugin could not be found."));
            errors += 1;
        } else {
            return Err(super::unsupported(
                "installing plugins from wordpress.org or zip files",
            ));
        }
    }
    if errors > 0 {
        return Err(cli.error("No plugins installed."));
    }
    if args.len() > 1 {
        cli.success("Plugins already installed.");
    } else {
        cli.success("Plugin already installed.");
    }
    Ok(())
}

/// Plugin_Command::search (CommandWithUpgrade::search).
fn search(cli: &mut Cli, _args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    if cli.ctx.block_external_http {
        Err(cli.error(
            "An unexpected error occurred. Something may be wrong with WordPress.org or this server&#8217;s configuration. If you continue to have problems, please try the <a href=\"https://wordpress.org/support/forums/\">support forums</a>. Try again",
        ))
    } else {
        Err(super::unsupported(
            "searching the wordpress.org plugin directory",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_plugin_header_version_handles_multibyte_utf8_without_panic() {
        let dir = std::env::temp_dir().join(format!("wprs-plugin-hdr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p1 = dir.join("multibyte-only.php");
        std::fs::write(&p1, "<?php\n// 日本語テストプラグイン\n// éééééé\n").unwrap();
        assert_eq!(read_plugin_header_version(&p1), "");

        let p2 = dir.join("multibyte-with-version.php");
        std::fs::write(
            &p2,
            "<?php\n/*\n * Plugin Name: 日本語プラグイン\n * Version: 2.3.4\n */\n",
        )
        .unwrap();
        assert_eq!(read_plugin_header_version(&p2), "2.3.4");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
