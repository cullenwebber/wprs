//! `getID3` core class (`wp-includes/ID3/getid3.php`) and tag parser modules:
//! - `getid3_apetag` (`wp-includes/ID3/module.tag.apetag.php`)
//! - `getid3_lyrics3` (`wp-includes/ID3/module.tag.lyrics3.php`)
//! - `getid3_id3v1` (`wp-includes/ID3/module.tag.id3v1.php`)
//! - `getid3_id3v2` (`wp-includes/ID3/module.tag.id3v2.php`)

use crate::getid3_extra::{self as gextra};
use crate::getid3_lib::{self as glib, Thrown};
use crate::getid3_modules as gmod;
use flate2::read::ZlibDecoder;
use md5::{Digest as Md5Digest, Md5};
use sha1::Sha1;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use wprs_php::{Key, PhpArray, Value};

pub type R<T> = Result<T, Thrown>;

fn k(s: &str) -> Key {
    Key::String(s.as_bytes().to_vec())
}

fn ks(b: &[u8]) -> Key {
    Key::String(b.to_vec())
}

fn vs(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn vb(b: &[u8]) -> Value {
    Value::String(b.to_vec())
}

fn arr_get<'a>(a: &'a PhpArray, name: &str) -> Option<&'a Value> {
    a.get(&k(name))
}

fn arr_get_mut<'a>(a: &'a mut PhpArray, name: &str) -> Option<&'a mut Value> {
    a.get_mut(&k(name))
}

fn arr_ensure_sub<'a>(a: &'a mut PhpArray, name: &str) -> &'a mut PhpArray {
    let key = k(name);
    let is_arr = matches!(a.get(&key), Some(Value::Array(_)));
    if !is_arr {
        a.insert(key.clone(), Value::Array(PhpArray::new()));
    }
    match a.get_mut(&key) {
        Some(Value::Array(sub)) => sub,
        _ => unreachable!(),
    }
}

fn arr_push(a: &mut PhpArray, v: Value) {
    let next = a
        .iter()
        .filter_map(|(k, _)| match k {
            Key::Int(i) => Some(*i),
            Key::String(_) => None,
        })
        .max()
        .map_or(0, |m| m + 1);
    a.insert(Key::Int(next), v);
}

fn push_msg(info: &mut PhpArray, field: &str, msg: &[u8]) {
    let list = arr_ensure_sub(info, field);
    arr_push(list, vb(msg));
}

fn is_php_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Int(i) => *i == 0,
        Value::Float(f) => *f == 0.0,
        Value::String(b) => b.is_empty() || b == b"0",
        Value::Array(a) => a.iter().next().is_none(),
        Value::Object { .. } => false,
    }
}

fn val_as_i64(v: &Value) -> i64 {
    match v {
        Value::Int(i) => *i,
        Value::Float(f) => *f as i64,
        Value::Bool(b) => i64::from(*b),
        Value::String(s) => std::str::from_utf8(s)
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok())
            .unwrap_or(0),
        _ => 0,
    }
}

fn val_as_f64(v: &Value) -> f64 {
    match v {
        Value::Int(i) => *i as f64,
        Value::Float(f) => *f,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::String(s) => php_floatval(s),
        _ => 0.0,
    }
}

fn php_floatval(bytes: &[u8]) -> f64 {
    let s = String::from_utf8_lossy(bytes);
    let trimmed = s.trim_start();
    let mut end = 0;
    let b = trimmed.as_bytes();
    if end < b.len() && matches!(b[end], b'+' | b'-') {
        end += 1;
    }
    let mut seen_dot = false;
    while end < b.len() {
        if b[end].is_ascii_digit() {
            end += 1;
        } else if b[end] == b'.' && !seen_dot {
            seen_dot = true;
            end += 1;
        } else {
            break;
        }
    }
    if end < b.len() && matches!(b[end], b'e' | b'E') {
        let save = end;
        end += 1;
        if end < b.len() && matches!(b[end], b'+' | b'-') {
            end += 1;
        }
        let digit_start = end;
        while end < b.len() && b[end].is_ascii_digit() {
            end += 1;
        }
        if end == digit_start {
            end = save;
        }
    }
    trimmed[..end].parse::<f64>().unwrap_or(0.0)
}

fn php_trim_default(b: &[u8]) -> Vec<u8> {
    let ws = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let a = b.iter().position(|c| !ws(c)).unwrap_or(b.len());
    let z = b.iter().rposition(|c| !ws(c)).map_or(a, |i| i + 1);
    b[a..z].to_vec()
}

fn php_trim_chars(b: &[u8], chars: &[u8]) -> Vec<u8> {
    let a = b.iter().position(|c| !chars.contains(c)).unwrap_or(b.len());
    let z = b
        .iter()
        .rposition(|c| !chars.contains(c))
        .map_or(a, |i| i + 1);
    b[a..z].to_vec()
}

fn php_int_or_float_div(num: f64, den: f64) -> Value {
    let q = num / den;
    if q.is_finite() && q.fract() == 0.0 && q >= i64::MIN as f64 && q <= i64::MAX as f64 {
        // In PHP, int/int produces int when exact, float otherwise.
        // Wait: if either operand was already float in PHP, result is float; handle specifically where needed.
        Value::Float(q)
    } else {
        Value::Float(q)
    }
}

fn php_div_values(a: &Value, b: &Value) -> Value {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) if *y != 0 && *x % *y == 0 => Value::Int(*x / *y),
        _ => Value::Float(val_as_f64(a) / val_as_f64(b)),
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    if needle.is_empty() || start > haystack.len() || needle.len() > haystack.len() - start {
        return None;
    }
    haystack[start..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| start + p)
}

fn slice_bytes(data: &[u8], start: usize, len: Option<usize>) -> Vec<u8> {
    if start >= data.len() {
        return Vec::new();
    }
    match len {
        Some(n) => data[start..(start.saturating_add(n)).min(data.len())].to_vec(),
        None => data[start..].to_vec(),
    }
}

fn split_bytes_limit<'a>(data: &'a [u8], sep: &[u8], limit: usize) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    let mut pos = 0;
    while out.len() + 1 < limit {
        if let Some(idx) = find_bytes(data, sep, pos) {
            out.push(&data[pos..idx]);
            pos = idx + sep.len();
        } else {
            break;
        }
    }
    out.push(&data[pos..]);
    out
}

fn split_bytes_all<'a>(data: &'a [u8], sep: &[u8]) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(idx) = find_bytes(data, sep, pos) {
        out.push(&data[pos..idx]);
        pos = idx + sep.len();
    }
    out.push(&data[pos..]);
    out
}

fn image_type_to_mime(t: i64) -> &'static str {
    match t {
        1 => "image/gif",
        2 => "image/jpeg",
        3 => "image/png",
        4 => "application/x-shockwave-flash",
        5 => "image/psd",
        6 => "image/bmp",
        7 | 8 => "image/tiff",
        18 => "image/webp",
        _ => "application/octet-stream",
    }
}

// ============================================================================
// `class getID3` (`wp-includes/ID3/getid3.php`)
// ============================================================================

/// Bundled WordPress `wp-includes/ID3/module.*.php` names.
const BUNDLED_MODULES: &[&str] = &[
    "audio-video.asf",
    "audio-video.flv",
    "audio-video.matroska",
    "audio-video.quicktime",
    "audio-video.riff",
    "audio.ac3",
    "audio.dts",
    "audio.flac",
    "audio.mp3",
    "audio.ogg",
    "tag.apetag",
    "tag.id3v1",
    "tag.id3v2",
    "tag.lyrics3",
];

/// Port of `class getID3` (`wp-includes/ID3/getid3.php`).
#[derive(Debug)]
pub struct GetId3 {
    pub encoding: Vec<u8>,
    pub encoding_id3v1: Vec<u8>,
    pub encoding_id3v1_autodetect: bool,

    pub option_tag_id3v1: bool,
    pub option_tag_id3v2: bool,
    pub option_tag_lyrics3: bool,
    pub option_tag_apetag: bool,
    pub option_tags_process: bool,
    pub option_tags_html: bool,
    pub option_extra_info: bool,
    pub option_save_attachments: Value,
    pub option_md5_data: bool,
    pub option_md5_data_source: bool,
    pub option_sha1_data: bool,
    pub option_max_2gb_check: bool,
    pub option_fread_buffer_size: i64,

    pub filename: Vec<u8>,
    pub fp: Option<File>,
    pub info: PhpArray,
    pub tempdir: Vec<u8>,
    pub memory_limit: i64,
    pub startup_error: Vec<u8>,
    pub startup_warning: Vec<u8>,
    pub include_path: Option<String>,
}

impl Default for GetId3 {
    fn default() -> Self {
        Self::new()
    }
}

impl GetId3 {
    pub const VERSION: &'static str = "1.9.25-202603080933";
    pub const FREAD_BUFFER_SIZE: i64 = 32768;

    /// `getID3::__construct()`
    pub fn new() -> Self {
        let tempdir = std::env::temp_dir()
            .canonicalize()
            .unwrap_or_else(|_| std::env::temp_dir())
            .to_string_lossy()
            .into_owned()
            .into_bytes();
        Self {
            encoding: b"UTF-8".to_vec(),
            encoding_id3v1: b"ISO-8859-1".to_vec(),
            encoding_id3v1_autodetect: false,
            option_tag_id3v1: true,
            option_tag_id3v2: true,
            option_tag_lyrics3: true,
            option_tag_apetag: true,
            option_tags_process: true,
            option_tags_html: true,
            option_extra_info: true,
            option_save_attachments: Value::Bool(true),
            option_md5_data: false,
            option_md5_data_source: false,
            option_sha1_data: false,
            option_max_2gb_check: false,
            option_fread_buffer_size: Self::FREAD_BUFFER_SIZE,
            filename: Vec::new(),
            fp: None,
            info: PhpArray::new(),
            tempdir,
            memory_limit: 128 * 1024 * 1024,
            startup_error: Vec::new(),
            startup_warning: Vec::new(),
            include_path: None,
        }
    }

