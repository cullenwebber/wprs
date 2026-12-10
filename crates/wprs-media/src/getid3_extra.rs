//! Remaining `getid3_lib` methods (`wp-includes/ID3/getid3.lib.php`):
//! `XML2array`, `SimpleXMLelement2array`, `hash_data`, `CopyFileParts`,
//! `iconv_fallback`, `GetDataImageSize`, `CopyTagsToComments`,
//! `IncludeDependency`, `getFileSizeSyscall`, `truepath`.

use crate::getid3_lib::{
    self as glib, Thrown, iconv_fallback_iso88591_utf8, iconv_fallback_iso88591_utf16,
    iconv_fallback_iso88591_utf16be, iconv_fallback_iso88591_utf16le, iconv_fallback_utf8_utf16,
    iconv_fallback_utf8_utf16be, iconv_fallback_utf8_utf16le, iconv_fallback_utf16_iso88591,
    iconv_fallback_utf16_utf8, iconv_fallback_utf16be_iso88591, iconv_fallback_utf16be_utf8,
    iconv_fallback_utf16le_iso88591, iconv_fallback_utf16le_utf8, multi_byte_char_string2html,
};
use md5::{Digest as Md5Digest, Md5};
use sha1::Sha1;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use wprs_php::{Key, PhpArray, Value};

pub type R<T> = Result<T, Thrown>;

pub const FREAD_BUFFER_SIZE: usize = 32768;

fn key(s: &str) -> Key {
    Key::String(s.as_bytes().to_vec())
}

fn s(b: &[u8]) -> Value {
    Value::String(b.to_vec())
}

fn php_trim(b: &[u8]) -> &[u8] {
    let ws = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let a = b.iter().position(|c| !ws(c)).unwrap_or(b.len());
    let z = b.iter().rposition(|c| !ws(c)).map_or(a, |i| i + 1);
    &b[a..z]
}

fn is_php_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::Int(i) => *i == 0,
        Value::Float(f) => *f == 0.0,
        Value::String(b) => b.is_empty() || b == b"0",
        Value::Array(a) => a.iter().next().is_none(),
        Value::Object { .. } => false,
    }
}

/// `getid3_lib::SimpleXMLelement2array( $XMLobject )`
pub fn simple_xml_element2array(val: &Value) -> Value {
    match val {
        Value::Array(arr) => {
            let mut out = PhpArray::new();
            for (k, v) in arr.iter() {
                out.insert(k.clone(), simple_xml_element2array(v));
            }
            Value::Array(out)
        }
        other => other.clone(),
    }
}

/// `getid3_lib::XML2array( $XMLstring )`
pub fn xml2array(xml_str: &[u8]) -> Value {
    let Ok(text) = std::str::from_utf8(xml_str) else {
        return Value::Bool(false);
    };
    let mut p = XmlParser { s: text, pos: 0 };
    match p.parse_doc() {
        Some(v) => simple_xml_element2array(&v),
        None => Value::Bool(false),
    }
}

