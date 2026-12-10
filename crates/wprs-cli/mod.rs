//! `wprs wp ...`: WP-CLI 2.11.0-compatible commands (ADR 0016).
//!
//! Arguments are parsed as WP-CLI parses them, validated against each
//! command's WP-CLI synopsis (a port of `Subcommand::validate_args`), and
//! the command writes WP-CLI's exact stdout/stderr lines and exit code (no
//! TTY, so no colours). Each command module lists its commands in a
//! `COMMANDS` table; a new module adds one line to [`TABLES`].

mod cache;
mod cli_catalog;
mod cli_cmd;
mod comment;
mod comment_list;
mod comment_meta;
mod comment_write;
mod config;
mod core;
mod cron;
mod db;
mod embed;
mod eval_import;
mod export;
mod format;
mod help;
mod i18n;
mod init;
mod language;
mod maintenance_mode;
mod media;
mod media_fix_orientation;
mod media_import;
mod media_regenerate;
mod menu;
mod menu_item;
mod meta;
mod multisite;
mod object_terms;
mod option;
mod package;
mod plugin;
mod post;
mod post_meta;
mod post_type;
mod rewrite;
mod role;
mod scaffold;
mod search_replace;
mod site;
mod taxonomy;
mod term;
mod term_meta;
mod theme;
mod theme_info;
mod transient;
mod user;
mod user_application_password;
mod user_caps;
mod user_import;
mod user_meta;
mod user_session;
mod user_write;
mod widget;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use wprs_php::{Key, PhpArray, Value};
use wprs_runtime::Ctx;

/// The command modules' tables.
static TABLES: &[&[Command]] = &[
    cache::COMMANDS,
    cli_cmd::COMMANDS,
    comment::COMMANDS,
    comment_meta::COMMANDS,
    config::COMMANDS,
    core::COMMANDS,
    cron::COMMANDS,
    db::COMMANDS,
    embed::COMMANDS,
    eval_import::COMMANDS,
    export::COMMANDS,
    help::COMMANDS,
    i18n::COMMANDS,
    language::COMMANDS,
    maintenance_mode::COMMANDS,
    menu::COMMANDS,
    media::COMMANDS,
    menu_item::COMMANDS,
    multisite::COMMANDS,
    object_terms::COMMANDS,
    option::COMMANDS,
    package::COMMANDS,
    plugin::COMMANDS,
    post::COMMANDS,
    post_meta::COMMANDS,
    post_type::COMMANDS,
    rewrite::COMMANDS,
    role::COMMANDS,
    scaffold::COMMANDS,
    search_replace::COMMANDS,
    site::COMMANDS,
    taxonomy::COMMANDS,
    term::COMMANDS,
    term_meta::COMMANDS,
    theme::COMMANDS,
    transient::COMMANDS,
    user::COMMANDS,
    user_meta::COMMANDS,
    user_application_password::COMMANDS,
    user_session::COMMANDS,
    widget::COMMANDS,
];

/// WP-CLI's global parameters, in its config-spec order (used for
/// "Did you mean" suggestions of unknown parameters).
const GLOBALS: &[&str] = &[
    "path",
    "ssh",
    "http",
    "url",
    "user",
    "skip-plugins",
    "skip-themes",
    "skip-packages",
    "require",
    "exec",
    "context",
    "color",
    "debug",
    "prompt",
    "quiet",
];

/// One parameter's docblock arguments: its description's first line, the
/// YAML `options` and `default`.
pub(crate) struct Param {
    pub name: &'static str,
    pub desc: &'static str,
    pub options: &'static [&'static str],
    pub default: Option<&'static str>,
}

type Run = fn(&mut Cli, &[String], &Assoc) -> Result<(), Halt>;

/// A WP-CLI leaf command. `run` is None while wprs has not ported it, so
/// parent usage stays exact and invoking it fails explicitly.
pub(crate) struct Command {
    pub path: &'static str,
    pub alias: Option<&'static str>,
    pub synopsis: &'static str,
    pub params: &'static [Param],
    pub run: Option<Run>,
}

/// A process exit status: the command has written its output.
#[derive(Debug)]
pub(crate) struct Halt(pub i32);

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Arg {
    Str(String),
    Bool(bool),
}

/// WP-CLI's `$assoc_args`: a later duplicate replaces the value in place.
#[derive(Clone, Debug, Default)]
pub(crate) struct Assoc(Vec<(String, Arg)>);

impl Assoc {
    fn set(&mut self, key: &str, value: Arg) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = value,
            None => self.0.push((key.to_string(), value)),
        }
    }
    pub fn get(&self, key: &str) -> Option<&Arg> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    /// The value when it is a string (`--key=value`).
    pub fn str(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(Arg::Str(s)) => Some(s),
            _ => None,
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = &(String, Arg)> {
        self.0.iter()
    }
    fn remove(&mut self, key: &str) -> Option<Arg> {
        let index = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(index).1)
    }
}

/// The running command: the request context and WP-CLI's logger.
pub(crate) struct Cli {
    pub ctx: Ctx,
    pub db_config: wprs_db::DatabaseConfig,
    quiet: bool,
    /// `$_SERVER['SERVER_NAME']`, empty until a command defaults it.
    pub server_name_set: bool,
    /// ABSPATH without its trailing slash: `--path`, resolved.
    pub root: PathBuf,
}

