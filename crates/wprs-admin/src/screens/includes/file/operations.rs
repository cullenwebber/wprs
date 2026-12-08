//! Ported `wp-admin/includes/file.php` upload, unzip, tempnam, and filesystem
//! credentials helpers, plus `wp-includes/media-template.php` Underscore
//! audio/video templates.

use std::fs;

use crate::admin::filesystem_direct::{self as fsd, FsDirect};
use crate::admin::page;
use crate::{Ctx, login};
use wprs_hooks::{HookContext, apply_filters};
use wprs_php::{Key, PhpArray, Value};

fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}

fn text(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn wp_error(code: &str, message: &str, data: Option<Value>) -> Value {
    let mut errors = PhpArray::new();
    let mut msgs = PhpArray::new();
    msgs.insert(Key::Int(0), text(message));
    errors.insert(key(code), Value::Array(msgs));
    let mut error_data = PhpArray::new();
    if let Some(d) = data {
        error_data.insert(key(code), d);
    }
    let mut props = PhpArray::new();
    props.insert(key("errors"), Value::Array(errors));
    props.insert(key("error_data"), Value::Array(error_data));
    Value::Object {
        class: "WP_Error".into(),
        properties: props,
    }
}

fn basename(path: &[u8]) -> &[u8] {
    let mut end = path.len();
    while end > 0 && (path[end - 1] == b'/' || path[end - 1] == b'\\') {
        end -= 1;
    }
    let slice = &path[..end];
    match slice.iter().rposition(|&b| b == b'/' || b == b'\\') {
        Some(pos) => &slice[pos + 1..],
        None => slice,
    }
}

fn dirname(path: &[u8]) -> Vec<u8> {
    if path.is_empty() {
        return Vec::new();
    }
    let mut end = path.len();
    while end > 1 && (path[end - 1] == b'/' || path[end - 1] == b'\\') {
        end -= 1;
    }
    let slice = &path[..end];
    match slice.iter().rposition(|&b| b == b'/' || b == b'\\') {
        Some(0) => b"/".to_vec(),
        Some(pos) => slice[..pos].to_vec(),
        None => b".".to_vec(),
    }
}

fn sanitize_filename_default<C: HookContext>(ctx: &mut C, filename: &[u8]) -> Vec<u8> {
    let all_mimes = wprs_media::mime::allowed_mime_types(true);
    let allowed = wprs_media::mime::allowed_mime_types(false);
    wprs_formatting::strings::sanitize_file_name(ctx, filename, "en_US", &all_mimes, &allowed)
        .map(|v| v.to_string_bytes())
        .unwrap_or_else(|_| filename.to_vec())
}

/// `wp_tempnam( $filename = '', $dir = '' )` (`wp-admin/includes/file.php`).
pub(crate) fn wp_tempnam<C: HookContext>(
    ctx: &mut C,
    filename: &[u8],
    dir: &[u8],
    default_dir: &[u8],
) -> Vec<u8> {
    let dir_bytes = if dir.is_empty() { default_dir } else { dir };
    let fname: Vec<u8> =
        if filename.is_empty() || filename == b"." || filename == b"/" || filename == b"\\" {
            format!("{:013x}", std::process::id()).into_bytes()
        } else {
            filename.to_vec()
        };

    let base = basename(&fname);
    let temp_base = match base.iter().rposition(|&b| b == b'.') {
        Some(dot) => &base[..dot],
        None => base,
    };

    if temp_base.is_empty() {
        let parent = dirname(&fname);
        return wp_tempnam(ctx, &parent, dir_bytes, default_dir);
    }

    // 6-character alphanumeric suffix (mirrors wp_generate_password( 6, false )).
    let mut suffix = [0u8; 6];
    let alphabet = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut seed = (std::process::id() as u64)
        ^ (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos() as u64));
    for slot in &mut suffix {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        *slot = alphabet[((seed >> 33) as usize) % alphabet.len()];
    }

    let mut candidate = temp_base.to_vec();
    candidate.push(b'-');
    candidate.extend_from_slice(&suffix);
    candidate.extend_from_slice(b".tmp");

    let unique = wprs_hooks::wp_unique_filename(
        ctx,
        dir_bytes,
        &candidate,
        dir_bytes,
        sanitize_filename_default,
    );

    if unique.len() > 252 {
        let over = unique.len() - 252;
        let truncated = if over < fname.len() {
            &fname[..fname.len() - over]
        } else {
            b""
        };
        return wp_tempnam(ctx, truncated, dir_bytes, default_dir);
    }

    let mut full = dir_bytes.to_vec();
    full.extend_from_slice(&unique);
    let path_str = String::from_utf8_lossy(&full);
    let _ = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path_str.as_ref());
    full
}

/// `wp_handle_upload_error( &$file, $message )` (`wp-admin/includes/file.php`).
pub(crate) fn wp_handle_upload_error(_file: &Value, message: Value) -> Value {
    let mut out = PhpArray::new();
    out.insert(key("error"), message);
    Value::Array(out)
}

fn is_php_numeric(v: &Value) -> bool {
    match v {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(s) => {
            let trimmed = String::from_utf8_lossy(s);
            let t = trimmed.trim();
            !t.is_empty() && (t.parse::<i64>().is_ok() || t.parse::<f64>().is_ok())
        }
        _ => false,
    }
}