    /// `getID3::version()`
    pub fn version(&self) -> &'static str {
        Self::VERSION
    }

    /// `getID3::fread_buffer_size()`
    pub fn fread_buffer_size(&self) -> i64 {
        self.option_fread_buffer_size
    }

    /// `getID3::setOption( $optArray )`
    pub fn set_option(&mut self, opt_array: &PhpArray) -> bool {
        if opt_array.iter().next().is_none() {
            return false;
        }
        for (key, val) in opt_array.iter() {
            let name = match key {
                Key::String(s) => s.as_slice(),
                Key::Int(_) => continue,
            };
            match name {
                b"encoding" => self.encoding = val.to_string_bytes(),
                b"encoding_id3v1" => self.encoding_id3v1 = val.to_string_bytes(),
                b"encoding_id3v1_autodetect" => self.encoding_id3v1_autodetect = val.to_bool(),
                b"option_tag_id3v1" => self.option_tag_id3v1 = val.to_bool(),
                b"option_tag_id3v2" => self.option_tag_id3v2 = val.to_bool(),
                b"option_tag_lyrics3" => self.option_tag_lyrics3 = val.to_bool(),
                b"option_tag_apetag" => self.option_tag_apetag = val.to_bool(),
                b"option_tags_process" => self.option_tags_process = val.to_bool(),
                b"option_tags_html" => self.option_tags_html = val.to_bool(),
                b"option_extra_info" => self.option_extra_info = val.to_bool(),
                b"option_save_attachments" => self.option_save_attachments = val.clone(),
                b"option_md5_data" => self.option_md5_data = val.to_bool(),
                b"option_md5_data_source" => self.option_md5_data_source = val.to_bool(),
                b"option_sha1_data" => self.option_sha1_data = val.to_bool(),
                b"option_max_2gb_check" => self.option_max_2gb_check = val.to_bool(),
                b"option_fread_buffer_size" => self.option_fread_buffer_size = val_as_i64(val),
                b"tempdir" => self.tempdir = val.to_string_bytes(),
                b"memory_limit" => self.memory_limit = val_as_i64(val),
                _ => {}
            }
        }
        true
    }

    /// `getID3::error( $message )`
    pub fn error(&mut self, message: &[u8]) -> PhpArray {
        self.clean_up();
        push_msg(&mut self.info, "error", message);
        self.info.clone()
    }

    /// `getid3_handler::error( $text )` (does NOT call `CleanUp()`)
    pub(crate) fn handler_error(&mut self, message: &[u8]) -> bool {
        push_msg(&mut self.info, "error", message);
        false
    }

    /// `getID3::warning( $message )`
    pub fn warning(&mut self, message: &[u8]) -> bool {
        push_msg(&mut self.info, "warning", message);
        true
    }

    /// `getID3::CleanUp()`
    pub fn clean_up(&mut self) -> bool {
        let av_possible_empty = [
            "dataformat",
            "bits_per_sample",
            "encoder_options",
            "streams",
            "bitrate",
        ];
        for section in ["audio", "video"] {
            if let Some(Value::Array(sub)) = arr_get_mut(&mut self.info, section) {
                for key_name in av_possible_empty {
                    let fk = k(key_name);
                    if let Some(v) = sub.get(&fk)
                        && is_php_empty(v)
                    {
                        sub.remove(&fk);
                    }
                }
            }
        }

        // remove empty root keys (except int 0 and string "0")
        let to_remove: Vec<Key> = self
            .info
            .iter()
            .filter_map(|(key, val)| {
                let is_zero = matches!(val, Value::Int(0))
                    || matches!(val, Value::String(b) if b.as_slice() == b"0");
                if is_php_empty(val) && !is_zero {
                    Some(key.clone())
                } else {
                    None
                }
            })
            .collect();
        for key in to_remove {
            self.info.remove(&key);
        }

        // remove meaningless entries from unknown-format files
        let ff_empty = arr_get(&self.info, "fileformat").is_none_or(is_php_empty);
        if ff_empty {
            self.info.remove(&k("avdataoffset"));
            self.info.remove(&k("avdataend"));
        }

        // deduplicate error and warning arrays
        for field in ["error", "warning"] {
            if let Some(Value::Array(list)) = arr_get(&self.info, field)
                && list.iter().next().is_some()
            {
                let mut seen: HashSet<Vec<u8>> = HashSet::new();
                let mut dedup = PhpArray::new();
                let mut idx = 0i64;
                for (_, val) in list.iter() {
                    let s = val.to_string_bytes();
                    if seen.insert(s) {
                        dedup.insert(Key::Int(idx), val.clone());
                        idx += 1;
                    }
                }
                self.info.insert(k(field), Value::Array(dedup));
            }
        }

        self.info.remove(&k("php_memory_limit"));
        true
    }

    /// `getID3::openfile( $filename, $filesize = null, $fp = null )`
    pub fn openfile(&mut self, filename: &str, filesize: Option<i64>) -> bool {
        if !self.startup_error.is_empty() {
            let err = self.startup_error.clone();
            self.error(&err);
            return false;
        }
        if !self.startup_warning.is_empty() {
            let warn = self.startup_warning.clone();
            for line in split_bytes_all(&warn, b"\n") {
                self.warning(line);
            }
        }

        self.filename = filename.as_bytes().to_vec();
        self.info = PhpArray::new();
        self.info.insert(k("GETID3_VERSION"), vs(self.version()));
        self.info.insert(
            k("php_memory_limit"),
            if self.memory_limit > 0 {
                Value::Int(self.memory_limit)
            } else {
                Value::Bool(false)
            },
        );

        let lower = filename.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("ftp://")
            || lower.starts_with("ftps://")
        {
            self.error(b"Remote files are not supported - please copy the file locally first");
            return false;
        }

        let path = Path::new(filename);
        let meta = fs::metadata(path);
        let file_exists = path.exists();
        let is_file = meta.as_ref().is_ok_and(|m| m.is_file());
        let opened = if is_file { File::open(path).ok() } else { None };
        let Some(fp) = opened else {
            let mut errs = Vec::new();
            if File::open(path).is_err() && !path.is_dir() {
                errs.push("!is_readable");
            }
            if !is_file {
                errs.push("!is_file");
            }
            if !file_exists {
                errs.push("!file_exists");
            }
            if errs.is_empty() {
                errs.push("fopen failed");
            }
            let msg = format!("Could not open \"{}\" ({})", filename, errs.join("; "));
            self.error(msg.as_bytes());
            return false;
        };

        let sz = filesize.unwrap_or_else(|| meta.map(|m| m.len() as i64).unwrap_or(0));
        self.fp = Some(fp);

        let norm = filename.replace('\\', "/");
        let dir = Path::new(&norm)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let filepath = fs::canonicalize(dir)
            .unwrap_or_else(|_| dir.to_path_buf())
            .to_string_lossy()
            .replace('\\', "/");
        let base = glib::mb_basename(&vs(&norm), &Value::Null)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let filenamepath = format!("{filepath}/{base}");

        self.info.insert(k("filesize"), Value::Int(sz));
        self.info.insert(k("filepath"), vs(&filepath));
        self.info.insert(k("filename"), vs(&base));
        self.info.insert(k("filenamepath"), vs(&filenamepath));
        self.info.insert(k("avdataoffset"), Value::Int(0));
        self.info.insert(k("avdataend"), Value::Int(sz));
        self.info.insert(k("fileformat"), vs(""));
        let mut audio = PhpArray::new();
        audio.insert(k("dataformat"), vs(""));
        self.info.insert(k("audio"), Value::Array(audio));
        let mut video = PhpArray::new();
        video.insert(k("dataformat"), vs(""));
        self.info.insert(k("video"), Value::Array(video));
        self.info.insert(k("tags"), Value::Array(PhpArray::new()));
        self.info.insert(k("error"), Value::Array(PhpArray::new()));
        self.info
            .insert(k("warning"), Value::Array(PhpArray::new()));
        self.info
            .insert(k("comments"), Value::Array(PhpArray::new()));
        self.info
            .insert(k("encoding"), Value::String(self.encoding.clone()));

        true
    }

    /// `getID3::analyze( $filename, $filesize = null, $original_filename = '', $fp = null )`
    pub fn analyze(
        &mut self,
        filename: &str,
        filesize: Option<i64>,
        original_filename: &str,
    ) -> PhpArray {
        if !self.openfile(filename, filesize) {
            return self.info.clone();
        }

        // Handle tags: id3v2, id3v1, apetag, lyrics3
        if self.option_tag_id3v2 {
            let mut id3v2 = GetId3Id3v2::new();
            let _ = id3v2.analyze(self);
        } else {
            self.warning(b"skipping check for id3v2 tags since option_tag_id3v2=FALSE");
        }
        if self.option_tag_id3v1 {
            let mut id3v1 = GetId3Id3v1::new();
            let _ = id3v1.analyze(self);
        } else {
            self.warning(b"skipping check for id3v1 tags since option_tag_id3v1=FALSE");
        }
        if self.option_tag_apetag {
            let mut ape = GetId3ApeTag::new();
            let _ = ape.analyze(self);
        } else {
            self.warning(b"skipping check for apetag tags since option_tag_apetag=FALSE");
        }
        if self.option_tag_lyrics3 {
            let mut l3 = GetId3Lyrics3::new();
            let _ = l3.analyze(self);
        } else {
            self.warning(b"skipping check for lyrics3 tags since option_tag_lyrics3=FALSE");
        }

        if let Some(Value::Array(v2)) = arr_get(&self.info, "id3v2")
            && v2.get(&k("tag_offset_start")).is_some()
            && let Some(end) = v2.get(&k("tag_offset_end"))
        {
            let cur = arr_get(&self.info, "avdataoffset").map_or(0, val_as_i64);
            self.info
                .insert(k("avdataoffset"), Value::Int(cur.max(val_as_i64(end))));
        }
        for tag_key in ["id3v1", "ape", "lyrics3"] {
            if let Some(Value::Array(t)) = arr_get(&self.info, tag_key)
                && let Some(start) = t.get(&k("tag_offset_start"))
            {
                let cur = arr_get(&self.info, "avdataend").map_or(0, val_as_i64);
                self.info
                    .insert(k("avdataend"), Value::Int(cur.min(val_as_i64(start))));
            }
        }

        if !self.option_tag_id3v2 {
            let mut hdr = vec![0u8; 10];
            if let Some(fp) = self.fp.as_mut()
                && fp.seek(SeekFrom::Start(0)).is_ok()
                && let Ok(n) = fp.read(&mut hdr)
                && n == 10
                && &hdr[..3] == b"ID3"
            {
                let sz =
                    glib::big_endian2int(&vb(&hdr[6..10]), &Value::Int(1), &Value::Bool(false))
                        .map(|v| val_as_i64(&v))
                        .unwrap_or(0);
                let v2 = arr_ensure_sub(&mut self.info, "id3v2");
                v2.insert(k("header"), Value::Bool(true));
                v2.insert(k("majorversion"), Value::Int(i64::from(hdr[3])));
                v2.insert(k("minorversion"), Value::Int(i64::from(hdr[4])));
                let cur = arr_get(&self.info, "avdataoffset").map_or(0, val_as_i64);
                self.info
                    .insert(k("avdataoffset"), Value::Int(cur + sz + 10));
            }
        }

        // read 32 kb file data at avdataoffset
        let avoff = arr_get(&self.info, "avdataoffset")
            .map_or(0, val_as_i64)
            .max(0) as u64;
        let mut formattest = vec![0u8; 32774];
        let nread = if let Some(fp) = self.fp.as_mut() {
            if fp.seek(SeekFrom::Start(avoff)).is_ok() {
                fp.read(&mut formattest).unwrap_or(0)
            } else {
                0
            }
        } else {
            0
        };
        formattest.truncate(nread);

        let name_for_fmt = if original_filename.is_empty() {
            filename
        } else {
            original_filename
        };
        let determined = gmod::getid3_get_file_format(&vb(&formattest), &vs(name_for_fmt))
            .unwrap_or(Value::Bool(false));
        let Value::Array(det) = determined else {
            self.fp = None;
            return self.error(b"unable to determine file format");
        };

        // Check mime_type and bundled module existence
        if let Some(mime) = det.get(&k("mime_type")) {
            self.info.insert(k("mime_type"), mime.clone());
        }
        let include_file = det
            .get(&k("include"))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        let mod_short = include_file
            .strip_prefix("module.")
            .and_then(|s| s.strip_suffix(".php"))
            .unwrap_or("");
        if !BUNDLED_MODULES.contains(&mod_short) {
            self.fp = None;
            let msg = format!("Format not supported, module \"{include_file}\" was removed.");
            return self.error(msg.as_bytes());
        }

        self.fp = None;

        if self.option_tags_process {
            self.handle_all_tags();
        }
        if self.option_extra_info {
            self.channels_bitrate_playtime_calculations();
            self.calculate_compression_ratio_video();
            self.calculate_compression_ratio_audio();
            self.calculate_replay_gain();
            self.process_audio_streams();
        }
        if self.option_md5_data {
            let has_src = arr_get(&self.info, "md5_data_source").is_some_and(|v| !is_php_empty(v));
            if !self.option_md5_data_source || !has_src {
                let _ = self.get_hashdata("md5");
            }
        }
        if self.option_sha1_data {
            let _ = self.get_hashdata("sha1");
        }

        self.clean_up();
        self.info.clone()
    }

    /// `getID3::CharConvert( &$array, $encoding )`
    pub fn char_convert(&self, array: &mut PhpArray, encoding: &[u8]) {
        if encoding == self.encoding.as_slice() {
            return;
        }
        let keys: Vec<Key> = array.iter().map(|(k, _)| k.clone()).collect();
        for key in keys {
            if let Some(val) = array.get_mut(&key) {
                match val {
                    Value::Array(sub) => self.char_convert(sub, encoding),
                    Value::String(bytes) => {
                        let converted = gextra::iconv_fallback(encoding, &self.encoding, bytes);
                        *bytes = php_trim_default(&converted);
                    }
                    _ => {}
                }
            }
        }
    }

    /// `getID3::HandleAllTags()`
    pub fn handle_all_tags(&mut self) -> bool {
        let id3v1_enc = self.encoding_id3v1.clone();
        let tags: [(&str, &str, &[u8]); 21] = [
            ("asf", "asf", b"UTF-16LE"),
            ("midi", "midi", b"ISO-8859-1"),
            ("nsv", "nsv", b"ISO-8859-1"),
            ("ogg", "vorbiscomment", b"UTF-8"),
            ("png", "png", b"UTF-8"),
            ("tiff", "tiff", b"ISO-8859-1"),
            ("quicktime", "quicktime", b"UTF-8"),
            ("real", "real", b"ISO-8859-1"),
            ("vqf", "vqf", b"ISO-8859-1"),
            ("zip", "zip", b"ISO-8859-1"),
            ("riff", "riff", b"ISO-8859-1"),
            ("lyrics3", "lyrics3", b"ISO-8859-1"),
            ("id3v1", "id3v1", &id3v1_enc),
            ("id3v2", "id3v2", b"UTF-8"),
            ("ape", "ape", b"UTF-8"),
            ("cue", "cue", b"ISO-8859-1"),
            ("matroska", "matroska", b"UTF-8"),
            ("flac", "vorbiscomment", b"UTF-8"),
            ("divxtag", "divx", b"ISO-8859-1"),
            ("iptc", "iptc", b"ISO-8859-1"),
            ("dsdiff", "dsdiff", b"ISO-8859-1"),
        ];

        for (comment_name, tag_name, default_encoding) in tags {
            if let Some(Value::Array(sub)) = arr_get_mut(&mut self.info, comment_name)
                && sub.get(&k("encoding")).is_none()
            {
                sub.insert(k("encoding"), vb(default_encoding));
            }

            let (comments_opt, encoding) = match arr_get(&self.info, comment_name) {
                Some(Value::Array(sub)) => {
                    let enc = sub
                        .get(&k("encoding"))
                        .map(Value::to_string_bytes)
                        .unwrap_or_else(|| default_encoding.to_vec());
                    let comm = match sub.get(&k("comments")) {
                        Some(Value::Array(c)) if c.iter().next().is_some() => Some(c.clone()),
                        _ => None,
                    };
                    (comm, enc)
                }
                _ => (None, default_encoding.to_vec()),
            };

            let Some(comments) = comments_opt else {
                continue;
            };

            let mut picture_removed = false;
            for (tag_key, valuearray) in comments.iter() {
                let Value::Array(va) = valuearray else {
                    continue;
                };
                let tag_key_bytes = match tag_key {
                    Key::String(b) => php_trim_default(b),
                    Key::Int(i) => i.to_string().into_bytes(),
                };
                for (entry_key, raw_val) in va.iter() {
                    let val = match raw_val {
                        Value::String(b) => Value::String(php_trim_chars(b, b" \r\n\t")),
                        other => other.clone(),
                    };
                    let keep = !matches!(val, Value::Null)
                        && !matches!(&val, Value::String(b) if b.is_empty());
                    if keep {
                        let tags_arr = arr_ensure_sub(&mut self.info, "tags");
                        let tag_sub = arr_ensure_sub(tags_arr, tag_name.trim());
                        let fk = ks(&tag_key_bytes);
                        if !matches!(tag_sub.get(&fk), Some(Value::Array(_))) {
                            tag_sub.insert(fk.clone(), Value::Array(PhpArray::new()));
                        }
                        if let Some(Value::Array(dest)) = tag_sub.get_mut(&fk) {
                            let is_num = match entry_key {
                                Key::Int(_) => true,
                                Key::String(s) => {
                                    Value::String(s.clone()).numeric_value().is_some()
                                }
                            };
                            if !is_num {
                                dest.insert(entry_key.clone(), val);
                            } else {
                                arr_push(dest, val);
                            }
                        }
                    }
                }
                if tag_key_bytes == b"picture" {
                    picture_removed = true;
                }
            }
            if picture_removed
                && let Some(Value::Array(sub)) = arr_get_mut(&mut self.info, comment_name)
                && let Some(Value::Array(c)) = sub.get_mut(&k("comments"))
            {
                c.remove(&k("picture"));
            }

            let has_tag = arr_get(&self.info, "tags")
                .and_then(|v| match v {
                    Value::Array(a) => a.get(&k(tag_name)),
                    _ => None,
                })
                .is_some();
            if !has_tag {
                continue;
            }

            // CharConvert on tags[$tag_name]
            let mut converted = match arr_get(&self.info, "tags") {
                Some(Value::Array(a)) => match a.get(&k(tag_name)) {
                    Some(Value::Array(t)) => t.clone(),
                    _ => PhpArray::new(),
                },
                _ => PhpArray::new(),
            };
            self.char_convert(&mut converted, &encoding);
            if let Some(Value::Array(tags_arr)) = arr_get_mut(&mut self.info, "tags") {
                tags_arr.insert(k(tag_name), Value::Array(converted.clone()));
            }

            if self.option_tags_html {
                let enc_val = vb(&encoding);
                for (tk, va) in converted.iter() {
                    if matches!(tk, Key::String(b) if b.as_slice() == b"picture") {
                        continue;
                    }
                    let html_val = glib::recursive_multi_byte_char_string2html(va, &enc_val)
                        .unwrap_or_else(|_| va.clone());
                    let tags_html = arr_ensure_sub(&mut self.info, "tags_html");
                    let sub = arr_ensure_sub(tags_html, tag_name);
                    sub.insert(tk.clone(), html_val);
                }
            }
        }

        // Move picture entries to comments.picture and clean empty picture containers
        if let Some(Value::Array(tags_snapshot)) = arr_get(&self.info, "tags").cloned()
            && tags_snapshot.iter().next().is_some()
        {
            for (tagtype_key, tagarray_val) in tags_snapshot.iter() {
                let Value::Array(tagarray) = tagarray_val else {
                    continue;
                };
                for (tagname_key, tagdata_val) in tagarray.iter() {
                    if matches!(tagname_key, Key::String(b) if b.as_slice() == b"picture")
                        && let Value::Array(tagdata) = tagdata_val
                    {
                        for (pic_k, pic_v) in tagdata.iter() {
                            let comments = arr_ensure_sub(&mut self.info, "comments");
                            let pics = arr_ensure_sub(comments, "picture");
                            arr_push(pics, pic_v.clone());
                            if let Value::Array(pa) = pic_v
                                && pa.get(&k("data")).is_some()
                                && pa.get(&k("image_mime")).is_some()
                            {
                                for root in ["tags", "tags_html"] {
                                    if let Some(Value::Array(r)) = arr_get_mut(&mut self.info, root)
                                        && let Some(Value::Array(tt)) = r.get_mut(tagtype_key)
                                        && let Some(Value::Array(tn)) = tt.get_mut(tagname_key)
                                    {
                                        tn.remove(pic_k);
                                    }
                                }
                            }
                        }
                    }
                }
                for root in ["tags", "tags_html"] {
                    let remove_root =
                        if let Some(Value::Array(r)) = arr_get_mut(&mut self.info, root) {
                            let remove_tt = if let Some(Value::Array(tt)) = r.get_mut(tagtype_key) {
                                if let Some(pv) = tt.get(&k("picture"))
                                    && is_php_empty(pv)
                                {
                                    tt.remove(&k("picture"));
                                }
                                tt.iter().next().is_none()
                            } else {
                                false
                            };
                            if remove_tt {
                                r.remove(tagtype_key);
                            }
                            r.iter().next().is_none()
                        } else {
                            false
                        };
                    if remove_root {
                        self.info.remove(&k(root));
                    }
                }
                // remove duplicate copy of picture data from [$tagtype][comments][picture]
                let remove_tt_root = if let Some(Value::Array(tt)) = self.info.get_mut(tagtype_key)
                {
                    if let Some(Value::Array(c)) = tt.get_mut(&k("comments")) {
                        c.remove(&k("picture"));
                        if c.iter().next().is_none() {
                            tt.remove(&k("comments"));
                        }
                    }
                    tt.iter().next().is_none()
                } else {
                    false
                };
                if remove_tt_root {
                    self.info.remove(tagtype_key);
                }
            }
        }

        true
    }

    /// `getID3::CopyTagsToComments( &$ThisFileInfo )`
    pub fn copy_tags_to_comments(&self, info: &mut PhpArray) -> R<bool> {
        gextra::copy_tags_to_comments(info, self.option_tags_html)
    }

    /// `getID3::getHashdata( $algorithm )`
    pub fn get_hashdata(&mut self, algorithm: &str) -> Value {
        if algorithm != "md5" && algorithm != "sha1" {
            let msg = format!("bad algorithm \"{algorithm}\" in getHashdata()");
            return Value::Array(self.error(msg.as_bytes()));
        }

        let filenamepath = arr_get(&self.info, "filenamepath")
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let avoff = arr_get(&self.info, "avdataoffset").map_or(0, val_as_i64);
        let avend_opt = arr_get(&self.info, "avdataend").map(val_as_i64);
        let filesize = arr_get(&self.info, "filesize").map_or(0, val_as_i64);

        let partial = avoff != 0 || avend_opt.is_some_and(|e| e < filesize);
        let hash_val = if partial {
            let end = avend_opt.unwrap_or(filesize);
            gextra::hash_data(&filenamepath, avoff, end, algorithm.as_bytes())
                .unwrap_or(Value::Bool(false))
        } else {
            let p = String::from_utf8_lossy(&filenamepath);
            match fs::read(p.as_ref()) {
                Ok(data) => match algorithm {
                    "md5" => {
                        let mut h = Md5::new();
                        h.update(&data);
                        vs(&format!("{:x}", h.finalize()))
                    }
                    "sha1" => {
                        let mut h = Sha1::new();
                        h.update(&data);
                        vs(&format!("{:x}", h.finalize()))
                    }
                    _ => Value::Bool(false),
                },
                Err(_) => Value::Bool(false),
            }
        };

        self.info.insert(k(&format!("{algorithm}_data")), hash_val);
        Value::Bool(true)
    }

    /// `getID3::ChannelsBitratePlaytimeCalculations()`
    pub fn channels_bitrate_playtime_calculations(&mut self) {
        // channelmode from channels
        let ch_mode_empty = arr_get(&self.info, "audio")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("channelmode")),
                _ => None,
            })
            .is_none_or(is_php_empty);
        let channels = arr_get(&self.info, "audio").and_then(|v| match v {
            Value::Array(a) => a.get(&k("channels")).map(val_as_i64),
            _ => None,
        });
        if ch_mode_empty && let Some(ch) = channels {
            if ch == 1 {
                arr_ensure_sub(&mut self.info, "audio").insert(k("channelmode"), vs("mono"));
            } else if ch == 2 {
                arr_ensure_sub(&mut self.info, "audio").insert(k("channelmode"), vs("stereo"));
            }
        }

        // Combined bitrate
        let audio_br = arr_get(&self.info, "audio").and_then(|v| match v {
            Value::Array(a) => a.get(&k("bitrate")).cloned(),
            _ => None,
        });
        let video_br = arr_get(&self.info, "video").and_then(|v| match v {
            Value::Array(a) => a.get(&k("bitrate")).cloned(),
            _ => None,
        });
        let audio_is_free = matches!(&audio_br, Some(Value::String(s)) if s == b"free");
        let audio_num = if audio_is_free {
            None
        } else {
            audio_br.as_ref()
        };
        let combined = match (audio_num, video_br.as_ref()) {
            (Some(Value::Int(a)), Some(Value::Int(b))) => Value::Int(a + b),
            (Some(Value::Int(a)), None) => Value::Int(*a),
            (None, Some(Value::Int(b))) => Value::Int(*b),
            (Some(a), Some(b)) => Value::Float(val_as_f64(a) + val_as_f64(b)),
            (Some(a), None) => Value::Float(val_as_f64(a)),
            (None, Some(b)) => Value::Float(val_as_f64(b)),
            (None, None) => Value::Int(0),
        };
        let overall_empty = arr_get(&self.info, "bitrate").is_none_or(is_php_empty);
        if val_as_f64(&combined) > 0.0 && overall_empty {
            self.info.insert(k("bitrate"), combined);
        }

        // video bitrate undetermined, but calculable
        let has_video_df = arr_get(&self.info, "video")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("dataformat")),
                _ => None,
            })
            .is_some_and(|v| !is_php_empty(v));
        let vbr_zero = video_br.as_ref().is_none_or(|v| val_as_f64(v) == 0.0);
        if has_video_df && vbr_zero {
            let abr_f = audio_num.map_or(0.0, val_as_f64);
            let overall_f = arr_get(&self.info, "bitrate").map_or(0.0, val_as_f64);
            let pt_f = arr_get(&self.info, "playtime_seconds").map_or(0.0, val_as_f64);
            if abr_f > 0.0
                && (abr_f - overall_f).abs() < f64::EPSILON
                && pt_f > 0.0
                && let (Some(avend), Some(avoff)) = (
                    arr_get(&self.info, "avdataend"),
                    arr_get(&self.info, "avdataoffset"),
                )
            {
                let total_br = (((val_as_f64(avend) - val_as_f64(avoff)) * 8.0) / pt_f).round();
                self.info.insert(k("bitrate"), Value::Float(total_br));
                arr_ensure_sub(&mut self.info, "video")
                    .insert(k("bitrate"), Value::Float(total_br - abr_f));
            }
        }

        // playtime_seconds from bitrate
        let pt_missing =
            arr_get(&self.info, "playtime_seconds").is_none_or(|v| val_as_f64(v) <= 0.0);
        if pt_missing
            && let Some(br) = arr_get(&self.info, "bitrate").cloned()
            && !is_php_empty(&br)
        {
            let avend = arr_get(&self.info, "avdataend").map_or(0, val_as_i64);
            let avoff = arr_get(&self.info, "avdataoffset").map_or(0, val_as_i64);
            let num = Value::Int((avend - avoff) * 8);
            self.info
                .insert(k("playtime_seconds"), php_div_values(&num, &br));
        }

        // bitrate from playtime_seconds
        if arr_get(&self.info, "bitrate").is_none()
            && let Some(pt) = arr_get(&self.info, "playtime_seconds").cloned()
            && !is_php_empty(&pt)
        {
            let avend = arr_get(&self.info, "avdataend").map_or(0, val_as_i64);
            let avoff = arr_get(&self.info, "avdataoffset").map_or(0, val_as_i64);
            let num = Value::Int((avend - avoff) * 8);
            self.info.insert(k("bitrate"), php_div_values(&num, &pt));
        }

        // propagate overall bitrate to audio or video if only one present
        if let Some(br) = arr_get(&self.info, "bitrate").cloned() {
            let abr_empty = arr_get(&self.info, "audio")
                .and_then(|v| match v {
                    Value::Array(a) => a.get(&k("bitrate")),
                    _ => None,
                })
                .is_none_or(is_php_empty);
            let vbr_empty = arr_get(&self.info, "video")
                .and_then(|v| match v {
                    Value::Array(a) => a.get(&k("bitrate")),
                    _ => None,
                })
                .is_none_or(is_php_empty);
            if abr_empty && vbr_empty {
                let has_adf = arr_get(&self.info, "audio")
                    .and_then(|v| match v {
                        Value::Array(a) => a.get(&k("dataformat")),
                        _ => None,
                    })
                    .is_some();
                let vres_empty = arr_get(&self.info, "video")
                    .and_then(|v| match v {
                        Value::Array(a) => a.get(&k("resolution_x")),
                        _ => None,
                    })
                    .is_none_or(is_php_empty);
                let has_vres = !vres_empty;
                let adf_empty = arr_get(&self.info, "audio")
                    .and_then(|v| match v {
                        Value::Array(a) => a.get(&k("dataformat")),
                        _ => None,
                    })
                    .is_none_or(is_php_empty);
                if has_adf && vres_empty {
                    arr_ensure_sub(&mut self.info, "audio").insert(k("bitrate"), br);
                } else if has_vres && adf_empty {
                    arr_ensure_sub(&mut self.info, "video").insert(k("bitrate"), br);
                }
            }
        }

        // playtime_string
        if let Some(pt) = arr_get(&self.info, "playtime_seconds").cloned()
            && !is_php_empty(&pt)
            && arr_get(&self.info, "playtime_string").is_none_or(is_php_empty)
            && let Ok(pts) = glib::playtime_string(&pt)
        {
            self.info.insert(k("playtime_string"), vb(&pts));
        }

        // video fourcc -> codec
        let fourcc_opt = arr_get(&self.info, "video").and_then(|v| match v {
            Value::Array(a) => {
                if a.get(&k("codec")).is_none()
                    && let Some(fc) = a.get(&k("fourcc"))
                    && !is_php_empty(fc)
                {
                    return Some(fc.clone());
                }
                None
            }
            _ => None,
        });
        if let Some(fc) = fourcc_opt
            && let Ok(codec) = gmod::riff_fourcc_lookup(&fc)
        {
            arr_ensure_sub(&mut self.info, "video").insert(k("codec"), codec);
        }
    }

    /// `getID3::CalculateCompressionRatioVideo()`
    pub fn calculate_compression_ratio_video(&mut self) -> bool {
        let Some(Value::Array(video)) = arr_get(&self.info, "video") else {
            return false;
        };
        if video.iter().next().is_none() {
            return false;
        }
        let Some(rx) = video.get(&k("resolution_x")) else {
            return false;
        };
        let Some(ry) = video.get(&k("resolution_y")) else {
            return false;
        };
        let Some(bps) = video.get(&k("bits_per_sample")) else {
            return false;
        };
        if is_php_empty(rx) || is_php_empty(ry) || is_php_empty(bps) {
            return false;
        }
        let df = video
            .get(&k("dataformat"))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default();
        let (frame_rate, bitrate_compressed) = match df.as_str() {
            "bmp" | "gif" | "jpeg" | "jpg" | "png" | "tiff" => {
                let fsz = arr_get(&self.info, "filesize").map_or(0.0, val_as_f64);
                (1.0, fsz * 8.0)
            }
            _ => {
                let Some(fr) = video.get(&k("frame_rate")) else {
                    return false;
                };
                if is_php_empty(fr) {
                    return false;
                }
                if arr_get(&self.info, "playtime_seconds").is_none_or(is_php_empty) {
                    return false;
                }
                let Some(vbr) = video.get(&k("bitrate")) else {
                    return false;
                };
                if is_php_empty(vbr) {
                    return false;
                }
                (val_as_f64(fr), val_as_f64(vbr))
            }
        };
        let uncompressed = val_as_f64(rx) * val_as_f64(ry) * val_as_f64(bps) * frame_rate;
        let ratio = glib::safe_div(
            &Value::Float(bitrate_compressed),
            &Value::Float(uncompressed),
            &Value::Int(1),
        )
        .unwrap_or(Value::Int(1));
        arr_ensure_sub(&mut self.info, "video").insert(k("compression_ratio"), ratio);
        true
    }

    /// `getID3::CalculateCompressionRatioAudio()`
    pub fn calculate_compression_ratio_audio(&mut self) -> bool {
        let Some(Value::Array(audio)) = arr_get(&self.info, "audio").cloned() else {
            return false;
        };
        let Some(br) = audio.get(&k("bitrate")) else {
            return false;
        };
        let Some(ch) = audio.get(&k("channels")) else {
            return false;
        };
        let Some(sr) = audio.get(&k("sample_rate")) else {
            return false;
        };
        let sr_is_num = match sr {
            Value::Int(_) | Value::Float(_) => true,
            Value::String(_) => sr.numeric_value().is_some(),
            _ => false,
        };
        if is_php_empty(br) || is_php_empty(ch) || is_php_empty(sr) || !sr_is_num {
            return false;
        }
        let is_free = matches!(br, Value::String(s) if s == b"free");
        if !is_free {
            let bps = audio
                .get(&k("bits_per_sample"))
                .filter(|v| !is_php_empty(v))
                .map_or(16.0, val_as_f64);
            let den = Value::Float(val_as_f64(ch) * val_as_f64(sr) * bps);
            let ratio = php_int_or_float_div(val_as_f64(br), val_as_f64(&den));
            arr_ensure_sub(&mut self.info, "audio").insert(k("compression_ratio"), ratio);
        }
        if let Some(Value::Array(streams)) = audio.get(&k("streams"))
            && streams.iter().next().is_some()
        {
            let mut updated = streams.clone();
            for (sn, sd) in streams.iter() {
                if let Value::Array(sarr) = sd
                    && let (Some(sbr), Some(sch), Some(ssr)) = (
                        sarr.get(&k("bitrate")),
                        sarr.get(&k("channels")),
                        sarr.get(&k("sample_rate")),
                    )
                    && !is_php_empty(sbr)
                    && !is_php_empty(sch)
                    && !is_php_empty(ssr)
                {
                    let sbps = sarr
                        .get(&k("bits_per_sample"))
                        .filter(|v| !is_php_empty(v))
                        .map_or(16.0, val_as_f64);
                    let ratio = val_as_f64(sbr) / (val_as_f64(sch) * val_as_f64(ssr) * sbps);
                    let mut sclone = sarr.clone();
                    sclone.insert(k("compression_ratio"), Value::Float(ratio));
                    updated.insert(sn.clone(), Value::Array(sclone));
                }
            }
            arr_ensure_sub(&mut self.info, "audio").insert(k("streams"), Value::Array(updated));
        }
        true
    }

    /// `getID3::CalculateReplayGain()`
    pub fn calculate_replay_gain(&mut self) -> bool {
        if let Some(Value::Array(rg)) = arr_get_mut(&mut self.info, "replay_gain") {
            let ref_vol = match rg.get(&k("reference_volume")) {
                Some(v) => val_as_f64(v),
                None => {
                    rg.insert(k("reference_volume"), Value::Float(89.0));
                    89.0
                }
            };
            for scope in ["track", "album"] {
                if let Some(Value::Array(sub)) = rg.get_mut(&k(scope)) {
                    if let Some(adj) = sub.get(&k("adjustment")) {
                        let vol = ref_vol - val_as_f64(adj);
                        sub.insert(k("volume"), Value::Float(vol));
                    }
                    if let Some(peak) = sub.get(&k("peak")).cloned()
                        && let Ok(db) = glib::rgad_amplitude2db(&peak)
                    {
                        let noclip = 0.0 - val_as_f64(&db);
                        sub.insert(k("max_noclip_gain"), Value::Float(noclip));
                    }
                }
            }
        }
        true
    }

    /// `getID3::ProcessAudioStreams()`
    pub fn process_audio_streams(&mut self) -> bool {
        let Some(Value::Array(audio)) = arr_get(&self.info, "audio").cloned() else {
            return true;
        };
        let has_any = audio.get(&k("bitrate")).is_some_and(|v| !is_php_empty(v))
            || audio.get(&k("channels")).is_some_and(|v| !is_php_empty(v))
            || audio
                .get(&k("sample_rate"))
                .is_some_and(|v| !is_php_empty(v));
        if has_any && audio.get(&k("streams")).is_none() {
            let mut stream0 = PhpArray::new();
            for (key, val) in audio.iter() {
                if !matches!(key, Key::String(b) if b.as_slice() == b"streams") {
                    stream0.insert(key.clone(), val.clone());
                }
            }
            let mut streams = PhpArray::new();
            streams.insert(Key::Int(0), Value::Array(stream0));
            arr_ensure_sub(&mut self.info, "audio").insert(k("streams"), Value::Array(streams));
        }
        true
    }

    /// `getID3::getid3_tempnam()`
    pub fn getid3_tempnam(&self) -> Option<String> {
        let dir = String::from_utf8_lossy(&self.tempdir);
        let dir_path = if dir.is_empty() || dir == "*" || !Path::new(dir.as_ref()).is_dir() {
            std::env::temp_dir()
        } else {
            Path::new(dir.as_ref()).to_path_buf()
        };
        let pid = std::process::id();
        for seq in 0u64..1000 {
            let candidate = dir_path.join(format!("gI3_{pid}_{seq:04}"));
            if fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
                .is_ok()
            {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
        None
    }

    /// `getID3::include_module( $name )`
    pub fn include_module(&self, name: &str) -> R<bool> {
        if let Some(base) = &self.include_path {
            let p = Path::new(base).join(format!("module.{name}.php"));
            if !p.exists() {
                return Err(Thrown::new(
                    "getid3_exception",
                    format!("Required module.{name}.php is missing."),
                ));
            }
            return Ok(true);
        }
        if BUNDLED_MODULES.contains(&name) {
            Ok(true)
        } else {
            Err(Thrown::new(
                "getid3_exception",
                format!("Required module.{name}.php is missing."),
            ))
        }
    }

    /// `getID3::is_writable( $filename )`
    pub fn is_writable(filename: &str) -> bool {
        let p = Path::new(filename);
        let Ok(meta) = fs::metadata(p) else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = meta.permissions().mode();
            (mode & 0x0080) != 0 || (mode & 0x0010) != 0 || (mode & 0x0002) != 0
        }
        #[cfg(not(unix))]
        {
            !meta.permissions().readonly()
        }
    }

    pub(crate) fn fseek(&mut self, offset: i64, whence: i32) -> bool {
        let Some(fp) = self.fp.as_mut() else {
            return false;
        };
        let pos = match whence {
            0 => SeekFrom::Start(offset.max(0) as u64),
            1 => SeekFrom::Current(offset),
            2 => SeekFrom::End(offset),
            _ => return false,
        };
        fp.seek(pos).is_ok()
    }

    pub(crate) fn ftell(&mut self) -> i64 {
        self.fp
            .as_mut()
            .and_then(|f| f.stream_position().ok())
            .unwrap_or(0) as i64
    }

    pub(crate) fn fread(&mut self, bytes: usize) -> Vec<u8> {
        if bytes == 0 {
            return Vec::new();
        }
        let Some(fp) = self.fp.as_mut() else {
            return Vec::new();
        };
        let mut buf = vec![0u8; bytes];
        let mut total = 0;
        while total < bytes {
            match fp.read(&mut buf[total..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => total += n,
            }
        }
        buf.truncate(total);
        buf
    }

    pub(crate) fn feof(&mut self) -> bool {
        let Some(fp) = self.fp.as_mut() else {
            return true;
        };
        let pos = fp.stream_position().unwrap_or(0);
        let len = fp.metadata().map(|m| m.len()).unwrap_or(0);
        pos >= len
    }
}

// ============================================================================
// `class getid3_apetag` (`wp-includes/ID3/module.tag.apetag.php`)
// ============================================================================

#[derive(Debug, Clone)]
pub struct GetId3ApeTag {
    pub inline_attachments: Value,
    pub overrideendoffset: i64,
}

impl Default for GetId3ApeTag {
    fn default() -> Self {
        Self::new()
    }
}

impl GetId3ApeTag {
    pub fn new() -> Self {
        Self {
            inline_attachments: Value::Bool(true),
            overrideendoffset: 0,
        }
    }

    /// `getid3_apetag::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        let filesize = arr_get(&g.info, "filesize").map_or(0, val_as_i64);
        if !glib::int_value_supported(&Value::Int(filesize)) {
            g.warning(b"Unable to check for APEtags because file is larger than 8589934592GB");
            return false;
        }

        const ID3V1_SIZE: i64 = 128;
        const APE_HEADER_SIZE: i64 = 32;
        const LYRICS3_SIZE: i64 = 10;

        let tag_offset_end: Option<i64> = if self.overrideendoffset == 0 {
            let seek_off = -(ID3V1_SIZE + APE_HEADER_SIZE + LYRICS3_SIZE);
            let want = (ID3V1_SIZE + APE_HEADER_SIZE + LYRICS3_SIZE) as usize;
            if filesize < want as i64 {
                g.fseek(0, 0);
            } else {
                g.fseek(seek_off, 2);
            }
            let buf = g.fread(want);
            let len = buf.len();
            if len >= (ID3V1_SIZE + APE_HEADER_SIZE) as usize
                && &buf[len - (ID3V1_SIZE + APE_HEADER_SIZE) as usize
                    ..len - (ID3V1_SIZE + APE_HEADER_SIZE) as usize + 8]
                    == b"APETAGEX"
            {
                Some(filesize - ID3V1_SIZE)
            } else if len >= APE_HEADER_SIZE as usize
                && &buf[len - APE_HEADER_SIZE as usize..len - APE_HEADER_SIZE as usize + 8]
                    == b"APETAGEX"
            {
                Some(filesize)
            } else {
                None
            }
        } else {
            g.fseek(self.overrideendoffset - APE_HEADER_SIZE, 0);
            if g.fread(8) == b"APETAGEX" {
                Some(self.overrideendoffset)
            } else {
                None
            }
        };

        let Some(tag_offset_end) = tag_offset_end else {
            g.info.remove(&k("ape"));
            return false;
        };

        g.fseek(tag_offset_end - APE_HEADER_SIZE, 0);
        let footer_bytes = g.fread(32);
        let Some(footer) = self.parse_ape_header_footer(&footer_bytes) else {
            let msg = format!("Error parsing APE footer at offset {tag_offset_end}");
            g.error(msg.as_bytes());
            return false;
        };

        let has_header = footer
            .get(&k("flags"))
            .and_then(|v| match v {
                Value::Array(f) => f.get(&k("header")).map(Value::to_bool),
                _ => None,
            })
            .unwrap_or(false);
        let tagsize = footer
            .get(&k("raw"))
            .and_then(|v| match v {
                Value::Array(r) => r.get(&k("tagsize")).map(val_as_i64),
                _ => None,
            })
            .unwrap_or(0);
        let tag_items = footer
            .get(&k("raw"))
            .and_then(|v| match v {
                Value::Array(r) => r.get(&k("tag_items")).map(val_as_i64),
                _ => None,
            })
            .unwrap_or(0);

        let (tag_offset_start, ape_data) = if has_header {
            g.fseek(tag_offset_end - tagsize - APE_HEADER_SIZE, 0);
            let start = g.ftell();
            let data = g.fread((tagsize + APE_HEADER_SIZE).max(0) as usize);
            (start, data)
        } else {
            let start = tag_offset_end - tagsize;
            g.fseek(start, 0);
            let data = g.fread(tagsize.max(0) as usize);
            (start, data)
        };

        let mut ape = PhpArray::new();
        ape.insert(k("tag_offset_end"), Value::Int(tag_offset_end));
        ape.insert(k("footer"), Value::Array(footer));
        ape.insert(k("tag_offset_start"), Value::Int(tag_offset_start));
        g.info.insert(k("avdataend"), Value::Int(tag_offset_start));

        // Check false ID3v1 synch inside APE
        let false_id3v1 = arr_get(&g.info, "id3v1")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("tag_offset_start")).map(val_as_i64),
                _ => None,
            })
            .is_some_and(|s| s < tag_offset_end);
        if false_id3v1 {
            g.warning(b"ID3v1 tag information ignored since it appears to be a false synch in APEtag data");
            g.info.remove(&k("id3v1"));
            remove_id3v1_padding_warning(&mut g.info);
        }

        let mut offset: usize = 0;
        if has_header {
            if let Some(header) = self.parse_ape_header_footer(&slice_bytes(&ape_data, 0, Some(32)))
            {
                ape.insert(k("header"), Value::Array(header));
                offset += 32;
            } else {
                let msg = format!("Error parsing APE header at offset {tag_offset_start}");
                g.info.insert(k("ape"), Value::Array(ape));
                g.error(msg.as_bytes());
                return false;
            }
        }

        let mut replay_gain = PhpArray::new();
        let mut items = PhpArray::new();
        let mut comments = PhpArray::new();

        for i in 0..tag_items {
            let value_size = glib::little_endian2int(
                &vb(&slice_bytes(&ape_data, offset, Some(4))),
                &Value::Bool(false),
            )
            .map(|v| val_as_i64(&v))
            .unwrap_or(0) as usize;
            offset += 4;
            let item_flags = glib::little_endian2int(
                &vb(&slice_bytes(&ape_data, offset, Some(4))),
                &Value::Bool(false),
            )
            .map(|v| val_as_i64(&v))
            .unwrap_or(0);
            offset += 4;

            let Some(nul_pos) = find_bytes(&ape_data, b"\x00", offset) else {
                let msg = format!(
                    "Cannot find null-byte (0x00) separator between ItemKey #{i} and value. ItemKey starts {offset} bytes into the APE tag, at file offset {}",
                    tag_offset_start + offset as i64
                );
                if items.iter().next().is_some() {
                    ape.insert(k("items"), Value::Array(items));
                }
                if comments.iter().next().is_some() {
                    ape.insert(k("comments"), Value::Array(comments));
                }
                g.info.insert(k("ape"), Value::Array(ape));
                g.error(msg.as_bytes());
                return false;
            };
            let item_key_len = nul_pos - offset;
            let item_key = String::from_utf8_lossy(&ape_data[offset..nul_pos]).to_ascii_lowercase();
            let item_offset = tag_offset_start + offset as i64;
            offset += item_key_len + 1;
            let raw_val = slice_bytes(&ape_data, offset, Some(value_size));
            offset += value_size;

            let parsed_flags = self.parse_ape_tag_flags(item_flags);
            let contents_raw = parsed_flags
                .get(&k("item_contents_raw"))
                .map_or(0, val_as_i64);

            let mut item = PhpArray::new();
            item.insert(k("offset"), Value::Int(item_offset));
            let data_val = match contents_raw {
                0 | 2 => {
                    let mut parts = PhpArray::new();
                    for (idx, part) in split_bytes_all(&raw_val, b"\x00").into_iter().enumerate() {
                        parts.insert(Key::Int(idx as i64), vb(part));
                    }
                    Value::Array(parts)
                }
                _ => vb(&raw_val),
            };
            item.insert(k("data"), data_val.clone());
            item.insert(k("flags"), Value::Array(parsed_flags));

            let first_str = || -> String {
                match &data_val {
                    Value::Array(a) => a
                        .get(&Key::Int(0))
                        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                        .unwrap_or_default(),
                    Value::String(b) => String::from_utf8_lossy(b).into_owned(),
                    _ => String::new(),
                }
            };

            match item_key.as_str() {
                "replaygain_track_gain" => {
                    let s = first_str();
                    if let Some(val) = parse_ape_rg_gain(&s) {
                        let sub = arr_ensure_sub(&mut replay_gain, "track");
                        sub.insert(k("adjustment"), Value::Float(val));
                        sub.insert(k("originator"), vs("unspecified"));
                    } else {
                        g.warning(
                            format!("MP3gainTrackGain value in APEtag appears invalid: \"{s}\"")
                                .as_bytes(),
                        );
                    }
                }
                "replaygain_track_peak" => {
                    let s = first_str();
                    if let Some(val) = parse_ape_rg_peak(&s) {
                        let sub = arr_ensure_sub(&mut replay_gain, "track");
                        sub.insert(k("peak"), Value::Float(val));
                        sub.insert(k("originator"), vs("unspecified"));
                        if val <= 0.0 {
                            g.warning(format!("ReplayGain Track peak from APEtag appears invalid: {val} (original value = \"{s}\")").as_bytes());
                        }
                    } else {
                        g.warning(
                            format!("MP3gainTrackPeak value in APEtag appears invalid: \"{s}\"")
                                .as_bytes(),
                        );
                    }
                }
                "replaygain_album_gain" => {
                    let s = first_str();
                    if let Some(val) = parse_ape_rg_gain(&s) {
                        let sub = arr_ensure_sub(&mut replay_gain, "album");
                        sub.insert(k("adjustment"), Value::Float(val));
                        sub.insert(k("originator"), vs("unspecified"));
                    } else {
                        g.warning(
                            format!("MP3gainAlbumGain value in APEtag appears invalid: \"{s}\"")
                                .as_bytes(),
                        );
                    }
                }
                "replaygain_album_peak" => {
                    let s = first_str();
                    if let Some(val) = parse_ape_rg_peak(&s) {
                        let sub = arr_ensure_sub(&mut replay_gain, "album");
                        sub.insert(k("peak"), Value::Float(val));
                        sub.insert(k("originator"), vs("unspecified"));
                        if val <= 0.0 {
                            g.warning(format!("ReplayGain Album peak from APEtag appears invalid: {val} (original value = \"{s}\")").as_bytes());
                        }
                    } else {
                        g.warning(
                            format!("MP3gainAlbumPeak value in APEtag appears invalid: \"{s}\"")
                                .as_bytes(),
                        );
                    }
                }
                "mp3gain_undo" => {
                    let s = first_str();
                    if let Some((l, r, w)) = parse_mp3gain_undo(&s) {
                        let sub = arr_ensure_sub(&mut replay_gain, "mp3gain");
                        sub.insert(k("undo_left"), Value::Int(l));
                        sub.insert(k("undo_right"), Value::Int(r));
                        sub.insert(k("undo_wrap"), Value::Bool(w));
                    } else {
                        g.warning(
                            format!("MP3gainUndo value in APEtag appears invalid: \"{s}\"")
                                .as_bytes(),
                        );
                    }
                }
                "mp3gain_minmax" => {
                    let s = first_str();
                    if let Some((mn, mx)) = parse_mp3gain_minmax(&s) {
                        let sub = arr_ensure_sub(&mut replay_gain, "mp3gain");
                        sub.insert(k("globalgain_track_min"), Value::Int(mn));
                        sub.insert(k("globalgain_track_max"), Value::Int(mx));
                    } else {
                        g.warning(
                            format!("MP3gainMinMax value in APEtag appears invalid: \"{s}\"")
                                .as_bytes(),
                        );
                    }
                }
                "mp3gain_album_minmax" => {
                    let s = first_str();
                    if let Some((mn, mx)) = parse_mp3gain_minmax(&s) {
                        let sub = arr_ensure_sub(&mut replay_gain, "mp3gain");
                        sub.insert(k("globalgain_album_min"), Value::Int(mn));
                        sub.insert(k("globalgain_album_max"), Value::Int(mx));
                    } else {
                        g.warning(
                            format!("MP3gainAlbumMinMax value in APEtag appears invalid: \"{s}\"")
                                .as_bytes(),
                        );
                    }
                }
                "tracknumber" => {
                    if let Value::Array(parts) = &data_val {
                        let dest = arr_ensure_sub(&mut comments, "track_number");
                        for (_, c) in parts.iter() {
                            arr_push(dest, c.clone());
                        }
                    }
                }
                kname if is_ape_cover_art_key(kname) => {
                    let bin = match &data_val {
                        Value::Array(parts) => {
                            g.warning(format!("APEtag \"{item_key}\" should be flagged as Binary data, but was incorrectly flagged as UTF-8").as_bytes());
                            let joined: Vec<Vec<u8>> =
                                parts.iter().map(|(_, v)| v.to_string_bytes()).collect();
                            joined.join(&0u8)
                        }
                        Value::String(b) => b.clone(),
                        _ => Vec::new(),
                    };
                    let split = split_bytes_limit(&bin, b"\x00", 2);
                    let fname = split[0].to_vec();
                    let img = split.get(1).copied().unwrap_or(&[]).to_vec();
                    let data_off = item_offset + fname.len() as i64 + 1;
                    let data_len = img.len() as i64;
                    item.insert(k("filename"), vb(&fname));
                    item.insert(k("data"), vb(&img));
                    item.insert(k("data_offset"), Value::Int(data_off));
                    item.insert(k("data_length"), Value::Int(data_len));
                    item.insert(k("image_mime"), vs(""));
                    let img_check = gextra::get_data_image_size(&img);
                    if let Value::Array(ic) = img_check
                        && let Some(t) = ic.get(&Key::Int(2))
                    {
                        let mime = image_type_to_mime(val_as_i64(t));
                        item.insert(k("image_mime"), vs(mime));
                        if matches!(self.inline_attachments, Value::Bool(false)) {
                            item.remove(&k("data"));
                        } else if matches!(self.inline_attachments, Value::Bool(true)) {
                            let pic_list = arr_ensure_sub(&mut comments, "picture");
                            let mut pic = PhpArray::new();
                            for pk in [
                                "data",
                                "image_mime",
                                "image_width",
                                "image_height",
                                "imagetype",
                                "picturetype",
                                "description",
                                "datalength",
                            ] {
                                if let Some(v) = item.get(&k(pk)) {
                                    pic.insert(k(pk), v.clone());
                                }
                            }
                            arr_push(pic_list, Value::Array(pic));
                        }
                    } else {
                        g.warning(
                            format!("APEtag \"{item_key}\" contains invalid image data").as_bytes(),
                        );
                    }
                }
                _ => {
                    if let Value::Array(parts) = &data_val {
                        let dest = arr_ensure_sub(&mut comments, &item_key);
                        for (_, c) in parts.iter() {
                            arr_push(dest, c.clone());
                        }
                    }
                }
            }

            items.insert(k(&item_key), Value::Array(item));
        }

        if items.iter().next().is_some() {
            ape.insert(k("items"), Value::Array(items));
        }
        if comments.iter().next().is_some() {
            ape.insert(k("comments"), Value::Array(comments));
        }
        g.info.insert(k("ape"), Value::Array(ape));
        if replay_gain.iter().next().is_some() {
            g.info.insert(k("replay_gain"), Value::Array(replay_gain));
        } else {
            g.info.remove(&k("replay_gain"));
        }
        true
    }

    /// `getid3_apetag::parseAPEheaderFooter( $APEheaderFooterData )`
    pub fn parse_ape_header_footer(&self, data: &[u8]) -> Option<PhpArray> {
        let footer_tag = slice_bytes(data, 0, Some(8));
        if footer_tag != b"APETAGEX" {
            return None;
        }
        let version =
            glib::little_endian2int(&vb(&slice_bytes(data, 8, Some(4))), &Value::Bool(false))
                .map(|v| val_as_i64(&v))
                .unwrap_or(0);
        let tagsize =
            glib::little_endian2int(&vb(&slice_bytes(data, 12, Some(4))), &Value::Bool(false))
                .map(|v| val_as_i64(&v))
                .unwrap_or(0);
        let tag_items =
            glib::little_endian2int(&vb(&slice_bytes(data, 16, Some(4))), &Value::Bool(false))
                .map(|v| val_as_i64(&v))
                .unwrap_or(0);
        let global_flags =
            glib::little_endian2int(&vb(&slice_bytes(data, 20, Some(4))), &Value::Bool(false))
                .map(|v| val_as_i64(&v))
                .unwrap_or(0);
        let reserved = slice_bytes(data, 24, Some(8));

        let mut raw = PhpArray::new();
        raw.insert(k("footer_tag"), vb(&footer_tag));
        raw.insert(k("version"), Value::Int(version));
        raw.insert(k("tagsize"), Value::Int(tagsize));
        raw.insert(k("tag_items"), Value::Int(tag_items));
        raw.insert(k("global_flags"), Value::Int(global_flags));
        raw.insert(k("reserved"), vb(&reserved));

        let mut out = PhpArray::new();
        out.insert(k("raw"), Value::Array(raw));
        let tag_version = if version % 1000 == 0 {
            Value::Int(version / 1000)
        } else {
            Value::Float(version as f64 / 1000.0)
        };
        let ge2 = val_as_f64(&tag_version) >= 2.0;
        out.insert(k("tag_version"), tag_version);
        if ge2 {
            out.insert(
                k("flags"),
                Value::Array(self.parse_ape_tag_flags(global_flags)),
            );
        }
        Some(out)
    }

    /// `getid3_apetag::parseAPEtagFlags( $rawflagint )`
    pub fn parse_ape_tag_flags(&self, rawflagint: i64) -> PhpArray {
        let mut flags = PhpArray::new();
        let u = rawflagint as u64;
        flags.insert(k("header"), Value::Bool((u & 0x8000_0000) != 0));
        flags.insert(k("footer"), Value::Bool((u & 0x4000_0000) != 0));
        flags.insert(k("this_is_header"), Value::Bool((u & 0x2000_0000) != 0));
        let contents_raw = ((u & 0x0000_0006) >> 1) as i64;
        flags.insert(k("item_contents_raw"), Value::Int(contents_raw));
        flags.insert(k("read_only"), Value::Bool((u & 0x0000_0001) != 0));
        flags.insert(
            k("item_contents"),
            vs(self.ape_content_type_flag_lookup(contents_raw)),
        );
        flags
    }

    /// `getid3_apetag::APEcontentTypeFlagLookup( $contenttypeid )`
    pub fn ape_content_type_flag_lookup(&self, contenttypeid: i64) -> &'static str {
        match contenttypeid {
            0 => "utf-8",
            1 => "binary",
            2 => "external",
            3 => "reserved",
            _ => "invalid",
        }
    }

    /// `getid3_apetag::APEtagItemIsUTF8Lookup( $itemkey )`
    pub fn ape_tag_item_is_utf8_lookup(&self, itemkey: &str) -> bool {
        matches!(
            itemkey.to_ascii_lowercase().as_str(),
            "title"
                | "subtitle"
                | "artist"
                | "album"
                | "debut album"
                | "publisher"
                | "conductor"
                | "track"
                | "composer"
                | "comment"
                | "copyright"
                | "publicationright"
                | "file"
                | "year"
                | "record date"
                | "record location"
                | "genre"
                | "media"
                | "related"
                | "isrc"
                | "abstract"
                | "language"
                | "bibliography"
        )
    }
}

