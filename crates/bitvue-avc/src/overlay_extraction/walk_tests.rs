//! The macroblock walks' syntax no clip reaches (#910): the CAVLC residual skip VLCs, the
//! sub-macroblock partition counts, I and B macroblock types, and the grids' edge cases.
//!
//! Tests named `*_as_read_today` pin what the walk reads now where it differs from the spec:
//! they keep a refactor from changing it and must be updated with the fix (#1023, #1105). The
//! `#[ignore]` tests next to them state the spec reading.

use super::cavlc::*;
use super::grids::*;
use super::slice_mbs::*;
use super::types::*;
use crate::bitreader::BitReader;
use crate::nal::{NalUnit, NalUnitType};
use crate::pps::parse_pps;
use crate::slice::SliceType;
use crate::sps::{parse_sps, Sps};
use crate::test_support::{baseline_sps, nal, pps, Bits, PpsFields};
use std::collections::HashMap;

/// Run `read` over `code` and return its result and the bits it consumed.
fn read_code<T>(code: &str, read: impl FnOnce(&mut BitReader) -> T) -> (T, usize) {
    let mut bits = Bits::default();
    bits.code(code);
    let bytes = bits.bytes();
    let mut reader = BitReader::new(&bytes);
    let value = read(&mut reader);
    (value, reader.bit_position())
}

/// coeff_token code words of Table 9-5, 0 <= nC < 2, up to 10 bits: (TrailingOnes, TotalCoeff,
/// code word).
const COEFF_TOKEN_NC0: [(u32, u32, &str); 21] = [
    (0, 0, "1"),
    (0, 1, "000101"),
    (1, 1, "01"),
    (0, 2, "00000111"),
    (1, 2, "000100"),
    (2, 2, "001"),
    (0, 3, "000000111"),
    (1, 3, "00000110"),
    (2, 3, "0000101"),
    (3, 3, "00011"),
    (0, 4, "0000000111"),
    (1, 4, "000000110"),
    (2, 4, "00000101"),
    (3, 4, "000011"),
    (1, 5, "0000000110"),
    (2, 5, "000000101"),
    (3, 5, "0000100"),
    (2, 6, "0000000101"),
    (3, 6, "00000100"),
    (3, 7, "000000100"),
    (3, 8, "0000000100"),
];

#[test]
fn coeff_token_reads_every_table_9_5_code_word_up_to_10_bits() {
    for (to, tc, code) in COEFF_TOKEN_NC0 {
        // A 1 after the code word: a reader that reads too far sees it.
        let (got, used) = read_code(&format!("{code}1111"), read_coeff_token_nc01);
        assert_eq!(got, Ok((tc, to)), "{code}");
        assert_eq!(used, code.len(), "{code}");
    }
}

/// A reader over exactly the bits of `code`: it fails on the first bit after them.
fn exact_reader_bytes(code: &str) -> (Vec<u8>, usize) {
    let pad = (8 - code.len() % 8) % 8;
    let mut bits = Bits::default();
    bits.code(&"0".repeat(pad)).code(code);
    (bits.bytes(), pad)
}

#[test]
fn coeff_token_gives_up_after_eight_leading_zeros_and_on_a_cut_code_word() {
    // TotalCoeff 5..16 with a longer code word: 8 zeros read, then Err.
    let (got, used) = read_code("0000000011111111", read_coeff_token_nc01);
    assert_eq!((got, used), (Err(()), 8));
    // Every proper prefix of every code word is cut short.
    for (_, _, code) in COEFF_TOKEN_NC0 {
        for len in 0..code.len() {
            let (bytes, pad) = exact_reader_bytes(&code[..len]);
            let mut reader = BitReader::new(&bytes);
            reader.skip_bits(pad).unwrap();
            assert_eq!(
                read_coeff_token_nc01(&mut reader),
                Err(()),
                "{}",
                &code[..len]
            );
        }
    }
}

