//! Image sniffing: PHP getimagesize()/exif_imagetype() for the formats the
//! port handles, wp_get_image_mime, and the parts of wp_read_image_metadata
//! (crate::exif reads the embedded EXIF, IPTC and XMP data).
use crate::MediaError;

/// PHP IMAGETYPE_* constants.
pub const IMAGETYPE_GIF: i64 = 1;
pub const IMAGETYPE_JPEG: i64 = 2;
pub const IMAGETYPE_PNG: i64 = 3;
pub const IMAGETYPE_BMP: i64 = 6;
pub const IMAGETYPE_ICO: i64 = 17;
pub const IMAGETYPE_WEBP: i64 = 18;
pub const IMAGETYPE_AVIF: i64 = 19;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageSize {
    pub width: i64,
    pub height: i64,
    pub image_type: i64,
    pub mime: &'static str,
}

/// Full return shape of `wp_getimagesize( $filename )`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WpImageSize {
    pub width: i64,
    pub height: i64,
    pub image_type: i64,
    pub hwstring: String,
    pub mime: &'static str,
    pub bits: Option<i64>,
    pub channels: Option<i64>,
}

/// Result of `wp_get_webp_info( $filename )`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WebpInfo {
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub kind: Option<&'static str>,
}

fn be16(b: &[u8], at: usize) -> Option<i64> {
    Some(i64::from(u16::from_be_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
    ])))
}
fn le16(b: &[u8], at: usize) -> Option<i64> {
    Some(i64::from(u16::from_le_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
    ])))
}
fn be32(b: &[u8], at: usize) -> Option<i64> {
    Some(i64::from(u32::from_be_bytes(
        b.get(at..at + 4)?.try_into().ok()?,
    )))
}
fn le24(b: &[u8], at: usize) -> Option<i64> {
    Some(
        i64::from(*b.get(at)?) | i64::from(*b.get(at + 1)?) << 8 | i64::from(*b.get(at + 2)?) << 16,
    )
}

/// The image type a file's signature names (php_getimagetype), for the
/// formats this port reads. Other recognised signatures refuse.
pub fn image_type(data: &[u8]) -> Result<Option<i64>, MediaError> {
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        return Ok(Some(IMAGETYPE_GIF));
    }
    if data.starts_with(&[0xff, 0xd8, 0xff]) {
        return Ok(Some(IMAGETYPE_JPEG));
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok(Some(IMAGETYPE_PNG));
    }
    if data.len() >= 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        return Ok(Some(IMAGETYPE_WEBP));
    }
    if data.starts_with(b"BM")
        || data.starts_with(b"II*\0")
        || data.starts_with(b"MM\0*")
        || data.starts_with(b"8BPS")
        || data.starts_with(b"\0\0\x01\0")
        || data.starts_with(b"FWS")
        || data.starts_with(b"CWS")
        || data.starts_with(b"\xff\x4f\xff\x51")
        || (data.get(4..8) == Some(b"ftyp") && ftyp_may_be_image(data))
    {
        return Err(MediaError::Unsupported(
            "image signatures other than GIF, JPEG, PNG and WebP".into(),
        ));
    }
    Ok(None)
}

/// Whether an ISO Base Media file's major or compatible brands name an
/// AVIF image (which PHP 8.3 getimagesize() / exif_imagetype() reads as
/// IMAGETYPE_AVIF); HEIC/HEIF and MP4 video brands return false in PHP 8.3
/// getimagesize() (WordPress handles HEIC via wp_get_image_mime() instead).
fn ftyp_may_be_image(data: &[u8]) -> bool {
    let size = data
        .get(0..4)
        .map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
        .min(data.len());
    let brands = data.get(8..size).unwrap_or_default();
    brands
        .chunks(4)
        .any(|brand| matches!(brand, b"avif" | b"avis"))
        || size < 16
}

