//! Attachment uploads: WP_REST_Attachments_Controller::create_item with
//! insert_attachment, upload_from_data and upload_from_file;
//! wp-admin/includes/file.php::_wp_handle_upload (for wp_handle_sideload and
//! wp_handle_upload); functions.php wp_check_filetype_and_ext, wp_upload_dir
//! and wp_unique_filename; post.php wp_insert_attachment and
//! update_attached_file; wp-admin/includes/image.php
//! wp_generate_attachment_metadata and wp_create_image_subsizes.
//!
//! Scope: single site, the default upload directory settings, GIF/JPEG/PNG/
//! WebP images without EXIF/IPTC/XMP data and plain-text files that
//! fileinfo would report as text/plain. Video, audio, PDF and other
//! fileinfo-detected types refuse.
use crate::post_writes::{field, model_error, param, sanitize_saved_text, site_time, title_slug};
use crate::{
    Outcome, RestContext, RestError, RestErrorResponse, RestResponse, assoc, posts,
    require_unhooked, text, unsupported,
};
use std::path::{Path, PathBuf};
use wprs_db::Field;
use wprs_media::MediaError;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::Row;

impl From<MediaError> for RestError {
    fn from(error: MediaError) -> Self {
        Self::Unsupported(error.to_string())
    }
}

/// One `$_FILES` entry from a multipart request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadedFile {
    /// The client file name ($_FILES[...]['name']).
    pub name: Vec<u8>,
    /// The part's Content-Type ($_FILES[...]['type']).
    pub mime: Vec<u8>,
    pub data: Vec<u8>,
}

/// Ordered multipart form field names and values.
pub type MultipartFields = Vec<(Vec<u8>, Vec<u8>)>;

/// The parsed request body of an upload.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Multipart {
    pub fields: MultipartFields,
    /// The `file` field; other file fields refuse.
    pub file: Option<UploadedFile>,
    /// Every file field ( $_FILES ), when parsed without a named file field.
    pub files: Vec<(Vec<u8>, UploadedFile)>,
}

fn header_param(header: &[u8], name: &str) -> Option<Vec<u8>> {
    for part in header.split(|b| *b == b';').skip(1) {
        let part = part.trim_ascii();
        let Some(eq) = part.iter().position(|b| *b == b'=') else {
            continue;
        };
        if part[..eq]
            .trim_ascii()
            .eq_ignore_ascii_case(name.as_bytes())
        {
            let value = part[eq + 1..].trim_ascii();
            let value = value
                .strip_prefix(b"\"")
                .and_then(|v| v.strip_suffix(b"\""))
                .unwrap_or(value);
            return Some(value.to_vec());
        }
    }
    None
}

/// PHP's rfc1867 handler for the subset of multipart/form-data bodies the
/// port accepts: plain field names, one `file` field, no nested arrays.
pub fn parse_multipart(body: &[u8], content_type: &[u8]) -> Result<Multipart, RestError> {
    parse_multipart_files(body, content_type, b"file")
}

/// parse_multipart with the one accepted file field named `file_field`;
/// an empty `file_field` accepts any file fields into `files`.
pub fn parse_multipart_files(
    body: &[u8],
    content_type: &[u8],
    file_field: &[u8],
) -> Result<Multipart, RestError> {
    parse_multipart_parts(body, content_type, Some(file_field))
}

/// Parse a multipart form with PHP array field names and no uploads.
pub fn parse_multipart_fields(
    body: &[u8],
    content_type: &[u8],
) -> Result<MultipartFields, RestError> {
    Ok(parse_multipart_parts(body, content_type, None)?.fields)
}

fn parse_multipart_parts(
    body: &[u8],
    content_type: &[u8],
    file_field: Option<&[u8]>,
) -> Result<Multipart, RestError> {
    let Some(boundary) = header_param(content_type, "boundary") else {
        return unsupported("multipart bodies without a boundary");
    };
    let delimiter = [b"--".as_slice(), &boundary].concat();
    let mut out = Multipart::default();
    let mut rest = body;
    let Some(start) = find(rest, &delimiter) else {
        return unsupported("malformed multipart bodies");
    };
    rest = &rest[start + delimiter.len()..];
    loop {
        if rest.starts_with(b"--") {
            break;
        }
        let rest_after = rest.strip_prefix(b"\r\n").unwrap_or(rest);
        let Some(head_end) = find(rest_after, b"\r\n\r\n") else {
            return unsupported("malformed multipart part headers");
        };
        let headers = &rest_after[..head_end];
        let content = &rest_after[head_end + 4..];
        let end_marker = [b"\r\n".as_slice(), &delimiter].concat();
        let Some(end) = find(content, &end_marker) else {
            return unsupported("unterminated multipart parts");
        };
        let value = &content[..end];
        rest = &content[end + end_marker.len()..];
        let mut disposition = None;
        let mut part_type = Vec::new();
        for line in headers.split(|b| *b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let Some(colon) = line.iter().position(|b| *b == b':') else {
                continue;
            };
            let name = line[..colon].trim_ascii();
            let value = line[colon + 1..].trim_ascii();
            if name.eq_ignore_ascii_case(b"content-disposition") {
                disposition = Some(value.to_vec());
            } else if name.eq_ignore_ascii_case(b"content-type") {
                part_type = value.to_vec();
            }
        }
        let Some(disposition) = disposition else {
            return unsupported("multipart parts without Content-Disposition");
        };
        let Some(name) = header_param(&disposition, "name") else {
            return unsupported("multipart parts without a name");
        };
        let Some(file_field) = file_field else {
            if header_param(&disposition, "filename").is_none() {
                out.fields.push((name, value.to_vec()));
            }
            continue;
        };
        // A plain identifier, or `name[N]` (FormData's flattened arrays,
        // which PHP parses into $_POST['name'][N]) for non-file fields.
        let (base, index) = split_indexed_field(&name);
        let plain = |n: &[u8]| {
            !n.is_empty()
                && !n
                    .iter()
                    .any(|b| matches!(b, b'[' | b']' | b'.' | b' ' | b'\\' | b'/'))
        };
        if !plain(base) || (index.is_some() && header_param(&disposition, "filename").is_some()) {
            return unsupported("multipart field names outside plain identifiers");
        }
        match header_param(&disposition, "filename") {
            Some(filename) if file_field.is_empty() => {
                if out.files.iter().any(|(n, _)| *n == name) {
                    return unsupported("repeated multipart file fields");
                }
                if filename.is_empty() || filename.iter().any(|b| matches!(b, b'/' | b'\\')) {
                    return unsupported("multipart file names that PHP rewrites");
                }
                out.files.push((
                    name,
                    UploadedFile {
                        name: filename,
                        mime: part_type,
                        data: value.to_vec(),
                    },
                ));
            }
            Some(filename) => {
                if name != file_field || out.file.is_some() {
                    return unsupported("multipart file fields other than one `file`");
                }
                if filename.is_empty() || filename.iter().any(|b| matches!(b, b'/' | b'\\')) {
                    return unsupported("multipart file names that PHP rewrites");
                }
                out.file = Some(UploadedFile {
                    name: filename,
                    mime: part_type,
                    data: value.to_vec(),
                });
            }
            None => {
                if out.fields.iter().any(|(n, _)| *n == name) {
                    return unsupported("repeated multipart fields");
                }
                out.fields.push((name, value.to_vec()));
            }
        }
    }
    Ok(out)
}

/// `name[N]` as ( name, Some(N) ); any other name as ( name, None ).
pub(crate) fn split_indexed_field(name: &[u8]) -> (&[u8], Option<i64>) {
    if let Some(open) = name.iter().position(|b| *b == b'[')
        && name.ends_with(b"]")
    {
        let digits = &name[open + 1..name.len() - 1];
        if !digits.is_empty()
            && digits.len() <= 9
            && digits.iter().all(u8::is_ascii_digit)
            && (digits == b"0" || digits[0] != b'0')
        {
            let index = std::str::from_utf8(digits)
                .ok()
                .and_then(|d| d.parse().ok());
            return (&name[..open], index);
        }
    }
    (name, None)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// WP_REST_Attachments_Controller::get_filename_from_disposition.
fn filename_from_disposition(values: &[Vec<u8>]) -> Option<Vec<u8>> {
    let mut filename = None;
    for value in values {
        let value = value.trim_ascii();
        let Some(semi) = value.iter().position(|b| *b == b';') else {
            continue;
        };
        let mut attributes: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        for part in value[semi + 1..].split(|b| *b == b';') {
            let Some(eq) = part.iter().position(|b| *b == b'=') else {
                continue;
            };
            let key = part[..eq].trim_ascii().to_vec();
            let val = part[eq + 1..].trim_ascii().to_vec();
            match attributes.iter_mut().find(|(k, _)| *k == key) {
                Some(existing) => existing.1 = val,
                None => attributes.push((key, val)),
            }
        }
        let Some((_, name)) = attributes.iter().find(|(k, _)| k == b"filename") else {
            continue;
        };
        if name.is_empty() || name == b"0" {
            continue;
        }
        let mut name = name.trim_ascii().to_vec();
        if name.len() >= 2 && name.starts_with(b"\"") && name.ends_with(b"\"") {
            name = name[1..name.len() - 1].to_vec();
        } else if name == b"\"" {
            // substr( '"', 1, -1 ) is ''.
            name.clear();
        }
        filename = Some(name);
    }
    filename
}

const UPLOAD_HOOKS: &[&str] = &[
    "wp_handle_sideload_prefilter",
    "wp_handle_upload_prefilter",
    "wp_handle_sideload_overrides",
    "wp_handle_upload_overrides",
    "upload_mimes",
    "mime_types",
    "wp_check_filetype_and_ext",
    "getimagesize_mimes_to_exts",
    "upload_dir",
    "sanitize_file_name",
    "sanitize_file_name_chars",
    "wp_unique_filename",
    "pre_wp_unique_filename_file_list",
    "image_editor_output_format",
    "pre_move_uploaded_file",
    "wp_handle_sideload",
    "wp_handle_upload",
    "_wp_relative_upload_path",
    "wp_read_image_metadata",
    "wp_read_image_metadata_types",
    "update_attached_file",
    "wp_insert_attachment_data",
    "wp_generate_attachment_metadata",
    "wp_update_attachment_metadata",
    "intermediate_image_sizes",
    "intermediate_image_sizes_advanced",
    "big_image_size_threshold",
    "wp_image_editors",
    "image_resize_dimensions",
    "wp_image_resize_identical_dimensions",
    "image_make_intermediate_size",
    "file_is_displayable_image",
    "wp_image_maybe_exif_rotate",
    "wp_editor_set_quality",
    "jpeg_quality",
    "image_save_progressive",
    "wp_constrain_dimensions",
    "wp_prevent_unsupported_mime_type_uploads",
    "rest_insert_attachment",
    "rest_after_insert_attachment",
    "wp_insert_post_parent",
    "wp_insert_post_data",
    "pre_post_insert",
    "save_post",
    "save_post_attachment",
    "wp_insert_post",
    "wp_after_insert_post",
    "pre_wp_unique_post_slug",
    "wp_unique_post_slug",
    "wp_unique_post_slug_is_bad_attachment_slug",
    "sanitize_title",
    "rest_pre_insert_attachment",
];

/// The upload directory of wp_upload_dir( $time ).
pub struct UploadDir {
    pub path: PathBuf,
    pub url: Vec<u8>,
    pub subdir: Vec<u8>,
    pub basedir: PathBuf,
    pub baseurl: Vec<u8>,
}

/// _wp_upload_dir( $time ) for the default upload_path settings.
pub fn upload_dir<C: RestContext>(
    ctx: &mut C,
    time: Option<&[u8]>,
) -> Result<UploadDir, RestError> {
    require_unhooked(ctx, "upload_dir")?;
    for name in ["upload_path", "upload_url_path"] {
        let value = wprs_options::get(ctx, name, None)?;
        if value.to_bool() && !matches!(&value, Value::String(s) if s == b"wp-content/uploads") {
            return unsupported("custom upload paths");
        }
    }
    let Some(basedir) = ctx.uploads_basedir() else {
        return unsupported("uploads without a configured content directory");
    };
    let siteurl = crate::string_of(wprs_options::get(ctx, "siteurl", None)?, "siteurl")?;
    let baseurl = [siteurl.as_slice(), b"/wp-content/uploads"].concat();
    let mut subdir = Vec::new();
    if wprs_options::get(ctx, "uploads_use_yearmonth_folders", None)?.to_bool() {
        let time = match time {
            Some(time) if !time.is_empty() && time != b"0" => time.to_vec(),
            _ => {
                let now = wprs_auth::cookie::AuthContext::now(ctx);
                site_time(ctx, now)?
            }
        };
        if time.len() < 7 {
            return unsupported("upload times outside MySQL datetimes");
        }
        subdir = [b"/".as_slice(), &time[..4], b"/", &time[5..7]].concat();
    }
    let sub = String::from_utf8_lossy(&subdir).into_owned();
    Ok(UploadDir {
        path: PathBuf::from(format!("{}{sub}", basedir.display())),
        url: [baseurl.as_slice(), &subdir].concat(),
        subdir,
        basedir,
        baseurl,
    })
}

/// _wp_relative_upload_path.
pub fn relative_upload_path(path: &Path, basedir: &Path) -> Vec<u8> {
    let path = path.to_string_lossy().into_owned().into_bytes();
    let base = basedir.to_string_lossy().into_owned().into_bytes();
    if path.starts_with(&base) {
        let replaced = wprs_media::filename::str_replace(&path, &base, b"");
        let start = replaced
            .iter()
            .position(|b| *b != b'/')
            .unwrap_or(replaced.len());
        return replaced[start..].to_vec();
    }
    path
}

/// What fileinfo (libmagic) reports for the contents the port recognises:
/// PDF documents, MPEG-1 Layer III frames and plain prose text. Other
/// contents refuse.
fn finfo_mime(data: &[u8]) -> Result<&'static str, RestError> {
    if data.starts_with(b"%PDF-") {
        return Ok("application/pdf");
    }
    // "MPEG ADTS, layer III" and "Audio file with ID3 version 2".
    if wprs_media::id3::is_mpeg1_layer3(data) || data.starts_with(b"ID3") {
        return Ok("audio/mpeg");
    }
    if wprs_media::id3::is_isom_mp4(data) {
        return Ok("video/mp4");
    }
    if wprs_media::id3::is_riff_wav(data) {
        return Ok("audio/x-wav");
    }
    // Web fonts (libmagic's fonts magic, checked against PHP 8.3's finfo).
    if data.starts_with(b"wOF2") {
        return Ok("font/woff2");
    }
    if data.starts_with(b"wOFF") {
        return Ok("font/woff");
    }
    if data.starts_with(b"OTTO") {
        return Ok("application/vnd.ms-opentype");
    }
    if data.len() >= 16
        && data.starts_with(b"\x00\x01\x00\x00")
        && (1..=0x40).contains(&u16::from_be_bytes([data[4], data[5]]))
        && data[12].is_ascii_alphabetic()
        && data[13..16]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b' '))
    {
        return Ok("font/sfnt");
    }
    let prose = !data.is_empty()
        && data.iter().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b' ' | b'\n' | b'.' | b'!' | b'?' | b'\'')
        })
        && data.iter().any(u8::is_ascii_alphabetic);
    if prose {
        return Ok("text/plain");
    }
    unsupported("fileinfo detection beyond plain prose text and PDF signatures")
}

