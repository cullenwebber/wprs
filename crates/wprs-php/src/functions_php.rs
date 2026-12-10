//! Context-free helpers from wp-includes/functions.php, WordPress 7.1.4,
//! proven by the golden suites named after each function.
use crate::functions::trim_default;
use crate::{Key, PhpArray, Value, absint};

/// `stream_get_wrappers()` on the pinned reference PHP build, which
/// includes the `sqlsrv` and `compress.zstd` extension wrappers.
const STREAM_WRAPPERS: &[&[u8]] = &[
    b"compress.zlib",
    b"compress.bzip2",
    b"php",
    b"file",
    b"glob",
    b"data",
    b"http",
    b"ftp",
    b"https",
    b"ftps",
    b"phar",
    b"sqlsrv",
    b"zip",
    b"compress.zstd",
];

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// is_serialized_string(): a trimmed `s:` value ending in `";`.
pub fn is_serialized_string(data: &[u8]) -> bool {
    let data = trim_default(data);
    data.len() >= 4
        && data[1] == b':'
        && data.ends_with(b";")
        && data[0] == b's'
        && data[data.len() - 2] == b'"'
}

/// bool_from_yn(): true only for `y` in either case.
pub fn bool_from_yn(yn: &[u8]) -> bool {
    yn.eq_ignore_ascii_case(b"y")
}

/// wp_is_stream(): the text before the first `://` names a registered
/// stream wrapper.
pub fn wp_is_stream(path: &[u8]) -> bool {
    find(path, b"://").is_some_and(|at| STREAM_WRAPPERS.contains(&&path[..at]))
}

/// wp_normalize_path(): backslashes become slashes, a run of slashes after
/// the first character collapses (`|(?<=.)/+|`, where `.` does not match a
/// newline), and a Windows drive letter is uppercased. A stream wrapper
/// prefix is kept as it is.
pub fn wp_normalize_path(path: &[u8]) -> Vec<u8> {
    let (wrapper, rest) = match find(path, b"://") {
        Some(at) if wp_is_stream(path) => (&path[..at + 3], &path[at + 3..]),
        _ => (&path[..0], path),
    };
    let slashed: Vec<u8> = rest
        .iter()
        .map(|&b| if b == b'\\' { b'/' } else { b })
        .collect();
    let mut out = Vec::with_capacity(slashed.len());
    let mut i = 0;
    while i < slashed.len() {
        let byte = slashed[i];
        // A match needs a non-newline byte just before the first slash.
        if byte == b'/' && i > 0 && slashed[i - 1] != b'\n' {
            out.push(b'/');
            while i < slashed.len() && slashed[i] == b'/' {
                i += 1;
            }
            continue;
        }
        out.push(byte);
        i += 1;
    }
    if out.get(1) == Some(&b':') {
        out[0] = out[0].to_ascii_uppercase();
    }
    let mut normalized = wrapper.to_vec();
    normalized.extend(out);
    normalized
}

/// path_is_absolute(). The source first accepts a stream path naming an
/// existing directory or file, and a path equal to its realpath(); on a
/// POSIX host the realpath case is always also caught by the leading `/`.
pub fn path_is_absolute(path: &[u8]) -> bool {
    if wp_is_stream(path) && stream_path_exists(path) {
        return true;
    }
    if path.is_empty() || path[0] == b'.' {
        return false;
    }
    if path.len() >= 3 && path[0].is_ascii_alphabetic() && path[1] == b':' && path[2] == b'\\' {
        return true;
    }
    path[0] == b'/' || path[0] == b'\\'
}

/// is_dir() || is_file() for a stream path. Only the `file://` wrapper
/// reaches the local filesystem; the others answer false.
fn stream_path_exists(path: &[u8]) -> bool {
    let Some(local) = path.strip_prefix(b"file://") else {
        return false;
    };
    let Ok(local) = std::str::from_utf8(local) else {
        return false;
    };
    if local.contains('\0') {
        return false;
    }
    // An empty `file://` path names the current directory.
    let local = if local.is_empty() { "." } else { local };
    std::fs::metadata(local).is_ok_and(|m| m.is_dir() || m.is_file())
}

/// path_join(): an absolute `$path` wins; otherwise `$base` without its
/// trailing slashes, a slash and `$path`.
pub fn path_join(base: &[u8], path: &[u8]) -> Vec<u8> {
    if path_is_absolute(path) {
        return path.to_vec();
    }
    let end = base.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
    let mut out = base[..end].to_vec();
    out.push(b'/');
    out.extend_from_slice(path);
    out
}

/// mb_substr( $text, -3, 3 ) on UTF-8: the last three characters, where an
/// invalid byte counts as one character.
fn last_three_chars(text: &[u8]) -> &[u8] {
    let mut starts = Vec::new();
    let mut i = 0;
    while i < text.len() {
        starts.push(i);
        let width = match text[i] {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        let valid = width > 1
            && i + width <= text.len()
            && std::str::from_utf8(&text[i..i + width]).is_ok();
        i += if valid { width } else { 1 };
    }
    let from = if starts.len() >= 3 {
        starts[starts.len() - 3]
    } else {
        0
    };
    &text[from..]
}

/// validate_file(): 0 valid, 1 directory traversal, 2 Windows drive path,
/// 3 not in the non-empty allow list.
pub fn validate_file(file: &[u8], allowed_files: &[Vec<u8>]) -> i32 {
    if file.is_empty() {
        return 0;
    }
    let file = wp_normalize_path(file);
    let allowed: Vec<Vec<u8>> = allowed_files.iter().map(|f| wp_normalize_path(f)).collect();
    if file == b"../" {
        return 1;
    }
    let mut traversals = 0;
    let mut i = 0;
    while let Some(at) = find(&file[i..], b"../") {
        traversals += 1;
        i += at + 3;
    }
    if traversals > 1 {
        return 1;
    }
    if traversals == 1 && last_three_chars(&file) != b"../" {
        return 1;
    }
    if !allowed.is_empty() && !allowed.contains(&file) {
        return 3;
    }
    if file.get(1) == Some(&b':') {
        return 2;
    }
    0
}

/// wp_is_uuid( $uuid, $version ): `version` is the integer value of a
/// numeric `$version` argument. A version other than 4 is refused (the
/// source also raises _doing_it_wrong there).
pub fn wp_is_uuid(uuid: &[u8], version: Option<i64>) -> bool {
    let groups: &[usize] = &[8, 4, 4, 4, 12];
    if version.is_some_and(|v| v != 4) {
        return false;
    }
    // `$` also matches before a final newline.
    let uuid = uuid.strip_suffix(b"\n").unwrap_or(uuid);
    let parts: Vec<&[u8]> = uuid.split(|&b| b == b'-').collect();
    let shaped = parts.len() == groups.len()
        && parts.iter().zip(groups).all(|(part, &len)| {
            part.len() == len && part.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
    shaped
        && (version.is_none()
            || (parts[2][0] == b'4' && matches!(parts[3][0], b'8' | b'9' | b'a' | b'b')))
}

/// get_status_header_desc(): the reason phrase for absint( $code ), or ''.
pub fn get_status_header_desc(code: &Value) -> &'static str {
    let Value::Int(code) = absint(code) else {
        return "";
    };
    match code {
        100 => "Continue",
        101 => "Switching Protocols",
        102 => "Processing",
        103 => "Early Hints",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        203 => "Non-Authoritative Information",
        204 => "No Content",
        205 => "Reset Content",
        206 => "Partial Content",
        207 => "Multi-Status",
        226 => "IM Used",
        300 => "Multiple Choices",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        305 => "Use Proxy",
        306 => "Reserved",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Request Entity Too Large",
        414 => "Request-URI Too Long",
        415 => "Unsupported Media Type",
        416 => "Requested Range Not Satisfiable",
        417 => "Expectation Failed",
        418 => "I'm a teapot",
        421 => "Misdirected Request",
        422 => "Unprocessable Entity",
        423 => "Locked",
        424 => "Failed Dependency",
        425 => "Too Early",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        506 => "Variant Also Negotiates",
        507 => "Insufficient Storage",
        510 => "Not Extended",
        511 => "Network Authentication Required",
        _ => "",
    }
}

/// wp_fuzzy_number_match( $expected, $actual, $precision ):
/// `abs( (float) $expected - (float) $actual ) <= $precision`.
pub fn wp_fuzzy_number_match(expected: &Value, actual: &Value, precision: &Value) -> bool {
    // A numeric precision compares as a float; NAN never matches.
    (expected.to_float() - actual.to_float()).abs() <= precision.to_float()
}

/// wp_is_heic_image_mime_type( $mime_type ): a strict in_array().
pub fn wp_is_heic_image_mime_type(mime_type: &[u8]) -> bool {
    matches!(
        mime_type,
        b"image/heic" | b"image/heif" | b"image/heic-sequence" | b"image/heif-sequence"
    )
}

/// human_readable_duration( $duration ) without a locale: false (None)
/// unless the trimmed duration is `ii:ss` or `HH:ii:ss`.
pub fn human_readable_duration(duration: &[u8]) -> Option<String> {
    // empty( $duration ): '' and '0'.
    if duration.is_empty() || duration == b"0" {
        return None;
    }
    let duration = trim_default(duration);
    let duration = duration.strip_prefix(b"-").unwrap_or(duration);
    let parts: Vec<&[u8]> = duration.split(|b| *b == b':').collect();
    // `[0-5]?[0-9]` and `[0-9]+`; the regex `$` would also accept one
    // final newline, but trim() already removed it.
    let digits = |s: &[u8], bounded: bool| {
        !s.is_empty()
            && s.iter().all(u8::is_ascii_digit)
            && (!bounded || s.len() == 1 || (s.len() == 2 && s[0] <= b'5'))
    };
    let (hour, minute, second) = match parts.as_slice() {
        [h, m, s] if digits(h, false) && digits(m, true) && digits(s, true) => (Some(*h), *m, *s),
        [m, s] if digits(m, true) && digits(s, true) => (None, *m, *s),
        _ => return None,
    };
    let unit = |value: &[u8], one: &str, many: &str| {
        // (int) saturates; _n() is singular only when (int) $number is 1.
        let n = Value::String(value.to_vec()).to_int();
        format!("{n} {}", if n == 1 { one } else { many })
    };
    let mut out = Vec::new();
    if let Some(hour) = hour {
        out.push(unit(hour, "hour", "hours"));
    }
    out.push(unit(minute, "minute", "minutes"));
    out.push(unit(second, "second", "seconds"));
    Some(out.join(", "))
}

/// A PHP array offset from a value: null is `''`, booleans and floats are
/// integers, and numeric strings are integer keys. Arrays and objects are
/// illegal offsets (None).
fn offset(value: &Value) -> Option<Key> {
    Some(match value {
        Value::Null => Key::String(Vec::new()),
        Value::Bool(_) | Value::Int(_) | Value::Float(_) => Key::Int(value.to_int()),
        Value::String(bytes) => Key::from_bytes(bytes.clone()),
        Value::Array(_) | Value::Object { .. } => return None,
    })
}

/// `$array[] = $value`: one past the largest integer key, or 0. These
/// arrays never lose keys, so the largest current key is PHP's
/// nNextFreeElement.
fn append(array: &mut PhpArray, value: Value) {
    let next = array
        .iter()
        .filter_map(|(k, _)| match k {
            Key::Int(n) => Some(*n),
            Key::String(_) => None,
        })
        .max()
        .map_or(Some(0), |n| n.checked_add(1));
    if let Some(next) = next {
        array.insert(Key::Int(next), value);
    }
}

/// isset( $array[ $key ] ).
fn isset<'a>(array: &'a PhpArray, key: &Key) -> Option<&'a Value> {
    array.get(key).filter(|v| !matches!(v, Value::Null))
}

/// `(string)` of a scalar (an array reads as an int here, not "Array").
pub fn strval(value: &Value) -> Vec<u8> {
    match value {
        Value::String(bytes) => bytes.clone(),
        Value::Float(f) => crate::storage::php_float_string(*f).into_bytes(),
        Value::Bool(false) | Value::Null => Vec::new(),
        other => other.to_int().to_string().into_bytes(),
    }
}