/// getimagesize(): width, height, type and MIME type, or None when the data
/// is not a readable image.
pub fn getimagesize(data: &[u8]) -> Result<Option<ImageSize>, MediaError> {
    let Some(kind) = image_type(data)? else {
        return Ok(None);
    };
    let dims = match kind {
        IMAGETYPE_GIF => le16(data, 6).zip(le16(data, 8)),
        IMAGETYPE_PNG => {
            if data.get(12..16) != Some(b"IHDR") {
                None
            } else {
                be32(data, 16).zip(be32(data, 20))
            }
        }
        IMAGETYPE_JPEG => jpeg_dimensions(data),
        IMAGETYPE_WEBP => webp_dimensions(data)?,
        _ => None,
    };
    let Some((width, height)) = dims else {
        return Ok(None);
    };
    let mime = match kind {
        IMAGETYPE_GIF => "image/gif",
        IMAGETYPE_JPEG => "image/jpeg",
        IMAGETYPE_PNG => "image/png",
        _ => "image/webp",
    };
    Ok(Some(ImageSize {
        width,
        height,
        image_type: kind,
        mime,
    }))
}

/// php_handle_jpeg: the first SOFn marker's dimensions.
fn jpeg_dimensions(data: &[u8]) -> Option<(i64, i64)> {
    let mut at = 2;
    loop {
        while *data.get(at)? != 0xff {
            at += 1;
        }
        while *data.get(at)? == 0xff {
            at += 1;
        }
        let marker = *data.get(at)?;
        at += 1;
        match marker {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                let height = be16(data, at + 3)?;
                let width = be16(data, at + 5)?;
                return Some((width, height));
            }
            0xd9 | 0xda => return None,
            0xd0..=0xd8 | 0x01 => {}
            _ => {
                let length = be16(data, at)? as usize;
                at += length;
            }
        }
    }
}

/// php_handle_webp for the VP8, VP8L and VP8X chunk forms.
fn webp_dimensions(data: &[u8]) -> Result<Option<(i64, i64)>, MediaError> {
    let Some(chunk) = data.get(12..16) else {
        return Ok(None);
    };
    Ok(match chunk {
        b"VP8 " => le16(data, 26)
            .zip(le16(data, 28))
            .map(|(w, h)| (w & 0x3fff, h & 0x3fff)),
        b"VP8L" => {
            let Some(bits) = data.get(21..25) else {
                return Ok(None);
            };
            let v = u32::from_le_bytes(bits.try_into().unwrap_or_default());
            Some((i64::from(v & 0x3fff) + 1, i64::from((v >> 14) & 0x3fff) + 1))
        }
        b"VP8X" => le24(data, 24)
            .zip(le24(data, 27))
            .map(|(w, h)| (w + 1, h + 1)),
        _ => None,
    })
}

/// image_type_to_mime_type for the supported types.
pub fn type_mime(kind: i64) -> &'static str {
    match kind {
        IMAGETYPE_GIF => "image/gif",
        IMAGETYPE_JPEG => "image/jpeg",
        IMAGETYPE_PNG => "image/png",
        IMAGETYPE_WEBP => "image/webp",
        IMAGETYPE_BMP => "image/bmp",
        _ => "application/octet-stream",
    }
}

/// wp_is_heic_image_mime_type: whether a MIME type is for a HEIC/HEIF image.
pub fn wp_is_heic_image_mime_type(mime_type: &str) -> bool {
    matches!(
        mime_type,
        "image/heic" | "image/heif" | "image/heic-sequence" | "image/heif-sequence"
    )
}

/// HEIC/HEIF/AVIF MIME from an ISO BMFF `ftyp` box, matching `wp_get_image_mime()`'s
/// magic-byte and finfo fallback for `ftyp` images.
fn ftyp_image_mime(data: &[u8]) -> Option<&'static str> {
    if data.get(4..8) != Some(b"ftyp") {
        return None;
    }
    match data.get(8..12) {
        Some(b"avif" | b"avis") => return Some("image/avif"),
        Some(b"heic") => return Some("image/heic"),
        Some(b"heif") => return Some("image/heif"),
        _ => {}
    }
    // Fallback for mif1/msf1/heix/hevc/hevx major brands (PHP finfo_file + wp_is_heic_image_mime_type).
    let size = data
        .get(0..4)
        .map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
        .min(data.len());
    let brands = data.get(8..size).unwrap_or_default();
    if brands
        .chunks(4)
        .any(|b| matches!(b, b"heic" | b"heix" | b"hevc" | b"hevx"))
    {
        return Some("image/heic");
    }
    if brands.chunks(4).any(|b| matches!(b, b"msf1")) {
        return Some("image/heif-sequence");
    }
    if brands.chunks(4).any(|b| matches!(b, b"heif" | b"mif1")) {
        return Some("image/heif");
    }
    if brands.chunks(4).any(|b| matches!(b, b"avif" | b"avis")) {
        return Some("image/avif");
    }
    None
}

