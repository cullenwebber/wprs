//! wp_read_image_metadata() (wp-admin/includes/image.php) over the parts of
//! PHP's getimagesize() APP13 capture, iptcparse() and exif_read_data()
//! that it reads: the IPTC datasets 2#005..2#120, the IFD0 and Exif IFD
//! tags below, and wp_get_image_alttext()'s XMP lookup.
use crate::MediaError;
use crate::image::{IMAGETYPE_JPEG, ImageSize, MetaValue};

fn unsupported<T>(what: &str) -> Result<T, MediaError> {
    Err(MediaError::Unsupported(what.into()))
}

/// The JPEG marker segments before the scan: (marker, payload).
fn jpeg_segments(data: &[u8]) -> Result<Vec<(u8, &[u8])>, MediaError> {
    let mut out = Vec::new();
    let mut at = 2;
    while at + 4 <= data.len() {
        if data[at] != 0xff {
            return unsupported("JPEG files with data between marker segments");
        }
        let marker = data[at + 1];
        if marker == 0xda || marker == 0xd9 {
            return Ok(out);
        }
        let length = usize::from(u16::from_be_bytes([data[at + 2], data[at + 3]]));
        if length < 2 || at + 2 + length > data.len() {
            return unsupported("truncated JPEG marker segments");
        }
        out.push((marker, &data[at + 4..at + 2 + length]));
        at += 2 + length;
    }
    unsupported("JPEG files without a scan")
}

/// iptcparse(): every 0x1C-tagged dataset as ("record#dataset", values).
/// iptcparse()'s result: ("record#dataset", values) in first-seen order.
type Iptc = Vec<(String, Vec<Vec<u8>>)>;

fn iptcparse(app13: &[u8]) -> Result<Iptc, MediaError> {
    let mut out: Iptc = Vec::new();
    // The first tag marker starts the IPTC block.
    let Some(mut at) = app13.iter().position(|b| *b == 0x1c) else {
        return Ok(out);
    };
    while at + 5 <= app13.len() {
        if app13[at] != 0x1c {
            break;
        }
        let record = app13[at + 1];
        let dataset = app13[at + 2];
        let length = usize::from(u16::from_be_bytes([app13[at + 3], app13[at + 4]]));
        if length & 0x8000 != 0 {
            return unsupported("extended IPTC datasets");
        }
        at += 5;
        if at + length > app13.len() {
            return unsupported("truncated IPTC datasets");
        }
        let key = format!("{record}#{dataset:03}");
        let value = app13[at..at + length].to_vec();
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some((_, values)) => values.push(value),
            None => out.push((key, vec![value])),
        }
        at += length;
    }
    Ok(out)
}

/// An exif_read_data() value as wp_read_image_metadata() sees it.
#[derive(Debug, Clone, PartialEq)]
enum Tag {
    Text(Vec<u8>),
    Int(i64),
    Ints(Vec<i64>),
}

/// One IFD's (tag, value) entries and its sub-IFD pointers.
type Ifd = (Vec<(u16, Tag)>, Vec<(u16, usize)>);

struct Tiff<'a> {
    data: &'a [u8],
    big: bool,
}

