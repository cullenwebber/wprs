//! getID3 audio and audio-video parser modules:
//! - `getid3_ac3` (`wp-includes/ID3/module.audio.ac3.php`)
//! - `getid3_dts` (`wp-includes/ID3/module.audio.dts.php`)
//! - `getid3_flac` (`wp-includes/ID3/module.audio.flac.php`)
//! - `getid3_ogg` (`wp-includes/ID3/module.audio.ogg.php`)
//! - `getid3_flv` (`wp-includes/ID3/module.audio-video.flv.php`)
//! - `getid3_mp3` (`wp-includes/ID3/module.audio.mp3.php`)
//! - `getid3_riff` (`wp-includes/ID3/module.audio-video.riff.php`)
//! - `getid3_asf` (`wp-includes/ID3/module.audio-video.asf.php`)

use crate::getid3_core::GetId3;
use crate::getid3_extra as gextra;
use crate::getid3_flv::{AmfReader, AmfStream, AvcReader};
use crate::getid3_lib::{self as glib};
use crate::getid3_modules as gmod;
use std::collections::BTreeMap;
use std::fs;
use wprs_php::{Key, PhpArray, Value};

fn k(s: &str) -> Key {
    Key::String(s.as_bytes().to_vec())
}

fn ks(b: &[u8]) -> Key {
    Key::String(b.to_vec())
}

fn vs(s: &str) -> Value {
    Value::String(s.as_bytes().to_vec())
}

fn vb(b: &[u8]) -> Value {
    Value::String(b.to_vec())
}

fn arr_get<'a>(a: &'a PhpArray, name: &str) -> Option<&'a Value> {
    a.get(&k(name))
}

fn arr_get_mut<'a>(a: &'a mut PhpArray, name: &str) -> Option<&'a mut Value> {
    a.get_mut(&k(name))
}

fn arr_ensure_sub<'a>(a: &'a mut PhpArray, name: &str) -> &'a mut PhpArray {
    let key = k(name);
    let is_arr = matches!(a.get(&key), Some(Value::Array(_)));
    if !is_arr {
        a.insert(key.clone(), Value::Array(PhpArray::new()));
    }
    match a.get_mut(&key) {
        Some(Value::Array(sub)) => sub,
        _ => unreachable!(),
    }
}

fn arr_push(a: &mut PhpArray, v: Value) {
    let next = a
        .iter()
        .filter_map(|(k, _)| match k {
            Key::Int(i) => Some(*i),
            Key::String(_) => None,
        })
        .max()
        .map_or(0, |m| m + 1);
    a.insert(Key::Int(next), v);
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

fn val_as_i64(v: &Value) -> i64 {
    match v {
        Value::Int(i) => *i,
        Value::Float(f) => *f as i64,
        Value::Bool(b) => i64::from(*b),
        Value::String(s) => std::str::from_utf8(s)
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok())
            .unwrap_or(0),
        _ => 0,
    }
}

fn val_as_f64(v: &Value) -> f64 {
    match v {
        Value::Int(i) => *i as f64,
        Value::Float(f) => *f,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::String(s) => std::str::from_utf8(s)
            .ok()
            .and_then(|t| t.trim().parse::<f64>().ok())
            .unwrap_or(0.0),
        _ => 0.0,
    }
}

fn slice_bytes(data: &[u8], start: usize, len: Option<usize>) -> Vec<u8> {
    if start >= data.len() {
        return Vec::new();
    }
    match len {
        Some(n) => data[start..(start.saturating_add(n)).min(data.len())].to_vec(),
        None => data[start..].to_vec(),
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    if needle.is_empty() || start > haystack.len() || needle.len() > haystack.len() - start {
        return None;
    }
    haystack[start..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| start + p)
}

fn php_trim_default(b: &[u8]) -> Vec<u8> {
    let ws = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0 | 0x0b);
    let a = b.iter().position(|c| !ws(c)).unwrap_or(b.len());
    let z = b.iter().rposition(|c| !ws(c)).map_or(a, |i| i + 1);
    b[a..z].to_vec()
}

fn php_trim_null(b: &[u8]) -> Vec<u8> {
    let a = b.iter().position(|&c| c != 0).unwrap_or(b.len());
    let z = b.iter().rposition(|&c| c != 0).map_or(a, |i| i + 1);
    b[a..z].to_vec()
}

fn php_div_val(num: f64, den: f64) -> Value {
    let q = num / den;
    if q.is_finite() && q.fract() == 0.0 && q >= i64::MIN as f64 && q <= i64::MAX as f64 {
        Value::Int(q as i64)
    } else {
        Value::Float(q)
    }
}

fn bindec(bits: &[u8]) -> i64 {
    let mut acc: u64 = 0;
    for &b in bits {
        acc = (acc << 1) | u64::from(b == b'1');
    }
    acc as i64
}

fn image_type_to_mime(t: i64) -> &'static str {
    match t {
        1 => "image/gif",
        2 => "image/jpeg",
        3 => "image/png",
        4 => "application/x-shockwave-flash",
        5 => "image/psd",
        6 => "image/bmp",
        7 | 8 => "image/tiff",
        18 => "image/webp",
        _ => "application/octet-stream",
    }
}

fn le2int(b: &[u8]) -> i64 {
    glib::little_endian2int(&vb(b), &Value::Bool(false))
        .map(|v| val_as_i64(&v))
        .unwrap_or(0)
}

fn be2int(b: &[u8]) -> i64 {
    glib::big_endian2int(&vb(b), &Value::Bool(false), &Value::Bool(false))
        .map(|v| val_as_i64(&v))
        .unwrap_or(0)
}

fn print_hex(b: &[u8]) -> String {
    glib::print_hex_bytes(
        &vb(b),
        &Value::Bool(true),
        &Value::Bool(true),
        &Value::Bool(false),
    )
    .map(|v| String::from_utf8_lossy(&v).into_owned())
    .unwrap_or_default()
}

// ============================================================================
// 1. `class getid3_ac3` (`wp-includes/ID3/module.audio.ac3.php`)
// ============================================================================

#[derive(Debug, Default)]
pub struct GetId3Ac3 {
    bsi_bits: Vec<u8>,
    bsi_offset: usize,
}

impl GetId3Ac3 {
    pub const SYNCWORD: i64 = 0x0B77;

    pub fn new() -> Self {
        Self::default()
    }

    /// `getid3_ac3::readHeaderBSI( $length )`
    pub fn read_header_bsi(&mut self, length: usize) -> i64 {
        let data = slice_bytes(&self.bsi_bits, self.bsi_offset, Some(length));
        self.bsi_offset += length;
        bindec(&data)
    }

    /// `getid3_ac3::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        self.bsi_bits.clear();
        self.bsi_offset = 0;

        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        g.info.insert(k("fileformat"), vs("ac3"));
        g.fseek(avoff, 0);
        let temp_hdr = g.fread(100);
        let syncinfo = be2int(&slice_bytes(&temp_hdr, 0, Some(2)));
        self.bsi_bits =
            glib::big_endian2bin(&vb(&slice_bytes(&temp_hdr, 2, None))).unwrap_or_default();
        let bsid_pre = (le2int(&slice_bytes(&temp_hdr, 5, Some(1))) & 0xF8) >> 3;

        if syncinfo != Self::SYNCWORD {
            g.info.remove(&k("fileformat"));
            g.info.remove(&k("ac3"));
            let msg = format!(
                "Expecting \"{:x}\" at offset {avoff}, found \"{:x}\"",
                Self::SYNCWORD,
                syncinfo
            );
            g.handler_error(msg.as_bytes());
            return false;
        }

        {
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(k("dataformat"), vs("ac3"));
            audio.insert(k("bitrate_mode"), vs("cbr"));
            audio.insert(k("lossless"), Value::Bool(false));
        }

        let mut ac3 = PhpArray::new();
        let mut bsi = PhpArray::new();
        let mut flags = PhpArray::new();
        bsi.insert(k("bsid"), Value::Int(bsid_pre));

        if bsid_pre <= 8 {
            // Note pinned PHP: `getid3_lib::Bin2Dec($this->readHeaderBSI(16))`
            // Wait: `readHeaderBSI(16)` returns int (bindec), then Bin2Dec treats decimal string as binary -> matches PHP!
            let crc1_raw = self.read_header_bsi(16);
            let crc1 =
                glib::bin2dec(&Value::Int(crc1_raw), &Value::Bool(false)).unwrap_or(Value::Int(0));
            bsi.insert(k("crc1"), crc1);

            let fscod = self.read_header_bsi(2);
            let frmsizecod = self.read_header_bsi(6);
            bsi.insert(k("fscod"), Value::Int(fscod));
            bsi.insert(k("frmsizecod"), Value::Int(frmsizecod));
            if frmsizecod > 37 {
                g.warning(
                    format!(
                        "Unexpected ac3.bsi.frmsizecod value: {frmsizecod}, bitrate not set correctly"
                    )
                    .as_bytes(),
                );
            }

            let bsid = self.read_header_bsi(5);
            let bsmod = self.read_header_bsi(3);
            let acmod = self.read_header_bsi(3);
            bsi.insert(k("bsid"), Value::Int(bsid));
            bsi.insert(k("bsmod"), Value::Int(bsmod));
            bsi.insert(k("acmod"), Value::Int(acmod));

            if (acmod & 0x01) != 0 {
                let cmixlev = self.read_header_bsi(2);
                bsi.insert(k("cmixlev"), Value::Int(cmixlev));
                ac3.insert(
                    k("center_mix_level"),
                    gmod::ac3_center_mix_level_lookup(&Value::Int(cmixlev))
                        .unwrap_or(Value::Bool(false)),
                );
            }
            if (acmod & 0x04) != 0 {
                let surmixlev = self.read_header_bsi(2);
                bsi.insert(k("surmixlev"), Value::Int(surmixlev));
                ac3.insert(
                    k("surround_mix_level"),
                    gmod::ac3_surround_mix_level_lookup(&Value::Int(surmixlev))
                        .unwrap_or(Value::Bool(false)),
                );
            }
            if acmod == 0x02 {
                let dsurmod = self.read_header_bsi(2);
                bsi.insert(k("dsurmod"), Value::Int(dsurmod));
                ac3.insert(
                    k("dolby_surround_mode"),
                    gmod::ac3_dolby_surround_mode_lookup(&Value::Int(dsurmod))
                        .unwrap_or(Value::Bool(false)),
                );
            }

            let lfeon = self.read_header_bsi(1) != 0;
            flags.insert(k("lfeon"), Value::Bool(lfeon));
            let dialnorm = self.read_header_bsi(5);
            bsi.insert(k("dialnorm"), Value::Int(dialnorm));

            let compr_f = self.read_header_bsi(1) != 0;
            flags.insert(k("compr"), Value::Bool(compr_f));
            if compr_f {
                let compr = self.read_header_bsi(8);
                bsi.insert(k("compr"), Value::Int(compr));
                ac3.insert(
                    k("heavy_compression"),
                    gmod::ac3_heavy_compression(&Value::Int(compr)).unwrap_or(Value::Bool(false)),
                );
            }

            let langcod_f = self.read_header_bsi(1) != 0;
            flags.insert(k("langcod"), Value::Bool(langcod_f));
            if langcod_f {
                let lc = self.read_header_bsi(8);
                bsi.insert(k("langcod"), Value::Int(lc));
            }

            let audprod_f = self.read_header_bsi(1) != 0;
            flags.insert(k("audprodinfo"), Value::Bool(audprod_f));
            if audprod_f {
                let ml = self.read_header_bsi(5);
                let rt = self.read_header_bsi(2);
                bsi.insert(k("mixlevel"), Value::Int(ml));
                bsi.insert(k("roomtyp"), Value::Int(rt));
                ac3.insert(k("mixing_level"), vs(&format!("{}dB", 80 + ml)));
                ac3.insert(
                    k("room_type"),
                    gmod::ac3_room_type_lookup(&Value::Int(rt)).unwrap_or(Value::Bool(false)),
                );
            }

            let dialnorm2 = self.read_header_bsi(5);
            bsi.insert(k("dialnorm2"), Value::Int(dialnorm2));
            ac3.insert(k("dialogue_normalization2"), vs(&format!("-{dialnorm2}dB")));

            let compr2_f = self.read_header_bsi(1) != 0;
            flags.insert(k("compr2"), Value::Bool(compr2_f));
            if compr2_f {
                let compr2 = self.read_header_bsi(8);
                bsi.insert(k("compr2"), Value::Int(compr2));
                ac3.insert(
                    k("heavy_compression2"),
                    gmod::ac3_heavy_compression(&Value::Int(compr2)).unwrap_or(Value::Bool(false)),
                );
            }

            let langcod2_f = self.read_header_bsi(1) != 0;
            flags.insert(k("langcod2"), Value::Bool(langcod2_f));
            if langcod2_f {
                let lc2 = self.read_header_bsi(8);
                bsi.insert(k("langcod2"), Value::Int(lc2));
            }

            let audprod2_f = self.read_header_bsi(1) != 0;
            flags.insert(k("audprodinfo2"), Value::Bool(audprod2_f));
            if audprod2_f {
                let ml2 = self.read_header_bsi(5);
                let rt2 = self.read_header_bsi(2);
                bsi.insert(k("mixlevel2"), Value::Int(ml2));
                bsi.insert(k("roomtyp2"), Value::Int(rt2));
                ac3.insert(k("mixing_level2"), vs(&format!("{}dB", 80 + ml2)));
                ac3.insert(
                    k("room_type2"),
                    gmod::ac3_room_type_lookup(&Value::Int(rt2)).unwrap_or(Value::Bool(false)),
                );
            }

            bsi.insert(k("copyright"), Value::Bool(self.read_header_bsi(1) != 0));
            bsi.insert(k("original"), Value::Bool(self.read_header_bsi(1) != 0));

            let tc1_f = self.read_header_bsi(2);
            flags.insert(k("timecod1"), Value::Int(tc1_f));
            if (tc1_f & 0x01) != 0 {
                let tc1 = self.read_header_bsi(14);
                bsi.insert(k("timecod1"), Value::Int(tc1));
                let v =
                    ((tc1 & 0x3E00) >> 9) * 3600 + ((tc1 & 0x01F8) >> 3) * 60 + (tc1 & 0x0003) * 8;
                ac3.insert(k("timecode1"), Value::Int(v));
            }
            if (tc1_f & 0x02) != 0 {
                let tc2 = self.read_header_bsi(14);
                bsi.insert(k("timecod2"), Value::Int(tc2));
                let v = ((tc2 & 0x3800) >> 11) as f64
                    + (((tc2 & 0x07C0) >> 6) as f64) * (1.0 / 30.0)
                    + ((tc2 & 0x003F) as f64) * ((1.0 / 30.0) / 60.0);
                ac3.insert(k("timecode2"), Value::Float(v));
            }

            let addbsi_f = self.read_header_bsi(1) != 0;
            flags.insert(k("addbsi"), Value::Bool(addbsi_f));
            if addbsi_f {
                let add_len = (self.read_header_bsi(6) + 1) as usize;
                bsi.insert(k("addbsi_length"), Value::Int(add_len as i64));
                let extra = g.fread(add_len);
                if let Ok(extra_bits) = glib::big_endian2bin(&vb(&extra)) {
                    self.bsi_bits.extend_from_slice(&extra_bits);
                }
                let data_bits = slice_bytes(&self.bsi_bits, self.bsi_offset, Some(add_len * 8));
                self.bsi_offset += add_len * 8;
                bsi.insert(k("addbsi_data"), vb(&data_bits));
            }
        } else {
            g.handler_error(
                format!(
                    "Bit stream identification is version {bsid_pre}, but getID3() only understands up to version 16. Please submit a support ticket with a sample file."
                )
                .as_bytes(),
            );
            g.info.remove(&k("ac3"));
            return false;
        }

        let fscod = bsi.get(&k("fscod")).map_or(0, val_as_i64);
        let sr =
            gmod::ac3_sample_rate_code_lookup(&Value::Int(fscod)).unwrap_or(Value::Bool(false));
        ac3.insert(k("sample_rate"), sr.clone());
        if fscod <= 3 {
            arr_ensure_sub(&mut g.info, "audio").insert(k("sample_rate"), sr);
        } else {
            g.warning(format!("Unexpected ac3.bsi.fscod value: {fscod}").as_bytes());
        }

        if let Some(fsc) = bsi.get(&k("frmsizecod")).cloned() {
            let flen =
                gmod::ac3_frame_size_lookup(&fsc, &Value::Int(fscod)).unwrap_or(Value::Bool(false));
            let br = gmod::ac3_bitrate_lookup(&fsc).unwrap_or(Value::Bool(false));
            ac3.insert(k("frame_length"), flen);
            ac3.insert(k("bitrate"), br.clone());
            arr_ensure_sub(&mut g.info, "audio").insert(k("bitrate"), br);
        }

        let acmod = bsi.get(&k("acmod")).map_or(0, val_as_i64);
        if let Some(bsmod) = bsi.get(&k("bsmod")) {
            let st = gmod::ac3_service_type_lookup(bsmod, &Value::Int(acmod))
                .unwrap_or(Value::Bool(false));
            ac3.insert(k("service_type"), st);
        }
        if let Ok(Value::Array(cm)) = gmod::ac3_audio_coding_mode_lookup(&Value::Int(acmod)) {
            for (ck, cv) in cm.iter() {
                ac3.insert(ck.clone(), cv.clone());
            }
        }
        let chmode = match acmod {
            0 | 1 => "mono",
            3 | 4 => "stereo",
            _ => "surround",
        };
        let lfeon = flags.get(&k("lfeon")).is_some_and(Value::to_bool);
        let num_ch = ac3
            .get(&k("num_channels"))
            .cloned()
            .unwrap_or(Value::Int(0));
        {
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(k("channelmode"), vs(chmode));
            if lfeon {
                let s = format!("{}.1", String::from_utf8_lossy(&num_ch.to_string_bytes()));
                audio.insert(k("channels"), vs(&s));
            } else {
                audio.insert(k("channels"), num_ch);
            }
        }

        ac3.insert(k("lfe_enabled"), Value::Bool(lfeon));
        ac3.insert(
            k("channels_enabled"),
            gmod::ac3_channels_enabled_lookup(&Value::Int(acmod), &Value::Bool(lfeon))
                .unwrap_or(Value::Bool(false)),
        );
        let dn = bsi.get(&k("dialnorm")).map_or(0, val_as_i64);
        ac3.insert(k("dialogue_normalization"), vs(&format!("-{dn}dB")));

        bsi.insert(k("flags"), Value::Array(flags));
        let mut raw = PhpArray::new();
        raw.insert(k("bsi"), Value::Array(bsi));
        ac3.insert(k("raw"), Value::Array(raw));
        g.info.insert(k("ac3"), Value::Array(ac3));
        true
    }
}

// ============================================================================
// 2. `class getid3_dts` (`wp-includes/ID3/module.audio.dts.php`)
// ============================================================================

#[derive(Debug, Default)]
pub struct GetId3Dts {
    read_bin_data_offset: usize,
}

impl GetId3Dts {
    pub const SYNCWORDS: [&'static [u8]; 4] = [
        b"\x7F\xFE\x80\x01",
        b"\xFE\x7F\x01\x80",
        b"\x1F\xFF\xE8\x00",
        b"\xFF\x1F\x00\xE8",
    ];

    pub fn new() -> Self {
        Self::default()
    }

    /// `getid3_dts::readBinData( $bin, $length )`
    pub fn read_bin_data(&mut self, bin: &[u8], length: usize) -> i64 {
        let data = slice_bytes(bin, self.read_bin_data_offset, Some(length));
        self.read_bin_data_offset += length;
        bindec(&data)
    }

    /// `getid3_dts::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        g.info.insert(k("fileformat"), vs("dts"));
        g.fseek(avoff, 0);
        let dts_header = g.fread(20);
        let sync = slice_bytes(&dts_header, 0, Some(4));

        let Some(encoding) = Self::SYNCWORDS.iter().position(|&w| w == sync.as_slice()) else {
            g.info.remove(&k("fileformat"));
            let exp: Vec<String> = Self::SYNCWORDS.iter().map(|w| print_hex(w)).collect();
            let msg = format!(
                "Expecting \"{}\" at offset {avoff}, found \"{}\"",
                exp.join("| "),
                print_hex(&sync)
            );
            g.handler_error(msg.as_bytes());
            return false;
        };

        self.read_bin_data_offset = 32;
        let mut fh_bs = Vec::new();
        let mut word_offset = 0usize;
        while word_offset <= dts_header.len() {
            let mut word = slice_bytes(&dts_header, word_offset, Some(2));
            if encoding == 1 || encoding == 3 {
                word.reverse();
            }
            let bits = glib::big_endian2bin(&vb(&word)).unwrap_or_default();
            if encoding == 2 || encoding == 3 {
                fh_bs.extend_from_slice(&slice_bytes(&bits, 2, Some(14)));
            } else {
                fh_bs.extend_from_slice(&bits);
            }
            word_offset += 2;
        }