/// wp_get_image_mime: exif_imagetype() first, then the WebP/AVIF/HEIC magic.
pub fn wp_get_image_mime(data: &[u8]) -> Result<Option<&'static str>, MediaError> {
    if let Some(mime) = ftyp_image_mime(data) {
        return Ok(Some(mime));
    }
    Ok(image_type(data)?.map(type_mime))
}

/// wp_read_image_metadata( $file ): see crate::exif.
pub fn default_image_meta(
    data: &[u8],
    size: &ImageSize,
) -> Result<Vec<(&'static str, MetaValue)>, MediaError> {
    crate::exif::read_image_metadata(data, size)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetaValue {
    Text(String),
    List(Vec<String>),
}

/// file_is_displayable_image's type list (GIF, JPEG, PNG, BMP, ICO, WebP,
/// AVIF), for the types getimagesize() reads here.
pub fn is_displayable(size: &ImageSize) -> bool {
    matches!(
        size.image_type,
        IMAGETYPE_GIF
            | IMAGETYPE_JPEG
            | IMAGETYPE_PNG
            | IMAGETYPE_BMP
            | IMAGETYPE_ICO
            | IMAGETYPE_WEBP
            | IMAGETYPE_AVIF
    )
}

/// `wp_get_webp_info( $filename )`: extracts width, height and WebP format
/// (`"lossy"`, `"lossless"`, or `"animated-alpha"`) from WebP header bytes.
pub fn wp_get_webp_info(data: &[u8]) -> WebpInfo {
    if wp_get_image_mime(data).ok().flatten() != Some("image/webp") || data.len() < 40 {
        return WebpInfo::default();
    }
    match &data[12..16] {
        b"VP8 " => {
            let width = le16(data, 26).map(|w| w & 0x3fff);
            let height = le16(data, 28).map(|h| h & 0x3fff);
            WebpInfo {
                width,
                height,
                kind: Some("lossy"),
            }
        }
        b"VP8L" => {
            let b0 = i64::from(data[21]);
            let b1 = i64::from(data[22]);
            let b2 = i64::from(data[23]);
            let b3 = i64::from(data[24]);
            let width = (b0 | ((b1 & 0x3f) << 8)) + 1;
            let height = (((b1 & 0xc0) >> 6) | (b2 << 2) | ((b3 & 0x03) << 10)) + 1;
            WebpInfo {
                width: Some(width),
                height: Some(height),
                kind: Some("lossless"),
            }
        }
        b"VP8X" => {
            let width = le24(data, 24).map(|w| w + 1);
            let height = le24(data, 27).map(|h| h + 1);
            WebpInfo {
                width,
                height,
                kind: Some("animated-alpha"),
            }
        }
        _ => WebpInfo::default(),
    }
}

/// Scan JPEG SOFn marker for (width, height, bits, channels).
fn jpeg_info(data: &[u8]) -> Option<(i64, i64, i64, i64)> {
    let mut at = 2;
    loop {
        while *data.get(at)? != 0xff {
            at += 1;
        }
        while *data.get(at)? == 0xff {
            at += 1;
        }
        let marker = *data.get(at)?;
        at += 1;
        match marker {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                let bits = i64::from(*data.get(at + 2)?);
                let height = be16(data, at + 3)?;
                let width = be16(data, at + 5)?;
                let channels = i64::from(*data.get(at + 7)?);
                return Some((width, height, bits, channels));
            }
            0xd9 | 0xda => return None,
            0xd0..=0xd8 | 0x01 => {}
            _ => {
                let length = be16(data, at)? as usize;
                at += length;
            }
        }
    }
}