impl Tiff<'_> {
    fn u16(&self, at: usize) -> Result<usize, MediaError> {
        let b = self
            .data
            .get(at..at + 2)
            .ok_or_else(|| MediaError::Unsupported("truncated EXIF data".into()))?;
        Ok(usize::from(if self.big {
            u16::from_be_bytes([b[0], b[1]])
        } else {
            u16::from_le_bytes([b[0], b[1]])
        }))
    }
    fn u32(&self, at: usize) -> Result<usize, MediaError> {
        let b = self
            .data
            .get(at..at + 4)
            .ok_or_else(|| MediaError::Unsupported("truncated EXIF data".into()))?;
        let v = if self.big {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        };
        Ok(v as usize)
    }

    /// One IFD: (tag, value) for the tags read here, and the next IFD offset.
    fn ifd(&self, offset: usize) -> Result<Ifd, MediaError> {
        const MAX_IFD_ENTRIES: usize = 512;
        const MAX_TAG_INTS: usize = 256;
        let count = self.u16(offset)?;
        if count > MAX_IFD_ENTRIES {
            return unsupported("EXIF IFD with excessive tag count");
        }
        let mut tags = Vec::new();
        let mut pointers = Vec::new();
        for i in 0..count {
            let entry = offset
                .checked_add(2)
                .and_then(|v| v.checked_add(12usize.checked_mul(i)?))
                .ok_or_else(|| MediaError::Unsupported("EXIF offset overflow".into()))?;
            let tag = self.u16(entry)? as u16;
            let kind = self.u16(entry + 2)?;
            let n = self.u32(entry + 4)?;
            let unit = match kind {
                1 | 2 | 6 | 7 => 1usize,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                5 | 10 | 12 => 8,
                _ => return unsupported("EXIF tags of unknown formats"),
            };
            let size = unit
                .checked_mul(n)
                .ok_or_else(|| MediaError::Unsupported("EXIF tag size overflow".into()))?;
            let at = if size <= 4 {
                entry + 8
            } else {
                self.u32(entry + 8)?
            };
            let end_at = at
                .checked_add(size)
                .ok_or_else(|| MediaError::Unsupported("EXIF slice overflow".into()))?;
            let Some(bytes) = self.data.get(at..end_at) else {
                return unsupported("EXIF values outside the APP1 segment");
            };
            // Skip tags that WordPress's `wp_read_image_metadata` never reads before
            // decoding/allocating arrays (blocks overlapping-offset memory amplification).
            let interesting = matches!(
                tag,
                0x010e
                    | 0x0110
                    | 0x0112
                    | 0x013b
                    | 0x8298
                    | 0x829a
                    | 0x829d
                    | 0x8769
                    | 0x8825
                    | 0x8827
                    | 0x9004
                    | 0x920a
                    | 0x9286
                    | 0xa005
            );
            if !interesting {
                continue;
            }
            let value = match kind {
                2 => {
                    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
                    Tag::Text(bytes[..end].to_vec())
                }
                3 | 4 => {
                    if n > MAX_TAG_INTS {
                        return unsupported("EXIF integer array too large");
                    }
                    let mut ints = Vec::with_capacity(n);
                    for k in 0..n {
                        ints.push(if kind == 3 {
                            self.u16(at + 2 * k)? as i64
                        } else {
                            self.u32(at + 4 * k)? as i64
                        });
                    }
                    if ints.len() == 1 {
                        Tag::Int(ints[0])
                    } else {
                        Tag::Ints(ints)
                    }
                }
                5 => {
                    if n != 1 {
                        return unsupported("EXIF rational arrays");
                    }
                    let num = self.u32(at)?;
                    let den = self.u32(at + 4)?;
                    Tag::Text(format!("{num}/{den}").into_bytes())
                }
                7 => Tag::Text(bytes.to_vec()),
                _ => Tag::Text(Vec::new()),
            };
            match tag {
                // Exif, GPS and Interoperability IFD pointers.
                0x8769 | 0x8825 | 0xa005 => {
                    let Tag::Int(target) = value else {
                        return unsupported("EXIF IFD pointers that are not LONG");
                    };
                    pointers.push((tag, target as usize));
                }
                _ => tags.push((tag, value)),
            }
        }
        Ok((tags, pointers))
    }
}

/// The exif_read_data() keys wp_read_image_metadata() reads.
#[derive(Default)]
struct Exif {
    image_description: Option<Vec<u8>>,
    user_comment: Option<Vec<u8>>,
    artist: Option<Vec<u8>>,
    copyright: Option<Vec<u8>>,
    f_number: Option<Vec<u8>>,
    model: Option<Vec<u8>>,
    date_time_digitized: Option<Vec<u8>>,
    focal_length: Option<Vec<u8>>,
    iso: Option<Tag>,
    exposure_time: Option<Vec<u8>>,
    orientation: Option<i64>,
}

fn text(tag: Tag) -> Result<Vec<u8>, MediaError> {
    match tag {
        Tag::Text(t) => Ok(t),
        _ => unsupported("EXIF text tags stored as numbers"),
    }
}

