//! SPEC §5.3 replacement for wp-includes/functions.php::maybe_serialize and
//! maybe_unserialize. Structured data uses JSON; PHP serialization is not read.

use crate::{Key, Value};
use serde_json::{Map, Number, Value as Json};
use std::{error::Error, fmt};

#[derive(Debug)]
pub enum StorageError {
    InvalidUtf8(std::str::Utf8Error),
    NonFiniteFloat,
    TooDeep,
    Json(serde_json::Error),
    PhpUnserialize(String),
}

impl fmt::Display for StorageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8(error) => {
                write!(formatter, "Invalid UTF-8 in structured value: {error}")
            }
            Self::NonFiniteFloat => formatter.write_str("Nonfinite float in structured value"),
            Self::TooDeep => {
                formatter.write_str("Stored JSON exceeds the 511-container read limit")
            }
            Self::Json(error) => write!(formatter, "Stored JSON encoding failed: {error}"),
            Self::PhpUnserialize(error) => {
                write!(formatter, "PHP unserialize failed: {error}")
            }
        }
    }
}

impl Error for StorageError {}

/// Adaptation of wp-includes/functions.php::maybe_unserialize per SPEC §5.3.
/// Decode exactly one JSON document only when its first byte is `{`, `[` or `"`.
/// Numeric text, leading whitespace, malformed JSON and PHP serialization remain
/// byte strings. Object keys use PHP integer-key coercion and insertion order.
pub fn decode_stored(bytes: &[u8]) -> Value {
    match guarded_json(bytes) {
        Some(json) => Value::from_json(json),
        None => Value::String(bytes.to_vec()),
    }
}

/// Adaptation of wp-includes/functions.php::maybe_serialize per SPEC §5.3.
/// Scalars retain PHP database text. Strings that would decode are JSON-quoted
/// once, so the reader restores their original bytes. Objects become data maps
/// with a recorded class name, matching the harness/import representation.
pub fn encode_stored(value: &Value) -> Result<Vec<u8>, StorageError> {
    match value {
        Value::Null | Value::Bool(false) => Ok(Vec::new()),
        Value::Bool(true) => Ok(b"1".to_vec()),
        Value::Int(value) => Ok(value.to_string().into_bytes()),
        Value::Float(value) => Ok(php_float_text(*value).into_bytes()),
        Value::String(bytes) if guarded_json(bytes).is_none() => Ok(bytes.clone()),
        Value::String(_) | Value::Array(_) | Value::Object { .. } => {
            let json = as_json(value, 0)?;
            let mut bytes = Vec::new();
            let mut encoder = serde_json::Serializer::new(&mut bytes);
            serde::Serialize::serialize(&json, serde_stacker::Serializer::new(&mut encoder))
                .map_err(StorageError::Json)?;
            Ok(bytes)
        }
    }
}

fn guarded_json(bytes: &[u8]) -> Option<Json> {
    if !matches!(bytes.first(), Some(b'{' | b'[' | b'"')) {
        return None;
    }
    // PHP json_decode's default depth is 512: at most 511 nested containers.
    // Bound depth before removing serde's lower default recursion limit.
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for byte in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'[' | b'{' => {
                    depth += 1;
                    if depth >= 512 {
                        return None;
                    }
                }
                b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    decoder.disable_recursion_limit();
    let value =
        serde::Deserialize::deserialize(serde_stacker::Deserializer::new(&mut decoder)).ok()?;
    decoder.end().ok()?;
    Some(value)
}

fn as_json(value: &Value, depth: usize) -> Result<Json, StorageError> {
    stacker::maybe_grow(64 * 1024, 2 * 1024 * 1024, || as_json_inner(value, depth))
}

