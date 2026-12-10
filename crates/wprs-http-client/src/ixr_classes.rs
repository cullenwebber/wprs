//! `IXR_Value`, `IXR_Base64`, `IXR_Error`, `IXR_Date` and `IXR_Request`
//! (wp-includes/IXR), as PHP objects: a `Value::Object` per instance.
use crate::requests::{Thrown, zend_type};
use wprs_php::{Key, PhpArray, Value};

fn key(name: &str) -> Key {
    Key::from_bytes(name.as_bytes().to_vec())
}

fn object(class: &str, props: Vec<(&str, Value)>) -> Value {
    let mut properties = PhpArray::new();
    for (name, value) in props {
        properties.insert(key(name), value);
    }
    Value::Object {
        class: class.to_owned(),
        properties,
    }
}

fn prop(object: &Value, name: &str) -> Value {
    match object {
        Value::Object { properties, .. } => {
            properties.get(&key(name)).cloned().unwrap_or(Value::Null)
        }
        _ => Value::Null,
    }
}

fn set_prop(object: &mut Value, name: &str, value: Value) {
    if let Value::Object { properties, .. } = object {
        properties.insert(key(name), value);
    }
}

fn is_class(value: &Value, class: &str) -> bool {
    matches!(value, Value::Object { class: c, .. } if c == class)
}

fn type_error(builtin: &str, position: usize, name: &str, expected: &str, value: &Value) -> Thrown {
    Thrown {
        class: "TypeError",
        message: format!(
            "{builtin}(): Argument #{position} (${name}) must be of type {expected}, {} given",
            zend_type(value)
        ),
    }
}

/// A `string` parameter of an internal function, weakly typed.
fn string_arg(
    builtin: &str,
    position: usize,
    name: &str,
    value: &Value,
) -> Result<Vec<u8>, Thrown> {
    match value {
        Value::Array(_) | Value::Object { .. } => {
            Err(type_error(builtin, position, name, "string", value))
        }
        other => Ok(other.to_string_bytes()),
    }
}

/// `htmlspecialchars( $string )` with the default flags: `ENT_QUOTES | ENT_SUBSTITUTE | ENT_HTML401`.
pub fn htmlspecialchars(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let trail = |c: u8| (0x80..=0xBF).contains(&c);
    let lead = |c: u8| c < 0x80 || (0xC2..=0xF4).contains(&c);
    let mut pos = 0;
    while pos < bytes.len() {
        let c = bytes[pos];
        let avail = bytes.len() - pos;
        let at = |i: usize| bytes.get(pos + i).copied().unwrap_or(0);
        // The length of the character at `pos`, or Err( bytes to skip ) for an error.
        let step: Result<usize, usize> = if c < 0x80 {
            Ok(1)
        } else if c < 0xC2 {
            Err(1)
        } else if c < 0xE0 {
            if avail < 2 {
                Err(1)
            } else if !trail(at(1)) {
                Err(if lead(at(1)) { 1 } else { 2 })
            } else {
                Ok(2)
            }
        } else if c < 0xF0 {
            if avail < 3 || !trail(at(1)) || !trail(at(2)) {
                Err(if avail < 2 || lead(at(1)) {
                    1
                } else if avail < 3 || lead(at(2)) {
                    2
                } else {
                    3
                })
            } else {
                let ch = (u32::from(c & 0x0F) << 12)
                    | (u32::from(at(1) & 0x3F) << 6)
                    | u32::from(at(2) & 0x3F);
                if ch < 0x800 || (0xD800..=0xDFFF).contains(&ch) {
                    Err(3)
                } else {
                    Ok(3)
                }
            }
        } else if c < 0xF5 {
            if avail < 4 || !trail(at(1)) || !trail(at(2)) || !trail(at(3)) {
                Err(if avail < 2 || lead(at(1)) {
                    1
                } else if avail < 3 || lead(at(2)) {
                    2
                } else if avail < 4 || lead(at(3)) {
                    3
                } else {
                    4
                })
            } else {
                let ch = (u32::from(c & 0x07) << 18)
                    | (u32::from(at(1) & 0x3F) << 12)
                    | (u32::from(at(2) & 0x3F) << 6)
                    | u32::from(at(3) & 0x3F);
                if !(0x10000..=0x10FFFF).contains(&ch) {
                    Err(4)
                } else {
                    Ok(4)
                }
            }
        } else {
            Err(1)
        };
        match step {
            Ok(1) => {
                match c {
                    b'&' => out.extend(b"&amp;"),
                    b'<' => out.extend(b"&lt;"),
                    b'>' => out.extend(b"&gt;"),
                    b'"' => out.extend(b"&quot;"),
                    b'\'' => out.extend(b"&#039;"),
                    other => out.push(other),
                }
                pos += 1;
            }
            Ok(n) => {
                out.extend(&bytes[pos..pos + n]);
                pos += n;
            }
            Err(n) => {
                out.extend("\u{FFFD}".as_bytes());
                pos += n.min(avail);
            }
        }
    }
    out
}