/// exif_read_data() for an APP1 Exif segment.
fn exif_read_data(app1: &[u8]) -> Result<Exif, MediaError> {
    let mut exif = Exif::default();
    let Some(tiff) = app1.strip_prefix(b"Exif\0\0") else {
        return Ok(exif);
    };
    let big = match tiff.get(..2) {
        Some(b"II") => false,
        Some(b"MM") => true,
        _ => return unsupported("EXIF data without a TIFF header"),
    };
    let reader = Tiff { data: tiff, big };
    if reader.u16(2)? != 42 {
        return unsupported("EXIF data without a TIFF header");
    }
    let ifd0 = reader.u32(4)?;
    let (mut tags, pointers) = reader.ifd(ifd0)?;
    let count = reader.u16(ifd0)?;
    if reader.u32(ifd0 + 2 + 12 * count)? != 0 {
        return unsupported("EXIF thumbnails (IFD1)");
    }
    let mut seen_exif_ifd = false;
    for (tag, offset) in pointers {
        if tag != 0x8769 {
            return unsupported("EXIF GPS and interoperability data");
        }
        if seen_exif_ifd {
            return unsupported("duplicate EXIF IFD pointers");
        }
        seen_exif_ifd = true;
        let (exif_tags, nested) = reader.ifd(offset)?;
        if !nested.is_empty() {
            return unsupported("nested EXIF IFDs");
        }
        tags.extend(exif_tags);
    }
    for (tag, value) in tags {
        match tag {
            0x010e => exif.image_description = Some(text(value)?),
            0x0110 => exif.model = Some(text(value)?),
            0x0112 => match value {
                Tag::Int(n) => exif.orientation = Some(n),
                _ => return unsupported("EXIF orientation arrays"),
            },
            0x013b => exif.artist = Some(text(value)?),
            0x8298 => exif.copyright = Some(text(value)?),
            0x829a => exif.exposure_time = Some(text(value)?),
            0x829d => exif.f_number = Some(text(value)?),
            0x8827 => exif.iso = Some(value),
            0x9004 => exif.date_time_digitized = Some(text(value)?),
            0x920a => exif.focal_length = Some(text(value)?),
            0x9286 => {
                let raw = text(value)?;
                // exif_process_user_comment(): the ASCII character code.
                let Some(rest) = raw.strip_prefix(b"ASCII\0\0\0") else {
                    if raw.is_empty() {
                        continue;
                    }
                    return unsupported("EXIF user comments in other character codes");
                };
                let mut rest = rest.to_vec();
                while rest.last() == Some(&b' ') {
                    rest.pop();
                }
                let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
                exif.user_comment = Some(rest[..end].to_vec());
            }
            // XPComment and XPAuthor (the Comments and Author keys).
            0x9c9c | 0x9c9d => return unsupported("EXIF Windows XP comment tags"),
            _ => {}
        }
    }
    Ok(exif)
}

fn trim(value: &[u8]) -> Vec<u8> {
    // PHP trim(): " \t\n\r\0\x0B".
    let is_space = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let start = value
        .iter()
        .position(|b| !is_space(b))
        .unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|b| !is_space(b))
        .map_or(start, |e| e + 1);
    value[start..end].to_vec()
}

/// PHP empty() of a string.
fn empty(value: &[u8]) -> bool {
    value.is_empty() || value == b"0"
}

/// A PHP number as wp_exif_frac2dec() returns it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExifNumber {
    Int(i64),
    Float(f64),
}

/// PHP is_numeric() for the plain decimal forms EXIF writes.
fn numeric(text: &str) -> Option<ExifNumber> {
    let t = text.trim_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    if t.is_empty() {
        return None;
    }
    if let Ok(n) = t.parse::<i64>() {
        return Some(ExifNumber::Int(n));
    }
    if t.bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+'))
        && let Ok(f) = t.parse::<f64>()
    {
        return Some(ExifNumber::Float(f));
    }
    None
}

/// `wp_exif_frac2dec( $str )` for a string input.
pub fn wp_exif_frac2dec(value: &str) -> ExifNumber {
    if value.matches('/').count() != 1 {
        return match numeric(value) {
            Some(ExifNumber::Int(n)) => ExifNumber::Float(n as f64),
            Some(n) => n,
            None => ExifNumber::Int(0),
        };
    }
    let (num, den) = value.split_once('/').unwrap_or_default();
    let (Some(num), Some(den)) = (numeric(num), numeric(den)) else {
        return ExifNumber::Int(0);
    };
    let as_f = |n: ExifNumber| match n {
        ExifNumber::Int(i) => i as f64,
        ExifNumber::Float(f) => f,
    };
    if as_f(den) == 0.0 {
        return ExifNumber::Int(0);
    }
    // PHP's `/`: an int when both are ints and the division is exact.
    match (num, den) {
        (ExifNumber::Int(a), ExifNumber::Int(b)) if b != 0 && a % b == 0 => ExifNumber::Int(a / b),
        _ => ExifNumber::Float(as_f(num) / as_f(den)),
    }
}

/// wp_exif_frac2dec() of an exif_read_data() byte slice.
fn frac2dec(value: &[u8]) -> Result<ExifNumber, MediaError> {
    let value = std::str::from_utf8(value)
        .map_err(|_| MediaError::Unsupported("non-UTF-8 EXIF numbers".into()))?;
    Ok(wp_exif_frac2dec(value))
}

