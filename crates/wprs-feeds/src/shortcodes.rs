//! wp-includes/shortcodes.php and the supported media.php callbacks.
//! Registered callbacks without a faithful port fail explicitly.
use super::{bytes, esc_attr, esc_url, field, text};
use crate::{FeedContext, FeedError, unsupported};
use std::collections::HashMap;
use std::sync::OnceLock;
use wprs_hooks::apply_filters;
use wprs_php::{Key, PhpArray, Value, pcre};

#[inline]
fn is_shortcode_tag_byte(b: u8) -> bool {
    b > 0x20 && !matches!(b, b'<' | b'>' | b'&' | b'/' | b'[' | b']' | b'=')
}

/// Zero-allocation SIMD equivalent of `pcre::preg_match_all(br"@\[([^<>&/\[\]\x00-\x20=]++)@", input)`.
pub(crate) fn scan_shortcode_candidates(input: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = wprs_php::find_byte(&input[pos..], b'[') {
        let start = pos + rel + 1;
        let mut end = start;
        while end < input.len() && is_shortcode_tag_byte(input[end]) {
            end += 1;
        }
        if end > start {
            out.push(&input[start..end]);
            pos = end;
        } else {
            pos = start;
        }
    }
    out
}

#[derive(Debug)]
pub struct State {
    pub registry: ShortcodeRegistry,
    pub prefixed_ids: HashMap<Vec<u8>, i64>,
    /// gallery_shortcode()'s `static $instance`.
    pub gallery_instance: i64,
    /// wp_audio_shortcode()'s `static $instance`.
    pub audio_instance: i64,
    /// wp_video_shortcode()'s `static $instance`.
    pub video_instance: i64,
}
impl Default for State {
    fn default() -> Self {
        Self {
            registry: ShortcodeRegistry::core_defaults(),
            prefixed_ids: HashMap::new(),
            gallery_instance: 0,
            audio_instance: 0,
            video_instance: 0,
        }
    }
}
fn key(s: &str) -> Key {
    Key::from_bytes(s.as_bytes().to_vec())
}
fn group<'a>(s: &'a [u8], g: &pcre::Groups, i: usize) -> &'a [u8] {
    g.get(i).copied().flatten().map_or(b"", |(a, b)| &s[a..b])
}
fn trim(s: &[u8]) -> Vec<u8> {
    let whitespace = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 11);
    let a = s.iter().position(|b| !whitespace(b)).unwrap_or(s.len());
    let b = s.iter().rposition(|b| !whitespace(b)).map_or(a, |i| i + 1);
    s[a..b].to_vec()
}
/// get_shortcode_regex( $tagnames ): the pattern source, without
/// delimiters, with the six capture groups (including the intentionally
/// non-recursive enclosing-shortcode expression). Tag names go through
/// preg_quote() without a delimiter, as in the source.
pub fn get_shortcode_regex_source(tags: &[Vec<u8>]) -> Vec<u8> {
    let tags = tags
        .iter()
        .map(|s| pcre::preg_quote(s, None))
        .collect::<Vec<_>>()
        .join(&b"|"[..]);
    [br"\[(\[?)(".as_slice(), &tags, br")(?![\w-])([^\]\/]*(?:\/(?!\])[^\]\/]*)*?)(?:(\/)\]|\](?:([^\[]*+(?:\[(?!\/\2\])[^\[]*+)*+)\[\/\2\])?)(\]?)"].concat()
}
/// The source's `"/$pattern/"` around get_shortcode_regex().
pub fn get_shortcode_regex(tags: &[Vec<u8>]) -> Vec<u8> {
    [b"/".as_slice(), &get_shortcode_regex_source(tags), b"/"].concat()
}
/// get_shortcode_atts_regex().
pub const SHORTCODE_ATTS_REGEX: &[u8] = br#"/([\w-]+)\s*=\s*"([^"]*)"(?:\s|$)|([\w-]+)\s*=\s*'([^']*)'(?:\s|$)|([\w-]+)\s*=\s*([^\s'"]+)(?:\s|$)|"([^"]*)"(?:\s|$)|'([^']*)'(?:\s|$)|(\S+)(?:\s|$)/"#;
/// get_shortcode_tags_in_content(), with `$shortcode_tags`' keys passed in.
pub fn get_shortcode_tags_in_content(
    content: &[u8],
    registered: &[Vec<u8>],
) -> Result<Vec<Vec<u8>>, FeedError> {
    let mut tags = Vec::new();
    if wprs_php::find_byte(content, b'[').is_none() {
        return Ok(tags);
    }
    for g in pcre::preg_match_all(&get_shortcode_regex(registered), content)? {
        tags.push(group(content, &g, 2).to_vec());
        let inner = group(content, &g, 5);
        if !php_empty(inner) {
            tags.extend(get_shortcode_tags_in_content(inner, registered)?);
        }
    }
    Ok(tags)
}
/// has_shortcode(), with `$shortcode_tags`' keys passed in.
pub fn has_shortcode(
    content: &[u8],
    tag: &[u8],
    registered: &[Vec<u8>],
) -> Result<bool, FeedError> {
    if wprs_php::find_byte(content, b'[').is_none() || !registered.iter().any(|t| t == tag) {
        return Ok(false);
    }
    for g in pcre::preg_match_all(&get_shortcode_regex(registered), content)? {
        let inner = group(content, &g, 5);
        if group(content, &g, 2) == tag
            || (!php_empty(inner) && has_shortcode(inner, tag, registered)?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}
/// strip_shortcode_tag( $m ): keeps `[[foo]]` escapes as `[foo]`.
pub fn strip_shortcode_tag(subject: &[u8], g: &pcre::Groups) -> Vec<u8> {
    let (start, end) = g[0].unwrap_or((0, 0));
    if group(subject, g, 1) == b"[" && group(subject, g, 6) == b"]" {
        return subject[start + 1..end - 1].to_vec();
    }
    [group(subject, g, 1), group(subject, g, 6)].concat()
}
/// strip_shortcodes() after the `strip_shortcodes_tagnames` filter:
/// `tags_to_remove` is the filtered tag list.
pub fn strip_shortcodes_tagged(
    input: &[u8],
    tags_to_remove: &[Vec<u8>],
) -> Result<Vec<u8>, FeedError> {
    let found = scan_shortcode_candidates(input);
    if found.is_empty() {
        return Ok(input.to_vec());
    }
    let tags = tags_to_remove
        .iter()
        .filter(|t| found.contains(&t.as_slice()))
        .cloned()
        .collect::<Vec<_>>();
    if tags.is_empty() {
        return Ok(input.to_vec());
    }
    let input = escape_html_tags(input, &tags)?;
    let stripped =
        pcre::preg_replace_callback(&get_shortcode_regex(&tags), &input, None, |s, g, out| {
            out.extend(strip_shortcode_tag(s, g))
        })?
        .0;
    Ok(unescape_invalid_shortcodes(&stripped))
}
fn present<C: FeedContext>(ctx: &C, input: &[u8]) -> Result<Vec<Vec<u8>>, FeedError> {
    let found = scan_shortcode_candidates(input);
    if found.is_empty()
        || !found
            .iter()
            .any(|c| wprs_formatting::texturize::TexturizeContext::has_shortcode_tag(ctx, c))
    {
        return Ok(Vec::new());
    }
    let registered = wprs_formatting::texturize::TexturizeContext::shortcode_tags(ctx);
    Ok(registered
        .into_iter()
        .filter(|t| found.contains(&t.as_slice()))
        .collect())
}
/// do_shortcode()'s `array_intersect( array_keys( $shortcode_tags ),
/// $matches[1] )`, in registration order.
pub fn tags_present(input: &[u8], registered: Vec<Vec<u8>>) -> Result<Vec<Vec<u8>>, FeedError> {
    let found = scan_shortcode_candidates(input);
    if found.is_empty() {
        return Ok(Vec::new());
    }
    Ok(registered
        .into_iter()
        .filter(|t| found.contains(&t.as_slice()))
        .collect())
}
/// PHP stripcslashes(), including octal, hex and unknown escapes.
fn stripcslashes(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if s[i] != b'\\' || i + 1 == s.len() {
            out.push(s[i]);
            i += 1;
            continue;
        }
        i += 1;
        let c = s[i];
        if (b'0'..=b'7').contains(&c) {
            let mut n = 0u16;
            let mut count = 0;
            while i < s.len() && count < 3 && (b'0'..=b'7').contains(&s[i]) {
                n = n * 8 + u16::from(s[i] - b'0');
                i += 1;
                count += 1;
            }
            out.push(n as u8);
            continue;
        }
        if c == b'x' {
            let mut n = 0;
            let mut count = 0;
            while i + 1 < s.len() && count < 2 && s[i + 1].is_ascii_hexdigit() {
                i += 1;
                n = n * 16 + (s[i] as char).to_digit(16).unwrap() as u8;
                count += 1;
            }
            if count > 0 {
                out.push(n);
                i += 1;
                continue;
            }
        }
        out.push(match c {
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'a' => 7,
            b'b' => 8,
            b'f' => 12,
            b'v' => 11,
            _ => c,
        });
        i += 1;
    }
    out
}
/// shortcode_parse_atts(). Invalid UTF-8 makes the source's `/u` replace
/// return null, which matches nothing: the result is an empty array.
pub fn shortcode_parse_atts(input: &[u8]) -> Result<PhpArray, FeedError> {
    let mut atts = PhpArray::new();
    if std::str::from_utf8(input).is_err() {
        return Ok(atts);
    }
    let input = pcre::preg_replace(br"/[\x{00a0}\x{200b}]+/u", b" ", input, None)?.0;
    // PHP's next free integer key: one past the largest integer key so far.
    let mut next: Option<i64> = None;
    for g in pcre::preg_match_all(SHORTCODE_ATTS_REGEX, &input)? {
        let named = [1, 3, 5]
            .into_iter()
            .find(|&i| !php_empty(group(&input, &g, i)));
        let (k, v) = if let Some(i) = named {
            (
                Key::from_bytes(group(&input, &g, i).to_ascii_lowercase()),
                group(&input, &g, i + 1),
            )
        } else {
            let i = if !group(&input, &g, 7).is_empty() {
                7
            } else if !group(&input, &g, 8).is_empty() {
                8
            } else if g.get(9).is_some_and(Option::is_some) {
                9
            } else {
                continue;
            };
            (Key::Int(next.unwrap_or(0)), group(&input, &g, i))
        };
        if let Key::Int(n) = k {
            next = Some(next.map_or(n.saturating_add(1), |m| m.max(n.saturating_add(1))));
        }
        let mut v = stripcslashes(v);
        if v.contains(&b'<') && pcre::preg_match(br"/^[^<]*+(?:<[^>]*+>[^<]*+)*+$/", &v)?.is_none()
        {
            v.clear();
        }
        atts.insert(k, text(&v));
    }
    Ok(atts)
}
/// The `$shortcode_tags` global: tag => callback, in registration order,
/// with PHP array-key normalisation (a numeric tag such as `0` is an
/// integer key; re-adding a tag keeps its position).
#[derive(Debug, Clone, Default)]
pub struct ShortcodeRegistry {
    pub tags: PhpArray,
    /// Pre-registered static plugin shortcode batches attached in O(1) without
    /// mutating the copy-on-write `tags` map per request.
    pub static_plugin_batches: Vec<&'static [&'static str]>,
}
impl ShortcodeRegistry {
    /// Core shortcodes registered on a default site, in order.
    pub fn core_defaults() -> Self {
        static CORE: OnceLock<ShortcodeRegistry> = OnceLock::new();
        CORE.get_or_init(|| {
            let mut reg = Self::default();
            for (tag, cb) in [
                ("wp_caption", "img_caption_shortcode"),
                ("caption", "img_caption_shortcode"),
                ("gallery", "gallery_shortcode"),
                ("playlist", "wp_playlist_shortcode"),
                ("audio", "wp_audio_shortcode"),
                ("video", "wp_video_shortcode"),
                ("embed", "__return_false"),
            ] {
                reg.tags.insert(
                    Key::from_bytes(tag.as_bytes().to_vec()),
                    text(cb.as_bytes()),
                );
            }
            reg
        })
        .clone()
    }
    /// Attach a static batch of plugin shortcode tag names in O(1).
    pub fn add_static_plugin_batch(&mut self, tags: &'static [&'static str]) {
        if !self
            .static_plugin_batches
            .iter()
            .any(|b| std::ptr::eq(*b, tags))
        {
            self.static_plugin_batches.push(tags);
        }
    }
    fn materialize_static_batches(&mut self) {
        if self.static_plugin_batches.is_empty() {
            return;
        }
        let batches = std::mem::take(&mut self.static_plugin_batches);
        for batch in batches {
            for &tag in batch {
                let k = Key::from_bytes(tag.as_bytes().to_vec());
                if self.tags.get(&k).is_none() {
                    self.tags.insert(
                        k,
                        Value::String(format!("wprs_plugin_shortcode_{tag}").into_bytes()),
                    );
                }
            }
        }
    }
    #[inline]
    fn has_static_plugin_tag(&self, tag: &[u8]) -> bool {
        if self.static_plugin_batches.is_empty() {
            return false;
        }
        std::str::from_utf8(tag)
            .ok()
            .is_some_and(|s| self.static_plugin_batches.iter().any(|b| b.contains(&s)))
    }
    /// add_shortcode( $tag, $callback ) without the notice: `Err` holds the
    /// `_doing_it_wrong` message and nothing is registered.
    pub fn add(&mut self, tag: &[u8], callback: Value) -> Result<(), Vec<u8>> {
        if trim(tag).is_empty() {
            return Err(b"Invalid shortcode name: Empty name given.".to_vec());
        }
        let reserved = |b: &u8| b"<>&/[]=".contains(b) || *b <= 0x20;
        if tag.iter().any(reserved) {
            return Err([
                &b"Invalid shortcode name: "[..],
                tag,
                b". Do not use spaces or reserved characters: & / < > [ ] =",
            ]
            .concat());
        }
        self.tags.insert(Key::from_bytes(tag.to_vec()), callback);
        Ok(())
    }
    /// remove_shortcode( $tag ).
    pub fn remove(&mut self, tag: &[u8]) {
        self.materialize_static_batches();
        self.tags.remove(&Key::from_bytes(tag.to_vec()));
    }
    /// remove_all_shortcodes().
    pub fn remove_all(&mut self) {
        self.tags = PhpArray::new();
        self.static_plugin_batches.clear();
    }
    /// shortcode_exists( $tag ).
    pub fn exists(&self, tag: &[u8]) -> bool {
        self.tags.get(&Key::from_bytes(tag.to_vec())).is_some() || self.has_static_plugin_tag(tag)
    }
    /// `array_keys( $shortcode_tags )` as tag names.
    pub fn names(&self) -> Vec<Vec<u8>> {
        let mut out: Vec<Vec<u8>> = self
            .tags
            .iter()
            .map(|(k, _)| match k {
                Key::Int(i) => i.to_string().into_bytes(),
                Key::String(s) => s.clone(),
            })
            .collect();
        for batch in &self.static_plugin_batches {
            for &tag in *batch {
                let bytes = tag.as_bytes();
                if !out.iter().any(|t| t.as_slice() == bytes) {
                    out.push(bytes.to_vec());
                }
            }
        }
        out
    }
}
/// add_shortcode(): an invalid name raises `_doing_it_wrong` (WP_DEBUG off in
/// the served configuration, so only `doing_it_wrong_run` fires).
pub fn add_shortcode<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    registry: &mut ShortcodeRegistry,
    tag: &[u8],
    callback: Value,
) {
    if let Err(message) = registry.add(tag, callback) {
        wprs_hooks::do_action(
            ctx,
            "doing_it_wrong_run",
            &[
                text(b"add_shortcode"),
                Value::String(message),
                text(b"4.4.0"),
            ],
        );
    }
}
/// shortcode_atts( $pairs, $atts, $shortcode ); `$atts` is already cast with
/// `(array)`. The filter runs only for a truthy `$shortcode` (not `0`).
pub fn shortcode_atts<C: wprs_hooks::HookContext>(
    ctx: &mut C,
    pairs: PhpArray,
    atts: &PhpArray,
    shortcode: &str,
) -> Result<PhpArray, FeedError> {
    let mut out = PhpArray::new();
    for (k, v) in pairs.iter() {
        out.insert(k.clone(), atts.get(k).unwrap_or(v).clone());
    }
    let out = if shortcode.is_empty() || shortcode == "0" {
        Value::Array(out)
    } else {
        apply_filters(
            ctx,
            &format!("shortcode_atts_{shortcode}"),
            Value::Array(out),
            &[
                Value::Array(pairs),
                Value::Array(atts.clone()),
                text(shortcode.as_bytes()),
            ],
        )
    };
    match out {
        Value::Array(a) => Ok(a),
        _ => unsupported("non-array shortcode_atts filter result"),
    }
}
/// What do_shortcode() reaches through the `$shortcode_tags` global and KSES:
/// do_shortcode_tag() for one match that is not `[[escaped]]`, and
/// wp_kses_one_attr().
pub trait ShortcodeHost {
    fn tag(&mut self, subject: &[u8], groups: &pcre::Groups) -> Result<Vec<u8>, FeedError>;
    fn one_attr(&mut self, attr: &[u8], element: &[u8]) -> Result<Vec<u8>, FeedError>;
}
/// A host for the paths that never call back (`$ignore_html` set).
struct Refuse;
impl ShortcodeHost for Refuse {
    fn tag(&mut self, _: &[u8], _: &pcre::Groups) -> Result<Vec<u8>, FeedError> {
        unsupported("do_shortcode_tag without a host")
    }
    fn one_attr(&mut self, _: &[u8], _: &[u8]) -> Result<Vec<u8>, FeedError> {
        unsupported("wp_kses_one_attr without a host")
    }
}
/// The request's registered callbacks and shortcode state.
struct Live<'a, 'b, C> {
    ctx: &'a mut C,
    state: &'a mut Option<&'b mut State>,
}
impl<C: FeedContext> ShortcodeHost for Live<'_, '_, C> {
    fn tag(&mut self, subject: &[u8], g: &pcre::Groups) -> Result<Vec<u8>, FeedError> {
        do_shortcode_tag(self.ctx, subject, g, self.state)
    }
    fn one_attr(&mut self, attr: &[u8], element: &[u8]) -> Result<Vec<u8>, FeedError> {
        match self.ctx.kses_one_attr(attr, element) {
            Some(result) => result,
            None => unsupported("wp_kses_one_attr"),
        }
    }
}
/// preg_replace_callback( "/$pattern/", 'do_shortcode_tag', $subject, -1,
/// $count ): the result and the match count.
fn replace_tags<H: ShortcodeHost>(
    host: &mut H,
    subject: &[u8],
    pattern: &[u8],
) -> Result<(Vec<u8>, usize), FeedError> {
    let found = pcre::preg_match_all(pattern, subject)?;
    let mut out = Vec::new();
    let mut last = 0;
    for g in &found {
        let (start, end) = g[0].unwrap();
        out.extend(&subject[last..start]);
        last = end;
        // Allow [[foo]] syntax for escaping a tag.
        if group(subject, g, 1) == b"[" && group(subject, g, 6) == b"]" {
            out.extend(strip_shortcode_tag(subject, g));
        } else {
            out.extend(host.tag(subject, g)?);
        }
    }
    out.extend(&subject[last..]);
    Ok((out, found.len()))
}
/// do_shortcode_tag() after the `[[tag]]` check: pre_do_shortcode_tag, the
/// registered callback and do_shortcode_tag.
fn do_shortcode_tag<C: FeedContext>(
    ctx: &mut C,
    input: &[u8],
    g: &pcre::Groups,
    state: &mut Option<&mut State>,
) -> Result<Vec<u8>, FeedError> {
    let tag = group(input, g, 2);
    let atts = shortcode_parse_atts(group(input, g, 3))?;
    let mut captures = PhpArray::new();
    let last_group = g.iter().rposition(Option::is_some).unwrap_or(0);
    for i in 0..=last_group {
        captures.insert(Key::Int(i as i64), text(group(input, g, i)));
    }
    let args = [
        text(tag),
        Value::Array(atts.clone()),
        Value::Array(captures),
    ];
    let pre = apply_filters(ctx, "pre_do_shortcode_tag", Value::Bool(false), &args);
    if pre != Value::Bool(false) {
        return callback_output(&pre);
    }
    // `$m[5] ?? null`: PHP fills a skipped group with '' when a later one
    // (the closing `\]?`) participated.
    let content = (last_group >= 5).then(|| group(input, g, 5));
    let rendered = match tag {
        b"caption" | b"wp_caption" => {
            img_caption_shortcode_inner(ctx, atts, content.unwrap_or(b""), state)?
        }
        b"gallery" => match gallery(ctx, &atts, state) {
            Some(rendered) => rendered?,
            None => {
                return unsupported(
                    "gallery shortcode: attachment-image/link helpers are theme-owned",
                );
            }
        },
        b"playlist" => match ctx.playlist_shortcode(&atts) {
            Some(rendered) => rendered?,
            None => return unsupported("[playlist] shortcode callback"),
        },
        // WP_Embed registers [embed] as __return_false outside
        // run_shortcode(): the tag renders nothing.
        b"embed" => Vec::new(),
        b"audio" => audio_shortcode(ctx, &atts, content, state)?.unwrap_or_default(),
        b"video" => video_shortcode(ctx, &atts, content, state)?.unwrap_or_default(),
        _ => match ctx.plugin_shortcode(tag, &atts, content) {
            Some(rendered) => rendered?,
            None => {
                return unsupported(format!(
                    "[{}] shortcode callback",
                    String::from_utf8_lossy(tag)
                ));
            }
        },
    };
    let output = [group(input, g, 1), &rendered, group(input, g, 6)].concat();
    callback_output(&apply_filters(
        ctx,
        "do_shortcode_tag",
        text(&output),
        &args,
    ))
}
fn escape_brackets(s: &[u8]) -> Vec<u8> {
    super::replace(&super::replace(s, b"[", b"&#91;"), b"]", b"&#93;")
}
/// do_shortcodes_in_html_tags(): placeholders for brackets inside HTML,
/// with shortcodes in attribute values expanded and, inside quotes,
/// filtered through wp_kses_one_attr().
pub fn do_shortcodes_in_html_tags<H: ShortcodeHost>(
    host: &mut H,
    input: &[u8],
    ignore_html: bool,
    tags: &[Vec<u8>],
) -> Result<Vec<u8>, FeedError> {
    // Normalize entities in unfiltered HTML before adding placeholders.
    let input = super::replace(
        &super::replace(input, b"&#91;", b"&#091;"),
        b"&#93;",
        b"&#093;",
    );
    let pattern = get_shortcode_regex(tags);
    let mut parts = wprs_formatting::autop::html_split(&input)?;
    let kses = |e: wprs_formatting::protocols::ProtocolError| FeedError::Unsupported(e.0.into());
    for part in &mut parts {
        if part.first() != Some(&b'<') {
            continue;
        }
        let open = part.contains(&b'[');
        let close = part.contains(&b']');
        if !open || !close {
            // Encode a stray '[' or ']'.
            if open != close {
                *part = escape_brackets(part);
            }
            continue;
        }
        if ignore_html || part.starts_with(b"<!--") || part.starts_with(b"<![CDATA[") {
            *part = escape_brackets(part);
            continue;
        }
        let Some(mut attributes) = wprs_formatting::kses::attr_parse(part).map_err(kses)? else {
            // Some plugins are doing things like [name] <[email]>.
            if pcre::preg_match(br"%^<\s*\[\[?[^\[\]]+\]%", part)?.is_some() {
                *part = replace_tags(host, part, &pattern)?.0;
            }
            *part = escape_brackets(part);
            continue;
        };
        let front = attributes.remove(0);
        let back = attributes.pop().unwrap_or_default();
        let elname = pcre::preg_match(br"%[a-zA-Z0-9]+%", &front)?
            .and_then(|m| m[0])
            .map_or(Vec::new(), |(a, b)| front[a..b].to_vec());
        for attr in &mut attributes {
            let find = |c: u8| attr.iter().position(|b| *b == c);
            let (Some(open), Some(_)) = (find(b'['), find(b']')) else {
                continue;
            };
            let (double, single) = (find(b'"'), find(b'\''));
            if single.is_none_or(|s| open < s) && double.is_none_or(|d| open < d) {
                // The shortcode is outside quotes: its output is the
                // attribute name or an unquoted value.
                *attr = replace_tags(host, attr, &pattern)?.0;
            } else {
                let (new_attr, count) = replace_tags(host, attr, &pattern)?;
                if count > 0 {
                    // Sanitize the shortcode output using KSES.
                    let new_attr = host.one_attr(&new_attr, &elname)?;
                    if !trim(&new_attr).is_empty() {
                        *attr = new_attr;
                    }
                }
            }
        }
        *part = escape_brackets(&[front, attributes.concat(), back].concat());
    }
    Ok(parts.concat())
}
/// do_shortcode() once the registered tag names present in `input` are known.
pub fn do_shortcode_tagged<H: ShortcodeHost>(
    host: &mut H,
    input: &[u8],
    ignore_html: bool,
    tags: &[Vec<u8>],
) -> Result<Vec<u8>, FeedError> {
    let input = do_shortcodes_in_html_tags(host, input, ignore_html, tags)?;
    let output = replace_tags(host, &input, &get_shortcode_regex(tags))?.0;
    // Always restore square braces so we don't break things like <!--[if IE ]>.
    Ok(unescape_invalid_shortcodes(&output))
}
/// do_shortcodes_in_html_tags( $content, true, $tagnames ), which never
/// calls back.
pub fn escape_html_tags(input: &[u8], tags: &[Vec<u8>]) -> Result<Vec<u8>, FeedError> {
    do_shortcodes_in_html_tags(&mut Refuse, input, true, tags)
}
pub fn unescape_invalid_shortcodes(input: &[u8]) -> Vec<u8> {
    super::replace(&super::replace(input, b"&#91;", b"["), b"&#93;", b"]")
}
/// gallery_shortcode() through the host, with its `static $instance`
/// kept in the request's shortcode state.
fn gallery<C: FeedContext>(
    ctx: &mut C,
    atts: &PhpArray,
    state: &mut Option<&mut State>,
) -> Option<Result<Vec<u8>, FeedError>> {
    let instance = match state {
        Some(state) => {
            state.gallery_instance += 1;
            state.gallery_instance
        }
        None => {
            ctx.feed_state().shortcodes.gallery_instance += 1;
            ctx.feed_state().shortcodes.gallery_instance
        }
    };
    ctx.gallery_shortcode(atts, instance)
}

