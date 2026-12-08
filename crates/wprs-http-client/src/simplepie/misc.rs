//! `SimplePie\Misc`: the string helpers that need no registry or network.
use super::super::requests::{Thrown, zend_type};
use wprs_php::{Key, PhpArray, Value};

const MISC: &str = "SimplePie\\Misc";

/// A `string` parameter as a weakly typed call passes it.
pub fn string_param(
    function: &str,
    position: usize,
    name: &str,
    value: &Value,
) -> Result<Vec<u8>, Thrown> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Int(_) | Value::Float(_) | Value::Bool(_) => Ok(value.to_string_bytes()),
        other => Err(type_error(function, position, name, "string", other)),
    }
}

/// An `int` parameter as a weakly typed call passes it.
pub fn int_param(
    function: &str,
    position: usize,
    name: &str,
    value: &Value,
) -> Result<i64, Thrown> {
    match value {
        Value::Int(i) => Ok(*i),
        Value::Bool(b) => Ok(i64::from(*b)),
        // A fractional float is deprecated but still truncated.
        Value::Float(f) if f.is_finite() => Ok(f.trunc() as i64),
        Value::String(s) => {
            let text = String::from_utf8_lossy(s);
            match text.trim().parse::<i64>() {
                Ok(i)
                    if !s.is_empty()
                        && s.iter()
                            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b' ')) =>
                {
                    Ok(i)
                }
                _ => Err(type_error(function, position, name, "int", value)),
            }
        }
        other => Err(type_error(function, position, name, "int", other)),
    }
}

fn type_error(
    function: &str,
    position: usize,
    name: &str,
    expected: &str,
    value: &Value,
) -> Thrown {
    Thrown {
        class: "TypeError",
        message: format!(
            "{MISC}::{function}(): Argument #{position} (${name}) must be of type {expected}, {} given",
            zend_type(value)
        ),
    }
}

/// `codepoint_to_utf8( $codepoint )`: `None` is `false`.
pub fn codepoint_to_utf8(codepoint: i64) -> Option<Vec<u8>> {
    let cp = codepoint;
    Some(if cp < 0 {
        return None;
    } else if cp <= 0x7f {
        vec![cp as u8]
    } else if cp <= 0x7ff {
        vec![(0xc0 | (cp >> 6)) as u8, (0x80 | (cp & 0x3f)) as u8]
    } else if cp <= 0xffff {
        vec![
            (0xe0 | (cp >> 12)) as u8,
            (0x80 | ((cp >> 6) & 0x3f)) as u8,
            (0x80 | (cp & 0x3f)) as u8,
        ]
    } else if cp <= 0x10ffff {
        vec![
            (0xf0 | (cp >> 18)) as u8,
            (0x80 | ((cp >> 12) & 0x3f)) as u8,
            (0x80 | ((cp >> 6) & 0x3f)) as u8,
            (0x80 | (cp & 0x3f)) as u8,
        ]
    } else {
        vec![0xEF, 0xBF, 0xBD]
    })
}

/// `is_remote_uri( $uri )`.
pub fn is_remote_uri(uri: &[u8]) -> bool {
    matches!(
        wprs_php::pcre::preg_match(b"/^https?:\\/\\//i", uri),
        Ok(Some(_))
    )
}

/// `space_separated_tokens( $string )`.
pub fn space_separated_tokens(string: &[u8]) -> Vec<Vec<u8>> {
    let space = |b: &u8| matches!(b, 0x20 | 0x09 | 0x0A | 0x0B | 0x0C | 0x0D);
    let mut position = string.iter().take_while(|b| space(b)).count();
    let mut tokens = Vec::new();
    while position < string.len() {
        let len = string[position..].iter().take_while(|b| !space(b)).count();
        tokens.push(string[position..position + len].to_vec());
        position += len;
        position += string[position..].iter().take_while(|b| space(b)).count();
    }
    tokens
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|at| at + from)
}

/// `strip_comments( $data )`.
pub fn strip_comments(data: &[u8]) -> Vec<u8> {
    let mut data = data.to_vec();
    let mut output = Vec::new();
    while let Some(start) = find(&data, b"<!--", 0) {
        output.extend_from_slice(&data[..start]);
        match find(&data, b"-->", start) {
            Some(end) => data = data[end + 3..].to_vec(),
            None => data.clear(),
        }
    }
    output.extend(data);
    output
}

/// `time_hms( $seconds )`.
pub fn time_hms(seconds: i64) -> Vec<u8> {
    let mut time = String::new();
    let hours = (seconds as f64 / 3600.0).floor();
    let remainder = seconds % 3600;
    if hours > 0.0 {
        time.push_str(&format!("{hours}:"));
    }
    let minutes = (remainder as f64 / 60.0).floor();
    let seconds = remainder % 60;
    let minutes = if minutes < 10.0 && hours > 0.0 {
        format!("0{minutes}")
    } else {
        format!("{minutes}")
    };
    let seconds = if seconds < 10 {
        format!("0{seconds}")
    } else {
        format!("{seconds}")
    };
    time.push_str(&format!("{minutes}:{seconds}"));
    time.into_bytes()
}

