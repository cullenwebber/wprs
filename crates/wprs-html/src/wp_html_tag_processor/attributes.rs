//! Opening-tag attribute states shared with KSES. This is the attribute scanner,
//! not the full tag processor's document traversal or mutation API.
use crate::decoder;

#[derive(Debug, PartialEq, Eq)]
pub struct Attribute {
    pub name: Vec<u8>,
    /// None is a boolean attribute; Some(empty) has an explicit equals sign.
    pub value: Option<Vec<u8>>,
}
fn whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0c)
}
fn normalized(input: &[u8], newlines: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut at = 0;
    while at < input.len() {
        match input[at] {
            0 => out.extend_from_slice("\u{fffd}".as_bytes()),
            b'\r' if newlines => {
                out.push(b'\n');
                if input.get(at + 1) == Some(&b'\n') {
                    at += 1;
                }
            }
            byte => out.push(byte),
        }
        at += 1;
    }
    out
}
/// Scan immediately after an opening tag's name. A complete closing `>` is
/// required; first duplicate wins, names fold ASCII, raw value bytes survive.
pub fn parse_opening_attributes(input: &[u8], mut at: usize) -> Option<Vec<Attribute>> {
    let mut attributes: Vec<Attribute> = Vec::new();
    let mut seen: Option<std::collections::HashSet<Vec<u8>>> = None;
    loop {
        while input.get(at).is_some_and(|&b| whitespace(b) || b == b'/') {
            at += 1;
        }
        if *input.get(at)? == b'>' {
            return Some(attributes);
        }
        let start = at;
        if input[at] == b'=' {
            at += 1;
        }
        while input
            .get(at)
            .is_some_and(|&b| !whitespace(b) && !matches!(b, b'=' | b'/' | b'>'))
        {
            at += 1;
        }
        let name = normalized(&input[start..at], false).to_ascii_lowercase();
        while input.get(at).is_some_and(|&b| whitespace(b)) {
            at += 1;
        }
        let value = if *input.get(at)? == b'=' {
            at += 1;
            while input.get(at).is_some_and(|&b| whitespace(b)) {
                at += 1;
            }
            let quote = *input.get(at)?;
            let raw = if matches!(quote, b'\'' | b'"') {
                at += 1;
                let start = at;
                while *input.get(at)? != quote {
                    at += 1;
                }
                let raw = &input[start..at];
                at += 1;
                raw
            } else {
                let start = at;
                while input.get(at).is_some_and(|&b| !whitespace(b) && b != b'>') {
                    at += 1;
                }
                &input[start..at]
            };
            Some(decoder::decode_attribute(&normalized(raw, true)))
        } else {
            None
        };
        let is_dup = if let Some(set) = seen.as_mut() {
            !set.insert(name.clone())
        } else {
            let dup = attributes.iter().any(|attr| attr.name == name);
            if !dup && attributes.len() >= 32 {
                let mut set: std::collections::HashSet<Vec<u8>> =
                    attributes.iter().map(|a| a.name.clone()).collect();
                set.insert(name.clone());
                seen = Some(set);
            }
            dup
        };
        if !is_dup {
            attributes.push(Attribute { name, value });
        }
    }
}
