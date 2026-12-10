//! Port of `wp-includes/pomo/mo.php` (`MO`).

use std::fs::File;
use std::io::Write;

use super::entry::{TranslationEntry, php_truthy};
use super::streams::{PomoFileReader, PomoStream};
use super::translations::GettextTranslations;

/// MO binary translation file reader/writer (`MO extends Gettext_Translations`).
#[derive(Debug, Clone)]
pub struct Mo {
    pub gettext: GettextTranslations,
    pub nplurals: i64,
    filename: String,
}

impl Default for Mo {
    fn default() -> Self {
        Self::new()
    }
}

impl Mo {
    pub fn new() -> Self {
        Self {
            gettext: GettextTranslations::new(),
            nplurals: 2,
            filename: String::new(),
        }
    }

    /// `MO::get_filename()`.
    pub fn get_filename(&self) -> &str {
        &self.filename
    }

    /// `MO::set_header( $header, $value )` (keeps `self.nplurals` in sync with `gettext.nplurals`).
    pub fn set_header(&mut self, header: &str, value: &str) {
        self.gettext.set_header(header, value);
        if let Some(n) = self.gettext.nplurals {
            self.nplurals = n;
        }
    }

    /// `MO::set_headers( $headers )`.
    pub fn set_headers(&mut self, headers: &[(String, String)]) {
        for (h, v) in headers {
            self.set_header(h, v);
        }
    }

    /// `MO::import_from_file( $filename )`.
    pub fn import_from_file(&mut self, filename: &str) -> bool {
        let mut reader = PomoFileReader::new(filename);
        if !reader.is_resource() {
            return false;
        }
        self.filename = filename.to_string();
        self.import_from_reader(&mut reader)
    }

    /// `MO::export_to_file( $filename )`.
    pub fn export_to_file(&self, filename: &str) -> bool {
        let Ok(mut f) = File::create(filename) else {
            return false;
        };
        self.export_to_file_handle(&mut f)
    }

    /// `MO::export()`.
    pub fn export(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        let _ = self.export_to_file_handle(&mut buf);
        buf
    }

    /// `MO::is_entry_good_for_export( $entry )`.
    pub fn is_entry_good_for_export(&self, entry: &TranslationEntry) -> bool {
        if entry.translations.is_empty() {
            return false;
        }
        if !entry.translations.iter().any(|t| php_truthy(t)) {
            return false;
        }
        true
    }

    /// `MO::export_to_file_handle( $fh )`.
    pub fn export_to_file_handle<W: Write>(&self, fh: &mut W) -> bool {
        let mut entries: Vec<(&str, &TranslationEntry)> = self
            .gettext
            .base
            .entries
            .iter()
            .filter(|(_, e)| self.is_entry_good_for_export(e))
            .map(|(k, e)| (k.as_str(), e))
            .collect();
        entries.sort_by(|(a, _), (b, _)| a.as_bytes().cmp(b.as_bytes()));

        let magic: u32 = 0x9504_12de;
        let revision: u32 = 0;
        let total: u32 = (entries.len() + 1) as u32;
        let originals_lengths_addr: u32 = 28;
        let translations_lengths_addr: u32 = originals_lengths_addr + 8 * total;
        let size_of_hash: u32 = 0;
        let hash_addr: u32 = translations_lengths_addr + 8 * total;
        let mut current_addr: u32 = hash_addr;

        let mut header_bytes = Vec::with_capacity(28);
        for word in [
            magic,
            revision,
            total,
            originals_lengths_addr,
            translations_lengths_addr,
            size_of_hash,
            hash_addr,
        ] {
            header_bytes.extend_from_slice(&word.to_le_bytes());
        }
        if fh.write_all(&header_bytes).is_err() {
            return false;
        }

        // Headers' msgid is an empty string.
        if fh.write_all(&0u32.to_le_bytes()).is_err()
            || fh.write_all(&current_addr.to_le_bytes()).is_err()
        {
            return false;
        }
        current_addr += 1;
        let mut originals_table: Vec<u8> = vec![0u8];

        for (_, entry) in &entries {
            let exported = self.export_original(entry);
            let len = exported.len() as u32;
            originals_table.extend_from_slice(exported.as_bytes());
            originals_table.push(0u8);
            if fh.write_all(&len.to_le_bytes()).is_err()
                || fh.write_all(&current_addr.to_le_bytes()).is_err()
            {
                return false;
            }
            current_addr += len + 1;
        }

        let exported_headers = self.export_headers();
        let hdr_len = exported_headers.len() as u32;
        if fh.write_all(&hdr_len.to_le_bytes()).is_err()
            || fh.write_all(&current_addr.to_le_bytes()).is_err()
        {
            return false;
        }
        current_addr += hdr_len + 1;
        let mut translations_table: Vec<u8> = Vec::new();
        translations_table.extend_from_slice(exported_headers.as_bytes());
        translations_table.push(0u8);

        for (_, entry) in &entries {
            let exported = self.export_translations(entry);
            let len = exported.len() as u32;
            translations_table.extend_from_slice(exported.as_bytes());
            translations_table.push(0u8);
            if fh.write_all(&len.to_le_bytes()).is_err()
                || fh.write_all(&current_addr.to_le_bytes()).is_err()
            {
                return false;
            }
            current_addr += len + 1;
        }

        fh.write_all(&originals_table).is_ok() && fh.write_all(&translations_table).is_ok()
    }

