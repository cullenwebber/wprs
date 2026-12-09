//! Pure helpers from pinned `wp-admin/includes/file.php`: the editable file type
//! lists, trusted signing keys, upload error array, checksum verification and
//! directory listing.

use super::page;
use crate::{Ctx, login};
use wprs_hooks::{HookContext, apply_filters};
use wprs_php::{Key, PhpArray, Value};

const DEFAULT_EDITABLE_TYPES: [&str; 33] = [
    "bash", "conf", "css", "diff", "htm", "html", "http", "inc", "include", "js", "mjs", "json",
    "jsx", "less", "md", "patch", "php", "php3", "php4", "php5", "php7", "phps", "phtml", "sass",
    "scss", "sh", "sql", "svg", "text", "txt", "xml", "yaml", "yml",
];

fn string_list(items: &[&str]) -> Value {
    let mut arr = PhpArray::new();
    for (i, item) in items.iter().enumerate() {
        arr.insert(Key::Int(i as i64), Value::String(item.as_bytes().to_vec()));
    }
    Value::Array(arr)
}

/// PHP `(array) $value`.
fn cast_array(value: Value) -> PhpArray {
    match value {
        Value::Array(a) => a,
        Value::Null => PhpArray::new(),
        Value::Object { properties, .. } => properties,
        scalar => {
            let mut arr = PhpArray::new();
            arr.insert(Key::Int(0), scalar);
            arr
        }
    }
}

/// `wp_get_plugin_file_editable_extensions( $plugin )`.
pub(crate) fn wp_get_plugin_file_editable_extensions<C: HookContext>(
    ctx: &mut C,
    plugin: &Value,
) -> Value {
    let filtered = apply_filters(
        ctx,
        "editable_extensions",
        string_list(&DEFAULT_EDITABLE_TYPES),
        std::slice::from_ref(plugin),
    );
    Value::Array(cast_array(filtered))
}

/// `wp_get_theme_file_editable_extensions( $theme )`.
pub(crate) fn wp_get_theme_file_editable_extensions<C: HookContext>(
    ctx: &mut C,
    theme: &Value,
) -> Value {
    let defaults = string_list(&DEFAULT_EDITABLE_TYPES);
    let file_types = apply_filters(
        ctx,
        "wp_theme_editor_filetypes",
        defaults.clone(),
        std::slice::from_ref(theme),
    );
    // array_unique( array_merge( $file_types, $default_types ) ): keeps the first
    // occurrence of every value (loose string comparison), renumbering the keys.
    let mut merged: Vec<Value> = Vec::new();
    for source in [cast_array(file_types), cast_array(defaults)] {
        for (key, value) in source.iter() {
            match key {
                Key::Int(_) => merged.push((*value).clone()),
                Key::String(_) => merged.push((*value).clone()),
            }
        }
    }
    let mut seen: Vec<Vec<u8>> = Vec::new();
    let mut out = PhpArray::new();
    for (index, value) in merged.into_iter().enumerate() {
        let key = value.to_string_bytes();
        if !seen.contains(&key) {
            seen.push(key);
            out.insert(Key::Int(index as i64), value);
        }
    }
    Value::Array(out)
}

/// `wp_trusted_keys()`; the temporary key expired on 2021-04-01.
pub(crate) fn wp_trusted_keys<C: HookContext>(ctx: &mut C, now: i64) -> Value {
    let mut keys = PhpArray::new();
    if now < 1_617_235_200 {
        keys.insert(
            Key::Int(0),
            Value::String(b"fRPyrxb/MvVLbdsYi+OOEv4xc+Eqpsj+kkAS6gNOkI0=".to_vec()),
        );
    }
    apply_filters(ctx, "wp_trusted_keys", Value::Array(keys), &[])
}

fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn base64_decode_lenient(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in input {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    out
}

fn bin2hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `verify_file_md5( $filename, $expected_md5 )`; the `WP_Error` for a mismatch.
pub(crate) fn verify_file_md5(filename: &[u8], expected_md5: &[u8]) -> Value {
    let expected_raw: Vec<u8> = match expected_md5.len() {
        32 => {
            let digits: Vec<Option<u8>> = expected_md5.iter().map(|c| hex_digit(*c)).collect();
            digits
                .chunks(2)
                .map(|pair| pair[0].unwrap_or(0) << 4 | pair[1].unwrap_or(0))
                .collect()
        }
        24 => base64_decode_lenient(expected_md5),
        _ => return Value::Bool(false),
    };
    let path = String::from_utf8_lossy(filename).into_owned();
    let file_md5: Vec<u8> = match std::fs::read(&path) {
        Ok(data) => {
            let hex = wprs_php::functions::md5_hex(&data);
            hex.as_bytes()
                .chunks(2)
                .map(|pair| hex_digit(pair[0]).unwrap_or(0) << 4 | hex_digit(pair[1]).unwrap_or(0))
                .collect()
        }
        Err(_) => Vec::new(),
    };
    if file_md5 == expected_raw {
        return Value::Bool(true);
    }
    let message = format!(
        "The checksum of the file ({}) does not match the expected checksum value ({}).",
        bin2hex(&file_md5),
        bin2hex(&expected_raw)
    );
    let mut messages = PhpArray::new();
    messages.insert(Key::Int(0), Value::String(message.into_bytes()));
    let mut errors = PhpArray::new();
    errors.insert(
        Key::from_bytes(b"md5_mismatch".to_vec()),
        Value::Array(messages),
    );
    let mut properties = PhpArray::new();
    properties.insert(Key::from_bytes(b"errors".to_vec()), Value::Array(errors));
    properties.insert(
        Key::from_bytes(b"error_data".to_vec()),
        Value::Array(PhpArray::new()),
    );
    properties.insert(
        Key::from_bytes(b"\0*\0additional_data".to_vec()),
        Value::Array(PhpArray::new()),
    );
    Value::Object {
        class: "WP_Error".to_owned(),
        properties,
    }
}

/// `list_files( $folder = '', $levels = 100, $exclusions = array(), $include_hidden = false )`.
pub(crate) fn list_files(
    folder: &[u8],
    levels: i64,
    exclusions: &[Vec<u8>],
    include_hidden: bool,
) -> Value {
    if folder.is_empty() {
        return Value::Bool(false);
    }
    let mut folder = folder.to_vec();
    // trailingslashit( $folder ): untrailingslashit() then "/".
    while matches!(folder.last(), Some(b'/' | b'\\')) {
        folder.pop();
    }
    folder.push(b'/');
    if levels == 0 {
        return Value::Bool(false);
    }
    let mut files: Vec<Vec<u8>> = Vec::new();
    let folder_path = String::from_utf8_lossy(&folder).into_owned();
    if let Ok(entries) = std::fs::read_dir(&folder_path) {
        for entry in entries.flatten() {
            let name = wprs_php::os_str_to_bytes(&entry.file_name());
            if (!include_hidden && name.first() == Some(&b'.')) || exclusions.contains(&name) {
                continue;
            }
            let mut full = folder.clone();
            full.extend_from_slice(&name);
            let is_dir = std::fs::metadata(String::from_utf8_lossy(&full).as_ref())
                .is_ok_and(|m| m.is_dir());
            if is_dir {
                match list_files(&full, levels - 1, &[], include_hidden) {
                    Value::Array(nested) if nested.iter().next().is_some() => {
                        files.extend(nested.iter().map(|(_, v)| v.to_string_bytes()));
                    }
                    _ => {
                        let mut dir = full;
                        dir.push(b'/');
                        files.push(dir);
                    }
                }
            } else {
                files.push(full);
            }
        }
    }
    let mut out = PhpArray::new();
    for (i, file) in files.into_iter().enumerate() {
        out.insert(Key::Int(i as i64), Value::String(file));
    }
    Value::Array(out)
}

/// `$wp_file_descriptions`.
const FILE_DESCRIPTIONS: [(&str, &str); 43] = [
    ("functions.php", "Theme Functions"),
    ("header.php", "Theme Header"),
    ("footer.php", "Theme Footer"),
    ("sidebar.php", "Sidebar"),
    ("comments.php", "Comments"),
    ("searchform.php", "Search Form"),
    ("404.php", "404 Template"),
    ("link.php", "Links Template"),
    ("theme.json", "Theme Styles & Block Settings"),
    ("index.php", "Main Index Template"),
    ("archive.php", "Archives"),
    ("author.php", "Author Template"),
    ("taxonomy.php", "Taxonomy Template"),
    ("category.php", "Category Template"),
    ("tag.php", "Tag Template"),
    ("home.php", "Posts Page"),
    ("search.php", "Search Results"),
    ("date.php", "Date Template"),
    ("singular.php", "Singular Template"),
    ("single.php", "Single Post"),
    ("page.php", "Single Page"),
    ("front-page.php", "Homepage"),
    ("privacy-policy.php", "Privacy Policy Page"),
    ("attachment.php", "Attachment Template"),
    ("image.php", "Image Attachment Template"),
    ("video.php", "Video Attachment Template"),
    ("audio.php", "Audio Attachment Template"),
    ("application.php", "Application Attachment Template"),
    ("embed.php", "Embed Template"),
    ("embed-404.php", "Embed 404 Template"),
    ("embed-content.php", "Embed Content Template"),
    ("header-embed.php", "Embed Header Template"),
    ("footer-embed.php", "Embed Footer Template"),
    ("style.css", "Stylesheet"),
    ("editor-style.css", "Visual Editor Stylesheet"),
    ("editor-style-rtl.css", "Visual Editor RTL Stylesheet"),
    ("rtl.css", "RTL Stylesheet"),
    ("my-hacks.php", "my-hacks.php (legacy hacks support)"),
    (".htaccess", ".htaccess (for rewrite rules )"),
    ("wp-layout.css", "Stylesheet"),
    ("wp-comments.php", "Comments Template"),
    ("wp-comments-popup.php", "Popup Comments Template"),
    ("comments-popup.php", "Popup Comments"),
];

/// PHP `basename()`.
fn php_basename(path: &[u8]) -> Vec<u8> {
    let mut end = path.len();
    while end > 0 && path[end - 1] == b'/' {
        end -= 1;
    }
    let trimmed = &path[..end];
    let start = trimmed
        .iter()
        .rposition(|c| *c == b'/')
        .map_or(0, |i| i + 1);
    trimmed[start..].to_vec()
}

/// `get_file_description( $file )` with the `$allowed_files` global passed in.
pub(crate) fn get_file_description(file: &[u8], allowed_files: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    // pathinfo( $file, PATHINFO_DIRNAME ): "." when there is no slash.
    let dirname_is_dot = match file.iter().rposition(|c| *c == b'/') {
        None => true,
        Some(0) => false,
        Some(i) => &file[..i] == b".",
    };
    let base = php_basename(file);
    if dirname_is_dot
        && let Some((_, text)) = FILE_DESCRIPTIONS
            .iter()
            .find(|(k, _)| k.as_bytes() == base.as_slice())
    {
        return text.as_bytes().to_vec();
    }
    let file_path = allowed_files
        .iter()
        .find(|(k, _)| k == file)
        .map(|(_, v)| String::from_utf8_lossy(v).into_owned());
    if let Some(path) = file_path
        && std::path::Path::new(&path).is_file()
        && let Ok(data) = std::fs::read(&path)
    {
        // preg_match( '|Template Name:(.*)$|mi' ): first line holding the label, case-insensitively.
        let needle = b"template name:";
        let mut line_start = 0;
        while line_start <= data.len() {
            let line_end = data[line_start..]
                .iter()
                .position(|c| *c == b'\n')
                .map_or(data.len(), |p| line_start + p);
            let line = &data[line_start..line_end];
            if let Some(at) = line
                .windows(needle.len())
                .position(|w| w.eq_ignore_ascii_case(needle))
            {
                let mut out =
                    wprs_php::functions_php::_cleanup_header_comment(&line[at + needle.len()..]);
                out.extend_from_slice(b" Page Template");
                return out;
            }
            if line_end >= data.len() {
                break;
            }
            line_start = line_end + 1;
        }
    }
    php_trim_bytes(&base)
}

fn php_trim_bytes(value: &[u8]) -> Vec<u8> {
    let is_ws = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = value.iter().position(|c| !is_ws(c)).unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|c| !is_ws(c))
        .map_or(start, |i| i + 1);
    value[start..end].to_vec()
}

