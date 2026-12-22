//! Overlay data extraction from H.264/AVC bitstreams
//!
//! This module provides functions to extract QP heatmap, motion vector,
//! and macroblock information for visualization overlays.
//!
//! Only what the slice-data walk actually read is reported: a macroblock it did not reach has
//! no value in any grid, and [`frame_provenance`] says whether the picture was read completely
//! (Verified), in part (Unverified) or not at all (Scaffold) (#1130). What the walk reads is in
//! `slice_mbs`.
//!
//! ## Data Flow
//!
//! 1. **NAL Units** → find_nal_units() → Vec<NalUnit>
//! 2. **Slice Data** → slice-data walk → macroblocks by address + DecodeOutcome
//! 3. **Macroblocks** → extract_*_grid() → overlay grids

mod cabac;
mod cabac_init;
mod cabac_mb;
mod cavlc;
mod grids;
mod slice_mbs;
mod types;

#[cfg(test)]
mod cabac_table_tests;
#[cfg(test)]
mod cavlc_table_tests;
#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod jm_oracle_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod walk_tests;

pub use bitvue_engine::decode_provenance::{DecodeOutcome, Provenance};
pub use grids::{
    decode_outcome, extract_mb_type_grid, extract_mv_grid, extract_partition_grid,
    extract_prediction_mode_grid, extract_qp_grid, extract_ref_idx_grid, frame_provenance,
    picture_slices, SliceMacroblocks,
};
pub use types::{Macroblock, MbType, MotionVector};