/// `IXR_Value::isStruct( $array )`.
pub fn is_struct(array: &Value) -> bool {
    let items = match array {
        Value::Array(items) => items,
        // foreach also walks the public properties of an object.
        Value::Object { properties, .. } => properties,
        _ => return false,
    };
    for (expected, (k, _)) in items.iter().enumerate() {
        let name = match k {
            Key::Int(i) => i.to_string().into_bytes(),
            Key::String(s) => s.clone(),
        };
        if name != expected.to_string().into_bytes() {
            return true;
        }
    }
    false
}

/// `IXR_Value::calculateType()`; an object is replaced by its properties.
pub fn calculate_type(data: &mut Value) -> &'static str {
    match data {
        Value::Bool(_) => "boolean",
        Value::Int(_) => "int",
        Value::Float(_) => "double",
        v if is_class(v, "IXR_Date") => "date",
        v if is_class(v, "IXR_Base64") => "base64",
        Value::Object { properties, .. } => {
            let vars = properties.clone();
            *data = Value::Array(vars);
            "struct"
        }
        Value::Array(_) => {
            if is_struct(data) {
                "struct"
            } else {
                "array"
            }
        }
        _ => "string",
    }
}

fn loosely(kind: &Value, name: &str) -> bool {
    kind.loose_eq(&Value::String(name.as_bytes().to_vec()))
}

/// `new IXR_Value( $data, $type )`.
pub fn new_value(data: &Value, kind: Option<&Value>) -> Result<Value, Thrown> {
    let mut data = data.clone();
    let mut kind = kind.cloned().unwrap_or(Value::Bool(false));
    if !kind.to_bool() {
        kind = Value::String(calculate_type(&mut data).as_bytes().to_vec());
    }
    if loosely(&kind, "struct") {
        if let Value::Object { class, properties } = &data
            && properties.iter().count() > 0
        {
            return Err(Thrown {
                class: "Error",
                message: format!("Cannot use object of type {class} as array"),
            });
        }
        if let Value::Array(items) = &data {
            let mut wrapped = PhpArray::new();
            for (k, v) in items.iter() {
                wrapped.insert(k.clone(), new_value(v, None)?);
            }
            data = Value::Array(wrapped);
        }
    }
    if loosely(&kind, "array") {
        let Value::Array(items) = &data else {
            return Err(type_error("count", 1, "value", "Countable|array", &data));
        };
        let mut result = items.clone();
        let total = items.iter().count() as i64;
        for i in 0..total {
            let item = result.get(&Key::Int(i)).cloned().unwrap_or(Value::Null);
            result.insert(Key::Int(i), new_value(&item, None)?);
        }
        data = Value::Array(result);
    }
    Ok(object("IXR_Value", vec![("data", data), ("type", kind)]))
}

/// `$this->calculateType()` on an existing IXR_Value.
pub fn value_calculate_type(value: &mut Value) -> Value {
    let mut data = prop(value, "data");
    let kind = calculate_type(&mut data);
    set_prop(value, "data", data);
    Value::String(kind.as_bytes().to_vec())
}