        let mut raw = PhpArray::new();
        let mut flags = PhpArray::new();
        raw.insert(k("magic"), vb(&sync));
        raw.insert(k("frame_type"), Value::Int(self.read_bin_data(&fh_bs, 1)));
        raw.insert(
            k("deficit_samples"),
            Value::Int(self.read_bin_data(&fh_bs, 5)),
        );
        let crc_present = self.read_bin_data(&fh_bs, 1) != 0;
        flags.insert(k("crc_present"), Value::Bool(crc_present));
        raw.insert(
            k("pcm_sample_blocks"),
            Value::Int(self.read_bin_data(&fh_bs, 7)),
        );
        raw.insert(
            k("frame_byte_size"),
            Value::Int(self.read_bin_data(&fh_bs, 14)),
        );
        let ch_arr = self.read_bin_data(&fh_bs, 6);
        raw.insert(k("channel_arrangement"), Value::Int(ch_arr));
        let sf = self.read_bin_data(&fh_bs, 4);
        raw.insert(k("sample_frequency"), Value::Int(sf));
        let br_idx = self.read_bin_data(&fh_bs, 5);
        raw.insert(k("bitrate"), Value::Int(br_idx));
        flags.insert(
            k("embedded_downmix"),
            Value::Bool(self.read_bin_data(&fh_bs, 1) != 0),
        );
        flags.insert(
            k("dynamicrange"),
            Value::Bool(self.read_bin_data(&fh_bs, 1) != 0),
        );
        flags.insert(
            k("timestamp"),
            Value::Bool(self.read_bin_data(&fh_bs, 1) != 0),
        );
        flags.insert(
            k("auxdata"),
            Value::Bool(self.read_bin_data(&fh_bs, 1) != 0),
        );
        flags.insert(k("hdcd"), Value::Bool(self.read_bin_data(&fh_bs, 1) != 0));
        raw.insert(
            k("extension_audio"),
            Value::Int(self.read_bin_data(&fh_bs, 3)),
        );
        flags.insert(
            k("extended_coding"),
            Value::Bool(self.read_bin_data(&fh_bs, 1) != 0),
        );
        flags.insert(
            k("audio_sync_insertion"),
            Value::Bool(self.read_bin_data(&fh_bs, 1) != 0),
        );
        raw.insert(k("lfe_effects"), Value::Int(self.read_bin_data(&fh_bs, 2)));
        flags.insert(
            k("predictor_history"),
            Value::Bool(self.read_bin_data(&fh_bs, 1) != 0),
        );
        if crc_present {
            raw.insert(k("crc16"), Value::Int(self.read_bin_data(&fh_bs, 16)));
        }
        flags.insert(
            k("mri_perfect_reconst"),
            Value::Bool(self.read_bin_data(&fh_bs, 1) != 0),
        );
        let enc_ver = self.read_bin_data(&fh_bs, 4);
        raw.insert(k("encoder_soft_version"), Value::Int(enc_ver));
        raw.insert(k("copy_history"), Value::Int(self.read_bin_data(&fh_bs, 2)));
        let bps_idx = self.read_bin_data(&fh_bs, 2);
        raw.insert(k("bits_per_sample"), Value::Int(bps_idx));
        flags.insert(
            k("surround_es"),
            Value::Bool(self.read_bin_data(&fh_bs, 1) != 0),
        );
        flags.insert(
            k("front_sum_diff"),
            Value::Bool(self.read_bin_data(&fh_bs, 1) != 0),
        );
        flags.insert(
            k("surround_sum_diff"),
            Value::Bool(self.read_bin_data(&fh_bs, 1) != 0),
        );
        let dn_idx = self.read_bin_data(&fh_bs, 4);
        raw.insert(k("dialog_normalization"), Value::Int(dn_idx));

        let bitrate = gmod::dts_bitrate_lookup(&Value::Int(br_idx)).unwrap_or(Value::Bool(false));
        let bps =
            gmod::dts_bit_per_sample_lookup(&Value::Int(bps_idx)).unwrap_or(Value::Bool(false));
        let sr = gmod::dts_sample_rate_lookup(&Value::Int(sf)).unwrap_or(Value::Bool(false));
        let dn = gmod::dts_dialog_normalization(&Value::Int(dn_idx), &Value::Int(enc_ver))
            .unwrap_or(Value::Bool(false));
        let lossless = br_idx == 31;
        let br_mode = if br_idx == 30 { "vbr" } else { "cbr" };
        let channels = gmod::dts_num_channels_lookup(&Value::Int(ch_arr));
        let ch_name =
            gmod::dts_channel_arrangement_lookup(&Value::Int(ch_arr)).unwrap_or(Value::Bool(false));

        flags.insert(k("lossless"), Value::Bool(lossless));
        let mut dts = PhpArray::new();
        dts.insert(k("raw"), Value::Array(raw));
        dts.insert(k("flags"), Value::Array(flags));
        dts.insert(k("bitrate"), bitrate.clone());
        dts.insert(k("bits_per_sample"), bps.clone());
        dts.insert(k("sample_rate"), sr.clone());
        dts.insert(k("dialog_normalization"), dn);
        dts.insert(k("bitrate_mode"), vs(br_mode));
        dts.insert(k("channels"), channels.clone());
        dts.insert(k("channel_arrangement"), ch_name);
        g.info.insert(k("dts"), Value::Array(dts));

        {
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(k("dataformat"), vs("dts"));
            audio.insert(k("lossless"), Value::Bool(lossless));
            audio.insert(k("bitrate_mode"), vs(br_mode));
            audio.insert(k("bits_per_sample"), bps);
            audio.insert(k("sample_rate"), sr);
            audio.insert(k("channels"), channels);
            audio.insert(k("bitrate"), bitrate.clone());
        }

        if let Some(avend_v) = arr_get(&g.info, "avdataend")
            && matches!(bitrate, Value::Int(b) if b > 0)
        {
            let avend = val_as_i64(avend_v);
            let br_f = val_as_f64(&bitrate);
            let mut pt = ((avend - avoff) as f64) / (br_f / 8.0);
            if encoding == 2 || encoding == 3 {
                pt *= 14.0 / 16.0;
            }
            g.info.insert(k("playtime_seconds"), php_div_val(pt, 1.0));
        }
        true
    }
}

// ============================================================================
// 3. `class getid3_flac` (`wp-includes/ID3/module.audio.flac.php`)
// ============================================================================

#[derive(Debug, Default)]
pub struct GetId3Flac;

impl GetId3Flac {
    pub const SYNCWORD: &'static [u8] = b"fLaC";

    pub fn new() -> Self {
        Self
    }

    /// `getid3_flac::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        g.fseek(avoff, 0);
        let marker = g.fread(4);
        if marker.as_slice() != Self::SYNCWORD {
            let msg = format!(
                "Expecting \"{}\" at offset {avoff}, found \"{}\"",
                print_hex(Self::SYNCWORD),
                print_hex(&marker)
            );
            g.handler_error(msg.as_bytes());
            return false;
        }
        g.info.insert(k("fileformat"), vs("flac"));
        {
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(k("dataformat"), vs("flac"));
            audio.insert(k("bitrate_mode"), vs("vbr"));
            audio.insert(k("lossless"), Value::Bool(true));
        }
        self.parse_metadata(g)
    }

    /// `getid3_flac::parseMETAdata()`
    pub fn parse_metadata(&mut self, g: &mut GetId3) -> bool {
        loop {
            let block_offset = g.ftell();
            let block_header = g.fread(4);
            let lbfbt = be2int(&slice_bytes(&block_header, 0, Some(1)));
            let last_block = (lbfbt & 0x80) != 0;
            let block_type = lbfbt & 0x7F;
            let block_length = be2int(&slice_bytes(&block_header, 1, Some(3)));
            let block_type_text = gmod::flac_meta_block_type_lookup(&Value::Int(block_type))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_else(|_| "reserved".to_string());

            let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
            if block_offset + 4 + block_length > avend {
                g.warning(
                    format!(
                        "METADATA_BLOCK_HEADER.BLOCK_TYPE ({block_type_text}) at offset {block_offset} extends beyond end of file"
                    )
                    .as_bytes(),
                );
                break;
            }
            if block_length < 1 {
                if block_type_text != "reserved" {
                    g.warning(
                        format!(
                            "METADATA_BLOCK_HEADER.BLOCK_LENGTH ({block_type_text}) at offset {block_offset} is zero bytes"
                        )
                        .as_bytes(),
                    );
                    if last_block {
                        break;
                    }
                    continue;
                }
                g.handler_error(
                    format!(
                        "METADATA_BLOCK_HEADER.BLOCK_LENGTH ({block_length}) at offset {block_offset} is invalid"
                    )
                    .as_bytes(),
                );
                break;
            }

            let mut raw = PhpArray::new();
            raw.insert(k("offset"), Value::Int(block_offset));
            raw.insert(k("last_meta_block"), Value::Bool(last_block));
            raw.insert(k("block_type"), Value::Int(block_type));
            raw.insert(k("block_type_text"), vs(&block_type_text));
            raw.insert(k("block_length"), Value::Int(block_length));

            let block_data = if block_type != 0x06 {
                let d = g.fread(block_length as usize);
                raw.insert(k("block_data"), vb(&d));
                d
            } else {
                Vec::new()
            };
            {
                let flac = arr_ensure_sub(&mut g.info, "flac");
                let bt = arr_ensure_sub(flac, &block_type_text);
                bt.insert(k("raw"), Value::Array(raw));
            }

            let ok = match block_type_text.as_str() {
                "STREAMINFO" => self.parse_streaminfo(g, &block_data),
                "PADDING" => {
                    if let Some(Value::Array(flac)) = arr_get_mut(&mut g.info, "flac") {
                        flac.remove(&k("PADDING"));
                    }
                    true
                }
                "APPLICATION" => self.parse_application(g, &block_data),
                "SEEKTABLE" => self.parse_seektable(g, &block_data),
                "VORBIS_COMMENT" => self.parse_vorbis_comment(g, &block_data),
                "CUESHEET" => self.parse_cuesheet(g, &block_data),
                "PICTURE" => self.parse_picture(g),
                _ => {
                    g.warning(
                        format!(
                            "Unhandled METADATA_BLOCK_HEADER.BLOCK_TYPE ({block_type}) at offset {block_offset}"
                        )
                        .as_bytes(),
                    );
                    true
                }
            };
            if !ok {
                return false;
            }

            if let Some(Value::Array(flac)) = arr_get_mut(&mut g.info, "flac")
                && let Some(Value::Array(bt)) = flac.get_mut(&k(&block_type_text))
            {
                bt.remove(&k("raw"));
            }
            let pos = g.ftell();
            g.info.insert(k("avdataoffset"), Value::Int(pos));

            if last_block {
                break;
            }
        }

        // copy VORBIS_COMMENT comments and vendor
        let vc_comments = arr_get(&g.info, "flac")
            .and_then(|v| match v {
                Value::Array(f) => f.get(&k("VORBIS_COMMENT")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(vc) => vc.get(&k("comments")).cloned(),
                _ => None,
            });
        if let Some(c) = vc_comments
            && !is_php_empty(&c)
        {
            arr_ensure_sub(&mut g.info, "flac").insert(k("comments"), c);
        }
        let vc_vendor = arr_get(&g.info, "flac")
            .and_then(|v| match v {
                Value::Array(f) => f.get(&k("VORBIS_COMMENT")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(vc) => vc.get(&k("vendor")).map(Value::to_string_bytes),
                _ => None,
            });
        if let Some(v) = vc_vendor
            && !v.is_empty()
        {
            let cleaned = String::from_utf8_lossy(&v).replace("reference ", "");
            arr_ensure_sub(&mut g.info, "audio").insert(k("encoder"), vs(&cleaned));
        }

        // copy PICTURE entries to flac.comments.picture
        if !matches!(g.option_save_attachments, Value::Bool(false))
            && let Some(Value::Array(pics)) = arr_get(&g.info, "flac").and_then(|v| match v {
                Value::Array(f) => f.get(&k("PICTURE")).cloned(),
                _ => None,
            })
        {
            for (_, entry) in pics.iter() {
                if let Value::Array(ea) = entry
                    && ea.get(&k("data")).is_some_and(|v| !is_php_empty(v))
                {
                    let mut p = PhpArray::new();
                    for pk in [
                        "data",
                        "image_mime",
                        "image_width",
                        "image_height",
                        "imagetype",
                        "picturetype",
                        "description",
                        "datalength",
                    ] {
                        if let Some(val) = ea.get(&k(pk)) {
                            p.insert(k(pk), val.clone());
                        }
                    }
                    let flac = arr_ensure_sub(&mut g.info, "flac");
                    let comm = arr_ensure_sub(flac, "comments");
                    let plist = arr_ensure_sub(comm, "picture");
                    arr_push(plist, Value::Array(p));
                }
            }
        }

        // compression ratio and md5_data_source
        if let Some(Value::Array(si)) = arr_get(&g.info, "flac").and_then(|v| match v {
            Value::Array(f) => f.get(&k("STREAMINFO")).cloned(),
            _ => None,
        }) {
            let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
            let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
            let comp_bytes = avend - avoff;
            let samples = si.get(&k("samples_stream")).map_or(0, val_as_i64);
            let ch = si.get(&k("channels")).map_or(0, val_as_i64);
            let bps = si.get(&k("bits_per_sample")).map_or(0, val_as_i64);
            let uncomp_f = (samples as f64) * (ch as f64) * ((bps as f64) / 8.0);
            {
                let flac = arr_ensure_sub(&mut g.info, "flac");
                flac.insert(k("compressed_audio_bytes"), Value::Int(comp_bytes));
                flac.insert(k("uncompressed_audio_bytes"), php_div_val(uncomp_f, 1.0));
            }
            if uncomp_f == 0.0 && samples > 0 {
                g.handler_error(b"Corrupt FLAC file: uncompressed_audio_bytes == zero");
                return false;
            }
            if comp_bytes != 0 && samples > 0 {
                let ratio = (comp_bytes as f64) / uncomp_f;
                arr_ensure_sub(&mut g.info, "flac")
                    .insert(k("compression_ratio"), Value::Float(ratio));
            }

            if let Some(sig) = si.get(&k("audio_signature")).map(Value::to_string_bytes) {
                if sig == [0u8; 16] {
                    g.warning(
                        b"FLAC STREAMINFO.audio_signature is null (known issue with libOggFLAC)",
                    );
                } else {
                    let mut hex = String::with_capacity(sig.len() * 2);
                    for b in &sig {
                        use std::fmt::Write;
                        let _ = write!(&mut hex, "{b:02x}");
                    }
                    if hex.len() == 32 && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                        g.info.insert(k("md5_data_source"), vs(&hex));
                    }
                }
            }

            if let Some(bps_v) = si.get(&k("bits_per_sample")).cloned() {
                arr_ensure_sub(&mut g.info, "audio").insert(k("bits_per_sample"), bps_v.clone());
                if val_as_i64(&bps_v) == 8 {
                    g.warning(b"FLAC calculates MD5 data strangely on 8-bit audio, so the stored md5_data_source value will not match the decoded WAV file");
                }
            }
        }

        true
    }

    /// `getid3_flac::parseSTREAMINFO( $BlockData )`
    pub fn parse_streaminfo(&mut self, g: &mut GetId3, block_data: &[u8]) -> bool {
        let si_val = gmod::flac_parse_streaminfo_data(&vb(block_data))
            .unwrap_or(Value::Array(PhpArray::new()));
        let Value::Array(si) = si_val else {
            return false;
        };
        arr_ensure_sub(&mut g.info, "flac").insert(k("STREAMINFO"), Value::Array(si.clone()));

        let sr = si.get(&k("sample_rate")).map_or(0, val_as_i64);
        if sr != 0 {
            let ch = si.get(&k("channels")).cloned().unwrap_or(Value::Int(0));
            let bps = si
                .get(&k("bits_per_sample"))
                .cloned()
                .unwrap_or(Value::Int(0));
            let samples = si.get(&k("samples_stream")).map_or(0, val_as_i64);
            let pt = (samples as f64) / (sr as f64);
            {
                let audio = arr_ensure_sub(&mut g.info, "audio");
                audio.insert(k("bitrate_mode"), vs("vbr"));
                audio.insert(k("sample_rate"), Value::Int(sr));
                audio.insert(k("channels"), ch);
                audio.insert(k("bits_per_sample"), bps);
            }
            g.info.insert(k("playtime_seconds"), php_div_val(pt, 1.0));
            if pt > 0.0 {
                let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
                let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
                let br = (((avend - avoff) * 8) as f64) / pt;
                arr_ensure_sub(&mut g.info, "audio").insert(k("bitrate"), php_div_val(br, 1.0));
            }
            true
        } else {
            g.handler_error(b"Corrupt METAdata block: STREAMINFO");
            false
        }
    }

    /// `getid3_flac::parseAPPLICATION( $BlockData )`
    pub fn parse_application(&mut self, g: &mut GetId3, block_data: &[u8]) -> bool {
        let app_id = be2int(&slice_bytes(block_data, 0, Some(4)));
        let name = gmod::flac_application_id_lookup(&Value::Int(app_id)).unwrap_or(vs("reserved"));
        let data = slice_bytes(block_data, 4, None);
        let mut entry = PhpArray::new();
        entry.insert(k("name"), name);
        entry.insert(k("data"), vb(&data));
        let flac = arr_ensure_sub(&mut g.info, "flac");
        let app = arr_ensure_sub(flac, "APPLICATION");
        app.insert(Key::Int(app_id), Value::Array(entry));
        true
    }

    /// `getid3_flac::parseSEEKTABLE( $BlockData )`
    pub fn parse_seektable(&mut self, g: &mut GetId3, block_data: &[u8]) -> bool {
        let mut offset = 0usize;
        let placeholder = [0xFFu8; 8];
        let flac = arr_ensure_sub(&mut g.info, "flac");
        let st = arr_ensure_sub(flac, "SEEKTABLE");
        while offset < block_data.len() {
            let sample_str = slice_bytes(block_data, offset, Some(8));
            offset += 8;
            if sample_str.as_slice() == placeholder {
                let cur = st.get(&k("placeholders")).map_or(0, val_as_i64);
                st.insert(k("placeholders"), Value::Int(cur + 1));
                offset += 10;
            } else {
                let sample_num = be2int(&sample_str);
                let off_val = be2int(&slice_bytes(block_data, offset, Some(8)));
                offset += 8;
                let samples = be2int(&slice_bytes(block_data, offset, Some(2)));
                offset += 2;
                let mut item = PhpArray::new();
                item.insert(k("offset"), Value::Int(off_val));
                item.insert(k("samples"), Value::Int(samples));
                st.insert(Key::Int(sample_num), Value::Array(item));
            }
        }
        true
    }

    /// `getid3_flac::parseVORBIS_COMMENT( $BlockData )`
    pub fn parse_vorbis_comment(&mut self, g: &mut GetId3, _block_data: &[u8]) -> bool {
        let mut ogg = GetId3Ogg::new();
        ogg.parse_vorbis_comments(g);
        if let Some(Value::Array(mut ogg_info)) = g.info.remove(&k("ogg")) {
            ogg_info.remove(&k("comments_raw"));
            arr_ensure_sub(&mut g.info, "flac").insert(k("VORBIS_COMMENT"), Value::Array(ogg_info));
        }
        true
    }

    /// `getid3_flac::parseCUESHEET( $BlockData )`
    pub fn parse_cuesheet(&mut self, g: &mut GetId3, block_data: &[u8]) -> bool {
        let mut offset = 0usize;
        let mcn = php_trim_null(&slice_bytes(block_data, offset, Some(128)));
        offset += 128;
        let lead_in = be2int(&slice_bytes(block_data, offset, Some(8)));
        offset += 8;
        let is_cd = (be2int(&slice_bytes(block_data, offset, Some(1))) & 0x80) != 0;
        offset += 1;
        offset += 258; // reserved
        let num_tracks = be2int(&slice_bytes(block_data, offset, Some(1)));
        offset += 1;

        let mut cs = PhpArray::new();
        cs.insert(k("media_catalog_number"), vb(&mcn));
        cs.insert(k("lead_in_samples"), Value::Int(lead_in));
        let mut flags = PhpArray::new();
        flags.insert(k("is_cd"), Value::Bool(is_cd));
        cs.insert(k("flags"), Value::Array(flags));
        cs.insert(k("number_tracks"), Value::Int(num_tracks));

        let mut tracks = PhpArray::new();
        for _ in 0..num_tracks {
            let t_off = be2int(&slice_bytes(block_data, offset, Some(8)));
            offset += 8;
            let t_num = be2int(&slice_bytes(block_data, offset, Some(1)));
            offset += 1;
            let isrc = slice_bytes(block_data, offset, Some(12));
            offset += 12;
            let t_flags_raw = be2int(&slice_bytes(block_data, offset, Some(1)));
            offset += 1;
            offset += 13; // reserved
            let idx_pts = be2int(&slice_bytes(block_data, offset, Some(1)));
            offset += 1;

            let mut t = PhpArray::new();
            t.insert(k("sample_offset"), Value::Int(t_off));
            t.insert(k("isrc"), vb(&isrc));
            let mut tf = PhpArray::new();
            tf.insert(k("is_audio"), Value::Bool((t_flags_raw & 0x80) != 0));
            tf.insert(k("pre_emphasis"), Value::Bool((t_flags_raw & 0x40) != 0));
            t.insert(k("flags"), Value::Array(tf));
            t.insert(k("index_points"), Value::Int(idx_pts));

            let mut indexes = PhpArray::new();
            for _ in 0..idx_pts {
                let i_off = be2int(&slice_bytes(block_data, offset, Some(8)));
                offset += 8;
                let i_num = be2int(&slice_bytes(block_data, offset, Some(1)));
                offset += 1;
                offset += 3; // reserved
                indexes.insert(Key::Int(i_num), Value::Int(i_off));
            }
            if idx_pts > 0 {
                t.insert(k("indexes"), Value::Array(indexes));
            }
            tracks.insert(Key::Int(t_num), Value::Array(t));
        }
        if num_tracks > 0 {
            cs.insert(k("tracks"), Value::Array(tracks));
        }
        arr_ensure_sub(&mut g.info, "flac").insert(k("CUESHEET"), Value::Array(cs));
        true
    }

    /// `getid3_flac::parsePICTURE()`
    pub fn parse_picture(&mut self, g: &mut GetId3) -> bool {
        let typeid = be2int(&g.fread(4));
        let ptype = gmod::flac_picture_type_lookup(&Value::Int(typeid)).unwrap_or(vs("reserved"));
        let mime_len = be2int(&g.fread(4)) as usize;
        let mime = g.fread(mime_len);
        let descr_len = be2int(&g.fread(4)) as usize;
        let descr = if descr_len > 0 {
            Some(g.fread(descr_len))
        } else {
            None
        };
        let w = be2int(&g.fread(4));
        let h = be2int(&g.fread(4));
        let depth = be2int(&g.fread(4));
        let colors = be2int(&g.fread(4));
        let dlen = be2int(&g.fread(4)) as usize;
        let data = if matches!(g.option_save_attachments, Value::Bool(false)) && mime != b"-->" {
            let cur = g.ftell();
            g.fseek(cur + dlen as i64, 0);
            None
        } else {
            Some(g.fread(dlen))
        };

        let mut pic = PhpArray::new();
        pic.insert(k("typeid"), Value::Int(typeid));
        pic.insert(k("picturetype"), ptype);
        pic.insert(k("image_mime"), vb(&mime));
        if let Some(d) = descr {
            pic.insert(k("description"), vb(&d));
        }
        pic.insert(k("image_width"), Value::Int(w));
        pic.insert(k("image_height"), Value::Int(h));
        pic.insert(k("color_depth"), Value::Int(depth));
        pic.insert(k("colors_indexed"), Value::Int(colors));
        pic.insert(k("datalength"), Value::Int(dlen as i64));
        pic.insert(k("data"), data.map_or(Value::Null, |b| vb(&b)));

        let flac = arr_ensure_sub(&mut g.info, "flac");
        let list = arr_ensure_sub(flac, "PICTURE");
        arr_push(list, Value::Array(pic));
        true
    }
}