fn is_ape_cover_art_key(kname: &str) -> bool {
    matches!(
        kname,
        "cover art (artist)"
            | "cover art (back)"
            | "cover art (band logo)"
            | "cover art (band)"
            | "cover art (colored fish)"
            | "cover art (composer)"
            | "cover art (conductor)"
            | "cover art (front)"
            | "cover art (icon)"
            | "cover art (illustration)"
            | "cover art (lead)"
            | "cover art (leaflet)"
            | "cover art (lyricist)"
            | "cover art (media)"
            | "cover art (movie scene)"
            | "cover art (other icon)"
            | "cover art (other)"
            | "cover art (performance)"
            | "cover art (publisher logo)"
            | "cover art (recording)"
            | "cover art (studio)"
    )
}

fn parse_ape_rg_gain(s: &str) -> Option<f64> {
    let body = s.strip_suffix(" dB").unwrap_or(s);
    let b = body.as_bytes();
    if b.len() != 9 || !matches!(b[0], b'+' | b'-') {
        return None;
    }
    if !b[1..]
        .iter()
        .all(|c| c.is_ascii_digit() || matches!(c, b'.' | b','))
    {
        return None;
    }
    Some(php_floatval(body.replace(',', ".").as_bytes()))
}

fn parse_ape_rg_peak(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    if b.len() != 8
        || !b
            .iter()
            .all(|c| c.is_ascii_digit() || matches!(c, b'.' | b','))
    {
        return None;
    }
    Some(php_floatval(s.replace(',', ".").as_bytes()))
}