impl Cli {
    /// WP_CLI::line (echo, also under --quiet).
    pub fn line(&mut self, message: &[u8]) {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(message);
        let _ = out.write_all(b"\n");
    }
    /// WP_CLI::log.
    pub fn log(&mut self, message: &[u8]) {
        if !self.quiet {
            self.line(message);
        }
    }
    /// WP_CLI::success.
    pub fn success(&mut self, message: &str) {
        if !self.quiet {
            self.line(format!("Success: {message}").as_bytes());
        }
    }
    /// WP_CLI::warning.
    pub fn warning(&mut self, message: &str) {
        if !self.quiet {
            warning(message);
        }
    }
    /// WP_CLI::error: prints and exits 1.
    pub fn error(&mut self, message: &str) -> Halt {
        error(message)
    }
}

fn warning(message: &str) {
    let _ = writeln!(std::io::stderr().lock(), "Warning: {message}");
}

fn error(message: &str) -> Halt {
    let _ = writeln!(std::io::stderr().lock(), "Error: {message}");
    Halt(1)
}

/// An explicit refusal for behaviour wprs has not ported.
pub(crate) fn unsupported(detail: impl std::fmt::Display) -> Halt {
    error(&format!("wprs does not implement {detail}."))
}

/// `wprs wp <args>`: returns the process exit status.
pub fn main(argv: Vec<String>) -> i32 {
    match dispatch(argv) {
        Ok(()) => 0,
        Err(Halt(code)) => code,
    }
}

/// WP-CLI's Configurator::parse_args.
fn parse_args(argv: Vec<String>) -> (Vec<String>, Assoc) {
    let mut positional = Vec::new();
    let mut assoc = Assoc::default();
    let mut iter = argv.into_iter().peekable();
    while let Some(arg) = iter.next() {
        let Some(rest) = arg.strip_prefix("--").filter(|r| !r.is_empty()) else {
            positional.push(arg);
            continue;
        };
        if rest == "config"
            && let Some(next) = iter.peek()
            && !next.starts_with("--")
        {
            assoc.set("config", Arg::Str(iter.next().unwrap()));
            continue;
        }
        match rest.split_once('=') {
            Some((key, value)) => assoc.set(key, Arg::Str(value.to_string())),
            None => match rest.strip_prefix("no-") {
                Some(key) => assoc.set(key, Arg::Bool(false)),
                None => assoc.set(rest, Arg::Bool(true)),
            },
        }
    }
    (positional, assoc)
}

pub(crate) struct Globals {
    config: Option<PathBuf>,
    path: Option<PathBuf>,
    pub quiet: bool,
    /// Whether --url was given (WP_CLI::set_url sets REQUEST_URI).
    url: bool,
    url_value: Option<String>,
    /// Optional `--user=<id|login|email>` global parameter.
    user: Option<String>,
}

fn take_globals(assoc: &mut Assoc) -> Result<Globals, Halt> {
    let mut globals = Globals {
        config: None,
        path: None,
        quiet: false,
        url: false,
        url_value: None,
        user: None,
    };
    if let Some(value) = assoc.remove("config") {
        match value {
            Arg::Str(file) => globals.config = Some(file.into()),
            Arg::Bool(_) => return Err(error("wprs: --config needs a file name.")),
        }
    }
    for name in GLOBALS {
        let Some(value) = assoc.remove(name) else {
            continue;
        };
        match (*name, value) {
            ("path", Arg::Str(path)) => globals.path = Some(path.into()),
            ("url", Arg::Str(u)) => {
                globals.url = true;
                globals.url_value = Some(u);
            }
            ("user", Arg::Str(u)) => globals.user = Some(u),
            ("skip-plugins" | "skip-themes" | "skip-packages", _) => {}
            ("color", _) => {}
            ("quiet", Arg::Bool(quiet)) => globals.quiet = quiet,
            _ => {
                return Err(unsupported(format_args!("the global parameter --{name}")));
            }
        }
    }
    Ok(globals)
}

