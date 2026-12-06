//! `wp option` (wp-cli/entity-command Option_Command, WP-CLI 2.11.0).

use super::format::{Formatter, arg_string, truthy};
use super::{Arg, Assoc, Cli, Command, Halt, Param, unsupported};
use std::cmp::Ordering;
use wprs_options::{OptionsContext, OptionsWriteContext};
use wprs_php::{Key, PhpArray, Value};

const AUTOLOAD: &[&str] = &["on", "off", "yes", "no"];

pub(super) static COMMANDS: &[Command] = &[
    Command {
        path: "option add",
        alias: None,
        synopsis: "<key> [<value>] [--format=<format>] [--autoload=<autoload>]",
        params: &[
            Param {
                name: "format",
                desc: "The serialization format for the value.",
                options: &["plaintext", "json"],
                default: Some("plaintext"),
            },
            Param {
                name: "autoload",
                desc: "Should this option be automatically loaded.",
                options: AUTOLOAD,
                default: None,
            },
        ],
        run: Some(add),
    },
    Command {
        path: "option delete",
        alias: None,
        synopsis: "<key>...",
        params: &[],
        run: Some(delete),
    },
    Command {
        path: "option get",
        alias: None,
        synopsis: "<key> [--format=<format>]",
        params: &[Param {
            name: "format",
            desc: "Get value in a particular format.",
            options: &["var_export", "json", "yaml"],
            default: Some("var_export"),
        }],
        run: Some(get),
    },
    Command {
        path: "option get-autoload",
        alias: None,
        synopsis: "<key>",
        params: &[],
        run: Some(get_autoload),
    },
    Command {
        path: "option list",
        alias: None,
        synopsis: "[--search=<pattern>] [--exclude=<pattern>] [--autoload=<value>] [--transients] [--unserialize] [--field=<field>] [--fields=<fields>] [--format=<format>] [--orderby=<fields>] [--order=<order>]",
        params: &[
            Param {
                name: "format",
                desc: "The serialization format for the value. total_bytes displays the total size of matching options in bytes.",
                options: &["table", "json", "csv", "count", "yaml", "total_bytes"],
                default: Some("table"),
            },
            Param {
                name: "orderby",
                desc: "Set orderby which field.",
                options: &["option_id", "option_name", "option_value"],
                default: Some("option_id"),
            },
            Param {
                name: "order",
                desc: "Set ascending or descending order.",
                options: &["asc", "desc"],
                default: Some("asc"),
            },
        ],
        run: Some(list),
    },
    Command {
        path: "option patch",
        alias: None,
        synopsis: "<action> <key> <key-path>... [<value>] [--format=<format>]",
        params: &[
            Param {
                name: "action",
                desc: "Patch action to perform.",
                options: &["insert", "update", "delete"],
                default: None,
            },
            Param {
                name: "format",
                desc: "The serialization format for the value.",
                options: &["plaintext", "json"],
                default: Some("plaintext"),
            },
        ],
        run: Some(patch),
    },
    Command {
        path: "option pluck",
        alias: None,
        synopsis: "<key> <key-path>... [--format=<format>]",
        params: &[Param {
            name: "format",
            desc: "The output format of the value.",
            options: &["plaintext", "json", "yaml"],
            default: Some("plaintext"),
        }],
        run: Some(pluck),
    },
    Command {
        path: "option set-autoload",
        alias: None,
        synopsis: "<key> <autoload>",
        params: &[Param {
            name: "autoload",
            desc: "Should this option be automatically loaded.",
            options: AUTOLOAD,
            default: None,
        }],
        run: Some(set_autoload),
    },
    Command {
        path: "option update",
        alias: Some("set"),
        synopsis: "<key> [<value>] [--autoload=<autoload>] [--format=<format>]",
        params: &[
            Param {
                name: "autoload",
                desc: "Requires WP 4.2. Should this option be automatically loaded.",
                options: AUTOLOAD,
                default: None,
            },
            Param {
                name: "format",
                desc: "The serialization format for the value.",
                options: &["plaintext", "json"],
                default: Some("plaintext"),
            },
        ],
        run: Some(update),
    },
];

fn option_error(error: wprs_options::OptionError) -> Halt {
    match error {
        wprs_options::OptionError::Unsupported(part) => unsupported(part),
        other => super::error(&format!("wprs: {other}")),
    }
}

fn get(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let key = &args[0];
    let value = wprs_options::get(&mut cli.ctx, key, None).map_err(option_error)?;
    if value == Value::Bool(false) {
        return Err(cli.error(&format!("Could not get '{key}' option. Does it exist?")));
    }
    super::print_value(&value, assoc)
}