struct XmlParser<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> XmlParser<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.pos..]
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.rest().chars().next() {
            if c.is_ascii_whitespace() {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
    }

    fn skip_misc(&mut self) -> bool {
        loop {
            self.skip_ws();
            if self.rest().starts_with("<?") {
                let Some(end) = self.rest().find("?>") else {
                    return false;
                };
                self.pos += end + 2;
            } else if self.rest().starts_with("<!--") {
                let Some(end) = self.rest().find("-->") else {
                    return false;
                };
                self.pos += end + 3;
            } else {
                return true;
            }
        }
    }

    fn parse_doc(&mut self) -> Option<Value> {
        if !self.skip_misc() {
            return None;
        }
        let (_, elem) = self.parse_element(true)?;
        if !self.skip_misc() || !self.rest().is_empty() {
            return None;
        }
        // SimpleXMLElement root always becomes an array of its vars (even if empty/text-only).
        match elem {
            Value::Array(a) => Some(Value::Array(a)),
            Value::String(txt) => {
                let mut a = PhpArray::new();
                if !txt.is_empty() {
                    a.insert(Key::Int(0), Value::String(txt));
                }
                Some(Value::Array(a))
            }
            other => Some(other),
        }
    }

    fn parse_name(&mut self) -> Option<&'a str> {
        let start = self.pos;
        for (i, c) in self.rest().char_indices() {
            let ok = if i == 0 {
                c.is_ascii_alphabetic() || c == '_' || c == ':'
            } else {
                c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')
            };
            if !ok {
                break;
            }
            self.pos = start + i + c.len_utf8();
        }
        if self.pos > start {
            Some(&self.s[start..self.pos])
        } else {
            None
        }
    }

    fn parse_element(&mut self, is_root: bool) -> Option<(&'a str, Value)> {
        self.parse_element_depth(is_root, 0)
    }

    fn parse_element_depth(&mut self, is_root: bool, depth: usize) -> Option<(&'a str, Value)> {
        const MAX_XML_DEPTH: usize = 64;
        if depth >= MAX_XML_DEPTH {
            return None;
        }
        if !self.rest().starts_with('<')
            || self.rest().starts_with("</")
            || self.rest().starts_with("<!")
            || self.rest().starts_with("<?")
        {
            return None;
        }
        self.pos += 1;
        let name = self.parse_name()?;
        let mut attrs = PhpArray::new();
        loop {
            self.skip_ws();
            if self.rest().starts_with("/>") {
                self.pos += 2;
                let mut out = PhpArray::new();
                if attrs.iter().next().is_some() {
                    out.insert(key("@attributes"), Value::Array(attrs));
                }
                return Some((name, Value::Array(out)));
            }
            if self.rest().starts_with('>') {
                self.pos += 1;
                break;
            }
            let aname = self.parse_name()?;
            self.skip_ws();
            if !self.rest().starts_with('=') {
                return None;
            }
            self.pos += 1;
            self.skip_ws();
            let quote = self.rest().chars().next()?;
            if quote != '"' && quote != '\'' {
                return None;
            }
            self.pos += 1;
            let end = self.rest().find(quote)?;
            let aval = xml_unescape(&self.rest()[..end]);
            self.pos += end + 1;
            attrs.insert(
                Key::from_bytes(aname.as_bytes().to_vec()),
                s(aval.as_bytes()),
            );
        }

        let mut children: Vec<(&str, Value)> = Vec::new();
        let mut text_buf = String::new();
        loop {
            if self.rest().is_empty() {
                return None;
            }
            if self.rest().starts_with("</") {
                self.pos += 2;
                let close = self.parse_name()?;
                if close != name {
                    return None;
                }
                self.skip_ws();
                if !self.rest().starts_with('>') {
                    return None;
                }
                self.pos += 1;
                break;
            }
            if self.rest().starts_with("<!--") {
                let end = self.rest().find("-->")?;
                self.pos += end + 3;
                continue;
            }
            if self.rest().starts_with("<![CDATA[") {
                self.pos += 9;
                let end = self.rest().find("]]>")?;
                // Without LIBXML_NOCDATA, SimpleXMLElement does not surface CDATA in get_object_vars().
                self.pos += end + 3;
                continue;
            }
            if self.rest().starts_with('<') {
                let child = self.parse_element_depth(false, depth + 1)?;
                children.push(child);
                continue;
            }
            let next_lt = self.rest().find('<').unwrap_or(self.rest().len());
            text_buf.push_str(&xml_unescape(&self.rest()[..next_lt]));
            self.pos += next_lt;
        }

        if children.is_empty() {
            if !text_buf.is_empty() && (!is_root || attrs.iter().next().is_none()) {
                return Some((name, s(text_buf.as_bytes())));
            }
            if attrs.iter().next().is_none() {
                return Some((name, Value::Array(PhpArray::new())));
            }
        }

        let mut out = PhpArray::new();
        if attrs.iter().next().is_some() {
            out.insert(key("@attributes"), Value::Array(attrs));
        }
        // Group children by tag name, preserving order; duplicates become indexed arrays.
        let mut order: Vec<String> = Vec::new();
        let mut groups: std::collections::HashMap<String, Vec<Value>> =
            std::collections::HashMap::new();
        for (cname, cval) in children {
            let entry = groups.entry(cname.to_string()).or_insert_with(|| {
                order.push(cname.to_string());
                Vec::new()
            });
            entry.push(cval);
        }
        for cname in order {
            let mut vals = groups.remove(&cname).unwrap_or_default();
            let k = Key::from_bytes(cname.into_bytes());
            if vals.len() == 1 {
                out.insert(k, vals.remove(0));
            } else {
                let mut list = PhpArray::new();
                for (i, v) in vals.into_iter().enumerate() {
                    list.insert(Key::Int(i as i64), v);
                }
                out.insert(k, Value::Array(list));
            }
        }
        Some((name, Value::Array(out)))
    }
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// `getid3_lib::hash_data( $file, $offset, $end, $algorithm )`
pub fn hash_data(file: &[u8], offset: i64, end: i64, algorithm: &[u8]) -> R<Value> {
    if !glib::int_value_supported(&Value::Int(end)) {
        return Ok(Value::Bool(false));
    }
    if algorithm != b"md5" && algorithm != b"sha1" {
        return Err(Thrown::new(
            "getid3_exception",
            format!(
                "Invalid algorithm ({}) in self::hash_data()",
                String::from_utf8_lossy(algorithm)
            ),
        ));
    }
    let path = String::from_utf8_lossy(file);
    let mut fp = File::open(path.as_ref()).map_err(|e| Thrown::new("Exception", e.to_string()))?;
    let _ = fp.seek(SeekFrom::Start(offset.max(0) as u64));
    let mut remaining = (end - offset).max(0) as usize;
    let mut buf = vec![0u8; FREAD_BUFFER_SIZE];
    if algorithm == b"md5" {
        let mut h = Md5::new();
        while remaining > 0 {
            let want = remaining.min(FREAD_BUFFER_SIZE);
            let n = fp.read(&mut buf[..want]).unwrap_or(0);
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            remaining = remaining.saturating_sub(FREAD_BUFFER_SIZE);
        }
        let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Ok(s(hex.as_bytes()))
    } else {
        let mut h = Sha1::new();
        while remaining > 0 {
            let want = remaining.min(FREAD_BUFFER_SIZE);
            let n = fp.read(&mut buf[..want]).unwrap_or(0);
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            remaining = remaining.saturating_sub(FREAD_BUFFER_SIZE);
        }
        let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Ok(s(hex.as_bytes()))
    }
}