fn le32_u(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le32_i(b: &[u8], at: usize) -> Option<i64> {
    Some(i64::from(i32::from_le_bytes(
        b.get(at..at + 4)?.try_into().ok()?,
    )))
}

/// `wp_getimagesize( $filename )` over file bytes.
pub fn wp_getimagesize(data: &[u8]) -> Option<WpImageSize> {
    // 1. Native PHP getimagesize() formats.
    if (data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) && data.len() >= 11 {
        let width = le16(data, 6)?;
        let height = le16(data, 8)?;
        if width != 0 || height != 0 {
            let bits = i64::from(data[10] & 0x07) + 1;
            return Some(WpImageSize {
                width,
                height,
                image_type: IMAGETYPE_GIF,
                hwstring: format!("width=\"{width}\" height=\"{height}\""),
                mime: "image/gif",
                bits: Some(bits),
                channels: Some(3),
            });
        }
    }
    if data.starts_with(&[0xff, 0xd8, 0xff])
        && let Some((width, height, bits, channels)) = jpeg_info(data)
        && (width != 0 || height != 0)
    {
        return Some(WpImageSize {
            width,
            height,
            image_type: IMAGETYPE_JPEG,
            hwstring: format!("width=\"{width}\" height=\"{height}\""),
            mime: "image/jpeg",
            bits: Some(bits),
            channels: Some(channels),
        });
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n")
        && data.get(12..16) == Some(b"IHDR")
        && data.len() >= 25
    {
        let width = be32(data, 16)?;
        let height = be32(data, 20)?;
        if width != 0 || height != 0 {
            let bits = i64::from(data[24]);
            return Some(WpImageSize {
                width,
                height,
                image_type: IMAGETYPE_PNG,
                hwstring: format!("width=\"{width}\" height=\"{height}\""),
                mime: "image/png",
                bits: Some(bits),
                channels: None,
            });
        }
    }
    if data.starts_with(b"BM") && data.len() >= 26 {
        let dib_size = le32_u(data, 14)?;
        let parsed = if dib_size == 12 {
            Some((le16(data, 18)?, le16(data, 20)?, le16(data, 24)?))
        } else if dib_size >= 40 && data.len() >= 30 {
            Some((le32_i(data, 18)?, le32_i(data, 22)?.abs(), le16(data, 28)?))
        } else {
            None
        };
        if let Some((width, height, bits)) = parsed
            && (width != 0 || height != 0)
        {
            return Some(WpImageSize {
                width,
                height,
                image_type: IMAGETYPE_BMP,
                hwstring: format!("width=\"{width}\" height=\"{height}\""),
                mime: "image/bmp",
                bits: Some(bits),
                channels: None,
            });
        }
    }
    if data.len() >= 16 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        if let Ok(Some((width, height))) = webp_dimensions(data)
            && (width != 0 || height != 0)
        {
            return Some(WpImageSize {
                width,
                height,
                image_type: IMAGETYPE_WEBP,
                hwstring: format!("width=\"{width}\" height=\"{height}\""),
                mime: "image/webp",
                bits: Some(8),
                channels: None,
            });
        }
        let info = wp_get_webp_info(data);
        if let (Some(width), Some(height)) = (info.width, info.height)
            && width != 0
            && height != 0
        {
            return Some(WpImageSize {
                width,
                height,
                image_type: IMAGETYPE_WEBP,
                hwstring: format!("width=\"{width}\" height=\"{height}\""),
                mime: "image/webp",
                bits: None,
                channels: None,
            });
        }
    }
    if wp_get_image_mime(data).ok().flatten() == Some("image/avif") {
        let info = crate::avif::wp_get_avif_info(data);
        if let (Some(width), Some(height)) = (info.width, info.height)
            && width != 0
            && height != 0
        {
            return Some(WpImageSize {
                width,
                height,
                image_type: IMAGETYPE_AVIF,
                hwstring: format!("width=\"{width}\" height=\"{height}\""),
                mime: "image/avif",
                bits: info.bit_depth,
                channels: info.num_channels,
            });
        }
    }
    None
}

/// `file_is_valid_image( $path )` over file bytes.
pub fn file_is_valid_image(data: &[u8]) -> bool {
    wp_getimagesize(data).is_some()
}

/// `file_is_displayable_image( $path )` over file bytes (without filter).
pub fn file_is_displayable_image(data: &[u8]) -> bool {
    wp_getimagesize(data).is_some_and(|info| {
        matches!(
            info.image_type,
            IMAGETYPE_GIF
                | IMAGETYPE_JPEG
                | IMAGETYPE_PNG
                | IMAGETYPE_BMP
                | IMAGETYPE_ICO
                | IMAGETYPE_WEBP
                | IMAGETYPE_AVIF
        )
    })
}

/// Skip a GIF sub-block sequence (each sub-block starts with a length byte, ending with `0x00`).
fn skip_gif_subblocks(data: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let len = usize::from(*data.get(at)?);
        at += 1;
        if len == 0 {
            return Some(at);
        }
        at = at.checked_add(len)?;
        if at > data.len() {
            return None;
        }
    }
}