fn as_json_inner(value: &Value, depth: usize) -> Result<Json, StorageError> {
    let text = |bytes: &[u8]| {
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(StorageError::InvalidUtf8)
    };
    match value {
        Value::Null => Ok(Json::Null),
        Value::Bool(value) => Ok(Json::Bool(*value)),
        Value::Int(value) => Ok(Json::Number((*value).into())),
        Value::Float(value) => Number::from_f64(*value)
            .map(Json::Number)
            .ok_or(StorageError::NonFiniteFloat),
        Value::String(bytes) => Ok(Json::String(text(bytes)?)),
        Value::Array(array) => {
            if depth >= 511 {
                return Err(StorageError::TooDeep);
            }
            let list = array
                .iter()
                .enumerate()
                .all(|(i, (key, _))| matches!(key, Key::Int(index) if *index == i as i64));
            if list {
                array
                    .iter()
                    .map(|(_, value)| as_json(value, depth + 1))
                    .collect::<Result<Vec<_>, _>>()
                    .map(Json::Array)
            } else {
                let mut map = Map::new();
                for (key, value) in array.iter() {
                    let key = match key {
                        Key::Int(key) => key.to_string(),
                        Key::String(bytes) => text(bytes)?,
                    };
                    map.insert(key, as_json(value, depth + 1)?);
                }
                Ok(Json::Object(map))
            }
        }
        Value::Object { class, properties } => {
            if depth >= 511 {
                return Err(StorageError::TooDeep);
            }
            let mut map = Map::new();
            map.insert("__php_class".into(), Json::String(class.clone()));
            map.insert(
                "__php_properties".into(),
                as_json(&Value::Array(properties.clone()), depth + 1)?,
            );
            Ok(Json::Object(map))
        }
    }
}

/// (string) $float with PHP 8.3's default precision=14.
pub fn php_float_string(value: f64) -> String {
    php_float_text(value)
}

// PHP 8.3's default precision=14 scalar cast, also used by database string binds.
// JSON encoding retains full precision independently of this scalar format.
fn php_float_text(value: f64) -> String {
    if value.is_nan() {
        return "NAN".into();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-INF"
        } else {
            "INF"
        }
        .into();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let scientific = format!("{:.13e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').expect("scientific format");
    let exponent: i32 = exponent.parse().expect("scientific exponent");
    let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
    if !(-4..14).contains(&exponent) {
        let fraction = if mantissa.contains('.') { "" } else { ".0" };
        return format!("{sign}{mantissa}{fraction}E{exponent:+}");
    }
    let digits = mantissa.replace('.', "");
    let point = exponent + 1;
    if point <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat((-point) as usize))
    } else if point as usize >= digits.len() {
        format!(
            "{sign}{digits}{}",
            "0".repeat(point as usize - digits.len())
        )
    } else {
        let (whole, fraction) = digits.split_at(point as usize);
        format!("{sign}{whole}.{fraction}")
    }
}

/// PHP serialize() of a stored value, for files WordPress's tools read
/// (WXR exports write structured meta PHP-serialized, SPEC §6.19). Decoded
/// `{"__php_class", "__php_properties"}` maps become objects. Floats use
/// serialize_precision -1 (the shortest round-trip form).
pub fn php_serialize(value: &Value) -> Result<Vec<u8>, StorageError> {
    let mut out = Vec::new();
    write_serialized(value, &mut out, 0)?;
    Ok(out)
}

fn serialized_float(value: f64) -> Result<String, StorageError> {
    if !value.is_finite() {
        return Err(StorageError::NonFiniteFloat);
    }
    if value == 0.0 {
        return Ok(if value.is_sign_negative() { "-0" } else { "0" }.into());
    }
    // Shortest round-trip digits, then zend_gcvt()'s layout at precision 17.
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').expect("scientific format");
    let exponent: i32 = exponent.parse().expect("scientific exponent");
    if !(-4..17).contains(&exponent) {
        let fraction = if mantissa.contains('.') { "" } else { ".0" };
        return Ok(format!("{sign}{mantissa}{fraction}E{exponent:+}"));
    }
    let digits = mantissa.replace('.', "");
    let point = exponent + 1;
    Ok(if point <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat((-point) as usize))
    } else if point as usize >= digits.len() {
        format!(
            "{sign}{digits}{}",
            "0".repeat(point as usize - digits.len())
        )
    } else {
        let (whole, fraction) = digits.split_at(point as usize);
        format!("{sign}{whole}.{fraction}")
    })
}

fn write_key(key: &Key, out: &mut Vec<u8>) {
    match key {
        Key::Int(n) => out.extend(format!("i:{n};").into_bytes()),
        Key::String(s) => {
            out.extend(format!("s:{}:\"", s.len()).into_bytes());
            out.extend(s);
            out.extend(b"\";");
        }
    }
}