/// `getid3_lib::CopyFileParts( $filename_source, $filename_dest, $offset, $length )`
pub fn copy_file_parts(src: &[u8], dst: &[u8], offset: i64, length: i64) -> R<bool> {
    let src_s = String::from_utf8_lossy(src);
    let dst_s = String::from_utf8_lossy(dst);
    let src_path = Path::new(src_s.as_ref());
    if !src_path.is_file() {
        return Err(Thrown::new(
            "Exception",
            format!("failed to open file for reading {src_s}"),
        ));
    }
    let mut fp_src = File::open(src_path).map_err(|_| {
        Thrown::new(
            "Exception",
            format!("failed to open file for reading {src_s}"),
        )
    })?;
    let mut fp_dest = File::create(dst_s.as_ref()).map_err(|_| {
        Thrown::new(
            "Exception",
            format!("failed to create file for writing {dst_s}"),
        )
    })?;
    if offset < 0 || fp_src.seek(SeekFrom::Start(offset as u64)).is_err() {
        return Err(Thrown::new(
            "Exception",
            format!("failed to seek to offset {offset} in {src_s}"),
        ));
    }
    let mut left = length.max(0) as usize;
    let mut buf = vec![0u8; FREAD_BUFFER_SIZE];
    while left > 0 {
        let want = left.min(FREAD_BUFFER_SIZE);
        let n = fp_src.read(&mut buf[..want]).unwrap_or(0);
        if n == 0 {
            break;
        }
        let _ = fp_dest.write_all(&buf[..n]);
        left -= n;
    }
    Ok(true)
}