/// ( ext, type, proper_filename ).
type CheckedType = (Option<Vec<u8>>, Option<&'static str>, Option<Vec<u8>>);

/// wp_check_filetype_and_ext( $file, $filename ): ( ext, type, proper_filename ).
fn check_filetype_and_ext(
    data: &[u8],
    filename: &[u8],
    allowed: &[(&'static str, &'static str)],
) -> Result<CheckedType, RestError> {
    let mut proper = None;
    let mut found = wprs_media::mime::check_filetype(filename, allowed);
    let mut real_mime: Option<&'static str> = None;
    if let Some((ext, mime)) = found.clone()
        && mime.starts_with("image/")
    {
        real_mime = wprs_media::image::wp_get_image_mime(data)?;
        let heif = matches!(
            ext.to_ascii_lowercase().as_slice(),
            b"heif" | b"heics" | b"heifs"
        );
        if let Some(real) = real_mime
            && (real != mime || heif)
        {
            let to_ext = match real {
                "image/jpeg" => Some("jpg"),
                "image/png" => Some("png"),
                "image/gif" => Some("gif"),
                "image/bmp" => Some("bmp"),
                "image/tiff" => Some("tif"),
                "image/webp" => Some("webp"),
                "image/avif" => Some("avif"),
                "image/heic" | "image/heif" | "image/heic-sequence" | "image/heif-sequence" => {
                    Some("heic")
                }
                _ => None,
            };
            match to_ext {
                Some(new_ext) => {
                    let mut parts: Vec<&[u8]> = filename.split(|b| *b == b'.').collect();
                    parts.pop();
                    parts.push(new_ext.as_bytes());
                    let new_name = parts.join(&b'.');
                    if new_name != filename {
                        proper = Some(new_name.clone());
                    }
                    found = wprs_media::mime::check_filetype(&new_name, allowed);
                }
                None => real_mime = None,
            }
        }
    }
    let (mut ext, mut mime) = match found {
        Some((ext, mime)) => (Some(ext), Some(mime)),
        None => (None, None),
    };
    if let Some(ty) = mime
        && real_mime.is_none()
    {
        let real = finfo_mime(data)?;
        let group = |m: &str| m.split('/').next().unwrap_or("").to_string();
        let keep = match real {
            "text/plain" => matches!(
                ty,
                "text/plain"
                    | "text/csv"
                    | "application/csv"
                    | "text/richtext"
                    | "text/tsv"
                    | "text/vtt"
            ),
            other => {
                ty == other
                    || (group(other) == "video" || group(other) == "audio")
                        && group(other) == group(ty)
            }
        };
        if !keep {
            ext = None;
            mime = None;
        }
    }
    if let Some(ty) = mime
        && !allowed.iter().any(|(_, m)| *m == ty)
    {
        ext = None;
        mime = None;
    }
    Ok((ext, mime, proper))
}

/// The attachment a sideloaded file extends: its uploads subdirectory and
/// its attached file's base name.
pub struct SideloadTarget {
    pub subdir: Vec<u8>,
    pub attachment_filename: Vec<u8>,
}

/// WP_REST_Attachments_Controller::filter_wp_unique_filename: drop the
/// `-N` that wp_unique_filename() adds to a sub-size-looking name derived
/// from the attachment's own file, when no file of that name exists.
fn sideload_unique_filename(
    filename: &[u8],
    dir: &Path,
    number: Option<i64>,
    attachment_filename: &[u8],
) -> Vec<u8> {
    let Some(number) = number else {
        return filename.to_vec();
    };
    if attachment_filename.is_empty() || attachment_filename == b"0" {
        return filename.to_vec();
    }
    let ext = wprs_media::filename::extension(filename);
    let name = wprs_media::filename::filename_stem(filename);
    let orig_name = wprs_media::filename::filename_stem(attachment_filename);
    if ext.is_empty() || ext == b"0" || name.is_empty() || name == b"0" {
        return filename.to_vec();
    }
    // preg_match( '/(.*)-(\d+x\d+|scaled)-' . $number . '$/', $name ).
    let suffix = format!("-{number}");
    let Some(rest) = name.strip_suffix(suffix.as_bytes()) else {
        return filename.to_vec();
    };
    let Some(dash) = rest.iter().rposition(|b| *b == b'-') else {
        return filename.to_vec();
    };
    let (prefix, size) = (&rest[..dash], &rest[dash + 1..]);
    let is_size = size == b"scaled"
        || size.iter().position(|b| *b == b'x').is_some_and(|x| {
            x > 0
                && x + 1 < size.len()
                && size[..x].iter().all(u8::is_ascii_digit)
                && size[x + 1..].iter().all(u8::is_ascii_digit)
        });
    if !is_size {
        return filename.to_vec();
    }
    let without = [prefix, b"-", size, b".", ext].concat();
    let exists = dir
        .join(String::from_utf8_lossy(&without).into_owned())
        .exists();
    if prefix == orig_name && !exists {
        return without;
    }
    filename.to_vec()
}

/// A file moved into the uploads directory ( file, url, type ).
pub struct Handled {
    pub file: PathBuf,
    pub url: Vec<u8>,
    pub mime: &'static str,
    pub dir: UploadDir,
}

/// _wp_handle_upload( $file, array( 'test_form' => false ), $time, $action ):
/// Ok(Err(message)) is the upload error handler's message.
pub fn handle_upload<C: RestContext>(
    ctx: &mut C,
    name: &[u8],
    data: &[u8],
    time: Option<&[u8]>,
    target: Option<&SideloadTarget>,
) -> Result<Result<Handled, &'static str>, RestError> {
    for hook in UPLOAD_HOOKS {
        require_unhooked(ctx, hook)?;
    }
    if data.is_empty() {
        return Ok(Err(
            "File is empty. Please upload something more substantial. This error could also be caused by uploads being disabled in your php.ini file or by post_max_size being defined as smaller than upload_max_filesize in php.ini.",
        ));
    }
    let unfiltered = crate::can(ctx, b"unfiltered_html", &[])?;
    let allowed = wprs_media::mime::allowed_mime_types(unfiltered);
    let dir = |ctx: &mut C| -> Result<UploadDir, RestError> {
        let mut dir = upload_dir(ctx, time)?;
        if let Some(target) = target {
            // The sideload's upload_dir filter pins the attachment's directory.
            dir.subdir = target.subdir.clone();
            let sub = String::from_utf8_lossy(&dir.subdir).into_owned();
            dir.path = PathBuf::from(format!("{}{sub}", dir.basedir.display()));
            dir.url = [dir.baseurl.as_slice(), &dir.subdir].concat();
        }
        Ok(dir)
    };
    move_upload(ctx, name, data, &allowed, dir, target)
}

/// The steps of _wp_handle_upload after the empty-file check, with the
/// allowed mime types ( $overrides['mimes'] / get_allowed_mime_types() )
/// and the (filtered) upload directory.
pub(crate) fn move_upload<C: RestContext>(
    ctx: &mut C,
    name: &[u8],
    data: &[u8],
    allowed: &[(&'static str, &'static str)],
    dir: impl FnOnce(&mut C) -> Result<UploadDir, RestError>,
    target: Option<&SideloadTarget>,
) -> Result<Result<Handled, &'static str>, RestError> {
    let (ext, mime, proper) = check_filetype_and_ext(data, name, allowed)?;
    let name = proper.unwrap_or_else(|| name.to_vec());
    let (Some(_), Some(mime)) = (ext, mime) else {
        if crate::can(ctx, b"unfiltered_upload", &[])? {
            return unsupported("unfiltered uploads");
        }
        return Ok(Err("Sorry, you are not allowed to upload this file type."));
    };
    let dir = dir(ctx)?;
    std::fs::create_dir_all(&dir.path)
        .map_err(|e| RestError::Unsupported(format!("upload directory creation failed: {e}")))?;
    let (mut filename, number) = wprs_media::filename::unique_filename_numbered(
        &dir.path,
        &name,
        &dir.basedir,
        allowed,
        &crate::post_writes::site_locale(ctx)?,
    )?;
    if let Some(target) = target {
        filename =
            sideload_unique_filename(&filename, &dir.path, number, &target.attachment_filename);
    }
    let filename_text = String::from_utf8(filename.clone())
        .map_err(|_| RestError::Unsupported("non-UTF-8 upload file names".into()))?;
    let new_file = PathBuf::from(format!("{}/{filename_text}", dir.path.display()));
    std::fs::write(&new_file, data)
        .map_err(|e| RestError::Unsupported(format!("upload move failed: {e}")))?;
    ctx.on_upload_written(&new_file, data);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&dir.path)
            .map(|m| m.permissions().mode())
            .unwrap_or(0o755)
            & 0o666;
        let _ = std::fs::set_permissions(&new_file, std::fs::Permissions::from_mode(mode));
    }
    let url = [dir.url.as_slice(), b"/", &filename].concat();
    Ok(Ok(Handled {
        file: new_file,
        url,
        mime,
        dir,
    }))
}

/// `wp_import_handle_upload()`'s file save + private attachment insert:
/// appends `.txt` to the filename, runs `wp_handle_upload` with
/// `test_form => false, test_type => false` (so `post_mime_type` is `""`),
/// and inserts a private attachment post with `_wp_attached_file`.
pub fn handle_import_upload<C: RestContext>(
    ctx: &mut C,
    name: &[u8],
    data: &[u8],
) -> Result<Result<(i64, PathBuf), &'static str>, RestError> {
    for hook in UPLOAD_HOOKS {
        require_unhooked(ctx, hook)?;
    }
    if data.is_empty() {
        return Ok(Err(
            "File is empty. Please upload something more substantial. This error could also be caused by uploads being disabled in your php.ini file or by post_max_size being defined as smaller than upload_max_filesize in php.ini.",
        ));
    }
    let dir = upload_dir(ctx, None)?;
    std::fs::create_dir_all(&dir.path)
        .map_err(|e| RestError::Unsupported(format!("upload directory creation failed: {e}")))?;
    let mut name_with_txt = name.to_vec();
    name_with_txt.extend_from_slice(b".txt");
    let unfiltered = crate::can(ctx, b"unfiltered_html", &[])?;
    let allowed = wprs_media::mime::allowed_mime_types(unfiltered);
    let filename = wprs_media::filename::unique_filename(
        &dir.path,
        &name_with_txt,
        &dir.basedir,
        &allowed,
        &crate::post_writes::site_locale(ctx)?,
    )?;
    let filename_text = String::from_utf8(filename.clone())
        .map_err(|_| RestError::Unsupported("non-UTF-8 upload file names".into()))?;
    let new_file = PathBuf::from(format!("{}/{filename_text}", dir.path.display()));
    std::fs::write(&new_file, data)
        .map_err(|e| RestError::Unsupported(format!("upload move failed: {e}")))?;
    ctx.on_upload_written(&new_file, data);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&dir.path)
            .map(|m| m.permissions().mode())
            .unwrap_or(0o755)
            & 0o666;
        let _ = std::fs::set_permissions(&new_file, std::fs::Permissions::from_mode(mode));
    }
    let url = [dir.url.as_slice(), b"/", &filename].concat();
    let fields = AttachmentFields {
        title: Some(filename),
        excerpt: Some(Vec::new()),
        content: Some(url.clone()),
        parent: Some(0),
    };
    let id = insert_attachment_post_with_status(
        ctx,
        &fields,
        "",
        "private",
        &url,
        &new_file,
        &dir.basedir,
    )?;
    // wp_insert_post(): `$postarr['context']` is saved as `_wp_attachment_context`.
    update_meta(
        ctx,
        id,
        "_wp_attachment_context",
        &Value::String(b"import".to_vec()),
    )?;
    Ok(Ok((id, new_file)))
}

/// `get_attached_file( $attachment_id )` without filters.
pub fn get_attached_file<C: RestContext>(
    ctx: &mut C,
    id: i64,
) -> Result<Option<PathBuf>, RestError> {
    require_unhooked(ctx, "get_attached_file")?;
    if id <= 0 {
        return Ok(None);
    }
    let Some(file) = meta_rows(ctx, id, "_wp_attached_file")?.into_iter().next() else {
        return Ok(None);
    };
    if file.is_empty() {
        return Ok(None);
    }
    let file_str = String::from_utf8(file)
        .map_err(|_| RestError::Unsupported("non-UTF-8 _wp_attached_file path".into()))?;
    let path = PathBuf::from(&file_str);
    if path.is_absolute() {
        Ok(Some(path))
    } else {
        let Some(basedir) = ctx.uploads_basedir() else {
            return unsupported("uploads without a configured content directory");
        };
        Ok(Some(basedir.join(path)))
    }
}

fn quoted(value: &[u8]) -> String {
    format!("'{}'", String::from_utf8_lossy(&wprs_db::esc_sql(value)))
}

fn meta_rows<C: RestContext>(ctx: &mut C, id: i64, key: &str) -> Result<Vec<Vec<u8>>, RestError> {
    let prefix = ctx.table_prefix();
    Ok(ctx.query_column(&format!(
        "SELECT meta_value FROM {prefix}postmeta WHERE post_id = {id} AND meta_key = {} ORDER BY meta_id",
        quoted(key.as_bytes())
    ))?)
}

fn meta_hooks<C: RestContext>(ctx: &mut C, key: &str) -> Result<(), RestError> {
    for hook in [
        "add_post_metadata".to_string(),
        "update_post_metadata".to_string(),
        "delete_post_metadata".to_string(),
        "get_post_metadata".to_string(),
        format!("sanitize_post_meta_{key}"),
        format!("sanitize_post_meta_{key}_for_attachment"),
        "add_post_meta".to_string(),
        "added_post_meta".to_string(),
        "update_post_meta".to_string(),
        "updated_post_meta".to_string(),
        "delete_post_meta".to_string(),
        "deleted_post_meta".to_string(),
    ] {
        require_unhooked(ctx, &hook)?;
    }
    Ok(())
}

/// update_post_meta( $id, $key, $value ) for any storable value.
/// update_post_meta( $id, $key, $value ) for callers outside the REST crate.
pub fn set_meta<C: RestContext>(
    ctx: &mut C,
    id: i64,
    key: &str,
    value: &Value,
) -> Result<(), RestError> {
    update_meta(ctx, id, key, value)
}

pub(crate) fn update_meta<C: RestContext>(
    ctx: &mut C,
    id: i64,
    key: &str,
    value: &Value,
) -> Result<(), RestError> {
    crate::post_meta::update_post_meta_value(ctx, id, key.as_bytes(), value.clone())?;
    Ok(())
}

/// delete_post_meta( $id, $key ) for every value.
pub(crate) fn delete_meta<C: RestContext>(
    ctx: &mut C,
    id: i64,
    key: &str,
) -> Result<(), RestError> {
    crate::post_meta::delete_post_meta_value(ctx, id, key.as_bytes(), None)?;
    Ok(())
}

/// wp_unique_post_slug for an attachment: unique across all post types.
fn unique_attachment_slug<C: RestContext>(
    ctx: &mut C,
    slug: Vec<u8>,
    id: i64,
) -> Result<Vec<u8>, RestError> {
    Ok(
        crate::post_save::wp_unique_post_slug_value(ctx, &slug, id, b"inherit", b"attachment", 0)?
            .to_string_bytes(),
    )
}

/// (title, caption) defaults from an upload's image metadata.
pub type MetaDefaults = (Option<Vec<u8>>, Option<Vec<u8>>);

/// wp_read_image_metadata( $file )'s defaults for a new upload: the title
/// (when trim()med non-empty and sanitize_title() of it is not numeric) and
/// the caption (when trim()med non-empty). Non-images read as false.
pub fn upload_meta_defaults(file: &Path) -> Result<MetaDefaults, RestError> {
    let data = std::fs::read(file).map_err(|e| RestError::from(MediaError::Io(e.to_string())))?;
    let Some(size) = wprs_media::image::getimagesize(&data)? else {
        return Ok((None, None));
    };
    let mut title = None;
    let mut caption = None;
    for (name, value) in wprs_media::image::default_image_meta(&data, &size)? {
        let wprs_media::image::MetaValue::Text(value) = value else {
            continue;
        };
        let trimmed = value.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0b']);
        match name {
            "title" if !trimmed.is_empty() => {
                if !value.bytes().any(|b| b.is_ascii_alphabetic()) {
                    return unsupported("image metadata titles sanitize_title() may make numeric");
                }
                title = Some(value.into_bytes());
            }
            "caption" if !trimmed.is_empty() => caption = Some(value.into_bytes()),
            "alt" if !trimmed.is_empty() => {
                return unsupported("image metadata alternative text");
            }
            _ => {}
        }
    }
    Ok((title, caption))
}

/// The attachment fields of prepare_item_for_database.
#[derive(Default)]
pub struct AttachmentFields {
    pub title: Option<Vec<u8>>,
    pub excerpt: Option<Vec<u8>>,
    pub content: Option<Vec<u8>>,
    pub parent: Option<i64>,
}

/// Optional overrides for `wp_insert_attachment()` (used by CLI `media import`).
#[derive(Default)]
pub struct AttachmentInsertOptions {
    pub slug: Option<Vec<u8>>,
    pub post_date: Option<Vec<u8>>,
    pub post_date_gmt: Option<Vec<u8>>,
}

