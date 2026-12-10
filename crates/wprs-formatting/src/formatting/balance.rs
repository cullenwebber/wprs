//! formatting.php::balanceTags and force_balance_tags.
use wprs_php::Value;
use wprs_php::pcre::{self, PcreError};

#[derive(Debug)]
pub enum BalanceError<E> {
    Option(E),
    Pcre(PcreError),
}
impl<E: std::fmt::Display> std::fmt::Display for BalanceError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Option(error) => write!(f, "use_balanceTags option lookup failed: {error}"),
            Self::Pcre(error) => write!(f, "force_balance_tags failed: {error}"),
        }
    }
}
impl<E: std::error::Error + 'static> std::error::Error for BalanceError<E> {}

/// wp-includes/formatting.php::balanceTags.
/// Only queries `use_balanceTags` when `force` is false, matching PHP `||`.
pub fn balance_tags<E>(
    text: &[u8],
    force: bool,
    use_balance_tags: impl FnOnce() -> Result<Value, E>,
) -> Result<Vec<u8>, BalanceError<E>> {
    let enabled = if force {
        true
    } else {
        use_balance_tags().map_err(BalanceError::Option)?.to_int() == 1
    };
    if enabled {
        force_balance_tags(text).map_err(BalanceError::Pcre)
    } else {
        Ok(text.to_vec())
    }
}

const SINGLE_TAGS: &[&[u8]] = &[
    b"area",
    b"base",
    b"basefont",
    b"br",
    b"col",
    b"command",
    b"embed",
    b"frame",
    b"hr",
    b"img",
    b"input",
    b"isindex",
    b"link",
    b"meta",
    b"param",
    b"source",
    b"track",
    b"wbr",
];
const NESTABLE_TAGS: &[&[u8]] = &[
    b"article",
    b"aside",
    b"blockquote",
    b"details",
    b"div",
    b"figure",
    b"object",
    b"q",
    b"section",
    b"span",
];
const TAG_PATTERN: &[u8] =
    br"#<(/?)((?:[a-z](?:[a-z0-9._]*)-[a-z0-9._-]+)|(?:[\w:]+))(?:\s*(/?)|(\s+)([^>]*))>#";

fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    out
}

/// PHP trim with the default character list.
fn trim(bytes: &[u8]) -> &[u8] {
    let ws = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = bytes.iter().position(|c| !ws(c)).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|c| !ws(c)).map_or(start, |e| e + 1);
    &bytes[start..end]
}

pub fn force_balance_tags(text: &[u8]) -> Result<Vec<u8>, PcreError> {
    let mut tagstack: Vec<Vec<u8>> = Vec::new();
    let mut tagqueue: Vec<u8> = Vec::new();
    let mut newtext: Vec<u8> = Vec::new();
    let text = replace(text, b"< !--", b"<    !--");
    let text = pcre::preg_replace(b"#<([0-9]{1})#", b"&lt;$1", &text, None)?.0;
    let regex = pcre::compile(TAG_PATTERN)?;
    let mut pos = 0usize;
    loop {
        let rest = &text[pos..];
        let captures = regex
            .captures(rest)
            .map_err(|e| PcreError::Match(e.to_string()))?;
        let Some(captures) = captures else { break };
        let group = |i: usize| captures.get(i).map(|m| m.as_bytes().to_vec());
        let whole = captures.get(0).expect("group 0");
        let (i, l) = (whole.start(), whole.end() - whole.start());
        let has_leading_slash = group(1).is_some_and(|g| !g.is_empty() && g != b"0");
        let tag_name = group(2).unwrap_or_default();
        let mut tag = tag_name.to_ascii_lowercase();
        let is_single_tag = SINGLE_TAGS.contains(&tag.as_slice());
        // PHP leaves unmatched trailing groups unset and middle groups empty.
        let mut pre_attribute_ws = group(4).unwrap_or_default();
        let mut attributes = trim(&group(5).or_else(|| group(3)).unwrap_or_default()).to_vec();
        let has_self_closer = attributes.ends_with(b"/");
        newtext.extend_from_slice(&tagqueue);
        tagqueue.clear();
        if has_leading_slash {
            if tagstack.is_empty() {
                tag.clear();
            } else if *tagstack.last().expect("non-empty") == tag {
                tag = [b"</".as_slice(), &tag, b">"].concat();
                tagstack.pop();
            } else {
                if let Some(j) = tagstack.iter().rposition(|t| *t == tag) {
                    while tagstack.len() > j {
                        let popped = tagstack.pop().expect("non-empty");
                        tagqueue.extend_from_slice(&[b"</".as_slice(), &popped, b">"].concat());
                    }
                }
                tag.clear();
            }
        } else {
            if has_self_closer {
                if !is_single_tag {
                    let without = trim(&attributes[..attributes.len() - 1]).to_vec();
                    attributes = [without.as_slice(), b"></", &tag].concat();
                }
            } else if is_single_tag {
                pre_attribute_ws = b" ".to_vec();
                attributes.push(b'/');
            } else {
                if tagstack.last().is_some_and(|top| *top == tag)
                    && !NESTABLE_TAGS.contains(&tag.as_slice())
                {
                    let popped = tagstack.pop().expect("non-empty");
                    tagqueue = [b"</".as_slice(), &popped, b">"].concat();
                }
                tagstack.push(tag.clone());
            }
            if has_self_closer && is_single_tag {
                pre_attribute_ws = b" ".to_vec();
            }
            tag = [b"<".as_slice(), &tag, &pre_attribute_ws, &attributes, b">"].concat();
            if !tagqueue.is_empty() {
                tagqueue.extend_from_slice(&tag);
                tag.clear();
            }
        }
        newtext.extend_from_slice(&rest[..i]);
        newtext.extend_from_slice(&tag);
        pos += i + l;
    }
    newtext.extend_from_slice(&tagqueue);
    newtext.extend_from_slice(&text[pos..]);
    // `while ( $x = array_pop( $tagstack ) )` stops at a falsy tag name.
    while let Some(x) = tagstack.pop() {
        if x.is_empty() || x == b"0" {
            break;
        }
        newtext.extend_from_slice(&[b"</".as_slice(), &x, b">"].concat());
    }
    let newtext = replace(&newtext, b"< !--", b"<!--");
    Ok(replace(&newtext, b"<    !--", b"< !--"))
}

#[cfg(test)]
mod tests {
    use super::force_balance_tags;
    fn b(s: &str) -> String {
        String::from_utf8(force_balance_tags(s.as_bytes()).unwrap()).unwrap()
    }
    #[test]
    fn balances() {
        assert_eq!(b("<p>a<b>c</p>"), "<p>a<b>c</b></p>");
        assert_eq!(b("<br>x<img src=a>"), "<br />x<img src=a/>");
        assert_eq!(b("</div>x<3"), "x&lt;3");
        assert_eq!(b("<p><p>x"), "<p></p><p>x</p>");
        assert_eq!(b("<div/>"), "<div></div>");
        assert_eq!(b("< !-- c -->"), "< !-- c -->");
    }
}
