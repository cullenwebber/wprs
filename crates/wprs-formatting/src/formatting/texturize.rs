//! formatting.php::wptexturize, wptexturize_primes, _wptexturize_pushpop_element,
//! wp_spaces_regexp and the split/shortcode regex builders, with the pinned
//! English translations. `$wp_cockneyreplace` overrides are not ported.
use std::borrow::Cow;
use std::sync::{Arc, LazyLock};
use wprs_hooks::{HookContext, apply_filters};
use wprs_php::pcre::{self, PcreError, SplitFlags};
use wprs_php::{PhpArray, Value};

#[derive(Debug, Clone)]
enum Spaces {
    Default,
    Custom(Arc<[u8]>),
}

impl Spaces {
    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Default => DEFAULT_SPACES,
            Self::Custom(s) => s,
        }
    }

    fn is_default(&self) -> bool {
        matches!(self, Self::Default)
    }
}

/// Locale-specific quote/dash/cockney overrides for `wptexturize()`.
#[derive(Debug, Clone)]
pub struct TexturizeLocale {
    pub opening_quote: Vec<u8>,
    pub closing_quote: Vec<u8>,
    pub apos: Vec<u8>,
    pub prime: Vec<u8>,
    pub double_prime: Vec<u8>,
    pub opening_single_quote: Vec<u8>,
    pub closing_single_quote: Vec<u8>,
    pub en_dash: Vec<u8>,
    pub em_dash: Vec<u8>,
    pub cockney: Vec<(Vec<u8>, Vec<u8>)>,
}

/// PHP's per-request statics: the run_wptexturize decision and the
/// wp_spaces_regexp value are computed on first use.
#[derive(Debug, Default, Clone)]
pub struct TexturizeState {
    run: Option<bool>,
    spaces: Option<Spaces>,
    /// Cached localized quote/dash table (`Some(None)` = English defaults).
    pub locale: Option<Option<Arc<TexturizeLocale>>>,
}

pub trait TexturizeContext: HookContext {
    fn texturize_state(&mut self) -> &mut TexturizeState;
    /// `array_keys($shortcode_tags)` in registration order.
    fn shortcode_tags(&self) -> Vec<Vec<u8>>;
    /// O(1) membership probe for a candidate shortcode tag name.
    fn has_shortcode_tag(&self, tag: &[u8]) -> bool {
        self.shortcode_tags().iter().any(|t| t.as_slice() == tag)
    }
    /// Optional localized `wptexturize` tokens (`None` uses English defaults).
    fn texturize_locale(&mut self) -> Option<Arc<TexturizeLocale>> {
        None
    }
}

/// The core shortcodes registered on a default site, in order.
pub const CORE_SHORTCODES: &[&str] = &[
    "wp_caption",
    "caption",
    "gallery",
    "playlist",
    "audio",
    "video",
    "embed",
];

