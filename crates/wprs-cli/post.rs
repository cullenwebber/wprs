//! `wp post` (wp-cli/entity-command Post_Command, WP-CLI 2.11.0).

use super::Arg;
use super::format::{Formatter, arg_string, out, truthy};
use super::{Assoc, Cli, Command, Halt, Param, unsupported};
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;

pub(super) static COMMANDS: &[Command] = &[
    Command {
        path: "post create",
        alias: None,
        synopsis: "[--post_author=<post_author>] [--post_date=<post_date>] [--post_date_gmt=<post_date_gmt>] [--post_content=<post_content>] [--post_content_filtered=<post_content_filtered>] [--post_title=<post_title>] [--post_excerpt=<post_excerpt>] [--post_status=<post_status>] [--post_type=<post_type>] [--comment_status=<comment_status>] [--ping_status=<ping_status>] [--post_password=<post_password>] [--post_name=<post_name>] [--from-post=<post_id>] [--to_ping=<to_ping>] [--pinged=<pinged>] [--post_modified=<post_modified>] [--post_modified_gmt=<post_modified_gmt>] [--post_parent=<post_parent>] [--menu_order=<menu_order>] [--post_mime_type=<post_mime_type>] [--guid=<guid>] [--post_category=<post_category>] [--tags_input=<tags_input>] [--tax_input=<tax_input>] [--meta_input=<meta_input>] [<file>] [--<field>=<value>] [--edit] [--porcelain]",
        params: &[],
        run: Some(create),
    },
    Command {
        path: "post delete",
        alias: None,
        synopsis: "<id>... [--force] [--defer-term-counting]",
        params: &[],
        run: Some(delete),
    },
    Command {
        path: "post edit",
        alias: None,
        synopsis: "<id>",
        params: &[],
        run: Some(edit),
    },
    Command {
        path: "post exists",
        alias: None,
        synopsis: "<id>",
        params: &[],
        run: Some(exists),
    },
    Command {
        path: "post generate",
        alias: None,
        synopsis: "[--count=<number>] [--post_type=<type>] [--post_status=<status>] [--post_title=<post_title>] [--post_author=<login>] [--post_date=<yyyy-mm-dd-hh-ii-ss>] [--post_date_gmt=<yyyy-mm-dd-hh-ii-ss>] [--post_content] [--max_depth=<number>] [--format=<format>]",
        params: &[],
        run: Some(generate),
    },
    Command {
        path: "post get",
        alias: None,
        synopsis: "<id> [--field=<field>] [--fields=<fields>] [--format=<format>]",
        params: &[Param {
            name: "format",
            desc: "Render output in a particular format.",
            options: &["table", "csv", "json", "yaml"],
            default: Some("table"),
        }],
        run: Some(get),
    },
    Command {
        path: "post list",
        alias: None,
        synopsis: "[--<field>=<value>] [--field=<field>] [--fields=<fields>] [--format=<format>]",
        params: &[Param {
            name: "format",
            desc: "Render output in a particular format.",
            options: &["table", "csv", "ids", "json", "count", "yaml"],
            default: Some("table"),
        }],
        run: Some(list),
    },
    Command {
        path: "post meta",
        alias: None,
        synopsis: "<command>",
        params: &[],
        run: None,
    },
    Command {
        path: "post term",
        alias: None,
        synopsis: "<command>",
        params: &[],
        run: None,
    },
    Command {
        path: "post update",
        alias: None,
        synopsis: UPDATE_SYNOPSIS,
        params: &[],
        run: Some(update),
    },
    Command {
        path: "post url-to-id",
        alias: None,
        synopsis: "<url>",
        params: &[],
        run: Some(url_to_id),
    },
];