/// `wp_print_file_editor_templates()` (echoed output).
pub(crate) fn wp_print_file_editor_templates() -> Vec<u8> {
    r#"	<script type="text/html" id="tmpl-wp-file-editor-notice">
		<div class="notice inline notice-{{ data.type || 'info' }} {{ data.alt ? 'notice-alt' : '' }} {{ data.dismissible ? 'is-dismissible' : '' }} {{ data.classes || '' }}">
			<# if ( 'php_error' === data.code ) { #>
				<p>
					Your PHP code changes were not applied due to an error on line {{ data.line }} of file {{ data.file }}. Please fix and try saving again.				</p>
				<pre>{{ data.message }}</pre>
			<# } else if ( 'file_not_writable' === data.code ) { #>
				<p>
					You need to make this file writable before you can save your changes. See <a href="https://developer.wordpress.org/advanced-administration/server/file-permissions/">Changing File Permissions</a> for more information.				</p>
			<# } else { #>
				<p>{{ data.message || data.code }}</p>

				<# if ( 'lint_errors' === data.code ) { #>
					<p>
						<# var elementId = 'el-' + String( Math.random() ); #>
						<input id="{{ elementId }}"  type="checkbox">
						<label for="{{ elementId }}">Update anyway, even though it might break your site?</label>
					</p>
				<# } #>
			<# } #>
			<# if ( data.dismissible ) { #>
				<button type="button" class="notice-dismiss"><span class="screen-reader-text">
					Dismiss				</span></button>
			<# } #>
		</div>
	</script>
	"#
    .as_bytes()
    .to_vec()
}

