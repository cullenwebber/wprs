//! wp-admin/includes/class-pclzip.php: the path helpers, option names and the
//! error/option bookkeeping of the `PclZip` class that need no archive on disk.
use crate::getid3_lib::Thrown;
use wprs_php::{Key, PhpArray, Value};

type R<T> = Result<T, Thrown>;

fn s(bytes: &[u8]) -> Value {
    Value::String(bytes.to_vec())
}

fn string_arg(builtin: &str, position: usize, name: &str, v: &Value) -> R<Vec<u8>> {
    match v {
        Value::Array(_) => Err(Thrown {
            class: "TypeError",
            message: format!(
                "{builtin}(): Argument #{position} (${name}) must be of type string, array given"
            ),
        }),
        other => Ok(other.to_string_bytes()),
    }
}

fn split_slash(bytes: &[u8]) -> Vec<Vec<u8>> {
    bytes.split(|b| *b == b'/').map(<[u8]>::to_vec).collect()
}

/// `PclZipUtilPathReduction( $p_dir )`.
pub fn path_reduction(dir: &Value) -> R<Value> {
    let dir_bytes = string_arg("explode", 2, "string", dir)?;
    let mut result: Vec<u8> = Vec::new();
    if !dir.loose_eq(&s(b"")) {
        let list = split_slash(&dir_bytes);
        let size = list.len();
        let mut skip = 0usize;
        for i in (0..size).rev() {
            let part = &list[i];
            if part == b"." {
            } else if part == b".." {
                skip += 1;
            } else if part.is_empty() {
                if i == 0 {
                    let mut r = b"/".to_vec();
                    r.extend_from_slice(&result);
                    result = r;
                    if skip > 0 {
                        result = dir_bytes.clone();
                        skip = 0;
                    }
                } else if i == size - 1 {
                    result = part.clone();
                }
            } else if skip > 0 {
                skip -= 1;
            } else {
                let mut r = part.clone();
                if i != size - 1 {
                    r.push(b'/');
                    r.extend_from_slice(&result);
                }
                result = r;
            }
        }
        while skip > 0 {
            let mut r = b"../".to_vec();
            r.extend_from_slice(&result);
            result = r;
            skip -= 1;
        }
    }
    Ok(Value::String(result))
}

/// `PclZipUtilPathInclusion( $p_dir, $p_path )`.
pub fn path_inclusion(dir: &Value, path: &Value) -> R<Value> {
    let mut dir_b = string_arg("strlen", 1, "string", dir)?;
    let mut path_b = string_arg("strlen", 1, "string", path)?;
    let cwd = || {
        std::env::current_dir()
            .map(|p| {
                #[cfg(windows)]
                {
                    wprs_php::os_str_to_bytes(p.as_os_str())
                        .into_iter()
                        .map(|b| if b == b'\\' { b'/' } else { b })
                        .collect::<Vec<u8>>()
                }
                #[cfg(not(windows))]
                {
                    wprs_php::os_str_to_bytes(p.as_os_str())
                }
            })
            .unwrap_or_default()
    };
    let expand = |b: &mut Vec<u8>| {
        if b == b"." || b.starts_with(b"./") {
            let mut out = cwd();
            out.push(b'/');
            out.extend_from_slice(&b[1.min(b.len())..]);
            *b = out;
        }
    };
    expand(&mut dir_b);
    expand(&mut path_b);
    let list_dir = split_slash(&dir_b);
    let list_path = split_slash(&path_b);
    let (mut i, mut j) = (0usize, 0usize);
    let mut result = 1i64;
    while i < list_dir.len() && j < list_path.len() && result != 0 {
        if list_dir[i].is_empty() {
            i += 1;
            continue;
        }
        if list_path[j].is_empty() {
            j += 1;
            continue;
        }
        if !s(&list_dir[i]).loose_eq(&s(&list_path[j])) {
            result = 0;
        }
        i += 1;
        j += 1;
    }
    if result != 0 {
        while j < list_path.len() && list_path[j].is_empty() {
            j += 1;
        }
        while i < list_dir.len() && list_dir[i].is_empty() {
            i += 1;
        }
        if i >= list_dir.len() && j >= list_path.len() {
            result = 2;
        } else if i < list_dir.len() {
            result = 0;
        }
    }
    Ok(Value::Int(result))
}

