//! The front-end WP_Styles queue shared by the block-theme canvas and
//! classic themes: registration, wp_maybe_inline_styles, WP_Styles::do_item
//! and WP_Dependencies::do_items for the ported subset.
use crate::{ThemeContext, ThemeError};

fn unsupported<T>(part: &str) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(part.into()))
}

fn require_unhooked<C: ThemeContext>(ctx: &mut C, hook: &str) -> Result<(), ThemeError> {
    crate::comments::require_unhooked(ctx, &[hook])
}

fn esc_attr<C: ThemeContext>(ctx: &mut C, value: &[u8]) -> Result<Vec<u8>, ThemeError> {
    Ok(wprs_feeds::content::esc_attr(ctx, value)?)
}

fn esc_url<C: ThemeContext>(ctx: &mut C, value: &[u8]) -> Result<Vec<u8>, ThemeError> {
    Ok(wprs_feeds::content::esc_url(ctx, value)?)
}

/// One registered stylesheet in the WP_Styles queue.
#[derive(Debug)]
pub(crate) struct Style {
    pub(crate) handle: String,
    /// The registered src (false/empty for inline-only handles).
    pub(crate) src: Option<Vec<u8>>,
    /// The embedded file wp_maybe_inline_styles may inline (the `path` data).
    pub(crate) file: Option<&'static str>,
    pub(crate) ver: String,
    pub(crate) deps: Vec<String>,
    pub(crate) after: Vec<String>,
    pub(crate) inlined_src: Option<Vec<u8>>,
    /// The `$media` argument; None is 'all'.
    pub(crate) media: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct Styles {
    pub(crate) registered: Vec<Style>,
    pub(crate) queue: Vec<String>,
    pub(crate) done: Vec<String>,
}

impl Styles {
    pub(crate) fn get(&mut self, handle: &str) -> Option<&mut Style> {
        self.registered.iter_mut().find(|s| s.handle == handle)
    }
    pub(crate) fn register(&mut self, style: Style) {
        if self.registered.iter().all(|s| s.handle != style.handle) {
            self.registered.push(style);
        }
    }
    pub(crate) fn enqueue(&mut self, handle: &str) {
        if !self.queue.iter().any(|h| h == handle) {
            self.queue.push(handle.to_owned());
        }
    }
    pub(crate) fn inline_only(handle: &str) -> Style {
        Style {
            handle: handle.into(),
            src: None,
            file: None,
            ver: String::new(),
            deps: Vec::new(),
            after: Vec::new(),
            inlined_src: None,
            media: None,
        }
    }
    /// wp_maybe_inline_styles.
    pub(crate) fn maybe_inline(&mut self, limit: usize) {
        let mut candidates: Vec<(usize, String)> = self
            .queue
            .iter()
            .filter_map(|handle| {
                let style = self.registered.iter().find(|s| &s.handle == handle)?;
                match (&style.src, style.file) {
                    (Some(src), Some(file)) if !src.is_empty() => {
                        Some((file.len(), handle.clone()))
                    }
                    _ => None,
                }
            })
            .collect();
        candidates.sort_by_key(|(size, _)| *size);
        let mut total = 0;
        for (size, handle) in candidates {
            if total + size > limit {
                break;
            }
            let style = self.get(&handle).unwrap();
            let css = style.file.unwrap().to_owned();
            style.inlined_src = style.src.take();
            style.after.insert(0, css);
            total += size;
        }
    }
}

#[allow(dead_code)]
pub(crate) fn block_style(handle: &str, site: &[u8]) -> Option<Style> {
    block_style_for(handle, site, false)
}

fn block_style_css(name: &str, rtl: bool) -> Option<(&'static str, bool)> {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    static LTR_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static RTL_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    if rtl {
        let rtl_map = RTL_MAP.get_or_init(|| {
            let mut map = HashMap::with_capacity(crate::assets::BLOCK_STYLES_RTL.len());
            for &(n, css) in crate::assets::BLOCK_STYLES_RTL {
                map.entry(n).or_insert(css);
            }
            map
        });
        if let Some(&css) = rtl_map.get(name) {
            return Some((css, true));
        }
    }
    let ltr_map = LTR_MAP.get_or_init(|| {
        let mut map = HashMap::with_capacity(crate::assets::BLOCK_STYLES.len());
        for &(n, css) in crate::assets::BLOCK_STYLES {
            map.entry(n).or_insert(css);
        }
        map
    });
    ltr_map.get(name).map(|&css| (css, false))
}

pub(crate) fn block_style_for(handle: &str, site: &[u8], rtl: bool) -> Option<Style> {
    let name = handle.strip_prefix("wp-block-")?;
    let Some((css, is_rtl)) = block_style_css(name, rtl) else {
        // register_block_style_handle registers a core block without a
        // style file with src false: enqueued, but it prints nothing.
        wprs_blocks::registry::get_registered(format!("core/{name}").as_bytes())?;
        return Some(Styles::inline_only(handle));
    };
    let suffix = if is_rtl {
        "/style-rtl.min.css"
    } else {
        "/style.min.css"
    };
    let mut src = Vec::with_capacity(site.len() + 20 + name.len() + suffix.len());
    src.extend_from_slice(site);
    src.extend_from_slice(b"/wp-includes/blocks/");
    src.extend_from_slice(name.as_bytes());
    src.extend_from_slice(suffix.as_bytes());
    Some(Style {
        handle: handle.into(),
        src: Some(src),
        file: Some(css),
        ver: "7.2".into(),
        deps: Vec::new(),
        after: Vec::new(),
        inlined_src: None,
        media: None,
    })
}