const UPDATE_SYNOPSIS: &str = "<id>... [--post_author=<post_author>] [--post_date=<post_date>] [--post_date_gmt=<post_date_gmt>] [--post_content=<post_content>] [--post_content_filtered=<post_content_filtered>] [--post_title=<post_title>] [--post_excerpt=<post_excerpt>] [--post_status=<post_status>] [--post_type=<post_type>] [--comment_status=<comment_status>] [--ping_status=<ping_status>] [--post_password=<post_password>] [--post_name=<post_name>] [--to_ping=<to_ping>] [--pinged=<pinged>] [--post_modified=<post_modified>] [--post_modified_gmt=<post_modified_gmt>] [--post_parent=<post_parent>] [--menu_order=<menu_order>] [--post_mime_type=<post_mime_type>] [--guid=<guid>] [--post_category=<post_category>] [--tags_input=<tags_input>] [--tax_input=<tax_input>] [--meta_input=<meta_input>] [<file>] --<field>=<value> [--defer-term-counting]";

/// WP_CLI\Fetchers\Post::get: get_post( $arg ), which takes only an
/// is_numeric() string, as `WP_Post::get_instance( (int) $arg )`.
pub(super) fn fetch(cli: &mut Cli, arg: &str) -> Result<Option<Row>, Halt> {
    let arg = Value::String(arg.as_bytes().to_vec());
    if arg.numeric_value().is_none() {
        return Ok(None);
    }
    wprs_query::cache::get_post(&mut cli.ctx, arg.to_int())
        .map_err(|e| super::error(&format!("wprs: could not read the post: {e:?}")))
}

/// Fetchers\Base::get_check: `sprintf( $msg, $arg )` with `%d`.
pub(super) fn fetch_check(cli: &mut Cli, arg: &str) -> Result<Row, Halt> {
    match fetch(cli, arg)? {
        Some(row) => Ok(row),
        None => {
            let id = Value::String(arg.as_bytes().to_vec()).to_int();
            Err(cli.error(&format!("Could not find the post with ID {id}.")))
        }
    }
}

fn exists(cli: &mut Cli, args: &[String], _: &Assoc) -> Result<(), Halt> {
    if fetch(cli, &args[0])?.is_some() {
        cli.success(&format!("Post with ID {} exists.", args[0]));
        Ok(())
    } else {
        Err(Halt(1))
    }
}

/// Post_Command::edit: launches `$EDITOR` on a temp file holding `post_content`.
fn edit(cli: &mut Cli, args: &[String], _: &Assoc) -> Result<(), Halt> {
    let row = fetch_check(cli, &args[0])?;
    let id = row_int(&row, "ID");
    let original = row_text(&row, "post_content").to_vec();
    let edited = launch_editor_for_input(&original, &format!("WP-CLI post {id}"), "tmp")?;
    match edited {
        None => {
            cli.warning("No change made to post content.");
            Ok(())
        }
        Some(new_content) => {
            let mut upd = Assoc::default();
            upd.set(
                "post_content",
                Arg::Str(String::from_utf8_lossy(&new_content).into_owned()),
            );
            update(cli, args, &upd)
        }
    }
}

/// `WP_CLI\Utils\launch_editor_for_input`.
fn launch_editor_for_input(input: &[u8], title: &str, ext: &str) -> Result<Option<Vec<u8>>, Halt> {
    let base = title.rsplit('/').next().unwrap_or(title);
    let stem = match base.rfind('.') {
        Some(pos) => &base[..pos],
        None => base,
    };
    let editor = std::env::var("EDITOR")
        .ok()
        .filter(|e| !e.trim().is_empty())
        .unwrap_or_else(|| "vi".to_string());
    let Some((prog, editor_args)) = super::config::split_editor_command(&editor) else {
        return Err(super::error("Invalid EDITOR command."));
    };
    let tmpfile = super::config::create_private_temp_file(stem, ext, input)
        .map_err(|_| super::error("Error creating temporary file."))?;
    let status = std::process::Command::new(&prog)
        .args(&editor_args)
        .arg(&tmpfile)
        .status()
        .map_err(|_| {
            let _ = std::fs::remove_file(&tmpfile);
            super::error("Error launching editor.")
        })?;
    if !status.success() {
        let _ = std::fs::remove_file(&tmpfile);
        return Err(Halt(status.code().unwrap_or(1)));
    }
    let output = std::fs::read(&tmpfile).unwrap_or_default();
    let _ = std::fs::remove_file(&tmpfile);
    if output == input {
        Ok(None)
    } else {
        Ok(Some(output))
    }
}

