//! VC-3 / DNxHD / DNxHR frame header parser.
//!
//! Layout of SMPTE ST 2019-1 as FFmpeg reads it (`libavcodec/dnxhddec.c` `dnxhd_decode_header`,
//! `dnxhddata.h` header prefixes, `dnxhd_parser.c` frame size):
//!
//! | bytes | field |
//! |---|---|
//! | 0-4 | header prefix: `00 00 02 80 01` (DNxHD), `00 00 02 80 02` (DNxHD 4:4:4), `00 00 hh hh 03` (DNxHR, `hhhh` = header size 0x280..=0x2170, a multiple of 4) |
//! | 5 | bit 1: interlaced, bit 0: field |
//! | 0x18-0x19 | ALPF, active lines per field |
//! | 0x1a-0x1b | SPL, samples per line |
//! | 0x21 | bits 7-5: bit depth 1 = 8, 2 = 10, 3 = 12 |
//! | 0x28-0x2b | compression ID (CID) |
//! | 0x2c | bit 6: 4:4:4, bits 2-1: CLV, bit 0: RGB |
//! | 0x16c-0x16d | macroblock rows of the coding unit (mb_height) |
//! | 0x170.. | mb_height 32-bit MB scan indices; data at 0x280, or 0x170 + 4 * mb_height for a DNxHR header past 68 rows |
//!
//! The frame size is not in the header: it is the CID's frame size (`dnxhddata.c`), or for DNxHR
//! the macroblock count times the CID's packet scale, rounded to 4096 bytes, at least 8192.

use crate::error::{Result, Vc3Error};
use serde::{Deserialize, Serialize};

/// The smallest header: every field above and the scan indices of 68 macroblock rows.
pub const MIN_HEADER_SIZE: usize = 0x280;
/// The largest DNxHR header size the prefix may announce (`dnxhddata.h`).
pub const MAX_HR_HEADER_SIZE: usize = 0x2170;
/// Header prefix of a DNxHD frame.
pub const DNXHD_HEADER_PREFIX: [u8; 5] = [0x00, 0x00, 0x02, 0x80, 0x01];
/// Header prefix of a DNxHD 4:4:4 frame.
pub const DNXHD_444_HEADER_PREFIX: [u8; 5] = [0x00, 0x00, 0x02, 0x80, 0x02];

/// Macroblock rows that fit the scan-index table of a 0x280-byte header.
const MAX_SHORT_HEADER_MB_ROWS: u32 = 68;
const MB_SCAN_INDEX_OFFSET: usize = 0x170;

/// The 5-byte header prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HeaderPrefix {
    /// `00 00 02 80 01`.
    Dnxhd,
    /// `00 00 02 80 02`.
    Dnxhd444,
    /// `00 00 hh hh 03`, `hhhh` the header size.
    Dnxhr { header_size: u16 },
}

/// The header prefix at the start of `data`, if it is one (`ff_dnxhd_parse_header_prefix`).
pub fn parse_header_prefix(data: &[u8]) -> Option<HeaderPrefix> {
    let p: [u8; 5] = data.get(..5)?.try_into().ok()?;
    if p == DNXHD_HEADER_PREFIX {
        return Some(HeaderPrefix::Dnxhd);
    }
    if p == DNXHD_444_HEADER_PREFIX {
        return Some(HeaderPrefix::Dnxhd444);
    }
    let size = u16::from_be_bytes([p[2], p[3]]);
    let hr = p[0] == 0
        && p[1] == 0
        && p[4] == 3
        && (MIN_HEADER_SIZE..=MAX_HR_HEADER_SIZE).contains(&(size as usize))
        && size.is_multiple_of(4);
    hr.then_some(HeaderPrefix::Dnxhr { header_size: size })
}

