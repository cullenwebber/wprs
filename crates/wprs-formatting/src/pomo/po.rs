//! Port of `wp-includes/pomo/po.php` (`PO`).

use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};

use super::entry::{TranslationEntry, php_truthy};
use super::translations::{GettextTranslations, php_trim};

pub const PO_MAX_LINE_LEN: usize = 79;

/// State of `PO::read_line` across calls.
#[derive(Debug, Default)]
pub struct PoLineReader {
    last_line: String,
    use_last_line: bool,
}

impl PoLineReader {
    pub fn new() -> Self {
        Self::default()
    }

    /// `PO::read_line( $f, $action = 'read' )`.
    pub fn read_line<R: BufRead + Seek>(
        &mut self,
        f: &mut R,
        action: &str,
    ) -> std::io::Result<Option<String>> {
        if action == "clear" {
            self.last_line.clear();
            return Ok(None);
        }
        if action == "put-back" {
            self.use_last_line = true;
            return Ok(None);
        }

        let line = if self.use_last_line {
            self.last_line.clone()
        } else {
            let mut raw = Vec::new();
            let n = f.read_until(b'\n', &mut raw)?;
            if n == 0 {
                return Ok(None);
            }
            let mut s = String::from_utf8_lossy(&raw).into_owned();
            if let Some(r) = s.find('\r') {
                if s.len() == r + 2 && s[r..].starts_with("\r\n") {
                    s = format!("{}\n", s.trim_end_matches(['\r', '\n']));
                } else {
                    let rewind = (s.len() - r - 1) as i64;
                    s = format!("{}\n", &s[..r]);
                    let _ = f.seek(SeekFrom::Current(-rewind));
                }
            }
            s
        };
        self.last_line = line.clone();
        self.use_last_line = false;
        Ok(Some(line))
    }
}

/// Outcome of `PO::read_entry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoReadEntry {
    Eof,
    Error,
    Entry {
        entry: Box<TranslationEntry>,
        lineno: usize,
    },
}

/// PO file reader/writer (`PO extends Gettext_Translations`).
#[derive(Debug, Clone, Default)]
pub struct Po {
    pub gettext: GettextTranslations,
    pub comments_before_headers: String,
}

impl Po {
    pub fn new() -> Self {
        Self::default()
    }

    /// `PO::set_comment_before_headers( $text )`.
    pub fn set_comment_before_headers(&mut self, text: &str) {
        self.comments_before_headers = text.to_string();
    }

    /// `PO::poify( $input_string )`.
    pub fn poify(input: &str) -> String {
        let escaped = input
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\t', "\\t");
        let joined = escaped.split('\n').collect::<Vec<_>>().join("\\n\"\n\"");
        let mut po = format!("\"{joined}\"");
        let nl_count = escaped.bytes().filter(|&b| b == b'\n').count();
        if nl_count > 0 && (nl_count > 1 || !escaped.ends_with('\n')) {
            po = format!("\"\"\n{po}");
        }
        po.replace("\n\"\"", "")
    }

    /// `PO::trim_quotes( $s )`.
    pub fn trim_quotes(s: &str) -> String {
        let s = s.strip_prefix('"').unwrap_or(s);
        let s = s.strip_suffix('"').unwrap_or(s);
        s.to_string()
    }

    /// `PO::unpoify( $input_string )`.
    pub fn unpoify(input: &str) -> String {
        let mut unpoified = String::new();
        let mut previous_is_backslash = false;
        for line in input.split('\n') {
            let trimmed = Self::trim_quotes(php_trim(line));
            for ch in trimmed.chars() {
                if !previous_is_backslash {
                    if ch == '\\' {
                        previous_is_backslash = true;
                    } else {
                        unpoified.push(ch);
                    }
                } else {
                    previous_is_backslash = false;
                    match ch {
                        't' => unpoified.push('\t'),
                        'n' => unpoified.push('\n'),
                        'r' => unpoified.push('\r'),
                        '\\' => unpoified.push('\\'),
                        other => unpoified.push(other),
                    }
                }
            }
        }
        unpoified.replace("\r\n", "\n").replace('\r', "\n")
    }

    /// `PO::prepend_each_line( $input_string, $with )`.
    pub fn prepend_each_line(input: &str, with: &str) -> String {
        let mut lines: Vec<&str> = input.split('\n').collect();
        let mut append = "";
        if input.ends_with('\n') && lines.last() == Some(&"") {
            lines.pop();
            append = "\n";
        }
        let prefixed: Vec<String> = lines.into_iter().map(|l| format!("{with}{l}")).collect();
        format!("{}{}", prefixed.join("\n"), append)
    }

