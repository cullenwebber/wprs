//! Port of `wp-includes/class-wp-simplepie-sanitize-kses.php`
//! (`WP_SimplePie_Sanitize_KSES`).

use wprs_formatting::kses::{self, KsesContext};

pub const CONSTRUCT_TEXT: u32 = 1;
pub const CONSTRUCT_HTML: u32 = 2;
pub const CONSTRUCT_XHTML: u32 = 4;
pub const CONSTRUCT_BASE64: u32 = 8;
pub const CONSTRUCT_MAYBE_HTML: u32 = 32;

/// WordPress `WP_SimplePie_Sanitize_KSES`.
#[derive(Debug, Clone)]
pub struct WpSimplePieSanitizeKses {
    pub output_encoding: String,
}

impl Default for WpSimplePieSanitizeKses {
    fn default() -> Self {
        Self {
            output_encoding: "UTF-8".to_string(),
        }
    }
}

impl WpSimplePieSanitizeKses {
    pub fn new() -> Self {
        Self::default()
    }

    /// `WP_SimplePie_Sanitize_KSES::sanitize( $data, $type, $base = '' )`.
    pub fn sanitize<C: KsesContext>(&self, ctx: &mut C, data: &str, mut kind: u32) -> String {
        let mut s = data.trim().to_string();
        if (kind & CONSTRUCT_MAYBE_HTML) != 0 {
            if looks_like_html(&s) {
                kind |= CONSTRUCT_HTML;
            } else {
                kind |= CONSTRUCT_TEXT;
            }
        }
        if (kind & CONSTRUCT_BASE64) != 0
            && let Some(decoded) = decode_base64(s.as_bytes())
        {
            s = String::from_utf8_lossy(&decoded).into_owned();
        }
        if (kind & (CONSTRUCT_HTML | CONSTRUCT_XHTML)) != 0 {
            let cleaned = match kses::kses_post(ctx, s.as_bytes()) {
                Ok(c) => c,
                Err(_) => return html_specialchars(&s),
            };
            return String::from_utf8_lossy(&cleaned).into_owned();
        }
        if (kind & CONSTRUCT_TEXT) != 0 {
            return html_specialchars(&s);
        }
        s
    }
}

fn looks_like_html(s: &str) -> bool {
    // Matches SimplePie's entity or closing-tag heuristic.
    if s.contains("</") {
        return true;
    }
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'&' {
            let rest = &bytes[i + 1..];
            if let Some(semi) = rest.iter().position(|&c| c == b';')
                && semi > 0
                && rest[..semi]
                    .iter()
                    .all(|&c| c.is_ascii_alphanumeric() || c == b'#')
            {
                return true;
            }
        }
    }
    false
}

fn html_specialchars(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
}

fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len());
    for &b in input {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        vals.push(v);
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    let mut i = 0;
    while i + 1 < vals.len() {
        let a = vals[i];
        let b = vals[i + 1];
        out.push((a << 2) | (b >> 4));
        if i + 2 < vals.len() {
            let c = vals[i + 2];
            out.push((b << 4) | (c >> 2));
            if i + 3 < vals.len() {
                let d = vals[i + 3];
                out.push((c << 6) | d);
            }
        }
        i += 4;
    }
    Some(out)
}
