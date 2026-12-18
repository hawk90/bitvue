//! The slice-data walks on hand-written slices (#910, #1130): the syntax no clip reaches, and
//! that the walks report only the macroblocks they read, with `complete` only when the slice
//! data ends where it must.

use super::cabac::{walk_cabac_skip_run, RANGE_LPS, TRANS_LPS, TRANS_MPS};
use super::cavlc::*;
use super::grids::*;
use super::slice_mbs::*;
use super::types::*;
use super::{DecodeOutcome, Provenance};
use crate::nal::{NalUnit, NalUnitType};
use crate::pps::parse_pps;
use crate::sps::{parse_sps, Sps};
use crate::test_support::{baseline_sps, nal, pps, Bits, PpsFields};
use bitvue_engine::mv_overlay::BlockMode;
use bitvue_engine::qp_heatmap::QP_MISSING;
use proptest::prelude::*;
use std::collections::HashMap;

// ---------------------------------------------------------------------------------------------
// coded_block_pattern (Table 9-4)
// ---------------------------------------------------------------------------------------------

#[test]
fn inter_cbp_is_table_9_4_by_chroma_array_type() {
    // ChromaArrayType 1 or 2: 48 code words, each CBP 0..=47 once.
    let mut seen = [false; 48];
    for code in 0..48 {
        let (luma, chroma) = inter_cbp(code, 1).unwrap();
        assert_eq!(inter_cbp(code, 2), Some((luma, chroma)));
        let cbp = (chroma << 4 | luma) as usize;
        assert!(!seen[cbp], "CBP {cbp} twice");
        seen[cbp] = true;
    }
    assert!(seen.iter().all(|&s| s));
    assert_eq!(inter_cbp(0, 1), Some((0, 0)));
    assert_eq!(inter_cbp(1, 1), Some((0, 1)));
    assert_eq!(inter_cbp(12, 1), Some((15, 2)));
    assert_eq!(inter_cbp(48, 1), None);
    // ChromaArrayType 0 or 3: 16 code words, no chroma CBP.
    for (code, luma) in [(0, 0), (1, 1), (5, 3), (9, 15), (15, 9)] {
        assert_eq!(inter_cbp(code, 0), Some((luma, 0)));
        assert_eq!(inter_cbp(code, 3), Some((luma, 0)));
    }
    assert_eq!(inter_cbp(16, 3), None);
}

// ---------------------------------------------------------------------------------------------
// CAVLC walk
// ---------------------------------------------------------------------------------------------

/// SPS and PPS maps of a baseline `width_mbs` x 1 picture with `f`.
fn maps(width_mbs: u64, f: PpsFields) -> (HashMap<u8, Sps>, HashMap<u8, crate::Pps>) {
    let sps = parse_sps(&baseline_sps(width_mbs, 1)).unwrap();
    let pps = parse_pps(&pps(f)).unwrap();
    (HashMap::from([(0, sps)]), HashMap::from([(0, pps)]))
}

/// mb_type, skip, QP, first L0 MVD, first L0 ref_idx, first L1 MVD, first L1 ref_idx.
type Read = (
    MbType,
    bool,
    Option<i16>,
    Option<(i32, i32)>,
    Option<i8>,
    Option<(i32, i32)>,
    Option<i8>,
);

/// The macroblocks the walk read from `payload` (a slice of nal_unit_type 1, nal_ref_idc 0, or
/// 5 / 3 for `idr`), and whether it read the slice to its end.
fn walk_with(
    payload: Vec<u8>,
    idr: bool,
    maps: &(HashMap<u8, Sps>, HashMap<u8, crate::Pps>),
) -> (Vec<Read>, bool) {
    let nal_unit = if idr {
        nal(NalUnitType::IdrSlice, 3, payload)
    } else {
        nal(NalUnitType::NonIdrSlice, 0, payload)
    };
    let walk = parse_slice_macroblocks(&nal_unit, &maps.0, &maps.1).unwrap();
    let mv = |v: Option<MotionVector>| v.map(|v| (v.x, v.y));
    let mbs = walk
        .mbs
        .iter()
        .map(|m| {
            (
                m.mb_type,
                m.skip,
                m.qp,
                mv(m.mvd_l0),
                m.ref_idx_l0,
                mv(m.mvd_l1),
                m.ref_idx_l1,
            )
        })
        .collect();
    (mbs, walk.complete)
}

/// A P slice header of PPS 0 (nal_ref_idc 0), slice_qp_delta `dqp`.
fn p_slice(first_mb: u64, dqp: i64) -> Bits {
    let mut b = Bits::default();
    b.ue(first_mb).ue(0).ue(0).u(4, 0).u(1, 0).u(1, 0).se(dqp);
    b
}