/// wp_parse_list( $input_list ): a string split on `[\s,]+` with empty
/// pieces dropped, or an array's scalar entries with their keys.
pub fn wp_parse_list(input_list: &Value) -> PhpArray {
    let mut out = PhpArray::new();
    if let Value::Array(array) = input_list {
        for (k, v) in array.iter() {
            if matches!(
                v,
                Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::String(_)
            ) {
                out.insert(k.clone(), v.clone());
            }
        }
        return out;
    }
    // PCRE \s without the u modifier: ASCII space, \t, \n, \v, \f, \r.
    let text = strval(input_list);
    for (i, piece) in text
        .split(|b| matches!(*b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r' | b','))
        .filter(|p| !p.is_empty())
        .enumerate()
    {
        out.insert(Key::Int(i as i64), Value::String(piece.to_vec()));
    }
    out
}

/// wp_parse_id_list( $input_list ): array_unique( array_map( 'absint', ... ) ),
/// keeping the first key of each value.
pub fn wp_parse_id_list(input_list: &Value) -> PhpArray {
    let mut out = PhpArray::new();
    let mut seen: Vec<Vec<u8>> = Vec::new();
    for (k, v) in wp_parse_list(input_list).iter() {
        let id = absint(v);
        // array_unique compares (string) values.
        let text = strval(&id);
        if !seen.contains(&text) {
            seen.push(text);
            out.insert(k.clone(), id);
        }
    }
    out
}

/// wp_is_numeric_array( $data ): an array with no string keys.
pub fn wp_is_numeric_array(data: &Value) -> bool {
    matches!(data, Value::Array(a) if a.iter().all(|(k, _)| matches!(k, Key::Int(_))))
}

/// wp_array_slice_assoc( $input_array, $keys ): the set (non-null) entries
/// named by `$keys`, in the order of `$keys`.
pub fn wp_array_slice_assoc(input_array: &PhpArray, keys: &PhpArray) -> PhpArray {
    let mut slice = PhpArray::new();
    for (_, key) in keys.iter() {
        if let Some(key) = offset(key)
            && let Some(value) = isset(input_array, &key)
        {
            slice.insert(key, value.clone());
        }
    }
    slice
}

/// _wp_array_get( $input_array, $path, $default_value ).
pub fn _wp_array_get(input_array: &Value, path: &Value, default_value: &Value) -> Value {
    let Value::Array(path) = path else {
        return default_value.clone();
    };
    if path.is_empty() {
        return default_value.clone();
    }
    let mut current = input_array;
    for (_, element) in path.iter() {
        let Value::Array(array) = current else {
            return default_value.clone();
        };
        // A null element fails both isset() checks; other types are refused.
        let key = match element {
            Value::String(_) | Value::Int(_) => offset(element),
            _ => None,
        };
        match key.and_then(|k| array.get(&k)) {
            Some(next) => current = next,
            None => return default_value.clone(),
        }
    }
    current.clone()
}

/// _wp_array_set( &$input_array, $path, $value ). `$path` is read as a list
/// (`$path[ $i ]`); its values are taken in order here.
pub fn _wp_array_set(input_array: &mut Value, path: &Value, value: Value) {
    let (Value::Array(array), Value::Array(path)) = (input_array, path) else {
        return;
    };
    if path.is_empty()
        || !path
            .iter()
            .all(|(_, e)| matches!(e, Value::String(_) | Value::Int(_) | Value::Null))
    {
        return;
    }
    let keys: Vec<Key> = path.iter().filter_map(|(_, e)| offset(e)).collect();
    fn set(array: &mut PhpArray, keys: &[Key], value: Value) {
        let (last, parents) = keys.split_last().expect("non-empty path");
        let Some((first, rest)) = parents.split_first() else {
            array.insert(last.clone(), value);
            return;
        };
        if !matches!(array.get(first), Some(Value::Array(_))) {
            array.insert(first.clone(), Value::Array(PhpArray::new()));
        }
        if let Some(Value::Array(inner)) = array.get_mut(first) {
            let mut path = rest.to_vec();
            path.push(last.clone());
            set(inner, &path, value);
        }
    }
    set(array, &keys, value);
}

/// wp_checkdate( $month, $day, $year, $source_date ) with no `wp_checkdate`
/// filter: PHP checkdate() of the integer casts when all three are numeric.
pub fn wp_checkdate(month: &Value, day: &Value, year: &Value) -> bool {
    if [month, day, year]
        .iter()
        .any(|v| v.numeric_value().is_none())
    {
        return false;
    }
    let (m, d, y) = (month.to_int(), day.to_int(), year.to_int());
    if !(1..=32767).contains(&y) || !(1..=12).contains(&m) || d < 1 {
        return false;
    }
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    d <= days
}

/// The readable fields of a pluck row: array elements or object properties.
fn row_props(row: &Value) -> Option<&PhpArray> {
    match row {
        Value::Array(row) => Some(row),
        Value::Object { properties, .. } => Some(properties),
        _ => None,
    }
}

/// wp_list_pluck( $input_list, $field, $index_key ) for array and object rows
/// (WP_List_Util::pluck). Other rows are skipped after _doing_it_wrong; a
/// missing field reads null.
pub fn wp_list_pluck(input_list: &Value, field: &Value, index_key: &Value) -> PhpArray {
    let mut out = PhpArray::new();
    let Value::Array(list) = input_list else {
        return out;
    };
    let Some(field) = offset(field) else {
        return out;
    };
    let pick = |row: &PhpArray| row.get(&field).cloned().unwrap_or(Value::Null);
    if !index_key.to_bool() {
        for (k, row) in list.iter() {
            if let Some(row) = row_props(row) {
                out.insert(k.clone(), pick(row));
            }
        }
        return out;
    }
    let index = offset(index_key);
    for (_, row) in list.iter() {
        let Some(row) = row_props(row) else { continue };
        let key = index.as_ref().and_then(|i| isset(row, i)).and_then(offset);
        match key {
            Some(key) => out.insert(key, pick(row)),
            None => append(&mut out, pick(row)),
        }
    }
    out
}

/// maybe_serialize( $data ): arrays and objects serialized, strings that
/// already look serialized (non-strict) serialized again, anything else
/// unchanged.
pub fn maybe_serialize(data: &Value) -> Value {
    let serialize = |value: &Value| {
        crate::storage::php_serialize(value).map_or(Value::Bool(false), Value::String)
    };
    match data {
        Value::Array(_) | Value::Object { .. } => serialize(data),
        Value::String(text) if crate::storage::is_serialized(text, false) => serialize(data),
        _ => data.clone(),
    }
}

/// maybe_unserialize( $data ): `@unserialize( trim( $data ) )` when the
/// string is strictly serialized, false when that fails.
pub fn maybe_unserialize(data: &Value) -> Value {
    match data {
        Value::String(text) if crate::storage::is_serialized(text, true) => {
            crate::storage::php_unserialize_prefix(trim_default(text)).unwrap_or(Value::Bool(false))
        }
        _ => data.clone(),
    }
}

/// wp_filter_object_list( $input_list, $args, $operator, $field ):
/// WP_List_Util::filter() with PHP 8 loose `==`, then pluck() when `$field`
/// is truthy. A list that is not an array gives an empty array.
pub fn wp_filter_object_list(
    input_list: &Value,
    args: &PhpArray,
    operator: &[u8],
    field: &Value,
) -> PhpArray {
    let Value::Array(list) = input_list else {
        return PhpArray::new();
    };
    let output = list_util_filter(list, args, operator);
    if field.to_bool() {
        return wp_list_pluck(&Value::Array(output), field, &Value::Null);
    }
    output
}

/// wp_list_filter( $input_list, $args, $operator ).
pub fn wp_list_filter(input_list: &Value, args: &PhpArray, operator: &[u8]) -> PhpArray {
    wp_filter_object_list(input_list, args, operator, &Value::Bool(false))
}

/// WP_List_Util::filter( $args, $operator ).
fn list_util_filter(list: &PhpArray, args: &PhpArray, operator: &[u8]) -> PhpArray {
    if args.is_empty() {
        return list.clone();
    }
    let operator = operator.to_ascii_uppercase();
    if !matches!(operator.as_slice(), b"AND" | b"OR" | b"NOT") {
        return PhpArray::new();
    }
    let count = args.iter().count();
    let mut filtered = PhpArray::new();
    for (key, obj) in list.iter() {
        let matched = args
            .iter()
            .filter(|(m_key, m_value)| match obj {
                Value::Array(row) => row.get(m_key).is_some_and(|v| m_value.loose_eq(v)),
                Value::Object { properties, .. } => {
                    isset(properties, m_key).is_some_and(|v| m_value.loose_eq(v))
                }
                _ => false,
            })
            .count();
        let keep = match operator.as_slice() {
            b"AND" => matched == count,
            b"OR" => matched > 0,
            _ => matched == 0,
        };
        if keep {
            filtered.insert(key.clone(), obj.clone());
        }
    }
    filtered
}

/// ext/standard/math.c php_intpow10(): a table up to 10^22, pow() above.
fn php_intpow10(power: u32) -> f64 {
    if power > 22 {
        10f64.powf(f64::from(power))
    } else {
        10f64.powi(power as i32)
    }
}

/// math.c php_round_helper() for PHP_ROUND_HALF_UP.
fn round_half_up(value: f64) -> f64 {
    if value >= 0.0 {
        (value + 0.5).floor()
    } else {
        (value - 0.5).ceil()
    }
}

/// `round( $value, $places )` as the reference PHP 8.3 computes it
/// (math.c _php_math_round, PHP_ROUND_HALF_UP): the value is first
/// pre-rounded to the 15 significant digits a double guarantees, so
/// 0.285 rounds to 0.29 and 0.49999999999999994 rounds to 1.
pub fn php_round(value: f64, places: i64) -> f64 {
    if !value.is_finite() || value == 0.0 {
        return value;
    }
    let places = places.clamp(i64::from(i32::MIN) + 1, i64::from(i32::MAX));
    let scale = |v: f64, p: i64| {
        let f = php_intpow10(p.unsigned_abs().min(u64::from(u32::MAX)) as u32);
        if p >= 0 { v * f } else { v / f }
    };
    let precision_places = 14 - value.abs().log10().floor() as i64;
    let f1 = php_intpow10(places.unsigned_abs() as u32);
    let mut tmp = if precision_places > places && precision_places - 15 < places {
        let use_precision = precision_places.max(i64::from(i32::MIN) + 1);
        // Pre-round: tmp is then some integer below 1e15.
        let pre = round_half_up(scale(value, use_precision));
        let shift = (places - use_precision).max(i64::from(i32::MIN) + 1);
        pre / php_intpow10(shift.unsigned_abs() as u32)
    } else {
        let tmp = if places >= 0 { value * f1 } else { value / f1 };
        // Beyond double precision rounding is pointless.
        if tmp.abs() >= 1e15 {
            return value;
        }
        tmp
    };
    tmp = round_half_up(tmp);
    if places.unsigned_abs() < 23 {
        if places > 0 { tmp / f1 } else { tmp * f1 }
    } else {
        // snprintf( "%15fe%d", tmp, -places ) read back with strtod.
        match format!("{tmp:.6}e{}", -places).parse::<f64>() {
            Ok(n) if n.is_finite() => n,
            _ => value,
        }
    }
}

/// Digits with a separator between each group of three.
fn group_thousands(digits: &[u8], thousands_sep: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(digits.len() * 2);
    for (i, d) in digits.iter().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.extend_from_slice(thousands_sep);
        }
        out.push(*d);
    }
    out
}

/// PHP 8.4 `number_format( $num, $decimals, $decimal_separator,
/// $thousands_separator )` for an int or float `$num` (a numeric string is
/// read as the number it spells) and `$decimals >= 0`.
pub fn number_format(
    num: &Value,
    decimals: i64,
    dec_point: &[u8],
    thousands_sep: &[u8],
) -> Vec<u8> {
    let decimals = decimals.clamp(0, i64::from(i32::MAX)) as usize;
    let (negative, integer, fraction) = match num.to_number() {
        // _php_math_number_format_long: the int's digits, then zero decimals.
        Value::Int(n) => (n < 0, n.unsigned_abs().to_string(), "0".repeat(decimals)),
        number => {
            let d = php_round(number.to_float(), decimals as i64);
            let text = format!("{:.*}", decimals, d.abs());
            if !text.as_bytes()[0].is_ascii_digit() {
                // inf / NaN: PHP returns the bare printf text of |d|, unsigned.
                return text.to_lowercase().into_bytes();
            }
            let (integer, fraction) = text.split_once('.').unwrap_or((&text, ""));
            // A value that rounded to zero loses its sign.
            (d < 0.0, integer.to_owned(), fraction.to_owned())
        }
    };
    let mut out = Vec::new();
    if negative {
        out.push(b'-');
    }
    out.extend(group_thousands(integer.as_bytes(), thousands_sep));
    if decimals > 0 {
        out.extend_from_slice(dec_point);
        out.extend_from_slice(fraction.as_bytes());
    }
    out
}

/// The `_wp_to_kebab_case()` pattern, assembled as the PHP source does.
fn kebab_pattern() -> &'static [u8] {
    static PATTERN: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    PATTERN.get_or_init(|| {
        let lower_range = r"a-z\xdf-\xf6\xf8-\xff";
        let non_char_range = r"\x00-\x2f\x3a-\x40\x5b-\x60\x7b-\xbf";
        let punctuation_range = r"\x{2000}-\x{206f}";
        let space_range = r" \t\x0b\f\xa0\x{feff}\n\r\x{2028}\x{2029}\x{1680}\x{180e}\x{2000}\x{2001}\x{2002}\x{2003}\x{2004}\x{2005}\x{2006}\x{2007}\x{2008}\x{2009}\x{200a}\x{202f}\x{205f}\x{3000}";
        let upper_range = r"A-Z\xc0-\xd6\xd8-\xde";
        let break_range = format!("{non_char_range}{punctuation_range}{space_range}");
        let rs_break = format!("[{break_range}]");
        let digits = r"\d+";
        let lower = format!("[{lower_range}]");
        let misc = format!("[^{break_range}{digits}{lower_range}{upper_range}]");
        let upper = format!("[{upper_range}]");
        let misc_lower = format!("(?:{lower}|{misc})");
        let misc_upper = format!("(?:{upper}|{misc})");
        let ord_lower = r"\d*(?:1st|2nd|3rd|(?![123])\dth)(?=\b|[A-Z_])";
        let ord_upper = r"\d*(?:1ST|2ND|3RD|(?![123])\dTH)(?=\b|[a-z_])";
        let alternatives = [
            format!("{upper}?{lower}+(?={rs_break}|{upper}|$)"),
            format!("{misc_upper}+(?={rs_break}|{upper}{misc_lower}|$)"),
            format!("{upper}?{misc_lower}+"),
            format!("{upper}+"),
            ord_upper.to_owned(),
            ord_lower.to_owned(),
            digits.to_owned(),
        ];
        format!("/{}/u", alternatives.join("|")).into_bytes()
    })
}

/// `_wp_to_kebab_case( $input_string )`: the lodash-style words of the
/// string without apostrophes, ASCII-lowercased and joined with hyphens.
/// None where PHP throws: preg_match_all() fails on invalid UTF-8 and
/// implode() then receives null.
pub fn _wp_to_kebab_case(input_string: &[u8]) -> Option<Vec<u8>> {
    let subject: Vec<u8> = input_string
        .iter()
        .copied()
        .filter(|b| *b != b'\'')
        .collect();
    let matches = crate::pcre::preg_match_all(kebab_pattern(), &subject).ok()?;
    let words: Vec<&[u8]> = matches
        .iter()
        .filter_map(|groups| groups[0].map(|(s, e)| &subject[s..e]))
        .collect();
    Some(words.join(&b'-').to_ascii_lowercase())
}

/// wp-includes/functions.php::__return_true.
pub fn __return_true() -> bool {
    true
}

/// wp-includes/functions.php::__return_false.
pub fn __return_false() -> bool {
    false
}

/// wp-includes/functions.php::__return_zero.
pub fn __return_zero() -> i64 {
    0
}

/// wp-includes/functions.php::__return_empty_array.
pub fn __return_empty_array() -> PhpArray {
    PhpArray::new()
}