fn write_serialized(value: &Value, out: &mut Vec<u8>, depth: usize) -> Result<(), StorageError> {
    if depth >= 511 {
        return Err(StorageError::TooDeep);
    }
    match value {
        Value::Null => out.extend(b"N;"),
        Value::Bool(b) => out.extend(if *b { b"b:1;" } else { b"b:0;" }),
        Value::Int(n) => out.extend(format!("i:{n};").into_bytes()),
        Value::Float(f) => out.extend(format!("d:{};", serialized_float(*f)?).into_bytes()),
        Value::String(s) => {
            out.extend(format!("s:{}:\"", s.len()).into_bytes());
            out.extend(s);
            out.extend(b"\";");
        }
        Value::Array(array) => {
            let class = array.get(&Key::String(b"__php_class".to_vec()));
            let properties = array.get(&Key::String(b"__php_properties".to_vec()));
            if let (Some(Value::String(class)), Some(Value::Array(properties))) =
                (class, properties)
                && array.iter().count() == 2
            {
                let class = String::from_utf8_lossy(class).into_owned();
                return write_object(&class, properties, out, depth);
            }
            out.extend(format!("a:{}:{{", array.iter().count()).into_bytes());
            for (key, item) in array.iter() {
                write_key(key, out);
                write_serialized(item, out, depth + 1)?;
            }
            out.push(b'}');
        }
        Value::Object { class, properties } => write_object(class, properties, out, depth)?,
    }
    Ok(())
}

fn write_object(
    class: &str,
    properties: &crate::PhpArray,
    out: &mut Vec<u8>,
    depth: usize,
) -> Result<(), StorageError> {
    out.extend(
        format!(
            "O:{}:\"{class}\":{}:{{",
            class.len(),
            properties.iter().count()
        )
        .into_bytes(),
    );
    for (key, item) in properties.iter() {
        write_key(key, out);
        write_serialized(item, out, depth + 1)?;
    }
    out.push(b'}');
    Ok(())
}

/// WordPress `wp-includes/functions.php::is_serialized( $data, $strict )`.
pub fn is_serialized(data: &[u8], strict: bool) -> bool {
    let data = php_trim_bytes(data);
    if data == b"N;" {
        return true;
    }
    if data.len() < 4 {
        return false;
    }
    if data[1] != b':' {
        return false;
    }
    if strict {
        let last = *data.last().expect("len >= 4");
        if last != b';' && last != b'}' {
            return false;
        }
    } else {
        let semicolon = data.iter().position(|&b| b == b';');
        let brace = data.iter().position(|&b| b == b'}');
        if semicolon.is_none() && brace.is_none() {
            return false;
        }
        if let Some(pos) = semicolon
            && pos < 3
        {
            return false;
        }
        if let Some(pos) = brace
            && pos < 4
        {
            return false;
        }
    }
    match data[0] {
        b's' => {
            if strict {
                if data[data.len() - 2] != b'"' {
                    return false;
                }
            } else if !data.contains(&b'"') {
                return false;
            }
            matches_count_prefix(&data[2..])
        }
        b'a' | b'O' | b'E' => matches_count_prefix(&data[2..]),
        b'b' | b'i' | b'd' => matches_scalar_serialized(&data[2..], strict),
        _ => false,
    }
}

fn php_trim_bytes(mut bytes: &[u8]) -> &[u8] {
    while let Some(&b) = bytes.first() {
        if matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0B) {
            bytes = &bytes[1..];
        } else {
            break;
        }
    }
    while let Some(&b) = bytes.last() {
        if matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0B) {
            bytes = &bytes[..bytes.len() - 1];
        } else {
            break;
        }
    }
    bytes
}

/// Matches `/^[0-9]+:/`.
fn matches_count_prefix(rest: &[u8]) -> bool {
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && rest.get(digits) == Some(&b':')
}

/// Matches `/^[0-9.E+-]+;$/` (strict) or `/^[0-9.E+-]+;/` (non-strict).
fn matches_scalar_serialized(rest: &[u8], strict: bool) -> bool {
    let len = rest
        .iter()
        .take_while(|&&b| b.is_ascii_digit() || matches!(b, b'.' | b'E' | b'+' | b'-'))
        .count();
    if len == 0 || rest.get(len) != Some(&b';') {
        return false;
    }
    !strict || len + 1 == rest.len()
}