/// A post row's field as text.
pub(super) fn row_text<'a>(row: &'a Row, name: &str) -> &'a [u8] {
    row.iter()
        .find(|(n, _)| n == name)
        .and_then(|(_, v)| v.as_deref())
        .unwrap_or_default()
}

/// A post row's field as `(int)`.
pub(super) fn row_int(row: &Row, name: &str) -> i64 {
    Value::String(row_text(row, name).to_vec()).to_int()
}

/// get_object_vars( WP_Post ) without `filter`: sanitize_post( 'raw' )
/// casts ID, post_parent and menu_order to int.
fn post_vars(row: &Row) -> PhpArray {
    let mut vars = PhpArray::new();
    for (name, value) in row {
        let bytes = value.clone().unwrap_or_default();
        let value = if matches!(name.as_str(), "ID" | "post_parent" | "menu_order") {
            Value::Int(Value::String(bytes).to_int())
        } else {
            Value::String(bytes)
        };
        vars.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
    }
    vars
}

fn get(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let row = fetch_check(cli, &args[0])?;
    let mut item = post_vars(&row);
    let url = wprs_feeds::permalinks::get_permalink(&mut cli.ctx, &row)
        .map_err(|e| unsupported(format_args!("get_permalink here ({e})")))?;
    item.insert(Key::from_bytes(b"url".to_vec()), Value::String(url));
    let mut assoc = assoc.clone();
    // `empty( $assoc_args['fields'] )`: every key of the post, in order.
    if assoc
        .get("fields")
        .is_some_and(|fields| !truthy(&arg_string(fields)))
    {
        assoc.remove("fields");
    }
    let keys: Vec<String> = item
        .iter()
        .map(|(key, _)| match key {
            Key::Int(n) => n.to_string(),
            Key::String(s) => String::from_utf8_lossy(s).into_owned(),
        })
        .collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    Formatter::new(&assoc, &keys)
        .prefix("post")
        .display_item(cli, item)
}

/// Post_Command::$obj_fields.
const OBJ_FIELDS: &[&str] = &["ID", "post_title", "post_name", "post_date", "post_status"];

fn query_error(e: wprs_query::QueryError) -> Halt {
    match e {
        wprs_query::QueryError::Unsupported(what) => unsupported(format_args!("{what}")),
        e => super::error(&format!("wprs: the post query failed: {e}")),
    }
}