/// WP_Styles::do_item output for one handle (no concatenation).
pub(crate) fn style_tag<C: ThemeContext>(
    ctx: &mut C,
    style: &Style,
) -> Result<Vec<u8>, ThemeError> {
    let mut out = Vec::new();
    if let Some(src) = &style.src {
        require_unhooked(ctx, "style_loader_src")?;
        require_unhooked(ctx, "style_loader_tag")?;
        // WP_Styles::_css_href: a relative src gets the base URL (site_url()).
        let absolute =
            src.starts_with(b"http://") || src.starts_with(b"https://") || src.starts_with(b"//");
        let base = if absolute {
            Vec::new()
        } else {
            crate::page::site_url(ctx, "")?
        };
        let href = [&base, src.as_slice(), b"?ver=", style.ver.as_bytes()].concat();
        let href = esc_url(ctx, &href)?;
        let id_suffix = if src.ends_with(b"-rtl.min.css") || src.ends_with(b"-rtl.css") {
            b"-rtl-css".as_slice()
        } else {
            b"-css".as_slice()
        };
        let id = esc_attr(ctx, style.handle.as_bytes())?;
        out.extend(
            [
                b"<link rel='stylesheet' id='".as_slice(),
                &id,
                id_suffix,
                b"' href='",
                &href,
                b"' media='",
                &esc_attr(ctx, style.media.as_deref().unwrap_or("all").as_bytes())?,
                b"' />\n",
            ]
            .concat(),
        );
    }
    if !style.after.is_empty() {
        let mut inline_id = Vec::with_capacity(style.handle.len() + 11);
        inline_id.extend_from_slice(style.handle.as_bytes());
        inline_id.extend_from_slice(b"-inline-css");
        let source: &[u8] = match &style.inlined_src {
            Some(src) if style.after.len() == 1 && !src.is_empty() => src.as_slice(),
            _ => inline_id.as_slice(),
        };
        let escaped_id = esc_attr(ctx, &inline_id)?;
        let joined_len: usize = style.after.iter().map(String::len).sum::<usize>()
            + style.after.len().saturating_sub(1);
        let body_len = joined_len + 15 + source.len() + 3;
        out.reserve(12 + escaped_id.len() + 3 + body_len + 10);
        out.extend_from_slice(b"<style id=\"");
        out.extend_from_slice(&escaped_id);
        out.extend_from_slice(b"\">\n");
        let body_start = out.len();
        for (i, chunk) in style.after.iter().enumerate() {
            if i > 0 {
                out.push(b'\n');
            }
            out.extend_from_slice(chunk.as_bytes());
        }
        out.extend_from_slice(b"\n/*# sourceURL=");
        out.extend_from_slice(source);
        out.extend_from_slice(b" */");
        if contains_style_end_tag(&out[body_start..]) {
            return unsupported("inline styles containing a style end tag");
        }
        out.extend_from_slice(b"\n</style>\n");
    }
    Ok(out)
}

/// Detect any WHATWG HTML §13.2.5.14 RAWTEXT `</style` end-tag sequence.
fn contains_style_end_tag(body: &[u8]) -> bool {
    let mut pos = 0;
    while let Some(off) = wprs_php::find_byte(&body[pos..], b'<') {
        let at = pos + off;
        if body
            .get(at..at + 7)
            .is_some_and(|w| w.eq_ignore_ascii_case(b"</style"))
            && body
                .get(at + 7)
                .is_some_and(|&b| matches!(b, b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | 0x0c))
        {
            return true;
        }
        pos = at + 1;
    }
    false
}

/// WP_Dependencies::do_items for the queue (dependencies first, once each).
pub(crate) fn print_styles<C: ThemeContext>(
    ctx: &mut C,
    styles: &mut Styles,
    handles: &[String],
) -> Result<Vec<u8>, ThemeError> {
    fn visit(styles: &Styles, handle: &str, order: &mut Vec<String>) -> Result<(), ThemeError> {
        if order.iter().any(|h| h == handle) || styles.done.iter().any(|h| h == handle) {
            return Ok(());
        }
        let Some(style) = styles.registered.iter().find(|s| s.handle == handle) else {
            return unsupported(&format!("unregistered style handle {handle}"));
        };
        for dep in &style.deps {
            visit(styles, dep, order)?;
        }
        order.push(handle.to_owned());
        Ok(())
    }
    let mut order = Vec::new();
    for handle in handles {
        visit(styles, handle, &mut order)?;
    }
    let mut out = Vec::with_capacity(48 * 1024);
    for handle in order {
        let style = styles
            .registered
            .iter()
            .find(|s| s.handle == handle)
            .unwrap();
        out.extend(style_tag(ctx, style)?);
        styles.done.push(handle);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_rawtext_style_end_tag_variants() {
        assert!(contains_style_end_tag(b"body{} </style><script>"));
        assert!(contains_style_end_tag(b"body{} </STYLE ><script>"));
        assert!(contains_style_end_tag(b"body{} </style/x><script>"));
        assert!(contains_style_end_tag(b"body{} </style\t><script>"));
        assert!(contains_style_end_tag(b"body{} </style\x0c><script>"));
        assert!(!contains_style_end_tag(b"body{} /* </stylesheet> */"));
    }
}