#[test]
fn total_zeros_as_read_today() {
    let tz = |tc: u32, code: &str| read_code(code, |r| read_total_zeros_nc01(r, tc));
    // TotalCoeff >= 8: nothing read.
    for tc in [8, 15, 16] {
        assert_eq!(tz(tc, "0000"), (Ok(0), 0));
    }
    // TotalCoeff 1: unary up to 4 bits.
    for (code, value) in [("1", 0), ("01", 1), ("001", 2), ("0001", 3), ("0000", 4)] {
        assert_eq!(tz(1, code), (Ok(value), code.len()), "{code}");
    }
    // TotalCoeff 2: always 3 bits.
    for (code, value) in [
        ("100", 0),
        ("111", 0),
        ("010", 1),
        ("011", 1),
        ("001", 2),
        ("000", 3),
    ] {
        assert_eq!(tz(2, code), (Ok(value), 3), "{code}");
    }
    // TotalCoeff 3..7: one bit.
    for tc in 3..8 {
        assert_eq!(tz(tc, "1"), (Ok(0), 1));
        assert_eq!(tz(tc, "0"), (Ok(1), 1));
    }
    // Cut short.
    for tc in 1..8 {
        assert_eq!(read_total_zeros_nc01(&mut BitReader::new(&[]), tc), Err(()));
    }
    assert_eq!(read_total_zeros_nc01(&mut BitReader::new(&[]), 8), Ok(0));
}

/// total_zeros of a 4x4 block, Table 9-7, tzVlcIndex 1 and 2: (TotalCoeff, total_zeros, code
/// word).
#[test]
#[ignore = "#1105: total_zeros does not follow Table 9-7"]
fn total_zeros_follows_table_9_7() {
    let table = [
        (1, 0, "1"),
        (1, 1, "011"),
        (1, 2, "010"),
        (1, 3, "0011"),
        (1, 4, "0010"),
        (1, 5, "00011"),
        (2, 0, "111"),
        (2, 1, "110"),
        (2, 2, "101"),
        (2, 3, "100"),
        (2, 4, "011"),
        (2, 5, "0101"),
    ];
    for (tc, value, code) in table {
        let got = read_code(&format!("{code}1111"), |r| read_total_zeros_nc01(r, tc));
        assert_eq!(got, (Ok(value), code.len()), "TotalCoeff {tc}, {code}");
    }
}

#[test]
fn run_before_as_read_today() {
    let rb = |zeros_left: u32, code: &str| read_code(code, |r| read_run_before(r, zeros_left));
    assert_eq!(rb(1, "1"), (Ok(1), 1));
    assert_eq!(rb(1, "0"), (Ok(0), 1));
    assert_eq!(rb(2, "1"), (Ok(0), 1));
    assert_eq!(rb(2, "00"), (Ok(1), 2));
    assert_eq!(rb(2, "01"), (Ok(2), 2));
    for zeros_left in [3, 6, 14] {
        assert_eq!(rb(zeros_left, "1"), (Ok(0), 1));
        assert_eq!(rb(zeros_left, "01"), (Ok(1), 2));
        assert_eq!(rb(zeros_left, "000"), (Ok(2), 3));
        assert_eq!(rb(zeros_left, "001"), (Ok(3), 3));
    }
    for zeros_left in [1, 2, 3] {
        assert_eq!(
            read_run_before(&mut BitReader::new(&[]), zeros_left),
            Err(())
        );
    }
    // A cut second or third bit.
    for (zeros_left, byte) in [(2, 0x00), (3, 0x00), (3, 0x40)] {
        let mut bits = Bits::default();
        bits.u(8, byte);
        let bytes = bits.bytes();
        let mut reader = BitReader::new(&bytes);
        reader.skip_bits(7).unwrap();
        let got = read_run_before(&mut reader, zeros_left);
        assert_eq!(got, Err(()), "zerosLeft {zeros_left}");
    }
}

