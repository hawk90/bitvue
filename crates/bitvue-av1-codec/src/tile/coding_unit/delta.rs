//! Per-superblock side information read right after `skip`/`segment_id`, before any mode info:
//! `cdef_idx()` (spec 5.11.56) and the `delta_q`/`delta_lf` pair (spec 5.11.38). The real spec
//! (and dav1d's `decode_b`) reads these ahead of `intra_frame_mode_info()`/
//! `inter_frame_mode_info()`; reading them anywhere later desyncs the shared `SymbolDecoder`.

use crate::symbol::SymbolDecoder;
use crate::tile::{FrameCodingParams, MiRect, SuperblockCtx};
use bitvue_engine::Result;

/// `MAX_LOOP_FILTER` (spec 3): the largest loop filter level, and the `DeltaLF` clamp bound.
const MAX_LOOP_FILTER: i32 = 63;

/// `cdef_idx()` -- previously never read at all in this crate. Gated on `!skip` and on the frame
/// coding `cdef_params` at all (`cdef_bits`: `None` when it does not -- spec 5.11.56 returns for
/// `CodedLossless || !enable_cdef || allow_intrabc`; the bitstream is the same either way since
/// `cdef_bits` is `0` then, but the unit must stay `-1`, "not filtered"), and read at
/// most once per 64x64 CDEF unit within the superblock; `sb.cdef_idx` (`-1` = "not yet read",
/// reset per superblock) tracks that, mirroring dav1d's `cur_sb_cdef_idx_ptr`. A 128x128
/// superblock has 4 units (2x2) addressed by `idx`; a 64x64 one always uses unit `0` (NOT simply
/// `x4 & 16`, which would stay non-zero across successive 64-superblocks at frame-absolute MI
/// coordinates). A block spanning several units propagates its single value to all of them.
pub(super) fn read_cdef_idx(
    decoder: &mut SymbolDecoder,
    sb: &mut SuperblockCtx,
    mi: MiRect,
    skip: bool,
    cdef_bits: Option<u8>,
) -> Result<()> {
    let Some(cdef_bits) = cdef_bits.filter(|_| !skip) else {
        return Ok(());
    };
    let idx = if sb.size4 == 32 {
        ((mi.x4 & 16) >> 4) + ((mi.y4 & 16) >> 3)
    } else {
        0
    } as usize;
    if sb.cdef_idx[idx] == -1 {
        let v = decoder.read_bools_n(cdef_bits as u32)? as i8;
        sb.cdef_idx[idx] = v;
        if mi.width > 16 {
            sb.cdef_idx[idx + 1] = v;
        }
        if mi.height > 16 {
            sb.cdef_idx[idx + 2] = v;
        }
        if mi.width == 32 && mi.height == 32 {
            sb.cdef_idx[idx + 3] = v;
        }
    }
    Ok(())
}