/// Post_Command::list_: every assoc arg is a WP_Query argument.
fn list(cli: &mut Cli, _: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let mut formatter = Formatter::new(assoc, OBJ_FIELDS).prefix("post");
    // array_merge( [ 'posts_per_page' => -1, 'post_status' => 'any' ], $assoc_args ).
    let mut vars = PhpArray::new();
    vars.insert(Key::from_bytes(b"posts_per_page".to_vec()), Value::Int(-1));
    vars.insert(
        Key::from_bytes(b"post_status".to_vec()),
        Value::String(b"any".to_vec()),
    );
    for (name, arg) in assoc.iter() {
        let value = match arg {
            Arg::Str(s) => Value::String(s.as_bytes().to_vec()),
            Arg::Bool(b) => Value::Bool(*b),
        };
        // process_csv_arguments_to_arrays: keys holding "__" are exploded;
        // post_type is exploded unless it is 'any'.
        let explode = name.contains("__")
            || (name == "post_type" && !matches!(arg, Arg::Str(s) if s == "any"));
        let value = if explode {
            // explode() takes the (string) of a flag: "1" or "".
            let text: &[u8] = match arg {
                Arg::Str(s) => s.as_bytes(),
                Arg::Bool(true) => b"1",
                Arg::Bool(false) => b"",
            };
            let mut list = PhpArray::new();
            for (i, part) in text.split(|b| *b == b',').enumerate() {
                list.insert(Key::Int(i as i64), Value::String(part.to_vec()));
            }
            Value::Array(list)
        } else {
            value
        };
        vars.insert(Key::from_bytes(name.as_bytes().to_vec()), value);
    }
    let format = formatter.format().to_string();
    if matches!(format.as_str(), "ids" | "count") {
        vars.insert(
            Key::from_bytes(b"fields".to_vec()),
            Value::String(b"ids".to_vec()),
        );
    }
    let mut query = wprs_query::wp_query::WpQuery::default();
    query.query(&mut cli.ctx, vars).map_err(query_error)?;
    match format.as_str() {
        "ids" => {
            // echo implode( ' ', $query->posts ).
            let ids: Vec<String> = query
                .posts
                .iter()
                .map(|post| wprs_query::wp_query::post_id(post).to_string())
                .collect();
            out(ids.join(" ").as_bytes());
            Ok(())
        }
        "count" => {
            if formatter.has_field() {
                return Err(unsupported("--field with --format=count"));
            }
            let items = vec![PhpArray::new(); query.posts.len()];
            formatter.display_items(cli, items)
        }
        _ => {
            let mut items = Vec::with_capacity(query.posts.len());
            for row in &query.posts {
                let mut item = post_vars(row);
                // sanitize_post( $post, 'raw' ) in get_post().
                item.insert(
                    Key::from_bytes(b"filter".to_vec()),
                    Value::String(b"raw".to_vec()),
                );
                let url = wprs_feeds::permalinks::get_permalink(&mut cli.ctx, row)
                    .map_err(|e| unsupported(format_args!("get_permalink here ({e})")))?;
                item.insert(Key::from_bytes(b"url".to_vec()), Value::String(url));
                items.push(item);
            }
            formatter.display_items(cli, items)
        }
    }
}

/// The wp_insert_post() fields `wp post create`/`update` pass through.
const WRITE_FIELDS: &[&str] = &[
    "post_author",
    "post_date",
    "post_date_gmt",
    "post_content",
    "post_content_filtered",
    "post_title",
    "post_excerpt",
    "post_status",
    "comment_status",
    "ping_status",
    "post_password",
    "post_name",
    "post_parent",
    "menu_order",
];

/// wp_insert_post() fields (and Post_Command options) wprs does not write
/// from the command line yet.
const UNPORTED_FIELDS: &[&str] = &[
    "edit",
    "from-post",
    "to_ping",
    "pinged",
    "post_modified",
    "post_modified_gmt",
    "post_mime_type",
    "guid",
    "post_category",
    "tags_input",
    "tax_input",
    "meta_input",
    "page_template",
    "import_id",
    "context",
    "edit_date",
    "file",
];

/// The $postarr fields of the assoc args; unknown keys are ignored, as
/// wp_insert_post() ignores them.
fn write_fields(assoc: &Assoc) -> Result<Vec<(&'static str, Vec<u8>)>, Halt> {
    let mut fields = Vec::new();
    for (key, value) in assoc.iter() {
        if UNPORTED_FIELDS.contains(&key.as_str()) {
            return Err(unsupported(format!("wp post --{key}")));
        }
        let Some(name) = WRITE_FIELDS.iter().find(|name| **name == key.as_str()) else {
            continue;
        };
        let value = arg_string(value);
        if *name == "post_status"
            && !matches!(
                value.as_str(),
                "draft" | "pending" | "publish" | "private" | "future"
            )
        {
            return Err(unsupported(format!(
                "wp post writes with post_status {value}"
            )));
        }
        fields.push((*name, value.into_bytes()));
    }
    Ok(fields)
}

/// Post_Command::url_to_id: url_to_postid(), then get_post() (null for 0:
/// WP-CLI sets no global post).
fn url_to_id(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let id =
        wprs_rest::oembed::url_to_postid(&mut cli.ctx, args[0].as_bytes()).map_err(rest_error)?;
    let found = id != 0
        && wprs_query::cache::get_post(&mut cli.ctx, id)
            .map_err(query_error)?
            .is_some();
    if !found {
        return Err(cli.error(&format!("Could not get post with url {}.", args[0])));
    }
    super::print_value(&Value::Int(id), assoc)
}

