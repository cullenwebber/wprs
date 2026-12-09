//! PHPMailer 7.1.1 MIME assembly, header/body/attachment formatting, address
//! parsing, host/date validation, and HTML-to-text helpers on [`MailerObject`].
use crate::mailer_obj::{
    EXCEPTION, MailerObject, array_element, empty, exception, file_is_accessible, identical, key,
    matches, pair, push, s, sarg,
};
use crate::mailer_tables::PATTERN_FILTER_EMAIL;
use crate::phpmailer::php_trim;
use crate::phpmailer_lib::{self as lib, HeaderProps, Thrown};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::{SystemTime, UNIX_EPOCH};
use wprs_php::{Key, PhpArray, Value, pcre};

type R<T> = Result<T, Thrown>;

const VERSION: &[u8] = b"7.1.1";

const XCLIENT_ALLOWED: [&[u8]; 8] = [
    b"NAME",
    b"ADDR",
    b"PORT",
    b"PROTO",
    b"HELO",
    b"LOGIN",
    b"DESTADDR",
    b"DESTPORT",
];

const MSG_ID_PATTERN: &str = concat!(
    r"/^<((([a-z\d!#$%&'*+\/=?^_`{|}~-]+(\.[a-z\d!#$%&'*+\/=?^_`{|}~-]+)*)",
    r#"|("(([\x01-\x08\x0B\x0C\x0E-\x1F\x7F]|[\x21\x23-\x5B\x5D-\x7E])"#,
    r#"|(\\[\x01-\x09\x0B\x0C\x0E-\x7F]))*"))@(([a-z\d!#$%&'*+\/=?^_`{|}~-]+"#,
    r"(\.[a-z\d!#$%&'*+\/=?^_`{|}~-]+)*)|(\[(([\x01-\x08\x0B\x0C\x0E-\x1F\x7F]",
    r"|[\x21-\x5A\x5E-\x7E])|(\\[\x01-\x09\x0B\x0C\x0E-\x7F]))*\])))>\z/i"
);

const PARSE_EMAIL_PATTERN: &str =
    r#"/^\s*(?:(?:"([^"]*)"|'([^']*)'|([^<]*?))\s*)?<\s*([^>]+)\s*>\s*$/"#;

/// PHP `is_numeric` on an ASCII string (after dot stripping in `isValidHost`).
fn php_is_numeric(bytes: &[u8]) -> bool {
    let mut b = bytes;
    while let Some((&first, rest)) = b.split_first() {
        if matches!(first, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
            b = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = b.split_last() {
        if matches!(last, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
            b = rest;
        } else {
            break;
        }
    }
    if b.is_empty() {
        return false;
    }
    let mut i = 0;
    if matches!(b[i], b'+' | b'-') {
        i += 1;
    }
    let mut digits = false;
    while i < b.len() && b[i].is_ascii_digit() {
        digits = true;
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            digits = true;
            i += 1;
        }
    }
    if !digits {
        return false;
    }
    if i < b.len() && matches!(b[i], b'e' | b'E') {
        i += 1;
        if i < b.len() && matches!(b[i], b'+' | b'-') {
            i += 1;
        }
        let mut exp_digits = false;
        while i < b.len() && b[i].is_ascii_digit() {
            exp_digits = true;
            i += 1;
        }
        if !exp_digits {
            return false;
        }
    }
    i == b.len()
}

/// Validates a hostname matching `/^[a-z\d.-]+$/i` the way `filter_var('https://' . $h, FILTER_VALIDATE_URL)` does.
fn is_valid_url_host(host: &[u8]) -> bool {
    if host.is_empty() || host.len() > 255 {
        return false;
    }
    let trimmed = host.strip_suffix(b".").unwrap_or(host);
    if trimmed.is_empty() {
        return false;
    }
    for label in trimmed.split(|&b| b == b'.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if !label[0].is_ascii_alphanumeric() || !label[label.len() - 1].is_ascii_alphanumeric() {
            return false;
        }
        if !label
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return false;
        }
    }
    true
}

/// `PHPMailer::isValidHost( $host )`.
pub fn is_valid_host(host: &Value) -> R<bool> {
    if empty(host) || !matches!(host, Value::String(_)) {
        return Ok(false);
    }
    let h = host.to_string_bytes();
    if h.len() > 256 || !matches(r"/^([a-z\d.-]*|\[[a-f\d:]+\])$/i", &h)? {
        return Ok(false);
    }
    if h.len() > 2 && h[0] == b'[' && h[h.len() - 1] == b']' {
        let inner = std::str::from_utf8(&h[1..h.len() - 1]).unwrap_or("");
        return Ok(inner.parse::<Ipv6Addr>().is_ok());
    }
    let nodots: Vec<u8> = h.iter().copied().filter(|&b| b != b'.').collect();
    if php_is_numeric(&nodots) {
        let s = std::str::from_utf8(&h).unwrap_or("");
        return Ok(s.parse::<Ipv4Addr>().is_ok());
    }
    Ok(is_valid_url_host(&h))
}

/// Days since 1970-01-01 (Howard Hinnant's civil calendar algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m_adj = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * m_adj + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

/// Civil date `(year, month 1..=12, day 1..=31, weekday 0=Sun..=6=Sat)` from days since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u32, u32, usize) {
    let wday = ((z + 4).rem_euclid(7)) as usize;
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d, wday)
}