/// A B slice header of PPS 0 (nal_ref_idc 0): direct_spatial_mv_pred_flag 1, no override, no
/// list modification.
fn b_slice() -> Bits {
    let mut b = Bits::default();
    b.ue(0)
        .ue(1)
        .ue(0)
        .u(4, 0)
        .u(1, 1)
        .u(1, 0)
        .u(1, 0)
        .u(1, 0)
        .se(0);
    b
}

/// An IDR I slice header of PPS 0.
fn idr_i_slice() -> Bits {
    let mut b = Bits::default();
    b.ue(0).ue(7).ue(0).u(4, 0).ue(0).u(1, 0).u(1, 0).se(0);
    b
}

const P_SKIP: MbType = MbType::PSkip;

#[test]
fn cavlc_p_slice_reads_skip_runs_and_inter_macroblocks_to_the_trailing_bits() {
    let m = maps(4, PpsFields::default());
    // mb_skip_run 1, P_L0_16x16 (ref_idx not coded: one reference), MVD (3, -1), CBP 0,
    // mb_skip_run 2: the slice ends.
    let mut b = p_slice(0, 2);
    b.ue(1).ue(0).se(3).se(-1).ue(0).ue(2);
    let unterminated = b.clone();
    let (mbs, complete) = walk_with(b.finish(), false, &m);
    let skip = (P_SKIP, true, Some(28), None, Some(0), None, None);
    assert_eq!(
        mbs,
        [
            skip,
            (
                MbType::PLuma,
                false,
                Some(28),
                Some((3, -1)),
                Some(0),
                None,
                None
            ),
            skip,
            skip,
        ]
    );
    assert!(complete);

    // The same slice without its stop bit, or with a bit after it: not complete.
    let (_, complete) = walk_with(unterminated.bytes(), false, &m);
    assert!(!complete);
    let mut extra = unterminated.clone();
    extra.code("1");
    let mut padded = extra.bytes();
    padded.push(0x80);
    assert!(!walk_with(padded, false, &m).1);
}

#[test]
fn cavlc_skip_run_past_the_picture_or_more_data_after_the_last_macroblock_is_not_complete() {
    let m = maps(2, PpsFields::default());
    // mb_skip_run 3 > PicSizeInMbs 2: nothing reported, not complete.
    let mut b = p_slice(0, 0);
    b.ue(3);
    assert_eq!(walk_with(b.finish(), false, &m), (vec![], false));
    // mb_skip_run 2, then another mb_skip_run: no macroblock left.
    let mut b = p_slice(0, 0);
    b.ue(2).ue(0);
    let (mbs, complete) = walk_with(b.finish(), false, &m);
    assert_eq!(mbs.len(), 2);
    assert!(!complete);
}

#[test]
fn cavlc_mb_qp_delta_follows_7_37_and_its_range() {
    // P_L0_16x16 with CBP code 1 (chroma DC only, Table 9-4): mb_qp_delta, then residual():
    // the walk stops after the macroblock, its QP known.
    for (slice_dqp, delta, want) in [(0, 5, 31), (0, -26, 0), (25, 25, 24), (25, -25, 26)] {
        let m = maps(2, PpsFields::default());
        let mut b = p_slice(0, slice_dqp);
        b.ue(0).ue(0).se(0).se(0).ue(1).se(delta);
        let (mbs, complete) = walk_with(b.finish(), false, &m);
        assert_eq!(mbs.len(), 1, "delta {delta}");
        assert_eq!(mbs[0].2, Some(want), "slice dqp {slice_dqp} delta {delta}");
        assert!(!complete);
    }
    // QP wraps: 51 + 2 = 1 and 0 - 2 = 50 (7-37 modulo 52).
    let m = maps(1, PpsFields::default());
    for (slice_dqp, delta, want) in [(25, 2, 1), (-26, -2, 50)] {
        let mut b = p_slice(0, slice_dqp);
        b.ue(0).ue(0).se(0).se(0).ue(1).se(delta);
        assert_eq!(walk_with(b.finish(), false, &m).0[0].2, Some(want));
    }
    // Out of range (26 for 8-bit): the macroblock is not reported.
    for delta in [26, -27] {
        let mut b = p_slice(0, 0);
        b.ue(0).ue(0).se(0).se(0).ue(1).se(delta);
        assert_eq!(walk_with(b.finish(), false, &m), (vec![], false));
    }
}

#[test]
fn cavlc_skipped_macroblocks_keep_the_previous_qp() {
    // A slice with two runs: MB 0 coded with CBP 0 (no mb_qp_delta: QP = SliceQPY), MB 1
    // skipped (QP_Y,PRED).
    let m = maps(2, PpsFields::default());
    let mut b = p_slice(0, -4);
    b.ue(0).ue(0).se(0).se(0).ue(0).ue(1);
    let (mbs, complete) = walk_with(b.finish(), false, &m);
    assert_eq!(mbs.iter().map(|m| m.2).collect::<Vec<_>>(), [Some(22); 2]);
    assert!(complete);
}

