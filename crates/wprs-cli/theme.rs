//! `wp theme` (wp-cli/extension-command Theme_Command, WP-CLI 2.11.0) and
//! `wp theme mod` (Theme_Mod_Command). Unported leaves (`run: None`) fail
//! explicitly; their synopses keep `wp theme` usage exact.

use super::format::{Formatter, arg_string, truthy};
use super::menu::theme_error;
use super::theme_info;
use super::{Assoc, Cli, Command, Halt, Param};
use wprs_php::{Key, PhpArray, Value};

const FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: &["table", "json", "csv", "yaml"],
    default: Some("table"),
};

const AUTO_UPDATES_STATUS_FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: &["table", "csv", "json", "yaml", "count"],
    default: Some("table"),
};

pub(super) static COMMANDS: &[Command] = &[
    Command {
        path: "theme activate",
        alias: None,
        synopsis: "<theme>",
        params: &[],
        run: Some(activate),
    },
    Command {
        path: "theme auto-updates",
        alias: None,
        synopsis: "<command>",
        params: &[],
        run: None,
    },
    Command {
        path: "theme auto-updates disable",
        alias: None,
        synopsis: "[<theme>...] [--all] [--enabled-only]",
        params: &[],
        run: Some(auto_updates_disable),
    },
    Command {
        path: "theme auto-updates enable",
        alias: None,
        synopsis: "[<theme>...] [--all] [--disabled-only]",
        params: &[],
        run: Some(auto_updates_enable),
    },
    Command {
        path: "theme auto-updates status",
        alias: None,
        synopsis: "[<theme>...] [--all] [--enabled-only] [--disabled-only] [--field=<field>] [--format=<format>]",
        params: &[AUTO_UPDATES_STATUS_FORMAT],
        run: Some(auto_updates_status),
    },
    Command {
        path: "theme delete",
        alias: Some("uninstall"),
        synopsis: "[<theme>...] [--all] [--force]",
        params: &[],
        run: Some(delete),
    },
    Command {
        path: "theme disable",
        alias: None,
        synopsis: "<theme> [--network]",
        params: &[],
        run: Some(multisite_only),
    },
    Command {
        path: "theme enable",
        alias: None,
        synopsis: "<theme> [--network] [--activate]",
        params: &[],
        run: Some(multisite_only),
    },
    Command {
        path: "theme get",
        alias: None,
        synopsis: "<theme> [--field=<field>] [--fields=<fields>] [--format=<format>]",
        params: &[theme_info::GET_FORMAT],
        run: Some(theme_info::get),
    },
    Command {
        path: "theme install",
        alias: None,
        synopsis: "<theme|zip|url>... [--version=<version>] [--force] [--activate] [--insecure]",
        params: &[],
        run: Some(install),
    },
    Command {
        path: "theme is-active",
        alias: None,
        synopsis: "<theme>",
        params: &[],
        run: Some(is_active),
    },
    Command {
        path: "theme is-installed",
        alias: None,
        synopsis: "<theme>",
        params: &[],
        run: Some(is_installed),
    },
    Command {
        path: "theme list",
        alias: None,
        synopsis: "[--<field>=<value>] [--field=<field>] [--fields=<fields>] [--format=<format>] [--status=<status>] [--skip-update-check]",
        params: &[theme_info::LIST_FORMAT, theme_info::LIST_STATUS],
        run: Some(theme_info::list),
    },
    Command {
        path: "theme mod",
        alias: None,
        synopsis: "<command>",
        params: &[],
        run: None,
    },
    Command {
        path: "theme mod get",
        alias: None,
        synopsis: "[<mod>...] [--field=<field>] [--all] [--format=<format>]",
        params: &[FORMAT],
        run: Some(mod_get),
    },
    Command {
        path: "theme mod list",
        alias: None,
        synopsis: "[--field=<field>] [--format=<format>]",
        params: &[FORMAT],
        run: Some(mod_list),
    },
    Command {
        path: "theme mod remove",
        alias: None,
        synopsis: "[<mod>...] [--all]",
        params: &[],
        run: Some(mod_remove),
    },
    Command {
        path: "theme mod set",
        alias: None,
        synopsis: "<mod> <value>",
        params: &[],
        run: Some(mod_set),
    },
    Command {
        path: "theme path",
        alias: None,
        synopsis: "[<theme>] [--dir]",
        params: &[],
        run: Some(path),
    },
    Command {
        path: "theme search",
        alias: None,
        synopsis: "<search> [--page=<page>] [--per-page=<per-page>] [--field=<field>] [--fields=<fields>] [--format=<format>]",
        params: &[SEARCH_FORMAT],
        run: Some(search),
    },
    Command {
        path: "theme status",
        alias: None,
        synopsis: "[<theme>]",
        params: &[],
        run: Some(theme_info::status),
    },
    Command {
        path: "theme update",
        alias: None,
        synopsis: "[<theme>...] [--all] [--exclude=<theme-names>] [--minor] [--patch] [--format=<format>] [--version=<version>] [--dry-run] [--insecure]",
        params: &[UPDATE_FORMAT],
        run: Some(update),
    },
];