/// `IXR_Value::getXml()`: a string, or `false` for an unknown type.
pub fn value_get_xml(value: &Value) -> Result<Value, Thrown> {
    let data = prop(value, "data");
    let kind = prop(value, "type").to_string_bytes();
    let wrap = |tag: &str, inner: Vec<u8>| {
        Ok(Value::String(
            [
                format!("<{tag}>").into_bytes(),
                inner,
                format!("</{tag}>").into_bytes(),
            ]
            .concat(),
        ))
    };
    match kind.as_slice() {
        b"boolean" => wrap(
            "boolean",
            if data.to_bool() {
                b"1".to_vec()
            } else {
                b"0".to_vec()
            },
        ),
        b"int" => wrap("int", to_text(&data)?),
        b"double" => wrap("double", to_text(&data)?),
        b"string" => wrap(
            "string",
            htmlspecialchars(&string_arg("htmlspecialchars", 1, "string", &data)?),
        ),
        b"array" => {
            let mut out = b"<array><data>\n".to_vec();
            if let Value::Array(items) = &data {
                for (_, item) in items.iter() {
                    out.extend(b"  <value>");
                    out.extend(xml_of(item)?);
                    out.extend(b"</value>\n");
                }
            }
            out.extend(b"</data></array>");
            Ok(Value::String(out))
        }
        b"struct" => {
            let mut out = b"<struct>\n".to_vec();
            if let Value::Array(items) = &data {
                for (name, item) in items.iter() {
                    let name = match name {
                        Key::Int(i) => i.to_string().into_bytes(),
                        Key::String(s) => s.clone(),
                    };
                    out.extend(b"  <member><name>");
                    out.extend(htmlspecialchars(&name));
                    out.extend(b"</name><value>");
                    out.extend(xml_of(item)?);
                    out.extend(b"</value></member>\n");
                }
            }
            out.extend(b"</struct>");
            Ok(Value::String(out))
        }
        b"date" | b"base64" => member_xml(&data),
        _ => Ok(Value::Bool(false)),
    }
}

/// `(string) $value`, which an object without `__toString()` cannot do.
fn to_text(value: &Value) -> Result<Vec<u8>, Thrown> {
    match value {
        Value::Object { class, .. } => Err(Thrown {
            class: "Error",
            message: format!("Object of class {class} could not be converted to string"),
        }),
        Value::Array(_) => Ok(b"Array".to_vec()),
        other => Ok(other.to_string_bytes()),
    }
}

/// `$item->getXml()` on an element of an array or struct.
fn xml_of(item: &Value) -> Result<Vec<u8>, Thrown> {
    if is_class(item, "IXR_Value") {
        Ok(value_get_xml(item)?.to_string_bytes())
    } else {
        Err(Thrown {
            class: "Error",
            message: format!("Call to a member function getXml() on {}", zend_type(item)),
        })
    }
}

/// `$this->data->getXml()` for a date or base64 value.
fn member_xml(data: &Value) -> Result<Value, Thrown> {
    if is_class(data, "IXR_Date") {
        Ok(date_get_xml(data))
    } else if is_class(data, "IXR_Base64") {
        base64_get_xml(data)
    } else {
        Err(Thrown {
            class: "Error",
            message: format!("Call to a member function getXml() on {}", zend_type(data)),
        })
    }
}

/// `new IXR_Base64( $data )`.
pub fn new_base64(data: &Value) -> Value {
    object("IXR_Base64", vec![("data", data.clone())])
}

/// `IXR_Base64::getXml()`.
pub fn base64_get_xml(value: &Value) -> Result<Value, Thrown> {
    use base64::Engine;
    let data = string_arg("base64_encode", 1, "string", &prop(value, "data"))?;
    let mut out = b"<base64>".to_vec();
    out.extend(
        base64::engine::general_purpose::STANDARD
            .encode(data)
            .into_bytes(),
    );
    out.extend(b"</base64>");
    Ok(Value::String(out))
}

/// `new IXR_Error( $code, $message )`.
pub fn new_error(code: &Value, message: &Value) -> Result<Value, Thrown> {
    let message = htmlspecialchars(&string_arg("htmlspecialchars", 1, "string", message)?);
    Ok(object(
        "IXR_Error",
        vec![("code", code.clone()), ("message", Value::String(message))],
    ))
}

/// `IXR_Error::getXml()`.
pub fn error_get_xml(error: &Value) -> Result<Value, Thrown> {
    let code = to_text(&prop(error, "code"))?;
    let message = to_text(&prop(error, "message"))?;
    let mut out = b"<methodResponse>\n  <fault>\n    <value>\n      <struct>\n        <member>\n          <name>faultCode</name>\n          <value><int>".to_vec();
    out.extend(code);
    out.extend(b"</int></value>\n        </member>\n        <member>\n          <name>faultString</name>\n          <value><string>");
    out.extend(message);
    out.extend(b"</string></value>\n        </member>\n      </struct>\n    </value>\n  </fault>\n</methodResponse>\n");
    Ok(Value::String(out))
}