#[test]
fn cavlc_intra_macroblock_stops_the_walk_without_a_qp() {
    let m = maps(3, PpsFields::default());
    // P slice: mb_skip_run 1, mb_type 5 (I_NxN).
    let mut b = p_slice(0, 0);
    b.ue(1).ue(5);
    let (mbs, complete) = walk_with(b.finish(), false, &m);
    assert_eq!(
        mbs,
        [
            (P_SKIP, true, Some(26), None, Some(0), None, None),
            (MbType::I4x4, false, None, None, None, None, None),
        ]
    );
    assert!(!complete);
    // I slice: only the first macroblock's mb_type; nothing is filled in after it.
    for (raw, t) in [(0, MbType::I4x4), (1, MbType::I16x16), (25, MbType::IPCM)] {
        let mut b = idr_i_slice();
        b.ue(raw);
        let (mbs, complete) = walk_with(b.finish(), true, &m);
        assert_eq!(mbs, [(t, false, None, None, None, None, None)]);
        assert!(!complete);
    }
    // mb_type 26 is not an I mb_type: nothing.
    let mut b = idr_i_slice();
    b.ue(26);
    assert_eq!(walk_with(b.finish(), true, &m), (vec![], false));
}

#[test]
fn cavlc_te_ref_idx_is_one_inverted_bit_for_two_references_and_ue_for_more() {
    for (num_ref_minus1, ref_code, want) in [(1, "1", 0), (1, "0", 1), (2, "011", 2)] {
        let m = maps(
            1,
            PpsFields {
                num_ref_idx_l0_minus1: num_ref_minus1,
                ..PpsFields::default()
            },
        );
        let mut b = p_slice(0, 0);
        b.ue(0).ue(0).code(ref_code).se(3).se(-1).ue(0);
        let (mbs, complete) = walk_with(b.finish(), false, &m);
        assert_eq!(
            mbs,
            [(
                MbType::PLuma,
                false,
                Some(26),
                Some((3, -1)),
                Some(want),
                None,
                None
            )]
        );
        assert!(complete);
    }
    // ue(v) 3 with two references active (range 2): out of range, not reported.
    let m = maps(
        1,
        PpsFields {
            num_ref_idx_l0_minus1: 2,
            ..PpsFields::default()
        },
    );
    let mut b = p_slice(0, 0);
    b.ue(0).ue(0).ue(3).se(0).se(0).ue(0);
    assert_eq!(walk_with(b.finish(), false, &m), (vec![], false));
}

#[test]
fn cavlc_p_8x8_reads_every_sub_partition_mvd_and_p_8x8ref0_has_no_ref_idx() {
    let two_refs = PpsFields {
        num_ref_idx_l0_minus1: 1,
        ..PpsFields::default()
    };
    let m = maps(2, two_refs);
    // P_8x8: sub_mb_type 3 (4x4: 4 MVDs), 1 (8x4: 2), 2 (4x8: 2), 0 (8x8: 1), four ref_idx
    // (te, one bit each: 0 0 1 0 -> "1101"), nine MVD pairs, CBP 0, mb_skip_run 1.
    let mut b = p_slice(0, 0);
    b.ue(0).ue(3).ue(3).ue(1).ue(2).ue(0).code("1101");
    b.se(7).se(-7);
    for i in 1..9 {
        b.se(i).se(0);
    }
    b.ue(0).ue(1);
    let (mbs, complete) = walk_with(b.finish(), false, &m);
    assert_eq!(
        mbs[0],
        (
            MbType::P8x8,
            false,
            Some(26),
            Some((7, -7)),
            Some(0),
            None,
            None
        )
    );
    assert_eq!(mbs.len(), 2);
    assert!(complete);
    // P_8x8ref0 (mb_type 4): no ref_idx_l0 (every one is 0, 7.4.5.1), four 8x8 MVDs.
    let mut b = p_slice(0, 0);
    b.ue(0).ue(4).ue(0).ue(0).ue(0).ue(0);
    for i in 0..4 {
        b.se(i + 1).se(0);
    }
    b.ue(0).ue(1);
    let (mbs, complete) = walk_with(b.finish(), false, &m);
    assert_eq!(
        mbs[0],
        (
            MbType::P8x8,
            false,
            Some(26),
            Some((1, 0)),
            Some(0),
            None,
            None
        )
    );
    assert!(complete);
    // sub_mb_type 4 is not a P sub_mb_type: not reported.
    let mut b = p_slice(0, 0);
    b.ue(0).ue(3).ue(4).ue(0).ue(0).ue(0);
    assert_eq!(walk_with(b.finish(), false, &m), (vec![], false));
}