fn rest_error(e: wprs_rest::RestError) -> Halt {
    match e {
        wprs_rest::RestError::Unsupported(part) => unsupported(part),
        wprs_rest::RestError::Database => super::error("wprs: the post write failed."),
    }
}

/// `Post_Command::read_from_file_or_stdin( $arg )`.
fn read_from_file_or_stdin(cli: &mut Cli, arg: &str) -> Result<String, Halt> {
    if arg == "-" {
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut std::io::stdin(), &mut buf)
            .map_err(|_| cli.error("Unable to read content from 'php://stdin'."))?;
        return Ok(String::from_utf8_lossy(&buf).into_owned());
    }
    let path = std::path::Path::new(arg);
    if !path.is_file() {
        return Err(cli.error(&format!("Unable to read content from '{arg}'.")));
    }
    let bytes = std::fs::read(path)
        .map_err(|_| cli.error(&format!("Unable to read content from '{arg}'.")))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Post_Command::create: CommandWithDBObject::_create over
/// wp_insert_post( $assoc_args, true ).
fn create(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let mut assoc_owned = assoc.clone();
    if let Some(file) = args
        .first()
        .filter(|file| !file.is_empty() && file.as_str() != "0")
    {
        let content = read_from_file_or_stdin(cli, file)?;
        assoc_owned.set("post_content", Arg::Str(content));
    }
    let fields = write_fields(&assoc_owned)?;
    let post_type = match assoc_owned.get("post_type") {
        Some(value) => arg_string(value),
        None => "post".into(),
    };
    let id = wprs_rest::wp_save_post_fields(&mut cli.ctx, post_type.as_bytes(), None, fields)
        .map_err(rest_error)?;
    let id = match id {
        Ok(id) => id,
        Err(message) => return Err(cli.error(message)),
    };
    if assoc_owned
        .get("porcelain")
        .is_some_and(|v| truthy(&arg_string(v)))
    {
        cli.line(id.to_string().as_bytes());
    } else {
        cli.success(&format!("Created post {id}."));
    }
    Ok(())
}

/// Post_Command::update: CommandWithDBObject::_update over
/// wp_update_post( $params, true ); the exit status is the last post's.
fn update(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let mut assoc_owned = assoc.clone();
    let mut ids = Vec::new();
    let mut read_file = false;
    for arg in args {
        if !read_file
            && Value::String(arg.as_bytes().to_vec())
                .numeric_value()
                .is_none()
        {
            let content = read_from_file_or_stdin(cli, arg)?;
            assoc_owned.set("post_content", Arg::Str(content));
            read_file = true;
            continue;
        }
        ids.push(arg);
    }
    if assoc_owned.iter().next().is_none() {
        return Err(cli.error("Need some fields to update."));
    }
    let post_type = assoc_owned
        .get("post_type")
        .map(arg_string)
        .unwrap_or_default();
    let fields = write_fields(&assoc_owned)?;
    let mut status = 0;
    for arg in ids {
        let id = Value::String(arg.as_bytes().to_vec()).to_int();
        let saved = wprs_rest::wp_save_post_fields(
            &mut cli.ctx,
            post_type.as_bytes(),
            Some(id),
            fields.clone(),
        )
        .map_err(rest_error)?;
        status = match saved {
            Ok(_) => {
                cli.success(&format!("Updated post {arg}."));
                0
            }
            Err(message) => {
                cli.warning(message);
                1
            }
        };
    }
    if status == 0 {
        Ok(())
    } else {
        Err(Halt(status))
    }
}

