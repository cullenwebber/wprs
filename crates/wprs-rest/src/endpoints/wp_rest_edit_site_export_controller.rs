//! WP_REST_Edit_Site_Export_Controller (`GET /wp-block-editor/v1/export`)
//! and `wp_generate_block_templates_export_file()` from
//! `wp-includes/block-template-utils.php` (WordPress 7.1.4).

use crate::{Outcome, RestContext, RestError, RestResponse};
use indexmap::IndexMap;
use std::path::Path;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::wp_query::post_field;

/// Directories and files ignored when copying the active theme directory into
/// an export ZIP (`wp_is_theme_directory_ignored()`).
const IGNORED_THEME_DIRECTORIES: &[&str] = &[
    ".DS_Store",
    ".svn",
    ".git",
    ".hg",
    ".bzr",
    "node_modules",
    "vendor",
    ".env",
];

/// `wp_is_theme_directory_ignored( $path )`.
///
/// Checks every path component at any nesting depth so nested `.git`, `.svn`,
/// `.hg`, `node_modules`, `.env*`, or SQLite files cannot leak into theme exports.
pub fn wp_is_theme_directory_ignored(path: &str) -> bool {
    path.split(['/', '\\']).any(|component| {
        if component.is_empty() {
            return false;
        }
        IGNORED_THEME_DIRECTORIES.contains(&component)
            || component.eq_ignore_ascii_case(".env")
            || component
                .get(..5)
                .is_some_and(|p| p.eq_ignore_ascii_case(".env."))
            || component.ends_with(".sqlite")
            || component.ends_with(".sqlite3")
    })
}

/// `_remove_theme_attribute_from_template_part_block()` applied via
/// `traverse_and_serialize_blocks( parse_blocks( $content ), ... )`.
pub fn remove_theme_attribute_from_template_part_blocks(
    content: &[u8],
) -> Result<Vec<u8>, RestError> {
    let blocks = wprs_blocks::Parser::new(content).parse();
    let mut pre = |block: &mut wprs_blocks::Block,
                   _parent: Option<&mut wprs_blocks::Block>,
                   _prev: Option<&wprs_blocks::Block>|
     -> Vec<u8> {
        if block.name.as_deref() == Some(b"core/template-part")
            && let Value::Array(attrs) = &mut block.attrs
        {
            attrs.remove(&Key::from_bytes(b"theme".to_vec()));
        }
        Vec::new()
    };
    wprs_blocks::serialize::traverse_and_serialize_blocks(&blocks, Some(&mut pre), None)
        .map_err(|e| RestError::Unsupported(format!("serialize template blocks: {e:?}")))
}

/// Replace every leading run of 4 spaces on each line with a tab, matching
/// `preg_replace( '~(?:^|\G)\h{4}~m', "\t", $encoded )`.
fn indent_spaces_to_tabs(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for (i, line) in json.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let mut rest = line;
        while let Some(after) = rest.strip_prefix("    ") {
            out.push('\t');
            rest = after;
        }
        out.push_str(rest);
    }
    out
}

/// Convert `WP_Theme_JSON::get_data()` output into the exported `theme.json`
/// string: prepends `$schema` when `version` is truthy, encodes with
/// `JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE`,
/// and converts 4-space indentation to tabs.
pub fn format_export_theme_json(
    data: serde_json::Value,
    wp_version: &str,
) -> Result<String, RestError> {
    let php_data = Value::from_json(data);
    let arr = match php_data {
        Value::Array(a) => a,
        _ => PhpArray::new(),
    };

    let has_truthy_version = arr
        .get(&Key::from_bytes(b"version".to_vec()))
        .is_some_and(Value::to_bool);

    let root = if has_truthy_version {
        let short_ver: String = wp_version.chars().take(3).collect();
        let schema_url = format!("https://schemas.wp.org/wp/{short_ver}/theme.json");
        let mut merged = PhpArray::new();
        merged.insert(
            Key::from_bytes(b"$schema".to_vec()),
            Value::String(schema_url.into_bytes()),
        );
        for (k, v) in arr.iter() {
            merged.insert(k.clone(), v.clone());
        }
        Value::Array(merged)
    } else {
        Value::Array(arr)
    };

    // JSON_UNESCAPED_SLASHES (64) | JSON_PRETTY_PRINT (128) | JSON_UNESCAPED_UNICODE (256)
    const FLAGS: i64 = 64 | 128 | 256;
    let encoded = wprs_php::functions_php::wp_json_encode(&root, FLAGS, 512)
        .ok_or_else(|| RestError::Unsupported("failed to encode export theme.json".into()))?;
    let encoded_str = String::from_utf8(encoded)
        .map_err(|_| RestError::Unsupported("non-UTF-8 export theme.json".into()))?;
    Ok(indent_spaces_to_tabs(&encoded_str))
}