/// _filter_do_shortcode_context(): returns `'do_shortcode'` for the
/// `wp_get_attachment_image_context` filter during shortcode rendering.
pub fn filter_do_shortcode_context() -> Value {
    text(b"do_shortcode")
}

/// apply_shortcodes( $content, $ignore_html ): alias for do_shortcode().
pub fn apply_shortcodes<C: FeedContext>(
    ctx: &mut C,
    input: &[u8],
    ignore_html: bool,
) -> Result<Vec<u8>, FeedError> {
    do_shortcode(ctx, input, ignore_html)
}

/// apply_shortcodes() once the registered tag names present in `input` are known.
pub fn apply_shortcodes_tagged<H: ShortcodeHost>(
    host: &mut H,
    input: &[u8],
    ignore_html: bool,
    tags: &[Vec<u8>],
) -> Result<Vec<u8>, FeedError> {
    do_shortcode_tagged(host, input, ignore_html, tags)
}

/// do_shortcode_tag( $m ) against a `ShortcodeRegistry` and callback evaluator:
/// handles `[[foo]]` escaping, `is_callable` validation (`doing_it_wrong_run`),
/// `pre_do_shortcode_tag`, callback invocation, and `do_shortcode_tag` filter.
pub fn do_shortcode_tag_matches<C, F>(
    ctx: &mut C,
    registry: &ShortcodeRegistry,
    m: &[Option<Vec<u8>>],
    mut call: F,
) -> Result<Vec<u8>, FeedError>
where
    C: wprs_hooks::HookContext,
    F: FnMut(&Value, &PhpArray, Option<&[u8]>, &[u8]) -> Option<Result<Vec<u8>, FeedError>>,
{
    let part = |i: usize| m.get(i).and_then(Option::as_deref).unwrap_or(b"");
    if part(1) == b"[" && part(6) == b"]" {
        let whole = part(0);
        return Ok(if whole.len() >= 2 {
            whole[1..whole.len() - 1].to_vec()
        } else {
            Vec::new()
        });
    }
    let tag = part(2);
    let attr = shortcode_parse_atts(part(3))?;
    let synth_cb;
    let callback = match registry.tags.get(&Key::from_bytes(tag.to_vec())) {
        Some(cb) => Some(cb),
        None if registry.has_static_plugin_tag(tag) => {
            synth_cb = Value::String([b"wprs_plugin_shortcode_".as_slice(), tag].concat());
            Some(&synth_cb)
        }
        None => None,
    };
    let last_group = m.iter().rposition(Option::is_some).unwrap_or(0);
    let content = (last_group >= 5).then(|| part(5));
    let Some(cb) = callback else {
        wprs_hooks::do_action(
            ctx,
            "doing_it_wrong_run",
            &[
                text(b"do_shortcode_tag"),
                Value::String(
                    [
                        b"Attempting to parse a shortcode without a valid callback: ".as_slice(),
                        tag,
                    ]
                    .concat(),
                ),
                text(b"4.3.0"),
            ],
        );
        return Ok(part(0).to_vec());
    };
    // Check callability before pre_do_shortcode_tag, matching shortcodes.php:403.
    let callable_probe = call(cb, &attr, content, tag);
    if callable_probe.is_none() {
        wprs_hooks::do_action(
            ctx,
            "doing_it_wrong_run",
            &[
                text(b"do_shortcode_tag"),
                Value::String(
                    [
                        b"Attempting to parse a shortcode without a valid callback: ".as_slice(),
                        tag,
                    ]
                    .concat(),
                ),
                text(b"4.3.0"),
            ],
        );
        return Ok(part(0).to_vec());
    }
    let mut captures = PhpArray::new();
    for i in 0..=last_group {
        captures.insert(Key::Int(i as i64), text(part(i)));
    }
    let args = [text(tag), Value::Array(attr), Value::Array(captures)];
    let pre = apply_filters(ctx, "pre_do_shortcode_tag", Value::Bool(false), &args);
    if pre != Value::Bool(false) {
        return callback_output(&pre);
    }
    let rendered = callable_probe.unwrap()?;
    let output = [part(1), &rendered, part(6)].concat();
    callback_output(&apply_filters(
        ctx,
        "do_shortcode_tag",
        text(&output),
        &args,
    ))
}