/// run_before, Table 9-10: (zerosLeft, run_before, code word).
#[test]
#[ignore = "#1105: run_before does not follow Table 9-10"]
fn run_before_follows_table_9_10() {
    let table = [
        (1, 0, "1"),
        (1, 1, "0"),
        (2, 0, "1"),
        (2, 1, "01"),
        (2, 2, "00"),
        (3, 0, "11"),
        (3, 1, "10"),
        (3, 2, "01"),
        (3, 3, "00"),
        (7, 0, "111"),
        (7, 7, "0001"),
    ];
    for (zeros_left, value, code) in table {
        let got = read_code(&format!("{code}1111"), |r| read_run_before(r, zeros_left));
        assert_eq!(
            got,
            (Ok(value), code.len()),
            "zerosLeft {zeros_left}, {code}"
        );
    }
}

#[test]
fn trailing_runs_stop_when_no_zeros_are_left_or_a_read_fails() {
    let runs = |tc: u32, code: &str| read_code(code, |r| skip_cavlc_trailing_runs(r, tc));
    // No coefficient: nothing read.
    assert_eq!(runs(0, "0101"), (true, 0));
    // total_zeros 0: no run_before.
    assert_eq!(runs(3, "1"), (true, 1));
    // TotalCoeff 3, total_zeros 1, run_before 1 (zerosLeft 1): no zeros left for the third.
    assert_eq!(runs(3, "01"), (true, 2));
    // TotalCoeff 3, total_zeros 1, run_before 0: the second run_before is read too.
    assert_eq!(runs(3, "000"), (true, 3));
    // TotalCoeff 2, total_zeros 3, then no run_before bits.
    let mut bits = Bits::default();
    bits.code("000");
    let bytes = bits.bytes();
    let mut reader = BitReader::new(&bytes);
    reader.skip_bits(5).unwrap();
    assert!(!skip_cavlc_trailing_runs(&mut reader, 2));
    // total_zeros cut short.
    assert!(!skip_cavlc_trailing_runs(&mut BitReader::new(&[]), 1));
}

#[test]
fn a_4x4_block_is_skipped_only_when_all_coefficients_are_trailing_ones() {
    let block = |code: &str| read_code(code, skip_cavlc_4x4_block);
    // TotalCoeff 0.
    assert_eq!(block("1"), (true, 1));
    // T1=1 TC=1 ("01"), sign, total_zeros 0 ("1").
    assert_eq!(block("0101"), (true, 4));
    // T1=0 TC=1: a level follows, not skipped.
    assert_eq!(block("000101"), (false, 6));
    // T1=2 TC=3: a level follows, after the two sign bits.
    assert_eq!(block("000010111"), (false, 9));
    // coeff_token or a sign bit cut short.
    assert!(!skip_cavlc_4x4_block(&mut BitReader::new(&[])));
    let mut reader = BitReader::new(&[0b0000_0001]);
    reader.skip_bits(6).unwrap();
    assert!(!skip_cavlc_4x4_block(&mut reader));
}

