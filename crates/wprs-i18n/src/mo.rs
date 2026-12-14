//! Binary GNU gettext `.mo` parser and C-expression `Plural-Forms` evaluator.
//!
//! Mirrors WordPress `wp-includes/l10n/class-wp-translation-file-mo.php` and
//! `wp-includes/pomo/plural-forms.php`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

const MAGIC_LE: u32 = 0x9504_12de;
const MAGIC_BE: u32 = 0xde12_0495;

/// Parsed gettext `.mo` catalog. Immutable once constructed so it can be shared
/// across all worker threads via `Arc<MoCatalog>`.
#[derive(Debug, Clone)]
pub struct MoCatalog {
    headers: HashMap<String, String>,
    entries: HashMap<String, Vec<String>>,
    nplurals: usize,
    plural_expr: Option<String>,
}

impl Default for MoCatalog {
    fn default() -> Self {
        Self {
            headers: HashMap::new(),
            entries: HashMap::new(),
            nplurals: 2,
            plural_expr: None,
        }
    }
}

impl MoCatalog {
    /// Load and parse a `.mo` file from disk.
    pub fn from_file(path: &Path) -> std::io::Result<Self> {
        let bytes = fs::read(path)?;
        Self::from_bytes(&bytes)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid .mo file"))
    }

    /// Parse binary GNU gettext `.mo` bytes (little-endian or big-endian).
    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        if data.len() < 28 {
            return None;
        }
        let magic_le = u32::from_le_bytes(data[0..4].try_into().ok()?);
        let little_endian = match magic_le {
            MAGIC_LE => true,
            MAGIC_BE => false,
            _ => return None,
        };
        let read_u32 = |offset: usize| -> Option<u32> {
            let slice: [u8; 4] = data.get(offset..offset + 4)?.try_into().ok()?;
            Some(if little_endian {
                u32::from_le_bytes(slice)
            } else {
                u32::from_be_bytes(slice)
            })
        };

        let _revision = read_u32(4)?;
        let count = read_u32(8)? as usize;
        let orig_table = read_u32(12)? as usize;
        let trans_table = read_u32(16)? as usize;

        if orig_table.checked_add(count.checked_mul(8)?)? > data.len()
            || trans_table.checked_add(count.checked_mul(8)?)? > data.len()
        {
            return None;
        }

        const MAX_MO_DECODED_BYTES: usize = 64 * 1024 * 1024;
        let mut decoded_bytes = 0usize;
        let mut headers = HashMap::new();
        let mut entries = HashMap::with_capacity(count.min(65_536));

        for i in 0..count {
            let orig_len = read_u32(orig_table + i * 8)? as usize;
            let orig_off = read_u32(orig_table + i * 8 + 4)? as usize;
            let trans_len = read_u32(trans_table + i * 8)? as usize;
            let trans_off = read_u32(trans_table + i * 8 + 4)? as usize;

            decoded_bytes = decoded_bytes
                .saturating_add(orig_len)
                .saturating_add(trans_len);
            if decoded_bytes > MAX_MO_DECODED_BYTES {
                return None;
            }

            let orig_bytes = data.get(orig_off..orig_off.checked_add(orig_len)?)?;
            let trans_bytes = data.get(trans_off..trans_off.checked_add(trans_len)?)?;

            if orig_bytes.is_empty() {
                let header_text = String::from_utf8_lossy(trans_bytes);
                for line in header_text.lines() {
                    if let Some((k, v)) = line.split_once(':') {
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                    }
                }
                continue;
            }

            // Plural originals are stored as `singular\0plural` (or `ctx\x04singular\0plural`);
            // WordPress indexes by the singular key (with optional `ctx\x04` prefix).
            let key_bytes = orig_bytes.split(|&b| b == 0).next().unwrap_or(orig_bytes);
            let key = String::from_utf8_lossy(key_bytes).into_owned();
            let forms: Vec<String> = trans_bytes
                .split(|&b| b == 0)
                .map(|part| String::from_utf8_lossy(part).into_owned())
                .collect();
            if !forms.is_empty() {
                entries.insert(key, forms);
            }
        }