/// (string) of a PHP float with precision=14 (zend_gcvt).
pub fn php_float_string(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    if !value.is_finite() {
        return if value.is_nan() {
            "NAN".into()
        } else if value > 0.0 {
            "INF".into()
        } else {
            "-INF".into()
        };
    }
    let formatted = format!("{value:.13e}");
    let (mantissa, exponent) = formatted.split_once('e').unwrap_or((&formatted, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let negative = mantissa.starts_with('-');
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let sign = if negative { "-" } else { "" };
    // zend_gcvt(): scientific when decpt < -3 or decpt > precision.
    if !(-4..14).contains(&exponent) {
        let (first, rest) = digits.split_at(1);
        let rest = if rest.is_empty() {
            ".0".to_string()
        } else {
            format!(".{rest}")
        };
        let exp_sign = if exponent < 0 { "-" } else { "+" };
        return format!("{sign}{first}{rest}E{exp_sign}{}", exponent.abs());
    }
    if exponent < 0 {
        let zeros = "0".repeat((-exponent - 1) as usize);
        return format!("{sign}0.{zeros}{digits}");
    }
    let point = exponent as usize + 1;
    if digits.len() <= point {
        format!("{sign}{digits}{}", "0".repeat(point - digits.len()))
    } else {
        format!("{sign}{}.{}", &digits[..point], &digits[point..])
    }
}

fn number_string(n: ExifNumber) -> String {
    match n {
        ExifNumber::Int(i) => i.to_string(),
        ExifNumber::Float(f) => php_float_string(f),
    }
}

/// PHP round( $value, 2 ), always a float.
fn round2(n: ExifNumber) -> f64 {
    let f = match n {
        ExifNumber::Int(i) => i as f64,
        ExifNumber::Float(f) => f,
    };
    let scaled = f * 100.0;
    let rounded = scaled.round();
    // pre-rounding: values within an ulp of .5 round as PHP does.
    let rounded = if (scaled - scaled.trunc()).abs() == 0.5 {
        scaled.trunc() + scaled.signum()
    } else {
        rounded
    };
    rounded / 100.0
}

/// `wp_exif_date2ts( $str )`: converts an EXIF date (`Y:m:d H:i:s`) to a UTC
/// unix timestamp, returning `None` (PHP `false`) for invalid dates.
/// Matches PHP `strtotime("{$y}-{$m}-{$d} {$time}")`, which accepts days
/// 1..=31 and rolls overflow days (e.g. Feb 29 on non-leap years -> Mar 1).
pub fn wp_exif_date2ts(value: &str) -> Option<i64> {
    let trimmed = value.trim_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let mut parts = trimmed.split(' ');
    let date_part = parts.next()?;
    let time_part = parts.next()?;
    let mut dparts = date_part.split(':');
    let y_str = dparts.next()?;
    let m_str = dparts.next()?;
    let d_str = dparts.next()?;
    if y_str.len() != 4 || m_str.len() != 2 || d_str.len() != 2 {
        return None;
    }
    let y: i64 = y_str.parse().ok()?;
    let m: i64 = m_str.parse().ok()?;
    let d: i64 = d_str.parse().ok()?;
    let mut tparts = time_part.split(':');
    let hh: i64 = tparts.next()?.parse().ok()?;
    let mm: i64 = tparts.next()?.parse().ok()?;
    let ss: i64 = tparts.next()?.parse().ok()?;
    if tparts.next().is_some() {
        return None;
    }
    if !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
        || !(0..=23).contains(&hh)
        || !(0..=59).contains(&mm)
        || !(0..=59).contains(&ss)
    {
        return None;
    }
    let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// wp_exif_date2ts(): strtotime( 'Y-m-d H:i:s' ) in UTC, for the
/// "YYYY:MM:DD HH:MM:SS" form EXIF writes.
fn date2ts(value: &[u8]) -> Result<i64, MediaError> {
    let value = trim(value);
    let shape = value.len() == 19
        && value.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b':',
            10 => *b == b' ',
            13 | 16 => *b == b':',
            _ => b.is_ascii_digit(),
        });
    if !shape {
        return unsupported("EXIF dates in other formats");
    }
    let text = std::str::from_utf8(&value)
        .map_err(|_| MediaError::Unsupported("non-UTF-8 EXIF dates".into()))?;
    wp_exif_date2ts(text)
        .ok_or_else(|| MediaError::Unsupported("EXIF dates strtotime() would normalise".into()))
}

const NS_X: &str = "adobe:ns:meta/";
const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const NS_IPTC_CORE: &str = "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/";
const NS_XML: &str = "http://www.w3.org/XML/1998/namespace";

#[derive(Debug)]
struct XmlNode {
    ns: String,
    local: String,
    attrs: Vec<(String, String, String)>, // (ns, local, value)
    children: Vec<XmlChild>,
}

#[derive(Debug)]
enum XmlChild {
    Elem(XmlNode),
    Text(String),
}

impl XmlNode {
    fn text_content(&self) -> String {
        let mut out = String::new();
        for child in &self.children {
            match child {
                XmlChild::Text(t) => out.push_str(t),
                XmlChild::Elem(e) => out.push_str(&e.text_content()),
            }
        }
        out
    }

    fn attr(&self, ns: &str, local: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(a_ns, a_local, _)| a_ns == ns && a_local == local)
            .map(|(_, _, v)| v.as_str())
    }

    fn child_elems<'a>(&'a self, ns: &'a str, local: &'a str) -> impl Iterator<Item = &'a XmlNode> {
        self.children.iter().filter_map(move |c| match c {
            XmlChild::Elem(e) if e.ns == ns && e.local == local => Some(e),
            _ => None,
        })
    }
}

