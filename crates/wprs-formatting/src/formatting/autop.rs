//! formatting.php::wpautop, wp_replace_in_html_tags, wp_html_split,
//! _autop_newline_preservation_helper and capital_P_dangit, and
//! shortcodes.php::shortcode_unautop, using the source PCRE patterns verbatim.
use crate::texturize::{TexturizeContext, spaces_regexp};
use std::sync::LazyLock;
use wprs_hooks::HookContext;
use wprs_php::pcre::{self, PcreError, SplitFlags};

const ALLBLOCKS: &str = "(?:table|thead|tfoot|caption|col|colgroup|tbody|tr|td|th|div|dl|dd|dt|ul|ol|li|pre|form|map|area|blockquote|address|style|p|h[1-6]|hr|fieldset|legend|section|article|aside|hgroup|header|footer|nav|figure|figcaption|details|menu|summary)";

static RE_OPEN_BLOCK: LazyLock<Vec<u8>> =
    LazyLock::new(|| format!("!(<{ALLBLOCKS}[\\s/>])!").into_bytes());
static RE_CLOSE_BLOCK: LazyLock<Vec<u8>> =
    LazyLock::new(|| format!("!(</{ALLBLOCKS}>)!").into_bytes());
static RE_P_WRAP_BLOCK: LazyLock<Vec<u8>> =
    LazyLock::new(|| format!("!<p>\\s*(</?{ALLBLOCKS}[^>]*>)\\s*</p>!").into_bytes());
static RE_P_OPEN_BLOCK: LazyLock<Vec<u8>> =
    LazyLock::new(|| format!("!<p>\\s*(</?{ALLBLOCKS}[^>]*>)!").into_bytes());
static RE_BLOCK_CLOSE_P: LazyLock<Vec<u8>> =
    LazyLock::new(|| format!("!(</?{ALLBLOCKS}[^>]*>)\\s*</p>!").into_bytes());
static RE_BLOCK_BR: LazyLock<Vec<u8>> =
    LazyLock::new(|| format!("!(</?{ALLBLOCKS}[^>]*>)\\s*<br />!").into_bytes());

fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return text.to_vec();
    }
    let Some(first) = find(text, from) else {
        return text.to_vec();
    };
    let mut out = Vec::with_capacity(text.len());
    out.extend_from_slice(&text[..first]);
    out.extend_from_slice(to);
    let mut i = first + from.len();
    while let Some(off) = find(&text[i..], from) {
        out.extend_from_slice(&text[i..i + off]);
        out.extend_from_slice(to);
        i += off + from.len();
    }
    out.extend_from_slice(&text[i..]);
    out
}
fn replace_owned(text: Vec<u8>, from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return text;
    }
    let Some(first) = find(&text, from) else {
        return text;
    };
    let mut out = Vec::with_capacity(text.len());
    out.extend_from_slice(&text[..first]);
    out.extend_from_slice(to);
    let mut i = first + from.len();
    while let Some(off) = find(&text[i..], from) {
        out.extend_from_slice(&text[i..i + off]);
        out.extend_from_slice(to);
        i += off + from.len();
    }
    out.extend_from_slice(&text[i..]);
    out
}
#[inline]
fn contains(text: &[u8], needle: &[u8]) -> bool {
    wprs_php::contains_bytes(text, needle)
}
#[inline]
fn find(text: &[u8], needle: &[u8]) -> Option<usize> {
    wprs_php::find_bytes(text, needle)
}
fn re_bytes(text: &[u8], pattern: &[u8], replacement: &[u8]) -> Result<Vec<u8>, PcreError> {
    Ok(pcre::preg_replace(pattern, replacement, text, None)?.0)
}

/// Zero-regex scan matching `get_html_split_regex()` starting at `haystack[lt] == b'<'`.
/// Returns the end offset (relative to `haystack`) of the matched HTML tag/comment/CDATA token.
#[inline]
fn html_tag_end(haystack: &[u8], lt: usize) -> usize {
    let rem = &haystack[lt..];
    if rem.starts_with(b"<!--") {
        match find(&rem[2..], b"-->") {
            Some(rel) => lt + 2 + rel + 3,
            None => haystack.len(),
        }
    } else if rem.starts_with(b"<![CDATA[") {
        match find(&rem[9..], b"]]>") {
            Some(rel) => lt + 9 + rel + 3,
            None => haystack.len(),
        }
    } else {
        match rem[1..].iter().position(|&b| b == b'>') {
            Some(rel) => lt + 1 + rel + 1,
            None => haystack.len(),
        }
    }
}

