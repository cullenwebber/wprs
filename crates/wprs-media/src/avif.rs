//! AVIF header parser ported from WordPress's `wp-includes/class-avif-info.php`
//! (libavifinfo) and `wp_get_avif_info()` in `wp-includes/media.php`.

use crate::image::wp_get_image_mime;

const MAX_SIZE: u64 = 4_294_967_295;
const MAX_NUM_BOXES: usize = 4096;
const MAX_VALUE: u32 = 255;
const MAX_TILES: usize = 16;
const MAX_PROPS: usize = 32;
const MAX_FEATURES: usize = 8;
const UNDEFINED: u32 = 0;

/// Result of `wp_get_avif_info( $filename )`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AvifInfo {
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub bit_depth: Option<i64>,
    pub num_channels: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Found,
    NotFound,
    Truncated,
    Aborted,
    Invalid,
}

#[derive(Debug, Clone, Copy)]
struct Tile {
    tile_item_id: u32,
    parent_item_id: u32,
}

#[derive(Debug, Clone, Copy)]
struct Prop {
    property_index: u32,
    item_id: u32,
}

#[derive(Debug, Clone, Copy)]
struct DimProp {
    property_index: u32,
    width: u32,
    height: u32,
}

#[derive(Debug, Clone, Copy)]
struct ChanProp {
    property_index: u32,
    bit_depth: u32,
    num_channels: u32,
}

#[derive(Default)]
struct Features {
    has_primary_item: bool,
    has_alpha: bool,
    primary_item_id: u32,
    width: u32,
    height: u32,
    bit_depth: u32,
    num_channels: u32,
    tiles: Vec<Tile>,
    props: Vec<Prop>,
    dim_props: Vec<DimProp>,
    chan_props: Vec<ChanProp>,
}

impl Features {
    fn get_item_features(&mut self, target_item_id: u32, tile_depth: u8) -> Status {
        for prop in &self.props {
            if prop.item_id != target_item_id {
                continue;
            }
            if target_item_id == self.primary_item_id
                && (self.width == UNDEFINED || self.height == UNDEFINED)
            {
                for dim in &self.dim_props {
                    if dim.property_index != prop.property_index {
                        continue;
                    }
                    self.width = dim.width;
                    self.height = dim.height;
                    if self.bit_depth != UNDEFINED && self.num_channels != UNDEFINED {
                        return Status::Found;
                    }
                    break;
                }
            }
            if self.bit_depth == UNDEFINED || self.num_channels == UNDEFINED {
                for chan in &self.chan_props {
                    if chan.property_index != prop.property_index {
                        continue;
                    }
                    self.bit_depth = chan.bit_depth;
                    self.num_channels = chan.num_channels;
                    if self.width != UNDEFINED && self.height != UNDEFINED {
                        return Status::Found;
                    }
                    break;
                }
            }
        }
        if tile_depth < 3 {
            let tiles = self.tiles.clone();
            for tile in tiles {
                if tile.parent_item_id != target_item_id {
                    continue;
                }
                let status = self.get_item_features(tile.tile_item_id, tile_depth + 1);
                if status != Status::NotFound {
                    return status;
                }
            }
        }
        Status::NotFound
    }

    fn get_primary_item_features(&mut self) -> Status {
        if !self.has_primary_item {
            return Status::NotFound;
        }
        if self.dim_props.is_empty() || self.chan_props.is_empty() {
            return Status::NotFound;
        }
        let status = self.get_item_features(self.primary_item_id, 0);
        if status != Status::Found {
            return status;
        }
        if self.has_alpha {
            self.num_channels += 1;
        }
        Status::Found
    }
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let slice = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }

    fn skip(&mut self, n: u64) -> bool {
        let Ok(n) = usize::try_from(n) else {
            return false;
        };
        let Some(next) = self.pos.checked_add(n) else {
            return false;
        };
        // PHP fseek(SEEK_CUR) succeeds even past EOF, matching class-avif-info.php::skip().
        self.pos = next;
        true
    }
}