#[test]
fn residual_skip_reads_cbp_qp_delta_and_each_coded_block() {
    let skip = |bits: &Bits, in_nal: bool| {
        let bytes = bits.bytes();
        let mut reader = BitReader::new(&bytes);
        let ok = try_skip_cavlc_residuals(&mut reader, in_nal);
        (ok, reader.bit_position())
    };
    // coded_block_pattern 0: nothing else.
    assert_eq!(skip(Bits::default().ue(0), true), (true, 1));
    // code 48+: not a coded_block_pattern.
    assert!(!skip(Bits::default().ue(48), true).0);
    // code 47 (CBP 46): mb_qp_delta read, the residual is in partitions B and C.
    let mut b = Bits::default();
    b.ue(47).se(-2);
    assert_eq!(skip(&b, false), (true, b.0.len()));
    // CBP 16 (code 1): chroma DC only, two empty blocks.
    let mut b = Bits::default();
    b.ue(1).se(0).code("1").code("1");
    assert_eq!(skip(&b, true), (true, b.0.len()));
    // CBP 32 (code 6): chroma DC and AC, ten empty blocks.
    let mut b = Bits::default();
    b.ue(6).se(0);
    for _ in 0..10 {
        b.code("1");
    }
    assert_eq!(skip(&b, true), (true, b.0.len()));
    // CBP 1 (code 2): the first 8x8 luma block, four empty 4x4 blocks.
    let mut b = Bits::default();
    b.ue(2).se(0).code("1111");
    assert_eq!(skip(&b, true), (true, b.0.len()));
    // CBP 2 (code 3): the second 8x8 block only: the first is not read.
    let mut b = Bits::default();
    b.ue(3).se(0).code("1111");
    assert_eq!(skip(&b, true), (true, b.0.len()));
    // A block that cannot be skipped stops each group: luma, chroma DC (first and second),
    // chroma AC.
    for (code, before) in [(2, 0), (1, 0), (1, 1), (6, 2), (6, 9)] {
        let mut b = Bits::default();
        b.ue(code).se(0);
        for _ in 0..before {
            b.code("1");
        }
        b.code("000101");
        assert!(!skip(&b, true).0, "cbp code {code}, {before} empty blocks");
    }
    // Cut short: coded_block_pattern, mb_qp_delta.
    assert!(!skip(&Bits::default(), true).0);
    let mut b = Bits::default();
    b.ue(1).code("0000000");
    assert!(!skip(&b, true).0);
}

/// Chroma DC of 4:2:0 uses the nC == -1 column of Table 9-5: "01" is TotalCoeff 0.
#[test]
#[ignore = "#1105: chroma DC coeff_token is read with the 0 <= nC < 2 column"]
fn chroma_dc_coeff_token_uses_the_nc_minus_1_column() {
    // CBP 16 (code 1): mb_qp_delta, then Cb DC and Cr DC, both without coefficients.
    let mut b = Bits::default();
    b.ue(1).se(0).code("01").code("01");
    let len = b.0.len();
    b.code("1111");
    let bytes = b.bytes();
    let mut reader = BitReader::new(&bytes);
    assert!(try_skip_cavlc_residuals(&mut reader, true));
    assert_eq!(reader.bit_position(), len);
}

/// The coded_block_pattern codes of Table 9-4, Inter column, ChromaArrayType 1 or 2.
#[test]
fn cbp_inter_is_table_9_4() {
    let mut inverse = [None; 48];
    for (code, &cbp) in CBP_INTER.iter().enumerate() {
        assert!(cbp >> 4 <= 2, "code {code}");
        assert_eq!(inverse[cbp as usize], None, "CBP {cbp} twice");
        inverse[cbp as usize] = Some(code);
    }
    // Every CBP 0..=47 has one code; spot values of the table.
    assert!(inverse.iter().all(Option::is_some));
    assert_eq!(&CBP_INTER[..8], &[0, 16, 1, 2, 4, 8, 32, 3]);
    assert_eq!(CBP_INTER[12], 47);
    assert_eq!(CBP_INTER[47], 46);
}

// ---------------------------------------------------------------------------------------------
// Macroblock walk
// ---------------------------------------------------------------------------------------------

/// SPS and PPS maps of a baseline `width_mbs` x 1 picture with `f`, and the SPS.
fn params(width_mbs: u64, f: PpsFields) -> (HashMap<u8, Sps>, HashMap<u8, crate::Pps>, Sps) {
    let sps = parse_sps(&baseline_sps(width_mbs, 1)).unwrap();
    let pps = parse_pps(&pps(f)).unwrap();
    (
        HashMap::from([(0, sps.clone())]),
        HashMap::from([(0, pps)]),
        sps,
    )
}

/// mb_type, skip, L0 MV and L0 ref_idx of a macroblock.
type WalkedMb = (MbType, bool, Option<(i32, i32)>, Option<i8>);