/// `getid3_lib::iconv_fallback( $in_charset, $out_charset, $string )`
pub fn iconv_fallback(in_charset: &[u8], out_charset: &[u8], string: &[u8]) -> Vec<u8> {
    if in_charset == out_charset {
        return string.to_vec();
    }
    let in_up = String::from_utf8_lossy(in_charset).to_ascii_uppercase();
    let out_up = String::from_utf8_lossy(out_charset).to_ascii_uppercase();
    let mut input = string.to_vec();
    if in_up == "UTF-16" && !input.starts_with(&[0xFE, 0xFF]) && !input.starts_with(&[0xFF, 0xFE]) {
        let mut prefixed = vec![0xFF, 0xFE];
        prefixed.extend_from_slice(&input);
        input = prefixed;
    }
    if in_up == "UTF-16" && out_up == "UTF-8" && (input == [0xFF, 0xFE] || input == [0xFE, 0xFF]) {
        return Vec::new();
    }

    let v = s(&input);
    let no_bom = Value::Bool(false);
    let converted: Option<Vec<u8>> = match (in_up.as_str(), out_up.as_str()) {
        ("ISO-8859-1", "UTF-8") => iconv_fallback_iso88591_utf8(&v, &no_bom).ok(),
        ("ISO-8859-1", "UTF-16") => iconv_fallback_iso88591_utf16(&v).ok(),
        ("ISO-8859-1", "UTF-16BE") => iconv_fallback_iso88591_utf16be(&v, &no_bom).ok(),
        ("ISO-8859-1", "UTF-16LE") => iconv_fallback_iso88591_utf16le(&v, &no_bom).ok(),
        ("UTF-8", "ISO-8859-1") => {
            let text = String::from_utf8_lossy(&input);
            Some(
                text.chars()
                    .map(|c| if (c as u32) <= 0xFF { c as u8 } else { b'?' })
                    .collect(),
            )
        }
        ("UTF-8", "ASCII") => {
            let text = String::from_utf8_lossy(&input);
            Some(
                text.chars()
                    .map(|c| if (c as u32) < 128 { c as u8 } else { b'?' })
                    .collect(),
            )
        }
        ("ASCII", "UTF-8") | ("ASCII", "ISO-8859-1") => Some(
            input
                .iter()
                .map(|&b| if b < 128 { b } else { b'?' })
                .collect(),
        ),
        ("UTF-8", "UTF-16") => iconv_fallback_utf8_utf16(&v).ok(),
        ("UTF-8", "UTF-16BE") => iconv_fallback_utf8_utf16be(&v, &no_bom).ok(),
        ("UTF-8", "UTF-16LE") => iconv_fallback_utf8_utf16le(&v, &no_bom).ok(),
        ("UTF-16", "ISO-8859-1") => iconv_fallback_utf16_iso88591(&v)
            .ok()
            .map(|x| x.to_string_bytes()),
        ("UTF-16", "UTF-8") => iconv_fallback_utf16_utf8(&v)
            .ok()
            .map(|x| x.to_string_bytes()),
        ("UTF-16LE", "ISO-8859-1") => iconv_fallback_utf16le_iso88591(&v).ok(),
        ("UTF-16LE", "UTF-8") => iconv_fallback_utf16le_utf8(&v).ok(),
        ("UTF-16BE", "ISO-8859-1") => iconv_fallback_utf16be_iso88591(&v).ok(),
        ("UTF-16BE", "UTF-8") => iconv_fallback_utf16be_utf8(&v).ok(),
        _ => None,
    };

    match converted {
        Some(mut c) if !c.is_empty() && c != b"0" => {
            if out_charset == b"ISO-8859-1" {
                while c.ends_with(&[0]) {
                    c.pop();
                }
            }
            c
        }
        _ => input,
    }
}