fn dispatch(argv: Vec<String>) -> Result<(), Halt> {
    let (positional, mut assoc) = parse_args(argv);
    let globals = take_globals(&mut assoc)?;
    {
        let root = globals.path.clone().unwrap_or_else(|| PathBuf::from("."));
        let resolved = root.canonicalize().unwrap_or(root);
        let _ = wprs_runtime::login::INSTALL_ROOT.set(resolved);
    }
    let Some(top) = positional.first() else {
        return help::run_help(&[]);
    };
    let all = || TABLES.iter().flat_map(|table| table.iter());
    if !all().any(|c| c.path.split(' ').next() == Some(top.as_str())) {
        return run_plugin_command(&globals, top, &positional[1..], &assoc);
    }
    // Descend through composite commands: `parent` is the path so far.
    let mut parent = top.clone();
    let mut depth = 1;
    // A top-level leaf such as `search-replace`.
    let leaf = all().find(|c| c.path == top.as_str());
    let command = if let Some(leaf) = leaf {
        leaf
    } else {
        loop {
            let name = |c: &Command| -> Option<&'static str> {
                let rest = c.path.strip_prefix(parent.as_str())?.strip_prefix(' ')?;
                (!rest.contains(' ')).then_some(rest)
            };
            let children: Vec<&'static Command> = all().filter(|c| name(c).is_some()).collect();
            let Some(sub) = positional.get(depth) else {
                // CompositeCommand::show_usage (subcommands in name order).
                let mut sorted = children.clone();
                sorted.sort_by_key(|c| c.path);
                let mut out = Vec::new();
                for (i, command) in sorted.iter().enumerate() {
                    let prefix = if i == 0 { "usage: " } else { "   or: " };
                    out.push(format!("{prefix}wp {} {}", command.path, command.synopsis));
                }
                out.push(String::new());
                out.push(format!(
                    "See 'wp help {parent} <command>' for more information on a specific command."
                ));
                let mut stdout = std::io::stdout().lock();
                for line in out {
                    let _ = writeln!(stdout, "{line}");
                }
                return Ok(());
            };
            let Some(command) = children
                .iter()
                .copied()
                .find(|c| name(c) == Some(sub.as_str()) || c.alias == Some(sub.as_str()))
            else {
                let mut names: Vec<&str> = children.iter().filter_map(|c| name(c)).collect();
                names.sort_unstable();
                let suggestion = suggestion(sub, &names);
                return Err(error(&format!(
                    "'{sub}' is not a registered subcommand of '{parent}'. See 'wp help {parent}' for available subcommands.{}",
                    if suggestion.is_empty() {
                        String::new()
                    } else {
                        format!("\nDid you mean '{suggestion}'?")
                    }
                )));
            };
            depth += 1;
            let path = command.path;
            if command.run.is_none() && all().any(|c| c.path.starts_with(&format!("{path} "))) {
                parent = path.to_string();
                continue;
            }
            break command;
        }
    };
    let Some(run) = command.run else {
        return Err(unsupported(format_args!("'wp {}' yet", command.path)));
    };
    let args = positional[depth..].to_vec();
    if command.synopsis.contains("--url=")
        && let Some(ref url_val) = globals.url_value
    {
        assoc.set("url", Arg::Str(url_val.clone()));
    }
    let (args, assoc) = validate(command, args, assoc)?;
    if let Some(result) = cli_cmd::try_run_before_wp_load(command.path, &globals, &args, &assoc) {
        return result;
    }
    if let Some(result) = help::try_run_before_wp_load(command.path, &globals, &args, &assoc) {
        return result;
    }
    if let Some(result) = config::try_run_before_wp_load(command.path, &globals, &args, &assoc) {
        return result;
    }
    if let Some(result) = i18n::try_run_before_wp_load(command.path, &globals, &args, &assoc) {
        return result;
    }
    if let Some(result) = package::try_run_before_wp_load(command.path, &globals, &args, &assoc) {
        return result;
    }
    if let Some(result) = eval_import::try_run_before_wp_load(command.path, &globals, &args, &assoc)
    {
        return result;
    }
    if let Some(result) = core::try_run_before_wp_load(command.path, &globals, &args, &assoc) {
        return result;
    }
    if let Some(result) = db::try_run_after_wp_config_load(command.path, &globals, &args, &assoc) {
        return result;
    }
    let (ctx, db_config) = boot(&globals, command.path)?;
    let mut cli = Cli {
        ctx,
        db_config,
        quiet: globals.quiet,
        server_name_set: false,
        root: {
            let root = globals.path.clone().unwrap_or_else(|| PathBuf::from("."));
            root.canonicalize().unwrap_or(root)
        },
    };
    if let Some(user_arg) = &globals.user {
        let uid = user::fetch_check(&mut cli, user_arg)?;
        wprs_rest::RestContext::set_current_user(&mut cli.ctx, uid as u64);
    }
    run(&mut cli, &args, &assoc)
}