/// wp_insert_attachment( $args, $file, 0, true, false ) for a new
/// attachment: the post row, its slug and _wp_attached_file.
pub fn insert_attachment_post<C: RestContext>(
    ctx: &mut C,
    fields: &AttachmentFields,
    mime: &str,
    guid: &[u8],
    file: &Path,
    basedir: &Path,
) -> Result<i64, RestError> {
    insert_attachment_post_impl(
        ctx,
        fields,
        &AttachmentInsertOptions::default(),
        mime,
        "inherit",
        guid,
        file,
        basedir,
    )
}

/// wp_insert_attachment() with optional explicit slug and timestamps.
#[allow(clippy::too_many_arguments)]
pub fn insert_attachment_post_with_options<C: RestContext>(
    ctx: &mut C,
    fields: &AttachmentFields,
    options: &AttachmentInsertOptions,
    mime: &str,
    guid: &[u8],
    file: &Path,
    basedir: &Path,
) -> Result<i64, RestError> {
    insert_attachment_post_impl(ctx, fields, options, mime, "inherit", guid, file, basedir)
}

fn insert_attachment_post_with_status<C: RestContext>(
    ctx: &mut C,
    fields: &AttachmentFields,
    mime: &str,
    status: &str,
    guid: &[u8],
    file: &Path,
    basedir: &Path,
) -> Result<i64, RestError> {
    insert_attachment_post_impl(
        ctx,
        fields,
        &AttachmentInsertOptions::default(),
        mime,
        status,
        guid,
        file,
        basedir,
    )
}

#[allow(clippy::too_many_arguments)]
fn insert_attachment_post_impl<C: RestContext>(
    ctx: &mut C,
    fields: &AttachmentFields,
    options: &AttachmentInsertOptions,
    mime: &str,
    status: &str,
    guid: &[u8],
    file: &Path,
    basedir: &Path,
) -> Result<i64, RestError> {
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    // sanitize_post( 'db' ): the pre_post_guid filters esc_url_raw() and kses.
    let guid = if guid.is_empty() {
        Vec::new()
    } else {
        let cleaned =
            wprs_formatting::url::esc_url_raw(ctx, Value::String(guid.to_vec()), Value::Null)
                .map_err(|_| RestError::Unsupported("esc_url_raw of an attachment GUID".into()))?
                .to_string_bytes();
        if !ctx
            .theme_state()
            .features
            .get_mut::<crate::KsesFiltersRemoved>()
            .0
            && cleaned
                .iter()
                .any(|b| matches!(b, b'<' | b'>' | b'&' | b'\\' | 0))
        {
            return unsupported("attachment GUIDs that kses would change");
        }
        cleaned
    };
    let title = sanitize_saved_text("title", fields.title.as_deref().unwrap_or_default());
    let content = sanitize_saved_text("content", fields.content.as_deref().unwrap_or_default());
    let excerpt = sanitize_saved_text("excerpt", fields.excerpt.as_deref().unwrap_or_default());
    if !ctx
        .theme_state()
        .features
        .get_mut::<crate::KsesFiltersRemoved>()
        .0
        && !crate::can(ctx, b"unfiltered_html", &[])?
    {
        // wp_filter_kses / wp_filter_post_kses leave text without markup,
        // entities, backslashes or NUL bytes unchanged.
        let inert = |value: &[u8]| {
            !value
                .iter()
                .any(|b| matches!(b, b'<' | b'>' | b'&' | b'\\' | 0))
        };
        if !(inert(&title) && inert(&content) && inert(&excerpt)) {
            return unsupported("attachment writes without unfiltered_html (kses save filters)");
        }
    }
    // apply_filters( 'wp_insert_post_empty_content', false, $postarr ): an
    // attachment is never empty unless a callback says so.
    if wprs_hooks::apply_filters(
        ctx,
        "wp_insert_post_empty_content",
        Value::Bool(false),
        &[Value::Array(PhpArray::new())],
    )
    .to_bool()
    {
        return unsupported("wp_insert_post_empty_content refusing an attachment");
    }
    let slug = match options.slug.as_deref() {
        Some(s) if !s.is_empty() && s != b"0" => title_slug(ctx, s, b"")?,
        _ => title_slug(ctx, &title, b"")?,
    };
    let parent = fields.parent.unwrap_or(0);
    // wp_insert_post_parent, with its core callback wp_check_post_hierarchy_for_loops().
    let parent = crate::post_api_writes::wp_check_post_hierarchy_for_loops(ctx, parent, 0)?;
    let parent = wprs_hooks::apply_filters(
        ctx,
        "wp_insert_post_parent",
        Value::Int(parent),
        &[
            Value::Int(0),
            Value::Array(PhpArray::new()),
            Value::Array(PhpArray::new()),
        ],
    )
    .to_int();
    if !slug.is_empty() {
        let add = wprs_hooks::apply_filters(
            ctx,
            "add_trashed_suffix_to_trashed_posts",
            Value::Bool(true),
            &[Value::String(slug.clone()), Value::Int(0)],
        );
        if add.to_bool() {
            crate::post_api_writes::wp_add_trashed_suffix_to_post_name_for_trashed_posts(
                ctx, &slug, 0,
            )?;
        }
    }
    let post_date = match options.post_date.as_deref() {
        Some(d) if !d.is_empty() && d != b"0000-00-00 00:00:00" => d.to_vec(),
        _ => site_time(ctx, now)?,
    };
    let post_date_gmt = match options.post_date_gmt.as_deref() {
        Some(d) if !d.is_empty() && d != b"0000-00-00 00:00:00" => d.to_vec(),
        _ => wprs_php::date::gmdate_mysql(now).into_bytes(),
    };
    let comment_status = crate::string_of(
        wprs_options::get(ctx, "default_comment_status", None)?,
        "default_comment_status",
    )?;
    let author = wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) as i64;
    let slug = if slug.is_empty() {
        slug
    } else {
        unique_attachment_slug(ctx, slug, 0)?
    };
    let row: Vec<(&str, Field)> = vec![
        ("post_author", Field::Int(author)),
        ("post_date", Field::Text(post_date.clone())),
        ("post_date_gmt", Field::Text(post_date_gmt.clone())),
        ("post_content", Field::Text(content)),
        ("post_content_filtered", Field::Text(Vec::new())),
        ("post_title", Field::Text(title.clone())),
        ("post_excerpt", Field::Text(excerpt)),
        ("post_status", Field::text(status)),
        ("post_type", Field::text("attachment")),
        ("comment_status", Field::Text(comment_status)),
        ("ping_status", Field::text("closed")),
        ("post_password", Field::Text(Vec::new())),
        ("post_name", Field::Text(slug.clone())),
        ("to_ping", Field::Text(Vec::new())),
        ("pinged", Field::Text(Vec::new())),
        ("post_modified", Field::Text(post_date)),
        ("post_modified_gmt", Field::Text(post_date_gmt)),
        ("post_parent", Field::Int(parent)),
        ("menu_order", Field::Int(0)),
        ("post_mime_type", Field::text(mime)),
        ("guid", Field::Text(guid.clone())),
    ];
    // apply_filters( 'wp_insert_attachment_data', $data, ... ), then pre_post_insert.
    let mut data = PhpArray::new();
    for (name, value) in &row {
        data.insert(
            Key::from_bytes(name.as_bytes().to_vec()),
            match value {
                Field::Int(n) => Value::Int(*n),
                Field::Text(t) => Value::String(t.clone()),
            },
        );
    }
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "wp_insert_attachment_data",
        Value::Array(data.clone()),
        &[
            Value::Array(PhpArray::new()),
            Value::Array(PhpArray::new()),
            Value::Bool(false),
        ],
    );
    let Value::Array(filtered) = filtered else {
        return unsupported("wp_insert_attachment_data returning a non-array");
    };
    let mut row = row;
    for (name, value) in row.iter_mut() {
        let Some(new) = filtered.get(&Key::from_bytes(name.as_bytes().to_vec())) else {
            return unsupported("wp_insert_attachment_data dropping a column");
        };
        *value = match value {
            Field::Int(_) => Field::Int(new.to_int()),
            _ => Field::Text(new.to_string_bytes()),
        };
    }
    if filtered.iter().count() != row.len() {
        return unsupported("wp_insert_attachment_data adding a column");
    }
    wprs_hooks::do_action(ctx, "pre_post_insert", &[Value::Array(filtered)]);
    let id = ctx.insert_row("posts", &row).map_err(model_error)? as i64;
    if guid.is_empty() {
        // wp_insert_post: a new post without a GUID gets its permalink.
        let post = crate::posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
        let link = wprs_feeds::content::get_permalink(ctx, &post)?;
        ctx.update_rows(
            "posts",
            &[("guid", Field::Text(link))],
            &[("ID", Field::Int(id))],
        )
        .map_err(model_error)?;
    }
    if slug.is_empty() {
        // wp_insert_post: an empty slug becomes the sanitized ID.
        let slug = title_slug(ctx, &title, id.to_string().as_bytes())?;
        let slug = unique_attachment_slug(ctx, slug, id)?;
        ctx.update_rows(
            "posts",
            &[("post_name", Field::Text(slug))],
            &[("ID", Field::Int(id))],
        )
        .map_err(model_error)?;
    }
    let relative = relative_upload_path(file, basedir);
    if !relative.is_empty() {
        update_meta(ctx, id, "_wp_attached_file", &Value::String(relative))?;
    }
    let post = crate::posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
    let post_value = wprs_query::post_functions::wp_post_value(&post);
    wprs_hooks::do_action(ctx, "add_attachment", &[Value::Int(id)]);
    let three = [Value::Int(id), post_value, Value::Bool(false)];
    wprs_hooks::do_action(ctx, "save_post_attachment", &three);
    let _ = ctx
        .cache()
        .delete(&Value::String(b"get_calendar".to_vec()), b"calendar");
    wprs_hooks::do_action(ctx, "save_post", &three);
    wprs_hooks::do_action(ctx, "wp_insert_post", &three);
    Ok(id)
}

fn assoc_value(pairs: Vec<(&str, Value)>) -> PhpArray {
    let mut array = PhpArray::new();
    for (key, value) in pairs {
        array.insert(Key::from_bytes(key.as_bytes().to_vec()), value);
    }
    array
}

fn parse_crop(value: &Value) -> wprs_media::editor::Crop {
    use wprs_media::editor::{Crop, XCrop, YCrop};
    if let Value::Array(arr) = value {
        if arr.is_empty() {
            return Crop::None;
        }
        if arr.iter().count() != 2 {
            return Crop::Center;
        }
        let x = match arr.get(&Key::Int(0)) {
            Some(Value::String(s)) if s == b"left" => XCrop::Left,
            Some(Value::String(s)) if s == b"right" => XCrop::Right,
            _ => XCrop::Center,
        };
        let y = match arr.get(&Key::Int(1)) {
            Some(Value::String(s)) if s == b"top" => YCrop::Top,
            Some(Value::String(s)) if s == b"bottom" => YCrop::Bottom,
            _ => YCrop::Center,
        };
        return Crop::Position(x, y);
    }
    Crop::from_bool(value.to_bool())
}

/// wp_get_registered_image_subsizes() with the core sizes.
pub fn registered_subsizes<C: RestContext>(
    ctx: &mut C,
) -> Result<Vec<wprs_media::editor::SubSize>, RestError> {
    let mut sizes = Vec::new();
    for name in ["thumbnail", "medium", "medium_large", "large"] {
        let width = wprs_options::get(ctx, &format!("{name}_size_w"), None)?.to_int();
        let height = wprs_options::get(ctx, &format!("{name}_size_h"), None)?.to_int();
        if width == 0 && height == 0 {
            continue;
        }
        let crop = wprs_options::get(ctx, &format!("{name}_crop"), None)?;
        sizes.push(wprs_media::editor::SubSize {
            name: name.into(),
            width,
            height,
            crop: parse_crop(&crop),
        });
    }
    for name in ["1536x1536", "2048x2048"] {
        let edge = if name == "1536x1536" { 1536 } else { 2048 };
        sizes.push(wprs_media::editor::SubSize {
            name: name.into(),
            width: edge,
            height: edge,
            crop: wprs_media::editor::Crop::None,
        });
    }
    Ok(sizes)
}