fn read_be(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |acc, &b| (acc << 8) | u32::from(b))
}

struct IsoBox {
    size: u64,
    kind: [u8; 4],
    version: u8,
    flags: u32,
    content_size: u64,
}

impl IsoBox {
    fn parse(
        cursor: &mut Cursor<'_>,
        num_parsed_boxes: &mut usize,
        num_remaining_bytes: u64,
    ) -> Result<Self, Status> {
        let mut header_size: u64 = 8;
        if header_size > num_remaining_bytes {
            return Err(Status::Invalid);
        }
        let Some(data) = cursor.read(8) else {
            return Err(Status::Truncated);
        };
        let mut size = u64::from(read_be(&data[0..4]));
        let mut kind = [data[4], data[5], data[6], data[7]];
        if size == 1 {
            header_size += 8;
            if header_size > num_remaining_bytes {
                return Err(Status::Invalid);
            }
            let Some(ext) = cursor.read(8) else {
                return Err(Status::Truncated);
            };
            if read_be(&ext[0..4]) != 0 {
                return Err(Status::Aborted);
            }
            size = u64::from(read_be(&ext[4..8]));
        } else if size == 0 {
            size = num_remaining_bytes;
        }
        if size < header_size || size > num_remaining_bytes {
            return Err(Status::Invalid);
        }
        let has_fullbox_header = matches!(
            &kind,
            b"meta" | b"pitm" | b"ipma" | b"ispe" | b"pixi" | b"iref" | b"auxC"
        );
        if has_fullbox_header {
            header_size += 4;
        }
        if size < header_size {
            return Err(Status::Invalid);
        }
        let content_size = size - header_size;
        *num_parsed_boxes += 1;
        if *num_parsed_boxes >= MAX_NUM_BOXES {
            return Err(Status::Aborted);
        }
        let mut version = 0u8;
        let mut flags = 0u32;
        if has_fullbox_header {
            let Some(vf) = cursor.read(4) else {
                return Err(Status::Truncated);
            };
            version = vf[0];
            flags = read_be(&vf[1..4]);
            let is_parsable = match &kind {
                b"meta" | b"ispe" | b"pixi" | b"auxC" => version == 0,
                b"pitm" | b"ipma" | b"iref" => version <= 1,
                _ => false,
            };
            if !is_parsable {
                kind = *b"skip";
            }
        }
        Ok(Self {
            size,
            kind,
            version,
            flags,
            content_size,
        })
    }
}

struct Parser<'a> {
    cursor: Cursor<'a>,
    num_parsed_boxes: usize,
    data_was_skipped: bool,
    features: Features,
}

