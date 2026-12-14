//! Temporal candidates a block takes from the projected field.

use super::project::{mv_projection, ProjectedMotionField};
use crate::tile::coding_unit::MotionVector;

/// dav1d `add_temporal_candidate` + its call site's main grid scan (`refmvs.c:193-237`,
/// `416-431`) -- the *second* (and only value-changing) `mv_projection`, using the current
/// block's own ref's `pocdiff` as numerator against the cell's stored `ref2ref` denominator.
/// Returns weight-2 candidates (spec: real dav1d dedups exact-MV matches by bumping weight
/// instead of pushing a duplicate -- callers should do the same, matching this crate's existing
/// `single_ref_mv_stack`/`push_mv_candidate` dedup behavior for spatial candidates).
///
/// `x8_start`/`y8_start`/`w8`/`h8`: the current block's footprint in 8x8 units (`by4>>1`/`bx4>>1`/
/// `imin((w4+1)>>1,8)`/`imin((h4+1)>>1,8)`, `refmvs.c:420-424`). `step_h`/`step_v`: `2` for blocks
/// >=16 4x4-units wide/tall, else `1` (`refmvs.c:423`).
///
/// Block geometry for [`add_temporal_candidates`], in 4x4 units (dav1d `dav1d_refmvs_find`'s
/// `bx4`/`by4`/`bw4`/`bh4`, the tile-clipped `w4`/`h4` and the tile end).
#[derive(Debug, Clone, Copy)]
pub struct TemporalBlock {
    pub bx4: u32,
    pub by4: u32,
    pub bw4: u32,
    pub bh4: u32,
    pub w4: u32,
    pub h4: u32,
    pub col_start: u32,
    pub col_end: u32,
    pub row_end: u32,
}

/// dav1d `fix_mv_precision`: rounds a projected MV to the frame's MV precision.
pub fn fix_mv_precision(
    mv: MotionVector,
    allow_high_precision_mv: bool,
    force_integer_mv: bool,
) -> MotionVector {
    let neg = |v: i32| i32::from(v < 0);
    if force_integer_mv {
        MotionVector {
            x: (mv.x + neg(mv.x) + 3) & !7,
            y: (mv.y + neg(mv.y) + 3) & !7,
        }
    } else if !allow_high_precision_mv {
        MotionVector {
            x: (mv.x + neg(mv.x)) & !1,
            y: (mv.y + neg(mv.y)) & !1,
        }
    } else {
        mv
    }
}

/// Every temporal sample dav1d takes for a block (`refmvs.c:416-452`): the main grid over the
/// block's own footprint, then -- for blocks with `2 <= min(bw4,bh4)` and `max(bw4,bh4) < 16` --
/// up to three more just below and to the right (clamped to the tile and the current 64x64).
/// Returns the projected MVs in sample order, each with whether it is the block's own top-left
/// sample (the one that feeds `globalmv_ctx`).
pub fn add_temporal_candidates(
    projected: &ProjectedMotionField,
    pocdiff_ref0: i32,
    block: TemporalBlock,
) -> Vec<(MotionVector, bool)> {
    temporal_sample_positions(block)
        .into_iter()
        .filter_map(|(x8, y8, first)| {
            projected
                .get(x8, y8)
                .map(|cell| (mv_projection(cell.mv, pocdiff_ref0, cell.ref2ref), first))
        })
        .collect()
}

/// The 8x8-grid cells dav1d samples for a block (`refmvs.c:416-452`), as `(x8, y8, is_the_block's_
/// own_top_left_sample)`: the main grid over the block's footprint, then -- for blocks with
/// `2 <= min(bw4,bh4)` and `max(bw4,bh4) < 16` -- up to three more just below and to the right
/// (clamped to the tile and the current 64x64).
fn temporal_sample_positions(block: TemporalBlock) -> Vec<(u32, u32, bool)> {
    let TemporalBlock {
        bx4,
        by4,
        bw4,
        bh4,
        w4,
        h4,
        col_start,
        col_end,
        row_end,
    } = block;
    let (bx8, by8) = (bx4 >> 1, by4 >> 1);
    let step_h = if bw4 >= 16 { 2 } else { 1 };
    let step_v = if bh4 >= 16 { 2 } else { 1 };
    let w8 = ((w4 + 1) >> 1).min(8);
    let h8 = ((h4 + 1) >> 1).min(8);
    let mut out = Vec::new();
    let mut y = 0;
    while y < h8 {
        let mut x = 0;
        while x < w8 {
            out.push((bx8 + x, by8 + y, x == 0 && y == 0));
            x += step_h;
        }
        y += step_v;
    }
    if bw4.min(bh4) >= 2 && bw4.max(bh4) < 16 {
        let (bh8, bw8) = (bh4 >> 1, bw4 >> 1);
        let has_bottom = by8 + bh8 < (row_end >> 1).min((by8 & !7) + 8);
        if has_bottom && bx8 > (col_start >> 1).max(bx8 & !7) {
            out.push((bx8 - 1, by8 + bh8, false));
        }
        if bx8 + bw8 < (col_end >> 1).min((bx8 & !7) + 8) {
            if has_bottom {
                out.push((bx8 + bw8, by8 + bh8, false));
            }
            if by8 + bh8 - 1 < (row_end >> 1).min((by8 & !7) + 8) {
                out.push((bx8 + bw8, by8 + bh8 - 1, false));
            }
        }
    }
    out
}