/// `uncomment_rfc822( $string )`.
pub fn uncomment_rfc822(string: &[u8]) -> Vec<u8> {
    let length = string.len();
    let mut position = 0usize;
    let mut depth = 0i64;
    let mut output = Vec::new();
    while position < length {
        let Some(pos) = find(string, b"(", position) else {
            break;
        };
        output.extend_from_slice(&string[position..pos]);
        position = pos + 1;
        // $string[-1] is the last byte when the parenthesis is the first one.
        let escaped = string[if pos == 0 { length - 1 } else { pos - 1 }] == b'\\';
        if !escaped {
            depth += 1;
            while depth != 0 && position < length {
                position += string[position..]
                    .iter()
                    .take_while(|b| !matches!(b, b'(' | b')'))
                    .count();
                if position > 0 && string[position - 1] == b'\\' {
                    position += 1;
                    continue;
                } else if let Some(c) = string.get(position) {
                    match c {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    position += 1;
                } else {
                    break;
                }
            }
        } else {
            output.push(b'(');
        }
    }
    output.extend_from_slice(string.get(position..).unwrap_or_default());
    output
}

fn lower_trim(bytes: &[u8]) -> Vec<u8> {
    wprs_php::functions::trim_default(bytes).to_ascii_lowercase()
}

fn attribute(attribs: &PhpArray, name: &str) -> Option<Vec<u8>> {
    match attribs.get(&Key::from_bytes(Vec::new())) {
        Some(Value::Array(inner)) => match inner.get(&Key::from_bytes(name.as_bytes().to_vec())) {
            Some(Value::Null) | None => None,
            Some(v) => Some(v.to_string_bytes()),
        },
        _ => None,
    }
}

/// `atom_03_construct_type( $attribs )`.
pub fn atom_03_construct_type(attribs: &PhpArray) -> i64 {
    let mode = match attribute(attribs, "mode") {
        Some(m) if lower_trim(&m) == b"base64" => 8,
        _ => 0,
    };
    match attribute(attribs, "type") {
        Some(t) => match lower_trim(&t).as_slice() {
            b"text" | b"text/plain" => 1 | mode,
            b"html" | b"text/html" => 2 | mode,
            b"xhtml" | b"application/xhtml+xml" => 4 | mode,
            _ => mode,
        },
        None => 1 | mode,
    }
}

/// `atom_10_construct_type( $attribs )`.
pub fn atom_10_construct_type(attribs: &PhpArray) -> i64 {
    match attribute(attribs, "type") {
        Some(t) => match lower_trim(&t).as_slice() {
            b"text" => 1,
            b"html" => 2,
            b"xhtml" => 4,
            _ => 0,
        },
        None => 1,
    }
}

/// `parse_mime( $mime )`.
pub fn parse_mime(mime: &[u8]) -> Vec<u8> {
    match mime.iter().position(|b| *b == b';') {
        None => wprs_php::functions::trim_default(mime).to_vec(),
        Some(pos) => wprs_php::functions::trim_default(&mime[..pos]).to_vec(),
    }
}

/// `percent_encoding_normalization( $match )` for the match `%XX`.
pub fn percent_encoding_normalization(matched: &[u8]) -> Vec<u8> {
    let hex = matched.get(1..).unwrap_or_default();
    let integer = hex
        .iter()
        .filter_map(|b| (*b as char).to_digit(16))
        .fold(0u32, |acc, d| acc * 16 + d);
    if (0x41..=0x5A).contains(&integer)
        || (0x61..=0x7A).contains(&integer)
        || (0x30..=0x39).contains(&integer)
        || matches!(integer, 0x2D | 0x2E | 0x5F | 0x7E)
    {
        return vec![integer as u8];
    }
    matched.to_ascii_uppercase()
}

/// `parse_str( $str )`: name => list of values (`Value::Null` for no `=`).
pub fn parse_str(input: &[u8]) -> PhpArray {
    let mut out = PhpArray::new();
    for section in input.split(|b| *b == b'&') {
        let (name, value) = match section.iter().position(|b| *b == b'=') {
            Some(at) => (
                wprs_php::functions::urldecode(&section[..at]),
                Value::String(wprs_php::functions::urldecode(&section[at + 1..])),
            ),
            None => (wprs_php::functions::urldecode(section), Value::Null),
        };
        let key = Key::from_bytes(name);
        let mut list = match out.get(&key) {
            Some(Value::Array(l)) => l.clone(),
            _ => PhpArray::new(),
        };
        let next = list.iter().count() as i64;
        list.insert(Key::Int(next), value);
        out.insert(key, Value::Array(list));
    }
    out
}

/// `windows_1252_to_utf8( $string )`.
pub fn windows_1252_to_utf8(string: &[u8]) -> Vec<u8> {
    const TABLE: [&[u8]; 128] = [
        &[0xE2, 0x82, 0xAC],
        &[0xEF, 0xBF, 0xBD],
        &[0xE2, 0x80, 0x9A],
        &[0xC6, 0x92],
        &[0xE2, 0x80, 0x9E],
        &[0xE2, 0x80, 0xA6],
        &[0xE2, 0x80, 0xA0],
        &[0xE2, 0x80, 0xA1],
        &[0xCB, 0x86],
        &[0xE2, 0x80, 0xB0],
        &[0xC5, 0xA0],
        &[0xE2, 0x80, 0xB9],
        &[0xC5, 0x92],
        &[0xEF, 0xBF, 0xBD],
        &[0xC5, 0xBD],
        &[0xEF, 0xBF, 0xBD],
        &[0xEF, 0xBF, 0xBD],
        &[0xE2, 0x80, 0x98],
        &[0xE2, 0x80, 0x99],
        &[0xE2, 0x80, 0x9C],
        &[0xE2, 0x80, 0x9D],
        &[0xE2, 0x80, 0xA2],
        &[0xE2, 0x80, 0x93],
        &[0xE2, 0x80, 0x94],
        &[0xCB, 0x9C],
        &[0xE2, 0x84, 0xA2],
        &[0xC5, 0xA1],
        &[0xE2, 0x80, 0xBA],
        &[0xC5, 0x93],
        &[0xEF, 0xBF, 0xBD],
        &[0xC5, 0xBE],
        &[0xC5, 0xB8],
        &[0xC2, 0xA0],
        &[0xC2, 0xA1],
        &[0xC2, 0xA2],
        &[0xC2, 0xA3],
        &[0xC2, 0xA4],
        &[0xC2, 0xA5],
        &[0xC2, 0xA6],
        &[0xC2, 0xA7],
        &[0xC2, 0xA8],
        &[0xC2, 0xA9],
        &[0xC2, 0xAA],
        &[0xC2, 0xAB],
        &[0xC2, 0xAC],
        &[0xC2, 0xAD],
        &[0xC2, 0xAE],
        &[0xC2, 0xAF],
        &[0xC2, 0xB0],
        &[0xC2, 0xB1],
        &[0xC2, 0xB2],
        &[0xC2, 0xB3],
        &[0xC2, 0xB4],
        &[0xC2, 0xB5],
        &[0xC2, 0xB6],
        &[0xC2, 0xB7],
        &[0xC2, 0xB8],
        &[0xC2, 0xB9],
        &[0xC2, 0xBA],
        &[0xC2, 0xBB],
        &[0xC2, 0xBC],
        &[0xC2, 0xBD],
        &[0xC2, 0xBE],
        &[0xC2, 0xBF],
        &[0xC3, 0x80],
        &[0xC3, 0x81],
        &[0xC3, 0x82],
        &[0xC3, 0x83],
        &[0xC3, 0x84],
        &[0xC3, 0x85],
        &[0xC3, 0x86],
        &[0xC3, 0x87],
        &[0xC3, 0x88],
        &[0xC3, 0x89],
        &[0xC3, 0x8A],
        &[0xC3, 0x8B],
        &[0xC3, 0x8C],
        &[0xC3, 0x8D],
        &[0xC3, 0x8E],
        &[0xC3, 0x8F],
        &[0xC3, 0x90],
        &[0xC3, 0x91],
        &[0xC3, 0x92],
        &[0xC3, 0x93],
        &[0xC3, 0x94],
        &[0xC3, 0x95],
        &[0xC3, 0x96],
        &[0xC3, 0x97],
        &[0xC3, 0x98],
        &[0xC3, 0x99],
        &[0xC3, 0x9A],
        &[0xC3, 0x9B],
        &[0xC3, 0x9C],
        &[0xC3, 0x9D],
        &[0xC3, 0x9E],
        &[0xC3, 0x9F],
        &[0xC3, 0xA0],
        &[0xC3, 0xA1],
        &[0xC3, 0xA2],
        &[0xC3, 0xA3],
        &[0xC3, 0xA4],
        &[0xC3, 0xA5],
        &[0xC3, 0xA6],
        &[0xC3, 0xA7],
        &[0xC3, 0xA8],
        &[0xC3, 0xA9],
        &[0xC3, 0xAA],
        &[0xC3, 0xAB],
        &[0xC3, 0xAC],
        &[0xC3, 0xAD],
        &[0xC3, 0xAE],
        &[0xC3, 0xAF],
        &[0xC3, 0xB0],
        &[0xC3, 0xB1],
        &[0xC3, 0xB2],
        &[0xC3, 0xB3],
        &[0xC3, 0xB4],
        &[0xC3, 0xB5],
        &[0xC3, 0xB6],
        &[0xC3, 0xB7],
        &[0xC3, 0xB8],
        &[0xC3, 0xB9],
        &[0xC3, 0xBA],
        &[0xC3, 0xBB],
        &[0xC3, 0xBC],
        &[0xC3, 0xBD],
        &[0xC3, 0xBE],
        &[0xC3, 0xBF],
    ];
    let mut out = Vec::with_capacity(string.len());
    for b in string {
        if *b >= 0x80 {
            out.extend_from_slice(TABLE[usize::from(*b) - 0x80]);
        } else {
            out.push(*b);
        }
    }
    out
}

use super::iri::Iri;

fn user_failure(
    function: &str,
    position: usize,
    name: &str,
    expected: &str,
    value: &Value,
) -> Thrown {
    Thrown {
        class: "TypeError",
        message: format!(
            "{MISC}::{function}(): Argument #{position} (${name}) must be of type {expected}, {} given",
            zend_type(value)
        ),
    }
}

/// `new IRI( $string )`, `$iri->get_uri()`.
fn normalized(url: &[u8]) -> Result<Vec<u8>, Thrown> {
    Ok(Iri::new(&Value::String(url.to_vec()))?.get_uri())
}

/// `absolutize_url( $relative, $base )`: `false` or the absolute URI.
pub fn absolutize_url(relative: &Value, base: &Value) -> Result<Value, Thrown> {
    let relative = string_param("absolutize_url", 1, "relative", relative)?;
    let base = string_param("absolutize_url", 2, "base", base)?;
    let base = Iri::new(&Value::String(base))?;
    Ok(
        match Iri::absolutize(&iri_value(&base), &Value::String(relative))? {
            Some(iri) => Value::String(iri.get_uri()),
            None => Value::Bool(false),
        },
    )
}

/// An Iri carried as the object value the `absolutize()` port takes.
fn iri_value(iri: &Iri) -> Value {
    match iri.properties() {
        Value::Array(properties) => Value::Object {
            class: "SimplePie\\IRI".to_owned(),
            properties,
        },
        other => other,
    }
}

/// The five string parts `parse_url()` returns, in order.
pub struct UrlParts {
    pub scheme: Vec<u8>,
    pub authority: Vec<u8>,
    pub path: Vec<u8>,
    pub query: Vec<u8>,
    pub fragment: Vec<u8>,
}

fn parts_of(url: &[u8]) -> Result<UrlParts, Thrown> {
    let iri = Iri::new(&Value::String(url.to_vec()))?;
    let get = |name: &str| iri.magic_get(name.as_bytes()).to_string_bytes();
    Ok(UrlParts {
        scheme: get("scheme"),
        authority: get("authority"),
        path: get("path"),
        query: get("query"),
        fragment: get("fragment"),
    })
}

/// `parse_url( $url )`.
pub fn parse_url(url: &Value) -> Result<Value, Thrown> {
    let parts = parts_of(&string_param("parse_url", 1, "url", url)?)?;
    let mut out = PhpArray::new();
    for (name, value) in [
        ("scheme", parts.scheme),
        ("authority", parts.authority),
        ("path", parts.path),
        ("query", parts.query),
        ("fragment", parts.fragment),
    ] {
        out.insert(
            Key::from_bytes(name.as_bytes().to_vec()),
            Value::String(value),
        );
    }
    Ok(Value::Array(out))
}

fn compress(
    scheme: &[u8],
    authority: &[u8],
    path: &[u8],
    query: &[u8],
    fragment: Option<&[u8]>,
) -> Result<Vec<u8>, Thrown> {
    let mut iri = Iri::new(&Value::String(Vec::new()))?;
    let text = |bytes: &[u8]| Value::String(bytes.to_vec());
    iri.magic_set(b"scheme", &text(scheme))?;
    iri.magic_set(b"authority", &text(authority))?;
    iri.magic_set(b"path", &text(path))?;
    iri.magic_set(b"query", &text(query))?;
    iri.magic_set(b"fragment", &fragment.map_or(Value::Null, text))?;
    Ok(iri.get_uri())
}

/// `compress_parse_url( $scheme, $authority, $path, $query, $fragment )`.
pub fn compress_parse_url(args: &[Value]) -> Result<Value, Thrown> {
    let names = ["scheme", "authority", "path", "query", "fragment"];
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut fragment: Option<Vec<u8>> = Some(Vec::new());
    for (i, name) in names.iter().enumerate() {
        match args.get(i) {
            None => parts.push(Vec::new()),
            Some(Value::Null) if i == 4 => fragment = None,
            Some(value) => {
                let text = string_param("compress_parse_url", i + 1, name, value)?;
                if i == 4 {
                    fragment = Some(text);
                } else {
                    parts.push(text);
                }
            }
        }
    }
    parts.resize(4, Vec::new());
    Ok(Value::String(compress(
        &parts[0],
        &parts[1],
        &parts[2],
        &parts[3],
        fragment.as_deref(),
    )?))
}

/// `normalize_url( $url )`.
pub fn normalize_url(url: &Value) -> Result<Value, Thrown> {
    Ok(Value::String(normalized(&string_param(
        "normalize_url",
        1,
        "url",
        url,
    )?)?))
}

/// `fix_protocol( $url, $http )`.
pub fn fix_protocol(url: &Value, http: Option<&Value>) -> Result<Value, Thrown> {
    let url = string_param("fix_protocol", 1, "url", url)?;
    let http = match http {
        Some(value) => int_param("fix_protocol", 2, "http", value)?,
        None => 1,
    };
    Ok(Value::String(fix_protocol_bytes(&url, http)?))
}

fn file_exists(path: &[u8]) -> bool {
    !path.is_empty()
        && !path.contains(&0)
        && wprs_php::os_str_from_bytes(path).is_some_and(|os| std::fs::metadata(os).is_ok())
}

fn fix_protocol_bytes(url: &[u8], http: i64) -> Result<Vec<u8>, Thrown> {
    let mut url = url.to_vec();
    for _ in 0..16 {
        url = normalized(&url)?;
        let parsed = parts_of(&url)?;
        if !parsed.scheme.is_empty() && parsed.scheme != b"http" && parsed.scheme != b"https" {
            url = compress(
                b"http",
                &parsed.authority,
                &parsed.path,
                &parsed.query,
                Some(&parsed.fragment),
            )?;
            continue;
        }
        if parsed.scheme.is_empty() && parsed.authority.is_empty() && !file_exists(&url) {
            url = compress(
                b"http",
                &parsed.path,
                b"",
                &parsed.query,
                Some(&parsed.fragment),
            )?;
            continue;
        }
        let lower = parsed.scheme.to_ascii_lowercase();
        return Ok(if http == 2 && !parsed.scheme.is_empty() {
            [b"feed:".as_slice(), &url].concat()
        } else if http == 3 && lower == b"http" {
            [b"podcast".as_slice(), &url[4..]].concat()
        } else if http == 4 && lower == b"http" {
            [b"itpc".as_slice(), &url[4..]].concat()
        } else {
            url
        });
    }
    Ok(url)
}

/// `array_merge_recursive( $array1, $array2 )`.
pub fn array_merge_recursive(array1: &Value, array2: &Value) -> Result<Value, Thrown> {
    let Value::Array(first) = array1 else {
        return Err(user_failure(
            "array_merge_recursive",
            1,
            "array1",
            "array",
            array1,
        ));
    };
    let Value::Array(second) = array2 else {
        return Err(user_failure(
            "array_merge_recursive",
            2,
            "array2",
            "array",
            array2,
        ));
    };
    let mut out = first.clone();
    for (key, value) in second.iter() {
        if let Value::Array(_) = value {
            let current = out.get(key).cloned().unwrap_or(Value::Null);
            out.insert(key.clone(), array_merge_recursive(&current, value)?);
        } else {
            out.insert(key.clone(), value.clone());
        }
    }
    Ok(Value::Array(out))
}

/// `htmlspecialchars( $string, ENT_COMPAT, 'UTF-8' )`: invalid UTF-8 gives "".
fn htmlspecialchars_compat(bytes: &[u8]) -> Vec<u8> {
    if std::str::from_utf8(bytes).is_err() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(bytes.len());
    for &b in bytes {
        match b {
            b'&' => out.extend(b"&amp;"),
            b'<' => out.extend(b"&lt;"),
            b'>' => out.extend(b"&gt;"),
            b'"' => out.extend(b"&quot;"),
            other => out.push(other),
        }
    }
    out
}

fn strict_failure(builtin: &str, name: &str, value: &Value) -> Thrown {
    Thrown {
        class: "TypeError",
        message: format!(
            "{builtin}(): Argument #1 (${name}) must be of type string, {} given",
            zend_type(value)
        ),
    }
}

fn element(array: &PhpArray, name: &str) -> Value {
    array
        .get(&Key::from_bytes(name.as_bytes().to_vec()))
        .cloned()
        .unwrap_or(Value::Null)
}

/// `element_implode( $element )`.
pub fn element_implode(element_value: &Value) -> Result<Value, Thrown> {
    let Value::Array(parts) = element_value else {
        return Err(user_failure(
            "element_implode",
            1,
            "element",
            "array",
            element_value,
        ));
    };
    let text = |value: &Value| match value {
        Value::Array(_) => b"Array".to_vec(),
        other => other.to_string_bytes(),
    };
    let tag = element(parts, "tag");
    let mut full = b"<".to_vec();
    full.extend(text(&tag));
    if let Value::Array(attribs) = element(parts, "attribs") {
        for (key, value) in attribs.iter() {
            let name = match key {
                Key::String(s) => s.to_ascii_lowercase(),
                Key::Int(i) => {
                    return Err(strict_failure("strtolower", "string", &Value::Int(*i)));
                }
            };
            let data = match value {
                Value::Array(inner) => element(inner, "data"),
                _ => Value::Null,
            };
            let Value::String(data) = data else {
                return Err(strict_failure("htmlspecialchars", "string", &data));
            };
            full.push(b' ');
            full.extend(name);
            full.extend(b"=\"");
            full.extend(htmlspecialchars_compat(&data));
            full.push(b'"');
        }
    }
    if element(parts, "self_closing").to_bool() {
        full.extend(b" />");
    } else {
        full.push(b'>');
        full.extend(text(&element(parts, "content")));
        full.extend(b"</");
        full.extend(text(&tag));
        full.push(b'>');
    }
    Ok(Value::String(full))
}

/// `atom_10_content_construct_type( $attribs )`.
pub fn atom_10_content_construct_type(attribs: &Value) -> Result<i64, Thrown> {
    let Value::Array(attribs) = attribs else {
        return Err(user_failure(
            "atom_10_content_construct_type",
            1,
            "attribs",
            "array",
            attribs,
        ));
    };
    let inner = attribs.get(&Key::from_bytes(Vec::new()));
    let kind = match inner {
        Some(Value::Array(inner)) => element(inner, "type"),
        _ => Value::Null,
    };
    if matches!(kind, Value::Null) {
        return Ok(1);
    }
    let Value::String(kind) = kind else {
        return Err(strict_failure("trim", "string", &kind));
    };
    let ws = b" \t\n\r\0\x0b";
    let start = kind
        .iter()
        .position(|b| !ws.contains(b))
        .unwrap_or(kind.len());
    let end = kind
        .iter()
        .rposition(|b| !ws.contains(b))
        .map_or(start, |i| i + 1);
    let kind = kind[start..end].to_ascii_lowercase();
    Ok(match kind.as_slice() {
        b"text" => 1,
        b"html" => 2,
        b"xhtml" => 4,
        _ => {
            let tail = &kind[kind.len().saturating_sub(4)..];
            if tail == b"+xml" || tail == b"/xml" || kind.starts_with(b"text/") {
                0
            } else {
                8
            }
        }
    })
}

fn isegment_char(c: char) -> bool {
    let n = c as u32;
    c.is_ascii_alphanumeric()
        || "-._~!$&'()*+,;=@".contains(c)
        || (0xA0..=0xD7FF).contains(&n)
        || (0xF900..=0xFDCF).contains(&n)
        || (0xFDF0..=0xFFEF).contains(&n)
        || (0x10000..=0xEFFFD).contains(&n) && {
            let low = n & 0xFFFF;
            low <= 0xFFFD && !(0xE0000..=0xE0FFF).contains(&n)
        }
}

/// `is_isegment_nz_nc( $string )`.
pub fn is_isegment_nz_nc(string: &Value) -> Result<bool, Thrown> {
    let bytes = string_param("is_isegment_nz_nc", 1, "string", string)?;
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(false);
    };
    // `$` also matches before a final newline.
    let text = text.strip_suffix('\n').unwrap_or(text);
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return Ok(false);
    }
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            let ok = chars.len() > i + 2
                && chars[i + 1..i + 3]
                    .iter()
                    .all(|c| matches!(c, '0'..='9' | 'A'..='F'));
            if !ok {
                return Ok(false);
            }
            i += 3;
        } else if isegment_char(chars[i]) {
            i += 1;
        } else {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `url_remove_credentials( $url )`.
pub fn url_remove_credentials(url: &Value) -> Result<Vec<u8>, Thrown> {
    let url = string_param("url_remove_credentials", 1, "url", url)?;
    let scheme_len = if url.len() >= 8 && url[..8].eq_ignore_ascii_case(b"https://") {
        8
    } else if url.len() >= 7 && url[..7].eq_ignore_ascii_case(b"http://") {
        7
    } else {
        return Ok(url);
    };
    let rest = &url[scheme_len..];
    let stop = |b: &u8| matches!(b, b'/' | b':' | b'@');
    let user = rest.iter().take_while(|b| !stop(b)).count();
    if user == 0 || rest.get(user) != Some(&b':') {
        return Ok(url);
    }
    let after = &rest[user + 1..];
    let pass = after.iter().take_while(|b| !stop(b)).count();
    if pass == 0 || after.get(pass) != Some(&b'@') {
        return Ok(url);
    }
    let mut out = url[..scheme_len].to_vec();
    out.extend(&after[pass + 1..]);
    Ok(out)
}

/// `Misc::encoding()`: normalised alias to canonical name.
const CHARSETS: &[(&str, &str)] = &[
    ("adobestandardencoding", "Adobe-Standard-Encoding"),
    ("csadobestandardencoding", "Adobe-Standard-Encoding"),
    ("adobesymbolencoding", "Adobe-Symbol-Encoding"),
    ("cshppsmath", "Adobe-Symbol-Encoding"),
    ("ami1251", "Amiga-1251"),
    ("amiga1251", "Amiga-1251"),
    ("ansix31101983", "ANSI_X3.110-1983"),
    ("csat5001983", "ANSI_X3.110-1983"),
    ("csiso99naplps", "ANSI_X3.110-1983"),
    ("isoir99", "ANSI_X3.110-1983"),
    ("naplps", "ANSI_X3.110-1983"),
    ("arabic7", "ASMO_449"),
    ("asmo449", "ASMO_449"),
    ("csiso89asmo449", "ASMO_449"),
    ("iso9036", "ASMO_449"),
    ("isoir89", "ASMO_449"),
    ("big5", "Big5"),
    ("csbig5", "Big5"),
    ("big5hkscs", "Big5-HKSCS"),
    ("bocu1", "BOCU-1"),
    ("csbocu1", "BOCU-1"),
    ("brf", "BRF"),
    ("csbrf", "BRF"),
    ("bs4730", "BS_4730"),
    ("csiso4unitedkingdom", "BS_4730"),
    ("gb", "BS_4730"),
    ("iso646gb", "BS_4730"),
    ("isoir4", "BS_4730"),
    ("uk", "BS_4730"),
    ("bsviewdata", "BS_viewdata"),
    ("csiso47bsviewdata", "BS_viewdata"),
    ("isoir47", "BS_viewdata"),
    ("cesu8", "CESU-8"),
    ("cscesu8", "CESU-8"),
    ("ca", "CSA_Z243.4-1985-1"),
    ("csa71", "CSA_Z243.4-1985-1"),
    ("csaz243419851", "CSA_Z243.4-1985-1"),
    ("csiso121canadian1", "CSA_Z243.4-1985-1"),
    ("iso646ca", "CSA_Z243.4-1985-1"),
    ("isoir121", "CSA_Z243.4-1985-1"),
    ("csa72", "CSA_Z243.4-1985-2"),
    ("csaz243419852", "CSA_Z243.4-1985-2"),
    ("csiso122canadian2", "CSA_Z243.4-1985-2"),
    ("iso646ca2", "CSA_Z243.4-1985-2"),
    ("isoir122", "CSA_Z243.4-1985-2"),
    ("csaz24341985gr", "CSA_Z243.4-1985-gr"),
    ("csiso123csaz24341985gr", "CSA_Z243.4-1985-gr"),
    ("isoir123", "CSA_Z243.4-1985-gr"),
    ("csiso139csn369103", "CSN_369103"),
    ("csn369103", "CSN_369103"),
    ("isoir139", "CSN_369103"),
    ("csdecmcs", "DEC-MCS"),
    ("dec", "DEC-MCS"),
    ("decmcs", "DEC-MCS"),
    ("csiso21german", "DIN_66003"),
    ("de", "DIN_66003"),
    ("din66003", "DIN_66003"),
    ("iso646de", "DIN_66003"),
    ("isoir21", "DIN_66003"),
    ("csdkus", "dk-us"),
    ("dkus", "dk-us"),
    ("csiso646danish", "DS_2089"),
    ("dk", "DS_2089"),
    ("ds2089", "DS_2089"),
    ("iso646dk", "DS_2089"),
    ("csibmebcdicatde", "EBCDIC-AT-DE"),
    ("ebcdicatde", "EBCDIC-AT-DE"),
    ("csebcdicatdea", "EBCDIC-AT-DE-A"),
    ("ebcdicatdea", "EBCDIC-AT-DE-A"),
    ("csebcdiccafr", "EBCDIC-CA-FR"),
    ("ebcdiccafr", "EBCDIC-CA-FR"),
    ("csebcdicdkno", "EBCDIC-DK-NO"),
    ("ebcdicdkno", "EBCDIC-DK-NO"),
    ("csebcdicdknoa", "EBCDIC-DK-NO-A"),
    ("ebcdicdknoa", "EBCDIC-DK-NO-A"),
    ("csebcdices", "EBCDIC-ES"),
    ("ebcdices", "EBCDIC-ES"),
    ("csebcdicesa", "EBCDIC-ES-A"),
    ("ebcdicesa", "EBCDIC-ES-A"),
    ("csebcdicess", "EBCDIC-ES-S"),
    ("ebcdicess", "EBCDIC-ES-S"),
    ("csebcdicfise", "EBCDIC-FI-SE"),
    ("ebcdicfise", "EBCDIC-FI-SE"),
    ("csebcdicfisea", "EBCDIC-FI-SE-A"),
    ("ebcdicfisea", "EBCDIC-FI-SE-A"),
    ("csebcdicfr", "EBCDIC-FR"),
    ("ebcdicfr", "EBCDIC-FR"),
    ("csebcdicit", "EBCDIC-IT"),
    ("ebcdicit", "EBCDIC-IT"),
    ("csebcdicpt", "EBCDIC-PT"),
    ("ebcdicpt", "EBCDIC-PT"),
    ("csebcdicuk", "EBCDIC-UK"),
    ("ebcdicuk", "EBCDIC-UK"),
    ("csebcdicus", "EBCDIC-US"),
    ("ebcdicus", "EBCDIC-US"),
    ("csiso111ecmacyrillic", "ECMA-cyrillic"),
    ("ecmacyrillic", "ECMA-cyrillic"),
    ("isoir111", "ECMA-cyrillic"),
    ("koi8e", "ECMA-cyrillic"),
    ("csiso17spanish", "ES"),
    ("es", "ES"),
    ("iso646es", "ES"),
    ("isoir17", "ES"),
    ("csiso85spanish2", "ES2"),
    ("es2", "ES2"),
    ("iso646es2", "ES2"),
    ("isoir85", "ES2"),
    ("cseucpkdfmtjapanese", "EUC-JP"),
    ("eucjp", "EUC-JP"),
    ("extendedunixcodepackedformatforjapanese", "EUC-JP"),
    (
        "cseucfixwidjapanese",
        "Extended_UNIX_Code_Fixed_Width_for_Japanese",
    ),
    (
        "extendedunixcodefixedwidthforjapanese",
        "Extended_UNIX_Code_Fixed_Width_for_Japanese",
    ),
    ("gb18030", "GB18030"),
    ("chinese", "GBK"),
    ("cp936", "GBK"),
    ("csgb2312", "GBK"),
    ("csiso58gb231280", "GBK"),
    ("gb2312", "GBK"),
    ("gb231280", "GBK"),
    ("gbk", "GBK"),
    ("isoir58", "GBK"),
    ("ms936", "GBK"),
    ("windows936", "GBK"),
    ("cn", "GB_1988-80"),
    ("csiso57gb1988", "GB_1988-80"),
    ("gb198880", "GB_1988-80"),
    ("iso646cn", "GB_1988-80"),
    ("isoir57", "GB_1988-80"),
    ("csiso153gost1976874", "GOST_19768-74"),
    ("gost1976874", "GOST_19768-74"),
    ("isoir153", "GOST_19768-74"),
    ("stsev35888", "GOST_19768-74"),
    ("csiso150", "greek-ccitt"),
    ("csiso150greekccitt", "greek-ccitt"),
    ("greekccitt", "greek-ccitt"),
    ("isoir150", "greek-ccitt"),
    ("csiso88greek7", "greek7"),
    ("greek7", "greek7"),
    ("isoir88", "greek7"),
    ("csiso18greek7old", "greek7-old"),
    ("greek7old", "greek7-old"),
    ("isoir18", "greek7-old"),
    ("cshpdesktop", "HP-DeskTop"),
    ("hpdesktop", "HP-DeskTop"),
    ("cshplegal", "HP-Legal"),
    ("hplegal", "HP-Legal"),
    ("cshpmath8", "HP-Math8"),
    ("hpmath8", "HP-Math8"),
    ("cshppifont", "HP-Pi-font"),
    ("hppifont", "HP-Pi-font"),
    ("cshproman8", "hp-roman8"),
    ("hproman8", "hp-roman8"),
    ("r8", "hp-roman8"),
    ("roman8", "hp-roman8"),
    ("hzgb2312", "HZ-GB-2312"),
    ("csibmsymbols", "IBM-Symbols"),
    ("ibmsymbols", "IBM-Symbols"),
    ("csibmthai", "IBM-Thai"),
    ("ibmthai", "IBM-Thai"),
    ("cp37", "IBM037"),
    ("csibm37", "IBM037"),
    ("ebcdiccpca", "IBM037"),
    ("ebcdiccpnl", "IBM037"),
    ("ebcdiccpus", "IBM037"),
    ("ebcdiccpwt", "IBM037"),
    ("ibm37", "IBM037"),
    ("cp38", "IBM038"),
    ("csibm38", "IBM038"),
    ("ebcdicint", "IBM038"),
    ("ibm38", "IBM038"),
    ("cp273", "IBM273"),
    ("csibm273", "IBM273"),
    ("ibm273", "IBM273"),
    ("cp274", "IBM274"),
    ("csibm274", "IBM274"),
    ("ebcdicbe", "IBM274"),
    ("ibm274", "IBM274"),
    ("cp275", "IBM275"),
    ("csibm275", "IBM275"),
    ("ebcdicbr", "IBM275"),
    ("ibm275", "IBM275"),
    ("csibm277", "IBM277"),
    ("ebcdiccpdk", "IBM277"),
    ("ebcdiccpno", "IBM277"),
    ("ibm277", "IBM277"),
    ("cp278", "IBM278"),
    ("csibm278", "IBM278"),
    ("ebcdiccpfi", "IBM278"),
    ("ebcdiccpse", "IBM278"),
    ("ibm278", "IBM278"),
    ("cp280", "IBM280"),
    ("csibm280", "IBM280"),
    ("ebcdiccpit", "IBM280"),
    ("ibm280", "IBM280"),
    ("cp281", "IBM281"),
    ("csibm281", "IBM281"),
    ("ebcdicjpe", "IBM281"),
    ("ibm281", "IBM281"),
    ("cp284", "IBM284"),
    ("csibm284", "IBM284"),
    ("ebcdiccpes", "IBM284"),
    ("ibm284", "IBM284"),
    ("cp285", "IBM285"),
    ("csibm285", "IBM285"),
    ("ebcdiccpgb", "IBM285"),
    ("ibm285", "IBM285"),
    ("cp290", "IBM290"),
    ("csibm290", "IBM290"),
    ("ebcdicjpkana", "IBM290"),
    ("ibm290", "IBM290"),
    ("cp297", "IBM297"),
    ("csibm297", "IBM297"),
    ("ebcdiccpfr", "IBM297"),
    ("ibm297", "IBM297"),
    ("cp420", "IBM420"),
    ("csibm420", "IBM420"),
    ("ebcdiccpar1", "IBM420"),
    ("ibm420", "IBM420"),
    ("cp423", "IBM423"),
    ("csibm423", "IBM423"),
    ("ebcdiccpgr", "IBM423"),
    ("ibm423", "IBM423"),
    ("cp424", "IBM424"),
    ("csibm424", "IBM424"),
    ("ebcdiccphe", "IBM424"),
    ("ibm424", "IBM424"),
    ("437", "IBM437"),
    ("cp437", "IBM437"),
    ("cspc8codepage437", "IBM437"),
    ("ibm437", "IBM437"),
    ("cp500", "IBM500"),
    ("csibm500", "IBM500"),
    ("ebcdiccpbe", "IBM500"),
    ("ebcdiccpch", "IBM500"),
    ("ibm500", "IBM500"),
    ("cp775", "IBM775"),
    ("cspc775baltic", "IBM775"),
    ("ibm775", "IBM775"),
    ("850", "IBM850"),
    ("cp850", "IBM850"),
    ("cspc850multilingual", "IBM850"),
    ("ibm850", "IBM850"),
    ("851", "IBM851"),
    ("cp851", "IBM851"),
    ("csibm851", "IBM851"),
    ("ibm851", "IBM851"),
    ("852", "IBM852"),
    ("cp852", "IBM852"),
    ("cspcp852", "IBM852"),
    ("ibm852", "IBM852"),
    ("855", "IBM855"),
    ("cp855", "IBM855"),
    ("csibm855", "IBM855"),
    ("ibm855", "IBM855"),
    ("857", "IBM857"),
    ("cp857", "IBM857"),
    ("csibm857", "IBM857"),
    ("ibm857", "IBM857"),
    ("ccsid858", "IBM00858"),
    ("cp858", "IBM00858"),
    ("ibm858", "IBM00858"),
    ("pcmultilingual850euro", "IBM00858"),
    ("860", "IBM860"),
    ("cp860", "IBM860"),
    ("csibm860", "IBM860"),
    ("ibm860", "IBM860"),
    ("861", "IBM861"),
    ("cp861", "IBM861"),
    ("cpis", "IBM861"),
    ("csibm861", "IBM861"),
    ("ibm861", "IBM861"),
    ("862", "IBM862"),
    ("cp862", "IBM862"),
    ("cspc862latinhebrew", "IBM862"),
    ("ibm862", "IBM862"),
    ("863", "IBM863"),
    ("cp863", "IBM863"),
    ("csibm863", "IBM863"),
    ("ibm863", "IBM863"),
    ("cp864", "IBM864"),
    ("csibm864", "IBM864"),
    ("ibm864", "IBM864"),
    ("865", "IBM865"),
    ("cp865", "IBM865"),
    ("csibm865", "IBM865"),
    ("ibm865", "IBM865"),
    ("866", "IBM866"),
    ("cp866", "IBM866"),
    ("csibm866", "IBM866"),
    ("ibm866", "IBM866"),
    ("cp868", "IBM868"),
    ("cpar", "IBM868"),
    ("csibm868", "IBM868"),
    ("ibm868", "IBM868"),
    ("869", "IBM869"),
    ("cp869", "IBM869"),
    ("cpgr", "IBM869"),
    ("csibm869", "IBM869"),
    ("ibm869", "IBM869"),
    ("cp870", "IBM870"),
    ("csibm870", "IBM870"),
    ("ebcdiccproece", "IBM870"),
    ("ebcdiccpyu", "IBM870"),
    ("ibm870", "IBM870"),
    ("cp871", "IBM871"),
    ("csibm871", "IBM871"),
    ("ebcdiccpis", "IBM871"),
    ("ibm871", "IBM871"),
    ("cp880", "IBM880"),
    ("csibm880", "IBM880"),
    ("ebcdiccyrillic", "IBM880"),
    ("ibm880", "IBM880"),
    ("cp891", "IBM891"),
    ("csibm891", "IBM891"),
    ("ibm891", "IBM891"),
    ("cp903", "IBM903"),
    ("csibm903", "IBM903"),
    ("ibm903", "IBM903"),
    ("904", "IBM904"),
    ("cp904", "IBM904"),
    ("csibbm904", "IBM904"),
    ("ibm904", "IBM904"),
    ("cp905", "IBM905"),
    ("csibm905", "IBM905"),
    ("ebcdiccptr", "IBM905"),
    ("ibm905", "IBM905"),
    ("cp918", "IBM918"),
    ("csibm918", "IBM918"),
    ("ebcdiccpar2", "IBM918"),
    ("ibm918", "IBM918"),
    ("ccsid924", "IBM00924"),
    ("cp924", "IBM00924"),
    ("ebcdiclatin9euro", "IBM00924"),
    ("ibm924", "IBM00924"),
    ("cp1026", "IBM1026"),
    ("csibm1026", "IBM1026"),
    ("ibm1026", "IBM1026"),
    ("ibm1047", "IBM1047"),
    ("ccsid1140", "IBM01140"),
    ("cp1140", "IBM01140"),
    ("ebcdicus37euro", "IBM01140"),
    ("ibm1140", "IBM01140"),
    ("ccsid1141", "IBM01141"),
    ("cp1141", "IBM01141"),
    ("ebcdicde273euro", "IBM01141"),
    ("ibm1141", "IBM01141"),
    ("ccsid1142", "IBM01142"),
    ("cp1142", "IBM01142"),
    ("ebcdicdk277euro", "IBM01142"),
    ("ebcdicno277euro", "IBM01142"),
    ("ibm1142", "IBM01142"),
    ("ccsid1143", "IBM01143"),
    ("cp1143", "IBM01143"),
    ("ebcdicfi278euro", "IBM01143"),
    ("ebcdicse278euro", "IBM01143"),
    ("ibm1143", "IBM01143"),
    ("ccsid1144", "IBM01144"),
    ("cp1144", "IBM01144"),
    ("ebcdicit280euro", "IBM01144"),
    ("ibm1144", "IBM01144"),
    ("ccsid1145", "IBM01145"),
    ("cp1145", "IBM01145"),
    ("ebcdices284euro", "IBM01145"),
    ("ibm1145", "IBM01145"),
    ("ccsid1146", "IBM01146"),
    ("cp1146", "IBM01146"),
    ("ebcdicgb285euro", "IBM01146"),
    ("ibm1146", "IBM01146"),
    ("ccsid1147", "IBM01147"),
    ("cp1147", "IBM01147"),
    ("ebcdicfr297euro", "IBM01147"),
    ("ibm1147", "IBM01147"),
    ("ccsid1148", "IBM01148"),
    ("cp1148", "IBM01148"),
    ("ebcdicinternational500euro", "IBM01148"),
    ("ibm1148", "IBM01148"),
    ("ccsid1149", "IBM01149"),
    ("cp1149", "IBM01149"),
    ("ebcdicis871euro", "IBM01149"),
    ("ibm1149", "IBM01149"),
    ("csiso143iecp271", "IEC_P27-1"),
    ("iecp271", "IEC_P27-1"),
    ("isoir143", "IEC_P27-1"),
    ("csiso49inis", "INIS"),
    ("inis", "INIS"),
    ("isoir49", "INIS"),
    ("csiso50inis8", "INIS-8"),
    ("inis8", "INIS-8"),
    ("isoir50", "INIS-8"),
    ("csiso51iniscyrillic", "INIS-cyrillic"),
    ("iniscyrillic", "INIS-cyrillic"),
    ("isoir51", "INIS-cyrillic"),
    ("csinvariant", "INVARIANT"),
    ("invariant", "INVARIANT"),
    ("iso2022cn", "ISO-2022-CN"),
    ("iso2022cnext", "ISO-2022-CN-EXT"),
    ("csiso2022jp", "ISO-2022-JP"),
    ("iso2022jp", "ISO-2022-JP"),
    ("csiso2022jp2", "ISO-2022-JP-2"),
    ("iso2022jp2", "ISO-2022-JP-2"),
    ("csiso2022kr", "ISO-2022-KR"),
    ("iso2022kr", "ISO-2022-KR"),
    ("cswindows30latin1", "ISO-8859-1-Windows-3.0-Latin-1"),
    ("iso88591windows30latin1", "ISO-8859-1-Windows-3.0-Latin-1"),
    ("cswindows31latin1", "ISO-8859-1-Windows-3.1-Latin-1"),
    ("iso88591windows31latin1", "ISO-8859-1-Windows-3.1-Latin-1"),
    ("csisolatin2", "ISO-8859-2"),
    ("iso88592", "ISO-8859-2"),
    ("iso885921987", "ISO-8859-2"),
    ("isoir101", "ISO-8859-2"),
    ("l2", "ISO-8859-2"),
    ("latin2", "ISO-8859-2"),
    ("cswindows31latin2", "ISO-8859-2-Windows-Latin-2"),
    ("iso88592windowslatin2", "ISO-8859-2-Windows-Latin-2"),
    ("csisolatin3", "ISO-8859-3"),
    ("iso88593", "ISO-8859-3"),
    ("iso885931988", "ISO-8859-3"),
    ("isoir109", "ISO-8859-3"),
    ("l3", "ISO-8859-3"),
    ("latin3", "ISO-8859-3"),
    ("csisolatin4", "ISO-8859-4"),
    ("iso88594", "ISO-8859-4"),
    ("iso885941988", "ISO-8859-4"),
    ("isoir110", "ISO-8859-4"),
    ("l4", "ISO-8859-4"),
    ("latin4", "ISO-8859-4"),
    ("csisolatincyrillic", "ISO-8859-5"),
    ("cyrillic", "ISO-8859-5"),
    ("iso88595", "ISO-8859-5"),
    ("iso885951988", "ISO-8859-5"),
    ("isoir144", "ISO-8859-5"),
    ("arabic", "ISO-8859-6"),
    ("asmo708", "ISO-8859-6"),
    ("csisolatinarabic", "ISO-8859-6"),
    ("ecma114", "ISO-8859-6"),
    ("iso88596", "ISO-8859-6"),
    ("iso885961987", "ISO-8859-6"),
    ("isoir127", "ISO-8859-6"),
    ("csiso88596e", "ISO-8859-6-E"),
    ("iso88596e", "ISO-8859-6-E"),
    ("csiso88596i", "ISO-8859-6-I"),
    ("iso88596i", "ISO-8859-6-I"),
    ("csisolatingreek", "ISO-8859-7"),
    ("ecma118", "ISO-8859-7"),
    ("elot928", "ISO-8859-7"),
    ("greek", "ISO-8859-7"),
    ("greek8", "ISO-8859-7"),
    ("iso88597", "ISO-8859-7"),
    ("iso885971987", "ISO-8859-7"),
    ("isoir126", "ISO-8859-7"),
    ("csisolatinhebrew", "ISO-8859-8"),
    ("hebrew", "ISO-8859-8"),
    ("iso88598", "ISO-8859-8"),
    ("iso885981988", "ISO-8859-8"),
    ("isoir138", "ISO-8859-8"),
    ("csiso88598e", "ISO-8859-8-E"),
    ("iso88598e", "ISO-8859-8-E"),
    ("csiso88598i", "ISO-8859-8-I"),
    ("iso88598i", "ISO-8859-8-I"),
    ("cswindows31latin5", "ISO-8859-9-Windows-Latin-5"),
    ("iso88599windowslatin5", "ISO-8859-9-Windows-Latin-5"),
    ("csisolatin6", "ISO-8859-10"),
    ("iso885910", "ISO-8859-10"),
    ("iso8859101992", "ISO-8859-10"),
    ("isoir157", "ISO-8859-10"),
    ("l6", "ISO-8859-10"),
    ("latin6", "ISO-8859-10"),
    ("iso885913", "ISO-8859-13"),
    ("iso885914", "ISO-8859-14"),
    ("iso8859141998", "ISO-8859-14"),
    ("isoceltic", "ISO-8859-14"),
    ("isoir199", "ISO-8859-14"),
    ("l8", "ISO-8859-14"),
    ("latin8", "ISO-8859-14"),
    ("iso885915", "ISO-8859-15"),
    ("latin9", "ISO-8859-15"),
    ("iso885916", "ISO-8859-16"),
    ("iso8859162001", "ISO-8859-16"),
    ("isoir226", "ISO-8859-16"),
    ("l10", "ISO-8859-16"),
    ("latin10", "ISO-8859-16"),
    ("iso10646j1", "ISO-10646-J-1"),
    ("csunicode", "ISO-10646-UCS-2"),
    ("iso10646ucs2", "ISO-10646-UCS-2"),
    ("csucs4", "ISO-10646-UCS-4"),
    ("iso10646ucs4", "ISO-10646-UCS-4"),
    ("csunicodeascii", "ISO-10646-UCS-Basic"),
    ("iso10646ucsbasic", "ISO-10646-UCS-Basic"),
    ("csunicodelatin1", "ISO-10646-Unicode-Latin1"),
    ("iso10646", "ISO-10646-Unicode-Latin1"),
    ("iso10646unicodelatin1", "ISO-10646-Unicode-Latin1"),
    ("csiso10646utf1", "ISO-10646-UTF-1"),
    ("iso10646utf1", "ISO-10646-UTF-1"),
    ("csiso115481", "ISO-11548-1"),
    ("iso115481", "ISO-11548-1"),
    ("isotr115481", "ISO-11548-1"),
    ("csiso90", "iso-ir-90"),
    ("isoir90", "iso-ir-90"),
    ("csunicodeibm1261", "ISO-Unicode-IBM-1261"),
    ("isounicodeibm1261", "ISO-Unicode-IBM-1261"),
    ("csunicodeibm1264", "ISO-Unicode-IBM-1264"),
    ("isounicodeibm1264", "ISO-Unicode-IBM-1264"),
    ("csunicodeibm1265", "ISO-Unicode-IBM-1265"),
    ("isounicodeibm1265", "ISO-Unicode-IBM-1265"),
    ("csunicodeibm1268", "ISO-Unicode-IBM-1268"),
    ("isounicodeibm1268", "ISO-Unicode-IBM-1268"),
    ("csunicodeibm1276", "ISO-Unicode-IBM-1276"),
    ("isounicodeibm1276", "ISO-Unicode-IBM-1276"),
    ("csiso646basic1983", "ISO_646.basic:1983"),
    ("iso646basic1983", "ISO_646.basic:1983"),
    ("ref", "ISO_646.basic:1983"),
    ("csiso2intlrefversion", "ISO_646.irv:1983"),
    ("irv", "ISO_646.irv:1983"),
    ("iso646irv1983", "ISO_646.irv:1983"),
    ("isoir2", "ISO_646.irv:1983"),
    ("csiso2033", "ISO_2033-1983"),
    ("e13b", "ISO_2033-1983"),
    ("iso20331983", "ISO_2033-1983"),
    ("isoir98", "ISO_2033-1983"),
    ("csiso5427cyrillic", "ISO_5427"),
    ("iso5427", "ISO_5427"),
    ("isoir37", "ISO_5427"),
    ("iso5427cyrillic1981", "ISO_5427:1981"),
    ("iso54271981", "ISO_5427:1981"),
    ("isoir54", "ISO_5427:1981"),
    ("csiso5428greek", "ISO_5428:1980"),
    ("iso54281980", "ISO_5428:1980"),
    ("isoir55", "ISO_5428:1980"),
    ("csiso6937add", "ISO_6937-2-25"),
    ("iso6937225", "ISO_6937-2-25"),
    ("isoir152", "ISO_6937-2-25"),
    ("csisotextcomm", "ISO_6937-2-add"),
    ("iso69372add", "ISO_6937-2-add"),
    ("isoir142", "ISO_6937-2-add"),
    ("csiso8859supp", "ISO_8859-supp"),
    ("iso8859supp", "ISO_8859-supp"),
    ("isoir154", "ISO_8859-supp"),
    ("latin125", "ISO_8859-supp"),
    ("csiso10367box", "ISO_10367-box"),
    ("iso10367box", "ISO_10367-box"),
    ("isoir155", "ISO_10367-box"),
    ("csiso15italian", "IT"),
    ("iso646it", "IT"),
    ("isoir15", "IT"),
    ("it", "IT"),
    ("csiso13jisc6220jp", "JIS_C6220-1969-jp"),
    ("isoir13", "JIS_C6220-1969-jp"),
    ("jisc62201969", "JIS_C6220-1969-jp"),
    ("jisc62201969jp", "JIS_C6220-1969-jp"),
    ("katakana", "JIS_C6220-1969-jp"),
    ("x2017", "JIS_C6220-1969-jp"),
    ("csiso14jisc6220ro", "JIS_C6220-1969-ro"),
    ("iso646jp", "JIS_C6220-1969-ro"),
    ("isoir14", "JIS_C6220-1969-ro"),
    ("jisc62201969ro", "JIS_C6220-1969-ro"),
    ("jp", "JIS_C6220-1969-ro"),
    ("csiso42jisc62261978", "JIS_C6226-1978"),
    ("isoir42", "JIS_C6226-1978"),
    ("jisc62261978", "JIS_C6226-1978"),
    ("csiso87jisx208", "JIS_C6226-1983"),
    ("isoir87", "JIS_C6226-1983"),
    ("jisc62261983", "JIS_C6226-1983"),
    ("jisx2081983", "JIS_C6226-1983"),
    ("x208", "JIS_C6226-1983"),
    ("csiso91jisc62291984a", "JIS_C6229-1984-a"),
    ("isoir91", "JIS_C6229-1984-a"),
    ("jisc62291984a", "JIS_C6229-1984-a"),
    ("jpocra", "JIS_C6229-1984-a"),
    ("csiso92jisc62991984b", "JIS_C6229-1984-b"),
    ("iso646jpocrb", "JIS_C6229-1984-b"),
    ("isoir92", "JIS_C6229-1984-b"),
    ("jisc62291984b", "JIS_C6229-1984-b"),
    ("jpocrb", "JIS_C6229-1984-b"),
    ("csiso93jis62291984badd", "JIS_C6229-1984-b-add"),
    ("isoir93", "JIS_C6229-1984-b-add"),
    ("jisc62291984badd", "JIS_C6229-1984-b-add"),
    ("jpocrbadd", "JIS_C6229-1984-b-add"),
    ("csiso94jis62291984hand", "JIS_C6229-1984-hand"),
    ("isoir94", "JIS_C6229-1984-hand"),
    ("jisc62291984hand", "JIS_C6229-1984-hand"),
    ("jpocrhand", "JIS_C6229-1984-hand"),
    ("csiso95jis62291984handadd", "JIS_C6229-1984-hand-add"),
    ("isoir95", "JIS_C6229-1984-hand-add"),
    ("jisc62291984handadd", "JIS_C6229-1984-hand-add"),
    ("jpocrhandadd", "JIS_C6229-1984-hand-add"),
    ("csiso96jisc62291984kana", "JIS_C6229-1984-kana"),
    ("isoir96", "JIS_C6229-1984-kana"),
    ("jisc62291984kana", "JIS_C6229-1984-kana"),
    ("csjisencoding", "JIS_Encoding"),
    ("jisencoding", "JIS_Encoding"),
    ("cshalfwidthkatakana", "JIS_X0201"),
    ("jisx201", "JIS_X0201"),
    ("x201", "JIS_X0201"),
    ("csiso159jisx2121990", "JIS_X0212-1990"),
    ("isoir159", "JIS_X0212-1990"),
    ("jisx2121990", "JIS_X0212-1990"),
    ("x212", "JIS_X0212-1990"),
    ("csiso141jusib1002", "JUS_I.B1.002"),
    ("iso646yu", "JUS_I.B1.002"),
    ("isoir141", "JUS_I.B1.002"),
    ("js", "JUS_I.B1.002"),
    ("jusib1002", "JUS_I.B1.002"),
    ("yu", "JUS_I.B1.002"),
    ("csiso147macedonian", "JUS_I.B1.003-mac"),
    ("isoir147", "JUS_I.B1.003-mac"),
    ("jusib1003mac", "JUS_I.B1.003-mac"),
    ("macedonian", "JUS_I.B1.003-mac"),
    ("csiso146serbian", "JUS_I.B1.003-serb"),
    ("isoir146", "JUS_I.B1.003-serb"),
    ("jusib1003serb", "JUS_I.B1.003-serb"),
    ("serbian", "JUS_I.B1.003-serb"),
    ("koi7switched", "KOI7-switched"),
    ("cskoi8r", "KOI8-R"),
    ("koi8r", "KOI8-R"),
    ("koi8u", "KOI8-U"),
    ("csksc5636", "KSC5636"),
    ("iso646kr", "KSC5636"),
    ("ksc5636", "KSC5636"),
    ("cskz1048", "KZ-1048"),
    ("kz1048", "KZ-1048"),
    ("rk1048", "KZ-1048"),
    ("strk10482002", "KZ-1048"),
    ("csiso19latingreek", "latin-greek"),
    ("isoir19", "latin-greek"),
    ("latingreek", "latin-greek"),
    ("csiso27latingreek1", "Latin-greek-1"),
    ("isoir27", "Latin-greek-1"),
    ("latingreek1", "Latin-greek-1"),
    ("csiso158lap", "latin-lap"),
    ("isoir158", "latin-lap"),
    ("lap", "latin-lap"),
    ("latinlap", "latin-lap"),
    ("csmacintosh", "macintosh"),
    ("mac", "macintosh"),
    ("macintosh", "macintosh"),
    ("csmicrosoftpublishing", "Microsoft-Publishing"),
    ("microsoftpublishing", "Microsoft-Publishing"),
    ("csmnem", "MNEM"),
    ("mnem", "MNEM"),
    ("csmnemonic", "MNEMONIC"),
    ("mnemonic", "MNEMONIC"),
    ("csiso86hungarian", "MSZ_7795.3"),
    ("hu", "MSZ_7795.3"),
    ("iso646hu", "MSZ_7795.3"),
    ("isoir86", "MSZ_7795.3"),
    ("msz77953", "MSZ_7795.3"),
    ("csnatsdano", "NATS-DANO"),
    ("natsdano", "NATS-DANO"),
    ("csnatsdanoadd", "NATS-DANO-ADD"),
    ("natsdanoadd", "NATS-DANO-ADD"),
    ("csnatssefi", "NATS-SEFI"),
    ("isoir81", "NATS-SEFI"),
    ("natssefi", "NATS-SEFI"),
    ("csnatssefiadd", "NATS-SEFI-ADD"),
    ("isoir82", "NATS-SEFI-ADD"),
    ("natssefiadd", "NATS-SEFI-ADD"),
    ("csiso151cuba", "NC_NC00-10:81"),
    ("cuba", "NC_NC00-10:81"),
    ("iso646cu", "NC_NC00-10:81"),
    ("isoir151", "NC_NC00-10:81"),
    ("ncnc1081", "NC_NC00-10:81"),
    ("csiso69french", "NF_Z_62-010"),
    ("fr", "NF_Z_62-010"),
    ("iso646fr", "NF_Z_62-010"),
    ("isoir69", "NF_Z_62-010"),
    ("nfz62010", "NF_Z_62-010"),
    ("csiso25french", "NF_Z_62-010_(1973)"),
    ("iso646fr1", "NF_Z_62-010_(1973)"),
    ("isoir25", "NF_Z_62-010_(1973)"),
    ("nfz620101973", "NF_Z_62-010_(1973)"),
    ("csiso60danishnorwegian", "NS_4551-1"),
    ("csiso60norwegian1", "NS_4551-1"),
    ("iso646no", "NS_4551-1"),
    ("isoir60", "NS_4551-1"),
    ("no", "NS_4551-1"),
    ("ns45511", "NS_4551-1"),
    ("csiso61norwegian2", "NS_4551-2"),
    ("iso646no2", "NS_4551-2"),
    ("isoir61", "NS_4551-2"),
    ("no2", "NS_4551-2"),
    ("ns45512", "NS_4551-2"),
    ("osdebcdicdf3irv", "OSD_EBCDIC_DF03_IRV"),
    ("osdebcdicdf41", "OSD_EBCDIC_DF04_1"),
    ("osdebcdicdf415", "OSD_EBCDIC_DF04_15"),
    ("cspc8danishnorwegian", "PC8-Danish-Norwegian"),
    ("pc8danishnorwegian", "PC8-Danish-Norwegian"),
    ("cspc8turkish", "PC8-Turkish"),
    ("pc8turkish", "PC8-Turkish"),
    ("csiso16portuguese", "PT"),
    ("iso646pt", "PT"),
    ("isoir16", "PT"),
    ("pt", "PT"),
    ("csiso84portuguese2", "PT2"),
    ("iso646pt2", "PT2"),
    ("isoir84", "PT2"),
    ("pt2", "PT2"),
    ("cp154", "PTCP154"),
    ("csptcp154", "PTCP154"),
    ("cyrillicasian", "PTCP154"),
    ("pt154", "PTCP154"),
    ("ptcp154", "PTCP154"),
    ("scsu", "SCSU"),
    ("csiso10swedish", "SEN_850200_B"),
    ("fi", "SEN_850200_B"),
    ("iso646fi", "SEN_850200_B"),
    ("iso646se", "SEN_850200_B"),
    ("isoir10", "SEN_850200_B"),
    ("se", "SEN_850200_B"),
    ("sen850200b", "SEN_850200_B"),
    ("csiso11swedishfornames", "SEN_850200_C"),
    ("iso646se2", "SEN_850200_C"),
    ("isoir11", "SEN_850200_C"),
    ("se2", "SEN_850200_C"),
    ("sen850200c", "SEN_850200_C"),
    ("csiso102t617bit", "T.61-7bit"),
    ("isoir102", "T.61-7bit"),
    ("t617bit", "T.61-7bit"),
    ("csiso103t618bit", "T.61-8bit"),
    ("isoir103", "T.61-8bit"),
    ("t61", "T.61-8bit"),
    ("t618bit", "T.61-8bit"),
    ("csiso128t101g2", "T.101-G2"),
    ("isoir128", "T.101-G2"),
    ("t101g2", "T.101-G2"),
    ("cstscii", "TSCII"),
    ("tscii", "TSCII"),
    ("csunicode11", "UNICODE-1-1"),
    ("unicode11", "UNICODE-1-1"),
    ("csunicode11utf7", "UNICODE-1-1-UTF-7"),
    ("unicode11utf7", "UNICODE-1-1-UTF-7"),
    ("csunknown8bit", "UNKNOWN-8BIT"),
    ("unknown8bit", "UNKNOWN-8BIT"),
    ("ansix341968", "US-ASCII"),
    ("ansix341986", "US-ASCII"),
    ("ascii", "US-ASCII"),
    ("cp367", "US-ASCII"),
    ("csascii", "US-ASCII"),
    ("ibm367", "US-ASCII"),
    ("iso646irv1991", "US-ASCII"),
    ("iso646us", "US-ASCII"),
    ("isoir6", "US-ASCII"),
    ("us", "US-ASCII"),
    ("usascii", "US-ASCII"),
    ("csusdk", "us-dk"),
    ("usdk", "us-dk"),
    ("utf7", "UTF-7"),
    ("utf8", "UTF-8"),
    ("utf16", "UTF-16"),
    ("utf16be", "UTF-16BE"),
    ("utf16le", "UTF-16LE"),
    ("utf32", "UTF-32"),
    ("utf32be", "UTF-32BE"),
    ("utf32le", "UTF-32LE"),
    ("csventurainternational", "Ventura-International"),
    ("venturainternational", "Ventura-International"),
    ("csventuramath", "Ventura-Math"),
    ("venturamath", "Ventura-Math"),
    ("csventuraus", "Ventura-US"),
    ("venturaus", "Ventura-US"),
    ("csiso70videotexsupp1", "videotex-suppl"),
    ("isoir70", "videotex-suppl"),
    ("videotexsuppl", "videotex-suppl"),
    ("csviqr", "VIQR"),
    ("viqr", "VIQR"),
    ("csviscii", "VISCII"),
    ("viscii", "VISCII"),
    ("csshiftjis", "Windows-31J"),
    ("cswindows31j", "Windows-31J"),
    ("mskanji", "Windows-31J"),
    ("shiftjis", "Windows-31J"),
    ("windows31j", "Windows-31J"),
    ("iso885911", "windows-874"),
    ("tis620", "windows-874"),
    ("cseuckr", "windows-949"),
    ("csksc56011987", "windows-949"),
    ("euckr", "windows-949"),
    ("isoir149", "windows-949"),
    ("korean", "windows-949"),
    ("ksc5601", "windows-949"),
    ("ksc56011987", "windows-949"),
    ("ksc56011989", "windows-949"),
    ("windows949", "windows-949"),
    ("windows1250", "windows-1250"),
    ("windows1251", "windows-1251"),
    ("cp819", "windows-1252"),
    ("csisolatin1", "windows-1252"),
    ("ibm819", "windows-1252"),
    ("iso88591", "windows-1252"),
    ("iso885911987", "windows-1252"),
    ("isoir100", "windows-1252"),
    ("l1", "windows-1252"),
    ("latin1", "windows-1252"),
    ("windows1252", "windows-1252"),
    ("windows1253", "windows-1253"),
    ("csisolatin5", "windows-1254"),
    ("iso88599", "windows-1254"),
    ("iso885991989", "windows-1254"),
    ("isoir148", "windows-1254"),
    ("l5", "windows-1254"),
    ("latin5", "windows-1254"),
    ("windows1254", "windows-1254"),
    ("windows1255", "windows-1255"),
    ("windows1256", "windows-1256"),
    ("windows1257", "windows-1257"),
    ("windows1258", "windows-1258"),
];

/// `encoding( $charset )`.
pub fn encoding(charset: &Value) -> Result<Vec<u8>, Thrown> {
    let original = string_param("encoding", 1, "charset", charset)?;
    // preg_replace( '/(?:[^a-zA-Z0-9]+|([^0-9])0+)/', '\1', $charset )
    let mut normalized: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < original.len() {
        let c = original[i];
        if !c.is_ascii_alphanumeric() {
            while i < original.len() && !original[i].is_ascii_alphanumeric() {
                i += 1;
            }
        } else if !c.is_ascii_digit() && original.get(i + 1) == Some(&b'0') {
            normalized.push(c);
            i += 1;
            while original.get(i) == Some(&b'0') {
                i += 1;
            }
        } else {
            normalized.push(c);
            i += 1;
        }
    }
    let key = normalized.to_ascii_lowercase();
    Ok(CHARSETS
        .iter()
        .find(|(alias, _)| alias.as_bytes() == key.as_slice())
        .map_or(original, |(_, canonical)| canonical.as_bytes().to_vec()))
}

/// `SimplePie\Misc::parse_date(string $dt)`.
pub fn parse_date(dt: &Value) -> Result<Value, Thrown> {
    let s = string_param("parse_date", 1, "dt", dt)?;
    let parser = crate::simplepie::date::ParseDate::get_singleton();
    Ok(match parser.parse_bytes(&s) {
        Some(ts) => Value::Int(ts),
        None => Value::Bool(false),
    })
}

/// `SimplePie\Misc::entities_decode(string $data)`.
pub fn entities_decode(data: &Value) -> Result<Vec<u8>, Thrown> {
    let s = string_param("entities_decode", 1, "data", data)?;
    let mut dec = crate::simplepie::decode_entities::DecodeHtmlEntities::from_bytes(s);
    Ok(dec.parse())
}

/// `SimplePie\Misc::silence_errors(int $num, string $str)`.
pub fn silence_errors(num: &Value, msg: &Value) -> Result<bool, Thrown> {
    let _ = int_param("silence_errors", 1, "num", num)?;
    let _ = string_param("silence_errors", 2, "str", msg)?;
    Ok(true)
}

fn is_html_ws(b: u8) -> bool {
    matches!(b, 0x09..=0x0D | 0x20)
}

fn scan_html_attr(s: &[u8], start: usize) -> Option<(usize, Vec<u8>, Vec<u8>)> {
    let mut i = start;
    let ws_start = i;
    while i < s.len() && is_html_ws(s[i]) {
        i += 1;
    }
    if i == ws_start || i >= s.len() {
        return None;
    }
    if is_html_ws(s[i]) || s[i] == b'/' || s[i] == b'>' {
        return None;
    }
    let name_start = i;
    i += 1;
    while i < s.len() && !is_html_ws(s[i]) && s[i] != b'/' && s[i] != b'=' && s[i] != b'>' {
        i += 1;
    }
    let name = s[name_start..i].to_vec();
    let mut j = i;
    while j < s.len() && is_html_ws(s[j]) {
        j += 1;
    }
    if s.get(j) == Some(&b'=') {
        j += 1;
        while j < s.len() && is_html_ws(s[j]) {
            j += 1;
        }
        if j < s.len() && (s[j] == b'"' || s[j] == b'\'') {
            let q = s[j];
            j += 1;
            let val_start = j;
            if let Some(rel) = s[j..].iter().position(|&b| b == q) {
                let val = s[val_start..j + rel].to_vec();
                return Some((j + rel + 1, name, val));
            }
            // Unclosed quote: fallback to unquoted/empty value after '='
            return Some((j - 1, name, Vec::new()));
        }
        if j < s.len() && !is_html_ws(s[j]) && s[j] != b'"' && s[j] != b'\'' && s[j] != b'>' {
            let val_start = j;
            j += 1;
            while j < s.len() && !is_html_ws(s[j]) && s[j] != b'>' {
                j += 1;
            }
            return Some((j, name, s[val_start..j].to_vec()));
        }
        return Some((j, name, Vec::new()));
    }
    Some((i, name.clone(), name))
}

/// `SimplePie\Misc::get_element(string $realname, string $string)`.
pub fn get_element(realname: &Value, input: &Value) -> Result<PhpArray, Thrown> {
    let name = string_param("get_element", 1, "realname", realname)?;
    let s = string_param("get_element", 2, "string", input)?;
    let mut out = PhpArray::new();
    if name.is_empty() {
        return Ok(out);
    }
    let mut closing = Vec::with_capacity(name.len() + 3);
    closing.extend_from_slice(b"</");
    closing.extend_from_slice(&name);
    closing.push(b'>');

    let mut pos = 0usize;
    let mut idx = 0i64;
    while pos < s.len() {
        let Some(rel) = s[pos..].iter().position(|&b| b == b'<') else {
            break;
        };
        let tag_start = pos + rel;
        let name_start = tag_start + 1;
        if name_start + name.len() > s.len()
            || !s[name_start..name_start + name.len()].eq_ignore_ascii_case(&name)
        {
            pos = name_start;
            continue;
        }
        let attrs_start = name_start + name.len();
        let mut cur = attrs_start;
        let mut parsed_attrs: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        while let Some((next, k, v)) = scan_html_attr(&s, cur) {
            parsed_attrs.push((k, v));
            cur = next;
        }
        let mut ws_end = cur;
        while ws_end < s.len() && is_html_ws(s[ws_end]) {
            ws_end += 1;
        }
        let (end_pos, self_closing, content) = if s.get(ws_end) == Some(&b'>') {
            let after_gt = ws_end + 1;
            // Try matching `>(.*)</$name>` (case-insensitive, shortest match)
            let mut found_close = None;
            if after_gt + closing.len() <= s.len() {
                for p in after_gt..=s.len() - closing.len() {
                    if s[p..p + closing.len()].eq_ignore_ascii_case(&closing) {
                        found_close = Some(p);
                        break;
                    }
                }
            }
            if let Some(cp) = found_close {
                (cp + closing.len(), false, Some(s[after_gt..cp].to_vec()))
            } else {
                (after_gt, true, None)
            }
        } else if s.get(ws_end) == Some(&b'/') && s.get(ws_end + 1) == Some(&b'>') {
            (ws_end + 2, true, None)
        } else {
            pos = name_start;
            continue;
        };

        let mut item = PhpArray::new();
        item.insert(
            Key::from_bytes(b"tag".to_vec()),
            Value::String(name.clone()),
        );
        item.insert(
            Key::from_bytes(b"full".to_vec()),
            Value::String(s[tag_start..end_pos].to_vec()),
        );
        item.insert(
            Key::from_bytes(b"offset".to_vec()),
            Value::Int(tag_start as i64),
        );
        item.insert(
            Key::from_bytes(b"self_closing".to_vec()),
            Value::Bool(self_closing),
        );
        if let Some(c) = content {
            item.insert(Key::from_bytes(b"content".to_vec()), Value::String(c));
        }
        let mut attribs = PhpArray::new();
        for (k, v) in parsed_attrs {
            let mut entry = PhpArray::new();
            let decoded =
                crate::simplepie::decode_entities::DecodeHtmlEntities::from_bytes(v).parse();
            entry.insert(Key::from_bytes(b"data".to_vec()), Value::String(decoded));
            attribs.insert(Key::from_bytes(k.to_ascii_lowercase()), Value::Array(entry));
        }
        item.insert(Key::from_bytes(b"attribs".to_vec()), Value::Array(attribs));
        out.insert(Key::Int(idx), Value::Array(item));
        idx += 1;
        pos = end_pos;
    }
    Ok(out)
}
/// `SimplePie\Misc::xml_encoding()` in `wp-includes/SimplePie/src/Misc.php`.
///
/// Check the XML Appendix F prefixes in PHP's order, then use the XML
/// declaration parser wherever the source permits a declaration to override
/// the default. The BOM branches return immediately.
pub fn xml_encoding(data: &[u8]) -> Vec<Vec<u8>> {
    for (bom, encoding) in [
        (&b"\0\0\xfe\xff"[..], &b"UTF-32BE"[..]),
        (b"\xff\xfe\0\0", b"UTF-32LE"),
        (b"\xfe\xff", b"UTF-16BE"),
        (b"\xff\xfe", b"UTF-16LE"),
        (b"\xef\xbb\xbf", b"UTF-8"),
    ] {
        if data.starts_with(bom) {
            return vec![encoding.to_vec()];
        }
    }

    for (prefix, close, offset, encoding) in [
        (
            &b"\0\0\0<\0\0\0?\0\0\0x\0\0\0m\0\0\0l"[..],
            &b"\0\0\0?\0\0\0>"[..],
            20,
            "UTF-32BE",
        ),
        (
            b"<\0\0\0?\0\0\0x\0\0\0m\0\0\0l\0\0\0",
            b"?\0\0\0>\0\0\0",
            20,
            "UTF-32LE",
        ),
        (b"\0<\0?\0x\0m\0l", b"\0?\0>", 20, "UTF-16BE"),
        (b"<\0?\0x\0m\0l\0", b"?\0>\0", 20, "UTF-16LE"),
        (b"<?xml", b"?>", 5, "UTF-8"),
    ] {
        if !data.starts_with(prefix) {
            continue;
        }
        let mut candidates = Vec::new();
        if let Some(end) = data.windows(close.len()).position(|window| window == close) {
            // The pinned UTF-16 branches start at byte 20 but still calculate
            // the length from byte 10.
            let limit = (offset + end.saturating_sub(prefix.len())).min(data.len());
            let declaration = data.get(offset..limit).unwrap_or_default();
            let decoded = transcode_to_utf8(declaration, encoding.as_bytes()).unwrap_or_default();
            let mut parser = super::xml_declaration::Parser::new(&decoded);
            if parser.parse() {
                candidates.push(parser.encoding);
            }
        }
        candidates.push(encoding.as_bytes().to_vec());
        return candidates;
    }

    vec![b"UTF-8".to_vec()]
}

/// The Unicode, ASCII and Windows-1252 paths used by raw feed parsing in
/// `SimplePie\Misc::change_encoding()` (`wp-includes/SimplePie/src/Misc.php`).
/// The feed initializer can try the next candidate when a legacy codec is unavailable.
pub(super) fn transcode_to_utf8(data: &[u8], input: &[u8]) -> Option<Vec<u8>> {
    let input = encoding(&Value::String(input.to_vec())).ok()?;
    if input == b"windows-1252" {
        return Some(windows_1252_to_utf8(data));
    }
    let converted = match input.as_slice() {
        b"UTF-8" => {
            let mut output = Vec::with_capacity(data.len());
            for chunk in data.utf8_chunks() {
                output.extend_from_slice(chunk.valid().as_bytes());
                if !chunk.invalid().is_empty() {
                    output.push(b'?');
                }
            }
            output
        }
        b"US-ASCII" => data[..data
            .iter()
            .position(|&byte| byte >= 0x80)
            .unwrap_or(data.len())]
            .to_vec(),
        b"UTF-16BE" | b"UTF-16LE" => utf16_to_utf8(data, input == b"UTF-16LE"),
        b"UTF-16" => {
            if let Some(data) = data.strip_prefix(b"\xff\xfe") {
                utf16_to_utf8(data, true)
            } else {
                utf16_to_utf8(data.strip_prefix(b"\xfe\xff").unwrap_or(data), false)
            }
        }
        b"UTF-32BE" | b"UTF-32LE" => utf32_to_utf8(data, input == b"UTF-32LE"),
        b"UTF-32" => {
            if let Some(data) = data.strip_prefix(b"\xff\xfe\0\0") {
                utf32_to_utf8(data, true)
            } else {
                utf32_to_utf8(data.strip_prefix(b"\0\0\xfe\xff").unwrap_or(data), false)
            }
        }
        _ => return None,
    };
    super::strings::truthy(&converted).then_some(converted)
}

fn utf16_to_utf8(data: &[u8], little_endian: bool) -> Vec<u8> {
    let (units, trailing) = data.as_chunks::<2>();
    let mut output: String = char::decode_utf16(units.iter().map(|&unit| {
        if little_endian {
            u16::from_le_bytes(unit)
        } else {
            u16::from_be_bytes(unit)
        }
    }))
    .map(|decoded| decoded.unwrap_or('?'))
    .collect();
    if !trailing.is_empty() {
        output.push('?');
    }
    output.into_bytes()
}

fn utf32_to_utf8(data: &[u8], little_endian: bool) -> Vec<u8> {
    let (units, trailing) = data.as_chunks::<4>();
    let mut output: String = units
        .iter()
        .map(|&unit| {
            let codepoint = if little_endian {
                u32::from_le_bytes(unit)
            } else {
                u32::from_be_bytes(unit)
            };
            char::from_u32(codepoint).unwrap_or('?')
        })
        .collect();
    if !trailing.is_empty() {
        output.push('?');
    }
    output.into_bytes()
}
