//! Mode info of a single-reference inter block: `inter_mode`, DRL + motion vector, `interintra`,
//! and `motion_mode`/OBMC (spec 5.11.23-5.11.29). The compound counterpart lives in `compound`.

use super::contexts::{wedge_ctx, y_mode_size_context};
use super::drl::read_drl_idx;
use super::motion_mode::read_motion_mode_info;
use super::read_explicit_mv;
use super::types::{CodingUnit, MotionVector, PredictionMode};
use crate::symbol::SymbolDecoder;
use crate::tile::{BlockRect, FrameCodingParams, MiRect, TileContext};
use bitvue_engine::{BitvueError, Result};

/// Fills `cu.mode` and `cu.mv`, reads the interintra/motion-mode symbols, and records the block
/// in the spatial reference context. `cu.ref_frames[0]` must already hold the reference.
/// Returns whether the block uses `WARPED_CAUSAL` motion, which skips the interpolation filter.
pub(super) fn read_single_ref_mode_info(
    decoder: &mut SymbolDecoder,
    tile_ctx: &mut TileContext,
    rect: BlockRect,
    mi: MiRect,
    frame: &FrameCodingParams,
    cu: &mut CodingUnit,
) -> Result<bool> {
    let BlockRect { x, y, .. } = rect;
    let MiRect {
        x4,
        y4,
        width: width_4x4,
        height: height_4x4,
    } = mi;
    let FrameCodingParams {
        use_ref_frame_mvs,
        inter_mode_flags,
        ..
    } = *frame;
    let rav1d_ref0 = cu.ref_frames[0] as i8 - 1;
    let rav1d_ref1 = -1i8;

    let ctx =
        tile_ctx.inter_mode_context(x4, y4, width_4x4, height_4x4, rav1d_ref0, use_ref_frame_mvs);
    // A `SEG_LVL_SKIP`/`SEG_LVL_GLOBALMV` segment's block is GLOBALMV with no `inter_mode` read
    // (spec 5.11.23 `inter_block_mode_info`).
    cu.mode = if frame.segmentation.forces_global_mv(cu.segment_id) {
        PredictionMode::GlobalMv
    } else {
        inter_mode_from_symbol(decoder.read_inter_mode(ctx)?)?
    };

    if cu.mode == PredictionMode::NewMv {
        read_new_mv(decoder, tile_ctx, rect, mi, frame, rav1d_ref0, cu)?;
    } else if cu.mode == PredictionMode::GlobalMv {
        cu.mv = [
            tile_ctx.global_mv(rav1d_ref0, x4, y4, width_4x4, height_4x4),
            MotionVector::zero(),
        ];

        tracing::debug!(
            "Mode {:?} at ({}, {}): using predictor {:?}",
            cu.mode,
            x,
            y,
            cu.mv[0]
        );
    } else {
        read_near_mv(decoder, tile_ctx, rect, mi, frame, rav1d_ref0, cu)?;
    }

    // interintra (spec 5.11.29) -- real per-context CDF + adaptation, see
    // `SymbolDecoder::read_interintra`'s doc for the desync this closes (previously never
    // read at all for any single-ref inter block).
    let ii_sz_grp = y_mode_size_context(width_4x4, height_4x4);
    let interintra_wedge_ctx = wedge_ctx(width_4x4, height_4x4).filter(|&c| c <= 6);
    let is_interintra = inter_mode_flags.enable_interintra_compound
        && interintra_wedge_ctx.is_some()
        && decoder.read_interintra(ii_sz_grp)?;
    // dav1d stores an inter-intra block's second reference as "intra" (0), which no neighbour
    // scan matches -- not as "none" (-1) -- so it is not a plain single-reference neighbour
    // (`find_matching_ref` requires `ref[1] == -1`). `-2` is that marker here.
    tile_ctx.set_spatial_ref_block(
        x4,
        y4,
        width_4x4,
        height_4x4,
        rav1d_ref0,
        if is_interintra { -2 } else { rav1d_ref1 },
        cu.mode == PredictionMode::NewMv,
        cu.mv[0],
        cu.mv[1],
    );
    if cu.mode == PredictionMode::GlobalMv {
        tile_ctx.mark_spatial_ref_global_mode(x4, y4, width_4x4, height_4x4);
    }
    if is_interintra {
        decoder.read_interintra_mode(ii_sz_grp)?;
        // `interintra_wedge_ctx` is real here (`is_interintra` only true when `Some`).
        let wctx = interintra_wedge_ctx.unwrap_or(0);
        if decoder.read_interintra_wedge(wctx)? {
            decoder.read_wedge_idx(wctx)?;
        }
    }

    read_motion_mode_info(decoder, tile_ctx, mi, frame, rav1d_ref0, cu, is_interintra)
}

