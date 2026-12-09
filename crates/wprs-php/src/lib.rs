#![forbid(unsafe_code)]

pub mod class_wp_list_util;
pub mod date;
pub mod functions;
pub mod functions_php;
pub mod json;
pub mod load_env;
pub mod pcre;
pub mod sprintf;
pub mod storage;
pub mod tags;
pub mod value;
pub mod wpdb;

pub use functions::{absint, wp_validate_boolean};
pub use storage::{
    StorageError, decode_stored, encode_stored, is_serialized, maybe_unserialize_php,
    php_serialize, php_unserialize,
};
pub use value::{FastBuildHasher, Key, PhpArray, Value};

/// Interpret a PHP byte-string path as an [`OsStr`](std::ffi::OsStr).
///
/// On Unix, any byte sequence is a valid `OsStr`. On non-Unix platforms
/// (such as Windows), requires valid UTF-8 and returns `None` on invalid
/// UTF-8 so callers fail closed rather than rewriting bytes with `U+FFFD`.
#[inline]
pub fn os_str_from_bytes(bytes: &[u8]) -> Option<&std::ffi::OsStr> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Some(std::ffi::OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(bytes).ok().map(std::ffi::OsStr::new)
    }
}

/// Interpret a PHP byte-string path as a [`Path`](std::path::Path).
#[inline]
pub fn path_from_bytes(bytes: &[u8]) -> Option<&std::path::Path> {
    os_str_from_bytes(bytes).map(std::path::Path::new)
}

/// Convert an [`OsStr`](std::ffi::OsStr) (such as a directory entry name or
/// `current_dir`) into a PHP byte string.
///
/// On Unix, returns the exact raw bytes. On non-Unix platforms, returns UTF-8
/// bytes (lossily replacing unpaired UTF-16 surrogates if any).
#[inline]
pub fn os_str_to_bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        s.as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        s.to_string_lossy().into_owned().into_bytes()
    }
}

const SWAR_LO: u64 = 0x0101_0101_0101_0101;
const SWAR_HI: u64 = 0x8080_8080_8080_8080;

#[inline]
fn swar_eq_mask(word: u64, splat: u64) -> u64 {
    let x = word ^ splat;
    x.wrapping_sub(SWAR_LO) & !x & SWAR_HI
}

#[inline]
fn next_swar_lane(mask: &mut u64) -> usize {
    #[cfg(target_endian = "little")]
    {
        let tz = mask.trailing_zeros();
        *mask &= *mask - 1;
        (tz >> 3) as usize
    }
    #[cfg(target_endian = "big")]
    {
        let lz = mask.leading_zeros();
        *mask ^= 1u64 << (63 - lz);
        (lz >> 3) as usize
    }
}