/// formatting.php::wp_html_split.
pub fn html_split(input: &[u8]) -> Result<Vec<Vec<u8>>, PcreError> {
    let mut parts = Vec::new();
    let mut pos = 0;
    while let Some(off) = input[pos..].iter().position(|&b| b == b'<') {
        let lt = pos + off;
        let end = html_tag_end(input, lt);
        parts.push(input[pos..lt].to_vec());
        parts.push(input[lt..end].to_vec());
        pos = end;
    }
    parts.push(input[pos..].to_vec());
    Ok(parts)
}

/// formatting.php::wp_replace_in_html_tags for a single replacement pair.
pub fn replace_in_html_tags(
    haystack: &[u8],
    needle: &[u8],
    replacement: &[u8],
) -> Result<Vec<u8>, PcreError> {
    if needle.is_empty() || !haystack.contains(&b'<') || !contains(haystack, needle) {
        return Ok(haystack.to_vec());
    }
    let mut out: Option<Vec<u8>> = None;
    let mut copied = 0;
    let mut pos = 0;
    while let Some(off) = haystack[pos..].iter().position(|&b| b == b'<') {
        let lt = pos + off;
        let end = html_tag_end(haystack, lt);
        let tag = &haystack[lt..end];
        if contains(tag, needle) {
            let buf = out.get_or_insert_with(|| Vec::with_capacity(haystack.len()));
            buf.extend_from_slice(&haystack[copied..lt]);
            buf.extend_from_slice(&replace(tag, needle, replacement));
            copied = end;
        }
        pos = end;
    }
    Ok(match out {
        Some(mut buf) => {
            buf.extend_from_slice(&haystack[copied..]);
            buf
        }
        None => haystack.to_vec(),
    })
}

