//! `wp media import` (wp-cli/media-command Media_Command::import,
//! WP-CLI 2.11.0), single site.

use super::format::{arg_string, truthy};
use super::media_regenerate::{attachment_metadata, flag, meta_values, post_row, query_error};
use super::{Arg, Assoc, Cli, Halt, unsupported};
use std::path::Path;
use std::time::UNIX_EPOCH;
use wprs_php::{Key, Value};

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn opt_str(assoc: &Assoc, name: &str) -> String {
    assoc.get(name).map_or_else(String::new, arg_string)
}

/// WP_CLI\Utils\basename(): splits on `/` and `\`, ignoring trailing slashes.
fn utils_basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return "";
    }
    match trimmed.rfind(['/', '\\']) {
        Some(pos) => &trimmed[pos + 1..],
        None => trimmed,
    }
}

/// Media_Command::get_image_name( $basename, $slug ): `$slug . '.' . pathinfo($basename, PATHINFO_EXTENSION)`.
fn get_image_name(basename: &str, slug: &str) -> String {
    let ext = match basename.rfind('.') {
        Some(dot) => &basename[dot + 1..],
        None => "",
    };
    format!("{slug}.{ext}")
}

/// `preg_replace( '/\.[^.]+$/', '', $name )`.
fn strip_extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) if dot + 1 < name.len() => &name[..dot],
        _ => name,
    }
}

/// wp_parse_url( $file, PHP_URL_HOST ) is non-empty for remote URLs.
fn is_remote_url(file: &str) -> bool {
    // PHP_URL_HOST = 1.
    let host = wprs_formatting::url_parse::wp_parse_url(file.as_bytes(), 1);
    matches!(host, Value::String(ref bytes) if !bytes.is_empty())
}

