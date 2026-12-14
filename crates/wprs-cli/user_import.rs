//! `wp user import-csv` (wp-cli/entity-command User_Command::import_csv,
//! WP-CLI 2.11.0), single site, over WP_CLI\Iterators\CSV, wp_insert_user()
//! and wp_update_user(). Remote files fail explicitly (no outbound HTTP).

use super::post::row_text;
use super::user::user_row;
use super::user_write::{UNPORTED_UPDATE_KEYS, default_role, flag_set, model_error, role_exists};
use super::{Assoc, Cli, Halt, unsupported};
use wprs_model::ModelError;
use wprs_model::user::{NewUser, UserUpdate};
use wprs_php::Value;

/// WP_CLI\Iterators\CSV::ROW_SIZE: fgetcsv() splits longer lines.
const ROW_SIZE: usize = 4096;

/// One CSV record, as `$columns => $row` (later duplicate headers win).
type Record = Vec<(String, String)>;

fn get<'a>(record: &'a Record, key: &str) -> Option<&'a str> {
    record
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// PHP empty() of a string.
fn php_empty(value: &str) -> bool {
    value.is_empty() || value == "0"
}

/// The lines of the file, each with its line ending removed.
fn lines(raw: &[u8]) -> Vec<&[u8]> {
    let raw = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw);
    let mut out: Vec<&[u8]> = raw
        .split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .collect();
    if raw.ends_with(b"\n") {
        out.pop();
    }
    out
}