// ============================================================================
// 4. `class getid3_ogg` (`wp-includes/ID3/module.audio.ogg.php`)
// ============================================================================

#[derive(Debug, Default)]
pub struct GetId3Ogg;

impl GetId3Ogg {
    pub fn new() -> Self {
        Self
    }

    /// `getid3_ogg::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        g.info.insert(k("fileformat"), vs("ogg"));
        if arr_get(&g.info, "id3v2").is_some() {
            g.warning(b"Illegal ID3v2 tag present.");
        }
        if arr_get(&g.info, "id3v1").is_some() {
            g.warning(b"Illegal ID3v1 tag present.");
        }
        if arr_get(&g.info, "ape").is_some() {
            g.warning(b"Illegal APE tag present.");
        }

        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        g.fseek(avoff, 0);
        let Some(page0) = self.parse_ogg_page_header(g) else {
            let bs = g.fread_buffer_size();
            g.handler_error(format!("Could not find start of Ogg page in the first {bs} bytes (this might not be an Ogg-Vorbis file?)").as_bytes());
            g.info.remove(&k("fileformat"));
            g.info.remove(&k("ogg"));
            return false;
        };
        let seq0 = page0.get(&k("page_seqno")).map_or(0, val_as_i64);
        let plen0 = page0.get(&k("page_length")).map_or(0, val_as_i64) as usize;
        {
            let ogg = arr_ensure_sub(&mut g.info, "ogg");
            arr_ensure_sub(ogg, "pageheader").insert(Key::Int(seq0), Value::Array(page0.clone()));
        }

        if g.ftell() >= g.fread_buffer_size() {
            let bs = g.fread_buffer_size();
            g.handler_error(format!("Could not find start of Ogg page in the first {bs} bytes (this might not be an Ogg-Vorbis file?)").as_bytes());
            g.info.remove(&k("fileformat"));
            g.info.remove(&k("ogg"));
            return false;
        }

        let filedata = g.fread(plen0);
        let mut foff = 0usize;

        if slice_bytes(&filedata, 0, Some(4)) == b"fLaC" {
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(k("dataformat"), vs("flac"));
            audio.insert(k("bitrate_mode"), vs("vbr"));
            audio.insert(k("lossless"), Value::Bool(true));
        } else if slice_bytes(&filedata, 1, Some(6)) == b"vorbis" {
            self.parse_vorbis_page_header(g, &filedata, &mut foff, &page0);
        } else if slice_bytes(&filedata, 0, Some(8)) == b"OpusHead" {
            if !self.parse_opus_page_header(g, &filedata, &mut foff, &page0) {
                return false;
            }
        } else {
            let found_b = slice_bytes(&filedata, 0, Some(8));
            let found = String::from_utf8_lossy(&found_b);
            g.handler_error(
                format!(
                    "Expecting one of \"vorbis\", \"Speex\", \"OpusHead\", \"vorbis\", \"fishhead\", \"theora\", \"fLaC\" identifier strings, found \"{found}\""
                )
                .as_bytes(),
            );
            g.info.remove(&k("ogg"));
            g.info.remove(&k("mime_type"));
            return false;
        }

        // Page 2 - Comment Header
        if let Some(page1) = self.parse_ogg_page_header(g) {
            let seq1 = page1.get(&k("page_seqno")).map_or(0, val_as_i64);
            let plen1 = page1.get(&k("page_length")).map_or(0, val_as_i64) as usize;
            {
                let ogg = arr_ensure_sub(&mut g.info, "ogg");
                arr_ensure_sub(ogg, "pageheader").insert(Key::Int(seq1), Value::Array(page1));
            }
            let df = arr_get(&g.info, "audio")
                .and_then(|v| match v {
                    Value::Array(a) => a.get(&k("dataformat")).map(Value::to_string_bytes),
                    _ => None,
                })
                .unwrap_or_default();
            match df.as_slice() {
                b"vorbis" => {
                    let fd2 = g.fread(plen1);
                    let pt = le2int(&slice_bytes(&fd2, 0, Some(1)));
                    let st = slice_bytes(&fd2, 1, Some(6));
                    if let Some(Value::Array(ogg)) = arr_get_mut(&mut g.info, "ogg")
                        && let Some(Value::Array(ph)) = ogg.get_mut(&k("pageheader"))
                        && let Some(Value::Array(p1)) = ph.get_mut(&Key::Int(seq1))
                    {
                        p1.insert(k("packet_type"), Value::Int(pt));
                        p1.insert(k("stream_type"), vb(&st));
                    }
                    self.parse_vorbis_comments(g);
                }
                b"opus" => {
                    let fd2 = g.fread(plen1);
                    let st = slice_bytes(&fd2, 0, Some(8));
                    if let Some(Value::Array(ogg)) = arr_get_mut(&mut g.info, "ogg")
                        && let Some(Value::Array(ph)) = ogg.get_mut(&k("pageheader"))
                        && let Some(Value::Array(p1)) = ph.get_mut(&Key::Int(seq1))
                    {
                        p1.insert(k("stream_type"), vb(&st));
                    }
                    if st != b"OpusTags" {
                        let s = String::from_utf8_lossy(&st);
                        g.handler_error(
                            format!("Expected \"OpusTags\" as header but got \"{s}\"").as_bytes(),
                        );
                        return false;
                    }
                    self.parse_vorbis_comments(g);
                }
                b"flac" => {
                    let mut flac = GetId3Flac::new();
                    if !flac.parse_metadata(g) {
                        g.handler_error(b"Failed to parse FLAC headers");
                        return false;
                    }
                }
                _ => {}
            }
        }

        // Last Page - Number of Samples
        let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
        let bs = g.fread_buffer_size();
        g.fseek((avend - bs).max(0), 0);
        let mut last_chunk = g.fread(bs as usize);
        last_chunk.reverse();
        if let Some(mut pos) = find_bytes(&last_chunk, b"SggO", 0)
            && pos > 0
        {
            if slice_bytes(&last_chunk, 13, Some(8)) == [0xFFu8; 8]
                && let Some(next_pos) = find_bytes(&last_chunk, b"SggO", pos + 1)
            {
                pos = next_pos;
            }
            g.fseek(avend - (pos as i64 + 4), 0);
            let new_end = g.ftell();
            g.info.insert(k("avdataend"), Value::Int(new_end));
            if let Some(eos) = self.parse_ogg_page_header(g) {
                let samples = eos.get(&k("pcm_abs_position")).map_or(0, val_as_i64);
                {
                    let ogg = arr_ensure_sub(&mut g.info, "ogg");
                    arr_ensure_sub(ogg, "pageheader").insert(k("eos"), Value::Array(eos));
                    ogg.insert(k("samples"), Value::Int(samples));
                }
                if samples == 0 {
                    g.handler_error(b"Corrupt Ogg file: eos.number of samples == zero");
                    return false;
                }
                let sr = arr_get(&g.info, "audio")
                    .and_then(|v| match v {
                        Value::Array(a) => a.get(&k("sample_rate")).map(val_as_i64),
                        _ => None,
                    })
                    .unwrap_or(0);
                if sr != 0 {
                    let cur_avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
                    let br_avg =
                        (((new_end - cur_avoff) * 8) as f64) * (sr as f64) / (samples as f64);
                    arr_ensure_sub(&mut g.info, "ogg")
                        .insert(k("bitrate_average"), php_div_val(br_avg, 1.0));
                }
            }
        }

        // audio.bitrate & playtime_seconds
        let br_opt = arr_get(&g.info, "ogg").and_then(|v| match v {
            Value::Array(o) => {
                if let Some(ba) = o.get(&k("bitrate_average"))
                    && !is_php_empty(ba)
                {
                    return Some(ba.clone());
                }
                if let Some(bn) = o.get(&k("bitrate_nominal"))
                    && !is_php_empty(bn)
                {
                    return Some(bn.clone());
                }
                if let (Some(mn), Some(mx)) = (o.get(&k("bitrate_min")), o.get(&k("bitrate_max")))
                    && !is_php_empty(mn)
                    && !is_php_empty(mx)
                {
                    return Some(php_div_val(val_as_f64(mn) + val_as_f64(mx), 2.0));
                }
                None
            }
            _ => None,
        });
        if let Some(br) = br_opt {
            arr_ensure_sub(&mut g.info, "audio").insert(k("bitrate"), br);
        }
        if let Some(br) = arr_get(&g.info, "audio").and_then(|v| match v {
            Value::Array(a) => a.get(&k("bitrate")).cloned(),
            _ => None,
        }) && arr_get(&g.info, "playtime_seconds").is_none()
        {
            if val_as_f64(&br) == 0.0 {
                g.handler_error(b"Corrupt Ogg file: bitrate_audio == zero");
                return false;
            }
            let cur_end = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
            let cur_off = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
            let pt = (((cur_end - cur_off) * 8) as f64) / val_as_f64(&br);
            g.info.insert(k("playtime_seconds"), Value::Float(pt));
        }

        // vendor -> encoder & encoder_options
        let vendor_opt = arr_get(&g.info, "ogg").and_then(|v| match v {
            Value::Array(o) => o.get(&k("vendor")).map(Value::to_string_bytes),
            _ => None,
        });
        if let Some(vendor_b) = vendor_opt {
            let vendor_s = String::from_utf8_lossy(&vendor_b);
            let enc = vendor_s
                .strip_prefix("Encoded with ")
                .unwrap_or(&vendor_s)
                .to_string();
            arr_ensure_sub(&mut g.info, "audio").insert(k("encoder"), vs(&enc));
            let is_vorbis = arr_get(&g.info, "audio")
                .and_then(|v| match v {
                    Value::Array(a) => a.get(&k("dataformat")).map(Value::to_string_bytes),
                    _ => None,
                })
                .is_some_and(|b| b == b"vorbis");
            if is_vorbis {
                let bmode = arr_get(&g.info, "audio")
                    .and_then(|v| match v {
                        Value::Array(a) => a.get(&k("bitrate_mode")).map(Value::to_string_bytes),
                        _ => None,
                    })
                    .unwrap_or_default();
                let ch = arr_get(&g.info, "audio")
                    .and_then(|v| match v {
                        Value::Array(a) => a.get(&k("channels")).map(val_as_i64),
                        _ => None,
                    })
                    .unwrap_or(0);
                let sr = arr_get(&g.info, "audio")
                    .and_then(|v| match v {
                        Value::Array(a) => a.get(&k("sample_rate")).map(val_as_i64),
                        _ => None,
                    })
                    .unwrap_or(0);
                let bnom = arr_get(&g.info, "ogg")
                    .and_then(|v| match v {
                        Value::Array(o) => o.get(&k("bitrate_nominal")).map(val_as_i64),
                        _ => None,
                    })
                    .unwrap_or(0);
                let mut enc_opts: Option<String> = None;
                if enc.starts_with("Xiph.Org") {
                    if bmode == b"abr" {
                        enc_opts = Some(format!("-b {}", ((bnom as f64) / 1000.0).round() as i64));
                    } else if bmode == b"vbr"
                        && ch == 2
                        && (44100..=48000).contains(&sr)
                        && let Ok(q) = gmod::ogg_get_quality_from_nominal_bitrate(&Value::Int(bnom))
                    {
                        enc_opts = Some(format!(
                            "-q {}",
                            String::from_utf8_lossy(&q.to_string_bytes())
                        ));
                    }
                }
                if enc_opts.is_none() && bnom != 0 {
                    enc_opts = Some(format!(
                        "Nominal bitrate: {}kbps",
                        ((bnom as f64) / 1000.0).round() as i64
                    ));
                }
                if let Some(eo) = enc_opts {
                    arr_ensure_sub(&mut g.info, "audio").insert(k("encoder_options"), vs(&eo));
                }
            }
        }