fn text(bytes: Vec<u8>) -> Value {
    Value::String(bytes)
}

/// An int argument of an internal function: numeric strings, bools, null and integral-ish floats.
fn int_arg(
    builtin: &str,
    position: usize,
    name: &str,
    expected: &str,
    value: &Value,
) -> Result<i64, Thrown> {
    let fail = || type_error(builtin, position, name, expected, value);
    let float_ok = |f: f64| f.is_finite() && f >= i64::MIN as f64 && f < i64::MAX as f64;
    match value {
        Value::Null => Ok(0),
        Value::Bool(b) => Ok(i64::from(*b)),
        Value::Int(i) => Ok(*i),
        Value::Float(f) if float_ok(*f) => Ok(f.trunc() as i64),
        Value::String(_) => match value.numeric_value() {
            Some(Value::Int(i)) => Ok(i),
            Some(Value::Float(f)) if float_ok(f) => Ok(f.trunc() as i64),
            _ => Err(fail()),
        },
        _ => Err(fail()),
    }
}

fn is_numeric(value: &Value) -> bool {
    match value {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(_) => value.numeric_value().is_some(),
        _ => false,
    }
}

/// `new IXR_Date( $time )`.
pub fn new_date(time: &Value) -> Result<Value, Thrown> {
    let mut date = object(
        "IXR_Date",
        vec![
            ("year", Value::Null),
            ("month", Value::Null),
            ("day", Value::Null),
            ("hour", Value::Null),
            ("minute", Value::Null),
            ("second", Value::Null),
            ("timezone", Value::Null),
        ],
    );
    if is_numeric(time) {
        date_parse_timestamp(&mut date, time)?;
    } else {
        date_parse_iso(&mut date, time)?;
    }
    Ok(date)
}

/// `IXR_Date::parseTimestamp( $timestamp )`.
pub fn date_parse_timestamp(date: &mut Value, timestamp: &Value) -> Result<(), Thrown> {
    let ts = int_arg("gmdate", 2, "timestamp", "?int", timestamp)?;
    for (name, format) in [
        ("year", "Y"),
        ("month", "m"),
        ("day", "d"),
        ("hour", "H"),
        ("minute", "i"),
        ("second", "s"),
    ] {
        let formatted = wprs_php::date::gmdate(format, ts).unwrap_or_default();
        set_prop(date, name, text(formatted.into_bytes()));
    }
    set_prop(date, "timezone", text(Vec::new()));
    Ok(())
}

fn sub(bytes: &[u8], offset: usize, length: Option<usize>) -> Vec<u8> {
    if offset > bytes.len() {
        return Vec::new();
    }
    let rest = &bytes[offset..];
    match length {
        Some(l) => rest[..l.min(rest.len())].to_vec(),
        None => rest.to_vec(),
    }
}

/// `IXR_Date::parseIso( $iso )`.
pub fn date_parse_iso(date: &mut Value, iso: &Value) -> Result<(), Thrown> {
    let iso = string_arg("substr", 1, "string", iso)?;
    set_prop(date, "year", text(sub(&iso, 0, Some(4))));
    set_prop(date, "month", text(sub(&iso, 4, Some(2))));
    set_prop(date, "day", text(sub(&iso, 6, Some(2))));
    set_prop(date, "hour", text(sub(&iso, 9, Some(2))));
    set_prop(date, "minute", text(sub(&iso, 12, Some(2))));
    set_prop(date, "second", text(sub(&iso, 15, Some(2))));
    set_prop(date, "timezone", text(sub(&iso, 17, None)));
    Ok(())
}

/// `IXR_Date::getIso()`.
pub fn date_get_iso(date: &Value) -> Vec<u8> {
    let part = |name: &str| prop(date, name).to_string_bytes();
    [
        part("year"),
        part("month"),
        part("day"),
        b"T".to_vec(),
        part("hour"),
        b":".to_vec(),
        part("minute"),
        b":".to_vec(),
        part("second"),
        part("timezone"),
    ]
    .concat()
}