/// PHP `unserialize()` reader for WXR import and test tooling (SPEC §5.3).
/// Never instantiates classes: serialized objects become `Value::Object { class, properties }`.
/// Rejects custom `C:`/`E:` payloads, trailing bytes, cyclic references, and nesting >= 511.
pub fn php_unserialize(bytes: &[u8]) -> Result<Value, StorageError> {
    let mut parser = PhpUnserializer::new(bytes);
    let (value, _cost) = parser.parse_value(0)?;
    if parser.pos != parser.src.len() {
        return Err(StorageError::PhpUnserialize(format!(
            "trailing bytes at offset {}",
            parser.pos
        )));
    }
    Ok(value)
}

/// PHP 8.3+ `unserialize()`: bytes after the first complete value only
/// raise a warning, and the value is still returned.
pub fn php_unserialize_prefix(bytes: &[u8]) -> Result<Value, StorageError> {
    let mut parser = PhpUnserializer::new(bytes);
    let (value, _cost) = parser.parse_value(0)?;
    Ok(value)
}

/// WordPress `maybe_unserialize()` for PHP-serialized WXR meta values (SPEC §6.19).
/// If `is_serialized(bytes, true)` is false, returns `Value::String(bytes.to_vec())`.
/// If true, attempts `php_unserialize(trim(bytes))`, returning `Value::Bool(false)`
/// on malformed input (matching `@unserialize(trim($data))`).
pub fn maybe_unserialize_php(bytes: &[u8]) -> Value {
    if is_serialized(bytes, true) {
        let trimmed = php_trim_bytes(bytes);
        php_unserialize(trimmed).unwrap_or(Value::Bool(false))
    } else {
        Value::String(bytes.to_vec())
    }
}

const MAX_UNSERIALIZE_STRING_PREALLOC: usize = 64 * 1024;
const MIN_UNSERIALIZE_BYTES_BUDGET: usize = 1024 * 1024;
const MAX_UNSERIALIZE_BYTES_BUDGET: usize = 32 * 1024 * 1024;
const MIN_UNSERIALIZE_NODES_BUDGET: usize = 16_384;
const MAX_UNSERIALIZE_NODES_BUDGET: usize = 500_000;

#[derive(Clone, Copy, Default)]
struct ValueCost {
    nodes: usize,
    bytes: usize,
}

struct PhpUnserializer<'a> {
    src: &'a [u8],
    pos: usize,
    /// 1-based PHP var_hash table for `r:` / `R:` backreferences, paired with materialized cost.
    /// `None` indicates an in-progress container (detects self-cycles).
    vars: Vec<Option<(Value, ValueCost)>>,
    nodes_used: usize,
    bytes_used: usize,
    max_nodes: usize,
    max_bytes: usize,
}

impl<'a> PhpUnserializer<'a> {
    fn new(src: &'a [u8]) -> Self {
        let max_bytes = src
            .len()
            .saturating_mul(64)
            .max(MIN_UNSERIALIZE_BYTES_BUDGET)
            .min(
                src.len()
                    .saturating_mul(2)
                    .max(MAX_UNSERIALIZE_BYTES_BUDGET),
            );
        let max_nodes = src
            .len()
            .saturating_mul(16)
            .max(MIN_UNSERIALIZE_NODES_BUDGET)
            .min(src.len().max(MAX_UNSERIALIZE_NODES_BUDGET));
        Self {
            src,
            pos: 0,
            vars: Vec::new(),
            nodes_used: 0,
            bytes_used: 0,
            max_nodes,
            max_bytes,
        }
    }

    fn charge(&mut self, cost: ValueCost) -> Result<(), StorageError> {
        self.nodes_used = self.nodes_used.saturating_add(cost.nodes);
        self.bytes_used = self.bytes_used.saturating_add(cost.bytes);
        if self.nodes_used > self.max_nodes || self.bytes_used > self.max_bytes {
            return Err(self.err("unserialize complexity/memory budget exceeded"));
        }
        Ok(())
    }
    fn err(&self, msg: impl Into<String>) -> StorageError {
        StorageError::PhpUnserialize(format!("{} at byte {}", msg.into(), self.pos))
    }