fn unescape_xml(input: &str) -> Option<String> {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let semi = bytes[i..].iter().position(|&b| b == b';')? + i;
            let ent = &input[i + 1..semi];
            match ent {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    let cp = u32::from_str_radix(&ent[2..], 16).ok()?;
                    out.push(char::from_u32(cp)?);
                }
                _ if ent.starts_with('#') => {
                    let cp = ent[1..].parse::<u32>().ok()?;
                    out.push(char::from_u32(cp)?);
                }
                _ => return None,
            }
            i = semi + 1;
        } else {
            let ch = input[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Some(out)
}

struct XmlParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> XmlParser<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.src.as_bytes().get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn skip_misc(&mut self) -> bool {
        loop {
            self.skip_ws();
            if self.rest().starts_with("<!--") {
                let Some(end) = self.rest().find("-->") else {
                    return false;
                };
                self.pos += end + 3;
            } else if self.rest().starts_with("<?") {
                let Some(end) = self.rest().find("?>") else {
                    return false;
                };
                self.pos += end + 2;
            } else {
                return true;
            }
        }
    }

    fn read_name(&mut self) -> Option<&'a str> {
        let start = self.pos;
        while let Some(b) = self.src.as_bytes().get(self.pos) {
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':') || *b >= 0x80 {
                self.pos += 1;
            } else {
                break;
            }
        }
        (self.pos > start).then_some(&self.src[start..self.pos])
    }

    fn read_attr_value(&mut self) -> Option<String> {
        let quote = *self.src.as_bytes().get(self.pos)?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        self.pos += 1;
        let start = self.pos;
        while let Some(&b) = self.src.as_bytes().get(self.pos) {
            if b == quote {
                let raw = &self.src[start..self.pos];
                self.pos += 1;
                return unescape_xml(raw);
            }
            if b == b'<' {
                return None;
            }
            self.pos += 1;
        }
        None
    }

    fn resolve_ns<'b>(scopes: &'b [Vec<(String, String)>], prefix: &str) -> Option<&'b str> {
        if prefix == "xml" {
            return Some(NS_XML);
        }
        for scope in scopes.iter().rev() {
            if let Some((_, uri)) = scope.iter().rev().find(|(p, _)| p == prefix) {
                return Some(uri.as_str());
            }
        }
        None
    }

    fn parse_elem(&mut self, scopes: &mut Vec<Vec<(String, String)>>) -> Option<XmlNode> {
        const MAX_XML_DEPTH: usize = 64;
        if scopes.len() >= MAX_XML_DEPTH || !self.rest().starts_with('<') {
            return None;
        }
        self.pos += 1;
        let raw_name = self.read_name()?.to_string();
        let mut raw_attrs: Vec<(String, String)> = Vec::new();
        let mut new_ns: Vec<(String, String)> = Vec::new();
        let self_closing;
        loop {
            self.skip_ws();
            if self.rest().starts_with("/>") {
                self.pos += 2;
                self_closing = true;
                break;
            }
            if self.rest().starts_with('>') {
                self.pos += 1;
                self_closing = false;
                break;
            }
            let attr_name = self.read_name()?.to_string();
            self.skip_ws();
            if !self.rest().starts_with('=') {
                return None;
            }
            self.pos += 1;
            self.skip_ws();
            let val = self.read_attr_value()?;
            if attr_name == "xmlns" {
                new_ns.push((String::new(), val));
            } else if let Some(prefix) = attr_name.strip_prefix("xmlns:") {
                new_ns.push((prefix.to_string(), val));
            } else {
                raw_attrs.push((attr_name, val));
            }
        }
        scopes.push(new_ns);
        let (ns, local) = match raw_name.split_once(':') {
            Some((prefix, local)) => (
                Self::resolve_ns(scopes, prefix)?.to_string(),
                local.to_string(),
            ),
            None => (
                Self::resolve_ns(scopes, "").unwrap_or_default().to_string(),
                raw_name.clone(),
            ),
        };
        let mut attrs = Vec::with_capacity(raw_attrs.len());
        for (a_name, val) in raw_attrs {
            let (a_ns, a_local) = match a_name.split_once(':') {
                Some((prefix, local)) => (
                    Self::resolve_ns(scopes, prefix)?.to_string(),
                    local.to_string(),
                ),
                None => (String::new(), a_name),
            };
            attrs.push((a_ns, a_local, val));
        }
        let mut children = Vec::new();
        if !self_closing {
            loop {
                if self.rest().is_empty() {
                    return None;
                }
                if self.rest().starts_with("</") {
                    self.pos += 2;
                    let close = self.read_name()?;
                    if close != raw_name {
                        return None;
                    }
                    self.skip_ws();
                    if !self.rest().starts_with('>') {
                        return None;
                    }
                    self.pos += 1;
                    break;
                } else if self.rest().starts_with("<!--") {
                    let end = self.rest().find("-->")?;
                    self.pos += end + 3;
                } else if self.rest().starts_with("<![CDATA[") {
                    self.pos += 9;
                    let end = self.rest().find("]]>")?;
                    children.push(XmlChild::Text(self.rest()[..end].to_string()));
                    self.pos += end + 3;
                } else if self.rest().starts_with("<?") {
                    let end = self.rest().find("?>")?;
                    self.pos += end + 2;
                } else if self.rest().starts_with('<') {
                    let child = self.parse_elem(scopes)?;
                    children.push(XmlChild::Elem(child));
                } else {
                    let end = self.rest().find('<').unwrap_or(self.rest().len());
                    let text = unescape_xml(&self.rest()[..end])?;
                    self.pos += end;
                    children.push(XmlChild::Text(text));
                }
            }
        }
        scopes.pop();
        Some(XmlNode {
            ns,
            local,
            attrs,
            children,
        })
    }
}