pub fn do_shortcode<C: FeedContext>(
    ctx: &mut C,
    input: &[u8],
    ignore_html: bool,
) -> Result<Vec<u8>, FeedError> {
    do_shortcode_inner(ctx, input, ignore_html, &mut None)
}
/// Host integration supplies the same request-owned state for every content
/// filter invocation, including query-loop posts and nested captions.
pub fn do_shortcode_with_state<C: FeedContext>(
    ctx: &mut C,
    input: &[u8],
    ignore_html: bool,
    state: &mut State,
) -> Result<Vec<u8>, FeedError> {
    do_shortcode_inner(ctx, input, ignore_html, &mut Some(state))
}
fn do_shortcode_inner<C: FeedContext>(
    ctx: &mut C,
    input: &[u8],
    ignore_html: bool,
    state: &mut Option<&mut State>,
) -> Result<Vec<u8>, FeedError> {
    if wprs_php::find_byte(input, b'[').is_none() {
        return Ok(input.to_vec());
    }
    let tags = match state.as_deref() {
        Some(s) => {
            let found = scan_shortcode_candidates(input);
            if found.is_empty() || !found.iter().any(|c| s.registry.exists(c)) {
                return Ok(input.to_vec());
            }
            s.registry
                .names()
                .into_iter()
                .filter(|t| found.contains(&t.as_slice()))
                .collect()
        }
        None => present(ctx, input)?,
    };
    if tags.is_empty() {
        return Ok(input.to_vec());
    }
    do_shortcode_tagged(&mut Live { ctx, state }, input, ignore_html, &tags)
}
pub fn strip_shortcodes<C: FeedContext>(ctx: &mut C, input: &[u8]) -> Result<Vec<u8>, FeedError> {
    if wprs_php::find_byte(input, b'[').is_none() {
        return Ok(input.to_vec());
    }
    let registered = wprs_formatting::texturize::TexturizeContext::shortcode_tags(ctx);
    if registered.is_empty() {
        return Ok(input.to_vec());
    }
    let mut names = PhpArray::new();
    for (i, name) in registered.iter().enumerate() {
        names.insert(Key::Int(i as i64), text(name));
    }
    let Value::Array(names) = apply_filters(
        ctx,
        "strip_shortcodes_tagnames",
        Value::Array(names),
        &[text(input)],
    ) else {
        return unsupported("non-array strip_shortcodes_tagnames filter result");
    };
    let names = names.iter().map(|(_, v)| bytes(v)).collect::<Vec<_>>();
    strip_shortcodes_tagged(input, &names)
}
fn class<C: FeedContext>(ctx: &mut C, input: &[u8]) -> Result<Vec<u8>, FeedError> {
    let s = pcre::preg_replace(br"/%[a-fA-F0-9]{2}/", b"", input, None)?.0;
    let s = pcre::preg_replace(br"/[^A-Za-z0-9_-]/", b"", &s, None)?.0;
    Ok(bytes(&apply_filters(
        ctx,
        "sanitize_html_class",
        text(&s),
        &[text(input), text(b"")],
    )))
}
/// wp-includes/media.php::img_caption_shortcode( $attr, $content = '' ).
pub fn img_caption_shortcode<C: FeedContext>(
    ctx: &mut C,
    attr: PhpArray,
    content: &[u8],
) -> Result<Vec<u8>, FeedError> {
    img_caption_shortcode_inner(ctx, attr, content, &mut None)
}
fn img_caption_shortcode_inner<C: FeedContext>(
    ctx: &mut C,
    mut attr: PhpArray,
    content: &[u8],
    state: &mut Option<&mut State>,
) -> Result<Vec<u8>, FeedError> {
    let mut content = content.to_vec();
    if !attr
        .get(&key("caption"))
        .is_some_and(|v| !matches!(v, Value::Null))
    {
        if let Some(g) = pcre::preg_match(
            br"#((?:<a [^>]+>\s*)?<img [^>]+>(?:\s*</a>)?)(.*)#is",
            &content,
        )? {
            attr.insert(key("caption"), text(&trim(group(&content, &g, 2))));
            content = group(&content, &g, 1).to_vec();
        }
    } else if attr
        .get(&key("caption"))
        .is_some_and(|v| bytes(v).contains(&b'<'))
    {
        return unsupported("caption attribute HTML: wp_kses post policy");
    }
    let output = apply_filters(
        ctx,
        "img_caption_shortcode",
        text(b""),
        &[Value::Array(attr.clone()), text(&content)],
    );
    if output.to_bool() {
        return callback_output(&output);
    }
    let mut defaults = PhpArray::new();
    for (k, v) in [
        ("id", b"".as_slice()),
        ("caption_id", b""),
        ("align", b"alignnone"),
        ("width", b""),
        ("caption", b""),
        ("class", b""),
    ] {
        defaults.insert(key(k), text(v));
    }
    let mut atts = shortcode_atts(ctx, defaults, &attr, "caption")?;
    let width = atts.get(&key("width")).map_or(0, Value::to_int);
    atts.insert(key("width"), Value::Int(width));
    let caption = atts.get(&key("caption")).cloned().unwrap_or(Value::Null);
    if width < 1 || !caption.to_bool() {
        return Ok(content);
    }
    let mut id = Vec::new();
    let mut caption_id = Vec::new();
    let mut describedby = Vec::new();
    let mut unique = Vec::new();
    if atts.get(&key("id")).is_some_and(Value::to_bool) {
        let value = class(ctx, &bytes(atts.get(&key("id")).unwrap()))?;
        atts.insert(key("id"), text(&value));
        unique = unique_id(ctx, state, &value)?;
        id = [b"id=\"".as_slice(), &esc_attr(ctx, &unique)?, b"\" "].concat();
    }
    let caption_value = if atts.get(&key("caption_id")).is_some_and(Value::to_bool) {
        let value = class(ctx, &bytes(atts.get(&key("caption_id")).unwrap()))?;
        atts.insert(key("caption_id"), text(&value));
        unique_id(ctx, state, &value)?
    } else if !unique.is_empty() {
        [b"caption-".as_slice(), &super::replace(&unique, b"_", b"-")].concat()
    } else {
        Vec::new()
    };
    if !caption_value.is_empty() && caption_value != b"0" {
        let escaped = esc_attr(ctx, &caption_value)?;
        caption_id = [b"id=\"".as_slice(), &escaped, b"\" "].concat();
        describedby = [b"aria-describedby=\"".as_slice(), &escaped, b"\" "].concat();
    }
    if ctx
        .hooks()
        .has("current_theme_supports-html5", None, None)
        .to_bool()
    {
        return unsupported("current_theme_supports-html5 callbacks");
    }
    match ctx.theme_supports_html5("caption") {
        Some(true) => {}
        Some(false) => return unsupported("captions without HTML5 caption support"),
        None => return unsupported("the theme's HTML5 caption support"),
    }
    let classes = trim(
        &[
            b"wp-caption ".as_slice(),
            &bytes(atts.get(&key("align")).unwrap()),
            b" ",
            &bytes(atts.get(&key("class")).unwrap()),
        ]
        .concat(),
    );
    let width = apply_filters(
        ctx,
        "img_caption_shortcode_width",
        Value::Int(width),
        &[Value::Array(atts.clone()), text(&content)],
    );
    let style = if width.to_bool() {
        format!("style=\"width: {}px\" ", width.to_int()).into_bytes()
    } else {
        Vec::new()
    };
    let content = do_shortcode_inner(ctx, &content, false, state)?;
    Ok([
        b"<figure ".as_slice(),
        &id,
        &describedby,
        &style,
        b"class=\"",
        &esc_attr(ctx, &classes)?,
        b"\">",
        &content,
        b"<figcaption ",
        &caption_id,
        b"class=\"wp-caption-text\">",
        &bytes(&caption),
        b"</figcaption></figure>",
    ]
    .concat())
}
/// wp_video_shortcode( $attr, $content ) for sources of a video type
/// outside wp-admin. YouTube and Vimeo sources and the post's attached
/// video refuse.
fn video_shortcode<C: FeedContext>(
    ctx: &mut C,
    attr: &PhpArray,
    content: Option<&[u8]>,
    state: &mut Option<&mut State>,
) -> Result<Option<Vec<u8>>, FeedError> {
    let post_id = current_post_id(ctx);
    let instance = match state {
        Some(state) => {
            state.video_instance += 1;
            state.video_instance
        }
        None => {
            ctx.feed_state().shortcodes.video_instance += 1;
            ctx.feed_state().shortcodes.video_instance
        }
    };
    refuse_hooks(ctx, &["wp_video_extensions", "mime_types"])?;
    let override_val = apply_filters(
        ctx,
        "wp_video_shortcode_override",
        text(b""),
        &[
            Value::Array(attr.clone()),
            text(content.unwrap_or(b"")),
            Value::Int(instance),
        ],
    );
    if !matches!(&override_val, Value::String(s) if s.is_empty()) {
        return Ok(Some(callback_output(&override_val)?));
    }
    let types = ["mp4", "m4v", "webm", "ogv", "flv"];
    let mut defaults = PhpArray::new();
    for (name, value) in [
        ("src", text(b"")),
        ("poster", text(b"")),
        ("loop", text(b"")),
        ("autoplay", text(b"")),
        ("muted", text(b"false")),
        ("preload", text(b"metadata")),
        ("width", Value::Int(640)),
        ("height", Value::Int(360)),
        ("class", text(b"wp-video-shortcode")),
    ] {
        defaults.insert(key(name), value);
    }
    for ext in types {
        defaults.insert(key(ext), text(b""));
    }
    let mut atts = shortcode_atts(ctx, defaults, attr, "video")?;
    if ctx.is_admin() {
        // Shrink the video so it isn't huge in the admin.
        let numeric = |v: Option<&Value>| match v {
            Some(Value::Int(n)) => Some(*n as f64),
            Some(Value::String(s)) => std::str::from_utf8(s)
                .ok()
                .and_then(|t| t.trim().parse::<f64>().ok()),
            _ => None,
        };
        let (Some(width), Some(height)) = (
            numeric(atts.get(&key("width"))),
            numeric(atts.get(&key("height"))),
        ) else {
            return unsupported("non-numeric video sizes in wp-admin");
        };
        if width > 640.0 {
            let shrunk = (height * 640.0 / width).round();
            atts.insert(key("height"), Value::Float(shrunk));
            atts.insert(key("width"), Value::Int(640));
        }
    }
    // global $content_width: no bundled block theme sets it.
    let get = |name: &str| atts.get(&key(name)).cloned().unwrap_or(Value::Null);
    let mut sources: Vec<&str> = types.to_vec();
    let src = get("src");
    let primary = if src.to_bool() {
        let src = bytes(&src);
        let lower = src.to_ascii_lowercase();
        if lower.starts_with(b"http://") || lower.starts_with(b"https://") {
            let rest = &lower[lower.iter().position(|b| *b == b':').unwrap_or(0) + 3..];
            if rest.starts_with(b"www.youtube.com/watch")
                || rest.starts_with(b"youtube.com/watch")
                || rest.starts_with(b"youtu.be/")
                || rest.windows(9).any(|w| w == b"vimeo.com")
            {
                return unsupported("video shortcode YouTube and Vimeo sources");
            }
        }
        if !media_type_matches(&src, &types) {
            return embedded_link(ctx, b"wp-embedded-video", &src).map(Some);
        }
        true
    } else {
        typed_source(&get, &types)
    };
    if src.to_bool() {
        sources.insert(0, "src");
    } else if !primary {
        let Some(url) = attached_media(ctx, post_id, "video")? else {
            return Ok(None);
        };
        atts.insert(key("src"), Value::String(url));
        sources.insert(0, "src");
    }
    let library = apply_filters(
        ctx,
        "wp_video_shortcode_library",
        text(b"mediaelement"),
        &[],
    );
    let library_bytes = bytes(&library);
    if library_bytes == b"mediaelement" {
        ctx.enqueue_mediaelement(true)?;
    }
    let class_in = atts.get(&key("class")).cloned().unwrap_or(Value::Null);
    let class_out = apply_filters(
        ctx,
        "wp_video_shortcode_class",
        class_in,
        &[Value::Array(atts.clone())],
    );
    atts.insert(key("class"), class_out);
    let get = |name: &str| atts.get(&key(name)).cloned().unwrap_or(Value::Null);
    let mut attrs: Vec<Vec<u8>> = Vec::new();
    let class = bytes(&get("class"));
    if !php_empty(&class) {
        attrs.push(attribute(ctx, "class", &class)?);
    }
    let id = format!("video-{post_id}-{instance}");
    attrs.push(attribute(ctx, "id", id.as_bytes())?);
    let width = get("width").to_int().abs();
    let height = get("height").to_int().abs();
    for (name, value) in [("width", width), ("height", height)] {
        if value != 0 {
            attrs.push(attribute(ctx, name, value.to_string().as_bytes())?);
        }
    }
    let poster = esc_url(ctx, &bytes(&get("poster")))?;
    if !php_empty(&poster) {
        attrs.push(attribute(ctx, "poster", &poster)?);
    }
    boolean_attributes(ctx, &get, &mut attrs)?;
    let mut html = [
        b"<video ".as_slice(),
        &attrs.join(&b' '),
        b" controls=\"controls\">",
    ]
    .concat();
    let fileurl = source_tags(ctx, &get, &sources, instance, &mut html)?;
    if let Some(content) = content.filter(|c| !php_empty(c)) {
        let content = if content.contains(&b'\n') {
            super::replace(
                &super::replace(&super::replace(content, b"\r\n", b""), b"\n", b""),
                b"\t",
                b"",
            )
        } else {
            content.to_vec()
        };
        html.extend(php_trim(&content));
    }
    if library_bytes == b"mediaelement" {
        html.extend(fallback_link(ctx, &fileurl)?);
    }
    html.extend(b"</video>");
    let width_rule = if get("width").to_bool() {
        format!("width: {}px;", get("width").to_int())
    } else {
        String::new()
    };
    let output = [
        format!("<div style=\"{width_rule}\" class=\"wp-video\">").as_bytes(),
        &html,
        b"</div>",
    ]
    .concat();
    let filtered = apply_filters(
        ctx,
        "wp_video_shortcode",
        text(&output),
        &[
            Value::Array(atts.clone()),
            Value::Null,
            Value::Int(post_id),
            library,
        ],
    );
    Ok(Some(callback_output(&filtered)?))
}