/// `PclZipUtilTranslateWinPath( $p_path, $p_remove_disk_letter )`: only Windows changes it.
pub fn translate_win_path(path: &Value) -> Value {
    path.clone()
}

/// The `PCLZIP_OPT_*`, `PCLZIP_CB_*` and `PCLZIP_ATT_*` constants in definition order.
const OPTION_CONSTANTS: [(&str, i64); 34] = [
    ("PCLZIP_OPT_PATH", 77001),
    ("PCLZIP_OPT_ADD_PATH", 77002),
    ("PCLZIP_OPT_REMOVE_PATH", 77003),
    ("PCLZIP_OPT_REMOVE_ALL_PATH", 77004),
    ("PCLZIP_OPT_SET_CHMOD", 77005),
    ("PCLZIP_OPT_EXTRACT_AS_STRING", 77006),
    ("PCLZIP_OPT_NO_COMPRESSION", 77007),
    ("PCLZIP_OPT_BY_NAME", 77008),
    ("PCLZIP_OPT_BY_INDEX", 77009),
    ("PCLZIP_OPT_BY_EREG", 77010),
    ("PCLZIP_OPT_BY_PREG", 77011),
    ("PCLZIP_OPT_COMMENT", 77012),
    ("PCLZIP_OPT_ADD_COMMENT", 77013),
    ("PCLZIP_OPT_PREPEND_COMMENT", 77014),
    ("PCLZIP_OPT_EXTRACT_IN_OUTPUT", 77015),
    ("PCLZIP_OPT_REPLACE_NEWER", 77016),
    ("PCLZIP_OPT_STOP_ON_ERROR", 77017),
    ("PCLZIP_OPT_EXTRACT_DIR_RESTRICTION", 77019),
    ("PCLZIP_OPT_TEMP_FILE_THRESHOLD", 77020),
    ("PCLZIP_OPT_ADD_TEMP_FILE_THRESHOLD", 77020),
    ("PCLZIP_OPT_TEMP_FILE_ON", 77021),
    ("PCLZIP_OPT_ADD_TEMP_FILE_ON", 77021),
    ("PCLZIP_OPT_TEMP_FILE_OFF", 77022),
    ("PCLZIP_OPT_ADD_TEMP_FILE_OFF", 77022),
    ("PCLZIP_ATT_FILE_NAME", 79001),
    ("PCLZIP_ATT_FILE_NEW_SHORT_NAME", 79002),
    ("PCLZIP_ATT_FILE_NEW_FULL_NAME", 79003),
    ("PCLZIP_ATT_FILE_MTIME", 79004),
    ("PCLZIP_ATT_FILE_CONTENT", 79005),
    ("PCLZIP_ATT_FILE_COMMENT", 79006),
    ("PCLZIP_CB_PRE_EXTRACT", 78001),
    ("PCLZIP_CB_POST_EXTRACT", 78002),
    ("PCLZIP_CB_PRE_ADD", 78003),
    ("PCLZIP_CB_POST_ADD", 78004),
];

/// `PclZipUtilOptionText( $p_option )`.
pub fn option_text(option: &Value) -> R<Value> {
    for (name, value) in OPTION_CONSTANTS.iter() {
        if Value::Int(*value).loose_eq(option) {
            return Ok(s(name.as_bytes()));
        }
    }
    Ok(s(b"Unknown"))
}

/// A `PclZip` object.
#[derive(Debug, Clone)]
pub struct PclZip {
    pub zipname: Value,
    pub zip_fd: Value,
    pub error_code: Value,
    pub error_string: Value,
    pub magic_quotes_status: Value,
    /// `ini_get( 'memory_limit' )`.
    pub memory_limit: Vec<u8>,
}