/// `NEWMV`: DRL bits, then the explicit difference added to the chosen stack entry.
fn read_new_mv(
    decoder: &mut SymbolDecoder,
    tile_ctx: &mut TileContext,
    rect: BlockRect,
    mi: MiRect,
    frame: &FrameCodingParams,
    rav1d_ref0: i8,
    cu: &mut CodingUnit,
) -> Result<()> {
    let BlockRect { x, y, .. } = rect;
    let MiRect {
        x4,
        y4,
        width: width_4x4,
        height: height_4x4,
    } = mi;
    let FrameCodingParams {
        use_ref_frame_mvs,
        inter_mode_flags,
        ..
    } = *frame;
    // DRL (spec 7.10.2.10's real `drl_idx` selection, single-ref only) -- real per-context
    // CDF + adaptation, see `SymbolDecoder::read_drl_bit`'s doc for the desync this closes
    // (this crate previously never read any DRL bits at all, always implicitly using
    // index 0 -- the old single-neighbour heuristic placeholder, removed in #215).
    // Not read for GLOBALMV (real spec: no DRL for that mode at all).
    let (stack, n_mvs) =
        tile_ctx.single_ref_mv_stack(x4, y4, width_4x4, height_4x4, rav1d_ref0, use_ref_frame_mvs);
    let drl_idx = read_drl_idx(decoder, 0, n_mvs, |i| {
        crate::tile::context::get_drl_context(&stack, i)
    })?;
    // The difference is read after the DRL bits (dav1d: `Post-intermode` precedes
    // `Post-residualmv`).
    let explicit_mv = read_explicit_mv(decoder, inter_mode_flags.mv_precision())?;
    let predictor = stack[drl_idx].mv;
    cu.mv[0] = MotionVector::new(explicit_mv.x + predictor.x, explicit_mv.y + predictor.y);
    cu.mv[1] = MotionVector::zero();

    tracing::debug!(
        "NEWMV at ({}, {}): explicit=({:?}), predictor=({:?}), final=({:?})",
        x,
        y,
        explicit_mv,
        predictor,
        cu.mv[0]
    );
    Ok(())
}

/// `NEARESTMV` / `NEARMV`: the stack entry named by the mode and its DRL bits.
fn read_near_mv(
    decoder: &mut SymbolDecoder,
    tile_ctx: &mut TileContext,
    rect: BlockRect,
    mi: MiRect,
    frame: &FrameCodingParams,
    rav1d_ref0: i8,
    cu: &mut CodingUnit,
) -> Result<()> {
    let BlockRect { x, y, .. } = rect;
    let MiRect {
        x4,
        y4,
        width: width_4x4,
        height: height_4x4,
    } = mi;
    let FrameCodingParams {
        use_ref_frame_mvs, ..
    } = *frame;
    let (stack, n_mvs) =
        tile_ctx.single_ref_mv_stack(x4, y4, width_4x4, height_4x4, rav1d_ref0, use_ref_frame_mvs);
    let drl_idx = if cu.mode == PredictionMode::NearMv {
        read_drl_idx(decoder, 1, n_mvs, |i| {
            crate::tile::context::get_drl_context(&stack, i)
        })?
    } else {
        0
    };
    cu.mv = [stack[drl_idx].mv, MotionVector::zero()];

    tracing::debug!(
        "Mode {:?} at ({}, {}): drl_idx={} mv={:?}",
        cu.mode,
        x,
        y,
        drl_idx,
        cu.mv[0]
    );
    Ok(())
}

/// Convert INTER mode symbol to PredictionMode
fn inter_mode_from_symbol(symbol: u8) -> Result<PredictionMode> {
    match symbol {
        0 => Ok(PredictionMode::NewMv),
        1 => Ok(PredictionMode::NearestMv),
        2 => Ok(PredictionMode::NearMv),
        3 => Ok(PredictionMode::GlobalMv),
        _ => Err(BitvueError::InvalidData(format!(
            "Invalid INTER mode symbol: {}",
            symbol
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_header_full::{SegmentationInfo, SEG_LVL_GLOBALMV, SEG_LVL_SKIP};
    use crate::tile::coding_unit::types::RefFrame;

    fn noise(seed: u64) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..96)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    const RECT: BlockRect = BlockRect {
        x: 16,
        y: 32,
        width: 16,
        height: 16,
    };
    const MI: MiRect = MiRect {
        x4: 4,
        y4: 8,
        width: 4,
        height: 4,
    };

    /// `(mode, bits after the read)` for a LAST-referenced block in `segment_id`, segment 3
    /// having `feature` active.
    fn read(seed: u64, feature: Option<usize>, segment_id: u8) -> (PredictionMode, u32) {
        let mut frame = FrameCodingParams::for_tests();
        let mut seg = SegmentationInfo {
            enabled: true,
            update_map: true,
            seg_id_pre_skip: true,
            last_active_seg_id: 3,
            ..SegmentationInfo::default()
        };
        if let Some(feature) = feature {
            seg.feature_enabled[3][feature] = true;
        }
        frame.segmentation = seg;
        let data = noise(seed);
        let mut d = SymbolDecoder::new(&data).unwrap();
        let mut ctx = TileContext::new(32, 32);
        let mut cu = CodingUnit::new(RECT.x, RECT.y, RECT.width, RECT.height);
        cu.ref_frames = [RefFrame::Last, RefFrame::Intra];
        cu.segment_id = segment_id;
        read_single_ref_mode_info(&mut d, &mut ctx, RECT, MI, &frame, &mut cu).unwrap();
        (cu.mode, d.read_bools_n(24).unwrap())
    }

    #[test]
    fn a_skip_or_globalmv_segment_block_is_globalmv_without_reading_inter_mode() {
        let mut read_modes = std::collections::BTreeSet::new();
        for seed in 1..=32 {
            let untouched = SymbolDecoder::new(&noise(seed))
                .unwrap()
                .read_bools_n(24)
                .unwrap();
            for feature in [SEG_LVL_SKIP, SEG_LVL_GLOBALMV] {
                assert_eq!(
                    read(seed, Some(feature), 3),
                    (PredictionMode::GlobalMv, untouched),
                    "seed {seed} feature {feature}"
                );
            }
            // The same block outside that segment, or with no such feature, reads its mode.
            let (mode, after) = read(seed, Some(SEG_LVL_SKIP), 2);
            assert_ne!(after, untouched, "seed {seed}");
            assert_eq!(read(seed, None, 3), (mode, after), "seed {seed}");
            read_modes.insert(format!("{mode:?}"));
        }
        assert!(read_modes.len() >= 3, "{read_modes:?}");
    }
}