const OPEN_Q: &[u8] = b"<!--oq-->";
const OPEN_SQ: &[u8] = b"<!--osq-->";
const APOS_FLAG: &[u8] = b"<!--apos-->";
const APOS: &[u8] = b"&#8217;";
const PRIME: &[u8] = b"&#8242;";
const DOUBLE_PRIME: &[u8] = b"&#8243;";
const OPENING_QUOTE: &[u8] = b"&#8220;";
const CLOSING_QUOTE: &[u8] = b"&#8221;";
const OPENING_SINGLE: &[u8] = b"&#8216;";
const CLOSING_SINGLE: &[u8] = b"&#8217;";
const EN_DASH: &[u8] = b"&#8211;";
const EM_DASH: &[u8] = b"&#8212;";
const NO_TEXTURIZE_TAGS: &[&str] = &["pre", "code", "kbd", "style", "script", "tt"];
const NO_TEXTURIZE_SHORTCODES: &[&str] = &["code"];
const COCKNEY: &[&str] = &[
    "'tain't", "'twere", "'twas", "'tis", "'twill", "'til", "'bout", "'nuff", "'round", "'cause",
    "'em",
];
const COCKNEY_REPLACE: &[&str] = &[
    "&#8217;tain&#8217;t",
    "&#8217;twere",
    "&#8217;twas",
    "&#8217;tis",
    "&#8217;twill",
    "&#8217;til",
    "&#8217;bout",
    "&#8217;nuff",
    "&#8217;round",
    "&#8217;cause",
    "&#8217;em",
];
const PRIME_FLAG: &[u8] = b"<!--wp-prime-or-quote-->";
const PRIME_FLAG_DOTTED: &[u8] = b"<!--wp-prime-or-quote-->.";
const PRIME_FLAG_AFTER_DIGIT: &[u8] = b"/(?<=\\d)<!--wp-prime-or-quote-->/";
const PRIME_FLAG_NO_DIGIT: &[u8] = b"/(?<!\\d)<!--wp-prime-or-quote-->/";
pub(crate) const DEFAULT_SPACES: &[u8] = b"[\\r\\n\\t ]|\\xC2\\xA0|&nbsp;";

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn spaces_cached<C: TexturizeContext>(ctx: &mut C) -> Spaces {
    if let Some(spaces) = ctx.texturize_state().spaces.clone() {
        return spaces;
    }
    if !ctx.hooks().observes_filter("wp_spaces_regexp") {
        ctx.hooks().record_unobserved_filter("wp_spaces_regexp");
        ctx.texturize_state().spaces = Some(Spaces::Default);
        return Spaces::Default;
    }
    let value = apply_filters(
        ctx,
        "wp_spaces_regexp",
        Value::String(DEFAULT_SPACES.to_vec()),
        &[],
    );
    let spaces = match value {
        Value::String(s) => s,
        _ => Vec::new(),
    };
    if spaces == DEFAULT_SPACES {
        ctx.texturize_state().spaces = Some(Spaces::Default);
        return Spaces::Default;
    }
    let arc: Arc<[u8]> = Arc::from(spaces);
    if !arc.is_empty() && &*arc != b"0" {
        ctx.texturize_state().spaces = Some(Spaces::Custom(Arc::clone(&arc)));
    }
    Spaces::Custom(arc)
}

/// formatting.php::wp_spaces_regexp.
pub fn spaces_regexp<C: TexturizeContext>(ctx: &mut C) -> Vec<u8> {
    spaces_cached(ctx).as_bytes().to_vec()
}

enum Exclusions {
    Default(&'static [&'static str]),
    Filtered(Vec<Vec<u8>>),
}

impl Exclusions {
    fn contains(&self, tag: &[u8]) -> bool {
        match self {
            Self::Default(tags) => tags.iter().any(|value| value.as_bytes() == tag),
            Self::Filtered(tags) => tags.iter().any(|value| value == tag),
        }
    }
}

