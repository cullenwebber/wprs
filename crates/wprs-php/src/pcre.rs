//! PHP's preg_* functions over the PCRE2 library (SPEC §4 PCRE wrapper).
//!
//! Patterns are PHP pattern strings with delimiters and modifiers. Subjects
//! are bytes; without the `u` modifier matching is byte-oriented, as in PHP.
//! Supported modifiers: i, m, s, x, u, U, S (a no-op). The `e` modifier and the other
//! rarely used ones are rejected explicitly. Compiled patterns are cached.
pub use pcre2::bytes::Regex;
use pcre2::bytes::RegexBuilder;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, OnceLock, RwLock};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PcreError {
    Pattern(String),
    Match(String),
}
impl fmt::Display for PcreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pattern(e) => write!(f, "Invalid PCRE pattern: {e}"),
            Self::Match(e) => write!(f, "PCRE matching failed: {e}"),
        }
    }
}
impl std::error::Error for PcreError {}

const MAX_GLOBAL_CACHE: usize = 4096;
const MAX_LOCAL_CACHE: usize = 512;
/// Backtracking match limit matching PHP's default `pcre.backtrack_limit`.
const PCRE_MATCH_LIMIT: u32 = 1_000_000;
/// Maximum backtracking recursion depth to prevent catastrophic ReDoS.
const PCRE_DEPTH_LIMIT: u32 = 10_000;

fn cache() -> &'static RwLock<HashMap<Vec<u8>, Arc<Regex>>> {
    static CACHE: OnceLock<RwLock<HashMap<Vec<u8>, Arc<Regex>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

thread_local! {
    static LOCAL_CACHE: RefCell<HashMap<Vec<u8>, Arc<Regex>>> = RefCell::new(HashMap::new());
}

fn insert_local(pattern: &[u8], regex: &Arc<Regex>) {
    LOCAL_CACHE.with(|cell| {
        let mut map = cell.borrow_mut();
        if map.len() >= MAX_LOCAL_CACHE {
            map.clear();
        }
        map.insert(pattern.to_vec(), Arc::clone(regex));
    });
}

/// Compile a PHP pattern string such as `/a(b)/i`.
pub fn compile(pattern: &[u8]) -> Result<Arc<Regex>, PcreError> {
    if let Some(regex) = LOCAL_CACHE.with(|cell| cell.borrow().get(pattern).cloned()) {
        return Ok(regex);
    }
    if let Some(regex) = cache().read().expect("pcre cache").get(pattern).cloned() {
        insert_local(pattern, &regex);
        return Ok(regex);
    }
    let start = pattern
        .iter()
        .position(|c| !c.is_ascii_whitespace())
        .ok_or_else(|| PcreError::Pattern("empty".into()))?;
    let open = pattern[start];
    if open.is_ascii_alphanumeric() || open == b'\\' {
        return Err(PcreError::Pattern(
            "delimiter must not be alphanumeric or backslash".into(),
        ));
    }
    let close = match open {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        b'<' => b'>',
        c => c,
    };
    let end = pattern
        .iter()
        .rposition(|c| *c == close)
        .filter(|e| *e > start)
        .ok_or_else(|| PcreError::Pattern("no ending delimiter".into()))?;
    let body = &pattern[start + 1..end];
    let mut builder = RegexBuilder::new();
    builder.jit_if_available(true);
    let limit_prefix =
        format!("(*LIMIT_MATCH={PCRE_MATCH_LIMIT})(*LIMIT_DEPTH={PCRE_DEPTH_LIMIT})");
    let mut source = String::with_capacity(limit_prefix.len() + body.len() + 4);
    source.push_str(&limit_prefix);
    for &m in &pattern[end + 1..] {
        match m {
            b'i' => {
                builder.caseless(true);
            }
            b'm' => {
                builder.multi_line(true);
            }
            b's' => {
                builder.dotall(true);
            }
            b'x' => {
                builder.extended(true);
            }
            b'u' => {
                builder.utf(true).ucp(true);
            }
            b'U' => source.push_str("(?U)"),
            // S (extra study) only affects matching speed.
            b'S' => {}
            b'D' => return Err(PcreError::Pattern("the D modifier is not supported".into())),
            b'\n' | b'\r' | b' ' => {}
            other => {
                return Err(PcreError::Pattern(format!(
                    "unsupported modifier {}",
                    char::from(other)
                )));
            }
        }
    }
    if pattern[end + 1..].contains(&b'u') {
        // In UTF mode the pattern text is code points: literal UTF-8 passes
        // through, and malformed UTF-8 fails to compile as it does in PHP.
        let text = std::str::from_utf8(body)
            .map_err(|_| PcreError::Pattern("UTF-8 error in pattern".into()))?;
        source.push_str(text);
    } else {
        // PCRE2 patterns are compiled from bytes; keep non-UTF-8 bytes as \x escapes.
        for &b in body {
            if b.is_ascii() {
                source.push(char::from(b));
            } else {
                source.push_str(&format!("\\x{{{b:02x}}}"));
            }
        }
    }
    let regex = Arc::new(
        builder
            .build(&source)
            .map_err(|e| PcreError::Pattern(e.to_string()))?,
    );
    {
        let mut map = cache().write().expect("pcre cache");
        if map.len() >= MAX_GLOBAL_CACHE {
            map.clear();
        }
        map.insert(pattern.to_vec(), Arc::clone(&regex));
    }
    insert_local(pattern, &regex);
    Ok(regex)
}

