//! `wp config` (wp-cli/config-command `Config_Command`, WP-CLI 2.11.0).
//!
//! Ported: `create`, `delete`, `edit`, `get`, `has`, `is-true`, `list`,
//! `path`, `set`, `shuffle-salts`, and parent usage for `config`.

use super::format::{arg_string, json_encode, out, scalar_string, truthy, yaml_dump};
use super::{Arg, Assoc, Cli, Command, Globals, Halt, Param, error, warning};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use wprs_php::{Key, PhpArray, Value};

const DEFAULT_SALT_CONSTANTS: &[&str] = &[
    "AUTH_KEY",
    "SECURE_AUTH_KEY",
    "LOGGED_IN_KEY",
    "NONCE_KEY",
    "AUTH_SALT",
    "SECURE_AUTH_SALT",
    "LOGGED_IN_SALT",
    "NONCE_SALT",
];

const DEFAULT_ANCHOR: &str = "/* That's all, stop editing!";

const TYPE_OPTIONS: &[&str] = &["constant", "variable", "all"];
const PLACEMENT_OPTIONS: &[&str] = &["before", "after"];
const GET_FORMAT_OPTIONS: &[&str] = &["var_export", "json", "yaml", "dotenv"];
const LIST_FORMAT_OPTIONS: &[&str] = &["table", "csv", "json", "yaml", "dotenv"];

const TYPE_RETRIEVE: Param = Param {
    name: "type",
    desc: "Type of config value to retrieve. Defaults to 'all'.",
    options: TYPE_OPTIONS,
    default: Some("all"),
};

const TYPE_SET: Param = Param {
    name: "type",
    desc: "Type of the config value to set. Defaults to 'all'.",
    options: TYPE_OPTIONS,
    default: Some("all"),
};

const TYPE_DELETE: Param = Param {
    name: "type",
    desc: "Type of the config value to delete. Defaults to 'all'.",
    options: TYPE_OPTIONS,
    default: Some("all"),
};

const GET_FORMAT: Param = Param {
    name: "format",
    desc: "Get value in a particular format.",
    options: GET_FORMAT_OPTIONS,
    default: Some("var_export"),
};

const LIST_FORMAT: Param = Param {
    name: "format",
    desc: "Render output in a particular format.",
    options: LIST_FORMAT_OPTIONS,
    default: Some("table"),
};

const SET_PLACEMENT: Param = Param {
    name: "placement",
    desc: "Where to place the new values in relation to the anchor string.",
    options: PLACEMENT_OPTIONS,
    default: Some("before"),
};

const CREATE_PARAMS: &[Param] = &[
    Param {
        name: "dbhost",
        desc: "Set the database host.",
        options: &[],
        default: Some("localhost"),
    },
    Param {
        name: "dbprefix",
        desc: "Set the database table prefix.",
        options: &[],
        default: Some("wp_"),
    },
    Param {
        name: "dbcharset",
        desc: "Set the database charset.",
        options: &[],
        default: Some("utf8"),
    },
    Param {
        name: "dbcollate",
        desc: "Set the database collation.",
        options: &[],
        default: Some(""),
    },
];

pub(super) static COMMANDS: &[Command] = &[
    Command {
        path: "config create",
        alias: None,
        synopsis: "--dbname=<dbname> --dbuser=<dbuser> [--dbpass=<dbpass>] [--dbhost=<dbhost>] [--dbprefix=<dbprefix>] [--dbcharset=<dbcharset>] [--dbcollate=<dbcollate>] [--locale=<locale>] [--extra-php] [--skip-salts] [--skip-check] [--force] [--config-file=<path>] [--insecure]",
        params: CREATE_PARAMS,
        run: Some(unreachable_run),
    },
    Command {
        path: "config delete",
        alias: None,
        synopsis: "<name> [--type=<type>] [--config-file=<path>]",
        params: &[TYPE_DELETE],
        run: Some(unreachable_run),
    },
    Command {
        path: "config edit",
        alias: None,
        synopsis: "[--config-file=<path>]",
        params: &[],
        run: Some(unreachable_run),
    },
    Command {
        path: "config get",
        alias: None,
        synopsis: "<name> [--type=<type>] [--format=<format>] [--config-file=<path>]",
        params: &[TYPE_RETRIEVE, GET_FORMAT],
        run: Some(unreachable_run),
    },
    Command {
        path: "config has",
        alias: None,
        synopsis: "<name> [--type=<type>] [--config-file=<path>]",
        params: &[TYPE_SET],
        run: Some(unreachable_run),
    },
    Command {
        path: "config is-true",
        alias: None,
        synopsis: "<name> [--type=<type>] [--config-file=<path>]",
        params: &[TYPE_RETRIEVE],
        run: Some(unreachable_run),
    },
    Command {
        path: "config list",
        alias: None,
        synopsis: "[<filter>...] [--fields=<fields>] [--format=<format>] [--strict] [--config-file=<path>]",
        params: &[LIST_FORMAT],
        run: Some(unreachable_run),
    },
    Command {
        path: "config path",
        alias: None,
        synopsis: "",
        params: &[],
        run: Some(unreachable_run),
    },
    Command {
        path: "config set",
        alias: None,
        synopsis: "<name> <value> [--add] [--raw] [--anchor=<anchor>] [--placement=<placement>] [--separator=<separator>] [--type=<type>] [--config-file=<path>]",
        params: &[SET_PLACEMENT, TYPE_SET],
        run: Some(unreachable_run),
    },
    Command {
        path: "config shuffle-salts",
        alias: None,
        synopsis: "[<keys>...] [--force] [--config-file=<path>] [--insecure]",
        params: &[],
        run: Some(unreachable_run),
    },
];