fn str_list<C: HookContext>(ctx: &mut C, hook: &str, defaults: &'static [&str]) -> Exclusions {
    if !ctx.hooks().observes_filter(hook) {
        ctx.hooks().record_unobserved_filter(hook);
        return Exclusions::Default(defaults);
    }
    let mut list = PhpArray::new();
    for (i, d) in defaults.iter().enumerate() {
        list.insert(
            wprs_php::Key::Int(i as i64),
            Value::String(d.as_bytes().to_vec()),
        );
    }
    Exclusions::Filtered(match apply_filters(ctx, hook, Value::Array(list), &[]) {
        Value::Array(list) => list
            .iter()
            .filter_map(|(_, v)| match v {
                Value::String(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    })
}

fn replace_str(text: Vec<u8>, from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return text;
    }
    let Some(first) = wprs_php::find_bytes(&text, from) else {
        return text;
    };
    let mut out = Vec::with_capacity(text.len());
    out.extend_from_slice(&text[..first]);
    out.extend_from_slice(to);
    let mut i = first + from.len();
    while let Some(off) = wprs_php::find_bytes(&text[i..], from) {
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

type Replacement = (Vec<u8>, Vec<u8>);

struct PrimePatterns {
    quote_pattern: Vec<u8>,
    prime_pattern: Vec<u8>,
}

struct Patterns {
    apos: Vec<Replacement>,
    quote: Vec<Replacement>,
    dash: Vec<Replacement>,
    apos_prime: PrimePatterns,
    quote_prime: PrimePatterns,
}

static DEFAULT_PATTERNS: LazyLock<Patterns> = LazyLock::new(|| patterns(DEFAULT_SPACES, None));

fn prime_patterns(sp: &[u8], needle: &[u8]) -> PrimePatterns {
    PrimePatterns {
        quote_pattern: cat(&[b"/", needle, b"(?=\\Z|[.,:;!?)}\\-\\]]|&gt;|", sp, b")/"]),
        prime_pattern: cat(&[b"/(?<=\\d)", needle, b"/"]),
    }
}

fn patterns(sp: &[u8], locale: Option<&TexturizeLocale>) -> Patterns {
    let opening_quote = locale.map_or(OPENING_QUOTE, |l| l.opening_quote.as_slice());
    let closing_quote = locale.map_or(CLOSING_QUOTE, |l| l.closing_quote.as_slice());
    let apos_tok = locale.map_or(APOS, |l| l.apos.as_slice());
    let opening_single = locale.map_or(OPENING_SINGLE, |l| l.opening_single_quote.as_slice());
    let closing_single = locale.map_or(CLOSING_SINGLE, |l| l.closing_single_quote.as_slice());
    let en_dash = locale.map_or(EN_DASH, |l| l.en_dash.as_slice());
    let em_dash = locale.map_or(EM_DASH, |l| l.em_dash.as_slice());

    let mut apos = Vec::with_capacity(6);
    if apos_tok != b"'" || closing_single != b"'" {
        apos.push((
            cat(&[b"/'(\\d\\d)'(?=\\Z|[.,:;!?)}\\-\\]]|&gt;|", sp, b")/"]),
            cat(&[APOS_FLAG, b"$1", closing_single]),
        ));
    }
    if apos_tok != b"'" || closing_quote != b"\"" {
        apos.push((
            cat(&[b"/'(\\d\\d)\"(?=\\Z|[.,:;!?)}\\-\\]]|&gt;|", sp, b")/"]),
            cat(&[APOS_FLAG, b"$1", closing_quote]),
        ));
    }
    if apos_tok != b"'" {
        apos.push((
            b"/'(?=\\d\\d(?:\\Z|(?![%\\d]|[.,]\\d)))/".to_vec(),
            APOS_FLAG.to_vec(),
        ));
    }
    if opening_single != b"'" && closing_single != b"'" {
        apos.push((
            cat(&[b"/(?<=\\A|", sp, b")'(\\d[.,\\d]*)'/"]),
            cat(&[OPEN_SQ, b"$1", closing_single]),
        ));
    }
    if opening_single != b"'" {
        apos.push((
            cat(&[b"/(?<=\\A|[([{\"\\-]|&lt;|", sp, b")'/"]),
            OPEN_SQ.to_vec(),
        ));
    }
    if apos_tok != b"'" {
        apos.push((
            cat(&[
                b"/(?<!",
                sp,
                b")'(?!\\Z|[.,:;!?\"'(){}[\\]\\-]|&[lg]t;|",
                sp,
                b")/",
            ]),
            APOS_FLAG.to_vec(),
        ));
    }

    let mut quote = Vec::with_capacity(2);
    if opening_quote != b"\"" && closing_quote != b"\"" {
        quote.push((
            cat(&[b"/(?<=\\A|", sp, b")\"(\\d[.,\\d]*)\"/"]),
            cat(&[OPEN_Q, b"$1", closing_quote]),
        ));
    }
    if opening_quote != b"\"" {
        quote.push((
            cat(&[b"/(?<=\\A|[([{\\-]|&lt;|", sp, b")\"(?!", sp, b")/"]),
            OPEN_Q.to_vec(),
        ));
    }

    let dash = vec![
        (b"/---/".to_vec(), em_dash.to_vec()),
        (
            cat(&[b"/(?<=^|", sp, b")--(?=$|", sp, b")/"]),
            em_dash.to_vec(),
        ),
        (b"/(?<!xn)--/".to_vec(), en_dash.to_vec()),
        (
            cat(&[b"/(?<=^|", sp, b")-(?=$|", sp, b")/"]),
            en_dash.to_vec(),
        ),
    ];
    Patterns {
        apos,
        quote,
        dash,
        apos_prime: prime_patterns(sp, b"'"),
        quote_prime: prime_patterns(sp, b"\""),
    }
}

#[inline]
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    wprs_php::find_bytes(haystack, needle)
}

/// Zero-copy equivalent of `preg_split(&*HTML_SPLIT, text, SplitFlags { no_empty: true, delim_capture: true, limit: None })`.
struct HtmlSplitIter<'a> {
    text: &'a [u8],
    pos: usize,
}

impl<'a> Iterator for HtmlSplitIter<'a> {
    type Item = (usize, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.text.len() {
            return None;
        }
        let start = self.pos;
        let rem = &self.text[start..];
        let end = if rem[0] == b'<' {
            if rem.starts_with(b"<!--") {
                match find_subslice(&rem[2..], b"-->") {
                    Some(rel) => 2 + rel + 3,
                    None => rem.len(),
                }
            } else {
                match wprs_php::find_byte(&rem[1..], b'>') {
                    Some(rel) => 1 + rel + 1,
                    None => rem.len(),
                }
            }
        } else {
            wprs_php::find_byte(rem, b'<').unwrap_or(rem.len())
        };
        self.pos += end;
        Some((start, &rem[..end]))
    }
}

/// Equivalent to `preg_replace('/&(?!#(?:\d+|x[a-f0-9]+);|[a-z1-4]{1,8};)/i', '&#038;', $s)`.
fn replace_amp(s: &[u8]) -> Cow<'_, [u8]> {
    let Some(mut i) = wprs_php::find_byte(s, b'&') else {
        return Cow::Borrowed(s);
    };
    let mut out: Option<Vec<u8>> = None;
    let mut last = 0;
    loop {
        let rest = &s[i + 1..];
        let is_entity = if rest.first() == Some(&b'#') {
            let after = &rest[1..];
            if matches!(after.first(), Some(b'x' | b'X')) {
                let n = after[1..]
                    .iter()
                    .take_while(|b| b.is_ascii_hexdigit())
                    .count();
                n >= 1 && after.get(1 + n) == Some(&b';')
            } else {
                let n = after.iter().take_while(|b| b.is_ascii_digit()).count();
                n >= 1 && after.get(n) == Some(&b';')
            }
        } else {
            let n = rest
                .iter()
                .take(8)
                .take_while(|&&b| b.is_ascii_alphabetic() || matches!(b, b'1'..=b'4'))
                .count();
            n >= 1 && rest.get(n) == Some(&b';')
        };
        if !is_entity {
            let buf = out.get_or_insert_with(|| Vec::with_capacity(s.len() + 8));
            buf.extend_from_slice(&s[last..i]);
            buf.extend_from_slice(b"&#038;");
            last = i + 1;
        }
        match wprs_php::find_byte(&s[i + 1..], b'&') {
            Some(rel) => i = i + 1 + rel,
            None => break,
        }
    }
    match out {
        Some(mut buf) => {
            buf.extend_from_slice(&s[last..]);
            Cow::Owned(buf)
        }
        None => Cow::Borrowed(s),
    }
}

fn has_digit_x_digit(s: &[u8]) -> bool {
    if s.len() < 3 {
        return false;
    }
    for i in 1..s.len() - 1 {
        if s[i] == b'x' && s[i - 1].is_ascii_digit() && s[i + 1].is_ascii_digit() {
            return true;
        }
    }
    false
}

fn is_default_space_before(s: &[u8], i: usize) -> bool {
    i == 0
        || matches!(s[i - 1], b'\r' | b'\n' | b'\t' | b' ')
        || (i >= 2 && s[i - 2] == 0xC2 && s[i - 1] == 0xA0)
        || (i >= 6 && &s[i - 6..i] == b"&nbsp;")
}

fn is_default_space_after(s: &[u8], i: usize) -> bool {
    i == s.len()
        || matches!(s[i], b'\r' | b'\n' | b'\t' | b' ')
        || (i + 2 <= s.len() && s[i] == 0xC2 && s[i + 1] == 0xA0)
        || (i + 6 <= s.len() && &s[i..i + 6] == b"&nbsp;")
}

fn may_match_dash(s: &[u8], is_default_spaces: bool) -> bool {
    if !is_default_spaces {
        return true;
    }
    for (i, &b) in s.iter().enumerate() {
        if b == b'-'
            && (s.get(i + 1) == Some(&b'-')
                || (is_default_space_before(s, i) && is_default_space_after(s, i + 1)))
        {
            return true;
        }
    }
    false
}

fn texturize_text_chunk<'a>(
    chunk: &'a [u8],
    patterns: &Patterns,
    is_default_spaces: bool,
    locale: Option<&TexturizeLocale>,
) -> Result<Cow<'a, [u8]>, PcreError> {
    let mut has_dot = false;
    let mut has_backtick = false;
    let mut has_apos = false;
    let mut has_quote = false;
    let mut has_dash = false;
    let mut has_lparen = false;
    let mut has_x = false;
    let mut has_amp = false;
    for &b in chunk {
        match b {
            b'.' => has_dot = true,
            b'`' => has_backtick = true,
            b'\'' => has_apos = true,
            b'"' => has_quote = true,
            b'-' => has_dash = true,
            b'(' => has_lparen = true,
            b'x' => has_x = true,
            b'&' => has_amp = true,
            _ => {}
        }
    }
    let needs_ellipsis = has_dot && contains(chunk, b"...");
    let needs_backticks = has_backtick && contains(chunk, b"``");
    let needs_tm = has_lparen && contains(chunk, b" (tm)");
    let needs_dash = has_dash && may_match_dash(chunk, is_default_spaces);
    let needs_mult = has_x && has_digit_x_digit(chunk);
    let needs_custom_cockney = locale.is_some_and(|l| {
        l.cockney
            .iter()
            .any(|(from, _)| !from.is_empty() && contains(chunk, from))
    });
    if !needs_ellipsis
        && !needs_backticks
        && !has_apos
        && !needs_tm
        && !has_quote
        && !needs_dash
        && !needs_mult
        && !needs_custom_cockney
    {
        return Ok(if has_amp {
            replace_amp(chunk)
        } else {
            Cow::Borrowed(chunk)
        });
    }
    let opening_quote = locale.map_or(OPENING_QUOTE, |l| l.opening_quote.as_slice());
    let closing_quote = locale.map_or(CLOSING_QUOTE, |l| l.closing_quote.as_slice());
    let apos_tok = locale.map_or(APOS, |l| l.apos.as_slice());
    let prime_tok = locale.map_or(PRIME, |l| l.prime.as_slice());
    let double_prime_tok = locale.map_or(DOUBLE_PRIME, |l| l.double_prime.as_slice());
    let opening_single = locale.map_or(OPENING_SINGLE, |l| l.opening_single_quote.as_slice());
    let closing_single = locale.map_or(CLOSING_SINGLE, |l| l.closing_single_quote.as_slice());

    let mut text = chunk.to_vec();
    if needs_ellipsis {
        text = replace_str(text, b"...", b"&#8230;");
    }
    if needs_backticks {
        text = replace_str(text, b"``", opening_quote);
    }
    if has_apos {
        text = replace_str(text, b"''", closing_quote);
    }
    if needs_tm {
        text = replace_str(text, b" (tm)", b" &#8482;");
    }
    if let Some(loc) = locale {
        if needs_custom_cockney {
            for (from, to) in &loc.cockney {
                if !from.is_empty() {
                    text = replace_str(text, from, to);
                }
            }
        }
    } else if has_apos && text.contains(&b'\'') {
        for (from, to) in COCKNEY.iter().zip(COCKNEY_REPLACE.iter()) {
            text = replace_str(text, from.as_bytes(), to.as_bytes());
        }
    }
    if has_apos && text.contains(&b'\'') {
        for (pattern, replacement) in &patterns.apos {
            text = pcre::preg_replace(pattern, replacement, &text, None)?.0;
        }
        if closing_single != b"'" || prime_tok != b"'" {
            text = primes(
                &text,
                b"'",
                prime_tok,
                OPEN_SQ,
                closing_single,
                &patterns.apos_prime,
            )?;
        }
        text = replace_str(text, APOS_FLAG, apos_tok);
        text = replace_str(text, OPEN_SQ, opening_single);
    }
    if has_quote && text.contains(&b'"') {
        for (pattern, replacement) in &patterns.quote {
            text = pcre::preg_replace(pattern, replacement, &text, None)?.0;
        }
        if closing_quote != b"\"" || double_prime_tok != b"\"" {
            text = primes(
                &text,
                b"\"",
                double_prime_tok,
                OPEN_Q,
                closing_quote,
                &patterns.quote_prime,
            )?;
        }
        text = replace_str(text, OPEN_Q, opening_quote);
    }
    if needs_dash {
        for (pattern, replacement) in &patterns.dash {
            text = pcre::preg_replace(pattern, replacement, &text, None)?.0;
        }
    }
    if needs_mult {
        text = pcre::preg_replace(
            b"/\\b(\\d(?(?<=0)[\\d\\.,]+|[\\d\\.,]*))x(\\d[\\d\\.,]*)\\b/",
            b"$1&#215;$2",
            &text,
            None,
        )?
        .0;
    }
    if has_amp && let Cow::Owned(replaced) = replace_amp(&text) {
        text = replaced;
    }
    Ok(Cow::Owned(text))
}