/// `read_delta_qindex()` + `read_delta_lf()`. Returns the QP in effect for this block and folds
/// each `delta_lf` read into `delta_lf`, the tile's running `DeltaLF` state.
///
/// Real spec gate (dav1d's `decode_b`): only at the first leaf visited within each superblock
/// (`x4/y4 == sb.x4/sb.y4`, always the top-left-most leaf given AV1's partition decode order), and
/// -- when that leaf covers the *whole* superblock -- only when it isn't `skip` (a skipped
/// full-superblock block has nothing to dequantize, so the encoder never signals a delta for it).
/// `delta_lf` bits are nested inside that same gate: one component per plane when
/// `delta_lf_multi` (4 normally, 2 for monochrome), otherwise a single shared component.
pub(super) fn read_delta_q_lf(
    decoder: &mut SymbolDecoder,
    sb: &SuperblockCtx,
    mi: MiRect,
    skip: bool,
    frame: &FrameCodingParams,
    current_qp: i16,
    delta_lf: &mut [i16; 4],
) -> i16 {
    let is_first_cu_in_sb = mi.x4 == sb.x4 && mi.y4 == sb.y4;
    let is_full_sb_size = mi.width == sb.size4 && mi.height == sb.size4;
    let have_delta = frame.delta_q_enabled && is_first_cu_in_sb && (!is_full_sb_size || !skip);
    if !have_delta {
        return current_qp;
    }
    let (x, y) = (mi.x4 * 4, mi.y4 * 4);

    let new_qp = match decoder.read_delta_q() {
        Ok(delta_q) => {
            // Spec 5.11.39: CurrentQIndex = Clip3(1, 255, CurrentQIndex +
            // (reducedDeltaQIndex << delta_q_res)); only when delta_q_abs != 0.
            let qp = if delta_q == 0 {
                current_qp
            } else {
                (i32::from(current_qp) + (i32::from(delta_q) << frame.delta_q_res)).clamp(1, 255)
                    as i16
            };
            tracing::debug!(
                "Delta Q applied at ({}, {}): {} + {} = {}",
                x,
                y,
                current_qp,
                delta_q,
                qp
            );
            qp
        }
        Err(e) => {
            tracing::warn!(
                "Failed to read delta Q at ({}, {}): {}, using current QP",
                x,
                y,
                e
            );
            current_qp
        }
    };

    if frame.delta_lf_present {
        let n_lfs = if frame.delta_lf_multi {
            if frame.tx_type_flags.mono_chrome {
                2
            } else {
                4
            }
        } else {
            1
        };
        for (i, slot) in delta_lf.iter_mut().enumerate().take(n_lfs) {
            let cdf_index = if frame.delta_lf_multi { i + 1 } else { 0 };
            match decoder.read_delta_lf(cdf_index) {
                // Spec 5.11.39: DeltaLF[i] = Clip3(-MAX_LOOP_FILTER, MAX_LOOP_FILTER,
                // DeltaLF[i] + (reducedDeltaLfLevel << delta_lf_res)).
                Ok(step) => {
                    *slot = (i32::from(*slot) + (i32::from(step) << frame.delta_lf_res))
                        .clamp(-MAX_LOOP_FILTER, MAX_LOOP_FILTER)
                        as i16;
                }
                Err(e) => {
                    tracing::warn!("Failed to read delta_lf[{}] at ({}, {}): {}", i, x, y, e);
                    break;
                }
            }
        }
    }
    new_qp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mi(x4: u32, y4: u32, width: u32, height: u32) -> MiRect {
        MiRect {
            x4,
            y4,
            width,
            height,
        }
    }

    #[test]
    fn cdef_idx_is_read_once_and_spans_every_unit_the_block_covers() {
        let data = [0xA7u8; 64];
        let mut decoder = SymbolDecoder::new(&data).unwrap();
        let mut sb = SuperblockCtx::new(0, 0, 128);
        read_cdef_idx(&mut decoder, &mut sb, mi(0, 0, 32, 32), false, Some(2)).unwrap();
        let v = sb.cdef_idx[0];
        assert!(v >= 0);
        assert_eq!(sb.cdef_idx, [v; 4], "128x128 block covers all four units");

        // Already read: a later block must not consume more symbols or overwrite the value.
        let before = sb.cdef_idx;
        read_cdef_idx(&mut decoder, &mut sb, mi(0, 0, 32, 32), false, Some(2)).unwrap();
        assert_eq!(sb.cdef_idx, before);
    }

    #[test]
    fn cdef_idx_covers_two_units_for_128x64_and_64x128() {
        let data = [0x5Cu8; 64];
        let mut sb = SuperblockCtx::new(0, 0, 128);
        read_cdef_idx(
            &mut SymbolDecoder::new(&data).unwrap(),
            &mut sb,
            mi(0, 0, 32, 16),
            false,
            Some(2),
        )
        .unwrap();
        let v = sb.cdef_idx[0];
        assert_eq!(sb.cdef_idx, [v, v, -1, -1]);

        let mut sb = SuperblockCtx::new(0, 0, 128);
        read_cdef_idx(
            &mut SymbolDecoder::new(&data).unwrap(),
            &mut sb,
            mi(0, 0, 16, 32),
            false,
            Some(2),
        )
        .unwrap();
        let v = sb.cdef_idx[0];
        assert_eq!(sb.cdef_idx, [v, -1, v, -1]);
    }

    #[test]
    fn cdef_idx_is_not_read_for_skipped_blocks() {
        let data = [0xA7u8; 64];
        let mut sb = SuperblockCtx::new(0, 0, 64);
        read_cdef_idx(
            &mut SymbolDecoder::new(&data).unwrap(),
            &mut sb,
            mi(0, 0, 16, 16),
            true,
            Some(2),
        )
        .unwrap();
        assert_eq!(sb.cdef_idx, [-1; 4]);
    }

    /// Spec 5.11.56 returns before touching `cdef_idx` when the frame codes no `cdef_params`
    /// (lossless, intra block copy, `enable_cdef = 0`): every unit stays `-1`, and no symbol is
    /// read, skip or not.
    #[test]
    fn cdef_idx_stays_unset_and_reads_nothing_when_the_frame_has_no_cdef_params() {
        let data = [0xA7u8; 64];
        for skip in [false, true] {
            let mut decoder = SymbolDecoder::new(&data).unwrap();
            let before = decoder.decoder.count;
            let mut sb = SuperblockCtx::new(0, 0, 128);
            read_cdef_idx(&mut decoder, &mut sb, mi(0, 0, 32, 32), skip, None).unwrap();
            assert_eq!(sb.cdef_idx, [-1; 4], "skip {skip}");
            assert_eq!(decoder.decoder.count, before, "skip {skip}");
        }
    }

    /// `cdef_bits` 0..=3: the value is a `cdef_bits`-bit literal (one bool symbol per bit), so it
    /// is below `1 << cdef_bits`, and `cdef_bits = 0` is `0` (strength set 0), not "unset".
    #[test]
    fn cdef_idx_is_a_cdef_bits_literal_for_every_width() {
        for bits in 0..=3u8 {
            for seed in 0u8..32 {
                let data: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(37) ^ seed).collect();
                let mut decoder = SymbolDecoder::new(&data).unwrap();
                let before = decoder.decoder.count;
                let mut sb = SuperblockCtx::new(0, 0, 64);
                read_cdef_idx(&mut decoder, &mut sb, mi(0, 0, 16, 16), false, Some(bits)).unwrap();
                let v = sb.cdef_idx[0];
                assert!(
                    (0..1i8 << bits).contains(&v),
                    "bits {bits} seed {seed}: {v}"
                );
                assert_eq!(decoder.decoder.count - before, u64::from(bits));
                assert_eq!(sb.cdef_idx[1..], [-1; 3], "a 64x64 superblock has one unit");
            }
        }
    }

    /// In a 128x128 superblock each 64x64 quadrant has its own slot, raster order; a block in one
    /// quadrant leaves the others unset.
    #[test]
    fn each_quadrant_of_a_128_superblock_has_its_own_slot() {
        let data = [0x3Cu8; 64];
        for (slot, (x4, y4)) in [
            (0usize, (0u32, 0u32)),
            (1, (16, 0)),
            (2, (0, 16)),
            (3, (16, 16)),
        ] {
            // Superblock at MI (32, 32): the quadrant comes from the offset in it.
            let mut sb = SuperblockCtx::new(128, 128, 128);
            let mut decoder = SymbolDecoder::new(&data).unwrap();
            read_cdef_idx(
                &mut decoder,
                &mut sb,
                mi(32 + x4, 32 + y4, 2, 2),
                false,
                Some(3),
            )
            .unwrap();
            for (i, v) in sb.cdef_idx.iter().enumerate() {
                assert_eq!(
                    *v >= 0,
                    i == slot,
                    "block in quadrant {slot}: {:?}",
                    sb.cdef_idx
                );
            }
        }
    }

    // ---- read_delta_q_lf ----------------------------------------------------------------

    fn noise(seed: u64, len: usize) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    fn params(delta_q: bool, lf: bool, multi: bool, mono: bool) -> FrameCodingParams {
        let mut f = FrameCodingParams::for_tests();
        f.delta_q_enabled = delta_q;
        f.delta_lf_present = lf;
        f.delta_lf_multi = multi;
        f.tx_type_flags.mono_chrome = mono;
        f
    }

    /// What the decoder yields next, as a fingerprint of how many symbols were consumed so far.
    fn next_bits(decoder: &mut SymbolDecoder) -> u32 {
        decoder.read_bools_n(24).unwrap()
    }

    /// `read_delta_q_lf` against a decoder that performs the spec reads by hand: one `delta_q`,
    /// then `lf_indices` (the `delta_lf` CDF index of every component read).
    fn assert_matches_manual_reads(
        data: &[u8],
        frame: &FrameCodingParams,
        lf_indices: &[usize],
        current_qp: i16,
    ) {
        let sb = SuperblockCtx::new(0, 0, 64);
        let mut got = SymbolDecoder::new(data).unwrap();
        let qp = read_delta_q_lf(
            &mut got,
            &sb,
            mi(0, 0, 4, 4),
            false,
            frame,
            current_qp,
            &mut [0; 4],
        );

        let mut want = SymbolDecoder::new(data).unwrap();
        let delta = want.read_delta_q().unwrap();
        for &i in lf_indices {
            want.read_delta_lf(i).unwrap();
        }
        assert_eq!(qp, (current_qp + delta).clamp(0, 255), "{lf_indices:?}");
        assert_eq!(next_bits(&mut got), next_bits(&mut want), "{lf_indices:?}");
    }

    #[test]
    fn delta_q_is_read_only_for_the_first_block_of_a_superblock_that_is_not_a_skipped_full_one() {
        let sb = SuperblockCtx::new(64, 64, 64); // x4 = y4 = 16, size4 = 16
        let frame_on = params(true, false, false, false);
        for seed in 1..=6u64 {
            let data = noise(seed, 48);
            let mut reference = SymbolDecoder::new(&data).unwrap();
            let delta = reference.read_delta_q().unwrap();
            let after_read = next_bits(&mut reference);
            let untouched = next_bits(&mut SymbolDecoder::new(&data).unwrap());

            // (mi, skip, frame, is read?)
            let cases = [
                (mi(16, 16, 16, 16), false, &frame_on, true), // whole superblock, coded
                (mi(16, 16, 16, 16), true, &frame_on, false), // whole superblock, skipped
                (mi(16, 16, 8, 8), true, &frame_on, true),    // smaller block: skip is irrelevant
                (mi(16, 16, 16, 8), true, &frame_on, true),   // only one side is full-size
                (mi(20, 16, 8, 8), false, &frame_on, false),  // not the first block
                (mi(16, 20, 8, 8), false, &frame_on, false),
                (
                    mi(16, 16, 16, 16),
                    false,
                    &params(false, true, true, false),
                    false,
                ), // disabled
            ];
            for (n, (rect, skip, frame, read)) in cases.iter().enumerate() {
                let mut d = SymbolDecoder::new(&data).unwrap();
                let qp = read_delta_q_lf(&mut d, &sb, *rect, *skip, frame, 100, &mut [0; 4]);
                if *read {
                    assert_eq!(qp, (100 + delta).clamp(0, 255), "seed {seed} case {n}");
                    assert_eq!(next_bits(&mut d), after_read, "seed {seed} case {n}");
                } else {
                    assert_eq!(qp, 100, "seed {seed} case {n}");
                    assert_eq!(next_bits(&mut d), untouched, "seed {seed} case {n}");
                }
            }
            assert_ne!(
                after_read, untouched,
                "seed {seed}: the read must be observable"
            );
        }
    }

    #[test]
    fn delta_q_result_is_shifted_by_delta_q_res_and_clamped_to_1_through_255() {
        let (mut hit_low, mut hit_high) = (false, false);
        for seed in 1..=64u64 {
            let data = noise(seed, 48);
            let delta = SymbolDecoder::new(&data).unwrap().read_delta_q().unwrap();
            let sb = SuperblockCtx::new(0, 0, 64);
            for res in 0..=3u8 {
                let mut frame = params(true, false, false, false);
                frame.delta_q_res = res;
                for current in [1i16, 100, 255] {
                    let mut d = SymbolDecoder::new(&data).unwrap();
                    let qp = read_delta_q_lf(
                        &mut d,
                        &sb,
                        mi(0, 0, 4, 4),
                        false,
                        &frame,
                        current,
                        &mut [0; 4],
                    );
                    let unclamped = i32::from(current) + (i32::from(delta) << res);
                    // Spec 5.11.39: Clip3(1, 255, ...) -- the floor is 1, never 0.
                    let want = if delta == 0 {
                        current
                    } else {
                        unclamped.clamp(1, 255) as i16
                    };
                    assert_eq!(qp, want, "seed {seed} res {res} current {current}");
                    hit_low |= delta != 0 && unclamped < 1;
                    hit_high |= unclamped > 255;
                }
            }
        }
        assert!(hit_low && hit_high, "the seeds must exercise both clamps");
    }

    /// A positive step is multiplied by `1 << delta_q_res`; spec 5.11.39 shifts the signed
    /// `reducedDeltaQIndex`, so a negative step is scaled the same way (not rounded toward zero).
    #[test]
    fn delta_q_res_scales_the_decoded_step() {
        let sb = SuperblockCtx::new(0, 0, 64);
        let mut seen = [false; 2];
        for seed in 1..=64u64 {
            let data = noise(seed, 48);
            let delta = SymbolDecoder::new(&data).unwrap().read_delta_q().unwrap();
            if delta == 0 {
                continue;
            }
            let mut frame = params(true, false, false, false);
            frame.delta_q_res = 2;
            let mut d = SymbolDecoder::new(&data).unwrap();
            let qp = read_delta_q_lf(&mut d, &sb, mi(0, 0, 4, 4), false, &frame, 128, &mut [0; 4]);
            assert_eq!(i32::from(qp), (128 + 4 * i32::from(delta)).clamp(1, 255));
            seen[usize::from(delta > 0)] = true;
        }
        assert_eq!(seen, [true, true], "both signs must occur");
    }

    #[test]
    fn delta_lf_component_count_follows_multi_and_monochrome() {
        // (delta_lf_multi, mono_chrome) -> the delta_lf CDF indices spec 5.11.38 reads.
        let cases: [(bool, bool, &[usize]); 4] = [
            (false, false, &[0]),
            (false, true, &[0]),
            (true, false, &[1, 2, 3, 4]),
            (true, true, &[1, 2]),
        ];
        for seed in 1..=4u64 {
            let data = noise(seed, 64);
            for (multi, mono, indices) in cases {
                let frame = params(true, true, multi, mono);
                assert_matches_manual_reads(&data, &frame, indices, 100);
            }
            // The fingerprint tells the counts apart: reading one component fewer or more
            // leaves the decoder somewhere else.
            let bits = |lf: &[usize]| {
                let mut d = SymbolDecoder::new(&data).unwrap();
                d.read_delta_q().unwrap();
                for &i in lf {
                    d.read_delta_lf(i).unwrap();
                }
                next_bits(&mut d)
            };
            assert_ne!(bits(&[1, 2]), bits(&[1, 2, 3, 4]), "seed {seed}");
            // Each index owns its own adapting CDF: four reads of one CDF drift away from one read of
            // each of four.
            assert_ne!(bits(&[0, 0, 0, 0]), bits(&[1, 2, 3, 4]), "seed {seed}");
        }
    }

    #[test]
    fn delta_lf_is_not_read_without_delta_lf_present() {
        let data = noise(3, 48);
        let frame = params(true, false, true, false);
        assert_matches_manual_reads(&data, &frame, &[], 100);
    }

    #[test]
    fn a_broken_delta_q_cdf_keeps_the_current_qp_and_the_delta_lf_reads_still_run() {
        let data = noise(5, 48);
        let sb = SuperblockCtx::new(0, 0, 64);
        let frame = params(true, true, false, false);

        let mut got = SymbolDecoder::new(&data).unwrap();
        got.cdf_context.get_delta_q_cdf_mut().fill(32768);
        assert!(
            got.read_delta_q().is_err(),
            "the injected CDF must overrun the alphabet"
        );
        let mut got = SymbolDecoder::new(&data).unwrap();
        got.cdf_context.get_delta_q_cdf_mut().fill(32768);
        let qp = read_delta_q_lf(
            &mut got,
            &sb,
            mi(0, 0, 4, 4),
            false,
            &frame,
            77,
            &mut [0; 4],
        );
        assert_eq!(qp, 77);

        // The failed read consumed nothing, so the single delta_lf read starts at the beginning.
        let mut want = SymbolDecoder::new(&data).unwrap();
        want.read_delta_lf(0).unwrap();
        assert_eq!(next_bits(&mut got), next_bits(&mut want));
    }

    #[test]
    fn a_broken_delta_lf_cdf_stops_the_remaining_components_but_keeps_the_qp() {
        let data = noise(9, 64);
        let sb = SuperblockCtx::new(0, 0, 64);
        let frame = params(true, true, true, false);

        let mut got = SymbolDecoder::new(&data).unwrap();
        got.cdf_context.get_delta_lf_cdf_mut(2).fill(32768); // the second component
        let qp = read_delta_q_lf(
            &mut got,
            &sb,
            mi(0, 0, 4, 4),
            false,
            &frame,
            100,
            &mut [0; 4],
        );

        // delta_q, component 1 (index 1) read normally; component 2 fails and ends the loop.
        let mut want = SymbolDecoder::new(&data).unwrap();
        let delta = want.read_delta_q().unwrap();
        want.read_delta_lf(1).unwrap();
        assert_eq!(
            qp,
            (100 + delta).clamp(0, 255),
            "the qp survives a delta_lf failure"
        );
        assert_eq!(
            next_bits(&mut got),
            next_bits(&mut want),
            "components 3 and 4 are skipped"
        );
    }

    #[test]
    fn delta_lf_state_adds_each_step_shifted_by_res_and_stays_within_the_filter_level_range() {
        let (mut saw_nonzero, mut saw_clamp) = (false, false);
        for seed in 1..=48u64 {
            let data = noise(seed, 64);
            let mut want = SymbolDecoder::new(&data).unwrap();
            want.read_delta_q().unwrap();
            let steps: Vec<i32> = (1..=4)
                .map(|i| i32::from(want.read_delta_lf(i).unwrap()))
                .collect();
            for res in 0..=3u8 {
                for start in [[0i16; 4], [60, -60, 5, -1]] {
                    let mut frame = params(true, true, true, false);
                    frame.delta_lf_res = res;
                    let mut state = start;
                    let mut d = SymbolDecoder::new(&data).unwrap();
                    let sb = SuperblockCtx::new(0, 0, 64);
                    read_delta_q_lf(&mut d, &sb, mi(0, 0, 4, 4), false, &frame, 100, &mut state);
                    for i in 0..4 {
                        let raw = i32::from(start[i]) + (steps[i] << res);
                        assert_eq!(i32::from(state[i]), raw.clamp(-63, 63), "seed {seed} i {i}");
                        saw_nonzero |= steps[i] != 0;
                        saw_clamp |= raw.abs() > 63;
                    }
                }
            }
        }
        assert!(
            saw_nonzero && saw_clamp,
            "the seeds must exercise a step and the clamp"
        );
    }

    #[test]
    fn without_delta_lf_multi_only_the_first_component_changes() {
        for seed in 1..=16u64 {
            let data = noise(seed, 64);
            let mut frame = params(true, true, false, false);
            frame.delta_lf_res = 1;
            let mut state = [3i16, 4, 5, 6];
            let mut d = SymbolDecoder::new(&data).unwrap();
            let sb = SuperblockCtx::new(0, 0, 64);
            read_delta_q_lf(&mut d, &sb, mi(0, 0, 4, 4), false, &frame, 100, &mut state);
            assert_eq!(state[1..], [4, 5, 6], "seed {seed}");
        }
    }

    #[test]
    fn delta_lf_state_is_untouched_when_no_delta_is_read() {
        let data = noise(7, 64);
        let sb = SuperblockCtx::new(0, 0, 64);
        let mut frame = params(true, true, true, false);
        frame.delta_lf_res = 2;
        let mut state = [9i16, -9, 9, -9];
        // not the first block of the superblock
        let mut d = SymbolDecoder::new(&data).unwrap();
        read_delta_q_lf(&mut d, &sb, mi(4, 0, 4, 4), false, &frame, 100, &mut state);
        assert_eq!(state, [9, -9, 9, -9]);
        // delta_lf_present off
        let frame = params(true, false, true, false);
        let mut d = SymbolDecoder::new(&data).unwrap();
        read_delta_q_lf(&mut d, &sb, mi(0, 0, 4, 4), false, &frame, 100, &mut state);
        assert_eq!(state, [9, -9, 9, -9]);
    }
}