fn parse_mp3gain_undo(s: &str) -> Option<(i64, i64, bool)> {
    let b = s.as_bytes();
    if b.len() != 11
        || !matches!(b[0], b'+' | b'-')
        || !b[1..4].iter().all(u8::is_ascii_digit)
        || b[4] != b','
        || !matches!(b[5], b'+' | b'-')
        || !b[6..9].iter().all(u8::is_ascii_digit)
        || b[9] != b','
        || !matches!(b[10], b'N' | b'W')
    {
        return None;
    }
    let l = s[0..4].parse::<i64>().ok()?;
    let r = s[5..9].parse::<i64>().ok()?;
    // Note pinned PHP: (($mp3gain_undo_wrap == 'Y') ? true : false) -> always false for [NW]
    Some((l, r, b[10] == b'Y'))
}

fn parse_mp3gain_minmax(s: &str) -> Option<(i64, i64)> {
    let b = s.as_bytes();
    if b.len() != 7
        || !b[0..3].iter().all(u8::is_ascii_digit)
        || b[3] != b','
        || !b[4..7].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    Some((s[0..3].parse().ok()?, s[4..7].parse().ok()?))
}

fn remove_id3v1_padding_warning(info: &mut PhpArray) {
    if let Some(Value::Array(warns)) = arr_get_mut(info, "warning") {
        let mut kept: Vec<Value> = Vec::new();
        let mut removed = false;
        for (_, v) in warns.iter() {
            if !removed
                && v.to_string_bytes()
                    == b"Some ID3v1 fields do not use NULL characters for padding"
            {
                removed = true;
                continue;
            }
            kept.push(v.clone());
        }
        if removed {
            kept.sort_by_key(Value::to_string_bytes);
            let mut new_w = PhpArray::new();
            for (i, v) in kept.into_iter().enumerate() {
                new_w.insert(Key::Int(i as i64), v);
            }
            *warns = new_w;
        }
    }
}

// ============================================================================
// `class getid3_lyrics3` (`wp-includes/ID3/module.tag.lyrics3.php`)
// ============================================================================

#[derive(Debug, Default)]
pub struct GetId3Lyrics3;

impl GetId3Lyrics3 {
    pub fn new() -> Self {
        Self
    }

    /// `getid3_lyrics3::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        let filesize = arr_get(&g.info, "filesize").map_or(0, val_as_i64);
        if !glib::int_value_supported(&Value::Int(filesize)) {
            g.warning(b"Unable to check for Lyrics3 because file is larger than 8589934592GB");
            return false;
        }

        let want: i64 = 128 + 9 + 6;
        if filesize < want {
            g.fseek(0, 0);
        } else {
            g.fseek(-want, 2);
        }
        let tail = g.fread(want as usize);
        let lsz_str = slice_bytes(&tail, 0, Some(6));
        let lsz = std::str::from_utf8(&lsz_str)
            .ok()
            .and_then(|s| s.trim_start().parse::<i64>().ok())
            .unwrap_or(0);
        let l3_end = slice_bytes(&tail, 6, Some(9));

        let rev: Vec<u8> = tail.iter().copied().rev().collect();
        let mut lyrics3offset: Option<i64> = None;
        let mut lyrics3version: Option<i64> = None;
        let mut lyrics3size: Option<i64> = None;