/// wp-includes/functions.php::__return_null.
pub fn __return_null() -> Value {
    Value::Null
}

/// wp-includes/functions.php::__return_empty_string.
pub fn __return_empty_string() -> &'static [u8] {
    b""
}

/// wp-includes/functions.php::_cleanup_header_comment:
/// `trim( preg_replace( '/\s*(?:\*\/|\?>).*/', '', $str ) )`.
pub fn _cleanup_header_comment(str_bytes: &[u8]) -> Vec<u8> {
    let replaced = crate::pcre::preg_replace(br"/\s*(?:\*\/|\?>).*/", b"", str_bytes, None)
        .map_or_else(|_| str_bytes.to_vec(), |(out, _)| out);
    trim_default(&replaced).to_vec()
}

/// wp-includes/functions.php::_wp_mysql_week( $column ) for a given `start_of_week` option.
pub fn _wp_mysql_week(column: &[u8], start_of_week: &Value) -> Vec<u8> {
    let start = start_of_week.to_int();
    let col = String::from_utf8_lossy(column);
    match start {
        1 => format!("WEEK( {col}, 1 )").into_bytes(),
        2..=6 => format!("WEEK( DATE_SUB( {col}, INTERVAL {start} DAY ), 0 )").into_bytes(),
        _ => format!("WEEK( {col}, 0 )").into_bytes(),
    }
}

/// wp-includes/functions.php::get_tag_regex( $tag ).
pub fn get_tag_regex(tag: &[u8]) -> Vec<u8> {
    if tag.is_empty() || tag == b"0" {
        return Vec::new();
    }
    let escaped: Vec<u8> = tag
        .iter()
        .copied()
        .filter(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b':' | b'-'))
        .map(|b| b.to_ascii_lowercase())
        .collect();
    let escaped = String::from_utf8_lossy(&escaped);
    format!("<{escaped}[^<]*(?:>[\\s\\S]*<\\/{escaped}>|\\s*\\/>)").into_bytes()
}

/// wp-includes/functions.php::wp_unique_id( $prefix = '' ) against a mutable counter.
pub fn wp_unique_id(prefix: &[u8], counter: &mut i64) -> Vec<u8> {
    *counter += 1;
    let mut out = prefix.to_vec();
    out.extend_from_slice(counter.to_string().as_bytes());
    out
}

/// wp-includes/functions.php::wp_unique_prefixed_id( $prefix = '' ) against a prefix counter map.
pub fn wp_unique_prefixed_id(
    prefix: &Value,
    counters: &mut std::collections::HashMap<Vec<u8>, i64>,
) -> Vec<u8> {
    let prefix_bytes = match prefix {
        Value::String(s) => s.clone(),
        _ => Vec::new(),
    };
    let count = counters.entry(prefix_bytes.clone()).or_insert(0);
    *count += 1;
    let mut out = prefix_bytes;
    out.extend_from_slice(count.to_string().as_bytes());
    out
}

fn php_array_to_json(value: &Value) -> Option<serde_json::Value> {
    Some(match value {
        Value::Null => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Int(i) => serde_json::Value::from(*i),
        Value::Float(f) => {
            if f.is_finite()
                && f.fract() == 0.0
                && *f >= (i64::MIN as f64)
                && *f < (i64::MAX as f64)
            {
                serde_json::Value::from(*f as i64)
            } else {
                serde_json::Value::Number(serde_json::Number::from_f64(*f)?)
            }
        }
        Value::String(s) => serde_json::Value::String(std::str::from_utf8(s).ok()?.to_owned()),
        Value::Array(fields) => {
            let mut map = serde_json::Map::new();
            for (k, v) in fields.iter() {
                let k = match k {
                    Key::Int(i) => i.to_string(),
                    Key::String(s) => std::str::from_utf8(s).ok()?.to_owned(),
                };
                map.insert(k, php_array_to_json(v)?);
            }
            serde_json::Value::Object(map)
        }
        Value::Object { .. } => return None,
    })
}

/// wp-includes/functions.php::_wp_json_convert_string( $input_string ).
pub fn _wp_json_convert_string(input_string: &[u8]) -> Vec<u8> {
    if std::str::from_utf8(input_string).is_ok() {
        return input_string.to_vec();
    }
    String::from_utf8_lossy(input_string)
        .replace('\u{FFFD}', "?")
        .into_bytes()
}

/// wp-includes/functions.php::_wp_json_sanity_check( $value, $depth ).
pub fn _wp_json_sanity_check(value: &Value, depth: i64) -> Result<Value, &'static str> {
    if depth < 0 {
        return Err("Reached depth limit");
    }
    Ok(match value {
        Value::Array(arr) => {
            let mut output = PhpArray::new();
            for (id, el) in arr.iter() {
                let clean_id = match id {
                    Key::String(s) => Key::from_bytes(_wp_json_convert_string(s)),
                    Key::Int(i) => Key::Int(*i),
                };
                let clean_el = match el {
                    Value::Array(_) | Value::Object { .. } => _wp_json_sanity_check(el, depth - 1)?,
                    Value::String(s) => Value::String(_wp_json_convert_string(s)),
                    other => other.clone(),
                };
                output.insert(clean_id, clean_el);
            }
            Value::Array(output)
        }
        Value::Object { class, properties } => {
            let mut output = PhpArray::new();
            for (id, el) in properties.iter() {
                let clean_id = match id {
                    Key::String(s) => Key::from_bytes(_wp_json_convert_string(s)),
                    Key::Int(i) => Key::Int(*i),
                };
                let clean_el = match el {
                    Value::Array(_) | Value::Object { .. } => _wp_json_sanity_check(el, depth - 1)?,
                    Value::String(s) => Value::String(_wp_json_convert_string(s)),
                    other => other.clone(),
                };
                output.insert(clean_id, clean_el);
            }
            Value::Object {
                class: class.clone(),
                properties: output,
            }
        }
        Value::String(s) => Value::String(_wp_json_convert_string(s)),
        other => other.clone(),
    })
}

/// wp-includes/functions.php::wp_unique_id_from_values( array $data, string $prefix = '' ).
/// Returns `(result_id, is_empty_doing_it_wrong)`.
pub fn wp_unique_id_from_values(data: &PhpArray, prefix: &[u8]) -> Option<(Vec<u8>, bool)> {
    let is_empty = data.is_empty();
    let raw = Value::Array(data.clone());
    let json_val = match php_array_to_json(&raw) {
        Some(v) => v,
        None => {
            let cleaned = _wp_json_sanity_check(&raw, 512).ok()?;
            php_array_to_json(&cleaned)?
        }
    };
    let serialized = crate::functions::json_encode_decoded(&json_val)?;
    let hash = crate::functions::md5_hex(serialized.as_bytes());
    let mut out = prefix.to_vec();
    out.extend_from_slice(&hash.as_bytes()[..8]);
    Some((out, is_empty))
}

/// PHP addslashes( $str ): backslash-escapes `'`, `"`, `\`, and NUL (`\0`).
pub fn php_addslashes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &b in bytes {
        match b {
            b'\'' | b'"' | b'\\' => {
                out.push(b'\\');
                out.push(b);
            }
            0 => {
                out.push(b'\\');
                out.push(b'0');
            }
            _ => out.push(b),
        }
    }
    out
}

/// wp-includes/functions.php::add_magic_quotes( $input_array ).
pub fn add_magic_quotes(input: &PhpArray) -> PhpArray {
    let mut out = PhpArray::new();
    for (k, v) in input.iter() {
        let mapped = match v {
            Value::Array(inner) => Value::Array(add_magic_quotes(inner)),
            Value::String(s) => Value::String(php_addslashes(s)),
            other => other.clone(),
        };
        out.insert(k.clone(), mapped);
    }
    out
}

fn compare_numeric(a: &Value, b: &Value) -> std::cmp::Ordering {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => x.cmp(y),
        (Value::Int(x), Value::Float(y)) => (*x as f64)
            .partial_cmp(y)
            .unwrap_or(std::cmp::Ordering::Equal),
        (Value::Float(x), Value::Int(y)) => x
            .partial_cmp(&(*y as f64))
            .unwrap_or(std::cmp::Ordering::Equal),
        (Value::Float(x), Value::Float(y)) => x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal),
        _ => std::cmp::Ordering::Equal,
    }
}

fn php_key_cmp_regular(a: &Key, b: &Key) -> std::cmp::Ordering {
    match (a, b) {
        (Key::Int(x), Key::Int(y)) => x.cmp(y),
        (Key::Int(x), Key::String(y)) => {
            if let Some(ny) = Value::String(y.clone()).numeric_value() {
                compare_numeric(&Value::Int(*x), &ny)
            } else {
                x.to_string().as_bytes().cmp(y.as_slice())
            }
        }
        (Key::String(x), Key::Int(y)) => {
            if let Some(nx) = Value::String(x.clone()).numeric_value() {
                compare_numeric(&nx, &Value::Int(*y))
            } else {
                x.as_slice().cmp(y.to_string().as_bytes())
            }
        }
        (Key::String(x), Key::String(y)) => {
            if let (Some(nx), Some(ny)) = (
                Value::String(x.clone()).numeric_value(),
                Value::String(y.clone()).numeric_value(),
            ) {
                compare_numeric(&nx, &ny)
            } else {
                x.cmp(y)
            }
        }
    }
}

/// wp-includes/functions.php::wp_recursive_ksort( &$input_array ).
pub fn wp_recursive_ksort(input: &mut PhpArray) {
    let mut entries: Vec<(Key, Value)> = input
        .iter()
        .map(|(k, v)| {
            let mut val = v.clone();
            if let Value::Array(ref mut inner) = val {
                wp_recursive_ksort(inner);
            }
            (k.clone(), val)
        })
        .collect();
    entries.sort_by(|(ka, _), (kb, _)| php_key_cmp_regular(ka, kb));
    let mut sorted = PhpArray::new();
    for (k, v) in entries {
        sorted.insert(k, v);
    }
    *input = sorted;
}

fn value_to_php_string_bytes(v: &Value) -> Vec<u8> {
    match v {
        Value::Null | Value::Bool(false) => Vec::new(),
        Value::Bool(true) => b"1".to_vec(),
        Value::Int(i) => i.to_string().into_bytes(),
        Value::Float(f) => format_php_float(*f).into_bytes(),
        Value::String(s) => s.clone(),
        Value::Array(_) => b"Array".to_vec(),
        Value::Object { .. } => Vec::new(),
    }
}

fn format_php_float(f: f64) -> String {
    if f.is_nan() {
        return "NAN".into();
    }
    if f.is_infinite() {
        return if f.is_sign_negative() { "-INF" } else { "INF" }.into();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let s = format!("{f}");
    s
}

fn value_as_array_for_list(v: &Value) -> PhpArray {
    match v {
        Value::Array(a) => a.clone(),
        Value::Object { properties, .. } => properties.clone(),
        Value::Null => PhpArray::new(),
        other => {
            let mut a = PhpArray::new();
            a.insert(Key::Int(0), other.clone());
            a
        }
    }
}

fn value_is_numeric(v: &Value) -> bool {
    match v {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(_) => v.numeric_value().is_some(),
        _ => false,
    }
}

/// wp-includes/functions.php::wp_list_sort( $input_list, $orderby, $order, $preserve_keys )
/// (backed by WP_List_Util::sort / WP_List_Util::sort_callback).
pub fn wp_list_sort(
    input_list: &Value,
    orderby: &Value,
    order: &[u8],
    preserve_keys: bool,
) -> PhpArray {
    let Value::Array(list) = input_list else {
        return PhpArray::new();
    };
    if !orderby.to_bool() {
        return list.clone();
    }
    let mut clauses: Vec<(Key, bool)> = Vec::new();
    match orderby {
        Value::String(s) => {
            let is_desc = order.eq_ignore_ascii_case(b"DESC");
            clauses.push((Key::from_bytes(s.clone()), is_desc));
        }
        Value::Array(arr) => {
            for (k, v) in arr.iter() {
                let dir_bytes = value_to_php_string_bytes(v);
                let is_desc = dir_bytes.eq_ignore_ascii_case(b"DESC");
                clauses.push((k.clone(), is_desc));
            }
        }
        _ => return list.clone(),
    }
    if clauses.is_empty() {
        return list.clone();
    }

    let mut items: Vec<(Key, Value, PhpArray)> = list
        .iter()
        .map(|(k, v)| (k.clone(), v.clone(), value_as_array_for_list(v)))
        .collect();

    items.sort_by(|(_, _, a), (_, _, b)| {
        for (field, is_desc) in &clauses {
            let (Some(va), Some(vb)) = (a.get(field), b.get(field)) else {
                continue;
            };
            if matches!(va, Value::Null) || matches!(vb, Value::Null) {
                continue;
            }
            if va.loose_eq(vb) {
                continue;
            }
            let lt = if value_is_numeric(va) && value_is_numeric(vb) {
                let na = va.numeric_value().unwrap_or(Value::Int(0));
                let nb = vb.numeric_value().unwrap_or(Value::Int(0));
                compare_numeric(&na, &nb) == std::cmp::Ordering::Less
            } else {
                value_to_php_string_bytes(va) < value_to_php_string_bytes(vb)
            };
            return match (lt, *is_desc) {
                (true, false) | (false, true) => std::cmp::Ordering::Less,
                (false, false) | (true, true) => std::cmp::Ordering::Greater,
            };
        }
        std::cmp::Ordering::Equal
    });

    let mut out = PhpArray::new();
    if preserve_keys {
        for (k, v, _) in items {
            out.insert(k, v);
        }
    } else {
        for (i, (_, v, _)) in items.into_iter().enumerate() {
            out.insert(Key::Int(i as i64), v);
        }
    }
    out
}

/// wp-includes/functions.php::wp_check_jsonp_callback( $callback ).
pub fn wp_check_jsonp_callback(callback: &Value) -> bool {
    let Value::String(bytes) = callback else {
        return false;
    };
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'.'))
}