/// fgetcsv( $fp, 4096, ',' ) of one line without enclosed line breaks; a
/// blank line is `[ null ]`, returned as `None`.
fn fgetcsv(line: &[u8]) -> Result<Option<Vec<String>>, Halt> {
    if line.is_empty() {
        return Ok(None);
    }
    if line.len() >= ROW_SIZE {
        return Err(unsupported("wp user import-csv lines over 4096 bytes"));
    }
    if line.contains(&b'\\') {
        return Err(unsupported("backslashes in wp user import-csv files"));
    }
    let mut fields = Vec::new();
    let mut field = Vec::new();
    let mut quoted = false;
    let mut at_start = true;
    let mut index = 0;
    while index < line.len() {
        let byte = line[index];
        if quoted {
            if byte == b'"' {
                if line.get(index + 1) == Some(&b'"') {
                    field.push(b'"');
                    index += 1;
                } else {
                    quoted = false;
                }
            } else {
                field.push(byte);
            }
        } else if byte == b',' {
            fields.push(std::mem::take(&mut field));
            at_start = true;
            index += 1;
            continue;
        } else if byte == b'"' && at_start {
            quoted = true;
        } else if byte == b'"' {
            return Err(unsupported("stray quotes in wp user import-csv files"));
        } else {
            field.push(byte);
        }
        at_start = false;
        index += 1;
    }
    if quoted {
        return Err(unsupported(
            "line breaks inside quoted wp user import-csv fields",
        ));
    }
    fields.push(field);
    fields
        .into_iter()
        .map(|f| {
            String::from_utf8(f).map_err(|_| unsupported("non-UTF-8 wp user import-csv files"))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// WP_CLI\Iterators\CSV over a file: the first line names the columns, and
/// rows that set no column are skipped.
fn csv_records(raw: &[u8]) -> Result<Vec<Record>, Halt> {
    let mut lines = lines(raw).into_iter();
    let Some(header) = lines.next().map(fgetcsv).transpose()? else {
        return Err(unsupported("an empty wp user import-csv file"));
    };
    let Some(columns) = header else {
        return Err(unsupported("a blank wp user import-csv header line"));
    };
    let mut records = Vec::new();
    for line in lines {
        let Some(row) = fgetcsv(line)? else { continue };
        let record: Record = columns
            .iter()
            .zip(row)
            .map(|(k, v)| (k.clone(), v))
            .collect();
        if !record.is_empty() {
            records.push(record);
        }
    }
    Ok(records)
}

/// The STDIN reader: a NoRewindIterator over SplFileObject( 'php://stdin' )
/// with READ_CSV; lines whose first field is empty() are skipped.
fn stdin_records(raw: &[u8]) -> Result<Vec<Record>, Halt> {
    let mut columns: Option<Vec<String>> = None;
    let mut data: Record = Vec::new();
    let mut records = Vec::new();
    for line in lines(raw) {
        let Some(row) = fgetcsv(line)? else { continue };
        if php_empty(&row[0]) {
            continue;
        }
        let Some(keys) = &columns else {
            columns = Some(row);
            continue;
        };
        if keys.len() > row.len() {
            return Err(unsupported("short rows in wp user import-csv on STDIN"));
        }
        // $data is not reset between rows: each key is overwritten.
        for (key, value) in keys.iter().zip(row) {
            match data.iter_mut().find(|(k, _)| k == key) {
                Some(slot) => slot.1 = value,
                None => data.push((key.clone(), value)),
            }
        }
        records.push(data.clone());
    }
    Ok(records)
}

/// Keys wp_insert_user() reads that the new-user path does not port yet.
const UNPORTED_INSERT_KEYS: &[&str] = &["rich_editing", "meta_input"];

/// User_Command::import_csv, single site.
pub(super) fn import_csv(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let filename = &args[0];
    let lower = filename.to_ascii_lowercase();
    let raw = if lower.starts_with("http://") || lower.starts_with("https://") {
        return Err(unsupported("wp user import-csv from a remote file"));
    } else if filename == "-" {
        if !super::has_stdin() {
            return Err(cli.error("Unable to read content from STDIN."));
        }
        let mut raw = Vec::new();
        let _ = std::io::Read::read_to_end(&mut std::io::stdin().lock(), &mut raw);
        raw
    } else {
        match std::fs::read(filename) {
            Ok(raw) => raw,
            Err(_) if !std::path::Path::new(filename).exists() => {
                return Err(cli.error(&format!("Missing file: {filename}")));
            }
            Err(_) => return Err(cli.error(&format!("Could not open file: {filename}"))),
        }
    };
    let records = if filename == "-" {
        stdin_records(&raw)?
    } else {
        csv_records(&raw)?
    };
    // send_password_change_email and send_email_change_email return false:
    // no notices are sent below.
    let skip_update = flag_set(assoc, "skip-update");
    let send_email = flag_set(assoc, "send-email");
    for record in records {
        import_one(cli, &record, skip_update, send_email)?;
    }
    Ok(())
}

fn import_one(
    cli: &mut Cli,
    record: &Record,
    skip_update: bool,
    send_email: bool,
) -> Result<(), Halt> {
    let (Some(login), Some(email)) = (get(record, "user_login"), get(record, "user_email")) else {
        return Err(unsupported(
            "wp user import-csv rows without user_login or user_email",
        ));
    };
    for (key, value) in record {
        if UNPORTED_UPDATE_KEYS.contains(&key.as_str()) {
            return Err(unsupported(format!("the wp user import-csv column {key}")));
        }
        // wp_insert_user() wp_unslash()es the unslashed CSV values.
        if value.bytes().any(|b| matches!(b, b'\\' | 0)) {
            return Err(unsupported("backslashes in wp user import-csv values"));
        }
    }
    let mut role = match get(record, "role") {
        Some(role) => role.to_owned(),
        None => default_role(cli)?,
    };
    let mut secondary = Vec::new();
    if let Some(roles) = get(record, "roles").filter(|r| !php_empty(r)) {
        let roles: Vec<String> = roles.split(',').map(|r| php_trim(r).to_owned()).collect();
        for candidate in &roles {
            if !role_exists(candidate, cli)? {
                cli.warning(&format!("{login} has an invalid role."));
                return Ok(());
            }
        }
        role = roles[0].clone();
        secondary = roles[1..].to_vec();
    } else if role == "none" {
        return Err(unsupported("wp user import-csv with role none"));
    } else if !role_exists(&role, cli)? {
        cli.warning(&format!("{login} has an invalid role."));
        return Ok(());
    }

    let mut existing = wprs_model::user::email_exists(&mut cli.ctx, email.as_bytes())
        .map_err(|e| model_error(cli, e))?;
    if existing.is_none() {
        existing = wprs_model::user::username_exists(&mut cli.ctx, login.as_bytes())
            .map_err(|e| model_error(cli, e))?;
    }
    if let Some(id) = existing
        && skip_update
    {
        let row = user_row(cli, id as i64)?;
        let existing_login = String::from_utf8_lossy(row_text(&row, "user_login")).into_owned();
        cli.log(format!("{existing_login} exists and has been skipped.").as_bytes());
        return Ok(());
    }

    let password = match get(record, "user_pass") {
        Some(pass) => pass.to_owned(),
        None => wprs_auth::pluggable::generate_password_special(24)
            .map_err(|_| super::error("wprs: could not generate a password."))?,
    };
    let field = |key: &str| get(record, key).map(str::as_bytes);
    let registered = field("user_registered").unwrap_or_default();
    let result = match existing {
        Some(id) => {
            // $defaults['display_name'] = false: an update without the
            // column resets the display name to the row's (sanitized) login,
            // which wp_insert_user() reads but does not store on update.
            let display_name = match field("display_name") {
                Some(name) if !php_empty(&String::from_utf8_lossy(name)) => name.to_vec(),
                _ => {
                    wprs_runtime::admin::require_unhooked(&mut cli.ctx, "pre_user_login")
                        .map_err(unsupported)?;
                    let sanitized = wprs_formatting::slug::sanitize_user::<
                        _,
                        std::convert::Infallible,
                    >(&mut cli.ctx, login.as_bytes(), true)
                    .map_err(|_| super::error("wprs: could not sanitize the login."))?;
                    php_trim(&String::from_utf8_lossy(&sanitized))
                        .as_bytes()
                        .to_vec()
                }
            };
            let update = UserUpdate {
                password: Some(password.as_bytes()),
                nicename: field("user_nicename"),
                email: Some(email.as_bytes()),
                display_name: Some(&display_name),
                first_name: field("first_name"),
                last_name: field("last_name"),
                nickname: field("nickname"),
                description: field("description"),
                url: field("user_url"),
                locale: field("locale"),
                role: Some(role.as_bytes()),
                user_registered: Some(registered),
                rich_editing: field("rich_editing"),
                ..UserUpdate::default()
            };
            wprs_model::user::update_user(&mut cli.ctx, id, &update).map(|()| id)
        }
        None => {
            for key in UNPORTED_INSERT_KEYS {
                if get(record, key).is_some() {
                    return Err(unsupported(format!("the wp user import-csv column {key}")));
                }
            }
            let inserted = wprs_model::user::insert_new_user(
                &mut cli.ctx,
                &NewUser {
                    login: login.as_bytes(),
                    password: password.as_bytes(),
                    email: email.as_bytes(),
                    nicename: field("user_nicename"),
                    url: field("user_url"),
                    nickname: field("nickname"),
                    first_name: field("first_name"),
                    last_name: field("last_name"),
                    display_name: field("display_name"),
                    description: field("description"),
                    locale: field("locale"),
                    role: Some(role.as_bytes()),
                    user_registered: Some(registered),
                    ..NewUser::default()
                },
            );
            if let Ok(id) = inserted {
                // user_register: WP_Internal_Pointers::dismiss_pointers_for_new_users.
                wprs_model::meta::add(
                    &mut cli.ctx,
                    wprs_model::meta::MetaType::User,
                    id,
                    b"dismissed_wp_pointers",
                    Value::String(Vec::new()),
                    false,
                )
                .map_err(|e| model_error(cli, e))?;
                if send_email {
                    wprs_runtime::login::register::wp_new_user_notification(&mut cli.ctx, id, true)
                        .map_err(|e| super::error(&format!("wprs: {e}")))?;
                }
            } else if send_email {
                return Err(unsupported(
                    "wp user import-csv --send-email after a failed insert",
                ));
            }
            inserted
        }
    };
    let id = match result {
        Ok(id) => id,
        Err(ModelError::Invalid(_, message)) => {
            cli.warning(message);
            return Ok(());
        }
        Err(e) => return Err(model_error(cli, e)),
    };
    for role in &secondary {
        wprs_model::user::add_role(&mut cli.ctx, id, role.as_bytes())
            .map_err(|e| model_error(cli, e))?;
    }
    let verb = if existing.is_some() {
        "updated"
    } else {
        "created"
    };
    cli.success(&format!("{login} {verb}."));
    Ok(())
}

/// PHP trim()'s default characters.
fn php_trim(value: &str) -> &str {
    value.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0B'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_readers_strip_only_the_initial_utf8_bom() {
        for header in ["user_login", "\"user_login\""] {
            let csv = format!(
                "\u{feff}{header},user_email,display_name\r\nalice,alice@example.test,\u{feff}Alice\r\n"
            );
            for read in [csv_records, stdin_records] {
                let records = read(csv.as_bytes()).unwrap();
                assert_eq!(records.len(), 1);
                assert_eq!(get(&records[0], "user_login"), Some("alice"));
                assert_eq!(get(&records[0], "display_name"), Some("\u{feff}Alice"));
            }
        }
    }
}