fn current_post_id<C: FeedContext>(ctx: &mut C) -> i64 {
    ctx.feed_state()
        .post
        .as_ref()
        .map_or(0, |p| Value::String(field(p, "ID")).to_int())
}

fn refuse_hooks<C: FeedContext>(ctx: &mut C, hooks: &[&str]) -> Result<(), FeedError> {
    for hook in hooks {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return unsupported(format!("{hook} callbacks"));
        }
    }
    Ok(())
}

/// PHP empty() of a string.
fn php_empty(value: &[u8]) -> bool {
    value.is_empty() || value == b"0"
}

fn php_trim(value: &[u8]) -> &[u8] {
    let ws = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = value.iter().position(|b| !ws(b)).unwrap_or(value.len());
    let end = value.iter().rposition(|b| !ws(b)).map_or(start, |e| e + 1);
    &value[start..end]
}

/// wp_check_filetype( $url, wp_get_mime_types() ).
fn filetype(value: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    wprs_media::mime::check_filetype(value, wprs_media::mime::MIME_TYPES)
}

/// in_array( strtolower( $type['ext'] ), $default_types, true ).
fn media_type_matches(src: &[u8], types: &[&str]) -> bool {
    filetype(src).is_some_and(|(e, _)| {
        let e = e.to_ascii_lowercase();
        types.iter().any(|t| t.as_bytes() == e)
    })
}