/// wp_update_image_subsizes( $id ): wp_create_image_subsizes() when metadata
/// is empty, otherwise wp_get_missing_image_subsizes(), _wp_make_subsizes()
/// for them, and wp_update_attachment_metadata(). No missing size or
/// non-image attachment changes nothing.
pub fn update_image_subsizes<C: RestContext>(ctx: &mut C, id: i64) -> Result<(), RestError> {
    for hook in [
        "wp_get_missing_image_subsizes",
        "wp_generate_attachment_metadata",
        "wp_update_attachment_metadata",
        "intermediate_image_sizes_advanced",
        "wp_get_attachment_metadata",
        "get_attached_file",
        "wp_get_original_image_path",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let Some(post) = posts::get_post(ctx, id)? else {
        return Ok(());
    };
    let file = meta_rows(ctx, id, "_wp_attached_file")?
        .into_iter()
        .next()
        .unwrap_or_default();
    // wp_attachment_is_image().
    if field(&post, "post_type") != b"attachment"
        || !field(&post, "post_mime_type").starts_with(b"image/")
        || file.is_empty()
    {
        return Ok(());
    }
    let Some(basedir) = ctx.uploads_basedir() else {
        return unsupported("uploads without a configured content directory");
    };
    let relative = String::from_utf8_lossy(&file).into_owned();
    if relative.starts_with('/') || relative.split('/').any(|part| part == "..") {
        return unsupported("attachment paths outside the uploads directory");
    }
    let mut meta = match meta_rows(ctx, id, "_wp_attachment_metadata")?
        .into_iter()
        .next()
    {
        Some(stored) => match wprs_php::storage::decode_stored(&stored) {
            Value::Array(meta) if !meta.is_empty() => meta,
            _ => {
                let path = basedir.join(&relative);
                if !path.is_file() {
                    return Ok(());
                }
                let data = std::fs::read(&path)
                    .map_err(|e| RestError::from(MediaError::Io(e.to_string())))?;
                if let Some(size) = wprs_media::image::getimagesize(&data)?
                    && wprs_media::image::is_displayable(&size)
                {
                    let created =
                        create_image_subsizes(ctx, id, &path, &data, &size, &basedir, true, &[])?;
                    update_meta(ctx, id, "_wp_attachment_metadata", &Value::Array(created))?;
                }
                return Ok(());
            }
        },
        None => {
            let path = basedir.join(&relative);
            if !path.is_file() {
                return Ok(());
            }
            let data =
                std::fs::read(&path).map_err(|e| RestError::from(MediaError::Io(e.to_string())))?;
            if let Some(size) = wprs_media::image::getimagesize(&data)?
                && wprs_media::image::is_displayable(&size)
            {
                let created =
                    create_image_subsizes(ctx, id, &path, &data, &size, &basedir, true, &[])?;
                update_meta(ctx, id, "_wp_attachment_metadata", &Value::Array(created))?;
            }
            return Ok(());
        }
    };
    let get = |meta: &PhpArray, name: &str| {
        meta.get(&Key::from_bytes(name.as_bytes().to_vec()))
            .cloned()
    };
    // wp_get_original_image_path(): the original beside a -scaled copy.
    let original = match get(&meta, "original_image") {
        Some(Value::String(name)) if !name.is_empty() && name != b"0" => {
            if name.contains(&b'/') {
                return unsupported("original images outside the attachment's directory");
            }
            Some(name)
        }
        Some(v) if v.to_bool() => return unsupported("non-string original_image metadata"),
        _ => None,
    };
    let mut path = basedir.join(&relative);
    if let Some(name) = &original {
        path = path.with_file_name(String::from_utf8_lossy(name).into_owned());
    }
    // The editor's source decides which sizes can be made; for an upload
    // without a copy it is the attachment's file and its stored size.
    let source_size = if original.is_some() {
        let data =
            std::fs::read(&path).map_err(|e| RestError::from(MediaError::Io(e.to_string())))?;
        match wprs_media::image::getimagesize(&data)? {
            Some(size) => Some((size.width, size.height)),
            None => return unsupported("post-process for unreadable originals"),
        }
    } else {
        None
    };
    let (full_width, full_height) = source_size.unwrap_or((
        get(&meta, "width").map_or(0, |v| v.to_int()),
        get(&meta, "height").map_or(0, |v| v.to_int()),
    ));
    let existing: Vec<Vec<u8>> = match get(&meta, "sizes") {
        Some(Value::Array(sizes)) => sizes
            .iter()
            .map(|(k, _)| match k {
                Key::String(s) => s.clone(),
                Key::Int(n) => n.to_string().into_bytes(),
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut missing: Vec<wprs_media::editor::SubSize> = registered_subsizes(ctx)?
        .into_iter()
        // Either orientation here; the rotated source decides below.
        .filter(|size| {
            wprs_media::editor::resize_dimensions_crop(
                full_width,
                full_height,
                size.width,
                size.height,
                size.crop,
            )
            .is_some()
                || wprs_media::editor::resize_dimensions_crop(
                    full_height,
                    full_width,
                    size.width,
                    size.height,
                    size.crop,
                )
                .is_some()
        })
        .filter(|size| !existing.iter().any(|e| e == size.name.as_bytes()))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    if !matches!(get(&meta, "sizes"), Some(Value::Array(_))) {
        meta.insert(
            Key::from_bytes(b"sizes".to_vec()),
            Value::Array(PhpArray::new()),
        );
    }
    let data = std::fs::read(&path).map_err(|e| RestError::from(MediaError::Io(e.to_string())))?;
    let Some(size) = wprs_media::image::getimagesize(&data)? else {
        return unsupported("post-process for unreadable images");
    };
    let editor = wprs_media::editor::Editor::load(&path, &data, size.mime)?;
    // _wp_make_subsizes(): with stored image_meta, maybe_exif_rotate() turns
    // the source by its own file's EXIF orientation.
    let editor = if matches!(get(&meta, "image_meta"), Some(Value::Array(m)) if !m.is_empty())
        && ctx
            .hooks()
            .has("wp_image_maybe_exif_rotate", None, None)
            .to_bool()
    {
        return unsupported("wp_image_maybe_exif_rotate callbacks");
    } else if matches!(get(&meta, "image_meta"), Some(Value::Array(m)) if !m.is_empty()) {
        let orientation = wprs_media::image::default_image_meta(&data, &size)?
            .into_iter()
            .find(|(name, _)| *name == "orientation")
            .and_then(|(_, v)| match v {
                wprs_media::image::MetaValue::Text(o) => o.trim().parse::<i64>().ok(),
                _ => None,
            })
            .unwrap_or(0);
        editor.exif_rotated(orientation).unwrap_or(editor)
    } else {
        editor
    };
    missing.retain(|size| {
        wprs_media::editor::resize_dimensions_crop(
            editor.width(),
            editor.height(),
            size.width,
            size.height,
            size.crop,
        )
        .is_some()
    });
    if missing.is_empty() {
        return Ok(());
    }
    // _wp_make_subsizes: medium, large, thumbnail, medium_large first.
    let rank = |name: &str| match name {
        "medium" => 0,
        "large" => 1,
        "thumbnail" => 2,
        "medium_large" => 3,
        _ => 4,
    };
    missing.sort_by_key(|s| rank(&s.name));
    for sub in &missing {
        if let Some(saved) = editor.make_subsize(sub)? {
            if let Ok(bytes) = std::fs::read(&saved.path) {
                ctx.on_upload_written(&saved.path, &bytes);
            }
            if let Some(Value::Array(sizes)) = meta.get_mut(&Key::from_bytes(b"sizes".to_vec())) {
                sizes.insert(
                    Key::from_bytes(sub.name.as_bytes().to_vec()),
                    saved_meta(&saved),
                );
            }
            update_meta(
                ctx,
                id,
                "_wp_attachment_metadata",
                &Value::Array(meta.clone()),
            )?;
        }
    }
    update_meta(ctx, id, "_wp_attachment_metadata", &Value::Array(meta))?;
    Ok(())
}

fn saved_meta(saved: &wprs_media::editor::Saved) -> Value {
    Value::Array(assoc_value(vec![
        ("file", Value::String(saved.file.clone())),
        ("width", Value::Int(saved.width)),
        ("height", Value::Int(saved.height)),
        ("mime-type", text(saved.mime.as_bytes())),
        ("filesize", Value::Int(saved.filesize)),
    ]))
}

/// wp_create_image_subsizes( $file, $attachment_id ).
#[allow(clippy::too_many_arguments)]
fn create_image_subsizes<C: RestContext>(
    ctx: &mut C,
    id: i64,
    file: &Path,
    data: &[u8],
    size: &wprs_media::image::ImageSize,
    basedir: &Path,
    generate_sub_sizes: bool,
    extra_sizes: &[wprs_media::editor::SubSize],
) -> Result<PhpArray, RestError> {
    let mut meta = assoc_value(vec![
        ("width", Value::Int(size.width)),
        ("height", Value::Int(size.height)),
        ("file", Value::String(relative_upload_path(file, basedir))),
        ("filesize", Value::Int(data.len() as i64)),
        ("sizes", Value::Array(PhpArray::new())),
    ]);
    let mut image_meta = PhpArray::new();
    let mut orientation = 0;
    for (name, value) in wprs_media::image::default_image_meta(data, size)? {
        if name == "orientation"
            && let wprs_media::image::MetaValue::Text(o) = &value
        {
            orientation = o.trim().parse::<i64>().unwrap_or(0);
        }
        image_meta.insert(
            Key::from_bytes(name.as_bytes().to_vec()),
            match value {
                wprs_media::image::MetaValue::Text(s) => Value::String(s.into_bytes()),
                wprs_media::image::MetaValue::List(items) => crate::list(
                    items
                        .into_iter()
                        .map(|s| Value::String(s.into_bytes()))
                        .collect(),
                ),
            },
        );
    }
    meta.insert(
        Key::from_bytes(b"image_meta".to_vec()),
        Value::Array(image_meta),
    );
    let editor = wprs_media::editor::Editor::load(file, data, size.mime)?;
    // generate_sub_sizes=false: big_image_size_threshold and
    // wp_image_maybe_exif_rotate return false.
    if !generate_sub_sizes {
        orientation = 0;
    }
    let threshold = 2560;
    let mut replaced = None;
    if generate_sub_sizes && (size.width > threshold || size.height > threshold) {
        // Resize, then maybe_exif_rotate() the resized image; save -scaled.
        if let Some((saved, rotated)) = editor.scale_down(threshold, orientation)? {
            replaced = Some((saved, rotated));
        }
    } else if orientation != 0 && orientation != 1 {
        // Rotate the whole original and save it as -rotated.
        if let Some(turned) = editor.exif_rotated(orientation) {
            replaced = Some((turned.save_rotated()?, true));
        }
    }
    if let Some((saved, rotated)) = replaced {
        // _wp_image_meta_replace_original(), then orientation 1 when rotated.
        if rotated
            && let Some(Value::Array(image_meta)) =
                meta.get_mut(&Key::from_bytes(b"image_meta".to_vec()))
            && image_meta
                .get(&Key::from_bytes(b"orientation".to_vec()))
                .is_some_and(|o| o.to_bool())
        {
            image_meta.insert(Key::from_bytes(b"orientation".to_vec()), Value::Int(1));
        }
        {
            update_meta(
                ctx,
                id,
                "_wp_attached_file",
                &Value::String(relative_upload_path(&saved.path, basedir)),
            )?;
            meta.insert(Key::from_bytes(b"width".to_vec()), Value::Int(saved.width));
            meta.insert(
                Key::from_bytes(b"height".to_vec()),
                Value::Int(saved.height),
            );
            meta.insert(
                Key::from_bytes(b"file".to_vec()),
                Value::String(relative_upload_path(&saved.path, basedir)),
            );
            meta.insert(
                Key::from_bytes(b"filesize".to_vec()),
                Value::Int(saved.filesize),
            );
            meta.insert(
                Key::from_bytes(b"original_image".to_vec()),
                Value::String(
                    wprs_media::filename::basename(file.to_string_lossy().as_bytes()).to_vec(),
                ),
            );
        }
    }
    update_meta(
        ctx,
        id,
        "_wp_attachment_metadata",
        &Value::Array(meta.clone()),
    )?;
    // generate_sub_sizes=false: intermediate_image_sizes_advanced returns
    // an empty array, and _wp_make_subsizes returns the meta unchanged.
    if !generate_sub_sizes {
        return Ok(meta);
    }
    // _wp_make_subsizes: medium, large, thumbnail, medium_large first.
    let mut sizes = registered_subsizes(ctx)?;
    sizes.extend(extra_sizes.iter().cloned());
    let rank = |name: &str| match name {
        "medium" => 0,
        "large" => 1,
        "thumbnail" => 2,
        "medium_large" => 3,
        _ => 4,
    };
    sizes.sort_by_key(|s| rank(&s.name));
    // _wp_make_subsizes() loads the original and maybe_exif_rotate()s it.
    let editor = editor.exif_rotated(orientation).unwrap_or(editor);
    for sub in &sizes {
        if let Some(saved) = editor.make_subsize(sub)? {
            if let Ok(bytes) = std::fs::read(&saved.path) {
                ctx.on_upload_written(&saved.path, &bytes);
            }
            if let Some(Value::Array(existing)) = meta.get_mut(&Key::from_bytes(b"sizes".to_vec()))
            {
                existing.insert(
                    Key::from_bytes(sub.name.as_bytes().to_vec()),
                    saved_meta(&saved),
                );
            }
            update_meta(
                ctx,
                id,
                "_wp_attachment_metadata",
                &Value::Array(meta.clone()),
            )?;
        }
    }
    Ok(meta)
}

/// wp_generate_attachment_metadata( $attachment_id, $file ).
pub fn generate_attachment_metadata<C: RestContext>(
    ctx: &mut C,
    id: i64,
    file: &Path,
    mime: &str,
    basedir: &Path,
) -> Result<PhpArray, RestError> {
    generate_attachment_metadata_with_extra_sizes(ctx, id, file, mime, basedir, true, &[])
}

/// wp_generate_attachment_metadata, with the REST create route's
/// `generate_sub_sizes` filters (no sub-sizes, no big-image scaling).
pub fn generate_attachment_metadata_with<C: RestContext>(
    ctx: &mut C,
    id: i64,
    file: &Path,
    mime: &str,
    basedir: &Path,
    generate_sub_sizes: bool,
) -> Result<PhpArray, RestError> {
    generate_attachment_metadata_with_extra_sizes(
        ctx,
        id,
        file,
        mime,
        basedir,
        generate_sub_sizes,
        &[],
    )
}

/// wp_generate_attachment_metadata with additional sub-sizes (e.g.
/// `WP_Site_Icon::additional_sizes()`).
pub fn generate_attachment_metadata_with_extra_sizes<C: RestContext>(
    ctx: &mut C,
    id: i64,
    file: &Path,
    mime: &str,
    basedir: &Path,
    generate_sub_sizes: bool,
    extra_sizes: &[wprs_media::editor::SubSize],
) -> Result<PhpArray, RestError> {
    // If an `add_attachment` plugin (e.g. an image optimiser) converted or moved
    // the file on disk and updated `_wp_attached_file` / `post_mime_type`, read
    // metadata and generate subsizes from the updated file.
    let mut active_file_buf = file.to_path_buf();
    let mut active_mime = mime.to_owned();
    if let Some(rel_bytes) = meta_rows(ctx, id, "_wp_attached_file")?.into_iter().next()
        && let Ok(rel_str) = std::str::from_utf8(&rel_bytes)
        && !rel_str.trim().is_empty()
    {
        let candidate = basedir.join(rel_str.trim().trim_start_matches('/'));
        if candidate != active_file_buf && candidate.is_file() {
            active_file_buf = candidate;
            if let Some(post) = crate::posts::get_post(ctx, id)?
                && let Some(raw_mime) = wprs_query::wp_query::post_field(&post, "post_mime_type")
            {
                let updated_mime = String::from_utf8_lossy(raw_mime).into_owned();
                if !updated_mime.is_empty() {
                    active_mime = updated_mime;
                }
            }
        }
    }
    let file = active_file_buf.as_path();
    let mime = active_mime.as_str();

    let data = std::fs::read(file)
        .map_err(|e| RestError::Unsupported(format!("reading the uploaded file: {e}")))?;
    if mime.starts_with("image/") {
        if wprs_media::image::wp_is_heic_image_mime_type(mime) {
            return unsupported("HEIC metadata");
        }
        if let Some(size) = wprs_media::image::getimagesize(&data)?
            && wprs_media::image::is_displayable(&size)
        {
            return create_image_subsizes(
                ctx,
                id,
                file,
                &data,
                &size,
                basedir,
                generate_sub_sizes,
                extra_sizes,
            );
        }
    }
    if mime == "audio/mpeg"
        && file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp3"))
    {
        // wp_attachment_is( 'audio' ): wp_read_audio_metadata(). Without an
        // embedded picture there is no cover image to attach.
        for hook in ["wp_read_audio_metadata", "wp_audio_extensions"] {
            if ctx.hooks().has(hook, None, None).to_bool() {
                return unsupported(format!("{hook} callbacks"));
            }
        }
        let mut meta = PhpArray::new();
        let values = wprs_media::id3::read_audio_metadata(&data)?;
        let invalid = values.is_empty();
        for (name, value) in values {
            meta.insert(Key::from_bytes(name.as_bytes().to_vec()), php_value(value));
        }
        if let Some(cover) = wprs_media::id3::audio_cover(&data)? {
            if invalid {
                return unsupported("embedded pictures of files whose metadata cannot be saved");
            }
            attach_cover(ctx, id, file, &cover, basedir, generate_sub_sizes)?;
            // The blob of binary data is removed from the array.
            let mut image = PhpArray::new();
            image.insert(
                Key::from_bytes(b"mime".to_vec()),
                Value::String(cover.mime.as_bytes().to_vec()),
            );
            image.insert(Key::from_bytes(b"width".to_vec()), Value::Int(cover.width));
            image.insert(
                Key::from_bytes(b"height".to_vec()),
                Value::Int(cover.height),
            );
            meta.insert(Key::from_bytes(b"image".to_vec()), Value::Array(image));
        }
        return Ok(meta);
    }
    if mime == "audio/wav"
        && file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
    {
        for hook in ["wp_read_audio_metadata", "wp_audio_extensions"] {
            if ctx.hooks().has(hook, None, None).to_bool() {
                return unsupported(format!("{hook} callbacks"));
            }
        }
        let mut meta = PhpArray::new();
        for (name, value) in wprs_media::id3::read_wav_metadata(&data)? {
            meta.insert(Key::from_bytes(name.as_bytes().to_vec()), php_value(value));
        }
        return Ok(meta);
    }
    if mime == "video/mp4"
        && file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
    {
        // wp_attachment_is( 'video' ): wp_read_video_metadata(); no cover
        // image without an embedded picture.
        for hook in ["wp_read_video_metadata", "wp_video_extensions"] {
            if ctx.hooks().has(hook, None, None).to_bool() {
                return unsupported(format!("{hook} callbacks"));
            }
        }
        let mut meta = PhpArray::new();
        for (name, value) in wprs_media::id3::read_video_metadata(&data)? {
            meta.insert(Key::from_bytes(name.as_bytes().to_vec()), php_value(value));
        }
        return Ok(meta);
    }
    if mime.starts_with("video/") || mime.starts_with("audio/") {
        return unsupported("audio and video attachment metadata (getID3)");
    }
    // Without a PDF rasterizer (matching WP_Image_Editor_GD where
    // supports_mime_type('application/pdf') is false), WordPress records only
    // `filesize` in attachment metadata.
    if mime == "application/pdf"
        && ctx
            .hooks()
            .has("fallback_intermediate_image_sizes", None, None)
            .to_bool()
    {
        return unsupported("fallback_intermediate_image_sizes callbacks");
    }
    let mut meta = PhpArray::new();
    meta.insert(
        Key::from_bytes(b"filesize".to_vec()),
        Value::Int(data.len() as i64),
    );
    Ok(meta)
}

/// A getID3 value as a PHP value.
fn php_value(value: wprs_media::id3::AudioValue) -> Value {
    use wprs_media::id3::AudioValue;
    match value {
        AudioValue::Int(n) => Value::Int(n),
        AudioValue::Float(f) => Value::Float(f),
        AudioValue::Bool(b) => Value::Bool(b),
        AudioValue::Text(t) => Value::String(t.into_bytes()),
        AudioValue::Array(items) => {
            let mut array = PhpArray::new();
            for (name, value) in items {
                array.insert(Key::from_bytes(name.as_bytes().to_vec()), php_value(value));
            }
            Value::Array(array)
        }
    }
}

/// Applies `wp-admin/includes/image.php`'s `attachment_thumbnail_args` filter
/// to the cover-image attachment arguments before `wp_insert_attachment()`.
pub fn apply_attachment_thumbnail_args<C: RestContext>(
    ctx: &mut C,
    image_attachment: PhpArray,
    metadata: PhpArray,
    uploaded: PhpArray,
) -> Value {
    wprs_hooks::apply_filters(
        ctx,
        "attachment_thumbnail_args",
        Value::Array(image_attachment),
        &[Value::Array(metadata), Value::Array(uploaded)],
    )
}

/// wp_generate_attachment_metadata()'s cover for audio with an embedded
/// picture: the attachment already made for the same picture (`_cover_hash`),
/// or a new image attachment `<file>-image.<ext>` next to the uploads of
/// today, with its own metadata, as the audio's `_thumbnail_id`.
fn attach_cover<C: RestContext>(
    ctx: &mut C,
    id: i64,
    file: &Path,
    cover: &wprs_media::id3::Cover,
    basedir: &Path,
    generate_sub_sizes: bool,
) -> Result<(), RestError> {
    require_unhooked(ctx, "wp_unique_filename")?;
    for hook in UPLOAD_HOOKS {
        require_unhooked(ctx, hook)?;
    }
    let hash = wprs_php::functions::md5_hex(&cover.data);
    let prefix = ctx.table_prefix();
    // get_posts( fields ids, attachments with the cover's mime type and hash ).
    let existing = ctx.query_column(&format!(
        "SELECT p.ID FROM {prefix}posts p INNER JOIN {prefix}postmeta m ON p.ID = m.post_id \
         WHERE p.post_type = 'attachment' AND p.post_mime_type = '{}' AND p.post_status = 'inherit' \
         AND m.meta_key = '_cover_hash' AND m.meta_value = '{hash}' \
         GROUP BY p.ID ORDER BY p.post_date DESC LIMIT 1",
        cover.mime
    ))?;
    if let Some(existing) = existing.first() {
        let existing = String::from_utf8_lossy(existing)
            .parse::<i64>()
            .unwrap_or(0);
        return update_meta(ctx, id, "_thumbnail_id", &Value::Int(existing));
    }
    let ext = match cover.mime {
        "image/gif" => ".gif",
        "image/png" => ".png",
        _ => ".jpg",
    };
    let base = file
        .file_name()
        .map(|n| n.to_string_lossy().replace('.', "-"))
        .unwrap_or_default();
    let name = format!("{base}-image{ext}");
    // wp_upload_bits( $basename, '', $data ) for the current time.
    let dir = upload_dir(ctx, None)?;
    std::fs::create_dir_all(&dir.path)
        .map_err(|e| RestError::Unsupported(format!("upload directory creation failed: {e}")))?;
    let unfiltered = crate::can(ctx, b"unfiltered_html", &[])?;
    let allowed = wprs_media::mime::allowed_mime_types(unfiltered);
    let (filename, _) = wprs_media::filename::unique_filename_numbered(
        &dir.path,
        name.as_bytes(),
        &dir.basedir,
        &allowed,
        &crate::post_writes::site_locale(ctx)?,
    )?;
    let filename_text = String::from_utf8(filename.clone())
        .map_err(|_| RestError::Unsupported("non-UTF-8 upload file names".into()))?;
    let new_file = PathBuf::from(format!("{}/{filename_text}", dir.path.display()));
    std::fs::write(&new_file, &cover.data)
        .map_err(|e| RestError::Unsupported(format!("upload move failed: {e}")))?;
    ctx.on_upload_written(&new_file, &cover.data);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&dir.path)
            .map(|m| m.permissions().mode())
            .unwrap_or(0o755)
            & 0o666;
        let _ = std::fs::set_permissions(&new_file, std::fs::Permissions::from_mode(mode));
    }
    let mut image_attachment = PhpArray::new();
    image_attachment.insert(
        Key::from_bytes(b"post_mime_type".to_vec()),
        Value::String(cover.mime.as_bytes().to_vec()),
    );
    image_attachment.insert(
        Key::from_bytes(b"post_type".to_vec()),
        Value::String(b"attachment".to_vec()),
    );
    image_attachment.insert(
        Key::from_bytes(b"post_content".to_vec()),
        Value::String(Vec::new()),
    );
    let mut uploaded = PhpArray::new();
    uploaded.insert(
        Key::from_bytes(b"file".to_vec()),
        Value::String(new_file.to_string_lossy().as_bytes().to_vec()),
    );
    uploaded.insert(
        Key::from_bytes(b"url".to_vec()),
        Value::String(
            format!("{}/{filename_text}", String::from_utf8_lossy(&dir.url)).into_bytes(),
        ),
    );
    uploaded.insert(
        Key::from_bytes(b"type".to_vec()),
        Value::String(cover.mime.as_bytes().to_vec()),
    );
    let filtered_args =
        apply_attachment_thumbnail_args(ctx, image_attachment, PhpArray::new(), uploaded);
    let mut fields = AttachmentFields::default();
    let mut effective_mime = cover.mime.to_string();
    if let Value::Array(arr) = filtered_args {
        if let Some(v) = arr.get(&Key::from_bytes(b"post_title".to_vec())) {
            fields.title = Some(v.to_string_bytes());
        }
        if let Some(v) = arr.get(&Key::from_bytes(b"post_content".to_vec())) {
            let b = v.to_string_bytes();
            if !b.is_empty() {
                fields.content = Some(b);
            }
        }
        if let Some(v) = arr.get(&Key::from_bytes(b"post_mime_type".to_vec())) {
            let b = v.to_string_bytes();
            if !b.is_empty() {
                effective_mime = String::from_utf8_lossy(&b).into_owned();
            }
        }
    }
    let sub_id =
        insert_attachment_post(ctx, &fields, &effective_mime, b"", &new_file, &dir.basedir)?;
    // wp_insert_post: an empty guid becomes the permalink.
    let Some(row) = wprs_feeds::permalinks::post_row(ctx, sub_id)? else {
        return unsupported("cover attachments that vanish after insert");
    };
    let guid = wprs_feeds::permalinks::get_permalink(ctx, &row)?;
    ctx.update_rows(
        "posts",
        &[("guid", Field::Text(guid))],
        &[("ID", Field::Int(sub_id))],
    )
    .map_err(model_error)?;
    update_meta(
        ctx,
        sub_id,
        "_cover_hash",
        &Value::String(hash.into_bytes()),
    )?;
    let attach_data = generate_attachment_metadata_with(
        ctx,
        sub_id,
        &new_file,
        cover.mime,
        basedir,
        generate_sub_sizes,
    )?;
    update_attachment_metadata(ctx, sub_id, attach_data)?;
    update_meta(ctx, id, "_thumbnail_id", &Value::Int(sub_id))
}

/// wp_update_attachment_metadata.
pub fn update_attachment_metadata<C: RestContext>(
    ctx: &mut C,
    id: i64,
    meta: PhpArray,
) -> Result<(), RestError> {
    if meta.is_empty() {
        return delete_meta(ctx, id, "_wp_attachment_metadata");
    }
    update_meta(ctx, id, "_wp_attachment_metadata", &Value::Array(meta))
}

/// wp-includes/media.php::wp_maybe_generate_attachment_metadata( $attachment ).
/// Returns `true` when metadata was generated and saved.
pub fn wp_maybe_generate_attachment_metadata<
    C: RestContext + wprs_options::transients::TransientContext,
>(
    ctx: &mut C,
    attachment_id: i64,
) -> Result<bool, RestError> {
    if attachment_id <= 0 {
        return Ok(false);
    }
    let Some(file) = get_attached_file(ctx, attachment_id)? else {
        return Ok(false);
    };
    // Check both wp_get_attachment_metadata and array_key_exists('_wp_attachment_metadata', get_post_meta($id)).
    // If any `_wp_attachment_metadata` row exists (even empty), WordPress skips regeneration.
    let existing_meta = meta_rows(ctx, attachment_id, "_wp_attachment_metadata")?;
    if !existing_meta.is_empty() || !file.exists() {
        return Ok(false);
    }
    let lock = format!("wp_generating_att_{attachment_id}");
    if wprs_options::transients::get(ctx, &lock)?.to_bool() {
        return Ok(false);
    }
    let file_str = file.to_string_lossy().into_owned();
    wprs_options::transients::set(
        ctx,
        &lock,
        Value::String(file_str.into_bytes()),
        &Value::Int(0),
    )?;
    let prefix = ctx.table_prefix();
    let mime = ctx
        .query_column(&format!(
            "SELECT post_mime_type FROM {prefix}posts WHERE ID = {attachment_id} LIMIT 1"
        ))?
        .into_iter()
        .next()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let Some(basedir) = ctx.uploads_basedir() else {
        let _ = wprs_options::transients::delete(ctx, &lock);
        return unsupported("uploads without a configured content directory");
    };
    let generated = generate_attachment_metadata(ctx, attachment_id, &file, &mime, &basedir);
    let result = match generated {
        Ok(meta) => {
            update_attachment_metadata(ctx, attachment_id, meta)?;
            Ok(true)
        }
        Err(e) => Err(e),
    };
    let _ = wprs_options::transients::delete(ctx, &lock);
    result
}

fn error(code: &'static str, message: &'static str, status: u16) -> Outcome {
    Ok(Err(RestErrorResponse {
        code,
        message,
        status,
    }))
}

/// The text value of a `title`/`caption`/`description` argument: a string,
/// or the `raw` member of an object.
pub(crate) fn rich_text(
    args: &PhpArray,
    name: &str,
    title: bool,
) -> Result<Option<Vec<u8>>, RestError> {
    match param(args, name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(Value::Array(value)) => match value.get(&Key::from_bytes(b"raw".to_vec())) {
            Some(Value::String(raw)) if title && (raw.is_empty() || raw == b"0") => Ok(None),
            Some(Value::String(raw)) => Ok(Some(raw.clone())),
            None => Ok(None),
            Some(_) => unsupported(format!("REST {name}.raw outside strings")),
        },
        Some(_) => unsupported(format!("REST attachment {name} outside strings")),
    }
}

pub(crate) fn post_arg(args: &PhpArray) -> Result<Option<i64>, RestError> {
    match param(args, "post") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Int(id)) => Ok(Some(*id)),
        Some(Value::String(s))
            if !s.is_empty() && s.len() < 18 && s.iter().all(u8::is_ascii_digit) =>
        {
            Ok(Some(Value::String(s.clone()).to_int()))
        }
        Some(_) => unsupported("REST attachment post outside integers"),
    }
}