/// Utils\get_flag_value( $assoc_args, $flag ): PHP truthiness of the value.
fn flag(assoc: &Assoc, name: &str) -> bool {
    assoc.get(name).is_some_and(|a| truthy(&arg_string(a)))
}

fn row(key: Value, value: Value) -> PhpArray {
    let mut row = PhpArray::new();
    row.insert(Key::from_bytes(b"key".to_vec()), key);
    row.insert(Key::from_bytes(b"value".to_vec()), value);
    row
}

fn key_value(key: &Key) -> Value {
    match key {
        Key::Int(i) => Value::Int(*i),
        Key::String(s) => Value::String(s.clone()),
    }
}

/// Theme_Mod_Command::get.
fn mod_get(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    if !all && args.is_empty() {
        return Err(cli.error("You must specify at least one mod or use --all."));
    }
    let args: &[String] = if all { &[] } else { args };
    let mods = wprs_theme::classic::mods::get_theme_mods(&mut cli.ctx).map_err(theme_error)?;
    let mut list = Vec::new();
    for (k, v) in mods.iter() {
        // in_array( $k, $args, true ): an integer key never matches.
        if !args.is_empty()
            && !matches!(k, Key::String(s) if args.iter().any(|a| a.as_bytes() == s.as_slice()))
        {
            continue;
        }
        if let Value::Array(inner) = v {
            list.push(row(key_value(k), Value::String(b"=>".to_vec())));
            for (inner_key, inner_value) in inner.iter() {
                let mut name = b"    ".to_vec();
                name.extend_from_slice(
                    match inner_key {
                        Key::Int(i) => i.to_string().into_bytes(),
                        Key::String(s) => s.clone(),
                    }
                    .as_slice(),
                );
                list.push(row(Value::String(name), inner_value.clone()));
            }
        } else {
            list.push(row(key_value(k), v.clone()));
        }
    }
    // For unset mods (isset: missing or null), show a blank value.
    for name in args {
        let key = Key::from_bytes(name.as_bytes().to_vec());
        if matches!(mods.get(&key), None | Some(Value::Null)) {
            list.push(row(
                Value::String(name.as_bytes().to_vec()),
                Value::String(Vec::new()),
            ));
        }
    }
    Formatter::new(assoc, &["key", "value"])
        .prefix("thememods")
        .display_items(cli, list)
}

/// Theme_Mod_Command::list_.
fn mod_list(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let mut assoc = assoc.clone();
    assoc.set("all", super::Arg::Str("1".into()));
    mod_get(cli, args, &assoc)
}

/// Theme_Mod_Command::remove.
fn mod_remove(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    if !flag(assoc, "all") && args.is_empty() {
        return Err(cli.error("You must specify at least one mod or use --all."));
    }
    if flag(assoc, "all") {
        wprs_theme::classic::mods::remove_theme_mods(&mut cli.ctx).map_err(theme_error)?;
        cli.success("Theme mods removed.");
        return Ok(());
    }
    for name in args {
        wprs_theme::classic::mods::remove_theme_mod(&mut cli.ctx, name).map_err(theme_error)?;
    }
    let count = args.len();
    if count == 1 {
        cli.success("1 mod removed.");
    } else {
        cli.success(&format!("{count} mods removed."));
    }
    Ok(())
}