#[test]
fn cavlc_b_macroblocks_read_the_lists_of_table_7_14() {
    let m = maps(2, PpsFields::default());
    let b_skip = (MbType::BSkip, true, Some(26), None, None, None, None);
    let walk = |b: &mut Bits| walk_with(b.finish(), false, &m);
    // B_Direct_16x16 (0): no mb_pred; CBP 0; mb_skip_run 1.
    let mut b = b_slice();
    b.ue(0).ue(0).ue(0).ue(1);
    assert_eq!(
        walk(&mut b),
        (
            vec![
                (MbType::BDirect, false, Some(26), None, None, None, None),
                b_skip
            ],
            true
        )
    );
    // B_L1_16x16 (2): ref_idx_l1 not coded (one reference), one L1 MVD.
    let mut b = b_slice();
    b.ue(0).ue(2).se(5).se(6).ue(0).ue(1);
    assert_eq!(
        walk(&mut b).0[0],
        (
            MbType::B16x16,
            false,
            Some(26),
            None,
            None,
            Some((5, 6)),
            Some(0)
        )
    );
    // B_Bi_16x16 (3): L0 then L1 MVD.
    let mut b = b_slice();
    b.ue(0).ue(3).se(1).se(2).se(3).se(4).ue(0).ue(1);
    assert_eq!(
        walk(&mut b).0[0],
        (
            MbType::B16x16,
            false,
            Some(26),
            Some((1, 2)),
            Some(0),
            Some((3, 4)),
            Some(0)
        )
    );
    // B_L0_Bi_16x8 (12): partition 0 L0, partition 1 Bi: two L0 MVDs, one L1 MVD.
    let mut b = b_slice();
    b.ue(0)
        .ue(12)
        .se(1)
        .se(0)
        .se(2)
        .se(0)
        .se(3)
        .se(0)
        .ue(0)
        .ue(1);
    let (mbs, complete) = walk(&mut b);
    assert_eq!(
        mbs[0],
        (
            MbType::B16x8,
            false,
            Some(26),
            Some((1, 0)),
            Some(0),
            Some((3, 0)),
            Some(0)
        )
    );
    assert!(complete);
    // B_L1_L0_8x16 (11): partition 0 L1, partition 1 L0; the L0 MVDs come first.
    let mut b = b_slice();
    b.ue(0).ue(11).se(1).se(0).se(2).se(0).ue(0).ue(1);
    assert_eq!(
        walk(&mut b).0[0],
        (
            MbType::B8x16,
            false,
            Some(26),
            Some((1, 0)),
            Some(0),
            Some((2, 0)),
            Some(0)
        )
    );
    // B_8x8 (22): sub_mb_type 0 (direct), 3 (Bi 8x8), 10 (L0 4x4), 2 (L1 8x8): L0 MVDs of
    // the Bi and the 4x4 partitions (1 + 4), L1 MVDs of the Bi and L1 (1 + 1).
    let mut b = b_slice();
    b.ue(0).ue(22).ue(0).ue(3).ue(10).ue(2);
    for i in 0..5 {
        b.se(10 + i).se(0);
    }
    b.se(20).se(0).se(21).se(0);
    b.ue(0).ue(1);
    let (mbs, complete) = walk(&mut b);
    assert_eq!(
        mbs[0],
        (
            MbType::B8x8,
            false,
            Some(26),
            Some((10, 0)),
            Some(0),
            Some((20, 0)),
            Some(0)
        )
    );
    assert!(complete);
    // mb_type 23 is I_NxN in a B slice: the walk stops there.
    let mut b = b_slice();
    b.ue(0).ue(23);
    assert_eq!(
        walk(&mut b),
        (
            vec![(MbType::I4x4, false, None, None, None, None, None)],
            false
        )
    );
}

#[test]
fn slice_data_partition_a_reads_every_inter_macroblock_without_residual() {
    let m = maps(3, PpsFields::default());
    // Partition A: header, slice_id ue(v), then the macroblock layers without residual():
    // mb_skip_run 0, P_L0_16x16 with CBP code 1 and mb_qp_delta 2, mb_skip_run 0, the same
    // with mb_qp_delta -1, mb_skip_run 1.
    let mut b = p_slice(0, 0);
    b.ue(0);
    b.ue(0).ue(0).se(1).se(1).ue(1).se(2);
    b.ue(0).ue(0).se(2).se(2).ue(1).se(-1);
    b.ue(1);
    let walk =
        parse_slice_macroblocks(&nal(NalUnitType::SliceDataA, 0, b.finish()), &m.0, &m.1).unwrap();
    let qps: Vec<_> = walk.mbs.iter().map(|m| m.qp).collect();
    assert_eq!(qps, [Some(28), Some(27), Some(27)]);
    assert!(walk.complete);
}