fn unreachable_run(_cli: &mut Cli, _args: &[String], _assoc: &Assoc) -> Result<(), Halt> {
    unreachable!("wp config runs before_wp_load via try_run_before_wp_load")
}

/// Runs `wp config *` commands `@when before_wp_load` without requiring a booted DB.
pub(super) fn try_run_before_wp_load(
    path: &str,
    globals: &Globals,
    args: &[String],
    assoc: &Assoc,
) -> Option<Result<(), Halt>> {
    if !path.starts_with("config ") {
        return None;
    }
    let root = globals.path.clone().unwrap_or_else(|| PathBuf::from("."));
    let quiet = globals.quiet;
    let res = match path {
        "config create" => cmd_create(&root, quiet, assoc),
        "config delete" => cmd_delete(&root, quiet, args, assoc),
        "config edit" => cmd_edit(&root, quiet, assoc),
        "config get" => cmd_get(&root, args, assoc),
        "config has" => cmd_has(&root, args, assoc),
        "config is-true" => cmd_is_true(&root, args, assoc),
        "config list" => cmd_list(&root, args, assoc),
        "config path" => cmd_path(&root),
        "config set" => cmd_set(&root, quiet, args, assoc),
        "config shuffle-salts" => cmd_shuffle_salts(&root, quiet, args, assoc),
        _ => return None,
    };
    Some(res)
}

fn emit_line(bytes: &[u8]) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(bytes);
    let _ = stdout.write_all(b"\n");
}

fn emit_success(quiet: bool, msg: &str) {
    if !quiet {
        emit_line(format!("Success: {msg}").as_bytes());
    }
}

fn emit_warning(quiet: bool, msg: &str) {
    if !quiet {
        warning(msg);
    }
}

fn flag_bool(assoc: &Assoc, name: &str, default: bool) -> bool {
    match assoc.get(name) {
        Some(Arg::Bool(b)) => *b,
        Some(Arg::Str(s)) => truthy(s),
        None => default,
    }
}

fn locate_wp_config(root: &Path) -> Option<PathBuf> {
    let direct = root.join("wp-config.php");
    if direct.is_file() {
        return Some(direct.canonicalize().unwrap_or(direct));
    }
    let canon = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if let Some(parent) = canon.parent() {
        let up = parent.join("wp-config.php");
        let settings = parent.join("wp-settings.php");
        if up.is_file() && !settings.is_file() {
            return Some(up.canonicalize().unwrap_or(up));
        }
    }
    None
}

fn resolve_config_path(root: &Path, assoc: &Assoc) -> Result<PathBuf, Halt> {
    if let Some(cf) = assoc.str("config-file").filter(|s| !s.is_empty()) {
        let p = PathBuf::from(cf);
        if p.is_file() {
            return Ok(p);
        }
        return Err(error(
            "'wp-config.php' not found.\nEither create one manually or use `wp config create`.",
        ));
    }
    locate_wp_config(root).ok_or_else(|| {
        error("'wp-config.php' not found.\nEither create one manually or use `wp config create`.")
    })
}

fn config_basename(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("wp-config.php")
        .to_owned()
}

fn missing_entry_error(type_filter: &str, name: &str, path: &Path) -> Halt {
    let label = match type_filter {
        "constant" => "constant",
        "variable" => "variable",
        _ => "constant or variable",
    };
    let base = config_basename(path);
    error(&format!(
        "The {label} '{name}' is not defined in the '{base}' file."
    ))
}

#[derive(Clone, Debug, PartialEq)]
enum EntryKind {
    Constant,
    Variable,
}

#[derive(Clone, Debug)]
struct ConfigEntry {
    name: String,
    kind: EntryKind,
    value: Value,
}