/// Run a non-reentrant closure with a compiled regex, borrowing directly from
/// the thread-local cache on hit (zero locks, zero atomic refcount ops).
fn with_regex<T>(
    pattern: &[u8],
    f: impl FnOnce(&Regex) -> Result<T, PcreError>,
) -> Result<T, PcreError> {
    let mut f = Some(f);
    let hit = LOCAL_CACHE.with(|cell| {
        let map = cell.borrow();
        map.get(pattern).map(|re| (f.take().unwrap())(re))
    });
    if let Some(res) = hit {
        return res;
    }
    let regex = compile(pattern)?;
    (f.take().unwrap())(&regex)
}

/// One match: group spans (None for unset groups), group 0 always set.
pub type Groups = Vec<Option<(usize, usize)>>;

fn groups(caps: &pcre2::bytes::Captures<'_>) -> Groups {
    let mut out = Vec::with_capacity(caps.len());
    fill_groups(caps, &mut out);
    out
}

fn fill_groups(caps: &pcre2::bytes::Captures<'_>, out: &mut Groups) {
    out.clear();
    out.extend((0..caps.len()).map(|i| caps.get(i).map(|m| (m.start(), m.end()))));
}

/// preg_match: the first match's groups.
pub fn preg_match(pattern: &[u8], subject: &[u8]) -> Result<Option<Groups>, PcreError> {
    with_regex(pattern, |regex| {
        match regex
            .captures(subject)
            .map_err(|e| PcreError::Match(e.to_string()))?
        {
            Some(caps) => Ok(Some(groups(&caps))),
            None => Ok(None),
        }
    })
}

/// preg_match_all in PREG_PATTERN_ORDER-independent form: every match.
pub fn preg_match_all(pattern: &[u8], subject: &[u8]) -> Result<Vec<Groups>, PcreError> {
    with_regex(pattern, |regex| {
        let mut out = Vec::new();
        for caps in regex.captures_iter(subject) {
            out.push(groups(&caps.map_err(|e| PcreError::Match(e.to_string()))?));
        }
        Ok(out)
    })
}