#[test]
fn a_slice_starting_past_the_last_macroblock_has_no_macroblocks() {
    for cabac in [false, true] {
        let m = maps(
            3,
            PpsFields {
                cabac,
                ..PpsFields::default()
            },
        );
        for first_mb in [3, 5, u64::from(u32::MAX - 1)] {
            let mut b = Bits::default();
            b.ue(first_mb).ue(0).ue(0).u(4, 0).u(1, 0).u(1, 0);
            if cabac {
                b.ue(0);
            }
            b.se(0).u(32, 0).u(32, 0);
            let walk =
                parse_slice_macroblocks(&nal(NalUnitType::NonIdrSlice, 0, b.finish()), &m.0, &m.1)
                    .unwrap();
            assert!(walk.mbs.is_empty(), "cabac {cabac}, first_mb {first_mb}");
            assert!(!walk.complete);
        }
    }
}

#[test]
fn slices_the_walk_does_not_follow_are_errors_not_guesses() {
    let m = maps(2, PpsFields::default());
    // No parameter sets: the header does not parse.
    let mut b = p_slice(0, 0);
    b.ue(2);
    let slice = nal(NalUnitType::NonIdrSlice, 0, b.finish());
    assert!(parse_slice_macroblocks(&slice, &HashMap::new(), &HashMap::new()).is_err());
    assert!(parse_slice_macroblocks(&slice, &m.0, &m.1).is_ok());
    // Slice groups (FMO).
    let mut fmo = m.1.clone();
    fmo.get_mut(&0).unwrap().num_slice_groups_minus1 = 1;
    assert!(parse_slice_macroblocks(&slice, &m.0, &fmo).is_err());
    // MBAFF frame.
    let mut mbaff = m.0.clone();
    let sps = mbaff.get_mut(&0).unwrap();
    sps.frame_mbs_only_flag = false;
    sps.mb_adaptive_frame_field_flag = true;
    // P slice header with field_pic_flag 0 after frame_num.
    let mut h = Bits::default();
    h.ue(0)
        .ue(0)
        .ue(0)
        .u(4, 0)
        .u(1, 0)
        .u(1, 0)
        .u(1, 0)
        .se(0)
        .ue(1);
    let frame_slice = nal(NalUnitType::NonIdrSlice, 0, h.finish());
    assert!(parse_slice_macroblocks(&frame_slice, &mbaff, &m.1).is_err());
}

// ---------------------------------------------------------------------------------------------
// CABAC walk
// ---------------------------------------------------------------------------------------------

/// The arithmetic encoder of 9.3.4.2 (InitEncoder, EncodeDecision, EncodeFlush), enough to
/// write mb_skip_flag and end_of_slice_flag bins.
struct Encoder {
    low: u32,
    range: u32,
    first_bit: bool,
    outstanding: u32,
    bits: Vec<bool>,
}

impl Encoder {
    fn new() -> Self {
        Encoder {
            low: 0,
            range: 510,
            first_bit: true,
            outstanding: 0,
            bits: Vec::new(),
        }
    }

    fn put_bit(&mut self, b: bool) {
        if self.first_bit {
            self.first_bit = false;
        } else {
            self.bits.push(b);
        }
        for _ in 0..self.outstanding {
            self.bits.push(!b);
        }
        self.outstanding = 0;
    }

    fn renorm(&mut self) {
        while self.range < 256 {
            if self.low < 256 {
                self.put_bit(false);
            } else if self.low >= 512 {
                self.low -= 512;
                self.put_bit(true);
            } else {
                self.low -= 256;
                self.outstanding += 1;
            }
            self.range <<= 1;
            self.low <<= 1;
        }
    }

    fn decision(&mut self, ctx: &mut (u8, u8), bin: u8) {
        let (state, mps) = ctx;
        let lps = u32::from(RANGE_LPS[*state as usize][((self.range >> 6) & 3) as usize]);
        self.range -= lps;
        if bin != *mps {
            self.low += self.range;
            self.range = lps;
            if *state == 0 {
                *mps = 1 - *mps;
            }
            *state = TRANS_LPS[*state as usize];
        } else {
            *state = TRANS_MPS[*state as usize];
        }
        self.renorm();
    }

