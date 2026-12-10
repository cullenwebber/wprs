//! Full archive operations for `wp-admin/includes/class-pclzip.php`:
//! - `PclZipUtilCopyBlock`, `PclZipUtilRename`
//! - `PclZip` file I/O, option/descriptor parsing, ZIP header read/write,
//!   `privCheckFormat`, `privCheckFileHeaders`, `privList`, `listContent`,
//!   `properties`, `privCreate`, `create`.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use flate2::Compression;
use flate2::Crc;
use flate2::write::DeflateEncoder;
use wprs_php::{Key, PhpArray, Value};

use crate::pclzip::{PclZip, option_text, path_reduction, translate_win_path};

pub const PCLZIP_READ_BLOCK_SIZE: usize = 2048;

pub const PCLZIP_ERR_NO_ERROR: i64 = 0;
pub const PCLZIP_ERR_WRITE_OPEN_FAIL: i64 = -1;
pub const PCLZIP_ERR_READ_OPEN_FAIL: i64 = -2;
pub const PCLZIP_ERR_INVALID_PARAMETER: i64 = -3;
pub const PCLZIP_ERR_MISSING_FILE: i64 = -4;
pub const PCLZIP_ERR_FILENAME_TOO_LONG: i64 = -5;
pub const PCLZIP_ERR_INVALID_ZIP: i64 = -6;
pub const PCLZIP_ERR_BAD_EXTRACTED_FILE: i64 = -7;
pub const PCLZIP_ERR_DIR_CREATE_FAIL: i64 = -8;
pub const PCLZIP_ERR_BAD_EXTENSION: i64 = -9;
pub const PCLZIP_ERR_BAD_FORMAT: i64 = -10;
pub const PCLZIP_ERR_DELETE_FILE_FAIL: i64 = -11;
pub const PCLZIP_ERR_RENAME_FILE_FAIL: i64 = -12;
pub const PCLZIP_ERR_BAD_CHECKSUM: i64 = -13;
pub const PCLZIP_ERR_INVALID_ARCHIVE_ZIP: i64 = -14;
pub const PCLZIP_ERR_MISSING_OPTION_VALUE: i64 = -15;
pub const PCLZIP_ERR_INVALID_OPTION_VALUE: i64 = -16;
pub const PCLZIP_ERR_UNSUPPORTED_COMPRESSION: i64 = -18;
pub const PCLZIP_ERR_UNSUPPORTED_ENCRYPTION: i64 = -19;
pub const PCLZIP_ERR_INVALID_ATTRIBUTE_VALUE: i64 = -20;
pub const PCLZIP_ERR_DIRECTORY_RESTRICTION: i64 = -21;

pub const PCLZIP_OPT_PATH: i64 = 77001;
pub const PCLZIP_OPT_ADD_PATH: i64 = 77002;
pub const PCLZIP_OPT_REMOVE_PATH: i64 = 77003;
pub const PCLZIP_OPT_REMOVE_ALL_PATH: i64 = 77004;
pub const PCLZIP_OPT_SET_CHMOD: i64 = 77005;
pub const PCLZIP_OPT_EXTRACT_AS_STRING: i64 = 77006;
pub const PCLZIP_OPT_NO_COMPRESSION: i64 = 77007;
pub const PCLZIP_OPT_BY_NAME: i64 = 77008;
pub const PCLZIP_OPT_BY_INDEX: i64 = 77009;
pub const PCLZIP_OPT_BY_EREG: i64 = 77010;
pub const PCLZIP_OPT_BY_PREG: i64 = 77011;
pub const PCLZIP_OPT_COMMENT: i64 = 77012;
pub const PCLZIP_OPT_ADD_COMMENT: i64 = 77013;
pub const PCLZIP_OPT_PREPEND_COMMENT: i64 = 77014;
pub const PCLZIP_OPT_EXTRACT_IN_OUTPUT: i64 = 77015;
pub const PCLZIP_OPT_REPLACE_NEWER: i64 = 77016;
pub const PCLZIP_OPT_STOP_ON_ERROR: i64 = 77017;
pub const PCLZIP_OPT_EXTRACT_DIR_RESTRICTION: i64 = 77019;
pub const PCLZIP_OPT_TEMP_FILE_THRESHOLD: i64 = 77020;
pub const PCLZIP_OPT_TEMP_FILE_ON: i64 = 77021;
pub const PCLZIP_OPT_TEMP_FILE_OFF: i64 = 77022;

pub const PCLZIP_CB_PRE_EXTRACT: i64 = 78001;
pub const PCLZIP_CB_POST_EXTRACT: i64 = 78002;
pub const PCLZIP_CB_PRE_ADD: i64 = 78003;
pub const PCLZIP_CB_POST_ADD: i64 = 78004;

pub const PCLZIP_ATT_FILE_NAME: i64 = 79001;
pub const PCLZIP_ATT_FILE_NEW_SHORT_NAME: i64 = 79002;
pub const PCLZIP_ATT_FILE_NEW_FULL_NAME: i64 = 79003;
pub const PCLZIP_ATT_FILE_MTIME: i64 = 79004;
pub const PCLZIP_ATT_FILE_CONTENT: i64 = 79005;
pub const PCLZIP_ATT_FILE_COMMENT: i64 = 79006;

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

fn opt_text(opt: i64) -> String {
    option_text(&Value::Int(opt))
        .map(|v| str_of(&v))
        .unwrap_or_else(|_| "Unknown".to_owned())
}

/// Civil UTC calendar breakdown of a Unix timestamp (Hinnant's algorithm).
fn unix_to_utc_ymd_hms(ts: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = ts.div_euclid(86_400);
    let secs = ts.rem_euclid(86_400) as u32;
    let hour = secs / 3600;
    let min = (secs % 3600) / 60;
    let sec = secs % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = y + i64::from(m <= 2);
    (year, m, d, hour, min, sec)
}

fn utc_ymd_hms_to_unix(year: i64, month: i64, day: i64, hour: i64, min: i64, sec: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400 + hour * 3600 + min * 60 + sec
}

pub fn unix_to_dos(mtime: i64) -> (u16, u16) {
    let (year, mon, mday, hour, min, sec) = unix_to_utc_ymd_hms(mtime);
    let v_mtime = ((hour << 11) + (min << 5) + (sec / 2)) as u16;
    let v_mdate = ((((year - 1980) as u32) << 9) + (mon << 5) + mday) as u16;
    (v_mtime, v_mdate)
}

pub fn dos_to_unix(dos_time: u16, dos_date: u16) -> i64 {
    let hour = i64::from((dos_time & 0xF800) >> 11);
    let min = i64::from((dos_time & 0x07E0) >> 5);
    let sec = i64::from((dos_time & 0x001F) * 2);
    let year = i64::from((dos_date & 0xFE00) >> 9) + 1980;
    let mon = i64::from((dos_date & 0x01E0) >> 5);
    let day = i64::from(dos_date & 0x001F);
    utc_ymd_hms_to_unix(year, mon, day, hour, min, sec)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = Crc::new();
    crc.update(data);
    crc.sum()
}

fn deflate_raw(data: &[u8]) -> Vec<u8> {
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    let _ = enc.write_all(data);
    enc.finish().unwrap_or_default()
}

/// `PclZipUtilCopyBlock( $p_src, $p_dest, $p_size, $p_mode = 0 )`.
pub fn util_copy_block<R: Read, W: Write>(src: &mut R, dest: &mut W, mut size: usize) -> i64 {
    let mut buf = [0u8; PCLZIP_READ_BLOCK_SIZE];
    while size > 0 {
        let to_read = size.min(PCLZIP_READ_BLOCK_SIZE);
        let n = src.read(&mut buf[..to_read]).unwrap_or(0);
        if n > 0 {
            let _ = dest.write_all(&buf[..n]);
        }
        size -= to_read;
    }
    1
}

