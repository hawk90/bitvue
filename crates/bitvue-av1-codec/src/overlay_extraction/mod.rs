//! Overlay data extraction from AV1 bitstreams
//!
//! This module provides functions to extract QP heatmap, motion vector,
//! and pixel information data for visualization overlays and tooltips.
//!
//! ## Implementation Status (v0.3.x) ✅ COMPLETE
//!
//! **Real Data Extraction**:
//! - ✅ Parse tile groups from OBU data (cached)
//! - ✅ Parse partition trees using symbol decoder
//! - ✅ Extract prediction modes from bitstream (actual modes from coding units)
//! - ✅ Extract motion vectors for INTER blocks (quarter-pel precision from coding units)
//! - ✅ Extract QP values from coding units (with fallback to base_q_idx)
//! - ✅ Extract transform sizes from coding units (Tx4x4 to Tx64x64)
//!
//! ## Performance Optimizations (v0.3.1)
//!
//! - **Single-pass OBU parsing**: Parse OBUs once and cache results
//! - **Arc-based sharing**: Avoid unnecessary data copies
//! - **Lazy evaluation**: Only parse what's needed
//! - **Efficient lookups**: Use iterators for OBA traversal
//! - **Thread-safe LRU caching**: Cache parsed coding units per frame
//!
//! ## Error Handling Strategy
//!
//! Extraction functions never invent data. A frame whose tile data cannot be decoded (no tile,
//! or a tile too small to hold a symbol) is an `Err`; a frame whose decode stops early yields a
//! grid whose remaining cells are marked missing. [`frame_provenance`] says whether the decoded
//! part can be trusted.

mod cache;
#[cfg(test)]
mod cdef_oracle_test;
pub(crate) mod cu_parser;
pub use cu_parser::MAX_FRAME_LUMA_SAMPLES;
mod bit_extractor;
pub(crate) mod cu_spatial_index;
mod deblocking;
mod energy_extractor;
#[cfg(test)]
mod grid_golden_test;
mod grid_spec;
mod mv_extractor;
mod parser;
mod partition;
mod provenance;
mod qp_extractor;
mod stream_analyzer;
mod stream_state;

/// Cell size of the MV, energy and bit grids (and the largest QP cell): one cell per 64x64 pixels,
/// the largest common superblock, where a value per cell is a per-region summary.
///
/// The prediction mode and transform grids use `bitvue_engine::limits::AV1_BLOCK_SIZE` (16)
/// instead: their values belong to individual blocks, which a 64-pixel cell would merge. The two
/// sizes are deliberate; one size for all would change the resolution the overlays show (#557).
pub const OVERLAY_BLOCK_SIZE: u32 = 64;

// Re-export public API
pub use bit_extractor::{bit_grid_from_units, extract_bit_grid_from_parsed, BitGrid};
pub use cache::ParsedCodingUnits;
pub use cu_parser::{parse_all_coding_units, parse_coding_units_checked};
pub use deblocking::{extract_deblocking_data_from_parsed, DeblockingData, DeblockingEdge};
pub use energy_extractor::{extract_energy_grid_from_parsed, EnergyGrid};
pub use mv_extractor::{extract_mv_grid, extract_mv_grid_from_parsed};
pub use parser::{FrameDimensions, FrameTypeInfo, ObuRef, ParsedFrame};
pub use partition::{
    extract_partition_grid, extract_partition_grid_from_parsed, extract_prediction_mode_grid,
    extract_prediction_mode_grid_from_parsed, extract_transform_grid,
    extract_transform_grid_from_parsed, PredictionModeGrid, TransformGrid,
};
pub use provenance::{frame_provenance, DecodeOutcome, Provenance};
pub use qp_extractor::{extract_qp_grid, extract_qp_grid_from_parsed};
pub use stream_analyzer::{find_sequence_header, StreamAnalyzer};
pub use stream_state::StreamDecodeState;

// Test utilities (only available in tests)
#[cfg(test)]
pub use cache::{clear_cu_cache, cu_cache_size};

// Re-export Obu for public API
pub use crate::obu::Obu;