/// A per-type attribute whose file has that type makes it primary.
fn typed_source(get: &dyn Fn(&str) -> Value, types: &[&str]) -> bool {
    let mut primary = false;
    for ext in types {
        let value = get(ext);
        if value.to_bool()
            && filetype(&bytes(&value))
                .is_some_and(|(e, _)| e.to_ascii_lowercase() == ext.as_bytes())
        {
            primary = true;
        }
    }
    primary
}

/// The `<a class="wp-embedded-…">` link for a source of another type.
fn embedded_link<C: FeedContext>(
    ctx: &mut C,
    class: &[u8],
    src: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let href = esc_url(ctx, src)?;
    let label = match wprs_formatting::escaping::esc_html(ctx, src) {
        Ok(v) => bytes(&v),
        Err(e) => return unsupported(e.to_string()),
    };
    Ok([
        b"<a class=\"".as_slice(),
        class,
        b"\" href=\"",
        &href,
        b"\">",
        &label,
        b"</a>",
    ]
    .concat())
}

/// get_attached_media( $type, $post_id ) and wp_get_attachment_url() of
/// the first: None is null output. Several candidates (ordered only by
/// menu_order) refuse.
fn attached_media<C: FeedContext>(
    ctx: &mut C,
    post_id: i64,
    kind: &str,
) -> Result<Option<Vec<u8>>, FeedError> {
    if post_id == 0 {
        return Ok(None);
    }
    let prefix = ctx.table_prefix();
    let rows = ctx.query_rows(&format!("SELECT ID FROM {prefix}posts WHERE post_parent = {post_id} AND post_type = 'attachment' AND post_status NOT IN ('trash', 'auto-draft') AND post_mime_type LIKE '{kind}/%' ORDER BY menu_order ASC"))?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] => {
            let id = Value::String(field(row, "ID")).to_int();
            Ok(ctx.attachment_url(id)?.filter(|url| !php_empty(url)))
        }
        _ => unsupported(format!("{kind} shortcode with several attached files")),
    }
}