/// One row of FFmpeg's `dnxhddata.c` CID table: what the header does not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CidEntry {
    pub cid: u32,
    /// Coded width / height; 0 for DNxHR (from the header).
    pub width: u32,
    pub height: u32,
    /// Bytes of a frame (both fields when interlaced); 0 for DNxHR.
    pub frame_size: u32,
    /// Bytes of one coding unit (a field when interlaced); 0 for DNxHR.
    pub coding_unit_size: u32,
    pub interlaced: bool,
    pub is_444: bool,
    /// Fixed bit depth; `None` when the header's bit depth is used (DNxHR 444 / HQX).
    pub bit_depth: Option<u8>,
    /// DNxHR bytes per macroblock as num / den; `None` for DNxHD.
    pub packet_scale: Option<(u32, u32)>,
}

const fn hd(cid: u32, w: u32, h: u32, fs: u32, cu: u32, il: bool, depth: u8) -> CidEntry {
    CidEntry {
        cid,
        width: w,
        height: h,
        frame_size: fs,
        coding_unit_size: cu,
        interlaced: il,
        is_444: false,
        bit_depth: Some(depth),
        packet_scale: None,
    }
}

const fn hr(cid: u32, is_444: bool, depth: Option<u8>, scale: u32) -> CidEntry {
    CidEntry {
        cid,
        width: 0,
        height: 0,
        frame_size: 0,
        coding_unit_size: 0,
        interlaced: false,
        is_444,
        bit_depth: depth,
        packet_scale: Some((scale, 255)),
    }
}

/// FFmpeg `dnxhddata.c` `dnxhd_cid_table`.
pub const CID_TABLE: [CidEntry; 20] = [
    hd(1235, 1920, 1080, 917504, 917504, false, 10),
    hd(1237, 1920, 1080, 606208, 606208, false, 8),
    hd(1238, 1920, 1080, 917504, 917504, false, 8),
    hd(1241, 1920, 1080, 917504, 458752, true, 10),
    hd(1242, 1920, 1080, 606208, 303104, true, 8),
    hd(1243, 1920, 1080, 917504, 458752, true, 8),
    hd(1244, 1440, 1080, 606208, 303104, true, 8),
    hd(1250, 1280, 720, 458752, 458752, false, 10),
    hd(1251, 1280, 720, 458752, 458752, false, 8),
    hd(1252, 1280, 720, 303104, 303104, false, 8),
    hd(1253, 1920, 1080, 188416, 188416, false, 8),
    CidEntry {
        is_444: true,
        ..hd(1256, 1920, 1080, 1835008, 1835008, false, 10)
    },
    hd(1258, 960, 720, 212992, 212992, false, 8),
    hd(1259, 1440, 1080, 417792, 417792, false, 8),
    hd(1260, 1440, 1080, 835584, 417792, true, 8),
    hr(1270, true, None, 57344),
    hr(1271, false, None, 28672),
    hr(1272, false, Some(8), 28672),
    hr(1273, false, Some(8), 18944),
    hr(1274, false, Some(8), 5888),
];

/// The CID table row of `cid` (`ff_dnxhd_get_cid_table`).
pub fn cid_entry(cid: u32) -> Option<&'static CidEntry> {
    CID_TABLE.iter().find(|e| e.cid == cid)
}

/// Compression ID: a DNxHD CID of the table, one of the five DNxHR profiles, or unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompId {
    /// A fixed-size DNxHD CID of the table (1235..=1260).
    Dnxhd(u32),
    /// DNxHR 444 (CID 1270)
    Dnxhr444,
    /// DNxHR HQX (CID 1271)
    DnxhrHqx,
    /// DNxHR HQ (CID 1272)
    DnxhrHq,
    /// DNxHR SQ (CID 1273)
    DnxhrSq,
    /// DNxHR LB (CID 1274)
    DnxhrLb,
    /// Not in FFmpeg's CID table.
    Other(u32),
}