/// `wprs wp <name> ...` for a command registered by an active compiled-in
/// plugin (`WP_CLI::add_command` from the plugin's load hook).
fn run_plugin_command(
    globals: &Globals,
    top: &str,
    rest: &[String],
    assoc: &Assoc,
) -> Result<(), Halt> {
    let (mut ctx, db_config) = boot(globals, top)?;
    if let Some(user_arg) = &globals.user {
        let mut cli = Cli {
            ctx,
            db_config,
            quiet: globals.quiet,
            server_name_set: false,
            root: {
                let root = globals.path.clone().unwrap_or_else(|| PathBuf::from("."));
                root.canonicalize().unwrap_or(root)
            },
        };
        let uid = user::fetch_check(&mut cli, user_arg)?;
        wprs_rest::RestContext::set_current_user(&mut cli.ctx, uid as u64);
        ctx = cli.ctx;
    }
    wprs_runtime::load_active_plugins(&mut ctx)
        .map_err(|e| error(&format!("wprs: could not load plugins: {e}")))?;
    if let Some(cmd) = ctx.plugin_extensions.find_cli_command(top) {
        let mut flags = std::collections::HashMap::new();
        for (k, v) in &assoc.0 {
            let val = match v {
                Arg::Str(s) => s.clone(),
                Arg::Bool(true) => "true".to_string(),
                Arg::Bool(false) => "false".to_string(),
            };
            flags.insert(k.clone(), val);
        }
        return match (cmd.handler)(&mut ctx, rest, &flags) {
            Ok(out) => {
                if !out.is_empty() && !globals.quiet {
                    let mut stdout = std::io::stdout().lock();
                    let _ = stdout.write_all(out.as_bytes());
                    if !out.ends_with('\n') {
                        let _ = stdout.write_all(b"\n");
                    }
                }
                Ok(())
            }
            Err(msg) => Err(error(&msg)),
        };
    }
    let Some(command) = ctx.plugin_extensions.find_structured_cli_command(top) else {
        return Err(unsupported(format_args!("'wp {top}' yet")));
    };
    let mut argv: Vec<String> = rest.to_vec();
    for (name, value) in assoc.iter() {
        argv.push(match value {
            Arg::Str(v) => format!("--{name}={v}"),
            Arg::Bool(true) => format!("--{name}"),
            Arg::Bool(false) => format!("--no-{name}"),
        });
    }
    let outcome = (command.handler)(&mut ctx, &wprs_sdk::CliArgs::parse(&argv));
    if !outcome.stdout.is_empty() && !globals.quiet {
        let _ = std::io::stdout()
            .lock()
            .write_all(outcome.stdout.as_bytes());
    }
    if !outcome.stderr.is_empty() {
        let _ = std::io::stderr()
            .lock()
            .write_all(outcome.stderr.as_bytes());
    }
    if outcome.exit_code == 0 {
        Ok(())
    } else {
        Err(Halt(outcome.exit_code))
    }
}

