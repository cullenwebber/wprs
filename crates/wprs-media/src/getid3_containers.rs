//! getID3 container parser modules:
//! - `getid3_quicktime` (`wp-includes/ID3/module.audio-video.quicktime.php`)
//! - `getid3_matroska` (`wp-includes/ID3/module.audio-video.matroska.php`)

use crate::getid3_core::GetId3;
use crate::getid3_ebml_ids::*;
use crate::getid3_lib as glib;
use crate::getid3_modules as gmod;
use wprs_php::{Key, PhpArray, Value};

fn k(s: &str) -> Key {
    Key::String(s.as_bytes().to_vec())
}

fn kb(b: &[u8]) -> Key {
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

fn php_div_val(num: f64, den: f64) -> Value {
    if den == 0.0 {
        return Value::Int(0);
    }
    let r = num / den;
    if r.is_finite() && r.fract() == 0.0 && r >= i64::MIN as f64 && r <= i64::MAX as f64 {
        Value::Int(r as i64)
    } else {
        Value::Float(r)
    }
}

fn be2int(b: &[u8]) -> i64 {
    glib::big_endian2int(&vb(b), &Value::Bool(false), &Value::Bool(false))
        .map(|v| val_as_i64(&v))
        .unwrap_or(0)
}

fn be2int_signed(b: &[u8]) -> i64 {
    glib::big_endian2int(&vb(b), &Value::Bool(false), &Value::Bool(true))
        .map(|v| val_as_i64(&v))
        .unwrap_or(0)
}

fn be2float(b: &[u8]) -> Value {
    glib::big_endian2float(&vb(b)).unwrap_or(Value::Float(0.0))
}

fn fp16_16(b: &[u8]) -> Value {
    glib::fixed_point16_16(&vb(b)).unwrap_or(Value::Int(0))
}

fn fp8_8(b: &[u8]) -> Value {
    glib::fixed_point8_8(&vb(b)).unwrap_or(Value::Int(0))
}

fn fp2_30(b: &[u8]) -> Value {
    glib::fixed_point2_30(&vb(b)).unwrap_or(Value::Int(0))
}

fn mac2unix(ts: i64) -> Value {
    glib::date_mac2unix(&Value::Int(ts)).unwrap_or(Value::Int(0))
}

fn trim_null_bytes(b: &[u8]) -> Vec<u8> {
    glib::trim_null_byte(&vb(b)).unwrap_or_else(|_| b.to_vec())
}

fn print_hex(b: &[u8], spaces: bool) -> String {
    glib::print_hex_bytes(
        &vb(b),
        &Value::Bool(true),
        &Value::Bool(spaces),
        &Value::Bool(false),
    )
    .map(|v| String::from_utf8_lossy(&v).into_owned())
    .unwrap_or_default()
}

fn sanitize_atom_name(b: &[u8]) -> String {
    b.iter()
        .map(|&c| {
            if c.is_ascii_alphanumeric() || matches!(c, b' ' | b'_' | b'-') {
                c as char
            } else {
                '?'
            }
        })
        .collect()
}

fn val_to_php_string_num(v: &Value) -> String {
    match v {
        Value::Int(i) => i.to_string(),
        Value::Float(f) => {
            if f.fract() == 0.0 && *f >= i64::MIN as f64 && *f <= i64::MAX as f64 {
                (*f as i64).to_string()
            } else {
                format!("{f}")
            }
        }
        _ => String::from_utf8_lossy(&v.to_string_bytes()).into_owned(),
    }
}

fn php_round(v: f64, precision: i32) -> Value {
    let factor = 10f64.powi(precision);
    let r = (v * factor).round() / factor;
    if r.is_finite() && r.fract() == 0.0 && r >= i64::MIN as f64 && r <= i64::MAX as f64 {
        Value::Int(r as i64)
    } else {
        Value::Float(r)
    }
}

fn arr_contains_val(a: &PhpArray, target: &Value) -> bool {
    a.iter().any(|(_, v)| v == target)
}

// ============================================================================
// 1. `class getid3_quicktime` (`wp-includes/ID3/module.audio-video.quicktime.php`)
// ============================================================================

#[derive(Debug)]
pub struct GetId3Quicktime {
    pub return_atom_data: bool,
    pub parse_all_possible_atoms: bool,
    meta_data_key: i64,
}

impl Default for GetId3Quicktime {
    fn default() -> Self {
        Self::new()
    }
}

impl GetId3Quicktime {
    pub fn new() -> Self {
        Self {
            return_atom_data: false,
            parse_all_possible_atoms: false,
            meta_data_key: 1,
        }
    }

    /// `getid3_quicktime::NoNullString( $nullterminatedstring )`
    pub fn no_null_string(&self, s: &[u8]) -> Vec<u8> {
        if let Some(&0) = s.last() {
            s[..s.len() - 1].to_vec()
        } else {
            s.to_vec()
        }
    }

    /// `getid3_quicktime::Pascal2String( $pascalstring )`
    pub fn pascal2_string(&self, s: &[u8]) -> Vec<u8> {
        if s.len() > 1 {
            s[1..].to_vec()
        } else {
            Vec::new()
        }
    }

    /// `getid3_quicktime::MaybePascal2String( $pascalstring )`
    pub fn maybe_pascal2_string(&self, s: &[u8]) -> Vec<u8> {
        if !s.is_empty() {
            if s[0] as usize == s.len() - 1 {
                return s[1..].to_vec();
            } else if s[s.len() - 1] == 0 {
                return s[..s.len() - 1].to_vec();
            }
        }
        s.to_vec()
    }

    /// `getid3_quicktime::LociString( $lstring, &$count )`
    pub fn loci_string(&self, lstring: &[u8], count: &mut usize) -> Vec<u8> {
        let len = lstring.len();
        if len == 0 {
            *count = 0;
            return Vec::new();
        }
        if lstring[0] == 0 {
            *count = 1;
            return Vec::new();
        }
        // Check for UTF-16 BOM
        if len > 2
            && ((lstring[0] == 0xFE && lstring[1] == 0xFF)
                || (lstring[0] == 0xFF && lstring[1] == 0xFE))
        {
            // Match PHP greedy `preg_match('/(.*)\x00/', $lstring, $lmatches)`
            if let Some(last_nul) = lstring.iter().rposition(|&b| b == 0) {
                let matched = &lstring[..last_nul];
                *count = matched.len() * 2 + 2;
                return glib::iconv_fallback_utf16_utf8(&vb(matched))
                    .map(|v| v.to_string_bytes())
                    .unwrap_or_default();
            }
            return Vec::new();
        }
        // UTF-8: PHP greedy `preg_match('/(.*)\x00/', $lstring, $lmatches)`
        if let Some(last_nul) = lstring.iter().rposition(|&b| b == 0) {
            let matched = &lstring[..last_nul];
            *count = matched.len() + 1;
            return matched.to_vec();
        }
        Vec::new()
    }

    /// `getid3_quicktime::quicktime_read_mp4_descr_length( $data, &$offset )`
    pub fn quicktime_read_mp4_descr_length(&self, data: &[u8], offset: &mut usize) -> i64 {
        let mut num_bytes = 0usize;
        let mut length = 0i64;
        loop {
            let b = data.get(*offset).copied().unwrap_or(0);
            *offset += 1;
            length = (length << 7) | i64::from(b & 0x7F);
            if (b & 0x80) == 0 || num_bytes >= 4 {
                break;
            }
            num_bytes += 1;
        }
        length
    }

    /// `getid3_quicktime::search_tag_by_key( $info, $tag, $history, &$result )`
    pub fn search_tag_by_key(
        &self,
        info: &PhpArray,
        tag: &str,
        history: &str,
        result: &mut Vec<(String, PhpArray)>,
    ) {
        for (key, value) in info.iter() {
            let key_s = match key {
                Key::Int(i) => i.to_string(),
                Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            };
            let key_history = format!("{history}/{key_s}");
            if matches!(key, Key::String(b) if b.as_slice() == tag.as_bytes()) {
                result.push((key_history, info.clone()));
            } else if let Value::Array(sub) = value {
                self.search_tag_by_key(sub, tag, &key_history, result);
            }
        }
    }

    /// `getid3_quicktime::search_tag_by_pair( $info, $k, $v, $history, &$result )`
    pub fn search_tag_by_pair(
        &self,
        info: &PhpArray,
        k_name: &str,
        v_target: &Value,
        history: &str,
        result: &mut Vec<(String, PhpArray)>,
    ) {
        for (key, value) in info.iter() {
            let key_s = match key {
                Key::Int(i) => i.to_string(),
                Key::String(b) => String::from_utf8_lossy(b).into_owned(),
            };
            let key_history = format!("{history}/{key_s}");
            if matches!(key, Key::String(b) if b.as_slice() == k_name.as_bytes())
                && value == v_target
            {
                result.push((key_history, info.clone()));
            } else if let Value::Array(sub) = value {
                self.search_tag_by_pair(sub, k_name, v_target, &key_history, result);
            }
        }
    }

    /// `getid3_quicktime::quicktime_time_to_sample_table( $info )`
    pub fn quicktime_time_to_sample_table(&self, info: &PhpArray) -> PhpArray {
        let Some(Value::Array(qt)) = arr_get(info, "quicktime") else {
            return PhpArray::new();
        };
        let Some(Value::Array(moov)) = arr_get(qt, "moov") else {
            return PhpArray::new();
        };
        let mut res = Vec::new();
        self.search_tag_by_pair(moov, "name", &vs("stbl"), "quicktime/moov", &mut res);
        for (hist, arr) in res {
            let mut stbl_res = Vec::new();
            self.search_tag_by_pair(&arr, "data_format", &vs("text"), &hist, &mut stbl_res);
            if !stbl_res.is_empty() {
                let mut stts_res = Vec::new();
                self.search_tag_by_key(&arr, "time_to_sample_table", &hist, &mut stts_res);
                if let Some((_, stts_arr)) = stts_res.first()
                    && let Some(Value::Array(tbl)) = arr_get(stts_arr, "time_to_sample_table")
                {
                    return tbl.clone();
                }
            }
        }
        PhpArray::new()
    }

    /// `getid3_quicktime::quicktime_bookmark_time_scale( $info )`
    pub fn quicktime_bookmark_time_scale(&self, info: &PhpArray) -> Value {
        let Some(Value::Array(qt)) = arr_get(info, "quicktime") else {
            return vs("");
        };
        let Some(Value::Array(moov)) = arr_get(qt, "moov") else {
            return vs("");
        };
        let mut time_scale = vs("");
        let mut ts_prefix_len = 0usize;
        let mut res = Vec::new();
        self.search_tag_by_pair(moov, "name", &vs("stbl"), "quicktime/moov", &mut res);
        for (hist, arr) in res {
            let mut stbl_res = Vec::new();
            self.search_tag_by_pair(&arr, "data_format", &vs("text"), &hist, &mut stbl_res);
            if let Some((stbl_hist, _)) = stbl_res.first() {
                let mut ts_res = Vec::new();
                self.search_tag_by_key(moov, "time_scale", "quicktime/moov", &mut ts_res);
                for (sub_hist, sub_arr) in ts_res {
                    let prefix_len = sub_hist.len().saturating_sub(12);
                    let prefix = &sub_hist[..prefix_len];
                    if stbl_hist.starts_with(prefix)
                        && ts_prefix_len < prefix.len()
                        && let Some(ts) = arr_get(&sub_arr, "time_scale")
                    {
                        time_scale = ts.clone();
                        ts_prefix_len = prefix.len();
                    }
                }
            }
        }
        time_scale
    }

    fn comment_key_for(name: &[u8]) -> Option<&'static str> {
        match name {
            b"\xA9alb" => Some("album"),
            b"\xA9ART" | b"\xA9art" => Some("artist"),
            b"\xA9aut" => Some("author"),
            b"\xA9cmt" | b"\xA9com" => Some("comment"),
            b"\xA9cpy" | b"cprt" => Some("copyright"),
            b"\xA9day" => Some("creation_date"),
            b"\xA9dir" => Some("director"),
            b"\xA9ed1" => Some("edit1"),
            b"\xA9ed2" => Some("edit2"),
            b"\xA9ed3" => Some("edit3"),
            b"\xA9ed4" => Some("edit4"),
            b"\xA9ed5" => Some("edit5"),
            b"\xA9ed6" => Some("edit6"),
            b"\xA9ed7" => Some("edit7"),
            b"\xA9ed8" => Some("edit8"),
            b"\xA9ed9" => Some("edit9"),
            b"\xA9enc" => Some("encoded_by"),
            b"\xA9fmt" => Some("format"),
            b"\xA9gen" | b"gnre" => Some("genre"),
            b"\xA9grp" => Some("grouping"),
            b"\xA9hst" => Some("host_computer"),
            b"\xA9inf" => Some("information"),
            b"\xA9lyr" => Some("lyrics"),
            b"\xA9mak" => Some("make"),
            b"\xA9mod" => Some("model"),
            b"\xA9nam" => Some("title"),
            b"\xA9ope" | b"\xA9wrt" => Some("composer"),
            b"\xA9prd" => Some("producer"),
            b"\xA9PRD" => Some("product"),
            b"\xA9prf" => Some("performers"),
            b"\xA9req" => Some("system_requirements"),
            b"\xA9src" => Some("source_credit"),
            b"\xA9swr" => Some("software"),
            b"\xA9too" => Some("encoding_tool"),
            b"\xA9trk" | b"trkn" => Some("track_number"),
            b"\xA9url" => Some("url"),
            b"\xA9wrn" => Some("warning"),
            b"aART" => Some("album_artist"),
            b"apID" => Some("purchase_account"),
            b"catg" => Some("category"),
            b"covr" => Some("picture"),
            b"cpil" => Some("compilation"),
            b"desc" => Some("description"),
            b"disk" => Some("disc_number"),
            b"egid" => Some("episode_guid"),
            b"hdvd" => Some("hd_video"),
            b"ldes" => Some("description_long"),
            b"keyw" => Some("keyword"),
            b"pcst" => Some("podcast"),
            b"pgap" => Some("gapless_playback"),
            b"purd" => Some("purchase_date"),
            b"purl" => Some("podcast_url"),
            b"rtng" => Some("rating"),
            b"soaa" => Some("sort_album_artist"),
            b"soal" => Some("sort_album"),
            b"soar" => Some("sort_artist"),
            b"soco" => Some("sort_composer"),
            b"sonm" => Some("sort_title"),
            b"sosn" => Some("sort_show"),
            b"stik" => Some("stik"),
            b"tmpo" => Some("bpm"),
            b"tven" => Some("tv_episode_id"),
            b"tves" => Some("tv_episode"),
            b"tvnn" => Some("tv_network_name"),
            b"tvsh" => Some("tv_show_name"),
            b"tvsn" => Some("tv_season"),
            _ => None,
        }
    }

    /// `getid3_quicktime::CopyToAppropriateCommentsSection( $keyname, $data, $boxname = '' )`
    pub fn copy_to_appropriate_comments_section(
        &self,
        g: &mut GetId3,
        keyname: &[u8],
        data: &Value,
        boxname: &[u8],
    ) -> bool {
        let comment_key: Option<Vec<u8>> = if !boxname.is_empty() && boxname != keyname {
            Some(
                Self::comment_key_for(boxname)
                    .map(|s| s.as_bytes().to_vec())
                    .unwrap_or_else(|| boxname.to_vec()),
            )
        } else {
            Self::comment_key_for(keyname).map(|s| s.as_bytes().to_vec())
        };

        if let Some(ck) = comment_key {
            if ck.as_slice() == b"picture" {
                return true;
            }
            let items: Vec<Value> = if ck.as_slice() == b"genre" {
                let s = data.to_string_bytes();
                s.split(|&b| b == b';').map(vb).collect()
            } else {
                vec![data.clone()]
            };
            let qt = arr_ensure_sub(&mut g.info, "quicktime");
            let comments = arr_ensure_sub(qt, "comments");
            let ck_str = String::from_utf8_lossy(&ck).into_owned();
            let bucket = arr_ensure_sub(comments, &ck_str);
            for item in items {
                if !arr_contains_val(bucket, &item) {
                    arr_push(bucket, item);
                }
            }
        }
        true
    }

    /// `getid3_quicktime::QuicktimeParseContainerAtom( $atom_data, $baseoffset, &$atomHierarchy, $ParseAllPossibleAtoms )`
    pub fn quicktime_parse_container_atom(
        &mut self,
        g: &mut GetId3,
        atom_data: &[u8],
        baseoffset: i64,
        atom_hierarchy: &mut Vec<Vec<u8>>,
        parse_all: bool,
    ) -> Value {
        const MAX_ATOM_DEPTH: usize = 64;
        if atom_hierarchy.len() >= MAX_ATOM_DEPTH {
            return Value::Bool(false);
        }
        if atom_data.len() == 4 && be2int(atom_data) == 0 {
            return Value::Bool(false);
        }
        let mut atom_structure = PhpArray::new();
        let mut subatom_offset = 0usize;
        let mut subatom_counter = 0i64;
        while subatom_offset < atom_data.len() {
            let subatom_size = be2int(&slice_bytes(atom_data, subatom_offset, Some(4)));
            let subatom_name = slice_bytes(atom_data, subatom_offset + 4, Some(4));
            if subatom_size == 0 {
                if atom_data.len() > 12 {
                    subatom_offset += 4;
                    continue;
                }
                break;
            }
            if subatom_size < 8 {
                break;
            }
            let payload_len = (subatom_size - 8) as usize;
            let subatom_data = slice_bytes(atom_data, subatom_offset + 8, Some(payload_len));
            if subatom_data.len() < payload_len {
                break;
            }
            let parsed = self.quicktime_parse_atom(
                g,
                &subatom_name,
                subatom_size,
                &subatom_data,
                baseoffset + subatom_offset as i64,
                atom_hierarchy,
                parse_all,
            );
            atom_structure.insert(Key::Int(subatom_counter), parsed);
            subatom_counter += 1;
            subatom_offset += subatom_size as usize;
        }
        if atom_structure.iter().next().is_none() {
            Value::Bool(false)
        } else {
            Value::Array(atom_structure)
        }
    }

    /// `getid3_quicktime::QuicktimeParseAtom(...)`
    #[allow(clippy::too_many_arguments)]
    pub fn quicktime_parse_atom(
        &mut self,
        g: &mut GetId3,
        atomname: &[u8],
        atomsize: i64,
        atom_data: &[u8],
        baseoffset: i64,
        atom_hierarchy: &mut Vec<Vec<u8>>,
        parse_all: bool,
    ) -> Value {
        let atom_parent = atom_hierarchy.last().cloned().unwrap_or_default();
        atom_hierarchy.push(atomname.to_vec());

        let hierarchy_bytes = atom_hierarchy.join(&b' ');
        let mut atom_structure = PhpArray::new();
        atom_structure.insert(k("hierarchy"), vb(&hierarchy_bytes));
        atom_structure.insert(k("name"), vb(atomname));
        atom_structure.insert(k("size"), Value::Int(atomsize));
        atom_structure.insert(k("offset"), Value::Int(baseoffset));

        if atomname.len() >= 3 && &atomname[..3] == b"\x00\x00\x00" {
            let num_name = be2int(atomname);
            atom_structure.insert(k("name"), Value::Int(num_name));
            let sub = self.quicktime_parse_container_atom(
                g,
                atom_data,
                baseoffset + 8,
                atom_hierarchy,
                parse_all,
            );
            atom_structure.insert(k("subatoms"), sub);
        } else {
            match atomname {
                b"moov" | b"moof" | b"trak" | b"traf" | b"clip" | b"matt" | b"edts" | b"tref"
                | b"mdia" | b"minf" | b"dinf" | b"nmhd" | b"udta" | b"cmov" | b"rmra" | b"rmda"
                | b"gmhd" => {
                    let sub = self.quicktime_parse_container_atom(
                        g,
                        atom_data,
                        baseoffset + 8,
                        atom_hierarchy,
                        parse_all,
                    );
                    atom_structure.insert(k("subatoms"), sub);
                }

                b"ilst" => {
                    let sub = self.quicktime_parse_container_atom(
                        g,
                        atom_data,
                        baseoffset + 8,
                        atom_hierarchy,
                        parse_all,
                    );
                    if let Value::Array(ref sub_arr) = sub {
                        let all_numeric = sub_arr.iter().all(|(_, sa)| {
                            if let Value::Array(s) = sa {
                                matches!(s.get(&k("name")), Some(Value::Int(_)))
                                    && matches!(
                                        s.get(&k("subatoms")),
                                        Some(Value::Array(subs)) if subs.iter().count() == 1
                                    )
                            } else {
                                false
                            }
                        });
                        if all_numeric && sub_arr.iter().next().is_some() {
                            let mut new_data = PhpArray::new();
                            for (_, sa) in sub_arr.iter() {
                                if let Value::Array(s) = sa
                                    && let Some(Value::Int(idx)) = s.get(&k("name"))
                                    && let Some(Value::Array(subs)) = s.get(&k("subatoms"))
                                    && let Some((_, Value::Array(first))) = subs.iter().next()
                                {
                                    let mut cleaned = first.clone();
                                    cleaned.remove(&k("hierarchy"));
                                    cleaned.remove(&k("name"));
                                    new_data.insert(Key::Int(*idx), Value::Array(cleaned));
                                }
                            }
                            atom_structure.insert(k("data"), Value::Array(new_data));
                        } else {
                            atom_structure.insert(k("subatoms"), sub);
                        }
                    } else {
                        atom_structure.insert(k("subatoms"), sub);
                    }
                }

                b"stbl" => {
                    let sub = self.quicktime_parse_container_atom(
                        g,
                        atom_data,
                        baseoffset + 8,
                        atom_hierarchy,
                        parse_all,
                    );
                    let mut is_video = false;
                    let mut framerate: Option<Value> = None;
                    let mut framecount = 0i64;
                    if let Value::Array(ref subs) = sub {
                        for (_, va) in subs.iter() {
                            let Value::Array(v_arr) = va else { continue };
                            if let Some(Value::Array(sdt)) =
                                v_arr.get(&k("sample_description_table"))
                            {
                                for (_, entry) in sdt.iter() {
                                    if let Value::Array(e) = entry
                                        && let Some(df) = e.get(&k("data_format"))
                                    {
                                        match df.to_string_bytes().as_slice() {
                                            b"avc1" | b"mp4v" => is_video = true,
                                            _ => {}
                                        }
                                    }
                                }
                            } else if let Some(Value::Array(stts)) =
                                v_arr.get(&k("time_to_sample_table"))
                            {
                                let ts = arr_get(&g.info, "quicktime")
                                    .and_then(|v| match v {
                                        Value::Array(q) => q.get(&k("time_scale")).map(val_as_f64),
                                        _ => None,
                                    })
                                    .unwrap_or(0.0);
                                for (_, entry) in stts.iter() {
                                    if let Value::Array(e) = entry
                                        && let (Some(sc), Some(sd)) = (
                                            e.get(&k("sample_count")),
                                            e.get(&k("sample_duration")),
                                        )
                                    {
                                        let sd_f = val_as_f64(sd);
                                        if sd_f > 0.0 && ts != 0.0 {
                                            framerate = Some(php_round(ts / sd_f, 3));
                                            framecount = val_as_i64(sc);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    atom_structure.insert(k("subatoms"), sub);
                    if is_video && let Some(fr) = framerate {
                        let qt = arr_ensure_sub(&mut g.info, "quicktime");
                        arr_ensure_sub(qt, "video").insert(k("frame_rate"), fr.clone());
                        arr_ensure_sub(&mut g.info, "video").insert(k("frame_rate"), fr);
                    }
                    if is_video && framecount != 0 {
                        let qt = arr_ensure_sub(&mut g.info, "quicktime");
                        arr_ensure_sub(qt, "video")
                            .insert(k("frame_count"), Value::Int(framecount));
                    }
                }

                b"\xA9alb" | b"\xA9ART" | b"\xA9art" | b"\xA9aut" | b"\xA9cmt" | b"\xA9com"
                | b"\xA9cpy" | b"\xA9day" | b"\xA9dir" | b"\xA9ed1" | b"\xA9ed2" | b"\xA9ed3"
                | b"\xA9ed4" | b"\xA9ed5" | b"\xA9ed6" | b"\xA9ed7" | b"\xA9ed8" | b"\xA9ed9"
                | b"\xA9enc" | b"\xA9fmt" | b"\xA9gen" | b"\xA9grp" | b"\xA9hst" | b"\xA9inf"
                | b"\xA9lyr" | b"\xA9mak" | b"\xA9mod" | b"\xA9nam" | b"\xA9ope" | b"\xA9PRD"
                | b"\xA9prf" | b"\xA9req" | b"\xA9src" | b"\xA9swr" | b"\xA9too" | b"\xA9trk"
                | b"\xA9url" | b"\xA9wrn" | b"\xA9wrt" | b"----" | b"aART" | b"akID" | b"apID"
                | b"atID" | b"catg" | b"cmID" | b"cnID" | b"covr" | b"cpil" | b"cprt" | b"desc"
                | b"disk" | b"egid" | b"geID" | b"gnre" | b"hdvd" | b"keyw" | b"ldes" | b"pcst"
                | b"pgap" | b"plID" | b"purd" | b"purl" | b"rati" | b"rndu" | b"rpdu" | b"rtng"
                | b"sfID" | b"soaa" | b"soal" | b"soar" | b"soco" | b"sonm" | b"sosn" | b"stik"
                | b"tmpo" | b"trkn" | b"tven" | b"tves" | b"tvnn" | b"tvsh" | b"tvsn" => {
                    if atom_parent.as_slice() == b"udta" {
                        let dlen = be2int(&slice_bytes(atom_data, 0, Some(2)));
                        let lang_id = be2int(&slice_bytes(atom_data, 2, Some(2)));
                        let data_b = slice_bytes(atom_data, 4, None);
                        let lang = gmod::quicktime_language_lookup(&Value::Int(lang_id))
                            .unwrap_or_else(|_| vs("invalid"));
                        atom_structure.insert(k("data_length"), Value::Int(dlen));
                        atom_structure.insert(k("language_id"), Value::Int(lang_id));
                        atom_structure.insert(k("data"), vb(&data_b));
                        atom_structure.insert(k("language"), lang.clone());
                        let comm = arr_ensure_sub(&mut g.info, "comments");
                        let langs = arr_ensure_sub(comm, "language");
                        if !arr_contains_val(langs, &lang) {
                            arr_push(langs, lang);
                        }
                    } else {
                        let mut atom_offset = 0usize;
                        if slice_bytes(atom_data, 2, Some(2)) == b"\x10\xB5" {
                            while atom_offset < atom_data.len() {
                                let small_sz =
                                    be2int(&slice_bytes(atom_data, atom_offset, Some(2)));
                                let small_ty = slice_bytes(atom_data, atom_offset + 2, Some(2));
                                let small_da = slice_bytes(
                                    atom_data,
                                    atom_offset + 4,
                                    Some(small_sz.max(0) as usize),
                                );
                                if small_sz <= 1 {
                                    g.warning(
                                        format!(
                                            "Invalid QuickTime atom smallbox size \"{small_sz}\" in atom \"{}\" at offset: {}",
                                            sanitize_atom_name(atomname),
                                            baseoffset + atom_offset as i64
                                        )
                                        .as_bytes(),
                                    );
                                    atom_structure.insert(k("data"), Value::Null);
                                    break;
                                }
                                if small_ty == b"\x10\xB5" {
                                    atom_structure.insert(k("data"), vb(&small_da));
                                } else {
                                    g.warning(
                                        format!(
                                            "Unknown QuickTime smallbox type: \"{}\" ({}) at offset {baseoffset}",
                                            sanitize_atom_name(&small_ty),
                                            print_hex(&small_ty, true).trim()
                                        )
                                        .as_bytes(),
                                    );
                                    atom_structure.insert(k("data"), vb(atom_data));
                                }
                                atom_offset += 4 + small_sz as usize;
                            }
                        } else {
                            while atom_offset < atom_data.len() {
                                let boxsize = be2int(&slice_bytes(atom_data, atom_offset, Some(4)));
                                let boxtype = slice_bytes(atom_data, atom_offset + 4, Some(4));
                                if boxsize <= 1 {
                                    g.warning(
                                        format!(
                                            "Invalid QuickTime atom box size \"{boxsize}\" in atom \"{}\" at offset: {}",
                                            sanitize_atom_name(atomname),
                                            baseoffset + atom_offset as i64
                                        )
                                        .as_bytes(),
                                    );
                                    atom_structure.insert(k("data"), Value::Null);
                                    break;
                                }
                                let boxdata = slice_bytes(
                                    atom_data,
                                    atom_offset + 8,
                                    Some((boxsize - 8).max(0) as usize),
                                );
                                atom_offset += boxsize as usize;

                                match boxtype.as_slice() {
                                    b"mean" | b"name" => {
                                        let bname = String::from_utf8_lossy(&boxtype).into_owned();
                                        atom_structure
                                            .insert(k(&bname), vb(&slice_bytes(&boxdata, 4, None)));
                                    }
                                    b"data" => {
                                        let ver = be2int(&slice_bytes(&boxdata, 0, Some(1)));
                                        let flags_raw = be2int(&slice_bytes(&boxdata, 1, Some(3)));
                                        atom_structure.insert(k("version"), Value::Int(ver));
                                        atom_structure
                                            .insert(k("flags_raw"), Value::Int(flags_raw));
                                        match flags_raw {
                                            0 | 21 => match atomname {
                                                b"cpil" | b"hdvd" | b"pcst" | b"pgap" => {
                                                    atom_structure.insert(
                                                        k("data"),
                                                        Value::Int(be2int(&slice_bytes(
                                                            &boxdata,
                                                            8,
                                                            Some(1),
                                                        ))),
                                                    );
                                                }
                                                b"tmpo" => {
                                                    atom_structure.insert(
                                                        k("data"),
                                                        Value::Int(be2int(&slice_bytes(
                                                            &boxdata,
                                                            8,
                                                            Some(2),
                                                        ))),
                                                    );
                                                }
                                                b"disk" | b"trkn" => {
                                                    let num =
                                                        be2int(&slice_bytes(&boxdata, 10, Some(2)));
                                                    let tot =
                                                        be2int(&slice_bytes(&boxdata, 12, Some(2)));
                                                    let mut s = if num == 0 {
                                                        String::new()
                                                    } else {
                                                        num.to_string()
                                                    };
                                                    if tot != 0 {
                                                        s.push('/');
                                                        s.push_str(&tot.to_string());
                                                    }
                                                    atom_structure.insert(k("data"), vs(&s));
                                                }
                                                b"gnre" => {
                                                    let gid =
                                                        be2int(&slice_bytes(&boxdata, 8, Some(4)));
                                                    let gname = gmod::id3v1_lookup_genre_name(
                                                        &Value::Int(gid - 1),
                                                        &Value::Bool(false),
                                                    )
                                                    .unwrap_or(Value::Bool(false));
                                                    atom_structure.insert(k("data"), gname);
                                                }
                                                b"rtng" => {
                                                    let r =
                                                        be2int(&slice_bytes(&boxdata, 8, Some(1)));
                                                    atom_structure
                                                        .insert(kb(atomname), Value::Int(r));
                                                    let rv = gmod::quicktime_content_rating_lookup(
                                                        &Value::Int(r),
                                                    )
                                                    .unwrap_or(Value::Bool(false));
                                                    atom_structure.insert(k("data"), rv);
                                                }
                                                b"stik" => {
                                                    let s =
                                                        be2int(&slice_bytes(&boxdata, 8, Some(1)));
                                                    atom_structure
                                                        .insert(kb(atomname), Value::Int(s));
                                                    let sv =
                                                        gmod::quicktime_stik_lookup(&Value::Int(s))
                                                            .unwrap_or(Value::Bool(false));
                                                    atom_structure.insert(k("data"), sv);
                                                }
                                                b"sfID" => {
                                                    let sf =
                                                        be2int(&slice_bytes(&boxdata, 8, Some(4)));
                                                    atom_structure
                                                        .insert(kb(atomname), Value::Int(sf));
                                                    let sfv =
                                                        gmod::quicktime_store_front_code_lookup(
                                                            &Value::Int(sf),
                                                        )
                                                        .unwrap_or(Value::Bool(false));
                                                    atom_structure.insert(k("data"), sfv);
                                                }
                                                b"egid" | b"purl" => {
                                                    atom_structure.insert(
                                                        k("data"),
                                                        vb(&slice_bytes(&boxdata, 8, None)),
                                                    );
                                                }
                                                b"plID" => {
                                                    atom_structure.insert(
                                                        k("data"),
                                                        Value::Int(be2int(&slice_bytes(
                                                            &boxdata,
                                                            8,
                                                            Some(8),
                                                        ))),
                                                    );
                                                }
                                                b"covr" => {
                                                    let img = slice_bytes(&boxdata, 8, None);
                                                    let mime = if img.starts_with(b"\xFF\xD8\xFF") {
                                                        Some("image/jpeg")
                                                    } else if img.starts_with(b"\x89PNG\r\n\x1A\n")
                                                    {
                                                        Some("image/png")
                                                    } else if img.starts_with(b"GIF") {
                                                        Some("image/gif")
                                                    } else {
                                                        None
                                                    };
                                                    atom_structure.insert(k("data"), vb(&img));
                                                    if let Some(m) = mime {
                                                        atom_structure
                                                            .insert(k("image_mime"), vs(m));
                                                    }
                                                    let mut pic = PhpArray::new();
                                                    pic.insert(
                                                        k("image_mime"),
                                                        mime.map(vs).unwrap_or(Value::Null),
                                                    );
                                                    pic.insert(k("data"), vb(&img));
                                                    pic.insert(k("description"), vs("cover"));
                                                    let qt =
                                                        arr_ensure_sub(&mut g.info, "quicktime");
                                                    let comm = arr_ensure_sub(qt, "comments");
                                                    arr_push(
                                                        arr_ensure_sub(comm, "picture"),
                                                        Value::Array(pic),
                                                    );
                                                }
                                                _ => {
                                                    atom_structure.insert(
                                                        k("data"),
                                                        Value::Int(be2int(&slice_bytes(
                                                            &boxdata,
                                                            8,
                                                            Some(4),
                                                        ))),
                                                    );
                                                }
                                            },
                                            _ => {
                                                let payload = slice_bytes(&boxdata, 8, None);
                                                atom_structure.insert(k("data"), vb(&payload));
                                                if atomname == b"covr" {
                                                    if !payload.is_empty() {
                                                        let mime = if payload
                                                            .starts_with(b"\xFF\xD8\xFF")
                                                        {
                                                            "image/jpeg"
                                                        } else if payload
                                                            .starts_with(b"\x89PNG\r\n\x1A\n")
                                                        {
                                                            "image/png"
                                                        } else if payload.starts_with(b"GIF") {
                                                            "image/gif"
                                                        } else {
                                                            "image/unknown"
                                                        };
                                                        atom_structure
                                                            .insert(k("image_mime"), vs(mime));
                                                        let mut pic = PhpArray::new();
                                                        pic.insert(k("image_mime"), vs(mime));
                                                        pic.insert(k("data"), vb(&payload));
                                                        pic.insert(k("description"), vs("cover"));
                                                        let qt = arr_ensure_sub(
                                                            &mut g.info,
                                                            "quicktime",
                                                        );
                                                        let comm = arr_ensure_sub(qt, "comments");
                                                        arr_push(
                                                            arr_ensure_sub(comm, "picture"),
                                                            Value::Array(pic),
                                                        );
                                                    } else {
                                                        g.warning(
                                                            format!(
                                                                "Unknown empty \"covr\" image at offset {baseoffset}"
                                                            )
                                                            .as_bytes(),
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    _ => {
                                        g.warning(
                                            format!(
                                                "Unknown QuickTime box type: \"{}\" ({}) at offset {baseoffset}",
                                                sanitize_atom_name(&boxtype),
                                                print_hex(&boxtype, true).trim()
                                            )
                                            .as_bytes(),
                                        );
                                        atom_structure.insert(k("data"), vb(atom_data));
                                    }
                                }
                            }
                        }
                    }
                    if let Some(dval) = atom_structure.get(&k("data")).cloned()
                        && !is_php_empty(&dval)
                    {
                        let bname = atom_structure
                            .get(&k("name"))
                            .map(Value::to_string_bytes)
                            .unwrap_or_default();
                        self.copy_to_appropriate_comments_section(g, atomname, &dval, &bname);
                    }
                }

                b"play" => {
                    let ap = be2int(&slice_bytes(atom_data, 0, Some(1))) != 0;
                    atom_structure.insert(k("autoplay"), Value::Bool(ap));
                    arr_ensure_sub(&mut g.info, "quicktime").insert(k("autoplay"), Value::Bool(ap));
                }

                b"WLOC" => {
                    atom_structure.insert(
                        k("location_x"),
                        Value::Int(be2int(&slice_bytes(atom_data, 0, Some(2)))),
                    );
                    atom_structure.insert(
                        k("location_y"),
                        Value::Int(be2int(&slice_bytes(atom_data, 2, Some(2)))),
                    );
                }

                b"LOOP" | b"SelO" | b"AllF" => {
                    atom_structure.insert(k("data"), Value::Int(be2int(atom_data)));
                }

                b"stts" => {
                    atom_structure.insert(
                        k("version"),
                        Value::Int(be2int(&slice_bytes(atom_data, 0, Some(1)))),
                    );
                    atom_structure.insert(
                        k("flags_raw"),
                        Value::Int(be2int(&slice_bytes(atom_data, 1, Some(3)))),
                    );
                    let num_entries = be2int(&slice_bytes(atom_data, 4, Some(4)));
                    atom_structure.insert(k("number_entries"), Value::Int(num_entries));
                    let mut stts_off = 8usize;
                    let mut frames_count = 0i64;
                    let mut tbl = PhpArray::new();
                    for i in 0..num_entries {
                        let sc = be2int(&slice_bytes(atom_data, stts_off, Some(4)));
                        stts_off += 4;
                        let sd = be2int(&slice_bytes(atom_data, stts_off, Some(4)));
                        stts_off += 4;
                        let mut row = PhpArray::new();
                        row.insert(k("sample_count"), Value::Int(sc));
                        row.insert(k("sample_duration"), Value::Int(sd));
                        tbl.insert(Key::Int(i), Value::Array(row));
                        frames_count += sc;
                    }
                    if num_entries > 0 {
                        atom_structure.insert(k("time_to_sample_table"), Value::Array(tbl));
                    }
                    let qt = arr_ensure_sub(&mut g.info, "quicktime");
                    arr_push(
                        arr_ensure_sub(qt, "stts_framecount"),
                        Value::Int(frames_count),
                    );
                }

                b"hdlr" => {
                    atom_structure.insert(
                        k("version"),
                        Value::Int(be2int(&slice_bytes(atom_data, 0, Some(1)))),
                    );
                    atom_structure.insert(
                        k("flags_raw"),
                        Value::Int(be2int(&slice_bytes(atom_data, 1, Some(3)))),
                    );
                    let ctype = slice_bytes(atom_data, 4, Some(4));
                    let csub = slice_bytes(atom_data, 8, Some(4));
                    let cmfg = slice_bytes(atom_data, 12, Some(4));
                    let cflags = be2int(&slice_bytes(atom_data, 16, Some(4)));
                    let cmask = be2int(&slice_bytes(atom_data, 20, Some(4)));
                    let cname = self.maybe_pascal2_string(&slice_bytes(atom_data, 24, None));
                    atom_structure.insert(k("component_type"), vb(&ctype));
                    atom_structure.insert(k("component_subtype"), vb(&csub));
                    atom_structure.insert(k("component_manufacturer"), vb(&cmfg));
                    atom_structure.insert(k("component_flags_raw"), Value::Int(cflags));
                    atom_structure.insert(k("component_flags_mask"), Value::Int(cmask));
                    atom_structure.insert(k("component_name"), vb(&cname));
                    if csub == b"STpn" && cmfg == b"zzzz" {
                        arr_ensure_sub(&mut g.info, "video")
                            .insert(k("dataformat"), vs("quicktimevr"));
                    }
                }

                b"mdhd" => {
                    let ver = be2int(&slice_bytes(atom_data, 0, Some(1)));
                    let flags = be2int(&slice_bytes(atom_data, 1, Some(3)));
                    let ctime = be2int(&slice_bytes(atom_data, 4, Some(4)));
                    let mtime = be2int(&slice_bytes(atom_data, 8, Some(4)));
                    let tscale = be2int(&slice_bytes(atom_data, 12, Some(4)));
                    let dur = be2int(&slice_bytes(atom_data, 16, Some(4)));
                    let lang_id = be2int(&slice_bytes(atom_data, 20, Some(2)));
                    let qual = be2int(&slice_bytes(atom_data, 22, Some(2)));
                    atom_structure.insert(k("version"), Value::Int(ver));
                    atom_structure.insert(k("flags_raw"), Value::Int(flags));
                    atom_structure.insert(k("creation_time"), Value::Int(ctime));
                    atom_structure.insert(k("modify_time"), Value::Int(mtime));
                    atom_structure.insert(k("time_scale"), Value::Int(tscale));
                    atom_structure.insert(k("duration"), Value::Int(dur));
                    atom_structure.insert(k("language_id"), Value::Int(lang_id));
                    atom_structure.insert(k("quality"), Value::Int(qual));
                    if tscale == 0 {
                        g.handler_error(b"Corrupt Quicktime file: mdhd.time_scale == zero");
                        atom_hierarchy.pop();
                        return Value::Bool(false);
                    }
                    let existing_ts = arr_get(&g.info, "quicktime").and_then(|v| match v {
                        Value::Array(q) => q.get(&k("time_scale")).map(val_as_i64),
                        _ => None,
                    });
                    let new_ts = match existing_ts {
                        Some(old) if old < 1000 => old.max(tscale),
                        _ => tscale,
                    };
                    let c_unix = mac2unix(ctime);
                    let m_unix = mac2unix(mtime);
                    let lang = gmod::quicktime_language_lookup(&Value::Int(lang_id))
                        .unwrap_or_else(|_| vs("invalid"));
                    atom_structure.insert(k("creation_time_unix"), c_unix.clone());
                    atom_structure.insert(k("modify_time_unix"), m_unix.clone());
                    atom_structure.insert(
                        k("playtime_seconds"),
                        php_div_val(dur as f64, tscale as f64),
                    );
                    atom_structure.insert(k("language"), lang.clone());

                    let qt = arr_ensure_sub(&mut g.info, "quicktime");
                    qt.insert(k("time_scale"), Value::Int(new_ts));
                    let ts_unix = arr_ensure_sub(qt, "timestamps_unix");
                    arr_ensure_sub(ts_unix, "create").insert(kb(&hierarchy_bytes), c_unix);
                    arr_ensure_sub(ts_unix, "modify").insert(kb(&hierarchy_bytes), m_unix);
                    let comm = arr_ensure_sub(&mut g.info, "comments");
                    let langs = arr_ensure_sub(comm, "language");
                    if !arr_contains_val(langs, &lang) {
                        arr_push(langs, lang);
                    }
                }

                b"mvhd" => {
                    let ver = be2int(&slice_bytes(atom_data, 0, Some(1)));
                    let flags = be2int(&slice_bytes(atom_data, 1, Some(3)));
                    let ctime = be2int(&slice_bytes(atom_data, 4, Some(4)));
                    let mtime = be2int(&slice_bytes(atom_data, 8, Some(4)));
                    let tscale = be2int(&slice_bytes(atom_data, 12, Some(4)));
                    let dur = be2int(&slice_bytes(atom_data, 16, Some(4)));
                    let ma = fp16_16(&slice_bytes(atom_data, 36, Some(4)));
                    atom_structure.insert(k("version"), Value::Int(ver));
                    atom_structure.insert(k("flags_raw"), Value::Int(flags));
                    atom_structure.insert(k("creation_time"), Value::Int(ctime));
                    atom_structure.insert(k("modify_time"), Value::Int(mtime));
                    atom_structure.insert(k("time_scale"), Value::Int(tscale));
                    atom_structure.insert(k("duration"), Value::Int(dur));
                    atom_structure.insert(
                        k("preferred_rate"),
                        fp16_16(&slice_bytes(atom_data, 20, Some(4))),
                    );
                    atom_structure.insert(
                        k("preferred_volume"),
                        fp8_8(&slice_bytes(atom_data, 24, Some(2))),
                    );
                    atom_structure.insert(k("reserved"), vb(&slice_bytes(atom_data, 26, Some(10))));
                    atom_structure.insert(k("matrix_a"), ma.clone());
                    atom_structure
                        .insert(k("matrix_b"), fp16_16(&slice_bytes(atom_data, 40, Some(4))));
                    atom_structure
                        .insert(k("matrix_u"), fp2_30(&slice_bytes(atom_data, 44, Some(4))));
                    atom_structure
                        .insert(k("matrix_c"), fp16_16(&slice_bytes(atom_data, 48, Some(4))));
                    atom_structure
                        .insert(k("matrix_d"), fp16_16(&slice_bytes(atom_data, 52, Some(4))));
                    atom_structure
                        .insert(k("matrix_v"), fp2_30(&slice_bytes(atom_data, 56, Some(4))));
                    atom_structure
                        .insert(k("matrix_x"), fp16_16(&slice_bytes(atom_data, 60, Some(4))));
                    atom_structure
                        .insert(k("matrix_y"), fp16_16(&slice_bytes(atom_data, 64, Some(4))));
                    atom_structure
                        .insert(k("matrix_w"), fp2_30(&slice_bytes(atom_data, 68, Some(4))));
                    atom_structure.insert(
                        k("preview_time"),
                        Value::Int(be2int(&slice_bytes(atom_data, 72, Some(4)))),
                    );
                    atom_structure.insert(
                        k("preview_duration"),
                        Value::Int(be2int(&slice_bytes(atom_data, 76, Some(4)))),
                    );
                    atom_structure.insert(
                        k("poster_time"),
                        Value::Int(be2int(&slice_bytes(atom_data, 80, Some(4)))),
                    );
                    atom_structure.insert(
                        k("selection_time"),
                        Value::Int(be2int(&slice_bytes(atom_data, 84, Some(4)))),
                    );
                    atom_structure.insert(
                        k("selection_duration"),
                        Value::Int(be2int(&slice_bytes(atom_data, 88, Some(4)))),
                    );
                    atom_structure.insert(
                        k("current_time"),
                        Value::Int(be2int(&slice_bytes(atom_data, 92, Some(4)))),
                    );
                    atom_structure.insert(
                        k("next_track_id"),
                        Value::Int(be2int(&slice_bytes(atom_data, 96, Some(4)))),
                    );
                    if tscale == 0 {
                        g.handler_error(b"Corrupt Quicktime file: mvhd.time_scale == zero");
                        atom_hierarchy.pop();
                        return Value::Bool(false);
                    }
                    let c_unix = mac2unix(ctime);
                    let m_unix = mac2unix(mtime);
                    atom_structure.insert(k("creation_time_unix"), c_unix.clone());
                    atom_structure.insert(k("modify_time_unix"), m_unix.clone());

                    let existing_ts = arr_get(&g.info, "quicktime").and_then(|v| match v {
                        Value::Array(q) => q.get(&k("time_scale")).map(val_as_i64),
                        _ => None,
                    });
                    let new_ts = match existing_ts {
                        Some(old) if old < 1000 => old.max(tscale),
                        _ => tscale,
                    };
                    let qt = arr_ensure_sub(&mut g.info, "quicktime");
                    let ts_unix = arr_ensure_sub(qt, "timestamps_unix");
                    arr_ensure_sub(ts_unix, "create").insert(kb(&hierarchy_bytes), c_unix);
                    arr_ensure_sub(ts_unix, "modify").insert(kb(&hierarchy_bytes), m_unix);
                    qt.insert(k("time_scale"), Value::Int(new_ts));
                    qt.insert(k("display_scale"), ma);
                    g.info.insert(
                        k("playtime_seconds"),
                        php_div_val(dur as f64, tscale as f64),
                    );
                }

                b"tkhd" => {
                    let ver = be2int(&slice_bytes(atom_data, 0, Some(1)));
                    let flags_raw = be2int(&slice_bytes(atom_data, 1, Some(3)));
                    let ctime = be2int(&slice_bytes(atom_data, 4, Some(4)));
                    let mtime = be2int(&slice_bytes(atom_data, 8, Some(4)));
                    let ma = fp16_16(&slice_bytes(atom_data, 40, Some(4)));
                    let mb = fp16_16(&slice_bytes(atom_data, 44, Some(4)));
                    let mc = fp16_16(&slice_bytes(atom_data, 52, Some(4)));
                    let md = fp16_16(&slice_bytes(atom_data, 56, Some(4)));
                    let width = fp16_16(&slice_bytes(atom_data, 76, Some(4)));
                    let height = fp16_16(&slice_bytes(atom_data, 80, Some(4)));
                    atom_structure.insert(k("version"), Value::Int(ver));
                    atom_structure.insert(k("flags_raw"), Value::Int(flags_raw));
                    atom_structure.insert(k("creation_time"), Value::Int(ctime));
                    atom_structure.insert(k("modify_time"), Value::Int(mtime));
                    atom_structure.insert(
                        k("trackid"),
                        Value::Int(be2int(&slice_bytes(atom_data, 12, Some(4)))),
                    );
                    atom_structure.insert(
                        k("reserved1"),
                        Value::Int(be2int(&slice_bytes(atom_data, 16, Some(4)))),
                    );
                    atom_structure.insert(
                        k("duration"),
                        Value::Int(be2int(&slice_bytes(atom_data, 20, Some(4)))),
                    );
                    atom_structure.insert(
                        k("reserved2"),
                        Value::Int(be2int(&slice_bytes(atom_data, 24, Some(8)))),
                    );
                    atom_structure.insert(
                        k("layer"),
                        Value::Int(be2int(&slice_bytes(atom_data, 32, Some(2)))),
                    );
                    atom_structure.insert(
                        k("alternate_group"),
                        Value::Int(be2int(&slice_bytes(atom_data, 34, Some(2)))),
                    );
                    atom_structure.insert(k("volume"), fp8_8(&slice_bytes(atom_data, 36, Some(2))));
                    atom_structure.insert(
                        k("reserved3"),
                        Value::Int(be2int(&slice_bytes(atom_data, 38, Some(2)))),
                    );
                    atom_structure.insert(k("matrix_a"), ma.clone());
                    atom_structure.insert(k("matrix_b"), mb.clone());
                    atom_structure
                        .insert(k("matrix_u"), fp2_30(&slice_bytes(atom_data, 48, Some(4))));
                    atom_structure.insert(k("matrix_c"), mc.clone());
                    atom_structure.insert(k("matrix_d"), md.clone());
                    atom_structure
                        .insert(k("matrix_v"), fp2_30(&slice_bytes(atom_data, 60, Some(4))));
                    atom_structure
                        .insert(k("matrix_x"), fp16_16(&slice_bytes(atom_data, 64, Some(4))));
                    atom_structure
                        .insert(k("matrix_y"), fp16_16(&slice_bytes(atom_data, 68, Some(4))));
                    atom_structure
                        .insert(k("matrix_w"), fp2_30(&slice_bytes(atom_data, 72, Some(4))));
                    atom_structure.insert(k("width"), width.clone());
                    atom_structure.insert(k("height"), height.clone());

                    let enabled = (flags_raw & 0x0001) != 0;
                    let mut fl = PhpArray::new();
                    fl.insert(k("enabled"), Value::Bool(enabled));
                    fl.insert(k("in_movie"), Value::Bool((flags_raw & 0x0002) != 0));
                    fl.insert(k("in_preview"), Value::Bool((flags_raw & 0x0004) != 0));
                    fl.insert(k("in_poster"), Value::Bool((flags_raw & 0x0008) != 0));
                    atom_structure.insert(k("flags"), Value::Array(fl));

                    let c_unix = mac2unix(ctime);
                    let m_unix = mac2unix(mtime);
                    atom_structure.insert(k("creation_time_unix"), c_unix.clone());
                    atom_structure.insert(k("modify_time_unix"), m_unix.clone());
                    {
                        let qt = arr_ensure_sub(&mut g.info, "quicktime");
                        let ts_unix = arr_ensure_sub(qt, "timestamps_unix");
                        arr_ensure_sub(ts_unix, "create").insert(kb(&hierarchy_bytes), c_unix);
                        arr_ensure_sub(ts_unix, "modify").insert(kb(&hierarchy_bytes), m_unix);
                    }

                    let mat_key = format!(
                        "{}:{}:{}:{}",
                        val_to_php_string_num(&ma),
                        val_to_php_string_num(&mb),
                        val_to_php_string_num(&mc),
                        val_to_php_string_num(&md)
                    );
                    let rot = match mat_key.as_str() {
                        "0:1:65535:0" => 90,
                        "65535:0:0:65535" => 180,
                        "0:65535:1:0" => 270,
                        _ => 0,
                    };
                    if rot != 0 {
                        arr_ensure_sub(&mut g.info, "video").insert(k("rotate"), Value::Int(rot));
                        let qt = arr_ensure_sub(&mut g.info, "quicktime");
                        arr_ensure_sub(qt, "video").insert(k("rotate"), Value::Int(rot));
                    }

                    if enabled {
                        let (new_x, new_y) = {
                            let video = arr_ensure_sub(&mut g.info, "video");
                            if video.get(&k("resolution_x")).is_none()
                                || video.get(&k("resolution_y")).is_none()
                            {
                                video.insert(k("resolution_x"), width.clone());
                                video.insert(k("resolution_y"), height.clone());
                            }
                            let cur_x = video
                                .get(&k("resolution_x"))
                                .cloned()
                                .unwrap_or(width.clone());
                            let cur_y = video
                                .get(&k("resolution_y"))
                                .cloned()
                                .unwrap_or(height.clone());
                            let mx = if val_as_f64(&width) > val_as_f64(&cur_x) {
                                width
                            } else {
                                cur_x
                            };
                            let my = if val_as_f64(&height) > val_as_f64(&cur_y) {
                                height
                            } else {
                                cur_y
                            };
                            video.insert(k("resolution_x"), mx.clone());
                            video.insert(k("resolution_y"), my.clone());
                            (mx, my)
                        };
                        let qt = arr_ensure_sub(&mut g.info, "quicktime");
                        let qv = arr_ensure_sub(qt, "video");
                        qv.insert(k("resolution_x"), new_x);
                        qv.insert(k("resolution_y"), new_y);
                    }
                }

                b"iods" => {
                    let mut off = 0usize;
                    let ver = be2int(&slice_bytes(atom_data, off, Some(1)));
                    off += 1;
                    let flags_raw = be2int(&slice_bytes(atom_data, off, Some(3)));
                    off += 3;
                    let iod_tag = be2int(&slice_bytes(atom_data, off, Some(1)));
                    off += 1;
                    let len = self.quicktime_read_mp4_descr_length(atom_data, &mut off);
                    let od_id = be2int(&slice_bytes(atom_data, off, Some(2)));
                    off += 2;
                    let od_pl = be2int(&slice_bytes(atom_data, off, Some(1)));
                    off += 1;
                    let sc_pl = be2int(&slice_bytes(atom_data, off, Some(1)));
                    off += 1;
                    let ap_id = be2int(&slice_bytes(atom_data, off, Some(1)));
                    off += 1;
                    let vp_id = be2int(&slice_bytes(atom_data, off, Some(1)));
                    off += 1;
                    let gp_pl = be2int(&slice_bytes(atom_data, off, Some(1)));
                    off += 1;
                    let num_tracks = (len - 7) as f64 / 6.0;
                    atom_structure.insert(k("version"), Value::Int(ver));
                    atom_structure.insert(k("flags_raw"), Value::Int(flags_raw));
                    atom_structure.insert(k("mp4_iod_tag"), Value::Int(iod_tag));
                    atom_structure.insert(k("length"), Value::Int(len));
                    atom_structure.insert(k("object_descriptor_id"), Value::Int(od_id));
                    atom_structure.insert(k("od_profile_level"), Value::Int(od_pl));
                    atom_structure.insert(k("scene_profile_level"), Value::Int(sc_pl));
                    atom_structure.insert(k("audio_profile_id"), Value::Int(ap_id));
                    atom_structure.insert(k("video_profile_id"), Value::Int(vp_id));
                    atom_structure.insert(k("graphics_profile_level"), Value::Int(gp_pl));
                    atom_structure.insert(k("num_iods_tracks"), php_div_val((len - 7) as f64, 6.0));
                    let mut tracks = PhpArray::new();
                    let mut ti = 0i64;
                    while (ti as f64) < num_tracks {
                        let es_tag = be2int(&slice_bytes(atom_data, off, Some(1)));
                        off += 1;
                        let tlen = self.quicktime_read_mp4_descr_length(atom_data, &mut off);
                        let tid = be2int(&slice_bytes(atom_data, off, Some(4)));
                        off += 4;
                        let mut tr = PhpArray::new();
                        tr.insert(k("ES_ID_IncTag"), Value::Int(es_tag));
                        tr.insert(k("length"), Value::Int(tlen));
                        tr.insert(k("track_id"), Value::Int(tid));
                        tracks.insert(Key::Int(ti), Value::Array(tr));
                        ti += 1;
                    }
                    if ti > 0 {
                        atom_structure.insert(k("track"), Value::Array(tracks));
                    }
                    atom_structure.insert(
                        k("audio_profile_name"),
                        gmod::quicktime_iods_audio_profile_name(&Value::Int(ap_id))
                            .unwrap_or(Value::Null),
                    );
                    atom_structure.insert(
                        k("video_profile_name"),
                        gmod::quicktime_iods_video_profile_name(&Value::Int(vp_id))
                            .unwrap_or(Value::Null),
                    );
                }

                b"ftyp" => {
                    atom_structure.insert(k("signature"), vb(&slice_bytes(atom_data, 0, Some(4))));
                    atom_structure.insert(
                        k("unknown_1"),
                        Value::Int(be2int(&slice_bytes(atom_data, 4, Some(4)))),
                    );
                    atom_structure.insert(k("fourcc"), vb(&slice_bytes(atom_data, 8, Some(4))));
                }

                b"mdat" => {
                    if atomsize > 8 {
                        let avend_tmp = arr_get(&g.info, "avdataend_tmp").map(val_as_i64);
                        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
                        if avend_tmp.is_none() || atomsize > avend_tmp.unwrap_or(0) - avoff {
                            g.info.insert(k("avdataoffset"), Value::Int(baseoffset + 8));
                            g.info
                                .insert(k("avdataend_tmp"), Value::Int(baseoffset + atomsize));
                        }
                    }
                }

                b"free" | b"skip" | b"wide" => {}

                b"meta" => {
                    atom_structure.insert(
                        k("version"),
                        Value::Int(be2int(&slice_bytes(atom_data, 0, Some(1)))),
                    );
                    atom_structure.insert(
                        k("flags_raw"),
                        Value::Int(be2int(&slice_bytes(atom_data, 1, Some(3)))),
                    );
                    let sub = self.quicktime_parse_container_atom(
                        g,
                        atom_data,
                        baseoffset + 8,
                        atom_hierarchy,
                        parse_all,
                    );
                    atom_structure.insert(k("subatoms"), sub);
                }

                b"keys" => {
                    atom_structure.insert(
                        k("version"),
                        Value::Int(be2int(&slice_bytes(atom_data, 0, Some(1)))),
                    );
                    atom_structure.insert(
                        k("flags_raw"),
                        Value::Int(be2int(&slice_bytes(atom_data, 1, Some(3)))),
                    );
                    let entry_count = be2int(&slice_bytes(atom_data, 4, Some(4)));
                    atom_structure.insert(k("entry_count"), Value::Int(entry_count));
                    let mut koff = 8usize;
                    let base_idx = arr_get(&g.info, "quicktime")
                        .and_then(|v| match v {
                            Value::Array(q) => q.get(&k("temp_meta_key_names")),
                            _ => None,
                        })
                        .and_then(|v| match v {
                            Value::Array(t) => Some(t.iter().count() as i64),
                            _ => None,
                        })
                        .unwrap_or(0);
                    let mut keys_arr = PhpArray::new();
                    for i in 1..=entry_count {
                        let ksz = be2int(&slice_bytes(atom_data, koff, Some(4)));
                        let kns = slice_bytes(atom_data, koff + 4, Some(4));
                        let kval =
                            slice_bytes(atom_data, koff + 8, Some((ksz - 8).max(0) as usize));
                        koff += ksz.max(0) as usize;
                        let mut ke = PhpArray::new();
                        ke.insert(k("key_size"), Value::Int(ksz));
                        ke.insert(k("key_namespace"), vb(&kns));
                        ke.insert(k("key_value"), vb(&kval));
                        keys_arr.insert(Key::Int(base_idx + i), Value::Array(ke));
                        let qt = arr_ensure_sub(&mut g.info, "quicktime");
                        arr_ensure_sub(qt, "temp_meta_key_names")
                            .insert(Key::Int(base_idx + i), vb(&kval));
                    }
                    if entry_count > 0 {
                        atom_structure.insert(k("keys"), Value::Array(keys_arr));
                    }
                }

                b"data" => {
                    let lang2 = slice_bytes(atom_data, 4, Some(2));
                    let lang3 = gmod::quicktime_language_lookup(&Value::Int(be2int(&slice_bytes(
                        atom_data,
                        6,
                        Some(2),
                    ))))
                    .unwrap_or_else(|_| vs("invalid"));
                    let raw_data = slice_bytes(atom_data, 8, None);
                    let key_name = arr_get(&g.info, "quicktime")
                        .and_then(|v| match v {
                            Value::Array(q) => q.get(&k("temp_meta_key_names")),
                            _ => None,
                        })
                        .and_then(|v| match v {
                            Value::Array(t) => t.get(&Key::Int(self.meta_data_key)).cloned(),
                            _ => None,
                        })
                        .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                        .unwrap_or_default();
                    self.meta_data_key += 1;

                    let val: Value = match key_name.as_str() {
                        "com.android.capture.fps"
                        | "com.apple.quicktime.live-photo.vitality-score" => be2float(&raw_data),
                        "com.apple.quicktime.camera.focal_length.35mm_equivalent"
                        | "com.apple.quicktime.live-photo.auto"
                        | "com.apple.quicktime.live-photo.vitality-scoring-version"
                        | "com.apple.quicktime.full-frame-rate-playback-intent" => {
                            Value::Int(be2int(&raw_data))
                        }
                        "com.apple.quicktime.location.accuracy.horizontal" => {
                            let f = std::str::from_utf8(&raw_data)
                                .ok()
                                .and_then(|s| s.parse::<f64>().ok())
                                .unwrap_or(0.0);
                            Value::Float(f)
                        }
                        _ => vb(&raw_data),
                    };

                    atom_structure.insert(k("lang2"), vb(&lang2));
                    atom_structure.insert(k("lang3"), lang3);
                    atom_structure.insert(k("data"), val.clone());
                    atom_structure.insert(k("key_name"), vs(&key_name));

                    if !key_name.is_empty() && !is_php_empty(&val) {
                        let clean_k = key_name
                            .replace("com.apple.quicktime.", "")
                            .replace("com.android.", "");
                        let qt = arr_ensure_sub(&mut g.info, "quicktime");
                        let comm = arr_ensure_sub(qt, "comments");
                        arr_push(arr_ensure_sub(comm, &clean_k), val);
                    }
                }

                b"pitm" | b"iloc" | b"iinf" | b"iref" | b"iprp" => {
                    g.handler_error(b"AVIF files not currently supported");
                    atom_structure.insert(k("data"), vb(atom_data));
                }

                b"tfdt" | b"tfhd" | b"mfhd" | b"trun" => {
                    g.handler_error(b"fragmented mp4 files not currently supported");
                    atom_structure.insert(k("data"), vb(atom_data));
                }

                _ => {
                    g.warning(
                        format!(
                            "Unknown QuickTime atom type: \"{}\" ({}), {atomsize} bytes at offset {baseoffset}",
                            sanitize_atom_name(atomname),
                            print_hex(atomname, true).trim()
                        )
                        .as_bytes(),
                    );
                    atom_structure.insert(k("data"), vb(atom_data));
                }
            }
        }

        atom_hierarchy.pop();
        Value::Array(atom_structure)
    }

    /// `getid3_quicktime::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        self.meta_data_key = 1;
        g.info.insert(k("fileformat"), vs("quicktime"));
        {
            let qt = arr_ensure_sub(&mut g.info, "quicktime");
            qt.insert(k("hinting"), Value::Bool(false));
            qt.insert(k("controller"), vs("standard"));
        }

        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        g.fseek(avoff, 0);

        let mut offset = 0i64;
        let mem_limit = arr_get(&g.info, "php_memory_limit").map_or(0, val_as_i64);
        let read_buf_sz: i64 = if mem_limit > 0 {
            (mem_limit as f64 / 4.0).round() as i64
        } else {
            g.option_fread_buffer_size * 1024
        };

        loop {
            let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
            if offset >= avend {
                break;
            }
            g.fseek(offset, 0);
            let hdr = g.fread(8);
            let mut ext_bytes = 0i64;
            let mut atomsize = be2int(&slice_bytes(&hdr, 0, Some(4)));
            let atomname = slice_bytes(&hdr, 4, Some(4));
            if atomsize == 1 {
                ext_bytes = 8;
                let ext = g.fread(8);
                atomsize = be2int(&ext);
            }

            if offset + atomsize > avend {
                let mut stub = PhpArray::new();
                stub.insert(k("name"), vb(&atomname));
                stub.insert(k("size"), Value::Int(atomsize));
                stub.insert(k("offset"), Value::Int(offset));
                arr_ensure_sub(&mut g.info, "quicktime").insert(kb(&atomname), Value::Array(stub));
                g.handler_error(
                    format!(
                        "Atom at offset {offset} claims to go beyond end-of-file (length: {atomsize} bytes)"
                    )
                    .as_bytes(),
                );
                return false;
            }
            if atomsize == 0 {
                let mut stub = PhpArray::new();
                stub.insert(k("name"), vb(&atomname));
                stub.insert(k("size"), Value::Int(atomsize));
                stub.insert(k("offset"), Value::Int(offset));
                arr_ensure_sub(&mut g.info, "quicktime").insert(kb(&atomname), Value::Array(stub));
                break;
            }

            let to_read = (atomsize - ext_bytes).min(read_buf_sz).max(0) as usize;
            let atom_data = g.fread(to_read);
            let mut hierarchy = Vec::new();
            let parsed_val = self.quicktime_parse_atom(
                g,
                &atomname,
                atomsize,
                &atom_data,
                offset,
                &mut hierarchy,
                self.parse_all_possible_atoms,
            );
            let mut parsed = match parsed_val {
                Value::Array(a) => a,
                _ => PhpArray::new(),
            };
            parsed.insert(k("name"), vb(&atomname));
            parsed.insert(k("size"), Value::Int(atomsize));
            parsed.insert(k("offset"), Value::Int(offset));
            if ext_bytes != 0 {
                parsed.insert(k("xsize_bytes"), Value::Int(ext_bytes));
            }
            let qt = arr_ensure_sub(&mut g.info, "quicktime");
            if atomname == b"uuid" {
                arr_push(arr_ensure_sub(qt, "uuid"), Value::Array(parsed));
            } else {
                qt.insert(kb(&atomname), Value::Array(parsed));
            }

            offset += atomsize;
        }

        if let Some(avend_tmp) = arr_get(&g.info, "avdataend_tmp").cloned()
            && !is_php_empty(&avend_tmp)
        {
            g.info.insert(k("avdataend"), avend_tmp);
            g.info.remove(&k("avdataend_tmp"));
        }

        // Chapters -> bookmarks
        let chapters_opt = arr_get(&g.info, "quicktime")
            .and_then(|v| match v {
                Value::Array(q) => q.get(&k("comments")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(c) => c.get(&k("chapters")).cloned(),
                _ => None,
            });
        if let Some(Value::Array(chaps)) = chapters_opt
            && chaps.iter().next().is_some()
        {
            let durations = self.quicktime_time_to_sample_table(&g.info);
            let ts_val = self.quicktime_bookmark_time_scale(&g.info);
            let ts_f = if is_php_empty(&ts_val) {
                0.0
            } else {
                val_as_f64(&ts_val)
            };
            let mut bookmarks = PhpArray::new();
            let mut prev_start = 0i64;
            let mut prev_dur = 0i64;
            for (i, (_, title)) in chaps.iter().enumerate() {
                let mut bm = PhpArray::new();
                bm.insert(k("title"), title.clone());
                if let Some(Value::Array(drow)) = durations.get(&Key::Int(i as i64)) {
                    let dur_s = drow.get(&k("sample_duration")).map_or(0, val_as_i64);
                    let start_s = if i > 0 { prev_start + prev_dur } else { 0 };
                    bm.insert(k("duration_sample"), Value::Int(dur_s));
                    bm.insert(k("start_sample"), Value::Int(start_s));
                    if ts_f != 0.0 {
                        bm.insert(k("duration_seconds"), php_div_val(dur_s as f64, ts_f));
                        bm.insert(k("start_seconds"), php_div_val(start_s as f64, ts_f));
                    }
                    prev_start = start_s;
                    prev_dur = dur_s;
                }
                bookmarks.insert(Key::Int(i as i64), Value::Array(bm));
            }
            arr_ensure_sub(&mut g.info, "quicktime")
                .insert(k("bookmarks"), Value::Array(bookmarks));
        }

        if let Some(Value::Array(qt)) = arr_get_mut(&mut g.info, "quicktime") {
            qt.remove(&k("temp_meta_key_names"));
        }

        // Bitrate and frame rate derivations
        let pt = arr_get(&g.info, "playtime_seconds").map_or(0.0, val_as_f64);
        if arr_get(&g.info, "bitrate").is_none() && pt != 0.0 {
            let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
            let avo = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
            g.info
                .insert(k("bitrate"), php_div_val(((avend - avo) * 8) as f64, pt));
        }
        let has_qt_video = arr_get(&g.info, "quicktime").is_some_and(|v| match v {
            Value::Array(q) => q.get(&k("video")).is_some(),
            _ => false,
        });
        let has_audio_br = arr_get(&g.info, "audio").is_some_and(|v| match v {
            Value::Array(a) => a.get(&k("bitrate")).is_some(),
            _ => false,
        });
        if let Some(br) = arr_get(&g.info, "bitrate").cloned()
            && !has_audio_br
            && !has_qt_video
        {
            arr_ensure_sub(&mut g.info, "audio").insert(k("bitrate"), br);
        }

        let has_video_fr = arr_get(&g.info, "video").is_some_and(|v| match v {
            Value::Array(vid) => vid.get(&k("frame_rate")).is_some(),
            _ => false,
        });
        if pt != 0.0 && !has_video_fr {
            let stts_fc = arr_get(&g.info, "quicktime").and_then(|v| match v {
                Value::Array(q) => q.get(&k("stts_framecount")).cloned(),
                _ => None,
            });
            if let Some(Value::Array(fcs)) = stts_fc {
                for (_, sc_v) in fcs.iter() {
                    let sps = val_as_f64(sc_v) / pt;
                    if sps <= 240.0 {
                        arr_ensure_sub(&mut g.info, "video")
                            .insert(k("frame_rate"), php_div_val(val_as_f64(sc_v), pt));
                        break;
                    }
                }
            }
        }

        let audio_df = arr_get(&g.info, "audio")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("dataformat")).map(Value::to_string_bytes),
                _ => None,
            })
            .unwrap_or_default();
        if audio_df == b"mp4" {
            g.info.insert(k("fileformat"), vs("mp4"));
            let has_vx = arr_get(&g.info, "video")
                .and_then(|v| match v {
                    Value::Array(vid) => vid.get(&k("resolution_x")),
                    _ => None,
                })
                .is_some_and(|v| !is_php_empty(v));
            if !has_vx {
                g.info.insert(k("mime_type"), vs("audio/mp4"));
                if let Some(Value::Array(vid)) = arr_get_mut(&mut g.info, "video") {
                    vid.remove(&k("dataformat"));
                }
            } else {
                g.info.insert(k("mime_type"), vs("video/mp4"));
            }
        }

        if !self.return_atom_data
            && let Some(Value::Array(qt)) = arr_get_mut(&mut g.info, "quicktime")
        {
            qt.remove(&k("moov"));
        }

        let has_qt_audio_nonempty = arr_get(&g.info, "quicktime").is_some_and(|v| match v {
            Value::Array(q) => q.get(&k("audio")).is_some_and(|x| !is_php_empty(x)),
            _ => false,
        });
        let has_qt_video_nonempty = arr_get(&g.info, "quicktime").is_some_and(|v| match v {
            Value::Array(q) => q.get(&k("video")).is_some_and(|x| !is_php_empty(x)),
            _ => false,
        });
        if arr_get(&g.info, "audio")
            .and_then(|v| match v {
                Value::Array(a) => a.get(&k("dataformat")),
                _ => None,
            })
            .is_none_or(is_php_empty)
            && has_qt_audio_nonempty
        {
            arr_ensure_sub(&mut g.info, "audio").insert(k("dataformat"), vs("quicktime"));
        }
        if arr_get(&g.info, "video")
            .and_then(|v| match v {
                Value::Array(vid) => vid.get(&k("dataformat")),
                _ => None,
            })
            .is_none_or(is_php_empty)
            && has_qt_video_nonempty
        {
            arr_ensure_sub(&mut g.info, "video").insert(k("dataformat"), vs("quicktime"));
        }

        let is_audio_mp4 =
            arr_get(&g.info, "mime_type").is_some_and(|v| v.to_string_bytes() == b"audio/mp4");
        if is_audio_mp4
            && let Some(Value::Array(vid)) = arr_get(&g.info, "video")
            && vid.get(&k("resolution_x")).is_none_or(is_php_empty)
            && vid.get(&k("resolution_y")).is_none_or(is_php_empty)
        {
            g.info.remove(&k("video"));
        }

        true
    }
}

// ============================================================================
// 2. `class getid3_matroska` (`wp-includes/ID3/module.audio-video.matroska.php`)
// ============================================================================

enum GetDataMode<'a> {
    None,
    All,
    Exclude(&'a [i64]),
}

#[derive(Debug)]
pub struct GetId3Matroska {
    pub hide_clusters: bool,
    pub parse_whole_file: bool,
    ebml_buffer: Vec<u8>,
    ebml_buffer_offset: i64,
    ebml_buffer_length: usize,
    current_offset: i64,
    unuseful_elements: Vec<i64>,
    scan_mode: i64,
}

impl Default for GetId3Matroska {
    fn default() -> Self {
        Self::new()
    }
}

impl GetId3Matroska {
    pub fn new() -> Self {
        Self {
            hide_clusters: true,
            parse_whole_file: false,
            ebml_buffer: Vec::new(),
            ebml_buffer_offset: 0,
            ebml_buffer_length: 0,
            current_offset: 0,
            unuseful_elements: vec![EBML_ID_CRC32, EBML_ID_VOID],
            scan_mode: MATROSKA_SCAN_HEADER,
        }
    }

    /// `getid3_matroska::EBML2Int( $EBMLstring )`
    pub fn ebml2_int(ebml_string: &[u8]) -> i64 {
        if ebml_string.is_empty() {
            return 0;
        }
        let mut buf = ebml_string.to_vec();
        let first = buf[0];
        if (0x80 & first) != 0 {
            buf[0] = first & 0x7F;
        } else if (0x40 & first) != 0 {
            buf[0] = first & 0x3F;
        } else if (0x20 & first) != 0 {
            buf[0] = first & 0x1F;
        } else if (0x10 & first) != 0 {
            buf[0] = first & 0x0F;
        } else if (0x08 & first) != 0 {
            buf[0] = first & 0x07;
        } else if (0x04 & first) != 0 {
            buf[0] = first & 0x03;
        } else if (0x02 & first) != 0 {
            buf[0] = first & 0x01;
        } else if (0x01 & first) != 0 {
            buf[0] = 0;
        }
        be2int(&buf)
    }

    /// `getid3_matroska::EBMLdate2unix( $EBMLdatestamp )`
    pub fn ebml_date2_unix(ebml_datestamp: i64) -> Value {
        let r = ((ebml_datestamp as f64) / 1_000_000_000.0 + 978_307_200.0).round();
        if r.is_finite() && r >= i64::MIN as f64 && r <= i64::MAX as f64 {
            Value::Int(r as i64)
        } else {
            Value::Float(r)
        }
    }

    /// `getid3_matroska::EBMLidName( $value )`
    pub fn ebml_id_name(value: i64) -> String {
        match ebml_id_name_static(value) {
            Some(s) => s.to_string(),
            None => format!("{value:x}"),
        }
    }

    /// `getid3_matroska::getDefaultStreamInfo( $streams )`
    pub fn get_default_stream_info(streams: &PhpArray) -> PhpArray {
        let mut chosen = PhpArray::new();
        let rev: Vec<&Value> = streams.iter().map(|(_, v)| v).collect();
        for v in rev.into_iter().rev() {
            if let Value::Array(s) = v {
                chosen = s.clone();
                if s.get(&k("default")).is_some_and(Value::to_bool) {
                    break;
                }
            }
        }
        chosen.remove(&k("default"));
        chosen.remove(&k("name"));
        chosen.insert(k("streams"), Value::Array(streams.clone()));
        chosen
    }

    /// `getid3_matroska::resetParserBuffer( $offset )`
    pub fn reset_parser_buffer(&mut self, offset: i64) {
        self.current_offset = offset;
        self.ebml_buffer.clear();
        self.ebml_buffer_offset = 0;
        self.ebml_buffer_length = 0;
    }

    /// `getid3_matroska::EnsureBufferHasEnoughData( $min_data = 1024 )`
    pub fn ensure_buffer_has_enough_data(&mut self, g: &mut GetId3, min_data: usize) -> bool {
        let rel = self.current_offset - self.ebml_buffer_offset;
        if rel >= (self.ebml_buffer_length as i64 - min_data as i64) {
            let read_bytes = min_data.max(g.fread_buffer_size().max(0) as usize);
            g.fseek(self.current_offset, 0);
            self.ebml_buffer_offset = self.current_offset;
            self.ebml_buffer = g.fread(read_bytes);
            self.ebml_buffer_length = self.ebml_buffer.len();
            if self.ebml_buffer_length == 0 && g.feof() {
                g.handler_error(
                    format!(
                        "EBML parser: ran out of file at offset {}",
                        self.current_offset
                    )
                    .as_bytes(),
                );
                return false;
            }
        }
        true
    }

    /// `getid3_matroska::readEBMLint()`
    pub fn read_ebml_int(&mut self) -> Result<i64, String> {
        let actual_offset = (self.current_offset - self.ebml_buffer_offset) as usize;
        let first = *self.ebml_buffer.get(actual_offset).ok_or_else(|| {
            format!(
                "invalid EBML integer (leading 0x00) at {}",
                self.current_offset
            )
        })?;
        let length = if (0x80 & first) != 0 {
            1
        } else if (0x40 & first) != 0 {
            2
        } else if (0x20 & first) != 0 {
            3
        } else if (0x10 & first) != 0 {
            4
        } else if (0x08 & first) != 0 {
            5
        } else if (0x04 & first) != 0 {
            6
        } else if (0x02 & first) != 0 {
            7
        } else if (0x01 & first) != 0 {
            8
        } else {
            return Err(format!(
                "invalid EBML integer (leading 0x00) at {}",
                self.current_offset
            ));
        };
        let slice = slice_bytes(&self.ebml_buffer, actual_offset, Some(length));
        let int_value = Self::ebml2_int(&slice);
        self.current_offset += length as i64;
        Ok(int_value)
    }

    /// `getid3_matroska::readEBMLelementData( $length, $check_buffer = false )`
    pub fn read_ebml_element_data(
        &mut self,
        g: &mut GetId3,
        length: usize,
        check_buffer: bool,
    ) -> Option<Vec<u8>> {
        if check_buffer && !self.ensure_buffer_has_enough_data(g, length) {
            return None;
        }
        let actual = (self.current_offset - self.ebml_buffer_offset) as usize;
        let data = slice_bytes(&self.ebml_buffer, actual, Some(length));
        self.current_offset += length as i64;
        Some(data)
    }

    /// `getid3_matroska::getEBMLelement( &$element, $parent_end, $get_data = false )`
    fn get_ebml_element(
        &mut self,
        g: &mut GetId3,
        parent_end: i64,
        mode: GetDataMode<'_>,
    ) -> Result<Option<PhpArray>, String> {
        if self.current_offset >= parent_end {
            return Ok(None);
        }
        if !self.ensure_buffer_has_enough_data(g, 1024) {
            self.current_offset = i64::MAX;
            return Ok(None);
        }
        let mut el = PhpArray::new();
        el.insert(k("offset"), Value::Int(self.current_offset));
        let id = self.read_ebml_int()?;
        let id_name = Self::ebml_id_name(id);
        let length = self.read_ebml_int()?;
        let end = self.current_offset + length;
        el.insert(k("id"), Value::Int(id));
        el.insert(k("id_name"), vs(&id_name));
        el.insert(k("length"), Value::Int(length));
        el.insert(k("end"), Value::Int(end));

        let dont_parse = self.unuseful_elements.contains(&id) || id_name == format!("{id:x}");
        let want_data = match mode {
            GetDataMode::None => false,
            GetDataMode::All => true,
            GetDataMode::Exclude(ex) => !ex.contains(&id),
        };
        if want_data && !dont_parse {
            let data = self
                .read_ebml_element_data(g, length.max(0) as usize, true)
                .unwrap_or_default();
            el.insert(k("data"), vb(&data));
        }
        Ok(Some(el))
    }

    /// `getid3_matroska::unhandledElement( $type, $line, $element )`
    pub fn unhandled_element(&mut self, g: &mut GetId3, kind: &str, line: u32, el: &PhpArray) {
        let id = el.get(&k("id")).map_or(0, val_as_i64);
        if !self.unuseful_elements.contains(&id) {
            let id_name = el
                .get(&k("id_name"))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            let len = el.get(&k("length")).map_or(0, val_as_i64);
            let off = el.get(&k("offset")).map_or(0, val_as_i64);
            g.warning(
                format!(
                    "Unhandled {kind} element [module.audio-video.matroska.php:{line}] ({id}::{id_name} [{len} bytes]) at {off}"
                )
                .as_bytes(),
            );
        }
        if el.get(&k("data")).is_none() {
            self.current_offset = el.get(&k("end")).map_or(self.current_offset, val_as_i64);
        }
    }

    /// `getid3_matroska::ExtractCommentsSimpleTag( $SimpleTagArray )`
    pub fn extract_comments_simple_tag(&self, g: &mut GetId3, simple_tag_array: &PhpArray) -> bool {
        if let Some(Value::Array(tags)) = simple_tag_array.get(&k("SimpleTag")) {
            for (_, v) in tags.iter() {
                if let Value::Array(st) = v {
                    if let (Some(tn), Some(ts)) = (st.get(&k("TagName")), st.get(&k("TagString")))
                        && !is_php_empty(tn)
                        && !is_php_empty(ts)
                    {
                        let key_low =
                            String::from_utf8_lossy(&tn.to_string_bytes()).to_ascii_lowercase();
                        let mkv = arr_ensure_sub(&mut g.info, "matroska");
                        let comm = arr_ensure_sub(mkv, "comments");
                        arr_push(arr_ensure_sub(comm, &key_low), ts.clone());
                    }
                    if st.get(&k("SimpleTag")).is_some_and(|x| !is_php_empty(x)) {
                        self.extract_comments_simple_tag(g, st);
                    }
                }
            }
        }
        true
    }

    /// `getid3_matroska::HandleEMBLSimpleTag( $parent_end )`
    pub fn handle_embl_simple_tag(
        &mut self,
        g: &mut GetId3,
        parent_end: i64,
    ) -> Result<PhpArray, String> {
        let mut entry = PhpArray::new();
        while let Some(el) =
            self.get_ebml_element(g, parent_end, GetDataMode::Exclude(&[EBML_ID_SIMPLETAG]))?
        {
            let id = el.get(&k("id")).map_or(0, val_as_i64);
            let id_name = el
                .get(&k("id_name"))
                .map(|v| String::from_utf8_lossy(&v.to_string_bytes()).into_owned())
                .unwrap_or_default();
            let end = el.get(&k("end")).map_or(0, val_as_i64);
            let data = el
                .get(&k("data"))
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            match id {
                EBML_ID_TAGNAME | EBML_ID_TAGLANGUAGE | EBML_ID_TAGSTRING | EBML_ID_TAGBINARY => {
                    entry.insert(k(&id_name), vb(&data));
                }
                EBML_ID_SIMPLETAG => {
                    let child = self.handle_embl_simple_tag(g, end)?;
                    arr_push(arr_ensure_sub(&mut entry, &id_name), Value::Array(child));
                }
                EBML_ID_TAGDEFAULT => {
                    entry.insert(k(&id_name), Value::Bool(be2int(&data) != 0));
                }
                _ => self.unhandled_element(g, "tag.simpletag", 1502, &el),
            }
        }
        Ok(entry)
    }

    /// `getid3_matroska::HandleEMBLClusterBlock( $element, $block_type, &$info )`
    pub fn handle_embl_cluster_block(
        &mut self,
        g: &mut GetId3,
        element: &PhpArray,
        block_type: i64,
    ) -> Result<PhpArray, String> {
        let mut bd = PhpArray::new();
        let tracknumber = self.read_ebml_int()?;
        let tc_bytes = self.read_ebml_element_data(g, 2, false).unwrap_or_default();
        let timecode = be2int_signed(&tc_bytes);
        let fl_bytes = self.read_ebml_element_data(g, 1, false).unwrap_or_default();
        let flags_raw = be2int(&fl_bytes);

        bd.insert(k("tracknumber"), Value::Int(tracknumber));
        bd.insert(k("timecode"), Value::Int(timecode));
        bd.insert(k("flags_raw"), Value::Int(flags_raw));

        let mut flags = PhpArray::new();
        if block_type == EBML_ID_CLUSTERSIMPLEBLOCK {
            flags.insert(k("keyframe"), Value::Int((flags_raw & 0x80) >> 7));
        }
        flags.insert(k("invisible"), Value::Bool(((flags_raw & 0x08) >> 3) != 0));
        let lacing = (flags_raw & 0x06) >> 1;
        flags.insert(k("lacing"), Value::Int(lacing));
        if block_type == EBML_ID_CLUSTERSIMPLEBLOCK {
            flags.insert(k("discardable"), Value::Int(flags_raw & 0x01));
        }
        flags.insert(
            k("lacing_type"),
            gmod::mkv_block_lacing_type(&Value::Int(lacing)).unwrap_or(Value::Null),
        );
        bd.insert(k("flags"), Value::Array(flags));

        let el_end = element.get(&k("end")).map_or(0, val_as_i64);
        if lacing > 0 {
            let lf_b = self.read_ebml_element_data(g, 1, false).unwrap_or_default();
            let lace_frames = be2int(&lf_b) + 1;
            bd.insert(k("lace_frames"), Value::Int(lace_frames));
            if lacing != 0x02 {
                let mut sizes = PhpArray::new();
                let mut sum_sz = 0i64;
                for i in 1..lace_frames {
                    if lacing == 0x03 {
                        let s = self.read_ebml_int()?;
                        sizes.insert(Key::Int(i), Value::Int(s));
                        sum_sz += s;
                    } else {
                        let mut sz = 0i64;
                        loop {
                            let sb = self.read_ebml_element_data(g, 1, false).unwrap_or_default();
                            let b = be2int(&sb);
                            sz += b;
                            if b != 255 {
                                break;
                            }
                        }
                        sizes.insert(Key::Int(i), Value::Int(sz));
                        sum_sz += sz;
                    }
                }
                if lacing == 0x01 {
                    arr_push(
                        &mut sizes,
                        Value::Int(el_end - self.current_offset - sum_sz),
                    );
                }
                bd.insert(k("lace_frames_size"), Value::Array(sizes));
            }
        }

        let has_tdo = arr_get(&g.info, "matroska")
            .and_then(|v| match v {
                Value::Array(m) => m.get(&k("track_data_offsets")),
                _ => None,
            })
            .is_some_and(|v| match v {
                Value::Array(t) => t.get(&Key::Int(tracknumber)).is_some(),
                _ => false,
            });
        if !has_tdo {
            let mut tdo = PhpArray::new();
            tdo.insert(k("offset"), Value::Int(self.current_offset));
            tdo.insert(k("length"), Value::Int(el_end - self.current_offset));
            let mkv = arr_ensure_sub(&mut g.info, "matroska");
            arr_ensure_sub(mkv, "track_data_offsets")
                .insert(Key::Int(tracknumber), Value::Array(tdo));
        }

        self.current_offset = el_end;
        Ok(bd)
    }

    /// `getid3_matroska::playtimeFromMetadata( &$info )`
    pub fn playtime_from_metadata(&self, g: &mut GetId3) -> Option<Value> {
        let info_arr = arr_get(&g.info, "matroska").and_then(|v| match v {
            Value::Array(m) => m.get(&k("info")).cloned(),
            _ => None,
        })?;
        let Value::Array(infos) = info_arr else {
            return None;
        };
        for (_, item) in infos.iter() {
            if let Value::Array(ia) = item
                && let Some(dur) = ia.get(&k("Duration"))
            {
                let tscale = ia
                    .get(&k("TimecodeScale"))
                    .map_or(MATROSKA_DEFAULT_TIMECODESCALE as f64, val_as_f64);
                let pt = php_div_val(val_as_f64(dur) * (tscale / 1_000_000_000.0), 1.0);
                g.info.insert(k("playtime_seconds"), pt.clone());
                return Some(pt);
            }
        }
        None
    }

    /// `getid3_matroska::getTimecodeScale( &$info )`
    pub fn get_timecode_scale(&self, g: &GetId3) -> i64 {
        if let Some(Value::Array(mkv)) = arr_get(&g.info, "matroska")
            && let Some(Value::Array(infos)) = mkv.get(&k("info"))
        {
            for (_, item) in infos.iter() {
                if let Value::Array(ia) = item
                    && let Some(ts) = ia.get(&k("TimecodeScale"))
                {
                    return val_as_i64(ts);
                }
            }
        }
        MATROSKA_DEFAULT_TIMECODESCALE
    }

    /// `getid3_matroska::calculatePlaytimeFromClusters( &$info )`
    pub fn calculate_playtime_from_clusters(&self, g: &mut GetId3) {
        let mut min_tc: Option<i64> = None;
        let mut max_tc: Option<i64> = None;
        if let Some(Value::Array(mkv)) = arr_get(&g.info, "matroska")
            && let Some(Value::Array(clusters)) = mkv.get(&k("cluster"))
        {
            for (_, c) in clusters.iter() {
                if let Value::Array(ca) = c
                    && let Some(tc_v) = ca.get(&k("ClusterTimecode"))
                {
                    let tc = val_as_i64(tc_v);
                    min_tc = Some(min_tc.map_or(tc, |m| m.min(tc)));
                    max_tc = Some(max_tc.map_or(tc, |m| m.max(tc)));
                }
            }
        }
        if let (Some(mn), Some(mx)) = (min_tc, max_tc)
            && mx > mn
        {
            let tscale = self.get_timecode_scale(g) as f64;
            let pt = php_div_val((mx - mn) as f64 * (tscale / 1_000_000_000.0), 1.0);
            g.info.insert(k("playtime_seconds"), pt);
        }
    }

    /// `getid3_matroska::scanStartEndForClusters( &$info )`
    pub fn scan_start_end_for_clusters(&mut self, g: &mut GetId3) {
        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        self.reset_parser_buffer(avoff);
        self.scan_mode = MATROSKA_SCAN_FIRST_CLUSTER;
        if let Err(e) = self.parse_ebml(g) {
            g.handler_error(format!("EBML parser (start of file): {e}").as_bytes());
        }

        let has_clusters = arr_get(&g.info, "matroska")
            .and_then(|v| match v {
                Value::Array(m) => m.get(&k("cluster")),
                _ => None,
            })
            .is_some_and(|v| !is_php_empty(v));
        if has_clusters {
            let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
            self.reset_parser_buffer((avend - 1024 * 1024).max(0));
            self.scan_mode = MATROSKA_SCAN_LAST_CLUSTER;
            if let Err(e) = self.parse_ebml(g) {
                g.handler_error(format!("EBML parser (end of file): {e}").as_bytes());
            }
        }
        self.scan_mode = MATROSKA_SCAN_HEADER;
    }

    /// `getid3_matroska::parseEBML( &$info )`
    pub fn parse_ebml(&mut self, g: &mut GetId3) -> Result<(), String> {
        let avoff = arr_get(&g.info, "avdataoffset").map_or(0, val_as_i64);
        let avend = arr_get(&g.info, "avdataend").map_or(0, val_as_i64);
        self.current_offset = avoff;

        while let Some(top) = self.get_ebml_element(g, avend, GetDataMode::None)? {
            let top_id = top.get(&k("id")).map_or(0, val_as_i64);
            let top_off = top.get(&k("offset")).map_or(0, val_as_i64);
            let top_len = top.get(&k("length")).map_or(0, val_as_i64);
            let top_end = top.get(&k("end")).map_or(0, val_as_i64);

            match top_id {
                EBML_ID_EBML => {
                    {
                        let mkv = arr_ensure_sub(&mut g.info, "matroska");
                        let hdr = arr_ensure_sub(mkv, "header");
                        hdr.insert(k("offset"), Value::Int(top_off));
                        hdr.insert(k("length"), Value::Int(top_len));
                    }
                    while let Some(mut el) = self.get_ebml_element(g, top_end, GetDataMode::All)? {
                        let eid = el.get(&k("id")).map_or(0, val_as_i64);
                        let raw = el
                            .get(&k("data"))
                            .map(Value::to_string_bytes)
                            .unwrap_or_default();
                        match eid {
                            EBML_ID_EBMLVERSION
                            | EBML_ID_EBMLREADVERSION
                            | EBML_ID_EBMLMAXIDLENGTH
                            | EBML_ID_EBMLMAXSIZELENGTH
                            | EBML_ID_DOCTYPEVERSION
                            | EBML_ID_DOCTYPEREADVERSION => {
                                el.insert(k("data"), Value::Int(be2int(&raw)));
                            }
                            EBML_ID_DOCTYPE => {
                                let dt = trim_null_bytes(&raw);
                                el.insert(k("data"), vb(&dt));
                                arr_ensure_sub(&mut g.info, "matroska")
                                    .insert(k("doctype"), vb(&dt));
                                g.info.insert(k("fileformat"), vb(&dt));
                            }
                            _ => self.unhandled_element(g, "header", 609, &el),
                        }
                        el.remove(&k("offset"));
                        el.remove(&k("end"));
                        let mkv = arr_ensure_sub(&mut g.info, "matroska");
                        let hdr = arr_ensure_sub(mkv, "header");
                        arr_push(arr_ensure_sub(hdr, "elements"), Value::Array(el));
                    }
                }

                EBML_ID_SEGMENT => {
                    {
                        let mkv = arr_ensure_sub(&mut g.info, "matroska");
                        let seg = arr_ensure_sub(mkv, "segment");
                        let mut s0 = PhpArray::new();
                        s0.insert(k("offset"), Value::Int(top_off));
                        s0.insert(k("length"), Value::Int(top_len));
                        seg.insert(Key::Int(0), Value::Array(s0));
                    }
                    while let Some(el) = self.get_ebml_element(g, top_end, GetDataMode::None)? {
                        let eid = el.get(&k("id")).map_or(0, val_as_i64);
                        let e_off = el.get(&k("offset")).map_or(0, val_as_i64);
                        let e_end = el.get(&k("end")).map_or(0, val_as_i64);
                        if eid != EBML_ID_CLUSTER || !self.hide_clusters {
                            let mkv = arr_ensure_sub(&mut g.info, "matroska");
                            arr_push(arr_ensure_sub(mkv, "segments"), Value::Array(el.clone()));
                        }

                        match eid {
                            EBML_ID_SEEKHEAD => {
                                while let Some(mut se) =
                                    self.get_ebml_element(g, e_end, GetDataMode::None)?
                                {
                                    let sid = se.get(&k("id")).map_or(0, val_as_i64);
                                    let send = se.get(&k("end")).map_or(0, val_as_i64);
                                    let soff = se.get(&k("offset")).map_or(0, val_as_i64);
                                    if sid == EBML_ID_SEEK {
                                        while let Some(sse) =
                                            self.get_ebml_element(g, send, GetDataMode::All)?
                                        {
                                            let ssid = sse.get(&k("id")).map_or(0, val_as_i64);
                                            let raw = sse
                                                .get(&k("data"))
                                                .map(Value::to_string_bytes)
                                                .unwrap_or_default();
                                            match ssid {
                                                EBML_ID_SEEKID => {
                                                    let tid = Self::ebml2_int(&raw);
                                                    se.insert(k("target_id"), Value::Int(tid));
                                                    se.insert(
                                                        k("target_name"),
                                                        vs(&Self::ebml_id_name(tid)),
                                                    );
                                                }
                                                EBML_ID_SEEKPOSITION => {
                                                    se.insert(
                                                        k("target_offset"),
                                                        Value::Int(e_off + be2int(&raw)),
                                                    );
                                                }
                                                _ => self.unhandled_element(
                                                    g,
                                                    "seekhead.seek",
                                                    648,
                                                    &sse,
                                                ),
                                            }
                                        }
                                        if let Some(tid_v) = se.get(&k("target_id")) {
                                            let tid = val_as_i64(tid_v);
                                            if tid != EBML_ID_CLUSTER || !self.hide_clusters {
                                                let mkv = arr_ensure_sub(&mut g.info, "matroska");
                                                arr_push(
                                                    arr_ensure_sub(mkv, "seek"),
                                                    Value::Array(se),
                                                );
                                            }
                                        } else {
                                            g.warning(
                                                format!(
                                                    "seek_entry[target_id] unexpectedly not set at {soff}"
                                                )
                                                .as_bytes(),
                                            );
                                        }
                                    } else {
                                        self.unhandled_element(g, "seekhead", 659, &se);
                                    }
                                }
                            }

                            EBML_ID_TRACKS => {
                                arr_ensure_sub(&mut g.info, "matroska")
                                    .insert(k("tracks"), Value::Array(el.clone()));
                                while let Some(mut te) =
                                    self.get_ebml_element(g, e_end, GetDataMode::None)?
                                {
                                    let tid = te.get(&k("id")).map_or(0, val_as_i64);
                                    let tend = te.get(&k("end")).map_or(0, val_as_i64);
                                    if tid == EBML_ID_TRACKENTRY {
                                        while let Some(sub) = self.get_ebml_element(
                                            g,
                                            tend,
                                            GetDataMode::Exclude(&[
                                                EBML_ID_VIDEO,
                                                EBML_ID_AUDIO,
                                                EBML_ID_CONTENTENCODINGS,
                                                EBML_ID_CODECPRIVATE,
                                            ]),
                                        )? {
                                            let sid = sub.get(&k("id")).map_or(0, val_as_i64);
                                            let sname = sub
                                                .get(&k("id_name"))
                                                .map(|v| {
                                                    String::from_utf8_lossy(&v.to_string_bytes())
                                                        .into_owned()
                                                })
                                                .unwrap_or_default();
                                            let send = sub.get(&k("end")).map_or(0, val_as_i64);
                                            let slen = sub.get(&k("length")).map_or(0, val_as_i64);
                                            let raw = sub
                                                .get(&k("data"))
                                                .map(Value::to_string_bytes)
                                                .unwrap_or_default();

                                            match sid {
                                                EBML_ID_TRACKUID => {
                                                    te.insert(
                                                        k(&sname),
                                                        vs(&print_hex(&raw, false)),
                                                    );
                                                }
                                                EBML_ID_TRACKNUMBER
                                                | EBML_ID_TRACKTYPE
                                                | EBML_ID_MINCACHE
                                                | EBML_ID_MAXCACHE
                                                | EBML_ID_MAXBLOCKADDITIONID
                                                | EBML_ID_DEFAULTDURATION => {
                                                    te.insert(k(&sname), Value::Int(be2int(&raw)));
                                                }
                                                EBML_ID_TRACKTIMECODESCALE => {
                                                    te.insert(k(&sname), be2float(&raw));
                                                }
                                                EBML_ID_CODECID | EBML_ID_LANGUAGE
                                                | EBML_ID_NAME | EBML_ID_CODECNAME => {
                                                    te.insert(
                                                        k(&sname),
                                                        vb(&trim_null_bytes(&raw)),
                                                    );
                                                }
                                                EBML_ID_CODECPRIVATE => {
                                                    let cpriv = self
                                                        .read_ebml_element_data(
                                                            g,
                                                            slen.max(0) as usize,
                                                            true,
                                                        )
                                                        .unwrap_or_default();
                                                    te.insert(k(&sname), vb(&cpriv));
                                                }
                                                EBML_ID_FLAGENABLED
                                                | EBML_ID_FLAGDEFAULT
                                                | EBML_ID_FLAGFORCED
                                                | EBML_ID_FLAGLACING
                                                | EBML_ID_CODECDECODEALL => {
                                                    te.insert(
                                                        k(&sname),
                                                        Value::Bool(be2int(&raw) != 0),
                                                    );
                                                }
                                                EBML_ID_VIDEO => {
                                                    while let Some(ss) = self.get_ebml_element(
                                                        g,
                                                        send,
                                                        GetDataMode::All,
                                                    )? {
                                                        let ssid =
                                                            ss.get(&k("id")).map_or(0, val_as_i64);
                                                        let ssname = ss
                                                            .get(&k("id_name"))
                                                            .map(|v| {
                                                                String::from_utf8_lossy(
                                                                    &v.to_string_bytes(),
                                                                )
                                                                .into_owned()
                                                            })
                                                            .unwrap_or_default();
                                                        let sraw = ss
                                                            .get(&k("data"))
                                                            .map(Value::to_string_bytes)
                                                            .unwrap_or_default();
                                                        match ssid {
                                                            EBML_ID_PIXELWIDTH
                                                            | EBML_ID_PIXELHEIGHT
                                                            | EBML_ID_PIXELCROPBOTTOM
                                                            | EBML_ID_PIXELCROPTOP
                                                            | EBML_ID_PIXELCROPLEFT
                                                            | EBML_ID_PIXELCROPRIGHT
                                                            | EBML_ID_DISPLAYWIDTH
                                                            | EBML_ID_DISPLAYHEIGHT
                                                            | EBML_ID_DISPLAYUNIT
                                                            | EBML_ID_ASPECTRATIOTYPE
                                                            | EBML_ID_STEREOMODE
                                                            | EBML_ID_OLDSTEREOMODE => {
                                                                te.insert(
                                                                    k(&ssname),
                                                                    Value::Int(be2int(&sraw)),
                                                                );
                                                            }
                                                            EBML_ID_FLAGINTERLACED => {
                                                                te.insert(
                                                                    k(&ssname),
                                                                    Value::Bool(be2int(&sraw) != 0),
                                                                );
                                                            }
                                                            EBML_ID_GAMMAVALUE => {
                                                                te.insert(
                                                                    k(&ssname),
                                                                    be2float(&sraw),
                                                                );
                                                            }
                                                            EBML_ID_COLOURSPACE => {
                                                                te.insert(
                                                                    k(&ssname),
                                                                    vb(&trim_null_bytes(&sraw)),
                                                                );
                                                            }
                                                            _ => self.unhandled_element(
                                                                g,
                                                                "track.video",
                                                                746,
                                                                &ss,
                                                            ),
                                                        }
                                                    }
                                                }
                                                EBML_ID_AUDIO => {
                                                    while let Some(ss) = self.get_ebml_element(
                                                        g,
                                                        send,
                                                        GetDataMode::All,
                                                    )? {
                                                        let ssid =
                                                            ss.get(&k("id")).map_or(0, val_as_i64);
                                                        let ssname = ss
                                                            .get(&k("id_name"))
                                                            .map(|v| {
                                                                String::from_utf8_lossy(
                                                                    &v.to_string_bytes(),
                                                                )
                                                                .into_owned()
                                                            })
                                                            .unwrap_or_default();
                                                        let sraw = ss
                                                            .get(&k("data"))
                                                            .map(Value::to_string_bytes)
                                                            .unwrap_or_default();
                                                        match ssid {
                                                            EBML_ID_CHANNELS | EBML_ID_BITDEPTH => {
                                                                te.insert(
                                                                    k(&ssname),
                                                                    Value::Int(be2int(&sraw)),
                                                                );
                                                            }
                                                            EBML_ID_SAMPLINGFREQUENCY
                                                            | EBML_ID_OUTPUTSAMPLINGFREQUENCY => {
                                                                te.insert(
                                                                    k(&ssname),
                                                                    be2float(&sraw),
                                                                );
                                                            }
                                                            EBML_ID_CHANNELPOSITIONS => {
                                                                te.insert(
                                                                    k(&ssname),
                                                                    vb(&trim_null_bytes(&sraw)),
                                                                );
                                                            }
                                                            _ => self.unhandled_element(
                                                                g,
                                                                "track.audio",
                                                                775,
                                                                &ss,
                                                            ),
                                                        }
                                                    }
                                                }
                                                _ => self.unhandled_element(g, "track", 844, &sub),
                                            }
                                        }
                                        let mkv = arr_ensure_sub(&mut g.info, "matroska");
                                        let tr = arr_ensure_sub(mkv, "tracks");
                                        arr_push(arr_ensure_sub(tr, "tracks"), Value::Array(te));
                                    } else {
                                        self.unhandled_element(g, "tracks", 854, &te);
                                    }
                                }
                            }

                            EBML_ID_INFO => {
                                let mut ie = PhpArray::new();
                                while let Some(sub) =
                                    self.get_ebml_element(g, e_end, GetDataMode::All)?
                                {
                                    let sid = sub.get(&k("id")).map_or(0, val_as_i64);
                                    let sname = sub
                                        .get(&k("id_name"))
                                        .map(|v| {
                                            String::from_utf8_lossy(&v.to_string_bytes())
                                                .into_owned()
                                        })
                                        .unwrap_or_default();
                                    let raw = sub
                                        .get(&k("data"))
                                        .map(Value::to_string_bytes)
                                        .unwrap_or_default();
                                    match sid {
                                        EBML_ID_TIMECODESCALE => {
                                            ie.insert(k(&sname), Value::Int(be2int(&raw)));
                                        }
                                        EBML_ID_DURATION => {
                                            ie.insert(k(&sname), be2float(&raw));
                                        }
                                        EBML_ID_DATEUTC => {
                                            let d = be2int(&raw);
                                            ie.insert(k(&sname), Value::Int(d));
                                            ie.insert(
                                                k(&format!("{sname}_unix")),
                                                Self::ebml_date2_unix(d),
                                            );
                                        }
                                        EBML_ID_SEGMENTUID | EBML_ID_PREVUID | EBML_ID_NEXTUID => {
                                            ie.insert(k(&sname), vb(&trim_null_bytes(&raw)));
                                        }
                                        EBML_ID_SEGMENTFAMILY => {
                                            arr_push(
                                                arr_ensure_sub(&mut ie, &sname),
                                                vb(&trim_null_bytes(&raw)),
                                            );
                                        }
                                        EBML_ID_SEGMENTFILENAME
                                        | EBML_ID_PREVFILENAME
                                        | EBML_ID_NEXTFILENAME
                                        | EBML_ID_TITLE
                                        | EBML_ID_MUXINGAPP
                                        | EBML_ID_WRITINGAPP => {
                                            let trimmed = trim_null_bytes(&raw);
                                            ie.insert(k(&sname), vb(&trimmed));
                                            let mkv = arr_ensure_sub(&mut g.info, "matroska");
                                            let comm = arr_ensure_sub(mkv, "comments");
                                            arr_push(
                                                arr_ensure_sub(comm, &sname.to_ascii_lowercase()),
                                                vb(&trimmed),
                                            );
                                        }
                                        _ => self.unhandled_element(g, "info", 914, &sub),
                                    }
                                }
                                let mkv = arr_ensure_sub(&mut g.info, "matroska");
                                arr_push(arr_ensure_sub(mkv, "info"), Value::Array(ie));
                            }

                            EBML_ID_TAGS => {
                                let mut tags_entry = PhpArray::new();
                                while let Some(sub) =
                                    self.get_ebml_element(g, e_end, GetDataMode::None)?
                                {
                                    let sid = sub.get(&k("id")).map_or(0, val_as_i64);
                                    let send = sub.get(&k("end")).map_or(0, val_as_i64);
                                    if sid == EBML_ID_TAG {
                                        let mut tag_entry = PhpArray::new();
                                        while let Some(ss) =
                                            self.get_ebml_element(g, send, GetDataMode::None)?
                                        {
                                            let ssid = ss.get(&k("id")).map_or(0, val_as_i64);
                                            let ssend = ss.get(&k("end")).map_or(0, val_as_i64);
                                            let ssname = ss
                                                .get(&k("id_name"))
                                                .map(|v| {
                                                    String::from_utf8_lossy(&v.to_string_bytes())
                                                        .into_owned()
                                                })
                                                .unwrap_or_default();
                                            match ssid {
                                                EBML_ID_TARGETS => {
                                                    let mut targets = PhpArray::new();
                                                    while let Some(sss) = self.get_ebml_element(
                                                        g,
                                                        ssend,
                                                        GetDataMode::All,
                                                    )? {
                                                        let sssid =
                                                            sss.get(&k("id")).map_or(0, val_as_i64);
                                                        let sssname = sss
                                                            .get(&k("id_name"))
                                                            .map(|v| {
                                                                String::from_utf8_lossy(
                                                                    &v.to_string_bytes(),
                                                                )
                                                                .into_owned()
                                                            })
                                                            .unwrap_or_default();
                                                        let sraw = sss
                                                            .get(&k("data"))
                                                            .map(Value::to_string_bytes)
                                                            .unwrap_or_default();
                                                        match sssid {
                                                            EBML_ID_TARGETTYPEVALUE => {
                                                                let v = be2int(&sraw);
                                                                targets.insert(
                                                                    k(&sssname),
                                                                    Value::Int(v),
                                                                );
                                                                let tt =
                                                                    gmod::mkv_target_type_value(
                                                                        &Value::Int(v),
                                                                    )
                                                                    .unwrap_or(Value::Int(v));
                                                                targets.insert(
                                                                    k("targettypevalue_long"),
                                                                    tt,
                                                                );
                                                            }
                                                            EBML_ID_TARGETTYPE => {
                                                                targets
                                                                    .insert(k(&sssname), vb(&sraw));
                                                            }
                                                            EBML_ID_TAGTRACKUID
                                                            | EBML_ID_TAGEDITIONUID
                                                            | EBML_ID_TAGCHAPTERUID
                                                            | EBML_ID_TAGATTACHMENTUID => {
                                                                arr_push(
                                                                    arr_ensure_sub(
                                                                        &mut targets,
                                                                        &sssname,
                                                                    ),
                                                                    vs(&print_hex(&sraw, false)),
                                                                );
                                                            }
                                                            _ => self.unhandled_element(
                                                                g,
                                                                "tags.tag.targets",
                                                                1033,
                                                                &sss,
                                                            ),
                                                        }
                                                    }
                                                    tag_entry
                                                        .insert(k(&ssname), Value::Array(targets));
                                                }
                                                EBML_ID_SIMPLETAG => {
                                                    let st =
                                                        self.handle_embl_simple_tag(g, ssend)?;
                                                    arr_push(
                                                        arr_ensure_sub(&mut tag_entry, &ssname),
                                                        Value::Array(st),
                                                    );
                                                }
                                                _ => {
                                                    self.unhandled_element(g, "tags.tag", 1045, &ss)
                                                }
                                            }
                                        }
                                        arr_push(&mut tags_entry, Value::Array(tag_entry));
                                    } else {
                                        self.unhandled_element(g, "tags", 1053, &sub);
                                    }
                                }
                                arr_ensure_sub(&mut g.info, "matroska")
                                    .insert(k("tags"), Value::Array(tags_entry));
                            }

                            EBML_ID_CLUSTER => {
                                let mut ce = PhpArray::new();
                                while let Some(sub) = self.get_ebml_element(
                                    g,
                                    e_end,
                                    GetDataMode::Exclude(&[
                                        EBML_ID_CLUSTERSILENTTRACKS,
                                        EBML_ID_CLUSTERBLOCKGROUP,
                                        EBML_ID_CLUSTERSIMPLEBLOCK,
                                    ]),
                                )? {
                                    let sid = sub.get(&k("id")).map_or(0, val_as_i64);
                                    let send = sub.get(&k("end")).map_or(0, val_as_i64);
                                    let sname = sub
                                        .get(&k("id_name"))
                                        .map(|v| {
                                            String::from_utf8_lossy(&v.to_string_bytes())
                                                .into_owned()
                                        })
                                        .unwrap_or_default();
                                    let raw = sub
                                        .get(&k("data"))
                                        .map(Value::to_string_bytes)
                                        .unwrap_or_default();
                                    match sid {
                                        EBML_ID_CLUSTERTIMECODE
                                        | EBML_ID_CLUSTERPOSITION
                                        | EBML_ID_CLUSTERPREVSIZE => {
                                            ce.insert(k(&sname), Value::Int(be2int(&raw)));
                                        }
                                        EBML_ID_CLUSTERSIMPLEBLOCK => {
                                            let bd = self.handle_embl_cluster_block(
                                                g,
                                                &sub,
                                                EBML_ID_CLUSTERSIMPLEBLOCK,
                                            )?;
                                            arr_push(
                                                arr_ensure_sub(&mut ce, &sname),
                                                Value::Array(bd),
                                            );
                                        }
                                        EBML_ID_CLUSTERBLOCKGROUP => {
                                            let mut cbg = PhpArray::new();
                                            cbg.insert(
                                                k("offset"),
                                                Value::Int(self.current_offset),
                                            );
                                            while let Some(ss) = self.get_ebml_element(
                                                g,
                                                send,
                                                GetDataMode::Exclude(&[EBML_ID_CLUSTERBLOCK]),
                                            )? {
                                                let ssid = ss.get(&k("id")).map_or(0, val_as_i64);
                                                let ssname = ss
                                                    .get(&k("id_name"))
                                                    .map(|v| {
                                                        String::from_utf8_lossy(
                                                            &v.to_string_bytes(),
                                                        )
                                                        .into_owned()
                                                    })
                                                    .unwrap_or_default();
                                                let sraw = ss
                                                    .get(&k("data"))
                                                    .map(Value::to_string_bytes)
                                                    .unwrap_or_default();
                                                match ssid {
                                                    EBML_ID_CLUSTERBLOCK => {
                                                        let bd = self.handle_embl_cluster_block(
                                                            g,
                                                            &ss,
                                                            EBML_ID_CLUSTERBLOCK,
                                                        )?;
                                                        cbg.insert(k(&ssname), Value::Array(bd));
                                                    }
                                                    EBML_ID_CLUSTERREFERENCEPRIORITY
                                                    | EBML_ID_CLUSTERBLOCKDURATION => {
                                                        cbg.insert(
                                                            k(&ssname),
                                                            Value::Int(be2int(&sraw)),
                                                        );
                                                    }
                                                    EBML_ID_CLUSTERREFERENCEBLOCK => {
                                                        arr_push(
                                                            arr_ensure_sub(&mut cbg, &ssname),
                                                            Value::Int(be2int_signed(&sraw)),
                                                        );
                                                    }
                                                    EBML_ID_CLUSTERCODECSTATE => {
                                                        cbg.insert(
                                                            k(&ssname),
                                                            vb(&trim_null_bytes(&sraw)),
                                                        );
                                                    }
                                                    _ => self.unhandled_element(
                                                        g,
                                                        "clusters.blockgroup",
                                                        1270,
                                                        &ss,
                                                    ),
                                                }
                                            }
                                            arr_push(
                                                arr_ensure_sub(&mut ce, &sname),
                                                Value::Array(cbg),
                                            );
                                        }
                                        _ => self.unhandled_element(g, "cluster", 1281, &sub),
                                    }
                                    self.current_offset = send;
                                }
                                if !self.hide_clusters || self.playtime_from_metadata(g).is_none() {
                                    let mkv = arr_ensure_sub(&mut g.info, "matroska");
                                    arr_push(arr_ensure_sub(mkv, "cluster"), Value::Array(ce));
                                }
                                if self.scan_mode == MATROSKA_SCAN_FIRST_CLUSTER {
                                    return Ok(());
                                }
                                if self.scan_mode == MATROSKA_SCAN_HEADER {
                                    let has_info = arr_get(&g.info, "matroska")
                                        .and_then(|v| match v {
                                            Value::Array(m) => m.get(&k("info")),
                                            _ => None,
                                        })
                                        .is_some_and(|v| matches!(v, Value::Array(_)));
                                    let tracks_len = arr_get(&g.info, "matroska")
                                        .and_then(|v| match v {
                                            Value::Array(m) => m.get(&k("tracks")),
                                            _ => None,
                                        })
                                        .and_then(|v| match v {
                                            Value::Array(t) => t.get(&k("tracks")),
                                            _ => None,
                                        })
                                        .and_then(|v| match v {
                                            Value::Array(a) => Some(a.iter().count()),
                                            _ => None,
                                        });
                                    let tdo_len = arr_get(&g.info, "matroska")
                                        .and_then(|v| match v {
                                            Value::Array(m) => m.get(&k("track_data_offsets")),
                                            _ => None,
                                        })
                                        .and_then(|v| match v {
                                            Value::Array(a) => Some(a.iter().count()),
                                            _ => None,
                                        })
                                        .unwrap_or(0);
                                    if has_info && tracks_len == Some(tdo_len) {
                                        return Ok(());
                                    }
                                }
                            }

                            _ => self.unhandled_element(g, "segment", 1306, &el),
                        }
                    }
                }

                _ => self.unhandled_element(g, "root", 1313, &top),
            }
        }
        Ok(())
    }

    /// `getid3_matroska::Analyze()`
    pub fn analyze(&mut self, g: &mut GetId3) -> bool {
        self.scan_mode = if self.parse_whole_file {
            MATROSKA_SCAN_WHOLE_FILE
        } else {
            MATROSKA_SCAN_HEADER
        };
        if let Err(e) = self.parse_ebml(g) {
            g.handler_error(format!("EBML parser: {e}").as_bytes());
        }

        self.playtime_from_metadata(g);

        if arr_get(&g.info, "playtime_seconds").is_none() && !self.parse_whole_file {
            self.scan_start_end_for_clusters(g);
        }

        let has_cluster_arr = arr_get(&g.info, "matroska")
            .and_then(|v| match v {
                Value::Array(m) => m.get(&k("cluster")),
                _ => None,
            })
            .is_some_and(|v| matches!(v, Value::Array(_)));
        if has_cluster_arr {
            let clusters_nonempty = arr_get(&g.info, "matroska")
                .and_then(|v| match v {
                    Value::Array(m) => m.get(&k("cluster")),
                    _ => None,
                })
                .is_some_and(|v| !is_php_empty(v));
            if arr_get(&g.info, "playtime_seconds").is_none() && clusters_nonempty {
                self.calculate_playtime_from_clusters(g);
            }
            if self.hide_clusters
                && let Some(Value::Array(mkv)) = arr_get_mut(&mut g.info, "matroska")
            {
                mkv.remove(&k("cluster"));
            }
        }

        // Extract tags
        let tags_opt = arr_get(&g.info, "matroska").and_then(|v| match v {
            Value::Array(m) => m.get(&k("tags")).cloned(),
            _ => None,
        });
        if let Some(Value::Array(tags)) = tags_opt {
            for (_, tval) in tags.iter() {
                if let Value::Array(ta) = tval {
                    self.extract_comments_simple_tag(g, ta);
                }
            }
        }

        // Process tracks
        let tracks_opt = arr_get(&g.info, "matroska")
            .and_then(|v| match v {
                Value::Array(m) => m.get(&k("tracks")),
                _ => None,
            })
            .and_then(|v| match v {
                Value::Array(t) => t.get(&k("tracks")).cloned(),
                _ => None,
            });
        if let Some(Value::Array(tracks)) = tracks_opt {
            for (_, tval) in tracks.iter() {
                let Value::Array(ta) = tval else { continue };
                let codec_id = ta.get(&k("CodecID")).cloned().unwrap_or_else(|| vs(""));
                let codec_id_str =
                    String::from_utf8_lossy(&codec_id.to_string_bytes()).into_owned();
                let mut ti = PhpArray::new();
                let df = gmod::mkv_codec_id_to_common_name(&codec_id)
                    .unwrap_or_else(|_| codec_id.clone());
                ti.insert(k("dataformat"), df);
                ti.insert(
                    k("default"),
                    ta.get(&k("FlagDefault"))
                        .cloned()
                        .unwrap_or(Value::Bool(true)),
                );
                if let Some(name) = ta.get(&k("Name")) {
                    ti.insert(k("name"), name.clone());
                }

                let ttype = ta.get(&k("TrackType")).map_or(0, val_as_i64);
                match ttype {
                    1 => {
                        let pw = ta.get(&k("PixelWidth")).cloned().unwrap_or(Value::Null);
                        let ph = ta.get(&k("PixelHeight")).cloned().unwrap_or(Value::Null);
                        let du_raw = ta.get(&k("DisplayUnit")).cloned().unwrap_or(Value::Int(0));
                        let du = gmod::mkv_display_unit(&du_raw).unwrap_or_else(|_| vs("pixels"));
                        ti.insert(k("resolution_x"), pw.clone());
                        ti.insert(k("resolution_y"), ph.clone());
                        ti.insert(k("display_unit"), du);
                        ti.insert(
                            k("display_x"),
                            ta.get(&k("DisplayWidth")).cloned().unwrap_or(pw),
                        );
                        ti.insert(
                            k("display_y"),
                            ta.get(&k("DisplayHeight")).cloned().unwrap_or(ph),
                        );
                        if let Some(v) = ta.get(&k("PixelCropBottom")) {
                            ti.insert(k("crop_bottom"), v.clone());
                        }
                        if let Some(v) = ta.get(&k("PixelCropTop")) {
                            ti.insert(k("crop_top"), v.clone());
                        }
                        if let Some(v) = ta.get(&k("PixelCropLeft")) {
                            ti.insert(k("crop_left"), v.clone());
                        }
                        if let Some(v) = ta.get(&k("PixelCropRight")) {
                            ti.insert(k("crop_right"), v.clone());
                        }
                        if let Some(dd) = ta.get(&k("DefaultDuration"))
                            && !is_php_empty(dd)
                        {
                            ti.insert(
                                k("frame_rate"),
                                php_round(1_000_000_000.0 / val_as_f64(dd), 3),
                            );
                        }
                        if let Some(cn) = ta.get(&k("CodecName")) {
                            ti.insert(k("codec"), cn.clone());
                        }
                        if let Some(uid) = ta.get(&k("TrackUID")) {
                            let uid_k = kb(&uid.to_string_bytes());
                            let vid = arr_ensure_sub(&mut g.info, "video");
                            arr_ensure_sub(vid, "streams").insert(uid_k, Value::Array(ti));
                        } else {
                            g.warning(b"Missing mandatory TrackUID for video track");
                        }
                    }
                    2 => {
                        let sr = ta
                            .get(&k("SamplingFrequency"))
                            .cloned()
                            .unwrap_or(Value::Float(8000.0));
                        let ch = ta.get(&k("Channels")).cloned().unwrap_or(Value::Int(1));
                        let lang = ta.get(&k("Language")).cloned().unwrap_or_else(|| vs("eng"));
                        ti.insert(k("sample_rate"), sr.clone());
                        ti.insert(k("channels"), ch.clone());
                        ti.insert(k("language"), lang);
                        if let Some(bd) = ta.get(&k("BitDepth")) {
                            ti.insert(k("bits_per_sample"), bd.clone());
                        }
                        if let Some(cn) = ta.get(&k("CodecName")) {
                            ti.insert(k("codec"), cn.clone());
                        }
                        match codec_id_str.as_str() {
                            "A_PCM/INT/LIT" | "A_PCM/INT/BIG" => {
                                let bd = ta.get(&k("BitDepth")).map_or(0.0, val_as_f64);
                                ti.insert(
                                    k("bitrate"),
                                    php_div_val(val_as_f64(&sr) * val_as_f64(&ch) * bd, 1.0),
                                );
                            }
                            "A_AAC" | "A_AAC/MPEG2/LC" | "A_AAC/MPEG2/LC/SBR"
                            | "A_AAC/MPEG4/LC" | "A_AAC/MPEG4/LC/SBR" => {
                                g.warning(
                                    format!(
                                        "{codec_id_str} audio data contains no header, audio/video bitrates can't be calculated"
                                    )
                                    .as_bytes(),
                                );
                            }
                            "A_MS/ACM" => {
                                if let Some(cp) = ta.get(&k("CodecPrivate"))
                                    && let Ok(Value::Array(parsed)) =
                                        gmod::riff_parse_waveformatex(cp)
                                {
                                    for (pk, pv) in parsed.iter() {
                                        if pk != &k("raw") {
                                            ti.insert(pk.clone(), pv.clone());
                                        }
                                    }
                                    if let Some(tn) = ta.get(&k("TrackNumber")) {
                                        let mkv = arr_ensure_sub(&mut g.info, "matroska");
                                        arr_ensure_sub(mkv, "track_codec_parsed")
                                            .insert(Key::Int(val_as_i64(tn)), Value::Array(parsed));
                                    }
                                }
                            }
                            _ => {
                                g.warning(
                                    format!("Unhandled audio type \"{codec_id_str}\"").as_bytes(),
                                );
                            }
                        }
                        if let Some(uid) = ta.get(&k("TrackUID")) {
                            let uid_k = kb(&uid.to_string_bytes());
                            let aud = arr_ensure_sub(&mut g.info, "audio");
                            arr_ensure_sub(aud, "streams").insert(uid_k, Value::Array(ti));
                        } else {
                            g.warning(b"Missing mandatory TrackUID for audio track");
                        }
                    }
                    _ => {}
                }
            }

            if let Some(Value::Array(vs_streams)) =
                arr_get(&g.info, "video").and_then(|v| match v {
                    Value::Array(vid) => vid.get(&k("streams")).cloned(),
                    _ => None,
                })
                && vs_streams.iter().next().is_some()
            {
                g.info.insert(
                    k("video"),
                    Value::Array(Self::get_default_stream_info(&vs_streams)),
                );
            }
            if let Some(Value::Array(as_streams)) =
                arr_get(&g.info, "audio").and_then(|v| match v {
                    Value::Array(aud) => aud.get(&k("streams")).cloned(),
                    _ => None,
                })
                && as_streams.iter().next().is_some()
            {
                g.info.insert(
                    k("audio"),
                    Value::Array(Self::get_default_stream_info(&as_streams)),
                );
            }
        }

        // Determine MIME type
        let doctype = arr_get(&g.info, "matroska")
            .and_then(|v| match v {
                Value::Array(m) => m.get(&k("doctype")).map(Value::to_string_bytes),
                _ => None,
            })
            .unwrap_or_default();
        let has_v_streams = arr_get(&g.info, "video")
            .and_then(|v| match v {
                Value::Array(vid) => vid.get(&k("streams")),
                _ => None,
            })
            .is_some_and(|v| !is_php_empty(v));
        let has_a_streams = arr_get(&g.info, "audio")
            .and_then(|v| match v {
                Value::Array(aud) => aud.get(&k("streams")),
                _ => None,
            })
            .is_some_and(|v| !is_php_empty(v));
        if has_v_streams {
            g.info.insert(
                k("mime_type"),
                vs(if doctype == b"webm" {
                    "video/webm"
                } else {
                    "video/x-matroska"
                }),
            );
        } else if has_a_streams {
            g.info.insert(
                k("mime_type"),
                vs(if doctype == b"webm" {
                    "audio/webm"
                } else {
                    "audio/x-matroska"
                }),
            );
        } else {
            g.info.remove(&k("mime_type"));
        }

        true
    }
}