    /// EncodeTerminate; with 1 also EncodeFlush, whose last bit is the rbsp_stop_one_bit.
    fn terminate(&mut self, bin: bool) {
        self.range -= 2;
        if bin {
            self.low += self.range;
            self.range = 2;
            self.renorm();
            self.put_bit((self.low >> 9) & 1 == 1);
            self.bits.push((self.low >> 8) & 1 == 1);
            self.bits.push(true);
        } else {
            self.renorm();
        }
    }
}

/// The CABAC slice data of `skips` skipped macroblocks; with `end` the slice ends after them
/// (end_of_slice_flag 1), otherwise a macroblock with mb_skip_flag 0 follows (and the encoder is
/// flushed so the data stays readable).
fn cabac_skips(skips: u32, end: bool, b_slice: bool, idc: u32, qp: i32) -> Vec<bool> {
    let init = if b_slice {
        [(18, 64), (26, 34), (20, 40)][idc as usize]
    } else {
        [(23, 33), (22, 25), (29, 16)][idc as usize]
    };
    let mut ctx = super::cabac::cabac_init_ctx(init, qp);
    let mut e = Encoder::new();
    for i in 0..skips {
        e.decision(&mut ctx, 1);
        e.terminate(end && i + 1 == skips);
    }
    if !end {
        e.decision(&mut ctx, 0);
        e.terminate(true);
    }
    e.bits
}

fn to_bytes(bits: &[bool]) -> Vec<u8> {
    Bits(bits.to_vec()).bytes()
}

/// The addresses the CABAC walk reports for `data`, and its result.
fn cabac_walk(data: &[u8], first: u32, total: u32, b: bool, idc: u32, qp: i32) -> (Vec<u32>, bool) {
    let mut got = Vec::new();
    let complete = walk_cabac_skip_run(data, 0, first, total, b, idc, qp, |a| got.push(a));
    (got, complete)
}

#[test]
fn cabac_all_skipped_slice_is_complete_at_its_stop_bit() {
    for b in [false, true] {
        for idc in 0..3 {
            for qp in [0, 13, 26, 34, 51] {
                let data = to_bytes(&cabac_skips(6, true, b, idc, qp));
                let (got, complete) = cabac_walk(&data, 0, 6, b, idc, qp);
                assert_eq!(got, (0..6).collect::<Vec<_>>(), "b {b} idc {idc} qp {qp}");
                assert!(complete, "b {b} idc {idc} qp {qp}");
                // A 1 after the stop bit's byte: not at the end.
                let mut extra = data.clone();
                extra.push(1);
                assert!(!cabac_walk(&extra, 0, 6, b, idc, qp).1);
            }
        }
    }
}

#[test]
fn cabac_walk_stops_at_the_first_coded_macroblock() {
    let data = to_bytes(&cabac_skips(3, false, false, 0, 30));
    let (got, complete) = cabac_walk(&data, 2, 10, false, 0, 30);
    assert_eq!(got, [2, 3, 4]);
    assert!(!complete);
    // end_of_slice_flag 0 after the last macroblock of the picture: not complete.
    let data = to_bytes(&cabac_skips(5, false, false, 0, 30));
    let (got, complete) = cabac_walk(&data, 0, 4, false, 0, 30);
    assert_eq!(got, [0, 1, 2, 3]);
    assert!(!complete);
    // cabac_init_idc 3 does not exist; data shorter than codIOffset.
    assert_eq!(cabac_walk(&data, 0, 4, false, 3, 30), (vec![], false));
    assert_eq!(cabac_walk(&[0x12], 0, 4, false, 0, 30), (vec![], false));
}

proptest! {
    /// Every run of skipped macroblocks the encoder writes reads back, and only a slice that
    /// ends after them is complete.
    #[test]
    fn cabac_skip_runs_read_back(skips in 1u32..40, end: bool, b: bool, idc in 0u32..3, qp in 0i32..52, first in 0u32..5) {
        let data = to_bytes(&cabac_skips(skips, end, b, idc, qp));
        let total = first + skips + u32::from(!end);
        let (got, complete) = cabac_walk(&data, first, total, b, idc, qp);
        prop_assert_eq!(got, (first..first + skips).collect::<Vec<_>>());
        prop_assert_eq!(complete, end);
    }

    /// Cutting the data never makes a slice complete that is complete only with all of it, and
    /// never reports more macroblocks.
    #[test]
    fn cabac_truncation_never_reads_more(skips in 1u32..30, qp in 0i32..52, cut in 0usize..64) {
        let data = to_bytes(&cabac_skips(skips, true, false, 0, qp));
        let full = cabac_walk(&data, 0, skips, false, 0, qp);
        let cut = cut.min(data.len().saturating_sub(1));
        let short = cabac_walk(&data[..cut], 0, skips, false, 0, qp);
        prop_assert!(short.0.len() <= full.0.len());
        prop_assert!(!short.1 || short == full);
    }
}