        true
    }

    /// `getid3_ogg::ParseOggPageHeader()`
    pub fn parse_ogg_page_header(&mut self, g: &mut GetId3) -> Option<PhpArray> {
        let start_offset = g.ftell();
        let buf_sz = g.fread_buffer_size() as usize;
        let mut filedata = g.fread(buf_sz);
        let mut foff = 0usize;
        loop {
            if slice_bytes(&filedata, foff, Some(4)) == b"OggS" {
                foff += 4;
                break;
            }
            foff += 1;
            if (g.ftell() - start_offset) >= g.fread_buffer_size() && foff + 4 > filedata.len() {
                return None;
            }
            if foff + 28 > filedata.len() {
                if g.feof() {
                    return None;
                }
                let more = g.fread(buf_sz);
                if more.is_empty() {
                    return None;
                }
                filedata.extend_from_slice(&more);
            }
        }

        let mut hdr = PhpArray::new();
        hdr.insert(k("page_start_offset"), Value::Int(start_offset));
        hdr.insert(
            k("stream_structver"),
            Value::Int(le2int(&slice_bytes(&filedata, foff, Some(1)))),
        );
        foff += 1;
        let flags_raw = le2int(&slice_bytes(&filedata, foff, Some(1)));
        foff += 1;
        hdr.insert(k("flags_raw"), Value::Int(flags_raw));
        let mut flags = PhpArray::new();
        flags.insert(k("fresh"), Value::Bool((flags_raw & 0x01) != 0));
        flags.insert(k("bos"), Value::Bool((flags_raw & 0x02) != 0));
        flags.insert(k("eos"), Value::Bool((flags_raw & 0x04) != 0));
        hdr.insert(k("flags"), Value::Array(flags));

        hdr.insert(
            k("pcm_abs_position"),
            Value::Int(le2int(&slice_bytes(&filedata, foff, Some(8)))),
        );
        foff += 8;
        hdr.insert(
            k("stream_serialno"),
            Value::Int(le2int(&slice_bytes(&filedata, foff, Some(4)))),
        );
        foff += 4;
        hdr.insert(
            k("page_seqno"),
            Value::Int(le2int(&slice_bytes(&filedata, foff, Some(4)))),
        );
        foff += 4;
        hdr.insert(
            k("page_checksum"),
            Value::Int(le2int(&slice_bytes(&filedata, foff, Some(4)))),
        );
        foff += 4;
        let page_segments = le2int(&slice_bytes(&filedata, foff, Some(1)));
        foff += 1;
        hdr.insert(k("page_segments"), Value::Int(page_segments));

        let mut page_length = 0i64;
        let mut seg_table = PhpArray::new();
        for i in 0..page_segments {
            let s = le2int(&slice_bytes(&filedata, foff, Some(1)));
            foff += 1;
            seg_table.insert(Key::Int(i), Value::Int(s));
            page_length += s;
        }
        hdr.insert(k("page_length"), Value::Int(page_length));
        if page_segments > 0 {
            hdr.insert(k("segment_table"), Value::Array(seg_table));
        }
        let header_end = start_offset + foff as i64;
        let page_end = header_end + page_length;
        hdr.insert(k("header_end_offset"), Value::Int(header_end));
        hdr.insert(k("page_end_offset"), Value::Int(page_end));
        g.fseek(header_end, 0);
        Some(hdr)
    }

    /// `getid3_ogg::ParseVorbisPageHeader( &$filedata, &$filedataoffset, &$oggpageinfo )`
    pub fn parse_vorbis_page_header(
        &mut self,
        g: &mut GetId3,
        filedata: &[u8],
        foff: &mut usize,
        pageinfo: &PhpArray,
    ) -> bool {
        let seq = pageinfo.get(&k("page_seqno")).map_or(0, val_as_i64);
        {
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(k("dataformat"), vs("vorbis"));
            audio.insert(k("lossless"), Value::Bool(false));
        }
        let pkt_type = le2int(&slice_bytes(filedata, *foff, Some(1)));
        *foff += 1;
        let stype = slice_bytes(filedata, *foff, Some(6));
        *foff += 6;
        let bsver = le2int(&slice_bytes(filedata, *foff, Some(4)));
        *foff += 4;
        let nch = le2int(&slice_bytes(filedata, *foff, Some(1)));
        *foff += 1;
        let sr = le2int(&slice_bytes(filedata, *foff, Some(4)));
        *foff += 4;

        {
            let ogg = arr_ensure_sub(&mut g.info, "ogg");
            let ph = arr_ensure_sub(ogg, "pageheader");
            if let Some(Value::Array(p)) = ph.get_mut(&Key::Int(seq)) {
                p.insert(k("packet_type"), Value::Int(pkt_type));
                p.insert(k("stream_type"), vb(&stype));
            }
            ogg.insert(k("bitstreamversion"), Value::Int(bsver));
            ogg.insert(k("numberofchannels"), Value::Int(nch));
            ogg.insert(k("samplerate"), Value::Int(sr));
        }
        arr_ensure_sub(&mut g.info, "audio").insert(k("channels"), Value::Int(nch));
        if sr == 0 {
            g.handler_error(b"Corrupt Ogg file: sample rate == zero");
            return false;
        }
        arr_ensure_sub(&mut g.info, "audio").insert(k("sample_rate"), Value::Int(sr));

        let bmax = le2int(&slice_bytes(filedata, *foff, Some(4)));
        *foff += 4;
        let bnom = le2int(&slice_bytes(filedata, *foff, Some(4)));
        *foff += 4;
        let bmin = le2int(&slice_bytes(filedata, *foff, Some(4)));
        *foff += 4;
        let bs_byte = le2int(&slice_bytes(filedata, *foff, Some(1)));
        let bs_small = 1i64 << (bs_byte & 0x0F);
        let bs_large = 1i64 << ((bs_byte & 0xF0) >> 4);

        let mut bmode = "vbr";
        let ogg = arr_ensure_sub(&mut g.info, "ogg");
        ogg.insert(k("samples"), Value::Int(0));
        ogg.insert(k("bitrate_average"), Value::Int(0));
        if bmax != 0xFFFF_FFFF {
            ogg.insert(k("bitrate_max"), Value::Int(bmax));
        } else {
            bmode = "abr";
        }
        if bnom != 0xFFFF_FFFF {
            ogg.insert(k("bitrate_nominal"), Value::Int(bnom));
        }
        if bmin != 0xFFFF_FFFF {
            ogg.insert(k("bitrate_min"), Value::Int(bmin));
        } else {
            bmode = "abr";
        }
        ogg.insert(k("blocksize_small"), Value::Int(bs_small));
        ogg.insert(k("blocksize_large"), Value::Int(bs_large));
        ogg.insert(k("stop_bit"), Value::Int(bs_byte));
        arr_ensure_sub(&mut g.info, "audio").insert(k("bitrate_mode"), vs(bmode));
        true
    }

    /// `getid3_ogg::ParseOpusPageHeader( &$filedata, &$filedataoffset, &$oggpageinfo )`
    pub fn parse_opus_page_header(
        &mut self,
        g: &mut GetId3,
        filedata: &[u8],
        foff: &mut usize,
        _pageinfo: &PhpArray,
    ) -> bool {
        {
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(k("dataformat"), vs("opus"));
            audio.insert(k("bitrate_mode"), vs("vbr"));
            audio.insert(k("lossless"), Value::Bool(false));
        }
        g.info.insert(k("mime_type"), vs("audio/ogg; codecs=opus"));

        let magic = slice_bytes(filedata, *foff, Some(8));
        *foff += 8;
        let ver = le2int(&slice_bytes(filedata, *foff, Some(1)));
        *foff += 1;
        let mut opus_ph = PhpArray::new();
        opus_ph.insert(k("opus_magic"), vb(&magic));
        opus_ph.insert(k("version"), Value::Int(ver));
        if !(1..=15).contains(&ver) {
            let ogg = arr_ensure_sub(&mut g.info, "ogg");
            arr_ensure_sub(ogg, "pageheader").insert(k("opus"), Value::Array(opus_ph));
            g.handler_error(b"Unknown opus version number (only accepting 1-15)");
            return false;
        }
        let ch = le2int(&slice_bytes(filedata, *foff, Some(1)));
        *foff += 1;
        opus_ph.insert(k("out_channel_count"), Value::Int(ch));
        if ch == 0 {
            let ogg = arr_ensure_sub(&mut g.info, "ogg");
            arr_ensure_sub(ogg, "pageheader").insert(k("opus"), Value::Array(opus_ph));
            g.handler_error(b"Invalid channel count in opus header (must not be zero)");
            return false;
        }
        let pre_skip = le2int(&slice_bytes(filedata, *foff, Some(2)));
        *foff += 2;
        let input_sr = le2int(&slice_bytes(filedata, *foff, Some(4)));
        *foff += 4;
        opus_ph.insert(k("pre_skip"), Value::Int(pre_skip));
        opus_ph.insert(k("input_sample_rate"), Value::Int(input_sr));
        {
            let ogg = arr_ensure_sub(&mut g.info, "ogg");
            arr_ensure_sub(ogg, "pageheader").insert(k("opus"), Value::Array(opus_ph));
        }
        let mut opus = PhpArray::new();
        opus.insert(k("opus_version"), Value::Int(ver));
        opus.insert(k("sample_rate_input"), Value::Int(input_sr));
        opus.insert(k("out_channel_count"), Value::Int(ch));
        g.info.insert(k("opus"), Value::Array(opus));
        {
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(k("channels"), Value::Int(ch));
            audio.insert(k("sample_rate_input"), Value::Int(input_sr));
            audio.insert(k("sample_rate"), Value::Int(48000));
        }
        true
    }

    /// `getid3_ogg::ParseVorbisComments()`
    pub fn parse_vorbis_comments(&mut self, g: &mut GetId3) -> bool {
        let orig_offset = g.ftell();
        let df = arr_get(&g.info, "audio")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("dataformat")).map(Value::to_string_bytes),
                _ => None,
            })
            .unwrap_or_default();

        let (comment_start_offset, mut commentdata_offset, commentdata): (i64, usize, Vec<u8>) =
            match df.as_slice() {
                b"vorbis" | b"speex" | b"opus" => {
                    let Some(page1) = arr_get(&g.info, "ogg")
                        .and_then(|v| match v {
                            Value::Array(o) => o.get(&k("pageheader")),
                            _ => None,
                        })
                        .and_then(|v| match v {
                            Value::Array(ph) => ph.get(&Key::Int(1)).cloned(),
                            _ => None,
                        })
                    else {
                        return false;
                    };
                    let start = match &page1 {
                        Value::Array(p) => p.get(&k("page_start_offset")).map_or(0, val_as_i64),
                        _ => 0,
                    };
                    let segs = match &page1 {
                        Value::Array(p) => p.get(&k("page_segments")).map_or(0, val_as_i64),
                        _ => 0,
                    };
                    g.fseek(start, 0);
                    let mut off = (27 + segs) as usize;
                    let seglen = gmod::ogg_page_segment_length(&page1, &Value::Int(1))
                        .map(|v| val_as_i64(&v))
                        .unwrap_or(0) as usize;
                    let data = g.fread(seglen + off);
                    if df.as_slice() == b"vorbis" {
                        off += 7;
                    } else if df.as_slice() == b"opus" {
                        off += 8;
                    }
                    (start, off, data)
                }
                b"flac" => {
                    let raw_opt = arr_get(&g.info, "flac")
                        .and_then(|v| match v {
                            Value::Array(f) => f.get(&k("VORBIS_COMMENT")),
                            _ => None,
                        })
                        .and_then(|v| match v {
                            Value::Array(vc) => vc.get(&k("raw")),
                            _ => None,
                        });
                    let (start, blen) = match raw_opt {
                        Some(Value::Array(r)) => (
                            r.get(&k("offset")).map_or(0, val_as_i64) + 4,
                            r.get(&k("block_length")).map_or(0, val_as_i64) as usize,
                        ),
                        _ => return false,
                    };
                    g.fseek(start, 0);
                    let data = g.fread(blen);
                    (start, 0, data)
                }
                _ => return false,
            };

        let vendor_sz = le2int(&slice_bytes(&commentdata, commentdata_offset, Some(4))) as usize;
        commentdata_offset += 4;
        let vendor = slice_bytes(&commentdata, commentdata_offset, Some(vendor_sz));
        commentdata_offset += vendor_sz;
        arr_ensure_sub(&mut g.info, "ogg").insert(k("vendor"), vb(&vendor));

        let comments_count = le2int(&slice_bytes(&commentdata, commentdata_offset, Some(4)));
        commentdata_offset += 4;
        g.info.insert(
            k("avdataoffset"),
            Value::Int(comment_start_offset + commentdata_offset as i64),
        );

        let mut comments = PhpArray::new();
        for i in 0..comments_count {
            if i >= 10000 {
                g.warning(
                    format!(
                        "Unexpectedly large number ({comments_count}) of Ogg comments - breaking after reading {i} comments"
                    )
                    .as_bytes(),
                );
                break;
            }
            let dataoffset = comment_start_offset + commentdata_offset as i64;
            let sz = le2int(&slice_bytes(&commentdata, commentdata_offset, Some(4))) as usize;
            g.info
                .insert(k("avdataoffset"), Value::Int(dataoffset + sz as i64 + 4));
            commentdata_offset += 4;
            let cstr = slice_bytes(&commentdata, commentdata_offset, Some(sz));
            commentdata_offset += sz;

            if cstr.is_empty() {
                g.warning(format!("Blank Ogg comment [{i}]").as_bytes());
            } else if let Some(eq) = cstr.iter().position(|&b| b == b'=') {
                let ckey = String::from_utf8_lossy(&cstr[..eq]).to_ascii_lowercase();
                let cval = &cstr[eq + 1..];
                let bucket = arr_ensure_sub(&mut comments, &ckey);
                arr_push(bucket, vb(cval));
            } else {
                let s = String::from_utf8_lossy(&cstr);
                g.warning(
                    format!(
                        "[known problem with CDex >= v1.40, < v1.50b7] Invalid Ogg comment name/value pair [{i}]: {s}"
                    )
                    .as_bytes(),
                );
            }
        }

        // Extract ReplayGain tags from vorbis comments
        let mut rg_keys_to_remove = Vec::new();
        for (ck, cv) in comments.iter() {
            let Key::String(kb) = ck else { continue };
            let first = match cv {
                Value::Array(a) => a
                    .get(&Key::Int(0))
                    .map(Value::to_string_bytes)
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            let fval = std::str::from_utf8(&first)
                .ok()
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            match kb.as_slice() {
                b"rg_audiophile" | b"replaygain_album_gain" => {
                    let rg = arr_ensure_sub(&mut g.info, "replay_gain");
                    arr_ensure_sub(rg, "album").insert(k("adjustment"), Value::Float(fval));
                    rg_keys_to_remove.push(ck.clone());
                }
                b"rg_radio" | b"replaygain_track_gain" => {
                    let rg = arr_ensure_sub(&mut g.info, "replay_gain");
                    arr_ensure_sub(rg, "track").insert(k("adjustment"), Value::Float(fval));
                    rg_keys_to_remove.push(ck.clone());
                }
                b"replaygain_album_peak" => {
                    let rg = arr_ensure_sub(&mut g.info, "replay_gain");
                    arr_ensure_sub(rg, "album").insert(k("peak"), Value::Float(fval));
                    rg_keys_to_remove.push(ck.clone());
                }
                b"rg_peak" | b"replaygain_track_peak" => {
                    let rg = arr_ensure_sub(&mut g.info, "replay_gain");
                    arr_ensure_sub(rg, "track").insert(k("peak"), Value::Float(fval));
                    rg_keys_to_remove.push(ck.clone());
                }
                b"replaygain_reference_loudness" => {
                    arr_ensure_sub(&mut g.info, "replay_gain")
                        .insert(k("reference_volume"), Value::Float(fval));
                    rg_keys_to_remove.push(ck.clone());
                }
                _ => {}
            }
        }
        for rk in rg_keys_to_remove {
            comments.remove(&rk);
        }

        arr_ensure_sub(&mut g.info, "ogg").insert(k("comments_raw"), Value::Array(PhpArray::new()));
        if comments.iter().next().is_some() {
            arr_ensure_sub(&mut g.info, "ogg").insert(k("comments"), Value::Array(comments));
        }

        if df.as_slice() == b"flac" {
            g.fseek(orig_offset, 0);
        }
        true
    }
}

// ============================================================================
// 5. `class getid3_flv` (`wp-includes/ID3/module.audio-video.flv.php`)
// ============================================================================

#[derive(Debug)]
pub struct GetId3Flv {
    pub max_frames: usize,
}

impl Default for GetId3Flv {
    fn default() -> Self {
        Self::new()
    }
}

impl GetId3Flv {
    pub const MAGIC: &'static [u8] = b"FLV";

    pub fn new() -> Self {
        Self { max_frames: 100000 }
    }

    /// `getid3_flv::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
        g.fseek(avoff, 0);
        let hdr = g.fread(5);
        let sig = slice_bytes(&hdr, 0, Some(3));
        let version = be2int(&slice_bytes(&hdr, 3, Some(1)));
        let type_flags = be2int(&slice_bytes(&hdr, 4, Some(1)));

        if sig.as_slice() != Self::MAGIC {
            g.handler_error(
                format!(
                    "Expecting \"{}\" at offset {avoff}, found \"{}\"",
                    print_hex(Self::MAGIC),
                    print_hex(&sig)
                )
                .as_bytes(),
            );
            g.info.remove(&k("flv"));
            g.info.remove(&k("fileformat"));
            return false;
        }

        g.info.insert(k("fileformat"), vs("flv"));
        let has_audio = (type_flags & 0x04) != 0;
        let has_video = (type_flags & 0x01) != 0;
        let mut flv_hdr = PhpArray::new();
        flv_hdr.insert(k("signature"), vb(&sig));
        flv_hdr.insert(k("version"), Value::Int(version));
        flv_hdr.insert(k("hasAudio"), Value::Bool(has_audio));
        flv_hdr.insert(k("hasVideo"), Value::Bool(has_video));
        arr_ensure_sub(&mut g.info, "flv").insert(k("header"), Value::Array(flv_hdr));

        let frame_sz_data_len = be2int(&g.fread(4));
        if frame_sz_data_len > 9 {
            g.fseek(frame_sz_data_len - 9, 1);
        }

        let mut duration = 0i64;
        let mut found_video = false;
        let mut found_audio = false;
        let mut found_meta = false;
        let mut found_valid_meta_playtime = false;
        let mut tag_parse_count = 0usize;
        let mut fc_total = 0i64;
        let mut fc_audio = 0i64;
        let mut fc_video = 0i64;

        while (g.ftell() + 16) < avend
            && (tag_parse_count <= self.max_frames || !found_valid_meta_playtime)
        {
            tag_parse_count += 1;
            let th = g.fread(16);
            if th.len() < 16 {
                break;
            }
            let tag_type = be2int(&th[4..5]);
            let data_len = be2int(&th[5..8]);
            let timestamp = be2int(&th[8..11]);
            let last_hdr_byte = be2int(&th[15..16]);
            let next_offset = g.ftell() - 1 + data_len;
            if timestamp > duration {
                duration = timestamp;
            }
            fc_total += 1;
            match tag_type {
                8 => {
                    fc_audio += 1;
                    if !found_audio {
                        found_audio = true;
                        let mut fa = PhpArray::new();
                        fa.insert(k("audioFormat"), Value::Int((last_hdr_byte >> 4) & 0x0F));
                        fa.insert(k("audioRate"), Value::Int((last_hdr_byte >> 2) & 0x03));
                        fa.insert(
                            k("audioSampleSize"),
                            Value::Int((last_hdr_byte >> 1) & 0x01),
                        );
                        fa.insert(k("audioType"), Value::Int(last_hdr_byte & 0x01));
                        arr_ensure_sub(&mut g.info, "flv").insert(k("audio"), Value::Array(fa));
                    }
                }
                9 => {
                    fc_video += 1;
                    if !found_video {
                        found_video = true;
                        let vcodec = last_hdr_byte & 0x07;
                        let mut fv = PhpArray::new();
                        fv.insert(k("videoCodec"), Value::Int(vcodec));
                        arr_ensure_sub(&mut g.info, "flv").insert(k("video"), Value::Array(fv));
                        let vhdr = g.fread(11);
                        if vcodec == 7 {
                            // H264
                            if be2int(&slice_bytes(&vhdr, 0, Some(1))) == 0 {
                                let num_sps = be2int(&slice_bytes(&vhdr, 8, Some(1)));
                                if (num_sps & 0x1F) != 0 {
                                    let sps_sz = le2int(&slice_bytes(&vhdr, 9, Some(2))) as usize;
                                    let sps = g.fread(sps_sz);
                                    if sps.len() == sps_sz {
                                        let mut reader = AvcReader::new(sps);
                                        reader.read_data();
                                        let props = reader.properties();
                                        let video = arr_ensure_sub(&mut g.info, "video");
                                        if let Some(w) = props.get(&k("width")) {
                                            video.insert(k("resolution_x"), w.clone());
                                        }
                                        if let Some(h) = props.get(&k("height")) {
                                            video.insert(k("resolution_y"), h.clone());
                                        }
                                    }
                                }
                            }
                        } else if vcodec == 2 {
                            // H263
                            let ptype = (be2int(&slice_bytes(&vhdr, 3, Some(2))) >> 7) & 0x0007;
                            let flv = arr_ensure_sub(&mut g.info, "flv");
                            arr_ensure_sub(flv, "header")
                                .insert(k("videoSizeType"), Value::Int(ptype));
                            let (rx, ry) = match ptype {
                                0 => (
                                    (be2int(&slice_bytes(&vhdr, 4, Some(2))) >> 7) & 0xFF,
                                    (be2int(&slice_bytes(&vhdr, 5, Some(2))) >> 7) & 0xFF,
                                ),
                                1 => (
                                    (be2int(&slice_bytes(&vhdr, 4, Some(3))) >> 7) & 0xFFFF,
                                    (be2int(&slice_bytes(&vhdr, 6, Some(3))) >> 7) & 0xFFFF,
                                ),
                                2 => (352, 288),
                                3 => (176, 144),
                                4 => (128, 96),
                                5 => (320, 240),
                                6 => (160, 120),
                                _ => (0, 0),
                            };
                            let video = arr_ensure_sub(&mut g.info, "video");
                            video.insert(k("resolution_x"), Value::Int(rx));
                            video.insert(k("resolution_y"), Value::Int(ry));
                        }
                        let rx_ry = arr_get(&g.info, "video").and_then(|v| match v {
                            Value::Array(va) => Some((
                                va.get(&k("resolution_x")).map_or(0, val_as_i64),
                                va.get(&k("resolution_y")).map_or(0, val_as_i64),
                            )),
                            _ => None,
                        });
                        if let Some((rx, ry)) = rx_ry
                            && rx != 0
                            && ry != 0
                        {
                            arr_ensure_sub(&mut g.info, "video")
                                .insert(k("pixel_aspect_ratio"), php_div_val(rx as f64, ry as f64));
                        }
                    }
                }
                18 if !found_meta => {
                    found_meta = true;
                    g.fseek(-1, 1);
                    let chunk = g.fread(data_len as usize);
                    let stream = AmfStream::new(chunk);
                    let mut reader = AmfReader::new(stream);
                    if let Ok(ev_name) = reader.read_data()
                        && let Ok(ev_val) = reader.read_data()
                    {
                        let ev_key =
                            String::from_utf8_lossy(&ev_name.to_string_bytes()).into_owned();
                        {
                            let flv = arr_ensure_sub(&mut g.info, "flv");
                            arr_ensure_sub(flv, "meta").insert(k(&ev_key), ev_val.clone());
                        }
                        if ev_key == "onMetaData"
                            && let Value::Array(md) = ev_val
                        {
                            for (src, dst) in [
                                ("framerate", "frame_rate"),
                                ("width", "resolution_x"),
                                ("height", "resolution_y"),
                                ("audiodatarate", "bitrate"),
                                ("videodatarate", "bitrate"),
                            ] {
                                if let Some(mv) = md.get(&k(src)) {
                                    match src {
                                        "width" | "height" => {
                                            arr_ensure_sub(&mut g.info, "video").insert(
                                                k(dst),
                                                Value::Int(val_as_f64(mv).round() as i64),
                                            );
                                        }
                                        "audiodatarate" => {
                                            let v = (val_as_f64(mv) * 1000.0).round();
                                            arr_ensure_sub(&mut g.info, "audio").insert(
                                                k(dst),
                                                glib::cast_as_int(&Value::Float(v)),
                                            );
                                        }
                                        _ => {
                                            arr_ensure_sub(&mut g.info, "video")
                                                .insert(k(dst), mv.clone());
                                        }
                                    }
                                }
                            }
                            if md.get(&k("duration")).is_some_and(|v| !is_php_empty(v)) {
                                found_valid_meta_playtime = true;
                            }
                        }
                    }
                }
                _ => {}
            }
            g.fseek(next_offset, 0);
        }

        let mut fc = PhpArray::new();
        fc.insert(k("total"), Value::Int(fc_total));
        fc.insert(k("audio"), Value::Int(fc_audio));
        fc.insert(k("video"), Value::Int(fc_video));
        arr_ensure_sub(&mut g.info, "flv").insert(k("framecount"), Value::Array(fc));

        let pt = (duration as f64) / 1000.0;
        g.info.insert(k("playtime_seconds"), php_div_val(pt, 1.0));
        if pt > 0.0 {
            let br = (((avend - avoff) * 8) as f64) / pt;
            g.info.insert(k("bitrate"), php_div_val(br, 1.0));
        }

        if has_audio
            && let Some(Value::Array(fa)) = arr_get(&g.info, "flv").and_then(|v| match v {
                Value::Array(f) => f.get(&k("audio")).cloned(),
                _ => None,
            })
        {
            let af = fa.get(&k("audioFormat")).cloned().unwrap_or(Value::Int(0));
            let ar = fa.get(&k("audioRate")).cloned().unwrap_or(Value::Int(0));
            let asz = fa
                .get(&k("audioSampleSize"))
                .cloned()
                .unwrap_or(Value::Int(0));
            let at = fa.get(&k("audioType")).map_or(0, val_as_i64);
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(
                k("codec"),
                gmod::flv_audio_format_lookup(&af).unwrap_or(Value::Bool(false)),
            );
            audio.insert(
                k("sample_rate"),
                gmod::flv_audio_rate_lookup(&ar).unwrap_or(Value::Bool(false)),
            );
            audio.insert(
                k("bits_per_sample"),
                gmod::flv_audio_bit_depth_lookup(&asz).unwrap_or(Value::Bool(false)),
            );
            audio.insert(k("channels"), Value::Int(at + 1));
            audio.insert(k("lossless"), Value::Bool(val_as_i64(&af) == 0));
            audio.insert(k("dataformat"), vs("flv"));
        }

        if has_video
            && let Some(Value::Array(fv)) = arr_get(&g.info, "flv").and_then(|v| match v {
                Value::Array(f) => f.get(&k("video")).cloned(),
                _ => None,
            })
        {
            let vc = fv.get(&k("videoCodec")).cloned().unwrap_or(Value::Int(0));
            let video = arr_ensure_sub(&mut g.info, "video");
            video.insert(
                k("codec"),
                gmod::flv_video_codec_lookup(&vc).unwrap_or(Value::Bool(false)),
            );
            video.insert(k("dataformat"), vs("flv"));
            video.insert(k("lossless"), Value::Bool(false));
        }

        if let Some(Value::Array(md)) = arr_get(&g.info, "flv")
            .and_then(|v| match v {
                Value::Array(f) => f.get(&k("meta")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(m) => m.get(&k("onMetaData")).cloned(),
                _ => None,
            })
        {
            if let Some(dur) = md.get(&k("duration"))
                && !is_php_empty(dur)
            {
                g.info.insert(k("playtime_seconds"), dur.clone());
                let br = (((avend - avoff) * 8) as f64) / val_as_f64(dur);
                g.info.insert(k("bitrate"), php_div_val(br, 1.0));
            }
            if let Some(ac) = md.get(&k("audiocodecid")) {
                arr_ensure_sub(&mut g.info, "audio").insert(
                    k("codec"),
                    gmod::flv_audio_format_lookup(ac).unwrap_or(Value::Bool(false)),
                );
            }
            if let Some(vc) = md.get(&k("videocodecid")) {
                arr_ensure_sub(&mut g.info, "video").insert(
                    k("codec"),
                    gmod::flv_video_codec_lookup(vc).unwrap_or(Value::Bool(false)),
                );
            }
        }
        true
    }
}

// ============================================================================
// 6. `class getid3_mp3` (`wp-includes/ID3/module.audio.mp3.php`)
// ============================================================================

#[derive(Debug)]
pub struct GetId3Mp3 {
    pub allow_bruteforce: bool,
    pub mp3_valid_check_frames: usize,
}