    fn rest(&self) -> &'a [u8] {
        &self.src[self.pos..]
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), StorageError> {
        if self.rest().first() == Some(&expected) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.err(format!("expected '{}'", expected as char)))
        }
    }

    fn read_until(&mut self, delim: u8) -> Result<&'a [u8], StorageError> {
        let Some(idx) = self.rest().iter().position(|&b| b == delim) else {
            return Err(self.err(format!("missing '{}'", delim as char)));
        };
        let slice = &self.rest()[..idx];
        self.pos += idx + 1;
        Ok(slice)
    }

    fn read_usize(&mut self, delim: u8) -> Result<usize, StorageError> {
        let raw = self.read_until(delim)?;
        if raw.is_empty() || !raw.iter().all(u8::is_ascii_digit) {
            return Err(self.err("expected unsigned decimal length"));
        }
        std::str::from_utf8(raw)
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or_else(|| self.err("length out of range"))
    }

    fn read_string_payload(&mut self, escaped: bool) -> Result<Vec<u8>, StorageError> {
        let len = self.read_usize(b':')?;
        self.expect_byte(b'"')?;
        let out = if !escaped {
            if self.rest().len() < len {
                return Err(self.err("truncated string payload"));
            }
            let bytes = self.rest()[..len].to_vec();
            self.pos += len;
            bytes
        } else {
            if self.rest().len() < len {
                return Err(self.err("truncated escaped string payload"));
            }
            let mut bytes = Vec::with_capacity(len.min(MAX_UNSERIALIZE_STRING_PREALLOC));
            for _ in 0..len {
                let Some(&b) = self.rest().first() else {
                    return Err(self.err("truncated escaped string payload"));
                };
                self.pos += 1;
                if b == b'\\' {
                    if self.rest().len() < 2 {
                        return Err(self.err("truncated hex escape in S: string"));
                    }
                    let hex = std::str::from_utf8(&self.rest()[..2])
                        .map_err(|_| self.err("invalid hex escape"))?;
                    let val =
                        u8::from_str_radix(hex, 16).map_err(|_| self.err("invalid hex escape"))?;
                    self.pos += 2;
                    bytes.push(val);
                } else {
                    bytes.push(b);
                }
            }
            bytes
        };
        self.expect_byte(b'"')?;
        Ok(out)
    }

    fn parse_key(&mut self) -> Result<Key, StorageError> {
        let Some(&tag) = self.rest().first() else {
            return Err(self.err("unexpected EOF reading key"));
        };
        self.pos += 1;
        self.expect_byte(b':')?;
        match tag {
            b'i' => {
                let raw = self.read_until(b';')?;
                let n = parse_php_serialized_int(raw)
                    .ok_or_else(|| self.err("invalid integer array key"))?;
                Ok(Key::Int(n))
            }
            b's' | b'S' => {
                let bytes = self.read_string_payload(tag == b'S')?;
                self.expect_byte(b';')?;
                Ok(Key::from_bytes(bytes))
            }
            _ => Err(self.err(format!("invalid array/object key tag '{}'", tag as char))),
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<(Value, ValueCost), StorageError> {
        stacker::maybe_grow(64 * 1024, 2 * 1024 * 1024, || self.parse_value_inner(depth))
    }

    fn parse_value_inner(&mut self, depth: usize) -> Result<(Value, ValueCost), StorageError> {
        if depth >= 511 {
            return Err(StorageError::TooDeep);
        }
        let Some(&tag) = self.rest().first() else {
            return Err(self.err("unexpected EOF"));
        };
        self.pos += 1;
        match tag {
            b'N' => {
                self.expect_byte(b';')?;
                let cost = ValueCost {
                    nodes: 1,
                    bytes: 16,
                };
                self.charge(cost)?;
                self.vars.push(Some((Value::Null, cost)));
                Ok((Value::Null, cost))
            }
            b'b' => {
                self.expect_byte(b':')?;
                let raw = self.read_until(b';')?;
                let v = match raw {
                    b"0" => Value::Bool(false),
                    b"1" => Value::Bool(true),
                    _ => return Err(self.err("invalid bool value")),
                };
                let cost = ValueCost {
                    nodes: 1,
                    bytes: 16,
                };
                self.charge(cost)?;
                self.vars.push(Some((v.clone(), cost)));
                Ok((v, cost))
            }
            b'i' => {
                self.expect_byte(b':')?;
                let raw = self.read_until(b';')?;
                let n = parse_php_serialized_int(raw)
                    .ok_or_else(|| self.err("invalid integer value"))?;
                let v = Value::Int(n);
                let cost = ValueCost {
                    nodes: 1,
                    bytes: 16,
                };
                self.charge(cost)?;
                self.vars.push(Some((v.clone(), cost)));
                Ok((v, cost))
            }
            b'd' => {
                self.expect_byte(b':')?;
                let raw = self.read_until(b';')?;
                let f = parse_php_serialized_float(raw)
                    .ok_or_else(|| self.err("invalid float value"))?;
                let v = Value::Float(f);
                let cost = ValueCost {
                    nodes: 1,
                    bytes: 16,
                };
                self.charge(cost)?;
                self.vars.push(Some((v.clone(), cost)));
                Ok((v, cost))
            }
            b's' | b'S' => {
                self.expect_byte(b':')?;
                let bytes = self.read_string_payload(tag == b'S')?;
                self.expect_byte(b';')?;
                let cost = ValueCost {
                    nodes: 1,
                    bytes: 32usize.saturating_add(bytes.len()),
                };
                self.charge(cost)?;
                let v = Value::String(bytes);
                self.vars.push(Some((v.clone(), cost)));
                Ok((v, cost))
            }
            b'a' => {
                self.expect_byte(b':')?;
                let count = self.read_usize(b':')?;
                self.expect_byte(b'{')?;
                // Every array entry requires at least 6 bytes in serialized form (e.g. `i:0;N;`).
                if count > self.rest().len() / 6 {
                    return Err(self.err("truncated array payload"));
                }
                let mut total = ValueCost {
                    nodes: 1,
                    bytes: 64,
                };
                self.charge(total)?;
                let slot = self.vars.len();
                self.vars.push(None);
                let mut array = crate::PhpArray::new();
                for _ in 0..count {
                    let key = self.parse_key()?;
                    let key_bytes = match &key {
                        Key::Int(_) => 16,
                        Key::String(b) => 32usize.saturating_add(b.len()),
                    };
                    self.charge(ValueCost {
                        nodes: 0,
                        bytes: key_bytes,
                    })?;
                    let (val, val_cost) = self.parse_value(depth + 1)?;
                    total.nodes = total.nodes.saturating_add(val_cost.nodes);
                    total.bytes = total
                        .bytes
                        .saturating_add(key_bytes)
                        .saturating_add(val_cost.bytes);
                    array.insert(key, val);
                }
                self.expect_byte(b'}')?;
                let v = Value::Array(array);
                self.vars[slot] = Some((v.clone(), total));
                Ok((v, total))
            }
            b'O' => {
                self.expect_byte(b':')?;
                let class_bytes = self.read_string_payload(false)?;
                self.expect_byte(b':')?;
                let count = self.read_usize(b':')?;
                self.expect_byte(b'{')?;
                if count > self.rest().len() / 6 {
                    return Err(self.err("truncated object payload"));
                }
                let class = String::from_utf8(class_bytes)
                    .map_err(|e| StorageError::InvalidUtf8(e.utf8_error()))?;
                let mut total = ValueCost {
                    nodes: 1,
                    bytes: 64usize.saturating_add(class.len()),
                };
                self.charge(total)?;
                let slot = self.vars.len();
                self.vars.push(None);
                let mut properties = crate::PhpArray::new();
                for _ in 0..count {
                    let key = self.parse_key()?;
                    let key_bytes = match &key {
                        Key::Int(_) => 16,
                        Key::String(b) => 32usize.saturating_add(b.len()),
                    };
                    self.charge(ValueCost {
                        nodes: 0,
                        bytes: key_bytes,
                    })?;
                    let (val, val_cost) = self.parse_value(depth + 1)?;
                    total.nodes = total.nodes.saturating_add(val_cost.nodes);
                    total.bytes = total
                        .bytes
                        .saturating_add(key_bytes)
                        .saturating_add(val_cost.bytes);
                    properties.insert(key, val);
                }
                self.expect_byte(b'}')?;
                let v = Value::Object { class, properties };
                self.vars[slot] = Some((v.clone(), total));
                Ok((v, total))
            }
            b'r' | b'R' => {
                self.expect_byte(b':')?;
                let raw = self.read_until(b';')?;
                let id = parse_php_serialized_int(raw)
                    .ok_or_else(|| self.err("invalid reference id"))?;
                if id <= 0 {
                    return Err(self.err("non-positive reference id"));
                }
                let entry = self
                    .vars
                    .get((id - 1) as usize)
                    .ok_or_else(|| self.err("reference id out of range"))?;
                let Some((target_ref, target_cost)) = entry.as_ref() else {
                    return Err(self.err("cyclic reference in serialized data"));
                };
                let target_cost = *target_cost;
                if tag == b'r' && !matches!(target_ref, Value::Object { .. }) {
                    // PHP's `r:` (object reference) fails unless it names an object.
                    return Err(self.err("object reference to a non-object"));
                }
                // Charge full cloned cost BEFORE cloning to stop exponential reference bombs.
                self.charge(target_cost)?;
                let target = self.vars[(id - 1) as usize]
                    .as_ref()
                    .expect("checked above")
                    .0
                    .clone();
                if tag == b'r' {
                    self.vars.push(Some((target.clone(), target_cost)));
                }
                Ok((target, target_cost))
            }
            _ => Err(self.err(format!("unsupported serialized tag '{}'", tag as char))),
        }
    }
}

fn parse_php_serialized_int(raw: &[u8]) -> Option<i64> {
    if raw.is_empty() {
        return None;
    }
    let digits = match raw[0] {
        b'+' | b'-' => &raw[1..],
        _ => raw,
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    // ZEND_STRTOL saturates out-of-range values.
    Some(
        std::str::from_utf8(raw)
            .ok()?
            .parse::<i64>()
            .unwrap_or(if raw[0] == b'-' { i64::MIN } else { i64::MAX }),
    )
}

fn parse_php_serialized_float(raw: &[u8]) -> Option<f64> {
    let s = std::str::from_utf8(raw).ok()?;
    match s {
        "INF" => Some(f64::INFINITY),
        "-INF" => Some(f64::NEG_INFINITY),
        "NAN" => Some(f64::NAN),
        _ => {
            if s.is_empty() || s.bytes().any(|b| b.is_ascii_whitespace()) {
                return None;
            }
            let f = s.parse::<f64>().ok()?;
            (!f.is_nan()).then_some(f)
        }
    }
}

#[cfg(test)]
mod php_unserialize_tests {
    use super::*;
    use crate::PhpArray;

    #[test]
    fn round_trips_scalars_arrays_and_objects() {
        let mut inner = PhpArray::new();
        inner.insert(Key::Int(0), Value::String(b"hello \"world\"".to_vec()));
        inner.insert(Key::String(b"ratio".to_vec()), Value::Float(12.75));
        inner.insert(Key::String(b"flag".to_vec()), Value::Bool(true));
        inner.insert(Key::String(b"none".to_vec()), Value::Null);
        let mut props = PhpArray::new();
        props.insert(Key::String(b"id".to_vec()), Value::Int(7));
        inner.insert(
            Key::String(b"obj".to_vec()),
            Value::Object {
                class: "stdClass".into(),
                properties: props,
            },
        );
        let val = Value::Array(inner);
        let ser = php_serialize(&val).expect("serialize");
        let back = php_unserialize(&ser).expect("unserialize");
        assert_eq!(back, val);
    }

    #[test]
    fn handles_references_and_escaped_strings() {
        // PHP 8 only lets `r:` name an object; `R:` may name any value.
        assert!(php_unserialize(br#"a:2:{i:0;s:3:"foo";i:1;r:2;}"#).is_err());
        let v = php_unserialize(br#"a:2:{i:0;s:3:"foo";i:1;R:2;}"#).expect("ref");
        let Value::Array(arr) = v else {
            panic!("expected array");
        };
        assert_eq!(arr.get(&Key::Int(0)), Some(&Value::String(b"foo".to_vec())));
        assert_eq!(arr.get(&Key::Int(1)), Some(&Value::String(b"foo".to_vec())));

        let s = php_unserialize(br#"S:3:"a\00b";"#).expect("S string");
        assert_eq!(s, Value::String(b"a\x00b".to_vec()));
    }

    #[test]
    fn rejects_invalid_and_cyclic_inputs() {
        assert!(php_unserialize(b"a:1:{i:0;r:1;}").is_err());
        assert!(php_unserialize(b"i:1;extra").is_err());
        assert!(php_unserialize(b"C:3:\"Foo\":2:{hi}").is_err());
        assert!(php_unserialize(b"s:5:\"hi\";").is_err());
    }

    #[test]
    fn is_serialized_matches_wp_rules() {
        assert!(is_serialized(b"N;", true));
        assert!(is_serialized(b"a:0:{}", true));
        assert!(is_serialized(b"s:4:\"test\";", true));
        assert!(is_serialized(b"  i:42;\n", true));
        assert!(!is_serialized(b"hello", true));
        assert!(!is_serialized(b"a:0:{} trailing", true));
        assert!(is_serialized(b"a:0:{} trailing", false));
    }

    #[test]
    fn rejects_oom_string_and_container_lengths() {
        assert!(php_unserialize(br#"S:9999999999:"";"#).is_err());
        assert!(php_unserialize(br#"S:9999999999:""#).is_err());
        assert!(php_unserialize(br#"s:9999999999:"";"#).is_err());
        assert!(php_unserialize(b"a:9999999999:{}").is_err());
        assert!(php_unserialize(br#"O:8:"stdClass":9999999999:{}"#).is_err());
    }

    #[test]
    fn rejects_exponential_reference_amplification() {
        // Build a 30-level `R:` billion-laughs DAG:
        // slot 1: outer array
        // slot 2: base array (slots 3, 4 are its leaf strings)
        // slot 5: [R:2, R:2], slot 6: [R:5, R:5], ..., slot 34: [R:33, R:33]
        let mut payload = String::from(r#"a:31:{i:0;a:2:{i:0;s:4:"aaaa";i:1;s:4:"bbbb";}"#);
        let mut prev_id = 2usize;
        for (idx, next_id) in (1..=30).zip(5usize..) {
            payload.push_str(&format!("i:{idx};a:2:{{i:0;R:{prev_id};i:1;R:{prev_id};}}"));
            prev_id = next_id;
        }
        payload.push('}');
        assert!(php_unserialize(payload.as_bytes()).is_err());

        // Same attack via `r:` object references:
        // slot 1: outer array
        // slot 2: base stdClass (slot 3: "aaaa")
        // slot 4: stdClass { a: r:2 (slot 5), b: r:2 (slot 6) }
        // slot 7: stdClass { a: r:4 (slot 8), b: r:4 (slot 9) } ...
        let mut obj_payload = String::from(r#"a:31:{i:0;O:8:"stdClass":1:{s:1:"x";s:4:"aaaa";}"#);
        let mut prev_obj_id = 2usize;
        let mut next_obj_id = 4usize;
        for idx in 1..=30 {
            obj_payload.push_str(&format!(
                r#"i:{idx};O:8:"stdClass":2:{{s:1:"a";r:{prev_obj_id};s:1:"b";r:{prev_obj_id};}}"#
            ));
            prev_obj_id = next_obj_id;
            next_obj_id += 3;
        }
        obj_payload.push('}');
        assert!(php_unserialize(obj_payload.as_bytes()).is_err());
    }

    #[test]
    fn unserializes_large_legitimate_wordpress_array() {
        let mut arr = PhpArray::new();
        for i in 0..2000 {
            let mut item = PhpArray::new();
            item.insert(
                Key::String(b"title".to_vec()),
                Value::String(format!("Menu Item {i}").into_bytes()),
            );
            item.insert(
                Key::String(b"url".to_vec()),
                Value::String(format!("https://example.com/item-{i}/").into_bytes()),
            );
            arr.insert(Key::Int(i), Value::Array(item));
        }
        let val = Value::Array(arr);
        let ser = php_serialize(&val).expect("serialize");
        let back = php_unserialize(&ser).expect("large legitimate payload should parse");
        assert_eq!(back, val);
    }
}