/// Theme_Mod_Command::set.
fn mod_set(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    let (name, value) = (&args[0], &args[1]);
    let bytes = Value::String(value.as_bytes().to_vec());
    wprs_theme::classic::mods::set_theme_mod(&mut cli.ctx, name, bytes.clone())
        .map_err(theme_error)?;
    let now = wprs_theme::classic::mods::get_theme_mod(&mut cli.ctx, name, Value::Bool(false))
        .map_err(theme_error)?;
    if now == bytes {
        cli.success(&format!("Theme mod {name} set to {value}."));
    } else {
        cli.success(&format!("Could not update theme mod {name}."));
    }
    Ok(())
}

pub(super) fn admin_error(e: String) -> Halt {
    super::error(&format!("wprs: {e}"))
}

/// The installed themes (wp_get_themes( array( 'errors' => null ) )).
pub(super) fn installed(
    cli: &mut Cli,
) -> Result<Vec<wprs_runtime::admin::themes::Installed>, Halt> {
    wprs_runtime::admin::themes::installed(&mut cli.ctx).map_err(admin_error)
}

/// get_option( $name ) as text (get_stylesheet() / get_template()).
fn option_text(cli: &mut Cli, name: &str) -> Result<String, Halt> {
    let value = wprs_options::get(&mut cli.ctx, name, None)
        .map_err(|e| super::error(&format!("wprs: {e}")))?;
    Ok(match value {
        Value::String(s) => String::from_utf8_lossy(&s).into_owned(),
        _ => String::new(),
    })
}

/// is_active_theme(): get_stylesheet_directory() is the theme's directory.
pub(super) fn is_active_theme(cli: &mut Cli, stylesheet: &str) -> Result<bool, Halt> {
    Ok(option_text(cli, "stylesheet")? == stylesheet)
}

/// is_active_parent_theme(): get_template_directory() is the theme's
/// directory.
pub(super) fn is_active_parent_theme(cli: &mut Cli, stylesheet: &str) -> Result<bool, Halt> {
    Ok(option_text(cli, "template")? == stylesheet)
}

/// wp_get_theme( $name ) when it exists(). Unlike wp_get_themes() it
/// leaves the `theme_roots` site transient alone. Names outside plain
/// slugs fall back to the installed list.
fn get_theme(
    cli: &mut Cli,
    name: &str,
) -> Result<Option<wprs_runtime::admin::themes::Installed>, Halt> {
    match wprs_runtime::admin::themes::named_theme(&mut cli.ctx, name.as_bytes()) {
        Ok(theme) => Ok(theme),
        Err(_) => Ok(installed(cli)?.into_iter().find(|t| t.stylesheet == name)),
    }
}

/// WP_CLI\Fetchers\Theme::get_check(): calls `wp_get_themes( array( 'errors' => null ) )`
/// (which refreshes the `theme_roots` site transient), returning the exact
/// stylesheet match or an error with `find_inexact_match()`'s suggestion.
pub(super) fn fetch_check(
    cli: &mut Cli,
    name: &str,
) -> Result<wprs_runtime::admin::themes::Installed, Halt> {
    let mut themes = installed(cli)?;
    if let Some(pos) = themes.iter().position(|t| t.stylesheet == name) {
        return Ok(themes.swap_remove(pos));
    }
    let lower: Vec<String> = themes.iter().map(|t| t.stylesheet.to_lowercase()).collect();
    let target = name.to_lowercase();
    let options: Vec<&str> = lower.iter().map(String::as_str).collect();
    let inexact = if options.contains(&target.as_str()) {
        target.clone()
    } else {
        super::suggestion(&target, &options).to_string()
    };
    let mut msg = format!("The '{name}' theme could not be found.");
    if !inexact.is_empty() {
        msg.push_str(&format!(" Did you mean '{inexact}'?"));
    }
    Err(cli.error(&msg))
}

