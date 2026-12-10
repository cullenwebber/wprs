//! Remaining `PclZip` archive operations for `wp-admin/includes/class-pclzip.php`:
//! - Add: `add`, `privAdd`, `privAddList`, `privAddFileList`, `privAddFile`, `privAddFileUsingTempFile`
//! - Extract: `extract`, `extractByIndex`, `privExtractByRule`, `privExtractFile`,
//!   `privExtractFileUsingTempFile`, `privExtractFileInOutput`, `privExtractFileAsString`
//! - Delete: `delete`, `deleteByIndex`, `privDeleteByRule`
//! - Merge & Duplicate: `merge`, `privMerge`, `duplicate`, `privDuplicate`

use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::read::{DeflateDecoder, GzDecoder};
use flate2::write::GzEncoder;
use wprs_php::pcre::preg_match;
use wprs_php::{Key, PhpArray, Value};

use crate::pclzip::{path_inclusion, translate_win_path};
use crate::pclzip_archive::{
    PCLZIP_ATT_FILE_COMMENT, PCLZIP_ATT_FILE_CONTENT, PCLZIP_ATT_FILE_MTIME, PCLZIP_ATT_FILE_NAME,
    PCLZIP_ATT_FILE_NEW_FULL_NAME, PCLZIP_ATT_FILE_NEW_SHORT_NAME, PCLZIP_CB_POST_ADD,
    PCLZIP_CB_POST_EXTRACT, PCLZIP_CB_PRE_ADD, PCLZIP_CB_PRE_EXTRACT, PCLZIP_ERR_BAD_FORMAT,
    PCLZIP_ERR_DIRECTORY_RESTRICTION, PCLZIP_ERR_INVALID_ARCHIVE_ZIP, PCLZIP_ERR_INVALID_PARAMETER,
    PCLZIP_ERR_MISSING_FILE, PCLZIP_ERR_NO_ERROR, PCLZIP_ERR_READ_OPEN_FAIL,
    PCLZIP_ERR_UNSUPPORTED_COMPRESSION, PCLZIP_ERR_UNSUPPORTED_ENCRYPTION,
    PCLZIP_ERR_WRITE_OPEN_FAIL, PCLZIP_OPT_ADD_COMMENT, PCLZIP_OPT_ADD_PATH, PCLZIP_OPT_BY_EREG,
    PCLZIP_OPT_BY_INDEX, PCLZIP_OPT_BY_NAME, PCLZIP_OPT_BY_PREG, PCLZIP_OPT_COMMENT,
    PCLZIP_OPT_EXTRACT_AS_STRING, PCLZIP_OPT_EXTRACT_DIR_RESTRICTION, PCLZIP_OPT_EXTRACT_IN_OUTPUT,
    PCLZIP_OPT_NO_COMPRESSION, PCLZIP_OPT_PATH, PCLZIP_OPT_PREPEND_COMMENT,
    PCLZIP_OPT_REMOVE_ALL_PATH, PCLZIP_OPT_REMOVE_PATH, PCLZIP_OPT_REPLACE_NEWER,
    PCLZIP_OPT_SET_CHMOD, PCLZIP_OPT_STOP_ON_ERROR, PCLZIP_OPT_TEMP_FILE_OFF,
    PCLZIP_OPT_TEMP_FILE_ON, PCLZIP_OPT_TEMP_FILE_THRESHOLD, PCLZIP_READ_BLOCK_SIZE, PclZipArchive,
    util_copy_block, util_rename,
};

pub const PCLZIP_ERR_ALREADY_A_DIRECTORY: i64 = -17;
pub const PCLZIP_ERR_USER_ABORTED: i64 = 2;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn key(name: &str) -> Key {
    Key::String(name.as_bytes().to_vec())
}

fn s(bytes: &[u8]) -> Value {
    Value::String(bytes.to_vec())
}

fn str_of(v: &Value) -> String {
    String::from_utf8_lossy(&v.to_string_bytes()).into_owned()
}

fn php_gettype(v: &Value) -> &'static str {
    match v {
        Value::Null => "NULL",
        Value::Bool(_) => "boolean",
        Value::Int(_) => "integer",
        Value::Float(_) => "double",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object { .. } => "object",
    }
}

fn random_hex_16() -> String {
    let mut seed = [0u8; 16];
    #[cfg(unix)]
    let got_os_rand = File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut seed))
        .is_ok();
    #[cfg(not(unix))]
    let got_os_rand = false;
    if !got_os_rand {
        use sha2::{Digest, Sha256};
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        let mut hasher = Sha256::new();
        for i in 0u64..4 {
            let rs = RandomState::new();
            let mut h = rs.build_hasher();
            h.write_u64(i);
            hasher.update(h.finish().to_le_bytes());
        }
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        hasher.update(seq.to_le_bytes());
        hasher.update(std::process::id().to_le_bytes());
        if let Ok(dur) = SystemTime::now().duration_since(UNIX_EPOCH) {
            hasher.update(dur.as_nanos().to_le_bytes());
        }
        let digest = hasher.finalize();
        seed.copy_from_slice(&digest[..16]);
    }
    let mut out = String::with_capacity(32);
    for b in seed {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn create_unique_temp_file(ext: &str) -> std::io::Result<(String, File)> {
    let dir = std::env::temp_dir();
    let dir_str = dir.to_string_lossy();
    let base = dir_str.trim_end_matches('/');
    for _ in 0..16 {
        let token = random_hex_16();
        let path = format!("{base}/pclzip-{token}.{ext}");
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "unable to allocate unique temporary file",
    ))
}

fn validate_extract_entry_path(raw_entry: &str) -> Result<String, &'static str> {
    if raw_entry.contains('\0') {
        return Err("contains null byte");
    }
    let bytes = raw_entry.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err("contains Windows drive prefix");
    }
    if raw_entry.starts_with("\\\\") || raw_entry.starts_with("//") || raw_entry.starts_with('\\') {
        return Err("is an absolute or UNC path");
    }
    let normalized = raw_entry.replace('\\', "/");
    for candidate in [raw_entry, normalized.as_str()] {
        for comp in Path::new(candidate).components() {
            match comp {
                std::path::Component::ParentDir => {
                    return Err("contains parent directory traversal");
                }
                std::path::Component::RootDir => return Err("is an absolute path"),
                std::path::Component::Prefix(_) => return Err("contains path prefix"),
                std::path::Component::CurDir | std::path::Component::Normal(_) => {}
            }
        }
    }
    let mut clean_parts: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err("contains parent directory traversal");
        }
        clean_parts.push(part);
    }
    let mut out = clean_parts.join("/");
    if normalized.ends_with('/') && !out.is_empty() {
        out.push('/');
    }
    Ok(out)
}

fn canonicalize_best_effort(path: &Path) -> std::io::Result<std::path::PathBuf> {
    if let Ok(c) = fs::canonicalize(path) {
        return Ok(c);
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = abs.as_path();
    loop {
        if cur.exists() || fs::symlink_metadata(cur).is_ok() {
            // Fail closed if an ancestor is a dangling symlink (canonicalize returns Err).
            let mut base = fs::canonicalize(cur)?;
            for part in missing.into_iter().rev() {
                base.push(part);
            }
            return Ok(base);
        }
        let Some(name) = cur.file_name() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "cannot resolve path root",
            ));
        };
        missing.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "cannot resolve path parent",
            ));
        };
        cur = parent;
    }
}

fn verify_within_extract_root(dest_root: &Path, target: &Path) -> Result<(), &'static str> {
    let canon_root =
        canonicalize_best_effort(dest_root).map_err(|_| "cannot resolve destination root")?;
    if fs::symlink_metadata(target)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err("target path is a symlink");
    }
    let canon_target =
        canonicalize_best_effort(target).map_err(|_| "cannot resolve target path")?;
    if !canon_target.starts_with(&canon_root) {
        return Err("target resolves outside destination root");
    }
    Ok(())
}

const MAX_PCLZIP_ENTRY_BYTES: usize = 64 * 1024 * 1024;

fn inflate_raw(data: &[u8]) -> Option<Vec<u8>> {
    let mut dec = DeflateDecoder::new(data).take(MAX_PCLZIP_ENTRY_BYTES as u64 + 1);
    let mut out = Vec::new();
    dec.read_to_end(&mut out).ok()?;
    if out.len() > MAX_PCLZIP_ENTRY_BYTES {
        return None;
    }
    Some(out)
}

fn php_basename(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(pos) => trimmed[pos + 1..].to_owned(),
        None => trimmed.to_owned(),
    }
}

fn php_dirname(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    match trimmed.rfind(['/', '\\']) {
        Some(0) => "/".to_owned(),
        Some(pos) => trimmed[..pos].to_owned(),
        None => ".".to_owned(),
    }
}

fn touch_mtime(path: &str, mtime: i64) {
    if mtime <= 0 {
        return;
    }
    if let Ok(file) = OpenOptions::new().write(true).open(path) {
        let ts = UNIX_EPOCH + Duration::from_secs(mtime as u64);
        let _ = file.set_times(FileTimes::new().set_modified(ts));
    }
}

fn is_writable_file(path: &str) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        !meta.permissions().readonly() && (meta.permissions().mode() & 0o222) != 0
    }
    #[cfg(not(unix))]
    {
        !meta.permissions().readonly()
    }
}