/// `getid3_lib::GetDataImageSize( $imgData, &$imageinfo = array() )`
pub fn get_data_image_size(img_data: &[u8]) -> Value {
    type ImageMeta = (u32, u32, i64, Option<i64>, Option<i64>, &'static str);
    // Match PHP's getimagesizefromstring() for PNG, GIF, JPEG, WebP.
    let parsed: Option<ImageMeta> =
        if img_data.len() >= 24 && img_data.starts_with(b"\x89PNG\r\n\x1a\n") {
            let w = u32::from_be_bytes([img_data[16], img_data[17], img_data[18], img_data[19]]);
            let h = u32::from_be_bytes([img_data[20], img_data[21], img_data[22], img_data[23]]);
            let bits = i64::from(img_data[24.min(img_data.len() - 1)]);
            Some((w, h, 3, Some(bits), None, "image/png"))
        } else if img_data.len() >= 10
            && (img_data.starts_with(b"GIF87a") || img_data.starts_with(b"GIF89a"))
        {
            let w = u32::from(u16::from_le_bytes([img_data[6], img_data[7]]));
            let h = u32::from(u16::from_le_bytes([img_data[8], img_data[9]]));
            let packed = img_data[10.min(img_data.len() - 1)];
            let bits = i64::from((packed & 0x07) + 1);
            Some((w, h, 1, Some(bits), Some(3), "image/gif"))
        } else if img_data.len() >= 4 && img_data[0] == 0xFF && img_data[1] == 0xD8 {
            // JPEG: scan SOF0..SOF3 / SOF5..SOF7 / SOF9..SOF11 / SOF13..SOF15
            let mut i = 2;
            let mut found = None;
            while i + 4 <= img_data.len() {
                if img_data[i] != 0xFF {
                    break;
                }
                while i < img_data.len() && img_data[i] == 0xFF {
                    i += 1;
                }
                if i >= img_data.len() {
                    break;
                }
                let marker = img_data[i];
                i += 1;
                if marker == 0xD9 || marker == 0xDA {
                    break;
                }
                if i + 2 > img_data.len() {
                    break;
                }
                let len = usize::from(u16::from_be_bytes([img_data[i], img_data[i + 1]]));
                if len < 2 || i + len > img_data.len() {
                    break;
                }
                if matches!(
                    marker,
                    0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
                ) && len >= 8
                {
                    let bits = i64::from(img_data[i + 2]);
                    let h = u32::from(u16::from_be_bytes([img_data[i + 3], img_data[i + 4]]));
                    let w = u32::from(u16::from_be_bytes([img_data[i + 5], img_data[i + 6]]));
                    let channels = i64::from(img_data[i + 7]);
                    found = Some((w, h, 2, Some(bits), Some(channels), "image/jpeg"));
                    break;
                }
                i += len;
            }
            found
        } else {
            None
        };

    let Some((w, h, img_type, bits, channels, mime)) = parsed else {
        return Value::Bool(false);
    };
    let mut arr = PhpArray::new();
    arr.insert(Key::Int(0), Value::Int(i64::from(w)));
    arr.insert(Key::Int(1), Value::Int(i64::from(h)));
    arr.insert(Key::Int(2), Value::Int(img_type));
    arr.insert(
        Key::Int(3),
        s(format!("width=\"{w}\" height=\"{h}\"").as_bytes()),
    );
    if let Some(b) = bits {
        arr.insert(key("bits"), Value::Int(b));
    }
    if let Some(c) = channels {
        arr.insert(key("channels"), Value::Int(c));
    }
    arr.insert(key("mime"), s(mime.as_bytes()));
    // Note: getID3 intentionally swaps height/width here (getid3.lib.php:1518-1519).
    arr.insert(key("height"), Value::Int(i64::from(w)));
    arr.insert(key("width"), Value::Int(i64::from(h)));
    Value::Array(arr)
}

/// `getid3_lib::CopyTagsToComments( &$ThisFileInfo, $option_tags_html = true )`
pub fn copy_tags_to_comments(info: &mut PhpArray, option_tags_html: bool) -> R<bool> {
    let Some(Value::Array(mut tags)) = info.get(&key("tags")).cloned() else {
        return Ok(true);
    };
    if tags.iter().next().is_none() {
        return Ok(true);
    }

    for last_type in ["id3v1", "riff"] {
        let k = key(last_type);
        if let Some(v) = tags.get(&k).cloned() {
            tags.remove(&k);
            tags.insert(k, v);
        }
    }
    info.insert(key("tags"), Value::Array(tags.clone()));

    let mut comments = match info.get(&key("comments")) {
        Some(Value::Array(a)) => a.clone(),
        _ => PhpArray::new(),
    };
    let encoding = info
        .get(&key("encoding"))
        .map(Value::to_string_bytes)
        .unwrap_or_else(|| b"UTF-8".to_vec());
    let id3v1_enc = match info.get(&key("id3v1")) {
        Some(Value::Array(a)) => a
            .get(&key("encoding"))
            .map(Value::to_string_bytes)
            .unwrap_or_else(|| b"ISO-8859-1".to_vec()),
        _ => b"ISO-8859-1".to_vec(),
    };

    for (tagtype_k, tagarray_v) in tags.iter() {
        let tagtype = match tagtype_k {
            Key::String(b) => b.as_slice(),
            Key::Int(_) => b"",
        };
        let Value::Array(tagarray) = tagarray_v else {
            continue;
        };
        for (tagname_k, tagdata_v) in tagarray.iter() {
            let Value::Array(tagdata) = tagdata_v else {
                continue;
            };
            for (item_k, val) in tagdata.iter() {
                if is_php_empty(val) {
                    continue;
                }
                let mut skip = false;
                let existing_empty = match comments.get(tagname_k) {
                    Some(Value::Array(a)) => a.iter().next().is_none(),
                    _ => true,
                };
                if !existing_empty {
                    if tagtype == b"id3v1" {
                        let val_b = val.to_string_bytes();
                        let val_trim = php_trim(&val_b);
                        let new_len = val_trim.len();
                        if let Some(Value::Array(ex_arr)) = comments.get(tagname_k) {
                            for (_, ex_v) in ex_arr.iter() {
                                let ex_b = ex_v.to_string_bytes();
                                let old_len = php_trim(&ex_b).len();
                                if new_len <= old_len
                                    && ex_b.get(..new_len).is_some_and(|p| p == val_trim)
                                {
                                    skip = true;
                                    break;
                                }
                                let conv = iconv_fallback(&encoding, &id3v1_enc, &ex_b);
                                let trunc = &conv[..conv.len().min(30)];
                                if val_trim == php_trim(trunc) {
                                    skip = true;
                                    break;
                                }
                            }
                        }
                    } else if !matches!(val, Value::Array(_)) {
                        let val_b = val.to_string_bytes();
                        let val_trim = php_trim(&val_b).to_vec();
                        let new_len = val_trim.len();
                        let new_mb = String::from_utf8_lossy(&val_trim).chars().count();
                        let ascii_val = iconv_fallback(b"UTF-8", b"ASCII", &val_b);
                        if let Some(Value::Array(mut ex_arr)) = comments.get(tagname_k).cloned() {
                            let mut replaced = false;
                            let mut rep_key = None;
                            for (ek, ex_v) in ex_arr.iter() {
                                let ex_b = ex_v.to_string_bytes();
                                let old_len = php_trim(&ex_b).len();
                                let old_mb =
                                    String::from_utf8_lossy(php_trim(&ex_b)).chars().count();
                                if new_mb == old_mb && ex_b == ascii_val {
                                    rep_key = Some(ek.clone());
                                    replaced = true;
                                    break;
                                }
                                if ex_b.len() > 10
                                    && new_len > old_len
                                    && val_trim.starts_with(&ex_b)
                                {
                                    rep_key = Some(ek.clone());
                                    replaced = true;
                                    break;
                                }
                            }
                            if replaced && let Some(rk) = rep_key {
                                ex_arr.insert(rk, Value::String(val_trim));
                                comments.insert(tagname_k.clone(), Value::Array(ex_arr));
                            }
                        }
                    }
                }
                if skip {
                    continue;
                }
                let already_in = if matches!(val, Value::Array(_)) {
                    false
                } else {
                    let t = php_trim(&val.to_string_bytes()).to_vec();
                    match comments.get(tagname_k) {
                        Some(Value::Array(ex)) => ex.iter().any(|(_, v)| {
                            !matches!(v, Value::Array(_)) && v.to_string_bytes() == t
                        }),
                        _ => false,
                    }
                };
                if !already_in {
                    let stored = match val {
                        Value::String(b) => Value::String(php_trim(b).to_vec()),
                        other => other.clone(),
                    };
                    let mut list = match comments.get(tagname_k) {
                        Some(Value::Array(a)) => a.clone(),
                        _ => PhpArray::new(),
                    };
                    let is_int_like = match item_k {
                        Key::Int(_) => true,
                        Key::String(b) => !b.is_empty() && b.iter().all(u8::is_ascii_digit),
                    };
                    if !is_int_like {
                        list.insert(item_k.clone(), stored);
                    } else {
                        let next = list
                            .iter()
                            .filter_map(|(k, _)| match k {
                                Key::Int(i) => Some(*i),
                                Key::String(_) => None,
                            })
                            .max()
                            .map_or(0, |m| m + 1);
                        list.insert(Key::Int(next), stored);
                    }
                    comments.insert(tagname_k.clone(), Value::Array(list));
                }
            }
        }
    }

    if comments.iter().next().is_some() {
        for (bad, good) in [("tracknumber", "track_number"), ("track", "track_number")] {
            let bk = key(bad);
            let gk = key(good);
            if let Some(v) = comments.get(&bk).cloned()
                && comments.get(&gk).is_none()
            {
                comments.insert(gk, v);
                comments.remove(&bk);
            }
        }
    }
    if comments.iter().next().is_some() {
        info.insert(key("comments"), Value::Array(comments.clone()));
    }

    if option_tags_html && comments.iter().next().is_some() {
        let mut comments_html = match info.get(&key("comments_html")) {
            Some(Value::Array(a)) => a.clone(),
            _ => PhpArray::new(),
        };
        for (field_k, values_v) in comments.iter() {
            if matches!(field_k, Key::String(b) if b == b"picture") {
                continue;
            }
            let Value::Array(values) = values_v else {
                continue;
            };
            let mut field_arr = PhpArray::new();
            for (idx, v) in values.iter() {
                if matches!(v, Value::Array(_)) {
                    field_arr.insert(idx.clone(), v.clone());
                } else {
                    let html = multi_byte_char_string2html(v, &s(&encoding))?;
                    let cleaned = String::from_utf8_lossy(&html).replace("&#0;", "");
                    field_arr.insert(idx.clone(), s(cleaned.as_bytes()));
                }
            }
            comments_html.insert(field_k.clone(), Value::Array(field_arr));
        }
        if comments_html.iter().next().is_some() {
            info.insert(key("comments_html"), Value::Array(comments_html));
        }
    }

    Ok(true)
}

/// `getid3_lib::IncludeDependency( $filename, $sourcefile, $DieOnFailure = false )`
pub fn include_dependency(
    filename: &[u8],
    sourcefile: &[u8],
    die_on_failure: bool,
    errors: &mut Vec<Vec<u8>>,
) -> R<bool> {
    let fname_s = String::from_utf8_lossy(filename);
    if Path::new(fname_s.as_ref()).exists() {
        return Ok(true);
    }
    let src_s = String::from_utf8_lossy(sourcefile);
    let base = Path::new(src_s.as_ref())
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let msg = format!("{base} depends on {fname_s}, which is missing");
    if die_on_failure {
        return Err(Thrown::new("Exception", msg));
    }
    errors.push(msg.into_bytes());
    Ok(false)
}

/// `getid3_lib::getFileSizeSyscall( $path )`
pub fn get_file_size_syscall(path: &[u8]) -> Value {
    let p = String::from_utf8_lossy(path);
    match std::fs::metadata(p.as_ref()) {
        Ok(m) if m.is_file() => Value::Float(m.len() as f64),
        _ => Value::Bool(false),
    }
}

/// `getid3_lib::truepath( $filename )`
pub fn truepath(filename: &[u8]) -> Value {
    let f = String::from_utf8_lossy(filename);
    let bytes = f.as_bytes();
    let is_unc = bytes.len() >= 3
        && ((bytes[0] == b'\\' && bytes[1] == b'\\') || (bytes[0] == b'/' && bytes[1] == b'/'))
        && bytes[2].is_ascii_alphanumeric();
    if is_unc {
        let norm = f.replace('\\', "/");
        let mut good: Vec<&str> = Vec::new();
        for part in norm.split('/') {
            if part == "." {
                continue;
            }
            if part == ".." {
                if good.pop().is_none() {
                    return Value::Bool(false);
                }
            } else {
                good.push(part);
            }
        }
        return s(good.join("/").as_bytes());
    }
    match std::fs::canonicalize(f.as_ref()) {
        Ok(p) => s(p.to_string_lossy().as_bytes()),
        Err(_) => Value::Bool(false),
    }
}