/// `IXR_Date::getXml()`.
pub fn date_get_xml(date: &Value) -> Value {
    let mut out = b"<dateTime.iso8601>".to_vec();
    out.extend(date_get_iso(date));
    out.extend(b"</dateTime.iso8601>");
    Value::String(out)
}

/// Days from 1970-01-01 to the first of `month` (1-12) in `year`.
fn days_from_civil(year: i64, month: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `IXR_Date::getTimestamp()`: `mktime()` in UTC.
pub fn date_get_timestamp(date: &Value) -> Result<Value, Thrown> {
    let hour = int_arg("mktime", 1, "hour", "int", &prop(date, "hour"))?;
    let minute = int_arg("mktime", 2, "minute", "?int", &prop(date, "minute"))?;
    let second = int_arg("mktime", 3, "second", "?int", &prop(date, "second"))?;
    let month = int_arg("mktime", 4, "month", "?int", &prop(date, "month"))?;
    let day = int_arg("mktime", 5, "day", "?int", &prop(date, "day"))?;
    let mut year = int_arg("mktime", 6, "year", "?int", &prop(date, "year"))?;
    if (0..70).contains(&year) {
        year += 2000;
    } else if (70..=100).contains(&year) {
        year += 1900;
    }
    let total_months = year * 12 + (month - 1);
    let (year, month) = (total_months.div_euclid(12), total_months.rem_euclid(12) + 1);
    let days = days_from_civil(year, month) + (day - 1);
    Ok(Value::Int(
        days * 86_400 + hour * 3600 + minute * 60 + second,
    ))
}

/// `new IXR_Request( $method, $args )`.
pub fn new_request(method: &Value, args: &Value) -> Result<Value, Thrown> {
    let mut xml = b"<?xml version=\"1.0\"?>\n<methodCall>\n<methodName>".to_vec();
    xml.extend(to_text(method)?);
    xml.extend(b"</methodName>\n<params>\n");
    if let Value::Array(items) = args {
        for (_, arg) in items.iter() {
            xml.extend(b"<param><value>");
            let value = new_value(arg, None)?;
            xml.extend(value_get_xml(&value)?.to_string_bytes());
            xml.extend(b"</value></param>\n");
        }
    }
    xml.extend(b"</params></methodCall>");
    Ok(object(
        "IXR_Request",
        vec![
            ("method", method.clone()),
            ("args", args.clone()),
            ("xml", Value::String(xml)),
        ],
    ))
}

/// `IXR_Request::getLength()`.
pub fn request_get_length(request: &Value) -> Value {
    Value::Int(prop(request, "xml").to_string_bytes().len() as i64)
}

/// Maximum container (`<array><data>` / `<struct>`) nesting depth allowed in XML-RPC payloads.
pub const MAX_XMLRPC_NESTING_DEPTH: usize = 64;

/// `IXR_Message`: an XML-RPC message and the expat handlers that fill it in.
#[derive(Clone, Debug)]
pub struct Message {
    pub message: Value,
    pub message_type: Value,
    pub fault_code: Value,
    pub fault_string: Value,
    pub method_name: Vec<u8>,
    pub params: PhpArray,
    arraystructs: Vec<PhpArray>,
    arraystructstypes: Vec<&'static str>,
    current_struct_name: Vec<Vec<u8>>,
    current_tag: Value,
    current_tag_contents: Value,
    /// `unset( $this->_parser )` has run.
    parser_unset: bool,
    /// Set when container nesting exceeds [`MAX_XMLRPC_NESTING_DEPTH`].
    depth_exceeded: bool,
}

/// `base64_decode( $data )`, not strict: characters outside the alphabet are skipped.
fn base64_decode(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut state = 0;
    let mut pending: u8 = 0;
    for &b in data {
        if b == b'=' {
            continue;
        }
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        match state % 4 {
            0 => pending = value << 2,
            1 => {
                out.push(pending | (value >> 4));
                pending = (value & 0x0f) << 4;
            }
            2 => {
                out.push(pending | (value >> 2));
                pending = (value & 0x03) << 6;
            }
            _ => out.push(pending | value),
        }
        state += 1;
    }
    out
}

fn trimmed(bytes: &[u8]) -> Vec<u8> {
    crate::ixr::php_trim(bytes).to_vec()
}

impl Message {
    /// `new IXR_Message( $message )`.
    pub fn new(message: &Value) -> Message {
        Message {
            message: message.clone(),
            message_type: Value::Bool(false),
            fault_code: Value::Bool(false),
            fault_string: Value::Bool(false),
            method_name: Vec::new(),
            params: PhpArray::new(),
            arraystructs: Vec::new(),
            arraystructstypes: Vec::new(),
            current_struct_name: Vec::new(),
            current_tag: Value::Null,
            current_tag_contents: Value::Null,
            parser_unset: false,
            depth_exceeded: false,
        }
    }

    /// `get_object_vars( $message )`.
    pub fn properties(&self) -> Value {
        let list = |items: Vec<Value>| {
            let mut out = PhpArray::new();
            for (i, item) in items.into_iter().enumerate() {
                out.insert(Key::Int(i as i64), item);
            }
            Value::Array(out)
        };
        let mut out = PhpArray::new();
        let mut put = |name: &str, value: Value| out.insert(key(name), value);
        put("message", self.message.clone());
        put("messageType", self.message_type.clone());
        put("faultCode", self.fault_code.clone());
        put("faultString", self.fault_string.clone());
        put("methodName", Value::String(self.method_name.clone()));
        put("params", Value::Array(self.params.clone()));
        put(
            "_arraystructs",
            list(
                self.arraystructs
                    .iter()
                    .cloned()
                    .map(Value::Array)
                    .collect(),
            ),
        );
        put(
            "_arraystructstypes",
            list(
                self.arraystructstypes
                    .iter()
                    .map(|t| Value::String(t.as_bytes().to_vec()))
                    .collect(),
            ),
        );
        put(
            "_currentStructName",
            list(
                self.current_struct_name
                    .iter()
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
        put("_param", Value::Null);
        put("_value", Value::Null);
        put("_currentTag", self.current_tag.clone());
        put("_currentTagContents", self.current_tag_contents.clone());
        if !self.parser_unset {
            put("_parser", Value::Null);
        }
        Value::Array(out)
    }

    /// `tag_open( $parser, $tag, $attr )`.
    pub fn tag_open(&mut self, tag: &[u8]) {
        if self.depth_exceeded {
            return;
        }
        self.current_tag_contents = Value::String(Vec::new());
        self.current_tag = Value::String(tag.to_vec());
        match tag {
            b"methodCall" | b"methodResponse" | b"fault" => {
                self.message_type = Value::String(tag.to_vec());
            }
            b"data" => {
                if self.arraystructs.len() >= MAX_XMLRPC_NESTING_DEPTH {
                    self.depth_exceeded = true;
                    return;
                }
                self.arraystructstypes.push("array");
                self.arraystructs.push(PhpArray::new());
            }
            b"struct" => {
                if self.arraystructs.len() >= MAX_XMLRPC_NESTING_DEPTH {
                    self.depth_exceeded = true;
                    return;
                }
                self.arraystructstypes.push("struct");
                self.arraystructs.push(PhpArray::new());
            }
            _ => {}
        }
    }

    /// `cdata( $parser, $cdata )`.
    pub fn cdata(&mut self, cdata: &[u8]) {
        let mut contents = self.current_tag_contents.to_string_bytes();
        contents.extend(cdata);
        self.current_tag_contents = Value::String(contents);
    }

    /// `tag_close( $parser, $tag )`.
    pub fn tag_close(&mut self, tag: &[u8]) -> Result<(), Thrown> {
        let contents = self.current_tag_contents.to_string_bytes();
        let mut value: Option<Value> = None;
        match tag {
            b"int" | b"i4" => value = Some(Value::Int(Value::String(trimmed(&contents)).to_int())),
            b"double" => value = Some(Value::Float(Value::String(trimmed(&contents)).to_float())),
            b"string" => value = Some(Value::String(trimmed(&contents))),
            b"dateTime.iso8601" => {
                value = Some(new_date(&Value::String(trimmed(&contents)))?);
            }
            b"value" => {
                if !trimmed(&contents).is_empty() {
                    value = Some(Value::String(contents.clone()));
                }
            }
            b"boolean" => value = Some(Value::Bool(Value::String(trimmed(&contents)).to_bool())),
            b"base64" => value = Some(Value::String(base64_decode(&contents))),
            b"data" | b"struct" => {
                value = Some(self.arraystructs.pop().map_or(Value::Null, Value::Array));
                self.arraystructstypes.pop();
            }
            b"member" => {
                self.current_struct_name.pop();
            }
            b"name" => self.current_struct_name.push(trimmed(&contents)),
            b"methodName" => self.method_name = trimmed(&contents),
            _ => {}
        }
        if let Some(value) = value {
            if let Some(top) = self.arraystructs.last_mut() {
                if self.arraystructstypes.last() == Some(&"struct") {
                    let name = self.current_struct_name.last().cloned().unwrap_or_default();
                    top.insert(Key::from_bytes(name), value);
                } else {
                    let next = top
                        .iter()
                        .filter_map(|(k, _)| match k {
                            Key::Int(i) => Some(*i + 1),
                            _ => None,
                        })
                        .max()
                        .unwrap_or(0)
                        .max(0);
                    top.insert(Key::Int(next), value);
                }
            } else {
                let next = self
                    .params
                    .iter()
                    .filter_map(|(k, _)| match k {
                        Key::Int(i) => Some(*i + 1),
                        _ => None,
                    })
                    .max()
                    .unwrap_or(0)
                    .max(0);
                self.params.insert(Key::Int(next), value);
            }
        }
        self.current_tag_contents = Value::String(Vec::new());
        Ok(())
    }

    /// `parse()` with default limits (no hooks).
    pub fn parse(&mut self) -> Result<bool, Thrown> {
        self.parse_with_limits(Some(30_000), 262_144)
    }

    /// `parse()` applying WordPress `xmlrpc_element_limit` and `xmlrpc_chunk_parsing_size` filters.
    pub fn parse_with_hooks<C: wprs_hooks::HookContext>(
        &mut self,
        ctx: &mut C,
    ) -> Result<bool, Thrown> {
        let element_limit =
            wprs_hooks::apply_filters(ctx, "xmlrpc_element_limit", Value::Int(30_000), &[])
                .to_int();
        let limit_opt = (element_limit > 0).then_some(element_limit as usize);
        // Apply chunk size filter only after header/root/element-limit checks,
        // matching wp-includes/IXR/class-IXR-message.php order.
        let source = string_arg("substr", 1, "string", &self.message)?;
        let head_len = source.len().min(100);
        let mut next = crate::ixr::strip_xml_declaration(&source[..head_len]);
        next.extend(&source[head_len..]);
        let mut message = crate::ixr::php_trim(&next).to_vec();
        self.message = Value::String(message.clone());
        if message.is_empty() {
            return Ok(false);
        }
        let head_len = message.len().min(200);
        let mut next = crate::ixr::strip_doctype(&message[..head_len]);
        next.extend(&message[head_len..]);
        message = crate::ixr::php_trim(&next).to_vec();
        self.message = Value::String(message.clone());
        if message.is_empty() {
            return Ok(false);
        }
        let first = &message[..message.len().min(20)];
        let root_len = first
            .iter()
            .position(|b| matches!(b, b'>' | b' ' | b'\t' | b'\r' | b'\n'))
            .unwrap_or(first.len());
        let root = &message[..root_len];
        if !matches!(root, b"<methodCall" | b"<methodResponse" | b"<fault") {
            return Ok(false);
        }
        if let Some(lim) = limit_opt
            && 2 * lim < message.iter().filter(|b| **b == b'<').count()
        {
            return Ok(false);
        }
        let chunk_size =
            wprs_hooks::apply_filters(ctx, "xmlrpc_chunk_parsing_size", Value::Int(262_144), &[])
                .to_int();
        self.parse_body(&message, chunk_size)
    }

    fn parse_with_limits(
        &mut self,
        element_limit: Option<usize>,
        chunk_size: i64,
    ) -> Result<bool, Thrown> {
        let source = string_arg("substr", 1, "string", &self.message)?;
        let head_len = source.len().min(100);
        let mut next = crate::ixr::strip_xml_declaration(&source[..head_len]);
        next.extend(&source[head_len..]);
        let mut message = crate::ixr::php_trim(&next).to_vec();
        self.message = Value::String(message.clone());
        if message.is_empty() {
            return Ok(false);
        }
        let head_len = message.len().min(200);
        let mut next = crate::ixr::strip_doctype(&message[..head_len]);
        next.extend(&message[head_len..]);
        message = crate::ixr::php_trim(&next).to_vec();
        self.message = Value::String(message.clone());
        if message.is_empty() {
            return Ok(false);
        }
        let first = &message[..message.len().min(20)];
        let root_len = first
            .iter()
            .position(|b| matches!(b, b'>' | b' ' | b'\t' | b'\r' | b'\n'))
            .unwrap_or(first.len());
        let root = &message[..root_len];
        if !matches!(root, b"<methodCall" | b"<methodResponse" | b"<fault") {
            return Ok(false);
        }
        if let Some(lim) = element_limit
            && 2 * lim < message.iter().filter(|b| **b == b'<').count()
        {
            return Ok(false);
        }
        self.parse_body(&message, chunk_size)
    }

    fn parse_body(&mut self, message: &[u8], chunk_size: i64) -> Result<bool, Thrown> {
        if chunk_size <= 0 {
            self.parser_unset = true;
            return Ok(false);
        }
        // The chunked read: the message is consumed before the parser finishes.
        self.message = Value::String(Vec::new());
        self.depth_exceeded = false;
        let ok = {
            struct Feed<'a>(&'a mut Message, Option<Thrown>);
            impl crate::ixr::XmlHandler for Feed<'_> {
                fn open(&mut self, name: &str) {
                    if self.1.is_none() && !self.0.depth_exceeded {
                        self.0.tag_open(name.as_bytes());
                    }
                }
                fn text(&mut self, text: &[u8]) {
                    if self.1.is_none() && !self.0.depth_exceeded {
                        self.0.cdata(text);
                    }
                }
                fn close(&mut self, name: &str) {
                    if self.1.is_none()
                        && !self.0.depth_exceeded
                        && let Err(e) = self.0.tag_close(name.as_bytes())
                    {
                        self.1 = Some(e);
                    }
                }
            }
            let mut feed = Feed(self, None);
            let ok = crate::ixr::scan_xml(message, &mut feed);
            if let Some(e) = feed.1 {
                return Err(e);
            }
            ok
        };
        self.parser_unset = true;
        if !ok || self.depth_exceeded {
            return Ok(false);
        }
        if self.message_type == Value::String(b"fault".to_vec()) {
            let first = self
                .params
                .get(&Key::Int(0))
                .cloned()
                .unwrap_or(Value::Null);
            let (code, string) = match &first {
                Value::Array(a) => (
                    a.get(&key("faultCode")).cloned().unwrap_or(Value::Null),
                    a.get(&key("faultString")).cloned().unwrap_or(Value::Null),
                ),
                Value::String(_) => {
                    return Err(Thrown {
                        class: "TypeError",
                        message: "Cannot access offset of type string on string".into(),
                    });
                }
                _ => (Value::Null, Value::Null),
            };
            self.fault_code = code;
            self.fault_string = string;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_nested_array_xml(depth: usize) -> Vec<u8> {
        let mut xml =
            b"<methodCall><methodName>pingback.ping</methodName><params><param><value>".to_vec();
        for _ in 0..depth {
            xml.extend_from_slice(b"<array><data><value>");
        }
        xml.extend_from_slice(b"<string>x</string>");
        for _ in 0..depth {
            xml.extend_from_slice(b"</value></data></array>");
        }
        xml.extend_from_slice(b"</value></param></params></methodCall>");
        xml
    }

    #[test]
    fn message_parse_enforces_nesting_depth_limit() {
        let ok_xml = build_nested_array_xml(MAX_XMLRPC_NESTING_DEPTH);
        let mut msg = Message::new(&Value::String(ok_xml));
        assert!(msg.parse().unwrap());

        let too_deep_xml = build_nested_array_xml(MAX_XMLRPC_NESTING_DEPTH + 1);
        let mut msg = Message::new(&Value::String(too_deep_xml));
        assert!(!msg.parse().unwrap());

        // Extreme nesting (e.g., 2000 levels) must fail cleanly without stack overflow.
        let extreme_xml = build_nested_array_xml(2000);
        let mut msg = Message::new(&Value::String(extreme_xml));
        assert!(!msg.parse().unwrap());
    }
}
