//! wp-includes/formatting.php::sanitize_user, sanitize_title and
//! sanitize_title_with_dashes. Only ASCII input is ported: remove_accents and
//! utf8_uri_encode are identity for ASCII, and non-ASCII input fails explicitly
//! until those tables are ported.
use crate::escaping::EscapeError;
use wprs_hooks::{HookContext, apply_filters};
use wprs_php::{Value, tags::strip_tags};

fn ascii_only<E>(input: &[u8]) -> Result<(), EscapeError<E>> {
    if input.is_ascii() {
        Ok(())
    } else {
        Err(EscapeError::Unsupported(
            "remove_accents/utf8_uri_encode for non-ASCII slugs",
        ))
    }
}

/// sanitize_title_with_dashes' octet round trip: octets become `---XX---`,
/// remaining `%` are removed, then every `---XX---` (including literal input
/// text of that shape) becomes `%XX`.
fn preserve_octets(input: &[u8]) -> Vec<u8> {
    let mut marked = Vec::with_capacity(input.len());
    let mut at = 0;
    while at < input.len() {
        if is_octet(input, at) {
            marked.extend_from_slice(b"---");
            marked.extend_from_slice(&input[at + 1..at + 3]);
            marked.extend_from_slice(b"---");
            at += 3;
        } else {
            if input[at] != b'%' {
                marked.push(input[at]);
            }
            at += 1;
        }
    }
    let mut out = Vec::with_capacity(marked.len());
    let mut at = 0;
    while at < marked.len() {
        if marked[at..].starts_with(b"---")
            && marked.get(at + 3).is_some_and(u8::is_ascii_hexdigit)
            && marked.get(at + 4).is_some_and(u8::is_ascii_hexdigit)
            && marked.get(at + 5..at + 8) == Some(b"---".as_slice())
        {
            out.push(b'%');
            out.extend_from_slice(&marked[at + 3..at + 5]);
            at += 8;
        } else {
            out.push(marked[at]);
            at += 1;
        }
    }
    out
}
fn is_octet(input: &[u8], at: usize) -> bool {
    input[at] == b'%'
        && input.get(at + 1).is_some_and(u8::is_ascii_hexdigit)
        && input.get(at + 2).is_some_and(u8::is_ascii_hexdigit)
}

/// preg_replace('|%([a-fA-F0-9][a-fA-F0-9])|', '', ...).
fn strip_octets(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut at = 0;
    while at < input.len() {
        if is_octet(input, at) {
            at += 3;
        } else {
            out.push(input[at]);
            at += 1;
        }
    }
    out
}

/// preg_replace('/&.+?;/', '', ...): `.` excludes LF and needs one character.
fn entities(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut at = 0;
    while at < input.len() {
        if input[at] == b'&'
            && let Some(end) = input.get(at + 1..).and_then(|rest| {
                rest.iter()
                    .take_while(|c| **c != b'\n')
                    .skip(1)
                    .position(|c| *c == b';')
            })
        {
            at += end + 3;
            continue;
        }
        out.push(input[at]);
        at += 1;
    }
    out
}

fn pcre_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn replace_all(input: Vec<u8>, from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() || input.len() < from.len() {
        return input;
    }
    let mut out = Vec::with_capacity(input.len());
    let mut at = 0;
    while at < input.len() {
        if input[at..].starts_with(from) {
            out.extend_from_slice(to);
            at += from.len();
        } else {
            out.push(input[at]);
            at += 1;
        }
    }
    out
}

/// formatting.php::sanitize_user.
pub fn sanitize_user<C: HookContext, E>(
    ctx: &mut C,
    username: &[u8],
    strict: bool,
) -> Result<Vec<u8>, EscapeError<E>> {
    let raw = username.to_vec();
    let text = crate::text::strip_all_tags::<E>(&Value::String(raw.clone()), false)?;
    ascii_only(&text)?;
    let mut text = entities(&strip_octets(&text));
    if strict {
        text.retain(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'_' | b'.' | b'-' | b'@'));
    }
    let text = crate::protocols::trim(&text);
    // preg_replace('|\s+|', ' ', ...).
    let mut collapsed = Vec::with_capacity(text.len());
    let mut in_space = false;
    for &c in text {
        if pcre_space(c) {
            if !in_space {
                collapsed.push(b' ');
            }
            in_space = true;
        } else {
            collapsed.push(c);
            in_space = false;
        }
    }
    Ok(
        match apply_filters(
            ctx,
            "sanitize_user",
            Value::String(collapsed),
            &[Value::String(raw), Value::Bool(strict)],
        ) {
            Value::String(value) => value,
            _ => {
                return Err(EscapeError::Unsupported(
                    "non-string sanitize_user filter result",
                ));
            }
        },
    )
}