/// `wp_get_image_alttext( $file )`: extracts `Iptc4xmpCore:AltTextAccessibility`
/// from embedded XMP metadata for `locale` (falling back to 2-char language
/// prefix, then `x-default`).
pub fn wp_get_image_alttext(data: &[u8], locale: &str) -> String {
    let find = |needle: &[u8]| data.windows(needle.len()).position(|w| w == needle);
    let (Some(start), Some(end)) = (find(b"<x:xmpmeta"), find(b"</x:xmpmeta>")) else {
        return String::new();
    };
    if end < start {
        return String::new();
    }
    let Ok(xmp) = std::str::from_utf8(&data[start..end + 12]) else {
        return String::new();
    };
    let mut parser = XmlParser { src: xmp, pos: 0 };
    if !parser.skip_misc() {
        return String::new();
    }
    let mut scopes = Vec::new();
    let Some(root) = parser.parse_elem(&mut scopes) else {
        return String::new();
    };
    if !parser.skip_misc() || !parser.rest().is_empty() {
        return String::new();
    }
    if root.ns != NS_X || root.local != "xmpmeta" {
        return String::new();
    }
    let Some(alt_node) = root
        .child_elems(NS_RDF, "RDF")
        .flat_map(|rdf| rdf.child_elems(NS_RDF, "Description"))
        .flat_map(|desc| desc.child_elems(NS_IPTC_CORE, "AltTextAccessibility"))
        .next()
    else {
        return String::new();
    };
    let find_lang = |lang: &str| -> String {
        alt_node
            .child_elems(NS_RDF, "Alt")
            .flat_map(|alt| alt.child_elems(NS_RDF, "li"))
            .find(|li| li.attr(NS_XML, "lang") == Some(lang))
            .map(|li| li.text_content())
            .unwrap_or_default()
    };
    let mut alt_text = find_lang(locale);
    if alt_text.is_empty() {
        let short_len = locale
            .char_indices()
            .nth(2)
            .map_or(locale.len(), |(idx, _)| idx);
        alt_text = find_lang(&locale[..short_len]);
        if alt_text.is_empty() {
            alt_text = find_lang("x-default");
        }
    }
    alt_text
}

/// wp_get_image_alttext(): the XMP Iptc4xmpCore:AltTextAccessibility value.
fn alt_text(data: &[u8]) -> Result<Vec<u8>, MediaError> {
    Ok(wp_get_image_alttext(data, "en_US").into_bytes())
}

