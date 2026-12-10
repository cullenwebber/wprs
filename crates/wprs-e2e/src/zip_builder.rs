//! Pure-Rust ZIP archive builder (Store and Deflate) for drop-in plugin/theme
//! uploads as well as negative security test archives (path traversal, `.cwasm`
//! injection, and zip bombs).

use std::io::Write;

use flate2::Compression;
use flate2::write::DeflateEncoder;

/// Minimal ZIP archive writer supporting stored and deflated entries.
#[derive(Default)]
pub struct ZipBuilder {
    entries: Vec<ZipEntry>,
}

struct ZipEntry {
    name: String,
    method: u16,
    crc32: u32,
    compressed: Vec<u8>,
    uncompressed_len: u32,
}

impl ZipBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a stored (uncompressed) entry with exact `name` and `data`.
    pub fn add_stored(&mut self, name: impl Into<String>, data: &[u8]) -> &mut Self {
        let crc32 = crc32fast::hash(data);
        self.entries.push(ZipEntry {
            name: name.into(),
            method: 0,
            crc32,
            compressed: data.to_vec(),
            uncompressed_len: data.len() as u32,
        });
        self
    }

    /// Add a deflated entry (ideal for zip-bomb tests too).
    pub fn add_deflated(&mut self, name: impl Into<String>, data: &[u8]) -> &mut Self {
        let crc32 = crc32fast::hash(data);
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
        enc.write_all(data).expect("deflate write");
        let compressed = enc.finish().expect("deflate finish");
        self.entries.push(ZipEntry {
            name: name.into(),
            method: 8,
            crc32,
            compressed,
            uncompressed_len: data.len() as u32,
        });
        self
    }

    /// Serialize the complete ZIP archive bytes.
    pub fn finish(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();

        for entry in &self.entries {
            let local_offset = out.len() as u32;
            let name_bytes = entry.name.as_bytes();
            let comp_len = entry.compressed.len() as u32;

            // Local file header (30 bytes + filename)
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&entry.method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&entry.crc32.to_le_bytes());
            out.extend_from_slice(&comp_len.to_le_bytes());
            out.extend_from_slice(&entry.uncompressed_len.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&entry.compressed);

            // Central directory header (46 bytes + filename)
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes()); // version made by
            central.extend_from_slice(&20u16.to_le_bytes()); // version needed
            central.extend_from_slice(&0u16.to_le_bytes()); // flags
            central.extend_from_slice(&entry.method.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // mod time
            central.extend_from_slice(&0u16.to_le_bytes()); // mod date
            central.extend_from_slice(&entry.crc32.to_le_bytes());
            central.extend_from_slice(&comp_len.to_le_bytes());
            central.extend_from_slice(&entry.uncompressed_len.to_le_bytes());
            central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // extra len
            central.extend_from_slice(&0u16.to_le_bytes()); // comment len
            central.extend_from_slice(&0u16.to_le_bytes()); // disk number
            central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            central.extend_from_slice(&local_offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }

        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        let count = self.entries.len() as u16;
        out.extend_from_slice(&central);

        // End of central directory record (22 bytes)
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // disk num
        out.extend_from_slice(&0u16.to_le_bytes()); // start disk
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // comment len

        out
    }
}