#[test]
fn cabac_slice_walk_reads_the_alignment_bits_first() {
    let cabac = PpsFields {
        cabac: true,
        ..PpsFields::default()
    };
    let m = maps(4, cabac);
    let slice = |align: &str| {
        // P slice header (cabac_init_idc 0, slice_qp_delta 4), cabac_alignment_one_bits.
        let mut b = Bits::default();
        b.ue(0).ue(0).ue(0).u(4, 0).u(1, 0).u(1, 0).ue(0).se(4);
        let pad = (8 - b.0.len() % 8) % 8;
        b.code(&align[..pad.min(align.len())]);
        b.0.extend(cabac_skips(4, true, false, 0, 30));
        let bytes = b.bytes();
        parse_slice_macroblocks(&nal(NalUnitType::NonIdrSlice, 0, bytes), &m.0, &m.1).unwrap()
    };
    let walk = slice("11111111");
    assert_eq!(walk.mbs.len(), 4);
    assert!(walk
        .mbs
        .iter()
        .all(|m| m.skip && m.qp == Some(30) && m.ref_idx_l0 == Some(0)));
    assert!(walk.complete);
    // A cabac_alignment_one_bit of 0: the slice is not walked.
    let walk = slice("01111111");
    assert!(walk.mbs.is_empty());
    assert!(!walk.complete);
}

// ---------------------------------------------------------------------------------------------
// Pictures and grids
// ---------------------------------------------------------------------------------------------

fn params_nals(width_mbs: u64, f: PpsFields) -> Vec<NalUnit> {
    vec![
        nal(NalUnitType::Sps, 3, baseline_sps(width_mbs, 1)),
        nal(NalUnitType::Pps, 3, pps(f)),
    ]
}

/// A complete CAVLC P slice of a `width`-macroblock picture from `first` over `n` skipped
/// macroblocks, slice_qp_delta `dqp`.
fn skip_slice(first: u64, n: u64, dqp: i64) -> NalUnit {
    let mut b = p_slice(first, dqp);
    b.ue(n);
    nal(NalUnitType::NonIdrSlice, 0, b.finish())
}

fn picture(width: u64, slices: &[NalUnit]) -> (Vec<NalUnit>, Sps) {
    let mut nals = params_nals(width, PpsFields::default());
    nals.extend_from_slice(slices);
    (nals, parse_sps(&baseline_sps(width, 1)).unwrap())
}

#[test]
fn provenance_is_verified_only_when_every_macroblock_is_read_to_the_slice_ends() {
    let outcome = |slices: &[NalUnit]| {
        let (nals, sps) = picture(4, slices);
        (
            decode_outcome(&nals, &sps).unwrap(),
            frame_provenance(&nals, &sps),
        )
    };
    let o = |decoded, end| DecodeOutcome {
        units_total: 4,
        units_decoded: decoded,
        end_conformant: end,
    };
    // Two slices covering the picture.
    assert_eq!(
        outcome(&[skip_slice(0, 2, 0), skip_slice(2, 2, 0)]),
        (o(4, true), Provenance::Verified)
    );
    // The second slice missing: half the picture.
    assert_eq!(
        outcome(&[skip_slice(0, 2, 0)]),
        (o(2, true), Provenance::Unverified)
    );
    // The same macroblocks twice: not conformant.
    assert_eq!(
        outcome(&[skip_slice(0, 4, 0), skip_slice(2, 2, 0)]),
        (o(4, false), Provenance::Unverified)
    );
    // A slice whose header does not parse next to a good one.
    let broken = nal(NalUnitType::NonIdrSlice, 0, vec![0x00]);
    assert_eq!(
        outcome(&[skip_slice(0, 4, 0), broken.clone()]),
        (o(4, false), Provenance::Unverified)
    );
    // Nothing decoded.
    assert_eq!(outcome(&[]), (o(0, false), Provenance::Scaffold));
    assert_eq!(outcome(&[broken]), (o(0, false), Provenance::Scaffold));
    // A redundant slice (redundant_pic_cnt > 0) is not walked: covered by the clips.
}