/// sanitize_text_field() for an attachment's `alt_text` argument.
pub(crate) fn sanitize_alt_text<C: RestContext>(
    ctx: &mut C,
    raw: &[u8],
) -> Result<Vec<u8>, RestError> {
    match wprs_formatting::text::sanitize_text_field(ctx, text(raw)) {
        Ok(Value::String(cleaned)) => Ok(cleaned),
        Ok(_) => unsupported("non-string sanitize_text_field results"),
        Err(error) => unsupported(format!("sanitize_text_field: {error:?}")),
    }
}

/// Registered attachment create arguments outside the ported subset refuse;
/// unregistered arguments (such as Gutenberg's `type`) are ignored as PHP does.
pub(crate) fn check_supported_args(args: &PhpArray) -> Result<(), RestError> {
    for (key, _) in args.iter() {
        let Key::String(name) = key else {
            return unsupported("numeric REST attachment arguments");
        };
        if matches!(
            name.as_slice(),
            b"author"
                | b"comment_status"
                | b"date"
                | b"date_gmt"
                | b"featured_media"
                | b"meta"
                | b"ping_status"
                | b"slug"
                | b"status"
                | b"template"
                | b"id"
                | b"sticky"
        ) {
            return unsupported(format!(
                "REST attachment argument {}",
                String::from_utf8_lossy(name)
            ));
        }
    }
    if let Some(alt) = param(args, "alt_text")
        && !matches!(alt, Value::String(_) | Value::Null)
    {
        return unsupported("non-string alt text");
    }
    post_arg(args)?;
    // convert_format=false makes image_editor_output_format return an empty
    // array; the default mapping converts no type wprs accepts (HEIC is
    // refused), so it changes nothing here.
    flag_arg(args, "convert_format")?;
    flag_arg(args, "generate_sub_sizes")?;
    Ok(())
}

/// A boolean create argument with `'default' => true`: rest_is_boolean
/// values sanitized by rest_sanitize_boolean. Other values (a
/// rest_invalid_param error) are refused.
pub(crate) fn flag_arg(args: &PhpArray, name: &str) -> Result<bool, RestError> {
    match param(args, name) {
        None => Ok(true),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::Int(n)) if *n == 0 || *n == 1 => Ok(*n == 1),
        Some(Value::String(s)) => match s.to_ascii_lowercase().as_slice() {
            b"true" | b"1" => Ok(true),
            b"false" | b"0" => Ok(false),
            _ => unsupported(format!("invalid boolean REST attachment argument {name}")),
        },
        Some(_) => unsupported(format!("invalid boolean REST attachment argument {name}")),
    }
}

/// simple_text() that also accepts valid UTF-8 beyond ASCII, which
/// sanitize_text_field() keeps (its whitespace rules are ASCII-only).
pub fn simple_utf8_text(s: &[u8]) -> bool {
    std::str::from_utf8(s).is_ok_and(|text| {
        let ascii: Vec<u8> = text.bytes().filter(u8::is_ascii).collect();
        ascii.iter().all(|b| b.is_ascii_graphic() || *b == b' ')
            && !s.contains(&b'<')
            && !s.contains(&b'%')
            && !s.windows(2).any(|w| w == b"  ")
            && !s.starts_with(b" ")
            && !s.ends_with(b" ")
    })
}

/// Text that sanitize_text_field leaves unchanged.
pub fn simple_text(s: &[u8]) -> bool {
    s.iter().all(|b| b.is_ascii_graphic() || *b == b' ')
        && !s.contains(&b'<')
        && !s.contains(&b'%')
        && !s.windows(2).any(|w| w == b"  ")
        && !s.starts_with(b" ")
        && !s.ends_with(b" ")
}

/// The request headers a raw-body upload reads.
pub struct RawUpload<'a> {
    pub body: &'a [u8],
    pub content_type: Option<&'a [u8]>,
    pub disposition: Option<Vec<u8>>,
    pub md5: Option<Vec<u8>>,
}

/// WP_REST_Attachments_Controller::create_item without `url`,
/// `generate_sub_sizes` or `convert_format`.
pub(crate) fn create<C: RestContext + 'static>(
    ctx: &mut C,
    args: &PhpArray,
    raw: RawUpload<'_>,
    file: Option<&UploadedFile>,
) -> Outcome {
    check_supported_args(args)?;
    let post = post_arg(args)?;
    let mut time = None;
    if let Some(post) = post.filter(|id| *id != 0)
        && let Some(parent) = posts::get_post(ctx, post)?
    {
        let ty = field(&parent, "post_type");
        if ty == b"revision" || ty == b"attachment" {
            return error("rest_invalid_param", "Invalid parent type.", 400);
        }
        let date = field(&parent, "post_date");
        if ty != b"page" && Value::String(date.get(..4).unwrap_or_default().to_vec()).to_int() > 0 {
            time = Some(date);
        }
    }
    if let Some(Value::String(raw_url)) = param(args, "url") {
        let url = match wprs_formatting::url::esc_url_raw(
            ctx,
            Value::String(raw_url.clone()),
            Value::Null,
        )
        .map_err(|e| RestError::Unsupported(e.0.to_string()))?
        {
            Value::String(url) => url,
            _ => Vec::new(),
        };
        if !url.is_empty() && url != b"0" {
            return create_from_url(ctx, &url);
        }
    }
    let (handled, multipart) = match receive_upload(ctx, &raw, file, time.as_deref(), None)? {
        Ok(received) => received,
        Err(error) => return Ok(Err(error)),
    };
    let stored_name =
        wprs_media::filename::basename(handled.file.to_string_lossy().as_bytes()).to_vec();
    let mut fields = AttachmentFields {
        title: rich_text(args, "title", true)?,
        excerpt: rich_text(args, "caption", false)?,
        content: rich_text(args, "description", false)?,
        parent: post,
    };
    // Image EXIF/IPTC data for the title and caption defaults.
    let (meta_title, meta_caption) = upload_meta_defaults(&handled.file)?;
    let empty = |v: &Option<Vec<u8>>| v.as_ref().is_none_or(|t| t.is_empty() || t == b"0");
    if empty(&fields.title)
        && let Some(title) = meta_title
    {
        fields.title = Some(title);
    }
    if empty(&fields.excerpt)
        && let Some(caption) = meta_caption
    {
        fields.excerpt = Some(caption);
    }
    if fields
        .title
        .as_ref()
        .is_none_or(|t| t.is_empty() || t == b"0")
    {
        fields.title = None;
        if multipart
            && let Some(file) = file
            && let Some(dot) = file.name.iter().rposition(|b| *b == b'.')
        {
            let stem = file.name[..dot].to_vec();
            if !stem.is_empty() && stem != b"0" {
                fields.title = Some(stem);
            }
        }
    }
    if fields.title.is_none() {
        // preg_replace( '/\.[^.]+$/', '', wp_basename( $file ) ).
        let mut stem = stored_name.clone();
        if let Some(dot) = stem.iter().rposition(|b| *b == b'.')
            && dot + 1 < stem.len()
        {
            stem.truncate(dot);
        }
        fields.title = Some(stem);
    }
    let id = insert_attachment_post(
        ctx,
        &fields,
        handled.mime,
        &handled.url,
        &handled.file,
        &handled.dir.basedir,
    )?;
    if let Some(Value::String(alt)) = param(args, "alt_text") {
        let cleaned = sanitize_alt_text(ctx, alt)?;
        update_meta(ctx, id, "_wp_attachment_image_alt", &Value::String(cleaned))?;
    }
    let meta = generate_attachment_metadata_with(
        ctx,
        id,
        &handled.file,
        handled.mime,
        &handled.dir.basedir,
        flag_arg(args, "generate_sub_sizes")?,
    )?;
    update_attachment_metadata(ctx, id, meta)?;
    let mut response = posts::written_response(ctx, &posts::ATTACHMENT, id)?;
    response.status = 201;
    response.header("X-WP-Upload-Attachment-ID", id.to_string(), true);
    response.header(
        "Location",
        String::from_utf8_lossy(&crate::url::rest_url(
            ctx,
            format!("wp/v2/media/{id}").as_bytes(),
        )?)
        .into_owned(),
        true,
    );
    Ok(Ok(response))
}