fn file_mtime_secs(path: &str) -> i64 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn matches_rule(
    header: &PhpArray,
    index: i64,
    options: &PhpArray,
    j_start: &mut usize,
    match_folder_slash: bool,
) -> bool {
    let stored = header
        .get(&key("stored_filename"))
        .map(str_of)
        .unwrap_or_default();
    let external = header.get(&key("external")).map(Value::to_int).unwrap_or(0);

    if let Some(Value::Array(by_name)) = options.get(&Key::Int(PCLZIP_OPT_BY_NAME))
        && !by_name.is_empty()
    {
        for (_, item) in by_name.iter() {
            let pat = str_of(item);
            if pat.ends_with('/') {
                if stored.len() > pat.len() && stored.starts_with(&pat) {
                    return true;
                }
                if match_folder_slash
                    && (external & 0x0000_0010) == 0x0000_0010
                    && format!("{stored}/") == pat
                {
                    return true;
                }
            } else if stored == pat {
                return true;
            }
        }
        return false;
    }

    if let Some(preg_val) = options.get(&Key::Int(PCLZIP_OPT_BY_PREG)) {
        let pat = preg_val.to_string_bytes();
        if !pat.is_empty() {
            return preg_match(&pat, stored.as_bytes()).ok().flatten().is_some();
        }
    }

    if let Some(Value::Array(by_index)) = options.get(&Key::Int(PCLZIP_OPT_BY_INDEX))
        && !by_index.is_empty()
    {
        let ranges: Vec<&PhpArray> = by_index
            .iter()
            .filter_map(|(_, v)| match v {
                Value::Array(a) => Some(a),
                _ => None,
            })
            .collect();
        let mut found = false;
        let mut j = *j_start;
        while j < ranges.len() && !found {
            let start = ranges[j].get(&key("start")).map(Value::to_int).unwrap_or(0);
            let end = ranges[j].get(&key("end")).map(Value::to_int).unwrap_or(0);
            if index >= start && index <= end {
                found = true;
            }
            if index >= end {
                *j_start = j + 1;
            }
            if start > index {
                break;
            }
            j += 1;
        }
        return found;
    }

    true
}

