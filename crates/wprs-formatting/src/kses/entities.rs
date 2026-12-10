//! Entity normalization from pinned wp-includes/kses.php. These byte APIs do not
//! decode or reject unrelated input bytes; UTF-8 checks belong to the caller.
use std::collections::HashMap;
use std::sync::LazyLock;
use wprs_php::Value;

static DEFAULT_HTML_ENTITIES: LazyLock<HashMap<&'static [u8], &'static [u8]>> =
    LazyLock::new(|| {
        crate::entity_names::HTML_ENTITIES
            .iter()
            .map(|(name, decoded)| (*name, decoded.as_bytes()))
            .collect()
    });

/// Explicit entity tables replace PHP's mutable globals. The default table
/// shares a process-wide static map so per-request construction allocates nothing.
#[derive(Clone, Default)]
pub struct EntityTables {
    _private: (),
}

impl EntityTables {
    #[inline]
    fn contains_html(&self, name: &[u8]) -> bool {
        DEFAULT_HTML_ENTITIES.contains_key(name)
    }

    #[inline]
    fn get_html(&self, name: &[u8]) -> Option<&'static [u8]> {
        DEFAULT_HTML_ENTITIES.get(name).copied()
    }

    #[inline]
    fn contains_xml(&self, name: &[u8]) -> bool {
        matches!(name, b"amp" | b"lt" | b"gt" | b"apos" | b"quot")
    }
}

fn allowed_codepoint(value: i64) -> bool {
    matches!(value, 0x9 | 0xa | 0xd | 0x20..=0xd7ff | 0xe000..=0xfffd | 0x10000..=0x10ffff)
}

/// KSES valid_unicode uses XML's character ranges, after PHP integer conversion.
/// This differs from UTF-8 validity (for example, NUL and U+FFFF are forbidden).
pub fn valid_unicode(value: &Value) -> bool {
    allowed_codepoint(value.to_int())
}

fn write_numeric_reference(rest: &[u8], hex: bool, output: &mut Vec<u8>) -> Option<usize> {
    let (prefix_len, digits) = if hex {
        if !rest.starts_with(b"#x") && !rest.starts_with(b"#X") {
            return None;
        }
        (2, &rest[2..])
    } else {
        (1, rest.strip_prefix(b"#")?)
    };
    let end = digits.iter().position(|b| {
        if hex {
            !b.is_ascii_hexdigit()
        } else {
            !b.is_ascii_digit()
        }
    })?;
    if digits[end] != b';' {
        return None;
    }
    let raw = &digits[..end];
    let first = raw.iter().position(|b| *b != b'0')?;
    let significant = &raw[first..];
    if significant.len() > if hex { 6 } else { 7 } {
        return None;
    }
    let mut number = 0_i64;
    if hex {
        for &b in significant {
            let d = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return None,
            };
            number = number * 16 + i64::from(d);
        }
    } else {
        for &b in significant {
            number = number * 10 + i64::from(b - b'0');
        }
    }
    if allowed_codepoint(number) {
        if hex {
            output.extend_from_slice(b"&#x");
            output.extend_from_slice(significant);
            output.push(b';');
        } else {
            output.extend_from_slice(b"&#");
            for _ in significant.len()..3 {
                output.push(b'0');
            }
            output.extend_from_slice(significant);
            output.push(b';');
        }
    } else {
        // Hex callback canonicalizes X to x even when the code point is invalid.
        output.extend_from_slice(if hex { b"&amp;#x" } else { b"&amp;#" });
        output.extend_from_slice(raw);
        output.push(b';');
    }
    Some(prefix_len + end + 1)
}

