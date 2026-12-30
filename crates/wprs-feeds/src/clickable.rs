//! formatting.php::make_clickable and its callbacks, with
//! link-template.php::wp_is_internal_link/wp_internal_hosts.
use crate::{FeedContext, FeedError, content};
use wprs_formatting::url_parse::wp_parse_url;
use wprs_hooks::apply_filters;
use wprs_php::Value;
use wprs_php::pcre::{self, SplitFlags};

const PHP_URL_SCHEME: i64 = 0;

/// The `~...~xS` URL pattern from make_clickable, PHP string escapes resolved.
const URL_CLICKABLE: &[u8] = br"~
				([\s(<.,;:!?])                                # 1: Leading whitespace, or punctuation.
				(                                              # 2: URL.
					[\w]{1,20}+://                                # Scheme and hier-part prefix.
					(?=\S{1,2000}\s)                               # Limit to URLs less than about 2000 characters long.
					[\w\x80-\xff#%\~/@\[\]*(+=&$-]*+         # Non-punctuation URL character.
					(?:                                            # Unroll the Loop: Only allow punctuation URL character if followed by a non-punctuation URL character.
						['.,;:!?)]                                    # Punctuation URL character.
						[\w\x80-\xff#%\~/@\[\]*(+=&$-]++         # Non-punctuation URL character.
					)*
				)
				(\)?)                                          # 3: Trailing closing parenthesis (for parenthesis balancing post processing).
				(\.\w{2,6})?                                 # 4: Allowing file extensions (e.g., .jpg, .png).
			~xS";
const WEB_FTP: &[u8] = br"#([\s>])((www|ftp)\.[\w\x80-\xff\#$%&~/.\-;:=,?@\[\]+]+)#is";
const EMAIL: &[u8] = br"#([\s>])([.0-9a-z_+-]+)@(([0-9a-z-]+\.)+[0-9a-z]{2,})#i";

fn string(value: Value) -> Vec<u8> {
    match value {
        Value::String(s) => s,
        _ => Vec::new(),
    }
}
fn allowed_protocols<C: FeedContext>(ctx: &mut C) -> Result<Vec<Vec<u8>>, FeedError> {
    let list = wprs_formatting::protocols::allowed_protocols(ctx)
        .map_err(|e| FeedError::Unsupported(e.to_string()))?;
    Ok(list
        .iter()
        .filter_map(|(_, v)| match v {
            Value::String(s) => Some(s.clone()),
            _ => None,
        })
        .collect())
}

/// wp_is_internal_link (wprs-formatting::rel), home_url() from this crate.
pub fn is_internal_link<C: FeedContext>(ctx: &mut C, link: &[u8]) -> Result<bool, FeedError> {
    let mut home = |ctx: &mut C| content::home_url(ctx, b"");
    wprs_formatting::rel::is_internal_link(ctx, link, &mut home).map_err(rel_error)
}

/// A wprs-formatting::rel failure as a feed error.
pub fn rel_error(error: wprs_formatting::rel::RelError<FeedError>) -> FeedError {
    match error {
        wprs_formatting::rel::RelError::Home(error) => error,
        wprs_formatting::rel::RelError::Unsupported(part) => FeedError::Unsupported(part),
    }
}

/// _make_clickable_rel_attr.
fn rel_attr<C: FeedContext>(ctx: &mut C, url: &[u8]) -> Result<Vec<u8>, FeedError> {
    let scheme = match wp_parse_url(url, PHP_URL_SCHEME) {
        Value::String(s) => s.to_ascii_lowercase(),
        _ => Vec::new(),
    };
    let protocols = allowed_protocols(ctx)?;
    let nofollow: Vec<&[u8]> = protocols
        .iter()
        .map(Vec::as_slice)
        .filter(|p| *p == b"https" || *p == b"http")
        .collect();
    let mut parts: Vec<&[u8]> = Vec::new();
    if !is_internal_link(ctx, url)? && nofollow.contains(&scheme.as_slice()) {
        parts.push(b"nofollow");
    }
    if ctx.hooks().current() == Some("comment_text") {
        parts.push(b"ugc");
    }
    let rel = parts.join(&b' ');
    let rel = string(apply_filters(
        ctx,
        "make_clickable_rel",
        Value::String(rel),
        &[Value::String(url.to_vec())],
    ));
    if rel.is_empty() || rel == b"0" {
        return Ok(Vec::new());
    }
    let escaped = content::esc_attr(ctx, &rel)?;
    Ok([b" rel=\"".as_slice(), &escaped, b"\""].concat())
}

fn count(haystack: &[u8], needle: u8) -> usize {
    haystack.iter().filter(|c| **c == needle).count()
}

/// _make_url_clickable_cb.
fn url_cb<C: FeedContext>(ctx: &mut C, m: &[Option<&[u8]>]) -> Result<Vec<u8>, FeedError> {
    let g = |i: usize| m.get(i).copied().flatten().unwrap_or_default();
    let mut url = g(2).to_vec();
    let mut suffix;
    // strpos($url, '(') is truthy only past offset zero.
    if g(3) == b")" && url.iter().position(|c| *c == b'(').is_some_and(|p| p > 0) {
        url.extend_from_slice(g(3));
        suffix = Vec::new();
    } else {
        suffix = g(3).to_vec();
    }
    let ext = g(4);
    if !ext.is_empty() && ext != b"0" {
        url.extend_from_slice(ext);
    }
    while count(&url, b'(') < count(&url, b')') {
        let at = url.iter().rposition(|c| *c == b')').expect("counted");
        suffix = [&url[at..], suffix.as_slice()].concat();
        url.truncate(at);
    }
    let url = content::esc_url(ctx, &url)?;
    if url.is_empty() || url == b"0" {
        return Ok(g(0).to_vec());
    }
    let rel = rel_attr(ctx, &url)?;
    Ok([
        g(1),
        b"<a href=\"",
        &url,
        b"\"",
        &rel,
        b">",
        &url,
        b"</a>",
        &suffix,
    ]
    .concat())
}

/// _make_web_ftp_clickable_cb.
fn web_ftp_cb<C: FeedContext>(ctx: &mut C, m: &[Option<&[u8]>]) -> Result<Vec<u8>, FeedError> {
    let g = |i: usize| m.get(i).copied().flatten().unwrap_or_default();
    let mut dest = [b"http://".as_slice(), g(2)].concat();
    let mut ret = Vec::new();
    if let Some(&last) = dest.last()
        && matches!(last, b'.' | b',' | b';' | b':' | b')')
    {
        ret.push(last);
        dest.pop();
    }
    let dest = content::esc_url(ctx, &dest)?;
    if dest.is_empty() || dest == b"0" {
        return Ok(g(0).to_vec());
    }
    let rel = rel_attr(ctx, &dest)?;
    Ok([
        g(1),
        b"<a href=\"",
        &dest,
        b"\"",
        &rel,
        b">",
        &dest,
        b"</a>",
        &ret,
    ]
    .concat())
}

type MatchCallback<C> = fn(&mut C, &[Option<&[u8]>]) -> Result<Vec<u8>, FeedError>;

/// preg_replace_callback with a fallible context callback.
fn replace_with<C: FeedContext>(
    ctx: &mut C,
    pattern: &[u8],
    subject: &[u8],
    callback: MatchCallback<C>,
) -> Result<Vec<u8>, FeedError> {
    let mut error = None;
    let (out, _) = pcre::preg_replace_callback(pattern, subject, None, |subject, groups, out| {
        if error.is_some() {
            return;
        }
        let parts: Vec<Option<&[u8]>> = groups
            .iter()
            .map(|g| g.map(|(s, e)| &subject[s..e]))
            .collect();
        match callback(ctx, &parts) {
            Ok(text) => out.extend_from_slice(&text),
            Err(e) => error = Some(e),
        }
    })?;
    match error {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

/// formatting.php::make_clickable.
pub fn make_clickable<C: FeedContext>(ctx: &mut C, text: &[u8]) -> Result<Vec<u8>, FeedError> {
    let pieces = pcre::preg_split(
        b"/(<[^<>]+>)/",
        text,
        SplitFlags {
            delim_capture: true,
            ..Default::default()
        },
    )?;
    let mut r = Vec::new();
    let mut nested = 0usize;
    for piece in pieces {
        let lower = piece.to_ascii_lowercase();
        if [b"<code".as_slice(), b"<pre", b"<script", b"<style"]
            .iter()
            .any(|t| lower.starts_with(t) && matches!(lower.get(t.len()), Some(c) if c.is_ascii_whitespace() || *c == b'>' || *c == 0x0b))
        {
            nested += 1;
        } else if nested > 0
            && matches!(
                lower.as_slice(),
                b"</code>" | b"</pre>" | b"</script>" | b"</style>"
            )
        {
            nested -= 1;
        }
        if nested > 0
            || piece.is_empty()
            || piece == b"0"
            || (piece[0] == b'<' && pcre::preg_match(br"|^<\s*[\w]{1,20}+://|", &piece)?.is_none())
        {
            r.extend_from_slice(&piece);
            continue;
        }
        // Long strings might contain expensive edge cases: break them up.
        if piece.len() > 10000 {
            for chunk in wprs_formatting::strings::split_str_by_whitespace(&piece, 2100) {
                if chunk.len() > 2101 {
                    r.extend_from_slice(&chunk);
                } else {
                    r.extend(make_clickable(ctx, &chunk)?);
                }
            }
            continue;
        }
        let ret = [b" ".as_slice(), &piece, b" "].concat();
        let ret = replace_with(ctx, URL_CLICKABLE, &ret, url_cb::<C>)?;
        let ret = replace_with(ctx, WEB_FTP, &ret, web_ftp_cb::<C>)?;
        let ret = replace_with(ctx, EMAIL, &ret, |_, m| {
            let g = |i: usize| m.get(i).copied().flatten().unwrap_or_default();
            let email = [g(2), b"@", g(3)].concat();
            Ok([g(1), b"<a href=\"mailto:", &email, b"\">", &email, b"</a>"].concat())
        })?;
        r.extend_from_slice(&ret[1..ret.len() - 1]);
    }
    Ok(pcre::preg_replace(
        br"#(<a([ \r\n\t]+[^>]+?>|>))<a [^>]+?>([^>]+?)</a></a>#i",
        b"$1$3</a>",
        &r,
        None,
    )?
    .0)
}