/// Theme_Command::path: prints themes root or a theme's `style.css` (or dir with `--dir`).
fn path(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let themes_dir = cli.root.join("wp-content/themes");
    let out = if let Some(name) = args.first() {
        let theme = fetch_check(cli, name)?;
        let mut p = themes_dir.join(theme.stylesheet);
        if !flag(assoc, "dir") {
            p.push("style.css");
        }
        p
    } else {
        themes_dir
    };
    cli.line(out.to_string_lossy().as_bytes());
    Ok(())
}

/// Theme_Command::is_installed: wp_get_theme( $theme )->exists().
fn is_installed(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    if get_theme(cli, &args[0])?.is_some() {
        Ok(())
    } else {
        Err(Halt(1))
    }
}

/// Theme_Command::is_active.
fn is_active(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    let name = &args[0];
    if get_theme(cli, name)?.is_none() {
        return Err(Halt(1));
    }
    if is_active_theme(cli, name)? || is_active_parent_theme(cli, name)? {
        Ok(())
    } else {
        Err(Halt(1))
    }
}

/// Theme_Command::activate. The compiled-in themes have no parent and no
/// WP_Theme::errors().
fn activate(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    if let Some(dropin) = wprs_runtime::dropin::discovered_themes()
        .into_iter()
        .find(|t| t.slug == args[0])
    {
        let name = if dropin.manifest.name.is_empty() {
            dropin.slug.clone()
        } else {
            dropin.manifest.name.clone()
        };
        if is_active_theme(cli, &dropin.slug)? {
            cli.warning(&format!("The '{name}' theme is already active."));
            return Ok(());
        }
        for (opt_key, opt_val) in [
            ("stylesheet", dropin.slug.as_str()),
            ("template", dropin.slug.as_str()),
            ("current_theme", name.as_str()),
        ] {
            wprs_options::update(
                &mut cli.ctx,
                opt_key,
                Value::String(opt_val.as_bytes().to_vec()),
                &Value::Null,
            )
            .map_err(|e| cli.error(&e.to_string()))?;
        }
        cli.success(&format!("Switched to '{name}' theme."));
        return Ok(());
    }
    let theme = fetch_check(cli, &args[0])?;
    let name = wprs_runtime::admin::themes::file_header(&theme, "Name");
    if is_active_theme(cli, theme.stylesheet)? {
        cli.warning(&format!("The '{name}' theme is already active."));
        return Ok(());
    }
    wprs_runtime::admin::theme_switch::switch_theme(&mut cli.ctx, theme.stylesheet, false)
        .map_err(admin_error)?;
    if is_active_theme(cli, theme.stylesheet)? {
        cli.success(&format!("Switched to '{name}' theme."));
        Ok(())
    } else {
        Err(cli.error(&format!("Could not switch to '{name}' theme.")))
    }
}

/// Theme_Command::enable / disable: both refuse on single-site installs.
fn multisite_only(cli: &mut Cli, _args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    Err(cli.error("This is not a multisite installation."))
}

/// Theme_Command::delete (`@alias uninstall`).
fn delete(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    let Some(args) = check_optional_args_and_all(cli, args, all)? else {
        return Ok(());
    };
    let force = flag(assoc, "force");
    let mut successes = 0usize;
    let mut errors = 0usize;
    for theme in fetch_many(cli, &args)? {
        let slug = theme.stylesheet;
        if is_active_theme(cli, slug)? && !force {
            if !all {
                cli.warning(&format!("Can't delete the currently active theme: {slug}"));
                errors += 1;
            }
            continue;
        }
        if is_active_parent_theme(cli, slug)? && !force {
            if !all {
                cli.warning(&format!(
                    "Can't delete the parent of the currently active theme: {slug}"
                ));
                errors += 1;
            }
            continue;
        }
        let theme_dir = cli.root.join("wp-content/themes").join(slug);
        if theme_dir.exists() {
            match std::fs::remove_dir_all(&theme_dir) {
                Ok(()) => {
                    cli.log(format!("Deleted '{slug}' theme.").as_bytes());
                    successes += 1;
                }
                Err(e) => {
                    cli.warning(&format!("Could not fully remove the theme {slug}: {e}"));
                    errors += 1;
                }
            }
        } else {
            cli.warning(&format!("The requested theme {slug} does not exist."));
            errors += 1;
        }
    }
    report_batch_results(
        cli,
        "theme",
        "deleted",
        "Deleted",
        args.len(),
        successes,
        errors,
    )
}