/// ASCII case-insensitive position of the last occurrence of `needle` in `haystack` (`strripos`).
fn strripos(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    (0..=haystack.len() - needle.len())
        .rev()
        .find(|&at| haystack[at..at + needle.len()].eq_ignore_ascii_case(needle))
}

/// `str_ireplace( $search, '', $subject )`.
fn str_ireplace_remove(search: &[u8], subject: &[u8]) -> Vec<u8> {
    if search.is_empty() {
        return subject.to_vec();
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at < subject.len() {
        if subject.len() - at >= search.len()
            && subject[at..at + search.len()].eq_ignore_ascii_case(search)
        {
            at += search.len();
        } else {
            out.push(subject[at]);
            at += 1;
        }
    }
    out
}

/// `get_home_path()`; `abspath` is `ABSPATH` and `script_filename` is `$_SERVER['SCRIPT_FILENAME']`.
pub(crate) fn get_home_path(
    ctx: &mut Ctx,
    abspath: &[u8],
    script_filename: &[u8],
) -> super::Result<Vec<u8>> {
    let home = page::option_bytes(ctx, "home")?;
    let home = login::set_url_scheme(ctx, &home, Some("http"))?;
    let siteurl = page::option_bytes(ctx, "siteurl")?;
    let siteurl = login::set_url_scheme(ctx, &siteurl, Some("http"))?;
    let home_path = if !home.is_empty() && !home.eq_ignore_ascii_case(&siteurl) {
        let rel = str_ireplace_remove(&home, &siteurl);
        let normalised: Vec<u8> = script_filename
            .iter()
            .map(|&b| if b == b'\\' { b'/' } else { b })
            .collect();
        let needle = wprs_formatting::strings::trailingslashit(&rel);
        let head = strripos(&normalised, &needle).map_or(&[][..], |pos| &script_filename[..pos]);
        wprs_formatting::strings::trailingslashit(head)
    } else {
        abspath.to_vec()
    };
    Ok(home_path
        .iter()
        .map(|&b| if b == b'\\' { b'/' } else { b })
        .collect())
}

/// `validate_file_to_edit( $file, $allowed_files )`: the file, `None` for an absolute Windows drive
/// path, or the `wp_die()` message when the file may not be edited.
pub(crate) fn validate_file_to_edit(
    file: &[u8],
    allowed_files: &[Vec<u8>],
) -> std::result::Result<Option<Vec<u8>>, Vec<u8>> {
    match wprs_php::functions_php::validate_file(file, allowed_files) {
        0 => Ok(Some(file.to_vec())),
        1 | 3 => Err(b"Sorry, that file cannot be edited.".to_vec()),
        _ => Ok(None),
    }
}