    /// `PO::comment_block( $text, $char = ' ' )`.
    pub fn comment_block(text: &str, ch: &str) -> String {
        let wrapped = php_wordwrap(text, PO_MAX_LINE_LEN - 3);
        Self::prepend_each_line(&wrapped, &format!("#{ch} "))
    }

    /// `PO::match_begin_and_end_newlines( $translation, $original )`.
    pub fn match_begin_and_end_newlines(translation: &str, original: &str) -> String {
        if translation.is_empty() {
            return String::new();
        }
        let original_begin = original.starts_with('\n');
        let original_end = original.ends_with('\n');
        let translation_begin = translation.starts_with('\n');
        let translation_end = translation.ends_with('\n');

        let mut out = translation.to_string();
        if original_begin {
            if !translation_begin {
                out = format!("\n{out}");
            }
        } else if translation_begin {
            out = out.trim_start_matches('\n').to_string();
        }

        if original_end {
            if !translation_end {
                out.push('\n');
            }
        } else if translation_end {
            out = out.trim_end_matches('\n').to_string();
        }
        out
    }

    /// `PO::export_headers()`.
    pub fn export_headers(&self) -> String {
        let mut header_string = String::new();
        for (h, v) in &self.gettext.base.headers {
            header_string.push_str(&format!("{h}: {v}\n"));
        }
        let poified = Self::poify(&header_string);
        let before_headers = if php_truthy(&self.comments_before_headers) {
            let trimmed = self
                .comments_before_headers
                .trim_end_matches([' ', '\t', '\n', '\r', '\0', '\x0B']);
            Self::prepend_each_line(&format!("{trimmed}\n"), "# ")
        } else {
            String::new()
        };
        let combined = format!("{before_headers}msgid \"\"\nmsgstr {poified}");
        combined
            .trim_end_matches([' ', '\t', '\n', '\r', '\0', '\x0B'])
            .to_string()
    }

    /// `PO::export_entry( $entry )`.
    pub fn export_entry(entry: &TranslationEntry) -> Option<String> {
        let singular = entry.singular.as_deref()?;
        if singular.is_empty() {
            return None;
        }
        let mut po: Vec<String> = Vec::new();
        if php_truthy(&entry.translator_comments) {
            po.push(Self::comment_block(&entry.translator_comments, " "));
        }
        if php_truthy(&entry.extracted_comments) {
            po.push(Self::comment_block(&entry.extracted_comments, "."));
        }
        if !entry.references.is_empty() {
            po.push(Self::comment_block(&entry.references.join(" "), ":"));
        }
        if !entry.flags.is_empty() {
            po.push(Self::comment_block(&entry.flags.join(", "), ","));
        }
        if let Some(ctx) = entry.context.as_deref()
            && php_truthy(ctx)
        {
            po.push(format!("msgctxt {}", Self::poify(ctx)));
        }
        po.push(format!("msgid {}", Self::poify(singular)));
        if !entry.is_plural {
            let trans = entry.translations.first().map(String::as_str).unwrap_or("");
            let trans = Self::match_begin_and_end_newlines(trans, singular);
            po.push(format!("msgstr {}", Self::poify(&trans)));
        } else {
            let plural = entry.plural.as_deref().unwrap_or("");
            po.push(format!("msgid_plural {}", Self::poify(plural)));
            let default_pair = [String::new(), String::new()];
            let translations: &[String] = if entry.translations.is_empty() {
                &default_pair
            } else {
                &entry.translations
            };
            for (i, t) in translations.iter().enumerate() {
                let t = Self::match_begin_and_end_newlines(t, plural);
                po.push(format!("msgstr[{i}] {}", Self::poify(&t)));
            }
        }
        Some(po.join("\n"))
    }