fn format_rfc822(unix_ts: i64, offset_secs: i32) -> Vec<u8> {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let local = unix_ts + offset_secs as i64;
    let days = local.div_euclid(86400);
    let secs = local.rem_euclid(86400);
    let hour = secs / 3600;
    let min = (secs % 3600) / 60;
    let sec = secs % 60;
    let (y, m, d, wday) = civil_from_days(days);
    let sign = if offset_secs >= 0 { '+' } else { '-' };
    let abs_off = offset_secs.unsigned_abs();
    let off_h = abs_off / 3600;
    let off_m = (abs_off % 3600) / 60;
    format!(
        "{}, {} {} {:04} {:02}:{:02}:{:02} {}{:02}{:02}",
        DAYS[wday],
        d,
        MONTHS[(m - 1) as usize],
        y,
        hour,
        min,
        sec,
        sign,
        off_h,
        off_m
    )
    .into_bytes()
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// `PHPMailer::rfcDate()`.
pub fn rfc_date() -> Vec<u8> {
    format_rfc822(now_unix(), 0)
}

fn parse_tz_offset(s: &str) -> Option<i32> {
    let s = s.trim();
    if s.is_empty()
        || s.eq_ignore_ascii_case("Z")
        || s.eq_ignore_ascii_case("UTC")
        || s.eq_ignore_ascii_case("GMT")
    {
        return Some(0);
    }
    let sign = match s.as_bytes().first()? {
        b'+' => 1i32,
        b'-' => -1i32,
        _ => return None,
    };
    let rest = &s[1..];
    let (h_str, m_str) = if let Some((h, m)) = rest.split_once(':') {
        (h, m)
    } else if rest.len() == 4 {
        (&rest[..2], &rest[2..])
    } else if rest.len() == 2 {
        (rest, "00")
    } else {
        return None;
    };
    let h: i32 = h_str.parse().ok()?;
    let m: i32 = m_str.parse().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    Some(sign * (h * 3600 + m * 60))
}

fn parse_month_name(s: &str) -> Option<u32> {
    match s.to_ascii_lowercase().as_str() {
        "jan" | "january" => Some(1),
        "feb" | "february" => Some(2),
        "mar" | "march" => Some(3),
        "apr" | "april" => Some(4),
        "may" => Some(5),
        "jun" | "june" => Some(6),
        "jul" | "july" => Some(7),
        "aug" | "august" => Some(8),
        "sep" | "sept" | "september" => Some(9),
        "oct" | "october" => Some(10),
        "nov" | "november" => Some(11),
        "dec" | "december" => Some(12),
        _ => None,
    }
}

fn parse_hms(s: &str) -> Option<(u32, u32, u32)> {
    let mut parts = s.split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let sec: u32 = parts.next().unwrap_or("0").parse().ok()?;
    if h > 23 || m > 59 || sec > 59 || parts.next().is_some() {
        return None;
    }
    Some((h, m, sec))
}

/// Parses `@ts`, ISO-8601, or RFC-2822/5322 date strings into `(unix_ts, offset_secs)`.
fn parse_date_string(raw: &str) -> Option<(i64, i32)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('@') {
        let ts: i64 = rest.trim().parse().ok()?;
        return Some((ts, 0));
    }
    // ISO 8601: YYYY-MM-DD([T ]HH:MM:SS(.frac)?(tz)?)?
    if s.len() >= 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-' {
        let y: i64 = s[0..4].parse().ok()?;
        let m: u32 = s[5..7].parse().ok()?;
        let d: u32 = s[8..10].parse().ok()?;
        if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return None;
        }
        let rest = s[10..].trim();
        let (h, min, sec, off) = if rest.is_empty() {
            (0, 0, 0, 0)
        } else {
            let rest = rest
                .strip_prefix('T')
                .or_else(|| rest.strip_prefix('t'))
                .unwrap_or(rest)
                .trim();
            // Split time from timezone
            let tz_pos = rest.find(['Z', 'z', '+', '-', ' ']);
            let (time_part, tz_part) = match tz_pos {
                Some(p) => (&rest[..p], &rest[p..]),
                None => (rest, ""),
            };
            let time_no_frac = time_part.split('.').next().unwrap_or(time_part);
            let (h, min, sec) = parse_hms(time_no_frac)?;
            let off = parse_tz_offset(tz_part)?;
            (h, min, sec, off)
        };
        let days = days_from_civil(y, m, d);
        let ts = days * 86400 + h as i64 * 3600 + min as i64 * 60 + sec as i64 - off as i64;
        return Some((ts, off));
    }
    // RFC 2822 / 5322: [Day, ]D Mon YYYY HH:MM:SS TZ
    let after_day = match s.split_once(',') {
        Some((_, r)) => r.trim(),
        None => s,
    };
    let tokens: Vec<&str> = after_day.split_whitespace().collect();
    if tokens.len() >= 4 {
        let d: u32 = tokens[0].parse().ok()?;
        let m = parse_month_name(tokens[1])?;
        let y: i64 = tokens[2].parse().ok()?;
        let (h, min, sec) = parse_hms(tokens[3])?;
        let off = if tokens.len() >= 5 {
            parse_tz_offset(tokens[4])?
        } else {
            0
        };
        if !(1..=31).contains(&d) {
            return None;
        }
        let days = days_from_civil(y, m, d);
        let ts = days * 86400 + h as i64 * 3600 + min as i64 * 60 + sec as i64 - off as i64;
        return Some((ts, off));
    }
    None
}