impl<'a> Parser<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            cursor: Cursor::new(data),
            num_parsed_boxes: 0,
            data_was_skipped: false,
            features: Features::default(),
        }
    }

    fn parse_ipco(&mut self, mut num_remaining_bytes: u64) -> Status {
        let mut box_index: u32 = 1;
        loop {
            let b = match IsoBox::parse(
                &mut self.cursor,
                &mut self.num_parsed_boxes,
                num_remaining_bytes,
            ) {
                Ok(b) => b,
                Err(status) => return status,
            };
            match &b.kind {
                b"ispe" => {
                    if b.content_size < 8 {
                        return Status::Invalid;
                    }
                    let Some(data) = self.cursor.read(8) else {
                        return Status::Truncated;
                    };
                    let width = read_be(&data[0..4]);
                    let height = read_be(&data[4..8]);
                    if width == 0 || height == 0 {
                        return Status::Invalid;
                    }
                    if self.features.dim_props.len() <= MAX_FEATURES && box_index <= MAX_VALUE {
                        self.features.dim_props.push(DimProp {
                            property_index: box_index,
                            width,
                            height,
                        });
                    } else {
                        self.data_was_skipped = true;
                    }
                    if !self.cursor.skip(b.content_size - 8) {
                        return Status::Truncated;
                    }
                }
                b"pixi" => {
                    if b.content_size < 1 {
                        return Status::Invalid;
                    }
                    let Some(nc) = self.cursor.read(1) else {
                        return Status::Truncated;
                    };
                    let num_channels = u32::from(nc[0]);
                    if num_channels < 1 || b.content_size < 1 + u64::from(num_channels) {
                        return Status::Invalid;
                    }
                    let Some(bd) = self.cursor.read(1) else {
                        return Status::Truncated;
                    };
                    let bit_depth = u32::from(bd[0]);
                    if bit_depth < 1 {
                        return Status::Invalid;
                    }
                    for i in 1..num_channels {
                        let Some(next) = self.cursor.read(1) else {
                            return Status::Truncated;
                        };
                        if u32::from(next[0]) != bit_depth {
                            return Status::Invalid;
                        }
                        if i > 32 {
                            return Status::Aborted;
                        }
                    }
                    if self.features.chan_props.len() <= MAX_FEATURES
                        && box_index <= MAX_VALUE
                        && bit_depth <= MAX_VALUE
                        && num_channels <= MAX_VALUE
                    {
                        self.features.chan_props.push(ChanProp {
                            property_index: box_index,
                            bit_depth,
                            num_channels,
                        });
                    } else {
                        self.data_was_skipped = true;
                    }
                    if !self
                        .cursor
                        .skip(b.content_size - (1 + u64::from(num_channels)))
                    {
                        return Status::Truncated;
                    }
                }
                b"av1C" => {
                    if b.content_size < 3 {
                        return Status::Invalid;
                    }
                    let Some(data) = self.cursor.read(3) else {
                        return Status::Truncated;
                    };
                    let byte = data[2];
                    let high_bitdepth = (byte & 0x40) != 0;
                    let twelve_bit = (byte & 0x20) != 0;
                    let monochrome = (byte & 0x10) != 0;
                    if twelve_bit && !high_bitdepth {
                        return Status::Invalid;
                    }
                    if self.features.chan_props.len() <= MAX_FEATURES && box_index <= MAX_VALUE {
                        self.features.chan_props.push(ChanProp {
                            property_index: box_index,
                            bit_depth: if high_bitdepth {
                                if twelve_bit { 12 } else { 10 }
                            } else {
                                8
                            },
                            num_channels: if monochrome { 1 } else { 3 },
                        });
                    } else {
                        self.data_was_skipped = true;
                    }
                    if !self.cursor.skip(b.content_size - 3) {
                        return Status::Truncated;
                    }
                }
                b"auxC" => {
                    const ALPHA_URN: &[u8; 44] = b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0";
                    if b.content_size >= ALPHA_URN.len() as u64 {
                        let Some(data) = self.cursor.read(ALPHA_URN.len()) else {
                            return Status::Truncated;
                        };
                        if data == ALPHA_URN {
                            self.features.has_alpha = true;
                        }
                        if !self.cursor.skip(b.content_size - ALPHA_URN.len() as u64) {
                            return Status::Truncated;
                        }
                    } else if !self.cursor.skip(b.content_size) {
                        return Status::Truncated;
                    }
                }
                _ => {
                    if !self.cursor.skip(b.content_size) {
                        return Status::Truncated;
                    }
                }
            }
            box_index = box_index.saturating_add(1);
            num_remaining_bytes -= b.size;
            if num_remaining_bytes == 0 {
                break;
            }
        }
        Status::NotFound
    }

    fn parse_iprp(&mut self, mut num_remaining_bytes: u64) -> Status {
        loop {
            let b = match IsoBox::parse(
                &mut self.cursor,
                &mut self.num_parsed_boxes,
                num_remaining_bytes,
            ) {
                Ok(b) => b,
                Err(status) => return status,
            };
            match &b.kind {
                b"ipco" => {
                    let status = self.parse_ipco(b.content_size);
                    if status != Status::NotFound {
                        return status;
                    }
                }
                b"ipma" => {
                    let mut num_read_bytes: u64 = 4;
                    if b.content_size < num_read_bytes {
                        return Status::Invalid;
                    }
                    let Some(data) = self.cursor.read(4) else {
                        return Status::Truncated;
                    };
                    let entry_count = read_be(data);
                    let id_num_bytes: usize = if b.version < 1 { 2 } else { 4 };
                    let index_num_bytes: usize = if (b.flags & 1) != 0 { 2 } else { 1 };
                    let essential_bit_mask: u32 = if (b.flags & 1) != 0 { 0x8000 } else { 0x80 };
                    for entry in 0..entry_count {
                        if (entry as usize) >= MAX_PROPS || self.features.props.len() >= MAX_PROPS {
                            self.data_was_skipped = true;
                            break;
                        }
                        num_read_bytes += (id_num_bytes + 1) as u64;
                        if b.content_size < num_read_bytes {
                            return Status::Invalid;
                        }
                        let Some(item_hdr) = self.cursor.read(id_num_bytes + 1) else {
                            return Status::Truncated;
                        };
                        let item_id = read_be(&item_hdr[..id_num_bytes]);
                        let association_count = u32::from(item_hdr[id_num_bytes]);
                        let mut prop_i = 0u32;
                        while prop_i < association_count {
                            if (prop_i as usize) >= MAX_PROPS
                                || self.features.props.len() >= MAX_PROPS
                            {
                                self.data_was_skipped = true;
                                break;
                            }
                            num_read_bytes += index_num_bytes as u64;
                            if b.content_size < num_read_bytes {
                                return Status::Invalid;
                            }
                            let Some(idx_bytes) = self.cursor.read(index_num_bytes) else {
                                return Status::Truncated;
                            };
                            let value = read_be(idx_bytes);
                            let property_index = value & !essential_bit_mask;
                            if property_index <= MAX_VALUE && item_id <= MAX_VALUE {
                                self.features.props.push(Prop {
                                    property_index,
                                    item_id,
                                });
                            } else {
                                self.data_was_skipped = true;
                            }
                            prop_i += 1;
                        }
                        if prop_i < association_count {
                            break;
                        }
                    }
                    let status = self.features.get_primary_item_features();
                    if status != Status::NotFound {
                        return status;
                    }
                    if !self.cursor.skip(b.content_size - num_read_bytes) {
                        return Status::Truncated;
                    }
                }
                _ => {
                    if !self.cursor.skip(b.content_size) {
                        return Status::Truncated;
                    }
                }
            }
            num_remaining_bytes -= b.size;
            if num_remaining_bytes == 0 {
                break;
            }
        }
        Status::NotFound
    }

    fn parse_iref(&mut self, mut num_remaining_bytes: u64) -> Status {
        while num_remaining_bytes > 0 {
            let b = match IsoBox::parse(
                &mut self.cursor,
                &mut self.num_parsed_boxes,
                num_remaining_bytes,
            ) {
                Ok(b) => b,
                Err(status) => return status,
            };
            if &b.kind == b"dimg" {
                let num_bytes_per_id: usize = if b.version == 0 { 2 } else { 4 };
                let mut num_read_bytes = (num_bytes_per_id + 2) as u64;
                if b.content_size < num_read_bytes {
                    return Status::Invalid;
                }
                let Some(data) = self.cursor.read(num_bytes_per_id + 2) else {
                    return Status::Truncated;
                };
                let from_item_id = read_be(&data[..num_bytes_per_id]);
                let reference_count = read_be(&data[num_bytes_per_id..num_bytes_per_id + 2]);
                for i in 0..reference_count {
                    if (i as usize) >= MAX_TILES {
                        self.data_was_skipped = true;
                        break;
                    }
                    num_read_bytes += num_bytes_per_id as u64;
                    if b.content_size < num_read_bytes {
                        return Status::Invalid;
                    }
                    let Some(to_bytes) = self.cursor.read(num_bytes_per_id) else {
                        return Status::Truncated;
                    };
                    let to_item_id = read_be(to_bytes);
                    if from_item_id <= MAX_VALUE
                        && to_item_id <= MAX_VALUE
                        && self.features.tiles.len() < MAX_TILES
                    {
                        self.features.tiles.push(Tile {
                            tile_item_id: to_item_id,
                            parent_item_id: from_item_id,
                        });
                    } else {
                        self.data_was_skipped = true;
                    }
                }
                let status = self.features.get_primary_item_features();
                if status != Status::NotFound {
                    return status;
                }
                if !self.cursor.skip(b.content_size - num_read_bytes) {
                    return Status::Truncated;
                }
            } else if !self.cursor.skip(b.content_size) {
                return Status::Truncated;
            }
            num_remaining_bytes -= b.size;
        }
        Status::NotFound
    }

    fn parse_meta(&mut self, mut num_remaining_bytes: u64) -> Status {
        loop {
            let b = match IsoBox::parse(
                &mut self.cursor,
                &mut self.num_parsed_boxes,
                num_remaining_bytes,
            ) {
                Ok(b) => b,
                Err(status) => return status,
            };
            match &b.kind {
                b"pitm" => {
                    let num_bytes_per_id: usize = if b.version == 0 { 2 } else { 4 };
                    if b.content_size < num_bytes_per_id as u64
                        || (num_bytes_per_id as u64) > num_remaining_bytes
                    {
                        return Status::Invalid;
                    }
                    let Some(data) = self.cursor.read(num_bytes_per_id) else {
                        return Status::Truncated;
                    };
                    let primary_item_id = read_be(data);
                    if primary_item_id > MAX_VALUE {
                        return Status::Aborted;
                    }
                    self.features.has_primary_item = true;
                    self.features.primary_item_id = primary_item_id;
                    if !self.cursor.skip(b.content_size - num_bytes_per_id as u64) {
                        return Status::Truncated;
                    }
                }
                b"iprp" => {
                    let status = self.parse_iprp(b.content_size);
                    if status != Status::NotFound {
                        return status;
                    }
                }
                b"iref" => {
                    let status = self.parse_iref(b.content_size);
                    if status != Status::NotFound {
                        return status;
                    }
                }
                _ => {
                    if !self.cursor.skip(b.content_size) {
                        return Status::Truncated;
                    }
                }
            }
            num_remaining_bytes -= b.size;
            if num_remaining_bytes == 0 {
                break;
            }
        }
        Status::Invalid
    }

    fn parse_ftyp(&mut self) -> bool {
        let Ok(b) = IsoBox::parse(&mut self.cursor, &mut self.num_parsed_boxes, MAX_SIZE) else {
            return false;
        };
        if &b.kind != b"ftyp" || b.content_size < 8 {
            return false;
        }
        let mut i: u64 = 0;
        while i + 4 <= b.content_size {
            let Some(data) = self.cursor.read(4) else {
                return false;
            };
            if i == 4 {
                i += 4;
                continue;
            }
            if data == b"avif" || data == b"avis" {
                return self.cursor.skip(b.content_size - (i + 4));
            }
            if i > 32 * 4 {
                return false;
            }
            i += 4;
        }
        false
    }

    fn parse_file(&mut self) -> bool {
        while let Ok(b) = IsoBox::parse(&mut self.cursor, &mut self.num_parsed_boxes, MAX_SIZE) {
            if &b.kind == b"meta" {
                return self.parse_meta(b.content_size) == Status::Found;
            }
            if !self.cursor.skip(b.content_size) {
                return false;
            }
        }
        false
    }
}