const JSON_HEX_TAG: i64 = 1;
const JSON_HEX_AMP: i64 = 2;
const JSON_HEX_APOS: i64 = 4;
const JSON_HEX_QUOT: i64 = 8;
const JSON_FORCE_OBJECT: i64 = 16;
const JSON_NUMERIC_CHECK: i64 = 32;
const JSON_UNESCAPED_SLASHES: i64 = 64;
const JSON_PRETTY_PRINT: i64 = 128;
const JSON_UNESCAPED_UNICODE: i64 = 256;
const JSON_PRESERVE_ZERO_FRACTION: i64 = 1024;

fn json_write_string(s: &str, flags: i64, out: &mut String) {
    let hex_tag = (flags & JSON_HEX_TAG) != 0;
    let hex_amp = (flags & JSON_HEX_AMP) != 0;
    let hex_apos = (flags & JSON_HEX_APOS) != 0;
    let hex_quot = (flags & JSON_HEX_QUOT) != 0;
    let unescaped_slashes = (flags & JSON_UNESCAPED_SLASHES) != 0;
    let unescaped_unicode = (flags & JSON_UNESCAPED_UNICODE) != 0;
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str(if hex_quot { "\\u0022" } else { "\\\"" }),
            '\\' => out.push_str("\\\\"),
            '/' => out.push_str(if unescaped_slashes { "/" } else { "\\/" }),
            '<' if hex_tag => out.push_str("\\u003C"),
            '>' if hex_tag => out.push_str("\\u003E"),
            '&' if hex_amp => out.push_str("\\u0026"),
            '\'' if hex_apos => out.push_str("\\u0027"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if c.is_ascii() => out.push(c),
            c if unescaped_unicode => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

fn json_write_float(f: f64, flags: i64, out: &mut String) -> Option<()> {
    if !f.is_finite() {
        return None;
    }
    let preserve = (flags & JSON_PRESERVE_ZERO_FRACTION) != 0;
    if f == 0.0 {
        if f.is_sign_negative() {
            out.push_str(if preserve { "-0.0" } else { "-0" });
        } else {
            out.push_str(if preserve { "0.0" } else { "0" });
        }
        return Some(());
    }
    if f.fract() == 0.0 && f >= (i64::MIN as f64) && f < (i64::MAX as f64) {
        let i = f as i64;
        out.push_str(&i.to_string());
        if preserve {
            out.push_str(".0");
        }
        return Some(());
    }
    let s = serde_json::Number::from_f64(f)?.to_string();
    out.push_str(&s);
    Some(())
}

fn php_json_encode_inner(
    value: &Value,
    flags: i64,
    max_depth: i64,
    cur_depth: i64,
    out: &mut String,
) -> Option<()> {
    if max_depth < 0 {
        return None;
    }
    let pretty = (flags & JSON_PRETTY_PRINT) != 0;
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::Float(f) => json_write_float(*f, flags, out)?,
        Value::String(bytes) => {
            if (flags & JSON_NUMERIC_CHECK) != 0
                && let Some(num) = value.numeric_value()
            {
                return php_json_encode_inner(&num, flags, max_depth, cur_depth, out);
            }
            let s = std::str::from_utf8(bytes).ok()?;
            json_write_string(s, flags, out);
        }
        Value::Array(arr) => {
            if cur_depth >= max_depth {
                return None;
            }
            let force_obj = (flags & JSON_FORCE_OBJECT) != 0;
            let is_list = !force_obj
                && arr
                    .iter()
                    .enumerate()
                    .all(|(i, (k, _))| matches!(k, Key::Int(n) if *n == i as i64));
            if arr.is_empty() {
                out.push_str(if is_list { "[]" } else { "{}" });
                return Some(());
            }
            let indent = "    ".repeat((cur_depth + 1) as usize);
            let close_indent = "    ".repeat(cur_depth as usize);
            out.push(if is_list { '[' } else { '{' });
            if pretty {
                out.push('\n');
            }
            for (idx, (k, v)) in arr.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                    if pretty {
                        out.push('\n');
                    }
                }
                if pretty {
                    out.push_str(&indent);
                }
                if !is_list {
                    let ks = match k {
                        Key::Int(i) => i.to_string(),
                        Key::String(s) => std::str::from_utf8(s).ok()?.to_owned(),
                    };
                    json_write_string(&ks, flags, out);
                    out.push_str(if pretty { ": " } else { ":" });
                }
                php_json_encode_inner(v, flags, max_depth, cur_depth + 1, out)?;
            }
            if pretty {
                out.push('\n');
                out.push_str(&close_indent);
            }
            out.push(if is_list { ']' } else { '}' });
        }
        Value::Object { properties, .. } => {
            if cur_depth >= max_depth {
                return None;
            }
            if properties.is_empty() {
                out.push_str("{}");
                return Some(());
            }
            let indent = "    ".repeat((cur_depth + 1) as usize);
            let close_indent = "    ".repeat(cur_depth as usize);
            out.push('{');
            if pretty {
                out.push('\n');
            }
            for (idx, (k, v)) in properties.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                    if pretty {
                        out.push('\n');
                    }
                }
                if pretty {
                    out.push_str(&indent);
                }
                let ks = match k {
                    Key::Int(i) => i.to_string(),
                    Key::String(s) => std::str::from_utf8(s).ok()?.to_owned(),
                };
                json_write_string(&ks, flags, out);
                out.push_str(if pretty { ": " } else { ":" });
                php_json_encode_inner(v, flags, max_depth, cur_depth + 1, out)?;
            }
            if pretty {
                out.push('\n');
                out.push_str(&close_indent);
            }
            out.push('}');
        }
    }
    Some(())
}

/// wp-includes/functions.php::wp_json_encode( $value, $flags = 0, $depth = 512 ).
pub fn wp_json_encode(value: &Value, flags: i64, depth: i64) -> Option<Vec<u8>> {
    let mut out = String::new();
    if php_json_encode_inner(value, flags, depth, 0, &mut out).is_some() {
        return Some(out.into_bytes());
    }
    let sanitized = _wp_json_sanity_check(value, depth).ok()?;
    let mut out = String::new();
    php_json_encode_inner(&sanitized, flags, depth, 0, &mut out)?;
    Some(out.into_bytes())
}

/// wp-includes/functions.php::force_ssl_admin( $force = null ).
pub fn force_ssl_admin(forced: &mut bool, force: Option<bool>) -> bool {
    if let Some(new_val) = force {
        let old = *forced;
        *forced = new_val;
        old
    } else {
        *forced
    }
}

/// wp-includes/functions.php::wp_suspend_cache_invalidation( $suspend = true ).
pub fn wp_suspend_cache_invalidation(suspended: &mut bool, suspend: bool) -> bool {
    let current = *suspended;
    *suspended = suspend;
    current
}

/// PHP strnatcasecmp( $string1, $string2 ) (Zend/ext/standard/strnatcmp.c).
pub fn php_strnatcasecmp(a: &[u8], b: &[u8]) -> i32 {
    fn compare_right(a: &[u8], mut ai: usize, b: &[u8], mut bi: usize) -> i32 {
        let mut bias = 0;
        loop {
            let ca = a.get(ai).copied().unwrap_or(0);
            let cb = b.get(bi).copied().unwrap_or(0);
            let da = ca.is_ascii_digit();
            let db = cb.is_ascii_digit();
            if !da && !db {
                return bias;
            }
            if !da {
                return -1;
            }
            if !db {
                return 1;
            }
            if ca < cb {
                if bias == 0 {
                    bias = -1;
                }
            } else if ca > cb && bias == 0 {
                bias = 1;
            }
            ai += 1;
            bi += 1;
        }
    }
    fn compare_left(a: &[u8], mut ai: usize, b: &[u8], mut bi: usize) -> i32 {
        loop {
            let ca = a.get(ai).copied().unwrap_or(0);
            let cb = b.get(bi).copied().unwrap_or(0);
            let da = ca.is_ascii_digit();
            let db = cb.is_ascii_digit();
            if !da && !db {
                return 0;
            }
            if !da {
                return -1;
            }
            if !db {
                return 1;
            }
            if ca < cb {
                return -1;
            }
            if ca > cb {
                return 1;
            }
            ai += 1;
            bi += 1;
        }
    }
    let (mut ai, mut bi) = (0usize, 0usize);
    loop {
        while ai < a.len() && a[ai].is_ascii_whitespace() {
            ai += 1;
        }
        while bi < b.len() && b[bi].is_ascii_whitespace() {
            bi += 1;
        }
        if ai >= a.len() && bi >= b.len() {
            return 0;
        }
        if ai >= a.len() {
            return -1;
        }
        if bi >= b.len() {
            return 1;
        }
        let ca = a[ai];
        let cb = b[bi];
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let fractional = ca == b'0' || cb == b'0';
            let res = if fractional {
                compare_left(a, ai, b, bi)
            } else {
                compare_right(a, ai, b, bi)
            };
            if res != 0 {
                return res;
            }
            while ai < a.len() && a[ai].is_ascii_digit() {
                ai += 1;
            }
            while bi < b.len() && b[bi].is_ascii_digit() {
                bi += 1;
            }
            continue;
        }
        let la = ca.to_ascii_lowercase();
        let lb = cb.to_ascii_lowercase();
        if la < lb {
            return -1;
        }
        if la > lb {
            return 1;
        }
        ai += 1;
        bi += 1;
    }
}

/// wp-includes/functions.php::_wp_timezone_choice_usort_callback( $a, $b ).
pub fn _wp_timezone_choice_usort_callback(a: &PhpArray, b: &PhpArray) -> i32 {
    let field = |arr: &PhpArray, name: &[u8]| -> Vec<u8> {
        arr.get_bytes(name)
            .map(value_to_php_string_bytes)
            .unwrap_or_default()
    };
    let a_cont = field(a, b"continent");
    let b_cont = field(b, b"continent");
    if a_cont == b"Etc" && b_cont == b"Etc" {
        let a_city = field(a, b"city");
        let b_city = field(b, b"city");
        if a_city.starts_with(b"GMT+") && b_city.starts_with(b"GMT+") {
            return -php_strnatcasecmp(&a_city, &b_city);
        }
        if a_city == b"UTC" {
            return if b_city.starts_with(b"GMT+") { 1 } else { -1 };
        }
        if b_city == b"UTC" {
            return if a_city.starts_with(b"GMT+") { -1 } else { 1 };
        }
        return php_strnatcasecmp(&a_city, &b_city);
    }
    let a_tc = field(a, b"t_continent");
    let b_tc = field(b, b"t_continent");
    if a_tc == b_tc {
        let a_tcity = field(a, b"t_city");
        let b_tcity = field(b, b"t_city");
        if a_tcity == b_tcity {
            let a_tsub = field(a, b"t_subcity");
            let b_tsub = field(b, b"t_subcity");
            return php_strnatcasecmp(&a_tsub, &b_tsub);
        }
        return php_strnatcasecmp(&a_tcity, &b_tcity);
    }
    if a_cont == b"Etc" {
        return 1;
    }
    if b_cont == b"Etc" {
        return -1;
    }
    php_strnatcasecmp(&a_tc, &b_tc)
}

fn value_to_key(v: &Value) -> Key {
    match v {
        Value::Int(i) => Key::Int(*i),
        Value::String(s) => Key::from_bytes(s.clone()),
        Value::Bool(b) => Key::Int(i64::from(*b)),
        Value::Float(f) => Key::Int(*f as i64),
        Value::Null => Key::String(Vec::new()),
        _ => Key::Int(0),
    }
}

/// wp-includes/functions.php::wp_find_hierarchy_loop_tortoise_hare.
pub fn wp_find_hierarchy_loop_tortoise_hare<F>(
    callback: &mut F,
    start: &Value,
    override_map: &PhpArray,
    callback_args: &[Value],
    return_loop: bool,
) -> Value
where
    F: FnMut(&Value, &[Value]) -> Value,
{
    let mut tortoise = start.clone();
    let mut hare = start.clone();
    let mut ret = PhpArray::new();
    let mut step = |node: &Value| -> Value {
        let k = value_to_key(node);
        if let Some(v) = override_map.get(&k)
            && !matches!(v, Value::Null)
        {
            return v.clone();
        }
        callback(node, callback_args)
    };
    while tortoise.to_bool() {
        let evanescent_hare = step(&hare);
        if !evanescent_hare.to_bool() {
            break;
        }
        hare = step(&evanescent_hare);
        if !hare.to_bool() {
            break;
        }
        if return_loop {
            ret.insert(value_to_key(&tortoise), Value::Bool(true));
            ret.insert(value_to_key(&evanescent_hare), Value::Bool(true));
            ret.insert(value_to_key(&hare), Value::Bool(true));
        }
        if tortoise == evanescent_hare || tortoise == hare {
            return if return_loop {
                Value::Array(ret)
            } else {
                tortoise
            };
        }
        tortoise = step(&tortoise);
    }
    Value::Bool(false)
}

/// wp-includes/functions.php::wp_find_hierarchy_loop.
pub fn wp_find_hierarchy_loop<F>(
    callback: &mut F,
    start: &Value,
    start_parent: Option<&Value>,
    callback_args: &[Value],
) -> PhpArray
where
    F: FnMut(&Value, &[Value]) -> Value,
{
    let mut override_map = PhpArray::new();
    if let Some(parent) = start_parent
        && !matches!(parent, Value::Null)
    {
        override_map.insert(value_to_key(start), parent.clone());
    }
    let arbitrary =
        wp_find_hierarchy_loop_tortoise_hare(callback, start, &override_map, callback_args, false);
    if !arbitrary.to_bool() {
        return PhpArray::new();
    }
    match wp_find_hierarchy_loop_tortoise_hare(
        callback,
        &arbitrary,
        &override_map,
        callback_args,
        true,
    ) {
        Value::Array(arr) => arr,
        _ => PhpArray::new(),
    }
}

/// wp-includes/functions.php::xmlrpc_getposttitle( $content ).
pub fn xmlrpc_getposttitle(content: &[u8], post_default_title: &[u8]) -> Vec<u8> {
    if let Ok(Some(groups)) = crate::pcre::preg_match(br"/<title>(.+?)<\/title>/is", content)
        && let Some((s, e)) = groups.get(1).copied().flatten()
    {
        return content[s..e].to_vec();
    }
    post_default_title.to_vec()
}