fn write_normalized_entity(
    rest: &[u8],
    is_xml: bool,
    tables: &EntityTables,
    output: &mut Vec<u8>,
) -> Option<usize> {
    if rest.starts_with(b"#") {
        if rest.len() >= 2 && matches!(rest[1], b'x' | b'X') {
            return write_numeric_reference(rest, true, output);
        }
        return write_numeric_reference(rest, false, output);
    }
    let letters = rest.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    if !(2..=8).contains(&letters) {
        return None;
    }
    let digits = rest[letters..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let end = letters + digits;
    if digits > 2 || rest.get(end) != Some(&b';') {
        return None;
    }
    let name = &rest[..end];
    if is_xml {
        if tables.contains_xml(name) {
            output.push(b'&');
            output.extend_from_slice(name);
            output.push(b';');
        } else if let Some(decoded) = tables.get_html(name) {
            output.extend_from_slice(decoded);
        } else {
            output.extend_from_slice(b"&amp;");
            output.extend_from_slice(name);
            output.push(b';');
        }
    } else if tables.contains_html(name) {
        output.push(b'&');
        output.extend_from_slice(name);
        output.push(b';');
    } else {
        output.extend_from_slice(b"&amp;");
        output.extend_from_slice(name);
        output.push(b';');
    }
    Some(end + 1)
}

/// wp_kses_normalize_entities. Single-pass equivalent of the ordered
/// disarm -> decimal -> hexadecimal -> named passes: a named decode never
/// re-exposes a numeric reference (e.g. `&amp;#x2E;` stays double encoded).
pub fn normalize_entities(content: &[u8], context: &[u8], tables: &EntityTables) -> Vec<u8> {
    let Some(first_amp) = wprs_php::find_byte(content, b'&') else {
        return content.to_vec();
    };
    let mut output = Vec::with_capacity(content.len() + 16);
    output.extend_from_slice(&content[..first_amp]);
    let mut i = first_amp;
    let is_xml = context == b"xml";
    while i < content.len() {
        let rest = &content[i + 1..];
        if let Some(consumed) = write_normalized_entity(rest, is_xml, tables, &mut output) {
            i += 1 + consumed;
        } else {
            output.extend_from_slice(b"&amp;");
            i += 1;
        }
        if let Some(rel) = wprs_php::find_byte(&content[i..], b'&') {
            output.extend_from_slice(&content[i..i + rel]);
            i += rel;
        } else {
            output.extend_from_slice(&content[i..]);
            break;
        }
    }
    output
}

/// kses.php::wp_kses_named_entities( $matches ) for `$matches[1]`.
pub fn named_entities(name: &[u8], tables: &EntityTables) -> Vec<u8> {
    if name.is_empty() || name == b"0" {
        return Vec::new();
    }
    if tables.contains_html(name) {
        [b"&".as_slice(), name, b";"].concat()
    } else {
        [b"&amp;".as_slice(), name, b";"].concat()
    }
}

/// kses.php::wp_kses_xml_named_entities( $matches ) for `$matches[1]`.
pub fn xml_named_entities(name: &[u8], tables: &EntityTables) -> Vec<u8> {
    if name.is_empty() || name == b"0" {
        return Vec::new();
    }
    if tables.contains_xml(name) {
        [b"&".as_slice(), name, b";"].concat()
    } else if let Some(decoded) = tables.get_html(name) {
        decoded.to_vec()
    } else {
        [b"&amp;".as_slice(), name, b";"].concat()
    }
}

/// kses.php::wp_kses_normalize_entities2( $matches ) for `$matches[1]`.
pub fn normalize_entities2(digits: &[u8]) -> Vec<u8> {
    if digits.is_empty() || digits == b"0" {
        return Vec::new();
    }
    let number = Value::String(digits.to_vec()).to_int();
    if allowed_codepoint(number) {
        let stripped = digits
            .iter()
            .position(|b| *b != b'0')
            .map_or(&b""[..], |i| &digits[i..]);
        let mut padded = vec![b'0'; 3_usize.saturating_sub(stripped.len())];
        padded.extend_from_slice(stripped);
        [b"&#".as_slice(), &padded, b";"].concat()
    } else {
        [b"&amp;#".as_slice(), digits, b";"].concat()
    }
}

/// kses.php::wp_kses_normalize_entities3( $matches ) for `$matches[1]`.
pub fn normalize_entities3(hexchars: &[u8]) -> Vec<u8> {
    if hexchars.is_empty() || hexchars == b"0" {
        return Vec::new();
    }
    let mut number = 0_i64;
    for &b in hexchars {
        if let Some(d) = (b as char).to_digit(16) {
            number = number.saturating_mul(16).saturating_add(i64::from(d));
        }
    }
    if allowed_codepoint(number) {
        let stripped = hexchars
            .iter()
            .position(|b| *b != b'0')
            .map_or(&b""[..], |i| &hexchars[i..]);
        [b"&#x".as_slice(), stripped, b";"].concat()
    } else {
        [b"&amp;#x".as_slice(), hexchars, b";"].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_pass_normalize_entities_matches_edge_cases() {
        let tables = EntityTables::default();
        let cases: &[(&[u8], &[u8], &[u8])] = &[
            (b"", b"html", b""),
            (b"plain\xff", b"html", b"plain\xff"),
            (b"&", b"html", b"&amp;"),
            (b"&&&", b"html", b"&amp;&amp;&amp;"),
            (b"&amp;", b"html", b"&amp;"),
            (b"&amp;#x2E;", b"html", b"&amp;#x2E;"),
            (b"&#x2E;", b"html", b"&#x2E;"),
            (b"&amp;amp;", b"html", b"&amp;amp;"),
            (b"&amp;#09;", b"html", b"&amp;#09;"),
            (b"&#09;", b"html", b"&#009;"),
            (b"&#000000000000000000000000000000009;", b"html", b"&#009;"),
            (b"&#00058;", b"html", b"&#058;"),
            (b"&#x003a;", b"html", b"&#x3a;"),
            (b"&#X003A;", b"html", b"&#x3A;"),
            (b"&#0;", b"html", b"&amp;#0;"),
            (b"&#000;", b"html", b"&amp;#000;"),
            (b"&#x000;", b"html", b"&amp;#x000;"),
            (b"&#X000;", b"html", b"&amp;#X000;"),
            (
                b"&#X000000000000000000D800;",
                b"html",
                b"&amp;#x000000000000000000D800;",
            ),
            (b"&#xabcdef0;", b"html", b"&amp;#xabcdef0;"),
            (b"&#12345678;", b"html", b"&amp;#12345678;"),
            (b"&#1234567;", b"html", b"&amp;#1234567;"),
            (b"&#123&copy;", b"html", b"&amp;#123&copy;"),
            (b"&unknown;", b"html", b"&amp;unknown;"),
            (b"&AMP;", b"html", b"&amp;AMP;"),
            (b"&apos;", b"html", b"&apos;"),
            (b"&apos;", b"xml", b"&apos;"),
            (b"&sup2;", b"html", b"&sup2;"),
            (b"&sup2;", b"xml", "\u{b2}".as_bytes()),
            (b"&NotEqualTilde;", b"html", b"&amp;NotEqualTilde;"),
            (b"\x00&#09;\xff", b"html", b"\x00&#009;\xff"),
            (
                b"&amp;lt;&lt;&GT;&gt;",
                b"html",
                b"&amp;lt;&lt;&amp;GT;&gt;",
            ),
            // WP 7.2 RC6 (Trac #66673): preserve intentionally escaped bracket entities.
            (b"&#91;gallery&#93;", b"html", b"&#091;gallery&#093;"),
            (b"&#00091;gallery&#00093;", b"html", b"&#091;gallery&#093;"),
            (b"&#x5B;gallery&#x5D;", b"html", b"&#x5B;gallery&#x5D;"),
            (b"&#x005B;gallery&#X005D;", b"html", b"&#x5B;gallery&#x5D;"),
            (
                b"&lbrack;gallery&rbrack;",
                b"html",
                b"&lbrack;gallery&rbrack;",
            ),
            (b"&lsqb;gallery&rsqb;", b"html", b"&lsqb;gallery&rsqb;"),
            (b"&lbrack;gallery&rbrack;", b"xml", b"[gallery]"),
        ];
        for &(input, context, expected) in cases {
            assert_eq!(
                normalize_entities(input, context, &tables),
                expected,
                "input={:?} context={:?}",
                String::from_utf8_lossy(input),
                String::from_utf8_lossy(context),
            );
        }
    }

    #[test]
    fn normalize_entities_matches_all_golden_cases() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../harness/golden/wp_kses_normalize_entities.json");
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return;
        };
        let tables = EntityTables::default();
        let mut checked = 0usize;
        for line in raw.lines() {
            let Some(hex_start) = line.find("\"hex\":\"") else {
                continue;
            };
            let rest = &line[hex_start + 7..];
            let hex_end = rest.find('"').expect("hex end");
            let input = decode_hex(&rest[..hex_end]);
            let ctx_start = rest.find("\"context\":\"").expect("context start");
            let ctx_rest = &rest[ctx_start + 11..];
            let ctx_end = ctx_rest.find('"').expect("context end");
            let context = &ctx_rest[..ctx_end];
            let exp_start = ctx_rest.find("\"expected\":\"").expect("expected start");
            let exp_rest = &ctx_rest[exp_start + 12..];
            let exp_end = exp_rest.find('"').expect("expected end");
            let expected = decode_hex(&exp_rest[..exp_end]);
            assert_eq!(
                normalize_entities(&input, context.as_bytes(), &tables),
                expected,
                "golden mismatch for line: {line}"
            );
            checked += 1;
        }
        assert!(
            checked >= 2000,
            "expected >= 2000 golden cases, got {checked}"
        );
    }

    fn decode_hex(hex: &str) -> Vec<u8> {
        let bytes = hex.as_bytes();
        let mut out = Vec::with_capacity(bytes.len() / 2);
        let mut i = 0;
        while i + 1 < bytes.len() {
            let hi = (bytes[i] as char).to_digit(16).expect("hex") as u8;
            let lo = (bytes[i + 1] as char).to_digit(16).expect("hex") as u8;
            out.push((hi << 4) | lo);
            i += 2;
        }
        out
    }
}