/// IEEE 802.3 CRC-32 (PKZIP standard).
fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Write a standard PKZIP archive (Store method 0, UTF-8 filenames, IEEE CRC-32)
/// containing empty directory entries (`dirs`) followed by `files`.
pub fn write_zip_archive<'a, I>(dirs: &[&str], files: I) -> Vec<u8>
where
    I: IntoIterator<Item = (&'a str, &'a [u8])>,
{
    struct CentralEntry {
        name: Vec<u8>,
        crc: u32,
        size: u32,
        local_offset: u32,
        external_attr: u32,
    }

    let mut out = Vec::new();
    let mut central = Vec::new();

    let mut push_entry = |name: &str, data: &[u8], is_dir: bool| {
        let name_bytes = name.as_bytes();
        let offset = out.len() as u32;
        let checksum = crc32(data);
        let size = data.len() as u32;

        // Local file header (30 bytes + name + data)
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes()); // signature
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed (2.0)
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 filename flag
        out.extend_from_slice(&0u16.to_le_bytes()); // compression method: Store (0)
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&checksum.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes()); // compressed size
        out.extend_from_slice(&size.to_le_bytes()); // uncompressed size
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.push(CentralEntry {
            name: name_bytes.to_vec(),
            crc: checksum,
            size,
            local_offset: offset,
            external_attr: if is_dir { 0x0000_0010 } else { 0 },
        });
    };

    for dir in dirs {
        let normalized = if dir.ends_with('/') {
            (*dir).to_string()
        } else {
            format!("{dir}/")
        };
        push_entry(&normalized, &[], true);
    }

    for (name, data) in files {
        push_entry(name, data, false);
    }

    let cd_offset = out.len() as u32;
    for entry in &central {
        out.extend_from_slice(&0x0201_4B50u32.to_le_bytes()); // central dir signature
        out.extend_from_slice(&20u16.to_le_bytes()); // version made by
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        out.extend_from_slice(&0u16.to_le_bytes()); // method: Store
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&entry.crc.to_le_bytes());
        out.extend_from_slice(&entry.size.to_le_bytes());
        out.extend_from_slice(&entry.size.to_le_bytes());
        out.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(&0u16.to_le_bytes()); // comment len
        out.extend_from_slice(&0u16.to_le_bytes()); // disk start
        out.extend_from_slice(&0u16.to_le_bytes()); // internal attr
        out.extend_from_slice(&entry.external_attr.to_le_bytes());
        out.extend_from_slice(&entry.local_offset.to_le_bytes());
        out.extend_from_slice(&entry.name);
    }
    let cd_size = (out.len() as u32).saturating_sub(cd_offset);
    let count = central.len() as u16;

    // End of central directory record (22 bytes)
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk number
    out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len

    out
}

/// Read back entries from a Store-compressed PKZIP archive (verifying CRC-32).
pub fn read_zip_archive(
    bytes: &[u8],
) -> Result<std::collections::BTreeMap<String, Vec<u8>>, String> {
    let mut entries = std::collections::BTreeMap::new();
    let mut pos = 0usize;
    while pos + 4 <= bytes.len() {
        let sig = u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]);
        if sig == 0x0201_4B50 || sig == 0x0605_4B50 {
            break;
        }
        if sig != 0x0403_4B50 {
            return Err(format!("unexpected zip signature 0x{sig:08x} at {pos}"));
        }
        if pos + 30 > bytes.len() {
            return Err("truncated local file header".into());
        }
        let method = u16::from_le_bytes([bytes[pos + 8], bytes[pos + 9]]);
        if method != 0 {
            return Err(format!("unsupported compression method {method}"));
        }
        let expected_crc = u32::from_le_bytes([
            bytes[pos + 14],
            bytes[pos + 15],
            bytes[pos + 16],
            bytes[pos + 17],
        ]);
        let comp_size = u32::from_le_bytes([
            bytes[pos + 18],
            bytes[pos + 19],
            bytes[pos + 20],
            bytes[pos + 21],
        ]) as usize;
        let name_len = u16::from_le_bytes([bytes[pos + 26], bytes[pos + 27]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let data_start = pos + 30 + name_len + extra_len;
        let data_end = data_start + comp_size;
        if data_end > bytes.len() {
            return Err("truncated local file data".into());
        }
        let name = String::from_utf8(bytes[pos + 30..pos + 30 + name_len].to_vec())
            .map_err(|_| "non-UTF-8 zip entry name".to_string())?;
        let data = bytes[data_start..data_end].to_vec();
        let actual_crc = crc32(&data);
        if actual_crc != expected_crc {
            return Err(format!(
                "CRC mismatch for {name}: expected 0x{expected_crc:08x}, got 0x{actual_crc:08x}"
            ));
        }
        entries.insert(name, data);
        pos = data_end;
    }
    Ok(entries)
}