pub(crate) fn read_db_config(globals: &Globals) -> Result<wprs_db::DatabaseConfig, Halt> {
    let config = match (&globals.config, &globals.path) {
        (Some(config), _) => config.clone(),
        (None, Some(path)) => path.join("wprs.toml"),
        (None, None) => std::env::var_os("WPRS_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("wprs.toml")),
    };
    Ok(wprs_runtime::config::Config::read(Path::new(&config))
        .map_err(|e| error(&format!("wprs: could not boot the site: {e}")))?
        .database)
}

/// The booted site's request context (ADR 0016: a logged-out GET of `/`).
fn boot(globals: &Globals, command: &str) -> Result<(Ctx, wprs_db::DatabaseConfig), Halt> {
    let root = globals.path.clone().unwrap_or_else(|| PathBuf::from("."));
    let config = match (&globals.config, &globals.path) {
        (Some(config), _) => config.clone(),
        (None, Some(path)) => path.join("wprs.toml"),
        (None, None) => std::env::var_os("WPRS_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("wprs.toml")),
    };
    let db_config = read_db_config(globals)?;
    let boot = wprs_runtime::boot(Path::new(&config), &root, 1)
        .map_err(|e| error(&format!("wprs: could not boot the site: {e}")))?;
    if boot.is_setup() {
        return Err(unsupported("commands on a site that is not installed"));
    }
    let connection = boot
        .database
        .connection()
        .map_err(|e| error(&format!("wprs: database connection failed: {e}")))?;
    // Without --url WP-CLI leaves $_SERVER['REQUEST_URI'] unset, so
    // wp_fix_server_vars makes it ''.
    let mut ctx = Ctx::booted(&boot, "GET", connection);
    ctx.request_uri = if globals.url {
        b"/".to_vec()
    } else {
        Vec::new()
    };
    // Runner::load_wordpress: without --user, kses_remove_filters on init.
    if globals.user.is_none() {
        wprs_theme::ThemeContext::theme_state(&mut ctx)
            .features
            .get_mut::<wprs_rest::KsesFiltersRemoved>()
            .0 = true;
    }
    // WP_CLI::Runner defines WP_INSTALLING for these commands. In that mode
    // WP_Recovery_Mode::initialize does not schedule its cleanup event.
    let installing = matches!(
        command,
        "core is-installed" | "core update-db" | "core install" | "core multisite-install"
    );
    init::core_cron_events(&mut ctx, installing)?;
    init::core_block_css_files(&mut ctx, &root)?;
    init::check_theme_switched(&mut ctx)?;
    Ok((ctx, db_config))
}

#[derive(Debug)]
pub(crate) enum Kind {
    Positional,
    Assoc,
    Flag,
    Generic,
}

/// One SynopsisParser token.
#[derive(Debug)]
pub(crate) struct Spec {
    pub kind: Kind,
    pub name: String,
    pub optional: bool,
    pub repeating: bool,
    pub value_optional: bool,
}

pub(crate) fn parse_synopsis(synopsis: &str) -> Vec<Spec> {
    synopsis
        .split_whitespace()
        .map(|token| {
            let (token, optional) = match token.strip_prefix('[') {
                Some(inner) if token.ends_with(']') => (&inner[..inner.len() - 1], true),
                _ => (token, false),
            };
            let (token, repeating) = match token.strip_suffix("...") {
                Some(t) => (t, true),
                None => (token, false),
            };
            let mut spec = Spec {
                kind: Kind::Positional,
                name: String::new(),
                optional,
                repeating,
                value_optional: false,
            };
            if let Some(name) = token.strip_prefix('<').and_then(|t| t.strip_suffix('>')) {
                spec.name = name.into();
            } else if token.starts_with("--<") {
                spec.kind = Kind::Generic;
            } else if let Some(rest) = token.strip_prefix("--") {
                if let Some((name, _)) = rest.split_once("[=") {
                    spec.kind = Kind::Assoc;
                    spec.name = name.into();
                    spec.value_optional = true;
                } else if let Some((name, _)) = rest.split_once('=') {
                    spec.kind = Kind::Assoc;
                    spec.name = name.into();
                } else {
                    spec.kind = Kind::Flag;
                    spec.name = rest.into();
                }
            }
            spec
        })
        .collect()
}

/// Ordered PHP-array-like error list: keyed entries replace in place.
#[derive(Default)]
struct Errors(Vec<(Option<String>, String)>);

impl Errors {
    fn keyed(&mut self, key: &str, message: String) {
        match self.0.iter_mut().find(|(k, _)| k.as_deref() == Some(key)) {
            Some(entry) => entry.1 = message,
            None => self.0.push((Some(key.to_string()), message)),
        }
    }
}

/// WP_CLI\Dispatcher\Subcommand::validate_args.
fn validate(
    command: &Command,
    mut args: Vec<String>,
    mut assoc: Assoc,
) -> Result<(Vec<String>, Assoc), Halt> {
    // `if ( ! $synopsis ) return array( $args, $assoc_args, $extra_args );`
    if command.synopsis.is_empty() {
        return Ok((args, assoc));
    }
    let spec = parse_synopsis(command.synopsis);
    let param = |name: &str| command.params.iter().find(|p| p.name == name);
    let positional = || spec.iter().filter(|s| matches!(s.kind, Kind::Positional));
    if args.len() < positional().filter(|s| !s.optional).count() {
        let _ = writeln!(
            std::io::stdout().lock(),
            "usage: wp {} {}",
            command.path,
            command.synopsis
        );
        return Err(Halt(1));
    }
    if !positional().any(|s| s.repeating) {
        let known = positional().count();
        if args.len() > known {
            return Err(error(&format!(
                "Too many positional arguments: {}",
                args[known..].join(" ")
            )));
        }
    }
    let mut fatal = Errors::default();
    let mut warnings = Errors::default();
    let mut i = 0;
    for s in &spec {
        match s.kind {
            Kind::Positional => {
                let docs = param(&s.name);
                if i >= args.len()
                    && let Some(default) = docs.and_then(|p| p.default)
                {
                    args.push(default.into());
                }
                if let Some(docs) = docs.filter(|p| !p.options.is_empty()) {
                    let invalid = |v: &String| !docs.options.contains(&v.as_str());
                    if s.repeating {
                        if args[i.min(args.len())..].iter().any(invalid) {
                            return Err(error("Invalid value specified for positional arg."));
                        }
                    } else if args.get(i).is_some_and(invalid) {
                        return Err(error("Invalid value specified for positional arg."));
                    }
                }
                i += 1;
            }
            Kind::Assoc => {
                let docs = param(&s.name);
                if assoc.get(&s.name).is_none()
                    && let Some(default) = docs.and_then(|p| p.default)
                {
                    assoc.set(&s.name, Arg::Str(default.into()));
                }
                if let (Some(value), Some(docs)) = (assoc.get(&s.name), docs)
                    && !docs.options.is_empty()
                {
                    // Loose in_array(): true equals any non-empty option.
                    let valid = match value {
                        Arg::Bool(b) => *b,
                        Arg::Str(v) => {
                            docs.options.contains(&v.as_str()) || {
                                let values: Vec<&str> = v.split(',').map(str::trim).collect();
                                values.len() > 1 && values.iter().all(|v| docs.options.contains(v))
                            }
                        }
                    };
                    if !valid {
                        fatal.keyed(&s.name, format!("Invalid value specified for '{}'", s.name));
                    }
                }
            }
            _ => {}
        }
    }
    // SynopsisValidator::validate_assoc.
    let mut to_unset = Vec::new();
    for s in spec.iter().filter(|s| matches!(s.kind, Kind::Assoc)) {
        match assoc.get(&s.name) {
            None if !s.optional => fatal.keyed(&s.name, format!("missing --{} parameter", s.name)),
            Some(Arg::Bool(true)) if !s.value_optional => {
                let message = format!("--{} parameter needs a value", s.name);
                if s.optional {
                    warnings.keyed(&s.name, message);
                } else {
                    fatal.keyed(&s.name, message);
                }
                to_unset.push(s.name.clone());
            }
            _ => {}
        }
    }
    // SynopsisValidator::unknown_assoc.
    if !spec.iter().any(|s| matches!(s.kind, Kind::Generic)) {
        let known: Vec<&str> = spec
            .iter()
            .filter(|s| matches!(s.kind, Kind::Assoc | Kind::Flag))
            .map(|s| s.name.as_str())
            .collect();
        let mut parameters: Vec<&str> = spec.iter().map(|s| s.name.as_str()).collect();
        for global in GLOBALS {
            if !parameters.contains(global) {
                parameters.push(global);
            }
        }
        for (key, _) in &assoc.0 {
            if !known.contains(&key.as_str()) {
                let suggestion = suggestion(key, &parameters);
                fatal.0.push((
                    None,
                    format!(
                        "unknown --{key} parameter{}",
                        if suggestion.is_empty() {
                            String::new()
                        } else {
                            format!("\nDid you mean '--{suggestion}'?")
                        }
                    ),
                ));
            }
        }
    }
    if !fatal.0.is_empty() {
        let mut out = String::from("Parameter errors:");
        for (key, message) in &fatal.0 {
            out.push_str("\n ");
            out.push_str(message);
            if let Some(desc) = key.as_deref().and_then(param).map(|p| p.desc)
                && !desc.is_empty()
            {
                out.push_str(&format!(" ({desc})"));
            }
        }
        return Err(error(&out));
    }
    for (_, message) in warnings.0 {
        warning(&message);
    }
    for key in to_unset {
        assoc.remove(&key);
    }
    Ok((args, assoc))
}

/// WP_CLI\Utils\get_suggestion with threshold 2.
fn suggestion<'a>(target: &str, options: &[&'a str]) -> &'a str {
    const MAP: &[(&str, &str)] = &[
        ("add", "create"),
        ("check", "check-update"),
        ("capability", "cap"),
        ("clear", "flush"),
        ("decrement", "decr"),
        ("del", "delete"),
        ("directory", "dir"),
        ("exec", "eval"),
        ("exec-file", "eval-file"),
        ("increment", "incr"),
        ("language", "locale"),
        ("lang", "locale"),
        ("new", "create"),
        ("number", "count"),
        ("remove", "delete"),
        ("regen", "regenerate"),
        ("rep", "replace"),
        ("repl", "replace"),
        ("trash", "delete"),
        ("v", "version"),
    ];
    if let Some((_, mapped)) = MAP.iter().find(|(from, _)| *from == target)
        && let Some(option) = options.iter().find(|o| **o == *mapped)
    {
        return option;
    }
    // asort() is stable: the first option with the smallest distance.
    let best = options
        .iter()
        .map(|o| (levenshtein(o.as_bytes(), target.as_bytes()), *o))
        .min_by_key(|(d, _)| *d);
    match best {
        Some((distance, option)) if distance <= 2 && option != target => option,
        _ => "",
    }
}