fn default_upload_error_strings() -> Vec<Value> {
    vec![
        Value::Bool(false),
        text("The uploaded file exceeds the upload_max_filesize directive in php.ini."),
        text(
            "The uploaded file exceeds the MAX_FILE_SIZE directive that was specified in the HTML form.",
        ),
        text("The uploaded file was only partially uploaded."),
        text("No file was uploaded."),
        text(""),
        text("Missing a temporary folder."),
        text("Failed to write file to disk."),
        text("File upload stopped by extension."),
    ]
}

fn check_filetype_simple(name: &[u8], mimes: Option<&PhpArray>) -> (String, String) {
    let name_str = String::from_utf8_lossy(name);
    let dot_ext = name_str
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if dot_ext.is_empty() {
        return (String::new(), String::new());
    }
    if let Some(custom) = mimes {
        for (k, v) in custom.iter() {
            let pat = match k {
                Key::String(s) => String::from_utf8_lossy(s).into_owned(),
                Key::Int(n) => n.to_string(),
            };
            if pat.split('|').any(|p| p.eq_ignore_ascii_case(&dot_ext)) {
                return (
                    dot_ext,
                    String::from_utf8_lossy(&v.to_string_bytes()).into_owned(),
                );
            }
        }
        return (String::new(), String::new());
    }
    let allowed = wprs_media::mime::allowed_mime_types(false);
    for &(exts, mime) in &allowed {
        if exts.split('|').any(|p| p.eq_ignore_ascii_case(&dot_ext)) {
            return (dot_ext, mime.to_owned());
        }
    }
    (String::new(), String::new())
}