fn key(name: &str) -> Key {
    Key::String(name.as_bytes().to_vec())
}

const ERROR_NAMES: [(i64, &str); 22] = [
    (0, "PCLZIP_ERR_NO_ERROR"),
    (-1, "PCLZIP_ERR_WRITE_OPEN_FAIL"),
    (-2, "PCLZIP_ERR_READ_OPEN_FAIL"),
    (-3, "PCLZIP_ERR_INVALID_PARAMETER"),
    (-4, "PCLZIP_ERR_MISSING_FILE"),
    (-5, "PCLZIP_ERR_FILENAME_TOO_LONG"),
    (-6, "PCLZIP_ERR_INVALID_ZIP"),
    (-7, "PCLZIP_ERR_BAD_EXTRACTED_FILE"),
    (-8, "PCLZIP_ERR_DIR_CREATE_FAIL"),
    (-9, "PCLZIP_ERR_BAD_EXTENSION"),
    (-10, "PCLZIP_ERR_BAD_FORMAT"),
    (-11, "PCLZIP_ERR_DELETE_FILE_FAIL"),
    (-12, "PCLZIP_ERR_RENAME_FILE_FAIL"),
    (-13, "PCLZIP_ERR_BAD_CHECKSUM"),
    (-14, "PCLZIP_ERR_INVALID_ARCHIVE_ZIP"),
    (-15, "PCLZIP_ERR_MISSING_OPTION_VALUE"),
    (-16, "PCLZIP_ERR_INVALID_OPTION_VALUE"),
    (-18, "PCLZIP_ERR_UNSUPPORTED_COMPRESSION"),
    (-19, "PCLZIP_ERR_UNSUPPORTED_ENCRYPTION"),
    (-20, "PCLZIP_ERR_INVALID_ATTRIBUTE_VALUE"),
    (-21, "PCLZIP_ERR_DIRECTORY_RESTRICTION"),
    (0, ""),
];

fn php_dirname(path: &[u8]) -> Vec<u8> {
    if path.is_empty() {
        return Vec::new();
    }
    let mut end = path.len();
    while end > 0 && path[end - 1] == b'/' {
        end -= 1;
    }
    if end == 0 {
        return b"/".to_vec();
    }
    while end > 0 && path[end - 1] != b'/' {
        end -= 1;
    }
    if end == 0 {
        return b".".to_vec();
    }
    while end > 0 && path[end - 1] == b'/' {
        end -= 1;
    }
    if end == 0 {
        return b"/".to_vec();
    }
    path[..end].to_vec()
}

fn php_basename(path: &[u8]) -> Vec<u8> {
    let mut end = path.len();
    while end > 0 && path[end - 1] == b'/' {
        end -= 1;
    }
    let trimmed = &path[..end];
    match trimmed.iter().rposition(|b| *b == b'/') {
        Some(p) => trimmed[p + 1..].to_vec(),
        None => trimmed.to_vec(),
    }
}

fn array_get(array: &PhpArray, name: &str) -> Value {
    array.get(&key(name)).cloned().unwrap_or(Value::Null)
}

fn int_key(array: &PhpArray, id: i64) -> Option<Value> {
    array
        .get(&Key::Int(id))
        .cloned()
        .filter(|v| !matches!(v, Value::Null))
}

impl PclZip {
    /// `new PclZip( $p_zipname )`.
    pub fn new(zipname: &Value) -> Self {
        Self {
            zipname: zipname.clone(),
            zip_fd: Value::Int(0),
            error_code: Value::Int(1),
            error_string: s(b""),
            magic_quotes_status: Value::Int(-1),
            memory_limit: b"128M".to_vec(),
        }
    }

    /// `__construct( $p_zipname )` / `PclZip( $p_zipname )` on an existing object.
    pub fn construct(&mut self, zipname: &Value) {
        self.zipname = zipname.clone();
        self.zip_fd = Value::Int(0);
        self.magic_quotes_status = Value::Int(-1);
    }