fn levenshtein(a: &[u8], b: &[u8]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let current = row[j + 1];
            row[j + 1] = (previous + usize::from(ca != cb))
                .min(row[j] + 1)
                .min(current + 1);
            previous = current;
        }
    }
    row[b.len()]
}

/// WP_CLI::get_value_from_arg_or_stdin.
pub(crate) fn arg_or_stdin(args: &[String], index: usize) -> Vec<u8> {
    match args.get(index) {
        Some(arg) => arg.clone().into_bytes(),
        None => {
            let mut raw = Vec::new();
            let _ = std::io::stdin().lock().read_to_end(&mut raw);
            raw
        }
    }
}

/// WP_CLI\Utils\has_stdin: PHP stream_select()s stdin with a zero
/// timeout. Without unsafe code wprs cannot poll, so any non-terminal stdin
/// (a pipe, a file, /dev/null) counts as readable; this differs only for a
/// pipe whose writer has not written or closed yet.
pub(crate) fn has_stdin() -> bool {
    use std::io::IsTerminal;
    !std::io::stdin().is_terminal()
}

/// WP_CLI::confirm without `--yes`: asks on STDOUT, exits 0 unless the
/// STDIN line is "y".
pub(crate) fn confirm(question: &str) -> Result<(), Halt> {
    format::out(format!("{question} [y/n] ").as_bytes());
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    if answer.trim().to_lowercase() != "y" {
        return Err(Halt(0));
    }
    Ok(())
}

/// WP_CLI::read_value.
pub(crate) fn read_value(cli: &mut Cli, raw: Vec<u8>, assoc: &Assoc) -> Result<Value, Halt> {
    if assoc.get("format") != Some(&Arg::Str("json".into())) {
        return Ok(Value::String(raw));
    }
    match serde_json::from_slice::<serde_json::Value>(&raw) {
        Ok(value) if !value.is_null() => Ok(Value::from_json(value)),
        _ => Err(cli.error(&format!("Invalid JSON: {}", String::from_utf8_lossy(&raw)))),
    }
}

/// WP_CLI::print_value.
pub(crate) fn print_value(value: &Value, assoc: &Assoc) -> Result<(), Halt> {
    let format = assoc
        .get("format")
        .map(format::arg_string)
        .unwrap_or_default();
    format::print_value(&stored_objects(value), &format)
}

/// The value as PHP holds it: stored `{"__php_class", "__php_properties"}`
/// maps (SPEC 5.3) become objects again, as unserialize() makes them.
pub(crate) fn stored_objects(value: &Value) -> Value {
    if let Some((class, properties)) = wprs_runtime::admin::themes::stored_object(value) {
        return Value::Object {
            class,
            properties: map_values(&properties),
        };
    }
    match value {
        Value::Array(array) => Value::Array(map_values(array)),
        Value::Object { class, properties } => Value::Object {
            class: class.clone(),
            properties: map_values(properties),
        },
        scalar => scalar.clone(),
    }
}

