//! Unpacking a release bundle (`deploy/dist.sh` output):
//!
//! ```text
//! wprs-<version>-<os>-<arch>/
//!   bin/wprs
//!   assets/wp-admin/ assets/wp-includes/ assets/wp-content/{themes,plugins}/<slug>/
//!   …
//! ```
//!
//! Only regular files and directories are accepted: links, devices and
//! paths that are absolute or climb out with `..` refuse the whole bundle.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Largest unpacked bundle accepted.
const MAX_UNPACKED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Maximum number of archive entries accepted in a single bundle.
const MAX_UNPACKED_FILES: usize = 50_000;

/// An unpacked bundle.
#[derive(Debug, Clone)]
pub struct Bundle {
    /// `bin/wprs`.
    pub binary: PathBuf,
    /// `assets/`.
    pub assets: PathBuf,
}

/// Unpack a `.tar.gz` bundle into `dest` (created empty).
pub fn unpack(bytes: &[u8], dest: &Path) -> Result<Bundle, String> {
    unpack_with_limit(bytes, dest, MAX_UNPACKED_FILES)
}

fn unpack_with_limit(bytes: &[u8], dest: &Path, max_entries: usize) -> Result<Bundle, String> {
    if dest.exists() {
        fs::remove_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let decoder = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(decoder);
    let mut total: u64 = 0;
    let mut unpacked_entries: usize = 0;
    let mut tops: Vec<String> = Vec::new();
    for entry in archive.entries().map_err(|e| format!("bundle: {e}"))? {
        unpacked_entries += 1;
        if unpacked_entries > max_entries {
            return Err("bundle contains too many entries".into());
        }
        let entry = entry.map_err(|e| format!("bundle: {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("bundle path: {e}"))?
            .into_owned();
        let relative = safe_relative(&path)?;
        let Some(first) = relative.components().next() else {
            continue;
        };
        let first = first.as_os_str().to_string_lossy().into_owned();
        if !tops.contains(&first) {
            tops.push(first);
        }
        let kind = entry.header().entry_type();
        let target = dest.join(&relative);
        if kind.is_dir() {
            fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
            continue;
        }
        if !kind.is_file() {
            // pax/GNU metadata entries carry no file.
            if matches!(
                kind,
                tar::EntryType::XHeader
                    | tar::EntryType::XGlobalHeader
                    | tar::EntryType::GNULongName
            ) {
                continue;
            }
            return Err(format!(
                "bundle entry {} is not a regular file or folder",
                relative.display()
            ));
        }
        let entry_size = entry.size();
        total = total
            .checked_add(entry_size)
            .ok_or_else(|| "bundle unpack size overflow".to_owned())?;
        if total > MAX_UNPACKED_BYTES {
            return Err("bundle unpacks to more than 2 GiB".into());
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let mode = entry.header().mode().unwrap_or(0o644);
        let mut out_file =
            fs::File::create(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        let copied = std::io::copy(&mut entry.take(entry_size.saturating_add(1)), &mut out_file)
            .map_err(|e| format!("{}: {e}", relative.display()))?;
        if copied > entry_size {
            let _ = fs::remove_file(&target);
            return Err(format!(
                "bundle entry {} exceeded declared size",
                relative.display()
            ));
        }
        drop(out_file);
        set_mode(&target, if mode & 0o111 != 0 { 0o755 } else { 0o644 })?;
    }
    let base = match tops.as_slice() {
        [one] if dest.join(one).is_dir() => dest.join(one),
        _ => dest.to_path_buf(),
    };
    let binary = base.join("bin").join("wprs");
    let assets = base.join("assets");
    if !binary.is_file() {
        return Err("the bundle has no bin/wprs".into());
    }
    if !assets.is_dir() {
        return Err("the bundle has no assets folder".into());
    }
    set_mode(&binary, 0o755)?;
    Ok(Bundle { binary, assets })
}

fn safe_relative(path: &Path) -> Result<PathBuf, String> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return Err(format!("unsafe path in bundle: {}", path.display())),
        }
    }
    Ok(out)
}

#[cfg(unix)]
pub fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(not(unix))]
pub fn set_mode(_path: &Path, _mode: u32) -> Result<(), String> {
    Ok(())
}

/// Build a bundle in memory (tests and the E2E fixtures).
pub fn pack(name: &str, files: &[(&str, &[u8], u32)]) -> Result<Vec<u8>, String> {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    for (path, data, mode) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(*mode);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        builder
            .append_data(&mut header, format!("{name}/{path}"), *data)
            .map_err(|e| e.to_string())?;
    }
    let encoder = builder.into_inner().map_err(|e| e.to_string())?;
    encoder.finish().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_a_bundle() {
        let dir = std::env::temp_dir().join(format!("wprs-archive-{}", std::process::id()));
        let bytes = pack(
            "wprs-1.0.1-linux-x86_64",
            &[
                ("bin/wprs", b"#!/bin/sh\n", 0o755),
                ("assets/wp-admin/index.css", b"a", 0o644),
            ],
        )
        .unwrap();
        let bundle = unpack(&bytes, &dir).unwrap();
        assert_eq!(fs::read(&bundle.binary).unwrap(), b"#!/bin/sh\n");
        assert!(bundle.assets.join("wp-admin/index.css").is_file());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_escaping_paths() {
        assert!(safe_relative(Path::new("../etc/passwd")).is_err());
        assert!(safe_relative(Path::new("/etc/passwd")).is_err());
        assert!(safe_relative(Path::new("a/../../b")).is_err());
        assert_eq!(
            safe_relative(Path::new("./a/b")).unwrap(),
            PathBuf::from("a/b")
        );
    }

    #[test]
    fn refuses_too_many_entries_under_single_top_dir() {
        let dir = std::env::temp_dir().join(format!("wprs-archive-limit-{}", std::process::id()));
        // 15 files all under a single top-level directory `wprs-test/`.
        let owned_names: Vec<String> = (0..15).map(|i| format!("assets/f{i}.txt")).collect();
        let mut files: Vec<(&str, &[u8], u32)> = vec![("bin/wprs", b"#!/bin/sh\n", 0o755)];
        for name in &owned_names {
            files.push((name.as_str(), b"", 0o644));
        }
        let bytes = pack("wprs-test", &files).unwrap();
        let err = unpack_with_limit(&bytes, &dir, 10)
            .expect_err("entry count under a single top-level directory must trip limit");
        assert!(err.contains("too many entries"), "got: {err}");
        let _ = fs::remove_dir_all(&dir);

        // Also verify default unpack() rejects >50,000 entries under one top-level directory.
        let dir2 = std::env::temp_dir().join(format!("wprs-archive-50k-{}", std::process::id()));
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        let mut hdr = tar::Header::new_gnu();
        hdr.set_size(0);
        hdr.set_mode(0o755);
        hdr.set_entry_type(tar::EntryType::Directory);
        hdr.set_cksum();
        for _ in 0..=MAX_UNPACKED_FILES {
            builder
                .append_data(&mut hdr, "wprs-test/d", std::io::empty())
                .unwrap();
        }
        let gz = builder.into_inner().unwrap().finish().unwrap();
        let err2 = unpack(&gz, &dir2)
            .expect_err("unpack must reject archives with more than MAX_UNPACKED_FILES entries");
        assert!(err2.contains("too many entries"), "got: {err2}");
        let _ = fs::remove_dir_all(&dir2);
    }
}