impl Default for GetId3Mp3 {
    fn default() -> Self {
        Self::new()
    }
}

impl GetId3Mp3 {
    pub fn new() -> Self {
        Self {
            allow_bruteforce: false,
            mp3_valid_check_frames: 50,
        }
    }

    /// `getid3_mp3::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        let initial_offset = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        if !self.get_only_mpeg_audio_info(g, initial_offset, false) && self.allow_bruteforce {
            g.handler_error(b"Rescanning file in BruteForce mode");
            self.get_only_mpeg_audio_info_brute_force(g);
        }

        if let Some(bmode) = arr_get(&g.info, "mpeg")
            .and_then(|v| match v {
                Value::Array(m) => m.get(&k("audio")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("bitrate_mode")).map(Value::to_string_bytes),
                _ => None,
            })
        {
            let lower = String::from_utf8_lossy(&bmode).to_ascii_lowercase();
            arr_ensure_sub(&mut g.info, "audio").insert(k("bitrate_mode"), vs(&lower));
        }

        let layer = arr_get(&g.info, "mpeg")
            .and_then(|v| match v {
                Value::Array(m) => m.get(&k("audio")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("layer")).map(val_as_i64),
                _ => None,
            });
        if matches!(layer, Some(1 | 2)) {
            let l = layer.unwrap_or(3);
            arr_ensure_sub(&mut g.info, "audio").insert(k("dataformat"), vs(&format!("mp{l}")));
        }
        if arr_get(&g.info, "fileformat").is_some_and(|v| v.to_string_bytes() == b"mp3")
            && let Some(df) = arr_get(&g.info, "audio").and_then(|v| match v {
                Value::Array(a) => a.get(&k("dataformat")).map(Value::to_string_bytes),
                _ => None,
            })
            && matches!(df.as_slice(), b"mp1" | b"mp2" | b"mp3")
        {
            g.info.insert(k("fileformat"), vb(&df));
        }

        if arr_get(&g.info, "fileformat").is_none_or(is_php_empty) {
            g.info.remove(&k("fileformat"));
            if let Some(Value::Array(a)) = arr_get_mut(&mut g.info, "audio") {
                a.remove(&k("bitrate_mode"));
            }
            g.info.remove(&k("avdataoffset"));
            g.info.remove(&k("avdataend"));
            return false;
        }

        g.info.insert(k("mime_type"), vs("audio/mpeg"));
        arr_ensure_sub(&mut g.info, "audio").insert(k("lossless"), Value::Bool(false));

        if arr_get(&g.info, "playtime_seconds").is_none()
            && let Some(br) = arr_get(&g.info, "audio").and_then(|v| match v {
                Value::Array(a) => a.get(&k("bitrate")).map(val_as_f64),
                _ => None,
            })
            && br > 0.0
        {
            let xing_len = arr_get(&g.info, "mpeg")
                .and_then(|v| match v {
                    Value::Array(m) => m.get(&k("audio")),
                    _ => None,
                })
                .and_then(|v| match v {
                    Value::Array(a) => {
                        if a.get(&k("VBR_frames")).is_some() {
                            a.get(&k("framelength")).map(val_as_i64)
                        } else {
                            None
                        }
                    }
                    _ => None,
                })
                .unwrap_or(0);
            let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
            let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
            let pt = (((avend - avoff - xing_len) * 8) as f64) / br;
            g.info.insert(k("playtime_seconds"), php_div_val(pt, 1.0));
        }

        let eo = self.guess_encoder_options(g);
        arr_ensure_sub(&mut g.info, "audio").insert(k("encoder_options"), vs(&eo));
        true
    }

    /// `getid3_mp3::GuessEncoderOptions()`
    pub fn guess_encoder_options(&self, g: &GetId3) -> String {
        let mpeg_audio = arr_get(&g.info, "mpeg")
            .and_then(|v| match v {
                Value::Array(m) => m.get(&k("audio")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(a) => Some(a),
                _ => None,
            });
        let Some(ma) = mpeg_audio else {
            return String::new();
        };
        if ma
            .get(&k("VBR_method"))
            .is_some_and(|v| v.to_string_bytes() == b"Fraunhofer")
            && let Some(q) = ma.get(&k("VBR_quality"))
            && !is_php_empty(q)
        {
            return format!("VBR q{}", String::from_utf8_lossy(&q.to_string_bytes()));
        }
        let named_bitrates = [16, 24, 40, 56, 112, 128, 160, 192, 256];
        if let Some(Value::Array(lame)) = ma.get(&k("LAME"))
            && let Some(pu) = lame.get(&k("preset_used"))
            && !is_php_empty(pu)
            && let Some(pid) = lame.get(&k("preset_used_id"))
            && !named_bitrates.contains(&val_as_i64(pid))
        {
            return String::from_utf8_lossy(&pu.to_string_bytes()).into_owned();
        }
        let bmode = ma
            .get(&k("bitrate_mode"))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        if bmode == b"cbr" {
            let br = arr_get(&g.info, "audio")
                .and_then(|v| match v {
                    Value::Array(a) => a.get(&k("bitrate")).map(val_as_f64),
                    _ => None,
                })
                .unwrap_or(0.0);
            format!("CBR{}", (br / 1000.0).round() as i64)
        } else if bmode == b"abr" {
            let br = arr_get(&g.info, "audio")
                .and_then(|v| match v {
                    Value::Array(a) => a.get(&k("bitrate")).map(val_as_f64),
                    _ => None,
                })
                .unwrap_or(0.0);
            format!("ABR{}", (br / 1000.0).round() as i64)
        } else if bmode == b"vbr" {
            "VBR".to_string()
        } else {
            String::new()
        }
    }

    /// `getid3_mp3::decodeMPEGaudioHeader( $offset, &$info, $recursivesearch, $ScanAsCBR, $FastMPEGheaderScan )`
    pub fn decode_mpeg_audio_header(
        &mut self,
        g: &mut GetId3,
        offset: i64,
        info: &mut PhpArray,
        recursive_search: bool,
        scan_as_cbr: bool,
        fast_scan: bool,
    ) -> bool {
        if !g.fseek(offset, 0) {
            g.handler_error(
                format!("decodeMPEGaudioHeader() failed to seek to next offset at {offset}")
                    .as_bytes(),
            );
            return false;
        }
        let headerstring = g.fread(226);
        let head4 = slice_bytes(&headerstring, 0, Some(4));
        let Ok(raw_val) = gmod::mp3_header_decode(&vb(&head4)) else {
            return false;
        };
        let valid = gmod::mp3_header_valid(&raw_val, &Value::Bool(false), &Value::Bool(false))
            .map(|v| v.to_bool())
            .unwrap_or(false);
        if !valid {
            g.warning(
                format!(
                    "Invalid MPEG audio header ({}) at offset {offset}",
                    print_hex(&head4)
                )
                .as_bytes(),
            );
            return false;
        }
        let Value::Array(mut raw) = raw_val else {
            return false;
        };

        let ver_tbl = gmod::mp3_version_array();
        let lay_tbl = gmod::mp3_layer_array();
        let br_tbl = gmod::mp3_bitrate_array();
        let freq_tbl = gmod::mp3_frequency_array();
        let cm_tbl = gmod::mp3_channel_mode_array();
        let me_tbl = gmod::mp3_mode_extension_array();
        let em_tbl = gmod::mp3_emphasis_array();

        let ver_idx = raw.get(&k("version")).map_or(0, val_as_i64);
        let lay_idx = raw.get(&k("layer")).map_or(0, val_as_i64);
        let cm_idx = raw.get(&k("channelmode")).map_or(0, val_as_i64);
        let sr_idx = raw.get(&k("sample_rate")).map_or(0, val_as_i64);
        let prot_raw = raw.get(&k("protection")).map_or(0, val_as_i64);
        let priv_raw = raw.get(&k("private")).map_or(0, val_as_i64);
        let me_idx = raw.get(&k("modeextension")).map_or(0, val_as_i64);
        let copy_raw = raw.get(&k("copyright")).map_or(0, val_as_i64);
        let orig_raw = raw.get(&k("original")).map_or(0, val_as_i64);
        let emp_idx = raw.get(&k("emphasis")).map_or(0, val_as_i64);
        let pad_raw = raw.get(&k("padding")).map_or(0, val_as_i64);
        let mut br_idx = raw.get(&k("bitrate")).map_or(0, val_as_i64);

        let version = php_nested_get(&ver_tbl, &[Key::Int(ver_idx)]).unwrap_or(vs("1"));
        let layer = php_nested_get(&lay_tbl, &[Key::Int(lay_idx)]).unwrap_or(Value::Int(3));
        let chmode = php_nested_get(&cm_tbl, &[Key::Int(cm_idx)]).unwrap_or(vs("stereo"));
        let channels = if chmode.to_string_bytes() == b"mono" {
            1
        } else {
            2
        };
        let ver_key = Key::from_bytes(version.to_string_bytes());
        let lay_key = match &layer {
            Value::Int(i) => Key::Int(*i),
            _ => Key::from_bytes(layer.to_string_bytes()),
        };
        let sample_rate = php_nested_get(&freq_tbl, &[ver_key.clone(), Key::Int(sr_idx)])
            .unwrap_or(Value::Int(0));
        let mode_ext =
            php_nested_get(&me_tbl, &[lay_key.clone(), Key::Int(me_idx)]).unwrap_or(vs(""));
        let emphasis = php_nested_get(&em_tbl, &[Key::Int(emp_idx)]).unwrap_or(vs("none"));

        if br_idx == 15 {
            g.warning(b"Invalid bitrate index (15), this is a known bug in free-format MP3s encoded by LAME v3.90 - 3.93.1");
            br_idx = 0;
            raw.insert(k("bitrate"), Value::Int(0));
        }
        let padding = pad_raw != 0;
        let bitrate =
            php_nested_get(&br_tbl, &[ver_key, lay_key, Key::Int(br_idx)]).unwrap_or(Value::Int(0));

        let mut ma = PhpArray::new();
        ma.insert(k("raw"), Value::Array(raw));
        if !fast_scan {
            ma.insert(k("version"), version.clone());
            ma.insert(k("layer"), layer.clone());
            ma.insert(k("channelmode"), chmode.clone());
            ma.insert(k("channels"), Value::Int(channels));
            ma.insert(k("sample_rate"), sample_rate.clone());
            ma.insert(k("protection"), Value::Bool(prot_raw == 0));
            ma.insert(k("private"), Value::Bool(priv_raw != 0));
            ma.insert(k("modeextension"), mode_ext);
            ma.insert(k("copyright"), Value::Bool(copy_raw != 0));
            ma.insert(k("original"), Value::Bool(orig_raw != 0));
            ma.insert(k("emphasis"), emphasis);
            if prot_raw == 0 {
                ma.insert(
                    k("crc"),
                    Value::Int(be2int(&slice_bytes(&headerstring, 4, Some(2)))),
                );
            }
            let audio = arr_ensure_sub(info, "audio");
            audio.insert(k("channels"), Value::Int(channels));
            audio.insert(k("sample_rate"), sample_rate.clone());
        }
        ma.insert(k("padding"), Value::Bool(padding));
        ma.insert(k("bitrate"), bitrate.clone());

        let is_free = bitrate.to_string_bytes() == b"free";
        let avoff = arr_get(info, "avdataoffset").map_or(0, val_as_i64);
        let mut do_recursive = recursive_search;
        if is_free && offset == avoff {
            do_recursive = false;
        }

        let mut framelength_opt: Option<i64> = None;
        if val_as_i64(&sample_rate) > 0
            && let Ok(fl_v) = gmod::mp3_frame_length(
                &bitrate,
                &version,
                &layer,
                &Value::Int(i64::from(padding)),
                &sample_rate,
            )
        {
            if !matches!(fl_v, Value::Bool(false)) {
                framelength_opt = Some(val_as_i64(&fl_v));
            }
            ma.insert(k("framelength"), fl_v);
        }

        let mut next_offset = offset + 1;
        if !is_free {
            arr_ensure_sub(info, "audio").insert(k("bitrate"), bitrate.clone());
            if let Some(fl) = framelength_opt {
                next_offset = offset + fl;
            } else {
                g.handler_error(
                    format!("Frame at offset({offset}) is has an invalid frame length.").as_bytes(),
                );
                return false;
            }
        }

        // Check Xing / Info / VBRI headers
        let mut expected_bytes = 0i64;
        if slice_bytes(&headerstring, 36, Some(4)) == b"VBRI" {
            ma.insert(k("bitrate_mode"), vs("vbr"));
            ma.insert(k("VBR_method"), vs("Fraunhofer"));
            arr_ensure_sub(info, "audio").insert(k("codec"), vs("Fraunhofer"));
            ma.insert(
                k("VBR_encoder_version"),
                Value::Int(be2int(&slice_bytes(&headerstring, 40, Some(2)))),
            );
            ma.insert(
                k("VBR_encoder_delay"),
                Value::Int(be2int(&slice_bytes(&headerstring, 42, Some(2)))),
            );
            ma.insert(
                k("VBR_quality"),
                Value::Int(be2int(&slice_bytes(&headerstring, 44, Some(2)))),
            );
            let vb_bytes = be2int(&slice_bytes(&headerstring, 46, Some(4)));
            let vb_frames = be2int(&slice_bytes(&headerstring, 50, Some(4)));
            ma.insert(k("VBR_bytes"), Value::Int(vb_bytes));
            ma.insert(k("VBR_frames"), Value::Int(vb_frames));
            ma.insert(
                k("VBR_seek_offsets"),
                Value::Int(be2int(&slice_bytes(&headerstring, 54, Some(2)))),
            );
            ma.insert(
                k("VBR_seek_scale"),
                Value::Int(be2int(&slice_bytes(&headerstring, 56, Some(2)))),
            );
            ma.insert(
                k("VBR_entry_bytes"),
                Value::Int(be2int(&slice_bytes(&headerstring, 58, Some(2)))),
            );
            ma.insert(
                k("VBR_entry_frames"),
                Value::Int(be2int(&slice_bytes(&headerstring, 60, Some(2)))),
            );
            expected_bytes = vb_bytes;
        } else {
            let vbr_off = gmod::mp3_xing_vbr_id_offset(&version, &chmode)
                .map(|v| val_as_i64(&v))
                .unwrap_or(36) as usize;
            let tag4 = slice_bytes(&headerstring, vbr_off, Some(4));
            if tag4 == b"Xing" || tag4 == b"Info" {
                ma.insert(k("bitrate_mode"), vs("vbr"));
                ma.insert(k("VBR_method"), vs("Xing"));
                let xflags = be2int(&slice_bytes(&headerstring, vbr_off + 4, Some(4)));
                ma.insert(k("xing_flags_raw"), Value::Int(xflags));
                let mut xf = PhpArray::new();
                let f_frames = (xflags & 0x01) != 0;
                let f_bytes = (xflags & 0x02) != 0;
                let f_toc = (xflags & 0x04) != 0;
                let f_scale = (xflags & 0x08) != 0;
                xf.insert(k("frames"), Value::Bool(f_frames));
                xf.insert(k("bytes"), Value::Bool(f_bytes));
                xf.insert(k("toc"), Value::Bool(f_toc));
                xf.insert(k("vbr_scale"), Value::Bool(f_scale));
                ma.insert(k("xing_flags"), Value::Array(xf));

                let mut xoff = vbr_off + 8;
                if f_frames {
                    ma.insert(
                        k("VBR_frames"),
                        Value::Int(be2int(&slice_bytes(&headerstring, xoff, Some(4)))),
                    );
                    xoff += 4;
                }
                if f_bytes {
                    let vb_b = be2int(&slice_bytes(&headerstring, xoff, Some(4)));
                    ma.insert(k("VBR_bytes"), Value::Int(vb_b));
                    expected_bytes = vb_b;
                    xoff += 4;
                }
                if f_toc {
                    let mut toc = PhpArray::new();
                    for i in 0..100usize {
                        toc.insert(
                            Key::Int(i as i64),
                            Value::Int(i64::from(headerstring.get(xoff + i).copied().unwrap_or(0))),
                        );
                    }
                    ma.insert(k("toc"), Value::Array(toc));
                    xoff += 100;
                }
                if f_scale {
                    ma.insert(
                        k("VBR_scale"),
                        Value::Int(be2int(&slice_bytes(&headerstring, xoff, Some(4)))),
                    );
                }
            } else {
                ma.insert(k("bitrate_mode"), vs("cbr"));
            }
        }

        let avend = arr_get(info, "avdataend").map_or(0, val_as_i64);
        if expected_bytes > 0 && expected_bytes != (avend - avoff) {
            if expected_bytes > (avend - avoff) {
                g.warning(
                    format!(
                        "Probable truncated file: expecting {expected_bytes} bytes of audio data, only found {} (short by {} bytes)",
                        avend - avoff,
                        expected_bytes - (avend - avoff)
                    )
                    .as_bytes(),
                );
            } else if (avend - avoff) - expected_bytes == 1 {
                info.insert(k("avdataend"), Value::Int(avend - 1));
            } else {
                g.warning(
                    format!(
                        "Too much data in file: expecting {expected_bytes} bytes of audio data, found {} ({} bytes too many)",
                        avend - avoff,
                        (avend - avoff) - expected_bytes
                    )
                    .as_bytes(),
                );
            }
        }

        if is_free
            && arr_get(info, "audio")
                .and_then(|v| match v {
                    Value::Array(a) => a.get(&k("bitrate")),
                    _ => None,
                })
                .is_none_or(is_php_empty)
            && offset == avoff
            && ma.get(&k("VBR_frames")).is_none_or(is_php_empty)
        {
            if let Some(fbl) = self.free_format_frame_length(g, offset, true)
                && fbl > 0
            {
                ma.insert(k("framelength"), Value::Int(fbl));
                let sr_f = val_as_f64(&sample_rate);
                let pad_f = f64::from(u8::from(padding));
                let br_calc = if val_as_i64(&layer) == 1 {
                    (((fbl as f64) / 4.0) - pad_f) * sr_f / 12.0
                } else {
                    ((fbl as f64) - pad_f) * sr_f / 144.0
                };
                arr_ensure_sub(info, "audio").insert(k("bitrate"), php_div_val(br_calc, 1.0));
            } else {
                g.handler_error(
                    b"Error calculating frame length of free-format MP3 without Xing/LAME header",
                );
            }
        }

        if let Some(vf) = ma.get(&k("VBR_frames")).map(val_as_f64)
            && vf > 0.0
            && matches!(
                ma.get(&k("bitrate_mode"))
                    .map(Value::to_string_bytes)
                    .as_deref(),
                Some(b"vbr" | b"abr")
            )
        {
            let bpf = if version.to_string_bytes() == b"1" && val_as_i64(&layer) == 1 {
                384.0
            } else if (version.to_string_bytes() == b"2" || version.to_string_bytes() == b"2.5")
                && val_as_i64(&layer) == 3
            {
                576.0
            } else {
                1152.0
            };
            let vbr_br = ma.get(&k("VBR_bytes")).map_or(0.0, |vb_v| {
                ((val_as_f64(vb_v) / vf) * 8.0) * (val_as_f64(&sample_rate) / bpf)
            });
            ma.insert(k("VBR_bitrate"), php_div_val(vbr_br, 1.0));
            if vbr_br > 0.0 {
                let v = php_div_val(vbr_br, 1.0);
                arr_ensure_sub(info, "audio").insert(k("bitrate"), v.clone());
                ma.insert(k("bitrate"), v);
            }
        }

        arr_ensure_sub(info, "mpeg").insert(k("audio"), Value::Array(ma));

        if do_recursive {
            let mut off_ref = offset;
            let mut next_ref = next_offset;
            if !self.recursive_frame_scanning(g, &mut off_ref, &mut next_ref, scan_as_cbr) {
                return false;
            }
            if let Some(Value::Array(bitrates)) =
                arr_get(&g.info, "mp3_validity_check_bitrates").cloned()
                && bitrates.iter().count() == 1
                && let Some((Key::Int(cbr_br), _)) = bitrates.iter().next()
                && let Some(Value::Array(m)) = arr_get_mut(info, "mpeg")
                && let Some(Value::Array(ma_mut)) = m.get_mut(&k("audio"))
                && ma_mut
                    .get(&k("bitrate_mode"))
                    .is_some_and(|v| v.to_string_bytes() == b"vbr")
                && let Some(vbr_br) = ma_mut.get(&k("VBR_bitrate")).map(val_as_f64)
                && vbr_br > 0.0
                && *cbr_br > 0
                && ((vbr_br - *cbr_br as f64).abs() / (*cbr_br as f64)) < 0.01
            {
                ma_mut.insert(k("bitrate_mode"), vs("cbr"));
            }
            g.info.remove(&k("mp3_validity_check_bitrates"));
        }

        true
    }

    /// `getid3_mp3::RecursiveFrameScanning( &$offset, &$nextframetestoffset, $ScanAsCBR )`
    pub fn recursive_frame_scanning(
        &mut self,
        g: &mut GetId3,
        offset: &mut i64,
        next_offset: &mut i64,
        scan_as_cbr: bool,
    ) -> bool {
        let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        let mut first_arr = PhpArray::new();
        first_arr.insert(k("avdataend"), Value::Int(avend));
        first_arr.insert(k("avdataoffset"), Value::Int(avoff));
        self.decode_mpeg_audio_header(g, *offset, &mut first_arr, false, false, false);

        let first_br = first_arr
            .get(&k("mpeg"))
            .and_then(|v| match v {
                Value::Array(m) => m.get(&k("audio")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("bitrate")).cloned(),
                _ => None,
            });
        let first_fl = first_arr
            .get(&k("mpeg"))
            .and_then(|v| match v {
                Value::Array(m) => m.get(&k("audio")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("framelength")).map(val_as_i64),
                _ => None,
            })
            .unwrap_or(0);

        let mut validity_bitrates = PhpArray::new();
        for _ in 0..self.mp3_valid_check_frames {
            if *next_offset + 4 >= avend {
                g.info.insert(
                    k("mp3_validity_check_bitrates"),
                    Value::Array(validity_bitrates),
                );
                return true;
            }
            let mut next_arr = PhpArray::new();
            next_arr.insert(k("avdataend"), Value::Int(avend));
            next_arr.insert(k("avdataoffset"), Value::Int(avoff));
            if self.decode_mpeg_audio_header(g, *next_offset, &mut next_arr, false, false, false) {
                let nb = next_arr
                    .get(&k("mpeg"))
                    .and_then(|v| match v {
                        Value::Array(m) => m.get(&k("audio")),
                        _ => None,
                    })
                    .and_then(|v| match v {
                        Value::Array(a) => a.get(&k("bitrate")).cloned(),
                        _ => None,
                    });
                let nb_i = nb.as_ref().map_or(0, val_as_i64);
                let cur = validity_bitrates.get(&Key::Int(nb_i)).map_or(0, val_as_i64);
                validity_bitrates.insert(Key::Int(nb_i), Value::Int(cur + 1));

                if scan_as_cbr && nb != first_br {
                    g.info.insert(
                        k("mp3_validity_check_bitrates"),
                        Value::Array(validity_bitrates),
                    );
                    return false;
                }
                let nfl = next_arr
                    .get(&k("mpeg"))
                    .and_then(|v| match v {
                        Value::Array(m) => m.get(&k("audio")),
                        _ => None,
                    })
                    .and_then(|v| match v {
                        Value::Array(a) => a.get(&k("framelength")).map(val_as_i64),
                        _ => None,
                    })
                    .unwrap_or(0);
                if nfl > 0 {
                    *next_offset += nfl;
                } else {
                    g.handler_error(
                        format!("Frame at offset ({offset}) is has an invalid frame length.")
                            .as_bytes(),
                    );
                    return false;
                }
            } else if first_fl > 0 && (*next_offset + first_fl) > avend {
                g.info.insert(
                    k("mp3_validity_check_bitrates"),
                    Value::Array(validity_bitrates),
                );
                return true;
            } else {
                g.warning(
                    format!(
                        "Frame at offset ({offset}) is valid, but the next one at ({next_offset}) is not."
                    )
                    .as_bytes(),
                );
                return false;
            }
        }
        g.info.insert(
            k("mp3_validity_check_bitrates"),
            Value::Array(validity_bitrates),
        );
        true
    }

    /// `getid3_mp3::FreeFormatFrameLength( $offset, $deepscan = false )`
    pub fn free_format_frame_length(
        &mut self,
        g: &mut GetId3,
        offset: i64,
        deepscan: bool,
    ) -> Option<i64> {
        g.fseek(offset, 0);
        let data = g.fread(32768);
        if data.len() < 4 {
            return None;
        }
        let mut pat1 = data[..4].to_vec();
        let mut pat2 = pat1.clone();
        pat2[2] |= 0x02;
        if pat2 == pat1 {
            pat2[2] &= 0xFD;
        }

        let mut fl: Option<usize> = None;
        let f1 = find_bytes(&data, &pat1, 4);
        let f2 = find_bytes(&data, &pat2, 4);
        if let Some(p1) = f1
            && p1 > 4
        {
            fl = Some(p1);
        }
        if let Some(p2) = f2
            && p2 > 4
            && f1.is_none_or(|p1| p2 < p1)
        {
            fl = Some(p2);
        }
        if fl.is_none() {
            let p1_3 = find_bytes(&data, &pat1[..3], 4);
            let p2_3 = find_bytes(&data, &pat2[..3], 4);
            if let Some(p1) = p1_3
                && p1 > 4
            {
                fl = Some(p1);
            }
            if let Some(p2) = p2_3
                && p2 > 4
                && p1_3.is_none_or(|p1| p2 < p1)
            {
                fl = Some(p2);
            }
            if fl.is_none() {
                g.handler_error(
                    format!(
                        "Cannot find next free-format synch pattern ({} or {}) after offset {offset}",
                        print_hex(&pat1),
                        print_hex(&pat2)
                    )
                    .as_bytes(),
                );
                return None;
            }
            g.warning(b"ModeExtension varies between first frame and other frames (known free-format issue in LAME 3.88)");
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(k("codec"), vs("LAME"));
            audio.insert(k("encoder"), vs("LAME3.88"));
            pat1.truncate(3);
            pat2.truncate(3);
        }
        let mut framelength = fl? as i64;
        if deepscan {
            let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
            let mut vals = Vec::new();
            let mut nextoff = offset + framelength;
            while nextoff < avend - 6 {
                g.fseek(nextoff - 1, 0);
                let next6 = g.fread(6);
                let plen = pat1.len();
                if slice_bytes(&next6, 1, Some(plen)) == pat1
                    || slice_bytes(&next6, 1, Some(plen)) == pat2
                {
                    vals.push(framelength);
                } else if slice_bytes(&next6, 0, Some(plen)) == pat1
                    || slice_bytes(&next6, 0, Some(plen)) == pat2
                {
                    vals.push(framelength - 1);
                    nextoff -= 1;
                } else if slice_bytes(&next6, 2, Some(plen)) == pat1
                    || slice_bytes(&next6, 2, Some(plen)) == pat2
                {
                    vals.push(framelength + 1);
                    nextoff += 1;
                } else {
                    g.handler_error(
                        format!(
                            "Did not find expected free-format sync pattern at offset {nextoff}"
                        )
                        .as_bytes(),
                    );
                    return None;
                }
                nextoff += framelength;
            }
            if !vals.is_empty() {
                let sum: i64 = vals.iter().sum();
                framelength = ((sum as f64) / (vals.len() as f64)).round() as i64;
            }
        }
        Some(framelength)
    }

    /// `getid3_mp3::getOnlyMPEGaudioInfo( $avdataoffset, $BitrateHistogram = false )`
    pub fn get_only_mpeg_audio_info(
        &mut self,
        g: &mut GetId3,
        avdataoffset: i64,
        _bitrate_histogram: bool,
    ) -> bool {
        let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
        g.fseek(avdataoffset, 0);
        let buf_sz = (128 * 1024).min(avend - avdataoffset);
        if buf_sz <= 0 {
            g.handler_error(
                format!("Invalid $sync_seek_buffer_size at offset {avdataoffset}").as_bytes(),
            );
            return false;
        }
        let header = g.fread(buf_sz as usize);
        let mut seek_off = 0usize;
        let mut attempts = 0usize;
        while seek_off < header.len() {
            if seek_off + 1 >= header.len() {
                g.handler_error(b"Could not find valid MPEG synch before end of file");
                return false;
            }
            if header[seek_off] == 0xFF && header[seek_off + 1] > 0xE0 {
                attempts += 1;
                if attempts >= 1000 {
                    g.handler_error(format!("Could not find valid MPEG audio synch after scanning {attempts} candidate offsets").as_bytes());
                    return false;
                }
                let mut dummy = g.info.clone();
                if self.decode_mpeg_audio_header(
                    g,
                    avdataoffset + seek_off as i64,
                    &mut dummy,
                    true,
                    false,
                    false,
                ) {
                    g.info = dummy;
                    g.info.insert(
                        k("avdataoffset"),
                        Value::Int(avdataoffset + seek_off as i64),
                    );
                    let ff = arr_get(&g.info, "fileformat")
                        .map(Value::to_string_bytes)
                        .unwrap_or_default();
                    if matches!(ff.as_slice(), b"" | b"id3" | b"ape" | b"mp3") {
                        g.info.insert(k("fileformat"), vs("mp3"));
                        arr_ensure_sub(&mut g.info, "audio").insert(k("dataformat"), vs("mp3"));
                    }
                    let mpeg_a = arr_get(&g.info, "mpeg").and_then(|v| match v {
                        Value::Array(m) => m.get(&k("audio")).cloned(),
                        _ => None,
                    });
                    if let Some(Value::Array(ma)) = mpeg_a {
                        let ch = ma.get(&k("channels")).cloned().unwrap_or(Value::Int(0));
                        let cm = ma.get(&k("channelmode")).cloned();
                        let sr = ma.get(&k("sample_rate")).cloned();
                        let audio = arr_ensure_sub(&mut g.info, "audio");
                        audio.insert(k("channels"), ch.clone());
                        if val_as_i64(&ch) < 1 {
                            g.handler_error(b"Corrupt MP3 file: no channels");
                            return false;
                        }
                        if let Some(cm_v) = cm {
                            audio.insert(k("channelmode"), cm_v);
                        }
                        if let Some(sr_v) = sr {
                            audio.insert(k("sample_rate"), sr_v);
                        }
                    }
                    return true;
                }
            }
            seek_off += 1;
        }
        g.handler_error(b"Could not find valid MPEG synch before end of file");
        false
    }

    /// `getid3_mp3::getOnlyMPEGaudioInfoBruteForce()`
    pub fn get_only_mpeg_audio_info_brute_force(&mut self, g: &mut GetId3) -> bool {
        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
        g.fseek(avoff, 0);

        let ver_tbl = gmod::mp3_version_array();
        let lay_tbl = gmod::mp3_layer_array();
        let br_tbl = gmod::mp3_bitrate_array();
        let freq_tbl = gmod::mp3_frequency_array();

        let mut dist_br: BTreeMap<i64, i64> = BTreeMap::new();
        let mut dist_freq: BTreeMap<i64, i64> = BTreeMap::new();
        let mut dist_lay: BTreeMap<i64, i64> = BTreeMap::new();
        let mut dist_ver: BTreeMap<String, i64> = BTreeMap::new();
        let mut dist_pad: BTreeMap<i64, i64> = BTreeMap::new();

        let mut frames_scanned = 0usize;
        while g.ftell() < avend {
            let head4 = g.fread(4);
            if head4.len() < 4 {
                break;
            }
            if head4[0] != 0xFF {
                if let Some(pos) = head4[1..].iter().position(|&b| b == 0xFF) {
                    g.fseek((pos as i64 + 1) - 4, 1);
                }
                continue;
            }
            let Ok(dec) = gmod::mp3_header_decode(&vb(&head4)) else {
                continue;
            };
            let ok = gmod::mp3_header_valid(&dec, &Value::Bool(false), &Value::Bool(false))
                .map(|v| v.to_bool())
                .unwrap_or(false);
            if !ok {
                continue;
            }
            let Value::Array(raw) = dec else { continue };
            let v_val = php_nested_get(
                &ver_tbl,
                &[Key::Int(raw.get(&k("version")).map_or(0, val_as_i64))],
            )
            .unwrap_or(vs("1"));
            let l_val = php_nested_get(
                &lay_tbl,
                &[Key::Int(raw.get(&k("layer")).map_or(0, val_as_i64))],
            )
            .unwrap_or(Value::Int(3));
            let ver_key = Key::from_bytes(v_val.to_string_bytes());
            let lay_key = Key::Int(val_as_i64(&l_val));
            let br_val = php_nested_get(
                &br_tbl,
                &[
                    ver_key.clone(),
                    lay_key,
                    Key::Int(raw.get(&k("bitrate")).map_or(0, val_as_i64)),
                ],
            )
            .unwrap_or(Value::Int(0));
            let sr_val = php_nested_get(
                &freq_tbl,
                &[
                    ver_key,
                    Key::Int(raw.get(&k("sample_rate")).map_or(0, val_as_i64)),
                ],
            )
            .unwrap_or(Value::Int(0));
            let pad_i = i64::from(raw.get(&k("padding")).map_or(0, val_as_i64) != 0);
            let fl = gmod::mp3_frame_length(&br_val, &v_val, &l_val, &Value::Int(pad_i), &sr_val)
                .map(|v| val_as_i64(&v))
                .unwrap_or(0);
            if fl > 4 {
                let where_we_were = g.ftell();
                g.fseek(fl - 4, 1);
                let next4 = g.fread(4);
                let next_ok = next4.len() == 4
                    && next4[0] == 0xFF
                    && gmod::mp3_header_bytes_valid(&vb(&next4), &Value::Bool(false))
                        .map(|v| v.to_bool())
                        .unwrap_or(false);
                if next_ok {
                    g.fseek(-4, 1);
                    *dist_br.entry(val_as_i64(&br_val)).or_insert(0) += 1;
                    *dist_lay.entry(val_as_i64(&l_val)).or_insert(0) += 1;
                    *dist_ver
                        .entry(String::from_utf8_lossy(&v_val.to_string_bytes()).into_owned())
                        .or_insert(0) += 1;
                    *dist_pad.entry(pad_i).or_insert(0) += 1;
                    *dist_freq.entry(val_as_i64(&sr_val)).or_insert(0) += 1;
                    frames_scanned += 1;
                    if frames_scanned >= 5000 {
                        break;
                    }
                    continue;
                }
                g.fseek(where_we_were - 3, 0);
            }
        }

        let to_arr_i = |m: &BTreeMap<i64, i64>| {
            let mut a = PhpArray::new();
            for (&k_i, &v_i) in m {
                a.insert(Key::Int(k_i), Value::Int(v_i));
            }
            a
        };
        let mut ver_arr = PhpArray::new();
        for (vk, &vv) in &dist_ver {
            ver_arr.insert(Key::from_bytes(vk.as_bytes().to_vec()), Value::Int(vv));
        }

        let frame_count: i64 = dist_br.values().sum();
        let mut ma = PhpArray::new();
        ma.insert(k("bitrate_distribution"), Value::Array(to_arr_i(&dist_br)));
        ma.insert(
            k("frequency_distribution"),
            Value::Array(to_arr_i(&dist_freq)),
        );
        ma.insert(k("layer_distribution"), Value::Array(to_arr_i(&dist_lay)));
        ma.insert(k("version_distribution"), Value::Array(ver_arr));
        ma.insert(k("padding_distribution"), Value::Array(to_arr_i(&dist_pad)));
        ma.insert(k("frame_count"), Value::Int(frame_count));

        if dist_ver.len() > 1 {
            g.handler_error(b"Corrupt file - more than one MPEG version detected");
        }
        if dist_lay.len() > 1 {
            g.handler_error(b"Corrupt file - more than one MPEG layer detected");
        }
        if dist_freq.len() > 1 {
            g.handler_error(b"Corrupt file - more than one MPEG sample rate detected");
        }
        if frame_count == 0 {
            arr_ensure_sub(&mut g.info, "mpeg").insert(k("audio"), Value::Array(ma));
            g.handler_error(b"no MPEG audio frames found");
            return false;
        }
        let bittotal: i64 = dist_br.iter().map(|(&b, &c)| b * c).sum();
        let avg_br = php_div_val(bittotal as f64, frame_count as f64);
        let bmode = if !dist_br.is_empty() { "vbr" } else { "cbr" };
        let max_freq = dist_freq
            .iter()
            .max_by_key(|&(_, c)| *c)
            .map_or(0, |(&f, _)| f);
        let max_lay = dist_lay
            .iter()
            .max_by_key(|&(_, c)| *c)
            .map_or(3, |(&l, _)| l);

        ma.insert(k("bitrate"), avg_br.clone());
        ma.insert(k("bitrate_mode"), vs(bmode));
        ma.insert(k("sample_rate"), Value::Int(max_freq));
        arr_ensure_sub(&mut g.info, "mpeg").insert(k("audio"), Value::Array(ma));
        {
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(k("bitrate"), avg_br);
            audio.insert(k("bitrate_mode"), vs(bmode));
            audio.insert(k("sample_rate"), Value::Int(max_freq));
            audio.insert(k("dataformat"), vs(&format!("mp{max_lay}")));
        }
        g.info.insert(k("fileformat"), vs(&format!("mp{max_lay}")));
        true
    }
}