fn add(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let key = &args[0];
    let raw = super::arg_or_stdin(args, 1);
    let value = super::read_value(cli, raw, assoc)?;
    let autoload = match assoc.str("autoload") {
        Some("no" | "off") => "no",
        _ => "yes",
    };
    let autoload = Value::String(autoload.as_bytes().to_vec());
    if wprs_options::add(&mut cli.ctx, key, value, &autoload).map_err(option_error)? {
        cli.success(&format!("Added '{key}' option."));
        Ok(())
    } else {
        Err(cli.error(&format!(
            "Could not add option '{key}'. Does it already exist?"
        )))
    }
}

fn sanitize(cli: &mut Cli, key: &str, value: Value) -> Result<Value, Halt> {
    wprs_formatting::sanitize_option(&mut cli.ctx, key, value).map_err(|e| match e {
        wprs_formatting::SanitizeError::Unsupported(part) => unsupported(part),
        wprs_formatting::SanitizeError::Context(error) => option_error(error),
    })
}

fn update(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let key = args[0].as_str();
    let raw = super::arg_or_stdin(args, 1);
    let value = super::read_value(cli, raw, assoc)?;
    let autoload = match assoc.get("autoload") {
        Some(Arg::Str(a)) if AUTOLOAD.contains(&a.as_str()) => Some(a.clone()),
        _ => None,
    };
    let mut value = sanitize(cli, key, value)?;
    // "Sanitization WordPress normally performs when getting an option".
    if matches!(key, "siteurl" | "home" | "category_base" | "tag_base") {
        let Value::String(text) = &value else {
            return Err(unsupported("untrailingslashit() of a non-string value"));
        };
        let end = text
            .iter()
            .rposition(|b| !matches!(b, b'/' | b'\\'))
            .map_or(0, |i| i + 1);
        value = Value::String(text[..end].to_vec());
    }
    let current = wprs_options::get(&mut cli.ctx, key, None).map_err(option_error)?;
    let old = sanitize(cli, key, current.clone())?;
    if value == old && autoload.is_none() {
        cli.success(&format!("Value passed for '{key}' option is unchanged."));
        return Ok(());
    }
    // Core's update_option_{$option} callbacks that write more than the
    // option (default-filters.php, update.php).
    if key == "WPLANG" {
        return Err(unsupported("wp_clean_update_cache() for WPLANG"));
    }
    let autoload = autoload.map_or(Value::Null, |a| Value::String(a.into_bytes()));
    if wprs_options::update(&mut cli.ctx, key, value.clone(), &autoload).map_err(option_error)? {
        if key == "home" {
            update_https_migration_required(cli, &current, &value)?;
        }
        cli.success(&format!("Updated '{key}' option."));
        Ok(())
    } else {
        Err(cli.error(&format!("Could not update option '{key}'.")))
    }
}

/// The 'update_option_home' action's wp_update_https_migration_required()
/// (default-filters.php), which update_option() fires once home has changed.
fn update_https_migration_required(cli: &mut Cli, old: &Value, new: &Value) -> Result<(), Halt> {
    let installing = cli.ctx.option_flags().installing;
    let fresh_site = wprs_options::get(&mut cli.ctx, "fresh_site", None)
        .map_err(option_error)?
        .to_bool();
    let old = String::from_utf8_lossy(&old.to_string_bytes()).into_owned();
    let new = String::from_utf8_lossy(&new.to_string_bytes()).into_owned();
    match wprs_hooks::core_apis_compat::wp_update_https_migration_required(
        installing, &old, &new, fresh_site,
    ) {
        Some(required) => {
            wprs_options::update(
                &mut cli.ctx,
                "https_migration_required",
                Value::Bool(required),
                &Value::Null,
            )
            .map_err(option_error)?;
        }
        None if !installing => {
            wprs_options::delete(&mut cli.ctx, "https_migration_required").map_err(option_error)?;
        }
        None => {}
    }
    Ok(())
}

fn get_autoload(cli: &mut Cli, args: &[String], _: &Assoc) -> Result<(), Halt> {
    let key = &args[0];
    match cli
        .ctx
        .option_autoload(key.as_bytes())
        .map_err(option_error)?
    {
        Some(autoload) => {
            cli.log(&autoload);
            Ok(())
        }
        None => Err(cli.error(&format!("Could not get '{key}' option. Does it exist?"))),
    }
}

