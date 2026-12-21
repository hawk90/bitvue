//! The slice-data walks on hand-written slices (#910, #1130): the syntax no clip reaches, and
//! that the walks report only the macroblocks they read, with `complete` only when the slice
//! data ends where it must.

use super::cabac::{RANGE_LPS, TRANS_LPS, TRANS_MPS};
use super::cabac_init::CABAC_INIT_MN;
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
fn cbp_is_table_9_4_by_chroma_array_type_and_prediction() {
    for intra in [false, true] {
        // ChromaArrayType 1 or 2: 48 code words, each CBP 0..=47 once.
        let mut seen = [false; 48];
        for code in 0..48 {
            let (luma, chroma) = cbp(code, 1, intra).unwrap();
            assert_eq!(cbp(code, 2, intra), Some((luma, chroma)));
            let v = (chroma << 4 | luma) as usize;
            assert!(!seen[v], "CBP {v} twice");
            seen[v] = true;
        }
        assert!(seen.iter().all(|&s| s));
        assert_eq!(cbp(48, 1, intra), None);
        // ChromaArrayType 0 or 3: 16 code words, no chroma CBP.
        let mut seen = [false; 16];
        for code in 0..16 {
            let (luma, chroma) = cbp(code, 0, intra).unwrap();
            assert_eq!((chroma, cbp(code, 3, intra)), (0, Some((luma, 0))));
            assert!(!seen[luma as usize]);
            seen[luma as usize] = true;
        }
        assert_eq!(cbp(16, 3, intra), None);
    }
    // Spot values of both columns, including the end of the inter column (codeNum 28..47 used
    // to be out of order).
    for (code, intra, v) in [
        (0, false, 0),
        (1, false, 16),
        (12, false, 47),
        (27, false, 40),
        (28, false, 39),
        (31, false, 46),
        (32, false, 17),
        (46, false, 38),
        (47, false, 41),
        (0, true, 47),
        (3, true, 0),
        (16, true, 16),
        (29, true, 1),
        (47, true, 41),
    ] {
        assert_eq!(
            cbp(code, 1, intra),
            Some((v & 15, v >> 4)),
            "{code} {intra}"
        );
    }
    for (code, intra, luma) in [
        (0, false, 0),
        (9, false, 15),
        (15, false, 9),
        (0, true, 15),
        (1, true, 0),
        (15, true, 9),
    ] {
        assert_eq!(cbp(code, 0, intra), Some((luma, 0)));
    }
}

// ---------------------------------------------------------------------------------------------
// residual_block_cavlc (9.2)
// ---------------------------------------------------------------------------------------------

/// read_residual_block on the bit string `bits` (spaces ignored) with `nc` / `max`: the block,
/// the number of bits it read and its levelVal values; `None` when it did not read.
fn residual_levels(bits: &str, nc: i32, max: u8) -> Option<(u8, u8, usize, Vec<i32>)> {
    let mut b = Bits::default();
    b.code(&bits.replace(' ', "")).code("1");
    let data = b.bytes();
    let mut reader = crate::bitreader::BitReader::new(&data);
    let block = read_residual_block(&mut reader, nc, max)?;
    let levels = block.levels[..usize::from(block.total_coeff)].to_vec();
    Some((
        block.total_coeff,
        block.trailing_ones,
        reader.bit_position(),
        levels,
    ))
}

/// [`residual_levels`] without the levels.
fn residual(bits: &str, nc: i32, max: u8) -> Option<(u8, u8, usize)> {
    residual_levels(bits, nc, max).map(|(t, o, n, _)| (t, o, n))
}