/// wp-includes/functions.php::xmlrpc_getpostcategory( $content ).
pub fn xmlrpc_getpostcategory(content: &[u8], post_default_category: &Value) -> Value {
    if let Ok(Some(groups)) = crate::pcre::preg_match(br"/<category>(.+?)<\/category>/is", content)
        && let Some((s, e)) = groups.get(1).copied().flatten()
    {
        let inner = &content[s..e];
        let start = inner.iter().position(|&b| b != b',').unwrap_or(inner.len());
        let end = inner
            .iter()
            .rposition(|&b| b != b',')
            .map_or(start, |i| i + 1);
        let trimmed = &inner[start..end];
        let mut arr = PhpArray::new();
        for (idx, part) in trimmed.split(|&b| b == b',').enumerate() {
            arr.insert(Key::Int(idx as i64), Value::String(part.to_vec()));
        }
        return Value::Array(arr);
    }
    post_default_category.clone()
}

/// wp-includes/functions.php::xmlrpc_removepostdata( $content ).
pub fn xmlrpc_removepostdata(content: &[u8]) -> Vec<u8> {
    let step1 = crate::pcre::preg_replace(br"/<title>(.+?)<\/title>/si", b"", content, None)
        .map_or_else(|_| content.to_vec(), |(out, _)| out);
    let step2 = crate::pcre::preg_replace(br"/<category>(.+?)<\/category>/si", b"", &step1, None)
        .map_or_else(|_| step1, |(out, _)| out);
    trim_default(&step2).to_vec()
}

/// wp-includes/functions.php::wp_get_wp_version().
pub fn wp_get_wp_version() -> &'static str {
    "7.2"
}

fn canonicalize_php_version(v: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 2);
    for &b in v {
        if !b.is_ascii_alphanumeric() {
            if out.last() != Some(&b'.') {
                out.push(b'.');
            }
        } else {
            if let Some(&prev) = out.last()
                && prev != b'.'
                && (prev.is_ascii_digit() != b.is_ascii_digit())
            {
                out.push(b'.');
            }
            out.push(b);
        }
    }
    out
}

fn php_special_version_rank(s: &[u8]) -> i32 {
    if s.starts_with(b"dev") {
        0
    } else if s.starts_with(b"alpha") || s.starts_with(b"a") {
        1
    } else if s.starts_with(b"beta") || s.starts_with(b"b") {
        2
    } else if s.starts_with(b"RC") || s.starts_with(b"rc") {
        3
    } else if s == b"#" {
        4
    } else if s.starts_with(b"pl") || s.starts_with(b"p") {
        5
    } else {
        -1
    }
}

/// PHP version_compare( $v1, $v2 ) returning Ordering.
pub fn php_version_compare(v1: &[u8], v2: &[u8]) -> std::cmp::Ordering {
    let c1 = canonicalize_php_version(v1);
    let c2 = canonicalize_php_version(v2);
    let p1: Vec<&[u8]> = c1.split(|&b| b == b'.').filter(|s| !s.is_empty()).collect();
    let p2: Vec<&[u8]> = c2.split(|&b| b == b'.').filter(|s| !s.is_empty()).collect();
    let len = p1.len().max(p2.len());
    for i in 0..len {
        let a = p1.get(i).copied().unwrap_or(b"#");
        let b = p2.get(i).copied().unwrap_or(b"#");
        let a_num = !a.is_empty() && a[0].is_ascii_digit();
        let b_num = !b.is_empty() && b[0].is_ascii_digit();
        let ord = if a_num && b_num {
            let na: i128 = std::str::from_utf8(a)
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let nb: i128 = std::str::from_utf8(b)
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            na.cmp(&nb)
        } else if !a_num && !b_num {
            let ra = php_special_version_rank(a);
            let rb = php_special_version_rank(b);
            if ra >= 0 && rb >= 0 {
                ra.cmp(&rb)
            } else if ra >= 0 {
                std::cmp::Ordering::Greater
            } else if rb >= 0 {
                std::cmp::Ordering::Less
            } else {
                a.cmp(b)
            }
        } else if a_num {
            // Numeric part vs special/non-numeric part:
            // Compare as if numeric is '#' (rank 4) when b is special, wait:
            // In PHP: compare_special_version_forms('#', b) when a is numeric and b is not!
            // If a == 0 and b == '#', they are equal? No: in PHP, when p1 is exhausted,
            // remaining p2 parts are compared against '#' (if non-num) or '0' (if num).
            if b == b"#" {
                let na: i128 = std::str::from_utf8(a)
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                na.cmp(&0)
            } else {
                let rb = php_special_version_rank(b);
                if rb >= 0 {
                    4i32.cmp(&rb)
                } else {
                    std::cmp::Ordering::Greater
                }
            }
        } else if a == b"#" {
            let nb: i128 = std::str::from_utf8(b)
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            0i128.cmp(&nb)
        } else {
            let ra = php_special_version_rank(a);
            if ra >= 0 {
                ra.cmp(&4i32)
            } else {
                std::cmp::Ordering::Less
            }
        };
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    std::cmp::Ordering::Equal
}

/// wp-includes/functions.php::is_wp_version_compatible( $required ).
pub fn is_wp_version_compatible(required: &Value, wp_version: &str) -> bool {
    let version = wp_version.split('-').next().unwrap_or(wp_version);
    let mut req_val = required.clone();
    if let Value::String(ref s) = req_val {
        let trimmed = trim_default(s);
        let dots = trimmed.iter().filter(|&&b| b == b'.').count();
        if dots > 1 && trimmed.ends_with(b".0") {
            req_val = Value::String(trimmed[..trimmed.len() - 2].to_vec());
        }
    }
    if !req_val.to_bool() {
        return true;
    }
    let req_bytes = value_to_php_string_bytes(&req_val);
    php_version_compare(version.as_bytes(), &req_bytes) != std::cmp::Ordering::Less
}

/// wp-includes/functions.php::is_php_version_compatible( $required ).
pub fn is_php_version_compatible(required: &Value, php_version: &str) -> bool {
    if !required.to_bool() {
        return true;
    }
    let req_bytes = value_to_php_string_bytes(required);
    php_version_compare(php_version.as_bytes(), &req_bytes) != std::cmp::Ordering::Less
}

/// wp-includes/functions.php::wp_get_default_update_php_url().
pub fn wp_get_default_update_php_url() -> &'static str {
    "https://wordpress.org/support/update-php/"
}

/// wp-includes/functions.php::wp_get_default_update_https_url().
pub fn wp_get_default_update_https_url() -> &'static str {
    "https://developer.wordpress.org/advanced-administration/security/https/"
}

/// wp-includes/functions.php::is_new_day().
pub fn is_new_day(currentday: &Value, previousday: &Value) -> i64 {
    if currentday != previousday { 1 } else { 0 }
}

/// wp-includes/functions.php::mbstring_binary_safe_encoding( $reset = false ).
/// No-op on PHP 8+ (mbstring.func_overload was removed in PHP 8.0).
pub fn mbstring_binary_safe_encoding(_reset: bool) -> Value {
    Value::Null
}

/// wp-includes/functions.php::reset_mbstring_encoding().
pub fn reset_mbstring_encoding() -> Value {
    mbstring_binary_safe_encoding(true)
}

/// wp-includes/functions.php::is_lighttpd_before_150().
pub fn is_lighttpd_before_150(server_software: &[u8]) -> bool {
    let mut parts = server_software.split(|&b| b == b'/');
    let first = parts.next().unwrap_or(b"");
    let second = parts.next().unwrap_or(b"");
    first == b"lighttpd" && php_version_compare(second, b"1.5.0") == std::cmp::Ordering::Less
}

/// wp-includes/functions.php::apache_mod_loaded( $mod, $default_value = false ).
pub fn apache_mod_loaded(
    mod_name: &[u8],
    default_value: bool,
    is_apache: bool,
    loaded_mods: &[&[u8]],
) -> bool {
    if !is_apache {
        return false;
    }
    if loaded_mods.contains(&mod_name) {
        return true;
    }
    if loaded_mods.is_empty() && mod_name.is_empty() {
        return true;
    }
    default_value
}

/// wp-includes/functions.php::_mce_set_direction( $mce_init ).
pub fn _mce_set_direction(mce_init: &PhpArray, is_rtl: bool) -> PhpArray {
    let mut out = mce_init.clone();
    if !is_rtl {
        return out;
    }
    out.insert(
        Key::from_bytes(b"directionality".to_vec()),
        Value::String(b"rtl".to_vec()),
    );
    out.insert(Key::from_bytes(b"rtl_ui".to_vec()), Value::Bool(true));

    if let Some(plugins) = out.get_bytes(b"plugins")
        && plugins.to_bool()
    {
        let mut bytes = value_to_php_string_bytes(plugins);
        if find(&bytes, b"directionality").is_none() {
            bytes.extend_from_slice(b",directionality");
            out.insert(Key::from_bytes(b"plugins".to_vec()), Value::String(bytes));
        }
    }

    if let Some(toolbar1) = out.get_bytes(b"toolbar1")
        && toolbar1.to_bool()
    {
        let mut bytes = value_to_php_string_bytes(toolbar1);
        let has_ltr = crate::pcre::preg_match(b"/\\bltr\\b/", &bytes)
            .ok()
            .flatten()
            .is_some();
        if !has_ltr {
            bytes.extend_from_slice(b",ltr");
            out.insert(Key::from_bytes(b"toolbar1".to_vec()), Value::String(bytes));
        }
    }
    out
}

fn untrailingslashit_bytes(s: &[u8]) -> Vec<u8> {
    let mut end = s.len();
    while end > 0 && matches!(s[end - 1], b'/' | b'\\') {
        end -= 1;
    }
    s[..end].to_vec()
}

/// wp-includes/functions.php::_config_wp_home( $url = '' ).
pub fn _config_wp_home(url: &[u8], wp_home: Option<&[u8]>) -> Vec<u8> {
    match wp_home {
        Some(home) => untrailingslashit_bytes(home),
        None => url.to_vec(),
    }
}

/// wp-includes/functions.php::_config_wp_siteurl( $url = '' ).
pub fn _config_wp_siteurl(url: &[u8], wp_siteurl: Option<&[u8]>) -> Vec<u8> {
    match wp_siteurl {
        Some(siteurl) => untrailingslashit_bytes(siteurl),
        None => url.to_vec(),
    }
}

/// wp-includes/functions.php::wp_is_serving_rest_request().
pub fn wp_is_serving_rest_request(rest_request: Option<bool>) -> bool {
    rest_request.unwrap_or(false)
}

/// wp-includes/functions.php::_device_can_upload().
pub fn _device_can_upload(is_mobile: bool, user_agent: &[u8]) -> bool {
    if !is_mobile {
        return true;
    }
    if find(user_agent, b"iPhone").is_some()
        || find(user_agent, b"iPad").is_some()
        || find(user_agent, b"iPod").is_some()
    {
        if let Ok(Some(groups)) =
            crate::pcre::preg_match(b"#OS ([\\d_]+) like Mac OS X#", user_agent)
            && let Some((s, e)) = groups.get(1).copied().flatten()
        {
            return php_version_compare(&user_agent[s..e], b"6") != std::cmp::Ordering::Less;
        }
        return false;
    }
    true
}

/// wp-includes/functions.php::wp_post_preview_js().
pub fn wp_post_preview_js(is_preview: bool, post_id: Option<i64>) -> Vec<u8> {
    let Some(id) = post_id else {
        return Vec::new();
    };
    if !is_preview {
        return Vec::new();
    }
    let name = format!("wp-preview-{id}");
    format!(
        "<script>\n\t( function() {{\n\t\tvar query = document.location.search;\n\n\t\tif ( query && query.indexOf( 'preview=true' ) !== -1 ) {{\n\t\t\twindow.name = '{name}';\n\t\t}}\n\n\t\tif ( window.addEventListener ) {{\n\t\t\twindow.addEventListener( 'pagehide', function() {{ window.name = ''; }} );\n\t\t}}\n\t}}());\n\t//# sourceURL=wp_post_preview_js\t\n</script>\n"
    )
    .into_bytes()
}

/// wp-includes/functions.php::wp_generate_uuid4().
pub fn wp_generate_uuid4(mut next_u16: impl FnMut() -> u16) -> String {
    let a = next_u16();
    let b = next_u16();
    let c = next_u16();
    let d = (next_u16() & 0x0fff) | 0x4000;
    let e = (next_u16() & 0x3fff) | 0x8000;
    let f = next_u16();
    let g = next_u16();
    let h = next_u16();
    format!("{a:04x}{b:04x}-{c:04x}-{d:04x}-{e:04x}-{f:04x}{g:04x}{h:04x}")
}

fn pathinfo_filename_ext(path: &[u8]) -> (&[u8], &[u8]) {
    let base = match path.iter().rposition(|&b| b == b'/') {
        Some(idx) => &path[idx + 1..],
        None => path,
    };
    match base.iter().rposition(|&b| b == b'.') {
        Some(dot) => (&base[..dot], &base[dot + 1..]),
        None => (base, b""),
    }
}