/// `name="esc_attr( value )"`.
fn attribute<C: FeedContext>(ctx: &mut C, name: &str, value: &[u8]) -> Result<Vec<u8>, FeedError> {
    Ok([name.as_bytes(), b"=\"", &esc_attr(ctx, value)?, b"\""].concat())
}

/// loop, autoplay and muted (wp_validate_boolean) and an allowed preload.
fn boolean_attributes<C: FeedContext>(
    ctx: &mut C,
    get: &dyn Fn(&str) -> Value,
    attrs: &mut Vec<Vec<u8>>,
) -> Result<(), FeedError> {
    let validate = |value: &Value| match value {
        Value::String(s) if s.eq_ignore_ascii_case(b"false") => false,
        other => other.to_bool(),
    };
    for name in ["loop", "autoplay", "muted"] {
        if validate(&get(name)) {
            attrs.push(name.as_bytes().to_vec());
        }
    }
    let preload = get("preload");
    if preload.to_bool() {
        let preload = bytes(&preload);
        if matches!(preload.as_slice(), b"none" | b"metadata" | b"auto") {
            attrs.push(attribute(ctx, "preload", &preload)?);
        }
    }
    Ok(())
}

/// The `<source>` tags; returns the first source as the fallback URL.
fn source_tags<C: FeedContext>(
    ctx: &mut C,
    get: &dyn Fn(&str) -> Value,
    sources: &[&str],
    instance: i64,
    html: &mut Vec<u8>,
) -> Result<Vec<u8>, FeedError> {
    let mut fileurl = Vec::new();
    for fallback in sources {
        let value = get(fallback);
        if !value.to_bool() {
            continue;
        }
        let value = bytes(&value);
        if php_empty(&fileurl) {
            fileurl = value.clone();
        }
        let mime = filetype(&value).map_or("", |(_, t)| t);
        let url = match wprs_formatting::query_arg::add_query_arg(
            ctx,
            &[(b"_".to_vec(), Value::Int(instance))],
            &value,
        ) {
            Ok(url) => url,
            Err(e) => return unsupported(e.to_string()),
        };
        let url = esc_url(ctx, &url)?;
        html.extend(b"<source type=\"");
        html.extend(mime.as_bytes());
        html.extend(b"\" src=\"");
        html.extend(&url);
        html.extend(b"\" />");
    }
    Ok(fileurl)
}