/// formatting.php::wptexturize (no `$reset`).
pub fn wptexturize<C: TexturizeContext>(ctx: &mut C, text: &[u8]) -> Result<Vec<u8>, PcreError> {
    if text.is_empty() || text == b"0" || ctx.texturize_state().run == Some(false) {
        return Ok(text.to_vec());
    }
    if ctx.texturize_state().run.is_none() {
        let run = apply_filters(ctx, "run_wptexturize", Value::Bool(true), &[]).to_bool();
        ctx.texturize_state().run = Some(run);
        if !run {
            return Ok(text.to_vec());
        }
    }
    let sp = spaces_cached(ctx);
    let is_default_spaces = sp.is_default();
    let locale = ctx.texturize_locale();
    let custom;
    let patterns = if is_default_spaces && locale.is_none() {
        &*DEFAULT_PATTERNS
    } else {
        custom = patterns(sp.as_bytes(), locale.as_deref());
        &custom
    };
    let no_tags = str_list(ctx, "no_texturize_tags", NO_TEXTURIZE_TAGS);
    let no_shortcodes = str_list(ctx, "no_texturize_shortcodes", NO_TEXTURIZE_SHORTCODES);
    let mut tags_stack: Vec<Vec<u8>> = Vec::new();
    let mut shortcodes_stack: Vec<Vec<u8>> = Vec::new();

    let tagnames: Vec<Vec<u8>> = if wprs_php::find_byte(text, b'[').is_some() {
        // Zero-allocation SIMD equivalent of `@\[/?([^<>&/\[\]\x00-\x20=]++)@`.
        let mut candidates: Vec<&[u8]> = Vec::new();
        let mut pos = 0;
        while let Some(rel) = wprs_php::find_byte(&text[pos..], b'[') {
            let after_bracket = pos + rel + 1;
            let start = if after_bracket < text.len() && text[after_bracket] == b'/' {
                after_bracket + 1
            } else {
                after_bracket
            };
            let mut end = start;
            while end < text.len()
                && text[end] > 0x20
                && !matches!(text[end], b'<' | b'>' | b'&' | b'/' | b'[' | b']' | b'=')
            {
                end += 1;
            }
            if end > start {
                candidates.push(&text[start..end]);
                pos = end;
            } else {
                pos = after_bracket;
            }
        }
        if candidates.is_empty() || !candidates.iter().any(|c| ctx.has_shortcode_tag(c)) {
            Vec::new()
        } else {
            ctx.shortcode_tags()
                .into_iter()
                .filter(|t| candidates.contains(&t.as_slice()))
                .collect()
        }
    } else {
        Vec::new()
    };
    if tagnames.is_empty() {
        let mut output: Option<Vec<u8>> = None;
        for (start, curl) in (HtmlSplitIter { text, pos: 0 }) {
            let first = curl[0];
            let replaced: Cow<'_, [u8]> = if first == b'<' {
                if curl.starts_with(b"<!--") {
                    Cow::Borrowed(curl)
                } else {
                    let replaced = replace_amp(curl);
                    pushpop(&replaced, &mut tags_stack, &no_tags);
                    replaced
                }
            } else if curl
                .iter()
                .all(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b))
            {
                Cow::Borrowed(curl)
            } else if tags_stack.is_empty() {
                texturize_text_chunk(curl, patterns, is_default_spaces, locale.as_deref())?
            } else {
                Cow::Borrowed(curl)
            };
            match replaced {
                Cow::Owned(changed) => {
                    let buf = output.get_or_insert_with(|| {
                        let mut b = Vec::with_capacity(text.len() + 32);
                        b.extend_from_slice(&text[..start]);
                        b
                    });
                    buf.extend_from_slice(&changed);
                }
                Cow::Borrowed(slice) => {
                    if let Some(buf) = output.as_mut() {
                        buf.extend_from_slice(slice);
                    }
                }
            }
        }
        return Ok(output.unwrap_or_else(|| text.to_vec()));
    }

    let shortcode_regex = shortcode_split_regex(&tagnames);
    let custom_split = split_regex(&shortcode_regex);
    let shortcode_full = cat(&[b"/^", &shortcode_regex, b"$/"]);
    let parts = pcre::preg_split(
        &custom_split,
        text,
        SplitFlags {
            no_empty: true,
            delim_capture: true,
            limit: None,
        },
    )?;
    let mut output = Vec::with_capacity(text.len() + 32);
    for curl in &parts {
        let first = curl[0];
        if first == b'<' {
            if curl.starts_with(b"<!--") {
                output.extend_from_slice(curl);
                continue;
            }
            let replaced = replace_amp(curl);
            pushpop(&replaced, &mut tags_stack, &no_tags);
            output.extend_from_slice(&replaced);
        } else if curl
            .iter()
            .all(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b))
        {
            output.extend_from_slice(curl);
        } else if first == b'[' && pcre::preg_match(&shortcode_full, curl)?.is_some() {
            if !curl.starts_with(b"[[") && !curl.ends_with(b"]]") {
                pushpop(curl, &mut shortcodes_stack, &no_shortcodes);
            }
            output.extend_from_slice(curl);
        } else if shortcodes_stack.is_empty() && tags_stack.is_empty() {
            let replaced =
                texturize_text_chunk(curl, patterns, is_default_spaces, locale.as_deref())?;
            output.extend_from_slice(&replaced);
        } else {
            output.extend_from_slice(curl);
        }
    }
    Ok(output)
}

