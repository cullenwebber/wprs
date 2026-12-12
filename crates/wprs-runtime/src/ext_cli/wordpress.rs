use super::extract_zip_archive;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub(super) const SDK: &[(&str, &[u8])] = &[
    ("wprs.php", include_bytes!("../../../../sdk/php/wprs.php")),
    (
        "wp-compat.php",
        include_bytes!("../../../../sdk/php/wp-compat.php"),
    ),
    (
        "wp-compat-rest.php",
        include_bytes!("../../../../sdk/php/wp-compat-rest.php"),
    ),
    (
        "wp-compat-posts.php",
        include_bytes!("../../../../sdk/php/wp-compat-posts.php"),
    ),
];

const RESERVED_ROOT_NAMES: &[&str] = &[
    "wprs.php",
    "wp-compat.php",
    "wp-compat-rest.php",
    "wp-compat-posts.php",
    "plugin.php",
    "theme.php",
    "plugin.toml",
    "theme.toml",
    "plugin.wasm",
    "theme.wasm",
    "hooks.php",
];

pub(super) struct Source {
    pub files: BTreeMap<String, Vec<u8>>,
    pub templates: Vec<String>,
    main: String,
}

impl Source {
    pub fn read(path: &Path, theme: bool) -> Result<Self, String> {
        let meta = fs::metadata(path).map_err(|err| format!("read {}: {err}", path.display()))?;
        if !meta.is_file() || meta.len() > 32 * 1024 * 1024 {
            return Err("--wordpress expects a PHP file or ZIP up to 32 MiB".into());
        }
        let bytes = fs::read(path).map_err(|err| err.to_string())?;
        match path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("php")
                if bytes.len() <= 4 * 1024 * 1024
                    && bytes.windows(5).any(|window| window == b"<?php") =>
            {
                Ok(Self {
                    files: BTreeMap::from([("hooks.php".into(), bytes)]),
                    templates: Vec::new(),
                    main: "hooks.php".into(),
                })
            }
            Some("zip") => Self::archive(&bytes, theme),
            _ => Err(
                "--wordpress requires a ZIP or a PHP file with a <?php opening tag (4 MiB maximum)"
                    .into(),
            ),
        }
    }

    pub(super) fn archive(bytes: &[u8], theme: bool) -> Result<Self, String> {
        let entries = extract_zip_archive(bytes, 512, 32 * 1024 * 1024)?;
        let prefix = entries
            .first()
            .and_then(|(name, _)| name.split_once('/'))
            .map(|(folder, _)| format!("{folder}/"))
            .filter(|prefix| entries.iter().all(|(name, _)| name.starts_with(prefix)))
            .unwrap_or_default();
        let mut files = BTreeMap::new();
        let mut seen_lower = BTreeSet::new();
        let mut parent_dirs_lower = BTreeSet::new();
        let mut plugins = Vec::new();
        let mut templates = Vec::new();
        let mut count = SDK.len() + 1;
        let mut size = SDK.iter().map(|(_, bytes)| bytes.len()).sum::<usize>();
        for (name, data) in entries {
            // Skip macOS archive metadata and common VCS/editor dotfiles in downloaded ZIPs.
            if name.starts_with("__MACOSX/")
                || name.split('/').any(|part| {
                    matches!(
                        part,
                        ".DS_Store" | ".gitignore" | ".gitattributes" | ".editorconfig"
                    )
                })
            {
                continue;
            }
            if name.contains("..")
                || name.split('/').any(|part| {
                    part.is_empty()
                        || part.starts_with('.')
                        || !part
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
                })
            {
                return Err(format!("unsupported WordPress ZIP path: {name}"));
            }
            let rel = &name[prefix.len()..];
            let ext_lower = rel
                .rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_lowercase());
            let is_php = ext_lower.as_deref() == Some("php");
            if rel
                .split('/')
                .any(|part| matches!(part, "target" | "node_modules" | "views"))
                || (is_php && rel.split('/').any(|part| part == "assets"))
            {
                return Err(format!(
                    "file would not be mounted in the script sandbox: {rel}"
                ));
            }
            let target = match ext_lower.as_deref() {
                Some("php") => {
                    let stem = rel.rsplit_once('.').map_or(rel, |(stem, _)| stem);
                    count += 1;
                    size += data.len();
                    if count > 64 || size > 4 * 1024 * 1024 {
                        return Err("PHP bundle exceeds 64 files or 4 MiB".into());
                    }
                    if !stem.contains('/') {
                        if theme {
                            if !matches!(
                                stem.split('-').next(),
                                Some(
                                    "functions"
                                        | "header"
                                        | "footer"
                                        | "sidebar"
                                        | "comments"
                                        | "searchform"
                                )
                            ) {
                                templates.push(stem.to_owned());
                            }
                        } else if String::from_utf8_lossy(&data[..data.len().min(8192)])
                            .lines()
                            .any(|line| {
                                line.trim_start_matches([' ', '\t', '/', '*', '#', '@'])
                                    .to_ascii_lowercase()
                                    .starts_with("plugin name:")
                            })
                        {
                            plugins.push(format!("original/{rel}"));
                        }
                    }
                    format!("original/{rel}")
                }
                Some(
                    "css" | "js" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "woff" | "woff2"
                    | "txt" | "md" | "po" | "mo",
                ) => rel.to_owned(),
                None if matches!(rel, "LICENSE" | "README") => rel.to_owned(),
                _ => return Err(format!("unsupported file in WordPress ZIP: {rel}")),
            };
            if let Some(first) = target.split('/').next()
                && RESERVED_ROOT_NAMES
                    .iter()
                    .any(|reserved| first.eq_ignore_ascii_case(reserved))
            {
                return Err(format!("WordPress ZIP path collides with WPRS file: {rel}"));
            }
            let target_lower = target.to_ascii_lowercase();
            if !seen_lower.insert(target_lower.clone()) || parent_dirs_lower.contains(&target_lower)
            {
                return Err(format!("duplicate or colliding file: {rel}"));
            }
            let mut prefix_end = 0usize;
            while let Some(slash) = target_lower[prefix_end..].find('/') {
                let dir_prefix = &target_lower[..prefix_end + slash];
                if seen_lower.contains(dir_prefix) {
                    return Err(format!("duplicate or colliding file: {rel}"));
                }
                parent_dirs_lower.insert(dir_prefix.to_owned());
                prefix_end += slash + 1;
            }
            if files.insert(target, data).is_some() {
                return Err(format!("duplicate file: {rel}"));
            }
        }
        let main = if theme {
            if !files.contains_key("style.css") || !files.contains_key("original/index.php") {
                return Err("classic themes require style.css and index.php".into());
            }
            "original/functions.php".to_owned()
        } else if plugins.len() == 1 {
            plugins.remove(0)
        } else {
            return Err("expected one top-level PHP file with a Plugin Name: header".into());
        };
        templates.sort();
        Ok(Self {
            files,
            templates,
            main,
        })
    }

    pub fn entry(&self, kind: &str, slug: &str) -> String {
        let main = &self.main;
        let templates = serde_json::to_string(&self.templates).unwrap();
        let require = if self.files.contains_key(main) {
            format!("require __DIR__ . '/{main}';")
        } else {
            String::new()
        };
        format!(
            r#"<?php
define('WPRS_HOOKS_SLUG', '{slug}');
define('WPRS_THEME_TEMPLATES', {templates});
require __DIR__ . '/wp-compat.php';
WprsCompat::begin('{kind}', __DIR__ . '/{main}');
{require}
WprsCompat::run();
"#
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext_cli::build_zip_archive;

    #[test]
    fn only_imports_known_wordpress_sources() {
        let plugin = (
            "demo/main.php".into(),
            b"<?php\n/* Plugin Name: Demo */".to_vec(),
        );
        let zip = build_zip_archive(std::slice::from_ref(&plugin)).unwrap();
        let parsed = Source::archive(&zip, false).unwrap();
        assert_eq!(parsed.main, "original/main.php");
        assert!(Source::archive(&zip, true).is_err());
        for path in [
            "demo/../file.php",
            "demo/plugin.toml",
            "demo/plugin.wasm",
            "demo/we'ird.php",
            "demo/main.php",
            "demo/Main.php",
            "demo/plugin.toml/extra.css",
            "demo/wprs.php/extra.css",
            "demo/wp-compat.php/extra.js",
            "demo/assets/Helper.PHP",
        ] {
            let zip = build_zip_archive(&[plugin.clone(), (path.into(), vec![])]).unwrap();
            assert!(Source::archive(&zip, false).is_err(), "{path}");
        }
    }

    #[test]
    fn imports_plugin_and_theme_preserving_assets_and_rejecting_collisions() {
        let plugin_entries = vec![
            (
                "demo-plugin/demo-plugin.php".into(),
                b"<?php\n/* Plugin Name: Demo Plugin */".to_vec(),
            ),
            ("demo-plugin/src/helper.php".into(), b"<?php".to_vec()),
            ("demo-plugin/build/widget.php".into(), b"<?php".to_vec()),
            (
                "demo-plugin/dist/app.js".into(),
                b"console.log(1);".to_vec(),
            ),
            ("demo-plugin/build/editor.css".into(), b".a{}".to_vec()),
            ("demo-plugin/index.js".into(), b"window.x=1;".to_vec()),
            ("demo-plugin/style.css".into(), b"body{}".to_vec()),
            ("demo-plugin/README".into(), b"readme".to_vec()),
        ];
        let plugin_zip = build_zip_archive(&plugin_entries).unwrap();
        let parsed_plugin = Source::archive(&plugin_zip, false).unwrap();
        assert_eq!(parsed_plugin.main, "original/demo-plugin.php");
        for expected in [
            "original/demo-plugin.php",
            "original/src/helper.php",
            "original/build/widget.php",
            "dist/app.js",
            "build/editor.css",
            "index.js",
            "style.css",
            "README",
        ] {
            assert!(
                parsed_plugin.files.contains_key(expected),
                "missing plugin file {expected}"
            );
        }

        let theme_entries = vec![
            (
                "demo-theme/style.css".into(),
                b"/* Theme Name: Demo Theme */".to_vec(),
            ),
            ("demo-theme/index.php".into(), b"<?php echo 'hi';".to_vec()),
            ("demo-theme/functions.php".into(), b"<?php".to_vec()),
            ("demo-theme/src/partials.php".into(), b"<?php".to_vec()),
            (
                "demo-theme/dist/theme.js".into(),
                b"console.log(2);".to_vec(),
            ),
            ("demo-theme/build/theme.css".into(), b"h1{}".to_vec()),
            ("demo-theme/index.js".into(), b"window.t=1;".to_vec()),
            ("demo-theme/LICENSE".into(), b"GPL".to_vec()),
        ];
        let theme_zip = build_zip_archive(&theme_entries).unwrap();
        let parsed_theme = Source::archive(&theme_zip, true).unwrap();
        assert_eq!(parsed_theme.main, "original/functions.php");
        assert_eq!(parsed_theme.templates, vec!["index"]);
        for expected in [
            "style.css",
            "original/index.php",
            "original/functions.php",
            "original/src/partials.php",
            "dist/theme.js",
            "build/theme.css",
            "index.js",
            "LICENSE",
        ] {
            assert!(
                parsed_theme.files.contains_key(expected),
                "missing theme file {expected}"
            );
        }

        // Reject case-insensitive duplicate & file/directory collision for theme too.
        for bad_extra in [
            ("demo-theme/Style.css", b"dup".as_slice()),
            ("demo-theme/LICENSE/more.txt", b"collide".as_slice()),
            ("demo-theme/theme.toml/a.css", b"reserved".as_slice()),
        ] {
            let mut entries = theme_entries.clone();
            entries.push((bad_extra.0.into(), bad_extra.1.to_vec()));
            let zip = build_zip_archive(&entries).unwrap();
            assert!(Source::archive(&zip, true).is_err(), "{}", bad_extra.0);
        }
    }
}