fn preg_quote_bytes(input: &[u8], delim: Option<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() + 8);
    for &b in input {
        if matches!(
            b,
            b'.' | b'\\'
                | b'+'
                | b'*'
                | b'?'
                | b'['
                | b'^'
                | b']'
                | b'$'
                | b'('
                | b')'
                | b'{'
                | b'}'
                | b'='
                | b'!'
                | b'<'
                | b'>'
                | b'|'
                | b':'
                | b'-'
                | b'#'
        ) || delim == Some(b)
        {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

/// wp-includes/functions.php::_wp_check_existing_file_names( $filename, $files ).
pub fn _wp_check_existing_file_names(filename: &[u8], files: &[Vec<u8>]) -> bool {
    let (fname, ext) = pathinfo_filename_ext(filename);
    if fname.is_empty() || fname == b"0" {
        return false;
    }
    let mut ext_with_dot = Vec::new();
    if !ext.is_empty() && ext != b"0" {
        ext_with_dot.push(b'.');
        ext_with_dot.extend_from_slice(ext);
    }
    let mut pat = b"/^".to_vec();
    pat.extend_from_slice(&preg_quote_bytes(fname, Some(b'/')));
    pat.extend_from_slice(b"-(?:\\d+x\\d+|scaled|rotated)");
    pat.extend_from_slice(&preg_quote_bytes(&ext_with_dot, Some(b'/')));
    pat.extend_from_slice(b"$/i");
    for file in files {
        if crate::pcre::preg_match(&pat, file).ok().flatten().is_some() {
            return true;
        }
    }
    false
}

/// wp-includes/functions.php::_wp_check_alternate_file_names( $filenames, $dir, $files ).
pub fn _wp_check_alternate_file_names(
    filenames: &[Vec<u8>],
    dir: &[u8],
    files: &[Vec<u8>],
) -> bool {
    for filename in filenames {
        let mut full = dir.to_vec();
        full.extend_from_slice(filename);
        if let Ok(path_str) = std::str::from_utf8(&full)
            && std::path::Path::new(path_str).exists()
        {
            return true;
        }
        if !files.is_empty() && _wp_check_existing_file_names(filename, files) {
            return true;
        }
    }
    false
}

/// wp-includes/functions.php::wp_mkdir_p( $target ).
pub fn wp_mkdir_p(target: &[u8]) -> bool {
    let (wrapper, rest) = if wp_is_stream(target) {
        match find(target, b"://") {
            Some(at) => (Some(&target[..at]), &target[at + 3..]),
            None => (None, target),
        }
    } else {
        (None, target)
    };
    let mut cleaned = Vec::with_capacity(rest.len());
    let mut i = 0;
    while i < rest.len() {
        if rest[i..].starts_with(b"//") {
            cleaned.push(b'/');
            i += 2;
        } else {
            cleaned.push(rest[i]);
            i += 1;
        }
    }
    let mut combined = Vec::new();
    if let Some(w) = wrapper {
        combined.extend_from_slice(w);
        combined.extend_from_slice(b"://");
    }
    combined.extend_from_slice(&cleaned);
    while combined.last() == Some(&b'/') {
        combined.pop();
    }
    if combined.is_empty() {
        combined.push(b'/');
    }
    let Ok(path_str) = std::str::from_utf8(&combined) else {
        return false;
    };
    let path = std::path::Path::new(path_str);
    if path.exists() {
        return path.is_dir();
    }
    if path_str.contains("../") {
        return false;
    }
    std::fs::create_dir_all(path).is_ok()
}

/// wp-includes/functions.php::wp_is_writable( $path ).
pub fn wp_is_writable(path: &[u8]) -> bool {
    if cfg!(windows) {
        return win_is_writable(path);
    }
    let Ok(path_str) = std::str::from_utf8(path) else {
        return false;
    };
    let p = std::path::Path::new(path_str);
    let Ok(meta) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        (mode & 0o222) != 0 && !meta.permissions().readonly()
    }
    #[cfg(not(unix))]
    {
        !meta.permissions().readonly()
    }
}

/// wp-includes/functions.php::win_is_writable( $path ).
pub fn win_is_writable(path: &[u8]) -> bool {
    if path.is_empty() {
        return false;
    }
    let Ok(path_str) = std::str::from_utf8(path) else {
        return false;
    };
    let p = std::path::Path::new(path_str);
    if path.ends_with(b"/") {
        let probe = format!("{path_str}wprs_probe_{}.tmp", std::process::id());
        return win_is_writable(probe.as_bytes());
    }
    if p.is_dir() {
        let probe = format!("{path_str}/wprs_probe_{}.tmp", std::process::id());
        return win_is_writable(probe.as_bytes());
    }
    let should_delete = !p.exists();
    let opened = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p);
    if opened.is_err() {
        return false;
    }
    drop(opened);
    if should_delete {
        let _ = std::fs::remove_file(p);
    }
    true
}