    /// `PO::export_entries()`.
    pub fn export_entries(&self) -> String {
        self.gettext
            .base
            .entries
            .iter()
            .map(|(_, e)| Self::export_entry(e).unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// `PO::export( $include_headers = true )`.
    pub fn export(&self, include_headers: bool) -> String {
        let mut res = String::new();
        if include_headers {
            res.push_str(&self.export_headers());
            res.push_str("\n\n");
        }
        res.push_str(&self.export_entries());
        res
    }

    /// `PO::export_to_file( $filename, $include_headers = true )`.
    pub fn export_to_file(&self, filename: &str, include_headers: bool) -> bool {
        let Ok(mut f) = File::create(filename) else {
            return false;
        };
        let export = self.export(include_headers);
        f.write_all(export.as_bytes()).is_ok()
    }

    /// `PO::is_final( $context )`.
    pub fn is_final(context: &str) -> bool {
        context == "msgstr" || context == "msgstr_plural"
    }

    /// `PO::add_comment_to_entry( &$entry, $po_comment_line )`.
    pub fn add_comment_to_entry(&self, entry: &mut TranslationEntry, po_comment_line: &str) {
        let first_two = po_comment_line.get(..2).unwrap_or(po_comment_line);
        let rest = po_comment_line.get(2..).unwrap_or("");
        let comment = php_trim(rest);
        if first_two == "#:" {
            for part in split_ascii_ws(comment) {
                entry.references.push(part.to_string());
            }
        } else if first_two == "#." {
            let joined = format!("{}\n{comment}", entry.extracted_comments);
            entry.extracted_comments = php_trim(&joined).to_string();
        } else if first_two == "#," {
            for part in split_comma_ws(comment) {
                entry.flags.push(part.to_string());
            }
        } else {
            let joined = format!("{}\n{comment}", entry.translator_comments);
            entry.translator_comments = php_trim(&joined).to_string();
        }
    }

    /// `PO::read_entry( $f, $lineno = 0 )`.
    pub fn read_entry<R: BufRead + Seek>(
        &self,
        f: &mut R,
        reader: &mut PoLineReader,
        mut lineno: usize,
    ) -> PoReadEntry {
        let mut entry = TranslationEntry::default();
        let mut context = "";
        let mut msgstr_index: usize = 0;

        loop {
            lineno += 1;
            let line = match reader.read_line(f, "read") {
                Ok(Some(l)) => l,
                Ok(None) => {
                    if Self::is_final(context) {
                        break;
                    } else if context.is_empty() {
                        return PoReadEntry::Eof;
                    } else {
                        return PoReadEntry::Error;
                    }
                }
                Err(_) => return PoReadEntry::Error,
            };
            if line == "\n" {
                continue;
            }
            let line = php_trim(&line);
            if line.starts_with('#') {
                if Self::is_final(context) {
                    let _ = reader.read_line(f, "put-back");
                    lineno -= 1;
                    break;
                }
                if !context.is_empty() && context != "comment" {
                    return PoReadEntry::Error;
                }
                self.add_comment_to_entry(&mut entry, line);
            } else if let Some(quoted) = strip_keyword_quoted(line, "msgctxt") {
                if Self::is_final(context) {
                    let _ = reader.read_line(f, "put-back");
                    lineno -= 1;
                    break;
                }
                if !context.is_empty() && context != "comment" {
                    return PoReadEntry::Error;
                }
                context = "msgctxt";
                let unp = Self::unpoify(quoted);
                entry.context = Some(format!("{}{unp}", entry.context.unwrap_or_default()));
            } else if let Some(quoted) = strip_keyword_quoted(line, "msgid") {
                if Self::is_final(context) {
                    let _ = reader.read_line(f, "put-back");
                    lineno -= 1;
                    break;
                }
                if !context.is_empty() && context != "msgctxt" && context != "comment" {
                    return PoReadEntry::Error;
                }
                context = "msgid";
                let unp = Self::unpoify(quoted);
                entry.singular = Some(format!("{}{unp}", entry.singular.unwrap_or_default()));
            } else if let Some(quoted) = strip_keyword_quoted(line, "msgid_plural") {
                if context != "msgid" {
                    return PoReadEntry::Error;
                }
                context = "msgid_plural";
                entry.is_plural = true;
                let unp = Self::unpoify(quoted);
                entry.plural = Some(format!("{}{unp}", entry.plural.unwrap_or_default()));
            } else if let Some(quoted) = strip_keyword_quoted(line, "msgstr") {
                if context != "msgid" {
                    return PoReadEntry::Error;
                }
                context = "msgstr";
                entry.translations = vec![Self::unpoify(quoted)];
            } else if let Some((idx, quoted)) = strip_msgstr_plural(line) {
                if context != "msgid_plural" && context != "msgstr_plural" {
                    return PoReadEntry::Error;
                }
                context = "msgstr_plural";
                msgstr_index = idx;
                if entry.translations.len() <= idx {
                    entry.translations.resize(idx + 1, String::new());
                }
                entry.translations[idx] = Self::unpoify(quoted);
            } else if line.starts_with('"') && line.ends_with('"') && line.len() >= 2 {
                let unp = Self::unpoify(line);
                match context {
                    "msgid" => {
                        entry.singular =
                            Some(format!("{}{unp}", entry.singular.unwrap_or_default()));
                    }
                    "msgctxt" => {
                        entry.context = Some(format!("{}{unp}", entry.context.unwrap_or_default()));
                    }
                    "msgid_plural" => {
                        entry.plural = Some(format!("{}{unp}", entry.plural.unwrap_or_default()));
                    }
                    "msgstr" => {
                        if entry.translations.is_empty() {
                            entry.translations.push(String::new());
                        }
                        entry.translations[0].push_str(&unp);
                    }
                    "msgstr_plural" => {
                        if entry.translations.len() <= msgstr_index {
                            entry.translations.resize(msgstr_index + 1, String::new());
                        }
                        entry.translations[msgstr_index].push_str(&unp);
                    }
                    _ => return PoReadEntry::Error,
                }
            } else {
                return PoReadEntry::Error;
            }
        }

        let have_translations = entry.translations.iter().any(|t| !t.is_empty());
        if !have_translations {
            entry.translations.clear();
        }

        PoReadEntry::Entry {
            entry: Box::new(entry),
            lineno,
        }
    }

    /// `PO::import_from_file( $filename )`.
    pub fn import_from_file(&mut self, filename: &str) -> bool {
        let Ok(file) = File::open(filename) else {
            return false;
        };
        let mut reader = BufReader::new(file);
        let mut line_reader = PoLineReader::new();
        let mut lineno = 0usize;
        let mut had_error = false;

        loop {
            match self.read_entry(&mut reader, &mut line_reader, lineno) {
                PoReadEntry::Eof => break,
                PoReadEntry::Error => {
                    had_error = true;
                    break;
                }
                PoReadEntry::Entry { entry, lineno: ln } => {
                    lineno = ln;
                    if entry.singular.as_deref() == Some("") {
                        let first = entry.translations.first().map(String::as_str).unwrap_or("");
                        let hdrs = self.gettext.make_headers(first);
                        self.gettext.set_headers(&hdrs);
                    } else {
                        self.gettext.base.add_entry(*entry);
                    }
                }
            }
        }
        let _ = line_reader.read_line(&mut reader, "clear");
        if had_error {
            return false;
        }
        if self.gettext.base.headers.is_empty() && self.gettext.base.entries.is_empty() {
            return false;
        }
        true
    }
}

fn strip_keyword_quoted<'a>(line: &'a str, kw: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(kw)?;
    let ws = rest.bytes().take_while(|b| b.is_ascii_whitespace()).count();
    if ws == 0 {
        return None;
    }
    let after = &rest[ws..];
    if after.starts_with('"')
        && let Some(last_q) = after.rfind('"')
        && last_q > 0
    {
        return Some(&after[..=last_q]);
    }
    None
}

fn strip_msgstr_plural(line: &str) -> Option<(usize, &str)> {
    let rest = line.strip_prefix("msgstr[")?;
    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let idx: usize = rest[..digits].parse().ok()?;
    if idx > 64 {
        return None;
    }
    let rest = rest[digits..].strip_prefix(']')?;
    let ws = rest.bytes().take_while(|b| b.is_ascii_whitespace()).count();
    if ws == 0 {
        return None;
    }
    let after = &rest[ws..];
    if after.starts_with('"')
        && let Some(last_q) = after.rfind('"')
        && last_q > 0
    {
        return Some((idx, &after[..=last_q]));
    }
    None
}

fn split_ascii_ws(s: &str) -> Vec<&str> {
    // Matches PHP preg_split('/\s+/', $comment)
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut start = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            out.push(&s[start..i]);
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            start = i;
        } else {
            i += 1;
        }
    }
    out.push(&s[start..]);
    out
}