/// wp_read_image_metadata( $file ) for an image getimagesize() read, as
/// wp_kses_post_deep() leaves it (every scalar a string), in key order.
pub fn read_image_metadata(
    data: &[u8],
    size: &ImageSize,
) -> Result<Vec<(&'static str, MetaValue)>, MediaError> {
    let mut title = Vec::new();
    let mut caption = Vec::new();
    let mut credit = Vec::new();
    let mut copyright = Vec::new();
    let mut camera = Vec::new();
    let mut created = String::from("0");
    let mut aperture = String::from("0");
    let mut focal = String::from("0");
    let mut iso = String::from("0");
    let mut shutter = String::from("0");
    let mut orientation = String::from("0");
    let mut keywords: Vec<Vec<u8>> = Vec::new();
    let segments = if size.image_type == IMAGETYPE_JPEG {
        jpeg_segments(data)?
    } else {
        Vec::new()
    };
    // getimagesize( $file, $info ): the last APP13 segment.
    if let Some((_, app13)) = segments.iter().rev().find(|(m, _)| *m == 0xed) {
        let iptc = iptcparse(app13)?;
        let first = |key: &str| {
            iptc.iter()
                .find(|(k, _)| k == key)
                .and_then(|(_, v)| v.first().cloned())
                .filter(|v| !empty(v))
        };
        if let Some(v) = first("2#105") {
            title = trim(&v);
        } else if let Some(v) = first("2#005") {
            title = trim(&v);
        }
        if let Some(v) = first("2#120") {
            let c = trim(&v);
            if empty(&title) && c.len() < 80 {
                title = c.clone();
            }
            caption = c;
        }
        if let Some(v) = first("2#110") {
            credit = trim(&v);
        } else if let Some(v) = first("2#080") {
            credit = trim(&v);
        }
        if first("2#055").is_some() && first("2#060").is_some() {
            return unsupported("IPTC creation dates");
        }
        if let Some(v) = first("2#116") {
            copyright = trim(&v);
        }
        if first("2#025").is_some() {
            keywords = iptc
                .iter()
                .find(|(k, _)| k == "2#025")
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
        }
    }
    let alt = alt_text(data)?;
    if size.image_type == IMAGETYPE_JPEG {
        let exif = match segments
            .iter()
            .find(|(m, p)| *m == 0xe1 && p.starts_with(b"Exif\0\0"))
        {
            Some((_, app1)) => exif_read_data(app1)?,
            None => Exif::default(),
        };
        let description = exif
            .image_description
            .as_deref()
            .filter(|v| !empty(v))
            .map(trim)
            .unwrap_or_default();
        let usercomment = exif
            .user_comment
            .as_deref()
            .filter(|v| !empty(v))
            .map(trim)
            .unwrap_or_default();
        if !empty(&description) {
            if empty(&title) && description.len() < 80 {
                title = description.clone();
            }
            if empty(&caption) && !empty(&usercomment) {
                caption = if !empty(&title) && description == title {
                    usercomment.clone()
                } else if description == usercomment {
                    description.clone()
                } else {
                    let mut joined = description.clone();
                    joined.push(b' ');
                    joined.extend(&usercomment);
                    trim(&joined)
                };
            }
            if empty(&caption) && !empty(&usercomment) {
                caption = usercomment.clone();
            }
            if empty(&caption) {
                caption = description.clone();
            }
        } else if empty(&caption) && !empty(&usercomment) {
            caption = usercomment.clone();
            if empty(&title) && usercomment.len() < 80 {
                title = trim(&usercomment);
            }
        }
        if empty(&credit)
            && let Some(artist) = exif.artist.as_deref().filter(|v| !empty(v))
        {
            credit = trim(artist);
        }
        if empty(&copyright)
            && let Some(c) = exif.copyright.as_deref().filter(|v| !empty(v))
        {
            copyright = trim(c);
        }
        if let Some(f) = exif.f_number.as_deref().filter(|v| !empty(v)) {
            aperture = php_float_string(round2(frac2dec(f)?));
        }
        if let Some(m) = exif.model.as_deref().filter(|v| !empty(v)) {
            camera = trim(m);
        }
        if let Some(d) = exif.date_time_digitized.as_deref().filter(|v| !empty(v)) {
            created = date2ts(d)?.to_string();
        }
        if let Some(f) = exif.focal_length.as_deref().filter(|v| !empty(v)) {
            focal = number_string(frac2dec(f)?);
        }
        match exif.iso {
            Some(Tag::Int(0)) | None => {}
            Some(Tag::Int(n)) => iso = n.to_string(),
            Some(Tag::Ints(list)) if !list.is_empty() => iso = list[0].to_string(),
            Some(_) => {}
        }
        if let Some(e) = exif.exposure_time.as_deref().filter(|v| !empty(v)) {
            shutter = number_string(frac2dec(e)?);
        }
        if let Some(o) = exif.orientation.filter(|o| *o != 0) {
            orientation = o.to_string();
        }
    }
    // Invalid UTF-8 is utf8_encode()d; wp_kses_post_deep() then filters
    // every string.
    let mut texts = vec![&title, &caption, &credit, &copyright, &camera, &alt];
    texts.extend(keywords.iter());
    for value in texts {
        if std::str::from_utf8(value).is_err() {
            return unsupported("image metadata outside UTF-8");
        }
        if value.iter().any(|b| {
            matches!(b, b'<' | b'>' | b'&')
                || *b < 0x20 && *b != b'\t' && *b != b'\n' && *b != b'\r'
        }) {
            return unsupported("image metadata kses would change");
        }
    }
    let s = |v: Vec<u8>| MetaValue::Text(String::from_utf8(v).unwrap_or_default());
    Ok(vec![
        ("aperture", MetaValue::Text(aperture)),
        ("credit", s(credit)),
        ("camera", s(camera)),
        ("caption", s(caption)),
        ("created_timestamp", MetaValue::Text(created)),
        ("copyright", s(copyright)),
        ("focal_length", MetaValue::Text(focal)),
        ("iso", MetaValue::Text(iso)),
        ("shutter_speed", MetaValue::Text(shutter)),
        ("title", s(title)),
        ("orientation", MetaValue::Text(orientation)),
        (
            "keywords",
            MetaValue::List(
                keywords
                    .into_iter()
                    .map(|k| String::from_utf8(k).unwrap_or_default())
                    .collect(),
            ),
        ),
        ("alt", s(alt)),
    ])
}