/// formatting.php::wptexturize_primes.
fn primes(
    haystack: &[u8],
    needle: &[u8],
    prime: &[u8],
    open_quote: &[u8],
    close_quote: &[u8],
    prime_patterns: &PrimePatterns,
) -> Result<Vec<u8>, PcreError> {
    let mut sentences = split_str(haystack, open_quote);
    for (key, sentence) in sentences.iter_mut().enumerate() {
        if !contains(sentence, needle) {
            continue;
        }
        if key != 0 && !contains(sentence, close_quote) {
            let (replaced, count) =
                pcre::preg_replace(&prime_patterns.quote_pattern, PRIME_FLAG, sentence, None)?;
            *sentence = replaced;
            if count > 1 {
                let (replaced, count2) =
                    pcre::preg_replace(PRIME_FLAG_NO_DIGIT, close_quote, sentence, None)?;
                *sentence = replaced;
                if count2 == 0 {
                    let pos =
                        rfind(sentence, PRIME_FLAG_DOTTED).or_else(|| rfind(sentence, PRIME_FLAG));
                    if let Some(pos) = pos {
                        sentence.splice(pos..pos + PRIME_FLAG.len(), close_quote.iter().copied());
                    }
                }
                *sentence =
                    pcre::preg_replace(&prime_patterns.prime_pattern, prime, sentence, None)?.0;
                *sentence = pcre::preg_replace(PRIME_FLAG_AFTER_DIGIT, prime, sentence, None)?.0;
                *sentence = replace_str(std::mem::take(sentence), PRIME_FLAG, close_quote);
            } else if count == 1 {
                *sentence = replace_str(std::mem::take(sentence), PRIME_FLAG, close_quote);
                *sentence =
                    pcre::preg_replace(&prime_patterns.prime_pattern, prime, sentence, None)?.0;
            } else {
                *sentence =
                    pcre::preg_replace(&prime_patterns.prime_pattern, prime, sentence, None)?.0;
            }
        } else {
            *sentence = pcre::preg_replace(&prime_patterns.prime_pattern, prime, sentence, None)?.0;
            *sentence =
                pcre::preg_replace(&prime_patterns.quote_pattern, close_quote, sentence, None)?.0;
        }
        if needle == b"\"" && sentence.contains(&b'"') {
            *sentence = replace_str(std::mem::take(sentence), b"\"", close_quote);
        }
    }
    Ok(sentences.join(open_quote))
}