/// ParseThemeNameInput::check_optional_args_and_all() (default verb 'install').
fn check_optional_args_and_all(
    cli: &mut Cli,
    args: &[String],
    all: bool,
) -> Result<Option<Vec<String>>, Halt> {
    let args: Vec<String> = if all {
        installed(cli)?
            .into_iter()
            .map(|t| t.stylesheet.to_string())
            .collect()
    } else {
        args.to_vec()
    };
    if args.is_empty() {
        if !all {
            return Err(cli.error("Please specify one or more themes, or use --all."));
        }
        cli.success("No themes installed.");
        return Ok(None);
    }
    Ok(Some(args))
}

/// WP_CLI\Fetchers\Theme::get_many(): warns for each missing theme and
/// reproduces Theme::get()'s cumulative `$this->msg .= " Did you mean ...?"`.
fn fetch_many(
    cli: &mut Cli,
    args: &[String],
) -> Result<Vec<wprs_runtime::admin::themes::Installed>, Halt> {
    let mut items = Vec::new();
    let mut msg = String::from("The '%s' theme could not be found.");
    for name in args {
        let existing = installed(cli)?;
        if let Some(theme) = existing.iter().find(|t| t.stylesheet == name) {
            items.push(*theme);
            continue;
        }
        let lower: Vec<String> = existing
            .iter()
            .map(|t| t.stylesheet.to_lowercase())
            .collect();
        let target = name.to_lowercase();
        let options: Vec<&str> = lower.iter().map(String::as_str).collect();
        let inexact = if options.contains(&target.as_str()) {
            target
        } else {
            super::suggestion(&target, &options).to_string()
        };
        if !inexact.is_empty() {
            msg.push_str(&format!(" Did you mean '{inexact}'?"));
        }
        cli.warning(&msg.replacen("%s", name, 1));
    }
    Ok(items)
}

fn load_auto_updates(cli: &mut Cli) -> Result<PhpArray, Halt> {
    match wprs_options::site::get(&mut cli.ctx, "auto_update_themes", Value::Bool(false))
        .map_err(|e| admin_error(e.to_string()))?
    {
        Value::Bool(false) => Ok(PhpArray::new()),
        Value::Array(a) => Ok(a),
        _ => Err(super::unsupported("non-array auto_update_themes")),
    }
}

fn has_theme(auto_updates: &PhpArray, stylesheet: &str) -> bool {
    auto_updates
        .iter()
        .any(|(_, v)| matches!(v, Value::String(s) if s == stylesheet.as_bytes()))
}

fn push_string(array: &mut PhpArray, value: &str) {
    let next_key = array
        .iter()
        .filter_map(|(k, _)| match k {
            Key::Int(i) => Some(*i),
            _ => None,
        })
        .max()
        .map_or(0, |m| if m < 0 { 0 } else { m + 1 });
    array.insert(Key::Int(next_key), Value::String(value.as_bytes().to_vec()));
}