fn set_autoload(cli: &mut Cli, args: &[String], _: &Assoc) -> Result<(), Halt> {
    let (key, autoload) = (&args[0], &args[1]);
    let Some(previous) = cli
        .ctx
        .option_autoload(key.as_bytes())
        .map_err(option_error)?
    else {
        return Err(cli.error(&format!("Could not get '{key}' option. Does it exist?")));
    };
    if previous == autoload.as_bytes() {
        cli.success(&format!(
            "Autoload value passed for '{key}' option is unchanged."
        ));
        return Ok(());
    }
    // $wpdb->update(); the cache refresh only touches this process's cache.
    cli.ctx
        .set_autoload_rows(&[key.as_bytes().to_vec()], autoload.as_bytes())
        .map_err(option_error)?;
    cli.success(&format!("Updated autoload value for '{key}' option."));
    Ok(())
}

fn delete(cli: &mut Cli, args: &[String], _: &Assoc) -> Result<(), Halt> {
    if args.iter().any(|key| key == "site_logo") {
        return Err(unsupported(
            "_delete_custom_logo_on_remove_site_logo() for site_logo",
        ));
    }
    for key in args {
        if wprs_options::delete(&mut cli.ctx, key).map_err(option_error)? {
            cli.success(&format!("Deleted '{key}' option."));
        } else {
            cli.warning(&format!("Could not delete '{key}' option. Does it exist?"));
        }
    }
    Ok(())
}

/// Option_Command::esc_like with the `*` and `?` wildcards.
pub(super) fn like_pattern(pattern: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for &b in pattern.as_bytes() {
        match b {
            b'_' | b'%' | b'\\' => out.extend_from_slice(&[b'\\', b]),
            b'*' => out.push(b'%'),
            b'?' => out.push(b'_'),
            _ => out.push(b),
        }
    }
    out
}

/// wpdb::prepare( '%s', $value ).
pub(super) fn quoted(value: &[u8]) -> Vec<u8> {
    [b"'".as_slice(), &wprs_db::esc_sql(value), b"'"].concat()
}

/// The option_value text WordPress stores, and the stored value: wprs keeps
/// structured values as JSON (SPEC 5.3), WordPress as PHP serialization.
pub(super) fn wordpress_text(raw: &[u8]) -> Result<(Vec<u8>, Value), Halt> {
    match wprs_php::decode_stored(raw) {
        // maybe_serialize() serializes a string that is_serialized() again.
        Value::String(text) if !wprs_php::is_serialized(&text, true) => {
            Ok((text.clone(), Value::String(text)))
        }
        value => Ok((
            wprs_php::php_serialize(&value)
                .map_err(|e| unsupported(format_args!("serializing a stored value ({e})")))?,
            value,
        )),
    }
}

/// PHP 8 `$a > $b` for two strings: numeric strings compare as numbers.
pub(super) fn php_compare(a: &[u8], b: &[u8]) -> Ordering {
    let number = |s: &[u8]| Value::String(s.to_vec()).numeric_value();
    match (number(a), number(b)) {
        (Some(Value::Int(x)), Some(Value::Int(y))) => x.cmp(&y),
        (Some(x), Some(y)) => {
            let float = |v: Value| match v {
                Value::Int(n) => n as f64,
                Value::Float(f) => f,
                _ => 0.0,
            };
            float(x).partial_cmp(&float(y)).unwrap_or(Ordering::Equal)
        }
        _ => a.cmp(b),
    }
}

struct OptionRow {
    name: Vec<u8>,
    value: Vec<u8>,
    decoded: Value,
    autoload: Vec<u8>,
}