fn collect_theme_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), RestError> {
    let Ok(canonical_root) = std::fs::canonicalize(root) else {
        return Ok(());
    };
    collect_theme_files_inner(root, &canonical_root, dir, out)
}

fn collect_theme_files_inner(
    root: &Path,
    canonical_root: &Path,
    dir: &Path,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), RestError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return Ok(()),
    };
    let mut paths: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        // Inspect with symlink_metadata so symlinks are never followed out of
        // the active theme root.
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .map_err(|e| RestError::Unsupported(format!("theme path prefix: {e}")))?;
        let rel_str = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if wp_is_theme_directory_ignored(&rel_str) {
            continue;
        }
        if meta.is_dir() {
            collect_theme_files_inner(root, canonical_root, &path, out)?;
        } else if meta.is_file() {
            let Ok(canonical_path) = std::fs::canonicalize(&path) else {
                continue;
            };
            if !canonical_path.starts_with(canonical_root) {
                continue;
            }
            if let Ok(bytes) = std::fs::read(&canonical_path) {
                out.push((rel_str, bytes));
            }
        }
    }
    Ok(())
}

/// Build the block-templates export ZIP archive for the active theme
/// (`wp_generate_block_templates_export_file()`).
///
/// Returns `(theme_name, zip_bytes)`.
pub fn export_theme_zip<C: RestContext>(
    ctx: &mut C,
    theme_dir_override: Option<&Path>,
) -> Result<(String, Vec<u8>), RestError> {
    let (stylesheet, bundled) = crate::global_styles::current_theme(ctx)?;

    let mut files: IndexMap<String, Vec<u8>> = IndexMap::new();

    // 1. Copy files from the active theme directory on disk.
    let disk_dir = match theme_dir_override {
        Some(p) => Some(p.to_path_buf()),
        None => ctx
            .uploads_basedir()
            .and_then(|u| u.parent().map(|p| p.join("themes").join(stylesheet))),
    };
    if let Some(ref theme_dir) = disk_dir
        && theme_dir.is_dir()
    {
        let mut collected = Vec::new();
        collect_theme_files(theme_dir, theme_dir, &mut collected)?;
        for (rel, bytes) in collected {
            files.insert(rel, bytes);
        }
    }

    // 2. Load resolved templates (stripping `theme` attr from `core/template-part` blocks).
    let query = wprs_theme::block_templates::TemplateQuery::default();
    let templates = wprs_theme::block_templates::get_block_templates(ctx, &query, "wp_template")?;
    for template in templates {
        let stripped =
            remove_theme_attribute_from_template_part_blocks(template.content.as_bytes())?;
        files.insert(format!("templates/{}.html", template.slug), stripped);
    }

    // 3. Load resolved template parts.
    let template_parts =
        wprs_theme::block_templates::get_block_templates(ctx, &query, "wp_template_part")?;
    for part in template_parts {
        files.insert(
            format!("parts/{}.html", part.slug),
            part.content.into_bytes(),
        );
    }

    // 4. Build merged theme.json (theme data without supports + user global styles).
    let mut tree = match bundled {
        Some(theme) => wprs_theme::theme_json::theme_data_without_supports(theme)?,
        None => serde_json::json!({ "version": 3 }),
    };

    if let Some(gs_id) = crate::global_styles::user_global_styles_post_id(ctx, stylesheet)?
        && let Some(post) = crate::posts::get_post(ctx, gs_id)?
    {
        let raw_content = post_field(&post, "post_content").unwrap_or_default();
        if let Ok(raw_json) = serde_json::from_slice::<serde_json::Value>(raw_content)
            && raw_json["isGlobalStylesUserThemeJSON"] == serde_json::Value::Bool(true)
        {
            let user_tree = match bundled {
                Some(theme) => wprs_theme::theme_json::user_raw_data(theme, raw_json)?,
                None => wprs_theme::theme_json::classic_user_raw_data(raw_json)?,
            };
            tree = wprs_theme::theme_json::merge_theme_json(tree, &user_tree)?;
        }
    }

    let data = wprs_theme::theme_json::get_data(&tree);
    let theme_json_str = format_export_theme_json(data, ctx.wp_version())?;
    files.insert("theme.json".to_string(), theme_json_str.into_bytes());

    let theme_name = Path::new(stylesheet)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(stylesheet)
        .to_string();

    let zip_bytes = write_zip_archive(
        &["templates/", "parts/"],
        files.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
    );
    Ok((theme_name, zip_bytes))
}