/// wp-includes/media.php::wp_mediaelement_fallback( $url ).
pub fn wp_mediaelement_fallback<C: FeedContext>(
    ctx: &mut C,
    url: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let escaped = esc_url(ctx, url)?;
    let html = [
        b"<a href=\"".as_slice(),
        &escaped,
        b"\">",
        &escaped,
        b"</a>",
    ]
    .concat();
    let out = apply_filters(ctx, "wp_mediaelement_fallback", text(&html), &[text(url)]);
    callback_output(&out)
}

/// wp_mediaelement_fallback( $url ).
fn fallback_link<C: FeedContext>(ctx: &mut C, url: &[u8]) -> Result<Vec<u8>, FeedError> {
    wp_mediaelement_fallback(ctx, url)
}

/// wp_video_shortcode( $attr ) outside do_shortcode (prepend_attachment).
pub fn wp_video_shortcode<C: FeedContext>(
    ctx: &mut C,
    attr: &PhpArray,
) -> Result<Option<Vec<u8>>, FeedError> {
    video_shortcode(ctx, attr, None, &mut None)
}

/// wp_audio_shortcode( $attr ) outside do_shortcode (prepend_attachment).
pub fn wp_audio_shortcode<C: FeedContext>(
    ctx: &mut C,
    attr: &PhpArray,
) -> Result<Option<Vec<u8>>, FeedError> {
    audio_shortcode(ctx, attr, None, &mut None)
}

