//! `skip_mode_params()` (spec 5.9.22) and order-hint distance.

use super::*;

/// Signed relative distance between two order hints per AV1 spec 5.9.3 `get_relative_dist` --
/// positive when `a` is "after" `b` in display order. `pub` so `bitvue-sidecar`'s
/// `codec_extended_info` can reuse it to classify references into L0 (forward/past) vs L1
/// (backward/future), the same comparison `skip_mode_params` uses internally.
pub fn relative_dist(a: u32, b: u32, enable_order_hint: bool, order_hint_bits: u32) -> i64 {
    if !enable_order_hint || order_hint_bits == 0 {
        return 0;
    }
    let diff = a.wrapping_sub(b) as i32;
    let m = 1i32 << (order_hint_bits - 1);
    ((diff & (m - 1)) - (diff & m)) as i64
}

/// `skip_mode_params()` (spec 5.9.22): `skip_mode_present`, and `SkipModeFrame[0..2]` when skip
/// mode is allowed (its bit is read only then).
#[allow(clippy::too_many_arguments)]
pub(super) fn read_skip_mode_params(
    reader: &mut BitReader,
    frame_is_intra: bool,
    reference_select: bool,
    seq: &SequenceHeader,
    ref_state: &RefFrameState,
    ref_frame_idx: &[u32; REFS_PER_FRAME],
    order_hint: u32,
) -> Result<(bool, Option<[u8; 2]>)> {
    let skip_mode_refs = if frame_is_intra || !reference_select || !seq.enable_order_hint {
        None
    } else {
        let hints = ref_frame_idx.map(|idx| ref_state.ref_order_hint[idx as usize]);
        skip_mode_frames(&hints, order_hint, order_hint_bits(seq))
    };
    let skip_mode_present = if skip_mode_refs.is_some() {
        reader.read_bit()?
    } else {
        false
    };
    Ok((skip_mode_present, skip_mode_refs))
}

/// `SkipModeFrame[0]/[1]` (spec 5.9.22) from the order hints of the frame's seven references, or
/// `None` when skip mode is not allowed. Used by `skip_mode`'s forced `ref_frame()`/`mv[]`
/// derivation (spec 5.11.25, dav1d `decode.c:1401-1423`). When both a forward and a backward
/// reference exist, the closest of each (`LAST_FRAME`-relative, smaller index first); when only
/// forward ones do, the two closest forward ones; else none.
fn skip_mode_frames(hints: &[u32; REFS_PER_FRAME], order_hint: u32, bits: u32) -> Option<[u8; 2]> {
    let dist = |a: u32, b: u32| relative_dist(a, b, true, bits);
    // The reference `keep` accepts that is latest (`later`) or earliest (`!later`) in display
    // order; the first one on ties.
    let pick = |keep: &dyn Fn(u32) -> bool, later: bool| {
        let mut best: Option<(usize, u32)> = None;
        for (i, &hint) in hints.iter().enumerate() {
            let better = best.is_none_or(|(_, b)| {
                let d = dist(hint, b);
                if later {
                    d > 0
                } else {
                    d < 0
                }
            });
            if keep(hint) && better {
                best = Some((i, hint));
            }
        }
        best
    };
    let (fwd, forward_hint) = pick(&|h| dist(h, order_hint) < 0, true)?;
    let second = match pick(&|h| dist(h, order_hint) > 0, false) {
        Some((bwd, _)) => bwd,
        None => pick(&|h| dist(h, forward_hint) < 0, true)?.0,
    };
    Some([fwd.min(second) as u8 + 1, fwd.max(second) as u8 + 1])
}