/// `PclZipUtilRename( $p_src, $p_dest )`.
pub fn util_rename(src: &str, dest: &str) -> i64 {
    if fs::rename(src, dest).is_ok() {
        return 1;
    }
    if fs::copy(src, dest).is_err() {
        return 0;
    }
    if fs::remove_file(src).is_err() {
        return 0;
    }
    1
}

/// A live `PclZip` archive handle wrapping `PclZip` metadata + open file descriptor.
#[derive(Debug)]
pub struct PclZipArchive {
    pub inner: PclZip,
    pub fd: Option<File>,
}

impl PclZipArchive {
    pub fn new(zipname: &str) -> Self {
        Self {
            inner: PclZip::new(&s(zipname.as_bytes())),
            fd: None,
        }
    }

    pub fn zipname_str(&self) -> String {
        str_of(&self.inner.zipname)
    }

    pub fn error_code(&self) -> i64 {
        self.inner.error_code.to_int()
    }

    pub fn error_log(&mut self, code: i64, msg: &str) -> i64 {
        self.inner.error_log(&Value::Int(code), &s(msg.as_bytes()));
        code
    }

    pub fn error_reset(&mut self) {
        self.inner.error_reset();
    }

    /// `PclZip::privDisableMagicQuotes()`.
    pub fn priv_disable_magic_quotes(&mut self) -> i64 {
        1
    }

    /// `PclZip::privSwapBackMagicQuotes()`.
    pub fn priv_swap_back_magic_quotes(&mut self) -> i64 {
        1
    }

    /// `PclZip::privOpenFd( $p_mode )`.
    pub fn priv_open_fd(&mut self, mode: &str) -> i64 {
        if self.fd.is_some() {
            let name = self.zipname_str();
            return self.error_log(
                PCLZIP_ERR_READ_OPEN_FAIL,
                &format!("Zip file '{name}' already open"),
            );
        }
        let path = self.zipname_str();
        let file = match mode {
            "rb" | "r" => File::open(&path),
            "wb" | "w" => File::create(&path),
            "ab" | "a" => OpenOptions::new().create(true).append(true).open(&path),
            "r+b" | "rb+" | "r+" => OpenOptions::new().read(true).write(true).open(&path),
            "w+b" | "wb+" | "w+" => OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(&path),
            _ => File::open(&path),
        };
        match file {
            Ok(f) => {
                self.fd = Some(f);
                self.inner.zip_fd = Value::Int(1);
                1
            }
            Err(_) => self.error_log(
                PCLZIP_ERR_READ_OPEN_FAIL,
                &format!("Unable to open archive '{path}' in {mode} mode"),
            ),
        }
    }

    /// `PclZip::privCloseFd()`.
    pub fn priv_close_fd(&mut self) -> i64 {
        self.fd = None;
        self.inner.zip_fd = Value::Int(0);
        1
    }

    /// `PclZip::privDirCheck( $p_dir, $p_is_dir = false )`.
    pub fn priv_dir_check(&mut self, dir: &str, is_dir: bool) -> i64 {
        const MAX_DIR_DEPTH: usize = 64;
        let dir = if is_dir && dir.ends_with('/') {
            &dir[..dir.len() - 1]
        } else {
            dir
        };
        if dir.is_empty() || Path::new(dir).is_dir() {
            return 1;
        }
        // Iteratively collect missing ancestor directories to prevent stack overflow
        // on deeply nested archive paths.
        let mut to_create: Vec<std::path::PathBuf> = Vec::new();
        let mut cur = Path::new(dir);
        while !cur.as_os_str().is_empty() && !cur.is_dir() {
            if to_create.len() >= MAX_DIR_DEPTH {
                return self.error_log(
                    PCLZIP_ERR_DIR_CREATE_FAIL,
                    &format!("Directory path exceeds maximum nesting depth: '{dir}'"),
                );
            }
            to_create.push(cur.to_path_buf());
            let Some(parent) = cur.parent() else {
                break;
            };
            if parent == cur {
                break;
            }
            cur = parent;
        }
        for path in to_create.into_iter().rev() {
            if !path.is_dir() && fs::create_dir(&path).is_err() {
                return self.error_log(
                    PCLZIP_ERR_DIR_CREATE_FAIL,
                    &format!("Unable to create directory '{}'", path.display()),
                );
            }
        }
        1
    }

    /// `PclZip::privCheckFormat( $p_level = 0 )`.
    pub fn priv_check_format(&mut self, _level: i64) -> bool {
        self.error_reset();
        let name = self.zipname_str();
        let path = Path::new(&name);
        if !path.is_file() {
            self.error_log(
                PCLZIP_ERR_MISSING_FILE,
                &format!("Missing archive file '{name}'"),
            );
            return false;
        }
        if File::open(path).is_err() {
            self.error_log(
                PCLZIP_ERR_READ_OPEN_FAIL,
                &format!("Unable to read archive '{name}'"),
            );
            return false;
        }
        true
    }

    /// `PclZip::privCheckFileHeaders( &$p_local_header, &$p_central_header )`.
    pub fn priv_check_file_headers(local_header: &mut PhpArray, central_header: &PhpArray) -> i64 {
        let flag = local_header
            .get(&key("flag"))
            .map(Value::to_int)
            .unwrap_or(0);
        if (flag & 8) == 8 {
            for field in ["size", "compressed_size", "crc"] {
                if let Some(v) = central_header.get(&key(field)).cloned() {
                    local_header.insert(key(field), v);
                }
            }
        }
        1
    }