/// formatting.php::wpautop.
pub fn wpautop(text: &[u8], br: bool) -> Result<Vec<u8>, PcreError> {
    if text
        .iter()
        .all(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b))
    {
        return Ok(Vec::new());
    }
    // Zero-regex fast path for single-line plain text (no `<`, `\n`, `\r`).
    if !text.iter().any(|&c| matches!(c, b'<' | b'\n' | b'\r'))
        && text.iter().any(|&c| !c.is_ascii_whitespace())
    {
        let mut out = Vec::with_capacity(text.len() + 8);
        out.extend_from_slice(b"<p>");
        out.extend_from_slice(text);
        out.extend_from_slice(b"</p>\n");
        return Ok(out);
    }
    // Zero-regex fast path for a single `<p>...</p>` paragraph (optional
    // leading/trailing newlines, plain text inside).
    let trimmed_nl = {
        let s = text.iter().position(|&c| c != b'\n').unwrap_or(text.len());
        let e = text.iter().rposition(|&c| c != b'\n').map_or(s, |i| i + 1);
        &text[s..e]
    };
    if let Some(inner) = trimmed_nl
        .strip_prefix(b"<p>")
        .and_then(|s| s.strip_suffix(b"</p>"))
        && !inner.iter().any(|&c| matches!(c, b'<' | b'\n' | b'\r'))
        && inner.iter().any(|&c| !c.is_ascii_whitespace())
    {
        let mut out = Vec::with_capacity(trimmed_nl.len() + 1);
        out.extend_from_slice(trimmed_nl);
        out.push(b'\n');
        return Ok(out);
    }
    let mut buf = Vec::with_capacity(text.len() + 1);
    buf.extend_from_slice(text);
    buf.push(b'\n');
    let mut text = buf;
    let mut pre_tags: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    if contains(&text, b"<pre") {
        let mut parts: Vec<Vec<u8>> = Vec::new();
        let mut rest = text.as_slice();
        while let Some(at) = find(rest, b"</pre>") {
            parts.push(rest[..at].to_vec());
            rest = &rest[at + 6..];
        }
        let last = rest.to_vec();
        let mut out = Vec::with_capacity(text.len());
        for part in &parts {
            let Some(start) = find(part, b"<pre") else {
                out.extend_from_slice(part);
                continue;
            };
            let index = pre_tags.len();
            let name = format!("<pre wp-pre-tag-{index}></pre>").into_bytes();
            pre_tags.push((name.clone(), [&part[start..], b"</pre>"].concat()));
            out.extend_from_slice(&part[..start]);
            out.extend_from_slice(&name);
        }
        out.extend_from_slice(&last);
        text = out;
    }
    if contains(&text, b"<br") {
        text = re_bytes(&text, b"|<br\\s*/?>\\s*<br\\s*/?>|", b"\n\n")?;
    }
    if text.contains(&b'<') {
        text = re_bytes(&text, &RE_OPEN_BLOCK, b"\n\n$1")?;
        if contains(&text, b"</") {
            text = re_bytes(&text, &RE_CLOSE_BLOCK, b"$1\n\n")?;
        }
        if contains(&text, b"<hr") {
            text = re_bytes(&text, b"!(<hr\\s*?/?>)!", b"$1\n\n")?;
        }
    }
    text = replace_owned(text, b"\r\n", b"\n");
    text = replace_owned(text, b"\r", b"\n");
    if text.contains(&b'<') && text.contains(&b'\n') {
        text = replace_in_html_tags(&text, b"\n", b" <!-- wpnl --> ")?;
    }
    if contains(&text, b"<option") {
        text = re_bytes(&text, b"|\\s*<option|", b"<option")?;
        text = re_bytes(&text, b"|</option>\\s*|", b"</option>")?;
    }
    if contains(&text, b"</object>") {
        text = re_bytes(&text, b"|(<object[^>]*>)\\s*|", b"$1")?;
        text = re_bytes(&text, b"|\\s*</object>|", b"</object>")?;
        text = re_bytes(&text, b"%\\s*(</?(?:param|embed)[^>]*>)\\s*%", b"$1")?;
    }
    if contains(&text, b"<source") || contains(&text, b"<track") {
        text = re_bytes(&text, b"%([<\\[](?:audio|video)[^>\\]]*[>\\]])\\s*%", b"$1")?;
        text = re_bytes(&text, b"%\\s*([<\\[]/(?:audio|video)[>\\]])%", b"$1")?;
        text = re_bytes(&text, b"%\\s*(<(?:source|track)[^>]*>)\\s*%", b"$1")?;
    }
    if contains(&text, b"<figcaption") {
        text = re_bytes(&text, b"|\\s*(<figcaption[^>]*>)|", b"$1")?;
        text = re_bytes(&text, b"|</figcaption>\\s*|", b"</figcaption>")?;
    }
    if contains(&text, b"\n\n") {
        text = re_bytes(&text, b"/\n\n+/", b"\n\n")?;
    }
    let paragraphs = pcre::preg_split(
        b"/\\n\\s*\\n/",
        &text,
        SplitFlags {
            no_empty: true,
            delim_capture: false,
            limit: None,
        },
    )?;
    let mut out = Vec::with_capacity(text.len() + paragraphs.len() * 8);
    for paragraph in paragraphs {
        let start = paragraph
            .iter()
            .position(|c| *c != b'\n')
            .unwrap_or(paragraph.len());
        let end = paragraph
            .iter()
            .rposition(|c| *c != b'\n')
            .map_or(start, |i| i + 1);
        out.extend_from_slice(b"<p>");
        out.extend_from_slice(&paragraph[start..end]);
        out.extend_from_slice(b"</p>\n");
    }
    text = out;
    text = re_bytes(&text, b"|<p>\\s*</p>|", b"")?;
    if contains(&text, b"</div") || contains(&text, b"</address") || contains(&text, b"</form") {
        text = re_bytes(
            &text,
            b"!<p>([^<]+)</(div|address|form)>!",
            b"<p>$1</p></$2>",
        )?;
    }
    text = re_bytes(&text, &RE_P_WRAP_BLOCK, b"$1")?;
    if contains(&text, b"<li") {
        text = re_bytes(&text, b"|<p>(<li.+?)</p>|", b"$1")?;
    }
    if contains(&text, b"<p><") {
        text = re_bytes(
            &text,
            b"!<p><blockquote((?:[^>\"']|\"[^\"]*\"|'[^']*')*)>!i",
            b"<blockquote$1><p>",
        )?;
    }
    text = replace_owned(text, b"</blockquote></p>", b"</p></blockquote>");
    text = re_bytes(&text, &RE_P_OPEN_BLOCK, b"$1")?;
    text = re_bytes(&text, &RE_BLOCK_CLOSE_P, b"$1")?;
    if br {
        if contains(&text, b"<script")
            || contains(&text, b"<style")
            || contains(&text, b"<svg")
            || contains(&text, b"<math")
        {
            text = pcre::preg_replace_callback(
                b"/<(script|style|svg|math).*?<\\/\\1>/s",
                &text,
                None,
                |subject, groups, out| {
                    let (s, e) = groups[0].expect("whole match");
                    out.extend(replace(&subject[s..e], b"\n", b"<WPPreserveNewline />"));
                },
            )?
            .0;
        }
        text = replace_owned(text, b"<br>", b"<br />");
        text = replace_owned(text, b"<br/>", b"<br />");
        text = re_bytes(&text, b"|(?<!<br />)\\s*\\n|", b"<br />\n")?;
        text = replace_owned(text, b"<WPPreserveNewline />", b"\n");
    }
    if contains(&text, b"<br />") {
        text = re_bytes(&text, &RE_BLOCK_BR, b"$1")?;
        text = re_bytes(
            &text,
            b"!<br />(\\s*</?(?:p|li|div|dl|dd|dt|th|pre|td|ul|ol)[^>]*>)!",
            b"$1",
        )?;
    }
    // PCRE `$` without /D matches both end-of-string and before a single trailing `\n`.
    if text.ends_with(b"\n</p>\n") {
        text.remove(text.len() - 6);
    } else if text.ends_with(b"\n</p>") {
        text.remove(text.len() - 5);
    }
    for (name, original) in &pre_tags {
        text = replace_owned(text, name, original);
    }
    if contains(&text, b"<!-- wpnl -->") {
        text = replace_owned(text, b" <!-- wpnl --> ", b"\n");
        text = replace_owned(text, b"<!-- wpnl -->", b"\n");
    }
    Ok(text)
}