impl CompId {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1270 => Self::Dnxhr444,
            1271 => Self::DnxhrHqx,
            1272 => Self::DnxhrHq,
            1273 => Self::DnxhrSq,
            1274 => Self::DnxhrLb,
            v if cid_entry(v).is_some() => Self::Dnxhd(v),
            other => Self::Other(other),
        }
    }

    /// The raw compression ID.
    pub fn cid(self) -> u32 {
        match self {
            Self::Dnxhr444 => 1270,
            Self::DnxhrHqx => 1271,
            Self::DnxhrHq => 1272,
            Self::DnxhrSq => 1273,
            Self::DnxhrLb => 1274,
            Self::Dnxhd(v) | Self::Other(v) => v,
        }
    }

    /// Profile name (FFmpeg `dnxhd_get_profile`: every fixed CID is the one DNxHD profile).
    pub fn name(self) -> &'static str {
        match self {
            Self::Dnxhd(_) => "DNxHD",
            Self::DnxhrLb => "DNxHR LB",
            Self::DnxhrSq => "DNxHR SQ",
            Self::DnxhrHq => "DNxHR HQ",
            Self::DnxhrHqx => "DNxHR HQX",
            Self::Dnxhr444 => "DNxHR 444",
            Self::Other(_) => "DNxHD/HR (other)",
        }
    }

    /// True for the DNxHR profiles (resolution-independent, frame size from the MB count).
    pub fn is_dnxhr(self) -> bool {
        matches!(
            self,
            Self::DnxhrLb | Self::DnxhrSq | Self::DnxhrHq | Self::DnxhrHqx | Self::Dnxhr444
        )
    }

    /// The CID table row, if the CID is known.
    pub fn entry(self) -> Option<&'static CidEntry> {
        cid_entry(self.cid())
    }
}

/// Parsed DNxHD/DNxHR frame header.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameHeader {
    /// Byte offset of the header in the input buffer.
    pub offset: usize,
    /// Header prefix.
    pub prefix: HeaderPrefix,
    /// Compression ID.
    pub comp_id: CompId,
    /// Frame width in pixels: SPL, or the CID's coded width for a fixed-size CID.
    pub width: u32,
    /// Frame height in pixels: ALPF, doubled for an interlaced frame.
    pub height: u32,
    /// Interlaced (byte 5 bit 1): the frame is two coding units, one per field.
    pub interlaced: bool,
    /// Bits per component (8, 10, or 12).
    pub bits_per_component: u8,
    /// Chroma sampling: 444 or 422.
    pub chroma_sampling: u16,
    /// RGB (byte 0x2c bit 0, with 4:4:4 only).
    pub rgb: bool,
    /// Header bytes before the coded data: 0x280, or 0x170 + 4 * mb_height for a long DNxHR
    /// header.
    pub header_size: u32,
    /// Bytes of the frame from the CID table (`dnxhd_parser.c`). An unknown CID gives 0 from
    /// [`parse_frame_header`]; [`scan_segments`] then runs the frame to the next header.
    pub frame_size: u32,
    /// Number of horizontal macroblocks per row.
    pub mb_cols: u32,
    /// Macroblock rows of the frame (the header's per-field mb_height, doubled when interlaced).
    pub mb_rows: u32,
    /// Average bits per macroblock (frame size over the macroblock count).
    pub bits_per_mb: u32,
}

/// Frame size of a DNxHR CID (`ff_dnxhd_get_hr_frame_size`).
fn hr_frame_size(scale: (u32, u32), width: u32, height: u32) -> u32 {
    let mbs = u64::from(height.div_ceil(16)) * u64::from(width.div_ceil(16));
    let bytes = mbs * u64::from(scale.0) / u64::from(scale.1);
    let rounded = (bytes + 2048) / 4096 * 4096;
    rounded.max(8192).min(u64::from(u32::MAX)) as u32
}