/// PHP array_diff( $auto_updates, [ $stylesheet ] ): preserves array keys.
fn remove_theme(auto_updates: &PhpArray, stylesheet: &str) -> PhpArray {
    let mut out = PhpArray::new();
    for (k, v) in auto_updates.iter() {
        let matches = match v {
            Value::String(s) => s == stylesheet.as_bytes(),
            _ => false,
        };
        if !matches {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

/// WP_CLI\Utils\report_batch_operation_results() for enable/disable.
fn report_batch_results(
    cli: &mut Cli,
    noun: &str,
    past: &str,
    past_upper: &str,
    total: usize,
    successes: usize,
    failures: usize,
) -> Result<(), Halt> {
    let plural_noun = format!("{noun}s");
    if failures > 0 {
        if successes > 0 {
            Err(cli.error(&format!(
                "Only {past} {successes} of {total} {plural_noun}."
            )))
        } else {
            Err(cli.error(&format!("No {plural_noun} {past}.")))
        }
    } else if successes > 0 {
        cli.success(&format!(
            "{past_upper} {successes} of {total} {plural_noun}."
        ));
        Ok(())
    } else {
        let label = if total > 1 {
            let mut chars = plural_noun.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        } else {
            let mut chars = noun.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        };
        cli.success(&format!("{label} already {past}."));
        Ok(())
    }
}

/// Theme_AutoUpdates_Command::enable.
fn auto_updates_enable(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    let disabled_only = flag(assoc, "disabled-only");
    let Some(args) = check_optional_args_and_all(cli, args, all)? else {
        return Ok(());
    };
    let themes = fetch_many(cli, &args)?;
    let mut auto_updates = load_auto_updates(cli)?;
    let mut count = 0usize;
    let mut successes = 0usize;
    for theme in themes {
        let enabled = has_theme(&auto_updates, theme.stylesheet);
        if disabled_only && enabled {
            continue;
        }
        count += 1;
        if enabled {
            cli.warning(&format!(
                "Auto-updates already enabled for theme {}.",
                theme.stylesheet
            ));
        } else {
            push_string(&mut auto_updates, theme.stylesheet);
            successes += 1;
        }
    }
    if count == 0 {
        return Err(cli.error("No themes provided to enable auto-updates for."));
    }
    wprs_options::site::update(
        &mut cli.ctx,
        "auto_update_themes",
        Value::Array(auto_updates),
    )
    .map_err(|e| admin_error(e.to_string()))?;
    report_batch_results(
        cli,
        "theme auto-update",
        "enabled",
        "Enabled",
        count,
        successes,
        count - successes,
    )
}

/// Theme_AutoUpdates_Command::disable.
fn auto_updates_disable(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    let enabled_only = flag(assoc, "enabled-only");
    let Some(args) = check_optional_args_and_all(cli, args, all)? else {
        return Ok(());
    };
    let themes = fetch_many(cli, &args)?;
    let mut auto_updates = load_auto_updates(cli)?;
    let mut count = 0usize;
    let mut successes = 0usize;
    for theme in themes {
        let enabled = has_theme(&auto_updates, theme.stylesheet);
        if enabled_only && !enabled {
            continue;
        }
        count += 1;
        if !enabled {
            cli.warning(&format!(
                "Auto-updates already disabled for theme {}.",
                theme.stylesheet
            ));
        } else {
            auto_updates = remove_theme(&auto_updates, theme.stylesheet);
            successes += 1;
        }
    }
    if count == 0 {
        return Err(cli.error("No themes provided to disable auto-updates for."));
    }
    if !auto_updates.is_empty() {
        wprs_options::site::update(
            &mut cli.ctx,
            "auto_update_themes",
            Value::Array(auto_updates),
        )
        .map_err(|e| admin_error(e.to_string()))?;
    } else {
        wprs_options::site::delete(&mut cli.ctx, "auto_update_themes")
            .map_err(|e| admin_error(e.to_string()))?;
    }
    report_batch_results(
        cli,
        "theme auto-update",
        "disabled",
        "Disabled",
        count,
        successes,
        count - successes,
    )
}

/// Theme_AutoUpdates_Command::status.
fn auto_updates_status(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    let enabled_only = flag(assoc, "enabled-only");
    let disabled_only = flag(assoc, "disabled-only");
    if enabled_only && disabled_only {
        return Err(cli.error(
            "--enabled-only and --disabled-only are mutually exclusive and cannot be used at the same time.",
        ));
    }
    let Some(args) = check_optional_args_and_all(cli, args, all)? else {
        return Ok(());
    };
    let themes = fetch_many(cli, &args)?;
    let auto_updates = load_auto_updates(cli)?;
    let mut results = Vec::new();
    for theme in themes {
        let enabled = has_theme(&auto_updates, theme.stylesheet);
        if (enabled_only && !enabled) || (disabled_only && enabled) {
            continue;
        }
        let mut item = PhpArray::new();
        item.insert(
            Key::from_bytes(b"name".to_vec()),
            Value::String(theme.stylesheet.as_bytes().to_vec()),
        );
        item.insert(
            Key::from_bytes(b"status".to_vec()),
            Value::String(
                if enabled { "enabled" } else { "disabled" }
                    .as_bytes()
                    .to_vec(),
            ),
        );
        results.push(item);
    }
    Formatter::new(assoc, &["name", "status"])
        .prefix("theme")
        .display_items(cli, results)
}

const UPDATE_FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: &["table", "csv", "json", "summary"],
    default: Some("table"),
};

/// Theme_Command::update (offline: no remote WordPress.org updates available).
fn update(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let all = flag(assoc, "all");
    if !all && args.is_empty() {
        return Err(cli.error("Please specify one or more themes, or use --all."));
    }
    if assoc.get("version").is_some() {
        return Err(super::unsupported("`wp theme update --version`"));
    }
    theme_info::update_check(cli)?;
    if !all {
        let existing = installed(cli)?;
        for name in args {
            if !existing.iter().any(|t| t.stylesheet == name) {
                let lower: Vec<String> = existing
                    .iter()
                    .map(|t| t.stylesheet.to_lowercase())
                    .collect();
                let target = name.to_lowercase();
                let options: Vec<&str> = lower.iter().map(String::as_str).collect();
                let inexact = if options.contains(&target.as_str()) {
                    target
                } else {
                    super::suggestion(&target, &options).to_string()
                };
                let mut msg = format!("The '{name}' theme could not be found.");
                if !inexact.is_empty() {
                    msg.push_str(&format!(" Did you mean '{inexact}'?"));
                }
                return Err(cli.error(&msg));
            }
        }
    }
    let format = assoc
        .get("format")
        .map(arg_string)
        .unwrap_or_else(|| "table".to_string());
    if matches!(format.as_str(), "json" | "csv") {
        return Ok(());
    }
    if flag(assoc, "dry-run") {
        cli.log(b"No theme updates available.");
    } else {
        cli.success("Theme already updated.");
    }
    Ok(())
}

const SEARCH_FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: &["table", "csv", "json", "count", "yaml"],
    default: Some("table"),
};

/// Theme_Command::install (CommandWithUpgrade::install).
fn install(cli: &mut Cli, args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    let existing = installed(cli)?;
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
            if !existing.iter().any(|t| t.stylesheet == slug) {
                let lower: Vec<String> = existing
                    .iter()
                    .map(|t| t.stylesheet.to_lowercase())
                    .collect();
                let target = slug.to_lowercase();
                let options: Vec<&str> = lower.iter().map(String::as_str).collect();
                let inexact = if options.contains(&target.as_str()) {
                    target
                } else {
                    super::suggestion(&target, &options).to_string()
                };
                let mut msg = format!("The '{slug}' theme could not be found.");
                if !inexact.is_empty() {
                    msg.push_str(&format!(" Did you mean '{inexact}'?"));
                }
                cli.warning(&msg);
            }
            errors += 1;
        } else {
            return Err(super::unsupported(
                "installing themes from wordpress.org or zip files",
            ));
        }
    }
    if errors > 0 {
        return Err(cli.error("No themes installed."));
    }
    if args.len() > 1 {
        cli.success("Themes already installed.");
    } else {
        cli.success("Theme already installed.");
    }
    Ok(())
}

/// Theme_Command::search (CommandWithUpgrade::search).
fn search(cli: &mut Cli, _args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    if cli.ctx.block_external_http {
        Err(cli.error(
            "An unexpected error occurred. Something may be wrong with WordPress.org or this server&#8217;s configuration. If you continue to have problems, please try the <a href=\"https://wordpress.org/support/forums/\">support forums</a>. Try again",
        ))
    } else {
        Err(super::unsupported(
            "searching the wordpress.org theme directory",
        ))
    }
}