/// Detects whether a GIF byte stream contains more than one image frame (animated GIF).
///
/// Walks the GIF87a/GIF89a block stream (Logical Screen Descriptor, optional
/// Global Color Table, Extension blocks, and Image Descriptors) and returns
/// `true` as soon as a second Image Descriptor (`0x2C`) is encountered.
pub fn is_animated_gif(data: &[u8]) -> bool {
    if data.len() < 14 || !(data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
        return false;
    }
    let packed = data[10];
    let mut at = 13usize;
    if packed & 0x80 != 0 {
        let gct_entries = 1usize << ((packed & 0x07) + 1);
        at = match at.checked_add(gct_entries * 3) {
            Some(next) if next <= data.len() => next,
            _ => return false,
        };
    }

    let mut frames = 0usize;
    while let Some(&introducer) = data.get(at) {
        match introducer {
            0x3B => break, // Trailer
            0x21 => {
                // Extension block: 0x21 <label> <sub-blocks...>
                at = match at
                    .checked_add(2)
                    .and_then(|pos| skip_gif_subblocks(data, pos))
                {
                    Some(next) => next,
                    None => break,
                };
            }
            0x2C => {
                // Image Descriptor: 10 bytes + optional Local Color Table + LZW min code size + sub-blocks
                frames += 1;
                if frames >= 2 {
                    return true;
                }
                let Some(&img_packed) = data.get(at + 9) else {
                    break;
                };
                at += 10;
                if img_packed & 0x80 != 0 {
                    let lct_entries = 1usize << ((img_packed & 0x07) + 1);
                    at = match at.checked_add(lct_entries * 3) {
                        Some(next) if next <= data.len() => next,
                        _ => break,
                    };
                }
                // LZW minimum code size byte + image data sub-blocks.
                at = match at
                    .checked_add(1)
                    .and_then(|pos| skip_gif_subblocks(data, pos))
                {
                    Some(next) => next,
                    None => break,
                };
            }
            _ => break,
        }
    }
    false
}

/// Detects whether a WebP byte stream is animated (extended `VP8X` animation flag
/// bit `0x02` or an `ANIM` / multiple `ANMF` RIFF chunks, per RFC 9649).
pub fn is_animated_webp(data: &[u8]) -> bool {
    if data.len() < 20 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return false;
    }
    if &data[12..16] == b"VP8X" && data.len() >= 30 {
        // VP8X flags byte at offset 20: bit 1 (0x02) is the Animation flag.
        if data[20] & 0x02 != 0 {
            return true;
        }
    }
    // Also scan RIFF chunks in case an ANIM chunk or multiple ANMF chunks appear.
    let mut at = 12usize;
    let mut anmf_count = 0usize;
    while at + 8 <= data.len() {
        let fourcc = &data[at..at + 4];
        let chunk_size =
            u32::from_le_bytes([data[at + 4], data[at + 5], data[at + 6], data[at + 7]]) as usize;
        if fourcc == b"ANIM" {
            return true;
        }
        if fourcc == b"ANMF" {
            anmf_count += 1;
            if anmf_count >= 2 {
                return true;
            }
        }
        let padded = chunk_size.saturating_add(chunk_size & 1);
        at = match at.checked_add(8).and_then(|p| p.checked_add(padded)) {
            Some(next) => next,
            None => break,
        };
    }
    false
}