fn list(cli: &mut Cli, _: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let pattern = match assoc.get("search") {
        Some(search) => like_pattern(&arg_string(search)),
        None => b"%".to_vec(),
    };
    let exclude = assoc
        .get("exclude")
        .map(|e| like_pattern(&arg_string(e)))
        .unwrap_or_default();
    let format = assoc.get("format").map(arg_string).unwrap_or_default();
    let total_bytes = format == "total_bytes";
    let autoload_query = match assoc.get("autoload").map(arg_string).as_deref() {
        None => "",
        Some("on" | "yes") => " AND autoload='yes'",
        Some("off" | "no") => " AND autoload='no'",
        Some(_) => {
            return Err(cli.error("Value of '--autoload' should be 'on', 'off', 'yes', or 'no'."));
        }
    };
    let transients = assoc
        .get("transients")
        .is_some_and(|t| truthy(&arg_string(t)));
    let transients_query = if transients {
        " AND option_name LIKE '\\_transient\\_%'\n\t\t\tOR option_name LIKE '\\_site\\_transient\\_%'"
    } else {
        " AND option_name NOT LIKE '\\_transient\\_%'\n\t\t\tAND option_name NOT LIKE '\\_site\\_transient\\_%'"
    };
    let truthy_bytes = |s: &[u8]| !s.is_empty() && s != b"0";
    if !truthy_bytes(&pattern) {
        return Err(unsupported("'wp option list' with an empty --search"));
    }
    let mut sql = b"WHERE `option_name` LIKE ".to_vec();
    sql.extend_from_slice(&quoted(&pattern));
    if truthy_bytes(&exclude) {
        sql.extend_from_slice(b" AND `option_name` NOT LIKE ");
        sql.extend_from_slice(&quoted(&exclude));
    }
    sql.extend_from_slice(autoload_query.as_bytes());
    sql.extend_from_slice(transients_query.as_bytes());
    let table = cli
        .ctx
        .database
        .table("options")
        .map_err(|_| unsupported("the options table name"))?;
    let Ok(where_sql) = String::from_utf8(sql) else {
        return Err(unsupported("a non-UTF-8 option pattern"));
    };
    let sql = format!("SELECT `option_name`,`option_value`,`autoload` FROM {table} {where_sql}");
    let database = cli.ctx.database.clone();
    let rows = database
        .query_rows(&mut cli.ctx.connection, &sql)
        .map_err(|_| super::error("wprs: could not read the options table."))?;
    let mut options = Vec::new();
    for row in rows {
        let column = |name: &str| {
            row.iter()
                .find(|(n, _)| n == name)
                .and_then(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let (value, decoded) = wordpress_text(&column("option_value"))?;
        options.push(OptionRow {
            name: column("option_name"),
            value,
            decoded,
            autoload: column("autoload"),
        });
    }
    let orderby = assoc.str("orderby").unwrap_or("option_id");
    let desc = assoc.str("order") == Some("desc");
    if total_bytes {
        // SUM(LENGTH(option_value)) is a single row; NULL when none match.
        let line = if options.is_empty() {
            String::new()
        } else {
            options
                .iter()
                .map(|o| o.value.len())
                .sum::<usize>()
                .to_string()
        };
        cli.line(line.as_bytes());
        return Ok(());
    }
    if orderby != "option_id" {
        // usort with a bool comparator: PHP 8 retries with swapped operands,
        // so this is a stable three-way sort on PHP's `>`.
        let key = |o: &OptionRow| -> Vec<u8> {
            if orderby == "option_name" {
                o.name.clone()
            } else {
                o.value.clone()
            }
        };
        let compare = |a: &OptionRow, b: &OptionRow| {
            let order = php_compare(&key(a), &key(b));
            if desc { order.reverse() } else { order }
        };
        options.sort_by(compare);
        // A non-transitive PHP comparison makes the order zend_sort's.
        for i in 0..options.len() {
            for j in i + 1..options.len() {
                if compare(&options[i], &options[j]) == Ordering::Greater {
                    return Err(unsupported(
                        "zend_sort order for non-transitive PHP comparisons",
                    ));
                }
            }
        }
    } else if desc {
        options.reverse();
    }
    let unserialize = matches!(assoc.get("unserialize"), Some(Arg::Bool(true)));
    let mut items = Vec::new();
    for option in options {
        let size = option.value.len().to_string();
        let empty = option.value.is_empty() || option.value == b"0";
        let value = match option.decoded {
            // maybe_unserialize( maybe_serialize( $value ) ) is the value.
            decoded if unserialize && !empty => decoded,
            _ => Value::String(option.value),
        };
        let mut item = PhpArray::new();
        item.insert(
            Key::from_bytes(b"option_name".to_vec()),
            Value::String(option.name),
        );
        item.insert(Key::from_bytes(b"option_value".to_vec()), value);
        item.insert(
            Key::from_bytes(b"autoload".to_vec()),
            Value::String(option.autoload),
        );
        item.insert(
            Key::from_bytes(b"size_bytes".to_vec()),
            Value::String(size.into_bytes()),
        );
        items.push(item);
    }
    Formatter::new(assoc, &["option_name", "option_value"]).display_items(cli, items)
}

/// RecursiveDataStructureTraverser::traverse_to.
pub(super) fn traverse<'a>(value: &'a Value, path: &[Key]) -> Option<&'a Value> {
    let Some((current, rest)) = path.split_first() else {
        return Some(value);
    };
    let child = match value {
        Value::Array(array) => array.get(current)?,
        Value::Object { properties, .. } => properties.get(current)?,
        _ => return None,
    };
    traverse(child, rest)
}