/// `PHPMailer::sanitiseDate( $date )`.
pub fn sanitise_date(date: &Value) -> Vec<u8> {
    let Value::String(bytes) = date else {
        return rfc_date();
    };
    if bytes.is_empty() {
        return rfc_date();
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return rfc_date();
    };
    let Some((ts, off)) = parse_date_string(text) else {
        return rfc_date();
    };
    if ts > now_unix() {
        return rfc_date();
    }
    format_rfc822(ts, off)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

fn decode_q_word(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'_' {
            out.push(b' ');
            i += 1;
        } else if input[i] == b'=' && i + 2 < input.len() {
            if let (Some(hi), Some(lo)) = (hex_val(input[i + 1]), hex_val(input[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
            out.push(input[i]);
            i += 1;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    out
}

fn b64_val(b: u8) -> Option<u32> {
    match b {
        b'A'..=b'Z' => Some((b - b'A') as u32),
        b'a'..=b'z' => Some((b - b'a' + 26) as u32),
        b'0'..=b'9' => Some((b - b'0' + 52) as u32),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn decode_b_word(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for &b in input {
        if b == b'=' {
            break;
        }
        if let Some(v) = b64_val(b) {
            buf = (buf << 6) | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push(((buf >> bits) & 0xFF) as u8);
            }
        }
    }
    out
}

fn sanitize_utf8_qmark(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match std::str::from_utf8(&bytes[i..]) {
            Ok(valid) => {
                out.extend_from_slice(valid.as_bytes());
                break;
            }
            Err(e) => {
                let valid_len = e.valid_up_to();
                out.extend_from_slice(&bytes[i..i + valid_len]);
                out.push(b'?');
                i += valid_len + e.error_len().unwrap_or(bytes.len() - (i + valid_len));
            }
        }
    }
    out
}

fn transcode(bytes: &[u8], from_cs: &[u8], to_cs: &[u8]) -> Vec<u8> {
    let from_low = from_cs.to_ascii_lowercase();
    let to_low = to_cs.to_ascii_lowercase();
    let is_utf8 = |c: &[u8]| matches!(c, b"utf-8" | b"utf8");
    let is_latin1 = |c: &[u8]| matches!(c, b"iso-8859-1" | b"iso8859-1" | b"latin1" | b"latin-1");
    if is_utf8(&from_low) && is_utf8(&to_low) {
        return sanitize_utf8_qmark(bytes);
    }
    if is_utf8(&from_low) && is_latin1(&to_low) {
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            match std::str::from_utf8(&bytes[i..]) {
                Ok(valid) => {
                    for c in valid.chars() {
                        out.push(if (c as u32) <= 0xFF { c as u8 } else { b'?' });
                    }
                    break;
                }
                Err(e) => {
                    let valid_len = e.valid_up_to();
                    if let Ok(valid) = std::str::from_utf8(&bytes[i..i + valid_len]) {
                        for c in valid.chars() {
                            out.push(if (c as u32) <= 0xFF { c as u8 } else { b'?' });
                        }
                    }
                    out.push(b'?');
                    i += valid_len + e.error_len().unwrap_or(bytes.len() - (i + valid_len));
                }
            }
        }
        return out;
    }
    if is_latin1(&from_low) && is_utf8(&to_low) {
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            out.push(char::from(b));
        }
        return out.into_bytes();
    }
    bytes.to_vec()
}

/// `PHPMailer::decodeHeader( $value, $charset = 'iso-8859-1' )` (PHP 8.3+ path).
pub fn decode_header(value: &Value, charset: &Value) -> R<Vec<u8>> {
    let Value::String(raw) = value else {
        return Ok(Vec::new());
    };
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if !matches(r"/=\?.*\?=/s", raw)? {
        return Ok(raw.clone());
    }
    let target_cs = sarg("mb_internal_encoding", 1, "encoding", charset)?;
    // PHP 8.3+: preg_replace('/(\?=)\s+(=\?)/', '$1$2', $value)
    let (collapsed, _) =
        pcre::preg_replace(br"/(\?=)\s+(=\?)/", b"$1$2", raw, None).map_err(|e| Thrown {
            class: "Error",
            message: e.to_string(),
        })?;
    // Decode each `=?charset?enc?text?=` token.
    let mut out = Vec::with_capacity(collapsed.len());
    let mut i = 0;
    while i < collapsed.len() {
        if collapsed[i..].starts_with(b"=?") {
            let start = i + 2;
            if let Some(q1) = collapsed[start..].iter().position(|&b| b == b'?') {
                let cs = &collapsed[start..start + q1];
                let enc_pos = start + q1 + 1;
                if enc_pos + 1 < collapsed.len() && collapsed[enc_pos + 1] == b'?' {
                    let enc = collapsed[enc_pos].to_ascii_uppercase();
                    if matches!(enc, b'B' | b'Q') {
                        let text_start = enc_pos + 2;
                        if let Some(end_rel) =
                            collapsed[text_start..].windows(2).position(|w| w == b"?=")
                        {
                            let encoded = &collapsed[text_start..text_start + end_rel];
                            let decoded = if enc == b'B' {
                                decode_b_word(encoded)
                            } else {
                                decode_q_word(encoded)
                            };
                            out.extend_from_slice(&transcode(&decoded, cs, &target_cs));
                            i = text_start + end_rel + 2;
                            continue;
                        }
                    }
                }
            }
        }
        out.push(collapsed[i]);
        i += 1;
    }
    Ok(out)
}

/// `PHPMailer::parseEmailString( $input )`.
pub fn parse_email_string(input: &Value) -> R<Value> {
    let bytes = php_trim(&input.to_string_bytes()).to_vec();
    let mut out = PhpArray::new();
    if bytes.is_empty() {
        out.insert(key("name"), s(b""));
        out.insert(key("email"), s(b""));
        return Ok(Value::Array(out));
    }
    if let Some(groups) =
        pcre::preg_match(PARSE_EMAIL_PATTERN.as_bytes(), &bytes).map_err(|e| Thrown {
            class: "Error",
            message: e.to_string(),
        })?
    {
        let slice = |idx: usize| -> Option<&[u8]> {
            groups.get(idx).and_then(|o| *o).map(|(a, b)| &bytes[a..b])
        };
        let g1 = slice(1);
        let g2 = slice(2);
        let g3 = slice(3);
        let g4 = slice(4).unwrap_or(&[]);
        let name = if let Some(m) = g1.filter(|m| !m.is_empty()) {
            m.to_vec()
        } else if let Some(m) = g2.filter(|m| !m.is_empty()) {
            m.to_vec()
        } else if let Some(m) = g3 {
            php_trim(m).to_vec()
        } else {
            Vec::new()
        };
        out.insert(key("name"), Value::String(name));
        out.insert(key("email"), Value::String(php_trim(g4).to_vec()));
        return Ok(Value::Array(out));
    }
    out.insert(key("name"), s(b""));
    out.insert(key("email"), Value::String(bytes));
    Ok(Value::Array(out))
}

fn trim_chars<'a>(mut bytes: &'a [u8], chars: &[u8]) -> &'a [u8] {
    while let Some((&b, rest)) = bytes.split_first() {
        if chars.contains(&b) {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((&b, rest)) = bytes.split_last() {
        if chars.contains(&b) {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

/// Decodes HTML entities in ISO-8859-1: only entities whose decoded codepoint is <= 0xFF are decoded.
fn html_entity_decode_latin1(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'&'
            && let Some(semi) = input[i + 1..].iter().position(|&b| b == b';')
        {
            let candidate = &input[i..=i + 1 + semi];
            if candidate.len() <= 32 {
                let dec = wprs_formatting::html401::html_entity_decode_quotes(candidate);
                if dec != candidate
                    && let Ok(text) = std::str::from_utf8(&dec)
                    && text.chars().all(|c| (c as u32) <= 0xFF)
                {
                    for c in text.chars() {
                        out.push(c as u8);
                    }
                    i += candidate.len();
                    continue;
                }
            }
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

fn rawurldecode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%'
            && i + 2 < input.len()
            && let (Some(hi), Some(lo)) = (hex_val(input[i + 1]), hex_val(input[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

fn php_dirname(path: &[u8]) -> Vec<u8> {
    if path.is_empty() {
        return Vec::new();
    }
    let mut end = path.len();
    while end > 1 && path[end - 1] == b'/' {
        end -= 1;
    }
    let trimmed = &path[..end];
    match trimmed.iter().rposition(|&b| b == b'/') {
        None => b".".to_vec(),
        Some(0) => b"/".to_vec(),
        Some(pos) => {
            let mut d = pos;
            while d > 1 && trimmed[d - 1] == b'/' {
                d -= 1;
            }
            trimmed[..d].to_vec()
        }
    }
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

fn replace_bytes(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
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

impl MailerObject {
    fn header_line_le(&self, name: &[u8], value: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(name.len() + 2 + value.len() + self.le.len());
        out.extend_from_slice(name);
        out.extend_from_slice(b": ");
        out.extend_from_slice(value);
        out.extend_from_slice(&self.le);
        out
    }

    fn text_line_le(&self, value: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(value.len() + self.le.len());
        out.extend_from_slice(value);
        out.extend_from_slice(&self.le);
        out
    }

    fn encode_string_obj(&mut self, string: &Value, encoding: &Value) -> R<Vec<u8>> {
        let enc_bytes = sarg("strtolower", 1, "string", encoding)?;
        if !self.validate_encoding(&Value::String(enc_bytes.clone()))? {
            let mut msg = self.lang(b"encoding");
            msg.extend_from_slice(&enc_bytes);
            self.set_error(&msg);
            if self.exceptions() {
                return Err(exception(msg));
            }
            return Ok(Vec::new());
        }
        let encoded = lib::encode_string(string, encoding)?;
        let bytes = encoded.to_string_bytes();
        if self.le != b"\r\n" {
            let low = enc_bytes.to_ascii_lowercase();
            if matches!(low.as_slice(), b"base64" | b"7bit" | b"8bit") {
                return Ok(replace_bytes(&bytes, b"\r\n", &self.le));
            }
        }
        Ok(bytes)
    }

    fn boundary_at(&self, idx: i64) -> Vec<u8> {
        let b = self.array("boundary");
        b.get(&Key::Int(idx))
            .map(Value::to_string_bytes)
            .unwrap_or_default()
    }

    /// `PHPMailer::serverHostname()`.
    pub fn server_hostname(&self) -> R<Vec<u8>> {
        let host = self.get("Hostname");
        let candidate = if !empty(&host) {
            host
        } else {
            s(b"localhost.localdomain")
        };
        if !is_valid_host(&candidate)? {
            return Ok(b"localhost.localdomain".to_vec());
        }
        Ok(candidate.to_string_bytes())
    }

    /// `PHPMailer::setSMTPXclientAttribute( $name, $value )`.
    pub fn set_smtp_xclient_attribute(&mut self, name: &Value, value: &Value) -> R<Value> {
        let allowed = XCLIENT_ALLOWED.iter().any(|&a| name.loose_eq(&s(a)));
        if !allowed {
            return Ok(Value::Bool(false));
        }
        let mut attrs = self.array("SMTPXClient");
        let k = Key::from_bytes(name.to_string_bytes());
        if matches!(value, Value::Null) {
            if attrs.get(&k).is_some_and(|v| !matches!(v, Value::Null)) {
                attrs.remove(&k);
            }
        } else {
            attrs.insert(k, value.clone());
        }
        self.put("SMTPXClient", Value::Array(attrs));
        Ok(Value::Bool(true))
    }

    /// `PHPMailer::sign( $cert, $key, $pass, $extracerts = '' )`.
    pub fn sign(&mut self, cert: &Value, key_file: &Value, pass: &Value, extra: &Value) -> Value {
        self.put("sign_cert_file", cert.clone());
        self.put("sign_key_file", key_file.clone());
        self.put("sign_key_pass", pass.clone());
        self.put("sign_extracerts_file", extra.clone());
        Value::Null
    }

    /// `PHPMailer::getBoundaries()`.
    pub fn get_boundaries(&mut self) -> Value {
        if empty(&self.get("boundary")) {
            let mut bytes = [0u8; 32];
            let _ = getrandom::fill(&mut bytes);
            let digest = Sha256::digest(bytes);
            let b64 = base64::engine::general_purpose::STANDARD.encode(digest);
            let uid: Vec<u8> = b64
                .bytes()
                .filter(|b| !matches!(b, b'=' | b'+' | b'/'))
                .collect();
            self.put("uniqueid", Value::String(uid.clone()));
            let mut b = PhpArray::new();
            b.insert(
                Key::Int(1),
                Value::String([b"b1=_".as_slice(), &uid].concat()),
            );
            b.insert(
                Key::Int(2),
                Value::String([b"b2=_".as_slice(), &uid].concat()),
            );
            b.insert(
                Key::Int(3),
                Value::String([b"b3=_".as_slice(), &uid].concat()),
            );
            self.put("boundary", Value::Array(b));
        }
        self.get("boundary")
    }

    /// `PHPMailer::getMailMIME()`.
    pub fn get_mail_mime(&mut self) -> R<Vec<u8>> {
        let mut result = Vec::new();
        let mut ismultipart = true;
        let msg_type = self.get("message_type").to_string_bytes();
        let b1 = self.boundary_at(1);
        match msg_type.as_slice() {
            b"inline" => {
                result.extend_from_slice(
                    &self.header_line_le(b"Content-Type", b"multipart/related;"),
                );
                result.extend_from_slice(
                    &self.text_line_le(&[b" boundary=\"".as_slice(), &b1, b"\""].concat()),
                );
            }
            b"attach" | b"inline_attach" | b"alt_attach" | b"alt_inline_attach" => {
                result
                    .extend_from_slice(&self.header_line_le(b"Content-Type", b"multipart/mixed;"));
                result.extend_from_slice(
                    &self.text_line_le(&[b" boundary=\"".as_slice(), &b1, b"\""].concat()),
                );
            }
            b"alt" | b"alt_inline" => {
                result.extend_from_slice(
                    &self.header_line_le(b"Content-Type", b"multipart/alternative;"),
                );
                result.extend_from_slice(
                    &self.text_line_le(&[b" boundary=\"".as_slice(), &b1, b"\""].concat()),
                );
            }
            _ => {
                let ct = lib::secure_header(&self.get("ContentType"))?;
                let cs = lib::secure_header(&self.get("CharSet"))?;
                let line = [b"Content-Type: ".as_slice(), &ct, b"; charset=", &cs].concat();
                result.extend_from_slice(&self.text_line_le(&line));
                ismultipart = false;
            }
        }
        let encoding = self.get("Encoding");
        if !self.validate_encoding(&encoding)? {
            let mut msg = self.lang(b"encoding");
            msg.extend_from_slice(&encoding.to_string_bytes());
            return Err(exception(msg));
        }
        if !identical(&s(b"7bit"), &encoding) {
            if ismultipart {
                if identical(&s(b"8bit"), &encoding) {
                    result.extend_from_slice(
                        &self.header_line_le(b"Content-Transfer-Encoding", b"8bit"),
                    );
                }
            } else {
                result.extend_from_slice(
                    &self.header_line_le(b"Content-Transfer-Encoding", &encoding.to_string_bytes()),
                );
            }
        }
        Ok(result)
    }

    /// `PHPMailer::getSentMIMEMessage()`.
    pub fn get_sent_mime_message(&self) -> R<Vec<u8>> {
        let mut combined = self.get("MIMEHeader").to_string_bytes();
        combined.extend_from_slice(&self.get("mailHeader").to_string_bytes());
        let mut out = lib::strip_trailing_wsp(&Value::String(combined))?;
        out.extend_from_slice(&self.le);
        out.extend_from_slice(&self.le);
        out.extend_from_slice(&self.get("MIMEBody").to_string_bytes());
        Ok(out)
    }

    /// `PHPMailer::encodeFile( $path, $encoding = 'base64' )`.
    pub fn encode_file(&mut self, path: &Value, encoding: &Value) -> R<Vec<u8>> {
        let inner = (|| -> R<Vec<u8>> {
            if !file_is_accessible(path)? {
                let mut msg = self.lang(b"file_open");
                msg.extend_from_slice(&path.to_string_bytes());
                return Err(exception(msg));
            }
            let pbytes = path.to_string_bytes();
            let Some(os) = wprs_php::os_str_from_bytes(&pbytes) else {
                let mut msg = self.lang(b"file_open");
                msg.extend_from_slice(&pbytes);
                return Err(exception(msg));
            };
            let Ok(buf) = std::fs::read(os) else {
                let mut msg = self.lang(b"file_open");
                msg.extend_from_slice(&pbytes);
                return Err(exception(msg));
            };
            self.encode_string_obj(&Value::String(buf), encoding)
        })();
        match inner {
            Ok(v) => Ok(v),
            Err(e) if e.class == EXCEPTION => {
                self.set_error(e.message.as_bytes());
                if self.exceptions() {
                    Err(e)
                } else {
                    Ok(Vec::new())
                }
            }
            Err(e) => Err(e),
        }
    }

    /// `PHPMailer::attachAll( $disposition_type, $boundary )`.
    pub fn attach_all(&mut self, disposition_type: &Value, boundary: &Value) -> R<Vec<u8>> {
        let boundary_bytes = sarg("sprintf", 2, "values", boundary)?;
        let attachments = self.array("attachment");
        let charset = self.get("CharSet");
        let mailer = self.get("Mailer");
        let use_smtputf8 = self.get("UseSMTPUTF8");
        let props = HeaderProps {
            charset: &charset,
            mailer: &mailer,
            use_smtputf8: &use_smtputf8,
        };
        let mut mime = Vec::new();
        let mut incl: Vec<Value> = Vec::new();
        let mut cid_uniq = PhpArray::new();

        for (_, attachment) in attachments.iter() {
            let disp = array_element(attachment, 6);
            if !identical(&disp, disposition_type) {
                continue;
            }
            if incl.iter().any(|prev| identical(prev, attachment)) {
                continue;
            }
            incl.push(attachment.clone());

            let b_string = array_element(attachment, 5).to_bool();
            let payload = array_element(attachment, 0);
            let name = array_element(attachment, 2);
            let encoding = array_element(attachment, 3);
            let kind = array_element(attachment, 4);
            let cid = array_element(attachment, 7);

            if identical(&s(b"inline"), &disp) {
                let cid_key = Key::from_bytes(cid.to_string_bytes());
                if cid_uniq.get(&cid_key).is_some() {
                    continue;
                }
                cid_uniq.insert(cid_key, Value::Bool(true));
            } else {
                let cid_key = Key::from_bytes(cid.to_string_bytes());
                cid_uniq.insert(cid_key, Value::Bool(true));
            }

            mime.extend_from_slice(b"--");
            mime.extend_from_slice(&boundary_bytes);
            mime.extend_from_slice(&self.le);

            if !empty(&name) {
                let sec = lib::secure_header(&name)?;
                let enc = lib::encode_header(&Value::String(sec), &s(b"text"), &props)?;
                let quoted = lib::quoted_string(&Value::String(enc))?.to_string_bytes();
                mime.extend_from_slice(b"Content-Type: ");
                mime.extend_from_slice(&kind.to_string_bytes());
                mime.extend_from_slice(b"; name=");
                mime.extend_from_slice(&quoted);
                mime.extend_from_slice(&self.le);
            } else {
                mime.extend_from_slice(b"Content-Type: ");
                mime.extend_from_slice(&kind.to_string_bytes());
                mime.extend_from_slice(&self.le);
            }

            if !identical(&s(b"7bit"), &encoding) {
                mime.extend_from_slice(b"Content-Transfer-Encoding: ");
                mime.extend_from_slice(&encoding.to_string_bytes());
                mime.extend_from_slice(&self.le);
            }

            let cid_str = cid.to_string_bytes();
            if !cid_str.is_empty() && identical(&disp, &s(b"inline")) {
                let sec = lib::secure_header(&cid)?;
                let enc = lib::encode_header(&Value::String(sec), &s(b"text"), &props)?;
                mime.extend_from_slice(b"Content-ID: <");
                mime.extend_from_slice(&enc);
                mime.extend_from_slice(b">");
                mime.extend_from_slice(&self.le);
            }

            if !empty(&disp) {
                let sec = lib::secure_header(&name)?;
                let enc = lib::encode_header(&Value::String(sec), &s(b"text"), &props)?;
                if !empty(&Value::String(enc.clone())) {
                    let quoted = lib::quoted_string(&Value::String(enc))?.to_string_bytes();
                    mime.extend_from_slice(b"Content-Disposition: ");
                    mime.extend_from_slice(&disp.to_string_bytes());
                    mime.extend_from_slice(b"; filename=");
                    mime.extend_from_slice(&quoted);
                    mime.extend_from_slice(&self.le);
                    mime.extend_from_slice(&self.le);
                } else {
                    mime.extend_from_slice(b"Content-Disposition: ");
                    mime.extend_from_slice(&disp.to_string_bytes());
                    mime.extend_from_slice(&self.le);
                    mime.extend_from_slice(&self.le);
                }
            } else {
                mime.extend_from_slice(&self.le);
            }

            let encoded_part = if b_string {
                self.encode_string_obj(&payload, &encoding)?
            } else {
                self.encode_file(&payload, &encoding)?
            };
            mime.extend_from_slice(&encoded_part);
            if self.get("error_count").to_float() > 0.0 {
                return Ok(Vec::new());
            }
            mime.extend_from_slice(&self.le);
        }

        mime.extend_from_slice(b"--");
        mime.extend_from_slice(&boundary_bytes);
        mime.extend_from_slice(b"--");
        mime.extend_from_slice(&self.le);
        Ok(mime)
    }

    fn addr_append_le(&self, kind: &[u8], addr: &Value, props: &lib::HeaderProps) -> R<Vec<u8>> {
        let mut out = lib::addr_append(&s(kind), addr, props)?;
        if out.ends_with(b"\r\n") {
            out.truncate(out.len() - 2);
            out.extend_from_slice(&self.le);
        }
        Ok(out)
    }

    /// `PHPMailer::createHeader()`.
    pub fn create_header(&mut self) -> R<Vec<u8>> {
        let mut result = Vec::new();
        let date = sanitise_date(&self.get("MessageDate"));
        result.extend_from_slice(&self.header_line_le(b"Date", &date));

        let charset = self.get("CharSet");
        let mailer = self.get("Mailer");
        let use_smtputf8 = self.get("UseSMTPUTF8");
        let props = HeaderProps {
            charset: &charset,
            mailer: &mailer,
            use_smtputf8: &use_smtputf8,
        };

        let to = self.array("to");
        let cc = self.array("cc");
        let bcc = self.array("bcc");
        let reply_to = self.array("ReplyTo");

        if !identical(&s(b"mail"), &mailer) {
            if self.get("SingleTo").to_bool() {
                let mut single = self.array("SingleToArray");
                for (_, toaddr) in to.iter() {
                    let formatted = lib::addr_format(toaddr, &props)?;
                    push(&mut single, Value::String(formatted));
                }
                self.put("SingleToArray", Value::Array(single));
            } else if to.iter().next().is_some() {
                result.extend_from_slice(&self.addr_append_le(b"To", &Value::Array(to), &props)?);
            } else if cc.iter().next().is_none() {
                result.extend_from_slice(&self.header_line_le(b"To", b"undisclosed-recipients:;"));
            }
        }

        let from_trimmed = php_trim(&self.get("From").to_string_bytes()).to_vec();
        let mut from_list = PhpArray::new();
        from_list.insert(
            Key::Int(0),
            pair(Value::String(from_trimmed), self.get("FromName")),
        );
        result.extend_from_slice(&self.addr_append_le(
            b"From",
            &Value::Array(from_list),
            &props,
        )?);

        if cc.iter().next().is_some() {
            result.extend_from_slice(&self.addr_append_le(b"Cc", &Value::Array(cc), &props)?);
        }

        if (identical(&s(b"sendmail"), &mailer)
            || identical(&s(b"qmail"), &mailer)
            || identical(&s(b"mail"), &mailer))
            && bcc.iter().next().is_some()
        {
            result.extend_from_slice(&self.addr_append_le(b"Bcc", &Value::Array(bcc), &props)?);
        }

        if reply_to.iter().next().is_some() {
            result.extend_from_slice(&self.addr_append_le(
                b"Reply-To",
                &Value::Array(reply_to),
                &props,
            )?);
        }

        if !identical(&s(b"mail"), &mailer) {
            let sec = lib::secure_header(&self.get("Subject"))?;
            let enc = lib::encode_header(&Value::String(sec), &s(b"text"), &props)?;
            result.extend_from_slice(&self.header_line_le(b"Subject", &enc));
        }

        let msg_id = self.get("MessageID");
        let last_id = if !identical(&s(b""), &msg_id)
            && matches(MSG_ID_PATTERN, &msg_id.to_string_bytes())?
        {
            msg_id.to_string_bytes()
        } else {
            let uid = self.get("uniqueid").to_string_bytes();
            let host = self.server_hostname()?;
            [b"<".as_slice(), &uid, b"@", &host, b">"].concat()
        };
        self.put("lastMessageID", Value::String(last_id.clone()));
        result.extend_from_slice(&self.header_line_le(b"Message-ID", &last_id));

        let priority = self.get("Priority");
        if !matches!(priority, Value::Null) {
            result.extend_from_slice(
                &self.header_line_le(b"X-Priority", &priority.to_string_bytes()),
            );
        }

        let xmailer = self.get("XMailer");
        if identical(&s(b""), &xmailer) {
            let val = [
                b"PHPMailer ".as_slice(),
                VERSION,
                b" (https://github.com/PHPMailer/PHPMailer)",
            ]
            .concat();
            result.extend_from_slice(&self.header_line_le(b"X-Mailer", &val));
        } else if let Value::String(ref xm) = xmailer {
            let trimmed = php_trim(xm);
            if !trimmed.is_empty() {
                let sec = lib::secure_header(&Value::String(trimmed.to_vec()))?;
                result.extend_from_slice(&self.header_line_le(b"X-Mailer", &sec));
            }
        }

        let confirm = self.get("ConfirmReadingTo");
        if !identical(&s(b""), &confirm) {
            let val = [b"<".as_slice(), &confirm.to_string_bytes(), b">"].concat();
            result.extend_from_slice(&self.header_line_le(b"Disposition-Notification-To", &val));
        }

        let custom = self.array("CustomHeader");
        for (_, h) in custom.iter() {
            let k = php_trim(&array_element(h, 0).to_string_bytes()).to_vec();
            let v = php_trim(&array_element(h, 1).to_string_bytes()).to_vec();
            let enc = lib::encode_header(&Value::String(v), &s(b"text"), &props)?;
            result.extend_from_slice(&self.header_line_le(&k, &enc));
        }

        if !self.get("sign_key_file").to_bool() {
            result.extend_from_slice(&self.header_line_le(b"MIME-Version", b"1.0"));
            result.extend_from_slice(&self.get_mail_mime()?);
        }

        Ok(result)
    }

    /// `PHPMailer::parseSimplerAddresses( $addrstr, $charset )`.
    pub fn parse_simpler_addresses(&mut self, addrstr: &Value, charset: &Value) -> R<Value> {
        let _ = self.lang(b"imap_recommended");
        let raw = sarg("explode", 2, "string", addrstr)?;
        let mut addresses = PhpArray::new();
        for part in raw.split(|&b| b == b',') {
            let address = php_trim(part);
            if !address.contains(&b'<') {
                if self.validate_address(&s(address), &Value::Null)?.to_bool() {
                    let mut entry = PhpArray::new();
                    entry.insert(key("name"), s(b""));
                    entry.insert(key("address"), s(address));
                    push(&mut addresses, Value::Array(entry));
                }
            } else {
                let parsed = parse_email_string(&s(address))?;
                let email = match &parsed {
                    Value::Array(a) => a.get(&key("email")).cloned().unwrap_or_else(|| s(b"")),
                    _ => s(b""),
                };
                if self.validate_address(&email, &Value::Null)?.to_bool() {
                    let raw_name = match &parsed {
                        Value::Array(a) => a.get(&key("name")).cloned().unwrap_or_else(|| s(b"")),
                        _ => s(b""),
                    };
                    let decoded = decode_header(&raw_name, charset)?;
                    let trimmed = trim_chars(&decoded, b"'\" ");
                    let mut entry = PhpArray::new();
                    entry.insert(key("name"), s(trimmed));
                    entry.insert(key("address"), email);
                    push(&mut addresses, Value::Array(entry));
                }
            }
        }
        Ok(Value::Array(addresses))
    }

    /// `PHPMailer::parseAddresses( $addrstr, $useimap = null, $charset = 'iso-8859-1' )`.
    pub fn parse_addresses(
        &mut self,
        addrstr: &Value,
        useimap: &Value,
        charset: &Value,
    ) -> R<Value> {
        if useimap.loose_eq(&Value::Bool(true)) {
            return Err(Thrown {
                class: "Error",
                message: "Unsupported deprecated IMAP parseAddresses path".to_owned(),
            });
        }
        self.parse_simpler_addresses(addrstr, charset)
    }

    /// `PHPMailer::html2text( $html, $advanced = false )`.
    pub fn html2text(&self, html: &Value, _advanced: &Value) -> R<Vec<u8>> {
        let raw = sarg("preg_replace", 3, "subject", html)?;
        let (stripped_blocks, _) = pcre::preg_replace(
            br"/<(head|title|style|script)[^>]*>.*?<\/\1>/si",
            b"",
            &raw,
            None,
        )
        .map_err(|e| Thrown {
            class: "Error",
            message: e.to_string(),
        })?;
        let no_tags = wprs_php::tags::strip_tags(&stripped_blocks);
        let trimmed = php_trim(&no_tags);
        let cs = self.get("CharSet").to_string_bytes().to_ascii_lowercase();
        if matches!(cs.as_slice(), b"iso-8859-1" | b"iso8859-1" | b"latin1") {
            Ok(html_entity_decode_latin1(trimmed))
        } else {
            Ok(wprs_formatting::html401::html_entity_decode_quotes(trimmed))
        }
    }

    /// `PHPMailer::msgHTML( $message, $basedir = '', $advanced = false )`.
    pub fn msg_html(&mut self, message: &Value, basedir: &Value, advanced: &Value) -> R<Vec<u8>> {
        let orig_msg = sarg("preg_match_all", 2, "subject", message)?;
        let mut msg = orig_msg.clone();
        let mut base = sarg("strlen", 1, "string", basedir)?;
        let from = self.get("From").to_string_bytes();
        let cid_domain = if matches(PATTERN_FILTER_EMAIL, &from)? {
            match from.iter().rposition(|&b| b == b'@') {
                Some(pos) => from[pos + 1..].to_vec(),
                None => b"phpmailer.0".to_vec(),
            }
        } else {
            b"phpmailer.0".to_vec()
        };

        let all = pcre::preg_match_all(br#"/(?<!-)(src|background)=["'](.*)["']/Ui"#, &orig_msg)
            .map_err(|e| Thrown {
                class: "Error",
                message: e.to_string(),
            })?;
        if base.len() > 1 && !base.ends_with(b"/") {
            base.push(b'/');
        }
        for (imgindex, groups) in all.iter().enumerate() {
            let full = groups
                .first()
                .and_then(|o| *o)
                .map_or(&[][..], |(a, b)| &orig_msg[a..b]);
            let attr = groups
                .get(1)
                .and_then(|o| *o)
                .map_or(&[][..], |(a, b)| &orig_msg[a..b]);
            let url = groups
                .get(2)
                .and_then(|o| *o)
                .map_or(&[][..], |(a, b)| &orig_msg[a..b]);
            if let Some(m) = pcre::preg_match(
                br"#^(?:data):(image/(?:jpe?g|gif|png));?(base64)?,(.+)#",
                url,
            )
            .map_err(|e| Thrown {
                class: "Error",
                message: e.to_string(),
            })? {
                let mime = m
                    .get(1)
                    .and_then(|o| *o)
                    .map_or(&[][..], |(a, b)| &url[a..b]);
                let enc = m
                    .get(2)
                    .and_then(|o| *o)
                    .map_or(&[][..], |(a, b)| &url[a..b]);
                let payload = m
                    .get(3)
                    .and_then(|o| *o)
                    .map_or(&[][..], |(a, b)| &url[a..b]);
                let data = if enc == b"base64" {
                    decode_b_word(payload)
                } else if enc.is_empty() {
                    rawurldecode(payload)
                } else {
                    continue;
                };
                let hash = sha256_hex(&data);
                let cid = [&hash.as_bytes()[..32], b"@", &cid_domain].concat();
                let cid_val = Value::String(cid.clone());
                let exists = self.array("attachment").iter().any(|(_, a)| {
                    identical(&array_element(a, 6), &s(b"inline"))
                        && identical(&cid_val, &array_element(a, 7))
                });
                if !exists {
                    let embed_name = format!("embed{imgindex}").into_bytes();
                    self.add_string_embedded_image(
                        &Value::String(data),
                        &cid_val,
                        &Value::String(embed_name),
                        &s(b"base64"),
                        &s(mime),
                        &s(b"inline"),
                    )?;
                }
                let replacement = [attr, b"=\"cid:", &cid, b"\""].concat();
                msg = replace_bytes(&msg, full, &replacement);
                continue;
            }
            if !empty(&Value::String(base.clone()))
                && !url.windows(2).any(|w| w == b"..")
                && !url.starts_with(b"cid:")
                && !matches(r"#^[a-z][a-z0-9+.-]*:?//#i", url)?
            {
                let filename = lib::mb_pathinfo(&s(url), &Value::Int(2))?.to_string_bytes();
                let mut directory = php_dirname(url);
                if directory == b"." {
                    directory.clear();
                }
                let hash = sha256_hex(url);
                let cid = [&hash.as_bytes()[..32], b"@", &cid_domain].concat();
                if base.len() > 1 && !base.ends_with(b"/") {
                    base.push(b'/');
                }
                if directory.len() > 1 && !directory.ends_with(b"/") {
                    directory.push(b'/');
                }
                let full_path = [base.as_slice(), &directory, &filename].concat();
                let ext = lib::mb_pathinfo(&s(&filename), &Value::Int(4))?.to_string_bytes();
                let mime = lib::mime_types(&Value::String(ext))?;
                let added = self.add_embedded_image(
                    &Value::String(full_path),
                    &Value::String(cid.clone()),
                    &Value::String(filename),
                    &s(b"base64"),
                    &Value::String(mime),
                    &s(b"inline"),
                )?;
                if added.to_bool() {
                    let pat = [
                        b"/".as_slice(),
                        attr,
                        br#"=["']"#,
                        &pcre::preg_quote(url, Some(b'/')),
                        br#"["']/Ui"#,
                    ]
                    .concat();
                    let rep = [attr, b"=\"cid:", &cid, b"\""].concat();
                    msg = pcre::preg_replace(&pat, &rep, &msg, None)
                        .map_err(|e| Thrown {
                            class: "Error",
                            message: e.to_string(),
                        })?
                        .0;
                }
            }
        }
        self.put("ContentType", s(b"text/html"));
        let norm_body = lib::normalize_breaks(&Value::String(msg.clone()), &Value::Null)?;
        self.put("Body", Value::String(norm_body));
        let plain = self.html2text(&Value::String(msg), advanced)?;
        let norm_alt = lib::normalize_breaks(&Value::String(plain), &Value::Null)?;
        self.put("AltBody", Value::String(norm_alt));
        if empty(&self.get("AltBody")) {
            let fallback = [
                b"This is an HTML-only message. To view it, activate HTML in your email application.".as_slice(),
                &self.le,
            ]
            .concat();
            self.put("AltBody", Value::String(fallback));
        }
        Ok(self.get("Body").to_string_bytes())
    }
}

const ICAL_METHODS: [&str; 8] = [
    "REQUEST",
    "PUBLISH",
    "REPLY",
    "ADD",
    "CANCEL",
    "REFRESH",
    "COUNTER",
    "DECLINECOUNTER",
];

impl MailerObject {
    /// `PHPMailer::generateId()`: 32 random bytes, hashed, base64, without `=+/`.
    pub fn generate_id() -> Vec<u8> {
        let mut bytes = [0u8; 32];
        let _ = getrandom::fill(&mut bytes);
        let digest = Sha256::digest(bytes);
        base64::engine::general_purpose::STANDARD
            .encode(digest)
            .bytes()
            .filter(|b| !matches!(b, b'=' | b'+' | b'/'))
            .collect()
    }

    /// `PHPMailer::setBoundaries()`.
    pub fn set_boundaries(&mut self) {
        let uid = Self::generate_id();
        self.put("uniqueid", Value::String(uid.clone()));
        let mut boundary = self.array("boundary");
        for n in 1..=3 {
            let text = [format!("b{n}=_").as_bytes(), &uid].concat();
            boundary.insert(Key::Int(n), Value::String(text));
        }
        self.put("boundary", Value::Array(boundary));
    }

    /// One MIME part header, the encoded content and the closing break.
    fn mime_part(
        &mut self,
        boundary: i64,
        charset: &Value,
        content_type: &[u8],
        encoding: &Value,
        content: &Value,
    ) -> R<Vec<u8>> {
        let b = Value::String(self.boundary_at(boundary));
        let mut out = self.get_boundary(&b, charset, &s(content_type), encoding)?;
        out.extend(self.encode_string_obj(content, encoding)?);
        out.extend_from_slice(&self.le.clone());
        Ok(out)
    }

    /// `--boundary` + `Content-Type: multipart/...;` + ` boundary="..."` lines.
    fn multipart_open(&mut self, outer: i64, kind: &[u8], inner: i64, html_type: bool) -> Vec<u8> {
        let mut out = self.text_line_le(&[b"--".as_slice(), &self.boundary_at(outer)].concat());
        out.extend(self.header_line_le(b"Content-Type", &[kind, b";"].concat()));
        let tail: &[u8] = if html_type { b"\";" } else { b"\"" };
        out.extend(
            self.text_line_le(
                &[b" boundary=\"".as_slice(), &self.boundary_at(inner), tail].concat(),
            ),
        );
        if html_type {
            out.extend(self.text_line_le(b" type=\"text/html\""));
        }
        out.extend_from_slice(&self.le.clone());
        out
    }

    /// The text/calendar part of an `alt` message.
    fn ical_part(&mut self, boundary: i64, trailing_break: bool) -> R<Vec<u8>> {
        let ical = self.get("Ical");
        let mut method = "REQUEST";
        let lowered = ical.to_string_bytes().to_ascii_lowercase();
        for candidate in ICAL_METHODS {
            let needle = format!("method:{candidate}").to_ascii_lowercase();
            if lowered
                .windows(needle.len())
                .any(|w| w == needle.as_bytes())
            {
                method = candidate;
                break;
            }
        }
        let b = Value::String(self.boundary_at(boundary));
        let mut out = self.get_boundary(
            &b,
            &s(b""),
            &s(format!("text/calendar; method={method}").as_bytes()),
            &s(b""),
        )?;
        let encoding = self.get("Encoding");
        out.extend(self.encode_string_obj(&ical, &encoding)?);
        if trailing_break {
            out.extend_from_slice(&self.le.clone());
        }
        Ok(out)
    }

    /// `PHPMailer::createBody()` (without S/MIME signing).
    pub fn create_body(&mut self) -> R<Vec<u8>> {
        let mut body: Vec<u8> = Vec::new();
        self.set_boundaries();
        self.set_word_wrap()?;
        let encoding = self.get("Encoding");
        if !self.validate_encoding(&encoding)? {
            let mut message = self.lang(b"encoding");
            message.extend_from_slice(&encoding.to_string_bytes());
            return Err(exception(message));
        }
        let (seven, eight, base64v, qp) =
            (s(b"7bit"), s(b"8bit"), s(b"base64"), s(b"quoted-printable"));
        let body_text = self.get("Body");
        let alt_text = self.get("AltBody");
        let mut body_encoding = encoding.clone();
        let mut body_charset = self.get("CharSet");
        if self.get("UseSMTPUTF8").to_bool() {
            body_encoding = eight.clone();
        } else if identical(&eight, &body_encoding) && !lib::has_8bit_chars(&body_text)? {
            body_encoding = seven.clone();
            body_charset = s(b"us-ascii");
        }
        if !identical(&base64v, &encoding) && lib::has_line_longer_than_max(&body_text)? {
            body_encoding = qp.clone();
        }
        let mut alt_encoding = encoding.clone();
        let mut alt_charset = self.get("CharSet");
        if identical(&eight, &alt_encoding) && !lib::has_8bit_chars(&alt_text)? {
            alt_encoding = seven.clone();
            alt_charset = s(b"us-ascii");
        }
        if !identical(&base64v, &alt_encoding) && lib::has_line_longer_than_max(&alt_text)? {
            alt_encoding = qp.clone();
        }
        if self.get("sign_key_file").to_bool() {
            return Err(Thrown {
                class: "Error",
                message: "Unsupported: S/MIME signing needs openssl".into(),
            });
        }
        let le = self.le.clone();
        let b1 = Value::String(self.boundary_at(1));
        let b2 = Value::String(self.boundary_at(2));
        let b3 = Value::String(self.boundary_at(3));
        let message_type = self.get("message_type").to_string_bytes();
        let empty_ct = s(b"");
        match message_type.as_slice() {
            b"inline" | b"attach" => {
                let disposition: &[u8] = if message_type == b"inline" {
                    b"inline"
                } else {
                    b"attachment"
                };
                body.extend(self.get_boundary(&b1, &body_charset, &empty_ct, &body_encoding)?);
                body.extend(self.encode_string_obj(&body_text, &body_encoding)?);
                body.extend_from_slice(&le);
                body.extend(self.attach_all(&s(disposition), &b1)?);
            }
            b"inline_attach" => {
                body.extend(self.multipart_open(1, b"multipart/related", 2, true));
                body.extend(self.get_boundary(&b2, &body_charset, &empty_ct, &body_encoding)?);
                body.extend(self.encode_string_obj(&body_text, &body_encoding)?);
                body.extend_from_slice(&le);
                body.extend(self.attach_all(&s(b"inline"), &b2)?);
                body.extend_from_slice(&le);
                body.extend(self.attach_all(&s(b"attachment"), &b1)?);
            }
            b"alt" => {
                body.extend(self.mime_part(
                    1,
                    &alt_charset,
                    b"text/plain",
                    &alt_encoding,
                    &alt_text,
                )?);
                body.extend(self.mime_part(
                    1,
                    &body_charset,
                    b"text/html",
                    &body_encoding,
                    &body_text,
                )?);
                if !empty(&self.get("Ical")) {
                    body.extend(self.ical_part(1, true)?);
                }
                body.extend(self.end_boundary(&b1)?);
            }
            b"alt_inline" => {
                body.extend(self.mime_part(
                    1,
                    &alt_charset,
                    b"text/plain",
                    &alt_encoding,
                    &alt_text,
                )?);
                body.extend(self.multipart_open(1, b"multipart/related", 2, true));
                body.extend(self.mime_part(
                    2,
                    &body_charset,
                    b"text/html",
                    &body_encoding,
                    &body_text,
                )?);
                body.extend(self.attach_all(&s(b"inline"), &b2)?);
                body.extend_from_slice(&le);
                body.extend(self.end_boundary(&b1)?);
            }
            b"alt_attach" => {
                body.extend(self.multipart_open(1, b"multipart/alternative", 2, false));
                body.extend(self.mime_part(
                    2,
                    &alt_charset,
                    b"text/plain",
                    &alt_encoding,
                    &alt_text,
                )?);
                body.extend(self.mime_part(
                    2,
                    &body_charset,
                    b"text/html",
                    &body_encoding,
                    &body_text,
                )?);
                if !empty(&self.get("Ical")) {
                    body.extend(self.ical_part(2, false)?);
                }
                body.extend(self.end_boundary(&b2)?);
                body.extend_from_slice(&le);
                body.extend(self.attach_all(&s(b"attachment"), &b1)?);
            }
            b"alt_inline_attach" => {
                body.extend(self.multipart_open(1, b"multipart/alternative", 2, false));
                body.extend(self.mime_part(
                    2,
                    &alt_charset,
                    b"text/plain",
                    &alt_encoding,
                    &alt_text,
                )?);
                body.extend(self.multipart_open(2, b"multipart/related", 3, true));
                body.extend(self.mime_part(
                    3,
                    &body_charset,
                    b"text/html",
                    &body_encoding,
                    &body_text,
                )?);
                body.extend(self.attach_all(&s(b"inline"), &b3)?);
                body.extend_from_slice(&le);
                body.extend(self.end_boundary(&b2)?);
                body.extend_from_slice(&le);
                body.extend(self.attach_all(&s(b"attachment"), &b1)?);
            }
            _ => {
                self.put("Encoding", body_encoding.clone());
                body.extend(self.encode_string_obj(&body_text, &body_encoding)?);
            }
        }
        if self.get("error_count").to_float() > 0.0 {
            body.clear();
            if self.exceptions() {
                return Err(exception(self.lang(b"empty_message")));
            }
        }
        Ok(body)
    }
}
