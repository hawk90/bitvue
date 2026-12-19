//! AVS3 / IEEE 1857.10 bitstream parser for bitvue.
//!
//! Provides bitstream parsing for AVS3 (also known as GB/T 33475.3 and
//! IEEE 1857.10), the third-generation Audio Video Standard from China.
//!
//! # Supported capabilities
//!
//! - Start-code (NAL-unit) scanning (0x000001xx prefix)
//! - Sequence Header parsing (uavs3d `dec_parse_sqh` syntax; the High profiles' tools are not
//!   read)
//! - I-picture and P/B-picture header parsing against the sequence header in force
//! - Frame extraction with accurate offsets and sizes
//! - CTU QP grid: the picture QP where `fixed_picture_qp_flag` fixes it, missing otherwise
//!
//! # Note on AEC decoding
//!
//! Per-CTU syntax elements need AVS3's AEC (Adaptive Entropy Coding, a CABAC variant), which is
//! not implemented: no patch data is decoded, so every frame's provenance is Scaffold and
//! nothing else per CTU is shown.
//!
//! # Example
//!
//! ```no_run
//! use bitvue_avs3::extract_avs3_frames;
//!
//! let data: &[u8] = &[/* AVS3 bitstream */];
//! let result = extract_avs3_frames(data, 0).unwrap();
//!
//! println!("Found {} frames", result.frames.len());
//! if let Some(seq) = &result.sequence_header {
//!     println!("{}×{} {:?}", seq.width, seq.height, seq.profile);
//! }
//! ```

pub mod bitreader;
pub mod error;
pub mod frames;
pub mod nal;
pub mod overlay_extraction;
pub mod picture_header;
pub mod sequence_header;
pub mod syntax;

// ── Top-level re-exports ──────────────────────────────────────────────────────

pub use bitreader::BitReader;
pub use error::{Avs3Error, Result};
pub use frames::{extract_avs3_frames, Avs3Frame, ExtractResult};
pub use nal::{scan_nal_units, NalUnit, Sci};
pub use overlay_extraction::{
    decode_outcome, extract_qp_grid, frame_provenance, Avs3QpGrid, DecodeOutcome, Provenance,
};
pub use picture_header::{
    parse_i_picture_header, parse_pb_picture_header, AlfPictureParams, PictureCoding,
    PictureHeader, PictureType,
};
pub use sequence_header::{
    frame_rate_from_code, parse_sequence_header, Avs3Profile, ChromaFormat, RefPicList,
    SequenceHeader, SequenceTools,
};
pub use syntax::{picture_header_syntax, sequence_header_syntax};

#[cfg(test)]
mod tests;

#[cfg(test)]
bitvue_test_alloc::install!();