fn php_nested_get(val: &Value, keys: &[Key]) -> Option<Value> {
    let mut cur = val;
    for key in keys {
        match cur {
            Value::Array(a) => cur = a.get(key)?,
            _ => return None,
        }
    }
    Some(cur.clone())
}

// ============================================================================
// 7. `class getid3_riff` (`wp-includes/ID3/module.audio-video.riff.php`)
// ============================================================================

#[derive(Debug)]
pub struct GetId3Riff {
    pub container: String,
}

impl Default for GetId3Riff {
    fn default() -> Self {
        Self::new()
    }
}

impl GetId3Riff {
    pub fn new() -> Self {
        Self {
            container: "riff".to_string(),
        }
    }

    /// `getid3_riff::EitherEndian2Int( $byteword, $signed = false )`
    pub fn either_endian2int(&self, byteword: &[u8], signed: bool) -> Value {
        if self.container == "riff" {
            glib::little_endian2int(&vb(byteword), &Value::Bool(signed)).unwrap_or(Value::Int(0))
        } else {
            glib::big_endian2int(&vb(byteword), &Value::Bool(false), &Value::Bool(signed))
                .unwrap_or(Value::Int(0))
        }
    }

    /// `getid3_riff::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        let orig_avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        let orig_avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
        {
            let mut riff = PhpArray::new();
            riff.insert(k("raw"), Value::Array(PhpArray::new()));
            g.info.insert(k("riff"), Value::Array(riff));
        }

        g.fseek(orig_avoff, 0);
        let hdr = g.fread(12);
        let offset = g.ftell();
        let riff_type = slice_bytes(&hdr, 0, Some(4));
        let riff_size = slice_bytes(&hdr, 4, Some(4));
        let mut riff_subtype = slice_bytes(&hdr, 8, Some(4));

        let header_size = if riff_size == [0, 0, 0, 0] {
            let sz = orig_avend - 8;
            g.warning(
                format!(
                    "RIFF size field is empty, assuming the correct value is filesize-8 ({sz})"
                )
                .as_bytes(),
            );
            sz
        } else {
            val_as_i64(&self.either_endian2int(&riff_size, false))
        };
        arr_ensure_sub(&mut g.info, "riff").insert(k("header_size"), Value::Int(header_size));

        match riff_type.as_slice() {
            b"FORM" => {
                self.container = "aiff".to_string();
                let parsed = self.parse_riff(g, offset, offset + header_size - 4);
                arr_ensure_sub(&mut g.info, "riff").insert(ks(&riff_subtype), parsed);
            }
            b"RIFF" | b"SDSS" | b"RMP3" => {
                self.container = "riff".to_string();
                if riff_subtype == b"RMP3" {
                    riff_subtype = b"WAVE".to_vec();
                }
                if riff_subtype != b"AMV " {
                    let parsed = self.parse_riff(g, offset, offset + header_size - 4);
                    arr_ensure_sub(&mut g.info, "riff").insert(ks(&riff_subtype), parsed);
                }
                let filesize = arr_get(&g.info, "filesize").map_or(0, val_as_i64);
                let cur_avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
                if cur_avend - filesize == 1 {
                    g.info.insert(k("avdataend"), Value::Int(filesize));
                }
            }
            _ => {
                let s = String::from_utf8_lossy(&riff_subtype);
                g.handler_error(
                    format!(
                        "Cannot parse RIFF (this is maybe not a RIFF / WAV / AVI file?) - expecting \"FORM|RIFF|SDSS|RMP3\" found \"{s}\" instead"
                    )
                    .as_bytes(),
                );
                return false;
            }
        }