/// `_wp_handle_upload( &$file, $overrides, $time, $action )` (`wp-admin/includes/file.php`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn _wp_handle_upload<C: HookContext>(
    ctx: &mut C,
    file: &Value,
    overrides: &Value,
    action: &str,
    post_action: Option<&str>,
    upload_path: &[u8],
    upload_url: &[u8],
    abspath: &[u8],
) -> Value {
    let prefilter_hook = format!("{action}_prefilter");
    let file = apply_filters(ctx, &prefilter_hook, file.clone(), &[]);

    let overrides_hook = format!("{action}_overrides");
    let overrides = apply_filters(
        ctx,
        &overrides_hook,
        overrides.clone(),
        std::slice::from_ref(&file),
    );

    let file_arr = match &file {
        Value::Array(a) => a.clone(),
        _ => PhpArray::new(),
    };
    let ov_arr = match &overrides {
        Value::Array(a) => a.clone(),
        _ => PhpArray::new(),
    };

    if let Some(err_val) = file_arr.get(&key("error"))
        && !is_php_numeric(err_val)
        && err_val.to_bool()
    {
        return wp_handle_upload_error(&file, err_val.clone());
    }

    let upload_error_strings = match ov_arr.get(&key("upload_error_strings")) {
        Some(Value::Array(a)) => a.clone(),
        _ => {
            let mut a = PhpArray::new();
            for (i, v) in default_upload_error_strings().into_iter().enumerate() {
                a.insert(Key::Int(i as i64), v);
            }
            a
        }
    };

    let test_form = ov_arr.get(&key("test_form")).is_none_or(Value::to_bool);
    let test_size = ov_arr.get(&key("test_size")).is_none_or(Value::to_bool);
    let test_type = ov_arr.get(&key("test_type")).is_none_or(Value::to_bool);
    let mimes = match ov_arr.get(&key("mimes")) {
        Some(Value::Array(a)) => Some(a),
        _ => None,
    };

    if test_form && post_action != Some(action) {
        return wp_handle_upload_error(&file, text("Invalid form submission."));
    }

    if let Some(err_val) = file_arr.get(&key("error")) {
        let err_num = err_val.to_int();
        if err_num > 0 {
            let msg = upload_error_strings
                .get(&Key::Int(err_num))
                .cloned()
                .unwrap_or(Value::Null);
            return wp_handle_upload_error(&file, msg);
        }
    }

    let tmp_name = file_arr
        .get(&key("tmp_name"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let tmp_str = String::from_utf8_lossy(&tmp_name);

    let test_uploaded_file = if action == "wp_handle_upload" {
        false
    } else {
        fs::File::open(tmp_str.as_ref()).is_ok()
    };
    if !test_uploaded_file {
        return wp_handle_upload_error(&file, text("Specified file failed upload test."));
    }

    let test_file_size = if action == "wp_handle_upload" {
        file_arr.get(&key("size")).map_or(0, Value::to_int)
    } else {
        fs::metadata(tmp_str.as_ref()).map_or(0, |m| m.len() as i64)
    };
    if test_size && test_file_size <= 0 {
        return wp_handle_upload_error(
            &file,
            text(
                "File is empty. Please upload something more substantial. This error could also be caused by uploads being disabled in your php.ini file or by post_max_size being defined as smaller than upload_max_filesize in php.ini.",
            ),
        );
    }

    let file_name = file_arr
        .get(&key("name"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let mime_type = if test_type {
        let (ext, mut typ) = check_filetype_simple(&file_name, mimes);
        if typ.is_empty() || ext.is_empty() {
            return wp_handle_upload_error(
                &file,
                text("Sorry, you are not allowed to upload this file type."),
            );
        }
        if typ.is_empty() {
            typ = file_arr
                .get(&key("type"))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
        }
        typ
    } else {
        String::new()
    };

    let filename = wprs_hooks::wp_unique_filename(
        ctx,
        upload_path,
        &file_name,
        upload_path,
        sanitize_filename_default,
    );

    let mut new_file = upload_path.to_vec();
    new_file.push(b'/');
    new_file.extend_from_slice(&filename);

    let move_new_file = apply_filters(
        ctx,
        "pre_move_uploaded_file",
        Value::Null,
        &[
            file.clone(),
            Value::String(new_file.clone()),
            text(&mime_type),
        ],
    );

    if matches!(move_new_file, Value::Null) {
        let new_file_str = String::from_utf8_lossy(&new_file);
        let moved = if action == "wp_handle_upload" {
            false
        } else {
            let copied = fs::copy(tmp_str.as_ref(), new_file_str.as_ref()).is_ok();
            let _ = fs::remove_file(tmp_str.as_ref());
            copied
        };
        if !moved {
            let err_path = if upload_path.starts_with(abspath) {
                &upload_path[abspath.len()..]
            } else {
                basename(upload_path)
            };
            return wp_handle_upload_error(
                &file,
                text(&format!(
                    "The uploaded file could not be moved to {}.",
                    String::from_utf8_lossy(err_path)
                )),
            );
        }
        #[cfg(unix)]
        if let Some(parent) = std::path::Path::new(new_file_str.as_ref()).parent()
            && let Ok(meta) = fs::metadata(parent)
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = meta.permissions().mode() & 0o666;
            let _ = fs::set_permissions(new_file_str.as_ref(), fs::Permissions::from_mode(perms));
        }
    }

    let mut url = upload_url.to_vec();
    url.push(b'/');
    url.extend_from_slice(&filename);

    let mut res = PhpArray::new();
    res.insert(key("file"), Value::String(new_file));
    res.insert(key("url"), Value::String(url));
    res.insert(key("type"), text(&mime_type));

    let context = if action == "wp_handle_sideload" {
        "sideload"
    } else {
        "upload"
    };
    apply_filters(ctx, "wp_handle_upload", Value::Array(res), &[text(context)])
}

/// `wp_handle_upload( &$file, $overrides = false, $time = null )`.
pub(crate) fn wp_handle_upload<C: HookContext>(
    ctx: &mut C,
    file: &Value,
    overrides: &Value,
    post_action: Option<&str>,
    upload_path: &[u8],
    upload_url: &[u8],
    abspath: &[u8],
) -> Value {
    let action = match overrides {
        Value::Array(a) => a
            .get(&key("action"))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_else(|| "wp_handle_upload".to_owned()),
        _ => "wp_handle_upload".to_owned(),
    };
    _wp_handle_upload(
        ctx,
        file,
        overrides,
        &action,
        post_action,
        upload_path,
        upload_url,
        abspath,
    )
}

/// `wp_handle_sideload( &$file, $overrides = false, $time = null )`.
pub(crate) fn wp_handle_sideload<C: HookContext>(
    ctx: &mut C,
    file: &Value,
    overrides: &Value,
    post_action: Option<&str>,
    upload_path: &[u8],
    upload_url: &[u8],
    abspath: &[u8],
) -> Value {
    let action = match overrides {
        Value::Array(a) => a
            .get(&key("action"))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_else(|| "wp_handle_sideload".to_owned()),
        _ => "wp_handle_sideload".to_owned(),
    };
    _wp_handle_upload(
        ctx,
        file,
        overrides,
        &action,
        post_action,
        upload_path,
        upload_url,
        abspath,
    )
}

struct ZipEntry {
    name: Vec<u8>,
    is_dir: bool,
    size: usize,
    content: Vec<u8>,
}

/// Parse a ZIP archive (supports stored method 0). Returns `Err(code)` on invalid archive.
fn parse_zip_entries(data: &[u8]) -> Result<Vec<ZipEntry>, i64> {
    if data.len() < 22 {
        return Err(19); // ZipArchive::ER_NOZIP
    }
    let min_start = data.len().saturating_sub(22 + 65535);
    let mut eocd_pos = None;
    for i in (min_start..=data.len() - 22).rev() {
        if &data[i..i + 4] == b"PK\x05\x06" {
            let comment_len = u16::from_le_bytes([data[i + 20], data[i + 21]]) as usize;
            if i + 22 + comment_len == data.len() {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let Some(eocd) = eocd_pos else {
        return Err(19);
    };
    let count = u16::from_le_bytes([data[eocd + 10], data[eocd + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        data[eocd + 12],
        data[eocd + 13],
        data[eocd + 14],
        data[eocd + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        data[eocd + 16],
        data[eocd + 17],
        data[eocd + 18],
        data[eocd + 19],
    ]) as usize;
    if cd_offset.checked_add(cd_size).is_none_or(|end| end > eocd) {
        return Err(21); // ER_INCONS
    }
    let mut entries = Vec::with_capacity(count);
    let mut pos = cd_offset;
    for _ in 0..count {
        if pos + 46 > cd_offset + cd_size || &data[pos..pos + 4] != b"PK\x01\x02" {
            return Err(21);
        }
        let method = u16::from_le_bytes([data[pos + 10], data[pos + 11]]);
        let comp_size = u32::from_le_bytes([
            data[pos + 20],
            data[pos + 21],
            data[pos + 22],
            data[pos + 23],
        ]) as usize;
        let uncomp_size = u32::from_le_bytes([
            data[pos + 24],
            data[pos + 25],
            data[pos + 26],
            data[pos + 27],
        ]) as usize;
        let name_len = u16::from_le_bytes([data[pos + 28], data[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([data[pos + 30], data[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([data[pos + 32], data[pos + 33]]) as usize;
        let local_off = u32::from_le_bytes([
            data[pos + 42],
            data[pos + 43],
            data[pos + 44],
            data[pos + 45],
        ]) as usize;
        if pos + 46 + name_len + extra_len + comment_len > cd_offset + cd_size {
            return Err(21);
        }
        let name = data[pos + 46..pos + 46 + name_len].to_vec();
        if local_off + 30 > cd_offset || &data[local_off..local_off + 4] != b"PK\x03\x04" {
            return Err(21);
        }
        let lh_name_len = u16::from_le_bytes([data[local_off + 26], data[local_off + 27]]) as usize;
        let lh_extra_len =
            u16::from_le_bytes([data[local_off + 28], data[local_off + 29]]) as usize;
        let data_start = local_off + 30 + lh_name_len + lh_extra_len;
        if data_start + comp_size > cd_offset {
            return Err(21);
        }
        let raw = &data[data_start..data_start + comp_size];
        let content = if method == 0 {
            raw.to_vec()
        } else {
            return Err(21);
        };
        let is_dir = name.ends_with(b"/");
        entries.push(ZipEntry {
            name,
            is_dir,
            size: uncomp_size,
            content,
        });
        pos += 46 + name_len + extra_len + comment_len;
    }
    if pos != cd_offset + cd_size {
        return Err(21);
    }
    Ok(entries)
}

fn finalize_needed_dirs(to: &[u8], mut needed_dirs: Vec<Vec<u8>>) -> PhpArray {
    // PHP array_unique() preserves first-seen keys; then adds parent folders; then asort().
    let mut unique: Vec<Vec<u8>> = Vec::new();
    for d in needed_dirs.drain(..) {
        if !unique.contains(&d) {
            unique.push(d);
        }
    }
    let to_untrail = wprs_formatting::strings::untrailingslashit(to);
    let snapshot = unique.clone();
    for dir in &snapshot {
        if dir == &to_untrail {
            continue;
        }
        if !dir.windows(to.len()).any(|w| w == to) {
            continue;
        }
        let mut parent = dirname(dir);
        while !parent.is_empty() && parent != to_untrail && !unique.contains(&parent) {
            unique.push(parent.clone());
            parent = dirname(&parent);
        }
    }
    // Preserve indices like PHP asort() on a 0-indexed array.
    let mut indexed: Vec<(i64, Vec<u8>)> = unique
        .into_iter()
        .enumerate()
        .map(|(i, d)| (i as i64, d))
        .collect();
    indexed.sort_by(|a, b| a.1.cmp(&b.1));
    let mut out = PhpArray::new();
    for (idx, d) in indexed {
        out.insert(Key::Int(idx), Value::String(d));
    }
    out
}

/// `_unzip_file_ziparchive( $file, $to, $needed_dirs = array() )`.
pub(crate) fn _unzip_file_ziparchive<C: HookContext>(
    ctx: &mut C,
    fs: &FsDirect,
    file: &[u8],
    to: &[u8],
    mut needed_dirs: Vec<Vec<u8>>,
) -> Value {
    let path_str = String::from_utf8_lossy(file);
    let Ok(data) = fs::read(path_str.as_ref()) else {
        let mut d = PhpArray::new();
        d.insert(key("ziparchive_error"), Value::Int(11)); // ER_OPEN
        return wp_error(
            "incompatible_archive",
            "Incompatible Archive.",
            Some(Value::Array(d)),
        );
    };
    let entries = match parse_zip_entries(&data) {
        Ok(e) => e,
        Err(code) => {
            let mut d = PhpArray::new();
            d.insert(key("ziparchive_error"), Value::Int(code));
            return wp_error(
                "incompatible_archive",
                "Incompatible Archive.",
                Some(Value::Array(d)),
            );
        }
    };

    let mut uncompressed_size: usize = 0;
    for entry in &entries {
        if entry.name.starts_with(b"__MACOSX/") {
            continue;
        }
        if wprs_php::functions_php::validate_file(&entry.name, &[]) != 0 {
            continue;
        }
        uncompressed_size += entry.size;
        let dir = dirname(&entry.name);
        if entry.is_dir {
            let mut full = to.to_vec();
            full.extend_from_slice(&wprs_formatting::strings::untrailingslashit(&entry.name));
            needed_dirs.push(full);
        } else if dir != b"." {
            let mut full = to.to_vec();
            full.extend_from_slice(&wprs_formatting::strings::untrailingslashit(&dir));
            needed_dirs.push(full);
        }
    }

    let required_space = (uncompressed_size as f64) * 2.1;
    let sorted_dirs = finalize_needed_dirs(to, needed_dirs);
    let dir_mode = Value::Int(fs.chmod_dir);
    for (_, dir_val) in sorted_dirs.iter() {
        let dir_bytes = dir_val.to_string_bytes();
        if !fs
            .mkdir(
                &dir_bytes,
                &dir_mode,
                &Value::Bool(false),
                &Value::Bool(false),
            )
            .to_bool()
            && !fs.is_dir(&dir_bytes)
        {
            return wp_error(
                "mkdir_failed_ziparchive",
                "Could not create directory.",
                Some(Value::String(dir_bytes)),
            );
        }
    }

    let pre = apply_filters(
        ctx,
        "pre_unzip_file",
        Value::Null,
        &[
            Value::String(file.to_vec()),
            Value::String(to.to_vec()),
            Value::Array(sorted_dirs.clone()),
            Value::Float(required_space),
        ],
    );
    if !matches!(pre, Value::Null) {
        return pre;
    }

    let file_mode = Value::Int(fs.chmod_file);
    for entry in &entries {
        if entry.is_dir || entry.name.starts_with(b"__MACOSX/") {
            continue;
        }
        if wprs_php::functions_php::validate_file(&entry.name, &[]) != 0 {
            continue;
        }
        let mut dst = to.to_vec();
        dst.extend_from_slice(&entry.name);
        if !fs.put_contents(&dst, &entry.content, &file_mode).to_bool() {
            return wp_error(
                "copy_failed_ziparchive",
                "Could not copy file.",
                Some(Value::String(entry.name.clone())),
            );
        }
    }

    apply_filters(
        ctx,
        "unzip_file",
        Value::Bool(true),
        &[
            Value::String(file.to_vec()),
            Value::String(to.to_vec()),
            Value::Array(sorted_dirs),
            Value::Float(required_space),
        ],
    )
}

/// `_unzip_file_pclzip( $file, $to, $needed_dirs = array() )`.
pub(crate) fn _unzip_file_pclzip<C: HookContext>(
    ctx: &mut C,
    fs: &FsDirect,
    file: &[u8],
    to: &[u8],
    mut needed_dirs: Vec<Vec<u8>>,
) -> Value {
    let path_str = String::from_utf8_lossy(file);
    let Ok(data) = fs::read(path_str.as_ref()) else {
        return wp_error(
            "incompatible_archive",
            "Incompatible Archive.",
            Some(text("PCLZIP_ERR_MISSING_FILE (-4)")),
        );
    };
    let Ok(entries) = parse_zip_entries(&data) else {
        return wp_error(
            "incompatible_archive",
            "Incompatible Archive.",
            Some(text("PCLZIP_ERR_BAD_FORMAT (-10)")),
        );
    };
    if entries.is_empty() {
        return wp_error("empty_archive_pclzip", "Empty archive.", None);
    }

    let mut uncompressed_size: usize = 0;
    for entry in &entries {
        if entry.name.starts_with(b"__MACOSX/") {
            continue;
        }
        if wprs_php::functions_php::validate_file(&entry.name, &[]) != 0 {
            continue;
        }
        uncompressed_size += entry.size;
        let sub = if entry.is_dir {
            entry.name.clone()
        } else {
            dirname(&entry.name)
        };
        let mut full = to.to_vec();
        full.extend_from_slice(&wprs_formatting::strings::untrailingslashit(&sub));
        needed_dirs.push(full);
    }

    let required_space = (uncompressed_size as f64) * 2.1;
    let sorted_dirs = finalize_needed_dirs(to, needed_dirs);
    let dir_mode = Value::Int(fs.chmod_dir);
    for (_, dir_val) in sorted_dirs.iter() {
        let dir_bytes = dir_val.to_string_bytes();
        if !fs
            .mkdir(
                &dir_bytes,
                &dir_mode,
                &Value::Bool(false),
                &Value::Bool(false),
            )
            .to_bool()
            && !fs.is_dir(&dir_bytes)
        {
            return wp_error(
                "mkdir_failed_pclzip",
                "Could not create directory.",
                Some(Value::String(dir_bytes)),
            );
        }
    }

    let pre = apply_filters(
        ctx,
        "pre_unzip_file",
        Value::Null,
        &[
            Value::String(file.to_vec()),
            Value::String(to.to_vec()),
            Value::Array(sorted_dirs.clone()),
            Value::Float(required_space),
        ],
    );
    if !matches!(pre, Value::Null) {
        return pre;
    }

    let file_mode = Value::Int(fs.chmod_file);
    for entry in &entries {
        if entry.is_dir || entry.name.starts_with(b"__MACOSX/") {
            continue;
        }
        if wprs_php::functions_php::validate_file(&entry.name, &[]) != 0 {
            continue;
        }
        let mut dst = to.to_vec();
        dst.extend_from_slice(&entry.name);
        if !fs.put_contents(&dst, &entry.content, &file_mode).to_bool() {
            return wp_error(
                "copy_failed_pclzip",
                "Could not copy file.",
                Some(Value::String(entry.name.clone())),
            );
        }
    }

    apply_filters(
        ctx,
        "unzip_file",
        Value::Bool(true),
        &[
            Value::String(file.to_vec()),
            Value::String(to.to_vec()),
            Value::Array(sorted_dirs),
            Value::Float(required_space),
        ],
    )
}

/// `unzip_file( $file, $to )` (`wp-admin/includes/file.php`).
pub(crate) fn unzip_file<C: HookContext>(
    ctx: &mut C,
    fs: Option<&FsDirect>,
    file: &[u8],
    to: &[u8],
) -> Value {
    let Some(fs) = fs else {
        return wp_error("fs_unavailable", "Could not access filesystem.", None);
    };
    let to_slash = wprs_formatting::strings::trailingslashit(to);
    let mut needed_dirs: Vec<Vec<u8>> = Vec::new();
    if !fs.is_dir(&to_slash) {
        let untrail = wprs_formatting::strings::untrailingslashit(&to_slash);
        let parts: Vec<&[u8]> = untrail.split(|&b| b == b'/' || b == b'\\').collect();
        for i in (0..parts.len()).rev() {
            if parts[i].is_empty() {
                continue;
            }
            let dir = parts[..=i].join(&b'/');
            if dir.len() == 2 && dir[0].is_ascii_alphabetic() && dir[1] == b':' {
                continue;
            }
            if !fs.is_dir(&dir) {
                needed_dirs.push(dir);
            } else {
                break;
            }
        }
    }

    let use_ziparchive = apply_filters(ctx, "unzip_file_use_ziparchive", Value::Bool(true), &[]);
    if use_ziparchive.to_bool() {
        let result = _unzip_file_ziparchive(ctx, fs, file, &to_slash, needed_dirs.clone());
        if matches!(result, Value::Bool(true)) {
            return result;
        }
        if let Value::Object {
            ref class,
            ref properties,
        } = result
            && class == "WP_Error"
        {
            let is_incompat = matches!(
                properties.get(&key("errors")),
                Some(Value::Array(errs)) if errs.get(&key("incompatible_archive")).is_some()
            );
            if !is_incompat {
                return result;
            }
        }
    }
    _unzip_file_pclzip(ctx, fs, file, &to_slash, needed_dirs)
}

/// `request_filesystem_credentials(...)` (`wp-admin/includes/file.php`).
/// Returns `(return_value, echoed_html)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn request_filesystem_credentials(
    ctx: &mut Ctx,
    form_post: &[u8],
    fs_type: &[u8],
    error: &Value,
    context: &[u8],
    extra_fields: &Value,
    allow_relaxed: bool,
    pagenow: &str,
) -> (Value, Vec<u8>) {
    let req_cred = apply_filters(
        ctx,
        "request_filesystem_credentials",
        text(""),
        &[
            Value::String(form_post.to_vec()),
            Value::String(fs_type.to_vec()),
            error.clone(),
            Value::String(context.to_vec()),
            extra_fields.clone(),
            Value::Bool(allow_relaxed),
        ],
    );
    if !matches!(&req_cred, Value::String(s) if s.is_empty()) {
        return (req_cred, Vec::new());
    }

    let method = if fs_type.is_empty() {
        fsd::get_filesystem_method(
            ctx,
            &Value::Array(PhpArray::new()),
            context,
            allow_relaxed,
            b"/tmp",
        )
        .to_string_bytes()
    } else {
        fs_type.to_vec()
    };

    if method == b"direct" {
        return (Value::Bool(true), Vec::new());
    }

    let mut credentials = PhpArray::new();
    credentials.insert(key("hostname"), text(""));
    credentials.insert(key("username"), text(""));
    credentials.insert(key("password"), text(""));
    credentials.insert(key("public_key"), text(""));
    credentials.insert(key("private_key"), text(""));
    credentials.insert(key("connection_type"), text("ftp"));

    let mut out = Vec::new();
    if error.to_bool() {
        let error_string = if let Value::Object {
            class, properties, ..
        } = error
            && class == "WP_Error"
        {
            let first_msg = properties
                .get(&key("errors"))
                .and_then(|v| match v {
                    Value::Array(a) => a.iter().next().map(|(_, m)| m),
                    _ => None,
                })
                .and_then(|v| match v {
                    Value::Array(a) => a.iter().next().map(|(_, m)| m.to_string_bytes()),
                    _ => None,
                })
                .unwrap_or_default();
            let esc = wprs_formatting::escaping::esc_html(ctx, &first_msg)
                .map(|v| v.to_string_bytes())
                .unwrap_or(first_msg);
            String::from_utf8_lossy(&esc).into_owned()
        } else {
            "<strong>Error:</strong> Could not connect to the server. Please verify the settings are correct.".to_owned()
        };
        out.extend_from_slice(
            format!("<div id=\"message\" class=\"notice error\"><p>{error_string}</p></div>")
                .as_bytes(),
        );
    }

    let mut types = PhpArray::new();
    types.insert(key("ftp"), text("FTP"));
    types.insert(key("ftps"), text("FTPS (SSL)"));

    let filtered_types = apply_filters(
        ctx,
        "fs_ftp_connection_types",
        Value::Array(types),
        &[
            Value::Array(credentials),
            Value::String(method),
            error.clone(),
            Value::String(context.to_vec()),
        ],
    );
    let types_arr = match filtered_types {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };

    let form_post_esc = wprs_formatting::url::esc_url(
        ctx,
        Value::String(form_post.to_vec()),
        Value::Null,
        text("display"),
    )
    .map(|v| v.to_string_bytes())
    .unwrap_or_else(|_| form_post.to_vec());
    let heading_tag = if pagenow == "plugins.php" || pagenow == "plugin-install.php" {
        "h1"
    } else {
        "h2"
    };
    let has_ftp = types_arr.get(&key("ftp")).is_some() || types_arr.get(&key("ftps")).is_some();
    let has_ssh = types_arr.get(&key("ssh")).is_some();
    let (label_user, label_pass, mid_text) = if has_ftp {
        if has_ssh {
            (
                "FTP/SSH Username",
                "FTP/SSH Password",
                "Please enter your FTP or SSH credentials to proceed. ",
            )
        } else {
            (
                "FTP Username",
                "FTP Password",
                "Please enter your FTP credentials to proceed. ",
            )
        }
    } else {
        ("Username", "Password", "")
    };

    out.extend_from_slice(b"<form action=\"");
    out.extend_from_slice(&form_post_esc);
    out.extend_from_slice(
        format!(
            "\" method=\"post\">\n\
<div id=\"request-filesystem-credentials-form\" class=\"request-filesystem-credentials-form\">\n\
\t<{heading_tag} id='request-filesystem-credentials-title'>Connection Information</{heading_tag}><p id=\"request-filesystem-credentials-desc\">\n\
\tTo perform the requested action, WPRS needs to access your web server. {mid_text}If you do not remember your credentials, you should contact your web host.</p>\n\
<label for=\"hostname\">\n\
\t<span class=\"field-title\">Hostname</span>\n\
\t<input name=\"hostname\" type=\"text\" id=\"hostname\" aria-describedby=\"request-filesystem-credentials-desc\" class=\"code\" placeholder=\"example: www.wordpress.org\" value=\"\" />\n\
</label>\n\
<div class=\"ftp-username\">\n\
\t<label for=\"username\">\n\
\t\t<span class=\"field-title\">{label_user}</span>\n\
\t\t<input name=\"username\" type=\"text\" id=\"username\" value=\"\" />\n\
\t</label>\n\
</div>\n\
<div class=\"ftp-password\">\n\
\t<label for=\"password\">\n\
\t\t<span class=\"field-title\">{label_pass}</span>\n\
\t\t<input name=\"password\" type=\"password\" id=\"password\" value=\"\" spellcheck=\"false\" />\n\
\t\tThis password will not be stored on the server.\t</label>\n\
</div>\n\
<fieldset>\n\
<legend>Connection Type</legend>\n\
\t"
        )
        .as_bytes(),
    );

    for (k, v) in types_arr.iter() {
        let name = match k {
            Key::String(s) => s.clone(),
            Key::Int(n) => n.to_string().into_bytes(),
        };
        let name_esc_bytes = wprs_formatting::escaping::esc_attr(ctx, &name)
            .map(|v| v.to_string_bytes())
            .unwrap_or_else(|_| name.clone());
        let name_esc = String::from_utf8_lossy(&name_esc_bytes).into_owned();
        let label = String::from_utf8_lossy(&v.to_string_bytes()).into_owned();
        let checked = if name == b"ftp" {
            " checked='checked'"
        } else {
            ""
        };
        out.extend_from_slice(
            format!(
                "\t<label for=\"{name_esc}\">\n\
\t\t<input type=\"radio\" name=\"connection_type\" id=\"{name_esc}\" value=\"{name_esc}\" {checked}  />\n\
\t\t{label}\t</label>\n\
\t\t"
            )
            .as_bytes(),
        );
    }

    out.extend_from_slice(b"</fieldset>\n\t");

    if has_ssh {
        out.extend_from_slice(
            b"<fieldset id=\"ssh-keys\" class=\"hidden\">\n\
<legend>Authentication Keys</legend>\n\
<label for=\"public_key\">\n\
\t<span class=\"field-title\">Public Key:</span>\n\
\t<input name=\"public_key\" type=\"text\" id=\"public_key\" aria-describedby=\"auth-keys-desc\" value=\"\" />\n\
</label>\n\
<label for=\"private_key\">\n\
\t<span class=\"field-title\">Private Key:</span>\n\
\t<input name=\"private_key\" type=\"text\" id=\"private_key\" value=\"\" />\n\
</label>\n\
<p id=\"auth-keys-desc\">Enter the location on the server where the public and private keys are located. If a passphrase is needed, enter that in the password field above.</p>\n\
</fieldset>\n\t\t",
        );
    }

    let nonce_val = page::nonce(ctx, "filesystem-credentials").unwrap_or_default();
    out.extend_from_slice(
        format!(
            "\t<p class=\"request-filesystem-credentials-action-buttons\">\n\
\t\t<input type=\"hidden\" id=\"_fs_nonce\" name=\"_fs_nonce\" value=\"{nonce_val}\" />\t\t<button class=\"button cancel-button\" data-js-action=\"close\" type=\"button\">Cancel</button>\n\
\t\t<input type=\"submit\" name=\"upgrade\" id=\"upgrade\" class=\"button button-primary\" value=\"Proceed\"  />\t</p>\n\
</div>\n\
</form>\n\t"
        )
        .as_bytes(),
    );

    (Value::Bool(false), out)
}

/// `wp_print_request_filesystem_credentials_modal()` (`wp-admin/includes/file.php`).
pub(crate) fn wp_print_request_filesystem_credentials_modal(
    ctx: &mut Ctx,
    pagenow: &str,
) -> Vec<u8> {
    let method =
        fsd::get_filesystem_method(ctx, &Value::Array(PhpArray::new()), b"", false, b"/tmp")
            .to_string_bytes();
    let admin_url = login::admin_url(ctx, "", "admin").unwrap_or_default();
    let (stored, _) = request_filesystem_credentials(
        ctx,
        &admin_url,
        b"",
        &Value::Bool(false),
        b"",
        &Value::Null,
        false,
        pagenow,
    );
    if method == b"direct" || stored.to_bool() {
        return Vec::new();
    }
    let site_url = login::site_url(ctx, "", None).unwrap_or_default();
    let (_, form_html) = request_filesystem_credentials(
        ctx,
        &site_url,
        b"",
        &Value::Bool(false),
        b"",
        &Value::Null,
        false,
        pagenow,
    );
    let mut out = b"\t<div id=\"request-filesystem-credentials-dialog\" class=\"notification-dialog-wrap request-filesystem-credentials-dialog\">\n\
\t\t<div class=\"notification-dialog-background\"></div>\n\
\t\t<div class=\"notification-dialog\" role=\"dialog\" aria-labelledby=\"request-filesystem-credentials-title\" tabindex=\"0\">\n\
\t\t\t<div class=\"request-filesystem-credentials-dialog-content\">\n\
\t\t\t\t"
    .to_vec();
    out.extend_from_slice(&form_html);
    out.extend_from_slice(
        b"\t\t\t</div>\n\
\t\t</div>\n\
\t</div>\n\t",
    );
    out
}

/// `wp_underscore_audio_template()` (`wp-includes/media-template.php`).
pub(crate) fn wp_underscore_audio_template<C: HookContext + wprs_theme::ThemeContext>(
    ctx: &mut C,
) -> Vec<u8> {
    let exts_val = wprs_theme::media_filters::wp_get_audio_extensions(ctx);
    let mut out = b"<audio style=\"visibility: hidden\"\n\
\tcontrols\n\
\tclass=\"wp-audio-shortcode\"\n\
\twidth=\"{{ _.isUndefined( data.model.width ) ? 400 : data.model.width }}\"\n\
\tpreload=\"{{ _.isUndefined( data.model.preload ) ? 'none' : data.model.preload }}\"\n\
\t<#\n\
\t\tif ( ! _.isUndefined( data.model.autoplay ) && data.model.autoplay ) {\n\
\t\t#> autoplay<#\n\
\t}\n\
\t\tif ( ! _.isUndefined( data.model.loop ) && data.model.loop ) {\n\
\t\t#> loop<#\n\
\t}\n\
\t#>\n\
>\n\
\t<# if ( ! _.isEmpty( data.model.src ) ) { #>\n\
\t<source src=\"{{ data.model.src }}\" type=\"{{ wp.media.view.settings.embedMimes[ data.model.src.split('.').pop() ] }}\" />\n\
\t<# } #>\n\n\t"
    .to_vec();

    if let Value::Array(exts) = exts_val {
        for (_, ext) in exts.iter() {
            let t = String::from_utf8_lossy(&ext.to_string_bytes()).into_owned();
            out.extend_from_slice(
                format!(
                    "\t<# if ( ! _.isEmpty( data.model.{t} ) ) {{ #>\n\
\t<source src=\"{{{{ data.model.{t} }}}}\" type=\"{{{{ wp.media.view.settings.embedMimes[ '{t}' ] }}}}\" />\n\
\t<# }} #>\n\
\t\t"
                )
                .as_bytes(),
            );
        }
    }
    out.extend_from_slice(b"</audio>\n\t");
    out
}

/// `wp_underscore_video_template()` (`wp-includes/media-template.php`).
pub(crate) fn wp_underscore_video_template<C: HookContext + wprs_theme::ThemeContext>(
    ctx: &mut C,
) -> Vec<u8> {
    let exts_val = wprs_theme::media_filters::wp_get_video_extensions(ctx);
    let mut out = b"<#  var w_rule = '', classes = [],\n\
\t\tw, h, settings = wp.media.view.settings,\n\
\t\tisYouTube = isVimeo = false;\n\n\
\tif ( ! _.isEmpty( data.model.src ) ) {\n\
\t\tisYouTube = data.model.src.match(/youtube|youtu\\.be/);\n\
\t\tisVimeo = -1 !== data.model.src.indexOf('vimeo');\n\
\t}\n\n\
\tif ( settings.contentWidth && data.model.width >= settings.contentWidth ) {\n\
\t\tw = settings.contentWidth;\n\
\t} else {\n\
\t\tw = data.model.width;\n\
\t}\n\n\
\tif ( w !== data.model.width ) {\n\
\t\th = Math.ceil( ( data.model.height * w ) / data.model.width );\n\
\t} else {\n\
\t\th = data.model.height;\n\
\t}\n\n\
\tif ( w ) {\n\
\t\tw_rule = 'width: ' + w + 'px; ';\n\
\t}\n\n\
\tif ( isYouTube ) {\n\
\t\tclasses.push( 'youtube-video' );\n\
\t}\n\n\
\tif ( isVimeo ) {\n\
\t\tclasses.push( 'vimeo-video' );\n\
\t}\n\n\
#>\n\
<div style=\"{{ w_rule }}\" class=\"wp-video\">\n\
<video controls\n\
\tclass=\"wp-video-shortcode {{ classes.join( ' ' ) }}\"\n\
\t<# if ( w ) { #>width=\"{{ w }}\"<# } #>\n\
\t<# if ( h ) { #>height=\"{{ h }}\"<# } #>\n\
\t\t\t<#\n\
\t\tif ( ! _.isUndefined( data.model.poster ) && data.model.poster ) {\n\
\t\t\t#> poster=\"{{ data.model.poster }}\"<#\n\
\t\t} #>\n\
\t\t\tpreload\t\t\t=\"{{ _.isUndefined( data.model.preload ) ? 'metadata' : data.model.preload }}\"\n\
\t\t\t\t<#\n\
\t\tif ( ! _.isUndefined( data.model.autoplay ) && data.model.autoplay ) {\n\
\t\t#> autoplay<#\n\
\t}\n\
\t\tif ( ! _.isUndefined( data.model.loop ) && data.model.loop ) {\n\
\t\t#> loop<#\n\
\t}\n\
\t#>\n\
>\n\
\t<# if ( ! _.isEmpty( data.model.src ) ) {\n\
\t\tif ( isYouTube ) { #>\n\
\t\t<source src=\"{{ data.model.src }}\" type=\"video/youtube\" />\n\
\t\t<# } else if ( isVimeo ) { #>\n\
\t\t<source src=\"{{ data.model.src }}\" type=\"video/vimeo\" />\n\
\t\t<# } else { #>\n\
\t\t<source src=\"{{ data.model.src }}\" type=\"{{ settings.embedMimes[ data.model.src.split('.').pop() ] }}\" />\n\
\t\t<# }\n\
\t} #>\n\n\t"
    .to_vec();

    if let Value::Array(exts) = exts_val {
        for (_, ext) in exts.iter() {
            let t = String::from_utf8_lossy(&ext.to_string_bytes()).into_owned();
            out.extend_from_slice(
                format!(
                    "\t<# if ( data.model.{t} ) {{ #>\n\
\t<source src=\"{{{{ data.model.{t} }}}}\" type=\"{{{{ settings.embedMimes[ '{t}' ] }}}}\" />\n\
\t<# }} #>\n\
\t"
                )
                .as_bytes(),
            );
        }
    }
    out.extend_from_slice(b"\t{{{ data.model.content }}}\n</video>\n</div>\n\t");
    out
}