/// Expand a preg_replace replacement: `$n`, `${n}` and `\n` (n up to 99).
fn expand(replacement: &[u8], subject: &[u8], groups: &Groups, out: &mut Vec<u8>) {
    let mut i = 0;
    while i < replacement.len() {
        let c = replacement[i];
        if (c == b'$' || c == b'\\') && i + 1 < replacement.len() {
            let braced = c == b'$' && replacement[i + 1] == b'{';
            let mut j = i + 1 + usize::from(braced);
            let digits_start = j;
            while j < replacement.len() && j < digits_start + 2 && replacement[j].is_ascii_digit() {
                j += 1;
            }
            if j > digits_start && (!braced || replacement.get(j) == Some(&b'}')) {
                let n: usize = std::str::from_utf8(&replacement[digits_start..j])
                    .expect("digits")
                    .parse()
                    .expect("digits");
                if let Some(Some((s, e))) = groups.get(n) {
                    out.extend_from_slice(&subject[*s..*e]);
                }
                i = j + usize::from(braced);
                continue;
            }
            if c == b'\\' && replacement[i + 1] == b'\\' {
                out.push(b'\\');
                i += 2;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
}

fn preg_replace_cow<'a>(
    pattern: &[u8],
    replacement: &[u8],
    subject: &'a [u8],
    limit: Option<usize>,
) -> Result<(Cow<'a, [u8]>, usize), PcreError> {
    let is_literal = !replacement.iter().any(|&b| b == b'$' || b == b'\\');
    with_regex(pattern, |regex| {
        let mut out: Option<Vec<u8>> = None;
        let mut last = 0;
        let mut count = 0;
        if is_literal {
            for m in regex.find_iter(subject) {
                if limit.is_some_and(|l| count >= l) {
                    break;
                }
                let m = m.map_err(|e| PcreError::Match(e.to_string()))?;
                let buf = out.get_or_insert_with(|| Vec::with_capacity(subject.len()));
                buf.extend_from_slice(&subject[last..m.start()]);
                buf.extend_from_slice(replacement);
                last = m.end();
                count += 1;
            }
        } else {
            let mut g = Vec::new();
            for caps in regex.captures_iter(subject) {
                if limit.is_some_and(|l| count >= l) {
                    break;
                }
                let caps = caps.map_err(|e| PcreError::Match(e.to_string()))?;
                fill_groups(&caps, &mut g);
                let (start, end) = g[0].expect("group 0");
                let buf = out.get_or_insert_with(|| Vec::with_capacity(subject.len()));
                buf.extend_from_slice(&subject[last..start]);
                expand(replacement, subject, &g, buf);
                last = end;
                count += 1;
            }
        }
        match out {
            Some(mut buf) => {
                buf.extend_from_slice(&subject[last..]);
                Ok((Cow::Owned(buf), count))
            }
            None => Ok((Cow::Borrowed(subject), 0)),
        }
    })
}

/// preg_replace with a string replacement; returns the result and count.
pub fn preg_replace(
    pattern: &[u8],
    replacement: &[u8],
    subject: &[u8],
    limit: Option<usize>,
) -> Result<(Vec<u8>, usize), PcreError> {
    let (res, count) = preg_replace_cow(pattern, replacement, subject, limit)?;
    Ok((res.into_owned(), count))
}

/// preg_replace_callback: `callback(subject, groups, out)` appends the replacement.
pub fn preg_replace_callback(
    pattern: &[u8],
    subject: &[u8],
    limit: Option<usize>,
    mut callback: impl FnMut(&[u8], &Groups, &mut Vec<u8>),
) -> Result<(Vec<u8>, usize), PcreError> {
    let regex = compile(pattern)?;
    let mut out: Option<Vec<u8>> = None;
    let mut g = Vec::new();
    let mut last = 0;
    let mut count = 0;
    for caps in regex.captures_iter(subject) {
        if limit.is_some_and(|l| count >= l) {
            break;
        }
        let caps = caps.map_err(|e| PcreError::Match(e.to_string()))?;
        fill_groups(&caps, &mut g);
        let (start, end) = g[0].expect("group 0");
        let buf = out.get_or_insert_with(|| Vec::with_capacity(subject.len()));
        buf.extend_from_slice(&subject[last..start]);
        callback(subject, &g, buf);
        last = end;
        count += 1;
    }
    match out {
        Some(mut buf) => {
            buf.extend_from_slice(&subject[last..]);
            Ok((buf, count))
        }
        None => Ok((subject.to_vec(), 0)),
    }
}

/// preg_replace with arrays of patterns and replacements, applied in order.
pub fn preg_replace_all(
    patterns: &[&[u8]],
    replacements: &[&[u8]],
    subject: &[u8],
) -> Result<Vec<u8>, PcreError> {
    let mut text: Cow<'_, [u8]> = Cow::Borrowed(subject);
    for (i, pattern) in patterns.iter().enumerate() {
        let replacement = replacements.get(i).copied().unwrap_or(b"");
        let (next, count) = preg_replace_cow(pattern, replacement, &text, None)?;
        if count > 0 {
            text = Cow::Owned(next.into_owned());
        }
    }
    Ok(text.into_owned())
}

/// preg_split flags.
#[derive(Debug, Clone, Copy, Default)]
pub struct SplitFlags {
    pub no_empty: bool,
    pub delim_capture: bool,
    /// preg_split's `$limit` (None for -1): at most this many pieces, the
    /// last holding the rest of the subject. Delimiter captures do not count.
    pub limit: Option<usize>,
}

/// preg_split with an unlimited limit.
pub fn preg_split(
    pattern: &[u8],
    subject: &[u8],
    flags: SplitFlags,
) -> Result<Vec<Vec<u8>>, PcreError> {
    with_regex(pattern, |regex| {
        let mut pieces = Vec::new();
        let push = |piece: &[u8], pieces: &mut Vec<Vec<u8>>| {
            if !(flags.no_empty && piece.is_empty()) {
                pieces.push(piece.to_vec());
            }
        };
        let mut last = 0;
        let mut counted = 0usize;
        if !flags.delim_capture {
            for m in regex.find_iter(subject) {
                let m = m.map_err(|e| PcreError::Match(e.to_string()))?;
                let (start, end) = (m.start(), m.end());
                if start == end && start == last && start == 0 && flags.no_empty {
                    continue;
                }
                if start == end && start >= subject.len() {
                    break;
                }
                if flags.limit.is_some_and(|l| l <= 1 || counted + 1 >= l) {
                    break;
                }
                let piece = &subject[last..start];
                if !(flags.no_empty && piece.is_empty()) {
                    counted += 1;
                }
                push(piece, &mut pieces);
                last = end;
            }
        } else {
            for caps in regex.captures_iter(subject) {
                let caps = caps.map_err(|e| PcreError::Match(e.to_string()))?;
                let m0 = caps.get(0).expect("group 0");
                let (start, end) = (m0.start(), m0.end());
                if start == end && start == last && start == 0 && flags.no_empty {
                    continue;
                }
                if start == end && start >= subject.len() {
                    break;
                }
                if flags.limit.is_some_and(|l| l <= 1 || counted + 1 >= l) {
                    break;
                }
                let piece = &subject[last..start];
                if !(flags.no_empty && piece.is_empty()) {
                    counted += 1;
                }
                push(piece, &mut pieces);
                for i in 1..caps.len() {
                    if let Some(m) = caps.get(i)
                        && !(flags.no_empty && m.start() == m.end())
                    {
                        pieces.push(subject[m.start()..m.end()].to_vec());
                    }
                }
                last = end;
            }
        }
        push(&subject[last..], &mut pieces);
        Ok(pieces)
    })
}

/// preg_quote with an optional delimiter.
pub fn preg_quote(text: &[u8], delimiter: Option<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for &c in text {
        if b".\\+*?[^]$(){}=!<>|:-#/".contains(&c) && (c != b'/' || delimiter == Some(b'/'))
            || Some(c) == delimiter
        {
            out.push(b'\\');
            out.push(c);
        } else if c == 0 {
            out.extend_from_slice(b"\\000");
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basics() {
        assert_eq!(
            preg_replace(b"/(a)(b)?/", b"[$1|${2}]", b"xaab", None).unwrap(),
            (b"x[a|][a|b]".to_vec(), 2)
        );
        assert!(preg_match(b"/(?<=\\A|[ ])'/", b"'x").unwrap().is_some());
        assert!(preg_match(b"/(?<=\\d)x\\d/", b"2x3").unwrap().is_some());
        let parts = preg_split(
            b"/(<[^>]*>)/",
            b"a<b>c",
            SplitFlags {
                no_empty: true,
                delim_capture: true,
                limit: None,
            },
        )
        .unwrap();
        assert_eq!(parts, vec![b"a".to_vec(), b"<b>".to_vec(), b"c".to_vec()]);
        assert!(preg_match(b"/\xc2\xa0/", b"a\xc2\xa0b").unwrap().is_some());
        assert!(compile(b"/x/e").is_err());
    }

    #[test]
    fn backtracking_is_bounded_by_match_and_depth_limits() {
        // Without match_limit, `/(a+)+$/` on 30 'a's + '!' takes 2^30 backtracking steps.
        let subject = b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa!";
        let err = preg_match(b"/(a+)+$/", subject).expect_err("expected match limit error");
        assert!(
            matches!(err, PcreError::Match(_)),
            "expected PcreError::Match, got {err:?}"
        );
    }
}