/// shortcodes.php::shortcode_unautop.
pub fn shortcode_unautop<C: TexturizeContext>(
    ctx: &mut C,
    text: &[u8],
) -> Result<Vec<u8>, PcreError> {
    if wprs_php::find_byte(text, b'[').is_none() || !contains(text, b"<p>") {
        return Ok(text.to_vec());
    }
    let tags = ctx.shortcode_tags();
    if tags.is_empty() {
        return Ok(text.to_vec());
    }
    let tagregexp = tags
        .iter()
        .map(|t| pcre::preg_quote(t, None))
        .collect::<Vec<_>>()
        .join(&b"|"[..]);
    let sp = spaces_regexp(ctx);
    let pattern = [
        b"/<p>(?:".as_slice(),
        &sp,
        b")*+(\\[(",
        &tagregexp,
        b")(?![\\w-])[^\\]\\/]*(?:\\/(?!\\])[^\\]\\/]*)*?(?:\\/\\]|\\](?:[^\\[]*+(?:\\[(?!\\/\\2\\])[^\\[]*+)*+\\[\\/\\2\\])?))(?:",
        &sp,
        b")*+<\\/p>/",
    ]
    .concat();
    Ok(pcre::preg_replace(&pattern, b"$1", text, None)?.0)
}

/// formatting.php::capital_P_dangit.
/// Non-title branch of `capital_P_dangit` (used when the active filter is `the_content`).
pub fn capital_p_dangit_content(text: &[u8]) -> Vec<u8> {
    if !contains(text, b"Wordpress") {
        return text.to_vec();
    }
    let mut text = text.to_vec();
    for (from, to) in [
        (b" Wordpress".as_slice(), b" WordPress".as_slice()),
        (b"&#8216;Wordpress", b"&#8216;WordPress"),
        (b"&#8220;Wordpress", b"&#8220;WordPress"),
        (b">Wordpress", b">WordPress"),
        (b"(Wordpress", b"(WordPress"),
    ] {
        text = replace_owned(text, from, to);
    }
    text
}

pub fn capital_p_dangit<C: HookContext>(ctx: &mut C, text: &[u8]) -> Vec<u8> {
    if !contains(text, b"Wordpress") {
        return text.to_vec();
    }
    let filter = ctx.hooks().current().map(str::to_string);
    if matches!(filter.as_deref(), Some("the_title" | "wp_title")) {
        return replace(text, b"Wordpress", b"WordPress");
    }
    capital_p_dangit_content(text)
}