/// Fast safe 8-byte SWAR single-byte search.
#[inline]
pub fn find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
    let splat = (needle as u64).wrapping_mul(SWAR_LO);
    let mut i = 0;
    let len = haystack.len();
    while i + 8 <= len {
        let word = u64::from_ne_bytes(haystack[i..i + 8].try_into().unwrap());
        let mut m = swar_eq_mask(word, splat);
        while m != 0 {
            let pos = i + next_swar_lane(&mut m);
            if haystack[pos] == needle {
                return Some(pos);
            }
        }
        i += 8;
    }
    while i < len {
        if haystack[i] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Fast safe byte-slice substring search using 8-byte SWAR first+last byte filtering.
#[inline]
pub fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let nlen = needle.len();
    if nlen == 0 {
        return Some(0);
    }
    if nlen > haystack.len() {
        return None;
    }
    let first = needle[0];
    if nlen == 1 {
        return find_byte(haystack, first);
    }
    let last_idx = nlen - 1;
    let last = needle[last_idx];
    let limit = haystack.len() - nlen + 1;
    let first_splat = (first as u64).wrapping_mul(SWAR_LO);
    let last_splat = (last as u64).wrapping_mul(SWAR_LO);
    let mut i = 0;
    while i + 8 <= limit {
        let w_first = u64::from_ne_bytes(haystack[i..i + 8].try_into().unwrap());
        let w_last =
            u64::from_ne_bytes(haystack[i + last_idx..i + last_idx + 8].try_into().unwrap());
        let mut both = swar_eq_mask(w_first, first_splat) & swar_eq_mask(w_last, last_splat);
        while both != 0 {
            let lane = next_swar_lane(&mut both);
            let pos = i + lane;
            // Verify the full slice because `swar_eq_mask`'s borrow from a
            // matching `0x00` lane into an adjacent `0x01` lane can trigger a
            // false positive on higher lanes (e.g. `&` `0x26` followed by `'`
            // `0x27`, or `<` `0x3c` followed by `=` `0x3d`).
            if &haystack[pos..pos + nlen] == needle {
                return Some(pos);
            }
        }
        i += 8;
    }
    while i < limit {
        if haystack[i] == first
            && haystack[i + last_idx] == last
            && haystack[i + 1..i + last_idx] == needle[1..last_idx]
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Fast safe byte-slice substring containment check.
#[inline]
pub fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    find_bytes(haystack, needle).is_some()
}

/// Fast safe ASCII case-insensitive substring containment check using 8-byte SWAR.
#[inline]
pub fn contains_ascii_icase(haystack: &[u8], needle: &[u8]) -> bool {
    let nlen = needle.len();
    if nlen == 0 {
        return true;
    }
    if nlen > haystack.len() {
        return false;
    }
    if nlen == 1 {
        let t = needle[0];
        return haystack.iter().any(|b| b.eq_ignore_ascii_case(&t));
    }
    const CASE_FOLD: u64 = 0x2020_2020_2020_2020;
    let last_idx = nlen - 1;
    let first_folded = needle[0] | 0x20;
    let last_folded = needle[last_idx] | 0x20;
    let first_splat = (first_folded as u64).wrapping_mul(SWAR_LO);
    let last_splat = (last_folded as u64).wrapping_mul(SWAR_LO);
    let limit = haystack.len() - nlen + 1;
    let mut i = 0;
    while i + 8 <= limit {
        let w_first = u64::from_ne_bytes(haystack[i..i + 8].try_into().unwrap()) | CASE_FOLD;
        let w_last =
            u64::from_ne_bytes(haystack[i + last_idx..i + last_idx + 8].try_into().unwrap())
                | CASE_FOLD;
        let mut both = swar_eq_mask(w_first, first_splat) & swar_eq_mask(w_last, last_splat);
        while both != 0 {
            let lane = next_swar_lane(&mut both);
            let pos = i + lane;
            if haystack[pos..pos + nlen].eq_ignore_ascii_case(needle) {
                return true;
            }
        }
        i += 8;
    }
    while i < limit {
        if haystack[i..i + nlen].eq_ignore_ascii_case(needle) {
            return true;
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod swar_search_tests {
    use super::*;

    #[test]
    fn find_byte_and_bytes_edges() {
        assert_eq!(find_byte(b"", b'a'), None);
        assert_eq!(find_byte(b"a", b'a'), Some(0));
        assert_eq!(find_byte(b"0123456789abcdef<tag>", b'<'), Some(16));
        assert_eq!(
            find_bytes(b"wp-block-group wp-block-heading", b"wp-note"),
            None
        );
        assert_eq!(
            find_bytes(
                b"wp-block-group <mark class=\"wp-note\">x</mark>",
                b"wp-note"
            ),
            Some(28)
        );
        assert_eq!(find_bytes(b"abcdefg", b"efg"), Some(4));
        assert_eq!(find_bytes(b"0123456789wp-note", b"wp-note"), Some(10));
        assert!(contains_ascii_icase(
            b"0123456789 DATA-WP-interactive",
            b"data-wp-"
        ));
        assert!(!contains_ascii_icase(
            b"0123456789 wp-block-group",
            b"data-wp-"
        ));
        assert!(contains_ascii_icase(b"data-wp-", b"data-wp-"));
        // Regression: SWAR borrow from 0x00 into adjacent 0x01 lane must never
        // produce a false positive match in find_bytes or find_byte.
        assert_eq!(find_bytes(b";:'\"?,.>abcdef", b"'\""), Some(2));
        assert_eq!(find_bytes(b"&'\"abcdef", b"&\""), None);
        assert_eq!(find_bytes(b"<=>abcdef", b"<>"), None);
        assert_eq!(find_bytes(b"&#8217;&#8221;abc", b"'&"), None);
    }

    #[test]
    fn byte_path_helpers_round_trip() {
        let os = os_str_from_bytes(b"wp-content/uploads/file.txt").unwrap();
        assert_eq!(os_str_to_bytes(os), b"wp-content/uploads/file.txt");
        assert_eq!(
            path_from_bytes(b"wp-content/uploads/file.txt"),
            Some(std::path::Path::new("wp-content/uploads/file.txt"))
        );
        #[cfg(not(unix))]
        assert!(os_str_from_bytes(&[0xff, 0xfe]).is_none());
        #[cfg(unix)]
        assert_eq!(
            os_str_to_bytes(os_str_from_bytes(&[0xff, 0xfe]).unwrap()),
            &[0xff, 0xfe]
        );
    }
}