        if riff_subtype == b"WAVE" {
            g.info.insert(k("fileformat"), vs("wav"));
            {
                let audio = arr_ensure_sub(&mut g.info, "audio");
                if audio.get(&k("bitrate_mode")).is_none_or(is_php_empty) {
                    audio.insert(k("bitrate_mode"), vs("cbr"));
                }
                if audio.get(&k("dataformat")).is_none_or(is_php_empty) {
                    audio.insert(k("dataformat"), vs("wav"));
                }
            }

            let wave = arr_get(&g.info, "riff").and_then(|v| match v {
                Value::Array(r) => r.get(&k("WAVE")).cloned(),
                _ => None,
            });
            if let Some(Value::Array(w)) = wave {
                if let Some(Value::Array(d0)) = w.get(&k("data")).and_then(|v| match v {
                    Value::Array(a) => a.get(&Key::Int(0)),
                    _ => None,
                }) {
                    let doff = d0.get(&k("offset")).map_or(0, val_as_i64) + 8;
                    let dsz = d0.get(&k("size")).map_or(0, val_as_i64);
                    g.info.insert(k("avdataoffset"), Value::Int(doff));
                    g.info.insert(k("avdataend"), Value::Int(doff + dsz));
                }
                if let Some(fmt_data) = w
                    .get(&k("fmt "))
                    .and_then(|v| match v {
                        Value::Array(a) => a.get(&Key::Int(0)),
                        _ => None,
                    })
                    .and_then(|v| match v {
                        Value::Array(f) => f.get(&k("data")).cloned(),
                        _ => None,
                    })
                    && let Ok(Value::Array(mut wf)) = gmod::riff_parse_waveformatex(&fmt_data)
                {
                    let wf_raw = wf
                        .remove(&k("raw"))
                        .unwrap_or(Value::Array(PhpArray::new()));
                    let wformattag = match &wf_raw {
                        Value::Array(r) => r.get(&k("wFormatTag")).map_or(0, val_as_i64),
                        _ => 0,
                    };
                    let br = wf.get(&k("bitrate")).map_or(0, val_as_i64);
                    if br == 0 {
                        g.handler_error(b"Corrupt RIFF file: bitrate_audio == zero");
                        return false;
                    }
                    {
                        let riff = arr_ensure_sub(&mut g.info, "riff");
                        arr_ensure_sub(riff, "raw").insert(k("fmt "), wf_raw);
                        arr_ensure_sub(riff, "audio").insert(Key::Int(0), Value::Array(wf.clone()));
                    }
                    let mut stream0 = wf.clone();
                    let lossless = wformattag == 0x0001;
                    let adf = if wformattag == 0x2000 { "ac3" } else { "wav" };
                    let bmode = arr_get(&g.info, "audio")
                        .and_then(|v| match v {
                            Value::Array(a) => a.get(&k("bitrate_mode")).cloned(),
                            _ => None,
                        })
                        .unwrap_or_else(|| vs("cbr"));
                    stream0.insert(k("wformattag"), Value::Int(wformattag));
                    stream0.insert(k("bitrate_mode"), bmode);
                    stream0.insert(k("lossless"), Value::Bool(lossless));
                    stream0.insert(k("dataformat"), vs(adf));
                    {
                        let audio = arr_ensure_sub(&mut g.info, "audio");
                        audio.insert(k("wformattag"), Value::Int(wformattag));
                        for (wk, wv) in wf.iter() {
                            if audio.get(wk).is_none() {
                                audio.insert(wk.clone(), wv.clone());
                            }
                        }
                        audio.insert(k("bitrate"), Value::Int(br));
                        audio.insert(k("lossless"), Value::Bool(lossless));
                        if wformattag == 0x2000 {
                            audio.insert(k("dataformat"), vs("ac3"));
                        }
                        arr_ensure_sub(audio, "streams").insert(Key::Int(0), Value::Array(stream0));
                    }
                    if arr_get(&g.info, "playtime_seconds").is_none_or(is_php_empty) {
                        let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
                        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
                        let pt = glib::safe_div(
                            &Value::Int((avend - avoff) * 8),
                            &Value::Int(br),
                            &Value::Int(0),
                        )
                        .map(|v| val_as_f64(&v))
                        .unwrap_or(0.0);
                        g.info.insert(k("playtime_seconds"), Value::Float(pt));
                    }
                }
                // Parse LIST/INFO comments if present
                if let Some(info_list) = w.get(&k("INFO")) {
                    let mut target = PhpArray::new();
                    if let Ok(Value::Array(parsed_c)) =
                        gmod::riff_parse_comments(info_list, &Value::Array(target.clone()))
                    {
                        target = parsed_c;
                    }
                    if target.iter().next().is_some() {
                        arr_ensure_sub(&mut g.info, "riff")
                            .insert(k("comments"), Value::Array(target));
                    }
                }
            }
        }

        true
    }

    /// `getid3_riff::ParseRIFF( $startoffset, $maxoffset )`
    pub fn parse_riff(&mut self, g: &mut GetId3, startoffset: i64, maxoffset: i64) -> Value {
        self.parse_riff_depth(g, startoffset, maxoffset, 0)
    }

    fn parse_riff_depth(
        &mut self,
        g: &mut GetId3,
        startoffset: i64,
        maxoffset: i64,
        depth: usize,
    ) -> Value {
        const MAX_RIFF_DEPTH: usize = 64;
        if depth >= MAX_RIFF_DEPTH {
            g.warning(b"RIFF nesting depth limit exceeded; skipping deeper LIST chunks.");
            return Value::Array(PhpArray::new());
        }
        let mut riff_chunk = PhpArray::new();
        g.fseek(startoffset, 0);
        let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
        let limit = maxoffset.min(avend);

        while g.ftell() < limit {
            let hdr = g.fread(8);
            if hdr.len() < 4 {
                break;
            }
            let raw_name = slice_bytes(&hdr, 0, Some(4));
            let chunkname: Vec<u8> = raw_name
                .iter()
                .map(|&b| if b == 0 { b'_' } else { b })
                .collect();
            let mut chunksize =
                val_as_i64(&self.either_endian2int(&slice_bytes(&hdr, 4, Some(4)), false));
            if chunkname.len() < 4 {
                let pos = g.ftell() - 8;
                g.handler_error(format!("Expecting chunk name at offset {pos} but found nothing. Aborting RIFF parsing.").as_bytes());
                break;
            }
            if chunksize == 0 {
                if chunkname == b"JUNK" {
                    // ok
                } else if chunkname == b"data" {
                    chunksize = avend - g.ftell();
                    g.warning(format!("RIFF.data size field is empty, assuming the correct value is filesize-offset ({chunksize})").as_bytes());
                } else {
                    let cn = String::from_utf8_lossy(&chunkname);
                    let pos = g.ftell() - 4;
                    g.warning(
                        format!(
                            "Chunk ({cn}) size at offset {pos} is zero. Aborting RIFF parsing."
                        )
                        .as_bytes(),
                    );
                    break;
                }
            }
            if chunksize % 2 != 0 {
                chunksize += 1;
            }

            if chunkname == b"LIST" {
                let listname = g.fread(4);
                let lkey = ks(&listname);
                let list_start = g.ftell();
                let list_max = list_start - 4 + chunksize;
                if let Value::Array(parsed_sub) =
                    self.parse_riff_depth(g, list_start, list_max, depth + 1)
                {
                    if !matches!(riff_chunk.get(&lkey), Some(Value::Array(_))) {
                        riff_chunk.insert(lkey.clone(), Value::Array(PhpArray::new()));
                    }
                    if let Some(Value::Array(dest)) = riff_chunk.get_mut(&lkey) {
                        for (sk, sv) in parsed_sub.iter() {
                            dest.insert(sk.clone(), sv.clone());
                        }
                    }
                }
            } else {
                let ckey = ks(&chunkname);
                let idx = match riff_chunk.get(&ckey) {
                    Some(Value::Array(a)) => a.iter().count() as i64,
                    _ => 0,
                };
                let mut entry = PhpArray::new();
                entry.insert(k("offset"), Value::Int(g.ftell() - 8));
                entry.insert(k("size"), Value::Int(chunksize));

                if chunkname == b"data" {
                    let doff = g.ftell();
                    let dend = doff + chunksize;
                    g.info.insert(k("avdataoffset"), Value::Int(doff));
                    g.info.insert(k("avdataend"), Value::Int(dend));
                    let test_data = g.fread(36);
                    if slice_bytes(&test_data, 0, Some(4)) == b"wvpk" {
                        let wp_sz = le2int(&slice_bytes(&test_data, 4, Some(4)));
                        self.parse_wavpack_header(g, &slice_bytes(&test_data, 8, Some(28)));
                        let wp = arr_ensure_sub(&mut g.info, "wavpack");
                        wp.insert(k("offset"), Value::Int(doff));
                        wp.insert(k("size"), Value::Int(wp_sz));
                    }
                    g.fseek(dend, 0);
                } else if matches!(
                    chunkname.as_slice(),
                    b"fmt " | b"strh" | b"strf" | b"DISP" | b"iXML" | b"bext" | b"cart"
                ) {
                    if chunksize > 0 && chunksize < 1_048_576 {
                        entry.insert(k("data"), vb(&g.fread(chunksize as usize)));
                    } else {
                        g.fseek(chunksize, 1);
                    }
                } else if chunkname == b"JUNK" {
                    if chunksize > 0 && chunksize < 1_048_576 {
                        let jdata = g.fread(chunksize as usize);
                        let ascii_len = jdata
                            .iter()
                            .take_while(|&&b| (0x20..=0x7F).contains(&b))
                            .count();
                        if ascii_len > 0 {
                            let trimmed = php_trim_default(&jdata[..ascii_len]);
                            let riff = arr_ensure_sub(&mut g.info, "riff");
                            let comm = arr_ensure_sub(riff, "comments");
                            let junk = arr_ensure_sub(comm, "junk");
                            arr_push(junk, vb(&trimmed));
                        }
                    } else {
                        g.fseek(chunksize, 1);
                    }
                } else if chunksize < 2048 {
                    entry.insert(k("data"), vb(&g.fread(chunksize as usize)));
                } else {
                    g.fseek(chunksize, 1);
                }

                if !matches!(riff_chunk.get(&ckey), Some(Value::Array(_))) {
                    riff_chunk.insert(ckey.clone(), Value::Array(PhpArray::new()));
                }
                if let Some(Value::Array(list)) = riff_chunk.get_mut(&ckey) {
                    list.insert(Key::Int(idx), Value::Array(entry));
                }
            }
        }

        if riff_chunk.iter().next().is_some() {
            Value::Array(riff_chunk)
        } else {
            Value::Bool(false)
        }
    }

    /// `getid3_riff::ParseRIFFAMV( $startoffset, $maxoffset )`
    pub fn parse_riff_amv(
        &mut self,
        g: &mut GetId3,
        startoffset: i64,
        _maxoffset: i64,
    ) -> Result<PhpArray, String> {
        g.fseek(startoffset, 0);
        let hdr = g.fread(284);
        if slice_bytes(&hdr, 0, Some(8)) != b"hdrlamvh" {
            let found_b = slice_bytes(&hdr, 0, Some(8));
            let found = String::from_utf8_lossy(&found_b);
            return Err(format!(
                "expecting \"hdrlamv\" at offset {startoffset}, found \"{found}\""
            ));
        }
        if slice_bytes(&hdr, 8, Some(4)) != b"\x38\x00\x00\x00" {
            return Err(format!(
                "expecting \"0x38000000\" at offset {}, found \"{}\"",
                startoffset + 8,
                print_hex(&slice_bytes(&hdr, 8, Some(4)))
            ));
        }

        let us_per_frame = le2int(&slice_bytes(&hdr, 12, Some(4)));
        let res_x = le2int(&slice_bytes(&hdr, 44, Some(4)));
        let res_y = le2int(&slice_bytes(&hdr, 48, Some(4)));
        let fr_int = le2int(&slice_bytes(&hdr, 52, Some(4)));
        let res0 = le2int(&slice_bytes(&hdr, 56, Some(4)));
        let res1 = le2int(&slice_bytes(&hdr, 60, Some(4)));
        let rsec = le2int(&slice_bytes(&hdr, 64, Some(1)));
        let rmin = le2int(&slice_bytes(&hdr, 65, Some(1)));
        let rhrs = le2int(&slice_bytes(&hdr, 66, Some(2)));

        let mut amvh = PhpArray::new();
        amvh.insert(k("us_per_frame"), Value::Int(us_per_frame));
        amvh.insert(k("reserved28"), vb(&slice_bytes(&hdr, 16, Some(28))));
        amvh.insert(k("resolution_x"), Value::Int(res_x));
        amvh.insert(k("resolution_y"), Value::Int(res_y));
        amvh.insert(k("frame_rate_int"), Value::Int(fr_int));
        amvh.insert(k("reserved0"), Value::Int(res0));
        amvh.insert(k("reserved1"), Value::Int(res1));
        amvh.insert(k("runtime_sec"), Value::Int(rsec));
        amvh.insert(k("runtime_min"), Value::Int(rmin));
        amvh.insert(k("runtime_hrs"), Value::Int(rhrs));

        {
            let video = arr_ensure_sub(&mut g.info, "video");
            video.insert(
                k("frame_rate"),
                php_div_val(1_000_000.0, us_per_frame as f64),
            );
            video.insert(k("resolution_x"), Value::Int(res_x));
            video.insert(k("resolution_y"), Value::Int(res_y));
        }
        g.info.insert(
            k("playtime_seconds"),
            Value::Int(rhrs * 3600 + rmin * 60 + rsec),
        );

        if slice_bytes(&hdr, 68, Some(20)) != b"LIST\x00\x00\x00\x00strlstrh\x38\x00\x00\x00" {
            return Err("invalid AMV video strh".to_string());
        }
        if slice_bytes(&hdr, 144, Some(8)) != b"strf\x24\x00\x00\x00" {
            return Err("invalid AMV video strf".to_string());
        }
        if slice_bytes(&hdr, 188, Some(20)) != b"LIST\x00\x00\x00\x00strlstrh\x30\x00\x00\x00" {
            return Err("invalid AMV audio strh".to_string());
        }
        if slice_bytes(&hdr, 256, Some(8)) != b"strf\x14\x00\x00\x00" {
            return Err("invalid AMV audio strf".to_string());
        }

        let mut strf = PhpArray::new();
        let wft = le2int(&slice_bytes(&hdr, 264, Some(2)));
        let nch = le2int(&slice_bytes(&hdr, 266, Some(2)));
        let nsr = le2int(&slice_bytes(&hdr, 268, Some(4)));
        let navg = le2int(&slice_bytes(&hdr, 272, Some(4)));
        let nba = le2int(&slice_bytes(&hdr, 276, Some(2)));
        let wbps = le2int(&slice_bytes(&hdr, 278, Some(2)));
        let cbs = le2int(&slice_bytes(&hdr, 280, Some(2)));
        let rsv = le2int(&slice_bytes(&hdr, 282, Some(2)));
        strf.insert(k("wformattag"), Value::Int(wft));
        strf.insert(k("nchannels"), Value::Int(nch));
        strf.insert(k("nsamplespersec"), Value::Int(nsr));
        strf.insert(k("navgbytespersec"), Value::Int(navg));
        strf.insert(k("nblockalign"), Value::Int(nba));
        strf.insert(k("wbitspersample"), Value::Int(wbps));
        strf.insert(k("cbsize"), Value::Int(cbs));
        strf.insert(k("reserved"), Value::Int(rsv));

        {
            let audio = arr_ensure_sub(&mut g.info, "audio");
            audio.insert(k("lossless"), Value::Bool(false));
            audio.insert(k("sample_rate"), Value::Int(nsr));
            audio.insert(k("channels"), Value::Int(nch));
            audio.insert(k("bits_per_sample"), Value::Int(wbps));
            audio.insert(k("bitrate"), Value::Int(nsr * nch * wbps));
            audio.insert(k("bitrate_mode"), vs("cbr"));
        }

        let mut out = PhpArray::new();
        out.insert(k("amvh"), Value::Array(amvh));
        out.insert(k("strf"), Value::Array(strf));
        Ok(out)
    }

    /// `getid3_riff::ParseRIFFdata( &$RIFFdata )`
    pub fn parse_riff_data(&mut self, g: &mut GetId3, riff_data: &mut Vec<u8>) -> bool {
        if !riff_data.is_empty() {
            let len = riff_data.len() as u32;
            let len_bytes = len.to_le_bytes();
            if riff_data.len() >= 8 {
                riff_data[4..8].copy_from_slice(&len_bytes);
            }
            if let Some(tmp) = g.getid3_tempnam() {
                let _ = fs::write(&tmp, &*riff_data);
                let mut g_tmp = GetId3::new();
                if g_tmp.openfile(&tmp, Some(i64::from(len))) {
                    for copy_k in [
                        "filenamepath",
                        "tags",
                        "warning",
                        "error",
                        "comments",
                        "audio",
                        "video",
                    ] {
                        if let Some(v) = arr_get(&g.info, copy_k) {
                            g_tmp.info.insert(k(copy_k), v.clone());
                        }
                    }
                    let mut r = GetId3Riff::new();
                    r.analyze(&mut g_tmp);
                    for back_k in ["riff", "warning", "error", "tags", "comments"] {
                        if let Some(v) = arr_get(&g_tmp.info, back_k) {
                            g.info.insert(k(back_k), v.clone());
                        }
                    }
                }
                let _ = fs::remove_file(&tmp);
            }
        }
        false
    }

    /// `getid3_riff::parseWavPackHeader( $WavPackChunkData )`
    pub fn parse_wavpack_header(&mut self, g: &mut GetId3, data: &[u8]) -> bool {
        let mut wp = PhpArray::new();
        let ver = le2int(&slice_bytes(data, 0, Some(2)));
        wp.insert(k("version"), Value::Int(ver));
        if ver >= 2 {
            wp.insert(
                k("bits"),
                Value::Int(le2int(&slice_bytes(data, 2, Some(2)))),
            );
        }
        if ver >= 3 {
            let fraw = le2int(&slice_bytes(data, 4, Some(2)));
            wp.insert(k("flags_raw"), Value::Int(fraw));
            wp.insert(
                k("shift"),
                Value::Int(le2int(&slice_bytes(data, 6, Some(2)))),
            );
            wp.insert(
                k("total_samples"),
                Value::Int(le2int(&slice_bytes(data, 8, Some(4)))),
            );
            wp.insert(
                k("crc1"),
                Value::Int(le2int(&slice_bytes(data, 12, Some(4)))),
            );
            wp.insert(
                k("crc2"),
                Value::Int(le2int(&slice_bytes(data, 16, Some(4)))),
            );
            wp.insert(k("extension"), vb(&slice_bytes(data, 20, Some(4))));
            wp.insert(
                k("extra_bc"),
                Value::Int(le2int(&slice_bytes(data, 24, Some(1)))),
            );
            let mut extras = PhpArray::new();
            for i in 0..=2usize {
                extras.insert(
                    Key::Int(i as i64),
                    Value::Int(le2int(&slice_bytes(data, 25 + i, Some(1)))),
                );
            }
            wp.insert(k("extras"), Value::Array(extras));

            let mut flags = PhpArray::new();
            let names = [
                ("mono", 0x000001),
                ("fast_mode", 0x000002),
                ("raw_mode", 0x000004),
                ("calc_noise", 0x000008),
                ("high_quality", 0x000010),
                ("3_byte_samples", 0x000020),
                ("over_20_bits", 0x000040),
                ("use_wvc", 0x000080),
                ("noiseshaping", 0x000100),
                ("very_fast_mode", 0x000200),
                ("new_high_quality", 0x000400),
                ("cancel_extreme", 0x000800),
                ("cross_decorrelation", 0x001000),
                ("new_decorrelation", 0x002000),
                ("joint_stereo", 0x004000),
                ("extra_decorrelation", 0x008000),
                ("override_noiseshape", 0x010000),
                ("override_jointstereo", 0x020000),
                ("copy_source_filetime", 0x040000),
                ("create_exe", 0x080000),
            ];
            for (nm, mask) in names {
                flags.insert(k(nm), Value::Bool((fraw & mask) != 0));
            }
            wp.insert(k("flags"), Value::Array(flags));
        }
        g.info.insert(k("wavpack"), Value::Array(wp));
        true
    }
}

// ============================================================================
// 8. `class getid3_asf` (`wp-includes/ID3/module.audio-video.asf.php`)
// ============================================================================

#[derive(Debug, Default)]
pub struct GetId3Asf;

impl GetId3Asf {
    /// `getid3_asf::__construct( getID3 $getid3 )`
    pub fn new() -> Self {
        Self
    }

    fn guid_bytes(guid: &str) -> Vec<u8> {
        gmod::asf_guid_to_bytestring(&vs(guid))
            .map(|v| v.to_string_bytes())
            .unwrap_or_default()
    }

    fn bytes_to_guid(b: &[u8]) -> String {
        gmod::asf_bytestring_to_guid(&vb(b))
            .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
            .unwrap_or_default()
    }

    /// `getid3_asf::TrimConvert( $string )`
    pub fn trim_convert(string: &[u8]) -> Vec<u8> {
        let trimmed = gmod::asf_trim_term(&vb(string))
            .map(|v| v.to_string_bytes())
            .unwrap_or_else(|_| string.to_vec());
        let conv = gextra::iconv_fallback(b"UTF-16LE", b"ISO-8859-1", &trimmed);
        let a = conv.iter().position(|&c| c != b' ').unwrap_or(conv.len());
        let z = conv.iter().rposition(|&c| c != b' ').map_or(a, |i| i + 1);
        conv[a..z].to_vec()
    }

    /// `getid3_asf::ASF_WMpicture( &$data )`
    pub fn asf_wm_picture(&mut self, g: &mut GetId3, data: &[u8]) -> PhpArray {
        let mut offset = 0usize;
        let type_id = le2int(&slice_bytes(data, offset, Some(1)));
        offset += 1;
        let type_name =
            gmod::asf_wm_picture_type_lookup(&Value::Int(type_id)).unwrap_or(Value::Bool(false));
        let img_size = le2int(&slice_bytes(data, offset, Some(4)));
        offset += 4;

        let mut mime_raw = Vec::new();
        while offset + 2 <= data.len() {
            let pair = &data[offset..offset + 2];
            offset += 2;
            mime_raw.extend_from_slice(pair);
            if pair == b"\x00\x00" {
                break;
            }
        }
        let mut desc_raw = Vec::new();
        while offset + 2 <= data.len() {
            let pair = &data[offset..offset + 2];
            offset += 2;
            desc_raw.extend_from_slice(pair);
            if pair == b"\x00\x00" {
                break;
            }
        }

        let img_data = slice_bytes(data, offset, None);
        let img_check = gextra::get_data_image_size(&img_data);
        let img_mime = match img_check {
            Value::Array(ref a) if a.get(&Key::Int(2)).is_some() => {
                image_type_to_mime(val_as_i64(a.get(&Key::Int(2)).unwrap())).to_string()
            }
            _ => String::new(),
        };

        let mut pic_entry = PhpArray::new();
        pic_entry.insert(k("data"), vb(&img_data));
        pic_entry.insert(k("image_mime"), vs(&img_mime));
        {
            let asf = arr_ensure_sub(&mut g.info, "asf");
            let comm = arr_ensure_sub(asf, "comments");
            let plist = arr_ensure_sub(comm, "picture");
            arr_push(plist, Value::Array(pic_entry));
        }

        let mut wm = PhpArray::new();
        wm.insert(k("image_type_id"), Value::Int(type_id));
        wm.insert(k("image_type"), type_name);
        wm.insert(k("image_size"), Value::Int(img_size));
        wm.insert(k("image_mime"), vs(&img_mime));
        wm.insert(k("image_description"), vb(&desc_raw));
        wm.insert(k("dataoffset"), Value::Int(offset as i64));
        wm.insert(k("data"), vb(&img_data));
        wm
    }