        let (nplurals, plural_expr) = headers
            .get("plural-forms")
            .map(|raw| parse_plural_forms_header(raw))
            .unwrap_or((2, None));

        Some(Self {
            headers,
            entries,
            nplurals,
            plural_expr,
        })
    }

    /// Look up a header value (case-insensitive header name).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// Number of translation entries in this catalog.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Merge translations from a fallback catalog into `self`, keeping any key
    /// already present in `self`. Mirrors WordPress loading `{locale}.mo`
    /// followed by `admin-{locale}.mo` into the `default` textdomain.
    pub fn merge_fallback(&mut self, fallback: MoCatalog) {
        for (k, v) in fallback.entries {
            self.entries.entry(k).or_insert(v);
        }
        for (k, v) in fallback.headers {
            self.headers.entry(k).or_insert(v);
        }
        if self.plural_expr.is_none() && fallback.plural_expr.is_some() {
            self.nplurals = fallback.nplurals;
            self.plural_expr = fallback.plural_expr;
        }
    }

    /// Translate a singular string with optional gettext context (`__` / `_x`).
    pub fn translate<'a>(&'a self, msgid: &'a str, context: Option<&str>) -> &'a str {
        let forms = match context {
            Some(ctx) if !ctx.is_empty() => {
                let key = format!("{ctx}\x04{msgid}");
                self.entries.get(&key)
            }
            _ => self.entries.get(msgid),
        };
        forms
            .and_then(|f| f.first())
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .unwrap_or(msgid)
    }

    /// Translate a plural string (`_n` / `_nx`).
    pub fn translate_plural<'a>(
        &'a self,
        singular: &'a str,
        plural: &'a str,
        count: i64,
        context: Option<&str>,
    ) -> &'a str {
        let forms = match context {
            Some(ctx) if !ctx.is_empty() => {
                let key = format!("{ctx}\x04{singular}");
                self.entries.get(&key)
            }
            _ => self.entries.get(singular),
        };
        if let Some(forms) = forms {
            let idx = self.plural_index(count);
            if let Some(found) = forms.get(idx).filter(|s| !s.is_empty()) {
                return found.as_str();
            }
            if let Some(first) = forms.first().filter(|s| !s.is_empty()) {
                return first.as_str();
            }
        }
        if count == 1 { singular } else { plural }
    }

    /// Evaluate the catalog's `Plural-Forms` expression for `count`.
    pub fn plural_index(&self, count: i64) -> usize {
        let n = count.unsigned_abs();
        let idx = match &self.plural_expr {
            Some(expr) => eval_plural_expr(expr, n).unwrap_or(usize::from(n != 1)),
            None => usize::from(n != 1),
        };
        if self.nplurals == 0 {
            0
        } else {
            idx.min(self.nplurals - 1)
        }
    }
}

fn parse_plural_forms_header(header: &str) -> (usize, Option<String>) {
    let mut nplurals = 2usize;
    let mut expr = None;
    for part in header.split(';') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "nplurals" => {
                if let Ok(n) = value.parse::<usize>()
                    && n > 0
                {
                    nplurals = n;
                }
            }
            "plural" if !value.is_empty() => expr = Some(value.to_owned()),
            _ => {}
        }
    }
    (nplurals, expr)
}

// ---------------------------------------------------------------------------
// Recursive-descent C expression evaluator for GNU gettext Plural-Forms
// ---------------------------------------------------------------------------

struct PluralParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    n: u64,
    depth: usize,
}

