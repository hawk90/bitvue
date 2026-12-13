//! The segmentation map a frame leaves in the reference slots (spec `SegmentIds` /
//! `SavedSegmentIds`, 7.20) and the one a later frame predicts from (`PrevSegmentIds`,
//! `load_previous_segment_ids`, 7.21 / 5.9.2).
//!
//! A block of a frame with `segmentation_update_map = 0`, or one with `seg_id_predicted = 1`
//! under `segmentation_temporal_update = 1`, reads no segment id: it takes [`get_segment_id`],
//! the smallest id of the previous map under the block (spec 5.11.21).

use super::CodingUnit;
use std::sync::Arc;

/// One segment id per 4x4 unit (`MiCols` x `MiRows`, row-major).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentMap {
    mi_cols: u32,
    mi_rows: u32,
    ids: Vec<u8>,
}

impl SegmentMap {
    /// A map of `mi_cols` x `mi_rows` zeros.
    pub fn zeros(mi_cols: u32, mi_rows: u32) -> Self {
        Self {
            mi_cols,
            mi_rows,
            ids: vec![0; mi_cols as usize * mi_rows as usize],
        }
    }

    /// `SegmentIds` after a frame's blocks are decoded (spec 5.11.5 `decode_block`): every block
    /// writes its `segment_id` over its 4x4 units, clipped to the frame. Units no block covered
    /// (a frame whose decode stopped early) stay 0.
    pub fn from_units(units: &[CodingUnit], mi_cols: u32, mi_rows: u32) -> Self {
        let mut map = Self::zeros(mi_cols, mi_rows);
        for cu in units {
            let (col, row) = (cu.x / 4, cu.y / 4);
            let col_end = (col + cu.width.div_ceil(4).max(1)).min(mi_cols);
            let row_end = (row + cu.height.div_ceil(4).max(1)).min(mi_rows);
            for r in row..row_end {
                let start = r as usize * mi_cols as usize;
                for c in col..col_end {
                    map.ids[start + c as usize] = cu.segment_id;
                }
            }
        }
        map
    }

    pub fn mi_cols(&self) -> u32 {
        self.mi_cols
    }

    pub fn mi_rows(&self) -> u32 {
        self.mi_rows
    }

    /// The id at 4x4 unit `(col, row)`; `None` outside the map.
    pub fn get(&self, col: u32, row: u32) -> Option<u8> {
        (col < self.mi_cols && row < self.mi_rows)
            .then(|| self.ids[row as usize * self.mi_cols as usize + col as usize])
    }
}

/// `get_segment_id()` (spec 5.11.21): the smallest id of `prev` over the block's 4x4 units
/// inside the frame (`xMis`/`yMis`), starting from 7. `prev = None` is a map of zeros (no map
/// was loaded, `setup_past_independence` / `load_previous_segment_ids`).
pub fn get_segment_id(
    prev: Option<&SegmentMap>,
    (mi_col, mi_row): (u32, u32),
    (bw4, bh4): (u32, u32),
    (mi_cols, mi_rows): (u32, u32),
) -> u8 {
    let x_mis = mi_cols.saturating_sub(mi_col).min(bw4);
    let y_mis = mi_rows.saturating_sub(mi_row).min(bh4);
    let mut seg = 7;
    for y in 0..y_mis {
        for x in 0..x_mis {
            let id = prev.map_or(0, |map| map.get(mi_col + x, mi_row + y).unwrap_or(0));
            seg = seg.min(id);
        }
    }
    seg
}

/// `load_previous_segment_ids()` (spec 7.21 / 5.9.2): the primary reference frame's saved map
/// when segmentation is on and that frame had the same `MiCols` x `MiRows`; otherwise `None`
/// (zeros). `saved`: `SavedSegmentIds[ref_frame_idx[primary_ref_frame]]`, `None` when that slot
/// holds zeros (segmentation off, or a frame that was not decoded) or the frame has no primary
/// reference frame (`setup_past_independence`).
pub fn load_previous_segment_ids(
    saved: Option<&Arc<SegmentMap>>,
    segmentation_enabled: bool,
    (mi_cols, mi_rows): (u32, u32),
) -> Option<Arc<SegmentMap>> {
    saved
        .filter(|map| segmentation_enabled && map.mi_cols == mi_cols && map.mi_rows == mi_rows)
        .cloned()
}

/// The map a frame saves (spec 7.20 `SavedSegmentIds = SegmentIds`): with segmentation on and
/// `segmentation_update_map = 0`, the previous map it was predicted from (spec 7.4 step 7, not
/// the per-block minimums); otherwise what its blocks wrote, which is all zeros when segmentation
/// is off (`None`).
pub fn saved_segment_ids(
    segmentation_enabled: bool,
    update_map: bool,
    prev: Option<&Arc<SegmentMap>>,
    units: &[CodingUnit],
    (mi_cols, mi_rows): (u32, u32),
) -> Option<Arc<SegmentMap>> {
    match (segmentation_enabled, update_map) {
        (false, _) => None,
        (true, false) => prev.cloned(),
        (true, true) => Some(Arc::new(SegmentMap::from_units(units, mi_cols, mi_rows))),
    }
}

#[cfg(test)]
#[path = "segment_map_test.rs"]
mod segment_map_test;