/// The mb_type, skip, MV and ref_idx of each macroblock of `nal`.
fn walk(nal: &NalUnit, maps: &(HashMap<u8, Sps>, HashMap<u8, crate::Pps>, Sps)) -> Vec<WalkedMb> {
    parse_slice_macroblocks(nal, &maps.0, &maps.1, &maps.2, 26)
        .unwrap()
        .iter()
        .map(|m| (m.mb_type, m.skip, m.mv_l0.map(|v| (v.x, v.y)), m.ref_idx_l0))
        .collect()
}

/// An IDR I slice header (nal_ref_idc 3) of PPS 0, then the macroblock layer bits.
fn idr_i_slice(first_mb: u64) -> Bits {
    let mut b = Bits::default();
    b.ue(first_mb)
        .ue(7)
        .ue(0)
        .u(4, 0)
        .ue(0)
        .u(1, 0)
        .u(1, 0)
        .se(0);
    b
}

#[test]
fn cavlc_i_slice_reads_the_first_mb_type_then_fills_the_rest() {
    let maps = params(3, PpsFields::default());
    for (mb_type, first) in [(25, MbType::IPCM), (0, MbType::I4x4), (1, MbType::I16x16)] {
        let mut b = idr_i_slice(0);
        b.ue(mb_type);
        let got = walk(&nal(NalUnitType::IdrSlice, 3, b.finish()), &maps);
        assert_eq!(
            got,
            [
                (first, false, None, None),
                (MbType::I16x16, false, None, None),
                (MbType::I16x16, false, None, None),
            ],
            "mb_type {mb_type}"
        );
    }
    // A slice from macroblock 1, its mb_type cut off: only defaults from 1.
    let b = idr_i_slice(1);
    let got = walk(&nal(NalUnitType::IdrSlice, 3, b.bytes()), &maps);
    assert_eq!(got.len(), 2);
}

/// A P slice header (nal_ref_idc 0) of PPS 0 with num_ref_idx_l0_active_minus1 from the PPS,
/// then the slice data bits.
fn p_slice() -> Bits {
    let mut b = Bits::default();
    b.ue(0).ue(0).ue(0).u(4, 0).u(1, 0).u(1, 0).se(0);
    b
}

#[test]
fn cavlc_p_8x8_counts_two_mvds_for_8x4_and_4x8_and_one_for_an_unknown_sub_mb_type() {
    let maps = params(2, PpsFields::default());
    let mut b = p_slice();
    // mb_skip_run 0, P_8x8, sub_mb_type 1 (8x4), 2 (4x8), 4 (not a P sub_mb_type), 0 (8x8).
    b.ue(0).ue(3).ue(1).ue(2).ue(4).ue(0);
    // 2 + 2 + 1 + 1 MVDs.
    for i in 0..6 {
        b.se(i).se(-i);
    }
    b.ue(0).ue(1);
    let got = walk(&nal(NalUnitType::NonIdrSlice, 0, b.finish()), &maps);
    assert_eq!(
        got,
        [
            (MbType::P8x8, false, Some((15 / 6, -15 / 6)), Some(0)),
            (MbType::PSkip, true, None, None),
        ]
    );
}

#[test]
fn cavlc_te_ref_idx_is_one_inverted_bit_for_two_references_and_ue_for_more() {
    for (num_ref_minus1, ref_code, want) in [(1, "1", 0), (1, "0", 1), (2, "011", 2)] {
        let maps = params(
            1,
            PpsFields {
                num_ref_idx_l0_minus1: num_ref_minus1,
                ..PpsFields::default()
            },
        );
        let mut b = p_slice();
        b.ue(0).ue(0).code(ref_code).se(3).se(-1).ue(0);
        let got = walk(&nal(NalUnitType::NonIdrSlice, 0, b.finish()), &maps);
        assert_eq!(got, [(MbType::PLuma, false, Some((3, -1)), Some(want))]);
    }
}