    /// The properties in declaration order.
    pub fn properties(&self) -> PhpArray {
        let mut out = PhpArray::new();
        out.insert(key("zipname"), self.zipname.clone());
        out.insert(key("zip_fd"), self.zip_fd.clone());
        out.insert(key("error_code"), self.error_code.clone());
        out.insert(key("error_string"), self.error_string.clone());
        out.insert(key("magic_quotes_status"), self.magic_quotes_status.clone());
        out
    }

    pub fn error_code(&self) -> Value {
        self.error_code.clone()
    }

    /// `errorName( $p_with_code )`.
    pub fn error_name(&self, with_code: &Value) -> Value {
        let offset = match &self.error_code {
            Value::Int(i) => Some(*i),
            Value::Bool(b) => Some(i64::from(*b)),
            Value::Float(f) => Some(*f as i64),
            Value::String(_) => match Key::from_bytes(self.error_code.to_string_bytes()) {
                Key::Int(i) => Some(i),
                Key::String(_) => None,
            },
            _ => None,
        };
        let name = offset
            .and_then(|code| ERROR_NAMES[..21].iter().find(|(c, _)| *c == code))
            .map_or("NoName", |(_, n)| *n);
        if with_code.to_bool() {
            let mut out = name.as_bytes().to_vec();
            out.extend_from_slice(b" (");
            out.extend_from_slice(&self.error_code.to_string_bytes());
            out.push(b')');
            return Value::String(out);
        }
        s(name.as_bytes())
    }

    /// `errorInfo( $p_full )`.
    pub fn error_info(&self, full: &Value) -> Value {
        if full.to_bool() {
            let mut out = self.error_name(&Value::Bool(true)).to_string_bytes();
            out.extend_from_slice(b" : ");
            out.extend_from_slice(&self.error_string.to_string_bytes());
            return Value::String(out);
        }
        let mut out = self.error_string.to_string_bytes();
        out.extend_from_slice(b" [code ");
        out.extend_from_slice(&self.error_code.to_string_bytes());
        out.push(b']');
        Value::String(out)
    }

    /// `privErrorLog( $p_error_code, $p_error_string )`.
    pub fn error_log(&mut self, code: &Value, string: &Value) {
        self.error_code = code.clone();
        self.error_string = string.clone();
    }

    /// `privErrorReset()`.
    pub fn error_reset(&mut self) {
        self.error_code = Value::Int(0);
        self.error_string = s(b"");
    }

    /// `privConvertHeader2FileInfo( $p_header, &$p_info )`: the updated `$p_info`.
    pub fn convert_header2file_info(&self, header: &Value, info: &Value) -> R<Value> {
        let header = match header {
            Value::Array(a) => a.clone(),
            _ => PhpArray::new(),
        };
        let mut out = match info {
            Value::Array(a) => a.clone(),
            _ => PhpArray::new(),
        };
        out.insert(
            key("filename"),
            path_reduction(&array_get(&header, "filename"))?,
        );
        out.insert(
            key("stored_filename"),
            path_reduction(&array_get(&header, "stored_filename"))?,
        );
        for name in ["size", "compressed_size", "mtime", "comment"] {
            out.insert(key(name), array_get(&header, name));
        }
        let external = array_get(&header, "external").to_int();
        out.insert(key("folder"), Value::Bool(external & 0x10 == 0x10));
        for name in ["index", "status", "crc"] {
            out.insert(key(name), array_get(&header, name));
        }
        Ok(Value::Array(out))
    }