/// Parses top-level `define( 'NAME', <expr> );` and `$var = <expr>;` statements from a wp-config.php file.
fn parse_wp_config(src: &str) -> Vec<ConfigEntry> {
    let mut vars: Vec<ConfigEntry> = Vec::new();
    let mut consts: Vec<ConfigEntry> = Vec::new();
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    let mut in_block_comment = false;
    while i < len {
        if in_block_comment {
            if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        // Skip whitespace
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Skip PHP open tag
        if bytes[i..].starts_with(b"<?php") {
            i += 5;
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            in_block_comment = true;
            i += 2;
            continue;
        }
        if bytes[i..].starts_with(b"//") || bytes[i] == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Try `define(`
        if bytes[i..].starts_with(b"define")
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let mut j = i + 6;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < len && bytes[j] == b'(' {
                j += 1;
                if let Some((name, after_name)) = parse_php_string_arg(bytes, j) {
                    let mut k = skip_ws(bytes, after_name);
                    if k < len && bytes[k] == b',' {
                        k = skip_ws(bytes, k + 1);
                        if let Some((expr_raw, after_expr)) = read_until_top_delim(bytes, k, b')') {
                            // Handle optional 3rd arg in define('K', v, true)
                            let expr = split_first_top_comma(expr_raw);
                            // WP-CLI already defines ABSPATH before evaluating wp-config.php,
                            // so `if ( ! defined( 'ABSPATH' ) ) { define( 'ABSPATH', ... ); }` is skipped.
                            if name != "ABSPATH" && !consts.iter().any(|c| c.name == name) {
                                consts.push(ConfigEntry {
                                    name,
                                    kind: EntryKind::Constant,
                                    value: eval_php_literal(expr.trim()),
                                });
                            }
                            i = after_expr + 1;
                            continue;
                        }
                    }
                }
            }
        }
        // Try `$var = expr;`
        if bytes[i] == b'$' {
            let start = i + 1;
            let mut j = start;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j > start {
                let var_name = String::from_utf8_lossy(&bytes[start..j]).into_owned();
                let k = skip_ws(bytes, j);
                if k < len
                    && bytes[k] == b'='
                    && (k + 1 >= len || (bytes[k + 1] != b'=' && bytes[k + 1] != b'>'))
                {
                    let val_start = skip_ws(bytes, k + 1);
                    if let Some((expr_raw, after_semi)) =
                        read_until_top_delim(bytes, val_start, b';')
                    {
                        let val = eval_php_literal(expr_raw.trim());
                        if let Some(existing) = vars.iter_mut().find(|v| v.name == var_name) {
                            existing.value = val;
                        } else {
                            vars.push(ConfigEntry {
                                name: var_name,
                                kind: EntryKind::Variable,
                                value: val,
                            });
                        }
                        i = after_semi + 1;
                        continue;
                    }
                }
            }
        }
        // Skip quoted strings so we don't match define/var inside strings
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let q = bytes[i];
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }

    // WP-CLI's `config list` outputs variables first, then constants.
    vars.extend(consts);
    vars
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn parse_php_string_arg(bytes: &[u8], pos: usize) -> Option<(String, usize)> {
    let i = skip_ws(bytes, pos);
    if i >= bytes.len() || (bytes[i] != b'\'' && bytes[i] != b'"') {
        return None;
    }
    let q = bytes[i];
    let mut j = i + 1;
    let mut out = Vec::new();
    while j < bytes.len() {
        if bytes[j] == b'\\' && j + 1 < bytes.len() {
            let next = bytes[j + 1];
            if next == q || next == b'\\' {
                out.push(next);
            } else {
                out.push(b'\\');
                out.push(next);
            }
            j += 2;
            continue;
        }
        if bytes[j] == q {
            return Some((String::from_utf8_lossy(&out).into_owned(), j + 1));
        }
        out.push(bytes[j]);
        j += 1;
    }
    None
}

fn read_until_top_delim(bytes: &[u8], start: usize, delim: u8) -> Option<(&str, usize)> {
    let mut i = start;
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' => quote = Some(b),
            b'(' | b'[' => depth += 1,
            b')' | b']' => {
                if depth == 0 && b == delim {
                    let s = std::str::from_utf8(&bytes[start..i]).ok()?;
                    return Some((s, i));
                }
                depth = depth.saturating_sub(1);
            }
            c if c == delim && depth == 0 => {
                let s = std::str::from_utf8(&bytes[start..i]).ok()?;
                return Some((s, i));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_first_top_comma(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' => quote = Some(b),
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => return &s[..i],
            _ => {}
        }
        i += 1;
    }
    s
}

fn eval_php_literal(expr: &str) -> Value {
    let trimmed = expr.trim();
    if trimmed.eq_ignore_ascii_case("true") {
        return Value::Bool(true);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return Value::Bool(false);
    }
    if trimmed.eq_ignore_ascii_case("null") {
        return Value::Null;
    }
    if let Some((s, end)) = parse_php_string_arg(trimmed.as_bytes(), 0)
        && skip_ws(trimmed.as_bytes(), end) == trimmed.len()
    {
        return Value::String(s.into_bytes());
    }
    if let Ok(n) = trimmed.parse::<i64>() {
        return Value::Int(n);
    }
    if let Ok(f) = trimmed.parse::<f64>() {
        return Value::Float(f);
    }
    Value::String(trimmed.as_bytes().to_vec())
}

fn find_entry<'a>(
    entries: &'a [ConfigEntry],
    name: &str,
    type_filter: &str,
) -> Option<&'a ConfigEntry> {
    match type_filter {
        "constant" => entries
            .iter()
            .find(|e| e.kind == EntryKind::Constant && e.name == name),
        "variable" => entries
            .iter()
            .find(|e| e.kind == EntryKind::Variable && e.name == name),
        _ => entries
            .iter()
            .find(|e| e.kind == EntryKind::Constant && e.name == name)
            .or_else(|| {
                entries
                    .iter()
                    .find(|e| e.kind == EntryKind::Variable && e.name == name)
            }),
    }
}

fn php_quote_single(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' || ch == '\\' {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('\'');
    out
}

fn format_php_value(val: &str, raw: bool) -> String {
    if raw {
        val.to_owned()
    } else {
        php_quote_single(val)
    }
}