        if l3_end == b"LYRICSEND" {
            lyrics3size = Some(5100);
            lyrics3offset = Some(filesize - 128 - 5100);
            lyrics3version = Some(1);
        } else if l3_end == b"LYRICS200" {
            let sz = lsz + 6 + 9;
            lyrics3size = Some(sz);
            lyrics3offset = Some(filesize - 128 - sz);
            lyrics3version = Some(2);
        } else if rev.len() >= 9 && &rev[..9] == b"DNESCORYL"
            || (rev.len() >= 9 && &rev[..9] == b"DNESCIRYL")
        {
            lyrics3size = Some(5100);
            lyrics3offset = Some(filesize - 5100);
            lyrics3version = Some(1);
        } else if rev.len() >= 9 && &rev[..9] == b"002SCIRYL" {
            let sz_rev: Vec<u8> = slice_bytes(&rev, 9, Some(6)).into_iter().rev().collect();
            let sz_num = std::str::from_utf8(&sz_rev)
                .ok()
                .and_then(|s| s.trim_start().parse::<i64>().ok())
                .unwrap_or(0);
            let sz = sz_num + 6 + 9;
            lyrics3size = Some(sz);
            lyrics3offset = Some(filesize - sz);
            lyrics3version = Some(2);
        } else if let Some(ape_start) = arr_get(&g.info, "ape")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("tag_offset_start")).map(val_as_i64),
                _ => None,
            })
            .filter(|&s| s > 15)
        {
            g.fseek(ape_start - 15, 0);
            let lsz_b = g.fread(6);
            let end_b = g.fread(9);
            if end_b == b"LYRICSEND" {
                lyrics3size = Some(5100);
                let off = ape_start - 5100;
                lyrics3offset = Some(off);
                g.info.insert(k("avdataend"), Value::Int(off));
                lyrics3version = Some(1);
                g.warning(
                    b"APE tag located after Lyrics3, will probably break Lyrics3 compatability",
                );
            } else if end_b == b"LYRICS200" {
                let sz_num = std::str::from_utf8(&lsz_b)
                    .ok()
                    .and_then(|s| s.trim_start().parse::<i64>().ok())
                    .unwrap_or(0);
                let sz = sz_num + 6 + 9;
                lyrics3size = Some(sz);
                lyrics3offset = Some(ape_start - sz);
                lyrics3version = Some(2);
                g.warning(
                    b"APE tag located after Lyrics3, will probably break Lyrics3 compatability",
                );
            }
        }

        if let (Some(off), Some(ver), Some(sz)) = (lyrics3offset, lyrics3version, lyrics3size) {
            g.info.insert(k("avdataend"), Value::Int(off));
            self.get_lyrics3_data(g, off, ver, sz);

            if arr_get(&g.info, "ape").is_none() {
                if let Some(l3_start) = arr_get(&g.info, "lyrics3").and_then(|v| match v {
                    Value::Array(a) => a.get(&k("tag_offset_start")).map(val_as_i64),
                    _ => None,
                }) {
                    if g.option_tag_apetag {
                        let fname = String::from_utf8_lossy(&g.filename).into_owned();
                        let mut g_temp = GetId3::new();
                        if g_temp.openfile(&fname, Some(filesize)) {
                            let mut ape = GetId3ApeTag::new();
                            ape.overrideendoffset = l3_start;
                            ape.analyze(&mut g_temp);
                            if let Some(v) = arr_get(&g_temp.info, "ape")
                                && !is_php_empty(v)
                            {
                                g.info.insert(k("ape"), v.clone());
                            }
                            if let Some(v) = arr_get(&g_temp.info, "replay_gain")
                                && !is_php_empty(v)
                            {
                                g.info.insert(k("replay_gain"), v.clone());
                            }
                        }
                    } else {
                        g.warning(b"Unable to check for Lyrics3 and APE tags interaction since option_tag_apetag=FALSE");
                    }
                } else {
                    g.warning(b"Lyrics3 and APE tags appear to have become entangled (most likely due to updating the APE tags with a non-Lyrics3-aware tagger)");
                }
            }
        }

        true
    }

    /// `getid3_lyrics3::getLyrics3Data( $endoffset, $version, $length )`
    pub fn get_lyrics3_data(
        &mut self,
        g: &mut GetId3,
        endoffset: i64,
        version: i64,
        mut length: i64,
    ) -> bool {
        if !glib::int_value_supported(&Value::Int(endoffset)) {
            g.warning(b"Unable to check for Lyrics3 because file is larger than 8589934592GB");
            return false;
        }
        g.fseek(endoffset, 0);
        if length <= 0 {
            return false;
        }
        let mut rawdata = g.fread(length as usize);

        let mut parsed = PhpArray::new();
        let mut raw = PhpArray::new();
        raw.insert(k("lyrics3version"), Value::Int(version));
        raw.insert(k("lyrics3tagsize"), Value::Int(length));
        parsed.insert(k("raw"), Value::Array(raw));
        parsed.insert(k("tag_offset_start"), Value::Int(endoffset));
        parsed.insert(k("tag_offset_end"), Value::Int(endoffset + length - 1));

        if slice_bytes(&rawdata, 0, Some(11)) != b"LYRICSBEGIN" {
            if let Some(pos) = find_bytes(&rawdata, b"LYRICSBEGIN", 0) {
                let actual = endoffset + pos as i64;
                g.warning(
                    format!("\"LYRICSBEGIN\" expected at {endoffset} but actually found at {actual} - this is invalid for Lyrics3 v{version}").as_bytes(),
                );
                g.info.insert(k("avdataend"), Value::Int(actual));
                rawdata = rawdata[pos..].to_vec();
                length = rawdata.len() as i64;
                parsed.insert(k("tag_offset_start"), Value::Int(actual));
                arr_ensure_sub(&mut parsed, "raw").insert(k("lyrics3tagsize"), Value::Int(length));
            } else {
                let found_bytes = slice_bytes(&rawdata, 0, Some(11));
                let found = String::from_utf8_lossy(&found_bytes);
                g.error(
                    format!(
                        "\"LYRICSBEGIN\" expected at {endoffset} but found \"{found}\" instead"
                    )
                    .as_bytes(),
                );
                return false;
            }
        }

        match version {
            1 => {
                if rawdata.len() >= 9 && &rawdata[rawdata.len() - 9..] == b"LYRICSEND" {
                    let lyr = php_trim_default(&rawdata[11..rawdata.len() - 9]);
                    arr_ensure_sub(&mut parsed, "raw").insert(k("LYR"), vb(&lyr));
                    self.lyrics3_lyrics_timestamp_parse(&mut parsed);
                } else {
                    let ft = g.ftell();
                    let tail = if rawdata.len() >= 9 {
                        String::from_utf8_lossy(&rawdata[rawdata.len() - 9..]).into_owned()
                    } else {
                        String::from_utf8_lossy(&rawdata).into_owned()
                    };
                    g.error(
                        format!(
                            "\"LYRICSEND\" expected at {} but found \"{tail}\" instead",
                            ft - 11 + length - 9
                        )
                        .as_bytes(),
                    );
                    return false;
                }
            }
            2 => {
                if rawdata.len() >= 9 && &rawdata[rawdata.len() - 9..] == b"LYRICS200" {
                    let unparsed = if rawdata.len() >= 11 + 9 + 6 {
                        rawdata[11..rawdata.len() - 9 - 6].to_vec()
                    } else {
                        Vec::new()
                    };
                    arr_ensure_sub(&mut parsed, "raw").insert(k("unparsed"), vb(&unparsed));
                    let mut rest = unparsed.as_slice();
                    while !rest.is_empty() {
                        let fname = slice_bytes(rest, 0, Some(3));
                        let fsize_bytes = slice_bytes(rest, 3, Some(5));
                        let fsize = std::str::from_utf8(&fsize_bytes)
                            .ok()
                            .and_then(|s| s.trim_start().parse::<usize>().ok())
                            .unwrap_or(0);
                        let fval = slice_bytes(rest, 8, Some(fsize));
                        arr_ensure_sub(&mut parsed, "raw").insert(ks(&fname), vb(&fval));
                        let advance = 8 + fsize;
                        if advance >= rest.len() {
                            break;
                        }
                        rest = &rest[advance..];
                    }

                    // IND flags — faithfully ports pinned PHP's `substr(..., $i, 1 - 1)` quirk!
                    let ind_len = arr_get(&parsed, "raw").and_then(|v| match v {
                        Value::Array(r) => r.get(&k("IND")).map(|x| x.to_string_bytes().len()),
                        _ => None,
                    });
                    if let Some(ilen) = ind_len {
                        for (i, flagname) in ["lyrics", "timestamps", "inhibitrandom"]
                            .into_iter()
                            .enumerate()
                        {
                            if ilen > i {
                                let v = self.int_string2bool("");
                                arr_ensure_sub(&mut parsed, "flags").insert(k(flagname), v);
                            }
                        }
                    }

                    let translations = [
                        ("ETT", "title"),
                        ("EAR", "artist"),
                        ("EAL", "album"),
                        ("INF", "comment"),
                        ("AUT", "author"),
                    ];
                    for (raw_k, comm_k) in translations {
                        let val_opt = arr_get(&parsed, "raw").and_then(|v| match v {
                            Value::Array(r) => r.get(&k(raw_k)).map(Value::to_string_bytes),
                            _ => None,
                        });
                        if let Some(val_b) = val_opt {
                            let comm = arr_ensure_sub(&mut parsed, "comments");
                            let dest = arr_ensure_sub(comm, comm_k);
                            arr_push(dest, vb(&php_trim_default(&val_b)));
                        }
                    }

                    let img_opt = arr_get(&parsed, "raw").and_then(|v| match v {
                        Value::Array(r) => r.get(&k("IMG")).map(Value::to_string_bytes),
                        _ => None,
                    });
                    if let Some(img_b) = img_opt {
                        for (idx, line) in split_bytes_all(&img_b, b"\r\n").into_iter().enumerate()
                        {
                            if find_bytes(line, b"||", 0).is_some() {
                                let parts = split_bytes_all(line, b"||");
                                let mut img_entry = PhpArray::new();
                                img_entry.insert(k("filename"), vb(parts[0]));
                                img_entry.insert(
                                    k("description"),
                                    vb(parts.get(1).copied().unwrap_or(b"")),
                                );
                                let ts_str =
                                    String::from_utf8_lossy(parts.get(2).copied().unwrap_or(b""));
                                img_entry.insert(
                                    k("timestamp"),
                                    self.lyrics3_timestamp2seconds(&ts_str),
                                );
                                arr_ensure_sub(&mut parsed, "images")
                                    .insert(Key::Int(idx as i64), Value::Array(img_entry));
                            }
                        }
                    }

                    let has_lyr = arr_get(&parsed, "raw")
                        .and_then(|v| match v {
                            Value::Array(r) => r.get(&k("LYR")),
                            _ => None,
                        })
                        .is_some();
                    if has_lyr {
                        self.lyrics3_lyrics_timestamp_parse(&mut parsed);
                    }
                } else {
                    let ft = g.ftell();
                    let tail = if rawdata.len() >= 9 {
                        String::from_utf8_lossy(&rawdata[rawdata.len() - 9..]).into_owned()
                    } else {
                        String::from_utf8_lossy(&rawdata).into_owned()
                    };
                    g.error(
                        format!(
                            "\"LYRICS200\" expected at {} but found \"{tail}\" instead",
                            ft - 11 + length - 9
                        )
                        .as_bytes(),
                    );
                    return false;
                }
            }
            _ => {
                g.error(
                    format!("Cannot process Lyrics3 version {version} (only v1 and v2)").as_bytes(),
                );
                return false;
            }
        }

        let parsed_end = parsed.get(&k("tag_offset_end")).map_or(0, val_as_i64);
        let false_id3v1 = arr_get(&g.info, "id3v1")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("tag_offset_start")).map(val_as_i64),
                _ => None,
            })
            .is_some_and(|s| s <= parsed_end);
        if false_id3v1 {
            g.warning(b"ID3v1 tag information ignored since it appears to be a false synch in Lyrics3 tag data");
            g.info.remove(&k("id3v1"));
            remove_id3v1_padding_warning(&mut g.info);
        }

        g.info.insert(k("lyrics3"), Value::Array(parsed));
        true
    }

    /// `getid3_lyrics3::Lyrics3Timestamp2Seconds( $rawtimestamp )`
    pub fn lyrics3_timestamp2seconds(&self, rawtimestamp: &str) -> Value {
        let b = rawtimestamp.as_bytes();
        if b.len() == 7
            && b[0] == b'['
            && b[1].is_ascii_digit()
            && b[2].is_ascii_digit()
            && b[3] == b':'
            && b[4].is_ascii_digit()
            && b[5].is_ascii_digit()
            && b[6] == b']'
        {
            let m = ((b[1] - b'0') as i64) * 10 + ((b[2] - b'0') as i64);
            let s = ((b[4] - b'0') as i64) * 10 + ((b[5] - b'0') as i64);
            return Value::Int(m * 60 + s);
        }
        Value::Bool(false)
    }

    /// `getid3_lyrics3::Lyrics3LyricsTimestampParse( &$Lyrics3data )`
    pub fn lyrics3_lyrics_timestamp_parse(&self, lyrics3data: &mut PhpArray) -> bool {
        let lyr = arr_get(lyrics3data, "raw")
            .and_then(|v| match v {
                Value::Array(r) => r.get(&k("LYR")).map(Value::to_string_bytes),
                _ => None,
            })
            .unwrap_or_default();

        let mut notimestamp_lines: Vec<Vec<u8>> = Vec::new();
        let mut synched: std::collections::BTreeMap<i64, Vec<u8>> =
            std::collections::BTreeMap::new();

        for raw_line in split_bytes_all(&lyr, b"\r\n") {
            let mut line = raw_line.to_vec();
            let mut line_timestamps: Vec<i64> = Vec::new();
            while line.len() >= 7
                && line[0] == b'['
                && line[1].is_ascii_digit()
                && line[2].is_ascii_digit()
                && line[3] == b':'
                && line[4].is_ascii_digit()
                && line[5].is_ascii_digit()
                && line[6] == b']'
            {
                let token = line[..7].to_vec();
                let ts_str = String::from_utf8_lossy(&token);
                if let Value::Int(secs) = self.lyrics3_timestamp2seconds(&ts_str) {
                    line_timestamps.push(secs);
                }
                // PHP `str_replace($regs[0], '', $lyricline)` removes all occurrences of token
                let mut rebuilt = Vec::with_capacity(line.len());
                let mut i = 0;
                while i < line.len() {
                    if i + 7 <= line.len() && &line[i..i + 7] == token.as_slice() {
                        i += 7;
                    } else {
                        rebuilt.push(line[i]);
                        i += 1;
                    }
                }
                line = rebuilt;
            }
            notimestamp_lines.push(line.clone());
            if !line_timestamps.is_empty() {
                line_timestamps.sort_unstable();
                for ts in line_timestamps {
                    synched
                        .entry(ts)
                        .and_modify(|e| {
                            e.extend_from_slice(b"\r\n");
                            e.extend_from_slice(&line);
                        })
                        .or_insert_with(|| line.clone());
                }
            }
        }

        let joined = notimestamp_lines.join(&b"\r\n"[..]);
        let comm = arr_ensure_sub(lyrics3data, "comments");
        if !synched.is_empty() {
            let mut sarr = PhpArray::new();
            for (ts, txt) in synched {
                sarr.insert(Key::Int(ts), vb(&txt));
            }
            comm.insert(k("synchedlyrics"), Value::Array(sarr));
        }
        let mut unsynch = PhpArray::new();
        unsynch.insert(Key::Int(0), vb(&joined));
        comm.insert(k("unsynchedlyrics"), Value::Array(unsynch));
        true
    }

    /// `getid3_lyrics3::IntString2Bool( $char )`
    pub fn int_string2bool(&self, ch: &str) -> Value {
        if ch == "1" {
            Value::Bool(true)
        } else if ch == "0" {
            Value::Bool(false)
        } else {
            Value::Null
        }
    }
}

// ============================================================================
// `class getid3_id3v1` (`wp-includes/ID3/module.tag.id3v1.php`)
// ============================================================================

#[derive(Debug, Default)]
pub struct GetId3Id3v1;

impl GetId3Id3v1 {
    pub fn new() -> Self {
        Self
    }

    /// `getid3_id3v1::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        let filesize = arr_get(&g.info, "filesize").map_or(0, val_as_i64);
        if !glib::int_value_supported(&Value::Int(filesize)) {
            g.warning(b"Unable to check for ID3v1 because file is larger than 8589934592GB");
            return false;
        } else if filesize < 128 {
            g.warning(b"Unable to check for ID3v1 because file is too small");
            return false;
        }

        let (preid3v1, id3v1tag) = if filesize < 256 {
            g.fseek(-128, 2);
            (Vec::new(), g.fread(128))
        } else {
            g.fseek(-256, 2);
            let pre = g.fread(128);
            let tag = g.fread(128);
            (pre, tag)
        };

        if slice_bytes(&id3v1tag, 0, Some(3)) == b"TAG" {
            g.info.insert(k("avdataend"), Value::Int(filesize - 128));

            let title =
                gmod::id3v1_cutfield(&vb(&slice_bytes(&id3v1tag, 3, Some(30)))).unwrap_or_default();
            let artist = gmod::id3v1_cutfield(&vb(&slice_bytes(&id3v1tag, 33, Some(30))))
                .unwrap_or_default();
            let album = gmod::id3v1_cutfield(&vb(&slice_bytes(&id3v1tag, 63, Some(30))))
                .unwrap_or_default();
            let year =
                gmod::id3v1_cutfield(&vb(&slice_bytes(&id3v1tag, 93, Some(4)))).unwrap_or_default();
            let mut raw_comment = slice_bytes(&id3v1tag, 97, Some(30));
            let genreid = id3v1tag.get(127).copied().map_or(0, i64::from);

            let mut parsed = PhpArray::new();
            parsed.insert(k("title"), vb(&title));
            parsed.insert(k("artist"), vb(&artist));
            parsed.insert(k("album"), vb(&album));
            parsed.insert(k("year"), vb(&year));
            parsed.insert(k("comment"), vb(&raw_comment));
            parsed.insert(k("genreid"), Value::Int(genreid));

            let mut track_number: Option<i64> = None;
            if id3v1tag.get(125) == Some(&0u8) && id3v1tag.get(126).is_some_and(|&b| b != 0) {
                let tn = i64::from(raw_comment.get(29).copied().unwrap_or(0));
                track_number = Some(tn);
                parsed.insert(k("track_number"), Value::Int(tn));
                raw_comment = slice_bytes(&raw_comment, 0, Some(28));
            }
            let comment = gmod::id3v1_cutfield(&vb(&raw_comment)).unwrap_or_default();
            parsed.insert(k("comment"), vb(&comment));

            let genre_val =
                gmod::id3v1_lookup_genre_name(&Value::Int(genreid), &Value::Bool(false))
                    .unwrap_or(Value::Bool(false));
            parsed.insert(k("genre"), genre_val.clone());
            if !is_php_empty(&genre_val) {
                parsed.remove(&k("genreid"));
            }
            let is_unknown = matches!(&genre_val, Value::String(s) if s == b"Unknown");
            if is_php_empty(&genre_val) || is_unknown {
                parsed.remove(&k("genre"));
            }

            let mut comments = PhpArray::new();
            for (pk, pv) in parsed.iter() {
                let mut inner = PhpArray::new();
                inner.insert(Key::Int(0), pv.clone());
                comments.insert(pk.clone(), Value::Array(inner));
            }
            parsed.insert(k("comments"), Value::Array(comments));

            let genre_id_for_gen = match parsed.get(&k("genre")) {
                Some(gv) => gmod::id3v1_lookup_genre_id(gv, &Value::Bool(false))
                    .unwrap_or(Value::Bool(false)),
                None => Value::Bool(false),
            };
            let track_for_gen = match track_number {
                Some(n) if n != 0 => Value::Int(n),
                _ => vs(""),
            };
            let good_tag = gmod::id3v1_generate_tag(
                &vb(&title),
                &vb(&artist),
                &vb(&album),
                &vb(&year),
                &genre_id_for_gen,
                &vb(&comment),
                &track_for_gen,
            )
            .unwrap_or_default();

            let padding_valid = id3v1tag == good_tag;
            parsed.insert(k("padding_valid"), Value::Bool(padding_valid));
            if !padding_valid {
                g.warning(b"Some ID3v1 fields do not use NULL characters for padding");
            }

            parsed.insert(k("tag_offset_end"), Value::Int(filesize));
            parsed.insert(k("tag_offset_start"), Value::Int(filesize - 128));
            parsed.insert(k("encoding"), vb(&g.encoding_id3v1));
            g.info.insert(k("id3v1"), Value::Array(parsed));
        }

        if slice_bytes(&preid3v1, 0, Some(3)) == b"TAG" {
            if slice_bytes(&preid3v1, 96, Some(8)) == b"APETAGEX"
                || slice_bytes(&preid3v1, 119, Some(6)) == b"LYRICS"
            {
                // false synch inside APE or Lyrics3
            } else {
                g.warning(
                    b"Duplicate ID3v1 tag detected - this has been known to happen with iTunes",
                );
                let cur = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
                g.info.insert(k("avdataend"), Value::Int(cur - 128));
            }
        }

        true
    }
}

// ============================================================================
// `class getid3_id3v2` (`wp-includes/ID3/module.tag.id3v2.php`)
// ============================================================================

#[derive(Debug, Default)]
pub struct GetId3Id3v2 {
    pub starting_offset: i64,
}