fn split_str(text: &[u8], separator: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i + separator.len() <= text.len() {
        if &text[i..i + separator.len()] == separator {
            out.push(text[start..i].to_vec());
            i += separator.len();
            start = i;
        } else {
            i += 1;
        }
    }
    out.push(text[start..].to_vec());
    out
}
fn rfind(text: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.len() > text.len() {
        return None;
    }
    (0..=text.len() - needle.len())
        .rev()
        .find(|&i| &text[i..i + needle.len()] == needle)
}

/// formatting.php::_wptexturize_pushpop_element.
fn pushpop(text: &[u8], stack: &mut Vec<Vec<u8>>, disabled: &Exclusions) {
    let (opening, offset) = if text.len() > 1 && text[1] != b'/' {
        (true, 1usize)
    } else if stack.is_empty() {
        return;
    } else {
        (false, 2usize)
    };
    // substr($text, $offset, $space - $offset) or substr($text, $offset, -1).
    let end = match text.iter().position(|c| *c == b' ') {
        Some(space) => {
            let length = space as isize - offset as isize;
            if length < 0 {
                (text.len() as isize + length).max(offset as isize) as usize
            } else {
                offset + length as usize
            }
        }
        None => text.len().saturating_sub(1).max(offset),
    };
    let tag = text.get(offset..end.min(text.len())).unwrap_or_default();
    if disabled.contains(tag) {
        if opening {
            stack.push(tag.to_vec());
        } else if stack.last().is_some_and(|open| open == tag) {
            stack.pop();
        }
    }
}

/// formatting.php::_get_wptexturize_split_regex.
fn split_regex(shortcode_regex: &[u8]) -> Vec<u8> {
    let comment = b"!(?:-(?!->)[^\\-]*+)*+(?:-->)?".as_slice();
    let html = cat(&[b"<(?(?=!--)", comment, b"|[^>]*>?)"]);
    if shortcode_regex.is_empty() {
        cat(&[b"/(", &html, b")/"])
    } else {
        cat(&[b"/(", &html, b"|", shortcode_regex, b")/"])
    }
}

/// formatting.php::_get_wptexturize_shortcode_regex.
fn shortcode_split_regex(tagnames: &[Vec<u8>]) -> Vec<u8> {
    let quoted: Vec<Vec<u8>> = tagnames.iter().map(|t| pcre::preg_quote(t, None)).collect();
    let tags = cat(&[b"(?:", &quoted.join(&b"|"[..]), b")(?=[\\s\\]\\/])"]);
    cat(&[
        b"\\[[\\/\\[]?",
        &tags,
        b"(?:[^\\[\\]<>]+|<[^\\[\\]>]*>)*+\\]\\]?",
    ])
}