fn pluck(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let value = wprs_options::get(&mut cli.ctx, &args[0], None).map_err(option_error)?;
    if value == Value::Bool(false) {
        return Err(Halt(1));
    }
    let path: Vec<Key> = args[1..]
        .iter()
        .map(|k| Key::from_bytes(k.clone().into_bytes()))
        .collect();
    match traverse(&value, &path) {
        Some(found) => super::print_value(found, assoc),
        None => Err(Halt(1)),
    }
}

/// PHP's gettype().
fn gettype(value: &Value) -> &'static str {
    match value {
        Value::Null => "NULL",
        Value::Bool(_) => "boolean",
        Value::Int(_) => "integer",
        Value::Float(_) => "double",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object { .. } => "object",
    }
}

fn key_text(key: &Key) -> String {
    match key {
        Key::Int(n) => n.to_string(),
        Key::String(bytes) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum PatchAction {
    Insert,
    Update,
    Delete,
}

/// A traverser exception (its message) or a refusal already printed.
pub(super) enum PatchError {
    Message(String),
    Halt(Halt),
}

/// RecursiveDataStructureTraverser insert/update/delete on `data`.
pub(super) fn patch_value(
    data: &mut Value,
    path: &[Key],
    action: PatchAction,
    value: &Value,
) -> Result<(), PatchError> {
    let Some((current, rest)) = path.split_first() else {
        *data = value.clone();
        return Ok(());
    };
    let array = match data {
        Value::Array(array) => array,
        // property_exists() and foreach on an object compare keys
        // differently from arrays (an int key never matches strictly).
        Value::Object { .. } => {
            return Err(PatchError::Halt(unsupported(
                "wp option patch on an object value",
            )));
        }
        other => {
            return Err(PatchError::Message(if action == PatchAction::Insert {
                format!(
                    "Cannot create key \"{}\" on data type {}",
                    key_text(current),
                    gettype(other)
                )
            } else {
                format!("No data exists for key \"{}\"", key_text(current))
            }));
        }
    };
    if rest.is_empty() && action == PatchAction::Delete {
        return match array.remove(current) {
            Some(_) => Ok(()),
            None => Err(PatchError::Message(format!(
                "No data exists for key \"{}\"",
                key_text(current)
            ))),
        };
    }
    if array.get(current).is_none() {
        if action != PatchAction::Insert {
            return Err(PatchError::Message(format!(
                "No data exists for key \"{}\"",
                key_text(current)
            )));
        }
        // create_key() sets null, then insert() retries from the top.
        array.insert(current.clone(), Value::Null);
    }
    let child = array.get_mut(current).expect("key exists");
    patch_value(child, rest, action, value)
}

/// `wp option patch`.
fn patch(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let (action, key) = (args[0].as_str(), args[1].as_str());
    let mut path: Vec<Key> = args[2..]
        .iter()
        .map(|k| Key::from_bytes(k.clone().into_bytes()))
        .collect();
    let action = match action {
        "insert" => PatchAction::Insert,
        "update" => PatchAction::Update,
        _ => PatchAction::Delete,
    };
    let value = if action == PatchAction::Delete {
        Value::Null
    } else {
        let stdin = if super::has_stdin() {
            let raw = super::arg_or_stdin(&[], 0);
            Some(wprs_php::functions::trim_default(&raw).to_vec())
        } else {
            None
        };
        match stdin {
            // PHP's empty(): "" and "0" are empty.
            Some(raw) if !raw.is_empty() && raw != b"0" => super::read_value(cli, raw, assoc)?,
            _ if path.len() > 1 => {
                path.pop();
                let last = args.last().expect("key path").clone().into_bytes();
                super::read_value(cli, last, assoc)?
            }
            _ => return Err(cli.error("Please provide value to update.")),
        }
    };
    let current = wprs_options::get(&mut cli.ctx, key, None).map_err(option_error)?;
    let old = sanitize(cli, key, current)?;
    let mut patched = old.clone();
    if let Err(halt) = patch_value(&mut patched, &path, action, &value) {
        return Err(match halt {
            PatchError::Message(message) => cli.error(&message),
            PatchError::Halt(halt) => halt,
        });
    }
    let patched = sanitize(cli, key, patched)?;
    if patched == old {
        cli.success(&format!("Value passed for '{key}' option is unchanged."));
        return Ok(());
    }
    if wprs_options::update(&mut cli.ctx, key, patched, &Value::Null).map_err(option_error)? {
        cli.success(&format!("Updated '{key}' option."));
        Ok(())
    } else {
        Err(cli.error(&format!("Could not update option '{key}'.")))
    }
}