    /// `getid3_asf::HeaderExtensionObjectDataParse( &$asf_header_extension_object_data, &$unhandled_sections )`
    pub fn header_extension_object_data_parse(
        &mut self,
        data: &[u8],
        unhandled_sections: &mut i64,
    ) -> PhpArray {
        let mut obj_offset = 0usize;
        let mut parsed = PhpArray::new();
        let guid_ext_stream = Self::guid_bytes("14E6A5CB-C672-4332-8399-A96952065B5A");
        let guid_padding = Self::guid_bytes("1806D474-CADF-4509-A4BA-9AABCB96AAE8");

        while obj_offset < data.len() {
            let mut offset = obj_offset;
            let guid = slice_bytes(data, offset, Some(16));
            offset += 16;
            let guid_text = Self::bytes_to_guid(&guid);
            let guid_name = gmod::asf_guid_name(&vs(&guid_text));
            let size = le2int(&slice_bytes(data, offset, Some(8)));
            offset += 8;
            if size <= 0 {
                break;
            }

            let mut obj = PhpArray::new();
            obj.insert(k("guid"), vb(&guid));
            obj.insert(k("guid_text"), vs(&guid_text));
            obj.insert(k("guid_name"), guid_name);
            obj.insert(k("size"), Value::Int(size));

            if guid == guid_ext_stream {
                let st = le2int(&slice_bytes(data, offset, Some(8)));
                offset += 8;
                let et = le2int(&slice_bytes(data, offset, Some(8)));
                offset += 8;
                obj.insert(k("start_time"), Value::Int(st));
                obj.insert(
                    k("start_time_unix"),
                    gmod::asf_filetime_to_unix_time(&Value::Int(st), &Value::Bool(true))
                        .unwrap_or(Value::Int(0)),
                );
                obj.insert(k("end_time"), Value::Int(et));
                obj.insert(
                    k("end_time_unix"),
                    gmod::asf_filetime_to_unix_time(&Value::Int(et), &Value::Bool(true))
                        .unwrap_or(Value::Int(0)),
                );
                obj.insert(
                    k("data_bitrate"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(4)))),
                );
                offset += 4;
                obj.insert(
                    k("buffer_size"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(4)))),
                );
                offset += 4;
                obj.insert(
                    k("initial_buffer_fullness"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(4)))),
                );
                offset += 4;
                obj.insert(
                    k("alternate_data_bitrate"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(4)))),
                );
                offset += 4;
                obj.insert(
                    k("alternate_buffer_size"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(4)))),
                );
                offset += 4;
                obj.insert(
                    k("alternate_initial_buffer_fullness"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(4)))),
                );
                offset += 4;
                obj.insert(
                    k("maximum_object_size"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(4)))),
                );
                offset += 4;
                let fraw = le2int(&slice_bytes(data, offset, Some(4)));
                offset += 4;
                obj.insert(k("flags_raw"), Value::Int(fraw));
                let mut fl = PhpArray::new();
                // Matches pinned PHP precedence: `(bool) $flags_raw & 0x00000001` -> int `1` or `0`!
                let f_nonzero = i64::from(fraw != 0);
                fl.insert(k("reliable"), Value::Int(f_nonzero & 0x01));
                fl.insert(k("seekable"), Value::Int(f_nonzero & 0x02));
                fl.insert(k("no_cleanpoints"), Value::Int(f_nonzero & 0x04));
                fl.insert(k("resend_live_cleanpoints"), Value::Int(f_nonzero & 0x08));
                obj.insert(k("flags"), Value::Array(fl));
                obj.insert(
                    k("stream_number"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(2)))),
                );
                offset += 2;
                obj.insert(
                    k("stream_language_id_index"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(2)))),
                );
                offset += 2;
                obj.insert(
                    k("average_time_per_frame"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(8)))),
                );
                offset += 8;
                obj.insert(
                    k("stream_name_count"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(2)))),
                );
                offset += 2;
                obj.insert(
                    k("payload_extension_system_count"),
                    Value::Int(le2int(&slice_bytes(data, offset, Some(2)))),
                );
            } else if guid == guid_padding {
                // ignore
            } else {
                *unhandled_sections += 1;
            }

            arr_push(&mut parsed, Value::Array(obj));
            obj_offset += size as usize;
        }
        parsed
    }

    /// `getid3_asf::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        g.info.insert(k("fileformat"), vs("asf"));
        g.fseek(avoff, 0);
        let hdr_data = g.fread(30);

        let guid_header = Self::guid_bytes("75B22630-668E-11CF-A6D9-00AA0062CE6C");
        let guid_file_props = Self::guid_bytes("8CABDCA1-A947-11CF-8EE4-00C00C205365");
        let guid_stream_props = Self::guid_bytes("B7DC0791-A9B7-11CF-8EE6-00C00C205365");
        let guid_audio_media = Self::guid_bytes("F8699E40-5B4D-11CF-A8FD-00805F5C442B");
        let guid_hdr_ext = Self::guid_bytes("5FBF03B5-A92E-11CF-8EE3-00C00C205365");
        let guid_reserved1 = Self::guid_bytes("ABD3D211-A9BA-11CF-8EE6-00C00C205365");
        let guid_content_desc = Self::guid_bytes("75B22633-668E-11CF-A6D9-00AA0062CE6C");

        let obj_id = slice_bytes(&hdr_data, 0, Some(16));
        let obj_guid = Self::bytes_to_guid(&obj_id);
        if obj_id != guid_header {
            g.info.remove(&k("fileformat"));
            g.info.remove(&k("asf"));
            g.handler_error(
                format!(
                    "ASF header GUID {{{obj_guid}}} does not match expected \"GETID3_ASF_Header_Object\" GUID {{75B22630-668E-11CF-A6D9-00AA0062CE6C}}"
                )
                .as_bytes(),
            );
            return false;
        }

        let obj_size = le2int(&slice_bytes(&hdr_data, 16, Some(8)));
        let hdr_objects = le2int(&slice_bytes(&hdr_data, 24, Some(4)));
        let res1 = le2int(&slice_bytes(&hdr_data, 28, Some(1)));
        let res2 = le2int(&slice_bytes(&hdr_data, 29, Some(1)));

        let mut ho = PhpArray::new();
        ho.insert(k("objectid"), vb(&obj_id));
        ho.insert(k("objectid_guid"), vs(&obj_guid));
        ho.insert(k("objectsize"), Value::Int(obj_size));
        ho.insert(k("headerobjects"), Value::Int(hdr_objects));
        ho.insert(k("reserved1"), Value::Int(res1));
        ho.insert(k("reserved2"), Value::Int(res2));

        let mut asf = PhpArray::new();
        asf.insert(k("comments"), Value::Array(PhpArray::new()));
        asf.insert(k("header_object"), Value::Array(ho));

        let next_obj_off = g.ftell();
        let asf_data = g.fread((obj_size - 30).max(0) as usize);
        let mut offset = 0usize;

        for _ in 0..hdr_objects {
            if offset + 24 > asf_data.len() {
                break;
            }
            let ng = slice_bytes(&asf_data, offset, Some(16));
            offset += 16;
            let ng_text = Self::bytes_to_guid(&ng);
            let nsz = le2int(&slice_bytes(&asf_data, offset, Some(8)));
            offset += 8;

            if ng == guid_file_props {
                let mut fpo = PhpArray::new();
                fpo.insert(k("offset"), Value::Int(next_obj_off + offset as i64));
                fpo.insert(k("objectid"), vb(&ng));
                fpo.insert(k("objectid_guid"), vs(&ng_text));
                fpo.insert(k("objectsize"), Value::Int(nsz));
                let fid = slice_bytes(&asf_data, offset, Some(16));
                offset += 16;
                fpo.insert(k("fileid"), vb(&fid));
                fpo.insert(k("fileid_guid"), vs(&Self::bytes_to_guid(&fid)));
                let fsz = le2int(&slice_bytes(&asf_data, offset, Some(8)));
                offset += 8;
                let cdate = le2int(&slice_bytes(&asf_data, offset, Some(8)));
                offset += 8;
                let dp = le2int(&slice_bytes(&asf_data, offset, Some(8)));
                offset += 8;
                let pd = le2int(&slice_bytes(&asf_data, offset, Some(8)));
                offset += 8;
                let sd = le2int(&slice_bytes(&asf_data, offset, Some(8)));
                offset += 8;
                let preroll = le2int(&slice_bytes(&asf_data, offset, Some(8)));
                offset += 8;
                let fraw = le2int(&slice_bytes(&asf_data, offset, Some(4)));
                offset += 4;
                let min_pkt = le2int(&slice_bytes(&asf_data, offset, Some(4)));
                offset += 4;
                let max_pkt = le2int(&slice_bytes(&asf_data, offset, Some(4)));
                offset += 4;
                let max_br = le2int(&slice_bytes(&asf_data, offset, Some(4)));
                offset += 4;

                let broadcast = (fraw & 0x01) != 0;
                let seekable = (fraw & 0x02) != 0;
                fpo.insert(k("creation_date"), Value::Int(cdate));
                fpo.insert(
                    k("creation_date_unix"),
                    gmod::asf_filetime_to_unix_time(&Value::Int(cdate), &Value::Bool(true))
                        .unwrap_or(Value::Int(0)),
                );
                fpo.insert(k("preroll"), Value::Int(preroll));
                fpo.insert(k("flags_raw"), Value::Int(fraw));
                let mut fl = PhpArray::new();
                fl.insert(k("broadcast"), Value::Bool(broadcast));
                fl.insert(k("seekable"), Value::Bool(seekable));
                fpo.insert(k("flags"), Value::Array(fl));
                fpo.insert(k("max_bitrate"), Value::Int(max_br));
                if !broadcast {
                    fpo.insert(k("filesize"), Value::Int(fsz));
                    fpo.insert(k("data_packets"), Value::Int(dp));
                    fpo.insert(k("play_duration"), Value::Int(pd));
                    fpo.insert(k("send_duration"), Value::Int(sd));
                    fpo.insert(k("min_packet_size"), Value::Int(min_pkt));
                    fpo.insert(k("max_packet_size"), Value::Int(max_pkt));
                    let pt = (pd as f64) / 10_000_000.0 - (preroll as f64) / 1000.0;
                    g.info.insert(k("playtime_seconds"), php_div_val(pt, 1.0));
                    let br =
                        glib::safe_div(&Value::Int(fsz * 8), &Value::Float(pt), &Value::Int(0))
                            .unwrap_or(Value::Int(0));
                    g.info.insert(k("bitrate"), br);
                }
                asf.insert(k("file_properties_object"), Value::Array(fpo));
            } else if ng == guid_stream_props {
                let mut sp = PhpArray::new();
                sp.insert(k("offset"), Value::Int(next_obj_off + offset as i64));
                sp.insert(k("objectid"), vb(&ng));
                sp.insert(k("objectid_guid"), vs(&ng_text));
                sp.insert(k("objectsize"), Value::Int(nsz));
                let stype = slice_bytes(&asf_data, offset, Some(16));
                offset += 16;
                let ectype = slice_bytes(&asf_data, offset, Some(16));
                offset += 16;
                let toff = le2int(&slice_bytes(&asf_data, offset, Some(8)));
                offset += 8;
                let tdlen = le2int(&slice_bytes(&asf_data, offset, Some(4))) as usize;
                offset += 4;
                let edlen = le2int(&slice_bytes(&asf_data, offset, Some(4))) as usize;
                offset += 4;
                let fraw = le2int(&slice_bytes(&asf_data, offset, Some(2)));
                offset += 2;
                let snum = fraw & 0x007F;
                offset += 4; // reserved
                let tdata = slice_bytes(&asf_data, offset, Some(tdlen));
                offset += tdlen;
                let edata = slice_bytes(&asf_data, offset, Some(edlen));
                offset += edlen;

                sp.insert(k("stream_type"), vb(&stype));
                sp.insert(k("stream_type_guid"), vs(&Self::bytes_to_guid(&stype)));
                sp.insert(k("error_correct_type"), vb(&ectype));
                sp.insert(k("error_correct_guid"), vs(&Self::bytes_to_guid(&ectype)));
                sp.insert(k("time_offset"), Value::Int(toff));
                sp.insert(k("type_data_length"), Value::Int(tdlen as i64));
                sp.insert(k("error_data_length"), Value::Int(edlen as i64));
                sp.insert(k("flags_raw"), Value::Int(fraw));
                let mut fl = PhpArray::new();
                fl.insert(k("encrypted"), Value::Bool((fraw & 0x8000) != 0));
                sp.insert(k("flags"), Value::Array(fl));
                sp.insert(k("type_specific_data"), vb(&tdata));
                sp.insert(k("error_correct_data"), vb(&edata));

                if stype == guid_audio_media
                    && let Ok(Value::Array(mut am_cur)) =
                        gmod::riff_parse_waveformatex(&vb(&slice_bytes(&tdata, 0, Some(16))))
                {
                    let wft = am_cur
                        .get(&k("raw"))
                        .and_then(|v| match v {
                            Value::Array(r) => r.get(&k("wFormatTag")).map(val_as_i64),
                            _ => None,
                        })
                        .unwrap_or(0);
                    let lossless = matches!(wft, 0x0001 | 0x0163);
                    let add_br = if let Some(bsec) = am_cur.get(&k("bytes_sec"))
                        && !is_php_empty(bsec)
                    {
                        val_as_i64(bsec) * 8
                    } else if let Some(br_v) = am_cur.get(&k("bitrate"))
                        && !is_php_empty(br_v)
                    {
                        val_as_i64(br_v)
                    } else {
                        0
                    };

                    let mut stream_entry = am_cur.clone();
                    stream_entry.remove(&k("raw"));

                    let audio = arr_ensure_sub(&mut g.info, "audio");
                    for (wk, wv) in stream_entry.iter() {
                        if audio.get(wk).is_none() {
                            audio.insert(wk.clone(), wv.clone());
                        }
                    }
                    if audio.get(&k("dataformat")).is_none_or(is_php_empty) {
                        audio.insert(k("dataformat"), vs("asf"));
                    }
                    if audio.get(&k("bitrate_mode")).is_none_or(is_php_empty) {
                        audio.insert(k("bitrate_mode"), vs("cbr"));
                    }
                    audio.insert(k("lossless"), Value::Bool(lossless));
                    let total_br = audio.get(&k("bitrate")).map_or(0, val_as_i64);
                    // Notice: `audio["bitrate"]` was already populated from `stream_entry["bitrate"]` if present,
                    // whereas PHP initializes `$thisfile_audio['bitrate'] = 0` and adds `bytes_sec * 8` or `bitrate`.
                    let final_br = if total_br == add_br {
                        total_br
                    } else {
                        total_br + add_br
                    };
                    audio.insert(k("bitrate"), Value::Int(final_br));
                    stream_entry.insert(k("wformattag"), Value::Int(wft));
                    stream_entry.insert(k("lossless"), Value::Bool(lossless));
                    stream_entry.insert(k("bitrate"), Value::Int(final_br));
                    stream_entry.insert(k("dataformat"), vs("wma"));
                    arr_ensure_sub(audio, "streams")
                        .insert(Key::Int(snum), Value::Array(stream_entry));

                    let cds_val = glib::little_endian2int(
                        &vb(&slice_bytes(&tdata, 16, Some(2))),
                        &Value::Bool(false),
                    )
                    .unwrap_or(Value::Bool(false));
                    let cds_len = val_as_i64(&cds_val).max(0) as usize;
                    let cdata = slice_bytes(&tdata, 18, Some(cds_len));
                    am_cur.insert(k("codec_data_size"), cds_val);
                    am_cur.insert(k("codec_data"), vb(&cdata));
                    arr_ensure_sub(&mut asf, "audio_media")
                        .insert(Key::Int(snum), Value::Array(am_cur));
                }
                arr_ensure_sub(&mut asf, "stream_properties_object")
                    .insert(Key::Int(snum), Value::Array(sp));
            } else if ng == guid_hdr_ext {
                let mut heo = PhpArray::new();
                heo.insert(k("offset"), Value::Int(next_obj_off + offset as i64));
                heo.insert(k("objectid"), vb(&ng));
                heo.insert(k("objectid_guid"), vs(&ng_text));
                heo.insert(k("objectsize"), Value::Int(nsz));
                let r1 = slice_bytes(&asf_data, offset, Some(16));
                offset += 16;
                heo.insert(k("reserved_1"), vb(&r1));
                heo.insert(k("reserved_1_guid"), vs(&Self::bytes_to_guid(&r1)));
                if r1 == guid_reserved1 {
                    let r2 = le2int(&slice_bytes(&asf_data, offset, Some(2)));
                    offset += 2;
                    heo.insert(k("reserved_2"), Value::Int(r2));
                    if r2 == 6 {
                        let esz = le2int(&slice_bytes(&asf_data, offset, Some(4))) as usize;
                        offset += 4;
                        let edata = slice_bytes(&asf_data, offset, Some(esz));
                        offset += esz;
                        heo.insert(k("extension_data_size"), Value::Int(esz as i64));
                        let mut unhandled = 0i64;
                        let parsed =
                            self.header_extension_object_data_parse(&edata, &mut unhandled);
                        heo.insert(k("extension_data_parsed"), Value::Array(parsed));
                        if unhandled != 0 {
                            heo.insert(k("extension_data"), vb(&edata));
                        }
                    }
                }
                asf.insert(k("header_extension_object"), Value::Array(heo));
            } else if ng == guid_content_desc {
                let mut cd = PhpArray::new();
                cd.insert(k("offset"), Value::Int(next_obj_off + offset as i64));
                cd.insert(k("objectid"), vb(&ng));
                cd.insert(k("objectid_guid"), vs(&ng_text));
                cd.insert(k("objectsize"), Value::Int(nsz));
                let tl = le2int(&slice_bytes(&asf_data, offset, Some(2))) as usize;
                offset += 2;
                let al = le2int(&slice_bytes(&asf_data, offset, Some(2))) as usize;
                offset += 2;
                let cl = le2int(&slice_bytes(&asf_data, offset, Some(2))) as usize;
                offset += 2;
                let dl = le2int(&slice_bytes(&asf_data, offset, Some(2))) as usize;
                offset += 2;
                let rl = le2int(&slice_bytes(&asf_data, offset, Some(2))) as usize;
                offset += 2;
                let title = slice_bytes(&asf_data, offset, Some(tl));
                offset += tl;
                let author = slice_bytes(&asf_data, offset, Some(al));
                offset += al;
                let copyright = slice_bytes(&asf_data, offset, Some(cl));
                offset += cl;
                let desc = slice_bytes(&asf_data, offset, Some(dl));
                offset += dl;
                let rating = slice_bytes(&asf_data, offset, Some(rl));
                offset += rl;

                cd.insert(k("title_length"), Value::Int(tl as i64));
                cd.insert(k("author_length"), Value::Int(al as i64));
                cd.insert(k("copyright_length"), Value::Int(cl as i64));
                cd.insert(k("description_length"), Value::Int(dl as i64));
                cd.insert(k("rating_length"), Value::Int(rl as i64));
                cd.insert(k("title"), vb(&title));
                cd.insert(k("author"), vb(&author));
                cd.insert(k("copyright"), vb(&copyright));
                cd.insert(k("description"), vb(&desc));
                cd.insert(k("rating"), vb(&rating));

                let pairs: [(&[u8], &str); 5] = [
                    (&title, "title"),
                    (&author, "artist"),
                    (&copyright, "copyright"),
                    (&desc, "comment"),
                    (&rating, "rating"),
                ];
                let comm = arr_ensure_sub(&mut asf, "comments");
                for (raw_b, dst_k) in pairs {
                    if !raw_b.is_empty() {
                        let trimmed = gmod::asf_trim_term(&vb(raw_b)).unwrap_or_else(|_| vb(raw_b));
                        let dest = arr_ensure_sub(comm, dst_k);
                        arr_push(dest, trimmed);
                    }
                }
                asf.insert(k("content_description_object"), Value::Array(cd));
            } else {
                offset = offset.saturating_add((nsz - 24).max(0) as usize);
            }
        }

        let audio_br = arr_get(&g.info, "audio")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("bitrate")).map(val_as_i64),
                _ => None,
            })
            .unwrap_or(0);
        let video_br = arr_get(&g.info, "video")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("bitrate")).map(val_as_i64),
                _ => None,
            })
            .unwrap_or(0);
        g.info.insert(k("bitrate"), Value::Int(audio_br + video_br));
        let pt = arr_get(&g.info, "playtime_seconds").map_or(0.0, val_as_f64);
        if pt <= 0.0 && (audio_br + video_br) > 0 {
            let fsz = arr_get(&g.info, "filesize").map_or(0, val_as_i64);
            let avo = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
            g.info.insert(
                k("playtime_seconds"),
                php_div_val((fsz - avo) as f64, (audio_br + video_br) as f64 / 8.0),
            );
        }

        g.info.insert(k("asf"), Value::Array(asf));
        true
    }
}