/// `WP_REST_Edit_Site_Export_Controller::export()`.
fn export<C: RestContext>(ctx: &mut C, _c: &crate::handlers::Call<'_>) -> Outcome {
    let (theme_name, zip_bytes) = export_theme_zip(ctx, None)?;
    let mut response = RestResponse::new(Value::Null);
    response.header("Content-Type", "application/zip".to_string(), true);
    response.header(
        "Content-Disposition",
        format!("attachment; filename={theme_name}.zip"),
        true,
    );
    response.header("Content-Length", zip_bytes.len().to_string(), true);
    response.raw_body = Some(zip_bytes);
    Ok(Ok(response))
}

/// Handlers registered by `WP_REST_Edit_Site_Export_Controller`.
pub(crate) fn handlers<C: RestContext + 'static>() -> Vec<crate::handlers::Handler<C>> {
    use crate::handlers::{Handler, READABLE};
    vec![Handler::new("/wp-block-editor/v1/export", READABLE, export)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignored_theme_directories() {
        assert!(wp_is_theme_directory_ignored(".git/config"));
        assert!(wp_is_theme_directory_ignored("sub/.git/config"));
        assert!(wp_is_theme_directory_ignored("assets/sub/.svn/entries"));
        assert!(wp_is_theme_directory_ignored("assets/.hg/store"));
        assert!(wp_is_theme_directory_ignored(".DS_Store"));
        assert!(wp_is_theme_directory_ignored("sub/.DS_Store"));
        assert!(wp_is_theme_directory_ignored("node_modules/pkg/index.js"));
        assert!(wp_is_theme_directory_ignored(
            "assets/node_modules/pkg/index.js"
        ));
        assert!(wp_is_theme_directory_ignored("vendor/autoload.php"));
        assert!(wp_is_theme_directory_ignored(".env"));
        assert!(wp_is_theme_directory_ignored("sub/.env.local"));
        assert!(wp_is_theme_directory_ignored("data/app.sqlite"));
        assert!(!wp_is_theme_directory_ignored("templates/home.html"));
        assert!(!wp_is_theme_directory_ignored("theme.json"));
        assert!(!wp_is_theme_directory_ignored("vendor-assets/style.css"));
    }

    #[test]
    fn collect_theme_files_skips_symlinks_and_nested_ignored_dirs() {
        let base = std::env::temp_dir().join(format!(
            "wprs-export-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let theme_dir = base.join("theme");
        let outside_dir = base.join("outside");
        std::fs::create_dir_all(theme_dir.join("sub/.git")).unwrap();
        std::fs::create_dir_all(theme_dir.join("assets/node_modules/pkg")).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        std::fs::write(theme_dir.join("style.css"), b"/* ok */").unwrap();
        std::fs::write(theme_dir.join("sub/.git/config"), b"secret-git").unwrap();
        std::fs::write(theme_dir.join("sub/.env"), b"DB_PASS=secret").unwrap();
        std::fs::write(
            theme_dir.join("assets/node_modules/pkg/index.js"),
            b"module.exports = 1;",
        )
        .unwrap();
        let outside_file = outside_dir.join("secret.txt");
        std::fs::write(&outside_file, b"outside-secret").unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside_file, theme_dir.join("link.txt")).unwrap();
            std::os::unix::fs::symlink(&outside_dir, theme_dir.join("link_dir")).unwrap();
        }

        let mut collected = Vec::new();
        collect_theme_files(&theme_dir, &theme_dir, &mut collected).unwrap();
        let names: Vec<&str> = collected.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["style.css"]);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn removes_theme_attr_from_template_part() {
        let input = br#"<!-- wp:template-part {"slug":"header","theme":"twentytwentyfive","tagName":"header"} /-->"#;
        let out = remove_theme_attribute_from_template_part_blocks(input).unwrap();
        let out_str = String::from_utf8(out).unwrap();
        assert_eq!(
            out_str,
            r#"<!-- wp:template-part {"slug":"header","tagName":"header"} /-->"#
        );
    }

    #[test]
    fn zip_round_trip() {
        let mut files = IndexMap::new();
        files.insert("theme.json".to_string(), b"{\"version\":3}".to_vec());
        files.insert("templates/index.html".to_string(), b"<p>hi</p>".to_vec());
        let bytes = write_zip_archive(
            &["templates/", "parts/"],
            files.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
        );
        let parsed = read_zip_archive(&bytes).unwrap();
        assert_eq!(parsed.get("templates/"), Some(&Vec::new()));
        assert_eq!(parsed.get("parts/"), Some(&Vec::new()));
        assert_eq!(parsed.get("theme.json"), Some(&b"{\"version\":3}".to_vec()));
        assert_eq!(
            parsed.get("templates/index.html"),
            Some(&b"<p>hi</p>".to_vec())
        );
    }
}