impl GetId3Id3v2 {
    pub fn new() -> Self {
        Self { starting_offset: 0 }
    }

    /// `getid3_id3v2::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        g.fseek(self.starting_offset, 0);
        let header = g.fread(10);
        if header.len() != 10 || &header[..3] != b"ID3" {
            g.info.remove(&k("id3v2"));
            return false;
        }

        let mut majorversion = i64::from(header[3]);
        let minorversion = i64::from(header[4]);
        let mut v2 = PhpArray::new();
        v2.insert(k("header"), Value::Bool(true));
        v2.insert(k("flags"), Value::Array(PhpArray::new()));
        v2.insert(k("majorversion"), Value::Int(majorversion));
        v2.insert(k("minorversion"), Value::Int(minorversion));

        if majorversion > 4 {
            g.info.insert(k("id3v2"), Value::Array(v2));
            g.error(
                format!(
                    "this script only parses up to ID3v2.4.x - this tag is ID3v2.{majorversion}.{minorversion}"
                )
                .as_bytes(),
            );
            return false;
        }

        let id3_flags = header[5];
        let mut flags = PhpArray::new();
        match majorversion {
            2 => {
                flags.insert(k("unsynch"), Value::Bool((id3_flags & 0x80) != 0));
                flags.insert(k("compression"), Value::Bool((id3_flags & 0x40) != 0));
            }
            3 => {
                flags.insert(k("unsynch"), Value::Bool((id3_flags & 0x80) != 0));
                flags.insert(k("exthead"), Value::Bool((id3_flags & 0x40) != 0));
                flags.insert(k("experim"), Value::Bool((id3_flags & 0x20) != 0));
            }
            4 => {
                flags.insert(k("unsynch"), Value::Bool((id3_flags & 0x80) != 0));
                flags.insert(k("exthead"), Value::Bool((id3_flags & 0x40) != 0));
                flags.insert(k("experim"), Value::Bool((id3_flags & 0x20) != 0));
                flags.insert(k("isfooter"), Value::Bool((id3_flags & 0x10) != 0));
            }
            _ => {}
        }
        let flag_unsynch = flags.get(&k("unsynch")).is_some_and(Value::to_bool);
        let flag_exthead = flags.get(&k("exthead")).is_some_and(Value::to_bool);
        let flag_isfooter = flags.get(&k("isfooter")).is_some_and(Value::to_bool);
        v2.insert(k("flags"), Value::Array(flags));

        let headerlength =
            glib::big_endian2int(&vb(&header[6..10]), &Value::Int(1), &Value::Bool(false))
                .map(|v| val_as_i64(&v))
                .unwrap_or(0)
                + 10;
        v2.insert(k("headerlength"), Value::Int(headerlength));
        v2.insert(k("tag_offset_start"), Value::Int(self.starting_offset));
        v2.insert(
            k("tag_offset_end"),
            Value::Int(self.starting_offset + headerlength),
        );
        v2.insert(k("encoding"), vs("UTF-8"));
        g.info.insert(k("id3v2"), Value::Array(v2));

        let mut sizeofframes = headerlength - 10;
        if flag_isfooter {
            sizeofframes -= 10;
        }
        if sizeofframes > 0 {
            let mut framedata = g.fread(sizeofframes as usize);
            if flag_unsynch && majorversion <= 3 {
                framedata = self.de_unsynchronise(&framedata);
            }
            let mut framedataoffset: i64 = 10;

            if flag_exthead {
                let mut ext_off: usize = 0;
                let mut exthead = PhpArray::new();
                if majorversion == 3 {
                    let ext_len = glib::big_endian2int(
                        &vb(&slice_bytes(&framedata, ext_off, Some(4))),
                        &Value::Int(0),
                        &Value::Bool(false),
                    )
                    .map(|v| val_as_i64(&v))
                    .unwrap_or(0);
                    ext_off += 4;
                    let flag_raw = glib::big_endian2int(
                        &vb(&slice_bytes(&framedata, ext_off, Some(2))),
                        &Value::Bool(false),
                        &Value::Bool(false),
                    )
                    .map(|v| val_as_i64(&v))
                    .unwrap_or(0);
                    ext_off += 2;
                    let crc_flag = (flag_raw & 0x8000) != 0;
                    let pad_sz = glib::big_endian2int(
                        &vb(&slice_bytes(&framedata, ext_off, Some(4))),
                        &Value::Bool(false),
                        &Value::Bool(false),
                    )
                    .map(|v| val_as_i64(&v))
                    .unwrap_or(0);
                    ext_off += 4;

                    let mut ef = PhpArray::new();
                    ef.insert(k("crc"), Value::Bool(crc_flag));
                    exthead.insert(k("length"), Value::Int(ext_len));
                    exthead.insert(k("flag_bytes"), Value::Int(2));
                    exthead.insert(k("flag_raw"), Value::Int(flag_raw));
                    exthead.insert(k("flags"), Value::Array(ef));
                    exthead.insert(k("padding_size"), Value::Int(pad_sz));
                    if crc_flag {
                        let crc = glib::big_endian2int(
                            &vb(&slice_bytes(&framedata, ext_off, Some(4))),
                            &Value::Bool(false),
                            &Value::Bool(false),
                        )
                        .unwrap_or(Value::Int(0));
                        ext_off += 4;
                        let mut fd = PhpArray::new();
                        fd.insert(k("crc"), crc);
                        exthead.insert(k("flag_data"), Value::Array(fd));
                    }
                    ext_off += pad_sz.max(0) as usize;
                } else if majorversion == 4 {
                    let ext_len = glib::big_endian2int(
                        &vb(&slice_bytes(&framedata, ext_off, Some(4))),
                        &Value::Bool(true),
                        &Value::Bool(false),
                    )
                    .map(|v| val_as_i64(&v))
                    .unwrap_or(0);
                    ext_off += 4;
                    let flag_bytes = glib::big_endian2int(
                        &vb(&slice_bytes(&framedata, ext_off, Some(1))),
                        &Value::Bool(false),
                        &Value::Bool(false),
                    )
                    .map(|v| val_as_i64(&v))
                    .unwrap_or(0);
                    ext_off += 1;
                    let flag_raw = glib::big_endian2int(
                        &vb(&slice_bytes(
                            &framedata,
                            ext_off,
                            Some(flag_bytes.max(0) as usize),
                        )),
                        &Value::Bool(false),
                        &Value::Bool(false),
                    )
                    .map(|v| val_as_i64(&v))
                    .unwrap_or(0);
                    ext_off += flag_bytes.max(0) as usize;

                    let f_update = (flag_raw & 0x40) != 0;
                    let f_crc = (flag_raw & 0x20) != 0;
                    let f_restr = (flag_raw & 0x10) != 0;
                    let mut ef = PhpArray::new();
                    ef.insert(k("update"), Value::Bool(f_update));
                    ef.insert(k("crc"), Value::Bool(f_crc));
                    ef.insert(k("restrictions"), Value::Bool(f_restr));
                    exthead.insert(k("length"), Value::Int(ext_len));
                    exthead.insert(k("flag_bytes"), Value::Int(flag_bytes));
                    exthead.insert(k("flag_raw"), Value::Int(flag_raw));

                    if f_update {
                        ext_off += 1;
                    }
                    if f_crc {
                        let clen = glib::big_endian2int(
                            &vb(&slice_bytes(&framedata, ext_off, Some(1))),
                            &Value::Bool(false),
                            &Value::Bool(false),
                        )
                        .map(|v| val_as_i64(&v))
                        .unwrap_or(0) as usize;
                        ext_off += 1;
                        let crc = glib::big_endian2int(
                            &vb(&slice_bytes(&framedata, ext_off, Some(clen))),
                            &Value::Bool(true),
                            &Value::Bool(false),
                        )
                        .unwrap_or(Value::Int(0));
                        ext_off += clen;
                        let mut fd = PhpArray::new();
                        fd.insert(k("crc"), crc);
                        exthead.insert(k("flag_data"), Value::Array(fd));
                    }
                    if f_restr {
                        ext_off += 1;
                        let rraw = glib::big_endian2int(
                            &vb(&slice_bytes(&framedata, ext_off, Some(1))),
                            &Value::Bool(false),
                            &Value::Bool(false),
                        )
                        .map(|v| val_as_i64(&v))
                        .unwrap_or(0);
                        ext_off += 1;
                        let mut r = PhpArray::new();
                        let tsz = (rraw & 0xC0) >> 6;
                        let tenc = (rraw & 0x20) >> 5;
                        let tfsz = (rraw & 0x18) >> 3;
                        let ienc = (rraw & 0x04) >> 2;
                        let isz = rraw & 0x03;
                        r.insert(k("tagsize"), Value::Int(tsz));
                        r.insert(k("textenc"), Value::Int(tenc));
                        r.insert(k("textsize"), Value::Int(tfsz));
                        r.insert(k("imgenc"), Value::Int(ienc));
                        r.insert(k("imgsize"), Value::Int(isz));
                        ef.insert(k("restrictions"), Value::Array(r));
                        let mut rt = PhpArray::new();
                        rt.insert(
                            k("tagsize"),
                            gmod::id3v2_lookup_ext_header_tag_size_limits(&Value::Int(tsz))
                                .unwrap_or(vs("")),
                        );
                        rt.insert(
                            k("textenc"),
                            gmod::id3v2_lookup_ext_header_text_encodings(&Value::Int(tenc))
                                .unwrap_or(vs("")),
                        );
                        rt.insert(
                            k("textsize"),
                            gmod::id3v2_lookup_ext_header_text_field_size(&Value::Int(tfsz))
                                .unwrap_or(vs("")),
                        );
                        rt.insert(
                            k("imgenc"),
                            gmod::id3v2_lookup_ext_header_image_encoding(&Value::Int(ienc))
                                .unwrap_or(vs("")),
                        );
                        rt.insert(
                            k("imgsize"),
                            gmod::id3v2_lookup_ext_header_image_size_size(&Value::Int(isz))
                                .unwrap_or(vs("")),
                        );
                        ef.insert(k("restrictions_text"), Value::Array(rt));
                    }
                    exthead.insert(k("flags"), Value::Array(ef));
                    if ext_len != ext_off as i64 {
                        g.warning(
                            format!(
                                "ID3v2.4 extended header length mismatch (expecting {ext_len}, found {ext_off})"
                            )
                            .as_bytes(),
                        );
                    }
                }
                arr_ensure_sub(&mut g.info, "id3v2").insert(k("exthead"), Value::Array(exthead));
                framedataoffset += ext_off as i64;
                framedata = slice_bytes(&framedata, ext_off, None);
            }

            let mut framedata_opt = Some(framedata);
            while let Some(fd) = framedata_opt.as_ref()
                && !fd.is_empty()
            {
                let hdr_len =
                    val_as_i64(&gmod::id3v2_header_length(&Value::Int(majorversion))) as usize;
                if fd.len() <= hdr_len {
                    let mut pad = PhpArray::new();
                    pad.insert(k("start"), Value::Int(framedataoffset));
                    pad.insert(k("length"), Value::Int(fd.len() as i64));
                    pad.insert(k("valid"), Value::Bool(true));
                    for (i, &b) in fd.iter().enumerate() {
                        if b != 0 {
                            pad.insert(k("valid"), Value::Bool(false));
                            let errpos = framedataoffset + i as i64;
                            pad.insert(k("errorpos"), Value::Int(errpos));
                            g.warning(
                                format!(
                                    "Invalid ID3v2 padding found at offset {errpos} (the remaining {} bytes are considered invalid)",
                                    fd.len() - i
                                )
                                .as_bytes(),
                            );
                            break;
                        }
                    }
                    arr_ensure_sub(&mut g.info, "id3v2").insert(k("padding"), Value::Array(pad));
                    break;
                }

                let (frame_header, rest, mut frame_name, frame_size, frame_flags) = if majorversion
                    == 2
                {
                    let fh = fd[..6].to_vec();
                    let rest = fd[6..].to_vec();
                    let fnm = fh[..3].to_vec();
                    let fsz =
                        glib::big_endian2int(&vb(&fh[3..6]), &Value::Int(0), &Value::Bool(false))
                            .map(|v| val_as_i64(&v))
                            .unwrap_or(0);
                    (fh, rest, fnm, fsz, 0i64)
                } else {
                    let fh = fd[..10].to_vec();
                    let rest = fd[10..].to_vec();
                    let fnm = fh[..4].to_vec();
                    let mut fsz = if majorversion == 3 {
                        glib::big_endian2int(&vb(&fh[4..8]), &Value::Int(0), &Value::Bool(false))
                            .map(|v| val_as_i64(&v))
                            .unwrap_or(0)
                    } else {
                        glib::big_endian2int(&vb(&fh[4..8]), &Value::Int(1), &Value::Bool(false))
                            .map(|v| val_as_i64(&v))
                            .unwrap_or(0)
                    };
                    if (fsz as usize) < rest.len() + 4 {
                        let next_id = slice_bytes(&rest, fsz.max(0) as usize, Some(4));
                        let next_ok = gmod::id3v2_is_valid_frame_name(
                            &vb(&next_id),
                            &Value::Int(majorversion),
                        )
                        .map(|v| v.to_bool())
                        .unwrap_or(false);
                        if !next_ok
                            && !matches!(
                                fnm.as_slice(),
                                b"\x00MP3" | b"\x00\x00MP" | b" MP3" | b"MP3e"
                            )
                            && majorversion == 4
                        {
                            let non_ss = glib::big_endian2int(
                                &vb(&fh[4..8]),
                                &Value::Int(0),
                                &Value::Bool(false),
                            )
                            .map(|v| val_as_i64(&v))
                            .unwrap_or(0);
                            let alt_id = slice_bytes(&rest, non_ss.max(0) as usize, Some(4));
                            if gmod::id3v2_is_valid_frame_name(&vb(&alt_id), &Value::Int(3))
                                .map(|v| v.to_bool())
                                .unwrap_or(false)
                            {
                                g.warning(b"ID3v2 tag written as ID3v2.4, but with non-synchsafe integers (ID3v2.3 style). Older versions of (Helium2; iTunes) are known culprits of this. Tag has been parsed as ID3v2.3");
                                majorversion = 3;
                                arr_ensure_sub(&mut g.info, "id3v2")
                                    .insert(k("majorversion"), Value::Int(3));
                                fsz = non_ss;
                            }
                        }
                    }
                    let fl = glib::big_endian2int(
                        &vb(&fh[8..10]),
                        &Value::Bool(false),
                        &Value::Bool(false),
                    )
                    .map(|v| val_as_i64(&v))
                    .unwrap_or(0);
                    (fh, rest, fnm, fsz, fl)
                };

                if (majorversion == 2 && frame_name == b"\x00\x00\x00")
                    || frame_name == b"\x00\x00\x00\x00"
                {
                    let mut pad = PhpArray::new();
                    pad.insert(k("start"), Value::Int(framedataoffset));
                    pad.insert(
                        k("length"),
                        Value::Int((frame_header.len() + rest.len()) as i64),
                    );
                    pad.insert(k("valid"), Value::Bool(true));
                    for (i, &b) in rest.iter().enumerate() {
                        if b != 0 {
                            pad.insert(k("valid"), Value::Bool(false));
                            let errpos = framedataoffset + i as i64;
                            pad.insert(k("errorpos"), Value::Int(errpos));
                            g.warning(
                                format!(
                                    "Invalid ID3v2 padding found at offset {errpos} (the remaining {} bytes are considered invalid)",
                                    (frame_header.len() + rest.len()) - i
                                )
                                .as_bytes(),
                            );
                            break;
                        }
                    }
                    arr_ensure_sub(&mut g.info, "id3v2").insert(k("padding"), Value::Array(pad));
                    break;
                }

                if let Ok(Value::String(fixed)) =
                    gmod::id3v2_itunes_broken_frame_name(&vb(&frame_name))
                    && !fixed.is_empty()
                {
                    let old_s = String::from_utf8_lossy(&frame_name);
                    let clean_old = old_s.replace('\0', " ");
                    let fixed_s = String::from_utf8_lossy(&fixed);
                    g.warning(
                        format!(
                            "error parsing \"{old_s}\" ({framedataoffset} bytes into the ID3v2.{majorversion} tag). (ERROR: IsValidID3v2FrameName(\"{clean_old}\", {majorversion}))). [Note: this particular error has been known to happen with tags edited by iTunes (versions \"X v2.0.3\", \"v3.0.1\", \"v7.0.0.70\" are known-guilty, probably others too)]. Translated frame name from \"{clean_old}\" to \"{fixed_s}\" for parsing."
                        )
                        .as_bytes(),
                    );
                    frame_name = fixed;
                }

                let valid_name =
                    gmod::id3v2_is_valid_frame_name(&vb(&frame_name), &Value::Int(majorversion))
                        .map(|v| v.to_bool())
                        .unwrap_or(false);
                if frame_size >= 0 && (frame_size as usize) <= rest.len() && valid_name {
                    let mut parsed_frame = PhpArray::new();
                    parsed_frame.insert(k("frame_name"), vb(&frame_name));
                    parsed_frame.insert(k("frame_flags_raw"), Value::Int(frame_flags));
                    parsed_frame.insert(k("data"), vb(&rest[..frame_size as usize]));
                    parsed_frame
                        .insert(k("datalength"), glib::cast_as_int(&Value::Int(frame_size)));
                    parsed_frame.insert(k("dataoffset"), Value::Int(framedataoffset));

                    self.parse_id3v2_frame(g, &mut parsed_frame);
                    let v2_sub = arr_ensure_sub(&mut g.info, "id3v2");
                    let fn_key = ks(&frame_name);
                    if !matches!(v2_sub.get(&fn_key), Some(Value::Array(_))) {
                        v2_sub.insert(fn_key.clone(), Value::Array(PhpArray::new()));
                    }
                    if let Some(Value::Array(list)) = v2_sub.get_mut(&fn_key) {
                        arr_push(list, Value::Array(parsed_frame));
                    }
                    framedata_opt = Some(rest[frame_size as usize..].to_vec());
                } else {
                    if frame_size >= 0 && (frame_size as usize) <= rest.len() {
                        let next_id = slice_bytes(&rest, frame_size as usize, Some(4));
                        if gmod::id3v2_is_valid_frame_name(&vb(&next_id), &Value::Int(majorversion))
                            .map(|v| v.to_bool())
                            .unwrap_or(false)
                        {
                            framedata_opt = Some(rest[frame_size as usize..].to_vec());
                            g.warning(b"Next ID3v2 frame is valid, skipping current frame.");
                        } else {
                            framedata_opt = None;
                            g.error(b"Next ID3v2 frame is also invalid, aborting processing.");
                        }
                    } else {
                        framedata_opt = None;
                        g.warning(b"Invalid ID3v2 frame size, aborting.");
                    }
                    if !valid_name {
                        let fn_s = String::from_utf8_lossy(&frame_name);
                        let clean = fn_s.replace('\0', " ");
                        g.warning(
                            format!(
                                "error parsing \"{fn_s}\" ({framedataoffset} bytes into the ID3v2.{majorversion} tag). (ERROR: !IsValidID3v2FrameName(\"{clean}\", {majorversion})))."
                            )
                            .as_bytes(),
                        );
                    } else {
                        let fn_s = String::from_utf8_lossy(&frame_name);
                        let rem = framedata_opt
                            .as_ref()
                            .map_or_else(|| "null".to_string(), |v| v.len().to_string());
                        g.error(
                            format!(
                                "error parsing \"{fn_s}\" ({framedataoffset} bytes into the ID3v2.{majorversion} tag). (ERROR: $frame_size ({frame_size}) > strlen($framedata) ({rem}))."
                            )
                            .as_bytes(),
                        );
                    }
                }
                let hl = val_as_i64(&gmod::id3v2_header_length(&Value::Int(majorversion)));
                framedataoffset += frame_size + hl;
            }
        }