fn unescape_separator(sep: &str) -> String {
    let mut out = String::with_capacity(sep.len());
    let mut chars = sep.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

const SALT_CHARS: &[u8] =
    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*()-_ []{}<>~`+=,.;:/?|";

fn generate_salt_key() -> Result<String, String> {
    generate_salt_key_from(|buf| {
        getrandom::fill(buf).map_err(|e| format!("OS CSPRNG failure: {e}"))
    })
}

fn generate_salt_key_from<F>(mut fill_random: F) -> Result<String, String>
where
    F: FnMut(&mut [u8]) -> Result<(), String>,
{
    // Unbiased rejection sampling over the 91-byte salt alphabet (91 * 2 = 182 <= 256).
    let limit = (256usize / SALT_CHARS.len()) * SALT_CHARS.len();
    let mut out = String::with_capacity(64);
    let mut buf = [0u8; 128];
    while out.len() < 64 {
        fill_random(&mut buf)?;
        for &b in &buf {
            if (b as usize) < limit {
                out.push(SALT_CHARS[(b as usize) % SALT_CHARS.len()] as char);
                if out.len() == 64 {
                    break;
                }
            }
        }
    }
    Ok(out)
}

/// Finds the byte span of a `define( 'NAME', ... );` or `$name = ...;` statement in `src`.
fn find_statement_span(src: &str, kind: &EntryKind, name: &str) -> Option<(usize, usize)> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut in_block = false;
    while i < len {
        if in_block {
            if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                in_block = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            in_block = true;
            i += 2;
            continue;
        }
        if bytes[i..].starts_with(b"//") || bytes[i] == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        match kind {
            EntryKind::Constant => {
                if bytes[i..].starts_with(b"define")
                    && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
                {
                    let mut j = skip_ws(bytes, i + 6);
                    if j < len && bytes[j] == b'(' {
                        j += 1;
                        if let Some((found, after_name)) = parse_php_string_arg(bytes, j)
                            && found == name
                        {
                            let k = skip_ws(bytes, after_name);
                            if k < len
                                && bytes[k] == b','
                                && let Some((_, close_paren)) =
                                    read_until_top_delim(bytes, k + 1, b')')
                            {
                                let semi = skip_ws(bytes, close_paren + 1);
                                if semi < len && bytes[semi] == b';' {
                                    return Some((i, semi + 1));
                                }
                            }
                        }
                    }
                }
            }
            EntryKind::Variable => {
                if bytes[i] == b'$' {
                    let start = i + 1;
                    let mut j = start;
                    while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                        j += 1;
                    }
                    if &bytes[start..j] == name.as_bytes() {
                        let k = skip_ws(bytes, j);
                        if k < len
                            && bytes[k] == b'='
                            && (k + 1 >= len || (bytes[k + 1] != b'=' && bytes[k + 1] != b'>'))
                            && let Some((_, semi)) = read_until_top_delim(bytes, k + 1, b';')
                        {
                            return Some((i, semi + 1));
                        }
                    }
                }
            }
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let q = bytes[i];
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn transform_update_or_add(
    src: &str,
    kind: &EntryKind,
    name: &str,
    value: &str,
    raw: bool,
    add: bool,
    anchor: &str,
    placement: &str,
    separator: &str,
) -> Result<(String, bool), String> {
    let formatted_val = format_php_value(value, raw);
    let stmt = match kind {
        EntryKind::Constant => format!("define( '{}', {formatted_val} );", name),
        EntryKind::Variable => format!("${name} = {formatted_val};"),
    };

    if let Some((start, end)) = find_statement_span(src, kind, name) {
        let mut out = String::with_capacity(src.len() + stmt.len());
        out.push_str(&src[..start]);
        out.push_str(&stmt);
        out.push_str(&src[end..]);
        return Ok((out, false));
    }

    if !add {
        return Err("missing".into());
    }

    if anchor == "EOF" {
        let mut out = src.to_owned();
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&stmt);
        out.push_str(separator);
        return Ok((out, true));
    }

    if let Some(pos) = src.find(anchor) {
        let mut out = String::with_capacity(src.len() + stmt.len() + separator.len());
        if placement == "after" {
            let after = pos + anchor.len();
            out.push_str(&src[..after]);
            out.push_str(separator);
            out.push_str(&stmt);
            out.push_str(&src[after..]);
        } else {
            out.push_str(&src[..pos]);
            out.push_str(&stmt);
            out.push_str(separator);
            out.push_str(&src[pos..]);
        }
        return Ok((out, true));
    }

    Err(format!(
        "Unable to locate placement anchor '{anchor}' in config file."
    ))
}

fn transform_delete(src: &str, kind: &EntryKind, name: &str) -> Option<String> {
    let (start, end) = find_statement_span(src, kind, name)?;
    // Strip leading horizontal whitespace on the same line and one trailing newline.
    let mut line_start = start;
    while line_start > 0 && matches!(src.as_bytes()[line_start - 1], b' ' | b'\t') {
        line_start -= 1;
    }
    let mut line_end = end;
    if line_end < src.len() && src.as_bytes()[line_end] == b'\r' {
        line_end += 1;
    }
    if line_end < src.len() && src.as_bytes()[line_end] == b'\n' {
        line_end += 1;
    }
    let mut out = String::with_capacity(src.len());
    out.push_str(&src[..line_start]);
    out.push_str(&src[line_end..]);
    Some(out)
}

// =========================================================================
// Subcommand implementations
// =========================================================================

fn cmd_path(root: &Path) -> Result<(), Halt> {
    let path = locate_wp_config(root).ok_or_else(|| {
        error("'wp-config.php' not found.\nEither create one manually or use `wp config create`.")
    })?;
    emit_line(path.to_string_lossy().as_bytes());
    Ok(())
}

fn cmd_create(root: &Path, quiet: bool, assoc: &Assoc) -> Result<(), Halt> {
    let dbname = assoc.str("dbname").unwrap_or_default();
    let dbuser = assoc.str("dbuser").unwrap_or_default();
    let dbpass = assoc.str("dbpass").unwrap_or_default();
    let dbhost = assoc.str("dbhost").unwrap_or("localhost");
    let dbprefix = assoc.str("dbprefix").unwrap_or("wp_");
    let dbcharset = assoc.str("dbcharset").unwrap_or("utf8");
    let dbcollate = assoc.str("dbcollate").unwrap_or("");
    let locale = assoc.str("locale").unwrap_or("");
    let skip_salts = flag_bool(assoc, "skip-salts", false);
    let force = flag_bool(assoc, "force", false);
    let extra_php_flag = flag_bool(assoc, "extra-php", false);

    let dest = match assoc.str("config-file").filter(|s| !s.is_empty()) {
        Some(cf) => PathBuf::from(cf),
        None => root.join("wp-config.php"),
    };
    let base = config_basename(&dest);

    if dest.exists() && !force {
        return Err(error(&format!("The '{base}' file already exists.")));
    }

    let extra_php = if extra_php_flag {
        let mut buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut buf);
        buf
    } else {
        String::new()
    };

    let mut content = String::with_capacity(2048);
    content.push_str("<?php\n");
    content.push_str(&format!(
        "define( 'DB_NAME', {} );\n",
        php_quote_single(dbname)
    ));
    content.push_str(&format!(
        "define( 'DB_USER', {} );\n",
        php_quote_single(dbuser)
    ));
    content.push_str(&format!(
        "define( 'DB_PASSWORD', {} );\n",
        php_quote_single(dbpass)
    ));
    content.push_str(&format!(
        "define( 'DB_HOST', {} );\n",
        php_quote_single(dbhost)
    ));
    content.push_str(&format!(
        "define( 'DB_CHARSET', {} );\n",
        php_quote_single(dbcharset)
    ));
    content.push_str(&format!(
        "define( 'DB_COLLATE', {} );\n\n",
        php_quote_single(dbcollate)
    ));

    if !skip_salts {
        for key in DEFAULT_SALT_CONSTANTS {
            let salt = generate_salt_key().map_err(|e| error(&e))?;
            content.push_str(&format!(
                "define( '{key}', {} );\n",
                php_quote_single(&salt)
            ));
        }
        content.push('\n');
    }

    content.push_str(&format!(
        "$table_prefix = {};\n\n",
        php_quote_single(dbprefix)
    ));

    if !locale.is_empty() {
        content.push_str(&format!(
            "define( 'WPLANG', {} );\n\n",
            php_quote_single(locale)
        ));
    }

    if !extra_php.is_empty() {
        content.push_str(&extra_php);
        if !extra_php.ends_with('\n') {
            content.push('\n');
        }
        content.push('\n');
    }

    content.push_str("if ( ! defined( 'WP_DEBUG' ) ) {\n");
    content.push_str("\tdefine( 'WP_DEBUG', false );\n");
    content.push_str("}\n\n");
    content.push_str("/* That's all, stop editing! Happy publishing. */\n\n");
    content.push_str("if ( ! defined( 'ABSPATH' ) ) {\n");
    content.push_str("\tdefine( 'ABSPATH', __DIR__ . '/' );\n");
    content.push_str("}\n\n");
    content.push_str("require_once ABSPATH . 'wp-settings.php';\n");

    fs::write(&dest, content)
        .map_err(|e| error(&format!("Could not create '{base}' file: {e}")))?;
    emit_success(quiet, &format!("Generated '{base}' file."));
    Ok(())
}

fn cmd_get(root: &Path, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let name = &args[0];
    let type_filter = assoc.str("type").unwrap_or("all");
    let fmt = assoc.str("format").unwrap_or("var_export");
    let path = resolve_config_path(root, assoc)?;
    let src = fs::read_to_string(&path).map_err(|e| error(&e.to_string()))?;
    let entries = parse_wp_config(&src);
    let Some(entry) = find_entry(&entries, name, type_filter) else {
        return Err(missing_entry_error(type_filter, name, &path));
    };

    match fmt {
        "json" => {
            let encoded = json_encode(&entry.value)?;
            emit_line(&encoded);
        }
        "yaml" => {
            let mut list = PhpArray::new();
            list.insert(Key::Int(0), entry.value.clone());
            out(&yaml_dump(&Value::Array(list)));
            out(b"\n");
        }
        "dotenv" | "var_export" => {
            let bytes = scalar_string(&entry.value)?;
            emit_line(&bytes);
        }
        other => return Err(error(&format!("Invalid format: {other}"))),
    }
    Ok(())
}

fn cmd_has(root: &Path, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let name = &args[0];
    let type_filter = assoc.str("type").unwrap_or("all");
    let path = resolve_config_path(root, assoc)?;
    let src = fs::read_to_string(&path).map_err(|e| error(&e.to_string()))?;
    let entries = parse_wp_config(&src);
    if find_entry(&entries, name, type_filter).is_some() {
        Ok(())
    } else {
        Err(Halt(1))
    }
}

fn cmd_is_true(root: &Path, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let name = &args[0];
    let type_filter = assoc.str("type").unwrap_or("all");
    let path = resolve_config_path(root, assoc)?;
    let src = fs::read_to_string(&path).map_err(|e| error(&e.to_string()))?;
    let entries = parse_wp_config(&src);
    let Some(entry) = find_entry(&entries, name, type_filter) else {
        return Err(missing_entry_error(type_filter, name, &path));
    };
    if entry.value.to_bool() {
        Ok(())
    } else {
        Err(Halt(1))
    }
}

fn cmd_set(root: &Path, quiet: bool, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let name = &args[0];
    let value = &args[1];
    let type_filter = assoc.str("type").unwrap_or("all");
    let add = flag_bool(assoc, "add", true);
    let raw = flag_bool(assoc, "raw", false);
    let anchor = assoc.str("anchor").unwrap_or(DEFAULT_ANCHOR);
    let placement = assoc.str("placement").unwrap_or("before");
    let sep_raw = assoc.str("separator").unwrap_or("\n");
    let separator = unescape_separator(sep_raw);

    let path = resolve_config_path(root, assoc)?;
    let base = config_basename(&path);
    let src = fs::read_to_string(&path).map_err(|e| error(&e.to_string()))?;

    let target_kind = match type_filter {
        "constant" => EntryKind::Constant,
        "variable" => EntryKind::Variable,
        _ => {
            if find_statement_span(&src, &EntryKind::Constant, name).is_some() {
                EntryKind::Constant
            } else if find_statement_span(&src, &EntryKind::Variable, name).is_some() {
                EntryKind::Variable
            } else {
                EntryKind::Constant
            }
        }
    };

    let (updated, was_added) = match transform_update_or_add(
        &src,
        &target_kind,
        name,
        value,
        raw,
        add,
        anchor,
        placement,
        &separator,
    ) {
        Ok(res) => res,
        Err(msg) if msg == "missing" => return Err(missing_entry_error(type_filter, name, &path)),
        Err(msg) => {
            return Err(error(&format!(
                "Could not process the '{base}' transformation.\nReason: {msg}"
            )));
        }
    };

    fs::write(&path, updated).map_err(|e| error(&e.to_string()))?;
    let kind_word = match target_kind {
        EntryKind::Constant => "constant",
        EntryKind::Variable => "variable",
    };
    let raw_prefix = if raw { "raw " } else { "" };
    if was_added {
        emit_success(
            quiet,
            &format!(
                "Added the {kind_word} '{name}' to the '{base}' file with the {raw_prefix}value '{value}'."
            ),
        );
    } else {
        emit_success(
            quiet,
            &format!(
                "Updated the {kind_word} '{name}' in the '{base}' file with the {raw_prefix}value '{value}'."
            ),
        );
    }
    Ok(())
}

fn cmd_delete(root: &Path, quiet: bool, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let name = &args[0];
    let type_filter = assoc.str("type").unwrap_or("all");
    let path = resolve_config_path(root, assoc)?;
    let base = config_basename(&path);
    let src = fs::read_to_string(&path).map_err(|e| error(&e.to_string()))?;

    let target_kind = match type_filter {
        "constant" => EntryKind::Constant,
        "variable" => EntryKind::Variable,
        _ => {
            if find_statement_span(&src, &EntryKind::Constant, name).is_some() {
                EntryKind::Constant
            } else if find_statement_span(&src, &EntryKind::Variable, name).is_some() {
                EntryKind::Variable
            } else {
                return Err(missing_entry_error(type_filter, name, &path));
            }
        }
    };

    let Some(updated) = transform_delete(&src, &target_kind, name) else {
        return Err(missing_entry_error(type_filter, name, &path));
    };
    fs::write(&path, updated).map_err(|e| error(&e.to_string()))?;
    let kind_word = match target_kind {
        EntryKind::Constant => "constant",
        EntryKind::Variable => "variable",
    };
    emit_success(
        quiet,
        &format!("Deleted the {kind_word} '{name}' from the '{base}' file."),
    );
    Ok(())
}

fn cmd_list(root: &Path, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let path = resolve_config_path(root, assoc)?;
    let src = fs::read_to_string(&path).map_err(|e| error(&e.to_string()))?;
    let mut entries = parse_wp_config(&src);

    let strict = flag_bool(assoc, "strict", false);
    if !args.is_empty() {
        entries.retain(|e| {
            args.iter().any(|flt| {
                if strict {
                    e.name == *flt
                } else {
                    e.name.contains(flt.as_str())
                }
            })
        });
    }

    let fmt = assoc.str("format").unwrap_or("table");
    let fields: Vec<String> = match assoc.get("fields") {
        Some(arg) => arg_string(arg)
            .split(',')
            .map(|f| f.trim().to_owned())
            .filter(|f| !f.is_empty())
            .collect(),
        None => vec!["name".into(), "value".into(), "type".into()],
    };

    if fmt == "dotenv" {
        for e in &entries {
            let formatted = match &e.value {
                Value::Bool(true) => "1".to_owned(),
                Value::Int(n) => n.to_string(),
                Value::Float(f) => wprs_php::storage::php_float_string(*f),
                _ => {
                    let val_bytes = scalar_string(&e.value)?;
                    let val_s = String::from_utf8_lossy(&val_bytes);
                    php_quote_single(&val_s)
                }
            };
            emit_line(format!("{}={formatted}", e.name).as_bytes());
        }
        return Ok(());
    }

    let mut rows: Vec<PhpArray> = Vec::with_capacity(entries.len());
    for e in &entries {
        let mut row = PhpArray::new();
        row.insert(
            Key::from_bytes(b"name".to_vec()),
            Value::String(e.name.as_bytes().to_vec()),
        );
        row.insert(Key::from_bytes(b"value".to_vec()), e.value.clone());
        let type_str = match e.kind {
            EntryKind::Constant => "constant",
            EntryKind::Variable => "variable",
        };
        row.insert(
            Key::from_bytes(b"type".to_vec()),
            Value::String(type_str.as_bytes().to_vec()),
        );
        rows.push(row);
    }

    match fmt {
        "json" => {
            let mut list = PhpArray::new();
            for (i, item) in rows.iter().enumerate() {
                let mut picked = PhpArray::new();
                for f in &fields {
                    let k = Key::from_bytes(f.as_bytes().to_vec());
                    picked.insert(k.clone(), item.get(&k).cloned().unwrap_or(Value::Null));
                }
                list.insert(Key::Int(i as i64), Value::Array(picked));
            }
            out(&json_encode(&Value::Array(list))?);
        }
        "yaml" => {
            let mut list = PhpArray::new();
            for (i, item) in rows.iter().enumerate() {
                let mut picked = PhpArray::new();
                for f in &fields {
                    let k = Key::from_bytes(f.as_bytes().to_vec());
                    picked.insert(k.clone(), item.get(&k).cloned().unwrap_or(Value::Null));
                }
                list.insert(Key::Int(i as i64), Value::Array(picked));
            }
            out(&yaml_dump(&Value::Array(list)));
        }
        "csv" => {
            let mut buf = Vec::new();
            write_csv_line(&mut buf, fields.iter().map(|f| f.as_bytes().to_vec()));
            for item in &rows {
                let mut cells = Vec::with_capacity(fields.len());
                for f in &fields {
                    let k = Key::from_bytes(f.as_bytes().to_vec());
                    let v = item.get(&k).cloned().unwrap_or(Value::Null);
                    cells.push(scalar_string(&v)?);
                }
                write_csv_line(&mut buf, cells.into_iter());
            }
            out(&buf);
        }
        "table" => {
            // Piped output (matches `format::show_table` under is_piped).
            let headers: Vec<Vec<u8>> = fields.iter().map(|f| f.as_bytes().to_vec()).collect();
            emit_line(&headers.join(&b'\t'));
            for item in &rows {
                let mut cells = Vec::with_capacity(fields.len());
                for f in &fields {
                    let k = Key::from_bytes(f.as_bytes().to_vec());
                    let v = item.get(&k).cloned().unwrap_or(Value::Null);
                    cells.push(scalar_string(&v)?);
                }
                emit_line(&cells.join(&b'\t'));
            }
        }
        other => return Err(error(&format!("Invalid format: {other}"))),
    }

    Ok(())
}

fn write_csv_line(buf: &mut Vec<u8>, cells: impl Iterator<Item = Vec<u8>>) {
    for (i, cell) in cells.enumerate() {
        if i > 0 {
            buf.push(b',');
        }
        if cell
            .iter()
            .any(|b| matches!(b, b',' | b'"' | b'\\' | b'\n' | b'\r' | b'\t' | b' '))
        {
            buf.push(b'"');
            for &b in &cell {
                if b == b'"' {
                    buf.push(b'"');
                }
                buf.push(b);
            }
            buf.push(b'"');
        } else {
            buf.extend_from_slice(&cell);
        }
    }
    buf.push(b'\n');
}

fn cmd_shuffle_salts(root: &Path, quiet: bool, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let force = flag_bool(assoc, "force", false);
    let has_keys = !args.is_empty();
    let keys: Vec<String> = if has_keys {
        args.to_vec()
    } else {
        DEFAULT_SALT_CONSTANTS
            .iter()
            .map(|s| (*s).to_owned())
            .collect()
    };

    let mut secret_keys: Vec<(String, String)> = Vec::new();
    let mut skipped = 0usize;
    for key in &keys {
        let salt = generate_salt_key().map_err(|e| error(&e))?;
        if !force && !DEFAULT_SALT_CONSTANTS.contains(&key.as_str()) {
            emit_warning(
                quiet,
                &format!("Could not shuffle the unknown key '{key}'."),
            );
            skipped += 1;
            continue;
        }
        secret_keys.push((key.clone(), salt.trim().to_owned()));
    }

    let path = resolve_config_path(root, assoc)?;
    let base = config_basename(&path);
    let mut src = fs::read_to_string(&path).map_err(|e| error(&e.to_string()))?;

    let mut successes = 0usize;
    let mut errors = 0usize;
    for (key, value) in secret_keys {
        match transform_update_or_add(
            &src,
            &EntryKind::Constant,
            &key,
            &value,
            false,
            true,
            DEFAULT_ANCHOR,
            "before",
            "\n",
        ) {
            Ok((next, _)) => {
                src = next;
                successes += 1;
            }
            Err(_) => {
                errors += 1;
            }
        }
    }

    fs::write(&path, src).map_err(|e| {
        error(&format!(
            "Could not process the '{base}' transformation.\nReason: {e}"
        ))
    })?;

    if has_keys {
        let count = keys.len();
        let skipped_note = if skipped > 0 {
            format!(" ({skipped} skipped)")
        } else {
            String::new()
        };
        if errors > 0 {
            return Err(error(&format!(
                "Only shuffled {successes} of {count} salts ({errors} failed){skipped_note}."
            )));
        }
        emit_success(
            quiet,
            &format!("Shuffled {successes} of {count} salts{skipped_note}."),
        );
    } else {
        emit_success(quiet, "Shuffled the salt keys.");
    }
    Ok(())
}

/// Split an `$EDITOR` command line into `(program, args)` without invoking a shell.
/// Supports simple single- and double-quoted segments and backslash escapes outside
/// single quotes, preventing shell metacharacter injection via `$EDITOR`.
pub(super) fn split_editor_command(editor: &str) -> Option<(String, Vec<String>)> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut has_token = false;

    for ch in editor.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            has_token = true;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
            has_token = true;
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => escaped = true,
                _ => cur.push(ch),
            }
            has_token = true;
            continue;
        }
        match ch {
            '\'' => {
                in_single = true;
                has_token = true;
            }
            '"' => {
                in_double = true;
                has_token = true;
            }
            '\\' => {
                escaped = true;
                has_token = true;
            }
            c if c.is_whitespace() => {
                if has_token {
                    parts.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            _ => {
                cur.push(ch);
                has_token = true;
            }
        }
    }
    if in_single || in_double || escaped {
        return None;
    }
    if has_token {
        parts.push(cur);
    }
    let mut iter = parts.into_iter();
    let prog = iter.next()?;
    Some((prog, iter.collect()))
}

/// Create a private (`0o600` on Unix) temporary file with an unpredictable CSPRNG
/// name using `O_CREAT | O_EXCL` (`create_new(true)`), avoiding symlink attacks
/// and world-readable temp files for sensitive data like `wp-config.php`.
pub(super) fn create_private_temp_file(
    stem: &str,
    ext: &str,
    content: &[u8],
) -> Result<std::path::PathBuf, std::io::Error> {
    use std::io::Write;
    let tmpdir = std::env::temp_dir();
    let safe_stem: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(48)
        .collect();
    let safe_stem = if safe_stem.is_empty() {
        "wprs-tmp".to_string()
    } else {
        safe_stem
    };
    let safe_ext: String = ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect();
    for _ in 0..32 {
        let rand = wprs_auth::pluggable::generate_password(16)
            .map_err(|_| std::io::Error::other("CSPRNG failure generating temporary filename"))?;
        let name = if safe_ext.is_empty() {
            format!("{safe_stem}-{rand}")
        } else {
            format!("{safe_stem}-{rand}.{safe_ext}")
        };
        let candidate = tmpdir.join(name);
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(content) {
                    let _ = fs::remove_file(&candidate);
                    return Err(e);
                }
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate unique temporary file",
    ))
}

fn cmd_edit(root: &Path, quiet: bool, assoc: &Assoc) -> Result<(), Halt> {
    let path = resolve_config_path(root, assoc)?;
    let base = config_basename(&path);
    let original = fs::read_to_string(&path).map_err(|e| error(&e.to_string()))?;

    let editor = std::env::var("EDITOR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "vi".to_owned());
    let Some((prog, editor_args)) = split_editor_command(&editor) else {
        return Err(error("Invalid EDITOR command."));
    };

    let tmp_path = create_private_temp_file("wprs-config-edit", "php", original.as_bytes())
        .map_err(|e| error(&e.to_string()))?;

    let status = ProcessCommand::new(&prog)
        .args(&editor_args)
        .arg(&tmp_path)
        .status();

    let edited = fs::read_to_string(&tmp_path).ok();
    let _ = fs::remove_file(&tmp_path);

    let Ok(st) = status else {
        return Err(error("Could not launch editor."));
    };
    if !st.success() {
        return Err(error("Editor exited with non-zero status."));
    }
    let Some(new_content) = edited else {
        return Err(error("Could not read edited file."));
    };
    if new_content == original {
        emit_warning(quiet, &format!("No changes made to {base}, aborted."));
        return Ok(());
    }
    fs::write(&path, new_content).map_err(|e| error(&e.to_string()))?;
    emit_success(quiet, &format!("Updated '{base}' file."));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_constants_and_variables_in_wp_order() {
        let sample = "<?php\ndefine( 'DB_NAME', 'mydb' );\n$table_prefix = 'wp_';\ndefine( 'WP_DEBUG', false );\n";
        let entries = parse_wp_config(sample);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "table_prefix");
        assert_eq!(entries[0].kind, EntryKind::Variable);
        assert_eq!(entries[1].name, "DB_NAME");
        assert_eq!(entries[2].name, "WP_DEBUG");
        assert_eq!(entries[2].value, Value::Bool(false));
    }

    #[test]
    fn transform_add_update_delete_roundtrip() {
        let base = "<?php\ndefine( 'A', '1' );\n/* That's all, stop editing! */\n";
        let (added, is_new) = transform_update_or_add(
            base,
            &EntryKind::Constant,
            "B",
            "two",
            false,
            true,
            DEFAULT_ANCHOR,
            "before",
            "\n",
        )
        .unwrap();
        assert!(is_new);
        assert!(added.contains("define( 'B', 'two' );"));
        let (updated, is_new2) = transform_update_or_add(
            &added,
            &EntryKind::Constant,
            "B",
            "true",
            true,
            true,
            DEFAULT_ANCHOR,
            "before",
            "\n",
        )
        .unwrap();
        assert!(!is_new2);
        assert!(updated.contains("define( 'B', true );"));
        let deleted = transform_delete(&updated, &EntryKind::Constant, "B").unwrap();
        assert!(!deleted.contains("'B'"));
    }

    #[test]
    fn editor_parser_and_private_temp_file() {
        let (prog, args) =
            split_editor_command("code --wait \"--user-data-dir=/tmp/a b\"").unwrap();
        assert_eq!(prog, "code");
        assert_eq!(args, vec!["--wait", "--user-data-dir=/tmp/a b"]);
        assert!(split_editor_command("vi 'unclosed").is_none());

        let tmp = create_private_temp_file("wprs-test", "php", b"secret").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&tmp).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn generate_salt_key_uses_csprng_and_fails_closed() {
        let a = generate_salt_key().unwrap();
        let b = generate_salt_key().unwrap();
        assert_eq!(a.len(), 64);
        assert_eq!(b.len(), 64);
        assert_ne!(a, b);
        assert!(a.bytes().all(|ch| SALT_CHARS.contains(&ch)));

        let err = generate_salt_key_from(|_| Err("entropy unavailable".into()))
            .expect_err("CSPRNG failure must fail closed without LCG fallback");
        assert!(err.contains("entropy unavailable"));
    }
}