/// Parse a single DNxHD/DNxHR frame header starting at `offset` in `data`.
pub fn parse_frame_header(data: &[u8], offset: usize) -> Result<FrameHeader> {
    let buf = data
        .get(offset..)
        .filter(|b| b.len() >= MIN_HEADER_SIZE)
        .ok_or(Vc3Error::UnexpectedEof(offset))?;
    let prefix = parse_header_prefix(buf).ok_or(Vc3Error::InvalidMagic(offset))?;
    let be16 = |at: usize| u16::from_be_bytes([buf[at], buf[at + 1]]) as u32;

    let interlaced = buf[5] & 2 != 0;
    let alpf = be16(0x18);
    let spl = be16(0x1a);
    let bits_per_component = match buf[0x21] >> 5 {
        1 => 8,
        2 => 10,
        3 => 12,
        _ => return Err(Vc3Error::Data("unknown bit depth indicator")),
    };
    let cid = u32::from_be_bytes([buf[0x28], buf[0x29], buf[0x2a], buf[0x2b]]);
    let comp_id = CompId::from_u32(cid);
    let entry = comp_id.entry();
    let is_444 = buf[0x2c] & 0x40 != 0;
    let rgb = is_444 && buf[0x2c] & 0x01 != 0;

    // A fixed-size CID codes its own width (DNx100 1440 / 960 are SPL subsampled to it).
    let width = match entry {
        Some(e) if e.width != 0 => e.width,
        _ => spl,
    };
    let mb_height = be16(0x16c);
    let mut height = alpf;
    if interlaced && alpf.div_ceil(16) == mb_height {
        height <<= 1;
    }
    let field_count = 1 + u32::from(interlaced);
    if mb_height * field_count > height.div_ceil(16) {
        return Err(Vc3Error::Data("mb_height larger than the picture"));
    }

    let long_hr = matches!(prefix, HeaderPrefix::Dnxhr { .. });
    let header_size = if mb_height > MAX_SHORT_HEADER_MB_ROWS {
        if !long_hr {
            return Err(Vc3Error::Data("mb_height past 68 without a DNxHR header"));
        }
        MB_SCAN_INDEX_OFFSET + 4 * mb_height as usize
    } else {
        MIN_HEADER_SIZE
    };
    if buf.len() < header_size {
        return Err(Vc3Error::UnexpectedEof(offset));
    }

    // The parser takes the size from the header's raw ALPF / SPL, as dnxhd_parser.c does.
    let frame_size = match entry {
        Some(e) => match e.packet_scale {
            Some(scale) => hr_frame_size(scale, spl, alpf),
            None => e.frame_size,
        },
        None => 0,
    };

    let mb_cols = width.div_ceil(16);
    let mb_rows = mb_height * field_count;

    let mut h = FrameHeader {
        offset,
        prefix,
        comp_id,
        width,
        height,
        interlaced,
        bits_per_component,
        chroma_sampling: if is_444 { 444 } else { 422 },
        rgb,
        header_size: header_size as u32,
        frame_size: 0,
        mb_cols,
        mb_rows,
        bits_per_mb: 0,
    };
    h.set_frame_size(frame_size);
    Ok(h)
}

impl FrameHeader {
    fn set_frame_size(&mut self, frame_size: u32) {
        self.frame_size = frame_size;
        let num_mb = u64::from(self.mb_cols) * u64::from(self.mb_rows);
        self.bits_per_mb = (u64::from(frame_size) * 8)
            .checked_div(num_mb)
            .unwrap_or(0)
            .min(u64::from(u32::MAX)) as u32;
    }
}

/// Scan `data` for all DNxHD/DNxHR frames and parse their headers. A frame runs for its CID's
/// frame size; a frame of an unknown CID runs to the next header (or the end of the data).
pub fn scan_segments(data: &[u8]) -> Vec<FrameHeader> {
    let mut headers: Vec<FrameHeader> = Vec::new();
    let mut i = 0;
    while i + MIN_HEADER_SIZE <= data.len() {
        let Ok(h) = parse_frame_header(data, i) else {
            i += 1;
            continue;
        };
        close_unsized(&mut headers, i);
        let advance = if h.frame_size > 0 {
            h.frame_size
        } else {
            h.header_size
        };
        i = i.saturating_add(advance as usize);
        headers.push(h);
    }
    close_unsized(&mut headers, data.len());
    headers
}

/// A last frame of unknown size runs to `end`.
fn close_unsized(headers: &mut [FrameHeader], end: usize) {
    if let Some(prev) = headers.last_mut() {
        if prev.frame_size == 0 {
            let size = end.saturating_sub(prev.offset).min(u32::MAX as usize) as u32;
            prev.set_frame_size(size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_returns_no_segments() {
        assert!(scan_segments(&[]).is_empty());
    }

    #[test]
    fn no_magic_returns_no_segments() {
        let data = [0xAA; 1280];
        assert!(scan_segments(&data).is_empty());
    }
}