/// WP_REST_Attachments_Controller::create_item_from_url: validates the path
/// filename and image MIME type, then returns `http_request_not_executed` when
/// external HTTP is blocked; outbound requests refuse until HTTP is ported.
fn create_from_url<C: RestContext>(ctx: &mut C, url: &[u8]) -> Outcome {
    if !crate::can(ctx, b"upload_files", &[])? {
        return error(
            "rest_cannot_create",
            "Sorry, you are not allowed to upload media on this site.",
            crate::auth_required_code(ctx),
        );
    }
    // PHP_URL_PATH = 5.
    let path = match wprs_formatting::url_parse::wp_parse_url(url, 5) {
        Value::String(p) => p,
        _ => Vec::new(),
    };
    let trimmed = match path.iter().rposition(|b| *b != b'/') {
        Some(end) => &path[..=end],
        None => b"",
    };
    let filename = trimmed.rsplit(|b| *b == b'/').next().unwrap_or_default();
    if filename.is_empty() {
        return error(
            "rest_invalid_url",
            "Could not determine a filename from the provided URL.",
            400,
        );
    }
    require_unhooked(ctx, "upload_mimes")?;
    let unfiltered = crate::can(ctx, b"unfiltered_html", &[])?;
    let allowed = wprs_media::mime::allowed_mime_types(unfiltered);
    let is_image = wprs_media::mime::check_filetype(filename, &allowed)
        .is_some_and(|(_, mime)| mime.starts_with("image/"));
    if !is_image {
        return error(
            "rest_invalid_url",
            "The provided URL does not point to a supported image file.",
            400,
        );
    }
    for hook in [
        "wp_max_upload_size",
        "pre_http_request",
        "http_request_args",
        "http_api_debug",
        "download_url_error_max_body_size",
    ] {
        require_unhooked(ctx, hook)?;
    }
    if ctx.block_external_http() && crate::url_details::block_request(ctx, url)? {
        let mut message = b"User has blocked requests through HTTP to the URL: ".to_vec();
        message.extend_from_slice(url);
        message.push(b'.');
        let mut response = RestResponse::new(assoc(vec![
            ("code", text(b"http_request_not_executed")),
            ("message", Value::String(message)),
            ("data", Value::Null),
        ]));
        response.status = 500;
        return Ok(Ok(response));
    }
    unsupported("outbound HTTP requests")
}

/// validate_callback for the `url` argument on POST /wp/v2/media.
fn validate_create_params<C: RestContext>(
    ctx: &mut C,
    args: &PhpArray,
) -> Result<Option<RestResponse>, RestError> {
    let Some(url) = param(args, "url") else {
        return Ok(None);
    };
    if matches!(url, Value::Null) {
        return Ok(None);
    }
    if !matches!(url, Value::String(_)) {
        let message = b"url is not of type string.";
        let mut response = RestResponse::new(assoc(vec![
            ("code", text(b"rest_invalid_param")),
            ("message", text(b"Invalid parameter(s): url")),
            (
                "data",
                assoc(vec![
                    ("status", Value::Int(400)),
                    ("params", assoc(vec![("url", text(message))])),
                    (
                        "details",
                        assoc(vec![(
                            "url",
                            assoc(vec![
                                ("code", text(b"rest_invalid_type")),
                                ("message", text(message)),
                                ("data", assoc(vec![("param", text(b"url"))])),
                            ]),
                        )]),
                    ),
                ]),
            ),
        ]));
        response.status = 400;
        return Ok(Some(response));
    }
    if crate::url_details::wp_http_validate_url(ctx, url)?.is_none() {
        let message = b"Invalid URL. Provide a valid, publicly reachable HTTP or HTTPS image URL.";
        let mut response = RestResponse::new(assoc(vec![
            ("code", text(b"rest_invalid_param")),
            ("message", text(b"Invalid parameter(s): url")),
            (
                "data",
                assoc(vec![
                    ("status", Value::Int(400)),
                    ("params", assoc(vec![("url", text(message))])),
                    (
                        "details",
                        assoc(vec![(
                            "url",
                            assoc(vec![
                                ("code", text(b"rest_invalid_url")),
                                ("message", text(message)),
                                ("data", assoc(vec![("status", Value::Int(400))])),
                            ]),
                        )]),
                    ),
                ]),
            ),
        ]));
        response.status = 400;
        return Ok(Some(response));
    }
    Ok(None)
}

/// upload_from_file / upload_from_data: the uploaded or raw-body file moved
/// into the uploads directory, and whether it came from a multipart form.
pub(crate) fn receive_upload<C: RestContext>(
    ctx: &mut C,
    raw: &RawUpload<'_>,
    file: Option<&UploadedFile>,
    time: Option<&[u8]>,
    target: Option<&SideloadTarget>,
) -> Result<Result<(Handled, bool), RestErrorResponse>, RestError> {
    let (name, data, multipart) = match file {
        Some(file) => (file.name.clone(), file.data.clone(), true),
        None => {
            if raw.body.is_empty() {
                return Ok(Err(error_response(
                    "rest_upload_no_data",
                    "No data supplied.",
                    400,
                )));
            }
            if raw.content_type.is_none_or(|t| t.is_empty()) {
                return Ok(Err(error_response(
                    "rest_upload_no_content_type",
                    "No Content-Type supplied.",
                    400,
                )));
            }
            let Some(disposition) = raw
                .disposition
                .clone()
                .filter(|d| !d.is_empty() && d != b"0")
            else {
                return Ok(Err(error_response(
                    "rest_upload_no_content_disposition",
                    "No Content-Disposition supplied.",
                    400,
                )));
            };
            let filename = filename_from_disposition(&[disposition]);
            let Some(filename) = filename.filter(|f| !f.is_empty() && f != b"0") else {
                return Ok(Err(error_response(
                    "rest_upload_invalid_disposition",
                    "Invalid Content-Disposition supplied. Content-Disposition needs to be formatted as `attachment; filename=\"image.png\"` or similar.",
                    400,
                )));
            };
            (filename, raw.body.to_vec(), false)
        }
    };
    // WordPress trims the header and compares it with the lowercase hex digest
    // of the file itself, even when the file arrived in a multipart form.
    if let Some(expected) = raw.md5.as_deref()
        && wprs_php::functions::trim_default(expected)
            != wprs_php::functions::md5_hex(&data).as_bytes()
    {
        return Ok(Err(error_response(
            "rest_upload_hash_mismatch",
            "Content hash did not match expected.",
            412,
        )));
    }
    let handled = match handle_upload(ctx, &name, &data, time, target)? {
        Ok(handled) => handled,
        Err(message) => {
            return Ok(Err(error_response(
                if multipart {
                    "rest_upload_unknown_error"
                } else {
                    "rest_upload_sideload_error"
                },
                message,
                500,
            )));
        }
    };
    Ok(Ok((handled, multipart)))
}

fn error_response(code: &'static str, message: &'static str, status: u16) -> RestErrorResponse {
    RestErrorResponse {
        code,
        message,
        status,
    }
}

/// WP_REST_Attachments_Controller::create_item_permissions_check.
pub(crate) fn create_permission<C: RestContext>(
    ctx: &mut C,
    args: &PhpArray,
    upload_type: Option<&[u8]>,
) -> Result<Result<(), RestErrorResponse>, RestError> {
    for name in ["id", "author", "sticky"] {
        if param(args, name).is_some() {
            return unsupported(format!("REST attachment create argument {name}"));
        }
    }
    if let Err(error) = posts::create_permission(ctx, &posts::ATTACHMENT)? {
        return Ok(Err(error));
    }
    if !crate::can(ctx, b"upload_files", &[])? {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_create",
            message: "Sorry, you are not allowed to upload media on this site.",
            status: 400,
        }));
    }
    if let Some(post) = post_arg(args)?.filter(|id| *id != 0)
        && !crate::can(ctx, b"edit_post", &[Value::Int(post)])?
    {
        return Ok(Err(RestErrorResponse {
            code: "rest_cannot_edit",
            message: "Sorry, you are not allowed to upload media to this post.",
            status: crate::auth_required_code(ctx),
        }));
    }
    require_unhooked(ctx, "wp_prevent_unsupported_mime_type_uploads")?;
    // When the client generates the sub-sizes, the server-side image editor
    // support check is skipped.
    let client_processing =
        crate::index::client_side_media_processing(ctx)? && !flag_arg(args, "generate_sub_sizes")?;
    if !client_processing
        && let Some(mime) = upload_type
        && mime.starts_with(b"image/")
        && !matches!(
            mime,
            b"image/svg+xml"
                | b"image/heic"
                | b"image/heif"
                | b"image/jpeg"
                | b"image/png"
                | b"image/gif"
                | b"image/webp"
        )
    {
        return unsupported("wp_image_editor_supports for other image types");
    }
    check_supported_args(args)?;
    Ok(Ok(()))
}

/// The slug subset that sanitize_title() returns unchanged.
fn plain_slug(slug: &[u8]) -> bool {
    slug.iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        && slug.len() <= 200
}

const UPDATE_HOOKS: &[&str] = &[
    "rest_pre_insert_attachment",
    "rest_insert_attachment",
    "rest_after_insert_attachment",
    "wp_insert_post_empty_content",
    "wp_insert_post_parent",
    "wp_insert_attachment_data",
    "pre_post_update",
    "edit_attachment",
    "attachment_updated",
    "save_post",
    "save_post_attachment",
    "wp_insert_post",
    "wp_after_insert_post",
    "pre_wp_unique_post_slug",
    "wp_unique_post_slug",
    "wp_unique_post_slug_is_bad_attachment_slug",
    "sanitize_title",
    "wp_insert_post_data",
];

/// The registered arguments an attachment update refuses; unregistered
/// arguments are ignored as PHP does.
fn check_update_args(args: &PhpArray) -> Result<(), RestError> {
    for (key, _) in args.iter() {
        let Key::String(name) = key else {
            return unsupported("numeric REST attachment arguments");
        };
        if matches!(
            name.as_slice(),
            b"author"
                | b"comment_status"
                | b"date"
                | b"date_gmt"
                | b"featured_media"
                | b"meta"
                | b"ping_status"
                | b"status"
                | b"template"
                | b"sticky"
        ) {
            return unsupported(format!(
                "REST attachment update argument {}",
                String::from_utf8_lossy(name)
            ));
        }
    }
    if let Some(alt) = param(args, "alt_text")
        && !matches!(alt, Value::String(_) | Value::Null)
    {
        return unsupported("non-string alt text");
    }
    if let Some(slug) = param(args, "slug")
        && !matches!(slug, Value::String(s) if plain_slug(s))
    {
        return unsupported("REST attachment slugs outside the lowercase ASCII subset");
    }
    post_arg(args)?;
    Ok(())
}

/// WP_REST_Attachments_Controller::update_item: the posts controller's
/// update (wp_update_post -> wp_insert_attachment -> wp_insert_post), the
/// attachment_updated callbacks, then the alt text.
pub(crate) fn update<C: RestContext + 'static>(
    ctx: &mut C,
    matched: &crate::Matched,
    args: &PhpArray,
) -> Outcome {
    check_update_args(args)?;
    let id = Value::String(matched.param("id").unwrap_or_default().to_vec()).to_int();
    let post = post_arg(args)?;
    if let Some(parent) = post.filter(|p| *p != 0)
        && let Some(parent) = posts::get_post(ctx, parent)?
    {
        let ty = field(&parent, "post_type");
        if ty == b"revision" || ty == b"attachment" {
            return error("rest_invalid_param", "Invalid parent type.", 400);
        }
    }
    for hook in UPDATE_HOOKS {
        require_unhooked(ctx, hook)?;
    }
    let before = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
    if field(&before, "post_status") != b"inherit" {
        return unsupported("REST updates of attachments outside the inherit status");
    }
    let mut title = field(&before, "post_title");
    if let Some(value) = rich_text(args, "title", true)? {
        title = value;
    }
    let mut excerpt = field(&before, "post_excerpt");
    if let Some(value) = rich_text(args, "caption", false)? {
        excerpt = value;
    }
    let mut content = field(&before, "post_content");
    if let Some(value) = rich_text(args, "description", false)? {
        content = value;
    }
    let mut parent = Value::String(field(&before, "post_parent")).to_int();
    if let Some(value) = post {
        parent = value;
    }
    let mut slug = field(&before, "post_name");
    if let Some(Value::String(value)) = param(args, "slug") {
        slug = value.clone();
    }
    update_attachment_post(ctx, id, &before, title, excerpt, content, parent, slug)?;
    if let Some(Value::String(alt)) = param(args, "alt_text") {
        let cleaned = sanitize_alt_text(ctx, alt)?;
        update_meta(ctx, id, "_wp_attachment_image_alt", &Value::String(cleaned))?;
    }
    posts::written_response(ctx, &posts::ATTACHMENT, id).map(Ok)
}

/// wp_update_post() of an existing inherit-status attachment: the save
/// filters, the parent loop check, the slug, post_modified and
/// wp_check_for_changed_slugs. `slug` is the post_name to keep (empty to
/// derive one from the title).
#[allow(clippy::too_many_arguments)]
pub fn update_attachment_post<C: RestContext>(
    ctx: &mut C,
    id: i64,
    before: &Row,
    title: Vec<u8>,
    excerpt: Vec<u8>,
    content: Vec<u8>,
    parent: i64,
    slug: Vec<u8>,
) -> Result<(), RestError> {
    update_attachment_post_with(ctx, id, before, title, excerpt, content, parent, slug, &[])
}