/// `wp_read_image_metadata( $file )` over file bytes, returning `Ok(None)` when
/// the bytes are not a readable image (PHP `false`).
pub fn wp_read_image_metadata(
    data: &[u8],
) -> Result<Option<Vec<(&'static str, MetaValue)>>, MediaError> {
    let Some(info) = crate::image::wp_getimagesize(data) else {
        return Ok(None);
    };
    let size = ImageSize {
        width: info.width,
        height: info.height,
        image_type: info.image_type,
        mime: info.mime,
    };
    read_image_metadata(data, &size).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_print_like_php() {
        assert_eq!(php_float_string(1.0 / 3.0), "0.33333333333333");
        assert_eq!(php_float_string(2.8), "2.8");
        assert_eq!(php_float_string(0.008), "0.008");
        assert_eq!(php_float_string(4.0), "4");
        assert_eq!(php_float_string(0.00001), "1.0E-5");
        assert_eq!(php_float_string(123.5), "123.5");
        assert_eq!(php_float_string(1e13), "10000000000000");
        assert_eq!(php_float_string(1e14), "1.0E+14");
    }

    #[test]
    fn exif_dates_are_utc_timestamps() {
        assert_eq!(
            super::date2ts(b"2024:01:02 03:04:05").unwrap(),
            1_704_164_645
        );
        assert_eq!(super::date2ts(b"1970:01:01 00:00:00").unwrap(), 0);
        assert_eq!(wp_exif_date2ts("2024:02:29 12:30:00"), Some(1_709_209_800));
        assert_eq!(wp_exif_date2ts("2023:02:29 12:00:00"), Some(1_677_672_000));
        assert_eq!(wp_exif_date2ts("2023:13:01 12:00:00"), None);
        assert_eq!(wp_exif_date2ts("bad"), None);
    }

    #[test]
    fn xmp_alt_text_respects_locale_fallback() {
        let xmp = br#"prefix<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:Iptc4xmpCore="http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/"><Iptc4xmpCore:AltTextAccessibility><rdf:Alt><rdf:li xml:lang="x-default">Fallback &amp; default</rdf:li><rdf:li xml:lang="en">English short</rdf:li><rdf:li xml:lang="en_US">US exact</rdf:li></rdf:Alt></Iptc4xmpCore:AltTextAccessibility></rdf:Description></rdf:RDF></x:xmpmeta>suffix"#;
        assert_eq!(wp_get_image_alttext(xmp, "en_US"), "US exact");
        assert_eq!(wp_get_image_alttext(xmp, "en_GB"), "English short");
        assert_eq!(wp_get_image_alttext(xmp, "fr_FR"), "Fallback & default");
        assert_eq!(wp_get_image_alttext(b"no xmp here", "en_US"), "");
    }
}
