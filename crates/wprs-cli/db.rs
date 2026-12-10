//! `wp db` (wp-cli/db-command DB_Command, WP-CLI 2.11.0).
//!
//! Ported: `prefix`, `tables`, `columns`, `size`, `search`, `query`, `check`,
//! `optimize`, `repair`, `export`, `import`, `clean`, `reset`, `create`, and
//! `drop`. Interactive `cli` stays listed for exact usage and fails explicitly.

use super::format::{Formatter, arg_string, out, truthy};
use super::{Arg, Assoc, Cli, Command, Halt, Param, unsupported};
use std::io::Write;
use std::process::{Command as ProcessCommand, Stdio};
use std::time::Instant;
use wprs_php::{Key, PhpArray, Value};

const MYSQL_ARGS: &str = "[--dbuser=<value>] [--dbpass=<value>] [--<field>=<value>] [--defaults]";

const SQL_INCOMPATIBLE_MODES: &[&str] = &[
    "NO_ZERO_DATE",
    "ONLY_FULL_GROUP_BY",
    "STRICT_TRANS_TABLES",
    "STRICT_ALL_TABLES",
    "TRADITIONAL",
    "ANSI",
];

/// Valid percent color code letters from `\cli\Colors::getColors()`.
const VALID_COLOR_LETTERS: &[u8] = b"ygbrpmcwknYGBRPMCWKN32415670FU89_";

pub(super) static COMMANDS: &[Command] = &[
    Command {
        path: "db check",
        alias: None,
        synopsis: MYSQL_ARGS,
        params: &[],
        run: Some(check),
    },
    Command {
        path: "db clean",
        alias: None,
        synopsis: "[--dbuser=<value>] [--dbpass=<value>] [--yes] [--defaults]",
        params: &[],
        run: Some(clean),
    },
    Command {
        path: "db cli",
        alias: Some("connect"),
        synopsis: "[--database=<database>] [--default-character-set=<character-set>] [--dbuser=<value>] [--dbpass=<value>] [--<field>=<value>] [--defaults]",
        params: &[],
        run: Some(db_cli),
    },
    Command {
        path: "db columns",
        alias: None,
        synopsis: "<table> [--format]",
        params: &[],
        run: Some(columns),
    },
    Command {
        path: "db create",
        alias: None,
        synopsis: "[--dbuser=<value>] [--dbpass=<value>] [--defaults]",
        params: &[],
        run: Some(create_unreachable),
    },
    Command {
        path: "db drop",
        alias: None,
        synopsis: "[--dbuser=<value>] [--dbpass=<value>] [--yes] [--defaults]",
        params: &[],
        run: Some(drop_unreachable),
    },
    Command {
        path: "db export",
        alias: Some("dump"),
        synopsis: "[<file>] [--dbuser=<value>] [--dbpass=<value>] [--<field>=<value>] [--tables=<tables>] [--exclude_tables=<tables>] [--include-tablespaces] [--porcelain] [--defaults]",
        params: &[],
        run: Some(export),
    },
    Command {
        path: "db import",
        alias: None,
        synopsis: "[<file>] [--dbuser=<value>] [--dbpass=<value>] [--<field>=<value>] [--skip-optimization] [--defaults]",
        params: &[],
        run: Some(import),
    },
    Command {
        path: "db optimize",
        alias: None,
        synopsis: MYSQL_ARGS,
        params: &[],
        run: Some(optimize),
    },
    Command {
        path: "db prefix",
        alias: None,
        synopsis: "",
        params: &[],
        run: Some(prefix),
    },
    Command {
        path: "db query",
        alias: None,
        synopsis: "[<sql>] [--dbuser=<value>] [--dbpass=<value>] [--<field>=<value>] [--defaults]",
        params: &[],
        run: Some(query),
    },
    Command {
        path: "db repair",
        alias: None,
        synopsis: MYSQL_ARGS,
        params: &[],
        run: Some(repair),
    },
    Command {
        path: "db reset",
        alias: None,
        synopsis: "[--dbuser=<value>] [--dbpass=<value>] [--yes] [--defaults]",
        params: &[],
        run: Some(reset),
    },
    Command {
        path: "db search",
        alias: None,
        synopsis: "<search> [<tables>...] [--network] [--all-tables-with-prefix] [--all-tables] [--before_context=<num>] [--after_context=<num>] [--regex] [--regex-flags=<regex-flags>] [--regex-delimiter=<regex-delimiter>] [--table_column_once] [--one_line] [--matches_only] [--stats] [--table_column_color=<color_code>] [--id_color=<color_code>] [--match_color=<color_code>] [--fields=<fields>] [--format=<format>]",
        params: &[
            Param {
                name: "before_context",
                desc: "Number of characters to display before the match.",
                options: &[],
                default: Some("40"),
            },
            Param {
                name: "after_context",
                desc: "Number of characters to display after the match.",
                options: &[],
                default: Some("40"),
            },
        ],
        run: Some(search),
    },
    Command {
        path: "db size",
        alias: None,
        synopsis: "[--size_format=<format>] [--tables] [--human-readable] [--format=<format>] [--scope=<scope>] [--network] [--decimals=<decimals>] [--all-tables-with-prefix] [--all-tables] [--order=<order>] [--orderby=<orderby>]",
        params: &[
            Param {
                name: "size_format",
                desc: "Display the database size only, as a bare number.",
                options: &[
                    "b", "kb", "mb", "gb", "tb", "B", "KB", "KiB", "MB", "MiB", "GB", "GiB", "TB",
                    "TiB",
                ],
                default: None,
            },
            Param {
                name: "format",
                desc: "Render output in a particular format.",
                options: &["table", "csv", "json", "yaml"],
                default: None,
            },
            Param {
                name: "order",
                desc: "Ascending or Descending order.",
                options: &["asc", "desc"],
                default: Some("asc"),
            },
            Param {
                name: "orderby",
                desc: "Order by fields.",
                options: &["name", "size"],
                default: Some("name"),
            },
        ],
        run: Some(size),
    },
    Command {
        path: "db tables",
        alias: None,
        synopsis: "[<table>...] [--scope=<scope>] [--network] [--all-tables-with-prefix] [--all-tables] [--format=<format>]",
        params: &[Param {
            name: "format",
            desc: "Render output in a particular format.",
            options: &["list", "csv"],
            default: Some("list"),
        }],
        run: Some(tables),
    },
];

fn flag(assoc: &Assoc, name: &str, default: bool) -> bool {
    assoc.get(name).map_or(default, |a| truthy(&arg_string(a)))
}

fn esc_sql_ident(ident: &str) -> String {
    format!("`{}`", ident.replace('`', "``"))
}

fn quote_sql(value: &[u8]) -> Result<String, Halt> {
    let escaped = wprs_db::esc_sql(value);
    let text =
        String::from_utf8(escaped).map_err(|_| unsupported("wp db SQL with non-UTF-8 values"))?;
    Ok(format!("'{text}'"))
}