fn map_values(array: &PhpArray) -> PhpArray {
    let mut out = PhpArray::new();
    for (key, item) in array.iter() {
        out.insert(key.clone(), stored_objects(item));
    }
    out
}

fn export_string(s: &[u8], out: &mut Vec<u8>) {
    out.push(b'\'');
    for &b in s {
        match b {
            b'\'' | b'\\' => out.extend_from_slice(&[b'\\', b]),
            0 => out.extend_from_slice(b"' . \"\\0\" . '"),
            _ => out.push(b),
        }
    }
    out.push(b'\'');
}

/// PHP 8.3 var_export() of a float (serialize_precision = -1, always with a
/// decimal point or exponent, uppercase E).
fn export_float(value: f64, out: &mut Vec<u8>) {
    if value.is_nan() {
        out.extend_from_slice(b"NAN");
        return;
    }
    if value.is_infinite() {
        out.extend_from_slice(if value.is_sign_negative() {
            b"-INF"
        } else {
            b"INF"
        });
        return;
    }
    if value == 0.0 {
        out.extend_from_slice(if value.is_sign_negative() {
            b"-0.0"
        } else {
            b"0.0"
        });
        return;
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').expect("scientific format");
    let exponent: i32 = exponent.parse().expect("scientific exponent");
    let text = if !(-4..17).contains(&exponent) {
        let fraction = if mantissa.contains('.') { "" } else { ".0" };
        format!("{sign}{mantissa}{fraction}E{exponent:+}")
    } else {
        let digits = mantissa.replace('.', "");
        let point = exponent + 1;
        if point <= 0 {
            format!("{sign}0.{}{digits}", "0".repeat((-point) as usize))
        } else if point as usize >= digits.len() {
            format!(
                "{sign}{digits}{}.0",
                "0".repeat(point as usize - digits.len())
            )
        } else {
            let (whole, fraction) = digits.split_at(point as usize);
            format!("{sign}{whole}.{fraction}")
        }
    };
    out.extend_from_slice(text.as_bytes());
}

/// Strip PHP's `\0*\0` (protected) or `\0Class\0` (private) property prefix.
fn unmangle_property_key(s: &[u8]) -> &[u8] {
    if let Some(rest) = s.strip_prefix(b"\0")
        && let Some(end) = rest.iter().position(|&b| b == 0)
    {
        return &rest[end + 1..];
    }
    s
}

/// PHP's var_export( $value, true ) (php_var_export_ex).
pub(crate) fn var_export(value: &Value, level: usize, out: &mut Vec<u8>) -> Result<(), Halt> {
    match value {
        Value::Null => out.extend_from_slice(b"NULL"),
        Value::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Value::Int(n) => out.extend_from_slice(n.to_string().as_bytes()),
        Value::Float(f) => export_float(*f, out),
        Value::String(s) => export_string(s, out),
        Value::Object { class, properties } if class.eq_ignore_ascii_case("stdClass") => {
            // PHP 7.3+: `(object) array(` with properties at level + 2.
            if level > 1 {
                out.push(b'\n');
                out.extend(std::iter::repeat_n(b' ', level - 1));
            }
            out.extend_from_slice(b"(object) array(\n");
            for (key, item) in properties.iter() {
                out.extend(std::iter::repeat_n(b' ', level + 2));
                match key {
                    Key::Int(n) => out.extend_from_slice(n.to_string().as_bytes()),
                    Key::String(s) => export_string(s, out),
                }
                out.extend_from_slice(b" => ");
                var_export(item, level + 2, out)?;
                out.extend_from_slice(b",\n");
            }
            if level > 1 {
                out.extend(std::iter::repeat_n(b' ', level - 1));
            }
            out.push(b')');
        }
        Value::Object { class, properties } => {
            // PHP 7.3+: `\Class::__set_state(array(` with properties at level + 2.
            if level > 1 {
                out.push(b'\n');
                out.extend(std::iter::repeat_n(b' ', level - 1));
            }
            if !class.starts_with('\\') {
                out.push(b'\\');
            }
            out.extend_from_slice(class.as_bytes());
            out.extend_from_slice(b"::__set_state(array(\n");
            for (key, item) in properties.iter() {
                out.extend(std::iter::repeat_n(b' ', level + 2));
                match key {
                    Key::Int(n) => out.extend_from_slice(n.to_string().as_bytes()),
                    Key::String(s) => export_string(unmangle_property_key(s), out),
                }
                out.extend_from_slice(b" => ");
                var_export(item, level + 2, out)?;
                out.extend_from_slice(b",\n");
            }
            if level > 1 {
                out.extend(std::iter::repeat_n(b' ', level - 1));
            }
            out.extend_from_slice(b"))");
        }
        Value::Array(array) => {
            if level > 1 {
                out.push(b'\n');
                out.extend(std::iter::repeat_n(b' ', level - 1));
            }
            out.extend_from_slice(b"array (\n");
            for (key, item) in array.iter() {
                out.extend(std::iter::repeat_n(b' ', level + 1));
                match key {
                    Key::Int(n) => out.extend_from_slice(n.to_string().as_bytes()),
                    Key::String(s) => export_string(s, out),
                }
                out.extend_from_slice(b" => ");
                var_export(item, level + 2, out)?;
                out.extend_from_slice(b",\n");
            }
            if level > 1 {
                out.extend(std::iter::repeat_n(b' ', level - 1));
            }
            out.push(b')');
        }
    }
    Ok(())
}

/// Utils\past_tense_verb() for the verbs used here.
fn past_tense(verb: &str) -> String {
    match verb {
        "reset" => "reset".into(),
        verb => match verb.strip_suffix('e') {
            Some(stem) => format!("{stem}ed"),
            None => format!("{verb}ed"),
        },
    }
}

fn ucfirst(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

/// Utils\report_batch_operation_results( $noun, $verb, $total,
/// $successes, $failures, $skips ).
pub(crate) fn report_batch(
    cli: &mut Cli,
    noun: &str,
    verb: &str,
    total: usize,
    successes: usize,
    failures: usize,
    skips: Option<usize>,
) -> Result<(), Halt> {
    let plural = format!("{noun}s");
    let past = past_tense(verb);
    if failures > 0 {
        let detail = match skips {
            None => String::new(),
            Some(0) => format!(" ({failures} failed)"),
            Some(skips) => format!(" ({failures} failed, {skips} skipped)"),
        };
        return Err(if successes > 0 {
            cli.error(&format!(
                "Only {past} {successes} of {total} {plural}{detail}."
            ))
        } else {
            cli.error(&format!("No {plural} {past}{detail}."))
        });
    }
    let skipped = match skips {
        Some(skips) if skips > 0 => format!(" ({skips} skipped)"),
        _ => String::new(),
    };
    if successes > 0 || skips.unwrap_or(0) > 0 {
        cli.success(&format!(
            "{} {successes} of {total} {plural}{skipped}.",
            ucfirst(&past)
        ));
    } else {
        let message = if total > 1 {
            ucfirst(&plural)
        } else {
            ucfirst(noun)
        };
        cli.success(&format!("{message} already {past}."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_paths_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for command in TABLES.iter().flat_map(|t| t.iter()) {
            assert!(seen.insert(command.path), "duplicate {}", command.path);
            if let Some(alias) = command.alias {
                let parent = command.path.split(' ').next().unwrap();
                assert!(seen.insert(Box::leak(format!("{parent} {alias}").into_boxed_str())));
            }
        }
    }

    #[test]
    fn parses_like_wp_cli() {
        let (positional, assoc) = parse_args(
            [
                "option",
                "get",
                "x",
                "--format=json",
                "--no-color",
                "--quiet",
                "--format=yaml",
            ]
            .map(String::from)
            .to_vec(),
        );
        assert_eq!(positional, ["option", "get", "x"]);
        assert_eq!(assoc.str("format"), Some("yaml"));
        assert_eq!(assoc.get("color"), Some(&Arg::Bool(false)));
        assert_eq!(assoc.get("quiet"), Some(&Arg::Bool(true)));
    }

    #[test]
    fn suggestions() {
        assert_eq!(suggestion("gte", &["add", "get", "list"]), "get");
        assert_eq!(suggestion("formt", &["key", "format", "path"]), "format");
        assert_eq!(suggestion("zzzzzz", &["get"]), "");
        assert_eq!(suggestion("remove", &["add", "delete"]), "delete");
    }

    #[test]
    fn var_export_nested() {
        let value = Value::from_json(serde_json::json!({"a": [1, "it's"], "b": true, "c": null}));
        let mut out = Vec::new();
        var_export(&value, 1, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "array (\n  'a' => \n  array (\n    0 => 1,\n    1 => 'it\\'s',\n  ),\n  'b' => true,\n  'c' => NULL,\n)"
        );
    }

    #[test]
    fn var_export_floats_and_objects() {
        for (f, expected) in [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (1.5, "1.5"),
            (1e16, "10000000000000000.0"),
            (1e17, "1.0E+17"),
            (0.0001, "0.0001"),
            (1e-5, "1.0E-5"),
            (f64::INFINITY, "INF"),
            (f64::NEG_INFINITY, "-INF"),
            (f64::NAN, "NAN"),
        ] {
            let mut out = Vec::new();
            var_export(&Value::Float(f), 1, &mut out).unwrap();
            assert_eq!(String::from_utf8(out).unwrap(), expected);
        }
        let mut props = PhpArray::new();
        props.insert(Key::from_bytes(b"a".to_vec()), Value::Int(1));
        props.insert(Key::from_bytes(b"\0*\0b".to_vec()), Value::Int(2));
        props.insert(Key::from_bytes(b"\0Bar\0c".to_vec()), Value::Int(3));
        let obj = Value::Object {
            class: "Bar".into(),
            properties: props,
        };
        let mut out = Vec::new();
        var_export(&obj, 1, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\\Bar::__set_state(array(\n   'a' => 1,\n   'b' => 2,\n   'c' => 3,\n))"
        );
    }
}