    /// `PclZip::privParseOptions( &$p_options_list, $p_size, &$v_result_list, $v_requested_options )`.
    pub fn priv_parse_options(
        &mut self,
        options_list: &[Value],
        result_list: &mut PhpArray,
        requested_options: Option<&PhpArray>,
        existing_functions: &[&str],
    ) -> i64 {
        let size = options_list.len();
        let mut i = 0usize;
        while i < size {
            let mut opt_id = options_list[i].to_int();
            let opt_str = str_of(&options_list[i]);
            let supported = requested_options.is_some_and(|req| {
                req.get(&Key::Int(opt_id)).is_some()
                    && !matches!(req.get(&Key::Int(opt_id)), Some(Value::Null))
            });
            if !supported {
                return self.error_log(
                    PCLZIP_ERR_INVALID_PARAMETER,
                    &format!("Invalid optional parameter '{opt_str}' for this method"),
                );
            }

            match opt_id {
                PCLZIP_OPT_PATH | PCLZIP_OPT_REMOVE_PATH | PCLZIP_OPT_ADD_PATH => {
                    if i + 1 >= size {
                        return self.error_log(
                            PCLZIP_ERR_MISSING_OPTION_VALUE,
                            &format!("Missing parameter value for option '{}'", opt_text(opt_id)),
                        );
                    }
                    result_list.insert(Key::Int(opt_id), translate_win_path(&options_list[i + 1]));
                    i += 1;
                }
                PCLZIP_OPT_TEMP_FILE_THRESHOLD => {
                    if i + 1 >= size {
                        return self.error_log(
                            PCLZIP_ERR_MISSING_OPTION_VALUE,
                            &format!("Missing parameter value for option '{}'", opt_text(opt_id)),
                        );
                    }
                    if result_list
                        .get(&Key::Int(PCLZIP_OPT_TEMP_FILE_OFF))
                        .is_some()
                    {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_PARAMETER,
                            &format!(
                                "Option '{}' can not be used with option 'PCLZIP_OPT_TEMP_FILE_OFF'",
                                opt_text(opt_id)
                            ),
                        );
                    }
                    match &options_list[i + 1] {
                        Value::Int(v) if *v >= 0 => {
                            result_list.insert(Key::Int(opt_id), Value::Int(*v * 1_048_576));
                        }
                        _ => {
                            return self.error_log(
                                PCLZIP_ERR_INVALID_OPTION_VALUE,
                                &format!("Integer expected for option '{}'", opt_text(opt_id)),
                            );
                        }
                    }
                    i += 1;
                }
                PCLZIP_OPT_TEMP_FILE_ON => {
                    if result_list
                        .get(&Key::Int(PCLZIP_OPT_TEMP_FILE_OFF))
                        .is_some()
                    {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_PARAMETER,
                            &format!(
                                "Option '{}' can not be used with option 'PCLZIP_OPT_TEMP_FILE_OFF'",
                                opt_text(opt_id)
                            ),
                        );
                    }
                    result_list.insert(Key::Int(opt_id), Value::Bool(true));
                }
                PCLZIP_OPT_TEMP_FILE_OFF => {
                    if result_list
                        .get(&Key::Int(PCLZIP_OPT_TEMP_FILE_ON))
                        .is_some()
                    {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_PARAMETER,
                            &format!(
                                "Option '{}' can not be used with option 'PCLZIP_OPT_TEMP_FILE_ON'",
                                opt_text(opt_id)
                            ),
                        );
                    }
                    if result_list
                        .get(&Key::Int(PCLZIP_OPT_TEMP_FILE_THRESHOLD))
                        .is_some()
                    {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_PARAMETER,
                            &format!(
                                "Option '{}' can not be used with option 'PCLZIP_OPT_TEMP_FILE_THRESHOLD'",
                                opt_text(opt_id)
                            ),
                        );
                    }
                    result_list.insert(Key::Int(opt_id), Value::Bool(true));
                }
                PCLZIP_OPT_EXTRACT_DIR_RESTRICTION => {
                    if i + 1 >= size {
                        return self.error_log(
                            PCLZIP_ERR_MISSING_OPTION_VALUE,
                            &format!("Missing parameter value for option '{}'", opt_text(opt_id)),
                        );
                    }
                    if let Value::String(b) = &options_list[i + 1]
                        && !b.is_empty()
                    {
                        result_list
                            .insert(Key::Int(opt_id), translate_win_path(&options_list[i + 1]));
                        i += 1;
                    }
                }
                PCLZIP_OPT_BY_NAME => {
                    if i + 1 >= size {
                        return self.error_log(
                            PCLZIP_ERR_MISSING_OPTION_VALUE,
                            &format!("Missing parameter value for option '{}'", opt_text(opt_id)),
                        );
                    }
                    match &options_list[i + 1] {
                        Value::String(_) => {
                            let mut arr = PhpArray::new();
                            arr.insert(Key::Int(0), options_list[i + 1].clone());
                            result_list.insert(Key::Int(opt_id), Value::Array(arr));
                        }
                        Value::Array(_) => {
                            result_list.insert(Key::Int(opt_id), options_list[i + 1].clone());
                        }
                        _ => {
                            return self.error_log(
                                PCLZIP_ERR_INVALID_OPTION_VALUE,
                                &format!("Wrong parameter value for option '{}'", opt_text(opt_id)),
                            );
                        }
                    }
                    i += 1;
                }
                PCLZIP_OPT_BY_EREG | PCLZIP_OPT_BY_PREG => {
                    if opt_id == PCLZIP_OPT_BY_EREG {
                        opt_id = PCLZIP_OPT_BY_PREG;
                    }
                    if i + 1 >= size {
                        return self.error_log(
                            PCLZIP_ERR_MISSING_OPTION_VALUE,
                            &format!("Missing parameter value for option '{}'", opt_text(opt_id)),
                        );
                    }
                    if matches!(options_list[i + 1], Value::String(_)) {
                        result_list.insert(Key::Int(opt_id), options_list[i + 1].clone());
                    } else {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_OPTION_VALUE,
                            &format!("Wrong parameter value for option '{}'", opt_text(opt_id)),
                        );
                    }
                    i += 1;
                }
                PCLZIP_OPT_COMMENT | PCLZIP_OPT_ADD_COMMENT | PCLZIP_OPT_PREPEND_COMMENT => {
                    if i + 1 >= size {
                        return self.error_log(
                            PCLZIP_ERR_MISSING_OPTION_VALUE,
                            &format!("Missing parameter value for option '{}'", opt_text(opt_id)),
                        );
                    }
                    if matches!(options_list[i + 1], Value::String(_)) {
                        result_list.insert(Key::Int(opt_id), options_list[i + 1].clone());
                    } else {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_OPTION_VALUE,
                            &format!("Wrong parameter value for option '{}'", opt_text(opt_id)),
                        );
                    }
                    i += 1;
                }
                PCLZIP_OPT_BY_INDEX => {
                    if i + 1 >= size {
                        return self.error_log(
                            PCLZIP_ERR_MISSING_OPTION_VALUE,
                            &format!("Missing parameter value for option '{}'", opt_text(opt_id)),
                        );
                    }
                    let work_list: Vec<String> = match &options_list[i + 1] {
                        Value::String(b) => String::from_utf8_lossy(b)
                            .split(',')
                            .map(str::to_owned)
                            .collect(),
                        Value::Int(n) => vec![format!("{n}-{n}")],
                        Value::Array(a) => a.iter().map(|(_, v)| str_of(v)).collect(),
                        _ => {
                            return self.error_log(
                                PCLZIP_ERR_INVALID_OPTION_VALUE,
                                &format!(
                                    "Value must be integer, string or array for option '{}'",
                                    opt_text(opt_id)
                                ),
                            );
                        }
                    };
                    let mut ranges = PhpArray::new();
                    let mut sort_value: i64 = 0;
                    for (j, item) in work_list.iter().enumerate() {
                        let parts: Vec<&str> = item.split('-').collect();
                        let (start_s, end_s) = match parts.len() {
                            1 => (parts[0], parts[0]),
                            2 => (parts[0], parts[1]),
                            _ => {
                                result_list.insert(Key::Int(opt_id), Value::Array(ranges));
                                return self.error_log(
                                    PCLZIP_ERR_INVALID_OPTION_VALUE,
                                    &format!(
                                        "Too many values in index range for option '{}'",
                                        opt_text(opt_id)
                                    ),
                                );
                            }
                        };
                        let mut entry = PhpArray::new();
                        entry.insert(key("start"), s(start_s.as_bytes()));
                        entry.insert(key("end"), s(end_s.as_bytes()));
                        ranges.insert(Key::Int(j as i64), Value::Array(entry));
                        let start_int = Value::String(start_s.as_bytes().to_vec()).to_int();
                        if start_int < sort_value {
                            result_list.insert(Key::Int(opt_id), Value::Array(ranges));
                            return self.error_log(
                                PCLZIP_ERR_INVALID_OPTION_VALUE,
                                &format!(
                                    "Invalid order of index range for option '{}'",
                                    opt_text(opt_id)
                                ),
                            );
                        }
                        sort_value = start_int;
                    }
                    result_list.insert(Key::Int(opt_id), Value::Array(ranges));
                    i += 1;
                }
                PCLZIP_OPT_REMOVE_ALL_PATH
                | PCLZIP_OPT_EXTRACT_AS_STRING
                | PCLZIP_OPT_NO_COMPRESSION
                | PCLZIP_OPT_EXTRACT_IN_OUTPUT
                | PCLZIP_OPT_REPLACE_NEWER
                | PCLZIP_OPT_STOP_ON_ERROR => {
                    result_list.insert(Key::Int(opt_id), Value::Bool(true));
                }
                PCLZIP_OPT_SET_CHMOD => {
                    if i + 1 >= size {
                        return self.error_log(
                            PCLZIP_ERR_MISSING_OPTION_VALUE,
                            &format!("Missing parameter value for option '{}'", opt_text(opt_id)),
                        );
                    }
                    result_list.insert(Key::Int(opt_id), options_list[i + 1].clone());
                    i += 1;
                }
                PCLZIP_CB_PRE_EXTRACT
                | PCLZIP_CB_POST_EXTRACT
                | PCLZIP_CB_PRE_ADD
                | PCLZIP_CB_POST_ADD => {
                    if i + 1 >= size {
                        return self.error_log(
                            PCLZIP_ERR_MISSING_OPTION_VALUE,
                            &format!("Missing parameter value for option '{}'", opt_text(opt_id)),
                        );
                    }
                    let fn_name = str_of(&options_list[i + 1]);
                    if !existing_functions.contains(&fn_name.as_str()) {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_OPTION_VALUE,
                            &format!(
                                "Function '{fn_name}()' is not an existing function for option '{}'",
                                opt_text(opt_id)
                            ),
                        );
                    }
                    result_list.insert(Key::Int(opt_id), options_list[i + 1].clone());
                    i += 1;
                }
                _ => {
                    return self.error_log(
                        PCLZIP_ERR_INVALID_PARAMETER,
                        &format!("Unknown parameter '{opt_str}'"),
                    );
                }
            }
            i += 1;
        }

        if let Some(req) = requested_options {
            for (k, v) in req.iter() {
                if str_of(v) == "mandatory" && result_list.get(k).is_none() {
                    let kid = match k {
                        Key::Int(n) => *n,
                        Key::String(b) => Value::String(b.clone()).to_int(),
                    };
                    return self.error_log(
                        PCLZIP_ERR_INVALID_PARAMETER,
                        &format!("Missing mandatory parameter {}({kid})", opt_text(kid)),
                    );
                }
            }
        }
        1
    }

    /// `PclZip::privFileDescrParseAtt( &$p_file_list, &$p_filedescr, $v_options, $v_requested_options )`.
    pub fn priv_file_descr_parse_att(
        &mut self,
        file_list: &PhpArray,
        filedescr: &mut PhpArray,
        requested_options: Option<&PhpArray>,
    ) -> i64 {
        for (k, v) in file_list.iter() {
            let kid = match k {
                Key::Int(n) => *n,
                Key::String(b) => Value::String(b.clone()).to_int(),
            };
            let kstr = match k {
                Key::Int(n) => n.to_string(),
                Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            };
            let supported = requested_options.is_some_and(|req| {
                req.get(k).is_some() && !matches!(req.get(k), Some(Value::Null))
            });
            if !supported {
                return self.error_log(
                    PCLZIP_ERR_INVALID_PARAMETER,
                    &format!("Invalid file attribute '{kstr}' for this file"),
                );
            }
            match kid {
                PCLZIP_ATT_FILE_NAME => {
                    if !matches!(v, Value::String(_)) {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_ATTRIBUTE_VALUE,
                            &format!(
                                "Invalid type {}. String expected for attribute '{}'",
                                php_gettype(v),
                                opt_text(kid)
                            ),
                        );
                    }
                    let reduced = path_reduction(v).unwrap_or_else(|_| s(b""));
                    let is_empty = str_of(&reduced).is_empty();
                    filedescr.insert(key("filename"), reduced);
                    if is_empty {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_ATTRIBUTE_VALUE,
                            &format!("Invalid empty filename for attribute '{}'", opt_text(kid)),
                        );
                    }
                }
                PCLZIP_ATT_FILE_NEW_SHORT_NAME => {
                    if !matches!(v, Value::String(_)) {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_ATTRIBUTE_VALUE,
                            &format!(
                                "Invalid type {}. String expected for attribute '{}'",
                                php_gettype(v),
                                opt_text(kid)
                            ),
                        );
                    }
                    let reduced = path_reduction(v).unwrap_or_else(|_| s(b""));
                    if str_of(&reduced).is_empty() {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_ATTRIBUTE_VALUE,
                            &format!(
                                "Invalid empty short filename for attribute '{}'",
                                opt_text(kid)
                            ),
                        );
                    }
                    filedescr.insert(key("new_short_name"), reduced);
                }
                PCLZIP_ATT_FILE_NEW_FULL_NAME => {
                    if !matches!(v, Value::String(_)) {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_ATTRIBUTE_VALUE,
                            &format!(
                                "Invalid type {}. String expected for attribute '{}'",
                                php_gettype(v),
                                opt_text(kid)
                            ),
                        );
                    }
                    let reduced = path_reduction(v).unwrap_or_else(|_| s(b""));
                    if str_of(&reduced).is_empty() {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_ATTRIBUTE_VALUE,
                            &format!(
                                "Invalid empty full filename for attribute '{}'",
                                opt_text(kid)
                            ),
                        );
                    }
                    filedescr.insert(key("new_full_name"), reduced);
                }
                PCLZIP_ATT_FILE_COMMENT => {
                    if !matches!(v, Value::String(_)) {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_ATTRIBUTE_VALUE,
                            &format!(
                                "Invalid type {}. String expected for attribute '{}'",
                                php_gettype(v),
                                opt_text(kid)
                            ),
                        );
                    }
                    filedescr.insert(key("comment"), v.clone());
                }
                PCLZIP_ATT_FILE_MTIME => {
                    if !matches!(v, Value::Int(_)) {
                        return self.error_log(
                            PCLZIP_ERR_INVALID_ATTRIBUTE_VALUE,
                            &format!(
                                "Invalid type {}. Integer expected for attribute '{}'",
                                php_gettype(v),
                                opt_text(kid)
                            ),
                        );
                    }
                    filedescr.insert(key("mtime"), v.clone());
                }
                PCLZIP_ATT_FILE_CONTENT => {
                    filedescr.insert(key("content"), v.clone());
                }
                _ => {
                    return self.error_log(
                        PCLZIP_ERR_INVALID_PARAMETER,
                        &format!("Unknown parameter '{kstr}'"),
                    );
                }
            }
            if let Some(req) = requested_options {
                for (rk, rv) in req.iter() {
                    if str_of(rv) == "mandatory" && file_list.get(rk).is_none() {
                        let rkid = match rk {
                            Key::Int(n) => *n,
                            Key::String(b) => Value::String(b.clone()).to_int(),
                        };
                        return self.error_log(
                            PCLZIP_ERR_INVALID_PARAMETER,
                            &format!("Missing mandatory parameter {}({rkid})", opt_text(rkid)),
                        );
                    }
                }
            }
        }
        1
    }

    /// `PclZip::privFileDescrExpand( &$p_filedescr_list, &$p_options )`.
    pub fn priv_file_descr_expand(
        &mut self,
        filedescr_list: &mut Vec<PhpArray>,
        options: &PhpArray,
    ) -> i64 {
        let mut result_list: Vec<PhpArray> = Vec::new();
        for orig in filedescr_list.iter() {
            let mut descr = orig.clone();
            let raw_name = descr
                .get(&key("filename"))
                .cloned()
                .unwrap_or_else(|| s(b""));
            let translated = translate_win_path(&raw_name);
            let reduced = path_reduction(&translated).unwrap_or_else(|_| s(b""));
            let filename_str = str_of(&reduced);
            descr.insert(key("filename"), reduced);

            let path = Path::new(&filename_str);
            if path.exists() {
                if path.is_file() {
                    descr.insert(key("type"), s(b"file"));
                } else if path.is_dir() {
                    descr.insert(key("type"), s(b"folder"));
                } else {
                    continue;
                }
            } else if descr.get(&key("content")).is_some()
                && !matches!(descr.get(&key("content")), Some(Value::Null))
            {
                descr.insert(key("type"), s(b"virtual_file"));
            } else {
                return self.error_log(
                    PCLZIP_ERR_MISSING_FILE,
                    &format!("File '{filename_str}' does not exist"),
                );
            }

            if let Ok(Value::Array(updated)) = self.inner.calculate_stored_filename(
                &Value::Array(descr.clone()),
                &Value::Array(options.clone()),
            ) {
                descr = updated;
            }
            let is_folder = descr
                .get(&key("type"))
                .is_some_and(|v| str_of(v) == "folder");
            let stored_str = descr
                .get(&key("stored_filename"))
                .map(str_of)
                .unwrap_or_default();
            result_list.push(descr);

            if is_folder {
                let mut children: Vec<PhpArray> = Vec::new();
                if let Ok(entries) = fs::read_dir(path) {
                    let mut names: Vec<String> = entries
                        .flatten()
                        .filter_map(|e| e.file_name().into_string().ok())
                        .collect();
                    names.sort();
                    let remove_all = options.get(&Key::Int(PCLZIP_OPT_REMOVE_ALL_PATH)).is_some();
                    for item in names {
                        let mut child = PhpArray::new();
                        let child_full = format!("{filename_str}/{item}");
                        child.insert(key("filename"), s(child_full.as_bytes()));
                        if stored_str != filename_str && !remove_all {
                            let new_full = if !stored_str.is_empty() {
                                format!("{stored_str}/{item}")
                            } else {
                                item
                            };
                            child.insert(key("new_full_name"), s(new_full.as_bytes()));
                        }
                        children.push(child);
                    }
                }
                if !children.is_empty() {
                    let res = self.priv_file_descr_expand(&mut children, options);
                    if res != 1 {
                        return res;
                    }
                    result_list.extend(children);
                }
            }
        }
        *filedescr_list = result_list;
        1
    }

    /// `PclZip::privWriteFileHeader( &$p_header )`.
    pub fn priv_write_file_header(&mut self, header: &mut PhpArray) -> i64 {
        let Some(fd) = self.fd.as_mut() else {
            return self.error_log(PCLZIP_ERR_WRITE_OPEN_FAIL, "Archive not open");
        };
        let offset = fd.stream_position().unwrap_or(0) as i64;
        header.insert(key("offset"), Value::Int(offset));

        let mtime = header.get(&key("mtime")).map(Value::to_int).unwrap_or(0);
        let (dos_time, dos_date) = unix_to_dos(mtime);

        let stored = header
            .get(&key("stored_filename"))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let extra = header
            .get(&key("extra"))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let extra_len = header
            .get(&key("extra_len"))
            .map(Value::to_int)
            .unwrap_or(extra.len() as i64) as u16;

        let mut buf = Vec::with_capacity(30 + stored.len() + extra_len as usize);
        buf.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        buf.extend_from_slice(
            &(header
                .get(&key("version_extracted"))
                .map(Value::to_int)
                .unwrap_or(10) as u16)
                .to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header.get(&key("flag")).map(Value::to_int).unwrap_or(0) as u16).to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header
                .get(&key("compression"))
                .map(Value::to_int)
                .unwrap_or(0) as u16)
                .to_le_bytes(),
        );
        buf.extend_from_slice(&dos_time.to_le_bytes());
        buf.extend_from_slice(&dos_date.to_le_bytes());
        buf.extend_from_slice(
            &(header.get(&key("crc")).map(Value::to_int).unwrap_or(0) as u32).to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header
                .get(&key("compressed_size"))
                .map(Value::to_int)
                .unwrap_or(0) as u32)
                .to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header.get(&key("size")).map(Value::to_int).unwrap_or(0) as u32).to_le_bytes(),
        );
        buf.extend_from_slice(&(stored.len() as u16).to_le_bytes());
        buf.extend_from_slice(&extra_len.to_le_bytes());
        buf.extend_from_slice(&stored);
        if extra_len > 0 {
            let take = (extra_len as usize).min(extra.len());
            buf.extend_from_slice(&extra[..take]);
        }
        let _ = fd.write_all(&buf);
        1
    }

    /// `PclZip::privWriteCentralFileHeader( &$p_header )`.
    pub fn priv_write_central_file_header(&mut self, header: &PhpArray) -> i64 {
        let Some(fd) = self.fd.as_mut() else {
            return self.error_log(PCLZIP_ERR_WRITE_OPEN_FAIL, "Archive not open");
        };
        let mtime = header.get(&key("mtime")).map(Value::to_int).unwrap_or(0);
        let (dos_time, dos_date) = unix_to_dos(mtime);

        let stored = header
            .get(&key("stored_filename"))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let extra = header
            .get(&key("extra"))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let extra_len = header
            .get(&key("extra_len"))
            .map(Value::to_int)
            .unwrap_or(extra.len() as i64) as u16;
        let comment = header
            .get(&key("comment"))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let comment_len = header
            .get(&key("comment_len"))
            .map(Value::to_int)
            .unwrap_or(comment.len() as i64) as u16;

        let mut buf =
            Vec::with_capacity(46 + stored.len() + extra_len as usize + comment_len as usize);
        buf.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        buf.extend_from_slice(
            &(header.get(&key("version")).map(Value::to_int).unwrap_or(20) as u16).to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header
                .get(&key("version_extracted"))
                .map(Value::to_int)
                .unwrap_or(10) as u16)
                .to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header.get(&key("flag")).map(Value::to_int).unwrap_or(0) as u16).to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header
                .get(&key("compression"))
                .map(Value::to_int)
                .unwrap_or(0) as u16)
                .to_le_bytes(),
        );
        buf.extend_from_slice(&dos_time.to_le_bytes());
        buf.extend_from_slice(&dos_date.to_le_bytes());
        buf.extend_from_slice(
            &(header.get(&key("crc")).map(Value::to_int).unwrap_or(0) as u32).to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header
                .get(&key("compressed_size"))
                .map(Value::to_int)
                .unwrap_or(0) as u32)
                .to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header.get(&key("size")).map(Value::to_int).unwrap_or(0) as u32).to_le_bytes(),
        );
        buf.extend_from_slice(&(stored.len() as u16).to_le_bytes());
        buf.extend_from_slice(&extra_len.to_le_bytes());
        buf.extend_from_slice(&comment_len.to_le_bytes());
        buf.extend_from_slice(
            &(header.get(&key("disk")).map(Value::to_int).unwrap_or(0) as u16).to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header.get(&key("internal")).map(Value::to_int).unwrap_or(0) as u16).to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header.get(&key("external")).map(Value::to_int).unwrap_or(0) as u32).to_le_bytes(),
        );
        buf.extend_from_slice(
            &(header.get(&key("offset")).map(Value::to_int).unwrap_or(0) as u32).to_le_bytes(),
        );
        buf.extend_from_slice(&stored);
        if extra_len > 0 {
            let take = (extra_len as usize).min(extra.len());
            buf.extend_from_slice(&extra[..take]);
        }
        if comment_len > 0 {
            let take = (comment_len as usize).min(comment.len());
            buf.extend_from_slice(&comment[..take]);
        }
        let _ = fd.write_all(&buf);
        1
    }

    /// `PclZip::privWriteCentralHeader( $p_nb_entries, $p_size, $p_offset, $p_comment )`.
    pub fn priv_write_central_header(
        &mut self,
        nb_entries: u16,
        size: u32,
        offset: u32,
        comment: &[u8],
    ) -> i64 {
        let Some(fd) = self.fd.as_mut() else {
            return self.error_log(PCLZIP_ERR_WRITE_OPEN_FAIL, "Archive not open");
        };
        let mut buf = Vec::with_capacity(22 + comment.len());
        buf.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&nb_entries.to_le_bytes());
        buf.extend_from_slice(&nb_entries.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        buf.extend_from_slice(&offset.to_le_bytes());
        buf.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        buf.extend_from_slice(comment);
        let _ = fd.write_all(&buf);
        1
    }

    /// `PclZip::privReadFileHeader( &$p_header )`.
    pub fn priv_read_file_header(&mut self, header: &mut PhpArray) -> i64 {
        let Some(fd) = self.fd.as_mut() else {
            return self.error_log(PCLZIP_ERR_BAD_FORMAT, "Invalid archive structure");
        };
        let mut sig = [0u8; 4];
        if fd.read_exact(&mut sig).is_err() || u32::from_le_bytes(sig) != 0x0403_4b50 {
            return self.error_log(PCLZIP_ERR_BAD_FORMAT, "Invalid archive structure");
        }
        let mut raw = [0u8; 26];
        let mut read_n = 0usize;
        while read_n < 26 {
            match fd.read(&mut raw[read_n..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => read_n += n,
            }
        }
        if read_n != 26 {
            header.insert(key("filename"), s(b""));
            header.insert(key("status"), s(b"invalid_header"));
            return self.error_log(
                PCLZIP_ERR_BAD_FORMAT,
                &format!("Invalid block size : {read_n}"),
            );
        }
        let version = u16::from_le_bytes([raw[0], raw[1]]);
        let flag = u16::from_le_bytes([raw[2], raw[3]]);
        let compression = u16::from_le_bytes([raw[4], raw[5]]);
        let dos_time = u16::from_le_bytes([raw[6], raw[7]]);
        let dos_date = u16::from_le_bytes([raw[8], raw[9]]);
        let crc = u32::from_le_bytes([raw[10], raw[11], raw[12], raw[13]]);
        let compressed_size = u32::from_le_bytes([raw[14], raw[15], raw[16], raw[17]]);
        let size = u32::from_le_bytes([raw[18], raw[19], raw[20], raw[21]]);
        let filename_len = u16::from_le_bytes([raw[22], raw[23]]);
        let extra_len = u16::from_le_bytes([raw[24], raw[25]]);

        let mut filename = vec![0u8; filename_len as usize];
        if filename_len > 0 {
            let _ = fd.read_exact(&mut filename);
        }
        let mut extra = vec![0u8; extra_len as usize];
        if extra_len > 0 {
            let _ = fd.read_exact(&mut extra);
        }

        header.insert(key("filename"), Value::String(filename.clone()));
        header.insert(key("extra"), Value::String(extra));
        header.insert(key("version_extracted"), Value::Int(i64::from(version)));
        header.insert(key("compression"), Value::Int(i64::from(compression)));
        header.insert(key("size"), Value::Int(i64::from(size)));
        header.insert(
            key("compressed_size"),
            Value::Int(i64::from(compressed_size)),
        );
        header.insert(key("crc"), Value::Int(i64::from(crc)));
        header.insert(key("flag"), Value::Int(i64::from(flag)));
        header.insert(key("filename_len"), Value::Int(i64::from(filename_len)));
        header.insert(key("mdate"), Value::Int(i64::from(dos_date)));
        let mtime = if dos_date != 0 && dos_time != 0 {
            dos_to_unix(dos_time, dos_date)
        } else {
            0
        };
        header.insert(key("mtime"), Value::Int(mtime));
        header.insert(key("stored_filename"), Value::String(filename));
        header.insert(key("status"), s(b"ok"));
        1
    }

    /// `PclZip::privReadCentralFileHeader( &$p_header )`.
    pub fn priv_read_central_file_header(&mut self, header: &mut PhpArray) -> i64 {
        let Some(fd) = self.fd.as_mut() else {
            return self.error_log(PCLZIP_ERR_BAD_FORMAT, "Invalid archive structure");
        };
        let mut sig = [0u8; 4];
        if fd.read_exact(&mut sig).is_err() || u32::from_le_bytes(sig) != 0x0201_4b50 {
            return self.error_log(PCLZIP_ERR_BAD_FORMAT, "Invalid archive structure");
        }
        let mut raw = [0u8; 42];
        let mut read_n = 0usize;
        while read_n < 42 {
            match fd.read(&mut raw[read_n..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => read_n += n,
            }
        }
        if read_n != 42 {
            header.insert(key("filename"), s(b""));
            header.insert(key("status"), s(b"invalid_header"));
            return self.error_log(
                PCLZIP_ERR_BAD_FORMAT,
                &format!("Invalid block size : {read_n}"),
            );
        }

        let version = u16::from_le_bytes([raw[0], raw[1]]);
        let version_extracted = u16::from_le_bytes([raw[2], raw[3]]);
        let flag = u16::from_le_bytes([raw[4], raw[5]]);
        let compression = u16::from_le_bytes([raw[6], raw[7]]);
        let dos_time = u16::from_le_bytes([raw[8], raw[9]]);
        let dos_date = u16::from_le_bytes([raw[10], raw[11]]);
        let crc = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
        let compressed_size = u32::from_le_bytes([raw[16], raw[17], raw[18], raw[19]]);
        let size = u32::from_le_bytes([raw[20], raw[21], raw[22], raw[23]]);
        let filename_len = u16::from_le_bytes([raw[24], raw[25]]);
        let extra_len = u16::from_le_bytes([raw[26], raw[27]]);
        let comment_len = u16::from_le_bytes([raw[28], raw[29]]);
        let disk = u16::from_le_bytes([raw[30], raw[31]]);
        let internal = u16::from_le_bytes([raw[32], raw[33]]);
        let mut external = u32::from_le_bytes([raw[34], raw[35], raw[36], raw[37]]);
        let offset = u32::from_le_bytes([raw[38], raw[39], raw[40], raw[41]]);

        let mut filename = vec![0u8; filename_len as usize];
        if filename_len > 0 {
            let _ = fd.read_exact(&mut filename);
        }
        let mut extra = vec![0u8; extra_len as usize];
        if extra_len > 0 {
            let _ = fd.read_exact(&mut extra);
        }
        let mut comment = vec![0u8; comment_len as usize];
        if comment_len > 0 {
            let _ = fd.read_exact(&mut comment);
        }
        if filename.last() == Some(&b'/') {
            external = 0x0000_0010;
        }

        *header = PhpArray::new();
        header.insert(key("version"), Value::Int(i64::from(version)));
        header.insert(
            key("version_extracted"),
            Value::Int(i64::from(version_extracted)),
        );
        header.insert(key("flag"), Value::Int(i64::from(flag)));
        header.insert(key("compression"), Value::Int(i64::from(compression)));
        header.insert(key("mtime"), Value::Int(dos_to_unix(dos_time, dos_date)));
        header.insert(key("mdate"), Value::Int(i64::from(dos_date)));
        header.insert(key("crc"), Value::Int(i64::from(crc)));
        header.insert(
            key("compressed_size"),
            Value::Int(i64::from(compressed_size)),
        );
        header.insert(key("size"), Value::Int(i64::from(size)));
        header.insert(key("filename_len"), Value::Int(i64::from(filename_len)));
        header.insert(key("extra_len"), Value::Int(i64::from(extra_len)));
        header.insert(key("comment_len"), Value::Int(i64::from(comment_len)));
        header.insert(key("disk"), Value::Int(i64::from(disk)));
        header.insert(key("internal"), Value::Int(i64::from(internal)));
        header.insert(key("external"), Value::Int(i64::from(external)));
        header.insert(key("offset"), Value::Int(i64::from(offset)));
        header.insert(key("filename"), Value::String(filename.clone()));
        header.insert(key("extra"), Value::String(extra));
        header.insert(key("comment"), Value::String(comment));
        header.insert(key("stored_filename"), Value::String(filename));
        header.insert(key("status"), s(b"ok"));
        1
    }

    /// `PclZip::privReadEndCentralDir( &$p_central_dir )`.
    pub fn priv_read_end_central_dir(&mut self, central_dir: &mut PhpArray) -> i64 {
        let name = self.zipname_str();
        let file_size = match fs::metadata(&name) {
            Ok(m) => m.len(),
            Err(_) => {
                return self.error_log(
                    PCLZIP_ERR_BAD_FORMAT,
                    &format!("Unable to go to the end of the archive '{name}'"),
                );
            }
        };
        let Some(fd) = self.fd.as_mut() else {
            return self.error_log(
                PCLZIP_ERR_BAD_FORMAT,
                &format!("Unable to go to the end of the archive '{name}'"),
            );
        };
        if fd.seek(SeekFrom::Start(file_size)).is_err() {
            return self.error_log(
                PCLZIP_ERR_BAD_FORMAT,
                &format!("Unable to go to the end of the archive '{name}'"),
            );
        }
        let mut found = false;
        if file_size > 26 && fd.seek(SeekFrom::Start(file_size - 22)).is_ok() {
            let mut sig = [0u8; 4];
            if fd.read_exact(&mut sig).is_ok() && u32::from_le_bytes(sig) == 0x0605_4b50 {
                found = true;
            }
        }
        if !found {
            let max_size = 65_557u64.min(file_size);
            if fd.seek(SeekFrom::Start(file_size - max_size)).is_err() {
                return self.error_log(
                    PCLZIP_ERR_BAD_FORMAT,
                    &format!("Unable to seek back to the middle of the archive '{name}'"),
                );
            }
            let mut pos = file_size - max_size;
            let mut bytes = 0u32;
            let mut b = [0u8; 1];
            while pos < file_size {
                if fd.read_exact(&mut b).is_err() {
                    break;
                }
                bytes = ((bytes & 0x00FF_FFFF) << 8) | u32::from(b[0]);
                pos += 1;
                if bytes == 0x504b_0506 {
                    found = true;
                    break;
                }
            }
            if !found {
                return self.error_log(
                    PCLZIP_ERR_BAD_FORMAT,
                    "Unable to find End of Central Dir Record signature",
                );
            }
        }
        let mut raw = [0u8; 18];
        let mut read_n = 0usize;
        while read_n < 18 {
            match fd.read(&mut raw[read_n..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => read_n += n,
            }
        }
        if read_n != 18 {
            return self.error_log(
                PCLZIP_ERR_BAD_FORMAT,
                &format!("Invalid End of Central Dir Record size : {read_n}"),
            );
        }
        let disk = u16::from_le_bytes([raw[0], raw[1]]);
        let disk_start = u16::from_le_bytes([raw[2], raw[3]]);
        let disk_entries = u16::from_le_bytes([raw[4], raw[5]]);
        let entries = u16::from_le_bytes([raw[6], raw[7]]);
        let size = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
        let offset = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
        let comment_size = u16::from_le_bytes([raw[16], raw[17]]);

        let mut comment = vec![0u8; comment_size as usize];
        if comment_size > 0 {
            let _ = fd.read_exact(&mut comment);
        }
        central_dir.insert(key("comment"), Value::String(comment));
        central_dir.insert(key("entries"), Value::Int(i64::from(entries)));
        central_dir.insert(key("disk_entries"), Value::Int(i64::from(disk_entries)));
        central_dir.insert(key("offset"), Value::Int(i64::from(offset)));
        central_dir.insert(key("size"), Value::Int(i64::from(size)));
        central_dir.insert(key("disk"), Value::Int(i64::from(disk)));
        central_dir.insert(key("disk_start"), Value::Int(i64::from(disk_start)));
        1
    }

    /// `PclZip::privList( &$p_list )`.
    pub fn priv_list(&mut self, list: &mut Vec<PhpArray>) -> i64 {
        self.priv_disable_magic_quotes();
        if self.priv_open_fd("rb") != 1 {
            let name = self.zipname_str();
            self.priv_swap_back_magic_quotes();
            return self.error_log(
                PCLZIP_ERR_READ_OPEN_FAIL,
                &format!("Unable to open archive '{name}' in binary read mode"),
            );
        }
        let mut central_dir = PhpArray::new();
        let res = self.priv_read_end_central_dir(&mut central_dir);
        if res != 1 {
            self.priv_close_fd();
            self.priv_swap_back_magic_quotes();
            return res;
        }
        let offset = central_dir
            .get(&key("offset"))
            .map(Value::to_int)
            .unwrap_or(0) as u64;
        let entries = central_dir
            .get(&key("entries"))
            .map(Value::to_int)
            .unwrap_or(0);
        if let Some(fd) = self.fd.as_mut()
            && fd.seek(SeekFrom::Start(offset)).is_err()
        {
            self.priv_close_fd();
            self.priv_swap_back_magic_quotes();
            return self.error_log(PCLZIP_ERR_INVALID_ARCHIVE_ZIP, "Invalid archive size");
        }
        for i in 0..entries {
            let mut hdr = PhpArray::new();
            let res = self.priv_read_central_file_header(&mut hdr);
            if res != 1 {
                self.priv_close_fd();
                self.priv_swap_back_magic_quotes();
                return res;
            }
            hdr.insert(key("index"), Value::Int(i));
            if let Ok(Value::Array(info)) = self
                .inner
                .convert_header2file_info(&Value::Array(hdr), &Value::Array(PhpArray::new()))
            {
                list.push(info);
            }
        }
        self.priv_close_fd();
        self.priv_swap_back_magic_quotes();
        1
    }

    /// `PclZip::listContent()`.
    pub fn list_content(&mut self) -> Value {
        self.error_reset();
        if !self.priv_check_format(0) {
            return Value::Int(0);
        }
        let mut list = Vec::new();
        if self.priv_list(&mut list) != 1 {
            return Value::Int(0);
        }
        let mut arr = PhpArray::new();
        for (i, item) in list.into_iter().enumerate() {
            arr.insert(Key::Int(i as i64), Value::Array(item));
        }
        Value::Array(arr)
    }

    /// `PclZip::properties()`.
    pub fn properties(&mut self) -> Value {
        self.error_reset();
        self.priv_disable_magic_quotes();
        if !self.priv_check_format(0) {
            self.priv_swap_back_magic_quotes();
            return Value::Int(0);
        }
        let mut prop = PhpArray::new();
        prop.insert(key("comment"), s(b""));
        prop.insert(key("nb"), Value::Int(0));
        prop.insert(key("status"), s(b"not_exist"));

        let name = self.zipname_str();
        if Path::new(&name).is_file() {
            if self.priv_open_fd("rb") != 1 {
                self.priv_swap_back_magic_quotes();
                self.error_log(
                    PCLZIP_ERR_READ_OPEN_FAIL,
                    &format!("Unable to open archive '{name}' in binary read mode"),
                );
                return Value::Int(0);
            }
            let mut central_dir = PhpArray::new();
            if self.priv_read_end_central_dir(&mut central_dir) != 1 {
                self.priv_close_fd();
                self.priv_swap_back_magic_quotes();
                return Value::Int(0);
            }
            self.priv_close_fd();
            prop.insert(
                key("comment"),
                central_dir
                    .get(&key("comment"))
                    .cloned()
                    .unwrap_or_else(|| s(b"")),
            );
            prop.insert(
                key("nb"),
                central_dir
                    .get(&key("entries"))
                    .cloned()
                    .unwrap_or(Value::Int(0)),
            );
            prop.insert(key("status"), s(b"ok"));
        }
        self.priv_swap_back_magic_quotes();
        Value::Array(prop)
    }

    /// Internal add-single-file helper used by `priv_create` (and Slice 3B's `priv_add_file`).
    pub(crate) fn add_single_entry(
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
        let stored_filename = filedescr
            .get(&key("stored_filename"))
            .map(str_of)
            .unwrap_or_default();
        let entry_type = filedescr
            .get(&key("type"))
            .map(str_of)
            .unwrap_or_else(|| "file".to_owned());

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
        header.insert(key("offset"), Value::Int(0));
        header.insert(key("filename"), s(filename.as_bytes()));
        header.insert(key("stored_filename"), s(stored_filename.as_bytes()));
        header.insert(key("extra"), s(b""));
        header.insert(key("status"), s(b"ok"));
        header.insert(key("index"), Value::Int(-1));

        let mut content_bytes: Vec<u8> = Vec::new();
        match entry_type.as_str() {
            "file" => {
                header.insert(key("external"), Value::Int(0));
                match fs::read(&filename) {
                    Ok(bytes) => {
                        header.insert(key("size"), Value::Int(bytes.len() as i64));
                        content_bytes = bytes;
                    }
                    Err(_) => {
                        return self.error_log(
                            PCLZIP_ERR_READ_OPEN_FAIL,
                            &format!("Unable to open file '{filename}' in binary read mode"),
                        );
                    }
                }
            }
            "folder" => {
                header.insert(key("external"), Value::Int(0x10));
                header.insert(key("size"), Value::Int(0));
            }
            "virtual_file" => {
                header.insert(key("external"), Value::Int(0));
                content_bytes = filedescr
                    .get(&key("content"))
                    .map(Value::to_string_bytes)
                    .unwrap_or_default();
                header.insert(key("size"), Value::Int(content_bytes.len() as i64));
            }
            _ => {}
        }

        let mtime = if let Some(m) = filedescr.get(&key("mtime")) {
            m.to_int()
        } else if entry_type == "virtual_file" {
            1_700_000_000
        } else {
            fs::metadata(&filename)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0)
        };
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
        } else if stored_filename.len() > 0xFF {
            header.insert(key("status"), s(b"filename_too_long"));
        }

        let status = header.get(&key("status")).map(str_of).unwrap_or_default();
        if status == "ok" {
            let no_comp = options
                .get(&Key::Int(PCLZIP_OPT_NO_COMPRESSION))
                .is_some_and(Value::to_bool);
            if entry_type == "file" || entry_type == "virtual_file" {
                let c = crc32(&content_bytes);
                header.insert(key("crc"), Value::Int(i64::from(c)));
                let payload = if no_comp {
                    header.insert(
                        key("compressed_size"),
                        Value::Int(content_bytes.len() as i64),
                    );
                    header.insert(key("compression"), Value::Int(0));
                    content_bytes
                } else {
                    let deflated = deflate_raw(&content_bytes);
                    header.insert(key("compressed_size"), Value::Int(deflated.len() as i64));
                    header.insert(key("compression"), Value::Int(8));
                    deflated
                };
                let res = self.priv_write_file_header(header);
                if res != 1 {
                    return res;
                }
                if let Some(fd) = self.fd.as_mut() {
                    let _ = fd.write_all(&payload);
                }
            } else if entry_type == "folder" {
                let mut folder_name = stored_filename;
                if !folder_name.ends_with('/') {
                    folder_name.push('/');
                }
                header.insert(key("stored_filename"), s(folder_name.as_bytes()));
                header.insert(key("size"), Value::Int(0));
                header.insert(key("external"), Value::Int(0x10));
                let res = self.priv_write_file_header(header);
                if res != 1 {
                    return res;
                }
            }
        }
        1
    }

    /// `PclZip::privCreate( $p_filedescr_list, &$p_result_list, &$p_options )`.
    pub fn priv_create(
        &mut self,
        filedescr_list: &[PhpArray],
        result_list: &mut Vec<PhpArray>,
        options: &PhpArray,
    ) -> i64 {
        self.priv_disable_magic_quotes();
        let res = self.priv_open_fd("wb");
        if res != 1 {
            return res;
        }
        let mut header_list: Vec<PhpArray> = Vec::new();
        for descr in filedescr_list {
            let mut hdr = PhpArray::new();
            let r = self.add_single_entry(descr, &mut hdr, options);
            if r != 1 {
                self.priv_close_fd();
                self.priv_swap_back_magic_quotes();
                return r;
            }
            header_list.push(hdr);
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
                    self.priv_close_fd();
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
        let end_pos = self
            .fd
            .as_mut()
            .and_then(|f| f.stream_position().ok())
            .unwrap_or(0) as u32;
        let size = end_pos.saturating_sub(offset);
        let comment = options
            .get(&Key::Int(PCLZIP_OPT_COMMENT))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let r = self.priv_write_central_header(count, size, offset, &comment);
        self.priv_close_fd();
        self.priv_swap_back_magic_quotes();
        r
    }

    /// `PclZip::create( $p_filelist, ...$args )`.
    pub fn create(&mut self, filelist: &Value, extra_args: &[Value]) -> Value {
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
                    for (_, item) in arr.iter() {
                        if let Value::Array(a) = item {
                            att_list.push(a.clone());
                        }
                    }
                } else {
                    for (_, item) in arr.iter() {
                        let st = str_of(item);
                        if !st.is_empty() {
                            let mut a = PhpArray::new();
                            a.insert(Key::Int(PCLZIP_ATT_FILE_NAME), item.clone());
                            att_list.push(a);
                        }
                    }
                }
            }
            Value::String(bytes) => {
                let text = String::from_utf8_lossy(bytes);
                for part in text.split(',') {
                    if !part.is_empty() {
                        let mut a = PhpArray::new();
                        a.insert(Key::Int(PCLZIP_ATT_FILE_NAME), s(part.as_bytes()));
                        att_list.push(a);
                    }
                }
            }
            _ => {
                self.error_log(
                    PCLZIP_ERR_INVALID_PARAMETER,
                    "Invalid variable type p_filelist",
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
        if self.priv_create(&filedescr_list, &mut result_list, &options) != 1 {
            return Value::Int(0);
        }

        let mut out = PhpArray::new();
        for (i, item) in result_list.into_iter().enumerate() {
            out.insert(Key::Int(i as i64), Value::Array(item));
        }
        Value::Array(out)
    }
}