/// A slice whose first_mb_in_slice is at or past the end of the picture has no macroblocks,
/// with either entropy coder.
#[test]
fn a_slice_starting_past_the_last_macroblock_has_no_macroblocks() {
    for cabac in [false, true] {
        let maps = params(
            3,
            PpsFields {
                cabac,
                ..PpsFields::default()
            },
        );
        for (first_mb, want) in [(2, 1), (3, 0), (5, 0), (u64::from(u32::MAX - 1), 0)] {
            // P slice, nal_ref_idc 0; cabac_init_idc 0 before slice_qp_delta with CABAC.
            let mut b = Bits::default();
            b.ue(first_mb).ue(0).ue(0).u(4, 0).u(1, 0).u(1, 0);
            if cabac {
                b.ue(0);
            }
            b.se(0).u(32, 0).u(32, 0);
            let got = walk(&nal(NalUnitType::NonIdrSlice, 0, b.finish()), &maps);
            assert_eq!(
                got.len(),
                want,
                "cabac {cabac}, first_mb_in_slice {first_mb}"
            );
        }
    }
}

/// B-slice CAVLC macroblocks as read today: the B mb_type is mapped by `decode_p_mb_type`
/// and its mb_pred read with the P syntax (#1023).
#[test]
fn cavlc_b_slice_macroblocks_as_read_today() {
    let maps = params(2, PpsFields::default());
    // B slice header: direct_spatial_mv_pred_flag, override, two ref list modification flags.
    let b_slice = || {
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
    };
    // raw 0 (B_Direct_16x16): one MVD pair and a CBP are read as for P_L0_16x16.
    let mut b = b_slice();
    b.ue(0).ue(0).se(2).se(4).ue(0).ue(1);
    assert_eq!(
        walk(&nal(NalUnitType::NonIdrSlice, 0, b.finish()), &maps),
        [
            (MbType::BDirect, false, Some((2, 4)), Some(0)),
            (MbType::BSkip, true, None, None),
        ]
    );
    // raw 2: B16x8, two MVD pairs as for P_L0_L0_16x8.
    let mut b = b_slice();
    b.ue(0).ue(2).se(2).se(0).se(4).se(0).ue(0).ue(1);
    assert_eq!(
        walk(&nal(NalUnitType::NonIdrSlice, 0, b.finish()), &maps),
        [
            (MbType::B16x8, false, Some((3, 0)), Some(0)),
            (MbType::BSkip, true, None, None),
        ]
    );
    // raw 23: B8x8, not followed; the rest B16x16.
    let mut b = b_slice();
    b.ue(0).ue(23);
    assert_eq!(
        walk(&nal(NalUnitType::NonIdrSlice, 0, b.finish()), &maps),
        [
            (MbType::B8x8, false, None, None),
            (MbType::B16x16, false, None, None),
        ]
    );
}

#[test]
fn mb_type_tables_as_read_today() {
    use SliceType::*;
    // I slices: I_NxN, I_PCM, the rest I_16x16 (Table 7-11).
    for slice in [I, Si] {
        assert_eq!(decode_p_mb_type(0, slice), MbType::I4x4);
        assert_eq!(decode_p_mb_type(25, slice), MbType::IPCM);
        for raw in [1, 24, 26] {
            assert_eq!(decode_p_mb_type(raw, slice), MbType::I16x16);
        }
    }
    // P slices (Table 7-13): 0..=2 one MV, 3 and 4 P_8x8, intra from 5.
    for slice in [P, Sp] {
        for (raw, want) in [
            (0, MbType::PLuma),
            (1, MbType::PLuma),
            (2, MbType::PLuma),
            (3, MbType::P8x8),
            (4, MbType::P8x8),
            (5, MbType::I16x16),
            (30, MbType::I16x16),
        ] {
            assert_eq!(decode_p_mb_type(raw, slice), want, "{slice:?} {raw}");
        }
    }
    // B slices as mapped today (#1023: 22 is B_8x8, intra from 23).
    for (raw, want) in [
        (0, MbType::BDirect),
        (1, MbType::B16x16),
        (2, MbType::B16x8),
        (22, MbType::B16x8),
        (23, MbType::B8x8),
        (24, MbType::I16x16),
    ] {
        assert_eq!(decode_p_mb_type(raw, B), want, "B {raw}");
    }
}

