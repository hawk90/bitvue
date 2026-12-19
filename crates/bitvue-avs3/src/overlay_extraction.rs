//! AVS3 overlay data: the QP grid, in CTUs of the sequence header's largest CU size.
//!
//! This crate reads the sequence and picture headers only: no patch header and no patch data
//! (AEC) is decoded. So no CTU of a picture is decoded, every frame's [`frame_provenance`] is
//! [`Provenance::Scaffold`], and nothing is filled in for what was not (#1133, lesson L3). The QP
//! grid holds only what the picture header determines:
//!
//! - With `fixed_picture_qp_flag` 1 every patch takes `picture_qp` with its fixed QP flag set,
//!   and no LCU reads a QP delta, so every CTU's QP is `picture_qp`, clipped to
//!   `0..=63 + 8 * (BitDepth - 8)` (uavs3d `dec_parse_patch_header`, the LCU loop of
//!   `uavs3d.c`; BitDepth 10 when `encoding_precision` is 2, else 8).
//! - Otherwise each patch header carries its own QP and the LCUs may carry deltas: every CTU's QP
//!   is missing (`None`).
//!
//! An honest Verified needs the patches decoded: the end check would be the patch's AEC
//! termination at the next start code.

use crate::frames::Avs3Frame;
use crate::sequence_header::SequenceHeader;
pub use bitvue_engine::decode_provenance::{DecodeOutcome, Provenance};
use bitvue_engine::limits::MAX_GRID_BLOCKS;
use serde::{Deserialize, Serialize};

/// QP grid: the QP of each CTU, `None` where the picture header does not determine it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Avs3QpGrid {
    pub grid_w: u32,
    pub grid_h: u32,
    /// CTU size in luma samples (the sequence's largest CU, 32..=128).
    pub ctu_size: u32,
    /// QP per CTU (row-major, length = grid_w * grid_h).
    pub qp: Vec<Option<u8>>,
}

/// The CTU grid of the sequence: (columns, rows, CTU size). `None` without a sequence header,
/// an empty picture, an unknown CTU size, or more CTUs than [`MAX_GRID_BLOCKS`].
fn ctu_grid(seq: Option<&SequenceHeader>) -> Option<(u32, u32, u32)> {
    let seq = seq?;
    let ctu = seq.ctu_size()?;
    if seq.width == 0 || seq.height == 0 {
        return None;
    }
    let (w, h) = (seq.width.div_ceil(ctu), seq.height.div_ceil(ctu));
    (u64::from(w) * u64::from(h) <= MAX_GRID_BLOCKS as u64).then_some((w, h, ctu))
}

/// The QP of every CTU of `frame` when its picture header fixes it (see the module
/// documentation).
fn fixed_qp(frame: &Avs3Frame, seq: &SequenceHeader) -> Option<u8> {
    if frame.fixed_picture_qp != Some(true) {
        return None;
    }
    let max = 63 + if seq.encoding_precision == 2 { 16 } else { 0 };
    frame.qp.map(|qp| qp.min(max))
}

/// What was decoded of `frame`, in CTUs: nothing (see the module documentation). `None` as for
/// the grid.
pub fn decode_outcome(frame: &Avs3Frame, seq: Option<&SequenceHeader>) -> Option<DecodeOutcome> {
    let _ = frame;
    let (w, h, _) = ctu_grid(seq)?;
    Some(DecodeOutcome {
        units_total: w * h,
        units_decoded: 0,
        end_conformant: false,
    })
}

/// The [`Provenance`] of the frame's grid: always [`Provenance::Scaffold`], no patch data being
/// decoded.
pub fn frame_provenance(frame: &Avs3Frame, seq: Option<&SequenceHeader>) -> Provenance {
    decode_outcome(frame, seq).map_or(Provenance::Scaffold, |o| o.provenance())
}

/// QP grid of `frame` under the sequence header `seq` (see the module documentation). `None`
/// when there is no CTU grid.
pub fn extract_qp_grid(frame: &Avs3Frame, seq: Option<&SequenceHeader>) -> Option<Avs3QpGrid> {
    let (grid_w, grid_h, ctu_size) = ctu_grid(seq)?;
    // `Some` only when fixed_picture_qp_flag sets every patch's and so every LCU's QP.
    let qp = seq.and_then(|s| fixed_qp(frame, s));
    let cells = (grid_w * grid_h) as usize;
    Some(Avs3QpGrid {
        grid_w,
        grid_h,
        ctu_size,
        qp: vec![qp; cells], // fill-lint: allow (patch_header: fixed_picture_qp_flag 1 → patch_qp = picture_qp, no lcu_qp_delta)
    })
}