impl PclZipArchive {
    /// `PclZip::privAddFileUsingTempFile( $p_filedescr, &$p_header, &$p_options )`.
    pub fn priv_add_file_using_temp_file(
        &mut self,
        filedescr: &PhpArray,
        header: &mut PhpArray,
        _options: &PhpArray,
    ) -> i64 {
        let filename = filedescr
            .get(&key("filename"))
            .map(str_of)
            .unwrap_or_default();

        let mut src_file = match File::open(&filename) {
            Ok(f) => f,
            Err(_) => {
                return self.error_log(
                    PCLZIP_ERR_READ_OPEN_FAIL,
                    &format!("Unable to open file '{filename}' in binary read mode"),
                );
            }
        };

        let (gz_temp_name, gz_file) = match create_unique_temp_file("gz") {
            Ok(pair) => pair,
            Err(_) => {
                return self.error_log(
                    PCLZIP_ERR_WRITE_OPEN_FAIL,
                    "Unable to create temporary file in binary write mode",
                );
            }
        };
        {
            let mut encoder = GzEncoder::new(gz_file, Compression::default());
            let mut buf = [0u8; PCLZIP_READ_BLOCK_SIZE];
            loop {
                match src_file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let _ = encoder.write_all(&buf[..n]);
                    }
                    Err(_) => break,
                }
            }
            let _ = encoder.finish();
        }

        let gz_size = fs::metadata(&gz_temp_name).map(|m| m.len()).unwrap_or(0);
        if gz_size < 18 {
            let _ = fs::remove_file(&gz_temp_name);
            return self.error_log(
                PCLZIP_ERR_BAD_FORMAT,
                &format!(
                    "gzip temporary file '{gz_temp_name}' has invalid filesize - should be minimum 18 bytes"
                ),
            );
        }

        let mut gz_read = match File::open(&gz_temp_name) {
            Ok(f) => f,
            Err(_) => {
                let _ = fs::remove_file(&gz_temp_name);
                return self.error_log(
                    PCLZIP_ERR_READ_OPEN_FAIL,
                    &format!("Unable to open temporary file '{gz_temp_name}' in binary read mode"),
                );
            }
        };

        let mut hdr10 = [0u8; 10];
        let _ = gz_read.read_exact(&mut hdr10);
        let _ = gz_read.seek(SeekFrom::Start(gz_size - 8));
        let mut ftr8 = [0u8; 8];
        let _ = gz_read.read_exact(&mut ftr8);
        let crc = u32::from_le_bytes([ftr8[0], ftr8[1], ftr8[2], ftr8[3]]);
        let compressed_size = gz_size - 18;

        header.insert(key("compression"), Value::Int(i64::from(hdr10[2])));
        header.insert(key("crc"), Value::Int(i64::from(crc)));
        header.insert(key("compressed_size"), Value::Int(compressed_size as i64));

        let res = self.priv_write_file_header(header);
        if res != 1 {
            let _ = fs::remove_file(&gz_temp_name);
            return res;
        }

        let _ = gz_read.seek(SeekFrom::Start(10));
        if let Some(fd) = self.fd.as_mut() {
            let _ = util_copy_block(&mut gz_read, fd, compressed_size as usize);
        }
        drop(gz_read);
        let _ = fs::remove_file(&gz_temp_name);
        1
    }

    /// `PclZip::privAddFile( $p_filedescr, &$p_header, &$p_options )`.
    pub fn priv_add_file(
        &mut self,
        filedescr: &PhpArray,
        header: &mut PhpArray,
        options: &PhpArray,
    ) -> i64 {
        let filename = filedescr
            .get(&key("filename"))
            .map(str_of)
            .unwrap_or_default();
        if filename.is_empty() {
            return self.error_log(
                PCLZIP_ERR_INVALID_PARAMETER,
                "Invalid file list parameter (invalid or empty list)",
            );
        }
        let entry_type = filedescr
            .get(&key("type"))
            .map(str_of)
            .unwrap_or_else(|| "file".to_owned());
        let no_comp = options
            .get(&Key::Int(PCLZIP_OPT_NO_COMPRESSION))
            .is_some_and(Value::to_bool);
        let temp_off = options
            .get(&Key::Int(PCLZIP_OPT_TEMP_FILE_OFF))
            .is_some_and(Value::to_bool);
        let temp_on = options
            .get(&Key::Int(PCLZIP_OPT_TEMP_FILE_ON))
            .is_some_and(Value::to_bool);
        let threshold = options
            .get(&Key::Int(PCLZIP_OPT_TEMP_FILE_THRESHOLD))
            .map(Value::to_int);

        if entry_type == "file" && !no_comp && !temp_off {
            let size = fs::metadata(&filename).map(|m| m.len() as i64).unwrap_or(0);
            if temp_on || threshold.is_some_and(|t| t <= size) {
                let stored_filename = filedescr
                    .get(&key("stored_filename"))
                    .map(str_of)
                    .unwrap_or_default();
                *header = PhpArray::new();
                header.insert(key("version"), Value::Int(20));
                header.insert(key("version_extracted"), Value::Int(10));
                header.insert(key("flag"), Value::Int(0));
                header.insert(key("compression"), Value::Int(0));
                header.insert(key("crc"), Value::Int(0));
                header.insert(key("compressed_size"), Value::Int(0));
                header.insert(key("filename_len"), Value::Int(filename.len() as i64));
                header.insert(key("extra_len"), Value::Int(0));
                header.insert(key("disk"), Value::Int(0));
                header.insert(key("internal"), Value::Int(0));
                header.insert(key("external"), Value::Int(0));
                header.insert(key("offset"), Value::Int(0));
                header.insert(key("filename"), s(filename.as_bytes()));
                header.insert(key("stored_filename"), s(stored_filename.as_bytes()));
                header.insert(key("extra"), s(b""));
                header.insert(key("status"), s(b"ok"));
                header.insert(key("index"), Value::Int(-1));
                header.insert(key("size"), Value::Int(size));
                let mtime = filedescr
                    .get(&key("mtime"))
                    .map(Value::to_int)
                    .unwrap_or_else(|| file_mtime_secs(&filename));
                header.insert(key("mtime"), Value::Int(mtime));
                if let Some(c) = filedescr.get(&key("comment")) {
                    let cb = c.to_string_bytes();
                    header.insert(key("comment_len"), Value::Int(cb.len() as i64));
                    header.insert(key("comment"), Value::String(cb));
                } else {
                    header.insert(key("comment_len"), Value::Int(0));
                    header.insert(key("comment"), s(b""));
                }
                if stored_filename.is_empty() {
                    header.insert(key("status"), s(b"filtered"));
                    return 1;
                }
                if stored_filename.len() > 0xFF {
                    header.insert(key("status"), s(b"filename_too_long"));
                    return 1;
                }
                return self.priv_add_file_using_temp_file(filedescr, header, options);
            }
        }

        self.add_single_entry(filedescr, header, options)
    }

    /// `PclZip::privAddFileList( $p_filedescr_list, &$p_result_list, &$p_options )`.
    pub fn priv_add_file_list(
        &mut self,
        filedescr_list: &[PhpArray],
        result_list: &mut Vec<PhpArray>,
        options: &PhpArray,
    ) -> i64 {
        let remove_all = options
            .get(&Key::Int(PCLZIP_OPT_REMOVE_ALL_PATH))
            .is_some_and(Value::to_bool);

        for descr in filedescr_list {
            let mut d = descr.clone();
            let raw_name = d.get(&key("filename")).cloned().unwrap_or_else(|| s(b""));
            let translated = translate_win_path(&raw_name);
            let fname = str_of(&translated);
            d.insert(key("filename"), translated);

            if fname.is_empty() {
                continue;
            }
            let entry_type = d
                .get(&key("type"))
                .map(str_of)
                .unwrap_or_else(|| "file".to_owned());
            if entry_type != "virtual_file" && !Path::new(&fname).exists() {
                return self.error_log(
                    PCLZIP_ERR_MISSING_FILE,
                    &format!("File '{fname}' does not exist"),
                );
            }
            if entry_type == "file"
                || entry_type == "virtual_file"
                || (entry_type == "folder" && !remove_all)
            {
                let mut hdr = PhpArray::new();
                let res = self.priv_add_file(&d, &mut hdr, options);
                if res != 1 {
                    return res;
                }
                result_list.push(hdr);
            }
        }
        1
    }

    /// `PclZip::privAddList( $p_filedescr_list, &$p_result_list, &$p_options )`.
    pub fn priv_add_list(
        &mut self,
        filedescr_list: &[PhpArray],
        result_list: &mut Vec<PhpArray>,
        options: &PhpArray,
    ) -> i64 {
        let mut header_list: Vec<PhpArray> = Vec::new();
        let res = self.priv_add_file_list(filedescr_list, &mut header_list, options);
        if res != 1 {
            return res;
        }
        let offset = self
            .fd
            .as_mut()
            .and_then(|f| f.stream_position().ok())
            .unwrap_or(0) as u32;
        let mut count = 0u16;
        for hdr in &header_list {
            if hdr.get(&key("status")).map(str_of).as_deref() == Some("ok") {
                let r = self.priv_write_central_file_header(hdr);
                if r != 1 {
                    return r;
                }
                count += 1;
            }
            if let Ok(Value::Array(info)) = self.inner.convert_header2file_info(
                &Value::Array(hdr.clone()),
                &Value::Array(PhpArray::new()),
            ) {
                result_list.push(info);
            }
        }
        let comment = options
            .get(&Key::Int(PCLZIP_OPT_COMMENT))
            .map(str_of)
            .unwrap_or_default();
        let end_pos = self
            .fd
            .as_mut()
            .and_then(|f| f.stream_position().ok())
            .unwrap_or(0) as u32;
        let cdir_size = end_pos.saturating_sub(offset);
        self.priv_write_central_header(count, cdir_size, offset, comment.as_bytes())
    }

    /// `PclZip::privAdd( $p_filedescr_list, &$p_result_list, &$p_options )`.
    pub fn priv_add(
        &mut self,
        filedescr_list: &[PhpArray],
        result_list: &mut Vec<PhpArray>,
        options: &PhpArray,
    ) -> i64 {
        let zipname = self.zipname_str();
        let is_empty_or_missing = !Path::new(&zipname).is_file()
            || fs::metadata(&zipname).map(|m| m.len()).unwrap_or(0) == 0;
        if is_empty_or_missing {
            return self.priv_create(filedescr_list, result_list, options);
        }

        self.priv_disable_magic_quotes();
        let res = self.priv_open_fd("rb");
        if res != 1 {
            self.priv_swap_back_magic_quotes();
            return res;
        }

        let mut central_dir = PhpArray::new();
        let res = self.priv_read_end_central_dir(&mut central_dir);
        if res != 1 {
            self.priv_close_fd();
            self.priv_swap_back_magic_quotes();
            return res;
        }

        if let Some(fd) = self.fd.as_mut() {
            let _ = fd.seek(SeekFrom::Start(0));
        }

        let (temp_name, mut temp_fd) = match create_unique_temp_file("tmp") {
            Ok(pair) => pair,
            Err(_) => {
                self.priv_close_fd();
                self.priv_swap_back_magic_quotes();
                return self.error_log(
                    PCLZIP_ERR_READ_OPEN_FAIL,
                    "Unable to create temporary file in binary write mode",
                );
            }
        };

        let old_offset = central_dir
            .get(&key("offset"))
            .map(Value::to_int)
            .unwrap_or(0) as usize;
        if let Some(fd) = self.fd.as_mut() {
            let _ = util_copy_block(fd, &mut temp_fd, old_offset);
        }

        // Swap fds so priv_add_file_list writes into temp_fd
        let mut old_fd = self.fd.replace(temp_fd);

        let mut header_list: Vec<PhpArray> = Vec::new();
        let res = self.priv_add_file_list(filedescr_list, &mut header_list, options);
        if res != 1 {
            drop(old_fd);
            self.priv_close_fd();
            let _ = fs::remove_file(&temp_name);
            self.priv_swap_back_magic_quotes();
            return res;
        }

        let new_cdir_offset = self
            .fd
            .as_mut()
            .and_then(|f| f.stream_position().ok())
            .unwrap_or(0) as u32;

        // Copy old central directory entries
        let old_cdir_size = central_dir
            .get(&key("size"))
            .map(Value::to_int)
            .unwrap_or(0) as usize;
        if let (Some(src), Some(dst)) = (old_fd.as_mut(), self.fd.as_mut()) {
            let _ = util_copy_block(src, dst, old_cdir_size);
        }

        let mut count = 0u16;
        for hdr in &header_list {
            if hdr.get(&key("status")).map(str_of).as_deref() == Some("ok") {
                let r = self.priv_write_central_file_header(hdr);
                if r != 1 {
                    drop(old_fd);
                    self.priv_close_fd();
                    let _ = fs::remove_file(&temp_name);
                    self.priv_swap_back_magic_quotes();
                    return r;
                }
                count += 1;
            }
            if let Ok(Value::Array(info)) = self.inner.convert_header2file_info(
                &Value::Array(hdr.clone()),
                &Value::Array(PhpArray::new()),
            ) {
                result_list.push(info);
            }
        }

        let mut comment = central_dir
            .get(&key("comment"))
            .map(str_of)
            .unwrap_or_default();
        if let Some(c) = options.get(&Key::Int(PCLZIP_OPT_COMMENT)) {
            comment = str_of(c);
        }
        if let Some(c) = options.get(&Key::Int(PCLZIP_OPT_ADD_COMMENT)) {
            comment.push_str(&str_of(c));
        }
        if let Some(c) = options.get(&Key::Int(PCLZIP_OPT_PREPEND_COMMENT)) {
            comment = format!("{}{comment}", str_of(c));
        }

        let end_pos = self
            .fd
            .as_mut()
            .and_then(|f| f.stream_position().ok())
            .unwrap_or(0) as u32;
        let total_cdir_size = end_pos.saturating_sub(new_cdir_offset);
        let old_entries = central_dir
            .get(&key("entries"))
            .map(Value::to_int)
            .unwrap_or(0) as u16;
        let res = self.priv_write_central_header(
            count + old_entries,
            total_cdir_size,
            new_cdir_offset,
            comment.as_bytes(),
        );
        if res != 1 {
            drop(old_fd);
            self.priv_close_fd();
            let _ = fs::remove_file(&temp_name);
            self.priv_swap_back_magic_quotes();
            return res;
        }

        // Close both fds, replace original zip with temp file
        let temp_file = self.fd.take();
        self.fd = old_fd;
        self.priv_close_fd();
        drop(temp_file);
        self.priv_swap_back_magic_quotes();

        let _ = fs::remove_file(&zipname);
        util_rename(&temp_name, &zipname);
        1
    }

    /// `PclZip::add( $p_filelist, ... )`.
    pub fn add(&mut self, filelist: &Value, extra_args: &[Value]) -> Value {
        self.error_reset();
        let mut options = PhpArray::new();
        options.insert(Key::Int(PCLZIP_OPT_NO_COMPRESSION), Value::Bool(false));

        if !extra_args.is_empty() {
            if matches!(extra_args[0], Value::Int(n) if n > 77000) {
                let mut req = PhpArray::new();
                for opt in [
                    PCLZIP_OPT_REMOVE_PATH,
                    PCLZIP_OPT_REMOVE_ALL_PATH,
                    PCLZIP_OPT_ADD_PATH,
                    PCLZIP_CB_PRE_ADD,
                    PCLZIP_CB_POST_ADD,
                    PCLZIP_OPT_NO_COMPRESSION,
                    PCLZIP_OPT_COMMENT,
                    PCLZIP_OPT_ADD_COMMENT,
                    PCLZIP_OPT_PREPEND_COMMENT,
                    PCLZIP_OPT_TEMP_FILE_THRESHOLD,
                    PCLZIP_OPT_TEMP_FILE_ON,
                    PCLZIP_OPT_TEMP_FILE_OFF,
                ] {
                    req.insert(Key::Int(opt), s(b"optional"));
                }
                if self.priv_parse_options(extra_args, &mut options, Some(&req), &[]) != 1 {
                    return Value::Int(0);
                }
            } else {
                options.insert(Key::Int(PCLZIP_OPT_ADD_PATH), extra_args[0].clone());
                if extra_args.len() == 2 {
                    options.insert(Key::Int(PCLZIP_OPT_REMOVE_PATH), extra_args[1].clone());
                } else if extra_args.len() > 2 {
                    self.error_log(
                        PCLZIP_ERR_INVALID_PARAMETER,
                        "Invalid number / type of arguments",
                    );
                    return Value::Int(0);
                }
            }
        }

        let mut att_list: Vec<PhpArray> = Vec::new();
        match filelist {
            Value::Array(arr) => {
                if matches!(arr.get(&Key::Int(0)), Some(Value::Array(_))) {
                    for (_, v) in arr.iter() {
                        if let Value::Array(a) = v {
                            att_list.push(a.clone());
                        }
                    }
                } else {
                    for (_, v) in arr.iter() {
                        let mut e = PhpArray::new();
                        e.insert(Key::Int(PCLZIP_ATT_FILE_NAME), v.clone());
                        att_list.push(e);
                    }
                }
            }
            Value::String(b) => {
                for part in String::from_utf8_lossy(b).split(',') {
                    let mut e = PhpArray::new();
                    e.insert(Key::Int(PCLZIP_ATT_FILE_NAME), s(part.as_bytes()));
                    att_list.push(e);
                }
            }
            other => {
                self.error_log(
                    PCLZIP_ERR_INVALID_PARAMETER,
                    &format!(
                        "Invalid variable type '{}' for p_filelist",
                        php_gettype(other)
                    ),
                );
                return Value::Int(0);
            }
        }

        let mut supported_att = PhpArray::new();
        supported_att.insert(Key::Int(PCLZIP_ATT_FILE_NAME), s(b"mandatory"));
        for att in [
            PCLZIP_ATT_FILE_NEW_SHORT_NAME,
            PCLZIP_ATT_FILE_NEW_FULL_NAME,
            PCLZIP_ATT_FILE_MTIME,
            PCLZIP_ATT_FILE_CONTENT,
            PCLZIP_ATT_FILE_COMMENT,
        ] {
            supported_att.insert(Key::Int(att), s(b"optional"));
        }

        let mut filedescr_list: Vec<PhpArray> = Vec::new();
        for entry in &att_list {
            let mut descr = PhpArray::new();
            if self.priv_file_descr_parse_att(entry, &mut descr, Some(&supported_att)) != 1 {
                return Value::Int(0);
            }
            filedescr_list.push(descr);
        }

        if self.priv_file_descr_expand(&mut filedescr_list, &options) != 1 {
            return Value::Int(0);
        }

        let mut result_list: Vec<PhpArray> = Vec::new();
        if self.priv_add(&filedescr_list, &mut result_list, &options) != 1 {
            return Value::Int(0);
        }

        let mut out = PhpArray::new();
        for (i, item) in result_list.into_iter().enumerate() {
            out.insert(Key::Int(i as i64), Value::Array(item));
        }
        Value::Array(out)
    }

    /// `PclZip::privExtractFileUsingTempFile( &$p_entry, &$p_options )`.
    pub fn priv_extract_file_using_temp_file(
        &mut self,
        entry: &mut PhpArray,
        _options: &PhpArray,
    ) -> i64 {
        let (gz_temp_name, mut gz_file) = match create_unique_temp_file("gz") {
            Ok(pair) => pair,
            Err(_) => {
                return self.error_log(
                    PCLZIP_ERR_WRITE_OPEN_FAIL,
                    "Unable to create temporary file in binary write mode",
                );
            }
        };
        let compression = entry
            .get(&key("compression"))
            .map(Value::to_int)
            .unwrap_or(8) as u8;
        let compressed_size = entry
            .get(&key("compressed_size"))
            .map(Value::to_int)
            .unwrap_or(0) as usize;
        let crc = entry.get(&key("crc")).map(Value::to_int).unwrap_or(0) as u32;
        let size = entry.get(&key("size")).map(Value::to_int).unwrap_or(0) as u32;

        {
            let mut hdr10 = [0u8; 10];
            hdr10[0] = 0x1f;
            hdr10[1] = 0x8b;
            hdr10[2] = compression;
            hdr10[9] = 3;
            let _ = gz_file.write_all(&hdr10);
            if let Some(fd) = self.fd.as_mut() {
                let _ = util_copy_block(fd, &mut gz_file, compressed_size);
            }
            let _ = gz_file.write_all(&crc.to_le_bytes());
            let _ = gz_file.write_all(&size.to_le_bytes());
            drop(gz_file);
        }

        let dest_filename = entry.get(&key("filename")).map(str_of).unwrap_or_default();
        let mut dest_file = match File::create(&dest_filename) {
            Ok(f) => f,
            Err(_) => {
                let _ = fs::remove_file(&gz_temp_name);
                entry.insert(key("status"), s(b"write_error"));
                return 1;
            }
        };

        let gz_src = match File::open(&gz_temp_name) {
            Ok(f) => f,
            Err(_) => {
                drop(dest_file);
                let _ = fs::remove_file(&gz_temp_name);
                entry.insert(key("status"), s(b"read_error"));
                return self.error_log(
                    PCLZIP_ERR_READ_OPEN_FAIL,
                    &format!("Unable to open temporary file '{gz_temp_name}' in binary read mode"),
                );
            }
        };

        let mut decoder = GzDecoder::new(gz_src);
        let size_capped = (size as usize).min(MAX_PCLZIP_ENTRY_BYTES);
        let mut remaining = size_capped;
        let mut buf = [0u8; PCLZIP_READ_BLOCK_SIZE];
        while remaining > 0 {
            let to_read = remaining.min(PCLZIP_READ_BLOCK_SIZE);
            match decoder.read(&mut buf[..to_read]) {
                Ok(0) => break,
                Ok(n) => {
                    if dest_file.write_all(&buf[..n]).is_err() {
                        drop(dest_file);
                        drop(decoder);
                        let _ = fs::remove_file(&gz_temp_name);
                        entry.insert(key("status"), s(b"write_error"));
                        return 1;
                    }
                    remaining -= n;
                }
                Err(_) => break,
            }
        }
        drop(dest_file);
        drop(decoder);
        let _ = fs::remove_file(&gz_temp_name);
        1
    }

    /// `PclZip::privExtractFileInOutput( &$p_entry, &$p_options )`.
    pub fn priv_extract_file_in_output(
        &mut self,
        entry: &mut PhpArray,
        _options: &PhpArray,
        output: &mut Vec<u8>,
    ) -> i64 {
        let mut local_hdr = PhpArray::new();
        let res = self.priv_read_file_header(&mut local_hdr);
        if res != 1 {
            return res;
        }
        let _ = Self::priv_check_file_headers(&mut local_hdr, entry);

        if entry.get(&key("status")).map(str_of).as_deref() == Some("ok") {
            let external = entry.get(&key("external")).map(Value::to_int).unwrap_or(0);
            if (external & 0x0000_0010) != 0x0000_0010 {
                let comp_size_i64 = entry
                    .get(&key("compressed_size"))
                    .map(Value::to_int)
                    .unwrap_or(0);
                let size_i64 = entry.get(&key("size")).map(Value::to_int).unwrap_or(0);
                if comp_size_i64 < 0
                    || size_i64 < 0
                    || comp_size_i64 as usize > MAX_PCLZIP_ENTRY_BYTES
                    || size_i64 as usize > MAX_PCLZIP_ENTRY_BYTES
                {
                    entry.insert(key("status"), s(b"error"));
                    return 1;
                }
                let comp_size = comp_size_i64 as usize;
                let size = size_i64 as usize;
                let mut buf = vec![0u8; comp_size];
                if comp_size > 0
                    && let Some(fd) = self.fd.as_mut()
                    && fd.read_exact(&mut buf).is_err()
                {
                    entry.insert(key("status"), s(b"error"));
                    return 1;
                }
                if comp_size == size {
                    output.extend_from_slice(&buf);
                } else if let Some(inflated) = inflate_raw(&buf) {
                    output.extend_from_slice(&inflated);
                } else {
                    entry.insert(key("status"), s(b"error"));
                }
            }
        }
        1
    }

    /// `PclZip::privExtractFileAsString( &$p_entry, &$p_string, &$p_options )`.
    pub fn priv_extract_file_as_string(
        &mut self,
        entry: &mut PhpArray,
        out_string: &mut Vec<u8>,
        _options: &PhpArray,
    ) -> i64 {
        let mut local_hdr = PhpArray::new();
        let res = self.priv_read_file_header(&mut local_hdr);
        if res != 1 {
            return res;
        }
        let _ = Self::priv_check_file_headers(&mut local_hdr, entry);

        if entry.get(&key("status")).map(str_of).as_deref() == Some("ok") {
            let external = entry.get(&key("external")).map(Value::to_int).unwrap_or(0);
            if (external & 0x0000_0010) != 0x0000_0010 {
                let compression = entry
                    .get(&key("compression"))
                    .map(Value::to_int)
                    .unwrap_or(0);
                let comp_size_i64 = entry
                    .get(&key("compressed_size"))
                    .map(Value::to_int)
                    .unwrap_or(0);
                if comp_size_i64 < 0 || comp_size_i64 as usize > MAX_PCLZIP_ENTRY_BYTES {
                    entry.insert(key("status"), s(b"error"));
                    out_string.clear();
                    return 1;
                }
                let comp_size = comp_size_i64 as usize;
                let mut buf = vec![0u8; comp_size];
                if comp_size > 0
                    && let Some(fd) = self.fd.as_mut()
                    && fd.read_exact(&mut buf).is_err()
                {
                    entry.insert(key("status"), s(b"error"));
                    out_string.clear();
                    return 1;
                }
                if compression == 0 {
                    *out_string = buf;
                } else if let Some(inflated) = inflate_raw(&buf) {
                    *out_string = inflated;
                } else {
                    out_string.clear();
                }
            }
        }
        1
    }

    /// `PclZip::privExtractFile( &$p_entry, $p_path, $p_remove_path, $p_remove_all_path, &$p_options )`.
    pub fn priv_extract_file(
        &mut self,
        entry: &mut PhpArray,
        path: &str,
        remove_path: &str,
        remove_all_path: bool,
        options: &PhpArray,
    ) -> i64 {
        let mut local_hdr = PhpArray::new();
        let res = self.priv_read_file_header(&mut local_hdr);
        if res != 1 {
            return res;
        }
        let _ = Self::priv_check_file_headers(&mut local_hdr, entry);

        let external = entry.get(&key("external")).map(Value::to_int).unwrap_or(0);
        let is_folder = (external & 0x0000_0010) == 0x0000_0010;

        if remove_all_path {
            if is_folder {
                entry.insert(key("status"), s(b"filtered"));
                return 1;
            }
            let fname = entry.get(&key("filename")).map(str_of).unwrap_or_default();
            entry.insert(key("filename"), s(php_basename(&fname).as_bytes()));
        } else if !remove_path.is_empty() {
            let fname = entry.get(&key("filename")).map(str_of).unwrap_or_default();
            let inc = path_inclusion(&s(remove_path.as_bytes()), &s(fname.as_bytes()))
                .map(|v| v.to_int())
                .unwrap_or(0);
            if inc == 2 {
                entry.insert(key("status"), s(b"filtered"));
                return 1;
            }
            if let Some(stripped) = fname.strip_prefix(remove_path) {
                entry.insert(key("filename"), s(stripped.as_bytes()));
            }
        }

        // Unconditionally validate and normalize the relative entry path to prevent Zip Slip
        // (reject `..`, absolute paths, Windows prefixes, backslashes/UNC, and null bytes).
        let raw_entry_name = entry.get(&key("filename")).map(str_of).unwrap_or_default();
        let clean_rel = match validate_extract_entry_path(&raw_entry_name) {
            Ok(clean) => clean,
            Err(reason) => {
                return self.error_log(
                    PCLZIP_ERR_DIRECTORY_RESTRICTION,
                    &format!("Filename '{raw_entry_name}' rejected: {reason}"),
                );
            }
        };
        if !is_folder && clean_rel.is_empty() {
            return self.error_log(
                PCLZIP_ERR_DIRECTORY_RESTRICTION,
                &format!("Filename '{raw_entry_name}' rejected: empty target path"),
            );
        }
        entry.insert(key("filename"), s(clean_rel.as_bytes()));

        let dest_root = if path.is_empty() {
            Path::new(".")
        } else {
            Path::new(path)
        };

        if !path.is_empty() {
            let joined = if clean_rel.is_empty() {
                path.to_owned()
            } else {
                format!("{path}/{clean_rel}")
            };
            entry.insert(key("filename"), s(joined.as_bytes()));
        }

        let target_fname = entry.get(&key("filename")).map(str_of).unwrap_or_default();
        if let Err(reason) = verify_within_extract_root(dest_root, Path::new(&target_fname)) {
            return self.error_log(
                PCLZIP_ERR_DIRECTORY_RESTRICTION,
                &format!("Filename '{target_fname}' escapes destination directory: {reason}"),
            );
        }

        if let Some(restrict) = options.get(&Key::Int(PCLZIP_OPT_EXTRACT_DIR_RESTRICTION)) {
            let fname = entry.get(&key("filename")).map(str_of).unwrap_or_default();
            let inc = path_inclusion(restrict, &s(fname.as_bytes()))
                .map(|v| v.to_int())
                .unwrap_or(0);
            if inc == 0 {
                return self.error_log(
                    PCLZIP_ERR_DIRECTORY_RESTRICTION,
                    &format!("Filename '{fname}' is outside PCLZIP_OPT_EXTRACT_DIR_RESTRICTION"),
                );
            }
        }

        let stop_on_error = matches!(
            options.get(&Key::Int(PCLZIP_OPT_STOP_ON_ERROR)),
            Some(Value::Bool(true))
        );
        let replace_newer = matches!(
            options.get(&Key::Int(PCLZIP_OPT_REPLACE_NEWER)),
            Some(Value::Bool(true))
        );

        if entry.get(&key("status")).map(str_of).as_deref() == Some("ok") {
            let fname = entry.get(&key("filename")).map(str_of).unwrap_or_default();
            let p = Path::new(&fname);
            if p.exists() {
                if p.is_dir() {
                    entry.insert(key("status"), s(b"already_a_directory"));
                    if stop_on_error {
                        return self.error_log(
                            PCLZIP_ERR_ALREADY_A_DIRECTORY,
                            &format!("Filename '{fname}' is already used by an existing directory"),
                        );
                    }
                } else if !is_writable_file(&fname) {
                    entry.insert(key("status"), s(b"write_protected"));
                    if stop_on_error {
                        return self.error_log(
                            PCLZIP_ERR_WRITE_OPEN_FAIL,
                            &format!("Filename '{fname}' exists and is write protected"),
                        );
                    }
                } else {
                    let entry_mtime = entry.get(&key("mtime")).map(Value::to_int).unwrap_or(0);
                    if file_mtime_secs(&fname) > entry_mtime && !replace_newer {
                        entry.insert(key("status"), s(b"newer_exist"));
                        if stop_on_error {
                            return self.error_log(
                                PCLZIP_ERR_WRITE_OPEN_FAIL,
                                &format!(
                                    "Newer version of '{fname}' exists and option PCLZIP_OPT_REPLACE_NEWER is not selected"
                                ),
                            );
                        }
                    }
                }
            } else {
                let dir_to_check = if is_folder || fname.ends_with(['/', '\\']) {
                    fname.clone()
                } else if !fname.contains(['/', '\\']) {
                    String::new()
                } else {
                    php_dirname(&fname)
                };
                if self.priv_dir_check(&dir_to_check, is_folder) != 1 {
                    entry.insert(key("status"), s(b"path_creation_fail"));
                }
            }
        }

        if entry.get(&key("status")).map(str_of).as_deref() == Some("ok") && !is_folder {
            let fname = entry.get(&key("filename")).map(str_of).unwrap_or_default();
            if let Err(reason) = verify_within_extract_root(dest_root, Path::new(&fname)) {
                return self.error_log(
                    PCLZIP_ERR_DIRECTORY_RESTRICTION,
                    &format!("Filename '{fname}' escapes destination directory: {reason}"),
                );
            }
            let compression = entry
                .get(&key("compression"))
                .map(Value::to_int)
                .unwrap_or(0);
            let comp_size_i64 = entry
                .get(&key("compressed_size"))
                .map(Value::to_int)
                .unwrap_or(0);
            let size_i64 = entry.get(&key("size")).map(Value::to_int).unwrap_or(0);
            if comp_size_i64 < 0
                || size_i64 < 0
                || comp_size_i64 as usize > MAX_PCLZIP_ENTRY_BYTES
                || size_i64 as usize > MAX_PCLZIP_ENTRY_BYTES
            {
                entry.insert(key("status"), s(b"error"));
                return 1;
            }
            let comp_size = comp_size_i64 as usize;
            let size = size_i64 as usize;
            let mtime = entry.get(&key("mtime")).map(Value::to_int).unwrap_or(0);

            if compression == 0 {
                let mut dest = match File::create(&fname) {
                    Ok(f) => f,
                    Err(_) => {
                        entry.insert(key("status"), s(b"write_error"));
                        return 1;
                    }
                };
                if let Some(fd) = self.fd.as_mut() {
                    let _ = util_copy_block(fd, &mut dest, comp_size);
                }
                drop(dest);
                touch_mtime(&fname, mtime);
            } else {
                let flag = entry.get(&key("flag")).map(Value::to_int).unwrap_or(0);
                if (flag & 1) == 1 {
                    return self.error_log(
                        PCLZIP_ERR_UNSUPPORTED_ENCRYPTION,
                        &format!("File '{fname}' is encrypted. Encrypted files are not supported."),
                    );
                }
                let temp_off = options
                    .get(&Key::Int(PCLZIP_OPT_TEMP_FILE_OFF))
                    .is_some_and(Value::to_bool);
                let temp_on = options
                    .get(&Key::Int(PCLZIP_OPT_TEMP_FILE_ON))
                    .is_some_and(Value::to_bool);
                let threshold = options
                    .get(&Key::Int(PCLZIP_OPT_TEMP_FILE_THRESHOLD))
                    .map(Value::to_int);

                if !temp_off && (temp_on || threshold.is_some_and(|t| t <= size as i64)) {
                    let r = self.priv_extract_file_using_temp_file(entry, options);
                    if r < PCLZIP_ERR_NO_ERROR {
                        return r;
                    }
                } else {
                    let mut buf = vec![0u8; comp_size];
                    if comp_size > 0
                        && let Some(fd) = self.fd.as_mut()
                        && fd.read_exact(&mut buf).is_err()
                    {
                        entry.insert(key("status"), s(b"error"));
                        return 1;
                    }
                    let Some(inflated) = inflate_raw(&buf) else {
                        entry.insert(key("status"), s(b"error"));
                        return 1;
                    };
                    let mut dest = match File::create(&fname) {
                        Ok(f) => f,
                        Err(_) => {
                            entry.insert(key("status"), s(b"write_error"));
                            return 1;
                        }
                    };
                    let write_len = size.min(inflated.len());
                    if dest.write_all(&inflated[..write_len]).is_err() {
                        entry.insert(key("status"), s(b"write_error"));
                        return 1;
                    }
                    drop(dest);
                }
                touch_mtime(&fname, mtime);
            }

            if let Some(mode_val) = options.get(&Key::Int(PCLZIP_OPT_SET_CHMOD)) {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = mode_val.to_int() as u32;
                    let _ = fs::set_permissions(&fname, fs::Permissions::from_mode(mode));
                }
                #[cfg(not(unix))]
                let _ = mode_val;
            }
        }
        1
    }

    /// `PclZip::privExtractByRule( &$p_file_list, $p_path, $p_remove_path, $p_remove_all_path, &$p_options )`.
    pub fn priv_extract_by_rule(
        &mut self,
        file_list: &mut Vec<PhpArray>,
        path: &str,
        remove_path: &str,
        remove_all_path: bool,
        options: &PhpArray,
        output: &mut Vec<u8>,
    ) -> i64 {
        self.priv_disable_magic_quotes();

        let mut p_path = path.to_owned();
        let is_win_drive = p_path.len() >= 3 && matches!(&p_path[1..3], ":/" | ":\\");
        if p_path.is_empty()
            || (!p_path.starts_with('/') && !p_path.starts_with("../") && !is_win_drive)
        {
            p_path = format!("./{p_path}");
        }
        if p_path != "./" && p_path != "/" {
            while p_path.ends_with(['/', '\\']) {
                p_path.pop();
            }
        }

        let mut p_remove_path = remove_path.to_owned();
        if !p_remove_path.is_empty() && !p_remove_path.ends_with('/') {
            p_remove_path.push('/');
        }

        let res = self.priv_open_fd("rb");
        if res != 1 {
            self.priv_swap_back_magic_quotes();
            return res;
        }

        let mut central_dir = PhpArray::new();
        let res = self.priv_read_end_central_dir(&mut central_dir);
        if res != 1 {
            self.priv_close_fd();
            self.priv_swap_back_magic_quotes();
            return res;
        }

        let mut pos_entry = central_dir
            .get(&key("offset"))
            .map(Value::to_int)
            .unwrap_or(0) as u64;
        let entries = central_dir
            .get(&key("entries"))
            .map(Value::to_int)
            .unwrap_or(0);
        let stop_on_error = matches!(
            options.get(&Key::Int(PCLZIP_OPT_STOP_ON_ERROR)),
            Some(Value::Bool(true))
        );
        let as_string = options
            .get(&Key::Int(PCLZIP_OPT_EXTRACT_AS_STRING))
            .is_some_and(Value::to_bool);
        let in_output = options
            .get(&Key::Int(PCLZIP_OPT_EXTRACT_IN_OUTPUT))
            .is_some_and(Value::to_bool);

        let mut j_start = 0usize;
        for i in 0..entries {
            if let Some(fd) = self.fd.as_mut()
                && fd.seek(SeekFrom::Start(pos_entry)).is_err()
            {
                self.priv_close_fd();
                self.priv_swap_back_magic_quotes();
                return self.error_log(PCLZIP_ERR_INVALID_ARCHIVE_ZIP, "Invalid archive size");
            }

            let mut hdr = PhpArray::new();
            let res = self.priv_read_central_file_header(&mut hdr);
            if res != 1 {
                self.priv_close_fd();
                self.priv_swap_back_magic_quotes();
                return res;
            }
            hdr.insert(key("index"), Value::Int(i));
            pos_entry = self
                .fd
                .as_mut()
                .and_then(|f| f.stream_position().ok())
                .unwrap_or(pos_entry);

            let mut do_extract = matches_rule(&hdr, i, options, &mut j_start, false);

            let compression = hdr.get(&key("compression")).map(Value::to_int).unwrap_or(0);
            if do_extract && compression != 8 && compression != 0 {
                hdr.insert(key("status"), s(b"unsupported_compression"));
                if stop_on_error {
                    self.priv_swap_back_magic_quotes();
                    let sf = hdr
                        .get(&key("stored_filename"))
                        .map(str_of)
                        .unwrap_or_default();
                    return self.error_log(
                        PCLZIP_ERR_UNSUPPORTED_COMPRESSION,
                        &format!(
                            "Filename '{sf}' is compressed by an unsupported compression method ({compression}) "
                        ),
                    );
                }
            }

            let flag = hdr.get(&key("flag")).map(Value::to_int).unwrap_or(0);
            if do_extract && (flag & 1) == 1 {
                hdr.insert(key("status"), s(b"unsupported_encryption"));
                if stop_on_error {
                    self.priv_swap_back_magic_quotes();
                    let sf = hdr
                        .get(&key("stored_filename"))
                        .map(str_of)
                        .unwrap_or_default();
                    return self.error_log(
                        PCLZIP_ERR_UNSUPPORTED_ENCRYPTION,
                        &format!("Unsupported encryption for  filename '{sf}'"),
                    );
                }
            }

            if do_extract && hdr.get(&key("status")).map(str_of).as_deref() != Some("ok") {
                if let Ok(Value::Array(info)) = self.inner.convert_header2file_info(
                    &Value::Array(hdr.clone()),
                    &Value::Array(PhpArray::new()),
                ) {
                    file_list.push(info);
                }
                do_extract = false;
            }

            if do_extract {
                let offset = hdr.get(&key("offset")).map(Value::to_int).unwrap_or(0) as u64;
                if let Some(fd) = self.fd.as_mut()
                    && fd.seek(SeekFrom::Start(offset)).is_err()
                {
                    self.priv_close_fd();
                    self.priv_swap_back_magic_quotes();
                    return self.error_log(PCLZIP_ERR_INVALID_ARCHIVE_ZIP, "Invalid archive size");
                }

                if as_string {
                    let mut content = Vec::new();
                    let r1 = self.priv_extract_file_as_string(&mut hdr, &mut content, options);
                    if r1 < 1 {
                        self.priv_close_fd();
                        self.priv_swap_back_magic_quotes();
                        return r1;
                    }
                    if let Ok(Value::Array(mut info)) = self.inner.convert_header2file_info(
                        &Value::Array(hdr.clone()),
                        &Value::Array(PhpArray::new()),
                    ) {
                        info.insert(key("content"), Value::String(content));
                        file_list.push(info);
                    }
                    if r1 == PCLZIP_ERR_USER_ABORTED {
                        break;
                    }
                } else if in_output {
                    let r1 = self.priv_extract_file_in_output(&mut hdr, options, output);
                    if r1 < 1 {
                        self.priv_close_fd();
                        self.priv_swap_back_magic_quotes();
                        return r1;
                    }
                    if let Ok(Value::Array(info)) = self.inner.convert_header2file_info(
                        &Value::Array(hdr.clone()),
                        &Value::Array(PhpArray::new()),
                    ) {
                        file_list.push(info);
                    }
                    if r1 == PCLZIP_ERR_USER_ABORTED {
                        break;
                    }
                } else {
                    let r1 = self.priv_extract_file(
                        &mut hdr,
                        &p_path,
                        &p_remove_path,
                        remove_all_path,
                        options,
                    );
                    if r1 < 1 {
                        self.priv_close_fd();
                        self.priv_swap_back_magic_quotes();
                        return r1;
                    }
                    if let Ok(Value::Array(info)) = self.inner.convert_header2file_info(
                        &Value::Array(hdr.clone()),
                        &Value::Array(PhpArray::new()),
                    ) {
                        file_list.push(info);
                    }
                    if r1 == PCLZIP_ERR_USER_ABORTED {
                        break;
                    }
                }
            }
        }

        self.priv_close_fd();
        self.priv_swap_back_magic_quotes();
        1
    }

    /// `PclZip::extract( ... )`.
    pub fn extract(&mut self, args: &[Value], output: &mut Vec<u8>) -> Value {
        self.error_reset();
        if !self.priv_check_format(0) {
            return Value::Int(0);
        }

        let mut options = PhpArray::new();
        options.insert(Key::Int(PCLZIP_OPT_EXTRACT_AS_STRING), Value::Bool(false));
        let mut path = String::new();
        let mut remove_path = String::new();
        let mut remove_all_path = false;

        if !args.is_empty() {
            if matches!(args[0], Value::Int(n) if n > 77000) {
                let mut req = PhpArray::new();
                for opt in [
                    PCLZIP_OPT_PATH,
                    PCLZIP_OPT_REMOVE_PATH,
                    PCLZIP_OPT_REMOVE_ALL_PATH,
                    PCLZIP_OPT_ADD_PATH,
                    PCLZIP_CB_PRE_EXTRACT,
                    PCLZIP_CB_POST_EXTRACT,
                    PCLZIP_OPT_SET_CHMOD,
                    PCLZIP_OPT_BY_NAME,
                    PCLZIP_OPT_BY_EREG,
                    PCLZIP_OPT_BY_PREG,
                    PCLZIP_OPT_BY_INDEX,
                    PCLZIP_OPT_EXTRACT_AS_STRING,
                    PCLZIP_OPT_EXTRACT_IN_OUTPUT,
                    PCLZIP_OPT_REPLACE_NEWER,
                    PCLZIP_OPT_STOP_ON_ERROR,
                    PCLZIP_OPT_EXTRACT_DIR_RESTRICTION,
                    PCLZIP_OPT_TEMP_FILE_THRESHOLD,
                    PCLZIP_OPT_TEMP_FILE_ON,
                    PCLZIP_OPT_TEMP_FILE_OFF,
                ] {
                    req.insert(Key::Int(opt), s(b"optional"));
                }
                if self.priv_parse_options(args, &mut options, Some(&req), &[]) != 1 {
                    return Value::Int(0);
                }
                if let Some(p) = options.get(&Key::Int(PCLZIP_OPT_PATH)) {
                    path = str_of(p);
                }
                if let Some(rp) = options.get(&Key::Int(PCLZIP_OPT_REMOVE_PATH)) {
                    remove_path = str_of(rp);
                }
                if let Some(ra) = options.get(&Key::Int(PCLZIP_OPT_REMOVE_ALL_PATH)) {
                    remove_all_path = ra.to_bool();
                }
                if let Some(ap) = options.get(&Key::Int(PCLZIP_OPT_ADD_PATH)) {
                    if !path.is_empty() && !path.ends_with('/') {
                        path.push('/');
                    }
                    path.push_str(&str_of(ap));
                }
            } else {
                path = str_of(&args[0]);
                if args.len() == 2 {
                    remove_path = str_of(&args[1]);
                } else if args.len() > 2 {
                    self.error_log(
                        PCLZIP_ERR_INVALID_PARAMETER,
                        "Invalid number / type of arguments",
                    );
                    return Value::Int(0);
                }
            }
        }

        let mut list = Vec::new();
        let res = self.priv_extract_by_rule(
            &mut list,
            &path,
            &remove_path,
            remove_all_path,
            &options,
            output,
        );
        if res < 1 {
            return Value::Int(0);
        }
        let mut out = PhpArray::new();
        for (i, item) in list.into_iter().enumerate() {
            out.insert(Key::Int(i as i64), Value::Array(item));
        }
        Value::Array(out)
    }

    /// `PclZip::extractByIndex( $p_index, ... )`.
    pub fn extract_by_index(
        &mut self,
        index: &Value,
        extra_args: &[Value],
        output: &mut Vec<u8>,
    ) -> Value {
        self.error_reset();
        if !self.priv_check_format(0) {
            return Value::Int(0);
        }

        let mut options = PhpArray::new();
        options.insert(Key::Int(PCLZIP_OPT_EXTRACT_AS_STRING), Value::Bool(false));
        let mut path = String::new();
        let mut remove_path = String::new();
        let mut remove_all_path = false;

        if !extra_args.is_empty() {
            if matches!(extra_args[0], Value::Int(n) if n > 77000) {
                let mut req = PhpArray::new();
                for opt in [
                    PCLZIP_OPT_PATH,
                    PCLZIP_OPT_REMOVE_PATH,
                    PCLZIP_OPT_REMOVE_ALL_PATH,
                    PCLZIP_OPT_EXTRACT_AS_STRING,
                    PCLZIP_OPT_ADD_PATH,
                    PCLZIP_CB_PRE_EXTRACT,
                    PCLZIP_CB_POST_EXTRACT,
                    PCLZIP_OPT_SET_CHMOD,
                    PCLZIP_OPT_REPLACE_NEWER,
                    PCLZIP_OPT_STOP_ON_ERROR,
                    PCLZIP_OPT_EXTRACT_DIR_RESTRICTION,
                    PCLZIP_OPT_TEMP_FILE_THRESHOLD,
                    PCLZIP_OPT_TEMP_FILE_ON,
                    PCLZIP_OPT_TEMP_FILE_OFF,
                ] {
                    req.insert(Key::Int(opt), s(b"optional"));
                }
                if self.priv_parse_options(extra_args, &mut options, Some(&req), &[]) != 1 {
                    return Value::Int(0);
                }
                if let Some(p) = options.get(&Key::Int(PCLZIP_OPT_PATH)) {
                    path = str_of(p);
                }
                if let Some(rp) = options.get(&Key::Int(PCLZIP_OPT_REMOVE_PATH)) {
                    remove_path = str_of(rp);
                }
                if let Some(ra) = options.get(&Key::Int(PCLZIP_OPT_REMOVE_ALL_PATH)) {
                    remove_all_path = ra.to_bool();
                }
                if let Some(ap) = options.get(&Key::Int(PCLZIP_OPT_ADD_PATH)) {
                    if !path.is_empty() && !path.ends_with('/') {
                        path.push('/');
                    }
                    path.push_str(&str_of(ap));
                }
            } else {
                path = str_of(&extra_args[0]);
                if extra_args.len() == 2 {
                    remove_path = str_of(&extra_args[1]);
                } else if extra_args.len() > 2 {
                    self.error_log(
                        PCLZIP_ERR_INVALID_PARAMETER,
                        "Invalid number / type of arguments",
                    );
                    return Value::Int(0);
                }
            }
        }

        let mut req_idx = PhpArray::new();
        req_idx.insert(Key::Int(PCLZIP_OPT_BY_INDEX), s(b"optional"));
        let mut idx_opts = PhpArray::new();
        let trick_args = [Value::Int(PCLZIP_OPT_BY_INDEX), index.clone()];
        if self.priv_parse_options(&trick_args, &mut idx_opts, Some(&req_idx), &[]) != 1 {
            return Value::Int(0);
        }
        if let Some(v) = idx_opts.get(&Key::Int(PCLZIP_OPT_BY_INDEX)) {
            options.insert(Key::Int(PCLZIP_OPT_BY_INDEX), v.clone());
        }

        let mut list = Vec::new();
        let res = self.priv_extract_by_rule(
            &mut list,
            &path,
            &remove_path,
            remove_all_path,
            &options,
            output,
        );
        if res < 1 {
            return Value::Int(0);
        }
        let mut out = PhpArray::new();
        for (i, item) in list.into_iter().enumerate() {
            out.insert(Key::Int(i as i64), Value::Array(item));
        }
        Value::Array(out)
    }

    /// `PclZip::privDeleteByRule( &$p_result_list, &$p_options )`.
    pub fn priv_delete_by_rule(
        &mut self,
        result_list: &mut Vec<PhpArray>,
        options: &PhpArray,
    ) -> i64 {
        let res = self.priv_open_fd("rb");
        if res != 1 {
            return res;
        }

        let mut central_dir = PhpArray::new();
        let res = self.priv_read_end_central_dir(&mut central_dir);
        if res != 1 {
            self.priv_close_fd();
            return res;
        }

        let pos_entry = central_dir
            .get(&key("offset"))
            .map(Value::to_int)
            .unwrap_or(0) as u64;
        if let Some(fd) = self.fd.as_mut()
            && fd.seek(SeekFrom::Start(pos_entry)).is_err()
        {
            self.priv_close_fd();
            return self.error_log(PCLZIP_ERR_INVALID_ARCHIVE_ZIP, "Invalid archive size");
        }

        let entries = central_dir
            .get(&key("entries"))
            .map(Value::to_int)
            .unwrap_or(0);
        let mut kept_headers: Vec<PhpArray> = Vec::new();
        let mut j_start = 0usize;

        for i in 0..entries {
            let mut hdr = PhpArray::new();
            let res = self.priv_read_central_file_header(&mut hdr);
            if res != 1 {
                self.priv_close_fd();
                return res;
            }
            hdr.insert(key("index"), Value::Int(i));
            let found = matches_rule(&hdr, i, options, &mut j_start, true);
            if !found {
                kept_headers.push(hdr);
            }
        }

        if !kept_headers.is_empty() {
            let (temp_name, temp_file) = match create_unique_temp_file("tmp") {
                Ok(pair) => pair,
                Err(_) => {
                    self.priv_close_fd();
                    return self.error_log(
                        PCLZIP_ERR_WRITE_OPEN_FAIL,
                        "Unable to create temporary archive file in binary write mode",
                    );
                }
            };
            let mut temp_zip = PclZipArchive::new(&temp_name);
            temp_zip.fd = Some(temp_file);
            temp_zip.inner.zip_fd = Value::Int(1);

            for hdr in &mut kept_headers {
                let offset = hdr.get(&key("offset")).map(Value::to_int).unwrap_or(0) as u64;
                if let Some(fd) = self.fd.as_mut()
                    && fd.seek(SeekFrom::Start(offset)).is_err()
                {
                    self.priv_close_fd();
                    temp_zip.priv_close_fd();
                    let _ = fs::remove_file(&temp_name);
                    return self.error_log(PCLZIP_ERR_INVALID_ARCHIVE_ZIP, "Invalid archive size");
                }
                let mut local_hdr = PhpArray::new();
                let res = self.priv_read_file_header(&mut local_hdr);
                if res != 1 {
                    self.priv_close_fd();
                    temp_zip.priv_close_fd();
                    let _ = fs::remove_file(&temp_name);
                    return res;
                }
                let _ = Self::priv_check_file_headers(&mut local_hdr, hdr);

                let res = temp_zip.priv_write_file_header(hdr);
                if res != 1 {
                    self.priv_close_fd();
                    temp_zip.priv_close_fd();
                    let _ = fs::remove_file(&temp_name);
                    return res;
                }
                let comp_size = hdr
                    .get(&key("compressed_size"))
                    .map(Value::to_int)
                    .unwrap_or(0) as usize;
                if let (Some(src), Some(dst)) = (self.fd.as_mut(), temp_zip.fd.as_mut()) {
                    let r = util_copy_block(src, dst, comp_size);
                    if r != 1 {
                        self.priv_close_fd();
                        temp_zip.priv_close_fd();
                        let _ = fs::remove_file(&temp_name);
                        return r;
                    }
                }
            }

            let new_offset = temp_zip
                .fd
                .as_mut()
                .and_then(|f| f.stream_position().ok())
                .unwrap_or(0) as u32;

            for hdr in &kept_headers {
                let res = temp_zip.priv_write_central_file_header(hdr);
                if res != 1 {
                    temp_zip.priv_close_fd();
                    self.priv_close_fd();
                    let _ = fs::remove_file(&temp_name);
                    return res;
                }
                if let Ok(Value::Array(info)) = temp_zip.inner.convert_header2file_info(
                    &Value::Array(hdr.clone()),
                    &Value::Array(PhpArray::new()),
                ) {
                    result_list.push(info);
                }
            }

            let comment = options
                .get(&Key::Int(PCLZIP_OPT_COMMENT))
                .map(str_of)
                .unwrap_or_default();
            let end_pos = temp_zip
                .fd
                .as_mut()
                .and_then(|f| f.stream_position().ok())
                .unwrap_or(0) as u32;
            let cdir_size = end_pos.saturating_sub(new_offset);
            let res = temp_zip.priv_write_central_header(
                kept_headers.len() as u16,
                cdir_size,
                new_offset,
                comment.as_bytes(),
            );
            if res != 1 {
                temp_zip.priv_close_fd();
                self.priv_close_fd();
                let _ = fs::remove_file(&temp_name);
                return res;
            }

            temp_zip.priv_close_fd();
            self.priv_close_fd();
            let zipname = self.zipname_str();
            let _ = fs::remove_file(&zipname);
            util_rename(&temp_name, &zipname);
        } else if entries != 0 {
            self.priv_close_fd();
            let res = self.priv_open_fd("wb");
            if res != 1 {
                return res;
            }
            let res = self.priv_write_central_header(0, 0, 0, b"");
            if res != 1 {
                return res;
            }
            self.priv_close_fd();
        } else {
            self.priv_close_fd();
        }

        1
    }

    /// `PclZip::delete( ... )`.
    pub fn delete(&mut self, args: &[Value]) -> Value {
        self.error_reset();
        if !self.priv_check_format(0) {
            return Value::Int(0);
        }

        let mut options = PhpArray::new();
        if !args.is_empty() {
            let mut req = PhpArray::new();
            for opt in [
                PCLZIP_OPT_BY_NAME,
                PCLZIP_OPT_BY_EREG,
                PCLZIP_OPT_BY_PREG,
                PCLZIP_OPT_BY_INDEX,
            ] {
                req.insert(Key::Int(opt), s(b"optional"));
            }
            if self.priv_parse_options(args, &mut options, Some(&req), &[]) != 1 {
                return Value::Int(0);
            }
        }

        self.priv_disable_magic_quotes();
        let mut list = Vec::new();
        let res = self.priv_delete_by_rule(&mut list, &options);
        if res != 1 {
            self.priv_swap_back_magic_quotes();
            return Value::Int(0);
        }
        self.priv_swap_back_magic_quotes();

        let mut out = PhpArray::new();
        for (i, item) in list.into_iter().enumerate() {
            out.insert(Key::Int(i as i64), Value::Array(item));
        }
        Value::Array(out)
    }

    /// `PclZip::deleteByIndex( $p_index )`.
    pub fn delete_by_index(&mut self, index: &Value) -> Value {
        self.delete(&[Value::Int(PCLZIP_OPT_BY_INDEX), index.clone()])
    }

    /// `PclZip::privDuplicate( $p_archive_filename )`.
    pub fn priv_duplicate(&mut self, archive_filename: &str) -> i64 {
        if !Path::new(archive_filename).is_file() {
            return 1;
        }
        let res = self.priv_open_fd("wb");
        if res != 1 {
            return res;
        }
        let mut src = match File::open(archive_filename) {
            Ok(f) => f,
            Err(_) => {
                self.priv_close_fd();
                return self.error_log(
                    PCLZIP_ERR_READ_OPEN_FAIL,
                    &format!(
                        "Unable to open archive file '{archive_filename}' in binary write mode"
                    ),
                );
            }
        };
        let size = fs::metadata(archive_filename)
            .map(|m| m.len() as usize)
            .unwrap_or(0);
        if let Some(fd) = self.fd.as_mut() {
            let _ = util_copy_block(&mut src, fd, size);
        }
        drop(src);
        self.priv_close_fd();
        1
    }

    /// `PclZip::duplicate( $p_archive )`.
    pub fn duplicate(&mut self, archive: &Value, is_pclzip_object: bool) -> i64 {
        self.error_reset();
        if is_pclzip_object {
            let name = str_of(archive);
            return self.priv_duplicate(&name);
        }
        match archive {
            Value::String(b) => {
                let name = String::from_utf8_lossy(b).into_owned();
                if !Path::new(&name).is_file() {
                    self.error_log(
                        PCLZIP_ERR_MISSING_FILE,
                        &format!("No file with filename '{name}'"),
                    );
                    return PCLZIP_ERR_MISSING_FILE;
                }
                self.priv_duplicate(&name)
            }
            _ => {
                self.error_log(
                    PCLZIP_ERR_INVALID_PARAMETER,
                    "Invalid variable type p_archive_to_add",
                );
                PCLZIP_ERR_INVALID_PARAMETER
            }
        }
    }

    /// `PclZip::privMerge( &$p_archive_to_add )`.
    pub fn priv_merge(&mut self, archive_to_add: &mut PclZipArchive) -> i64 {
        let add_name = archive_to_add.zipname_str();
        if !Path::new(&add_name).is_file() {
            return 1;
        }
        let my_name = self.zipname_str();
        if !Path::new(&my_name).is_file() {
            return self.priv_duplicate(&add_name);
        }

        let res = self.priv_open_fd("rb");
        if res != 1 {
            return res;
        }
        let mut central_dir = PhpArray::new();
        let res = self.priv_read_end_central_dir(&mut central_dir);
        if res != 1 {
            self.priv_close_fd();
            return res;
        }
        if let Some(fd) = self.fd.as_mut() {
            let _ = fd.seek(SeekFrom::Start(0));
        }

        let res = archive_to_add.priv_open_fd("rb");
        if res != 1 {
            self.priv_close_fd();
            return res;
        }
        let mut central_dir_to_add = PhpArray::new();
        let res = archive_to_add.priv_read_end_central_dir(&mut central_dir_to_add);
        if res != 1 {
            self.priv_close_fd();
            archive_to_add.priv_close_fd();
            return res;
        }
        if let Some(fd) = archive_to_add.fd.as_mut() {
            let _ = fd.seek(SeekFrom::Start(0));
        }

        let (temp_name, mut temp_fd) = match create_unique_temp_file("tmp") {
            Ok(pair) => pair,
            Err(_) => {
                self.priv_close_fd();
                archive_to_add.priv_close_fd();
                return self.error_log(
                    PCLZIP_ERR_READ_OPEN_FAIL,
                    "Unable to create temporary file in binary write mode",
                );
            }
        };

        let my_offset = central_dir
            .get(&key("offset"))
            .map(Value::to_int)
            .unwrap_or(0) as usize;
        if let Some(fd) = self.fd.as_mut() {
            let _ = util_copy_block(fd, &mut temp_fd, my_offset);
        }
        let add_offset = central_dir_to_add
            .get(&key("offset"))
            .map(Value::to_int)
            .unwrap_or(0) as usize;
        if let Some(fd) = archive_to_add.fd.as_mut() {
            let _ = util_copy_block(fd, &mut temp_fd, add_offset);
        }

        let new_cdir_offset = temp_fd.stream_position().unwrap_or(0) as u32;

        let my_cdir_size = central_dir
            .get(&key("size"))
            .map(Value::to_int)
            .unwrap_or(0) as usize;
        if let Some(fd) = self.fd.as_mut() {
            let _ = util_copy_block(fd, &mut temp_fd, my_cdir_size);
        }
        let add_cdir_size = central_dir_to_add
            .get(&key("size"))
            .map(Value::to_int)
            .unwrap_or(0) as usize;
        if let Some(fd) = archive_to_add.fd.as_mut() {
            let _ = util_copy_block(fd, &mut temp_fd, add_cdir_size);
        }

        let c1 = central_dir
            .get(&key("comment"))
            .map(str_of)
            .unwrap_or_default();
        let c2 = central_dir_to_add
            .get(&key("comment"))
            .map(str_of)
            .unwrap_or_default();
        let comment = format!("{c1} {c2}");

        let end_pos = temp_fd.stream_position().unwrap_or(0) as u32;
        let new_cdir_size = end_pos.saturating_sub(new_cdir_offset);

        let old_fd = self.fd.replace(temp_fd);
        let e1 = central_dir
            .get(&key("entries"))
            .map(Value::to_int)
            .unwrap_or(0) as u16;
        let e2 = central_dir_to_add
            .get(&key("entries"))
            .map(Value::to_int)
            .unwrap_or(0) as u16;
        let res = self.priv_write_central_header(
            e1 + e2,
            new_cdir_size,
            new_cdir_offset,
            comment.as_bytes(),
        );
        if res != 1 {
            self.priv_close_fd();
            archive_to_add.priv_close_fd();
            drop(old_fd);
            let _ = fs::remove_file(&temp_name);
            return res;
        }

        let temp_file = self.fd.take();
        self.fd = old_fd;
        self.priv_close_fd();
        archive_to_add.priv_close_fd();
        drop(temp_file);

        let _ = fs::remove_file(&my_name);
        util_rename(&temp_name, &my_name);
        1
    }

    /// `PclZip::merge( $p_archive_to_add )`.
    pub fn merge(&mut self, archive_to_add: &Value, is_pclzip_object: bool) -> i64 {
        self.error_reset();
        if !self.priv_check_format(0) {
            return 0;
        }
        if is_pclzip_object {
            let name = str_of(archive_to_add);
            let mut other = PclZipArchive::new(&name);
            return self.priv_merge(&mut other);
        }
        match archive_to_add {
            Value::String(b) => {
                let name = String::from_utf8_lossy(b).into_owned();
                let mut other = PclZipArchive::new(&name);
                self.priv_merge(&mut other)
            }
            _ => {
                self.error_log(
                    PCLZIP_ERR_INVALID_PARAMETER,
                    "Invalid variable type p_archive_to_add",
                );
                PCLZIP_ERR_INVALID_PARAMETER
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        !crc
    }

    fn build_stored_zip(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for &(name, data) in entries {
            let offset = out.len() as u32;
            let crc = crc32(data);
            let len = data.len() as u32;
            let name_len = name.len() as u16;

            // Local file header
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // compression = stored
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name);
            out.extend_from_slice(data);

            // Central directory header
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes()); // version made by
            central.extend_from_slice(&20u16.to_le_bytes()); // version needed
            central.extend_from_slice(&0u16.to_le_bytes()); // flags
            central.extend_from_slice(&0u16.to_le_bytes()); // compression
            central.extend_from_slice(&0u16.to_le_bytes()); // mod time
            central.extend_from_slice(&0u16.to_le_bytes()); // mod date
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&name_len.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // extra len
            central.extend_from_slice(&0u16.to_le_bytes()); // comment len
            central.extend_from_slice(&0u16.to_le_bytes()); // disk number
            central.extend_from_slice(&0u16.to_le_bytes()); // internal attr
            central.extend_from_slice(&0u32.to_le_bytes()); // external attr
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name);
        }
        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);

        // End of central directory
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn rejects_zip_slip_paths_during_extract() {
        let base = std::env::temp_dir().join(format!("wprs-zipslip-{}", random_hex_16()));
        let dest = base.join("dest");
        fs::create_dir_all(&dest).unwrap();

        let bad_names: &[&[u8]] = &[
            b"../evil.txt",
            b"sub/../../evil.txt",
            b"/tmp/wprs_abs_evil.txt",
            b"..\\win_evil.txt",
            b"C:\\evil.txt",
            b"bad\0name.txt",
        ];

        for (i, &name) in bad_names.iter().enumerate() {
            let zip_path = base.join(format!("bad-{i}.zip"));
            fs::write(&zip_path, build_stored_zip(&[(name, b"pwned")])).unwrap();
            let mut archive = PclZipArchive::new(zip_path.to_str().unwrap());
            let mut out = Vec::new();
            let res = archive.extract(
                &[
                    Value::Int(PCLZIP_OPT_PATH),
                    Value::String(dest.to_str().unwrap().as_bytes().to_vec()),
                ],
                &mut out,
            );
            assert_eq!(
                res,
                Value::Int(0),
                "expected malicious entry {:?} to be rejected",
                String::from_utf8_lossy(name)
            );
            assert_eq!(archive.error_code(), PCLZIP_ERR_DIRECTORY_RESTRICTION);
        }

        assert!(!base.join("evil.txt").exists());
        assert!(!Path::new("/tmp/wprs_abs_evil.txt").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape_during_extract() {
        let base = std::env::temp_dir().join(format!("wprs-zipsym-{}", random_hex_16()));
        let dest = base.join("dest");
        let outside = base.join("outside");
        fs::create_dir_all(&dest).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, dest.join("escape")).unwrap();

        let zip_path = base.join("sym.zip");
        fs::write(
            &zip_path,
            build_stored_zip(&[(b"escape/escaped.txt", b"pwned")]),
        )
        .unwrap();

        let mut archive = PclZipArchive::new(zip_path.to_str().unwrap());
        let mut out = Vec::new();
        let res = archive.extract(
            &[
                Value::Int(PCLZIP_OPT_PATH),
                Value::String(dest.to_str().unwrap().as_bytes().to_vec()),
            ],
            &mut out,
        );
        assert_eq!(res, Value::Int(0));
        assert_eq!(archive.error_code(), PCLZIP_ERR_DIRECTORY_RESTRICTION);
        assert!(!outside.join("escaped.txt").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn extracts_safe_relative_entries_and_creates_unpredictable_temp_files() {
        let base = std::env::temp_dir().join(format!("wprs-zipok-{}", random_hex_16()));
        let dest = base.join("dest");
        fs::create_dir_all(&dest).unwrap();

        let zip_path = base.join("good.zip");
        fs::write(
            &zip_path,
            build_stored_zip(&[(b"nested/hello.txt", b"hello world")]),
        )
        .unwrap();

        let mut archive = PclZipArchive::new(zip_path.to_str().unwrap());
        let mut out = Vec::new();
        let res = archive.extract(
            &[
                Value::Int(PCLZIP_OPT_PATH),
                Value::String(dest.to_str().unwrap().as_bytes().to_vec()),
            ],
            &mut out,
        );
        assert!(matches!(res, Value::Array(_)));
        assert_eq!(
            fs::read(dest.join("nested/hello.txt")).unwrap(),
            b"hello world"
        );
        let _ = fs::remove_dir_all(&base);

        // Verify unpredictable temp file creation with O_EXCL and 0600 on Unix.
        let (p1, f1) = create_unique_temp_file("tmp").unwrap();
        let (p2, f2) = create_unique_temp_file("tmp").unwrap();
        assert_ne!(p1, p2);
        let pid_prefix = format!("pclzip-{}-", std::process::id());
        assert!(
            !Path::new(&p1)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&pid_prefix)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&p1).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        drop(f1);
        drop(f2);
        let _ = fs::remove_file(&p1);
        let _ = fs::remove_file(&p2);
    }
}
