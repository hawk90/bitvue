//! `skip_mode` and `skip` (spec 5.11.5), the two block-level flags read right after the
//! (pre-skip) `segment_id`. Both update the tile's above/left entropy contexts as they go.

use crate::frame_header_full::{SegmentationInfo, SEG_LVL_SKIP};
use crate::symbol::SymbolDecoder;
use crate::tile::{MiRect, TileContext};
use bitvue_engine::Result;

/// `skip_mode` -- real per-context CDF + adaptation, read BEFORE `skip` (dav1d's `decode_b`
/// order: skip_mode -> skip). `allowed` is "non-key frame with `skip_mode_present`"
/// (`skip_mode_present` is always `false` from a real intra-only frame's header, per spec's own
/// `skip_mode_params()` derivation); on top of that only blocks with `min(bw4, bh4) > 1` (never
/// 4-wide-or-tall) read it, and only when the block's (pre-skip) segment has none of
/// `SEG_LVL_SKIP`/`SEG_LVL_REF_FRAME`/`SEG_LVL_GLOBALMV` active (spec 5.11.10 `read_skip_mode`,
/// #1011; those features make `SegIdPreSkip` 1, so `segment_id` is already read here).
/// Previously never read at all -- the desync this closed is described in `parse_coding_unit`'s
/// doc.
pub(super) fn read_skip_mode(
    decoder: &mut SymbolDecoder,
    tile_ctx: &mut TileContext,
    mi: MiRect,
    allowed: bool,
    segmentation: SegmentationInfo,
    segment_id: u8,
) -> Result<bool> {
    let min_dim4 = mi.width.min(mi.height);
    let skip_mode = if allowed && min_dim4 > 1 && !segmentation.disables_skip_mode(segment_id) {
        let ctx = tile_ctx.skip_mode_context(mi.x4, mi.y4);
        decoder.read_skip_mode(ctx)?
    } else {
        false
    };
    tile_ctx.set_skip_mode(mi.x4, mi.y4, mi.width, mi.height, skip_mode);
    Ok(skip_mode)
}

/// `skip` -- real per-context CDF + adaptation, see `SymbolDecoder::read_skip`'s doc.
/// `skip_mode` forces `skip = true` with NO bit read (spec: a skip_mode block has nothing to
/// signal), real dav1d `if (b->skip_mode || (seg && seg->skip)) { b->skip = 1; } else { read }`.
/// `segment_id` is safe to use here even though the general `update_map && !seg_id_pre_skip` case
/// resolves it AFTER this point: `SEG_LVL_SKIP` is index `SEG_LVL_REF_FRAME..` (`>= 5`), so if it
/// is active for ANY segment this frame, `segmentation.seg_id_pre_skip` is unconditionally `true`
/// too (`SegmentationInfo`'s doc) -- meaning the id was already resolved by the pre-skip read
/// whenever this check could possibly fire.
pub(super) fn read_skip(
    decoder: &mut SymbolDecoder,
    tile_ctx: &mut TileContext,
    mi: MiRect,
    skip_mode: bool,
    segmentation: SegmentationInfo,
    segment_id: u8,
) -> Result<bool> {
    let skip = if skip_mode || segmentation.seg_feature_active(segment_id, SEG_LVL_SKIP) {
        true
    } else {
        let ctx = tile_ctx.skip_context(mi.x4, mi.y4);
        decoder.read_skip(ctx)?
    };
    tile_ctx.set_skip(mi.x4, mi.y4, mi.width, mi.height, skip);
    Ok(skip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_header_full::{SEG_LVL_GLOBALMV, SEG_LVL_REF_FRAME};

    fn noise(seed: u64) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..48)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    const MI: MiRect = MiRect {
        x4: 0,
        y4: 0,
        width: 2,
        height: 2,
    };

    /// Segment 3 with `feature` active (segmentation on).
    fn seg_with(feature: usize) -> SegmentationInfo {
        let mut seg = SegmentationInfo {
            enabled: true,
            update_map: true,
            seg_id_pre_skip: true,
            last_active_seg_id: 3,
            ..SegmentationInfo::default()
        };
        seg.feature_enabled[3][feature] = true;
        seg
    }

    fn position_after(seed: u64, allowed: bool, seg: SegmentationInfo, id: u8) -> (bool, u32) {
        let data = noise(seed);
        let mut d = SymbolDecoder::new(&data).unwrap();
        let mut ctx = TileContext::new(4, 4);
        let skip_mode = read_skip_mode(&mut d, &mut ctx, MI, allowed, seg, id).unwrap();
        (skip_mode, d.read_bools_n(24).unwrap())
    }

    #[test]
    fn a_skip_ref_frame_or_globalmv_segment_reads_no_skip_mode() {
        for seed in 1..=16 {
            let untouched = SymbolDecoder::new(&noise(seed))
                .unwrap()
                .read_bools_n(24)
                .unwrap();
            for feature in [SEG_LVL_SKIP, SEG_LVL_REF_FRAME, SEG_LVL_GLOBALMV] {
                let seg = seg_with(feature);
                assert_eq!(
                    position_after(seed, true, seg, 3),
                    (false, untouched),
                    "seed {seed} feature {feature}"
                );
                // Another segment of the same frame (no feature) does read it.
                assert_ne!(position_after(seed, true, seg, 2).1, untouched);
            }
        }
    }

    #[test]
    fn other_segment_features_and_segmentation_off_leave_the_read_alone() {
        // ALT_Q / loop-filter features (0..=4) do not touch skip_mode; with segmentation off the
        // feature table is ignored.
        for seed in 1..=16 {
            let plain = position_after(seed, true, SegmentationInfo::default(), 0);
            for feature in 0..SEG_LVL_REF_FRAME {
                assert_eq!(position_after(seed, true, seg_with(feature), 3), plain);
            }
            let mut off = seg_with(SEG_LVL_SKIP);
            off.enabled = false;
            assert_eq!(position_after(seed, true, off, 3), plain);
        }
        // Not allowed (key frame / skip_mode_present 0) or a 4-wide block: never read.
        let untouched = SymbolDecoder::new(&noise(5))
            .unwrap()
            .read_bools_n(24)
            .unwrap();
        assert_eq!(
            position_after(5, false, SegmentationInfo::default(), 0),
            (false, untouched)
        );
    }
}