fn esc_like(value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    for &b in value {
        if matches!(b, b'_' | b'%' | b'\\') {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

/// DB_Command::prefix: `WP_CLI::log( $wpdb->prefix )`.
fn prefix(cli: &mut Cli, _args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    let prefix = cli.ctx.database.prefix().to_string();
    cli.log(prefix.as_bytes());
    Ok(())
}

/// DB_Command::tables.
fn tables(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let mut assoc = assoc.clone();
    let format = assoc.remove("format").map(|a| arg_string(&a));
    let tables = super::search_replace::table_names(cli, args, &assoc)?;
    if format.as_deref() == Some("csv") {
        cli.line(tables.join(",").as_bytes());
    } else {
        for table in tables {
            cli.line(table.as_bytes());
        }
    }
    Ok(())
}

/// DB_Command::columns.
fn columns(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let table = &args[0];
    if table.contains('*') || table.contains('?') {
        // wp_get_table_names() accepts the pattern, then the unescaped
        // `SHOW COLUMNS FROM` fails in $wpdb.
        return Err(unsupported("wp db columns with a wildcard table name"));
    }
    let mut all_tables = Assoc::default();
    all_tables.set("all-tables", Arg::Bool(true));
    super::search_replace::table_names(cli, std::slice::from_ref(table), &all_tables)?;
    let database = cli.ctx.database.clone();
    let rows = database
        .query_rows(
            &mut cli.ctx.connection,
            &format!("SHOW COLUMNS FROM {table}"),
        )
        .map_err(|e| super::error(&format!("wprs: the columns query failed: {e}")))?;
    let items: Vec<PhpArray> = rows
        .into_iter()
        .map(|row| {
            let mut item = PhpArray::new();
            for (name, value) in row {
                item.insert(
                    Key::from_bytes(name.into_bytes()),
                    value.map_or(Value::Null, Value::String),
                );
            }
            item
        })
        .collect();
    // `new Formatter( [ 'format' => $format ], $fields )`: only --format
    // reaches it. A bare `--format` is true, which `switch` matches against
    // 'count' first; an absent one is null, which isset() skips.
    let mut format_args = Assoc::default();
    match assoc.get("format") {
        None => {}
        Some(Arg::Bool(true)) => format_args.set("format", Arg::Str("count".into())),
        Some(arg) => format_args.set("format", arg.clone()),
    }
    let mut formatter = Formatter::new(
        &format_args,
        &["Field", "Type", "Null", "Key", "Default", "Extra"],
    );
    formatter.display_items(cli, items)
}

/// Dispatches `@when after_wp_config_load` `wp db` subcommands before WordPress
/// boots so they work even when tables or the database itself do not exist yet.
pub(super) fn try_run_after_wp_config_load(
    path: &str,
    globals: &super::Globals,
    args: &[String],
    assoc: &Assoc,
) -> Option<Result<(), Halt>> {
    if !matches!(
        path,
        "db cli"
            | "db create"
            | "db drop"
            | "db reset"
            | "db export"
            | "db import"
            | "db query"
            | "db check"
            | "db optimize"
            | "db repair"
    ) {
        return None;
    }
    let db_config = match super::read_db_config(globals) {
        Ok(cfg) => cfg,
        Err(h) => return Some(Err(h)),
    };
    let quiet = globals.quiet;
    let res = match path {
        "db cli" => cli_cfg(&db_config, assoc),
        "db create" => create_cfg(&db_config, quiet, assoc),
        "db drop" => drop_cfg(&db_config, quiet, assoc),
        "db reset" => reset_cfg(&db_config, quiet, assoc),
        "db export" => export_cfg(&db_config, quiet, args, assoc),
        "db import" => import_cfg(&db_config, quiet, args, assoc),
        "db query" => query_cfg(&db_config, args, assoc),
        "db check" => check_cfg(&db_config, quiet, assoc),
        "db optimize" => optimize_cfg(&db_config, quiet, assoc),
        "db repair" => repair_cfg(&db_config, quiet, assoc),
        _ => return None,
    };
    Some(res)
}

fn log_line(message: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(message);
    let _ = out.write_all(b"\n");
}

fn log_success(quiet: bool, message: &str) {
    if !quiet {
        log_line(format!("Success: {message}").as_bytes());
    }
}

fn log_warning(quiet: bool, message: &str) {
    if !quiet {
        let _ = writeln!(std::io::stderr().lock(), "Warning: {message}");
    }
}

fn create_unreachable(_cli: &mut Cli, _args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    unreachable!("db create runs in try_run_after_wp_config_load")
}

fn drop_unreachable(_cli: &mut Cli, _args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    unreachable!("db drop runs in try_run_after_wp_config_load")
}

/// DB_Command::check.
fn check(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    check_cfg(&cli.db_config, cli.quiet, assoc)
}

fn check_cfg(db_config: &wprs_db::DatabaseConfig, quiet: bool, assoc: &Assoc) -> Result<(), Halt> {
    let mut assoc = assoc.clone();
    let no_defaults = take_no_defaults_flag(&mut assoc);
    assoc.set("check", Arg::Bool(true));
    run_mysqlcheck_cfg(db_config, no_defaults, &assoc)?;
    log_success(quiet, "Database checked.");
    Ok(())
}

/// DB_Command::optimize.
fn optimize(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    optimize_cfg(&cli.db_config, cli.quiet, assoc)
}

fn optimize_cfg(
    db_config: &wprs_db::DatabaseConfig,
    quiet: bool,
    assoc: &Assoc,
) -> Result<(), Halt> {
    let mut assoc = assoc.clone();
    let no_defaults = take_no_defaults_flag(&mut assoc);
    assoc.set("optimize", Arg::Bool(true));
    run_mysqlcheck_cfg(db_config, no_defaults, &assoc)?;
    log_success(quiet, "Database optimized.");
    Ok(())
}

/// DB_Command::repair.
fn repair(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    repair_cfg(&cli.db_config, cli.quiet, assoc)
}

fn repair_cfg(db_config: &wprs_db::DatabaseConfig, quiet: bool, assoc: &Assoc) -> Result<(), Halt> {
    let mut assoc = assoc.clone();
    let no_defaults = take_no_defaults_flag(&mut assoc);
    assoc.set("repair", Arg::Bool(true));
    run_mysqlcheck_cfg(db_config, no_defaults, &assoc)?;
    log_success(quiet, "Database repaired.");
    Ok(())
}

/// DB_Command::cli (alias `db connect`).
fn db_cli(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    cli_cfg(&cli.db_config, assoc)
}

fn cli_cfg(db_config: &wprs_db::DatabaseConfig, assoc: &Assoc) -> Result<(), Halt> {
    let mut assoc = assoc.clone();
    let no_defaults = take_no_defaults_flag(&mut assoc);
    if assoc.get("database").is_none() {
        assoc.set("database", Arg::Str(db_config.name.clone()));
    }
    let mut base_args = Vec::new();
    if no_defaults {
        base_args.push("--no-defaults".to_string());
    }
    base_args.push("--no-auto-rehash".to_string());
    run_mysql_command_cfg(db_config, "mysql", &base_args, &assoc, true)?;
    Ok(())
}

/// DB_Command::query.
fn query(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    query_cfg(&cli.db_config, args, assoc)
}

fn query_cfg(
    db_config: &wprs_db::DatabaseConfig,
    args: &[String],
    assoc: &Assoc,
) -> Result<(), Halt> {
    let mut assoc = assoc.clone();
    let no_defaults = take_no_defaults_flag(&mut assoc);
    assoc.set("database", Arg::Str(db_config.name.clone()));

    if let Some(sql) = args.first() {
        assoc.set("execute", Arg::Str(sql.clone()));
    }

    if let Some(exec_arg) = assoc.get("execute").cloned() {
        let mode_query = get_sql_mode_query_cfg(db_config, no_defaults)?;
        let sql = arg_string(&exec_arg);
        assoc.set("execute", Arg::Str(format!("{mode_query}{sql}")));
    }

    let mut base_args = Vec::new();
    if no_defaults {
        base_args.push("--no-defaults".to_string());
    }
    base_args.push("--no-auto-rehash".to_string());

    run_mysql_command_cfg(db_config, "mysql", &base_args, &assoc, true)?;
    Ok(())
}

/// Allowed mysql CLI options matching `DB_Command::get_mysql_args()`.
const ALLOWED_MYSQL_OPTIONS: &[&str] = &[
    "auto-rehash",
    "auto-vertical-output",
    "batch",
    "binary-as-hex",
    "binary-mode",
    "bind-address",
    "character-sets-dir",
    "column-names",
    "column-type-info",
    "comments",
    "compress",
    "connect-expired-password",
    "connect_timeout",
    "database",
    "debug",
    "debug-check",
    "debug-info",
    "default-auth",
    "default-character-set",
    "defaults-extra-file",
    "defaults-file",
    "defaults-group-suffix",
    "delimiter",
    "enable-cleartext-plugin",
    "execute",
    "force",
    "get-server-public-key",
    "help",
    "histignore",
    "host",
    "html",
    "ignore-spaces",
    "init-command",
    "line-numbers",
    "local-infile",
    "login-path",
    "max_allowed_packet",
    "max_join_size",
    "named-commands",
    "net_buffer_length",
    "no-beep",
    "one-database",
    "pager",
    "pipe",
    "plugin-dir",
    "port",
    "print-defaults",
    "protocol",
    "quick",
    "raw",
    "reconnect",
    "i-am-a-dummy",
    "safe-updates",
    "secure-auth",
    "select_limit",
    "server-public-key-path",
    "shared-memory-base-name",
    "show-warnings",
    "sigint-ignore",
    "silent",
    "skip-auto-rehash",
    "skip-column-names",
    "skip-line-numbers",
    "skip-named-commands",
    "skip-pager",
    "skip-reconnect",
    "socket",
    "ssl-ca",
    "ssl-capath",
    "ssl-cert",
    "ssl-cipher",
    "ssl-crl",
    "ssl-crlpath",
    "ssl-fips-mode",
    "ssl-key",
    "ssl-mode",
    "syslog",
    "table",
    "tee",
    "tls-version",
    "unbuffered",
    "verbose",
    "version",
    "vertical",
    "wait",
    "xml",
];

fn filtered_mysql_args(assoc: &Assoc, include_database: bool, db_name: &str) -> Assoc {
    let mut out = Assoc::default();
    if include_database {
        out.set("database", Arg::Str(db_name.to_string()));
    }
    if let Some(v) = assoc.get("dbuser") {
        out.set("dbuser", v.clone());
    }
    if let Some(v) = assoc.get("dbpass") {
        out.set("dbpass", v.clone());
    }
    for (k, v) in assoc.iter() {
        if ALLOWED_MYSQL_OPTIONS.contains(&k.as_str()) && truthy(&arg_string(v)) {
            out.set(k, v.clone());
        }
    }
    out
}

/// DB_Command::get_create_query().
fn get_create_query_cfg(db_config: &wprs_db::DatabaseConfig) -> String {
    let mut query = format!("CREATE DATABASE {}", esc_sql_ident(&db_config.name));
    if !db_config.charset.is_empty() {
        query.push_str(&format!(
            " DEFAULT CHARSET {}",
            esc_sql_ident(&db_config.charset)
        ));
    }
    if !db_config.collate.is_empty() {
        query.push_str(&format!(
            " DEFAULT COLLATE {}",
            esc_sql_ident(&db_config.collate)
        ));
    }
    query
}

/// DB_Command::run_query().
fn run_query_cfg(
    db_config: &wprs_db::DatabaseConfig,
    sql: &str,
    assoc: &Assoc,
) -> Result<(), Halt> {
    let mut assoc = assoc.clone();
    let no_defaults = take_no_defaults_flag(&mut assoc);
    let mode_query = get_sql_mode_query_cfg(db_config, no_defaults)?;
    let mut mysql_args = filtered_mysql_args(&assoc, false, &db_config.name);
    mysql_args.set("execute", Arg::Str(format!("{mode_query}{sql}")));
    let mut base_args = Vec::new();
    if no_defaults {
        base_args.push("--no-defaults".to_string());
    }
    base_args.push("--no-auto-rehash".to_string());
    run_mysql_command_cfg(db_config, "mysql", &base_args, &mysql_args, true)?;
    Ok(())
}

/// DB_Command::create.
fn create_cfg(db_config: &wprs_db::DatabaseConfig, quiet: bool, assoc: &Assoc) -> Result<(), Halt> {
    let create_sql = get_create_query_cfg(db_config);
    run_query_cfg(db_config, &create_sql, assoc)?;
    log_success(quiet, "Database created.");
    Ok(())
}

/// DB_Command::drop.
fn drop_cfg(db_config: &wprs_db::DatabaseConfig, quiet: bool, assoc: &Assoc) -> Result<(), Halt> {
    if !flag(assoc, "yes", false) {
        super::confirm(&format!(
            "Are you sure you want to drop the '{}' database?",
            db_config.name
        ))?;
    }
    let drop_sql = format!("DROP DATABASE {}", esc_sql_ident(&db_config.name));
    run_query_cfg(db_config, &drop_sql, assoc)?;
    log_success(quiet, "Database dropped.");
    Ok(())
}

/// DB_Command::reset.
fn reset(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    reset_cfg(&cli.db_config, cli.quiet, assoc)
}

fn reset_cfg(db_config: &wprs_db::DatabaseConfig, quiet: bool, assoc: &Assoc) -> Result<(), Halt> {
    if !flag(assoc, "yes", false) {
        super::confirm(&format!(
            "Are you sure you want to reset the '{}' database?",
            db_config.name
        ))?;
    }
    let drop_sql = format!("DROP DATABASE IF EXISTS {}", esc_sql_ident(&db_config.name));
    run_query_cfg(db_config, &drop_sql, assoc)?;
    let create_sql = get_create_query_cfg(db_config);
    run_query_cfg(db_config, &create_sql, assoc)?;
    log_success(quiet, "Database reset.");
    Ok(())
}

/// DB_Command::clean.
fn clean(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    if !flag(assoc, "yes", false) {
        super::confirm(&format!(
            "Are you sure you want to drop all the tables on '{}' that use the current site's database prefix ('{}')?",
            cli.db_config.name, cli.db_config.prefix
        ))?;
    }
    let mut list_assoc = Assoc::default();
    list_assoc.set("all-tables-with-prefix", Arg::Bool(true));
    let tables = super::search_replace::table_names(cli, &[], &list_assoc)?;
    let db_ident = esc_sql_ident(&cli.db_config.name);
    for table in tables {
        let drop_sql = format!("DROP TABLE IF EXISTS {db_ident}.{}", esc_sql_ident(&table));
        run_query_cfg(&cli.db_config, &drop_sql, assoc)?;
    }
    cli.success("Tables dropped.");
    Ok(())
}

/// Check whether `mysqldump --help` advertises `column-statistics`.
fn mysqldump_supports_column_statistics() -> bool {
    let Ok(output) = ProcessCommand::new("/usr/bin/env")
        .arg("mysqldump")
        .arg("--help")
        .stdin(Stdio::null())
        .output()
    else {
        return false;
    };
    String::from_utf8_lossy(&output.stdout).contains("column-statistics")
}

/// DB_Command::get_posts_table_charset().
fn get_posts_table_charset_cfg(
    db_config: &wprs_db::DatabaseConfig,
    quiet: bool,
    no_defaults: bool,
) -> Result<String, Halt> {
    let db_name_esc =
        String::from_utf8_lossy(&wprs_db::esc_sql(db_config.name.as_bytes())).into_owned();
    let query = format!(
        "SELECT CCSA.character_set_name FROM information_schema.`TABLES` T, information_schema.`COLLATION_CHARACTER_SET_APPLICABILITY` CCSA WHERE CCSA.collation_name = T.table_collation AND T.table_schema = '{db_name_esc}' AND T.table_name LIKE '%\\_posts';"
    );
    let mut base_args = Vec::new();
    if no_defaults {
        base_args.push("--no-defaults".to_string());
    }
    base_args.push("--no-auto-rehash".to_string());
    base_args.push("--batch".to_string());
    base_args.push("--skip-column-names".to_string());
    let mut assoc = Assoc::default();
    assoc.set("execute", Arg::Str(query));
    let (stdout, stderr, exit_code) =
        run_mysql_command_cfg(db_config, "mysql", &base_args, &assoc, false)?;
    if exit_code != 0 {
        let mut msg = "Failed to get current character set of the posts table.".to_string();
        if !stderr.is_empty() {
            msg.push_str(&format!(" Reason: {stderr}"));
        }
        log_warning(quiet, &msg);
        return Ok("utf8mb4".to_string());
    }
    Ok(stdout.trim().to_string())
}

/// DB_Command::export (alias `dump`).
fn export(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    export_cfg(&cli.db_config, cli.quiet, args, assoc)
}

fn export_cfg(
    db_config: &wprs_db::DatabaseConfig,
    quiet: bool,
    args: &[String],
    assoc: &Assoc,
) -> Result<(), Halt> {
    let mut assoc = assoc.clone();
    let result_file = match args.first().filter(|s| !s.is_empty()) {
        Some(path) => path.clone(),
        None => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()) as i64;
            let date = &wprs_php::date::gmdate_mysql(now)[..10];
            let hash = wprs_php::functions::md5_hex(&now.to_le_bytes());
            format!("{}-{date}-{}.sql", db_config.name, &hash[..7])
        }
    };
    let stdout = result_file == "-";
    let porcelain = flag(&assoc, "porcelain", false);
    if stdout && porcelain {
        return Err(super::error(
            "Porcelain is not allowed when output mode is STDOUT.",
        ));
    }
    if !stdout {
        assoc.set("result-file", Arg::Str(result_file.clone()));
    }

    let support_column_statistics = mysqldump_supports_column_statistics();
    let no_defaults = take_no_defaults_flag(&mut assoc);

    if assoc.get("default-character-set").is_none()
        && db_config.charset == "utf8"
        && get_posts_table_charset_cfg(db_config, quiet, no_defaults)? == "utf8mb4"
    {
        assoc.set("default-character-set", Arg::Str("utf8mb4".to_string()));
    }

    let mut base_args = Vec::new();
    if no_defaults {
        base_args.push("--no-defaults".to_string());
    }
    if db_config.name.starts_with('-') {
        return Err(super::error("Invalid database name."));
    }
    base_args.push(db_config.name.clone());
    if support_column_statistics {
        base_args.push("--skip-column-statistics".to_string());
    }
    if !flag(&assoc, "include-tablespaces", false) {
        base_args.push("--no-tablespaces".to_string());
    }
    assoc.remove("include-tablespaces");

    if let Some(tables_arg) = assoc.remove("tables") {
        let raw = arg_string(&tables_arg);
        base_args.push("--tables".to_string());
        for table in raw.trim_matches(',').split(',') {
            let trimmed = table.trim();
            if trimmed.starts_with('-') {
                return Err(super::error(&format!("Invalid table name: {trimmed}")));
            }
            base_args.push(trimmed.to_string());
        }
    }

    if let Some(exclude_arg) = assoc.remove("exclude_tables") {
        let raw = arg_string(&exclude_arg);
        for table in raw.trim_matches(',').split(',') {
            base_args.push("--ignore-table".to_string());
            base_args.push(format!("{}.{}", db_config.name, table.trim()));
        }
    }

    assoc.remove("porcelain");
    run_mysql_command_cfg(db_config, "mysqldump", &base_args, &assoc, true)?;

    if porcelain {
        log_line(result_file.as_bytes());
    } else if !stdout {
        log_success(quiet, &format!("Exported to '{result_file}'."));
    }
    Ok(())
}

/// DB_Command::import.
fn import(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    import_cfg(&cli.db_config, cli.quiet, args, assoc)
}

fn import_cfg(
    db_config: &wprs_db::DatabaseConfig,
    quiet: bool,
    args: &[String],
    assoc: &Assoc,
) -> Result<(), Halt> {
    let mut assoc = assoc.clone();
    let no_defaults = take_no_defaults_flag(&mut assoc);
    let skip_optimization = assoc
        .remove("skip-optimization")
        .is_some_and(|a| truthy(&arg_string(&a)));

    let mut result_file = match args.first().filter(|s| !s.is_empty()) {
        Some(path) => path.clone(),
        None => format!("{}.sql", db_config.name),
    };

    let mysql_args = filtered_mysql_args(&assoc, true, &db_config.name);

    let mut base_args = Vec::new();
    if no_defaults {
        base_args.push("--no-defaults".to_string());
    }
    base_args.push("--no-auto-rehash".to_string());

    if result_file != "-" {
        if result_file.contains('\0') {
            return Err(super::error(&format!(
                "Import file missing or not readable: {result_file}"
            )));
        }
        let mut file = std::fs::File::open(&result_file).map_err(|_| {
            super::error(&format!(
                "Import file missing or not readable: {result_file}"
            ))
        })?;
        let mode_query = get_sql_mode_query_cfg(db_config, no_defaults)?;
        // Stream the SQL file over stdin instead of interpolating the path into
        // `SOURCE <path>;`, which allows mysql client meta-command injection (`;\! ...`).
        let mut cmd = build_mysql_command_cfg(db_config, "mysql", &base_args, &mysql_args);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        let mut child = cmd.spawn().map_err(|_| Halt(1))?;
        if let Some(mut stdin) = child.stdin.take() {
            if !mode_query.is_empty() {
                let _ = stdin.write_all(mode_query.as_bytes());
                let _ = stdin.write_all(b"\n");
            }
            if !skip_optimization {
                let _ = stdin.write_all(
                    b"SET autocommit = 0; SET unique_checks = 0; SET foreign_key_checks = 0;\n",
                );
            }
            let _ = std::io::copy(&mut file, &mut stdin);
            if !skip_optimization {
                let _ = stdin.write_all(b"\nCOMMIT;\n");
            }
        }
        let status = child.wait().map_err(|_| Halt(1))?;
        let code = status.code().unwrap_or(1);
        if code != 0 {
            return Err(Halt(code));
        }
    } else {
        result_file = "STDIN".to_string();
        run_mysql_command_cfg(db_config, "mysql", &base_args, &mysql_args, true)?;
    }

    log_success(quiet, &format!("Imported from '{result_file}'."));
    Ok(())
}

fn run_mysqlcheck_cfg(
    db_config: &wprs_db::DatabaseConfig,
    no_defaults: bool,
    assoc: &Assoc,
) -> Result<(), Halt> {
    let mut base_args = Vec::new();
    if no_defaults {
        base_args.push("--no-defaults".to_string());
    }
    base_args.push(db_config.name.clone());
    run_mysql_command_cfg(db_config, "mysqlcheck", &base_args, assoc, true)?;
    Ok(())
}

/// DB_Command::get_defaults_flag_string: returns true when `--no-defaults` should be passed.
fn take_no_defaults_flag(assoc: &mut Assoc) -> bool {
    !matches!(assoc.remove("defaults"), Some(Arg::Bool(true)))
}

/// DB_Command::get_sql_mode_query & DB_Command::get_current_sql_modes.
fn get_sql_mode_query_cfg(
    db_config: &wprs_db::DatabaseConfig,
    no_defaults: bool,
) -> Result<String, Halt> {
    let mut base_args = Vec::new();
    if no_defaults {
        base_args.push("--no-defaults".to_string());
    }
    base_args.push("--no-auto-rehash".to_string());
    base_args.push("--batch".to_string());
    base_args.push("--skip-column-names".to_string());

    let mut assoc = Assoc::default();
    assoc.set("execute", Arg::Str("SELECT @@SESSION.sql_mode".to_string()));

    let (stdout, stderr, exit_code) =
        run_mysql_command_cfg(db_config, "mysql", &base_args, &assoc, false)?;
    if exit_code != 0 {
        let mut msg = "Failed to get current SQL modes.".to_string();
        if !stderr.is_empty() {
            msg.push_str(&format!(" Reason: {stderr}"));
        }
        let _ = writeln!(std::io::stderr().lock(), "Error: {msg}");
        return Err(Halt(exit_code));
    }

    let mut modes: Vec<String> = stdout
        .split(['\r', '\n', ','])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();

    let orig_len = modes.len();
    modes.retain(|m| !SQL_INCOMPATIBLE_MODES.contains(&m.as_str()));

    if modes.len() == orig_len {
        return Ok(String::new());
    }

    Ok(format!("SET SESSION sql_mode='{}';", modes.join(",")))
}

/// Utils\mysql_host_to_cli_args.
fn mysql_host_to_cli_args(raw_host: &str) -> Vec<(String, Arg)> {
    let host = raw_host.strip_prefix("p:").unwrap_or(raw_host);
    let mut out = Vec::new();
    let parts: Vec<&str> = host.split(':').collect();
    if parts.len() == 2 {
        out.push(("host".to_string(), Arg::Str(parts[0].to_string())));
        let extra = parts[1].trim();
        if !extra.is_empty() && extra.bytes().all(|b| b.is_ascii_digit()) {
            let port: i64 = extra.parse().unwrap_or(0);
            out.push(("port".to_string(), Arg::Str(port.to_string())));
            out.push(("protocol".to_string(), Arg::Str("tcp".to_string())));
        } else if !extra.is_empty() {
            out.push(("socket".to_string(), Arg::Str(extra.to_string())));
        }
    } else {
        out.push(("host".to_string(), Arg::Str(host.to_string())));
    }
    out
}

/// Build the mysql/mysqldump/mysqlcheck child command without exposing passwords on argv.
fn build_mysql_command_cfg(
    db_config: &wprs_db::DatabaseConfig,
    binary: &str,
    base_args: &[String],
    assoc: &Assoc,
) -> ProcessCommand {
    let db_host = match &db_config.socket {
        Some(sock) if !sock.is_empty() => format!("{}:{sock}", db_config.host),
        _ => format!("{}:{}", db_config.host, db_config.port),
    };

    let mut required = Assoc::default();
    required.set("host", Arg::Str(db_host));
    required.set("user", Arg::Str(db_config.user.clone()));
    required.set("pass", Arg::Str(db_config.password.clone()));

    if assoc.get("default-character-set").is_none() && !db_config.charset.is_empty() {
        required.set("default-character-set", Arg::Str(db_config.charset.clone()));
    }

    let mut extra = assoc.clone();
    if let Some(dbuser) = extra.remove("dbuser") {
        required.set("user", dbuser);
    }
    if let Some(dbpass) = extra.remove("dbpass") {
        required.set("pass", dbpass);
        extra.remove("password");
    }

    // Merge $required with $extra (later keys replace in place).
    let mut final_args = required;
    for (k, v) in extra.iter() {
        final_args.set(k, v.clone());
    }

    // Expand `host` via mysql_host_to_cli_args.
    if let Some(host_arg) = final_args.get("host").cloned() {
        let host_str = arg_string(&host_arg);
        for (k, v) in mysql_host_to_cli_args(&host_str) {
            final_args.set(&k, v);
        }
    }

    // Move `force` to the end, matching DB_Command::run's uksort.
    if let Some(force_val) = final_args.remove("force") {
        final_args.set("force", force_val);
    }

    // Extract both `password` and `pass` into MYSQL_PWD so credentials never appear
    // in process argv (readable via `ps`). An explicit `--password=...` overrides `pass`.
    let pass_val = final_args.remove("pass").map(|a| arg_string(&a));
    let password_val = final_args.remove("password").map(|a| arg_string(&a));
    let mysql_pwd = password_val.or(pass_val);

    let mut cmd = ProcessCommand::new("/usr/bin/env");
    cmd.arg(binary);
    cmd.args(base_args);
    for (key, value) in final_args.iter() {
        match value {
            Arg::Bool(true) => {
                cmd.arg(format!("--{key}"));
            }
            Arg::Bool(false) => {
                cmd.arg(format!("--{key}="));
            }
            Arg::Str(val) => {
                cmd.arg(format!("--{key}={val}"));
            }
        }
    }
    if let Some(pwd) = mysql_pwd {
        cmd.env("MYSQL_PWD", pwd);
    }
    cmd
}

/// DB_Command::run + Utils\run_mysql_command.
fn run_mysql_command_cfg(
    db_config: &wprs_db::DatabaseConfig,
    binary: &str,
    base_args: &[String],
    assoc: &Assoc,
    send_to_shell: bool,
) -> Result<(String, String, i32), Halt> {
    let mut cmd = build_mysql_command_cfg(db_config, binary, base_args, assoc);

    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();

    if send_to_shell {
        cmd.stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        let status = cmd.status().map_err(|_| Halt(1))?;
        let code = status.code().unwrap_or(1);
        if code != 0 {
            return Err(Halt(code));
        }
        Ok((String::new(), String::new(), 0))
    } else {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = cmd.output().map_err(|_| Halt(1))?;
        let code = output.status.code().unwrap_or(1);
        Ok((
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
            code,
        ))
    }
}

/// PHP `round( $val, $decimals )` (PHP_ROUND_HALF_UP = half away from zero).
fn php_round(val: f64, decimals: i32) -> f64 {
    let rounded = if decimals == 0 {
        val.round()
    } else if decimals > 0 {
        let factor = 10_f64.powi(decimals);
        (val * factor).round() / factor
    } else {
        let factor = 10_f64.powi(-decimals);
        (val / factor).round() * factor
    };
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn format_size_unit(size_format: &str) -> String {
    let upper = size_format.to_ascii_uppercase();
    if let Some(prefix) = upper.strip_suffix("IB") {
        format!("{prefix}iB")
    } else {
        upper
    }
}

fn size_divisor(size_format: &str) -> f64 {
    const KB_IN_BYTES: f64 = 1024.0;
    const MB_IN_BYTES: f64 = 1024.0 * KB_IN_BYTES;
    const GB_IN_BYTES: f64 = 1024.0 * MB_IN_BYTES;
    const TB_IN_BYTES: f64 = 1024.0 * GB_IN_BYTES;
    match size_format {
        "TB" => 1_000_000_000_000.0,
        "GB" => 1_000_000_000.0,
        "MB" => 1_000_000.0,
        "KB" => 1_000.0,
        "tb" | "TiB" => TB_IN_BYTES,
        "gb" | "GiB" => GB_IN_BYTES,
        "mb" | "MiB" => MB_IN_BYTES,
        "kb" | "KiB" => KB_IN_BYTES,
        _ => 1.0,
    }
}

/// DB_Command::size.
fn size(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let mut assoc = assoc.clone();
    let format = assoc.remove("format").map(|a| arg_string(&a));
    let size_format_opt = assoc.remove("size_format").map(|a| arg_string(&a));
    let human_readable = assoc
        .remove("human-readable")
        .is_some_and(|a| truthy(&arg_string(&a)));
    let tables_flag = assoc
        .remove("tables")
        .is_some_and(|a| truthy(&arg_string(&a)));
    let all_tables_raw = assoc.get("all-tables").cloned();
    let all_tables_with_prefix_raw = assoc.get("all-tables-with-prefix").cloned();
    let all_tables = all_tables_raw
        .as_ref()
        .is_some_and(|a| truthy(&arg_string(a)));
    let all_tables_with_prefix = all_tables_with_prefix_raw
        .as_ref()
        .is_some_and(|a| truthy(&arg_string(a)));
    let order = assoc
        .get("order")
        .map(arg_string)
        .unwrap_or_else(|| "asc".to_string());
    let orderby = assoc.get("orderby").map(arg_string);
    let decimals: i32 = assoc
        .get("decimals")
        .map(|a| Value::String(arg_string(a).into_bytes()).to_int() as i32)
        .unwrap_or(0);

    if size_format_opt.is_some() && human_readable {
        return Err(
            cli.error("Cannot use --size_format and --human-readable arguments at the same time.")
        );
    }

    let size_format_nonempty = size_format_opt.as_deref().is_some_and(|s| !s.is_empty());
    let default_unit = if !size_format_nonempty && !human_readable {
        " B"
    } else {
        ""
    };

    let db_name = cli.db_config.name.clone();
    let quoted_db = quote_sql(db_name.as_bytes())?;
    let database = cli.ctx.database.clone();

    struct SizeRow {
        name: String,
        size: String,
        bytes: i64,
    }

    let mut rows: Vec<SizeRow> = Vec::new();
    if tables_flag || all_tables || all_tables_with_prefix {
        for table_name in super::search_replace::table_names(cli, args, &assoc)? {
            let quoted_table = quote_sql(table_name.as_bytes())?;
            let sql = format!(
                "SELECT SUM(data_length + index_length) FROM information_schema.TABLES WHERE table_schema = {quoted_db} AND Table_Name = {quoted_table} GROUP BY Table_Name LIMIT 1"
            );
            let val = database
                .query_column(&mut cli.ctx.connection, &sql)
                .map_err(|e| super::error(&format!("wprs: the size query failed: {e}")))?
                .into_iter()
                .next()
                .map(|b| String::from_utf8_lossy(&b).to_ascii_uppercase())
                .unwrap_or_default();
            let bytes = Value::String(val.as_bytes().to_vec()).to_int();
            rows.push(SizeRow {
                name: table_name,
                size: format!("{val}{default_unit}"),
                bytes,
            });
        }
    } else {
        let sql = format!(
            "SELECT SUM(data_length + index_length) FROM information_schema.TABLES WHERE table_schema = {quoted_db} GROUP BY table_schema"
        );
        let val = database
            .query_column(&mut cli.ctx.connection, &sql)
            .map_err(|e| super::error(&format!("wprs: the size query failed: {e}")))?
            .into_iter()
            .next()
            .map(|b| String::from_utf8_lossy(&b).to_ascii_uppercase())
            .unwrap_or_default();
        let bytes = Value::String(val.as_bytes().to_vec()).to_int();
        rows.push(SizeRow {
            name: db_name,
            size: format!("{val}{default_unit}"),
            bytes,
        });
    }

    let mut last_size_format_display = String::new();
    if size_format_nonempty || human_readable {
        let mut active_format = size_format_opt.clone().unwrap_or_default();
        for row in &mut rows {
            if human_readable {
                let raw_size = row.bytes as f64;
                let sizes = ["B", "KB", "MB", "GB", "TB"];
                let key = if raw_size > 0.0 {
                    (raw_size.ln() / 1000.0_f64.ln()).floor()
                } else {
                    -1.0
                };
                active_format = if key >= 0.0 && (key as usize) < sizes.len() {
                    sizes[key as usize].to_string()
                } else {
                    sizes[0].to_string()
                };
            }
            let divisor = size_divisor(&active_format);
            let display = format_size_unit(&active_format);
            let rounded = php_round(row.bytes as f64 / divisor, decimals);
            let num_str = wprs_php::storage::php_float_string(rounded);
            row.size = format!("{num_str} {display}");
            last_size_format_display = display;
        }
    }

    let format_nonempty = format.as_deref().is_some_and(truthy);
    if size_format_nonempty
        && !tables_flag
        && !format_nonempty
        && !human_readable
        && all_tables_raw != Some(Arg::Bool(true))
        && all_tables_with_prefix_raw != Some(Arg::Bool(true))
    {
        let stripped = rows
            .first()
            .map(|r| r.size.replace(&format!(" {last_size_format_display}"), ""))
            .unwrap_or_default();
        cli.line(stripped.as_bytes());
        return Ok(());
    }

    if let Some(ref by) = orderby
        && truthy(by)
    {
        rows.sort_by(|a, b| {
            let (first, second) = if order == "asc" { (a, b) } else { (b, a) };
            if by == "size" {
                first.bytes.cmp(&second.bytes)
            } else {
                first.name.cmp(&second.name)
            }
        });
    }

    let items: Vec<PhpArray> = rows
        .into_iter()
        .map(|row| {
            let mut item = PhpArray::new();
            item.insert(
                Key::from_bytes(b"Name".to_vec()),
                Value::String(row.name.into_bytes()),
            );
            item.insert(
                Key::from_bytes(b"Size".to_vec()),
                Value::String(row.size.into_bytes()),
            );
            item
        })
        .collect();

    let mut format_args = Assoc::default();
    if let Some(fmt) = format
        && !fmt.is_empty()
    {
        format_args.set("format", Arg::Str(fmt));
    }
    let mut formatter = Formatter::new(&format_args, &["Name", "Size"]);
    formatter.display_items(cli, items)
}

/// PHP `preg_quote( $str, $delimiter )`.
fn preg_quote(input: &[u8], delimiter: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    for &b in input {
        if matches!(
            b,
            b'.' | b'\\'
                | b'+'
                | b'*'
                | b'?'
                | b'['
                | b'^'
                | b']'
                | b'$'
                | b'('
                | b')'
                | b'{'
                | b'}'
                | b'='
                | b'!'
                | b'<'
                | b'>'
                | b'|'
                | b':'
                | b'-'
                | b'#'
        ) || b == delimiter
        {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

/// Validate a PHP delimited PCRE pattern the way PHP's `pcre_get_compiled_regex_cache`
/// checks delimiter escaping before compiling with `wprs_php::pcre::compile`.
fn validate_and_compile_pcre(pattern: &[u8]) -> Result<(), ()> {
    let start = pattern
        .iter()
        .position(|c| !c.is_ascii_whitespace())
        .ok_or(())?;
    let open = pattern[start];
    if open == 0 || open.is_ascii_alphanumeric() || open == b'\\' {
        return Err(());
    }
    let close = match open {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        b'<' => b'>',
        c => c,
    };
    let paired = close != open;
    let mut depth = 1usize;
    let mut i = start + 1;
    let mut end = None;
    while i < pattern.len() {
        let c = pattern[i];
        if c == b'\\' {
            i += 2;
            continue;
        }
        if paired && c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                end = Some(i);
                break;
            }
        }
        i += 1;
    }
    let end = end.ok_or(())?;
    // Any remaining bytes after `end` must be valid PCRE modifiers, not extra
    // pattern text after an unescaped delimiter.
    let modifiers = &pattern[end + 1..];
    if modifiers.iter().any(|m| {
        !matches!(
            m,
            b'i' | b'm' | b's' | b'x' | b'u' | b'U' | b'S' | b' ' | b'\n' | b'\r'
        )
    }) {
        return Err(());
    }
    // Check that `end` is also the last occurrence of `close` (since wprs_php::pcre::compile
    // scans from the right) — guaranteed because modifiers cannot contain non-modifier delimiters
    // unless `close` is a modifier letter, which is impossible since `open` is non-alphanumeric.
    wprs_php::pcre::compile(pattern).map(|_| ()).map_err(|_| ())
}

fn is_valid_color_code(val: &str) -> bool {
    let bytes = val.as_bytes();
    let (chunks, rem) = bytes.as_chunks::<2>();
    rem.is_empty()
        && chunks
            .iter()
            .all(|pair| pair[0] == b'%' && VALID_COLOR_LETTERS.contains(&pair[1]))
}

fn is_text_col(col_type: &str) -> bool {
    col_type.contains("text") || col_type.contains("varchar")
}

/// `\cli\safe_substr( $str, $start, $length, false, $encoding )` for UTF-8 / byte strings.
fn safe_substr(input: &[u8], start: isize, length: Option<usize>, utf8: bool) -> Vec<u8> {
    if input.is_empty() {
        return Vec::new();
    }
    if utf8 && std::str::from_utf8(input).is_ok() {
        // Fast path for pure ASCII (graphemes == bytes).
        if input.is_ascii() {
            return slice_units(input, start, length);
        }
        // Extended grapheme clusters via PCRE2 `\X`, matching PHP's `grapheme_substr` /
        // `preg_split('/(\X)/u')`.
        if let Ok(matches) = wprs_php::pcre::preg_match_all(b"/\\X/u", input) {
            let total = matches.len();
            let (from, to) = range_indices(total, start, length);
            let mut out = Vec::new();
            for m in &matches[from..to] {
                if let Some((s, e)) = m.first().copied().flatten() {
                    out.extend_from_slice(&input[s..e]);
                }
            }
            return out;
        }
    }
    slice_units(input, start, length)
}

fn slice_units(input: &[u8], start: isize, length: Option<usize>) -> Vec<u8> {
    let (from, to) = range_indices(input.len(), start, length);
    input[from..to].to_vec()
}

fn range_indices(total: usize, start: isize, length: Option<usize>) -> (usize, usize) {
    let from = if start < 0 {
        let neg = start.unsigned_abs();
        total.saturating_sub(neg)
    } else {
        (start as usize).min(total)
    };
    let len = length.unwrap_or(total);
    let to = from.saturating_add(len).min(total);
    (from, to)
}

/// DB_Command::search.
fn search(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let start_run_time = Instant::now();

    let search_str = &args[0];
    let table_args = &args[1..];

    let before_context: usize = match assoc.get("before_context") {
        None => 40,
        Some(arg) => {
            let s = arg_string(arg);
            if s.is_empty() {
                0
            } else {
                Value::String(s.into_bytes()).to_int().max(0) as usize
            }
        }
    };
    let after_context: usize = match assoc.get("after_context") {
        None => 40,
        Some(arg) => {
            let s = arg_string(arg);
            if s.is_empty() {
                0
            } else {
                Value::String(s.into_bytes()).to_int().max(0) as usize
            }
        }
    };

    let regex = flag(assoc, "regex", false);
    let mut regex_flags = String::new();
    let mut default_regex_delimiter = false;
    let mut regex_delimiter = String::new();
    if regex {
        if let Some(arg) = assoc.get("regex-flags")
            && *arg != Arg::Bool(false)
        {
            regex_flags = arg_string(arg);
        }
        if let Some(arg) = assoc.get("regex-delimiter")
            && *arg != Arg::Bool(false)
        {
            regex_delimiter = arg_string(arg);
        }
        if regex_delimiter.is_empty() {
            regex_delimiter.push('\x01');
            default_regex_delimiter = true;
        }
    }

    // Validate color flags (emits warnings identically to DB_Command::get_colors).
    for col in ["table_column", "id", "match"] {
        let flag_name = format!("{col}_color");
        if let Some(arg) = assoc.get(&flag_name)
            && *arg != Arg::Bool(false)
        {
            let val = arg_string(arg);
            if !is_valid_color_code(&val) {
                cli.warning(&format!(
                    "Unrecognized percent color code '{val}' for '{col}_color'."
                ));
            }
        }
    }

    let table_column_once = flag(assoc, "table_column_once", false);
    let one_line = flag(assoc, "one_line", false);
    let matches_only = flag(assoc, "matches_only", false);
    let stats = flag(assoc, "stats", false);
    let fields_opt = assoc.get("fields").map(arg_string);
    let format_opt = assoc.get("format").map(arg_string);
    let format_truthy = format_opt.as_deref().is_some_and(truthy);

    let search_regex: Vec<u8>;
    let mut esc_like_search: Option<String> = None;

    if regex {
        let mut pat = Vec::new();
        pat.extend_from_slice(regex_delimiter.as_bytes());
        pat.extend_from_slice(search_str.as_bytes());
        pat.extend_from_slice(regex_delimiter.as_bytes());
        if truthy(&regex_flags) {
            pat.extend_from_slice(regex_flags.as_bytes());
        }
        if validate_and_compile_pcre(&pat).is_err() {
            let msg = if default_regex_delimiter {
                let flags_msg = if truthy(&regex_flags) {
                    format!("flags '{regex_flags}'")
                } else {
                    "no flags".to_string()
                };
                format!(
                    "The regex pattern '{search_str}' with default delimiter 'chr(1)' and {flags_msg} fails."
                )
            } else {
                let pat_str = String::from_utf8_lossy(&pat);
                format!("The regex '{pat_str}' fails.")
            };
            return Err(cli.error(&msg));
        }
        search_regex = pat;
    } else {
        let mut pat = vec![b'#'];
        pat.extend_from_slice(&preg_quote(search_str.as_bytes(), b'#'));
        pat.extend_from_slice(b"#i");
        search_regex = pat;
        let mut like = vec![b'%'];
        like.extend_from_slice(&esc_like(search_str.as_bytes()));
        like.push(b'%');
        esc_like_search = Some(quote_sql(&like)?);
    }

    let utf8 = cli.db_config.charset.starts_with("utf8");
    let tables = super::search_replace::table_names(cli, table_args, assoc)?;
    let database = cli.ctx.database.clone();

    let mut column_count: usize = 0;
    let mut row_count: usize = 0;
    let mut match_count: usize = 0;
    let mut skipped: Vec<String> = Vec::new();
    let mut search_results: Vec<PhpArray> = Vec::new();

    let start_search_time = Instant::now();

    for table in &tables {
        let table_sql = esc_sql_ident(table);
        let desc_rows = database
            .query_rows(&mut cli.ctx.connection, &format!("DESCRIBE {table_sql}"))
            .unwrap_or_default();

        let mut primary_keys = Vec::new();
        let mut text_columns = Vec::new();
        let mut all_columns = Vec::new();
        for row in desc_rows {
            let mut field = String::new();
            let mut col_type = String::new();
            let mut key = String::new();
            for (name, value) in row {
                let text = value
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default();
                match name.as_str() {
                    "Field" => field = text,
                    "Type" => col_type = text,
                    "Key" => key = text,
                    _ => {}
                }
            }
            if key == "PRI" {
                primary_keys.push(field.clone());
            }
            if is_text_col(&col_type) {
                text_columns.push(field.clone());
            }
            all_columns.push(field);
        }

        if all_columns.is_empty() {
            return Err(cli.error(&format!("No such table '{table}'.")));
        }
        if text_columns.is_empty() {
            if stats {
                skipped.push(table.clone());
            } else if !table.ends_with("_term_relationships") {
                if !primary_keys.is_empty() {
                    cli.warning(&format!("No text columns for table '{table}' - skipped."));
                } else {
                    cli.warning(&format!(
                        "No primary key or text columns for table '{table}' - skipped."
                    ));
                }
            }
            continue;
        }

        column_count += text_columns.len();
        let (primary_key, primary_key_sql) = if primary_keys.is_empty() {
            cli.warning(&format!(
                "No primary key for table '{table}'. No row ids will be outputted."
            ));
            (String::new(), String::new())
        } else {
            let pk = primary_keys.remove(0);
            let pk_sql = format!("{}, ", esc_sql_ident(&pk));
            (pk, pk_sql)
        };

        for column in &text_columns {
            let column_sql = esc_sql_ident(column);
            let sql = if regex {
                format!("SELECT {primary_key_sql}{column_sql} FROM {table_sql}")
            } else {
                let like = esc_like_search.as_deref().unwrap_or("''");
                format!(
                    "SELECT {primary_key_sql}{column_sql} FROM {table_sql} WHERE {column_sql} LIKE {like};"
                )
            };
            let results = database
                .query_rows(&mut cli.ctx.connection, &sql)
                .map_err(|e| super::error(&format!("wprs: the search query failed: {e}")))?;

            if results.is_empty() {
                continue;
            }
            row_count += results.len();
            let table_column_val = format!("{table}:{column}");
            let mut outputted_table_column_once = false;

            for row in results {
                let mut pk_bytes: Option<Vec<u8>> = None;
                let mut col_bytes: Option<Vec<u8>> = None;
                for (name, val) in row {
                    if !primary_key.is_empty() && name == primary_key && pk_bytes.is_none() {
                        pk_bytes = val.clone();
                    }
                    if name == *column {
                        col_bytes = val;
                    }
                }
                let col_val = col_bytes.unwrap_or_default();
                let matches =
                    wprs_php::pcre::preg_match_all(&search_regex, &col_val).unwrap_or_default();
                if matches.is_empty() {
                    continue;
                }

                if !format_truthy
                    && !matches_only
                    && (!table_column_once || !outputted_table_column_once)
                    && !one_line
                {
                    cli.log(table_column_val.as_bytes());
                    outputted_table_column_once = true;
                }

                let mut bits: Vec<Vec<u8>> = Vec::new();
                let mut append_next = false;
                let mut last_offset: usize = 0;
                let match_cnt = matches.len();

                for i in 0..match_cnt {
                    let Some((offset, end_offset)) = matches[i].first().copied().flatten() else {
                        continue;
                    };
                    let matched = &col_val[offset..end_offset];
                    let mut before = Vec::new();
                    let mut after = Vec::new();
                    let mut after_shortened = false;

                    if before_context > 0 && offset > 0 && !append_next {
                        before = safe_substr(
                            &col_val[last_offset..offset],
                            -(before_context as isize),
                            None,
                            utf8,
                        );
                    }
                    if after_context > 0 {
                        after = safe_substr(&col_val[end_offset..], 0, Some(after_context), utf8);
                        if i + 1 < match_cnt
                            && let Some((next_offset, _)) =
                                matches[i + 1].first().copied().flatten()
                            && end_offset + after.len() > next_offset
                        {
                            after.truncate(next_offset.saturating_sub(end_offset));
                            after_shortened = true;
                        }
                    }

                    if append_next {
                        if let Some(last) = bits.last_mut() {
                            last.extend_from_slice(matched);
                            last.extend_from_slice(&after);
                        }
                    } else {
                        let mut bit =
                            Vec::with_capacity(before.len() + matched.len() + after.len());
                        bit.extend_from_slice(&before);
                        bit.extend_from_slice(matched);
                        bit.extend_from_slice(&after);
                        bits.push(bit);
                    }
                    append_next = after_shortened;
                    last_offset = offset;
                }

                match_count += match_cnt;
                let mut rendered = Vec::new();
                for (idx, bit) in bits.iter().enumerate() {
                    if idx > 0 {
                        rendered.extend_from_slice(b" [...] ");
                    }
                    rendered.extend_from_slice(bit);
                }

                if format_truthy {
                    let mut item = PhpArray::new();
                    item.insert(
                        Key::from_bytes(b"table".to_vec()),
                        Value::String(table.as_bytes().to_vec()),
                    );
                    item.insert(
                        Key::from_bytes(b"column".to_vec()),
                        Value::String(column.as_bytes().to_vec()),
                    );
                    item.insert(Key::from_bytes(b"match".to_vec()), Value::String(rendered));
                    item.insert(
                        Key::from_bytes(b"primary_key_name".to_vec()),
                        Value::String(primary_key.as_bytes().to_vec()),
                    );
                    item.insert(
                        Key::from_bytes(b"primary_key_value".to_vec()),
                        pk_bytes.map_or(Value::Null, Value::String),
                    );
                    search_results.push(item);
                } else {
                    let mut line = Vec::new();
                    if matches_only {
                        line = rendered;
                    } else {
                        if one_line {
                            line.extend_from_slice(table_column_val.as_bytes());
                            line.push(b':');
                        }
                        if !primary_key.is_empty() {
                            if let Some(pk) = &pk_bytes {
                                line.extend_from_slice(pk);
                            }
                            line.push(b':');
                        }
                        line.extend_from_slice(&rendered);
                    }
                    cli.log(&line);
                }
            }
        }
    }

    if format_truthy {
        let fmt = format_opt.unwrap_or_default();
        let all_fields = [
            "table",
            "column",
            "match",
            "primary_key_name",
            "primary_key_value",
        ];
        let formatter_fields: Vec<&str> = match fields_opt.as_deref().filter(|s| truthy(s)) {
            Some(f) => {
                let wanted: Vec<&str> = f.split(',').collect();
                all_fields
                    .into_iter()
                    .filter(|field| wanted.contains(field))
                    .collect()
            }
            None => all_fields.to_vec(),
        };

        if matches!(fmt.as_str(), "ids" | "count") {
            if tables.len() > 1 {
                return Err(cli.error("The \"ids\" format can only be used for a single table."));
            }
            if fmt == "ids" {
                let pk_key = Key::from_bytes(b"primary_key_value".to_vec());
                let mut joined = Vec::new();
                for (i, item) in search_results.iter().enumerate() {
                    if i > 0 {
                        joined.push(b' ');
                    }
                    if let Some(Value::String(s)) = item.get(&pk_key) {
                        joined.extend_from_slice(s);
                    }
                }
                out(&joined);
            } else {
                out(search_results.len().to_string().as_bytes());
            }
        } else {
            let mut format_args = Assoc::default();
            format_args.set("format", Arg::Str(fmt));
            let mut formatter = Formatter::new(&format_args, &formatter_fields);
            formatter.display_items(cli, search_results)?;
        }
    }

    if stats {
        let table_count = tables.len();
        let skipped_count = skipped.len();
        let match_str = if match_count == 1 { "match" } else { "matches" };
        let table_str = if table_count == 1 { "table" } else { "tables" };
        let column_str = if column_count == 1 {
            "column"
        } else {
            "columns"
        };
        let row_str = if row_count == 1 { "row" } else { "rows" };
        let mut skipped_str = if skipped_count == 1 {
            "table skipped".to_string()
        } else {
            "tables skipped".to_string()
        };
        if skipped_count != 0 {
            skipped_str.push_str(": ");
            skipped_str.push_str(&skipped.join(", "));
        }
        let run_time = start_run_time.elapsed().as_secs_f64();
        let search_time = start_search_time.elapsed().as_secs_f64();
        cli.success(&format!(
            "Found {match_count} {match_str} in {run_time:.3}s ({search_time:.3}s searching). Searched {table_count} {table_str}, {column_count} {column_str}, {row_count} {row_str}. {skipped_count} {skipped_str}."
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_formatting_and_rounding() {
        assert_eq!(format_size_unit("kb"), "KB");
        assert_eq!(format_size_unit("KiB"), "KiB");
        assert_eq!(format_size_unit("mib"), "MiB");
        assert_eq!(format_size_unit("TB"), "TB");
        assert_eq!(php_round(49152.0 / 1000.0, 0), 49.0);
        assert_eq!(php_round(65536.0 / 1000.0, 0), 66.0);
        assert_eq!(php_round(49152.0 / 1000.0, 2), 49.15);
        assert_eq!(php_round(65536.0 / 1024.0, 2), 64.0);
    }

    #[test]
    fn mysql_host_parsing() {
        assert_eq!(
            mysql_host_to_cli_args("127.0.0.1:3307"),
            vec![
                ("host".into(), Arg::Str("127.0.0.1".into())),
                ("port".into(), Arg::Str("3307".into())),
                ("protocol".into(), Arg::Str("tcp".into())),
            ]
        );
        assert_eq!(
            mysql_host_to_cli_args("p:localhost:/tmp/mysql.sock"),
            vec![
                ("host".into(), Arg::Str("localhost".into())),
                ("socket".into(), Arg::Str("/tmp/mysql.sock".into())),
            ]
        );
        assert_eq!(
            mysql_host_to_cli_args("db.example.com"),
            vec![("host".into(), Arg::Str("db.example.com".into()))]
        );
    }

    #[test]
    fn color_code_validation() {
        assert!(is_valid_color_code(""));
        assert!(is_valid_color_code("%G"));
        assert!(is_valid_color_code("%3%k"));
        assert!(is_valid_color_code("%Y%0%8"));
        assert!(!is_valid_color_code("%Z"));
        assert!(!is_valid_color_code("G"));
        assert!(!is_valid_color_code("%"));
    }

    #[test]
    fn pcre_delimiter_validation() {
        assert!(validate_and_compile_pcre(b"\x01hello\x01i").is_ok());
        assert!(validate_and_compile_pcre(b"\x01[unclosed\x01").is_err());
        assert!(validate_and_compile_pcre(b"/a/b/").is_err());
        assert!(validate_and_compile_pcre(b"/a\\/b/i").is_ok());
    }

    #[test]
    fn mysql_command_never_exposes_password_on_argv_and_rejects_flag_injection() {
        let cfg = wprs_db::DatabaseConfig {
            driver: None,
            url: None,
            path: None,
            ssl_mode: None,
            host: "127.0.0.1".into(),
            port: 3306,
            socket: None,
            name: "wpdb".into(),
            user: "root".into(),
            password: "initial-secret".into(),
            charset: "utf8mb4".into(),
            collate: String::new(),
            prefix: "wp_".into(),
            pool_max: 4,
            timeout_seconds: 5,
        };
        let mut assoc = Assoc::default();
        assoc.set("password", Arg::Str("override-secret".into()));
        let cmd = build_mysql_command_cfg(&cfg, "mysql", &[], &assoc);
        let argv: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            !argv
                .iter()
                .any(|a| a.contains("override-secret") || a.contains("initial-secret")),
            "passwords must not appear in mysql argv: {argv:?}"
        );
        let envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|vv| vv.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(envs.contains(&("MYSQL_PWD".into(), Some("override-secret".into()))));

        // Reject `-`-prefixed database names in export.
        let mut bad_cfg = cfg.clone();
        bad_cfg.name = "--result-file=/tmp/pwn".into();
        assert!(export_cfg(&bad_cfg, true, &["-".into()], &Assoc::default()).is_err());

        // Reject NUL bytes in import path.
        assert!(import_cfg(&cfg, true, &["dump.sql\0;\\!id".into()], &Assoc::default()).is_err());
    }
}