/// `wp_get_avif_info( $filename )`: extracts width, height, bit depth and
/// channel count from an AVIF file's bytes.
pub fn wp_get_avif_info(data: &[u8]) -> AvifInfo {
    if wp_get_image_mime(data).ok().flatten() != Some("image/avif") {
        return AvifInfo::default();
    }
    let mut parser = Parser::new(data);
    if parser.parse_ftyp() && parser.parse_file() {
        AvifInfo {
            width: Some(i64::from(parser.features.width)),
            height: Some(i64::from(parser.features.height)),
            bit_depth: Some(i64::from(parser.features.bit_depth)),
            num_channels: Some(i64::from(parser.features.num_channels)),
        }
    } else {
        AvifInfo::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_bytes(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn fullbox_bytes(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
        let mut full = Vec::with_capacity(4 + body.len());
        full.extend_from_slice(
            &(((u32::from(version)) << 24) | (flags & 0x00ff_ffff)).to_be_bytes(),
        );
        full.extend_from_slice(body);
        box_bytes(kind, &full)
    }

    fn sample_avif(width: u32, height: u32, alpha: bool, av1c_byte2: Option<u8>) -> Vec<u8> {
        let ftyp = box_bytes(b"ftyp", b"avif\0\0\0\0avifmif1");
        let pitm = fullbox_bytes(b"pitm", 0, 0, &1u16.to_be_bytes());
        let mut ispe_body = Vec::new();
        ispe_body.extend_from_slice(&width.to_be_bytes());
        ispe_body.extend_from_slice(&height.to_be_bytes());
        let ispe = fullbox_bytes(b"ispe", 0, 0, &ispe_body);
        let chan = match av1c_byte2 {
            Some(b2) => box_bytes(b"av1C", &[0x81, 0x00, b2, 0x00]),
            None => fullbox_bytes(b"pixi", 0, 0, &[3, 8, 8, 8]),
        };
        let mut ipco_body = Vec::new();
        ipco_body.extend_from_slice(&ispe);
        ipco_body.extend_from_slice(&chan);
        if alpha {
            ipco_body.extend_from_slice(&fullbox_bytes(
                b"auxC",
                0,
                0,
                b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0",
            ));
        }
        let ipco = box_bytes(b"ipco", &ipco_body);
        let mut ipma_body = Vec::new();
        ipma_body.extend_from_slice(&1u32.to_be_bytes());
        ipma_body.extend_from_slice(&1u16.to_be_bytes());
        ipma_body.push(2);
        ipma_body.push(1);
        ipma_body.push(2);
        let ipma = fullbox_bytes(b"ipma", 0, 0, &ipma_body);
        let mut iprp_body = Vec::new();
        iprp_body.extend_from_slice(&ipco);
        iprp_body.extend_from_slice(&ipma);
        let iprp = box_bytes(b"iprp", &iprp_body);
        let mut meta_body = Vec::new();
        meta_body.extend_from_slice(&pitm);
        meta_body.extend_from_slice(&iprp);
        let meta = fullbox_bytes(b"meta", 0, 0, &meta_body);
        [ftyp, meta].concat()
    }

    #[test]
    fn parses_pixi_and_av1c_and_alpha() {
        let avif = sample_avif(320, 240, false, None);
        assert_eq!(
            wp_get_avif_info(&avif),
            AvifInfo {
                width: Some(320),
                height: Some(240),
                bit_depth: Some(8),
                num_channels: Some(3),
            }
        );

        let avif_10bit_alpha = sample_avif(640, 480, true, Some(0x40));
        assert_eq!(
            wp_get_avif_info(&avif_10bit_alpha),
            AvifInfo {
                width: Some(640),
                height: Some(480),
                bit_depth: Some(10),
                num_channels: Some(4),
            }
        );

        let avif_12bit_mono = sample_avif(100, 50, false, Some(0x70));
        assert_eq!(
            wp_get_avif_info(&avif_12bit_mono),
            AvifInfo {
                width: Some(100),
                height: Some(50),
                bit_depth: Some(12),
                num_channels: Some(1),
            }
        );

        assert_eq!(wp_get_avif_info(b"not an avif"), AvifInfo::default());
    }
}