        // Footer
        if flag_isfooter {
            let footer = g.fread(10);
            if footer.len() >= 10 && &footer[..3] == b"3DI" {
                let maj_f = i64::from(footer[3]);
                let min_f = i64::from(footer[4]);
                let v2_sub = arr_ensure_sub(&mut g.info, "id3v2");
                v2_sub.insert(k("footer"), Value::Bool(true));
                v2_sub.insert(k("majorversion_footer"), Value::Int(maj_f));
                v2_sub.insert(k("minorversion_footer"), Value::Int(min_f));
                if maj_f <= 4 {
                    let ff = footer[5];
                    let fl = arr_ensure_sub(v2_sub, "flags");
                    fl.insert(k("unsynch_footer"), Value::Bool((ff & 0x80) != 0));
                    fl.insert(k("extfoot_footer"), Value::Bool((ff & 0x40) != 0));
                    fl.insert(k("experim_footer"), Value::Bool((ff & 0x20) != 0));
                    fl.insert(k("isfooter_footer"), Value::Bool((ff & 0x10) != 0));
                    let flen = glib::big_endian2int(
                        &vb(&footer[6..10]),
                        &Value::Int(1),
                        &Value::Bool(false),
                    )
                    .unwrap_or(Value::Int(0));
                    v2_sub.insert(k("footerlength"), flen);
                }
            }
        }