/// update_attachment_post() with new values for other stored columns
/// (post_author, comment_status, ping_status).
#[allow(clippy::too_many_arguments)]
pub fn update_attachment_post_with<C: RestContext>(
    ctx: &mut C,
    id: i64,
    before: &Row,
    title: Vec<u8>,
    excerpt: Vec<u8>,
    content: Vec<u8>,
    mut parent: i64,
    mut slug: Vec<u8>,
    overrides: &[(&str, Vec<u8>)],
) -> Result<(), RestError> {
    let title = sanitize_saved_text("title", &title);
    let content = sanitize_saved_text("content", &content);
    let excerpt = sanitize_saved_text("excerpt", &excerpt);
    if !crate::can(ctx, b"unfiltered_html", &[])? {
        let inert = |value: &[u8]| {
            !value
                .iter()
                .any(|b| matches!(b, b'<' | b'>' | b'&' | b'\\' | 0))
        };
        if !(inert(&title) && inert(&content) && inert(&excerpt)) {
            return unsupported("attachment writes without unfiltered_html (kses save filters)");
        }
    }
    // wp_check_post_hierarchy_for_loops: a post cannot be its own parent.
    if parent == id {
        parent = 0;
    }
    if parent != 0
        && !ctx
            .query_column(&format!(
                "SELECT ID FROM {}posts WHERE ID = {parent} AND post_parent = {id} LIMIT 1",
                ctx.table_prefix()
            ))?
            .is_empty()
    {
        return unsupported("attachment parents that form a loop");
    }
    if slug.is_empty() {
        slug = title_slug(ctx, &title, b"")?;
    } else if !plain_slug(&slug) {
        return unsupported("stored attachment slugs outside the lowercase ASCII subset");
    }
    if !slug.is_empty() {
        slug = unique_attachment_slug(ctx, slug, id)?;
    }
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let modified = site_time(ctx, now)?;
    let modified_gmt = wprs_php::date::gmdate_mysql(now).into_bytes();
    let mut row: Vec<(&str, Field)> = Vec::new();
    for name in [
        "post_author",
        "post_date",
        "post_date_gmt",
        "post_content_filtered",
        "post_status",
        "post_type",
        "comment_status",
        "ping_status",
        "post_password",
        "to_ping",
        "pinged",
        "menu_order",
        "post_mime_type",
        "guid",
    ] {
        let value = match overrides.iter().find(|(n, _)| *n == name) {
            Some((_, value)) => value.clone(),
            None => field(before, name),
        };
        row.push((
            name,
            if matches!(name, "post_author" | "menu_order") {
                Field::Int(Value::String(value).to_int())
            } else {
                Field::Text(value)
            },
        ));
    }
    if field(before, "post_date_gmt") == b"0000-00-00 00:00:00" {
        return unsupported("attachments with a zero GMT date");
    }
    if !field(before, "to_ping").is_empty() {
        return unsupported("attachments with trackback URLs to ping");
    }
    row.extend([
        ("post_title", Field::Text(title.clone())),
        ("post_content", Field::Text(content)),
        ("post_excerpt", Field::Text(excerpt)),
        ("post_name", Field::Text(slug.clone())),
        ("post_modified", Field::Text(modified)),
        ("post_modified_gmt", Field::Text(modified_gmt)),
        ("post_parent", Field::Int(parent)),
    ]);
    ctx.update_rows("posts", &row, &[("ID", Field::Int(id))])
        .map_err(model_error)?;
    if slug.is_empty() {
        let slug = title_slug(ctx, &title, id.to_string().as_bytes())?;
        let slug = unique_attachment_slug(ctx, slug, id)?;
        ctx.update_rows(
            "posts",
            &[("post_name", Field::Text(slug))],
            &[("ID", Field::Int(id))],
        )
        .map_err(model_error)?;
    }
    wprs_hooks::do_action(ctx, "edit_attachment", &[Value::Int(id)]);
    let after = posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
    let before_val = wprs_query::post_functions::wp_post_value(before);
    let after_val = wprs_query::post_functions::wp_post_value(&after);
    wprs_hooks::do_action(
        ctx,
        "attachment_updated",
        &[Value::Int(id), after_val, before_val],
    );
    // attachment_updated: wp_check_for_changed_slugs (dates are unchanged).
    let (new, old) = (field(&after, "post_name"), field(before, "post_name"));
    if new != old {
        meta_hooks(ctx, "_wp_old_slug")?;
        let old_slugs = meta_rows(ctx, id, "_wp_old_slug")?;
        if !old.is_empty() && !old_slugs.contains(&old) {
            ctx.insert_row(
                "postmeta",
                &[
                    ("post_id", Field::Int(id)),
                    ("meta_key", Field::text("_wp_old_slug")),
                    ("meta_value", Field::Text(old.clone())),
                ],
            )
            .map_err(model_error)?;
        }
        if old_slugs.contains(&new) {
            let prefix = ctx.table_prefix();
            ctx.query_column(&format!(
                "DELETE FROM {prefix}postmeta WHERE post_id = {id} AND meta_key = '_wp_old_slug' AND meta_value = {}",
                quoted(&new)
            ))?;
        }
    }
    Ok(())
}

/// wp_delete_attachment( $id, true ): the branches this port refuses.
fn delete_attachment_checks<C: RestContext>(ctx: &mut C, id: i64) -> Result<(), RestError> {
    for hook in [
        "wp_get_object_terms",
        "get_object_terms",
        "wp_get_object_terms_args",
        "update_term_count",
        "update_post_term_count_statuses",
        "edit_term_taxonomy",
        "edited_term_taxonomy",
    ] {
        require_unhooked(ctx, hook)?;
    }
    let prefix = ctx.table_prefix();
    if !ctx
        .query_column(&format!(
            "SELECT tr.object_id FROM {prefix}term_relationships AS tr INNER JOIN {prefix}term_taxonomy AS tt ON tt.term_taxonomy_id = tr.term_taxonomy_id WHERE tr.object_id = {id} AND tt.taxonomy NOT IN ('category', 'post_tag') LIMIT 1"
        ))?
        .is_empty()
    {
        return unsupported("deleting attachments with non-core terms");
    }
    crate::term_writes::delete_post_menu_items_check(ctx, id)
}

fn deletion_header_image<C: RestContext>(ctx: &mut C) -> Result<Value, RestError> {
    use wprs_theme::classic::{mods::get_theme_mod, supports::get_theme_support};

    let default = get_theme_support(ctx, "custom-header", &[text(b"default-image")]);
    let header = get_theme_mod(ctx, "header_image", default)?;
    if let Value::String(url) = &header {
        match url.as_slice() {
            b"remove-header" => return Ok(Value::Bool(false)),
            b"random-default-image" | b"random-uploaded-image" => {
                return unsupported("deleting attachments with a random header image");
            }
            _ => {}
        }
    }
    let header = wprs_hooks::apply_filters(ctx, "get_header_image", header, &[]);
    wprs_theme::classic::take_hook_error(ctx)?;
    let Value::String(url) = header else {
        return Ok(Value::Bool(false));
    };
    let url = wprs_formatting::protocols::trim(&url);
    // set_url_scheme() uses HTTP in the server's plain-HTTP request context.
    let scheme_end = url
        .iter()
        .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .filter(|at| *at > 0 && url[*at..].starts_with(b"://"));
    let url = if url.starts_with(b"//") {
        [b"http:".as_slice(), url].concat()
    } else if let Some(at) = scheme_end {
        [b"http".as_slice(), &url[at..]].concat()
    } else {
        url.to_vec()
    };
    let url = wprs_hooks::apply_filters(
        ctx,
        "set_url_scheme",
        Value::String(url),
        &[text(b"http"), Value::Null],
    );
    let header = wprs_formatting::url::sanitize_url(ctx, url, Value::Null)
        .map_err(|error| RestError::Unsupported(error.to_string()))?;
    wprs_theme::classic::take_hook_error(ctx)?;
    Ok(header)
}

/// theme.php::_delete_attachment_theme_mod(), run before the attachment row
/// and metadata disappear.
fn delete_attachment_theme_mods<C: RestContext>(ctx: &mut C, id: i64) -> Result<(), RestError> {
    use wprs_theme::classic::{
        mods::{get_theme_mod, remove_theme_mod},
        supports::get_theme_support,
    };

    let header = deletion_header_image(ctx)?;
    let default = get_theme_support(ctx, "custom-background", &[text(b"default-image")]);
    let background = get_theme_mod(ctx, "background_image", default)?;
    let custom_logo = get_theme_mod(ctx, "custom_logo", Value::Bool(false))?.to_int();
    let site_logo = wprs_options::get(ctx, "site_logo", None)?.to_int();
    let url = if header.to_bool() || background.to_bool() {
        wprs_theme::attachment::wp_get_attachment_url(ctx, id)?.map(Value::String)
    } else {
        None
    };

    if custom_logo != 0 && custom_logo == id {
        remove_theme_mod(ctx, "custom_logo")?;
        remove_theme_mod(ctx, "header_text")?;
    }
    if site_logo != 0 && site_logo == id {
        wprs_options::delete(ctx, "site_logo")?;
    }
    if header.to_bool() && url.as_ref() == Some(&header) {
        remove_theme_mod(ctx, "header_image")?;
        remove_theme_mod(ctx, "header_image_data")?;
    }
    if background.to_bool() && url.as_ref() == Some(&background) {
        remove_theme_mod(ctx, "background_image")?;
    }
    Ok(())
}

fn attachment_meta_array<C: RestContext>(
    ctx: &mut C,
    id: i64,
    key: &str,
) -> Result<PhpArray, RestError> {
    Ok(match meta_rows(ctx, id, key)?.first() {
        Some(stored) => match wprs_php::storage::decode_stored(stored) {
            Value::Array(array) => array,
            _ => PhpArray::new(),
        },
        None => PhpArray::new(),
    })
}

/// Backup filenames are relative to the metadata file's directory, which
/// can differ from the directory in _wp_attached_file.
fn delete_attachment_backups(basedir: &Path, meta: &PhpArray, backups: &PhpArray) {
    if backups.is_empty() {
        return;
    }
    let meta_file = match meta.get(&Key::from_bytes(b"file".to_vec())) {
        Some(Value::String(file)) => String::from_utf8_lossy(file),
        _ => "".into(),
    };
    let directory = basedir.join(
        Path::new(meta_file.as_ref())
            .parent()
            .unwrap_or(Path::new("")),
    );
    let (Ok(uploads), Ok(real_directory)) = (basedir.canonicalize(), directory.canonicalize())
    else {
        return;
    };
    if !real_directory.starts_with(uploads) {
        return;
    }
    for (_, size) in backups.iter() {
        if let Value::Array(size) = size
            && let Some(Value::String(name)) = size.get(&Key::from_bytes(b"file".to_vec()))
            && !name.is_empty()
        {
            let path = directory.join(String::from_utf8_lossy(name).as_ref());
            if let Ok(real_file) = path.canonicalize()
                && real_file != real_directory
                && real_file.starts_with(&real_directory)
            {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// wp_delete_attachment( $id, true ) once checked: the rows, then
/// wp_delete_attachment_files().
/// `Ok(false)` when `pre_delete_attachment` short-circuits.
fn delete_attachment_rows_and_files<C: RestContext>(
    ctx: &mut C,
    id: i64,
) -> Result<bool, RestError> {
    let prefix = ctx.table_prefix();
    let post_value = posts::get_post(ctx, id)?.map_or(Value::Null, |row| {
        wprs_query::post_functions::wp_post_value(&row)
    });
    let check = wprs_hooks::apply_filters(
        ctx,
        "pre_delete_attachment",
        Value::Null,
        &[post_value.clone(), Value::Bool(true)],
    );
    if !matches!(check, Value::Null) {
        return Ok(false);
    }
    let file = meta_rows(ctx, id, "_wp_attached_file")?
        .into_iter()
        .next()
        .unwrap_or_default();
    let meta = attachment_meta_array(ctx, id, "_wp_attachment_metadata")?;
    let backups = attachment_meta_array(ctx, id, "_wp_attachment_backup_sizes")?;
    let comments = ctx.query_rows(&format!(
        "SELECT * FROM {prefix}comments WHERE comment_post_ID = {id} ORDER BY comment_ID DESC"
    ))?;
    for comment in &comments {
        crate::comment_deletes::delete_checks(ctx, comment)?;
    }
    let recount = comments
        .iter()
        .any(|comment| field(comment, "comment_approved") == b"1");
    if recount {
        require_unhooked(ctx, "edit_post_attachment")?;
    }
    // delete_attachment, with its core callback _delete_attachment_theme_mod().
    delete_attachment_theme_mods(ctx, id)?;
    wprs_hooks::do_action(
        ctx,
        "delete_attachment",
        &[Value::Int(id), post_value.clone()],
    );
    // wp_delete_object_term_relationships( $post_id, array( 'category', 'post_tag' ) )
    // and get_object_taxonomies( 'attachment' ) (empty in core).
    for taxonomy in ["category", "post_tag"] {
        let tt_ids = crate::post_save::object_tt_ids(ctx, id, taxonomy)?;
        if !tt_ids.is_empty() {
            let list = tt_ids
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join("', '");
            ctx.query_column(&format!(
                "DELETE FROM {prefix}term_relationships WHERE object_id = {id} AND term_taxonomy_id IN ('{list}')"
            ))?;
            crate::post_save::update_term_count(ctx, &tt_ids, taxonomy)?;
        }
    }
    // delete_metadata( 'post', null, '_thumbnail_id', $post_id, true ).
    ctx.query_column(&format!(
        "DELETE FROM {prefix}postmeta WHERE meta_key = '_thumbnail_id' AND meta_value = '{id}'"
    ))?;
    // wp_delete_attachment defers counting while deleting its comments,
    // then flushes the count before deleting the attachment.
    for comment in &comments {
        let comment_id = Value::String(field(comment, "comment_ID")).to_int();
        crate::comment_deletes::delete_comment(ctx, comment_id, false)?;
    }
    if recount {
        crate::comment_deletes::update_comment_count_now(ctx, id)?;
    }
    ctx.query_column(&format!(
        "DELETE FROM {prefix}postmeta WHERE post_id = {id}"
    ))?;
    // delete_post runs _wp_delete_post_menu_item before the attachment row goes.
    crate::term_writes::delete_post_menu_items(ctx, id)?;
    wprs_hooks::do_action(ctx, "delete_post", &[Value::Int(id), post_value.clone()]);
    ctx.query_column(&format!("DELETE FROM {prefix}posts WHERE ID = {id}"))?;
    wprs_hooks::do_action(ctx, "deleted_post", &[Value::Int(id), post_value.clone()]);
    // wp_delete_attachment_files.
    let basedir = ctx.uploads_basedir();
    let main = if !file.is_empty() && !file.starts_with(b"/") && !file.contains(&b'\\') {
        let Some(basedir) = basedir.as_ref() else {
            return unsupported("uploads without a configured content directory");
        };
        let relative = String::from_utf8_lossy(&file).into_owned();
        if relative.split('/').any(|part| part == "..") {
            return unsupported("attachment paths outside the uploads directory");
        }
        let main = basedir.join(&relative);
        let dir = main
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or(basedir.clone());
        let mut names: Vec<Vec<u8>> = Vec::new();
        if let Some(Value::Array(sizes)) = meta.get(&Key::from_bytes(b"sizes".to_vec())) {
            for (_, size) in sizes.iter() {
                if let Value::Array(size) = size
                    && let Some(Value::String(name)) = size.get(&Key::from_bytes(b"file".to_vec()))
                {
                    names.push(name.clone());
                }
            }
        }
        if let Some(Value::String(original)) =
            meta.get(&Key::from_bytes(b"original_image".to_vec()))
        {
            names.push(original.clone());
        }
        for name in names {
            let name = String::from_utf8_lossy(&name).into_owned();
            if name.contains('/') || name == ".." {
                return unsupported("intermediate file names with directories");
            }
            let target = dir.join(name);
            let _ = std::fs::remove_file(&target);
            ctx.on_upload_deleted(&target);
        }
        Some(main)
    } else {
        None
    };
    if let Some(basedir) = basedir {
        delete_attachment_backups(&basedir, &meta, &backups);
    }
    if let Some(main) = main {
        let _ = std::fs::remove_file(&main);
        ctx.on_upload_deleted(&main);
    }
    Ok(true)
}

/// wp_delete_attachment( $id, true ): pre-flight checks before deleting.
pub fn wp_delete_attachment_check<C: RestContext>(ctx: &mut C, id: i64) -> Result<(), RestError> {
    for hook in DELETE_HOOKS {
        require_unhooked(ctx, hook)?;
    }
    delete_attachment_checks(ctx, id)
}

/// wp_delete_attachment( $id, true ) for an existing attachment, with the
/// hooks it runs required to be unhooked.
/// Returns `Ok(false)` when `pre_delete_attachment` short-circuits.
pub fn wp_delete_attachment<C: RestContext>(ctx: &mut C, id: i64) -> Result<bool, RestError> {
    wp_delete_attachment_check(ctx, id)?;
    delete_attachment_rows_and_files(ctx, id)
}

const DELETE_HOOKS: [&str; 9] = [
    "delete_postmeta",
    "deleted_postmeta",
    "delete_post_meta",
    "deleted_post_meta",
    "delete_term_relationships",
    "deleted_term_relationships",
    "wp_delete_file",
    "get_attached_file",
    "wp_get_attachment_metadata",
];

/// WP_REST_Posts_Controller::delete_item for an attachment: MEDIA_TRASH is
/// off, so only `force=true` deletes (wp_delete_attachment).
pub(crate) fn delete<C: RestContext + 'static>(
    ctx: &mut C,
    matched: &crate::Matched,
    args: &PhpArray,
) -> Outcome {
    let id = Value::String(matched.param("id").unwrap_or_default().to_vec()).to_int();
    let force = match param(args, "force") {
        None | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(Value::String(v)) if v == b"1" || v.eq_ignore_ascii_case(b"true") => true,
        Some(Value::String(v)) if v == b"0" || v.eq_ignore_ascii_case(b"false") || v.is_empty() => {
            false
        }
        _ => return unsupported("REST force argument outside booleans"),
    };
    for hook in [
        "rest_attachment_trashable",
        "rest_delete_attachment",
        "delete_postmeta",
        "deleted_postmeta",
        "delete_post_meta",
        "deleted_post_meta",
        "delete_term_relationships",
        "deleted_term_relationships",
        "wp_delete_file",
        "get_attached_file",
        "wp_get_attachment_metadata",
    ] {
        require_unhooked(ctx, hook)?;
    }
    if !force {
        return error(
            "rest_trash_not_supported",
            "The post does not support trashing. Set 'force=true' to delete.",
            501,
        );
    }
    if field(
        &posts::get_post(ctx, id)?.ok_or(RestError::Database)?,
        "post_type",
    ) != b"attachment"
    {
        return unsupported("deleting non-attachments through the media route");
    }
    delete_attachment_checks(ctx, id)?;
    let previous = posts::written_response(ctx, &posts::ATTACHMENT, id)?.data;
    if !delete_attachment_rows_and_files(ctx, id)? {
        return unsupported("REST attachment deletion short-circuited by pre_delete_attachment");
    }
    Ok(Ok(crate::RestResponse::new(crate::assoc(vec![
        ("deleted", Value::Bool(true)),
        ("previous", previous),
    ]))))
}

/// This module's REST handlers (see `crate::handlers`).
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{CREATABLE, DELETABLE, EDITABLE, Handler};
    vec![
        Handler::new("/wp/v2/media", CREATABLE, |ctx, c| {
            let (body, content_type) = ctx.request_body();
            // php://input is empty for multipart/form-data requests.
            let body = if c.multipart.is_some() {
                Vec::new()
            } else {
                body.to_vec()
            };
            let content_type = content_type.map(<[u8]>::to_vec);
            let raw = RawUpload {
                body: &body,
                content_type: content_type.as_deref(),
                disposition: ctx.request_header("content-disposition"),
                md5: ctx.request_header("content-md5"),
            };
            let file = c.multipart.and_then(|m| m.file.as_ref());
            create(ctx, c.args, raw, file)
        }),
        Handler::new(r"/wp/v2/media/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            update(ctx, c.matched, c.args)
        }),
        Handler::new(r"/wp/v2/media/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            delete(ctx, c.matched, c.args)
        }),
    ]
}