const SAVE_DASH: &[&str] = &["%c2%a0", "%e2%80%91", "%e2%80%93", "%e2%80%94"];
const SAVE_DASH_ENTITIES: &[&str] = &[
    "&nbsp;", "&#8209;", "&#160;", "&ndash;", "&#8211;", "&mdash;", "&#8212;",
];
const SAVE_STRIP: &[&str] = &[
    "%c2%ad",
    "%c2%a1",
    "%c2%bf",
    "%c2%ab",
    "%c2%bb",
    "%e2%80%b9",
    "%e2%80%ba",
    "%e2%80%98",
    "%e2%80%99",
    "%e2%80%9c",
    "%e2%80%9d",
    "%e2%80%9a",
    "%e2%80%9b",
    "%e2%80%9e",
    "%e2%80%9f",
    "%e2%80%a2",
    "%c2%a9",
    "%c2%ae",
    "%c2%b0",
    "%e2%80%a6",
    "%e2%84%a2",
    "%c2%b4",
    "%cb%8a",
    "%cc%81",
    "%cd%81",
    "%cc%80",
    "%cc%84",
    "%cc%8c",
    "%e2%80%8b",
    "%e2%80%8c",
    "%e2%80%8d",
    "%e2%80%8e",
    "%e2%80%8f",
    "%e2%80%aa",
    "%e2%80%ab",
    "%e2%80%ac",
    "%e2%80%ad",
    "%e2%80%ae",
    "%ef%bb%bf",
    "%ef%bf%bc",
];
const SAVE_SPACES: &[&str] = &[
    "%e2%80%80",
    "%e2%80%81",
    "%e2%80%82",
    "%e2%80%83",
    "%e2%80%84",
    "%e2%80%85",
    "%e2%80%86",
    "%e2%80%87",
    "%e2%80%88",
    "%e2%80%89",
    "%e2%80%8a",
    "%e2%80%a8",
    "%e2%80%a9",
    "%e2%80%af",
];

