//! Overlay data of VC-3 / DNxHD frames: the coded size of each macroblock row.
//!
//! There is no local copy of SMPTE ST 2019-1. The layout below is the one FFmpeg's decoder reads
//! (`libavcodec/dnxhddec.c`), and every frame in `test_data` (DNxHR LB, SQ, HQX, 444, a long
//! DNxHR header) follows it:
//!
//! - The header holds one 32-bit macroblock scan index per macroblock row from byte 0x170
//!   (`mb_scan_index`). Row `r`'s data starts `mb_scan_index[r]` bytes after the header
//!   ([`FrameHeader::header_size`]): FFmpeg's `decode_row` reads it from there.
//! - The frame ends with the four bytes `60 0D C0 DE` at its CID frame size (FFmpeg's encoder
//!   writes them; FFmpeg's decoder does not check them).
//! - Each row starts on a 4-byte boundary (FFmpeg's encoder pads each row to 32 bits).
//!
//! The coded size of row `r` is from its scan index to row `r + 1`'s. The last row's end is not
//! signalled: its size runs to the trailer and includes the padding that fills the frame to its
//! CID frame size. A row gets a size only when it starts on a 4-byte boundary after the previous
//! row's start and before its end, and its end (the next row's start, or the trailer, which must
//! be there) is on a 4-byte boundary no later than the trailer. A wrong scan index so takes the size of the two rows
//! it bounds, and of the next row when it lands past that row's start.
//!
//! The frame's [`Provenance`] counts macroblock rows: [`Provenance::Verified`] when every row
//! has a size, the first row starts right after the header and the trailer is where the CID
//! frame size puts it, so the rows account for the frame exactly; [`Provenance::Unverified`]
//! when some row has none; [`Provenance::Scaffold`] when no row has one. No macroblock is
//! decoded: the size of a macroblock inside a row is never known (`None`), and a changed bit
//! inside a row's data changes nothing this reads.
//!
//! An interlaced frame is two coding units, each with its own header and scan index table; only
//! the first header is read, so no row of an interlaced frame gets a size. A frame of a CID
//! outside the table has no frame size to check the trailer against, and no row gets one either.

use crate::frames::Vc3Frame;
use crate::segment::{parse_frame_header, FrameHeader};
pub use bitvue_engine::decode_provenance::{DecodeOutcome, Provenance};
use bitvue_engine::limits::MAX_GRID_BLOCKS;
use serde::{Deserialize, Serialize};

/// The four bytes that end a frame.
pub const FRAME_TRAILER: [u8; 4] = [0x60, 0x0D, 0xC0, 0xDE];

/// Byte offset of the macroblock scan index table in the header.
const MB_SCAN_INDEX_OFFSET: usize = 0x170;

/// Macroblock grid with the coded size of each macroblock row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MbGrid {
    pub cols: u32,
    pub rows: u32,
    /// Coded bits of each macroblock row (`rows` entries), `None` for a row without a size (see
    /// the module documentation). The last row's includes the frame's end padding.
    pub row_bits: Vec<Option<u64>>,
    /// Coded bits of each macroblock (cols x rows, row-major): always `None`, no macroblock being
    /// decoded.
    pub bits: Vec<Option<u32>>,
}

/// What the scan index table says about a frame.
struct RowWalk {
    header: FrameHeader,
    /// Bytes of each row, `None` where the table is not consistent.
    row_bytes: Vec<Option<u64>>,
    /// The first row starts right after the header.
    end_conformant: bool,
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// `None` when `frame` has no header in `data`, or its grid is empty or over
/// [`MAX_GRID_BLOCKS`].
fn walk_rows(data: &[u8], frame: &Vc3Frame) -> Option<RowWalk> {
    let header = parse_frame_header(data, frame.offset).ok()?;
    let rows = header.mb_rows as usize;
    let total = u64::from(header.mb_cols) * u64::from(header.mb_rows);
    if total == 0 || total > MAX_GRID_BLOCKS as u64 {
        return None;
    }
    let mut walk = RowWalk {
        row_bytes: vec![None; rows],
        end_conformant: false,
        header,
    };
    let h = &walk.header;
    if h.interlaced {
        return Some(walk);
    }
    let start = h.header_size as usize;
    // A CID of the table gives at least 8192 bytes; a CID outside it gives 0, where no row fits.
    let frame_size = h.frame_size as usize;
    let coded_end = frame_size.saturating_sub(FRAME_TRAILER.len());
    // The frame's bytes that are in `data` (the header, at least, is).
    let frame_data = &data[frame.offset..data.len().min(frame.offset.saturating_add(frame_size))];
    let trailer = frame_data.get(coded_end..frame_size) == Some(&FRAME_TRAILER[..]);
    // Row starts from the frame start; the table is inside the header parse_frame_header read.
    let starts: Vec<usize> = (0..rows)
        .map_while(|r| be32(frame_data, MB_SCAN_INDEX_OFFSET + 4 * r))
        .map(|i| start.saturating_add(i as usize))
        .collect();
    for (r, &s) in starts.iter().enumerate() {
        let end = match starts.get(r + 1) {
            Some(&next) => next,
            None if trailer => coded_end,
            None => continue,
        };
        let after_previous = r == 0 || starts[r - 1] < s;
        if s % 4 == 0 && end % 4 == 0 && after_previous && s < end && end <= coded_end {
            walk.row_bytes[r] = Some((end - s) as u64);
        }
    }
    // The trailer is checked with the last row, whose end it is.
    walk.end_conformant = starts.first() == Some(&start);
    Some(walk)
}

/// What the scan index table gave of `frame`, in macroblock rows; `None` when `frame` has no
/// header in `data` (the buffer it was extracted from), or its grid is empty or over the grid
/// limit.
pub fn decode_outcome(data: &[u8], frame: &Vc3Frame) -> Option<DecodeOutcome> {
    let w = walk_rows(data, frame)?;
    Some(DecodeOutcome {
        units_total: w.row_bytes.len() as u32,
        units_decoded: w.row_bytes.iter().filter(|r| r.is_some()).count() as u32,
        end_conformant: w.end_conformant,
    })
}

/// The [`Provenance`] of the frame's grid (see the module documentation).
pub fn frame_provenance(data: &[u8], frame: &Vc3Frame) -> Provenance {
    decode_outcome(data, frame).map_or(Provenance::Scaffold, |o| o.provenance())
}

/// Macroblock grid of `frame` with the coded size of each row, from the header's scan index
/// table (`data` is the buffer `frame` was extracted from). `None` as [`decode_outcome`].
pub fn extract_mb_grid(data: &[u8], frame: &Vc3Frame) -> Option<MbGrid> {
    let w = walk_rows(data, frame)?;
    let (cols, rows) = (w.header.mb_cols, w.header.mb_rows);
    Some(MbGrid {
        cols,
        rows,
        row_bits: w.row_bytes.iter().map(|b| b.map(|b| b * 8)).collect(),
        bits: vec![None; cols as usize * rows as usize],
    })
}