/// The argument check of each endpoint.
pub(crate) fn validators<C: RestContext>() -> Vec<crate::handlers::Validator<C>> {
    use crate::handlers::{CREATABLE, Validator};
    vec![Validator::new("/wp/v2/media", CREATABLE, |ctx, v| {
        validate_create_params(ctx, v.args)
    })]
}

/// The permission_callback of each endpoint.
pub(crate) fn permissions<C: RestContext>() -> Vec<crate::handlers::Permission<C>> {
    use crate::handlers::{CREATABLE, DELETABLE, EDITABLE, Permission};
    vec![
        Permission::new("/wp/v2/media", CREATABLE, |ctx, c| {
            create_permission(ctx, c.args, c.upload_type)
        }),
        Permission::new(r"/wp/v2/media/(?P<id>[\d]+)", EDITABLE, |ctx, c| {
            crate::posts::write_permission(ctx, &crate::posts::ATTACHMENT, c.matched, false)
        }),
        Permission::new(r"/wp/v2/media/(?P<id>[\d]+)", DELETABLE, |ctx, c| {
            crate::posts::write_permission(ctx, &crate::posts::ATTACHMENT, c.matched, true)
        }),
    ]
}

/// `wp-includes/post.php::wp_insert_attachment( $args, $file, $parent )` for
/// insert and ID-update paths, firing `wp_insert_attachment_data`,
/// `add_attachment`, `edit_attachment`, and `attachment_updated`.
pub fn wp_insert_attachment_array<C: RestContext>(
    ctx: &mut C,
    postarr: &PhpArray,
    file: &[u8],
    parent_id: i64,
) -> Result<i64, RestError> {
    let get = |name: &str| {
        postarr
            .get(&Key::from_bytes(name.as_bytes().to_vec()))
            .map(Value::to_string_bytes)
    };
    let id = postarr
        .get(&Key::from_bytes(b"ID".to_vec()))
        .map(Value::to_int)
        .unwrap_or(0);
    let update = id > 0;
    let now = wprs_auth::cookie::AuthContext::now(ctx);
    let local = site_time(ctx, now)?;
    let gmt = wprs_php::date::gmdate_mysql(now).into_bytes();
    if update {
        let Some(before) = crate::posts::get_post(ctx, id)? else {
            return Ok(0);
        };
        let title = get("post_title").unwrap_or_else(|| field(&before, "post_title"));
        let content = get("post_content").unwrap_or_else(|| field(&before, "post_content"));
        let excerpt = get("post_excerpt").unwrap_or_else(|| field(&before, "post_excerpt"));
        let mime = get("post_mime_type").unwrap_or_else(|| field(&before, "post_mime_type"));
        let status = get("post_status").unwrap_or_else(|| field(&before, "post_status"));
        let guid = get("guid").unwrap_or_else(|| field(&before, "guid"));
        let mut slug = get("post_name").unwrap_or_else(|| field(&before, "post_name"));
        if slug.is_empty() {
            slug = title_slug(ctx, &title, id.to_string().as_bytes())?;
        }
        slug = unique_attachment_slug(ctx, slug, id)?;
        let parent = if parent_id > 0 {
            parent_id
        } else {
            postarr
                .get(&Key::from_bytes(b"post_parent".to_vec()))
                .map(Value::to_int)
                .unwrap_or_else(|| Value::String(field(&before, "post_parent")).to_int())
        };
        let author = postarr
            .get(&Key::from_bytes(b"post_author".to_vec()))
            .map(Value::to_int)
            .unwrap_or(wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) as i64);
        let post_date = get("post_date")
            .filter(|s| !s.is_empty() && s != b"0000-00-00 00:00:00")
            .unwrap_or_else(|| local.clone());
        let post_date_gmt = get("post_date_gmt")
            .filter(|s| !s.is_empty() && s != b"0000-00-00 00:00:00")
            .unwrap_or_else(|| gmt.clone());
        let comment_status = get("comment_status")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| b"closed".to_vec());
        let ping_status = get("ping_status")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| b"closed".to_vec());
        let row: Vec<(&str, Field)> = vec![
            ("post_author", Field::Int(author)),
            ("post_date", Field::Text(post_date)),
            ("post_date_gmt", Field::Text(post_date_gmt)),
            ("post_content", Field::Text(content)),
            ("post_title", Field::Text(title)),
            ("post_excerpt", Field::Text(excerpt)),
            ("post_status", Field::Text(status)),
            ("comment_status", Field::Text(comment_status)),
            ("ping_status", Field::Text(ping_status)),
            (
                "post_password",
                Field::Text(field(&before, "post_password")),
            ),
            ("post_name", Field::Text(slug)),
            ("to_ping", Field::Text(field(&before, "to_ping"))),
            ("pinged", Field::Text(field(&before, "pinged"))),
            ("post_modified", Field::Text(local)),
            ("post_modified_gmt", Field::Text(gmt)),
            ("post_parent", Field::Int(parent)),
            (
                "menu_order",
                Field::Int(Value::String(field(&before, "menu_order")).to_int()),
            ),
            ("post_mime_type", Field::Text(mime)),
            ("guid", Field::Text(guid)),
        ];
        let mut data = PhpArray::new();
        for (name, value) in &row {
            data.insert(
                Key::from_bytes(name.as_bytes().to_vec()),
                match value {
                    Field::Int(n) => Value::Int(*n),
                    Field::Text(t) => Value::String(t.clone()),
                },
            );
        }
        let filtered = wprs_hooks::apply_filters(
            ctx,
            "wp_insert_attachment_data",
            Value::Array(data),
            &[
                Value::Array(postarr.clone()),
                Value::Array(postarr.clone()),
                Value::Bool(true),
            ],
        );
        let mut row = row;
        if let Value::Array(filtered) = filtered {
            for (name, value) in row.iter_mut() {
                if let Some(new) = filtered.get(&Key::from_bytes(name.as_bytes().to_vec())) {
                    *value = match value {
                        Field::Int(_) => Field::Int(new.to_int()),
                        _ => Field::Text(new.to_string_bytes()),
                    };
                }
            }
            wprs_hooks::do_action(
                ctx,
                "pre_post_update",
                &[Value::Int(id), Value::Array(filtered)],
            );
        }
        ctx.update_rows("posts", &row, &[("ID", Field::Int(id))])
            .map_err(model_error)?;
        wprs_query::cache::clean_post_cache(ctx, &[id]);
        if !file.is_empty() {
            update_meta(ctx, id, "_wp_attached_file", &Value::String(file.to_vec()))?;
        }
        wprs_hooks::do_action(ctx, "edit_attachment", &[Value::Int(id)]);
        let after = crate::posts::get_post(ctx, id)?.ok_or(RestError::Database)?;
        let before_val = wprs_query::post_functions::wp_post_value(&before);
        let after_val = wprs_query::post_functions::wp_post_value(&after);
        wprs_hooks::do_action(
            ctx,
            "attachment_updated",
            &[Value::Int(id), after_val.clone(), before_val.clone()],
        );
        crate::post_api_writes::wp_check_for_changed_slugs(ctx, id, &after_val, &before_val)?;
        crate::post_api_writes::wp_check_for_changed_dates(ctx, id, &after_val, &before_val)?;
        let three = [Value::Int(id), after_val.clone(), Value::Bool(true)];
        wprs_hooks::do_action(ctx, "save_post_attachment", &three);
        wprs_hooks::do_action(ctx, "save_post", &three);
        wprs_hooks::do_action(ctx, "wp_insert_post", &three);
        wprs_hooks::do_action(
            ctx,
            "wp_after_insert_post",
            &[Value::Int(id), after_val, Value::Bool(true), before_val],
        );
        return Ok(id);
    }
    let title = get("post_title").unwrap_or_default();
    let content = get("post_content").unwrap_or_default();
    let excerpt = get("post_excerpt").unwrap_or_default();
    let mime = get("post_mime_type").unwrap_or_default();
    let status = get("post_status")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| b"inherit".to_vec());
    let guid = get("guid").unwrap_or_default();
    let slug_raw = get("post_name").unwrap_or_default();
    let slug = if slug_raw.is_empty() {
        title_slug(ctx, &title, b"")?
    } else {
        title_slug(ctx, &slug_raw, b"")?
    };
    let slug = if slug.is_empty() {
        Vec::new()
    } else {
        unique_attachment_slug(ctx, slug, 0)?
    };
    let parent = if parent_id > 0 {
        parent_id
    } else {
        postarr
            .get(&Key::from_bytes(b"post_parent".to_vec()))
            .map(Value::to_int)
            .unwrap_or(0)
    };
    let author = postarr
        .get(&Key::from_bytes(b"post_author".to_vec()))
        .map(Value::to_int)
        .unwrap_or(wprs_auth::capabilities::CapabilityContext::current_user_id(ctx) as i64);
    let row: Vec<(&str, Field)> = vec![
        ("post_author", Field::Int(author)),
        ("post_date", Field::Text(local.clone())),
        ("post_date_gmt", Field::Text(gmt.clone())),
        ("post_content", Field::Text(content)),
        ("post_title", Field::Text(title.clone())),
        ("post_excerpt", Field::Text(excerpt)),
        ("post_status", Field::Text(status)),
        ("comment_status", Field::text("open")),
        ("ping_status", Field::text("closed")),
        ("post_password", Field::text("")),
        ("post_name", Field::Text(slug.clone())),
        ("to_ping", Field::text("")),
        ("pinged", Field::text("")),
        ("post_modified", Field::Text(local)),
        ("post_modified_gmt", Field::Text(gmt)),
        ("post_content_filtered", Field::text("")),
        ("post_parent", Field::Int(parent)),
        ("menu_order", Field::Int(0)),
        ("post_type", Field::text("attachment")),
        ("post_mime_type", Field::Text(mime)),
        ("guid", Field::Text(guid.clone())),
    ];
    let mut data = PhpArray::new();
    for (name, value) in &row {
        data.insert(
            Key::from_bytes(name.as_bytes().to_vec()),
            match value {
                Field::Int(n) => Value::Int(*n),
                Field::Text(t) => Value::String(t.clone()),
            },
        );
    }
    let filtered = wprs_hooks::apply_filters(
        ctx,
        "wp_insert_attachment_data",
        Value::Array(data),
        &[
            Value::Array(postarr.clone()),
            Value::Array(postarr.clone()),
            Value::Bool(false),
        ],
    );
    let mut row = row;
    if let Value::Array(filtered) = filtered {
        for (name, value) in row.iter_mut() {
            if let Some(new) = filtered.get(&Key::from_bytes(name.as_bytes().to_vec())) {
                *value = match value {
                    Field::Int(_) => Field::Int(new.to_int()),
                    _ => Field::Text(new.to_string_bytes()),
                };
            }
        }
        wprs_hooks::do_action(ctx, "pre_post_insert", &[Value::Array(filtered)]);
    }
    let new_id = ctx.insert_row("posts", &row).map_err(model_error)? as i64;
    if guid.is_empty() {
        let post = crate::posts::get_post(ctx, new_id)?.ok_or(RestError::Database)?;
        let link = wprs_feeds::content::get_permalink(ctx, &post)?;
        ctx.update_rows(
            "posts",
            &[("guid", Field::Text(link))],
            &[("ID", Field::Int(new_id))],
        )
        .map_err(model_error)?;
    }
    if slug.is_empty() {
        let fallback = title_slug(ctx, &title, new_id.to_string().as_bytes())?;
        let uniq = unique_attachment_slug(ctx, fallback, new_id)?;
        ctx.update_rows(
            "posts",
            &[("post_name", Field::Text(uniq))],
            &[("ID", Field::Int(new_id))],
        )
        .map_err(model_error)?;
    }
    if !file.is_empty() {
        update_meta(
            ctx,
            new_id,
            "_wp_attached_file",
            &Value::String(file.to_vec()),
        )?;
    }
    wprs_query::cache::clean_post_cache(ctx, &[new_id]);
    let post = crate::posts::get_post(ctx, new_id)?.ok_or(RestError::Database)?;
    let post_value = wprs_query::post_functions::wp_post_value(&post);
    wprs_hooks::do_action(ctx, "add_attachment", &[Value::Int(new_id)]);
    let three = [Value::Int(new_id), post_value.clone(), Value::Bool(false)];
    wprs_hooks::do_action(ctx, "save_post_attachment", &three);
    wprs_hooks::do_action(ctx, "save_post", &three);
    wprs_hooks::do_action(ctx, "wp_insert_post", &three);
    wprs_hooks::do_action(
        ctx,
        "wp_after_insert_post",
        &[
            Value::Int(new_id),
            post_value,
            Value::Bool(false),
            Value::Null,
        ],
    );
    Ok(new_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition() {
        let get = |v: &str| filename_from_disposition(&[v.as_bytes().to_vec()]);
        assert_eq!(
            get("attachment; filename=\"a b.png\""),
            Some(b"a b.png".to_vec())
        );
        assert_eq!(get("attachment; filename=x.txt"), Some(b"x.txt".to_vec()));
        assert_eq!(get("attachment"), None);
        assert_eq!(get("attachment; name=x"), None);
    }

    #[test]
    fn multipart() {
        let body = b"--XX\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nHello\r\n--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nabc\r\n--XX--\r\n";
        let parsed = parse_multipart(body, b"multipart/form-data; boundary=XX").unwrap();
        assert_eq!(parsed.fields, vec![(b"title".to_vec(), b"Hello".to_vec())]);
        let file = parsed.file.unwrap();
        assert_eq!(file.name, b"a.txt");
        assert_eq!(file.data, b"abc");
    }
}
