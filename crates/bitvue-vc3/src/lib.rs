//! VC-3 / DNxHD bitstream parser for bitvue.

pub mod error;
pub mod frames;
pub mod overlay_extraction;
pub mod segment;

pub use error::{Result, Vc3Error};
pub use frames::{extract_vc3_frames, ExtractResult, Vc3Frame};
pub use overlay_extraction::{
    decode_outcome, extract_mb_grid, frame_provenance, DecodeOutcome, MbGrid, Provenance,
    FRAME_TRAILER,
};
pub use segment::{
    cid_entry, parse_frame_header, parse_header_prefix, scan_segments, CidEntry, CompId,
    FrameHeader, HeaderPrefix, CID_TABLE, DNXHD_444_HEADER_PREFIX, DNXHD_HEADER_PREFIX,
};

#[cfg(test)]
bitvue_test_alloc::install!();