    /// `MO::export_original( $entry )`.
    pub fn export_original(&self, entry: &TranslationEntry) -> String {
        let mut exported = entry.singular.clone().unwrap_or_default();
        if entry.is_plural {
            exported.push('\0');
            if let Some(p) = &entry.plural {
                exported.push_str(p);
            }
        }
        if let Some(ctx) = entry.context.as_deref()
            && php_truthy(ctx)
        {
            exported = format!("{ctx}\x04{exported}");
        }
        exported
    }

    /// `MO::export_translations( $entry )`.
    pub fn export_translations(&self, entry: &TranslationEntry) -> String {
        if entry.is_plural {
            entry.translations.join("\0")
        } else {
            entry.translations.first().cloned().unwrap_or_default()
        }
    }

    /// `MO::export_headers()`.
    pub fn export_headers(&self) -> String {
        let mut exported = String::new();
        for (h, v) in &self.gettext.base.headers {
            exported.push_str(&format!("{h}: {v}\n"));
        }
        exported
    }

    /// `MO::get_byteorder( $magic )`.
    pub fn get_byteorder(magic: i64) -> Option<&'static str> {
        const MAGIC_LITTLE: i64 = -1_794_895_138;
        const MAGIC_LITTLE_64: i64 = 2_500_072_158;
        const MAGIC_BIG: i64 = 0xde12_0495;
        if magic == MAGIC_LITTLE || magic == MAGIC_LITTLE_64 {
            Some("little")
        } else if magic == MAGIC_BIG {
            Some("big")
        } else {
            None
        }
    }

    /// `MO::import_from_reader( $reader )`.
    pub fn import_from_reader<S: PomoStream>(&mut self, reader: &mut S) -> bool {
        let Some(magic) = reader.readint32() else {
            return false;
        };
        let Some(endian_str) = Self::get_byteorder(i64::from(magic)) else {
            return false;
        };
        reader.reader_mut().set_endian(endian_str);

        let Some(header_bytes) = reader.read(24) else {
            return false;
        };
        if header_bytes.len() != 24 {
            return false;
        }
        let Some(fields) = reader.reader().unpack_u32_array(&header_bytes, 6) else {
            return false;
        };
        let revision = fields[0];
        let total = fields[1] as usize;
        let originals_lengths_addr = fields[2] as usize;
        let translations_lengths_addr = fields[3] as usize;
        let hash_length = fields[4] as usize;
        let hash_addr = fields[5] as usize;

        if revision != 0 {
            return false;
        }
        if !reader.seekto(originals_lengths_addr) {
            return false;
        }

        let Some(originals_lengths_length) =
            translations_lengths_addr.checked_sub(originals_lengths_addr)
        else {
            return false;
        };
        if originals_lengths_length != total.saturating_mul(8) {
            return false;
        }
        let Some(originals_bytes) = reader.read(originals_lengths_length) else {
            return false;
        };
        if originals_bytes.len() != originals_lengths_length {
            return false;
        }

        let Some(translations_lengths_length) = hash_addr.checked_sub(translations_lengths_addr)
        else {
            return false;
        };
        if translations_lengths_length != total.saturating_mul(8) {
            return false;
        }
        let Some(translations_bytes) = reader.read(translations_lengths_length) else {
            return false;
        };
        if translations_bytes.len() != translations_lengths_length {
            return false;
        }

        let originals = reader.reader().str_split(&originals_bytes, 8);
        let translations = reader.reader().str_split(&translations_bytes, 8);

        let Some(hash_bytes) = hash_length.checked_mul(4) else {
            return false;
        };
        let Some(strings_addr) = hash_addr.checked_add(hash_bytes) else {
            return false;
        };
        reader.seekto(strings_addr);
        let Some(strings) = reader.read_all() else {
            return false;
        };
        reader.close();

        const MAX_MO_DECODED_BYTES: usize = 64 * 1024 * 1024;
        let mut decoded_bytes = 0usize;

        for i in 0..total {
            let Some(o_vals) = reader.reader().unpack_u32_array(&originals[i], 2) else {
                return false;
            };
            let Some(t_vals) = reader.reader().unpack_u32_array(&translations[i], 2) else {
                return false;
            };
            let o_len = o_vals[0] as isize;
            let o_pos = o_vals[1] as isize - strings_addr as isize;
            let t_len = t_vals[0] as isize;
            let t_pos = t_vals[1] as isize - strings_addr as isize;

            decoded_bytes = decoded_bytes
                .saturating_add(o_vals[0] as usize)
                .saturating_add(t_vals[0] as usize);
            if decoded_bytes > MAX_MO_DECODED_BYTES {
                return false;
            }

            let orig_bytes = reader.reader().substr(&strings, o_pos, Some(o_len));
            let trans_bytes = reader.reader().substr(&strings, t_pos, Some(t_len));
            let orig_str = String::from_utf8_lossy(&orig_bytes).into_owned();
            let trans_str = String::from_utf8_lossy(&trans_bytes).into_owned();

            if orig_str.is_empty() {
                let hdrs = self.gettext.make_headers(&trans_str);
                self.set_headers(&hdrs);
            } else {
                let entry = self.make_entry(&orig_str, &trans_str);
                self.gettext.base.add_entry(entry);
            }
        }
        true
    }

    /// `MO::make_entry( $original, $translation )`.
    pub fn make_entry(&self, original: &str, translation: &str) -> TranslationEntry {
        let mut entry = TranslationEntry::default();
        let rest = if let Some((ctx, after)) = original.split_once('\x04') {
            entry.context = Some(ctx.to_string());
            after
        } else {
            original
        };
        if let Some((sing, plur)) = rest.split_once('\0') {
            entry.singular = Some(sing.to_string());
            entry.is_plural = true;
            entry.plural = Some(plur.to_string());
        } else {
            entry.singular = Some(rest.to_string());
        }
        entry.translations = translation.split('\0').map(ToString::to_string).collect();
        entry
    }

    /// `MO::select_plural_form( $count )`.
    pub fn select_plural_form(&mut self, count: i64) -> i64 {
        let idx = self.gettext.gettext_select_plural_form(count);
        if let Some(n) = self.gettext.nplurals {
            self.nplurals = n;
        }
        idx
    }

    /// `MO::get_plural_forms_count()`.
    pub fn get_plural_forms_count(&self) -> i64 {
        self.nplurals
    }

    /// `MO::translate_plural( $singular, $plural, $count, $context = null )`.
    pub fn translate_plural(
        &mut self,
        singular: &str,
        plural: &str,
        count: i64,
        context: Option<&str>,
    ) -> String {
        let index = self.select_plural_form(count);
        let total = self.get_plural_forms_count();
        self.gettext
            .base
            .translate_plural_with(singular, plural, count, context, index, total)
    }
}