    /// `privOptionDefaultThreshold( &$p_options )`: the updated options.
    pub fn option_default_threshold(&self, options: &Value) -> Value {
        let mut options = match options {
            Value::Array(a) => a.clone(),
            _ => PhpArray::new(),
        };
        if int_key(&options, 77020).is_some() || int_key(&options, 77022).is_some() {
            return Value::Array(options);
        }
        let limit: Vec<u8> = {
            let t = &self.memory_limit;
            let strip = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
            let start = t.iter().position(|c| !strip(c)).unwrap_or(t.len());
            let end = t.iter().rposition(|c| !strip(c)).map_or(start, |i| i + 1);
            t[start..end].to_vec()
        };
        let mut limit_int = Value::String(limit.clone()).to_int();
        match limit.last().map(u8::to_ascii_lowercase) {
            Some(b'g') => limit_int = limit_int.wrapping_mul(1_073_741_824),
            Some(b'm') => limit_int = limit_int.wrapping_mul(1_048_576),
            Some(b'k') => limit_int = limit_int.wrapping_mul(1024),
            _ => {}
        }
        let threshold = (limit_int as f64 * 0.47).floor();
        if threshold >= 1_048_576.0 {
            options.insert(Key::Int(77020), Value::Float(threshold));
        } else {
            options.remove(&Key::Int(77020));
        }
        Value::Array(options)
    }

    /// `privCalculateStoredFilename( &$p_filedescr, &$p_options )`: the updated descriptor.
    pub fn calculate_stored_filename(&self, filedescr: &Value, options: &Value) -> R<Value> {
        let mut descr = match filedescr {
            Value::Array(a) => a.clone(),
            _ => PhpArray::new(),
        };
        let options = match options {
            Value::Array(a) => a.clone(),
            _ => PhpArray::new(),
        };
        let filename = array_get(&descr, "filename");
        let add_dir = int_key(&options, 77002).unwrap_or_else(|| s(b""));
        let mut remove_dir = int_key(&options, 77003).unwrap_or_else(|| s(b""));
        let remove_all = int_key(&options, 77004).unwrap_or(Value::Int(0));
        let isset = |name: &str| !matches!(array_get(&descr, name), Value::Null);
        let stored: Value = if isset("new_full_name") {
            translate_win_path(&array_get(&descr, "new_full_name"))
        } else {
            let file_bytes = string_arg("pathinfo", 1, "path", &filename)?;
            let mut stored = if isset("new_short_name") {
                let dir = php_dirname(&file_bytes);
                let mut v = Vec::new();
                if !dir.is_empty() {
                    v.extend_from_slice(&dir);
                    v.push(b'/');
                }
                v.extend_from_slice(&array_get(&descr, "new_short_name").to_string_bytes());
                v
            } else {
                file_bytes.clone()
            };
            if remove_all.to_bool() {
                stored = php_basename(&file_bytes);
            } else if !remove_dir.loose_eq(&s(b"")) {
                let mut rd = remove_dir.to_string_bytes();
                if rd.last() != Some(&b'/') {
                    rd.push(b'/');
                }
                let fn_dot = file_bytes.starts_with(b"./");
                let rd_dot = rd.starts_with(b"./");
                if fn_dot || rd_dot {
                    if fn_dot && !rd_dot {
                        let mut v = b"./".to_vec();
                        v.extend_from_slice(&rd);
                        rd = v;
                    }
                    if !fn_dot && rd_dot {
                        rd = rd[2..].to_vec();
                    }
                }
                remove_dir = Value::String(rd.clone());
                let compare = path_inclusion(&remove_dir, &Value::String(stored.clone()))?.to_int();
                if compare > 0 {
                    if compare == 2 {
                        stored = Vec::new();
                    } else {
                        stored = stored[rd.len().min(stored.len())..].to_vec();
                    }
                }
            }
            let mut stored_value = translate_win_path(&Value::String(stored));
            if !add_dir.loose_eq(&s(b"")) {
                let mut dir = add_dir.to_string_bytes();
                if dir.last() != Some(&b'/') {
                    dir.push(b'/');
                }
                dir.extend_from_slice(&stored_value.to_string_bytes());
                stored_value = Value::String(dir);
            }
            stored_value
        };
        let reduced = path_reduction(&stored)?;
        descr.insert(key("stored_filename"), reduced);
        Ok(Value::Array(descr))
    }
}
