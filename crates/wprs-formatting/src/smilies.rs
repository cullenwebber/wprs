//! functions.php::smilies_init and formatting.php::convert_smilies and
//! translate_smiley. The `$wpsmiliestrans`/`$wp_smiliessearch` globals are
//! request state built on first use.
use crate::texturize::{DEFAULT_SPACES, TexturizeContext, spaces_regexp};
use std::sync::{Arc, LazyLock};
use wprs_hooks::apply_filters;
use wprs_php::pcre::{self, PcreError};
use wprs_php::{Key, PhpArray, Value};
#[path = "functions/smilies_table.rs"]
mod smilies_table;

#[derive(Debug, Default, Clone)]
pub struct SmiliesState {
    initialized: bool,
    data: Option<Arc<Smilies>>,
}

#[derive(Debug)]
struct Smilies {
    trans: Vec<(Vec<u8>, Vec<u8>)>,
    search: Vec<u8>,
    /// 256-bit bitmap of the first byte of every non-empty smiley in `trans`.
    first_bytes: [u64; 4],
    /// 256-bit bitmap of 1-byte smileys (from custom `smilies` filters).
    single_bytes: [u64; 4],
    /// For each first byte, 256-bit bitmap of valid second bytes across `trans`.
    second_bytes: Box<[[u64; 4]; 256]>,
    /// Contiguous range `(start, end)` in `trans` for each first byte.
    buckets: [(u32, u32); 256],
    /// True if any smiley key in `trans` is empty (custom `smilies` filter).
    has_empty: bool,
}

impl Smilies {
    /// Sound prefilter: `&self.search` can only match `chunk` if at least one
    /// smiley key from `self.trans` appears as a literal substring in `chunk`.
    fn may_match(&self, chunk: &[u8]) -> bool {
        if self.has_empty {
            return true;
        }
        let len = chunk.len();
        for i in 0..len {
            let b = chunk[i];
            let word_idx = (b >> 6) as usize;
            let bit = 1u64 << (b & 63);
            if (self.first_bytes[word_idx] & bit) == 0 {
                continue;
            }
            if (self.single_bytes[word_idx] & bit) != 0 {
                return true;
            }
            if i + 1 >= len {
                continue;
            }
            let b2 = chunk[i + 1];
            if (self.second_bytes[b as usize][(b2 >> 6) as usize] & (1u64 << (b2 & 63))) == 0 {
                continue;
            }
            let (start, end) = self.buckets[b as usize];
            let rest = &chunk[i..];
            for (key, _) in &self.trans[start as usize..end as usize] {
                if rest.starts_with(key) {
                    return true;
                }
            }
        }
        false
    }
}

static DEFAULT_SMILIES: LazyLock<Arc<Smilies>> =
    LazyLock::new(|| Arc::new(build(default_trans(), DEFAULT_SPACES)));

fn default_trans() -> Vec<(Vec<u8>, Vec<u8>)> {
    smilies_table::SMILIES
        .iter()
        .map(|(key, value)| (key.as_bytes().to_vec(), value.as_bytes().to_vec()))
        .collect()
}

pub trait SmiliesContext:
    TexturizeContext + crate::url::UrlContext + crate::escaping::EscapeContext
{
    fn smilies_state(&mut self) -> &mut SmiliesState;
    fn use_smilies(&mut self) -> bool;
    /// site_url(), for the `smilies_src` filter's third argument.
    fn site_url(&mut self) -> Vec<u8>;
    /// includes_url($path).
    fn includes_url(&mut self, path: &[u8]) -> Vec<u8>;
}