/// PHP `urldecode()` on a byte slice (`+` -> space, `%XX` -> raw byte).
fn urldecode(input: &[u8]) -> Vec<u8> {
    let hex = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if input[i] == b'%'
            && i + 2 < input.len()
            && let (Some(hi), Some(lo)) = (hex(input[i + 1]), hex(input[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    out
}

/// `formatting.php::wp_truncate_slug( $slug, $length = 200 )` (WordPress 7.2).
///
/// Truncates a slug to `length` bytes on a UTF-8 character boundary so
/// percent-encoded non-ASCII sequences are never cut in half, then trims
/// trailing hyphens.
pub fn wp_truncate_slug(slug: &[u8], length: usize) -> Vec<u8> {
    let mut out = if slug.len() > length {
        let decoded = urldecode(slug);
        if decoded.as_slice() == slug {
            slug[..length].to_vec()
        } else {
            crate::accents::utf8_uri_encode(&decoded, length as i64, true)
        }
    } else {
        slug.to_vec()
    };
    while out.last() == Some(&b'-') {
        out.pop();
    }
    out
}

/// formatting.php::sanitize_title_with_dashes.
pub fn sanitize_title_with_dashes<E>(title: &[u8], save: bool) -> Result<Vec<u8>, EscapeError<E>> {
    let title = strip_tags(title);
    let title = preserve_octets(&title);
    let title = if crate::utf8::wp_is_valid_utf8(&title) {
        let lower = std::str::from_utf8(&title)
            .expect("validated UTF-8")
            .to_lowercase();
        crate::accents::utf8_uri_encode(lower.as_bytes(), 200, false)
    } else {
        title
    };
    let mut title = title.to_ascii_lowercase();
    if save {
        // str_replace with an array applies each search in order.
        for from in SAVE_DASH.iter().chain(SAVE_DASH_ENTITIES) {
            title = replace_all(title, from.as_bytes(), b"-");
        }
        title = replace_all(title, b"/", b"-");
        for from in SAVE_STRIP {
            title = replace_all(title, from.as_bytes(), b"");
        }
        for from in SAVE_SPACES {
            title = replace_all(title, from.as_bytes(), b"-");
        }
        title = replace_all(title, b"%c3%97", b"x");
    }
    let mut title = replace_all(entities(&title), b".", b"-");
    title.retain(|c| matches!(c, b'%' | b'a'..=b'z' | b'0'..=b'9' | b' ' | b'_' | b'-'));
    let mut out: Vec<u8> = Vec::with_capacity(title.len());
    for c in title {
        let c = if pcre_space(c) { b'-' } else { c };
        if c == b'-' && out.last() == Some(&b'-') {
            continue;
        }
        out.push(c);
    }
    let start = out.iter().position(|c| *c != b'-').unwrap_or(out.len());
    let end = out
        .iter()
        .rposition(|c| *c != b'-')
        .map_or(start, |i| i + 1);
    Ok(out[start..end].to_vec())
}

/// formatting.php::sanitize_title in the 'save' context. The default
/// `sanitize_title` callback (sanitize_title_with_dashes, priority 10) runs
/// before other `sanitize_title` callbacks rather than through the registry.
pub fn sanitize_title<C: HookContext, E>(
    ctx: &mut C,
    title: &[u8],
    fallback: &[u8],
) -> Result<Vec<u8>, EscapeError<E>> {
    sanitize_title_with_locale(ctx, title, fallback, "en_US")
}

/// sanitize_title() with the locale `remove_accents()` reads through `get_locale()`.
pub fn sanitize_title_with_locale<C: HookContext, E>(
    ctx: &mut C,
    title: &[u8],
    fallback: &[u8],
    locale: &str,
) -> Result<Vec<u8>, EscapeError<E>> {
    let unaccented = crate::accents::remove_accents(title, locale);
    sanitize_title_accented(ctx, title, &unaccented, fallback)
}

/// `sanitize_title` after its `remove_accents()` step: `raw_title` is the
/// argument the filter receives, `accented` the text remove_accents()
/// returned (it may still hold UTF-8, which utf8_uri_encode() percent-encodes).
pub fn sanitize_title_accented<C: HookContext, E>(
    ctx: &mut C,
    raw_title: &[u8],
    accented: &[u8],
    fallback: &[u8],
) -> Result<Vec<u8>, EscapeError<E>> {
    let slug = sanitize_title_with_dashes(accented, true)?;
    let slug = match apply_filters(
        ctx,
        "sanitize_title",
        Value::String(slug),
        &[
            Value::String(raw_title.to_vec()),
            Value::String(b"save".to_vec()),
        ],
    ) {
        Value::String(value) => value,
        Value::Bool(false) => Vec::new(),
        _ => {
            return Err(EscapeError::Unsupported(
                "non-string sanitize_title filter result",
            ));
        }
    };
    Ok(if slug.is_empty() {
        fallback.to_vec()
    } else {
        slug
    })
}

/// formatting.php::sanitize_title_for_query (`sanitize_title( $title, '', 'query' )`).
/// Does not call `remove_accents()`; runs the default `sanitize_title_with_dashes`
/// callback in `'query'` context and then any registered `sanitize_title` filters.
pub fn sanitize_title_for_query<C: HookContext, E>(
    ctx: &mut C,
    title: &[u8],
) -> Result<Vec<u8>, EscapeError<E>> {
    let slug = sanitize_title_with_dashes(title, false)?;
    match apply_filters(
        ctx,
        "sanitize_title",
        Value::String(slug),
        &[
            Value::String(title.to_vec()),
            Value::String(b"query".to_vec()),
        ],
    ) {
        Value::String(value) => Ok(value),
        Value::Bool(false) => Ok(Vec::new()),
        _ => Err(EscapeError::Unsupported(
            "non-string sanitize_title filter result",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    type E = std::convert::Infallible;

    #[test]
    fn titles() {
        for (input, expected) in [
            ("Uncategorized", "uncategorized"),
            ("hello-world", "hello-world"),
            ("admin", "admin"),
            ("Mr. Smith & co", "mr-smith-co"),
            ("a&amp;b", "ab"),
            ("a%20b%zz", "a%20bzz"),
            ("john.doe@example.com", "john-doeexample-com"),
            ("--a  b--", "a-b"),
            ("x%c2%a0y/z", "x-y-z"),
            ("<b>Bold</b> move", "bold-move"),
            // Verified against the pinned PHP, including the literal marker shape.
            ("---41---", "%41"),
            ("%%41", "%41"),
            ("a%c3%97b", "axb"),
            ("&#8212;em&mdash;", "em"),
        ] {
            assert_eq!(
                sanitize_title_with_dashes::<E>(input.as_bytes(), true).unwrap(),
                expected.as_bytes(),
                "{input}"
            );
        }
        assert_eq!(
            sanitize_title_with_dashes::<E>("café".as_bytes(), true).unwrap(),
            b"caf%c3%a9"
        );
    }

    #[test]
    fn helpers() {
        assert_eq!(entities(b"a&x;b&;;c&\n;d"), b"abc&\n;d");
        assert_eq!(strip_octets(b"a%2Fb%zz"), b"ab%zz");
    }

    #[test]
    fn wp72_truncate_slug_preserves_utf8_boundaries_and_trims_dashes() {
        assert_eq!(wp_truncate_slug(b"hello-world", 200), b"hello-world");
        assert_eq!(wp_truncate_slug(b"hello-world", 6), b"hello");
        assert_eq!(wp_truncate_slug(b"abc---", 10), b"abc");
        // Percent-encoded UTF-8 (`é` is `%c3%a9`, 6 bytes): truncating at 8
        // bytes must not split the second `%c3%a9`, so only one `é` fits.
        assert_eq!(wp_truncate_slug(b"a%c3%a9%c3%a9", 8), b"a%c3%a9");
        assert_eq!(wp_truncate_slug(b"a%c3%a9%c3%a9", 13), b"a%c3%a9%c3%a9");
    }
}