/// Helper for `get_file_data()`: parse header fields from raw file bytes.
pub fn parse_file_data_headers(file_data: &[u8], all_headers: &PhpArray) -> PhpArray {
    let normalized: Vec<u8> = file_data
        .iter()
        .map(|&b| if b == b'\r' { b'\n' } else { b })
        .collect();
    let mut out = PhpArray::new();
    for (field, regex_val) in all_headers.iter() {
        let regex_bytes = value_to_php_string_bytes(regex_val);
        let mut pat = b"/^(?:[ \\t]*<\\?(?:php)?)?[ \\t\\/*#@]*".to_vec();
        pat.extend_from_slice(&preg_quote_bytes(&regex_bytes, Some(b'/')));
        pat.extend_from_slice(b":(.*)$/mi");
        let extracted = match crate::pcre::preg_match(&pat, &normalized) {
            Ok(Some(groups)) => {
                if let Some((s, e)) = groups.get(1).copied().flatten() {
                    let matched = &normalized[s..e];
                    if !matched.is_empty() && matched != b"0" {
                        _cleanup_header_comment(matched)
                    } else {
                        Vec::new()
                    }
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        };
        out.insert(field.clone(), Value::String(extracted));
    }
    out
}

/// Helper for `wp_json_file_decode()`: decode JSON bytes into a PHP `Value`.
pub fn json_decode_bytes(bytes: &[u8], associative: bool) -> Result<Value, String> {
    let parsed: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    Ok(json_value_to_php(&parsed, associative))
}

fn json_value_to_php(v: &serde_json::Value, associative: bool) -> Value {
    match v {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else {
                Value::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        serde_json::Value::String(s) => Value::String(s.as_bytes().to_vec()),
        serde_json::Value::Array(items) => {
            let mut arr = PhpArray::new();
            for (idx, item) in items.iter().enumerate() {
                arr.insert(Key::Int(idx as i64), json_value_to_php(item, associative));
            }
            Value::Array(arr)
        }
        serde_json::Value::Object(map) => {
            let mut props = PhpArray::new();
            for (k, val) in map {
                props.insert(
                    Key::from_bytes(k.as_bytes().to_vec()),
                    json_value_to_php(val, associative),
                );
            }
            if associative {
                Value::Array(props)
            } else {
                Value::Object {
                    class: "stdClass".into(),
                    properties: props,
                }
            }
        }
    }
}

fn trailingslashit_bytes(s: &[u8]) -> Vec<u8> {
    let mut out = untrailingslashit_bytes(s);
    out.push(b'/');
    out
}

fn php_dirname_bytes(path: &[u8]) -> Vec<u8> {
    if path.is_empty() {
        return Vec::new();
    }
    let mut end = path.len();
    while end > 1 && path[end - 1] == b'/' {
        end -= 1;
    }
    if end == 1 && path[0] == b'/' {
        return b"/".to_vec();
    }
    match path[..end].iter().rposition(|&b| b == b'/') {
        None => b".".to_vec(),
        Some(0) => b"/".to_vec(),
        Some(mut slash) => {
            while slash > 1 && path[slash - 1] == b'/' {
                slash -= 1;
            }
            path[..slash].to_vec()
        }
    }
}

/// wp-includes/functions.php::get_temp_dir().
pub fn get_temp_dir(wp_temp_dir: Option<&[u8]>, wp_content_dir: &[u8]) -> Vec<u8> {
    if let Some(dir) = wp_temp_dir {
        return trailingslashit_bytes(dir);
    }
    let sys_tmp = std::env::temp_dir();
    if sys_tmp.is_dir() && wp_is_writable(sys_tmp.to_string_lossy().as_bytes()) {
        return trailingslashit_bytes(sys_tmp.to_string_lossy().as_bytes());
    }
    let mut content_tmp = wp_content_dir.to_vec();
    content_tmp.push(b'/');
    if let Ok(s) = std::str::from_utf8(&content_tmp)
        && std::path::Path::new(s).is_dir()
        && wp_is_writable(&content_tmp)
    {
        return content_tmp;
    }
    b"/tmp/".to_vec()
}

/// wp-includes/functions.php::wp_guess_url().
pub fn wp_guess_url(
    wp_siteurl: Option<&[u8]>,
    abspath: &[u8],
    script_filename: &[u8],
    request_uri: &[u8],
    php_self: &[u8],
    http_host: &[u8],
    is_ssl: bool,
) -> Vec<u8> {
    let url = if let Some(siteurl) = wp_siteurl
        && !siteurl.is_empty()
    {
        siteurl.to_vec()
    } else {
        let abspath_fix: Vec<u8> = abspath
            .iter()
            .map(|&b| if b == b'\\' { b'/' } else { b })
            .collect();
        let script_filename_dir = php_dirname_bytes(script_filename);
        let mut sfd_slash = script_filename_dir.clone();
        sfd_slash.push(b'/');

        let path = if find(request_uri, b"wp-admin").is_some()
            || find(request_uri, b"wp-login.php").is_some()
        {
            crate::pcre::preg_replace(
                b"#/(wp-admin/?.*|wp-login\\.php.*)#i",
                b"",
                request_uri,
                None,
            )
            .map(|(r, _)| r)
            .unwrap_or_else(|_| request_uri.to_vec())
        } else if sfd_slash == abspath_fix {
            crate::pcre::preg_replace(b"#/[^/]*$#i", b"", php_self, None)
                .map(|(r, _)| r)
                .unwrap_or_else(|_| php_self.to_vec())
        } else if !abspath_fix.is_empty() && find(script_filename, &abspath_fix).is_some() {
            let directory = replace_all_bytes(&script_filename_dir, abspath, b"");
            let mut pat = b"#/".to_vec();
            pat.extend_from_slice(&preg_quote_bytes(&directory, Some(b'#')));
            pat.extend_from_slice(b"/[^/]*$#i");
            crate::pcre::preg_replace(&pat, b"", request_uri, None)
                .map(|(r, _)| r)
                .unwrap_or_else(|_| request_uri.to_vec())
        } else if !script_filename_dir.is_empty()
            && let Some(pos) = find(&abspath_fix, &script_filename_dir)
        {
            let subdirectory = &abspath_fix[pos + script_filename_dir.len()..];
            let mut p = crate::pcre::preg_replace(b"#/[^/]*$#i", b"", request_uri, None)
                .map(|(r, _)| r)
                .unwrap_or_else(|_| request_uri.to_vec());
            p.extend_from_slice(subdirectory);
            p
        } else {
            request_uri.to_vec()
        };

        let mut u = if is_ssl {
            b"https://".to_vec()
        } else {
            b"http://".to_vec()
        };
        u.extend_from_slice(http_host);
        u.extend_from_slice(&path);
        u
    };
    let mut end = url.len();
    while end > 0 && url[end - 1] == b'/' {
        end -= 1;
    }
    url[..end].to_vec()
}

fn replace_all_bytes(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
    if needle.is_empty() {
        return haystack.to_vec();
    }
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i..].starts_with(needle) {
            out.extend_from_slice(replacement);
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    out
}

/// wp-includes/functions.php::is_main_site() (single-site: always true).
pub fn is_main_site(_site_id: Option<i64>, _network_id: Option<i64>) -> bool {
    true
}

/// wp-includes/functions.php::get_main_site_id() (single-site: current blog ID = 1).
pub fn get_main_site_id(_network_id: Option<i64>) -> i64 {
    1
}

/// wp-includes/functions.php::is_main_network() (single-site: always true).
pub fn is_main_network(_network_id: Option<i64>) -> bool {
    true
}

/// wp-includes/functions.php::get_main_network_id() (single-site: 1).
pub fn get_main_network_id() -> i64 {
    1
}

/// wp-includes/functions.php::is_site_meta_supported() (single-site: false).
pub fn is_site_meta_supported() -> bool {
    false
}

/// wp-includes/functions.php::wp_auth_check( $response ).
pub fn wp_auth_check(
    mut response: PhpArray,
    is_user_logged_in: bool,
    login_grace_period: bool,
) -> PhpArray {
    response.insert(
        Key::from_bytes(b"wp-auth-check".to_vec()),
        Value::Bool(is_user_logged_in && !login_grace_period),
    );
    response
}

/// wp-includes/functions.php::get_num_queries().
pub fn get_num_queries(num_queries: i64) -> i64 {
    num_queries
}

/// wp-includes/functions.php::_wp_upload_dir( $time = null ).
#[allow(clippy::too_many_arguments)]
pub fn _wp_upload_dir(
    time: Option<&[u8]>,
    siteurl: &[u8],
    upload_path: &[u8],
    upload_url_path: &[u8],
    uploads_use_yearmonth_folders: bool,
    wp_content_dir: &[u8],
    wp_content_url: &[u8],
    abspath: &[u8],
    current_mysql_time: &[u8],
) -> PhpArray {
    let upload_path = trim_default(upload_path);
    let mut dir = if upload_path.is_empty() || upload_path == b"wp-content/uploads" {
        let mut d = wp_content_dir.to_vec();
        d.extend_from_slice(b"/uploads");
        d
    } else if !upload_path.starts_with(abspath) {
        path_join(abspath, upload_path)
    } else {
        upload_path.to_vec()
    };

    let mut url = if !upload_url_path.is_empty() {
        upload_url_path.to_vec()
    } else if upload_path.is_empty()
        || upload_path == b"wp-content/uploads"
        || upload_path == dir.as_slice()
    {
        let mut u = wp_content_url.to_vec();
        u.extend_from_slice(b"/uploads");
        u
    } else {
        let mut u = trailingslashit_bytes(siteurl);
        u.extend_from_slice(upload_path);
        u
    };

    let basedir = dir.clone();
    let baseurl = url.clone();

    let subdir = if uploads_use_yearmonth_folders {
        let t = match time {
            Some(t) if !t.is_empty() => t,
            _ => current_mysql_time,
        };
        let y = &t[..t.len().min(4)];
        let m = if t.len() > 5 {
            &t[5..t.len().min(7)]
        } else {
            b""
        };
        let mut s = b"/".to_vec();
        s.extend_from_slice(y);
        s.push(b'/');
        s.extend_from_slice(m);
        s
    } else {
        Vec::new()
    };

    dir.extend_from_slice(&subdir);
    url.extend_from_slice(&subdir);

    let mut out = PhpArray::new();
    out.insert(Key::from_bytes(b"path".to_vec()), Value::String(dir));
    out.insert(Key::from_bytes(b"url".to_vec()), Value::String(url));
    out.insert(Key::from_bytes(b"subdir".to_vec()), Value::String(subdir));
    out.insert(Key::from_bytes(b"basedir".to_vec()), Value::String(basedir));
    out.insert(Key::from_bytes(b"baseurl".to_vec()), Value::String(baseurl));
    out.insert(Key::from_bytes(b"error".to_vec()), Value::Bool(false));
    out
}

fn wp_error_get_error_data(properties: &PhpArray, code: &Key) -> Value {
    let Some(Value::Array(data_map)) = properties.get(&Key::from_bytes(b"error_data".to_vec()))
    else {
        return Value::Null;
    };
    data_map.get(code).cloned().unwrap_or(Value::Null)
}

fn php_value_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Int(i) => *i == 0,
        Value::Float(f) => *f == 0.0,
        Value::String(s) => s.is_empty() || s == b"0",
        Value::Array(a) => a.is_empty(),
        Value::Object { .. } => false,
    }
}

/// wp-includes/functions.php::_wp_die_process_input( $message, $title = '', $args = array() ).
pub fn _wp_die_process_input(
    message: &Value,
    title: &[u8],
    args: &Value,
    is_rtl: bool,
    wp_debug_display: bool,
    canonical_charset: impl Fn(&[u8]) -> Vec<u8>,
) -> (Value, Vec<u8>, PhpArray) {
    let mut defaults = PhpArray::new();
    defaults.insert(Key::from_bytes(b"response".to_vec()), Value::Int(0));
    defaults.insert(Key::from_bytes(b"code".to_vec()), Value::String(Vec::new()));
    defaults.insert(Key::from_bytes(b"exit".to_vec()), Value::Bool(true));
    defaults.insert(Key::from_bytes(b"back_link".to_vec()), Value::Bool(false));
    defaults.insert(
        Key::from_bytes(b"link_url".to_vec()),
        Value::String(Vec::new()),
    );
    defaults.insert(
        Key::from_bytes(b"link_text".to_vec()),
        Value::String(Vec::new()),
    );
    defaults.insert(
        Key::from_bytes(b"text_direction".to_vec()),
        Value::String(Vec::new()),
    );
    defaults.insert(
        Key::from_bytes(b"charset".to_vec()),
        Value::String(b"utf-8".to_vec()),
    );
    defaults.insert(
        Key::from_bytes(b"additional_errors".to_vec()),
        Value::Array(PhpArray::new()),
    );

    let mut parsed_args = defaults;
    if let Value::Array(a) = args {
        for (k, v) in a.iter() {
            parsed_args.insert(k.clone(), v.clone());
        }
    }
    let mut out_message = message.clone();
    let mut out_title = title.to_vec();

    if let Value::Object { class, properties } = message
        && class == "WP_Error"
    {
        let errors_map = properties.get(&Key::from_bytes(b"errors".to_vec()));
        let mut flat: Vec<(Key, Value, Value)> = Vec::new();
        if let Some(Value::Array(emap)) = errors_map {
            for (err_code, msgs) in emap.iter() {
                let data = wp_error_get_error_data(properties, err_code);
                if let Value::Array(msg_list) = msgs {
                    for (_, m) in msg_list.iter() {
                        flat.push((err_code.clone(), m.clone(), data.clone()));
                    }
                } else {
                    flat.push((err_code.clone(), msgs.clone(), data));
                }
            }
        }
        if !flat.is_empty() {
            let (first_code, first_msg, first_data) = flat.remove(0);
            out_message = first_msg;
            if parsed_args
                .get(&Key::from_bytes(b"code".to_vec()))
                .is_none_or(php_value_empty)
            {
                let code_val = match &first_code {
                    Key::Int(i) => Value::Int(*i),
                    Key::String(b) => Value::String(b.clone()),
                };
                parsed_args.insert(Key::from_bytes(b"code".to_vec()), code_val);
            }
            if let Value::Array(d) = &first_data {
                if parsed_args
                    .get(&Key::from_bytes(b"response".to_vec()))
                    .is_none_or(php_value_empty)
                    && let Some(st) = d.get(&Key::from_bytes(b"status".to_vec()))
                    && !php_value_empty(st)
                {
                    parsed_args.insert(Key::from_bytes(b"response".to_vec()), st.clone());
                }
                if out_title.is_empty()
                    && let Some(t) = d.get(&Key::from_bytes(b"title".to_vec()))
                    && !php_value_empty(t)
                {
                    out_title = t.to_string_bytes();
                }
                if wp_debug_display
                    && let Some(err) = d.get(&Key::from_bytes(b"error".to_vec()))
                    && !php_value_empty(err)
                {
                    parsed_args.insert(Key::from_bytes(b"error_data".to_vec()), err.clone());
                }
            }
            let mut addl = PhpArray::new();
            for (idx, (c, m, d)) in flat.into_iter().enumerate() {
                let mut item = PhpArray::new();
                let code_val = match c {
                    Key::Int(i) => Value::Int(i),
                    Key::String(b) => Value::String(b),
                };
                item.insert(Key::from_bytes(b"code".to_vec()), code_val);
                item.insert(Key::from_bytes(b"message".to_vec()), m);
                item.insert(Key::from_bytes(b"data".to_vec()), d);
                addl.insert(Key::Int(idx as i64), Value::Array(item));
            }
            parsed_args.insert(
                Key::from_bytes(b"additional_errors".to_vec()),
                Value::Array(addl),
            );
        } else {
            out_message = Value::String(Vec::new());
        }
    }

    if parsed_args
        .get(&Key::from_bytes(b"code".to_vec()))
        .is_none_or(php_value_empty)
    {
        parsed_args.insert(
            Key::from_bytes(b"code".to_vec()),
            Value::String(b"wp_die".to_vec()),
        );
    }
    if parsed_args
        .get(&Key::from_bytes(b"response".to_vec()))
        .is_none_or(php_value_empty)
    {
        parsed_args.insert(Key::from_bytes(b"response".to_vec()), Value::Int(500));
    }
    if out_title.is_empty() || out_title == b"0" {
        out_title = b"WordPress &rsaquo; Error".to_vec();
    }
    let valid_dir = matches!(
        parsed_args.get(&Key::from_bytes(b"text_direction".to_vec())),
        Some(Value::String(s)) if s == b"ltr" || s == b"rtl"
    );
    if !valid_dir {
        parsed_args.insert(
            Key::from_bytes(b"text_direction".to_vec()),
            Value::String(if is_rtl {
                b"rtl".to_vec()
            } else {
                b"ltr".to_vec()
            }),
        );
    }
    if let Some(cs) = parsed_args.get(&Key::from_bytes(b"charset".to_vec()))
        && !php_value_empty(cs)
    {
        let canon = canonical_charset(&cs.to_string_bytes());
        parsed_args.insert(Key::from_bytes(b"charset".to_vec()), Value::String(canon));
    }
    (out_message, out_title, parsed_args)
}

fn die_json_payload(message: Value, parsed_args: &PhpArray) -> Value {
    let mut data_inner = PhpArray::new();
    data_inner.insert(
        Key::from_bytes(b"status".to_vec()),
        parsed_args
            .get(&Key::from_bytes(b"response".to_vec()))
            .cloned()
            .unwrap_or(Value::Null),
    );
    if let Some(ed) = parsed_args.get(&Key::from_bytes(b"error_data".to_vec()))
        && !matches!(ed, Value::Null)
    {
        data_inner.insert(Key::from_bytes(b"error".to_vec()), ed.clone());
    }
    let mut data = PhpArray::new();
    data.insert(
        Key::from_bytes(b"code".to_vec()),
        parsed_args
            .get(&Key::from_bytes(b"code".to_vec()))
            .cloned()
            .unwrap_or(Value::Null),
    );
    data.insert(Key::from_bytes(b"message".to_vec()), message);
    data.insert(Key::from_bytes(b"data".to_vec()), Value::Array(data_inner));
    data.insert(
        Key::from_bytes(b"additional_errors".to_vec()),
        parsed_args
            .get(&Key::from_bytes(b"additional_errors".to_vec()))
            .cloned()
            .unwrap_or_else(|| Value::Array(PhpArray::new())),
    );
    Value::Array(data)
}

/// wp-includes/functions.php::_json_wp_die_handler().
pub fn _json_wp_die_handler(
    message: &Value,
    title: &[u8],
    args: &Value,
    is_rtl: bool,
    wp_debug_display: bool,
    canonical_charset: impl Fn(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let (msg, _, parsed_args) = _wp_die_process_input(
        message,
        title,
        args,
        is_rtl,
        wp_debug_display,
        canonical_charset,
    );
    let payload = die_json_payload(msg, &parsed_args);
    wp_json_encode(&payload, 0, 512).unwrap_or_default()
}

/// wp-includes/functions.php::_jsonp_wp_die_handler().
pub fn _jsonp_wp_die_handler(
    message: &Value,
    title: &[u8],
    args: &Value,
    jsonp_callback: &[u8],
    is_rtl: bool,
    wp_debug_display: bool,
    canonical_charset: impl Fn(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let json = _json_wp_die_handler(
        message,
        title,
        args,
        is_rtl,
        wp_debug_display,
        canonical_charset,
    );
    let mut out = b"/**/".to_vec();
    out.extend_from_slice(jsonp_callback);
    out.push(b'(');
    out.extend_from_slice(&json);
    out.push(b')');
    out
}

fn htmlspecialchars_php(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for &b in s {
        match b {
            b'&' => out.extend_from_slice(b"&amp;"),
            b'"' => out.extend_from_slice(b"&quot;"),
            b'\'' => out.extend_from_slice(b"&#039;"),
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            _ => out.push(b),
        }
    }
    out
}

/// wp-includes/functions.php::_xmlrpc_wp_die_handler().
///
/// Mirrors `_xmlrpc_wp_die_handler( $message, $title = '', $args = array() )`:
/// processes input via `_wp_die_process_input()`, and when `$wp_xmlrpc_server`
/// is present (`has_server == true`), outputs `IXR_Server::output( ( new IXR_Error( $parsed_args['response'], $message ) )->getXml() )`.
#[allow(clippy::too_many_arguments)]
pub fn _xmlrpc_wp_die_handler(
    message: &Value,
    title: &[u8],
    args: &Value,
    is_rtl: bool,
    wp_debug_display: bool,
    has_server: bool,
    blog_charset: &[u8],
    canonical_charset: impl Fn(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let (msg, _, parsed_args) = _wp_die_process_input(
        message,
        title,
        args,
        is_rtl,
        wp_debug_display,
        canonical_charset,
    );
    if !has_server {
        return Vec::new();
    }
    let code_bytes = parsed_args
        .get(&Key::from_bytes(b"response".to_vec()))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let msg_esc = htmlspecialchars_php(&msg.to_string_bytes());
    let mut out = Vec::new();
    if blog_charset.is_empty() || blog_charset == b"0" {
        out.extend_from_slice(b"<?xml version=\"1.0\"?>\n");
    } else {
        out.extend_from_slice(b"<?xml version=\"1.0\" encoding=\"");
        out.extend_from_slice(blog_charset);
        out.extend_from_slice(b"\"?>\n");
    }
    out.extend_from_slice(
        b"<methodResponse>\n  <fault>\n    <value>\n      <struct>\n        <member>\n          <name>faultCode</name>\n          <value><int>",
    );
    out.extend_from_slice(&code_bytes);
    out.extend_from_slice(
        b"</int></value>\n        </member>\n        <member>\n          <name>faultString</name>\n          <value><string>",
    );
    out.extend_from_slice(&msg_esc);
    out.extend_from_slice(
        b"</string></value>\n        </member>\n      </struct>\n    </value>\n  </fault>\n</methodResponse>\n",
    );
    out
}

/// wp-includes/functions.php::_xml_wp_die_handler().
pub fn _xml_wp_die_handler(
    message: &Value,
    title: &[u8],
    args: &Value,
    is_rtl: bool,
    wp_debug_display: bool,
    canonical_charset: impl Fn(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let (msg, title_out, parsed_args) = _wp_die_process_input(
        message,
        title,
        args,
        is_rtl,
        wp_debug_display,
        canonical_charset,
    );
    let msg_esc = htmlspecialchars_php(&msg.to_string_bytes());
    let title_esc = htmlspecialchars_php(&title_out);
    let code_bytes = parsed_args
        .get(&Key::from_bytes(b"code".to_vec()))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let status_bytes = parsed_args
        .get(&Key::from_bytes(b"response".to_vec()))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let mut out = Vec::new();
    out.extend_from_slice(b"<error>\n    <code>");
    out.extend_from_slice(&code_bytes);
    out.extend_from_slice(b"</code>\n    <title><![CDATA[");
    out.extend_from_slice(&title_esc);
    out.extend_from_slice(b"]]></title>\n    <message><![CDATA[");
    out.extend_from_slice(&msg_esc);
    out.extend_from_slice(b"]]></message>\n    <data>\n        <status>");
    out.extend_from_slice(&status_bytes);
    out.extend_from_slice(b"</status>\n    </data>\n</error>\n");
    out
}

/// wp-includes/functions.php::_scalar_wp_die_handler().
pub fn _scalar_wp_die_handler(
    message: &Value,
    title: &[u8],
    args: &Value,
    is_rtl: bool,
    wp_debug_display: bool,
    canonical_charset: impl Fn(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let (msg, _, _) = _wp_die_process_input(
        message,
        title,
        args,
        is_rtl,
        wp_debug_display,
        canonical_charset,
    );
    match msg {
        Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::String(_) => {
            msg.to_string_bytes()
        }
        _ => Vec::new(),
    }
}

/// wp-includes/functions.php::wp_send_json( $response, $status_code = null, $flags = 0 ).
pub fn wp_send_json(response: &Value, flags: i64) -> Vec<u8> {
    wp_json_encode(response, flags, 512).unwrap_or_default()
}

/// wp-includes/functions.php::wp_send_json_success( $value = null, $status_code = null, $flags = 0 ).
pub fn wp_send_json_success(value: Option<&Value>, flags: i64) -> Vec<u8> {
    let mut response = PhpArray::new();
    response.insert(Key::from_bytes(b"success".to_vec()), Value::Bool(true));
    if let Some(v) = value
        && !matches!(v, Value::Null)
    {
        response.insert(Key::from_bytes(b"data".to_vec()), v.clone());
    }
    wp_send_json(&Value::Array(response), flags)
}

/// wp-includes/functions.php::wp_send_json_error( $value = null, $status_code = null, $flags = 0 ).
pub fn wp_send_json_error(value: Option<&Value>, flags: i64) -> Vec<u8> {
    let mut response = PhpArray::new();
    response.insert(Key::from_bytes(b"success".to_vec()), Value::Bool(false));
    if let Some(v) = value
        && !matches!(v, Value::Null)
    {
        if let Value::Object { class, properties } = v
            && class == "WP_Error"
        {
            let mut result = PhpArray::new();
            let mut idx = 0i64;
            if let Some(Value::Array(emap)) = properties.get(&Key::from_bytes(b"errors".to_vec())) {
                for (code, msgs) in emap.iter() {
                    let code_val = match code {
                        Key::Int(i) => Value::Int(*i),
                        Key::String(b) => Value::String(b.clone()),
                    };
                    if let Value::Array(msg_list) = msgs {
                        for (_, msg) in msg_list.iter() {
                            let mut entry = PhpArray::new();
                            entry.insert(Key::from_bytes(b"code".to_vec()), code_val.clone());
                            entry.insert(Key::from_bytes(b"message".to_vec()), msg.clone());
                            result.insert(Key::Int(idx), Value::Array(entry));
                            idx += 1;
                        }
                    }
                }
            }
            response.insert(Key::from_bytes(b"data".to_vec()), Value::Array(result));
        } else {
            response.insert(Key::from_bytes(b"data".to_vec()), v.clone());
        }
    }
    wp_send_json(&Value::Array(response), flags)
}

pub fn untrailingslashit_pub(s: &[u8]) -> Vec<u8> {
    untrailingslashit_bytes(s)
}

pub fn trailingslashit_pub(s: &[u8]) -> Vec<u8> {
    trailingslashit_bytes(s)
}

/// wp-includes/load.php::wp_get_server_protocol().
pub fn wp_get_server_protocol(server_protocol: Option<&[u8]>) -> &'static str {
    match server_protocol {
        Some(b"HTTP/1.1") => "HTTP/1.1",
        Some(b"HTTP/2") => "HTTP/2",
        Some(b"HTTP/2.0") => "HTTP/2.0",
        Some(b"HTTP/3") => "HTTP/3",
        _ => "HTTP/1.0",
    }
}

/// wp-includes/load.php::wp_convert_hr_to_bytes( $value ).
pub fn wp_convert_hr_to_bytes(value: &[u8]) -> i64 {
    let trimmed = php_trim(value);
    let lower: Vec<u8> = trimmed.iter().map(|b| b.to_ascii_lowercase()).collect();
    let bytes = php_intval_str(&lower) as i128;
    let scaled = if lower.contains(&b'g') {
        bytes.saturating_mul(1024 * 1024 * 1024)
    } else if lower.contains(&b'm') {
        bytes.saturating_mul(1024 * 1024)
    } else if lower.contains(&b'k') {
        bytes.saturating_mul(1024)
    } else {
        bytes
    };
    if scaled >= i64::MAX as i128 {
        i64::MAX
    } else if scaled <= i64::MIN as i128 {
        i64::MIN
    } else {
        scaled as i64
    }
}

fn php_trim(s: &[u8]) -> &[u8] {
    let is_ws = |b: u8| matches!(b, b' ' | b'\n' | b'\r' | b'\t' | 0x0b | 0x00);
    let start = s.iter().position(|&b| !is_ws(b)).unwrap_or(s.len());
    let end = s
        .iter()
        .rposition(|&b| !is_ws(b))
        .map(|i| i + 1)
        .unwrap_or(start);
    &s[start..end]
}

fn php_intval_str(s: &[u8]) -> i64 {
    let mut i = 0;
    while i < s.len() && matches!(s[i], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
        i += 1;
    }
    let neg = if i < s.len() && s[i] == b'-' {
        i += 1;
        true
    } else {
        if i < s.len() && s[i] == b'+' {
            i += 1;
        }
        false
    };
    let start = i;
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return 0;
    }
    let digits = &s[start..i];
    let mut acc: u64 = 0;
    for &b in digits {
        let d = (b - b'0') as u64;
        acc = acc.saturating_mul(10).saturating_add(d);
    }
    if neg {
        if acc > i64::MAX as u64 {
            i64::MIN
        } else {
            -(acc as i64)
        }
    } else if acc >= i64::MAX as u64 {
        i64::MAX
    } else {
        acc as i64
    }
}

/// wp-includes/load.php::wp_is_ini_value_changeable( $setting ).
/// INI_USER = 1, INI_ALL = 7.
pub fn wp_is_ini_value_changeable(setting: &[u8], ini_all: Option<&[(Vec<u8>, i64)]>) -> bool {
    let Some(entries) = ini_all else {
        return true;
    };
    for (k, access) in entries {
        if k.as_slice() == setting && (*access == 7 || *access == 1) {
            return true;
        }
    }
    false
}

/// wp-includes/functions.php::send_nosniff_header().
pub fn send_nosniff_header() -> (&'static str, &'static str) {
    ("X-Content-Type-Options", "nosniff")
}

/// A single call frame matching PHP's `debug_backtrace( false )` shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BacktraceFrame {
    pub class: Option<Vec<u8>>,
    pub call_type: Vec<u8>,
    pub function: Vec<u8>,
    pub arg0: Option<Vec<u8>>,
}

/// wp-includes/functions.php::wp_debug_backtrace_summary( $ignore_class = null, $skip_frames = 0, $pretty = true ).
pub fn wp_debug_backtrace_summary(
    trace: &[BacktraceFrame],
    ignore_class: Option<&[u8]>,
    skip_frames: i64,
    pretty: bool,
    wp_content_dir: &[u8],
    abspath: &[u8],
) -> Value {
    let mut skip = skip_frames + 1; // Skip wp_debug_backtrace_summary itself.
    let norm_content = wp_normalize_path(wp_content_dir);
    let norm_abspath = wp_normalize_path(abspath);
    let mut caller: Vec<Vec<u8>> = Vec::new();
    for call in trace {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        if let Some(class) = &call.class {
            if let Some(ignore) = ignore_class
                && ignore == class.as_slice()
            {
                continue;
            }
            let mut s =
                Vec::with_capacity(class.len() + call.call_type.len() + call.function.len());
            s.extend_from_slice(class);
            s.extend_from_slice(&call.call_type);
            s.extend_from_slice(&call.function);
            caller.push(s);
        } else {
            let func = call.function.as_slice();
            if matches!(
                func,
                b"do_action"
                    | b"apply_filters"
                    | b"do_action_ref_array"
                    | b"apply_filters_ref_array"
            ) {
                let arg0 = call.arg0.as_deref().unwrap_or(b"");
                let mut s = Vec::with_capacity(func.len() + arg0.len() + 4);
                s.extend_from_slice(func);
                s.extend_from_slice(b"('");
                s.extend_from_slice(arg0);
                s.extend_from_slice(b"')");
                caller.push(s);
            } else if matches!(
                func,
                b"include" | b"include_once" | b"require" | b"require_once"
            ) {
                let filename = call.arg0.as_deref().unwrap_or(b"");
                let mut norm = wp_normalize_path(filename);
                if !norm_content.is_empty() {
                    norm = bytes_replace(&norm, &norm_content, b"");
                }
                if !norm_abspath.is_empty() {
                    norm = bytes_replace(&norm, &norm_abspath, b"");
                }
                let mut s = Vec::with_capacity(func.len() + norm.len() + 4);
                s.extend_from_slice(func);
                s.extend_from_slice(b"('");
                s.extend_from_slice(&norm);
                s.extend_from_slice(b"')");
                caller.push(s);
            } else {
                caller.push(call.function.clone());
            }
        }
    }
    if pretty {
        caller.reverse();
        let mut out = Vec::new();
        for (i, item) in caller.iter().enumerate() {
            if i > 0 {
                out.extend_from_slice(b", ");
            }
            out.extend_from_slice(item);
        }
        Value::String(out)
    } else {
        let mut arr = PhpArray::new();
        for (i, item) in caller.into_iter().enumerate() {
            arr.insert(Key::Int(i as i64), Value::String(item));
        }
        Value::Array(arr)
    }
}

fn bytes_replace(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
    if needle.is_empty() {
        return haystack.to_vec();
    }
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i..].starts_with(needle) {
            out.extend_from_slice(replacement);
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    out
}

/// wp-includes/functions.php::wp_widgets_add_menu().
pub fn wp_widgets_add_menu(submenu: &mut PhpArray, supports_widgets: bool, is_block_theme: bool) {
    if !supports_widgets {
        return;
    }
    let mut entry = PhpArray::new();
    entry.insert(Key::Int(0), Value::String(b"Widgets".to_vec()));
    entry.insert(Key::Int(1), Value::String(b"edit_theme_options".to_vec()));
    entry.insert(Key::Int(2), Value::String(b"widgets.php".to_vec()));

    let themes_key = Key::from_bytes(b"themes.php".to_vec());
    let mut themes = match submenu.get(&themes_key) {
        Some(Value::Array(a)) => a.clone(),
        _ => PhpArray::new(),
    };
    if is_block_theme {
        let next_key = themes
            .iter()
            .filter_map(|(k, _)| match k {
                Key::Int(i) if *i >= 0 => Some(*i + 1),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        themes.insert(Key::Int(next_key), Value::Array(entry));
    } else {
        themes.insert(Key::Int(8), Value::Array(entry));
    }
    // ksort( $submenu['themes.php'], SORT_NUMERIC )
    let mut pairs: Vec<(Key, Value)> = themes.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    pairs.sort_by(|(a, _), (b, _)| {
        let an = key_as_f64(a);
        let bn = key_as_f64(b);
        an.total_cmp(&bn)
    });
    let mut sorted = PhpArray::new();
    for (k, v) in pairs {
        sorted.insert(k, v);
    }
    submenu.insert(themes_key, Value::Array(sorted));
}

fn key_as_f64(k: &Key) -> f64 {
    match k {
        Key::Int(i) => *i as f64,
        Key::String(b) => Value::String(b.clone()).to_float(),
    }
}

fn cron_has_hook(cron: &PhpArray, hook: &[u8]) -> bool {
    for (ts_key, hooks_val) in cron.iter() {
        if matches!(ts_key, Key::String(s) if s == b"version") {
            continue;
        }
        if let Value::Array(hooks) = hooks_val
            && let Some(Value::Array(events)) = hooks.get(&Key::from_bytes(hook.to_vec()))
            && !events.is_empty()
        {
            return true;
        }
    }
    false
}

fn schedule_recurring_cron(
    installing: bool,
    now: i64,
    recurrence: &[u8],
    interval: i64,
    hook: &[u8],
    cron: &mut PhpArray,
) -> bool {
    if installing || cron_has_hook(cron, hook) {
        return false;
    }
    // md5( serialize( array() ) ) == md5("a:0:{}") == "40cd750bba9870f18aada2478b24840a"
    let sig_key = Key::from_bytes(b"40cd750bba9870f18aada2478b24840a".to_vec());
    let mut event = PhpArray::new();
    event.insert(
        Key::from_bytes(b"schedule".to_vec()),
        Value::String(recurrence.to_vec()),
    );
    event.insert(
        Key::from_bytes(b"args".to_vec()),
        Value::Array(PhpArray::new()),
    );
    event.insert(Key::from_bytes(b"interval".to_vec()), Value::Int(interval));

    let ts_key = Key::Int(now);
    let mut at_ts = match cron.get(&ts_key) {
        Some(Value::Array(a)) => a.clone(),
        _ => PhpArray::new(),
    };
    let hook_key = Key::from_bytes(hook.to_vec());
    let mut by_hook = match at_ts.get(&hook_key) {
        Some(Value::Array(a)) => a.clone(),
        _ => PhpArray::new(),
    };
    by_hook.insert(sig_key, Value::Array(event));
    at_ts.insert(hook_key, Value::Array(by_hook));
    cron.insert(ts_key, Value::Array(at_ts));
    true
}

/// wp-includes/functions.php::wp_schedule_delete_old_privacy_export_files().
pub fn wp_schedule_delete_old_privacy_export_files(
    installing: bool,
    now: i64,
    cron: &mut PhpArray,
) -> bool {
    schedule_recurring_cron(
        installing,
        now,
        b"hourly",
        3600,
        b"wp_privacy_delete_old_export_files",
        cron,
    )
}

/// wp-includes/functions.php::wp_schedule_personal_data_cleanup_requests().
pub fn wp_schedule_personal_data_cleanup_requests(
    installing: bool,
    now: i64,
    cron: &mut PhpArray,
) -> bool {
    schedule_recurring_cron(
        installing,
        now,
        b"daily",
        86400,
        b"wp_privacy_personal_data_cleanup_requests",
        cron,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_keeps_newline_preceded_slash_runs() {
        assert_eq!(wp_normalize_path(b"\n//x"), b"\n//x");
        assert_eq!(wp_normalize_path(b"a\\\\b//c"), b"a/b/c");
        assert_eq!(wp_normalize_path(b"//share//x"), b"//share/x");
        assert_eq!(wp_normalize_path(b"c:\\x"), b"C:/x");
        assert_eq!(wp_normalize_path(b"php://a//b"), b"php://a/b");
    }

    #[test]
    fn duration_and_fuzzy_match() {
        assert_eq!(
            human_readable_duration(b" -01:02:03\n").as_deref(),
            Some("1 hour, 2 minutes, 3 seconds")
        );
        assert_eq!(human_readable_duration(b"60:00"), None);
        assert!(wp_fuzzy_number_match(
            &Value::String(b" 1.5abc".to_vec()),
            &Value::Int(2),
            &Value::Int(1)
        ));
        assert!(!wp_fuzzy_number_match(
            &Value::Float(f64::NAN),
            &Value::Int(0),
            &Value::Int(1)
        ));
    }

    #[test]
    fn validate_file_codes() {
        assert_eq!(validate_file(b"dir/../", &[]), 0);
        assert_eq!(validate_file(b"a/../b", &[]), 1);
        assert_eq!(validate_file(b"C:/x", &[]), 2);
        assert_eq!(validate_file(b"x", &[b"y".to_vec()]), 3);
    }
}