#[test]
fn slice_default_and_scaffold_mb_types_follow_the_slice_and_nal_type() {
    use SliceType::*;
    for (slice, want) in [
        (I, MbType::I16x16),
        (Si, MbType::I16x16),
        (B, MbType::B16x16),
        (P, MbType::PLuma),
        (Sp, MbType::PLuma),
    ] {
        assert_eq!(slice_default_mb_type(slice), want);
        let mbs = build_typed_mbs(slice, 2, 6, 3, 30);
        assert_eq!(
            mbs.iter()
                .map(|m| (m.mb_addr, m.x, m.y, m.mb_type, m.skip, m.qp))
                .collect::<Vec<_>>(),
            (2..6)
                .map(|a| (a, (a % 3) * 16, (a / 3) * 16, want, false, 30))
                .collect::<Vec<_>>()
        );
    }
    let sps = parse_sps(&baseline_sps(2, 3)).unwrap();
    let idr = build_scaffold_mbs(NalUnitType::IdrSlice, &sps, 20);
    assert_eq!(idr.len(), 6);
    assert!(idr
        .iter()
        .all(|m| m.mb_type == MbType::I16x16 && m.qp == 20));
    let non_idr = build_scaffold_mbs(NalUnitType::NonIdrSlice, &sps, 20);
    assert!(non_idr.iter().all(|m| m.mb_type == MbType::PLuma));
    assert_eq!((non_idr[5].x, non_idr[5].y), (16, 32));
}

// ---------------------------------------------------------------------------------------------
// Grids
// ---------------------------------------------------------------------------------------------

/// A hand-built SPS of `w` x `h` macroblocks: only the size fields matter to the grids.
fn sized_sps(w: u32, h: u32) -> Sps {
    let mut sps = parse_sps(&baseline_sps(1, 1)).unwrap();
    sps.pic_width_in_mbs_minus1 = w - 1;
    sps.pic_height_in_map_units_minus1 = h - 1;
    sps
}

#[test]
fn grids_reject_a_macroblock_count_that_overflows_u32() {
    // 65536 * 65537 > u32::MAX; neither factor overflows `* 16`.
    let sps = sized_sps(65536, 65537);
    assert!(extract_qp_grid(&[], &sps, 26).is_err());
    assert!(extract_mv_grid(&[], &sps).is_err());
    assert!(extract_prediction_mode_grid(&[], &sps).is_err());
    assert!(extract_mb_type_grid(&[], &sps).is_err());
    assert!(extract_ref_idx_grid(&[], &sps).is_err());
    assert!(extract_partition_grid(&[], &sps).is_err());
    // 65536 * 65536 overflows too; 65535 * 65537 = u32::MAX does not (not run: 4 G cells).
    assert!(extract_qp_grid(&[], &sized_sps(65536, 65536), 26).is_err());
}

#[test]
fn grids_without_slices_are_all_missing() {
    let sps = sized_sps(3, 2);
    let (w, h, bw, bh, modes) = extract_prediction_mode_grid(&[], &sps).unwrap();
    assert_eq!((w, h, bw, bh), (48, 32, 16, 16));
    assert_eq!(modes, vec![None; 6]);
    let (w, h, _, _, types) = extract_mb_type_grid(&[], &sps).unwrap();
    assert_eq!((w, h), (48, 32));
    assert_eq!(types, vec![None; 6]);
    let (w, h, _, _, l0, l1) = extract_ref_idx_grid(&[], &sps).unwrap();
    assert_eq!((w, h), (48, 32));
    assert_eq!((l0, l1), (vec![None; 6], vec![None; 6]));
    let qp = extract_qp_grid(&[], &sps, 31).unwrap();
    assert_eq!(qp.qp, vec![31; 6]);
}