impl<'a> PluralParser<'a> {
    fn new(expr: &'a str, n: u64) -> Self {
        Self {
            bytes: expr.as_bytes(),
            pos: 0,
            n,
            depth: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn starts_with(&mut self, token: &[u8]) -> bool {
        self.skip_ws();
        self.bytes[self.pos..].starts_with(token)
    }

    fn eat(&mut self, token: &[u8]) -> bool {
        if self.starts_with(token) {
            self.pos += token.len();
            true
        } else {
            false
        }
    }

    fn parse_ternary(&mut self) -> Option<u64> {
        if self.depth >= 64 {
            return None;
        }
        self.depth += 1;
        let res = (|| {
            let cond = self.parse_or()?;
            if self.eat(b"?") {
                let then_val = self.parse_ternary()?;
                if !self.eat(b":") {
                    return None;
                }
                let else_val = self.parse_ternary()?;
                Some(if cond != 0 { then_val } else { else_val })
            } else {
                Some(cond)
            }
        })();
        self.depth -= 1;
        res
    }

    fn parse_or(&mut self) -> Option<u64> {
        let mut left = self.parse_and()?;
        while self.eat(b"||") {
            let right = self.parse_and()?;
            left = u64::from(left != 0 || right != 0);
        }
        Some(left)
    }

    fn parse_and(&mut self) -> Option<u64> {
        let mut left = self.parse_eq()?;
        while self.eat(b"&&") {
            let right = self.parse_eq()?;
            left = u64::from(left != 0 && right != 0);
        }
        Some(left)
    }

    fn parse_eq(&mut self) -> Option<u64> {
        let mut left = self.parse_rel()?;
        loop {
            if self.eat(b"==") {
                let right = self.parse_rel()?;
                left = u64::from(left == right);
            } else if self.eat(b"!=") {
                let right = self.parse_rel()?;
                left = u64::from(left != right);
            } else {
                break;
            }
        }
        Some(left)
    }

    fn parse_rel(&mut self) -> Option<u64> {
        let mut left = self.parse_add()?;
        loop {
            if self.eat(b"<=") {
                let right = self.parse_add()?;
                left = u64::from(left <= right);
            } else if self.eat(b">=") {
                let right = self.parse_add()?;
                left = u64::from(left >= right);
            } else if self.eat(b"<") {
                let right = self.parse_add()?;
                left = u64::from(left < right);
            } else if self.eat(b">") {
                let right = self.parse_add()?;
                left = u64::from(left > right);
            } else {
                break;
            }
        }
        Some(left)
    }

    fn parse_add(&mut self) -> Option<u64> {
        let mut left = self.parse_mul()?;
        loop {
            if self.eat(b"+") {
                let right = self.parse_mul()?;
                left = left.saturating_add(right);
            } else if self.eat(b"-") {
                let right = self.parse_mul()?;
                left = left.saturating_sub(right);
            } else {
                break;
            }
        }
        Some(left)
    }

    fn parse_mul(&mut self) -> Option<u64> {
        let mut left = self.parse_unary()?;
        loop {
            if self.eat(b"*") {
                let right = self.parse_unary()?;
                left = left.saturating_mul(right);
            } else if self.eat(b"/") {
                let right = self.parse_unary()?;
                left = left.checked_div(right).unwrap_or(0);
            } else if self.eat(b"%") {
                let right = self.parse_unary()?;
                left = left.checked_rem(right).unwrap_or(0);
            } else {
                break;
            }
        }
        Some(left)
    }

    fn parse_unary(&mut self) -> Option<u64> {
        if self.depth >= 64 {
            return None;
        }
        if self.eat(b"!") {
            self.depth += 1;
            let val = self.parse_unary();
            self.depth -= 1;
            Some(u64::from(val? == 0))
        } else {
            self.parse_primary()
        }
    }

    fn parse_primary(&mut self) -> Option<u64> {
        self.skip_ws();
        if self.eat(b"(") {
            let val = self.parse_ternary()?;
            if !self.eat(b")") {
                return None;
            }
            return Some(val);
        }
        let &ch = self.bytes.get(self.pos)?;
        if ch == b'n' {
            self.pos += 1;
            return Some(self.n);
        }
        if ch.is_ascii_digit() {
            let start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            let num = std::str::from_utf8(&self.bytes[start..self.pos])
                .ok()?
                .parse::<u64>()
                .ok()?;
            return Some(num);
        }
        None
    }
}

pub fn eval_plural_expr(expr: &str, n: u64) -> Option<usize> {
    let mut parser = PluralParser::new(expr, n);
    let val = parser.parse_ternary()?;
    usize::try_from(val).ok()
}