#[test]
fn grids_leave_unread_macroblocks_missing() {
    // A 4-macroblock picture with only its first two macroblocks read (QP 30).
    let (nals, sps) = picture(4, &[skip_slice(0, 2, 4)]);
    let qp = extract_qp_grid(&nals, &sps).unwrap();
    assert_eq!(qp.qp, [30, 30, QP_MISSING, QP_MISSING]);
    assert_eq!(qp.missing, QP_MISSING);
    let mv = extract_mv_grid(&nals, &sps).unwrap();
    assert!(mv.mv_l0.iter().chain(&mv.mv_l1).all(|v| v.is_missing()));
    assert_eq!(
        mv.mode.unwrap(),
        [
            BlockMode::Skip,
            BlockMode::Skip,
            BlockMode::None,
            BlockMode::None
        ]
    );
    assert_eq!(
        extract_prediction_mode_grid(&nals, &sps).unwrap().4,
        [Some(2), Some(2), None, None]
    );
    assert_eq!(
        extract_mb_type_grid(&nals, &sps).unwrap().4,
        [Some(10), Some(10), None, None]
    );
    let (_, _, _, _, l0, l1) = extract_ref_idx_grid(&nals, &sps).unwrap();
    assert_eq!(l0, [Some(0), Some(0), None, None]);
    assert_eq!(l1, [None; 4]);
    let blocks: Vec<_> = extract_partition_grid(&nals, &sps)
        .unwrap()
        .blocks
        .iter()
        .map(|b| (b.x, b.y))
        .collect();
    assert_eq!(blocks, [(0, 0), (16, 0)]);
}

#[test]
fn grids_without_slices_are_all_missing() {
    let sps = sized_sps(3, 2);
    let (w, h, bw, bh, modes) = extract_prediction_mode_grid(&[], &sps).unwrap();
    assert_eq!((w, h, bw, bh), (48, 32, 16, 16));
    assert_eq!(modes, vec![None; 6]);
    assert_eq!(extract_mb_type_grid(&[], &sps).unwrap().4, vec![None; 6]);
    let (_, _, _, _, l0, l1) = extract_ref_idx_grid(&[], &sps).unwrap();
    assert_eq!((l0, l1), (vec![None; 6], vec![None; 6]));
    assert_eq!(extract_qp_grid(&[], &sps).unwrap().qp, vec![QP_MISSING; 6]);
    assert!(extract_partition_grid(&[], &sps).unwrap().blocks.is_empty());
    let mv = extract_mv_grid(&[], &sps).unwrap();
    assert!(mv.mode.unwrap().iter().all(|&m| m == BlockMode::None));
    assert_eq!(frame_provenance(&[], &sps), Provenance::Scaffold);
}

/// A hand-built SPS of `w` x `h` macroblocks: only the size fields matter to the grids.
fn sized_sps(w: u32, h: u32) -> Sps {
    let mut sps = parse_sps(&baseline_sps(1, 1)).unwrap();
    sps.pic_width_in_mbs_minus1 = w - 1;
    sps.pic_height_in_map_units_minus1 = h - 1;
    sps
}

#[test]
fn grids_reject_a_macroblock_count_that_overflows_or_is_too_large() {
    for sps in [
        sized_sps(65536, 65537),
        sized_sps(65536, 65536),
        sized_sps(65535, 65535),
    ] {
        assert!(extract_qp_grid(&[], &sps).is_err());
        assert!(extract_mv_grid(&[], &sps).is_err());
        assert!(extract_prediction_mode_grid(&[], &sps).is_err());
        assert!(extract_mb_type_grid(&[], &sps).is_err());
        assert!(extract_ref_idx_grid(&[], &sps).is_err());
        assert!(extract_partition_grid(&[], &sps).is_err());
        assert!(decode_outcome(&[], &sps).is_err());
        assert_eq!(frame_provenance(&[], &sps), Provenance::Scaffold);
    }
}

/// Provenance ranked Scaffold < Unverified < Verified.
fn rank(p: Provenance) -> u8 {
    match p {
        Provenance::Scaffold => 0,
        Provenance::Unverified => 1,
        Provenance::Verified => 2,
    }
}

proptest! {
    /// Metamorphic: cutting the slice data never raises the picture's provenance and never
    /// reports more macroblocks.
    #[test]
    fn truncating_a_slice_never_raises_provenance(n in 1u64..8, coded in 0u64..3, cut in 0usize..16) {
        let width = n + coded;
        let mut b = p_slice(0, 0);
        b.ue(n);
        for i in 0..coded {
            if i > 0 {
                b.ue(0); // mb_skip_run
            }
            b.ue(0).se(1).se(-1).ue(0); // P_L0_16x16, MVD, CBP 0
        }
        let slice = nal(NalUnitType::NonIdrSlice, 0, b.finish());
        let (nals, sps) = picture(width, std::slice::from_ref(&slice));
        let full = decode_outcome(&nals, &sps).unwrap();
        let mut short = slice;
        let keep = short.payload.len().saturating_sub(cut);
        short.payload.truncate(keep);
        let (nals, sps) = picture(width, &[short]);
        let o = decode_outcome(&nals, &sps).unwrap();
        prop_assert!(o.units_decoded <= full.units_decoded);
        prop_assert!(rank(o.provenance()) <= rank(full.provenance()));
        prop_assert!(!o.is_verified() || cut == 0);
    }
}