/// Compound counterpart of [`add_temporal_candidates`] -- dav1d `add_temporal_candidate`'s
/// `ref.ref[1] != -1` branch: the *same* grid cell is projected against **both** references'
/// `pocdiff` and pushed as one joint pair. Same sample positions as the single-reference case.
pub fn add_temporal_compound_candidates(
    projected: &ProjectedMotionField,
    pocdiff_ref0: i32,
    pocdiff_ref1: i32,
    block: TemporalBlock,
) -> Vec<[MotionVector; 2]> {
    temporal_sample_positions(block)
        .into_iter()
        .filter_map(|(x8, y8, _)| {
            projected.get(x8, y8).map(|cell| {
                [
                    mv_projection(cell.mv, pocdiff_ref0, cell.ref2ref),
                    mv_projection(cell.mv, pocdiff_ref1, cell.ref2ref),
                ]
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Spec 7.10.2.5 (temporal scan) and 7.10.2.6 (temporal sample), positions only: the main grid
    /// over `Min(bh4, 16)` x `Min(bw4, 16)` in steps of 2 or 4, then `tplSamplePos` for blocks with
    /// both sides in `8..64` pixels, each kept when `check_sb_border` and `is_inside` (the tile)
    /// pass. A sample is at `((MiRow + deltaRow) | 1, (MiCol + deltaCol) | 1)`, i.e. its 8x8 cell.
    /// Written from the spec text, not from dav1d's 8x8 formulation that production ports.
    fn spec_positions(b: TemporalBlock, row_start: u32) -> Vec<(u32, u32, bool)> {
        let (mi_row, mi_col) = (i64::from(b.by4), i64::from(b.bx4));
        let (bw4, bh4) = (i64::from(b.bw4), i64::from(b.bh4));
        let is_inside = |r: i64, c: i64| {
            c >= i64::from(b.col_start)
                && c < i64::from(b.col_end)
                && r >= i64::from(row_start)
                && r < i64::from(b.row_end)
        };
        let mut out = Vec::new();
        let mut sample = |dr: i64, dc: i64| {
            let (r, c) = ((mi_row + dr) | 1, (mi_col + dc) | 1);
            if is_inside(r, c) {
                out.push(((c >> 1) as u32, (r >> 1) as u32, dr == 0 && dc == 0));
            }
        };
        let step_w4 = if bw4 >= 16 { 4 } else { 2 };
        let step_h4 = if bh4 >= 16 { 4 } else { 2 };
        let mut dr = 0;
        while dr < bh4.min(16) {
            let mut dc = 0;
            while dc < bw4.min(16) {
                sample(dr, dc);
                dc += step_w4;
            }
            dr += step_h4;
        }
        if (2..16).contains(&bh4) && (2..16).contains(&bw4) {
            for (dr, dc) in [(bh4, -2), (bh4, bw4), (bh4 - 2, bw4)] {
                let (row, col) = ((mi_row & 15) + dr, (mi_col & 15) + dc);
                if (0..16).contains(&row) && (0..16).contains(&col) {
                    sample(dr, dc);
                }
            }
        }
        out
    }

    /// Block sizes in 4x4 units (every AV1 block size).
    const SIZES4: [(u32, u32); 22] = [
        (1, 1),
        (1, 2),
        (2, 1),
        (2, 2),
        (2, 4),
        (4, 2),
        (4, 4),
        (4, 8),
        (8, 4),
        (8, 8),
        (8, 16),
        (16, 8),
        (16, 16),
        (16, 32),
        (32, 16),
        (32, 32),
        (1, 4),
        (4, 1),
        (2, 8),
        (8, 2),
        (4, 16),
        (16, 4),
    ];

    /// A block aligned to its own size inside a tile of whole 64x64 superblocks whose right and
    /// bottom edges may be cut by the frame (an even number of 4x4 units, as `MiCols`/`MiRows`).
    fn block(size: usize, x: u32, y: u32, tile: (u32, u32), cut: (u32, u32)) -> TemporalBlock {
        let (bw4, bh4) = SIZES4[size];
        let (col_start, row_start) = (tile.0 * 16, tile.1 * 16);
        let (bx4, by4) = (col_start + x * bw4 % 64, row_start + y * bh4 % 64);
        // The frame may end anywhere after the block's first 8x8 cell (MiCols is even).
        let col_end = (bx4 & !1) + 2 + 2 * cut.0;
        let row_end = (by4 & !1) + 2 + 2 * cut.1;
        TemporalBlock {
            bx4,
            by4,
            bw4,
            bh4,
            w4: bw4.min(16).min(col_end - bx4),
            h4: bh4.min(16).min(row_end - by4),
            col_start,
            col_end,
            row_end,
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4000))]

        /// Differential: dav1d's 8x8 formulation (production) against the spec's 4x4 one.
        #[test]
        fn sample_positions_match_the_spec_temporal_scan(
            size in 0..SIZES4.len(),
            x in 0u32..64,
            y in 0u32..64,
            tile in (0u32..3, 0u32..3),
            cut in (0u32..40, 0u32..40),
        ) {
            let b = block(size, x, y, tile, cut);
            prop_assert_eq!(temporal_sample_positions(b), spec_positions(b, tile.1 * 16), "{:?}", b);
        }
    }

    /// The right-hand sample one row above the bottom (`by8 + bh8 - 1`) is dropped when the block
    /// runs past the tile's last row, while the main grid still covers the rows inside it.
    #[test]
    fn the_right_samples_stop_at_the_tile_bottom() {
        // 16x16 block at 4x4 (4, 4) with the tile ending two units below its top: only its first
        // 8x8 row is inside.
        let b = TemporalBlock {
            bx4: 4,
            by4: 4,
            bw4: 4,
            bh4: 4,
            w4: 4,
            h4: 2,
            col_start: 0,
            col_end: 64,
            row_end: 6,
        };
        assert_eq!(
            temporal_sample_positions(b),
            vec![(2, 2, true), (3, 2, false)]
        );
        // One more 8x8 row: the right sample at `by8 + bh8 - 1` comes back, the bottom ones not.
        let b = TemporalBlock {
            h4: 4,
            row_end: 8,
            ..b
        };
        assert_eq!(
            temporal_sample_positions(b),
            vec![
                (2, 2, true),
                (3, 2, false),
                (2, 3, false),
                (3, 3, false),
                (4, 3, false)
            ]
        );
    }

    /// Only blocks of 8..64 pixels on both sides take the extra samples, and a sample in the next
    /// 64x64 to the right or below is never taken (`check_sb_border`).
    #[test]
    fn extra_samples_need_a_mid_sized_block_and_stay_in_the_64x64() {
        let base = TemporalBlock {
            bx4: 4,
            by4: 4,
            bw4: 4,
            bh4: 4,
            w4: 4,
            h4: 4,
            col_start: 0,
            col_end: 64,
            row_end: 64,
        };
        // 16x16 in the middle of a 64x64: all three extras.
        assert_eq!(temporal_sample_positions(base).len(), 4 + 3);
        // 4 pixels on one side (1 unit) or 64 on one side (16 units): none.
        for (bw4, bh4) in [(1, 4), (4, 1), (16, 4), (4, 16)] {
            let b = TemporalBlock {
                bw4,
                bh4,
                w4: bw4,
                h4: bh4,
                ..base
            };
            assert!(
                temporal_sample_positions(b)
                    .iter()
                    .filter(|s| !s.2)
                    .all(|&(x8, y8, _)| {
                        (2..=(3 + bw4) / 2).contains(&x8) && (2..=(3 + bh4) / 2).contains(&y8)
                    }),
                "{bw4}x{bh4}"
            );
        }
        // At the right/bottom edge of the 64x64: nothing to the right or below.
        let corner = TemporalBlock {
            bx4: 12,
            by4: 12,
            ..base
        };
        assert_eq!(temporal_sample_positions(corner).len(), 4);
        // At the left edge of the 64x64 (not the tile): no bottom-left sample.
        let left = TemporalBlock {
            bx4: 16,
            col_start: 0,
            ..base
        };
        assert!(!temporal_sample_positions(left).contains(&(7, 4, false)));
    }
}