#[test]
fn residual_block_reads_levels_total_zeros_and_runs_to_their_end() {
    // nC 0: coeff_token "01" (TotalCoeff 1, TrailingOnes 1), its sign, total_zeros 2 ("010",
    // tzVlcIndex 1).
    assert_eq!(residual_levels("01 0 010", 0, 16), Some((1, 1, 6, vec![1])));
    assert_eq!(
        residual_levels("01 1 010", 0, 16),
        Some((1, 1, 6, vec![-1]))
    );
    // The same block coded at nC 2..3 ("10"), 4..7 ("1110"), >= 8 (6-bit FLC "000001").
    assert_eq!(residual("10 0 010", 2, 16), Some((1, 1, 6)));
    assert_eq!(residual("1110 0 010", 7, 16), Some((1, 1, 8)));
    assert_eq!(residual("000001 0 010", 8, 16), Some((1, 1, 10)));
    // TotalCoeff 0 at every table: coeff_token only.
    for (nc, code) in [
        (0, "1"),
        (3, "11"),
        (4, "1111"),
        (9, "000011"),
        (-1, "01"),
        (-2, "1"),
    ] {
        assert_eq!(residual(code, nc, 16), Some((0, 0, code.len())), "nC {nc}");
    }
    // TotalCoeff 1, TrailingOnes 0 ("000101"): level_prefix 14 with suffixLength 0 has a 4-bit
    // level_suffix; level_prefix 15 a 12-bit one (levelCode += 15); level_prefix 16 a 13-bit
    // one (levelCode += (1 << 13) - 4096); then total_zeros 0 ("1"). The first level after
    // fewer than 3 trailing ones has levelCode += 2:
    // - 14 + 10 + 2 = 26 -> 14;
    // - 15 + 4095 + 15 + 2 = 4127 -> -2064;
    // - 15 + 0 + 15 + 4096 + 2 = 4128 -> 2065.
    let zeros = |n: usize| "0".repeat(n);
    for (bits, len, level) in [
        (format!("000101 {}1 1010 1", zeros(14)), 6 + 15 + 4 + 1, 14),
        (
            format!("000101 {}1 {} 1", zeros(15), "1".repeat(12)),
            6 + 16 + 12 + 1,
            -2064,
        ),
        (
            format!("000101 {}1 {} 1", zeros(16), "0".repeat(13)),
            6 + 17 + 13 + 1,
            2065,
        ),
    ] {
        assert_eq!(
            residual_levels(&bits, 0, 16),
            Some((1, 0, len, vec![level]))
        );
    }
    // level_prefix 15 at suffixLength 1 (TotalCoeff 11 at nC >= 8, "101000"): levelCode
    // (15 << 1) + 12-bit suffix 1 + 2 = 33 -> -17 (no +15: that is for suffixLength 0 only);
    // suffixLength 2 after it: ten levels "100" (levelCode 0 -> 1), total_zeros 0 ("0000").
    let tail = "100".repeat(10);
    assert_eq!(
        residual_levels(
            &format!("101000 {}1 000000000001 {tail} 0000", zeros(15)),
            8,
            16
        ),
        Some((
            11,
            0,
            6 + 16 + 12 + 30 + 4,
            [vec![-17], vec![1; 10]].concat()
        ))
    );
    // suffixLength adaptation: TotalCoeff 3, TrailingOnes 0 at nC 0 ("000000111"), levels
    // in reverse scan order:
    // - level_prefix 4 at suffixLength 0: levelCode 4 + 2 = 6, |level| 4 > 3: suffixLength 2;
    // - level_prefix 0 at suffixLength 2: 2-bit suffix "11", levelCode 3, |level| 2: stays 2;
    // - level_prefix 1, suffix "00": levelCode 4, |level| 3;
    // then total_zeros 0 at tzVlcIndex 3 ("0101").
    assert_eq!(
        residual_levels("000000111 00001 1 11 01 00 0101", 0, 16),
        Some((3, 0, 9 + 5 + 3 + 4 + 4, vec![4, -2, 3]))
    );
    // TotalCoeff > 10 with TrailingOnes < 3 starts at suffixLength 1: TotalCoeff 11 at nC >= 8
    // ("101000": TotalCoeff - 1 = 10, TrailingOnes 0), eleven levels "1 0" (level_prefix 0, a
    // 1-bit suffix 0), total_zeros 0 at tzVlcIndex 11 ("0000").
    assert_eq!(
        residual(&format!("101000 {} 0000", "10".repeat(11)), 8, 16),
        Some((11, 0, 6 + 22 + 4))
    );
    // Runs: TotalCoeff 2, TrailingOnes 2 at nC 0 ("001"), signs, total_zeros 3 at tzVlcIndex 2
    // ("100"), run_before at zerosLeft 3 ("01": run 2).
    assert_eq!(
        residual("001 00 100 01", 0, 16),
        Some((2, 2, 3 + 2 + 3 + 2))
    );
    // Chroma DC 4:2:0: TotalCoeff 1, TrailingOnes 1 ("1"), sign, total_zeros 3 ("000").
    assert_eq!(residual("1 0 000", -1, 4), Some((1, 1, 5)));
    // Chroma DC 4:2:2: TotalCoeff 1, TrailingOnes 1 ("01"), sign, total_zeros 7 ("00000").
    assert_eq!(residual("01 0 00000", -2, 8), Some((1, 1, 8)));
}