/// Hooks checked when `--skip-copy` bypasses `handle_upload()`.
const SKIP_COPY_HOOKS: &[&str] = &[
    "upload_mimes",
    "mime_types",
    "wp_check_filetype_and_ext",
    "wp_read_image_metadata",
    "wp_insert_attachment_data",
    "wp_generate_attachment_metadata",
    "wp_update_attachment_metadata",
    "intermediate_image_sizes",
    "intermediate_image_sizes_advanced",
    "big_image_size_threshold",
    "wp_image_editors",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Porcelain {
    None,
    Id,
    Url,
}

/// Media_Command::import().
pub(super) fn import(cli: &mut Cli, args: &[String], assoc: &Assoc) -> Result<(), Halt> {
    let _ = wprs_runtime::login::INSTALL_ROOT.set(cli.root.clone());

    let file_name_opt = opt_str(assoc, "file_name");
    let title_opt = opt_str(assoc, "title");
    let caption_opt = opt_str(assoc, "caption");
    let alt_opt = opt_str(assoc, "alt");
    let desc_opt = opt_str(assoc, "desc");
    let post_name_opt = opt_str(assoc, "post_name");
    let featured_image = flag(assoc, "featured_image");
    let skip_copy = flag(assoc, "skip-copy");
    let preserve_filetime = flag(assoc, "preserve-filetime");

    let noun = if featured_image || truthy(&alt_opt) {
        "image"
    } else {
        "item"
    };

    let gmt_offset = wprs_options::get(&mut cli.ctx, "gmt_offset", None)
        .map_err(|e| unsupported(format_args!("gmt_offset ({e:?})")))?
        .to_float();

    let porcelain = match assoc.get("porcelain") {
        None | Some(Arg::Bool(false)) => Porcelain::None,
        Some(Arg::Bool(true)) => Porcelain::Id,
        Some(Arg::Str(s)) if s == "url" => Porcelain::Url,
        Some(Arg::Str(s)) => {
            return Err(cli.error(&format!(
                "Invalid value for <porcelain>: {s}. Expected flag or 'url'."
            )));
        }
    };

    // Validate --post_id via get_post().
    let mut post_id: Option<(i64, String)> = None;
    if let Some(raw_arg) = assoc.get("post_id") {
        let raw_str = arg_string(raw_arg);
        let parsed = Value::String(raw_str.as_bytes().to_vec()).to_int();
        let exists = if parsed > 0 {
            wprs_query::cache::get_post(&mut cli.ctx, parsed)
                .map_err(query_error)?
                .is_some()
        } else {
            false
        };
        if exists {
            post_id = Some((parsed, raw_str));
        } else {
            cli.warning("Invalid --post_id");
        }
    }

    // Core image sizes guard (wp_generate_attachment_metadata only makes core sizes).
    let core_sizes = wprs_rest::media_writes::registered_subsizes(&mut cli.ctx)
        .map_err(super::term::rest_error)?;
    if super::media::registered_subsizes(cli)? != core_sizes {
        return Err(unsupported(
            "media import with theme-registered image sizes",
        ));
    }

    if skip_copy {
        for hook in SKIP_COPY_HOOKS {
            wprs_runtime::admin::require_unhooked(&mut cli.ctx, hook).map_err(unsupported)?;
        }
    }
    if porcelain == Porcelain::Url {
        for hook in ["wp_get_attachment_url", "wp_get_original_image_url"] {
            wprs_runtime::admin::require_unhooked(&mut cli.ctx, hook).map_err(unsupported)?;
        }
    }

    let Some(basedir) = wprs_rest::RestContext::uploads_basedir(&cli.ctx) else {
        return Err(unsupported(
            "uploads without a configured content directory",
        ));
    };

    let mut successes = 0usize;
    let mut errors = 0usize;

    for file in args {
        if is_remote_url(file) {
            return Err(unsupported("importing media from remote URLs"));
        }

        let path = Path::new(file);
        if !path.exists() {
            cli.warning(&format!(
                "Unable to import file '{file}'. Reason: File doesn't exist."
            ));
            errors += 1;
            continue;
        }

        let orig_basename = utils_basename(file);
        let mut name = orig_basename.to_string();

        let file_time: Option<i64> = if preserve_filetime {
            std::fs::metadata(path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .filter(|&ts| ts != 0)
        } else {
            None
        };

        if truthy(&file_name_opt) {
            let image_name = get_image_name(&name, &file_name_opt);
            if truthy(&image_name) {
                name = image_name;
            }
        }

        // Read file bytes up front for non-skip-copy (mirrors make_copy failure on unreadable/dir).
        let file_data = if !skip_copy {
            match std::fs::read(path) {
                Ok(data) => Some(data),
                Err(_) => {
                    return Err(cli.error(&format!("Could not create temporary file for {file}.")));
                }
            }
        } else {
            None
        };

        let mut post_title = title_opt.clone();
        let mut post_excerpt = caption_opt.clone();
        let post_content = desc_opt.clone();
        let post_name = post_name_opt.clone();

        // EXIF/IPTC defaults for title and caption if either is PHP-empty.
        if !truthy(&post_title) || !truthy(&post_excerpt) {
            let (meta_title, meta_caption) = wprs_rest::media_writes::upload_meta_defaults(path)
                .map_err(super::term::rest_error)?;
            if !truthy(&post_title)
                && let Some(mt) = meta_title
            {
                post_title = String::from_utf8_lossy(&mt).into_owned();
            }
            if !truthy(&post_excerpt)
                && let Some(mc) = meta_caption
            {
                post_excerpt = String::from_utf8_lossy(&mc).into_owned();
            }
        }

        if !truthy(&post_title) {
            post_title = strip_extension(orig_basename).to_string();
        }

        let (post_date, post_date_gmt) = if let Some(ts) = file_time {
            let local_ts = (ts as f64 + gmt_offset * 3600.0) as i64;
            (
                Some(wprs_php::date::gmdate_mysql(local_ts).into_bytes()),
                Some(wprs_php::date::gmdate_mysql(ts).into_bytes()),
            )
        } else {
            (None, None)
        };

        let parent_id = post_id.as_ref().map(|(id, _)| *id).unwrap_or(0);
        let fields = wprs_rest::media_writes::AttachmentFields {
            title: Some(post_title.into_bytes()),
            excerpt: Some(post_excerpt.into_bytes()),
            content: Some(post_content.into_bytes()),
            parent: Some(parent_id),
        };
        let insert_options = wprs_rest::media_writes::AttachmentInsertOptions {
            slug: if truthy(&post_name) {
                Some(post_name.into_bytes())
            } else {
                None
            },
            post_date: post_date.clone(),
            post_date_gmt: post_date_gmt.clone(),
        };

        let attachment_id = if skip_copy {
            let uid = wprs_auth::capabilities::CapabilityContext::current_user_id(&cli.ctx) as i64;
            let unfiltered =
                wprs_auth::capabilities::user_can(&mut cli.ctx, uid, b"unfiltered_html", &[])
                    .map_err(|e| unsupported(format_args!("unfiltered_html check ({e:?})")))?;
            let allowed = wprs_media::mime::allowed_mime_types(unfiltered);
            let mime = wprs_media::mime::check_filetype(file.as_bytes(), &allowed)
                .map(|(_, m)| m)
                .unwrap_or("");
            let id = wprs_rest::media_writes::insert_attachment_post_with_options(
                &mut cli.ctx,
                &fields,
                &insert_options,
                mime,
                b"",
                path,
                &basedir,
            )
            .map_err(super::term::rest_error)?;
            let meta = wprs_rest::media_writes::generate_attachment_metadata(
                &mut cli.ctx,
                id,
                path,
                mime,
                &basedir,
            )
            .map_err(super::term::rest_error)?;
            wprs_rest::media_writes::update_attachment_metadata(&mut cli.ctx, id, meta)
                .map_err(super::term::rest_error)?;
            id
        } else {
            // media_handle_sideload(): determine $time for wp_upload_dir($time).
            let upload_time: Option<Vec<u8>> = if let Some(ref pd) = post_date
                && pd.len() >= 4
                && std::str::from_utf8(&pd[..4])
                    .ok()
                    .and_then(|y| y.parse::<i64>().ok())
                    .is_some_and(|y| y > 0)
            {
                Some(pd.clone())
            } else if parent_id > 0 {
                let parent =
                    wprs_query::cache::get_post(&mut cli.ctx, parent_id).map_err(query_error)?;
                parent.and_then(|row| {
                    let pd = super::post::row_text(&row, "post_date");
                    if pd.len() >= 4
                        && std::str::from_utf8(&pd[..4])
                            .ok()
                            .and_then(|y| y.parse::<i64>().ok())
                            .is_some_and(|y| y > 0)
                    {
                        Some(pd.to_vec())
                    } else {
                        None
                    }
                })
            } else {
                None
            };

            let data = file_data.as_deref().unwrap_or_default();
            let handled = match wprs_rest::media_writes::handle_upload(
                &mut cli.ctx,
                name.as_bytes(),
                data,
                upload_time.as_deref(),
                None,
            )
            .map_err(super::term::rest_error)?
            {
                Ok(h) => h,
                Err(msg) => {
                    cli.warning(&format!("Unable to import file '{file}'. Reason: {msg}"));
                    errors += 1;
                    continue;
                }
            };

            let id = wprs_rest::media_writes::insert_attachment_post_with_options(
                &mut cli.ctx,
                &fields,
                &insert_options,
                handled.mime,
                &handled.url,
                &handled.file,
                &handled.dir.basedir,
            )
            .map_err(super::term::rest_error)?;

            let meta = wprs_rest::media_writes::generate_attachment_metadata(
                &mut cli.ctx,
                id,
                &handled.file,
                handled.mime,
                &handled.dir.basedir,
            )
            .map_err(super::term::rest_error)?;
            wprs_rest::media_writes::update_attachment_metadata(&mut cli.ctx, id, meta)
                .map_err(super::term::rest_error)?;
            id
        };

        if truthy(&alt_opt) {
            wprs_rest::media_writes::set_meta(
                &mut cli.ctx,
                attachment_id,
                "_wp_attachment_image_alt",
                &Value::String(alt_opt.as_bytes().to_vec()),
            )
            .map_err(super::term::rest_error)?;
        }

        if let Some((pid, _)) = &post_id
            && featured_image
        {
            wprs_rest::media_writes::set_meta(
                &mut cli.ctx,
                *pid,
                "_thumbnail_id",
                &Value::Int(attachment_id),
            )
            .map_err(super::term::rest_error)?;
        }

        // Media_Command::import() lines 439-449: note that `$post_id` overwrites
        // `$attachment_success_text` with `=` (matching WP-CLI 2.11.0 verbatim).
        let mut attachment_success_text = String::new();
        if truthy(&file_name_opt) {
            attachment_success_text.push_str(&format!(" with file name {name}"));
        }
        if let Some((_, ref pid_str)) = post_id {
            attachment_success_text = format!(" and attached to post {pid_str}");
            if featured_image {
                attachment_success_text.push_str(" as featured image");
            }
        }

        match porcelain {
            Porcelain::Url => {
                let url = real_attachment_url(cli, attachment_id)?;
                cli.line(&url);
            }
            Porcelain::Id => {
                cli.line(attachment_id.to_string().as_bytes());
            }
            Porcelain::None => {
                cli.log(
                    format!(
                        "Imported file '{file}' as attachment ID {attachment_id}{attachment_success_text}."
                    )
                    .as_bytes(),
                );
            }
        }
        successes += 1;
    }

    if porcelain == Porcelain::None {
        super::report_batch(cli, noun, "import", args.len(), successes, errors, None)?;
    } else if errors > 0 {
        return Err(Halt(1));
    }
    Ok(())
}

/// Media_Command::get_real_attachment_url(): `wp_get_original_image_url()`,
/// falling back to `wp_get_attachment_url()`.
fn real_attachment_url(cli: &mut Cli, id: i64) -> Result<Vec<u8>, Halt> {
    let post = post_row(cli, id)?;
    let image_url = attachment_url(cli, &post, id)?;
    let is_image = super::post::row_text(&post, "post_mime_type").starts_with(b"image/");
    if is_image
        && !image_url.is_empty()
        && let Some(Value::Array(meta)) = attachment_metadata(cli, id)?
        && let Some(original) = meta.get(&key("original_image"))
        && original.to_bool()
    {
        let orig = original.to_string_bytes();
        if orig.starts_with(b"/") {
            return Ok(orig);
        }
        // path_join( dirname( $image_url ), $original_image ).
        let dir = match image_url.iter().rposition(|&b| b == b'/') {
            Some(0) => b"/".as_slice(),
            Some(pos) => &image_url[..pos],
            None => b".",
        };
        let end = dir
            .iter()
            .rposition(|&b| b != b'/')
            .map(|i| i + 1)
            .unwrap_or(0);
        let mut out = dir[..end].to_vec();
        out.push(b'/');
        out.extend_from_slice(&orig);
        return Ok(out);
    }
    Ok(image_url)
}

/// `wp_get_attachment_url( $attachment_id )` without hooks (CLI context).
fn attachment_url(cli: &mut Cli, post: &wprs_query::Row, id: i64) -> Result<Vec<u8>, Halt> {
    if super::post::row_text(post, "post_type") != b"attachment" {
        return Ok(Vec::new());
    }
    let file = meta_values(cli, id, "_wp_attached_file")?
        .into_iter()
        .next()
        .unwrap_or_default();
    let mut url = Vec::new();
    if !file.is_empty() && file != b"0" {
        let uploads = wprs_rest::media_writes::upload_dir(&mut cli.ctx, None)
            .map_err(super::term::rest_error)?;
        let basedir = uploads.basedir.to_string_lossy().into_owned().into_bytes();
        let baseurl = uploads.baseurl;
        if file.starts_with(&basedir) {
            url = wprs_media::filename::str_replace(&file, &basedir, &baseurl);
        } else if file
            .windows(b"wp-content/uploads".len())
            .any(|w| w == b"wp-content/uploads")
        {
            let mut rel = wprs_media::srcset::relative_path(&file);
            if !rel.is_empty() && !rel.ends_with(b"/") {
                rel.push(b'/');
            }
            url = baseurl;
            url.push(b'/');
            url.extend_from_slice(&rel);
            url.extend_from_slice(wprs_media::filename::basename(&file));
        } else {
            url = baseurl;
            url.push(b'/');
            url.extend_from_slice(&file);
        }
    }
    if url.is_empty() || url == b"0" {
        url = super::post::row_text(post, "guid").to_vec();
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basename_and_extension_helpers() {
        assert_eq!(utils_basename("/a/b/photo.jpg"), "photo.jpg");
        assert_eq!(utils_basename("a\\b\\photo.jpg"), "photo.jpg");
        assert_eq!(utils_basename("/a/b/"), "b");
        assert_eq!(get_image_name("photo.jpg", "custom"), "custom.jpg");
        assert_eq!(get_image_name("noext", "custom"), "custom.");
        assert_eq!(strip_extension("align-center.png"), "align-center");
        assert_eq!(strip_extension("a.b.jpg"), "a.b");
        assert_eq!(strip_extension("noext"), "noext");
        assert_eq!(strip_extension("trailing."), "trailing.");
    }

    #[test]
    fn remote_url_detection() {
        assert!(is_remote_url("https://example.com/a.jpg"));
        assert!(is_remote_url("http://example.com/a.jpg"));
        assert!(is_remote_url("//example.com/a.jpg"));
        assert!(!is_remote_url("/tmp/a.jpg"));
        assert!(!is_remote_url("relative/a.jpg"));
    }
}