#[test]
fn mb_type_grid_numbers_each_macroblock_type() {
    let maps = params(3, PpsFields::default());
    let params_nals = || {
        vec![
            nal(NalUnitType::Sps, 3, baseline_sps(3, 1)),
            nal(NalUnitType::Pps, 3, pps(PpsFields::default())),
        ]
    };
    let grid = |slice: NalUnit| {
        let mut nals = params_nals();
        nals.push(slice);
        extract_mb_type_grid(&nals, &maps.2).unwrap().4
    };
    // I_PCM, then I16x16.
    let mut b = idr_i_slice(0);
    b.ue(25);
    assert_eq!(
        grid(nal(NalUnitType::IdrSlice, 3, b.finish())),
        [Some(2), Some(1), Some(1)]
    );
    // B: skip, B_Direct, B16x16 (default after the walk stops).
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
    b.ue(1).ue(0).se(0).se(0).ue(0);
    assert_eq!(
        grid(nal(NalUnitType::NonIdrSlice, 0, b.finish())),
        [Some(11), Some(5), Some(6)]
    );
    // B16x8 (raw 2) and B8x8 (raw 23).
    for (raw, want) in [(2, 7), (23, 9)] {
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
        b.ue(0).ue(raw);
        if raw == 2 {
            b.se(0).se(0).se(0).se(0).ue(0);
        }
        assert_eq!(
            grid(nal(NalUnitType::NonIdrSlice, 0, b.finish()))[0],
            Some(want)
        );
    }
    // P: P_8x8 (4), skip (10), PLuma (3).
    let mut b = p_slice();
    b.ue(0).ue(3).ue(0).ue(0).ue(0).ue(0);
    for _ in 0..4 {
        b.se(0).se(0);
    }
    b.ue(0).ue(1).ue(0).se(0).se(0).ue(0);
    assert_eq!(
        grid(nal(NalUnitType::NonIdrSlice, 0, b.finish())),
        [Some(4), Some(10), Some(3)]
    );
}

#[test]
fn grids_of_more_macroblocks_than_the_picture_keep_qp_and_partitions_whole_and_cut_the_rest() {
    // Two IDR slices of a 2x1 picture: 4 macroblocks for 2 cells.
    let sps_bytes = baseline_sps(2, 1);
    let sps = parse_sps(&sps_bytes).unwrap();
    let mut b = idr_i_slice(0);
    b.ue(1);
    let slice = nal(NalUnitType::IdrSlice, 3, b.finish());
    let nals = vec![
        nal(NalUnitType::Sps, 3, sps_bytes),
        nal(NalUnitType::Pps, 3, pps(PpsFields::default())),
        slice.clone(),
        slice,
    ];
    assert_eq!(extract_qp_grid(&nals, &sps, 26).unwrap().qp.len(), 4);
    // MVGrid::new cuts the MVs to the grid.
    assert_eq!(extract_mv_grid(&nals, &sps).unwrap().mv_l0.len(), 2);
    assert_eq!(
        extract_prediction_mode_grid(&nals, &sps).unwrap().4.len(),
        2
    );
    assert_eq!(extract_mb_type_grid(&nals, &sps).unwrap().4.len(), 2);
    let (_, _, _, _, l0, l1) = extract_ref_idx_grid(&nals, &sps).unwrap();
    assert_eq!((l0.len(), l1.len()), (2, 2));
    assert_eq!(extract_partition_grid(&nals, &sps).unwrap().blocks.len(), 4);
}

#[test]
fn partition_grid_without_slices_places_a_block_at_each_macroblock() {
    let sps = parse_sps(&baseline_sps(2, 2)).unwrap();
    let grid = extract_partition_grid(&[], &sps).unwrap();
    let at: Vec<_> = grid
        .blocks
        .iter()
        .map(|b| (b.x, b.y, b.width, b.height))
        .collect();
    assert_eq!(
        at,
        [
            (0, 0, 16, 16),
            (16, 0, 16, 16),
            (0, 16, 16, 16),
            (16, 16, 16, 16)
        ]
    );
}