/// Detects whether image bytes represent an animated GIF or animated WebP
/// (the formats supported by WordPress 7.2's `wp_generate_animated_image_subsizes` pipeline).
pub fn is_animated_image(data: &[u8]) -> bool {
    is_animated_gif(data) || is_animated_webp(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp_get_image_mime_detects_heic_heif_and_avif() {
        let heic = b"\x00\x00\x00\x1cftypheic\x00\x00\x00\x00mif1heicmiaf";
        assert_eq!(wp_get_image_mime(heic).unwrap(), Some("image/heic"));

        let heif = b"\x00\x00\x00\x18ftypheif\x00\x00\x00\x00mif1heif";
        assert_eq!(wp_get_image_mime(heif).unwrap(), Some("image/heif"));

        let mif1_heic = b"\x00\x00\x00\x18ftypmif1\x00\x00\x00\x00mif1heic";
        assert_eq!(wp_get_image_mime(mif1_heic).unwrap(), Some("image/heic"));

        let msf1 = b"\x00\x00\x00\x14ftypmsf1\x00\x00\x00\x00msf1";
        assert_eq!(
            wp_get_image_mime(msf1).unwrap(),
            Some("image/heif-sequence")
        );

        let avif = b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00avifmif1";
        assert_eq!(wp_get_image_mime(avif).unwrap(), Some("image/avif"));
    }

    #[test]
    fn heic_mime_type_check_matches_wp() {
        assert!(wp_is_heic_image_mime_type("image/heic"));
        assert!(wp_is_heic_image_mime_type("image/heif"));
        assert!(wp_is_heic_image_mime_type("image/heic-sequence"));
        assert!(wp_is_heic_image_mime_type("image/heif-sequence"));
        assert!(!wp_is_heic_image_mime_type("image/avif"));
        assert!(!wp_is_heic_image_mime_type("image/jpeg"));
    }

    fn make_test_gif(frame_count: usize) -> Vec<u8> {
        let mut gif = Vec::new();
        gif.extend_from_slice(b"GIF89a");
        // Logical screen descriptor: 2x2, no GCT
        gif.extend_from_slice(&[2, 0, 2, 0, 0, 0, 0]);
        for _ in 0..frame_count {
            // Graphic Control Extension
            gif.extend_from_slice(&[0x21, 0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00]);
            // Image Descriptor: 2x2, no LCT
            gif.extend_from_slice(&[0x2C, 0, 0, 0, 0, 2, 0, 2, 0, 0]);
            // LZW min code size = 2, 1-byte sub-block, terminator
            gif.extend_from_slice(&[0x02, 0x01, 0x44, 0x00]);
        }
        gif.push(0x3B);
        gif
    }

    fn make_vp8x_webp(flags: u8, with_anim_chunk: bool) -> Vec<u8> {
        let mut body = Vec::new();
        // VP8X chunk (10 bytes payload)
        body.extend_from_slice(b"VP8X");
        body.extend_from_slice(&10u32.to_le_bytes());
        body.extend_from_slice(&[flags, 0, 0, 0, 9, 0, 0, 9, 0, 0]);
        if with_anim_chunk {
            body.extend_from_slice(b"ANIM");
            body.extend_from_slice(&6u32.to_le_bytes());
            body.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        } else {
            body.extend_from_slice(b"VP8 ");
            body.extend_from_slice(&4u32.to_le_bytes());
            body.extend_from_slice(&[0, 0, 0, 0]);
        }
        let mut webp = Vec::new();
        webp.extend_from_slice(b"RIFF");
        webp.extend_from_slice(&((4 + body.len()) as u32).to_le_bytes());
        webp.extend_from_slice(b"WEBP");
        webp.extend_from_slice(&body);
        webp
    }

    #[test]
    fn animated_gif_and_webp_detection() {
        let static_gif = make_test_gif(1);
        let animated_gif = make_test_gif(2);
        assert!(!is_animated_gif(&static_gif));
        assert!(!is_animated_image(&static_gif));
        assert!(is_animated_gif(&animated_gif));
        assert!(is_animated_image(&animated_gif));

        // VP8X with alpha flag only (0x10) is static, not animated.
        let alpha_webp = make_vp8x_webp(0x10, false);
        assert!(!is_animated_webp(&alpha_webp));
        assert!(!is_animated_image(&alpha_webp));

        // VP8X with animation flag (0x02) is animated.
        let anim_webp = make_vp8x_webp(0x02, true);
        assert!(is_animated_webp(&anim_webp));
        assert!(is_animated_image(&anim_webp));

        // Non-animated VP8X header with an ANIM chunk is also detected.
        let anim_chunk_only = make_vp8x_webp(0x00, true);
        assert!(is_animated_webp(&anim_chunk_only));
    }
}