/// wp_audio_shortcode( $attr, $content ). A source of an audio type, or the
/// post's one attached audio file, renders the mediaelement markup and
/// enqueues its assets through the host.
fn audio_shortcode<C: FeedContext>(
    ctx: &mut C,
    attr: &PhpArray,
    _content: Option<&[u8]>,
    state: &mut Option<&mut State>,
) -> Result<Option<Vec<u8>>, FeedError> {
    let post_id = current_post_id(ctx);
    let instance = match state {
        Some(state) => {
            state.audio_instance += 1;
            state.audio_instance
        }
        None => {
            ctx.feed_state().shortcodes.audio_instance += 1;
            ctx.feed_state().shortcodes.audio_instance
        }
    };
    refuse_hooks(ctx, &["wp_audio_extensions", "mime_types"])?;
    let override_val = apply_filters(
        ctx,
        "wp_audio_shortcode_override",
        text(b""),
        &[
            Value::Array(attr.clone()),
            text(_content.unwrap_or(b"")),
            Value::Int(instance),
        ],
    );
    if !matches!(&override_val, Value::String(s) if s.is_empty()) {
        return Ok(Some(callback_output(&override_val)?));
    }
    let types = ["mp3", "ogg", "flac", "m4a", "wav"];
    let mut defaults = PhpArray::new();
    for (name, value) in [
        ("src", ""),
        ("loop", ""),
        ("autoplay", ""),
        ("muted", "false"),
        ("preload", "none"),
        ("class", "wp-audio-shortcode"),
        ("style", "width: 100%;"),
    ] {
        defaults.insert(key(name), text(value.as_bytes()));
    }
    for ext in types {
        defaults.insert(key(ext), text(b""));
    }
    let atts = shortcode_atts(ctx, defaults, attr, "audio")?;
    let get = |name: &str| atts.get(&key(name)).cloned().unwrap_or(Value::Null);
    let mut sources: Vec<&str> = types.to_vec();
    let src = get("src");
    let primary = if src.to_bool() {
        let src = bytes(&src);
        if !media_type_matches(&src, &types) {
            return embedded_link(ctx, b"wp-embedded-audio", &src).map(Some);
        }
        true
    } else {
        typed_source(&get, &types)
    };
    let mut atts = atts;
    if src.to_bool() {
        sources.insert(0, "src");
    } else if !primary {
        let Some(url) = attached_media(ctx, post_id, "audio")? else {
            return Ok(None);
        };
        atts.insert(key("src"), Value::String(url));
        sources.insert(0, "src");
    }
    let library = apply_filters(
        ctx,
        "wp_audio_shortcode_library",
        text(b"mediaelement"),
        &[],
    );
    let library_bytes = bytes(&library);
    // 'mediaelement' === $library && did_action( 'init' ).
    if library_bytes == b"mediaelement" {
        ctx.enqueue_mediaelement(false)?;
    }
    let class_in = atts.get(&key("class")).cloned().unwrap_or(Value::Null);
    let class_out = apply_filters(
        ctx,
        "wp_audio_shortcode_class",
        class_in,
        &[Value::Array(atts.clone())],
    );
    atts.insert(key("class"), class_out);
    let get = |name: &str| atts.get(&key(name)).cloned().unwrap_or(Value::Null);
    let mut attrs: Vec<Vec<u8>> = Vec::new();
    let class = bytes(&get("class"));
    if !php_empty(&class) {
        attrs.push(attribute(ctx, "class", &class)?);
    }
    let id = format!("audio-{post_id}-{instance}");
    attrs.push(attribute(ctx, "id", id.as_bytes())?);
    boolean_attributes(ctx, &get, &mut attrs)?;
    attrs.push(attribute(ctx, "style", &bytes(&get("style")))?);
    let mut html = [
        b"<audio ".as_slice(),
        &attrs.join(&b' '),
        b" controls=\"controls\">",
    ]
    .concat();
    let fileurl = source_tags(ctx, &get, &sources, instance, &mut html)?;
    if library_bytes == b"mediaelement" {
        html.extend(fallback_link(ctx, &fileurl)?);
    }
    html.extend(b"</audio>");
    let filtered = apply_filters(
        ctx,
        "wp_audio_shortcode",
        text(&html),
        &[
            Value::Array(atts.clone()),
            Value::Null,
            Value::Int(post_id),
            library,
        ],
    );
    Ok(Some(callback_output(&filtered)?))
}

fn unique_id<C: FeedContext>(
    ctx: &mut C,
    state: &mut Option<&mut State>,
    prefix: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let prefixed_ids = match state.as_deref_mut() {
        Some(state) => &mut state.prefixed_ids,
        None => &mut ctx.feed_state().shortcodes.prefixed_ids,
    };
    let count = prefixed_ids.entry(prefix.to_vec()).or_default();
    *count += 1;
    if *count == 1 {
        Ok(prefix.to_vec())
    } else {
        Ok([prefix, b"-", count.to_string().as_bytes()].concat())
    }
}

fn callback_output(value: &Value) -> Result<Vec<u8>, FeedError> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Int(n) => Ok(n.to_string().into_bytes()),
        Value::Bool(true) => Ok(b"1".to_vec()),
        Value::Bool(false) | Value::Null => Ok(Vec::new()),
        _ => unsupported("shortcode callback output requiring PHP string coercion"),
    }
}