        // Post-process comments.genre
        let raw_genres: Option<Vec<Vec<u8>>> = arr_get(&g.info, "id3v2")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("comments")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(c) => c.get(&k("genre")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(ga) => Some(ga.iter().map(|(_, x)| x.to_string_bytes()).collect()),
                _ => None,
            });
        if let Some(raw_list) = raw_genres {
            let mut all_g: Vec<Value> = Vec::new();
            for item in raw_list {
                let parsed_g = self.parse_id3v2_genre_string(g, &item);
                for (_, gv) in parsed_g.iter() {
                    all_g.push(gv.clone());
                }
            }
            // PHP array_unique preserves original numeric keys
            let mut seen: HashSet<Vec<u8>> = HashSet::new();
            let mut uniq = PhpArray::new();
            for (idx, gv) in all_g.into_iter().enumerate() {
                if seen.insert(gv.to_string_bytes()) {
                    uniq.insert(Key::Int(idx as i64), gv);
                }
            }
            let v2_sub = arr_ensure_sub(&mut g.info, "id3v2");
            arr_ensure_sub(v2_sub, "comments").insert(k("genre"), Value::Array(uniq));
        }

        // Post-process comments.track_number ("3/12" -> track_number=3, totaltracks=12)
        let raw_tracks: Option<Vec<(Key, Vec<u8>)>> = arr_get(&g.info, "id3v2")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("comments")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(c) => c.get(&k("track_number")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(ta) => Some(
                    ta.iter()
                        .map(|(tk, tv)| (tk.clone(), tv.to_string_bytes()))
                        .collect(),
                ),
                _ => None,
            });
        if let Some(tracks) = raw_tracks {
            for (tk, val) in tracks {
                if let Some(slash) = val.iter().position(|&b| b == b'/') {
                    let left = val[..slash].to_vec();
                    let right = val[slash + 1..].to_vec();
                    let v2_sub = arr_ensure_sub(&mut g.info, "id3v2");
                    let comm = arr_ensure_sub(v2_sub, "comments");
                    arr_ensure_sub(comm, "track_number").insert(tk.clone(), vb(&left));
                    arr_ensure_sub(comm, "totaltracks").insert(tk, vb(&right));
                }
            }
        }

        // recording_time -> year if year unset
        let year_missing = arr_get(&g.info, "id3v2")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("comments")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(c) => c.get(&k("year")),
                _ => None,
            })
            .is_none();
        if year_missing
            && let Some(rec0) = arr_get(&g.info, "id3v2")
                .and_then(|v| match v {
                    Value::Array(a) => a.get(&k("comments")),
                    _ => None,
                })
                .and_then(|v| match v {
                    Value::Array(c) => c.get(&k("recording_time")),
                    _ => None,
                })
                .and_then(|v| match v {
                    Value::Array(ra) => ra.get(&Key::Int(0)).map(Value::to_string_bytes),
                    _ => None,
                })
        {
            let trimmed = php_trim_default(&rec0);
            if trimmed.len() >= 4 && trimmed[..4].iter().all(u8::is_ascii_digit) {
                let mut yr = PhpArray::new();
                yr.insert(Key::Int(0), vb(&trimmed[..4]));
                let v2_sub = arr_ensure_sub(&mut g.info, "id3v2");
                arr_ensure_sub(v2_sub, "comments").insert(k("year"), Value::Array(yr));
            }
        }

        // TXXX replaygain fallback
        let txxx_entries: Option<Vec<(Vec<u8>, Vec<u8>)>> = arr_get(&g.info, "id3v2")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("TXXX")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(ta) => Some(
                    ta.iter()
                        .filter_map(|(_, item)| match item {
                            Value::Array(f) => Some((
                                f.get(&k("description"))
                                    .map(Value::to_string_bytes)
                                    .unwrap_or_default(),
                                f.get(&k("data"))
                                    .map(Value::to_string_bytes)
                                    .unwrap_or_default(),
                            )),
                            _ => None,
                        })
                        .collect(),
                ),
                _ => None,
            });
        if let Some(entries) = txxx_entries {
            for (desc, data) in entries {
                if data.is_empty() {
                    continue;
                }
                match desc.as_slice() {
                    b"replaygain_track_gain" => {
                        let empty = arr_get(&g.info, "replay_gain")
                            .and_then(|v| match v {
                                Value::Array(r) => r.get(&k("track")),
                                _ => None,
                            })
                            .and_then(|v| match v {
                                Value::Array(t) => t.get(&k("adjustment")),
                                _ => None,
                            })
                            .is_none_or(is_php_empty);
                        if empty {
                            let cleaned = String::from_utf8_lossy(&data).replace("dB", "");
                            let rg = arr_ensure_sub(&mut g.info, "replay_gain");
                            arr_ensure_sub(rg, "track").insert(
                                k("adjustment"),
                                Value::Float(php_floatval(cleaned.trim().as_bytes())),
                            );
                        }
                    }
                    b"replaygain_track_peak" => {
                        let empty = arr_get(&g.info, "replay_gain")
                            .and_then(|v| match v {
                                Value::Array(r) => r.get(&k("track")),
                                _ => None,
                            })
                            .and_then(|v| match v {
                                Value::Array(t) => t.get(&k("peak")),
                                _ => None,
                            })
                            .is_none_or(is_php_empty);
                        if empty {
                            let rg = arr_ensure_sub(&mut g.info, "replay_gain");
                            arr_ensure_sub(rg, "track")
                                .insert(k("peak"), Value::Float(php_floatval(&data)));
                        }
                    }
                    b"replaygain_album_gain" => {
                        let empty = arr_get(&g.info, "replay_gain")
                            .and_then(|v| match v {
                                Value::Array(r) => r.get(&k("album")),
                                _ => None,
                            })
                            .and_then(|v| match v {
                                Value::Array(t) => t.get(&k("adjustment")),
                                _ => None,
                            })
                            .is_none_or(is_php_empty);
                        if empty {
                            let cleaned = String::from_utf8_lossy(&data).replace("dB", "");
                            let rg = arr_ensure_sub(&mut g.info, "replay_gain");
                            arr_ensure_sub(rg, "album").insert(
                                k("adjustment"),
                                Value::Float(php_floatval(cleaned.trim().as_bytes())),
                            );
                        }
                    }
                    _ => {}
                }
            }
        }

        // Set avdataoffset
        let mut avoff = headerlength;
        if arr_get(&g.info, "id3v2")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("footer")),
                _ => None,
            })
            .is_some()
        {
            avoff += 10;
        }
        g.info.insert(k("avdataoffset"), Value::Int(avoff));

        true
    }

    /// `getid3_id3v2::ParseID3v2GenreString( $genrestring )`
    pub fn parse_id3v2_genre_string(&self, g: &GetId3, genrestring: &[u8]) -> PhpArray {
        let majorversion = arr_get(&g.info, "id3v2")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("majorversion")).map(val_as_i64),
                _ => None,
            })
            .unwrap_or(0);

        let mut gs = genrestring.to_vec();
        if majorversion == 3 && !gs.contains(&0u8) {
            if gs.contains(&b'/') {
                let legitimate = ["Pop/Funk", "Cut-up/DJ", "RnB/Swing", "Funk / Soul"];
                for b in &mut gs {
                    if *b == b'/' {
                        *b = 0;
                    }
                }
                for slashed in legitimate {
                    let needle = slashed.replace('/', "\x00");
                    gs = replace_ascii_case_insensitive(&gs, needle.as_bytes(), slashed.as_bytes());
                }
            }
            if gs.contains(&b';') {
                for b in &mut gs {
                    if *b == b';' {
                        *b = 0;
                    }
                }
            }
        }

        if !gs.contains(&0u8) {
            // preg_replace('#\(([0-9]{1,3})\)#', "$1\x00", $genrestring)
            let mut out = Vec::with_capacity(gs.len());
            let mut i = 0;
            while i < gs.len() {
                if gs[i] == b'(' {
                    let mut j = i + 1;
                    while j < gs.len() && j - (i + 1) < 3 && gs[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j > i + 1 && j < gs.len() && gs[j] == b')' {
                        out.extend_from_slice(&gs[i + 1..j]);
                        out.push(0);
                        i = j + 1;
                        continue;
                    }
                }
                out.push(gs[i]);
                i += 1;
            }
            gs = out;
        }

        let mut clean = PhpArray::new();
        for elem in split_bytes_all(&gs, b"\x00") {
            let trimmed = php_trim_default(elem);
            if !is_php_empty(&vb(&trimmed)) {
                if !trimmed.is_empty()
                    && trimmed.len() <= 3
                    && trimmed.iter().all(u8::is_ascii_digit)
                {
                    let name = gmod::id3v1_lookup_genre_name(&vb(&trimmed), &Value::Bool(false))
                        .unwrap_or(Value::Bool(false));
                    arr_push(&mut clean, name);
                } else {
                    let unescaped = replace_bytes(&trimmed, b"((", b"(");
                    arr_push(&mut clean, vb(&unescaped));
                }
            }
        }
        clean
    }

    /// `getid3_id3v2::ParseID3v2Frame( &$parsedFrame )`
    pub fn parse_id3v2_frame(&mut self, g: &mut GetId3, frame: &mut PhpArray) -> bool {
        let majorversion = arr_get(&g.info, "id3v2")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("majorversion")).map(val_as_i64),
                _ => None,
            })
            .unwrap_or(3);
        let id3v2_encoding = arr_get(&g.info, "id3v2")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("encoding")).map(Value::to_string_bytes),
                _ => None,
            })
            .unwrap_or_else(|| b"UTF-8".to_vec());

        let frame_name = frame
            .get(&k("frame_name"))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        let frame_name_str = String::from_utf8_lossy(&frame_name).into_owned();
        let frame_flags_raw = frame.get(&k("frame_flags_raw")).map_or(0, val_as_i64);

        if let Ok(long_v) = gmod::id3v2_frame_name_long_lookup(&vb(&frame_name))
            && !is_php_empty(&long_v)
        {
            frame.insert(k("framenamelong"), long_v);
        }
        let short_name = gmod::id3v2_frame_name_short_lookup(&vb(&frame_name))
            .ok()
            .filter(|v| !is_php_empty(v));
        if let Some(ref sv) = short_name {
            frame.insert(k("framenameshort"), sv.clone());
        }

        if majorversion >= 3 {
            let mut ff = PhpArray::new();
            let mut is_compressed = false;
            let mut has_dli = false;
            if majorversion == 3 {
                ff.insert(
                    k("TagAlterPreservation"),
                    Value::Bool((frame_flags_raw & 0x8000) != 0),
                );
                ff.insert(
                    k("FileAlterPreservation"),
                    Value::Bool((frame_flags_raw & 0x4000) != 0),
                );
                ff.insert(k("ReadOnly"), Value::Bool((frame_flags_raw & 0x2000) != 0));
                is_compressed = (frame_flags_raw & 0x0080) != 0;
                ff.insert(k("compression"), Value::Bool(is_compressed));
                ff.insert(
                    k("Encryption"),
                    Value::Bool((frame_flags_raw & 0x0040) != 0),
                );
                ff.insert(
                    k("GroupingIdentity"),
                    Value::Bool((frame_flags_raw & 0x0020) != 0),
                );
            } else if majorversion == 4 {
                ff.insert(
                    k("TagAlterPreservation"),
                    Value::Bool((frame_flags_raw & 0x4000) != 0),
                );
                ff.insert(
                    k("FileAlterPreservation"),
                    Value::Bool((frame_flags_raw & 0x2000) != 0),
                );
                ff.insert(k("ReadOnly"), Value::Bool((frame_flags_raw & 0x1000) != 0));
                ff.insert(
                    k("GroupingIdentity"),
                    Value::Bool((frame_flags_raw & 0x0040) != 0),
                );
                is_compressed = (frame_flags_raw & 0x0008) != 0;
                ff.insert(k("compression"), Value::Bool(is_compressed));
                ff.insert(
                    k("Encryption"),
                    Value::Bool((frame_flags_raw & 0x0004) != 0),
                );
                let unsynch = (frame_flags_raw & 0x0002) != 0;
                ff.insert(k("Unsynchronisation"), Value::Bool(unsynch));
                has_dli = (frame_flags_raw & 0x0001) != 0;
                ff.insert(k("DataLengthIndicator"), Value::Bool(has_dli));

                if unsynch {
                    let d = frame
                        .get(&k("data"))
                        .map(Value::to_string_bytes)
                        .unwrap_or_default();
                    frame.insert(k("data"), vb(&self.de_unsynchronise(&d)));
                }
                if has_dli {
                    let d = frame
                        .get(&k("data"))
                        .map(Value::to_string_bytes)
                        .unwrap_or_default();
                    let dli = glib::big_endian2int(
                        &vb(&slice_bytes(&d, 0, Some(4))),
                        &Value::Int(1),
                        &Value::Bool(false),
                    )
                    .unwrap_or(Value::Int(0));
                    frame.insert(k("data_length_indicator"), dli);
                    frame.insert(k("data"), vb(&slice_bytes(&d, 4, None)));
                }
            }
            frame.insert(k("flags"), Value::Array(ff));

            if is_compressed {
                let d = frame
                    .get(&k("data"))
                    .map(Value::to_string_bytes)
                    .unwrap_or_default();
                let dsz = glib::big_endian2int(
                    &vb(&slice_bytes(&d, 0, Some(4))),
                    &Value::Bool(false),
                    &Value::Bool(false),
                )
                .unwrap_or(Value::Int(0));
                frame.insert(k("decompressed_size"), dsz);
                const MAX_ID3_FRAME_DECOMPRESSED: u64 = 4 * 1024 * 1024;
                let comp = slice_bytes(&d, 4, None);
                let mut dec =
                    ZlibDecoder::new(comp.as_slice()).take(MAX_ID3_FRAME_DECOMPRESSED + 1);
                let mut out = Vec::new();
                if dec.read_to_end(&mut out).is_ok()
                    && !out.is_empty()
                    && (out.len() as u64) <= MAX_ID3_FRAME_DECOMPRESSED
                {
                    frame.insert(k("data"), vb(&out));
                } else {
                    g.warning(
                        format!(
                            "gzuncompress() failed on compressed contents of ID3v2 frame \"{frame_name_str}\""
                        )
                        .as_bytes(),
                    );
                }
            }

            if has_dli {
                let dli = frame.get(&k("data_length_indicator")).map_or(0, val_as_i64);
                let dlen = frame
                    .get(&k("data"))
                    .map(|v| v.to_string_bytes().len() as i64)
                    .unwrap_or(0);
                if dli != dlen {
                    g.warning(
                        format!(
                            "ID3v2 frame \"{frame_name_str}\" should be {dli} bytes long according to DataLengthIndicator, but found {dlen} bytes of data"
                        )
                        .as_bytes(),
                    );
                }
            }
        }

        let datalength = frame.get(&k("datalength")).map(val_as_i64);
        let dataoffset = frame.get(&k("dataoffset")).map_or(0, val_as_i64);
        let data = frame
            .get(&k("data"))
            .map(Value::to_string_bytes)
            .unwrap_or_default();

        if datalength == Some(0) {
            let mut w =
                format!("Frame \"{frame_name_str}\" at offset {dataoffset} has no data portion");
            if frame_name_str == "WCOM" {
                w.push_str(" (this is known to happen with files tagged by RioPort)");
            }
            g.warning(w.as_bytes());
        } else if (majorversion >= 3 && frame_name == b"UFID")
            || (majorversion == 2 && frame_name == b"UFI")
        {
            let parts = split_bytes_limit(&data, b"\x00", 2);
            frame.insert(k("ownerid"), vb(parts[0]));
            frame.insert(k("data"), vb(parts.get(1).copied().unwrap_or(b"")));
        } else if (majorversion >= 3 && frame_name == b"TXXX")
            || (majorversion == 2 && frame_name == b"TXX")
        {
            let enc_id = i64::from(data.first().copied().unwrap_or(0));
            let mut term = gmod::id3v2_text_encoding_terminator_lookup(&Value::Int(enc_id))
                .map(|v| v.to_string_bytes())
                .unwrap_or_else(|_| b"\x00".to_vec());
            if (majorversion <= 3 && enc_id > 1) || (majorversion == 4 && enc_id > 3) {
                g.warning(format!("Invalid text encoding byte ({enc_id}) in frame \"{frame_name_str}\" - defaulting to ISO-8859-1 encoding").as_bytes());
                term = b"\x00".to_vec();
            }
            let mut tpos = find_bytes(&data, &term, 1).unwrap_or(0);
            if data.get(tpos + term.len()) == Some(&0u8) {
                tpos += 1;
            }
            let raw_desc = slice_bytes(&data, 1, Some(tpos.saturating_sub(1)));
            let desc_empty =
                gmod::id3v2_make_utf16_empty_string_empty(&vb(&raw_desc)).to_string_bytes();
            let enc_name = gmod::id3v2_text_encoding_name_lookup(&Value::Int(enc_id))
                .map(|v| v.to_string_bytes())
                .unwrap_or_else(|_| b"ISO-8859-1".to_vec());
            let desc_conv = php_trim_default(&gextra::iconv_fallback(
                &enc_name,
                &id3v2_encoding,
                &desc_empty,
            ));
            let val_raw = slice_bytes(&data, tpos + term.len(), None);
            let val_clean = gmod::id3v2_remove_string_terminator(&vb(&val_raw), &vb(&term))
                .map(|v| v.to_string_bytes())
                .unwrap_or(val_raw);

            frame.insert(k("description"), vb(&desc_conv));
            frame.insert(k("encodingid"), Value::Int(enc_id));
            frame.insert(k("encoding"), vb(&enc_name));
            frame.insert(k("data"), vb(&val_clean));

            if let Some(ref sn) = short_name
                && !is_php_empty(&vb(&val_clean))
            {
                let sn_bytes = sn.to_string_bytes();
                let converted = php_trim_default(&gextra::iconv_fallback(
                    &enc_name,
                    &id3v2_encoding,
                    &val_clean,
                ));
                let v2_sub = arr_ensure_sub(&mut g.info, "id3v2");
                let comm = arr_ensure_sub(v2_sub, "comments");
                let sn_key = ks(&sn_bytes);
                if !matches!(comm.get(&sn_key), Some(Value::Array(_))) {
                    comm.insert(sn_key.clone(), Value::Array(PhpArray::new()));
                }
                if let Some(Value::Array(bucket)) = comm.get_mut(&sn_key) {
                    let ckey = if !is_php_empty(&vb(&desc_conv)) {
                        Key::from_bytes(desc_conv)
                    } else {
                        Key::Int(bucket.iter().count() as i64)
                    };
                    if bucket.get(&ckey).is_none() {
                        bucket.insert(ckey, vb(&converted));
                    } else {
                        arr_push(bucket, vb(&converted));
                    }
                }
            }
        } else if frame_name.first() == Some(&b'T') {
            let enc_id = i64::from(data.first().copied().unwrap_or(0));
            if (majorversion <= 3 && enc_id > 1) || (majorversion == 4 && enc_id > 3) {
                g.warning(format!("Invalid text encoding byte ({enc_id}) in frame \"{frame_name_str}\" - defaulting to ISO-8859-1 encoding").as_bytes());
            }
            let term = gmod::id3v2_text_encoding_terminator_lookup(&Value::Int(enc_id))
                .map(|v| v.to_string_bytes())
                .unwrap_or_else(|_| b"\x00".to_vec());
            let raw_body = slice_bytes(&data, 1, None);
            let clean_body = gmod::id3v2_remove_string_terminator(&vb(&raw_body), &vb(&term))
                .map(|v| v.to_string_bytes())
                .unwrap_or(raw_body);
            let enc_name = gmod::id3v2_text_encoding_name_lookup(&Value::Int(enc_id))
                .map(|v| v.to_string_bytes())
                .unwrap_or_else(|_| b"ISO-8859-1".to_vec());

            frame.insert(k("data"), vb(&clean_body));
            frame.insert(k("encodingid"), Value::Int(enc_id));
            frame.insert(k("encoding"), vb(&enc_name));

            if let Some(ref sn) = short_name
                && !is_php_empty(&vb(&clean_body))
            {
                let wordsize: usize = match enc_name.as_slice() {
                    b"UTF-16" | b"UTF-16BE" | b"UTF-16LE" => 2,
                    _ => 1,
                };
                let nul_word = vec![0u8; wordsize];
                let mut elements: Vec<Vec<u8>> = Vec::new();
                let mut start = 0usize;
                let mut i = 0usize;
                while i < clean_body.len() {
                    if slice_bytes(&clean_body, i, Some(wordsize)) == nul_word {
                        elements.push(clean_body[start..i].to_vec());
                        start = i + wordsize;
                    }
                    i += wordsize;
                }
                elements.push(slice_bytes(
                    &clean_body,
                    start,
                    Some(i.saturating_sub(start)),
                ));
                let sn_bytes = sn.to_string_bytes();
                for el in elements {
                    let conv = gextra::iconv_fallback(&enc_name, &id3v2_encoding, &el);
                    if !is_php_empty(&vb(&conv)) {
                        let v2_sub = arr_ensure_sub(&mut g.info, "id3v2");
                        let comm = arr_ensure_sub(v2_sub, "comments");
                        let sn_key = ks(&sn_bytes);
                        if !matches!(comm.get(&sn_key), Some(Value::Array(_))) {
                            comm.insert(sn_key.clone(), Value::Array(PhpArray::new()));
                        }
                        if let Some(Value::Array(bucket)) = comm.get_mut(&sn_key) {
                            arr_push(bucket, vb(&conv));
                        }
                    }
                }
            }
        } else if (majorversion >= 3 && frame_name == b"WXXX")
            || (majorversion == 2 && frame_name == b"WXX")
        {
            let enc_id = i64::from(data.first().copied().unwrap_or(0));
            let mut term = gmod::id3v2_text_encoding_terminator_lookup(&Value::Int(enc_id))
                .map(|v| v.to_string_bytes())
                .unwrap_or_else(|_| b"\x00".to_vec());
            if (majorversion <= 3 && enc_id > 1) || (majorversion == 4 && enc_id > 3) {
                g.warning(format!("Invalid text encoding byte ({enc_id}) in frame \"{frame_name_str}\" - defaulting to ISO-8859-1 encoding").as_bytes());
                term = b"\x00".to_vec();
            }
            let mut tpos = find_bytes(&data, &term, 1).unwrap_or(0);
            if data.get(tpos + term.len()) == Some(&0u8) {
                tpos += 1;
            }
            let enc_name = gmod::id3v2_text_encoding_name_lookup(&Value::Int(enc_id))
                .map(|v| v.to_string_bytes())
                .unwrap_or_else(|_| b"ISO-8859-1".to_vec());
            let raw_desc = slice_bytes(&data, 1, Some(tpos.saturating_sub(1)));
            let url = slice_bytes(&data, tpos + term.len(), None);
            let desc1 = gmod::id3v2_remove_string_terminator(&vb(&raw_desc), &vb(&term))
                .map(|v| v.to_string_bytes())
                .unwrap_or(raw_desc);
            let desc2 = gmod::id3v2_make_utf16_empty_string_empty(&vb(&desc1)).to_string_bytes();

            frame.insert(k("encodingid"), Value::Int(enc_id));
            frame.insert(k("encoding"), vb(&enc_name));
            frame.insert(k("description"), vb(&desc2));
            frame.insert(k("url"), vb(&url));

            if let Some(ref sn) = short_name
                && !is_php_empty(&vb(&url))
            {
                let conv = gextra::iconv_fallback(b"ISO-8859-1", &id3v2_encoding, &url);
                let v2_sub = arr_ensure_sub(&mut g.info, "id3v2");
                let comm = arr_ensure_sub(v2_sub, "comments");
                let sn_key = ks(&sn.to_string_bytes());
                if !matches!(comm.get(&sn_key), Some(Value::Array(_))) {
                    comm.insert(sn_key.clone(), Value::Array(PhpArray::new()));
                }
                if let Some(Value::Array(bucket)) = comm.get_mut(&sn_key) {
                    arr_push(bucket, vb(&conv));
                }
            }
            frame.remove(&k("data"));
        } else if frame_name.first() == Some(&b'W') {
            let url = php_trim_default(&data);
            frame.insert(k("url"), vb(&url));
            if let Some(ref sn) = short_name
                && !is_php_empty(&vb(&url))
            {
                let conv = gextra::iconv_fallback(b"ISO-8859-1", &id3v2_encoding, &url);
                let v2_sub = arr_ensure_sub(&mut g.info, "id3v2");
                let comm = arr_ensure_sub(v2_sub, "comments");
                let sn_key = ks(&sn.to_string_bytes());
                if !matches!(comm.get(&sn_key), Some(Value::Array(_))) {
                    comm.insert(sn_key.clone(), Value::Array(PhpArray::new()));
                }
                if let Some(Value::Array(bucket)) = comm.get_mut(&sn_key) {
                    arr_push(bucket, vb(&conv));
                }
            }
            frame.remove(&k("data"));
        } else if (majorversion >= 3 && frame_name == b"USLT")
            || (majorversion == 2 && frame_name == b"ULT")
        {
            let enc_id = i64::from(data.first().copied().unwrap_or(0));
            let mut term = gmod::id3v2_text_encoding_terminator_lookup(&Value::Int(enc_id))
                .map(|v| v.to_string_bytes())
                .unwrap_or_else(|_| b"\x00".to_vec());
            if (majorversion <= 3 && enc_id > 1) || (majorversion == 4 && enc_id > 3) {
                g.warning(format!("Invalid text encoding byte ({enc_id}) in frame \"{frame_name_str}\" - defaulting to ISO-8859-1 encoding").as_bytes());
                term = b"\x00".to_vec();
            }
            if data.len() >= 4 + term.len() {
                let lang = slice_bytes(&data, 1, Some(3));
                let mut tpos = find_bytes(&data, &term, 4).unwrap_or(0);
                if data.get(tpos + term.len()) == Some(&0u8) {
                    tpos += 1;
                }
                let raw_desc = slice_bytes(&data, 4, Some(tpos.saturating_sub(4)));
                let desc =
                    gmod::id3v2_make_utf16_empty_string_empty(&vb(&raw_desc)).to_string_bytes();
                let lyrics_raw = slice_bytes(&data, tpos + term.len(), None);
                let lyrics = gmod::id3v2_remove_string_terminator(&vb(&lyrics_raw), &vb(&term))
                    .map(|v| v.to_string_bytes())
                    .unwrap_or(lyrics_raw);
                let enc_name = gmod::id3v2_text_encoding_name_lookup(&Value::Int(enc_id))
                    .map(|v| v.to_string_bytes())
                    .unwrap_or_else(|_| b"ISO-8859-1".to_vec());
                let lang_name =
                    gmod::id3v2_language_lookup(&vb(&lang), &Value::Bool(false)).unwrap_or(vs(""));

                frame.insert(k("description"), vb(&desc));
                frame.insert(k("encodingid"), Value::Int(enc_id));
                frame.insert(k("encoding"), vb(&enc_name));
                frame.insert(k("language"), vb(&lang));
                frame.insert(k("languagename"), lang_name);
                if let Some(ref sn) = short_name
                    && !is_php_empty(&vb(&lyrics))
                {
                    let conv = gextra::iconv_fallback(&enc_name, &id3v2_encoding, &lyrics);
                    let v2_sub = arr_ensure_sub(&mut g.info, "id3v2");
                    let comm = arr_ensure_sub(v2_sub, "comments");
                    let sn_key = ks(&sn.to_string_bytes());
                    if !matches!(comm.get(&sn_key), Some(Value::Array(_))) {
                        comm.insert(sn_key.clone(), Value::Array(PhpArray::new()));
                    }
                    if let Some(Value::Array(bucket)) = comm.get_mut(&sn_key) {
                        arr_push(bucket, vb(&conv));
                    }
                }
            } else {
                g.warning(
                    format!("Invalid data in frame \"{frame_name_str}\" at offset {dataoffset}")
                        .as_bytes(),
                );
            }
            frame.remove(&k("data"));
        } else if (majorversion >= 3 && frame_name == b"COMM")
            || (majorversion == 2 && frame_name == b"COM")
        {
            if data.len() < 5 {
                g.warning(
                    format!("Invalid data (too short) for \"{frame_name_str}\" frame at offset {dataoffset}")
                        .as_bytes(),
                );
            } else {
                let enc_id = i64::from(data[0]);
                let mut term = gmod::id3v2_text_encoding_terminator_lookup(&Value::Int(enc_id))
                    .map(|v| v.to_string_bytes())
                    .unwrap_or_else(|_| b"\x00".to_vec());
                if (majorversion <= 3 && enc_id > 1) || (majorversion == 4 && enc_id > 3) {
                    g.warning(format!("Invalid text encoding byte ({enc_id}) in frame \"{frame_name_str}\" - defaulting to ISO-8859-1 encoding").as_bytes());
                    term = b"\x00".to_vec();
                }
                let lang = slice_bytes(&data, 1, Some(3));
                let mut tpos = find_bytes(&data, &term, 4).unwrap_or(0);
                if data.get(tpos + term.len()) == Some(&0u8) {
                    tpos += 1;
                }
                let raw_desc = slice_bytes(&data, 4, Some(tpos.saturating_sub(4)));
                let desc =
                    gmod::id3v2_make_utf16_empty_string_empty(&vb(&raw_desc)).to_string_bytes();
                let text_raw = slice_bytes(&data, tpos + term.len(), None);
                let text = gmod::id3v2_remove_string_terminator(&vb(&text_raw), &vb(&term))
                    .map(|v| v.to_string_bytes())
                    .unwrap_or(text_raw);
                let enc_name = gmod::id3v2_text_encoding_name_lookup(&Value::Int(enc_id))
                    .map(|v| v.to_string_bytes())
                    .unwrap_or_else(|_| b"ISO-8859-1".to_vec());
                let lang_name =
                    gmod::id3v2_language_lookup(&vb(&lang), &Value::Bool(false)).unwrap_or(vs(""));

                frame.insert(k("description"), vb(&desc));
                frame.insert(k("encodingid"), Value::Int(enc_id));
                frame.insert(k("encoding"), vb(&enc_name));
                frame.insert(k("language"), vb(&lang));
                frame.insert(k("languagename"), lang_name);
                frame.insert(k("data"), vb(&text));

                if let Some(ref sn) = short_name
                    && !is_php_empty(&vb(&text))
                {
                    let conv = gextra::iconv_fallback(&enc_name, &id3v2_encoding, &text);
                    let v2_sub = arr_ensure_sub(&mut g.info, "id3v2");
                    let comm = arr_ensure_sub(v2_sub, "comments");
                    let sn_key = ks(&sn.to_string_bytes());
                    if !matches!(comm.get(&sn_key), Some(Value::Array(_))) {
                        comm.insert(sn_key.clone(), Value::Array(PhpArray::new()));
                    }
                    if let Some(Value::Array(bucket)) = comm.get_mut(&sn_key) {
                        let ckey = if !is_php_empty(&vb(&desc)) {
                            Key::from_bytes(desc)
                        } else {
                            Key::Int(bucket.iter().count() as i64)
                        };
                        if bucket.get(&ckey).is_none() {
                            bucket.insert(ckey, vb(&conv));
                        } else {
                            arr_push(bucket, vb(&conv));
                        }
                    }
                }
            }
        } else if (majorversion >= 3 && frame_name == b"PCNT")
            || (majorversion == 2 && frame_name == b"CNT")
        {
            let cnt = glib::big_endian2int(&vb(&data), &Value::Bool(false), &Value::Bool(false))
                .unwrap_or(Value::Int(0));
            frame.insert(k("data"), cnt);
        } else if (majorversion >= 3 && frame_name == b"POPM")
            || (majorversion == 2 && frame_name == b"POP")
        {
            let tpos = find_bytes(&data, b"\x00", 0).unwrap_or(0);
            let email = slice_bytes(&data, 0, Some(tpos));
            let email = if email == b"\x00" { Vec::new() } else { email };
            let rating = i64::from(data.get(tpos + 1).copied().unwrap_or(0));
            let counter = glib::big_endian2int(
                &vb(&slice_bytes(&data, tpos + 2, None)),
                &Value::Bool(false),
                &Value::Bool(false),
            )
            .unwrap_or(Value::Int(0));
            frame.insert(k("counter"), counter);
            frame.insert(k("email"), vb(&email));
            frame.insert(k("rating"), Value::Int(rating));
            frame.remove(&k("data"));
        } else if majorversion >= 3 && frame_name == b"PRIV" {
            let tpos = find_bytes(&data, b"\x00", 0).unwrap_or(0);
            let owner = slice_bytes(&data, 0, Some(tpos));
            let owner = if owner == b"\x00" { Vec::new() } else { owner };
            frame.insert(k("ownerid"), vb(&owner));
            frame.insert(k("data"), vb(&slice_bytes(&data, tpos + 1, None)));
        } else if majorversion >= 3 && frame_name == b"RGAD" {
            let peak = glib::big_endian2float(&vb(&slice_bytes(&data, 0, Some(4))))
                .unwrap_or(Value::Float(0.0));
            frame.insert(k("peakamplitude"), peak.clone());
            let mut raw = PhpArray::new();
            let mut off = 4usize;
            for scope in ["track", "album"] {
                let word = glib::big_endian2int(
                    &vb(&slice_bytes(&data, off, Some(2))),
                    &Value::Bool(false),
                    &Value::Bool(false),
                )
                .map(|v| val_as_i64(&v))
                .unwrap_or(0);
                off += 2;
                let mut r = PhpArray::new();
                let nm = (word & 0xE000) >> 13;
                let orig = (word & 0x1C00) >> 10;
                let sign = (word & 0x0200) >> 9;
                let adj = word & 0x0100; // matches pinned PHP line 1973!
                r.insert(k("name"), Value::Int(nm));
                r.insert(k("originator"), Value::Int(orig));
                r.insert(k("signbit"), Value::Int(sign));
                r.insert(k("adjustment"), Value::Int(adj));
                raw.insert(k(scope), Value::Array(r));
            }
            frame.insert(k("raw"), Value::Array(raw.clone()));
            for scope in ["track", "album"] {
                if let Some(Value::Array(r)) = raw.get(&k(scope)) {
                    let nm_v = r.get(&k("name")).cloned().unwrap_or(Value::Int(0));
                    let orig_v = r.get(&k("originator")).cloned().unwrap_or(Value::Int(0));
                    let sign_v = r.get(&k("signbit")).cloned().unwrap_or(Value::Int(0));
                    let adj_v = r.get(&k("adjustment")).cloned().unwrap_or(Value::Int(0));
                    let mut parsed_s = PhpArray::new();
                    let nm_s = glib::rgad_name_lookup(&nm_v).unwrap_or_default();
                    let orig_s = glib::rgad_originator_lookup(&orig_v).unwrap_or_default();
                    let adj_f = glib::rgad_adjustment_lookup(&adj_v, &sign_v);
                    parsed_s.insert(k("name"), vb(&nm_s));
                    parsed_s.insert(k("originator"), vb(&orig_s));
                    parsed_s.insert(k("adjustment"), adj_f.clone());
                    frame.insert(k(scope), Value::Array(parsed_s));

                    let rg = arr_ensure_sub(&mut g.info, "replay_gain");
                    let sub = arr_ensure_sub(rg, scope);
                    if scope == "track" {
                        sub.insert(k("peak"), peak.clone());
                    }
                    sub.insert(k("originator"), vb(&orig_s));
                    sub.insert(k("adjustment"), adj_f);
                }
            }
            frame.remove(&k("data"));
        }

        true
    }

    /// `getid3_id3v2::DeUnsynchronise( $data )`
    pub fn de_unsynchronise(&self, data: &[u8]) -> Vec<u8> {
        replace_bytes(data, b"\xFF\x00", b"\xFF")
    }
}

fn replace_bytes(data: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if i + from.len() <= data.len() && &data[i..i + from.len()] == from {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    out
}

fn replace_ascii_case_insensitive(data: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if i + from.len() <= data.len() && data[i..i + from.len()].eq_ignore_ascii_case(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    out
}