/// functions.php::smilies_init (run lazily, once per request).
fn init<C: SmiliesContext>(ctx: &mut C) {
    if ctx.smilies_state().initialized {
        return;
    }
    ctx.smilies_state().initialized = true;
    if !ctx.use_smilies() {
        return;
    }
    if !ctx.hooks().observes_filter("smilies") {
        ctx.hooks().record_unobserved_filter("smilies");
        let spaces = spaces_regexp(ctx);
        ctx.smilies_state().data = Some(if spaces == DEFAULT_SPACES {
            Arc::clone(&DEFAULT_SMILIES)
        } else {
            Arc::new(build(default_trans(), &spaces))
        });
        return;
    }
    let mut table = PhpArray::new();
    for (k, v) in smilies_table::SMILIES {
        table.insert(
            Key::from_bytes(k.as_bytes().to_vec()),
            Value::String(v.as_bytes().to_vec()),
        );
    }
    let Value::Array(table) = apply_filters(ctx, "smilies", Value::Array(table), &[]) else {
        return;
    };
    let trans: Vec<(Vec<u8>, Vec<u8>)> = table
        .iter()
        .map(|(k, v)| {
            let k = match k {
                Key::String(s) => s.clone(),
                Key::Int(n) => n.to_string().into_bytes(),
            };
            let v = match v {
                Value::String(s) => s.clone(),
                other => wprs_php::encode_stored(other).unwrap_or_default(),
            };
            (k, v)
        })
        .collect();
    if trans.is_empty() {
        return;
    }
    let spaces = spaces_regexp(ctx);
    ctx.smilies_state().data = Some(Arc::new(build(trans, &spaces)));
}

fn build(mut trans: Vec<(Vec<u8>, Vec<u8>)>, sp: &[u8]) -> Smilies {
    // krsort with string keys: descending byte order.
    trans.sort_by(|a, b| b.0.cmp(&a.0));
    let mut search = [b"/(?<=".as_slice(), sp, b"|^)"].concat();
    let mut subchar: Option<u8> = None;
    for (smiley, _) in &trans {
        let first = smiley.first().copied().unwrap_or_default();
        let rest = smiley.get(1..).unwrap_or_default();
        if subchar != Some(first) {
            if subchar.is_some() {
                search.extend_from_slice(&[b")(?=".as_slice(), sp, b"|$)"].concat());
                search.extend_from_slice(&[b"|(?<=".as_slice(), sp, b"|^)"].concat());
            }
            subchar = Some(first);
            search.extend(pcre::preg_quote(&[first], Some(b'/')));
            search.extend_from_slice(b"(?:");
        } else {
            search.push(b'|');
        }
        search.extend(pcre::preg_quote(rest, Some(b'/')));
    }
    search.extend_from_slice(&[b")(?=".as_slice(), sp, b"|$)/m"].concat());
    let mut first_bytes = [0u64; 4];
    let mut single_bytes = [0u64; 4];
    let mut second_bytes = Box::new([[0u64; 4]; 256]);
    let mut buckets = [(0u32, 0u32); 256];
    let mut has_empty = false;
    for (idx, (smiley, _)) in trans.iter().enumerate() {
        let Some(&first) = smiley.first() else {
            has_empty = true;
            continue;
        };
        let mask = 1u64 << (first & 63);
        let entry = &mut buckets[first as usize];
        let pos = idx as u32;
        if (first_bytes[(first >> 6) as usize] & mask) == 0 {
            first_bytes[(first >> 6) as usize] |= mask;
            *entry = (pos, pos + 1);
        } else {
            entry.1 = pos + 1;
        }
        if let Some(&second) = smiley.get(1) {
            second_bytes[first as usize][(second >> 6) as usize] |= 1u64 << (second & 63);
        } else {
            single_bytes[(first >> 6) as usize] |= mask;
        }
    }
    Smilies {
        trans,
        search,
        first_bytes,
        single_bytes,
        second_bytes,
        buckets,
        has_empty,
    }
}

const IGNORE_TAGS: &[&[u8]] = &[b"code", b"pre", b"style", b"script", b"textarea"];