#[test]
fn residual_block_rejects_values_out_of_range() {
    // nC >= 8: TotalCoeff 1 with TrailingOnes 2 is no coeff_token.
    assert_eq!(residual("000010", 8, 16), None);
    // TotalCoeff 16 (FLC "111100") in an AC block of 15 coefficients.
    assert_eq!(residual("111100", 8, 15), None);
    // TotalCoeff 1 with total_zeros 15 ("000000001") in a block of 15 coefficients.
    assert_eq!(residual("01 0 000000001", 0, 15), None);
    assert_eq!(residual("01 0 000000001", 0, 16), Some((1, 1, 12)));
    // run_before 14 ("00000000001") with zerosLeft 7: TotalCoeff 2, TrailingOnes 2, total_zeros
    // 7 at tzVlcIndex 2 ("0011").
    assert_eq!(residual("001 00 0011 00000000001", 0, 16), None);
    // nC < -2 is no table; a level_prefix longer than 31 bits does not read.
    assert_eq!(residual("1", -3, 16), None);
    assert_eq!(residual(&format!("000101 {}", "0".repeat(40)), 0, 16), None);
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
    // P_L0_16x16 with CBP code 1 (chroma DC only, Table 9-4): mb_qp_delta, then residual(): the
    // Cb and Cr DC blocks, each coeff_token "01" (TotalCoeff 0, nC -1).
    for (slice_dqp, delta, want) in [(0, 5, 31), (0, -26, 0), (25, 25, 24), (25, -25, 26)] {
        let m = maps(2, PpsFields::default());
        let mut b = p_slice(0, slice_dqp);
        b.ue(0).ue(0).se(0).se(0).ue(1).se(delta).code("0101");
        let (mbs, complete) = walk_with(b.finish(), false, &m);
        assert_eq!(mbs.len(), 1, "delta {delta}");
        assert_eq!(mbs[0].2, Some(want), "slice dqp {slice_dqp} delta {delta}");
        assert!(complete);
    }
    // QP wraps: 51 + 2 = 1 and 0 - 2 = 50 (7-37 modulo 52).
    let m = maps(1, PpsFields::default());
    for (slice_dqp, delta, want) in [(25, 2, 1), (-26, -2, 50)] {
        let mut b = p_slice(0, slice_dqp);
        b.ue(0).ue(0).se(0).se(0).ue(1).se(delta).code("0101");
        assert_eq!(
            walk_with(b.finish(), false, &m),
            (
                vec![(
                    MbType::PLuma,
                    false,
                    Some(want),
                    Some((0, 0)),
                    Some(0),
                    None,
                    None
                )],
                true
            )
        );
    }
    // Out of range (26 for 8-bit): the macroblock is not reported.
    for delta in [26, -27] {
        let mut b = p_slice(0, 0);
        b.ue(0).ue(0).se(0).se(0).ue(1).se(delta).code("0101");
        assert_eq!(walk_with(b.finish(), false, &m), (vec![], false));
    }
    // The residual cut short (one chroma DC block): the macroblock is not reported.
    let mut b = p_slice(0, 0);
    b.ue(0).ue(0).se(0).se(0).ue(1).se(0).code("01");
    assert_eq!(walk_with(b.finish(), false, &m), (vec![], false));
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

/// mb_pred() of an I_NxN macroblock with Intra_4x4: 16 prev_intra4x4_pred_mode_flag 1, then
/// intra_chroma_pred_mode 0.
fn intra_4x4_pred(b: &mut Bits) -> &mut Bits {
    b.code("1111111111111111").ue(0)
}

#[test]
fn cavlc_intra_macroblocks_are_read_to_their_end() {
    let m = maps(3, PpsFields::default());
    // P slice: mb_skip_run 1, mb_type 5 (I_NxN), mb_pred, CBP codeNum 3 of the intra column (0:
    // no mb_qp_delta, no residual), mb_skip_run 1.
    let mut b = p_slice(0, 0);
    b.ue(1).ue(5);
    intra_4x4_pred(&mut b).ue(3).ue(1);
    let (mbs, complete) = walk_with(b.finish(), false, &m);
    let skip = (P_SKIP, true, Some(26), None, Some(0), None, None);
    assert_eq!(
        mbs,
        [
            skip,
            (MbType::I4x4, false, Some(26), None, None, None, None),
            skip
        ]
    );
    assert!(complete);
    // A rem_intra4x4_pred_mode (flag 0, then 3 bits) in the place of a flag 1.
    let mut b = p_slice(0, 0);
    b.ue(0)
        .ue(5)
        .code("0101")
        .code("111111111111111")
        .ue(0)
        .ue(3)
        .ue(2);
    assert!(walk_with(b.finish(), false, &m).1);
    // I slice: I_16x16_0_0_0 (mb_type 1: CBP 0 / 0): intra_chroma_pred_mode, mb_qp_delta -2,
    // the Intra16x16DCLevel block (coeff_token "1": TotalCoeff 0 at nC 0); then I_NxN with
    // CBP 0; then I_PCM: alignment zero bits, 384 sample bytes.
    let mut b = idr_i_slice();
    b.ue(1).ue(0).se(-2).code("1");
    b.ue(0);
    intra_4x4_pred(&mut b).ue(3);
    b.ue(25);
    let mut bytes = b.bytes();
    bytes.extend([0x55; 384]);
    bytes.push(0x80);
    let (mbs, complete) = walk_with(bytes.clone(), true, &m);
    assert_eq!(
        mbs,
        [
            (MbType::I16x16, false, Some(24), None, None, None, None),
            (MbType::I4x4, false, Some(24), None, None, None, None),
            (MbType::IPCM, false, Some(24), None, None, None, None),
        ]
    );
    assert!(complete);
    // One PCM sample byte short (the stop bit's byte taken for the last sample): the I_PCM
    // macroblock is read, the slice is not complete; two bytes short: it is not reported.
    let mut short = bytes[..bytes.len() - 2].to_vec();
    short.push(0x80);
    assert_eq!(walk_with(short.clone(), true, &m).0.len(), 3);
    assert!(!walk_with(short, true, &m).1);
    let mut short = bytes[..bytes.len() - 3].to_vec();
    short.push(0x80);
    assert_eq!(walk_with(short.clone(), true, &m).0.len(), 2);
    assert!(!walk_with(short, true, &m).1);
    // mb_type 26 is not an I mb_type: nothing.
    let mut b = idr_i_slice();
    b.ue(26);
    assert_eq!(walk_with(b.finish(), true, &m), (vec![], false));
    // intra_chroma_pred_mode 4 is out of range: nothing.
    let mut b = idr_i_slice();
    b.ue(1).ue(4).se(0).code("1");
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
    // mb_type 23 is I_NxN in a B slice: mb_pred, CBP 0 (intra codeNum 3), mb_skip_run 1.
    let mut b = b_slice();
    b.ue(0).ue(23);
    intra_4x4_pred(&mut b).ue(3).ue(1);
    assert_eq!(
        walk(&mut b),
        (
            vec![
                (MbType::I4x4, false, Some(26), None, None, None, None),
                b_skip
            ],
            true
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
    let (m, n) = CABAC_INIT_MN[if b_slice { 24 } else { 11 }][idc as usize + 1];
    let mut ctx = super::cabac::cabac_init_ctx((i32::from(m), i32::from(n)), qp);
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

/// A CABAC P or B slice NAL unit of a `total` x 1 macroblock picture from `first`, with
/// cabac_init_idc `idc`, SliceQPY `qp` and slice data `data` after the cabac_alignment_one_bits.
fn cabac_slice(data: &[bool], first: u32, b: bool, idc: u32, qp: i32) -> NalUnit {
    let mut h = Bits::default();
    h.ue(u64::from(first))
        .ue(if b { 1 } else { 0 })
        .ue(0)
        .u(4, 0);
    if b {
        h.u(1, 1); // direct_spatial_mv_pred_flag
    }
    h.u(1, 0).u(1, 0); // num_ref_idx_override_flag, ref_pic_list_modification_flag_l0
    if b {
        h.u(1, 0);
    }
    h.ue(u64::from(idc)).se(i64::from(qp - 26));
    while h.0.len() % 8 != 0 {
        h.u(1, 1);
    }
    h.0.extend_from_slice(data);
    nal(NalUnitType::NonIdrSlice, 0, h.bytes())
}

/// The addresses the CABAC walk reports for slice data `data`, and whether it read it to its end.
fn cabac_walk(
    data: &[bool],
    first: u32,
    total: u32,
    b: bool,
    idc: u32,
    qp: i32,
) -> (Vec<u32>, bool) {
    let m = maps(
        u64::from(total),
        PpsFields {
            cabac: true,
            ..PpsFields::default()
        },
    );
    let walk = parse_slice_macroblocks(&cabac_slice(data, first, b, idc, qp), &m.0, &m.1).unwrap();
    (walk.mbs.iter().map(|m| m.mb_addr).collect(), walk.complete)
}

#[test]
fn cabac_all_skipped_slice_is_complete_at_its_stop_bit() {
    for b in [false, true] {
        for idc in 0..3 {
            for qp in [0, 13, 26, 34, 51] {
                let data = cabac_skips(6, true, b, idc, qp);
                let (got, complete) = cabac_walk(&data, 0, 6, b, idc, qp);
                assert_eq!(got, (0..6).collect::<Vec<_>>(), "b {b} idc {idc} qp {qp}");
                assert!(complete, "b {b} idc {idc} qp {qp}");
                // A 1 in a byte after the stop bit's byte: not at the end.
                let mut extra = data.clone();
                extra.resize(data.len().div_ceil(8) * 8, false);
                extra.extend([false, false, false, false, false, false, false, true]);
                assert!(!cabac_walk(&extra, 0, 6, b, idc, qp).1);
            }
        }
    }
}

#[test]
fn cabac_walk_needs_end_of_slice_flag_inside_the_picture() {
    // end_of_slice_flag 0 after the last macroblock of the picture: not complete.
    let data = cabac_skips(5, false, false, 0, 30);
    let (got, complete) = cabac_walk(&data, 0, 4, false, 0, 30);
    assert_eq!(got, [0, 1, 2, 3]);
    assert!(!complete);
    // cabac_init_idc 3 does not exist; data shorter than codIOffset.
    assert_eq!(cabac_walk(&data, 0, 4, false, 3, 30), (vec![], false));
    assert_eq!(cabac_walk(&data[..8], 0, 4, false, 0, 30), (vec![], false));
}

proptest! {
    /// Every run of skipped macroblocks the encoder writes reads back, and the slice is complete
    /// when it ends after them.
    #[test]
    fn cabac_skip_runs_read_back(skips in 1u32..40, b: bool, idc in 0u32..3, qp in 0i32..52, first in 0u32..5) {
        let data = cabac_skips(skips, true, b, idc, qp);
        let total = first + skips;
        let (got, complete) = cabac_walk(&data, first, total, b, idc, qp);
        prop_assert_eq!(got, (first..first + skips).collect::<Vec<_>>());
        prop_assert!(complete);
    }

    /// Cutting the data never makes a slice complete that is complete only with all of it, and
    /// never reports more macroblocks.
    #[test]
    fn cabac_truncation_never_reads_more(skips in 1u32..30, qp in 0i32..52, cut in 0usize..64) {
        let data = cabac_skips(skips, true, false, 0, qp);
        let full = cabac_walk(&data, 0, skips, false, 0, qp);
        let keep = data.len().saturating_sub(8 * cut.max(1));
        let short = cabac_walk(&data[..keep], 0, skips, false, 0, qp);
        prop_assert!(short.0.len() <= full.0.len());
        prop_assert!(!short.1);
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

/// The slice NAL units of the CAVLC clips with their parameter sets, read once.
/// A slice NAL unit with the SPSs and PPSs active at it.
type ClipSlice = (NalUnit, HashMap<u8, Sps>, HashMap<u8, crate::Pps>);

fn cavlc_clip_slices() -> &'static [ClipSlice] {
    static SLICES: std::sync::OnceLock<Vec<ClipSlice>> = std::sync::OnceLock::new();
    SLICES.get_or_init(|| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test_data");
        let mut out = Vec::new();
        for name in [
            "avc_x264_cavlc_400_48x32.h264",
            "avc_x264_cavlc_422_48x32.h264",
            "avc_x264_cavlc_444_48x32.h264",
            "avc_x264_cavlc_lossless_10bit_48x32.h264",
            "avc_x264_cavlc_qp1_10bit_48x32.h264",
            "avc_x264_cavlc_slices3_cip_qp44_96x64.h264",
        ] {
            let stream = crate::parse_avc(&std::fs::read(root.join(name)).unwrap()).unwrap();
            for nal in stream
                .nal_units
                .iter()
                .filter(|n| n.header.nal_unit_type.has_slice_header())
            {
                out.push((nal.clone(), stream.sps_map.clone(), stream.pps_map.clone()));
            }
        }
        out
    })
}

proptest! {
    /// Error injection: slice data of real CAVLC slices (4:0:0 to 4:4:4, 8 and 10 bit, I_PCM)
    /// overwritten with arbitrary bytes from some position never makes the walk panic, and it
    /// reports consecutive addresses inside the picture.
    #[test]
    fn arbitrary_cavlc_slice_data_is_read_without_panic(
        pick in 0usize..1000,
        from in 1usize..64,
        noise in proptest::collection::vec(any::<u8>(), 0..96),
    ) {
        let slices = cavlc_clip_slices();
        let (nal, sps, pps) = &slices[pick % slices.len()];
        let mut bad = nal.clone();
        let at = from.min(bad.payload.len());
        bad.payload.truncate(at);
        bad.payload.extend(&noise);
        if let Ok(walk) = parse_slice_macroblocks(&bad, sps, pps) {
            for (k, mb) in walk.mbs.iter().enumerate() {
                prop_assert_eq!(mb.mb_addr, walk.header.first_mb_in_slice + k as u32);
                prop_assert!(mb.mb_addr < walk.pic_size_in_mbs);
            }
        }
    }
}