/// Post_Command::delete: delete_callback over wp_delete_post( $id, $force )
/// for each ID; the exit status is the last post's.
fn delete(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let force = assoc.get("force").is_some_and(|v| truthy(&arg_string(v)));
    let mut status = 0;
    for arg in args {
        let id = Value::String(arg.as_bytes().to_vec()).to_int();
        // get_post_status()/get_post_type() read the post before the delete.
        let post = wprs_query::cache::get_post(&mut cli.ctx, id)
            .map_err(|e| super::error(&format!("wprs: could not read the post: {e:?}")))?;
        let (post_status, post_type) = match &post {
            Some(row) => (
                row_text(row, "post_status").to_vec(),
                row_text(row, "post_type").to_vec(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        let post_type = String::from_utf8_lossy(&post_type).into_owned();
        let response = if !force && post_type != "post" && post_type != "page" {
            Err(format!(
                "Posts of type '{post_type}' do not support being sent to trash.\nPlease use the --force flag to skip trash and delete them permanently."
            ))
        } else if !wprs_rest::wp_delete_post(&mut cli.ctx, id, force).map_err(rest_error)? {
            Err(format!("Failed deleting post {arg}."))
        } else {
            let action = if force || post_status == b"trash" || post_type == "revision" {
                "Deleted"
            } else {
                "Trashed"
            };
            Ok(format!("{action} post {arg}."))
        };
        status = match response {
            Ok(message) => {
                cli.success(&message);
                0
            }
            Err(message) => {
                cli.warning(&message);
                1
            }
        };
    }
    if status == 0 {
        Ok(())
    } else {
        Err(Halt(status))
    }
}

/// A whole-number argument; anything PHP would juggle otherwise stays
/// unported.
fn whole_number(assoc: &Assoc, name: &str, default: i64) -> Result<i64, Halt> {
    match assoc.get(name) {
        None => Ok(default),
        Some(value) => {
            let text = arg_string(value);
            match text.parse::<i64>() {
                Ok(n) if text.trim() == text => Ok(n),
                _ => Err(unsupported(format!("wp post generate --{name}={text}"))),
            }
        }
    }
}

/// Post_Command::maybe_convert_hyphenated_date_format, then the
/// `DateTime::createFromFormat( 'Y-m-d' )` round trip that adds a time.
fn generate_date(value: String) -> String {
    let b = value.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    let value = if b.len() == 19
        && digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && b[10] == b'-'
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
        && b[16] == b':'
        && digits(17..19)
    {
        format!("{} {}", &value[..10], &value[11..])
    } else {
        value
    };
    match chrono::NaiveDate::parse_from_str(&value, "%Y-%m-%d") {
        Ok(date) if date.format("%Y-%m-%d").to_string() == value => format!("{value} 00:00:00"),
        _ => value,
    }
}

/// Post_Command::generate: `count` posts "{label} {index}" (slug
/// "post-{index}") over wp_insert_post( $args, true ), numbered from the
/// post type's row count. With max_depth 1 the random parent choice never
/// changes the parent, so the run is deterministic; deeper trees are not.
fn generate(cli: &mut Cli, _args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let count = whole_number(assoc, "count", 100)?;
    let max_depth = whole_number(assoc, "max_depth", 1)?;
    let get = |name: &str| assoc.get(name).map(arg_string).unwrap_or_default();
    let post_type = assoc
        .get("post_type")
        .map_or_else(|| "post".to_owned(), arg_string);
    let post_status = assoc
        .get("post_status")
        .map_or_else(|| "publish".to_owned(), arg_string);
    let post_title = get("post_title");
    let post_date = generate_date(get("post_date"));
    let mut post_date_gmt = generate_date(get("post_date_gmt"));
    let php_empty = |s: &str| s.is_empty() || s == "0";
    if !php_empty(&post_date) && php_empty(&post_date_gmt) {
        let gmt =
            wprs_rest::gmt_from_date(&mut cli.ctx, post_date.as_bytes()).map_err(rest_error)?;
        post_date_gmt = String::from_utf8_lossy(&gmt).into_owned();
    }
    if !php_empty(&post_date_gmt) && php_empty(&post_date) {
        return Err(unsupported(
            "wp post generate --post_date_gmt without --post_date",
        ));
    }
    let Some(ty) = wprs_model::registry::post_type(post_type.as_bytes()) else {
        return Err(cli.error(&format!("'{post_type}' is not a registered post type.")));
    };
    // get_post_type_object()->labels->singular_name.
    let singular = match post_type.as_str() {
        "post" => "Post",
        "page" => "Page",
        _ => {
            return Err(unsupported(format!(
                "wp post generate --post_type={post_type}"
            )));
        }
    };
    let author = match assoc.get("post_author").map(arg_string) {
        Some(login) if !php_empty(&login) => super::user::fetch_check(cli, &login)?,
        _ => 0,
    };
    let content = if assoc
        .get("post_content")
        .is_some_and(|v| truthy(&arg_string(v)))
    {
        if !super::has_stdin() {
            return Err(cli.error("The parameter `post_content` reads from STDIN."));
        }
        super::arg_or_stdin(&[], 0)
    } else {
        Vec::new()
    };
    if !matches!(
        post_status.as_str(),
        "draft" | "pending" | "publish" | "private" | "future"
    ) {
        return Err(unsupported(format!(
            "wp post generate --post_status={post_status}"
        )));
    }
    if ty.hierarchical && max_depth > 1 {
        return Err(unsupported(
            "wp post generate --max_depth above 1 (random parents)",
        ));
    }
    let prefix = wprs_query::QueryContext::table_prefix(&cli.ctx);
    let total = wprs_query::QueryContext::query_rows(
        &mut cli.ctx,
        &format!(
            "SELECT COUNT(*) FROM {prefix}posts WHERE post_type = '{}'",
            String::from_utf8_lossy(&wprs_db::esc_sql(post_type.as_bytes()))
        ),
    )
    .map_err(|e| super::error(&format!("wprs: could not count the posts: {e}")))?
    .first()
    .and_then(|row| row.first())
    .and_then(|(_, v)| v.as_ref())
    .and_then(|v| std::str::from_utf8(v).ok()?.parse::<i64>().ok())
    .unwrap_or(0);
    let label = if post_title.is_empty() {
        singular.to_owned()
    } else {
        post_title.clone()
    };
    let format = assoc
        .get("format")
        .map_or_else(|| "progress".to_owned(), arg_string);
    if format == "progress" && std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        return Err(unsupported("wp post generate's progress bar on a terminal"));
    }
    let limit = total + count;
    let mut out = Vec::new();
    for index in total..limit {
        let title = if !post_title.is_empty() && index == total {
            label.clone()
        } else {
            format!("{label} {index}")
        };
        let name = if post_title.is_empty() {
            format!("post-{index}").into_bytes()
        } else {
            let source = if index == total {
                post_title.clone()
            } else {
                format!("{post_title}-{index}")
            };
            wprs_formatting::slug::sanitize_title::<_, ()>(&mut cli.ctx, source.as_bytes(), b"")
                .map_err(|e| unsupported(format!("sanitize_title here ({e:?})")))?
        };
        let mut fields: Vec<(&'static str, Vec<u8>)> = vec![
            ("post_title", title.into_bytes()),
            ("post_status", post_status.clone().into_bytes()),
            ("post_author", author.to_string().into_bytes()),
            ("post_parent", b"0".to_vec()),
            ("post_name", name),
            ("post_content", content.clone()),
        ];
        if !post_date.is_empty() {
            fields.push(("post_date", post_date.clone().into_bytes()));
        }
        if !post_date_gmt.is_empty() {
            fields.push(("post_date_gmt", post_date_gmt.clone().into_bytes()));
        }
        let saved =
            wprs_rest::wp_save_post_fields(&mut cli.ctx, post_type.as_bytes(), None, fields)
                .map_err(rest_error)?;
        match saved {
            Err(message) => cli.warning(message),
            Ok(id) if format == "ids" => {
                out.extend_from_slice(id.to_string().as_bytes());
                if index < limit - 1 {
                    out.push(b' ');
                }
            }
            Ok(_) => {}
        }
    }
    if !out.is_empty() {
        super::format::out(&out);
    }
    Ok(())
}