/// formatting.php::convert_smilies.
pub fn convert_smilies<C: SmiliesContext>(ctx: &mut C, text: &[u8]) -> Result<Vec<u8>, PcreError> {
    init(ctx);
    if !ctx.use_smilies() {
        return Ok(text.to_vec());
    }
    let Some(data) = ctx.smilies_state().data.clone() else {
        return Ok(text.to_vec());
    };
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let mut ignore: Option<&'static [u8]> = None;
    let mut output: Option<Vec<u8>> = None;
    let mut pos = 0usize;
    while pos < text.len() {
        let (text_end, tag_end) = match wprs_php::find_byte(&text[pos..], b'<') {
            Some(lt_rel) => {
                let lt = pos + lt_rel;
                match wprs_php::find_byte(&text[lt + 1..], b'>') {
                    Some(gt_rel) => (lt, Some(lt + 1 + gt_rel + 1)),
                    None => (text.len(), None),
                }
            }
            None => (text.len(), None),
        };
        if pos < text_end {
            let chunk = &text[pos..text_end];
            if ignore.is_none() && chunk[0] != b'<' && data.may_match(chunk) {
                let matches = pcre::preg_match_all(&data.search, chunk)?;
                if !matches.is_empty() {
                    let buf = output.get_or_insert_with(|| {
                        let mut b = Vec::with_capacity(text.len() + matches.len() * 32);
                        b.extend_from_slice(&text[..pos]);
                        b
                    });
                    let mut last = 0;
                    for groups in matches {
                        let (s, e) = groups[0].expect("whole match");
                        buf.extend_from_slice(&chunk[last..s]);
                        let translated = translate(ctx, &data.trans, &chunk[s..e])?;
                        buf.extend_from_slice(&translated);
                        last = e;
                    }
                    buf.extend_from_slice(&chunk[last..]);
                } else if let Some(buf) = output.as_mut() {
                    buf.extend_from_slice(chunk);
                }
            } else if let Some(buf) = output.as_mut() {
                buf.extend_from_slice(chunk);
            }
        }
        let Some(tag_end) = tag_end else {
            break;
        };
        let tag = &text[text_end..tag_end];
        if ignore.is_none() {
            let after_lt = &tag[1..];
            for &name in IGNORE_TAGS {
                if after_lt.starts_with(name) {
                    ignore = Some(name);
                    break;
                }
            }
        } else if let Some(ig) = ignore
            && tag.len() == ig.len() + 3
            && tag.starts_with(b"</")
            && tag.ends_with(b">")
            && &tag[2..tag.len() - 1] == ig
        {
            ignore = None;
        }
        if let Some(buf) = output.as_mut() {
            buf.extend_from_slice(tag);
        }
        pos = tag_end;
    }
    Ok(output.unwrap_or_else(|| text.to_vec()))
}

/// formatting.php::translate_smiley.
fn translate<C: SmiliesContext>(
    ctx: &mut C,
    trans: &[(Vec<u8>, Vec<u8>)],
    matched: &[u8],
) -> Result<Vec<u8>, PcreError> {
    let start = matched
        .iter()
        .position(|c| !b" \t\n\r\0\x0b".contains(c))
        .unwrap_or(matched.len());
    let end = matched
        .iter()
        .rposition(|c| !b" \t\n\r\0\x0b".contains(c))
        .map_or(start, |i| i + 1);
    let smiley = &matched[start..end];
    let img = trans
        .iter()
        .find(|(k, _)| k == smiley)
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let ext = pcre::preg_match(b"/\\.([^.]+)$/", &img)?
        .and_then(|g| g.get(1).copied().flatten())
        .map(|(s, e)| img[s..e].to_ascii_lowercase());
    let image = ext.is_some_and(|e| {
        [
            b"jpg".as_slice(),
            b"jpeg",
            b"jpe",
            b"gif",
            b"png",
            b"webp",
            b"avif",
        ]
        .contains(&e.as_slice())
    });
    if !image {
        return Ok(img);
    }
    let path = [b"images/smilies/".as_slice(), &img].concat();
    let src = ctx.includes_url(&path);
    let site = ctx.site_url();
    let src = match apply_filters(
        ctx,
        "smilies_src",
        Value::String(src),
        &[Value::String(img.clone()), Value::String(site)],
    ) {
        Value::String(s) => s,
        _ => Vec::new(),
    };
    let src = match crate::url::esc_url(
        ctx,
        Value::String(src),
        Value::Null,
        Value::String(b"display".to_vec()),
    ) {
        Ok(Value::String(s)) => s,
        _ => return Err(PcreError::Match("esc_url".into())),
    };
    let alt = match crate::escaping::esc_attr(ctx, smiley) {
        Ok(Value::String(s)) => s,
        _ => return Err(PcreError::Match("esc_attr".into())),
    };
    Ok([
        b"<img src=\"".as_slice(),
        &src,
        b"\" alt=\"",
        &alt,
        b"\" class=\"wp-smiley\" style=\"height: 1em; max-height: 1em;\" />",
    ]
    .concat())
}