fn split_comma_ws(s: &str) -> Vec<&str> {
    // Matches PHP preg_split('/,\s*/', $comment)
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut start = 0usize;
    while i < bytes.len() {
        if bytes[i] == b',' {
            out.push(&s[start..i]);
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            start = i;
        } else {
            i += 1;
        }
    }
    out.push(&s[start..]);
    out
}

/// Faithful port of PHP's `wordwrap($text, $width, "\n", false)`.
fn php_wordwrap(text: &str, width: usize) -> String {
    if text.is_empty() || width == 0 {
        return text.to_string();
    }
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut out = Vec::with_capacity(len + 16);
    let mut linestart = 0usize;
    let mut lastspace: Option<usize> = None;
    let mut current = 0usize;

    while current < len {
        if bytes[current] == b'\n' {
            out.extend_from_slice(&bytes[linestart..=current]);
            linestart = current + 1;
            lastspace = None;
        } else if bytes[current] == b' ' {
            if current - linestart >= width {
                out.extend_from_slice(&bytes[linestart..current]);
                out.push(b'\n');
                linestart = current + 1;
                lastspace = None;
            } else {
                lastspace = Some(current);
            }
        } else if current - linestart >= width
            && let Some(ls) = lastspace
            && ls > linestart
        {
            out.extend_from_slice(&bytes[linestart..ls]);
            out.push(b'\n');
            linestart = ls + 1;
            lastspace = None;
        }
        current += 1;
    }
    if linestart < len {
        out.extend_from_slice(&bytes[linestart..len]);
    }
    String::from_utf8_lossy(&out).into_owned()
}
